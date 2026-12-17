//! Synchro MIDI clock (24 impulsions par noire).
//!
//! - **Sortie** (`--midi-out`) : Platine est maître, il envoie Start/Stop et l'horloge
//!   calée sur ce qui sort réellement des haut-parleurs.
//! - **Entrée** (`--midi-in`) : Platine suit une machine externe (tempo, Start/Stop/Continue,
//!   position) et corrige sa phase à chaque temps pour ne jamais dériver.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use midir::{MidiInput, MidiInputConnection, MidiOutput};

use crate::engine::{Cmd, Shared};

const PPQN: f64 = 24.0;
const TICKS_PER_BAR: f64 = PPQN * 4.0;

pub fn list() -> Result<(), String> {
    let mi = MidiInput::new("platine").map_err(|e| e.to_string())?;
    let mo = MidiOutput::new("platine").map_err(|e| e.to_string())?;
    println!("Entrées MIDI (--midi-in) :");
    for (i, p) in mi.ports().iter().enumerate() {
        println!("  {i}: {}", mi.port_name(p).unwrap_or_default());
    }
    println!("Sorties MIDI (--midi-out) :");
    for (i, p) in mo.ports().iter().enumerate() {
        println!("  {i}: {}", mo.port_name(p).unwrap_or_default());
    }
    Ok(())
}

/// Trouve un port par numéro ou par morceau de nom (sans tenir compte de la casse).
fn find(names: &[String], spec: &str) -> Result<usize, String> {
    if let Ok(i) = spec.parse::<usize>() {
        return if i < names.len() { Ok(i) } else { Err(format!("port MIDI {i} introuvable (voir `platine midi`)")) };
    }
    let s = spec.to_lowercase();
    names
        .iter()
        .position(|n| n.to_lowercase().contains(&s))
        .ok_or_else(|| format!("aucun port MIDI ne contient '{spec}' (voir `platine midi`)"))
}

// ─── Sortie : Platine maître ────────────────────────────────────────────────

pub struct ClockOut {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub name: String,
}

