//! Demandes du public : une page sur le réseau local où les invités proposent un morceau
//! et votent pour ceux des autres. Le DJ voit les demandes arriver dans la console.
//!
//! Garde-fous : réseau local seulement (pas d'ouverture vers Internet), corps de requête
//! limité à 1 Kio, texte limité à 80 caractères, une demande par appareil par minute, un vote
//! par appareil et par demande, 100 demandes au plus, 16 connexions à la fois. Les POST
//! exigent `Content-Type: application/json` : un autre site ouvert sur le téléphone d'un
//! invité ne peut pas en envoyer à sa place (le navigateur bloque sans pré-vérification CORS).
//! La page n'affiche le texte des invités qu'avec `textContent` (pas d'injection de HTML).

use crate::library::{Entry, fold};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PORT: u16 = 8091;
const MAX_TEXT: usize = 80;
const MAX_REQS: usize = 100;
const MAX_BODY: usize = 1024;
const MAX_HEAD: usize = 8 * 1024;
const MAX_CONN: usize = 16;
const COOLDOWN: Duration = Duration::from_secs(60);
/// Votes à partir desquels la console prévient.
const MILESTONES: &[u32] = &[3, 5, 10, 20, 50];

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u32,
    pub text: String,
    pub votes: u32,
    /// Heure de la demande (« 23:41:05 »).
    pub at: String,
    pub played: bool,
    /// Le fichier de la bibliothèque qui correspond (rempli par la console).
    pub found: Option<PathBuf>,
}

/// Ce que la console doit annoncer.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    New(u32),
    Votes(u32, u32),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Added(u32),
    Voted(u32),
    AlreadyVoted,
    TooSoon(u64),
    Full,
    Invalid,
    Unknown,
}

impl Outcome {
    fn reply(&self) -> (&'static str, String) {
        match self {
            Outcome::Added(_) => ("200 OK", "Demande envoyée au DJ !".into()),
            Outcome::Voted(_) => ("200 OK", "Vote compté !".into()),
            Outcome::AlreadyVoted => ("409 Conflict", "Tu as déjà voté pour celle-ci.".into()),
            Outcome::TooSoon(s) => ("429 Too Many Requests", format!("Une demande par minute : réessaie dans {s} s.")),
            Outcome::Full => ("503 Service Unavailable", "La liste est pleine pour ce soir.".into()),
            Outcome::Invalid => ("400 Bad Request", "Écris un titre ou un artiste (80 caractères au plus).".into()),
            Outcome::Unknown => ("404 Not Found", "Cette demande n'existe plus.".into()),
        }
    }
}

#[derive(Default)]
pub struct Board {
    pub reqs: Vec<Request>,
    next: u32,
    voters: HashSet<(IpAddr, u32)>,
    last_ask: HashMap<IpAddr, Instant>,
    /// Morceau qui joue (affiché en haut de la page).
    pub now: String,
    pub news: Vec<News>,
}

/// Texte d'un invité : sans caractères de contrôle, espaces resserrés, 80 caractères au plus.
pub fn clean(text: &str) -> Option<String> {
    let t: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_TEXT).collect();
    (t.chars().filter(|c| c.is_alphanumeric()).count() >= 2).then_some(t)
}

impl Board {
    pub fn ask(&mut self, ip: IpAddr, text: &str, now: Instant, clock: &str) -> Outcome {
        let Some(text) = clean(text) else { return Outcome::Invalid };
        // Déjà demandé : c'est un vote.
        if let Some(id) = self.reqs.iter().find(|r| !r.played && fold(&r.text) == fold(&text)).map(|r| r.id) {
            return self.vote(ip, id);
        }
        if let Some(t) = self.last_ask.get(&ip)
            && now.duration_since(*t) < COOLDOWN
        {
            return Outcome::TooSoon((COOLDOWN - now.duration_since(*t)).as_secs().max(1));
        }
        if self.reqs.len() >= MAX_REQS {
            return Outcome::Full;
        }
        self.next += 1;
        let id = self.next;
        self.reqs.push(Request { id, text, votes: 1, at: clock.to_string(), played: false, found: None });
        self.voters.insert((ip, id));
        self.last_ask.insert(ip, now);
        self.news.push(News::New(id));
        Outcome::Added(id)
    }

    pub fn vote(&mut self, ip: IpAddr, id: u32) -> Outcome {
        let Some(r) = self.reqs.iter_mut().find(|r| r.id == id) else { return Outcome::Unknown };
        if r.played || !self.voters.insert((ip, id)) {
            return Outcome::AlreadyVoted;
        }
        r.votes += 1;
        if MILESTONES.contains(&r.votes) {
            self.news.push(News::Votes(id, r.votes));
        }
        Outcome::Voted(r.votes)
    }

