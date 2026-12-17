//! Pair Ableton Link minimal (découverte multicast + mesure du temps fantôme + timeline).
//!
//! Dépendances : `std` et `socket2` (feature `all`, pour SO_REUSEPORT sous unix).
//! IPv4 uniquement. Pas de start/stop (`stst` est lu puis ignoré).

use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MCAST: Ipv4Addr = Ipv4Addr::new(224, 76, 78, 75);
const PORT: u16 = 20808;
const DISC_HDR: &[u8; 8] = b"_asdp_v\x01";
const LINK_HDR: &[u8; 8] = b"_link_v\x01";
const MAX_MSG: usize = 512;
const ALIVE: u8 = 1;
const RESPONSE: u8 = 2;
const BYEBYE: u8 = 3;
const PING: u8 = 1;
const PONG: u8 = 2;
const TTL: u8 = 5;
const ALIVE_PERIOD: Duration = Duration::from_millis(250);
const MIN_SPACING: Duration = Duration::from_millis(50);
const READ_TIMEOUT: Duration = Duration::from_millis(100);
/// Écart de temps fantôme en deçà duquel deux sessions sont « du même âge » (µs).
const SESSION_EPS: i64 = 500_000;

const fn fourcc(k: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*k)
}
const K_TMLN: u32 = fourcc(b"tmln");
const K_SESS: u32 = fourcc(b"sess");
const K_MEP4: u32 = fourcc(b"mep4");
const K_HT: u32 = fourcc(b"__ht");
const K_GT: u32 = fourcc(b"__gt");
const K_PGT: u32 = fourcc(b"_pgt");

type NodeId = [u8; 8];

/// Transformation horloge locale -> temps fantôme (µs) : `ghost = round(host * slope) + intercept`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GhostXForm {
    slope: f64,
    intercept: i64,
}

impl GhostXForm {
    fn host_to_ghost(&self, host: i64) -> i64 {
        ((host as f64 * self.slope).round() as i64).saturating_add(self.intercept)
    }
}

/// Timeline Link : tempo (µs/battement), origine en micro-battements, origine en temps fantôme.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Timeline {
    tempo_us: i64,
    beat_origin: i64,
    time_origin: i64,
}

impl Timeline {
    fn beats(&self, ghost: i64) -> f64 {
        self.beat_origin as f64 / 1e6
            + (ghost as f64 - self.time_origin as f64) / self.tempo_us as f64
    }
    fn micro_beats(&self, ghost: i64) -> i64 {
        (self.beats(ghost) * 1e6).round() as i64
    }
    fn bpm(&self) -> f64 {
        60e6 / self.tempo_us as f64
    }
    /// Nouveau tempo à l'instant fantôme `g`, avec continuité des battements.
    fn retempo(&self, bpm: f64, g: i64) -> Timeline {
        Timeline {
            tempo_us: tempo_us(bpm),
            beat_origin: self.micro_beats(g).max(self.beat_origin.saturating_add(1)),
            time_origin: g,
        }
    }
}

/// bpm -> µs par battement (bpm borné à 20..=999 comme Link).
fn tempo_us(bpm: f64) -> i64 {
    let bpm = if bpm.is_finite() {
        bpm.clamp(20.0, 999.0)
    } else {
        120.0
    };
    (60e6 / bpm).round() as i64
}

/// Fonde une session : temps fantôme nul à `host_now`, `beat_now` battements à cet instant.
fn found(bpm: f64, beat_now: f64, host_now: i64) -> (GhostXForm, Timeline) {
    let xf = GhostXForm {
        slope: 1.0,
        intercept: host_now.saturating_neg(),
    };
    let beat_origin = if beat_now.is_finite() {
        (beat_now * 1e6).round() as i64
    } else {
        0
    };
    (
        xf,
        Timeline {
            tempo_us: tempo_us(bpm),
            beat_origin,
            time_origin: 0,
        },
    )
}

/// Faut-il rejoindre l'autre session ? La plus ancienne (temps fantôme plus grand) gagne ;
/// à égalité (< 500 ms), le plus petit identifiant.
fn should_switch(ghost_diff: i64, theirs: &NodeId, ours: &NodeId) -> bool {
    ghost_diff > SESSION_EPS || (ghost_diff.unsigned_abs() < SESSION_EPS as u64 && theirs < ours)
}

