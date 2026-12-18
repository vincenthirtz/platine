//! Le mix devient du code : chaque geste de la soirée (chargement, play, fader, EQ, stems, effets,
//! transitions, pilote automatique…) est noté à la milliseconde dans un script `.mix` lisible,
//! une ligne par geste. Le script se rejoue hors-ligne dans le moteur de Platine, au sample près :
//! on corrige une ligne ratée (une EQ oubliée, une entrée trop tôt), on en supprime une, et on
//! refait le rendu du mix en qualité studio, sans repasser la soirée.
//!
//! Tout ce qui va au moteur passe par une seule porte (`live::Tx`) : c'est là que le journal note
//! la commande, traduite en texte par `cmd_text` et relue par `cmd_parse`. Ce que le texte ne
//! peut pas porter tel quel (le son d'un morceau, le code d'un set) est noté par ce qui le
//! décrit : le chemin du morceau, la source du set.
//!
//! ```text
//! 0:00.000  tempo 124 0
//! 0:00.000  charge a "D:\mix\Morceau.flac"  gain 1.12 keylock on
//! 0:00.000  a cue 31.25 play
//! 1:02.437  xf 0.5 8
//! 1:05.020  b eq 0 0
//! 1:05.020  // pilote : « Un » → « Deux » : fondu sur 16 mesures — même tonalité
//! ```
//!
//! Une ligne `// …` datée est une note : le pilote y écrit ses décisions et leur raison. Elle
//! reste dans le script, le rendu l'ignore.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use crate::engine::{Cmd, DeckOp, Engine, Shared, Timed};
use crate::lang::Value;

const LETTERS: [char; 4] = ['a', 'b', 'c', 'd'];

fn dl(d: usize) -> char {
    LETTERS.get(d).copied().unwrap_or('?')
}

fn di(w: &str) -> Option<usize> {
    let mut c = w.chars();
    let (Some(x), None) = (c.next(), c.next()) else { return None };
    LETTERS.iter().position(|l| *l == x)
}

fn onoff(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

fn flag(w: Option<&&str>) -> Option<bool> {
    match *w? {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    }
}

fn num<T: std::str::FromStr>(w: Option<&&str>) -> Option<T> {
    w?.parse().ok()
}

const DRUMS: [&str; 15] = ["bd", "sn", "cp", "hh", "oh", "cy", "sh", "rim", "lt", "mt", "ht", "cb", "808", "rd", "cl"];

fn drum_name(d: crate::voice::Drum) -> Option<&'static str> {
    DRUMS.into_iter().find(|n| crate::voice::Drum::from_name(n) == Some(d))
}

/// Un geste sur un deck, en texte (`vol 0.8`, `cue 31.25 play`, `stem 0 0`…).
pub fn op_text(op: &DeckOp) -> String {
    match *op {
        DeckOp::Vol(v) => format!("vol {v}"),
        DeckOp::Eq(b, g) => format!("eq {b} {g}"),
        DeckOp::Filter(x) => format!("filtre {x}"),
        DeckOp::Assign(a) => format!("assign {a}"),
        DeckOp::Pause => "pause".into(),
        DeckOp::Toggle => "toggle".into(),
        DeckOp::Cue { secs, play } => format!("cue {secs} {}", if play { "play" } else { "stop" }),
        DeckOp::Seek(s) => format!("seek {s}"),
        DeckOp::Jump(b) => format!("jump {b}"),
        DeckOp::Loop(b) => format!("loop {b}"),
        DeckOp::LoopScale(k) => format!("loopscale {k}"),
        DeckOp::LoopMove(b) => format!("loopmove {b}"),
        DeckOp::Sync(on) => format!("sync {}", onoff(on)),
        DeckOp::Pitch(p) => format!("pitch {p}"),
        DeckOp::Bend(x) => format!("bend {x}"),
        DeckOp::Scrub(x) => format!("scrub {x}"),
        DeckOp::Scratch(Some(x)) => format!("scratch {x}"),
        DeckOp::Scratch(None) => "scratch off".into(),
        DeckOp::Grid { bpm, first_beat } => format!("grille {bpm} {first_beat}"),
        DeckOp::Keylock(on) => format!("keylock {}", onoff(on)),
        DeckOp::Transpose(s) => format!("transpose {s}"),
        DeckOp::Gain(g) => format!("gain {g}"),
        DeckOp::Echo { send, fb, beats } => format!("echo {send} {fb} {beats}"),
        DeckOp::EchoOut => "echoout".into(),
        DeckOp::Brake(s) => format!("brake {s}"),
        DeckOp::Slip(on) => format!("slip {}", onoff(on)),
        DeckOp::Roll(b) => format!("roll {b}"),
        DeckOp::Repeat(b) => format!("repeat {b}"),
        DeckOp::Freeze(on) => format!("freeze {}", onoff(on)),
        DeckOp::Reverse(on) => format!("reverse {}", onoff(on)),
        DeckOp::Fx { kind, beats, amt } => format!("fx {kind} {beats} {amt}"),
        DeckOp::Spinback(s) => format!("spinback {s}"),
        DeckOp::Stem(k, g) => format!("stem {k} {g}"),
    }
}