impl Drop for ClockOut {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn clock_out(spec: &str, shared: Arc<Shared>, offset_ms: f64) -> Result<ClockOut, String> {
    let mo = MidiOutput::new("platine").map_err(|e| e.to_string())?;
    let ports = mo.ports();
    let names: Vec<String> = ports.iter().map(|p| mo.port_name(p).unwrap_or_default()).collect();
    let i = find(&names, spec)?;
    let mut conn = mo.connect(&ports[i], "platine-clock").map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let thread = thread::Builder::new()
        .name("midi-clock".into())
        .spawn(move || {
            clock_loop(&shared, offset_ms, &stop2, |b| {
                let _ = conn.send(&[b]);
            });
            let _ = conn.send(&[0xFC]);
        })
        .map_err(|e| e.to_string())?;
    Ok(ClockOut { stop, thread: Some(thread), name: names[i].clone() })
}

/// Ouvre un port de sortie (retour des LED vers le contrôleur).
pub fn open_output(spec: &str) -> Result<(midir::MidiOutputConnection, String), String> {
    let mo = MidiOutput::new("platine").map_err(|e| e.to_string())?;
    let ports = mo.ports();
    let names: Vec<String> = ports.iter().map(|p| mo.port_name(p).unwrap_or_default()).collect();
    let i = find(&names, spec)?;
    let conn = mo.connect(&ports[i], "platine-led").map_err(|e| e.to_string())?;
    Ok((conn, names[i].clone()))
}

/// Boucle de l'horloge sortante : suit la position *audible* du moteur.
fn clock_loop(shared: &Shared, offset_ms: f64, stop: &AtomicBool, mut send: impl FnMut(u8)) {
    let mut sched = TickScheduler::default();
    sched.reset();
    let mut starts = shared.starts.load(SeqCst);
    let mut was_running = false;
    while !stop.load(SeqCst) {
        let running = shared.running.load(SeqCst);
        let s = shared.starts.load(SeqCst);
        if s != starts {
            starts = s;
            sched.reset();
            send(0xFA); // Start
        } else if running && !was_running {
            send(if sched.sent < 0 { 0xFA } else { 0xFB }); // Start / Continue
        } else if !running && was_running {
            send(0xFC); // Stop
        }
        was_running = running;
        if running {
            // Le bloc calculé maintenant sera entendu une période audio plus tard.
            let latency = shared.block.load(SeqCst) as f64 / shared.sr.load(SeqCst).max(1) as f64 + offset_ms / 1000.0;
            let (p, t) = shared.pos_snapshot();
            let dt = shared.now_ns().saturating_sub(t) as f64 * 1e-9 - latency;
            let audible = p + dt * shared.bpm() as f64 / 240.0;
            for _ in 0..sched.due(audible) {
                send(0xF8);
            }
        }
        thread::sleep(Duration::from_micros(500));
    }
}

/// Combien d'impulsions envoyer pour atteindre la position `pos` (en mesures).
#[derive(Default)]
struct TickScheduler {
    /// Dernière impulsion envoyée (-1 = aucune depuis le départ).
    sent: i64,
    init: bool,
}

impl TickScheduler {
    fn reset(&mut self) {
        self.sent = -1;
        self.init = true;
    }
    fn due(&mut self, pos: f64) -> u32 {
        if !self.init {
            self.reset();
        }
        if pos < 0.0 {
            return 0;
        }
        let target = (pos * TICKS_PER_BAR).floor() as i64;
        if target <= self.sent {
            return 0;
        }
        let n = target - self.sent;
        self.sent = target;
        // Après un gros saut (seek, réveil tardif) : pas de rafale, on se recale.
        if n > 4 { 1 } else { n as u32 }
    }
}

// ─── Entrée : Platine esclave ───────────────────────────────────────────────

#[derive(Debug, PartialEq)]
pub enum Action {
    Bpm(f32),
    Start,
    Stop,
    Continue,
    /// Position attendue (en mesures) au moment du message.
    Phase(f64),
    Seek(f64),
}

/// Déduit tempo et position d'un flux d'horloge MIDI.
pub struct ClockFollower {
    last_us: Option<u64>,
    intervals: VecDeque<f64>,
    sum: f64,
    ticks: i64,
    running: bool,
    start_pending: bool,
    sent_bpm: f32,
}

impl Default for ClockFollower {
    fn default() -> Self {
        ClockFollower { last_us: None, intervals: VecDeque::with_capacity(48), sum: 0.0, ticks: 0, running: false, start_pending: false, sent_bpm: 0.0 }
    }
}

impl ClockFollower {
    const WINDOW: usize = 48; // 2 temps : lisse la gigue des horodatages (1 ms sous Windows)