// ---------------------------------------------------------------- encodage

/// Entrées connues d'une charge utile ; les autres clés sont ignorées.
#[derive(Clone, Debug, Default, PartialEq)]
struct Payload {
    tmln: Option<Timeline>,
    sess: Option<NodeId>,
    mep4: Option<SocketAddrV4>,
    ht: Option<i64>,
    gt: Option<i64>,
    pgt: Option<i64>,
}

fn put(out: &mut Vec<u8>, key: u32, val: &[u8]) {
    out.extend_from_slice(&key.to_be_bytes());
    out.extend_from_slice(&(val.len() as u32).to_be_bytes());
    out.extend_from_slice(val);
}

fn i64_at(v: &[u8], i: usize) -> i64 {
    v.get(i..i + 8)
        .and_then(|s| s.try_into().ok())
        .map_or(0, i64::from_be_bytes)
}

impl Payload {
    fn encode(&self, out: &mut Vec<u8>) {
        if let Some(t) = self.tmln {
            let mut v = [0u8; 24];
            v[..8].copy_from_slice(&t.tempo_us.to_be_bytes());
            v[8..16].copy_from_slice(&t.beat_origin.to_be_bytes());
            v[16..].copy_from_slice(&t.time_origin.to_be_bytes());
            put(out, K_TMLN, &v);
        }
        if let Some(s) = self.sess {
            put(out, K_SESS, &s);
        }
        if let Some(a) = self.mep4 {
            let mut v = [0u8; 6];
            v[..4].copy_from_slice(&a.ip().octets());
            v[4..].copy_from_slice(&a.port().to_be_bytes());
            put(out, K_MEP4, &v);
        }
        for (k, x) in [(K_HT, self.ht), (K_GT, self.gt), (K_PGT, self.pgt)] {
            if let Some(x) = x {
                put(out, k, &x.to_be_bytes());
            }
        }
    }

    /// `None` si une entrée est tronquée ; une entrée connue de taille inattendue est ignorée.
    fn decode(mut b: &[u8]) -> Option<Payload> {
        let mut p = Payload::default();
        while !b.is_empty() {
            let key = u32::from_be_bytes(b.get(0..4)?.try_into().ok()?);
            let len = u32::from_be_bytes(b.get(4..8)?.try_into().ok()?) as usize;
            let end = 8usize.checked_add(len)?;
            let v = b.get(8..end)?;
            match (key, len) {
                (K_TMLN, 24) => {
                    let t = Timeline {
                        tempo_us: i64_at(v, 0),
                        beat_origin: i64_at(v, 8),
                        time_origin: i64_at(v, 16),
                    };
                    // Tempo absurde : on ignore la timeline plutôt que de diviser par zéro.
                    if (10_000..=10_000_000).contains(&t.tempo_us) {
                        p.tmln = Some(t);
                    }
                }
                (K_SESS, 8) => p.sess = v.try_into().ok(),
                (K_MEP4, 6) => {
                    let ip = Ipv4Addr::new(v[0], v[1], v[2], v[3]);
                    p.mep4 = Some(SocketAddrV4::new(ip, u16::from_be_bytes([v[4], v[5]])));
                }
                (K_HT, 8) => p.ht = Some(i64_at(v, 0)),
                (K_GT, 8) => p.gt = Some(i64_at(v, 0)),
                (K_PGT, 8) => p.pgt = Some(i64_at(v, 0)),
                _ => {} // clé inconnue (stst, mep6, …) ou taille inattendue
            }
            b = &b[end..];
        }
        Some(p)
    }
}

/// Message de découverte décodé.
#[derive(Debug, PartialEq)]
struct DiscMsg {
    kind: u8,
    ttl: u8,
    node: NodeId,
    payload: Payload,
}

fn encode_disc(kind: u8, ttl: u8, node: &NodeId, p: &Payload) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    out.extend_from_slice(DISC_HDR);
    out.extend_from_slice(&[kind, ttl, 0, 0]);
    out.extend_from_slice(node);
    p.encode(&mut out);
    out
}