pub fn op_parse(w: &[&str]) -> Option<DeckOp> {
    let a = w.get(1);
    let b = w.get(2);
    let c = w.get(3);
    Some(match *w.first()? {
        "vol" => DeckOp::Vol(num(a)?),
        "eq" => DeckOp::Eq(num(a)?, num(b)?),
        "filtre" => DeckOp::Filter(num(a)?),
        "assign" => DeckOp::Assign(num(a)?),
        "pause" => DeckOp::Pause,
        "toggle" => DeckOp::Toggle,
        "cue" => DeckOp::Cue { secs: num(a)?, play: *b? == "play" },
        "seek" => DeckOp::Seek(num(a)?),
        "jump" => DeckOp::Jump(num(a)?),
        "loop" => DeckOp::Loop(num(a)?),
        "loopscale" => DeckOp::LoopScale(num(a)?),
        "loopmove" => DeckOp::LoopMove(num(a)?),
        "sync" => DeckOp::Sync(flag(a)?),
        "pitch" => DeckOp::Pitch(num(a)?),
        "bend" => DeckOp::Bend(num(a)?),
        "scrub" => DeckOp::Scrub(num(a)?),
        "scratch" if a == Some(&"off") => DeckOp::Scratch(None),
        "scratch" => DeckOp::Scratch(Some(num(a)?)),
        "grille" => DeckOp::Grid { bpm: num(a)?, first_beat: num(b)? },
        "keylock" => DeckOp::Keylock(flag(a)?),
        "transpose" => DeckOp::Transpose(num(a)?),
        "gain" => DeckOp::Gain(num(a)?),
        "echo" => DeckOp::Echo { send: num(a)?, fb: num(b)?, beats: num(c)? },
        "echoout" => DeckOp::EchoOut,
        "brake" => DeckOp::Brake(num(a)?),
        "slip" => DeckOp::Slip(flag(a)?),
        "roll" => DeckOp::Roll(num(a)?),
        "repeat" => DeckOp::Repeat(num(a)?),
        "freeze" => DeckOp::Freeze(flag(a)?),
        "reverse" => DeckOp::Reverse(flag(a)?),
        "fx" => DeckOp::Fx { kind: num(a)?, beats: num(b)?, amt: num(c)? },
        "spinback" => DeckOp::Spinback(num(a)?),
        "stem" => DeckOp::Stem(num(a)?, num(b)?),
        _ => return None,
    })
}

fn timed_text(t: &Timed) -> String {
    match *t {
        Timed::Deck(d, op) => format!("{} {}", dl(d), op_text(&op)),
        Timed::Xfade { to, bars } => format!("xf {to} {bars}"),
        Timed::Mfx { slot, on, amt, beats } => format!("mfx {slot} {} {amt} {beats}", onoff(on)),
        Timed::Bpm(b) => format!("tempo {b}"),
        Timed::BpmRamp { bpm, bars } => format!("rampe {bpm} {bars}"),
        Timed::Eq { band, gain } => format!("meq {band} {gain}"),
        Timed::Filter(x) => format!("mfiltre {x}"),
    }
}