    pub fn get(&self, id: u32) -> Option<&Request> {
        self.reqs.iter().find(|r| r.id == id)
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let n = self.reqs.len();
        self.reqs.retain(|r| r.id != id);
        self.voters.retain(|v| v.1 != id);
        self.reqs.len() != n
    }

    pub fn clear(&mut self) {
        self.reqs.clear();
        self.voters.clear();
        self.news.clear();
    }

    /// Les plus demandées d'abord, celles déjà jouées à la fin.
    pub fn ranked(&self) -> Vec<&Request> {
        let mut v: Vec<&Request> = self.reqs.iter().collect();
        v.sort_by_key(|r| (r.played, std::cmp::Reverse(r.votes), r.id));
        v
    }

    /// Ce que voit la page (jamais de chemin de fichier).
    pub fn to_json(&self) -> Value {
        let list: Vec<Value> = self.ranked().iter().map(|r| json!({ "id": r.id, "text": r.text, "votes": r.votes, "played": r.played })).collect();
        json!({ "now": self.now, "list": list })
    }
}

/// Le morceau de la bibliothèque qui correspond le mieux à une demande libre
/// (« daft punk one more time ») : presque tous ses mots dans le nom ou le dossier.
pub fn find(text: &str, lib: &[Entry]) -> Option<usize> {
    let mut want = crate::spotify::words(text);
    want.sort();
    want.dedup();
    if want.is_empty() {
        return None;
    }
    let mut best: Option<(usize, f32)> = None;
    for (i, e) in lib.iter().enumerate() {
        let name = crate::spotify::words(&e.name);
        let folder = crate::spotify::words(&e.folder);
        let hit = want.iter().filter(|w| name.contains(w) || folder.contains(w)).count();
        let cov = hit as f32 / want.len() as f32;
        if cov < 0.75 || !want.iter().any(|w| name.contains(w)) {
            continue;
        }
        let extra = name.iter().filter(|w| !want.contains(w)).count() as f32 / name.len().max(1) as f32;
        let s = cov - 0.2 * extra;
        if best.is_none_or(|(_, b)| s > b) {
            best = Some((i, s));
        }
    }
    best.map(|(i, _)| i)
}

pub struct Server {
    pub addr: SocketAddr,
    pub board: Arc<Mutex<Board>>,
    stop: Arc<AtomicBool>,
}

impl Server {
    /// Écoute sur le réseau local (`lan`) ou sur ce PC seul (tests), au port donné ou au suivant libre.
    pub fn start(lan: bool, port: u16) -> Result<Server, String> {
        let ip = std::net::Ipv4Addr::from(if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] });
        let listener = (port..port.saturating_add(10))
            .find_map(|p| TcpListener::bind((ip, p)).ok())
            .ok_or_else(|| format!("ports {port} à {} occupés", port.saturating_add(9)))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let board = Arc::new(Mutex::new(Board::default()));
        let (b, sp) = (board.clone(), stop.clone());
        let busy = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            while !sp.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, peer)) => {
                        // Trop de connexions ouvertes : on refuse plutôt que d'empiler.
                        if busy.load(Ordering::Relaxed) >= MAX_CONN {
                            continue;
                        }
                        busy.fetch_add(1, Ordering::Relaxed);
                        let (b, busy) = (b.clone(), busy.clone());
                        std::thread::spawn(move || {
                            serve(s, peer.ip(), &b);
                            busy.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });
        Ok(Server { addr, board, stop })
    }

    pub fn url(&self) -> String {
        let host = if self.addr.ip().is_loopback() { "127.0.0.1".into() } else { crate::now::lan_ip().unwrap_or_else(|| "IP-DE-CE-PC".into()) };
        format!("http://{host}:{}/", self.addr.port())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Le QR code d'une adresse, en caractères (deux lignes de modules par ligne de texte),
/// clair sur fond sombre comme le terminal : les lecteurs des téléphones le lisent aussi.
pub fn qr(url: &str) -> Option<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(url.as_bytes()).ok()?;
    Some(code.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).quiet_zone(true).build())
}

/// Une requête HTTP lue avec ses limites : méthode, chemin, type de contenu, corps.
fn read_request(s: &TcpStream) -> Option<(String, String, String, Vec<u8>)> {
    let mut r = BufReader::new(s.take((MAX_HEAD + MAX_BODY) as u64));
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.split('?').next()?.to_string();
    let (mut len, mut ctype, mut head) = (0usize, String::new(), line.len());
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).ok()? == 0 {
            break;
        }
        head += h.len();
        if head > MAX_HEAD {
            return None;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse().ok()?,
                "content-type" => ctype = v.trim().to_ascii_lowercase(),
                _ => {}
            }
        }
    }
    if len > MAX_BODY {
        return None;
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).ok()?;
    Some((method, path, ctype, body))
}