    pub fn feed(&mut self, us: u64, msg: &[u8], out: &mut Vec<Action>) {
        match msg.first() {
            Some(0xF8) => {
                if let Some(last) = self.last_us {
                    let dt = us.saturating_sub(last) as f64;
                    let avg = if self.intervals.is_empty() { dt } else { self.sum / self.intervals.len() as f64 };
                    // Changement brusque de tempo : on repart de zéro plutôt que de moyenner.
                    if (dt - avg).abs() > avg * 0.25 && self.intervals.len() >= 4 {
                        self.intervals.clear();
                        self.sum = 0.0;
                    }
                    if dt > 0.0 && dt < 250_000.0 {
                        self.intervals.push_back(dt);
                        self.sum += dt;
                        if self.intervals.len() > Self::WINDOW {
                            self.sum -= self.intervals.pop_front().unwrap();
                        }
                    }
                    if self.intervals.len() >= 6 {
                        let avg = self.sum / self.intervals.len() as f64;
                        let bpm = (60e6 / (avg * PPQN)) as f32;
                        if (bpm - self.sent_bpm).abs() > 0.03 && (20.0..=400.0).contains(&bpm) {
                            self.sent_bpm = bpm;
                            out.push(Action::Bpm(bpm));
                        }
                    }
                }
                self.last_us = Some(us);
                if self.start_pending {
                    // Selon la norme, la 1re impulsion après Start marque le temps 1.
                    self.start_pending = false;
                    self.running = true;
                    self.ticks = 0;
                    out.push(Action::Start);
                } else if self.running {
                    self.ticks += 1;
                    if self.ticks % PPQN as i64 == 0 {
                        out.push(Action::Phase(self.ticks as f64 / TICKS_PER_BAR));
                    }
                }
            }
            Some(0xFA) => self.start_pending = true,
            Some(0xFB) => {
                self.running = true;
                out.push(Action::Continue);
            }
            Some(0xFC) => {
                self.running = false;
                self.start_pending = false;
                out.push(Action::Stop);
            }
            Some(0xF2) if msg.len() >= 3 => {
                // Song Position Pointer : en doubles-croches (6 impulsions).
                let sixteenths = (msg[1] as i64) | ((msg[2] as i64) << 7);
                self.ticks = sixteenths * 6;
                out.push(Action::Seek(self.ticks as f64 / TICKS_PER_BAR));
            }
            _ => {}
        }
    }
}

/// Ce qu'on fait des messages d'un port d'entrée.
/// Reçoit les messages MIDI hors horloge (contrôleur).
pub type Handler = Box<dyn FnMut(&[u8]) + Send>;

pub struct InputUse {
    /// Suivre l'horloge (tempo, Start/Stop, position) : envoie les commandes au moteur.
    pub clock: Option<Sender<Cmd>>,
    /// Les autres messages (CC, notes) : contrôleur.
    pub other: Option<Handler>,
}

/// Ouvre un port d'entrée. Un même port peut servir d'horloge et de contrôleur
/// (Windows n'autorise qu'une ouverture par port).
pub fn open_input(spec: &str, mut usage: InputUse, log: impl Fn(String) + Send + 'static) -> Result<(MidiInputConnection<()>, String), String> {
    let mut mi = MidiInput::new("platine").map_err(|e| e.to_string())?;
    mi.ignore(midir::Ignore::None);
    let ports = mi.ports();
    let names: Vec<String> = ports.iter().map(|p| mi.port_name(p).unwrap_or_default()).collect();
    let i = find(&names, spec)?;
    if let Some(tx) = &usage.clock {
        let _ = tx.send(Cmd::External(true));
    }
    let mut follower = ClockFollower::default();
    let mut actions = Vec::with_capacity(8);
    let conn = mi
        .connect(
            &ports[i],
            "platine-in",
            move |us, msg, _| {
                if msg.first().is_some_and(|s| *s < 0xF0) {
                    if let Some(h) = usage.other.as_mut() {
                        h(msg);
                    }
                    return;
                }
                let Some(tx) = &usage.clock else { return };
                let at = Instant::now();
                actions.clear();
                follower.feed(us, msg, &mut actions);
                for a in actions.drain(..) {
                    let cmd = match a {
                        Action::Bpm(b) => Cmd::Bpm { bpm: b, bars: 0.0 },
                        Action::Start => {
                            log("  ▶ MIDI Start".into());
                            Cmd::Play(true)
                        }
                        Action::Stop => {
                            log("  ■ MIDI Stop".into());
                            Cmd::Play(false)
                        }
                        Action::Continue => Cmd::Resume,
                        Action::Phase(pos) => Cmd::Phase { pos, at },
                        Action::Seek(pos) => Cmd::Seek(pos),
                    };
                    let _ = tx.send(cmd);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    Ok((conn, names[i].clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simule une horloge à `bpm` pendant `beats` temps, avec gigue de ±1 ms.
    fn feed_clock(f: &mut ClockFollower, bpm: f64, beats: usize, t0: u64, out: &mut Vec<Action>) -> u64 {
        let step = 60e6 / bpm / PPQN;
        let mut t = t0;
        for k in 0..beats * 24 {
            let jitter = [0i64, 1000, -1000, 0, 500][k % 5];
            t = t0 + (k as f64 * step) as u64;
            f.feed((t as i64 + jitter) as u64, &[0xF8], out);
        }
        t
    }

    #[test]
    fn suit_le_tempo_malgre_la_gigue() {
        let mut f = ClockFollower::default();
        let mut out = Vec::new();
        feed_clock(&mut f, 128.0, 8, 0, &mut out);
        let Some(Action::Bpm(b)) = out.iter().rev().find(|a| matches!(a, Action::Bpm(_))) else { panic!("pas de bpm") };
        assert!((b - 128.0).abs() < 0.3, "bpm estimé {b}");
    }

    #[test]
    fn start_sur_la_premiere_impulsion_puis_phase_a_chaque_temps() {
        let mut f = ClockFollower::default();
        let mut out = Vec::new();
        f.feed(0, &[0xFA], &mut out);
        assert!(out.is_empty(), "Start attend la 1re impulsion");
        feed_clock(&mut f, 120.0, 4, 1000, &mut out);
        assert_eq!(out.iter().filter(|a| **a == Action::Start).count(), 1);
        let phases: Vec<f64> = out.iter().filter_map(|a| if let Action::Phase(p) = a { Some(*p) } else { None }).collect();
        assert_eq!(phases, vec![0.25, 0.5, 0.75]);
    }

    #[test]
    fn position_de_morceau() {
        let mut f = ClockFollower::default();
        let mut out = Vec::new();
        f.feed(0, &[0xF2, 16, 0], &mut out); // 16 doubles-croches = mesure 2
        assert_eq!(out, vec![Action::Seek(1.0)]);
    }

    /// Moteur réel cadencé en temps réel + boucle d'horloge : mesure la régularité des impulsions.
    #[test]
    fn horloge_sortante_reguliere() {
        let _rt = crate::realtime_test();
        use crate::engine::Engine;
        use crate::samples::SampleBank;
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        let set = crate::lang::parse("bpm 120\nkick \"bd*4\"", Arc::new(SampleBank::default())).unwrap();
        e.handle(Cmd::Load { deck: 0, set: Box::new(set) });
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st) = (shared.clone(), stop.clone());
        let audio = thread::spawn(move || {
            let mut buf = vec![0f32; 1024];
            let t0 = Instant::now();
            let mut frames = 0u64;
            while !st.load(SeqCst) {
                e.process(&mut buf);
                frames += 512;
                let due = Duration::from_secs_f64(frames as f64 / 48000.0);
                if let Some(w) = due.checked_sub(t0.elapsed()) {
                    thread::sleep(w);
                }
            }
        });
        let (sh2, st2) = (sh.clone(), stop.clone());
        let clock = thread::spawn(move || {
            let mut log = Vec::new();
            clock_loop(&sh2, 0.0, &st2, |b| log.push((Instant::now(), b)));
            log
        });
        thread::sleep(Duration::from_millis(1500));
        stop.store(true, SeqCst);
        audio.join().unwrap();
        let log = clock.join().unwrap();
        assert_eq!(log.first().map(|l| l.1), Some(0xFA), "doit commencer par Start");
        let ticks: Vec<Instant> = log.iter().filter(|l| l.1 == 0xF8).map(|l| l.0).collect();
        // 1,5 s à 120 bpm = 3 temps = 72 impulsions (moins la latence d'un bloc).
        assert!((60..=74).contains(&ticks.len()), "{} impulsions", ticks.len());
        let iv: Vec<f64> = ticks.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
        let mean = iv.iter().sum::<f64>() / iv.len() as f64;
        let worst = iv.iter().map(|x| (x - 20.833).abs()).fold(0.0, f64::max);
        println!("intervalle moyen {mean:.3} ms (attendu 20.833), pire écart {worst:.2} ms");
        assert!((mean - 20.833).abs() < 0.3);
        assert!(worst < 5.0);
    }

    #[test]
    fn horloge_sortante_sans_rafale() {
        let mut s = TickScheduler::default();
        assert_eq!(s.due(0.0), 1); // impulsion 0 au temps 1
        assert_eq!(s.due(1.0 / 96.0 * 0.5), 0);
        assert_eq!(s.due(2.0 / 96.0), 2);
        assert_eq!(s.due(1.0), 1); // gros saut : une seule impulsion
    }
}