fn timed_parse(w: &[&str]) -> Option<Timed> {
    let (a, b, c, d) = (w.get(1), w.get(2), w.get(3), w.get(4));
    Some(match *w.first()? {
        "xf" => Timed::Xfade { to: num(a)?, bars: num(b)? },
        "mfx" => Timed::Mfx { slot: num(a)?, on: flag(b)?, amt: num(c)?, beats: num(d)? },
        "tempo" => Timed::Bpm(num(a)?),
        "rampe" => Timed::BpmRamp { bpm: num(a)?, bars: num(b)? },
        "meq" => Timed::Eq { band: num(a)?, gain: num(b)? },
        "mfiltre" => Timed::Filter(num(a)?),
        x => Timed::Deck(di(x)?, op_parse(&w[1..])?),
    })
}

/// Une commande du moteur en texte ; None pour ce qui ne se rejoue pas (horloge externe,
/// casque, son en mémoire : noté autrement).
pub fn cmd_text(c: &Cmd) -> Option<String> {
    let hex = |h: u64| format!("{h:016x}");
    Some(match c {
        Cmd::Deck { deck, op } => format!("{} {}", dl(*deck), op_text(op)),
        Cmd::Xfade { to, bars } => format!("xf {to} {bars}"),
        Cmd::At { beat, what } => format!("à {beat} {}", timed_text(what)),
        Cmd::AtClear => "à-effacer".into(),
        Cmd::AtGroup { beat, what, group } => format!("à {beat} {} groupe {group}", timed_text(what)),
        Cmd::AtCancel(group) => format!("à-annule {group}"),
        Cmd::Bpm { bpm, bars } => format!("tempo {bpm} {bars}"),
        Cmd::Mute { hash, on } => format!("mute {} {}", hex(*hash), onoff(*on)),
        Cmd::QueueMute { hash, on } => format!("mute-mesure {} {}", hex(*hash), onoff(*on)),
        Cmd::Fader { hash, gain } => format!("fader {} {gain}", hex(*hash)),
        Cmd::Solo(h) => format!("solo {}", h.map_or_else(|| "off".to_string(), hex)),
        Cmd::Filter(x) => format!("filtre {x}"),
        Cmd::Play(b) => format!("play {}", onoff(*b)),
        Cmd::Resume => "reprise".into(),
        Cmd::Seek(p) => format!("position {p}"),
        Cmd::Nudge(x) => format!("nudge {x}"),
        Cmd::Eq { band, gain } => format!("eq {band} {gain}"),
        Cmd::Pad(n) => format!("pad {n}"),
        Cmd::PadVol(v) => format!("padvol {v}"),
        Cmd::MasterFx { slot, on, amt, beats } => format!("mfx {slot} {} {amt} {beats}", onoff(*on)),
        Cmd::Eject(d) => format!("ejecte {}", dl(*d)),
        Cmd::Stems { deck, stems } => format!("stems {} {}", dl(*deck), onoff(stems.is_some())),
        Cmd::Live { slot, key, value: None, .. } => format!("note {slot} {key} off"),
        Cmd::Live { slot, key, value: Some(Value::Note(n)), vel } => format!("note {slot} {key} {n} {vel}"),
        Cmd::Live { slot, key, value: Some(Value::Drum(d)), vel } => format!("note {slot} {key} {} {vel}", drum_name(*d)?),
        _ => return None,
    })
}