fn decode_disc(b: &[u8]) -> Option<DiscMsg> {
    if b.len() < 20 || b.len() > MAX_MSG || &b[..8] != DISC_HDR || !(1..=3).contains(&b[8]) {
        return None;
    }
    Some(DiscMsg {
        kind: b[8],
        ttl: b[9],
        node: b[12..20].try_into().ok()?,
        payload: Payload::decode(&b[20..])?,
    })
}

fn encode_link(kind: u8, p: &Payload) -> Vec<u8> {
    let mut out = Vec::with_capacity(80);
    out.extend_from_slice(LINK_HDR);
    out.push(kind);
    p.encode(&mut out);
    out
}

fn decode_link(b: &[u8]) -> Option<(u8, Payload)> {
    if b.len() < 9 || b.len() > MAX_MSG || &b[..8] != LINK_HDR {
        return None;
    }
    Some((b[8], Payload::decode(&b[9..])?))
}

// ---------------------------------------------------------------- mesure

/// Points de mesure tirés d'un PONG (`pgt` = 0 si absent).
fn sample_points(host: i64, ht: i64, gt: i64, pgt: i64) -> (f64, Option<f64>) {
    let (host, ht, gt, pgt) = (host as f64, ht as f64, gt as f64, pgt as f64);
    (
        gt - (host + ht) / 2.0,
        (pgt != 0.0).then(|| (gt + pgt) / 2.0 - ht),
    )
}

fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

// ---------------------------------------------------------------- état

struct Peer {
    session: NodeId,
    timeline: Timeline,
    expires: Instant,
}

struct State {
    node: NodeId,
    session: NodeId,
    xform: GhostXForm,
    timeline: Timeline,
    peers: HashMap<NodeId, Peer>,
    /// Session -> (dernière tentative de mesure, réussie ?).
    measured: HashMap<NodeId, (Instant, bool)>,
    remote_changes: u64,
}

impl State {
    fn payload(&self, mep: SocketAddrV4) -> Payload {
        Payload {
            tmln: Some(self.timeline),
            sess: Some(self.session),
            mep4: Some(mep),
            ..Default::default()
        }
    }

    /// Un pair s'annonce. Retourne (timeline changée, mep à mesurer).
    fn saw_peer(
        &mut self,
        node: NodeId,
        sess: NodeId,
        tl: Timeline,
        mep: Option<SocketAddrV4>,
        ttl: u8,
        now: Instant,
    ) -> (bool, Option<SocketAddrV4>) {
        let expires = now + Duration::from_secs(ttl.into());
        self.peers.insert(
            node,
            Peer {
                session: sess,
                timeline: tl,
                expires,
            },
        );
        if sess == self.session {
            let newer = tl.beat_origin > self.timeline.beat_origin;
            if newer {
                self.timeline = tl;
                self.remote_changes += 1;
            }
            return (newer, None);
        }
        let due = match self.measured.get(&sess) {
            None => true,
            Some(&(t, ok)) => now.duration_since(t) > Duration::from_secs(if ok { 30 } else { 5 }),
        };
        match mep {
            Some(m) if due => {
                self.measured.insert(sess, (now, false));
                (false, Some(m))
            }
            _ => (false, None),
        }
    }

    /// Mesure réussie de la session `sess` ; bascule éventuelle. Retourne vrai si on a basculé.
    fn measured_ok(&mut self, sess: NodeId, xf: GhostXForm, host: i64, now: Instant) -> bool {
        self.measured.insert(sess, (now, true));
        if sess == self.session {
            return false;
        }
        let diff = xf
            .host_to_ghost(host)
            .saturating_sub(self.xform.host_to_ghost(host));
        if !should_switch(diff, &sess, &self.session) {
            return false;
        }
        let best = self
            .peers
            .values()
            .filter(|p| p.session == sess && p.expires > now)
            .map(|p| p.timeline)
            .max_by_key(|t| t.beat_origin);
        let Some(tl) = best else { return false };
        self.session = sess;
        self.xform = xf;
        self.timeline = tl;
        self.remote_changes += 1;
        true
    }
}