fn serve(mut s: TcpStream, ip: IpAddr, board: &Mutex<Board>) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    let (status, ctype, body) = match read_request(&s) {
        None => ("400 Bad Request", "text/plain; charset=utf-8", "requête refusée".to_string()),
        Some((m, path, ct, body)) => match (m.as_str(), path.as_str()) {
            ("GET", "/" | "/index.html") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
            ("GET", "/demandes.json") => ("200 OK", "application/json; charset=utf-8", board.lock().map(|b| b.to_json().to_string()).unwrap_or_default()),
            ("POST", "/ask" | "/vote") if !ct.starts_with("application/json") => ("415 Unsupported Media Type", "text/plain; charset=utf-8", "JSON attendu".into()),
            ("POST", p @ ("/ask" | "/vote")) => {
                let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let out = match board.lock() {
                    Ok(mut b) if p == "/ask" => match v["text"].as_str() {
                        Some(t) => b.ask(ip, t, Instant::now(), &crate::session::clock_now()),
                        None => Outcome::Invalid,
                    },
                    Ok(mut b) => match v["id"].as_u64() {
                        Some(id) => b.vote(ip, id as u32),
                        None => Outcome::Invalid,
                    },
                    Err(_) => Outcome::Full,
                };
                let (st, msg) = out.reply();
                (st, "application/json; charset=utf-8", json!({ "ok": st.starts_with("200"), "msg": msg }).to_string())
            }
            _ => ("404 Not Found", "text/plain; charset=utf-8", "introuvable".into()),
        },
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // Ce que le client a envoyé en trop (corps refusé) : lu et jeté, pour que la réponse lui parvienne.
    let _ = s.shutdown(std::net::Shutdown::Write);
    let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = std::io::copy(&mut (&s).take(64 * 1024), &mut std::io::sink());
}