/// La commande d'une ligne de texte (sans l'instant). Les stems sont relus à part (`Step::Stems`).
pub fn cmd_parse(w: &[&str]) -> Option<Cmd> {
    let (a, b, c, d) = (w.get(1), w.get(2), w.get(3), w.get(4));
    let hash = |x: Option<&&str>| u64::from_str_radix(x?, 16).ok();
    Some(match *w.first()? {
        "xf" => Cmd::Xfade { to: num(a)?, bars: num(b)? },
        // `à 64 b vol 0.5 groupe 1` : une action datée qu'un `à-annule 1` peut oublier seule.
        "à" if w.len() >= 5 && w[w.len() - 2] == "groupe" => Cmd::AtGroup { beat: num(a)?, what: timed_parse(&w[2..w.len() - 2])?, group: num(w.last())? },
        "à" => Cmd::At { beat: num(a)?, what: timed_parse(&w[2..])? },
        "à-effacer" => Cmd::AtClear,
        "à-annule" => Cmd::AtCancel(num(a)?),
        "tempo" => Cmd::Bpm { bpm: num(a)?, bars: num(b).unwrap_or(0.0) },
        "mute" => Cmd::Mute { hash: hash(a)?, on: flag(b)? },
        "mute-mesure" => Cmd::QueueMute { hash: hash(a)?, on: flag(b)? },
        "fader" => Cmd::Fader { hash: hash(a)?, gain: num(b)? },
        "solo" if a == Some(&"off") => Cmd::Solo(None),
        "solo" => Cmd::Solo(Some(hash(a)?)),
        "filtre" => Cmd::Filter(num(a)?),
        "play" => Cmd::Play(flag(a)?),
        "reprise" => Cmd::Resume,
        "position" => Cmd::Seek(num(a)?),
        "nudge" => Cmd::Nudge(num(a)?),
        "eq" => Cmd::Eq { band: num(a)?, gain: num(b)? },
        "pad" => Cmd::Pad(num(a)?),
        "padvol" => Cmd::PadVol(num(a)?),
        "mfx" => Cmd::MasterFx { slot: num(a)?, on: flag(b)?, amt: num(c)?, beats: num(d)? },
        "ejecte" => Cmd::Eject(di(a?)?),
        "note" if c == Some(&"off") => Cmd::Live { slot: num(a)?, key: num(b)?, value: None, vel: 0.0 },
        "stems" if b == Some(&"off") => Cmd::Stems { deck: di(a?)?, stems: None },
        "note" => {
            let v = match c? {
                x if x.parse::<f32>().is_ok() => Value::Note(num(c)?),
                x => Value::Drum(crate::voice::Drum::from_name(x)?),
            };
            Cmd::Live { slot: num(a)?, key: num(b)?, value: Some(v), vel: num(d)? }
        }
        x => Cmd::Deck { deck: di(x)?, op: op_parse(&w[1..])? },
    })
}

/// Ce que fait une ligne du script.
pub enum Step {
    Cmd(Cmd),
    /// Un morceau chargé sur un deck (décodé au rendu), avec le gain et le keylock du chargement.
    Track { deck: usize, path: PathBuf, gain: f32, keylock: bool },
    /// Un set `.dj` (sa source à ce moment-là, et son dossier pour les samples).
    Code { deck: usize, path: PathBuf, src: String },
    /// Les stems du morceau du deck (relus dans le cache).
    Stems(usize),
    /// La source d'un pad (`airhorn`, `loop 4 chemin`, un chemin).
    PadSrc(usize, String),
    End,
}

/// `m:ss.mmm` (ou `h:mm:ss.mmm`).
pub fn time_text(secs: f64) -> String {
    let ms = (secs.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, r) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{r:03}") } else { format!("{m}:{s:02}.{r:03}") }
}

fn time_parse(w: &str) -> Option<f64> {
    let mut secs = 0.0;
    for part in w.split(':') {
        secs = secs * 60.0 + part.parse::<f64>().ok()?;
    }
    (w.contains(':') && secs.is_finite()).then_some(secs)
}

/// Le texte entre guillemets d'une ligne, et le reste (avant, après).
fn quoted(line: &str) -> Option<(&str, &str, &str)> {
    let a = line.find('"')?;
    let b = a + 1 + line[a + 1..].find('"')?;
    Some((&line[..a], &line[a + 1..b], &line[b + 1..]))
}