struct Shared {
    state: Mutex<State>,
    now_us: Arc<dyn Fn() -> i64 + Send + Sync>,
    stop: AtomicBool,
    wake: Sender<()>,
    ip: Ipv4Addr,
    mep: SocketAddrV4,
    mcast: UdpSocket,
    uni: UdpSocket,
    meas: UdpSocket,
}

impl Shared {
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn now(&self) -> i64 {
        (self.now_us)()
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// Boucle de réception générique (timeout de lecture 100 ms -> arrêt propre).
fn recv_loop(sh: &Shared, sock: &UdpSocket, mut f: impl FnMut(&[u8], SocketAddr)) {
    let mut buf = [0u8; MAX_MSG];
    while !sh.stopped() {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => f(&buf[..n], src),
            Err(e) if is_timeout(&e) || e.kind() == io::ErrorKind::ConnectionReset => {}
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn handle_disc(sh: &Arc<Shared>, b: &[u8], src: SocketAddr) {
    let Some(m) = decode_disc(b) else { return };
    let mut reply = None;
    let (changed, to_measure) = {
        let mut st = sh.st();
        if m.node == st.node {
            return;
        }
        if m.kind == BYEBYE {
            st.peers.remove(&m.node);
            return;
        }
        if m.kind == ALIVE {
            reply = Some(encode_disc(RESPONSE, TTL, &st.node, &st.payload(sh.mep)));
        }
        let (Some(tl), Some(sess)) = (m.payload.tmln, m.payload.sess) else {
            return;
        };
        // mep4 non spécifié : on prend l'IP source.
        let mep = m.payload.mep4.map(|a| match src {
            SocketAddr::V4(s) if a.ip().is_unspecified() => SocketAddrV4::new(*s.ip(), a.port()),
            _ => a,
        });
        let (c, t) = st.saw_peer(m.node, sess, tl, mep, m.ttl, Instant::now());
        (c, t.map(|t| (sess, t)))
    };
    if let Some(r) = reply {
        let _ = sh.uni.send_to(&r, src);
    }
    if changed {
        let _ = sh.wake.send(());
    }
    if let Some((sess, target)) = to_measure {
        let sh = Arc::clone(sh);
        let _ = thread::Builder::new()
            .name("link-measure".into())
            .spawn(move || {
                let res = measure(&sh, target, sess);
                let mut st = sh.st();
                if let Some(xf) = res
                    && st.measured_ok(sess, xf, sh.now(), Instant::now())
                {
                    drop(st);
                    let _ = sh.wake.send(());
                }
            });
    }
}

/// Client de mesure : échange de PING/PONG avec `target` jusqu'à > 20 points.
fn measure(sh: &Shared, target: SocketAddrV4, session: NodeId) -> Option<GhostXForm> {
    let sock = UdpSocket::bind((sh.ip, 0)).ok()?;
    sock.set_read_timeout(Some(Duration::from_millis(50)))
        .ok()?;
    let ping = |ht: i64, pgt: Option<i64>| {
        encode_link(
            PING,
            &Payload {
                ht: Some(ht),
                pgt,
                ..Default::default()
            },
        )
    };
    let _ = sock.send_to(&ping(sh.now(), None), target);
    let (mut data, mut fails, mut buf) = (Vec::with_capacity(32), 0, [0u8; MAX_MSG]);
    while !sh.stopped() {
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                let host = sh.now();
                let Some((PONG, p)) = decode_link(&buf[..n]) else {
                    continue;
                };
                if p.sess != Some(session) {
                    return None;
                }
                let (Some(gt), Some(ht)) = (p.gt, p.ht) else {
                    continue;
                };
                let (a, b) = sample_points(host, ht, gt, p.pgt.unwrap_or(0));
                data.push(a);
                data.extend(b);
                if data.len() > 20 {
                    return Some(GhostXForm {
                        slope: 1.0,
                        intercept: median(&mut data)?.round() as i64,
                    });
                }
                fails = 0;
                let _ = sock.send_to(&ping(host, Some(gt)), target);
            }
            Err(_) => {
                fails += 1;
                if fails >= 5 {
                    return None;
                }
                let _ = sock.send_to(&ping(sh.now(), None), target);
            }
        }
    }
    None
}

fn respond_ping(sh: &Shared, b: &[u8], src: SocketAddr) {
    let Some((PING, p)) = decode_link(b) else {
        return;
    };
    if b.len() - 9 > 40 {
        return;
    }
    let (sess, xf) = {
        let st = sh.st();
        (st.session, st.xform)
    };
    let pong = Payload {
        sess: Some(sess),
        gt: Some(xf.host_to_ghost(sh.now())),
        ht: p.ht,
        pgt: p.pgt,
        ..Default::default()
    };
    let _ = sh.meas.send_to(&encode_link(PONG, &pong), src);
}

/// Envoi périodique des ALIVE (et immédiat sur réveil, espacé d'au moins 50 ms) + expiration des pairs.
fn send_loop(sh: &Shared, rx: mpsc::Receiver<()>) {
    let group = SocketAddr::from((MCAST, PORT));
    let mut last: Option<Instant> = None;
    while !sh.stopped() {
        let wait = last.map_or(Duration::ZERO, |l| ALIVE_PERIOD.saturating_sub(l.elapsed()));
        match rx.recv_timeout(wait) {
            Ok(()) => {
                if let Some(l) = last {
                    thread::sleep(MIN_SPACING.saturating_sub(l.elapsed()));
                }
                while rx.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if sh.stopped() {
            break;
        }
        let msg = {
            let mut st = sh.st();
            let now = Instant::now();
            st.peers.retain(|_, p| p.expires > now);
            encode_disc(ALIVE, TTL, &st.node, &st.payload(sh.mep))
        };
        let _ = sh.uni.send_to(&msg, group);
        last = Some(Instant::now());
    }
}

/// Identifiant aléatoire : 8 caractères alphanumériques ASCII.
fn random_node_id() -> NodeId {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let mut x = h.finish() | 1;
    const ALNUM: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    std::array::from_fn(|_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        ALNUM[(x % ALNUM.len() as u64) as usize]
    })
}

/// IP de l'interface par défaut (repli : 127.0.0.1).
fn local_ip() -> Ipv4Addr {
    let targets = [
        SocketAddr::from((MCAST, PORT)),
        SocketAddr::from(([8, 8, 8, 8], 53)),
    ];
    for dst in targets {
        if let Ok(s) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            && s.connect(dst).is_ok()
            && let Ok(SocketAddr::V4(a)) = s.local_addr()
            && !a.ip().is_unspecified()
        {
            return *a.ip();
        }
    }
    Ipv4Addr::LOCALHOST
}

// ---------------------------------------------------------------- API publique

/// Pair Ableton Link (threads de fond + état partagé).
pub struct Link {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Link {
    /// Démarre un pair Link. `now_us` = horloge locale monotone en microsecondes (fournie par l'appelant).
    /// Fonde sa propre session avec ce tempo, calée pour que `beat_at(now_us()) == beat_now`.
    pub fn start(
        now_us: Arc<dyn Fn() -> i64 + Send + Sync>,
        bpm: f64,
        beat_now: f64,
    ) -> io::Result<Link> {
        let ip = local_ip();
        let mc = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        mc.set_reuse_address(true)?;
        #[cfg(all(
            unix,
            not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
        ))]
        mc.set_reuse_port(true)?;
        mc.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
        mc.join_multicast_v4(&MCAST, &ip)
            .or_else(|_| mc.join_multicast_v4(&MCAST, &Ipv4Addr::UNSPECIFIED))?;
        let mcast = UdpSocket::from(mc);
        mcast.set_multicast_loop_v4(true)?; // Windows : s'applique côté réception
        let uni = UdpSocket::bind((ip, 0))?;
        uni.set_multicast_loop_v4(true)?;
        uni.set_multicast_ttl_v4(1)?;
        SockRef::from(&uni).set_multicast_if_v4(&ip)?;
        let meas = UdpSocket::bind((ip, 0))?;
        for s in [&mcast, &uni, &meas] {
            s.set_read_timeout(Some(READ_TIMEOUT))?;
        }
        let SocketAddr::V4(mep) = meas.local_addr()? else {
            return Err(io::Error::other("adresse de mesure non IPv4"));
        };
        let node = random_node_id();
        let (xform, timeline) = found(bpm, beat_now, now_us());
        let state = State {
            node,
            session: node,
            xform,
            timeline,
            peers: HashMap::new(),
            measured: HashMap::new(),
            remote_changes: 0,
        };
        let (wake, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            now_us,
            stop: AtomicBool::new(false),
            wake,
            ip,
            mep,
            mcast,
            uni,
            meas,
        });
        // Construit tôt : en cas d'échec d'un spawn, Drop arrête les threads déjà lancés.
        let mut link = Link {
            shared,
            threads: Vec::with_capacity(4),
        };
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            thread::Builder::new().name(name.into()).spawn(f)
        };
        let sh = Arc::clone(&link.shared);
        link.threads
            .push(spawn("link-send", Box::new(move || send_loop(&sh, rx)))?);
        let sh = Arc::clone(&link.shared);
        link.threads.push(spawn(
            "link-mcast",
            Box::new(move || recv_loop(&sh, &sh.mcast, |b, s| handle_disc(&sh, b, s))),
        )?);
        let sh = Arc::clone(&link.shared);
        link.threads.push(spawn(
            "link-uni",
            Box::new(move || recv_loop(&sh, &sh.uni, |b, s| handle_disc(&sh, b, s))),
        )?);
        let sh = Arc::clone(&link.shared);
        link.threads.push(spawn(
            "link-ping",
            Box::new(move || recv_loop(&sh, &sh.meas, |b, s| respond_ping(&sh, b, s))),
        )?);
        Ok(link)
    }

    /// Nombre de pairs vivants dans notre session.
    pub fn peers(&self) -> usize {
        let st = self.shared.st();
        let now = Instant::now();
        st.peers
            .values()
            .filter(|p| p.session == st.session && p.expires > now)
            .count()
    }

    /// Tempo (bpm) de la timeline courante.
    pub fn tempo(&self) -> f64 {
        self.shared.st().timeline.bpm()
    }

    /// Battements de la session à l'instant local `host_us`.
    pub fn beat_at(&self, host_us: i64) -> f64 {
        let st = self.shared.st();
        st.timeline.beats(st.xform.host_to_ghost(host_us))
    }

    /// Changement de tempo local à l'instant `host_us` : continuité des battements, diffusé tout de suite.
    pub fn set_tempo(&self, bpm: f64, host_us: i64) {
        {
            let mut st = self.shared.st();
            let g = st.xform.host_to_ghost(host_us);
            st.timeline = st.timeline.retempo(bpm, g);
        }
        let _ = self.shared.wake.send(());
    }

    /// Incrémenté à chaque changement de timeline venu du réseau.
    pub fn remote_changes(&self) -> u64 {
        self.shared.st().remote_changes
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        let _ = self.shared.wake.send(());
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        let node = self.shared.st().node;
        let bye = encode_disc(BYEBYE, 0, &node, &Payload::default());
        let _ = self
            .shared
            .uni
            .send_to(&bye, SocketAddr::from((MCAST, PORT)));
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn full_payload() -> Payload {
        Payload {
            tmln: Some(Timeline {
                tempo_us: 500_000,
                beat_origin: -3_250_000,
                time_origin: 123_456_789,
            }),
            sess: Some(*b"Abc123Xy"),
            mep4: Some(SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 7), 54321)),
            ..Default::default()
        }
    }

    #[test]
    fn disc_roundtrip() {
        let p = full_payload();
        let b = encode_disc(ALIVE, TTL, b"node0001", &p);
        assert_eq!(&b[..8], DISC_HDR);
        assert_eq!(b.len(), 20 + (8 + 24) + (8 + 8) + (8 + 6));
        let m = decode_disc(&b).unwrap();
        assert_eq!(
            m,
            DiscMsg {
                kind: ALIVE,
                ttl: TTL,
                node: *b"node0001",
                payload: p
            }
        );
        let bye = encode_disc(BYEBYE, 0, b"node0001", &Payload::default());
        assert_eq!(decode_disc(&bye).unwrap().payload, Payload::default());
    }

    #[test]
    fn link_roundtrip() {
        let p = Payload {
            sess: Some(*b"ssssssss"),
            ht: Some(-5),
            gt: Some(i64::MAX),
            pgt: Some(1),
            ..Default::default()
        };
        assert_eq!(decode_link(&encode_link(PONG, &p)), Some((PONG, p)));
    }

    #[test]
    fn truncated_and_garbage() {
        let b = encode_disc(RESPONSE, TTL, b"node0001", &full_payload());
        let ends = [20, 20 + 32, 20 + 48, b.len()]; // fins d'entrées
        for n in 0..b.len() {
            assert_eq!(decode_disc(&b[..n]).is_some(), ends.contains(&n), "n={n}");
        }
        let mut bad = b.clone();
        bad[0] = b'X';
        assert!(decode_disc(&bad).is_none());
        // Taille énorme annoncée.
        let mut huge = encode_disc(ALIVE, TTL, b"node0001", &Payload::default());
        huge.extend_from_slice(&K_TMLN.to_be_bytes());
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode_disc(&huge).is_none());
        // Bruit pseudo-aléatoire derrière un en-tête valide : aucun panic.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..20_000 {
            let mut m = b[..20].to_vec();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            for i in 0..(x % 80) {
                m.push((x >> (i % 56)) as u8);
            }
            let _ = decode_disc(&m);
            let _ = decode_link(&m);
        }
    }

    #[test]
    fn unknown_keys_skipped() {
        let mut b = encode_disc(ALIVE, TTL, b"node0001", &Payload::default());
        put(&mut b, fourcc(b"stst"), &[1; 17]);
        put(&mut b, fourcc(b"zzzz"), &[]);
        put(&mut b, K_SESS, &[0; 3]); // taille inattendue : ignorée
        full_payload().encode(&mut b);
        assert_eq!(decode_disc(&b).unwrap().payload, full_payload());
        // Tempo nul : timeline ignorée.
        let mut z = encode_disc(ALIVE, TTL, b"node0001", &Payload::default());
        put(&mut z, K_TMLN, &[0; 24]);
        assert_eq!(decode_disc(&z).unwrap().payload.tmln, None);
    }

    #[test]
    fn timeline_math() {
        let host0 = 987_654_321;
        let (xf, tl) = found(120.0, 3.5, host0);
        assert_eq!(xf.host_to_ghost(host0), 0);
        assert!((tl.beats(xf.host_to_ghost(host0)) - 3.5).abs() < 1e-9);
        assert!((tl.beats(xf.host_to_ghost(host0 + 1_000_000)) - 5.5).abs() < 1e-9);
        // Continuité au changement de tempo.
        let h = host0 + 1_234_567;
        let g = xf.host_to_ghost(h);
        let t2 = tl.retempo(90.0, g);
        assert!((t2.beats(g) - tl.beats(g)).abs() < 1e-6);
        assert!(t2.beat_origin > tl.beat_origin);
        assert!((t2.bpm() - 90.0).abs() < 1e-3);
        assert!((t2.beats(g + 2_000_000) - t2.beats(g) - 3.0).abs() < 1e-5);
        assert_eq!(tempo_us(f64::NAN), 500_000);
        assert_eq!(tempo_us(0.0), 3_000_000);
    }

    #[test]
    fn measurement_math() {
        // Offset réel 1000 µs, trajet symétrique de 40 µs.
        let (ht, host) = (10_000, 10_080);
        let gt = 10_040 + 1000;
        let (a, b) = sample_points(host, ht, gt, 0);
        assert_eq!(a, 1000.0);
        assert_eq!(b, None);
        let pgt = (ht - 40) + 1000; // ghost du pong précédent, reçu 40 µs avant `ht`
        assert_eq!(sample_points(host, ht, gt, pgt).1, Some(1000.0));
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(&mut []), None);
    }

    #[test]
    fn session_switch_decision() {
        let (lo, hi) = (b"AAAAAAAA", b"BBBBBBBB");
        assert!(should_switch(600_000, hi, lo)); // plus ancienne : on y va
        assert!(!should_switch(-600_000, lo, hi)); // plus jeune : on reste
        assert!(should_switch(100_000, lo, hi)); // égalité, id plus petit
        assert!(!should_switch(-100_000, hi, lo));
        assert!(!should_switch(i64::MIN, lo, hi));
    }

    fn state(node: &NodeId) -> State {
        let (xform, timeline) = found(120.0, 0.0, 1_000_000);
        State {
            node: *node,
            session: *node,
            xform,
            timeline,
            peers: HashMap::new(),
            measured: HashMap::new(),
            remote_changes: 0,
        }
    }

    #[test]
    fn state_rules() {
        let now = Instant::now();
        let mut st = state(b"BBBBBBBB");
        let mep = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
        // Même session, beat_origin plus grand : adopté.
        let mine = Timeline {
            beat_origin: 7,
            ..st.timeline
        };
        assert_eq!(
            st.saw_peer(*b"peer0001", st.session, mine, Some(mep), 5, now),
            (true, None)
        );
        assert_eq!((st.timeline, st.remote_changes), (mine, 1));
        // Autre session : une seule mesure.
        let other = Timeline {
            tempo_us: 400_000,
            beat_origin: 1,
            time_origin: 0,
        };
        assert_eq!(
            st.saw_peer(*b"peer0002", *b"OOOOOOOO", other, Some(mep), 5, now)
                .1,
            Some(mep)
        );
        assert_eq!(
            st.saw_peer(*b"peer0002", *b"OOOOOOOO", other, Some(mep), 5, now)
                .1,
            None
        );
        // Session plus jeune : on reste.
        let host = 5_000_000;
        let younger = GhostXForm {
            slope: 1.0,
            intercept: st.xform.intercept - 2_000_000,
        };
        assert!(!st.measured_ok(*b"OOOOOOOO", younger, host, now));
        // Plus ancienne : on bascule et on prend sa timeline.
        let older = GhostXForm {
            slope: 1.0,
            intercept: st.xform.intercept + 2_000_000,
        };
        assert!(st.measured_ok(*b"OOOOOOOO", older, host, now));
        assert_eq!(
            (st.session, st.timeline, st.xform, st.remote_changes),
            (*b"OOOOOOOO", other, older, 2)
        );
    }

    fn clock(offset: i64) -> Arc<dyn Fn() -> i64 + Send + Sync> {
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let t0 = *T0.get_or_init(Instant::now);
        Arc::new(move || t0.elapsed().as_micros() as i64 + offset)
    }

    fn wait_for(secs: f64, mut f: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            if f() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        f()
    }

    fn phase_diff(a: f64, b: f64) -> f64 {
        let d = (a - b).rem_euclid(4.0);
        d.min(4.0 - d)
    }

    #[test]
    fn two_peers_over_multicast() {
        let _rt = crate::realtime_test(); // mesure du temps : seul face aux tests lourds
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Link>();
        let (ca, cb) = (clock(0), clock(12_345_678)); // horloges décalées
        let a = Link::start(ca.clone(), 120.0, 0.0).expect("start A");
        assert!(a.beat_at(ca()).abs() < 0.01);
        thread::sleep(Duration::from_millis(700));
        let b = Link::start(cb.clone(), 90.0, 1.7).expect("start B");
        assert!((b.beat_at(cb()) - 1.7).abs() < 0.01);
        let joined = wait_for(3.0, || {
            a.peers() >= 1 && b.peers() >= 1 && (b.tempo() - a.tempo()).abs() < 1e-6
        });
        if !joined && a.shared.st().peers.is_empty() && b.shared.st().peers.is_empty() {
            eprintln!("AVIS : multicast indisponible ici, test d'intégration Link ignoré");
            return;
        }
        assert!(
            joined,
            "B n'a pas rejoint A (tempo A={} B={})",
            a.tempo(),
            b.tempo()
        );
        assert!(b.remote_changes() >= 1);
        let d = phase_diff(a.beat_at(ca()), b.beat_at(cb()));
        assert!(d < 0.01, "déphasage {d}");
        b.set_tempo(140.0, cb());
        assert!(
            wait_for(2.0, || (a.tempo() - 140.0).abs() < 1e-3),
            "A tempo {}",
            a.tempo()
        );
        assert!(a.remote_changes() >= 1);
        let d = phase_diff(a.beat_at(ca()), b.beat_at(cb()));
        assert!(d < 0.01, "déphasage après set_tempo {d}");
        drop(b);
        assert!(wait_for(1.0, || a.peers() == 0), "BYEBYE non reçu");
    }
}