const PAGE: &str = r#"<!DOCTYPE html>
<html lang="fr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Demande un morceau</title>
<style>
  body { margin: 0; background: #111; color: #eee; font-family: system-ui, "Segoe UI", sans-serif; }
  main { max-width: 520px; margin: auto; padding: 18px; }
  h1 { font-size: 22px; margin: 6px 0 4px; }
  #now { opacity: .7; font-size: 14px; min-height: 1.2em; }
  form { display: flex; gap: 8px; margin: 16px 0 6px; }
  input { flex: 1; font-size: 17px; padding: 10px; border-radius: 10px; border: 1px solid #444; background: #1c1c1c; color: #fff; }
  button { font-size: 16px; padding: 10px 14px; border-radius: 10px; border: 0; background: #d0306f; color: #fff; }
  #msg { min-height: 1.3em; font-size: 14px; color: #f6a; }
  ul { list-style: none; padding: 0; }
  li { display: flex; align-items: center; gap: 10px; padding: 10px 0; border-bottom: 1px solid #262626; }
  li .t { flex: 1; overflow-wrap: anywhere; }
  li.played .t { opacity: .45; text-decoration: line-through; }
  li button { background: #2a2a2a; min-width: 64px; }
  li button.done { background: #3a1a28; }
</style></head>
<body><main>
<h1>🎧 Demande un morceau</h1>
<div id="now"></div>
<form id="f"><input id="q" maxlength="80" placeholder="Artiste – titre" autocomplete="off"><button>Envoyer</button></form>
<div id="msg"></div>
<ul id="list"></ul>
</main>
<script>
  const voted = new Set(JSON.parse(localStorage.getItem('voted') || '[]'));
  const save = () => localStorage.setItem('voted', JSON.stringify([...voted]));
  const msg = t => { document.getElementById('msg').textContent = t; };
  async function post(path, data) {
    try {
      const r = await fetch(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data) });
      const j = await r.json();
      msg(j.msg);
      return j.ok;
    } catch (e) { msg('Pas de réponse : réessaie.'); return false; }
  }
  async function vote(id) {
    if (await post('vote', { id })) { voted.add(id); save(); }
    refresh();
  }
  async function refresh() {
    try {
      const s = await (await fetch('demandes.json', { cache: 'no-store' })).json();
      document.getElementById('now').textContent = s.now ? '♪ en ce moment : ' + s.now : '';
      const ul = document.getElementById('list');
      ul.replaceChildren(...s.list.map(r => {
        const li = document.createElement('li');
        if (r.played) li.className = 'played';
        const t = document.createElement('span');
        t.className = 't';
        t.textContent = r.text + (r.played ? ' — joué !' : '');
        const b = document.createElement('button');
        b.textContent = '♥ ' + r.votes;
        if (voted.has(r.id)) b.className = 'done';
        b.disabled = r.played || voted.has(r.id);
        b.onclick = () => vote(r.id);
        li.append(t, b);
        return li;
      }));
    } catch (e) { /* DJ hors ligne : on réessaie */ }
  }
  document.getElementById('f').onsubmit = async ev => {
    ev.preventDefault();
    const q = document.getElementById('q');
    if (await post('ask', { text: q.value })) q.value = '';
    refresh();
  };
  refresh(); setInterval(refresh, 4000);
</script></body></html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([192, 168, 1, n])
    }

    #[test]
    fn demandes_votes_et_limites() {
        let mut b = Board::default();
        let t0 = Instant::now();
        assert_eq!(b.ask(ip(1), "  Daft Punk \n- One More Time\u{7} ", t0, "23:00:00"), Outcome::Added(1));
        assert_eq!(b.reqs[0].text, "Daft Punk - One More Time");
        assert_eq!(b.ask(ip(1), "Strobe", t0 + Duration::from_secs(10), "23:00:10"), Outcome::TooSoon(50));
        // La même demande (casse, accents) : un vote, pas un doublon.
        assert_eq!(b.ask(ip(2), "daft punk - one more time", t0, "23:00:11"), Outcome::Voted(2));
        assert_eq!(b.vote(ip(2), 1), Outcome::AlreadyVoted);
        assert_eq!(b.vote(ip(1), 1), Outcome::AlreadyVoted, "l'auteur a déjà voté");
        assert_eq!(b.vote(ip(3), 1), Outcome::Voted(3));
        assert_eq!(b.vote(ip(3), 9), Outcome::Unknown);
        assert_eq!(b.ask(ip(4), "!!", t0, "23:01:00"), Outcome::Invalid);
        assert_eq!(b.ask(ip(4), &"a".repeat(300), t0, "23:01:00"), Outcome::Added(2));
        assert_eq!(b.get(2).unwrap().text.chars().count(), 80);
        assert_eq!(b.news, [News::New(1), News::Votes(1, 3), News::New(2)]);
        // Classement : votes, puis ancienneté ; jouées à la fin.
        assert_eq!(b.ranked().iter().map(|r| r.id).collect::<Vec<_>>(), [1, 2]);
        b.reqs[0].played = true;
        assert_eq!(b.ranked().iter().map(|r| r.id).collect::<Vec<_>>(), [2, 1]);
        let j = b.to_json();
        assert_eq!(j["list"][1]["played"], true);
        assert!(j["list"][0].get("found").is_none(), "pas de chemin de fichier sur la page");
        assert!(b.remove(2) && !b.remove(2));
        for i in 0..MAX_REQS as u8 {
            b.ask(IpAddr::from([10, 0, 0, i]), &format!("morceau {i}"), t0, "23:02:00");
        }
        assert_eq!(b.ask(ip(9), "encore un", t0, "23:03:00"), Outcome::Full);
    }

    #[test]
    fn trouve_dans_la_bibliotheque() {
        let root = std::path::Path::new("/m");
        let lib: Vec<Entry> = ["Daft Punk/One More Time.mp3", "Daft Punk/One More Time (Remix).mp3", "Deadmau5 - Strobe.mp3", "Other/Time.mp3"]
            .iter()
            .map(|p| Entry::new(root, root.join(p)))
            .collect();
        assert_eq!(find("daft punk one more time", &lib), Some(0));
        assert_eq!(find("Strobe", &lib), Some(2));
        assert_eq!(find("deadmau5", &lib), Some(2));
        assert_eq!(find("Céline Dion", &lib), None);
    }

    #[test]
    fn page_et_api() {
        let srv = Server::start(false, 18_091).unwrap();
        let send = |req: String| {
            let mut s = TcpStream::connect(srv.addr).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let post = |path: &str, ct: &str, body: &str| send(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: {ct}\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
        assert!(send("GET / HTTP/1.1\r\n\r\n".into()).contains("Demande un morceau"));
        assert!(post("/ask", "text/plain", r#"{"text":"Strobe"}"#).starts_with("HTTP/1.1 415"), "formulaire d'un autre site refusé");
        let r = post("/ask", "application/json", r#"{"text":"Strobe"}"#);
        assert!(r.starts_with("HTTP/1.1 200") && r.contains("Demande envoy"), "{r}");
        assert!(post("/vote", "application/json", r#"{"id":1}"#).starts_with("HTTP/1.1 409"), "l'auteur a déjà voté");
        let big = format!(r#"{{"text":"{}"}}"#, "x".repeat(2000));
        assert!(post("/ask", "application/json", &big).starts_with("HTTP/1.1 400"));
        let j = send("GET /demandes.json HTTP/1.1\r\n\r\n".into());
        assert!(j.contains("\"text\":\"Strobe\"") && j.contains("Content-Security-Policy"));
        assert_eq!(srv.board.lock().unwrap().news, [News::New(1)]);
        assert!(qr(&srv.url()).is_some_and(|q| q.lines().count() > 10));
    }
}