/// Le script, ligne par ligne : (instant, geste), dans l'ordre du temps (à instant égal, dans
/// l'ordre du texte). Une ligne illisible est une erreur, avec son numéro.
pub fn parse(script: &str) -> Result<Vec<(f64, Step)>, String> {
    let mut out: Vec<(f64, Step)> = Vec::new();
    for (n, raw) in script.lines().enumerate() {
        let line = raw.trim();
        // Suite de la source d'un set : `| ligne`.
        if let Some(rest) = line.strip_prefix('|') {
            match out.last_mut() {
                Some((_, Step::Code { src, .. })) => {
                    src.push_str(rest.strip_prefix(' ').unwrap_or(rest));
                    src.push('\n');
                    continue;
                }
                _ => return Err(format!("ligne {} : « | » sans `code` avant", n + 1)),
            }
        }
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let err = || format!("ligne {} : « {line} » ?", n + 1);
        let (t, rest) = line.split_once(char::is_whitespace).ok_or_else(err)?;
        let t = time_parse(t).ok_or_else(err)?;
        let rest = rest.trim();
        // Une note datée (une décision du pilote) : rien à rejouer.
        if rest.starts_with("//") {
            continue;
        }
        let w: Vec<&str> = rest.split_whitespace().collect();
        let step = match w.first().copied() {
            Some("fin") => Step::End,
            Some("charge") => {
                let (head, path, tail) = quoted(rest).ok_or_else(err)?;
                let deck = head.split_whitespace().nth(1).and_then(di).ok_or_else(err)?;
                let t: Vec<&str> = tail.split_whitespace().collect();
                let gain = t.iter().position(|x| *x == "gain").and_then(|i| num(t.get(i + 1))).unwrap_or(1.0);
                let keylock = t.iter().position(|x| *x == "keylock").and_then(|i| flag(t.get(i + 1))).unwrap_or(true);
                Step::Track { deck, path: PathBuf::from(path), gain, keylock }
            }
            Some("code") => {
                let (head, path, _) = quoted(rest).ok_or_else(err)?;
                let deck = head.split_whitespace().nth(1).and_then(di).ok_or_else(err)?;
                Step::Code { deck, path: PathBuf::from(path), src: String::new() }
            }
            Some("stems") if w.get(2) == Some(&"on") => Step::Stems(w.get(1).and_then(|x| di(x)).ok_or_else(err)?),
            Some("padsrc") => {
                let k = num(w.get(1)).ok_or_else(err)?;
                let src = rest.splitn(3, char::is_whitespace).nth(2).unwrap_or("").trim().trim_matches('"').to_string();
                Step::PadSrc(k, src)
            }
            _ => Step::Cmd(cmd_parse(&w).ok_or_else(err)?),
        };
        out.push((t, step));
    }
    // Tri stable : un geste noté en retard (le journal écrit dans l'ordre d'arrivée) reste à sa place.
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

/// Le journal d'une soirée : les gestes et leur instant (secondes depuis le début).
pub struct Journal {
    start: Instant,
    pub file: PathBuf,
    pub lines: Vec<(f64, String)>,
}

impl Journal {
    pub fn new(file: PathBuf) -> Journal {
        Journal { start: Instant::now(), file, lines: Vec::new() }
    }

    pub fn push(&mut self, line: String) {
        let t = self.start.elapsed().as_secs_f64();
        self.lines.push((t, line));
    }

    /// Une ligne notée au tout début (l'état des decks quand le journal commence).
    pub fn push_at_start(&mut self, line: String) {
        self.lines.push((0.0, line));
    }

    pub fn secs(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    pub fn text(&self, header: &str, end: bool) -> String {
        let mut s = String::from(header);
        for (t, l) in &self.lines {
            let tt = time_text(*t);
            // Une source de set : la ligne `code`, puis la source, une ligne `|` chacune.
            match l.split_once('\n') {
                Some((first, src)) => {
                    s.push_str(&format!("{tt:<10}{first}\n"));
                    for x in src.lines() {
                        s.push_str(&format!("          | {x}\n"));
                    }
                }
                None => s.push_str(&format!("{tt:<10}{l}\n")),
            }
        }
        if end {
            s.push_str(&format!("{:<10}fin\n", time_text(self.secs())));
        }
        s
    }

    pub fn save(&self, header: &str, end: bool) -> Result<(), String> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.file, self.text(header, end)).map_err(|e| format!("{} : {e}", self.file.display()))
    }
}

/// Ce que le rendu a fait.
pub struct Report {
    pub secs: f64,
    pub peak_db: f32,
    pub steps: usize,
    pub missing: Vec<String>,
}

/// Rejoue le script hors-ligne dans le moteur et écrit le mix en WAV 24 bits. `progress` reçoit
/// la part faite (0 … 1).
pub fn render(script: &str, out: &Path, sr: u32, mut progress: impl FnMut(f64)) -> Result<Report, String> {
    let mut steps = parse(script)?;
    let end = steps.iter().find(|s| matches!(s.1, Step::End)).map(|s| s.0).unwrap_or_else(|| steps.last().map_or(0.0, |s| s.0) + 10.0);
    if end <= 0.0 {
        return Err("script vide".into());
    }
    let shared = Arc::new(Shared::new());
    let mut e = Engine::new(sr as f32, shared, None, None);
    let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut w = hound::WavWriter::create(out, spec).map_err(|e| format!("{} : {e}", out.display()))?;
    let mut tracks: [Option<(PathBuf, usize)>; 4] = Default::default();
    let mut audio_cache: std::collections::HashMap<PathBuf, (Arc<crate::media::Audio>, crate::media::Meta)> = Default::default();
    let mut pads: [Option<String>; crate::pads::PADS] = Default::default();
    let mut pads_loaded = [false; crate::pads::PADS];
    let mut missing: Vec<String> = Vec::new();
    let total = (end * sr as f64) as usize;
    let block = 256usize;
    let mut buf = vec![0f32; block * 2];
    let (mut done, mut i, mut peak) = (0usize, 0usize, 0f32);
    let mut last_report = 0usize;
    while done < total {
        let t = done as f64 / sr as f64;
        while i < steps.len() && steps[i].0 <= t {
            match &steps[i].1 {
                Step::Cmd(Cmd::Pad(n)) => {
                    let n = *n;
                    if n < crate::pads::PADS && !pads_loaded[n] {
                        pads_loaded[n] = true;
                        match pads[n].as_deref().map(crate::pads::Source::parse) {
                            Some(src) => match src.render(sr as f32) {
                                Ok(a) => e.handle(Cmd::PadLoad { n, audio: Some(Arc::new(a)), bars: src.bars() }),
                                Err(err) => missing.push(format!("pad {} : {err}", n + 1)),
                            },
                            None => missing.push(format!("pad {} : source inconnue", n + 1)),
                        }
                    }
                    e.handle(Cmd::Pad(n));
                }
                Step::Cmd(_) => {
                    if let Step::Cmd(c) = std::mem::replace(&mut steps[i].1, Step::End) {
                        e.handle(c);
                    }
                }
                Step::Track { deck, path, gain, keylock } => {
                    let got = match audio_cache.get(path) {
                        Some(x) => Ok(x.clone()),
                        None => crate::media::open(path).map(|(a, m, _)| (Arc::new(a), m)),
                    };
                    match got {
                        Ok((audio, meta)) => {
                            audio_cache.insert(path.clone(), (audio.clone(), meta.clone()));
                            tracks[*deck] = Some((path.clone(), audio.frames()));
                            let mut p = crate::player::Player::new(audio, meta.bpm, meta.first_beat, meta.cue);
                            p.keylock = *keylock;
                            e.handle(Cmd::LoadPlayer { deck: *deck, player: Box::new(p.with_gain(*gain)) });
                        }
                        Err(err) => missing.push(format!("{} : {err}", path.display())),
                    }
                }
                Step::Code { deck, path, src } => {
                    let dir = path.parent().map(|p| p.join("samples")).unwrap_or_default();
                    let (bank, _) = crate::samples::SampleBank::load(&dir);
                    match crate::lang::parse(src, Arc::new(bank)) {
                        Ok(set) => e.handle(Cmd::Load { deck: *deck, set: Box::new(set) }),
                        Err(err) => missing.push(format!("{} : {}", path.display(), err.msg)),
                    }
                }
                Step::Stems(d) => match tracks[*d].as_ref().and_then(|(p, frames)| crate::stems::load(p, *frames)) {
                    Some(s) => e.handle(Cmd::Stems { deck: *d, stems: Some(Arc::new(s)) }),
                    None => missing.push(format!("stems du deck {} : pas dans le cache", dl(*d).to_ascii_uppercase())),
                },
                Step::PadSrc(n, s) => {
                    if *n < crate::pads::PADS {
                        pads[*n] = Some(s.clone());
                        pads_loaded[*n] = false;
                    }
                }
                Step::End => {}
            }
            i += 1;
        }
        let n = block.min(total - done);
        e.process(&mut buf[..n * 2]);
        for x in &buf[..n * 2] {
            peak = peak.max(x.abs());
            w.write_sample((x.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32).map_err(|e| e.to_string())?;
        }
        done += n;
        if done - last_report >= sr as usize * 10 {
            last_report = done;
            progress(done as f64 / total as f64);
        }
    }
    w.finalize().map_err(|e| e.to_string())?;
    missing.dedup();
    Ok(Report { secs: end, peak_db: 20.0 * peak.max(1e-9).log10(), steps: steps.len(), missing })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque geste écrit se relit en la même commande.
    #[test]
    fn gestes_aller_retour() {
        let ops = [
            DeckOp::Vol(0.8),
            DeckOp::Eq(2, 0.0),
            DeckOp::Filter(-0.35),
            DeckOp::Assign(1),
            DeckOp::Pause,
            DeckOp::Toggle,
            DeckOp::Cue { secs: 31.25, play: true },
            DeckOp::Seek(12.5),
            DeckOp::Jump(-16.0),
            DeckOp::Loop(4.0),
            DeckOp::LoopScale(0.5),
            DeckOp::LoopMove(4.0),
            DeckOp::Sync(true),
            DeckOp::Pitch(0.0125),
            DeckOp::Bend(-0.02),
            DeckOp::Scrub(0.1),
            DeckOp::Scratch(Some(1.5)),
            DeckOp::Scratch(None),
            DeckOp::Grid { bpm: 124.02, first_beat: 0.112 },
            DeckOp::Keylock(false),
            DeckOp::Transpose(-2),
            DeckOp::Gain(1.12),
            DeckOp::Echo { send: 0.5, fb: 0.6, beats: 0.75 },
            DeckOp::EchoOut,
            DeckOp::Brake(2.0),
            DeckOp::Slip(true),
            DeckOp::Roll(0.25),
            DeckOp::Repeat(0.5),
            DeckOp::Freeze(true),
            DeckOp::Reverse(true),
            DeckOp::Reverse(false),
            DeckOp::Fx { kind: 2, beats: 1.0, amt: 0.7 },
            DeckOp::Spinback(1.0),
            DeckOp::Stem(0, 0.0),
        ];
        for op in ops {
            let t = op_text(&op);
            assert_eq!(op_parse(&t.split_whitespace().collect::<Vec<_>>()), Some(op), "{t}");
        }
        let cmds = [
            Cmd::Deck { deck: 1, op: DeckOp::Eq(0, 0.0) },
            Cmd::Xfade { to: 0.5, bars: 8.0 },
            Cmd::At { beat: 512.0, what: Timed::Deck(2, DeckOp::Toggle) },
            Cmd::At { beat: 520.0, what: Timed::BpmRamp { bpm: 128.0, bars: 16.0 } },
            Cmd::At { beat: 524.0, what: Timed::Eq { band: 0, gain: 0.25 } },
            Cmd::At { beat: 524.0, what: Timed::Filter(-0.5) },
            Cmd::At { beat: 520.0, what: Timed::Mfx { slot: 1, on: true, amt: 0.5, beats: 2.0 } },
            Cmd::AtClear,
            Cmd::AtGroup { beat: 528.0, what: Timed::Deck(0, DeckOp::Vol(0.5)), group: 1 },
            Cmd::AtGroup { beat: 528.0, what: Timed::Xfade { to: 1.0, bars: 4.0 }, group: 1 },
            Cmd::AtCancel(1),
            Cmd::Bpm { bpm: 124.5, bars: 0.0 },
            Cmd::Mute { hash: 0xdead_beef_0123_4567, on: true },
            Cmd::Fader { hash: 42, gain: 0.3 },
            Cmd::Solo(None),
            Cmd::Filter(0.2),
            Cmd::Play(true),
            Cmd::Resume,
            Cmd::Seek(37.4),
            Cmd::Eq { band: 1, gain: 1.2 },
            Cmd::Pad(3),
            Cmd::MasterFx { slot: 0, on: false, amt: 0.0, beats: 1.0 },
            Cmd::Eject(3),
            Cmd::Live { slot: 17, key: 60, value: Some(Value::Note(60.0)), vel: 0.8 },
            Cmd::Live { slot: 0, key: 36, value: Some(Value::Drum(crate::voice::Drum::Bd808)), vel: 1.0 },
        ];
        for c in cmds {
            let t = cmd_text(&c).unwrap();
            let back = cmd_parse(&t.split_whitespace().collect::<Vec<_>>()).unwrap_or_else(|| panic!("{t}"));
            assert_eq!(cmd_text(&back).as_deref(), Some(t.as_str()));
        }
        assert!(cmd_text(&Cmd::Resume).is_some());
        assert!(cmd_text(&Cmd::External(true)).is_none(), "l'horloge externe ne se rejoue pas");
        assert_eq!(time_text(62.4375), "1:02.438");
        assert_eq!(time_text(3725.0), "1:02:05.000");
        assert_eq!(time_parse("1:02.438"), Some(62.438));
        assert_eq!(time_parse("1:02:05.000"), Some(3725.0));
    }

    /// Un script écrit par le journal se relit : morceaux, source de set (sur plusieurs lignes),
    /// stems, gestes, fin ; une ligne illisible est signalée avec son numéro.
    #[test]
    fn script_ecrit_et_relu() {
        let mut j = Journal::new(PathBuf::from("x.mix"));
        j.push_at_start("tempo 124 0".into());
        j.push_at_start("charge a \"D:\\mix\\Un morceau.flac\"  gain 1.12 keylock off".into());
        j.push_at_start("code c \"D:\\sets\\jam.dj\"\nbpm 124\nkick \"bd*4\"".into());
        j.push_at_start("stems a on".into());
        j.lines.push((61.5, "a eq 0 0".into()));
        j.lines.push((61.5, "// pilote : « Un » → « Deux » : fondu sur 16 mesures".into()));
        let text = j.text("// test\n", false);
        assert!(text.contains("          | kick \"bd*4\""), "{text}");
        assert!(text.contains("1:01.500  // pilote : « Un » → « Deux »"), "la note du pilote est datée : {text}");
        let steps = parse(&format!("{text}1:10.000  fin\n")).unwrap();
        assert_eq!(steps.len(), 6);
        assert!(matches!(&steps[1].1, Step::Track { deck: 0, gain, keylock: false, path } if (*gain - 1.12).abs() < 1e-6 && path.ends_with("Un morceau.flac")));
        assert!(matches!(&steps[2].1, Step::Code { deck: 2, src, .. } if src == "bpm 124\nkick \"bd*4\"\n"));
        assert!(matches!(steps[3].1, Step::Stems(0)));
        assert!(matches!(steps[4], (61.5, Step::Cmd(Cmd::Deck { deck: 0, op: DeckOp::Eq(0, 0.0) }))));
        assert!(matches!(steps[5], (70.0, Step::End)));
        let e = parse("0:00.000  tempo 124 0\n0:01.000  a vole 3\n").err().unwrap();
        assert!(e.starts_with("ligne 2"), "{e}");
    }

    /// Rendu : un set joué 2 secondes, coupé par le script, s'entend puis se tait.
    #[test]
    fn rendu_d_un_script() {
        let dir = std::env::temp_dir().join(format!("platine-mixcode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = "0:00.000  tempo 120 0\n0:00.000  code a \"jam.dj\"\n          | bpm 120\n          | kick \"bd*4\"\n0:00.000  play on\n0:02.000  play off\n0:03.000  fin\n";
        let out = dir.join("mix.wav");
        let r = render(script, &out, 48000, |_| {}).unwrap();
        assert!(r.missing.is_empty(), "{:?}", r.missing);
        assert_eq!(r.secs, 3.0);
        let mut rd = hound::WavReader::open(&out).unwrap();
        assert_eq!(rd.spec().bits_per_sample, 24);
        let s: Vec<i32> = rd.samples::<i32>().map(|x| x.unwrap()).collect();
        assert_eq!(s.len(), 3 * 48000 * 2);
        let energy = |a: usize, b: usize| s[a * 96000..b * 96000].iter().map(|x| (*x as f64 / 8_388_607.0).powi(2)).sum::<f64>();
        assert!(energy(0, 2) > 10.0, "le kick joue");
        assert!(energy(2, 3) < 0.5 * energy(0, 2) / 2.0, "puis s'arrête");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
