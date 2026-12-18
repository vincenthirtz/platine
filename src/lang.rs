//! Langage des sets `.dj`.
//!
//! ```text
//! bpm 126                         // réglages globaux
//! kick  "bd*4"         gain 1.1   // piste de batterie
//! bass  saw "c2(3,8)"  lpf 400 env 0.6 duck kick 0.8
//!       res 0.7                   // une ligne indentée continue la piste
//! let groove = "bd ~ [~ bd] ~"    // une variable : motif, nombre ou paramètres
//! preset dub = lpf 400 res 0.6    // un réglage réutilisable
//! kick2 $groove gain 0.9          // `$nom` partout, `preset nom` sur une piste
//! ```

use std::fmt;
use std::sync::Arc;

use crate::dsp::hash01;
use crate::pattern::{self, Event, Node};
use crate::samples::SampleBank;
use crate::voice::{Drum, Wave};

pub const MAX_TRACKS: usize = 32;
pub const MASTER_KEYS: [&str; 6] = ["bpm", "swing", "quant", "delaytime", "delayfb", "master"];
pub const PARAM_NAMES: &str = "gain pan lpf res hpf att dec sus rel env legato speed fit stretch begin end cut crush coarse chorus phaser delay verb oct trans detune ratio index dist";
pub const TRACK_KEYS: &str = "fast slow rev ply off every sometimes degrade duck scale root sample slice arp";

#[derive(Debug)]
pub struct LangError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for LangError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "ligne {} : {}", self.line, self.msg)
    }
}

fn err<T>(line: usize, msg: impl Into<String>) -> Result<T, LangError> {
    Err(LangError { line, msg: msg.into() })
}

/// Ce que contient une feuille de motif une fois compilée.
#[derive(Clone, Copy, Debug)]
pub enum Value {
    Drum(Drum),
    Sample(u32),
    /// Hauteur MIDI (60 = do central).
    Note(f32),
    /// Tranche `slice` sur `of` d'un sample.
    Slice { sample: u32, slice: u16, of: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Drums,
    Synth(Wave),
}

#[derive(Clone, Copy, Debug)]
pub enum Shape {
    Sin,
    Tri,
    Saw,
    Sqr,
}

/// Valeur d'un paramètre, éventuellement animée dans le temps.
#[derive(Clone, Debug)]
pub enum Param {
    Const(f32),
    /// `<a b c>` : une valeur par cycle.
    Seq(Vec<f32>),
    /// `sin 200 2000 8` : oscille entre min et max sur N mesures.
    Lfo { shape: Shape, min: f32, max: f32, bars: f32 },
    /// `rand 0.2 0.8` : tirage à chaque note.
    Rand { min: f32, max: f32 },
}

impl Param {
    /// `pos` = position en cycles (mesures) depuis le début.
    pub fn at(&self, pos: f64) -> f32 {
        match self {
            Param::Const(v) => *v,
            Param::Seq(v) => v[(pos.floor() as i64).rem_euclid(v.len() as i64) as usize],
            Param::Lfo { shape, min, max, bars } => {
                let ph = (pos / *bars as f64).rem_euclid(1.0) as f32;
                let u = match shape {
                    Shape::Sin => 0.5 - 0.5 * (ph * std::f32::consts::TAU).cos(),
                    Shape::Tri => 1.0 - (2.0 * ph - 1.0).abs(),
                    Shape::Saw => ph,
                    Shape::Sqr => {
                        if ph < 0.5 { 0.0 } else { 1.0 }
                    }
                };
                min + (max - min) * u
            }
            Param::Rand { min, max } => min + (max - min) * hash01(pos.to_bits()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Params {
    pub gain: Param,
    pub pan: Param,
    pub lpf: Param,
    pub res: Param,
    pub hpf: Param,
    pub att: Param,
    pub dec: Param,
    pub sus: Param,
    pub rel: Param,
    pub env: Param,
    pub legato: Param,
    pub speed: Param,
    pub delay: Param,
    pub verb: Param,
    pub oct: Param,
    pub trans: Param,
    pub detune: Param,
    pub ratio: Param,
    pub index: Param,
    pub dist: Param,
    pub fit: Param,
    pub stretch: Param,
    pub cut: Param,
    pub begin: Param,
    pub end: Param,
    pub crush: Param,
    pub coarse: Param,
    /// Effets de piste (0 = sans) : appliqués sur le son de toute la piste.
    pub chorus: Param,
    pub phaser: Param,
}

impl Params {
    fn defaults(kind: TrackKind) -> Self {
        let drums = kind == TrackKind::Drums;
        let c = Param::Const;
        Params {
            gain: c(1.0),
            pan: c(0.0),
            lpf: c(20000.0),
            res: c(0.0),
            hpf: c(0.0),
            att: c(if drums { 0.001 } else { 0.005 }),
            dec: c(if drums { 1.0 } else { 0.15 }),
            sus: c(if drums { 1.0 } else { 0.6 }),
            rel: c(if drums { 0.05 } else { 0.15 }),
            env: c(0.0),
            legato: c(1.0),
            speed: c(1.0),
            delay: c(0.0),
            verb: c(0.0),
            oct: c(0.0),
            trans: c(0.0),
            detune: c(0.5),
            ratio: c(2.0),
            index: c(3.0),
            dist: c(0.0),
            fit: c(0.0),
            stretch: c(0.0),
            cut: c(0.0),
            begin: c(0.0),
            end: c(1.0),
            crush: c(0.0),
            coarse: c(0.0),
            chorus: c(0.0),
            phaser: c(0.0),
        }
    }

    fn slot(&mut self, k: &str) -> Option<&mut Param> {
        Some(match k {
            "gain" | "vol" => &mut self.gain,
            "pan" => &mut self.pan,
            "lpf" | "cutoff" => &mut self.lpf,
            "res" | "q" => &mut self.res,
            "hpf" => &mut self.hpf,
            "att" | "attack" => &mut self.att,
            "dec" | "decay" => &mut self.dec,
            "sus" | "sustain" => &mut self.sus,
            "rel" | "release" => &mut self.rel,
            "env" => &mut self.env,
            "legato" => &mut self.legato,
            "speed" | "tune" => &mut self.speed,
            "delay" => &mut self.delay,
            "verb" | "reverb" | "room" => &mut self.verb,
            "oct" => &mut self.oct,
            "trans" => &mut self.trans,
            "detune" => &mut self.detune,
            "ratio" => &mut self.ratio,
            "index" => &mut self.index,
            "dist" | "drive" => &mut self.dist,
            "fit" => &mut self.fit,
            "stretch" => &mut self.stretch,
            "cut" | "choke" => &mut self.cut,
            "begin" => &mut self.begin,
            "end" => &mut self.end,
            "crush" | "bits" => &mut self.crush,
            "coarse" => &mut self.coarse,
            "chorus" => &mut self.chorus,
            "phaser" => &mut self.phaser,
            _ => return None,
        })
    }
}

/// Source MIDI d'une affectation de contrôleur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiSrc {
    Cc(u8),
    Note(u8),
    /// Pitch bend (souvent le pitch fader des contrôleurs DJ), 14 bits.
    Bend,
}

/// Ce que déclenche un bouton / potentiomètre du contrôleur.
#[derive(Clone, Debug, PartialEq)]
pub enum MapAction {
    // Potentiomètres (CC, valeur continue)
    Filter,
    Fader(String),
    Eq(usize),
    Bpm(f32, f32),
    Xfade,
    /// Casque : dosage pré-écoute / master, et volume.
    CueMix,
    CueVol,
    // Boutons (notes)
    Mute(String),
    Solo(String),
    Kill(usize),
    Tap,
    Back,
    Play,
    Nudge(f32),
    Scene(String),
    Cue(String),
    // Decks (0 = A … 3 = D) : potentiomètres
    Vol(usize),
    DeckEq(usize, usize),
    DeckFilter(usize),
    /// Pitch fader : ± N %.
    Pitch(usize, f32),
    /// Jog (valeurs relatives) : freine / pousse en lecture, déplace à l'arrêt.
    Jog(usize),
    // Decks : boutons
    DeckPlay(usize),
    CuePoint(usize),
    Sync(usize),
    Keylock(usize),
    Hot(usize, u8),
    Loop(usize, f32),
    /// Boucle active ÷2 (0.5) ou ×2 (2).
    LoopScale(usize, f32),
    Jump(usize, f32),
    /// Écho du deck : marche / arrêt.
    Echo(usize),
    EchoOut(usize),
    /// Freinage vinyle.
    Brake(usize),
    /// Roll de N temps tant qu'on tient le bouton.
    Roll(usize, f32),
    /// Beat repeat des N derniers temps tant qu'on tient le bouton.
    Repeat(usize, f32),
    /// Freeze tant qu'on tient le bouton.
    Freeze(usize),
    /// Reverse (censor) tant qu'on tient le bouton.
    Reverse(usize),
    /// Mode slip : marche / arrêt.
    Slip(usize),
    /// Key sync : s'accorde au morceau qui joue (encore : tonalité d'origine).
    KeySync(usize),
    /// Pad 1 … 8.
    Pad(u8),
    /// Sampler : enregistre N mesures du master dans le pad (pad, mesures).
    Sample(u8, u8),
    Spinback(usize),
    /// Effet rythmique : 1 = gate, 2 = flanger (le même bouton le coupe).
    Fx(usize, u8),
    /// Dosage de l'effet rythmique (potard).
    FxAmt(usize),
    /// Potard sur une macro de console (`macro NOM …`).
    Macro(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mapping {
    pub src: MidiSrc,
    /// Canal MIDI (1-16) ; None = tous les canaux.
    pub ch: Option<u8>,
    pub action: MapAction,
}

/// Deck désigné par sa lettre.
pub fn deck_of(w: &str) -> Option<usize> {
    match w {
        "a" | "A" => Some(0),
        "b" | "B" => Some(1),
        "c" | "C" => Some(2),
        "d" | "D" => Some(3),
        _ => None,
    }
}

/// Une affectation réécrite comme dans un fichier (pour `learn`).
pub fn map_line(m: &Mapping) -> String {
    let src = match m.src {
        MidiSrc::Cc(n) => format!("cc {n}"),
        MidiSrc::Note(n) => format!("note {n}"),
        MidiSrc::Bend => "bend".into(),
    };
    let ch = m.ch.map(|c| format!(" ch {c}")).unwrap_or_default();
    let l = |d: usize| ["a", "b", "c", "d"][d.min(3)];
    let band = |b: usize| ["low", "mid", "high"][b.min(2)];
    let act = match &m.action {
        MapAction::Filter => "filter".into(),
        MapAction::Fader(t) => format!("fader {t}"),
        MapAction::Eq(b) => format!("eq {}", band(*b)),
        MapAction::Bpm(a, b) => format!("bpm {a} {b}"),
        MapAction::Xfade => "xfade".into(),
        MapAction::CueMix => "cuemix".into(),
        MapAction::CueVol => "cuevol".into(),
        MapAction::Mute(t) => format!("mute {t}"),
        MapAction::Solo(t) => format!("solo {t}"),
        MapAction::Kill(b) => format!("kill {}", band(*b)),
        MapAction::Tap => "tap".into(),
        MapAction::Back => "back".into(),
        MapAction::Play => "play".into(),
        MapAction::Nudge(ms) => format!("nudge {ms}"),
        MapAction::Scene(n) => format!("scene {n}"),
        MapAction::Cue(t) => format!("cue {t}"),
        MapAction::Vol(d) => format!("vol {}", l(*d)),
        MapAction::DeckEq(d, b) => format!("eq {} {}", l(*d), band(*b)),
        MapAction::DeckFilter(d) => format!("filter {}", l(*d)),
        MapAction::Pitch(d, r) => format!("pitch {} {r}", l(*d)),
        MapAction::Jog(d) => format!("jog {}", l(*d)),
        MapAction::DeckPlay(d) => format!("play {}", l(*d)),
        MapAction::CuePoint(d) => format!("cuepoint {}", l(*d)),
        MapAction::Sync(d) => format!("sync {}", l(*d)),
        MapAction::Keylock(d) => format!("keylock {}", l(*d)),
        MapAction::Hot(d, n) => format!("hot {} {n}", l(*d)),
        MapAction::Loop(d, b) => format!("loop {} {b}", l(*d)),
        MapAction::LoopScale(d, k) => format!("loop {} {}", l(*d), if *k < 1.0 { "/2" } else { "x2" }),
        MapAction::Jump(d, b) => format!("jump {} {b}", l(*d)),
        MapAction::Echo(d) => format!("echo {}", l(*d)),
        MapAction::EchoOut(d) => format!("echoout {}", l(*d)),
        MapAction::Brake(d) => format!("brake {}", l(*d)),
        MapAction::Roll(d, b) => format!("roll {} {}", l(*d), if *b < 1.0 { format!("1/{}", (1.0 / b).round()) } else { b.to_string() }),
        MapAction::Repeat(d, b) => format!("repeat {} {}", l(*d), if *b < 1.0 { format!("1/{}", (1.0 / b).round()) } else { b.to_string() }),
        MapAction::Freeze(d) => format!("freeze {}", l(*d)),
        MapAction::Reverse(d) => format!("reverse {}", l(*d)),
        MapAction::Slip(d) => format!("slip {}", l(*d)),
        MapAction::Pad(n) => format!("pad {n}"),
        MapAction::Sample(n, b) => format!("sample {n} {b}"),
        MapAction::Spinback(d) => format!("spinback {}", l(*d)),
        MapAction::KeySync(d) => format!("keysync {}", l(*d)),
        MapAction::Fx(d, k) => format!("fx {} {}", l(*d), if *k == 1 { "gate" } else { "flanger" }),
        MapAction::FxAmt(d) => format!("fxamt {}", l(*d)),
        MapAction::Macro(n) => format!("macro {n}"),
    };
    format!("map {src}{ch} {act}")
}

#[derive(Clone)]
pub struct Track {
    pub name: String,
    pub hash: u64,
    pub kind: TrackKind,
    pub pattern: Node<Value>,
    /// `every N op` et `sometimes P op` : quand chaque variation s'applique.
    pub vary: Vec<When>,
    /// Le motif de chaque combinaison de variations actives (toutes préparées à la lecture du
    /// fichier, pour ne rien construire sur le fil audio) : `variants[masque - 1]`.
    pub variants: Vec<Node<Value>>,
    pub params: Params,
    /// (indice de la piste source, profondeur) pour le sidechain.
    pub duck: Option<(usize, f32)>,
    pub muted: bool,
    /// Fader de live (0..1), appliqué en continu sur le son de la piste.
    pub fader: f32,
    /// Arpégiateur : les notes jouées ensemble sont égrenées sur leur pas.
    pub arp: Option<Arp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arp {
    Up,
    Down,
    /// Monte, puis descend au pas suivant.
    UpDown,
    Random,
}

impl Arp {
    const NAMES: &'static str = "up down updown random";
    fn from_name(s: &str) -> Option<Arp> {
        Some(match s {
            "up" => Arp::Up,
            "down" => Arp::Down,
            "updown" | "pingpong" => Arp::UpDown,
            "random" | "rand" => Arp::Random,
            _ => return None,
        })
    }
}

/// Quand une variation de piste s'applique.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// `every N` (la première mesure de chaque groupe de N), `every N+K` ou `every N last`.
    Every { n: u32, at: u32 },
    /// `sometimes P` : une mesure sur le tirage, le même à chaque passage.
    Chance { p: f32, seed: u64 },
}

impl When {
    pub fn hits(self, cyc: i64) -> bool {
        match self {
            When::Every { n, at } => cyc.rem_euclid(n as i64) == at as i64,
            When::Chance { p, seed } => crate::dsp::hash01((cyc as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed) < p,
        }
    }
}

/// Variations par piste (`every`, `sometimes`) : au-delà, le nombre de combinaisons à préparer double à chaque fois.
pub const MAX_VARY: usize = 4;

impl Track {
    pub fn query(&self, cyc: i64, out: &mut Vec<Event<Value>>) {
        let mask = self.vary.iter().enumerate().fold(0usize, |m, (j, w)| m | (usize::from(w.hits(cyc)) << j));
        let node = if mask == 0 { &self.pattern } else { &self.variants[mask - 1] };
        let start = out.len();
        node.query(cyc, 0.0, 1.0, out);
        if let Some(mode) = self.arp {
            arpeggiate(&mut out[start..], mode, cyc);
        }
    }
}

/// Égrène les notes qui commencent ensemble (un accord) sur la durée de leur pas.
/// Travaille sur place, sans allouer (appelé par le thread audio).
fn arpeggiate(evs: &mut [Event<Value>], mode: Arp, cyc: i64) {
    let pitch = |e: &Event<Value>| match e.v {
        Value::Note(n) => n,
        _ => 0.0,
    };
    evs.sort_unstable_by(|a, b| a.t.total_cmp(&b.t).then(pitch(a).total_cmp(&pitch(b))));
    let mut i = 0;
    let mut group = 0u64;
    while i < evs.len() {
        let mut j = i + 1;
        while j < evs.len() && (evs[j].t - evs[i].t).abs() < 1e-9 {
            j += 1;
        }
        let g = &mut evs[i..j];
        let n = g.len();
        if n > 1 {
            let down = match mode {
                Arp::Down => true,
                Arp::UpDown => (cyc as u64).wrapping_add(group) % 2 == 1,
                _ => false,
            };
            if down {
                g.reverse();
            }
            if mode == Arp::Random {
                // Mélange reproductible (même mesure, même ordre).
                for k in (1..n).rev() {
                    let r = crate::dsp::hash01((cyc as u64).wrapping_mul(0x9E37_79B9).wrapping_add(group * 131 + k as u64));
                    g.swap(k, ((r * (k + 1) as f32) as usize).min(k));
                }
            }
            let (t0, dur) = (g[0].t, g[0].dur / n as f64);
            for (k, e) in g.iter_mut().enumerate() {
                e.t = t0 + k as f64 * dur;
                e.dur = dur;
            }
        }
        group += 1;
        i = j;
    }
}

/// Intervalles (demi-tons) des accords nommés : `c3'min7`.
fn chord_intervals(name: &str) -> Option<&'static [i32]> {
    Some(match name {
        "maj" | "major" | "M" => &[0, 4, 7],
        "min" | "minor" | "m" => &[0, 3, 7],
        "dim" => &[0, 3, 6],
        "aug" => &[0, 4, 8],
        "sus2" => &[0, 2, 7],
        "sus4" | "sus" => &[0, 5, 7],
        "five" | "5" => &[0, 7],
        "six" | "6" => &[0, 4, 7, 9],
        "m6" | "min6" => &[0, 3, 7, 9],
        "7" | "dom7" => &[0, 4, 7, 10],
        "maj7" | "M7" => &[0, 4, 7, 11],
        "min7" | "m7" => &[0, 3, 7, 10],
        "dim7" => &[0, 3, 6, 9],
        "m7b5" => &[0, 3, 6, 10],
        "9" | "dom9" => &[0, 4, 7, 10, 14],
        "maj9" => &[0, 4, 7, 11, 14],
        "min9" | "m9" => &[0, 3, 7, 10, 14],
        "add9" => &[0, 4, 7, 14],
        "min11" | "m11" => &[0, 3, 7, 10, 14, 17],
        _ => return None,
    })
}

pub const CHORD_NAMES: &str = "maj min dim aug sus2 sus4 five six m6 7 maj7 min7 dim7 m7b5 9 maj9 min9 add9 min11";

/// `c3'min7` → les notes de l'accord ; `c3'min7'1` → 1er renversement (la basse monte d'une octave).
fn chord_notes(w: &str) -> Result<Option<Vec<f32>>, String> {
    let mut parts = w.split('\'');
    let root = parts.next().unwrap_or("");
    let Some(kind) = parts.next() else { return Ok(None) };
    let Some(root) = parse_note(root) else { return Err(format!("accord '{w}' : note de base invalide (ex. c3'min7)")) };
    let Some(iv) = chord_intervals(kind) else {
        return Err(format!("accord inconnu '{kind}' dans '{w}' (choix : {CHORD_NAMES}){}", did_you_mean(kind, CHORD_NAMES.split(' '))));
    };
    let mut notes: Vec<f32> = iv.iter().map(|i| root + *i as f32).collect();
    if let Some(inv) = parts.next() {
        let k: usize = inv.parse().map_err(|_| format!("accord '{w}' : renversement attendu en chiffre, ex. c3'min7'1"))?;
        for _ in 0..k.min(notes.len() * 3) {
            let low = notes.remove(0);
            notes.push(low + 12.0);
        }
    }
    if parts.next().is_some() {
        return Err(format!("accord '{w}' : forme attendue note'accord'renversement"));
    }
    Ok(Some(notes))
}

pub struct Set {
    pub bpm: f32,
    pub swing: f32,
    pub quant: u32,
    /// En temps (noires).
    pub delay_time: f32,
    pub delay_fb: f32,
    pub master: f32,
    pub tracks: Vec<Track>,
    pub bank: Arc<SampleBank>,
    pub solo: Option<u64>,
    /// Affectations du contrôleur MIDI (`map cc 21 filter`).
    pub maps: Vec<Mapping>,
    /// Remarques non bloquantes (« ligne 4 : … ») : le code joue quand même.
    pub warnings: Vec<String>,
    /// Scènes : `scene drop kick hats bass` → nom et pistes qui jouent.
    pub scenes: Vec<(String, Vec<String>)>,
}

impl Set {
    pub fn audible(&self, i: usize) -> bool {
        let t = &self.tracks[i];
        !t.muted && self.solo.is_none_or(|h| h == t.hash)
    }
}

pub fn name_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

#[derive(Debug, Clone)]
enum Tok {
    Word(String),
    Str { text: String, line: usize, col: usize },
    Angle(String),
}

fn tokenize(raw: &str, ln: usize, out: &mut Vec<Tok>) -> Result<(), LangError> {
    let cs: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && cs.get(i + 1) == Some(&'/') {
            break;
        } else if c == '"' || c == '<' {
            let close = if c == '"' { '"' } else { '>' };
            let st = i + 1;
            let Some(len) = cs[st..].iter().position(|&x| x == close) else {
                return err(ln, format!("'{close}' fermant manquant"));
            };
            let text: String = cs[st..st + len].iter().collect();
            out.push(if c == '"' { Tok::Str { text, line: ln, col: st + 1 } } else { Tok::Angle(text) });
            i = st + len + 1;
        } else {
            let st = i;
            while i < cs.len() && !cs[i].is_whitespace() && cs[i] != '"' && cs[i] != '<' && !(cs[i] == '/' && cs.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            out.push(Tok::Word(cs[st..i].iter().collect()));
        }
    }
    Ok(())
}

/// `let NOM = …` ou `preset NOM = …` : une définition (le `=` évite toute confusion avec une piste nommée `let`).
fn definition(toks: &[Tok]) -> Option<(&'static str, &str)> {
    let (Some(Tok::Word(k)), Some(Tok::Word(name)), Some(Tok::Word(eq))) = (toks.first(), toks.get(1), toks.get(2)) else { return None };
    let kind = match k.to_lowercase().as_str() {
        "let" => "let",
        "preset" => "preset",
        _ => return None,
    };
    (eq == "=").then_some((kind, name.as_str()))
}

/// Les variables s'emboîtent (`let b = "$a $a"`) : borne contre une explosion de taille.
const MAX_EXPANSION: usize = 64 * 1024;

fn var_name_ok(n: &str) -> bool {
    n.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') && n.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Remplace `$nom` (et `preset nom` sur une piste) par ce que `let`/`preset` a défini plus haut.
fn expand(toks: Vec<Tok>, vars: &[(String, Vec<Tok>)], ln: usize) -> Result<Vec<Tok>, LangError> {
    let find = |name: &str| -> Result<&Vec<Tok>, LangError> {
        vars.iter().find(|(n, _)| n == name).map(|(_, v)| v).ok_or_else(|| LangError {
            line: ln,
            msg: format!("variable '{name}' inconnue (définis-la plus haut : let {name} = \"…\"){}", did_you_mean(name, vars.iter().map(|(n, _)| n.as_str()))),
        })
    };
    // Dans un motif : un motif devient un groupe `[…]` (il garde la place d'un pas), des mots restent des mots.
    let inline = |text: &str| -> Result<String, LangError> {
        if !text.contains('$') {
            return Ok(text.to_string());
        }
        let cs: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < cs.len() {
            if cs[i] != '$' {
                out.push(cs[i]);
                i += 1;
                continue;
            }
            let st = i + 1;
            let mut e = st;
            while e < cs.len() && (cs[e].is_alphanumeric() || cs[e] == '_') {
                e += 1;
            }
            let name: String = cs[st..e].iter().collect();
            if name.is_empty() {
                return err(ln, "'$' seul dans un motif : écris $nom d'une variable définie par let");
            }
            let parts: Vec<String> = find(&name)?
                .iter()
                .map(|t| match t {
                    Tok::Str { text, .. } => format!("[{text}]"),
                    Tok::Angle(text) => format!("<{text}>"),
                    Tok::Word(w) => w.clone(),
                })
                .collect();
            out.push_str(&parts.join(" "));
            if out.len() > MAX_EXPANSION {
                return err(ln, format!("motif trop long une fois les variables remplacées (plus de {MAX_EXPANSION} caractères)"));
            }
            i = e;
        }
        Ok(out)
    };
    let mut out = Vec::with_capacity(toks.len());
    let mut it = toks.into_iter().peekable();
    let mut first = true;
    while let Some(t) = it.next() {
        match t {
            Tok::Word(w) if w.starts_with('$') && w.len() > 1 => out.extend(find(&w[1..])?.iter().cloned()),
            // `preset nom` après le nom de la piste (jamais en tête : une piste peut s'appeler preset).
            Tok::Word(w) if !first && w.eq_ignore_ascii_case("preset") && matches!(it.peek(), Some(Tok::Word(_))) => {
                let Some(Tok::Word(name)) = it.next() else { unreachable!() };
                out.extend(find(&name)?.iter().cloned());
            }
            Tok::Str { text, line, col } => out.push(Tok::Str { text: inline(&text)?, line, col }),
            Tok::Angle(text) => out.push(Tok::Angle(inline(&text)?)),
            t => out.push(t),
        }
        first = false;
        if out.len() > MAX_EXPANSION / 16 {
            return err(ln, "ligne trop longue une fois les variables remplacées");
        }
    }
    Ok(out)
}

/// Compile un set complet. Ne touche à rien en cas d'erreur : l'ancien set continue de jouer.
pub fn parse(src: &str, bank: Arc<SampleBank>) -> Result<Set, LangError> {
    let mut stmts: Vec<(usize, Vec<Tok>)> = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let mut toks = Vec::new();
        tokenize(raw, i + 1, &mut toks)?;
        if toks.is_empty() {
            continue;
        }
        let indented = raw.starts_with(char::is_whitespace);
        match stmts.last_mut() {
            Some((_, prev)) if indented => prev.extend(toks),
            _ => stmts.push((i + 1, toks)),
        }
    }

    let mut set = Set {
        bpm: 120.0,
        swing: 0.0,
        quant: 1,
        delay_time: 0.75,
        delay_fb: 0.4,
        master: 1.0,
        tracks: Vec::new(),
        bank: bank.clone(),
        solo: None,
        maps: Vec::new(),
        warnings: Vec::new(),
        scenes: Vec::new(),
    };
    let mut scene_lines: Vec<usize> = Vec::new();
    let mut ducks: Vec<(usize, String, f32, usize)> = Vec::new();
    let mut map_lines: Vec<usize> = Vec::new();
    // Variables et presets, dans l'ordre du fichier : une définition sert aux lignes qui suivent.
    let mut vars: Vec<(String, Vec<Tok>)> = Vec::new();

    for (ln, toks) in stmts {
        if let Some((kind, name)) = definition(&toks) {
            if !var_name_ok(name) {
                return err(ln, format!("{kind} : nom invalide '{name}' (lettres, chiffres et _)"));
            }
            if vars.iter().any(|(n, _)| n == name) {
                return err(ln, format!("{kind} : '{name}' est défini deux fois"));
            }
            let name = name.to_string();
            let value = expand(toks[3..].to_vec(), &vars, ln)?;
            if value.is_empty() {
                return err(ln, format!("{kind} {name} = … : valeur manquante (un motif entre guillemets, un nombre ou des paramètres)"));
            }
            vars.push((name, value));
            continue;
        }
        let toks = expand(toks, &vars, ln)?;
        let first = match &toks[0] {
            Tok::Word(w) => w.to_lowercase(),
            _ => return err(ln, "une ligne commence par un nom de piste ou un réglage (bpm, swing…)"),
        };
        if first == "scene" {
            let mut i = 1;
            let name = word_at(&toks, &mut i, ln, "scene")?;
            let mut names = Vec::new();
            while i < toks.len() {
                names.push(word_at(&toks, &mut i, ln, "scene")?);
            }
            if set.scenes.iter().any(|(n, _)| *n == name) {
                return err(ln, format!("la scène '{name}' est définie deux fois"));
            }
            if name == "all" {
                return err(ln, "'all' est réservé : `scene all` remet toutes les pistes");
            }
            set.scenes.push((name, names));
            scene_lines.push(ln);
            continue;
        }
        if first == "map" {
            set.maps.push(parse_map(&toks, ln)?);
            map_lines.push(ln);
            continue;
        }
        if MASTER_KEYS.contains(&first.as_str()) {
            if toks.len() != 2 {
                return err(ln, format!("'{first}' attend une seule valeur, ex. {first} 1"));
            }
            let v = num(&toks[1], ln, &first)?;
            match first.as_str() {
                "bpm" => {
                    if !(20.0..=400.0).contains(&v) {
                        return err(ln, "bpm doit être entre 20 et 400");
                    }
                    set.bpm = v;
                }
                "swing" => set.swing = v.clamp(0.0, 0.9),
                "quant" => set.quant = (v.max(1.0)) as u32,
                "delaytime" => set.delay_time = v.clamp(0.01, 8.0),
                "delayfb" => set.delay_fb = v.clamp(0.0, 0.95),
                _ => set.master = v.max(0.0),
            }
            let clamped = match first.as_str() {
                "swing" => Some(set.swing),
                "delayfb" => Some(set.delay_fb),
                "delaytime" => Some(set.delay_time),
                _ => None,
            };
            if let Some(c) = clamped.filter(|c| *c != v) {
                set.warnings.push(format!("ligne {ln} : {first} {v} ramené à {c}"));
            }
            if first == "master" && v == 0.0 {
                set.warnings.push(format!("ligne {ln} : master 0 — rien ne sort"));
            }
            continue;
        }
        let (track, duck) = match parse_track(&first, &toks, ln, &bank, &mut set.warnings) {
            Ok(t) => t,
            // « bmp 128 » : sans motif entre guillemets, c'est sûrement un réglage mal tapé.
            Err(e) if toks.iter().all(|t| matches!(t, Tok::Word(_))) => match suggest(&first, MASTER_KEYS.iter().copied().chain(["map"])) {
                Some(k) => return err(ln, format!("réglage inconnu '{first}' — tu voulais dire « {k} » ?")),
                None => return Err(e),
            },
            Err(e) => return Err(e),
        };
        if set.tracks.iter().any(|t| t.name == track.name) {
            return err(ln, format!("la piste '{}' est définie deux fois", track.name));
        }
        if set.tracks.len() >= MAX_TRACKS {
            return err(ln, format!("{MAX_TRACKS} pistes maximum"));
        }
        if let Some((src, amt)) = duck {
            ducks.push((set.tracks.len(), src, amt, ln));
        }
        set.tracks.push(track);
    }

    for (ti, src, amt, ln) in ducks {
        let Some(si) = set.tracks.iter().position(|t| t.name == src) else {
            let names: Vec<&str> = set.tracks.iter().map(|t| t.name.as_str()).collect();
            return err(ln, format!("duck : piste '{src}' introuvable{}", did_you_mean(&src, names)));
        };
        if si != ti {
            set.tracks[ti].duck = Some((si, amt.clamp(0.0, 1.0)));
        } else {
            set.warnings.push(format!("ligne {ln} : une piste ne peut pas se « duck » elle-même — ignoré"));
        }
    }
    for ((name, names), ln) in set.scenes.iter().zip(scene_lines) {
        for t in names {
            if !set.tracks.iter().any(|x| &x.name == t) {
                let all: Vec<&str> = set.tracks.iter().map(|t| t.name.as_str()).collect();
                return err(ln, format!("scène '{name}' : piste '{t}' introuvable{}", did_you_mean(t, all)));
            }
        }
    }
    for (k, (m, ln)) in set.maps.iter().zip(&map_lines).enumerate() {
        if set.maps[..k].iter().any(|o| o.src == m.src && o.ch == m.ch) {
            let what = match m.src {
                MidiSrc::Cc(n) => format!("cc {n}"),
                MidiSrc::Note(n) => format!("note {n}"),
                MidiSrc::Bend => "bend".into(),
            };
            set.warnings.push(format!("ligne {ln} : {what} est affecté plusieurs fois (toutes les actions s'appliquent)"));
        }
    }
    for (m, ln) in set.maps.iter().zip(map_lines.iter().copied()) {
        if let MapAction::Scene(sc) = &m.action
            && sc != "all"
            && !set.scenes.iter().any(|(n, _)| n == sc)
        {
            let all: Vec<&str> = set.scenes.iter().map(|(n, _)| n.as_str()).collect();
            return err(ln, format!("map : scène '{sc}' introuvable{}", did_you_mean(sc, all)));
        }
    }
    for (m, ln) in set.maps.iter().zip(map_lines) {
        if let MapAction::Fader(t) | MapAction::Mute(t) | MapAction::Solo(t) = &m.action
            && !set.tracks.iter().any(|x| &x.name == t)
        {
            let names: Vec<&str> = set.tracks.iter().map(|t| t.name.as_str()).collect();
            return err(ln, format!("map : piste '{t}' introuvable{}", did_you_mean(t, names)));
        }
    }
    Ok(set)
}

const MAP_HELP: &str = "map cc N [ch C] filter [D] | fader PISTE | eq [D] low|mid|high | bpm MIN MAX | xfade | cuemix | cuevol | fxamt D | macro NOM | vol D | pitch D 8 | jog D ; map note N [ch C] mute PISTE | solo PISTE | kill low|mid|high | tap | back | play [D] | nudge MS | scene NOM | cue a|b|c|d|PISTE|off | cuepoint D | sync D | keylock D | hot D 1..8 | loop D 4 | loop D /2 | loop D x2 | jump D -16 | echo D | echoout D | brake D | roll D 1/4 | repeat D 1/2 | freeze D | slip D | pad 1..8 | sample 1..8 [4] | keysync D | spinback D | fx D gate|flanger ; map bend [ch C] pitch D 8   (D = deck a, b, c ou d)";

fn parse_map(toks: &[Tok], ln: usize) -> Result<Mapping, LangError> {
    let mut i = 1;
    let kind = word_at(toks, &mut i, ln, "map")?;
    let src = if kind == "bend" {
        MidiSrc::Bend
    } else {
        let n = num_at(toks, &mut i, ln, "map")?;
        if !(0.0..=127.0).contains(&n) || n.fract() != 0.0 {
            return err(ln, "map : numéro MIDI entre 0 et 127");
        }
        match kind.as_str() {
            "cc" => MidiSrc::Cc(n as u8),
            "note" => MidiSrc::Note(n as u8),
            _ => return err(ln, format!("map : 'cc', 'note' ou 'bend' attendu ({MAP_HELP})")),
        }
    };
    let mut ch = None;
    if matches!(toks.get(i), Some(Tok::Word(w)) if w == "ch") {
        i += 1;
        let c = num_at(toks, &mut i, ln, "ch")?;
        if !(1.0..=16.0).contains(&c) || c.fract() != 0.0 {
            return err(ln, "map : canal MIDI entre 1 et 16");
        }
        ch = Some(c as u8);
    }
    let what = word_at(toks, &mut i, ln, "map")?;
    let band_of = |w: &str| -> Result<usize, LangError> {
        match w {
            "low" => Ok(0),
            "mid" => Ok(1),
            "high" => Ok(2),
            b => err(ln, format!("map : bande '{b}' inconnue (low, mid, high)")),
        }
    };
    // Deck facultatif (filter, eq, play) : présent si le mot suivant est une lettre de deck.
    let opt_deck = |i: &mut usize| -> Option<usize> {
        match toks.get(*i) {
            Some(Tok::Word(w)) => deck_of(w).inspect(|_| *i += 1),
            _ => None,
        }
    };
    let deck = |i: &mut usize| -> Result<usize, LangError> {
        let w = word_at(toks, i, ln, &what)?;
        deck_of(&w).map_or_else(|| err(ln, format!("map {what} : deck a, b, c ou d attendu, pas '{w}'")), Ok)
    };
    let action = match (src, what.as_str()) {
        (MidiSrc::Bend, "pitch") => {
            let d = deck(&mut i)?;
            MapAction::Pitch(d, num_at(toks, &mut i, ln, "pitch")?)
        }
        (MidiSrc::Bend, w) => return err(ln, format!("map bend : seul « pitch D N » s'y affecte, pas '{w}'")),
        (MidiSrc::Cc(_), "filter") => match opt_deck(&mut i) {
            Some(d) => MapAction::DeckFilter(d),
            None => MapAction::Filter,
        },
        (MidiSrc::Cc(_), "fader") => MapAction::Fader(word_at(toks, &mut i, ln, "fader")?),
        (MidiSrc::Cc(_), "eq") => match opt_deck(&mut i) {
            Some(d) => MapAction::DeckEq(d, band_of(&word_at(toks, &mut i, ln, "eq")?)?),
            None => MapAction::Eq(band_of(&word_at(toks, &mut i, ln, "eq")?)?),
        },
        (MidiSrc::Cc(_), "bpm") => {
            let lo = num_at(toks, &mut i, ln, "bpm")?;
            let hi = num_at(toks, &mut i, ln, "bpm")?;
            MapAction::Bpm(lo.clamp(20.0, 400.0), hi.clamp(20.0, 400.0))
        }
        (MidiSrc::Cc(_), "xfade") => MapAction::Xfade,
        (MidiSrc::Cc(_), "cuemix") => MapAction::CueMix,
        (MidiSrc::Cc(_), "cuevol") => MapAction::CueVol,
        (MidiSrc::Cc(_), "vol") => MapAction::Vol(deck(&mut i)?),
        (MidiSrc::Cc(_), "pitch") => {
            let d = deck(&mut i)?;
            MapAction::Pitch(d, num_at(toks, &mut i, ln, "pitch")?)
        }
        (MidiSrc::Cc(_), "jog") => MapAction::Jog(deck(&mut i)?),
        (MidiSrc::Note(_), "mute") => MapAction::Mute(word_at(toks, &mut i, ln, "mute")?),
        (MidiSrc::Note(_), "solo") => MapAction::Solo(word_at(toks, &mut i, ln, "solo")?),
        (MidiSrc::Note(_), "kill") => MapAction::Kill(band_of(&word_at(toks, &mut i, ln, "kill")?)?),
        (MidiSrc::Note(_), "tap") => MapAction::Tap,
        (MidiSrc::Note(_), "back") => MapAction::Back,
        (MidiSrc::Note(_), "play") => match opt_deck(&mut i) {
            Some(d) => MapAction::DeckPlay(d),
            None => MapAction::Play,
        },
        (MidiSrc::Note(_), "nudge") => MapAction::Nudge(num_at(toks, &mut i, ln, "nudge")?),
        (MidiSrc::Note(_), "scene") => MapAction::Scene(word_at(toks, &mut i, ln, "scene")?),
        (MidiSrc::Note(_), "cue") => MapAction::Cue(word_at(toks, &mut i, ln, "cue")?),
        (MidiSrc::Note(_), "cuepoint") => MapAction::CuePoint(deck(&mut i)?),
        (MidiSrc::Note(_), "sync") => MapAction::Sync(deck(&mut i)?),
        (MidiSrc::Note(_), "keylock" | "key") => MapAction::Keylock(deck(&mut i)?),
        (MidiSrc::Note(_), "hot") => {
            let d = deck(&mut i)?;
            let n = num_at(toks, &mut i, ln, "hot")?;
            if !(1.0..=8.0).contains(&n) || n.fract() != 0.0 {
                return err(ln, "map hot : numéro de 1 à 8");
            }
            MapAction::Hot(d, n as u8)
        }
        (MidiSrc::Note(_), "loop") => {
            let d = deck(&mut i)?;
            match toks.get(i) {
                Some(Tok::Word(w)) if matches!(w.as_str(), "/2" | "half") => {
                    i += 1;
                    MapAction::LoopScale(d, 0.5)
                }
                Some(Tok::Word(w)) if matches!(w.as_str(), "x2" | "*2" | "double") => {
                    i += 1;
                    MapAction::LoopScale(d, 2.0)
                }
                _ => MapAction::Loop(d, num_at(toks, &mut i, ln, "loop")?.max(0.0)),
            }
        }
        (MidiSrc::Note(_), "echo") => MapAction::Echo(deck(&mut i)?),
        (MidiSrc::Note(_), "echoout") => MapAction::EchoOut(deck(&mut i)?),
        (MidiSrc::Note(_), "brake") => MapAction::Brake(deck(&mut i)?),
        (MidiSrc::Note(_), "slip") => MapAction::Slip(deck(&mut i)?),
        (MidiSrc::Note(_), "keysync") => MapAction::KeySync(deck(&mut i)?),
        (MidiSrc::Note(_), "spinback") => MapAction::Spinback(deck(&mut i)?),
        (MidiSrc::Note(_), "pad") => {
            let n = num_at(toks, &mut i, ln, "pad")?;
            if !(1.0..=8.0).contains(&n) || n.fract() != 0.0 {
                return err(ln, "map pad : numéro de 1 à 8");
            }
            MapAction::Pad(n as u8)
        }
        (MidiSrc::Note(_), "sample") => {
            let n = num_at(toks, &mut i, ln, "sample")?;
            if !(1.0..=8.0).contains(&n) || n.fract() != 0.0 {
                return err(ln, "map sample : pad de 1 à 8");
            }
            // Mesures : facultatif (4).
            let bars = match toks.get(i) {
                Some(Tok::Word(w)) if w.parse::<u8>().is_ok_and(|b| (1..=16).contains(&b)) => {
                    i += 1;
                    w.parse::<u8>().unwrap_or(4)
                }
                _ => 4,
            };
            MapAction::Sample(n as u8, bars)
        }
        (MidiSrc::Note(_), "fx") => {
            let d = deck(&mut i)?;
            match word_at(toks, &mut i, ln, "fx")?.as_str() {
                "gate" => MapAction::Fx(d, 1),
                "flanger" => MapAction::Fx(d, 2),
                w => return err(ln, format!("map fx : gate ou flanger, pas « {w} »")),
            }
        }
        (MidiSrc::Cc(_), "fxamt") => MapAction::FxAmt(deck(&mut i)?),
        (MidiSrc::Cc(_), "macro") => MapAction::Macro(word_at(toks, &mut i, ln, "macro")?),
        (MidiSrc::Note(_), "freeze") => MapAction::Freeze(deck(&mut i)?),
        (MidiSrc::Note(_), "reverse" | "censor") => MapAction::Reverse(deck(&mut i)?),
        (MidiSrc::Note(_), w @ ("roll" | "repeat")) => {
            let d = deck(&mut i)?;
            let b = match toks.get(i) {
                Some(Tok::Word(w)) if w.contains('/') => {
                    i += 1;
                    let (a, b) = w.split_once('/').unwrap_or(("1", "4"));
                    match (a.parse::<f32>(), b.parse::<f32>()) {
                        (Ok(a), Ok(b)) if b > 0.0 => a / b,
                        _ => return err(ln, format!("map {w} : taille en temps, ex. 1/4")),
                    }
                }
                _ => num_at(toks, &mut i, ln, w)?,
            };
            let max = if w == "roll" { 4.0 } else { 8.0 };
            if !(1.0 / 32.0..=max).contains(&b) {
                return err(ln, format!("map {w} : de 1/32 à {max} temps"));
            }
            if w == "roll" { MapAction::Roll(d, b) } else { MapAction::Repeat(d, b) }
        }
        (MidiSrc::Note(_), "jump") => {
            let d = deck(&mut i)?;
            MapAction::Jump(d, num_at(toks, &mut i, ln, "jump")?)
        }
        (_, w) => {
            let k = if matches!(src, MidiSrc::Cc(_)) { "un potentiomètre (cc)" } else { "un bouton (note)" };
            return err(ln, format!("map : '{w}' ne s'affecte pas à {k} ({MAP_HELP})"));
        }
    };
    if i < toks.len() {
        return err(ln, "map : trop de valeurs");
    }
    Ok(Mapping { src, ch, action })
}

#[derive(Clone, Copy)]
enum Op {
    Rev,
    /// Facteur de vitesse : `fast 2` vaut 2, `slow 2` vaut 0.5.
    Speed(f64),
    Mute,
    Degrade(f32),
    Ply(u32),
    /// Copie décalée (fraction de mesure), transposée (demi-tons).
    Off(f64, f32),
}

/// Opérations de `every` et de `sometimes`.
const OPS: [&str; 7] = ["rev", "fast", "slow", "mute", "degrade", "ply", "off"];

impl Op {
    fn apply(self, n: Node<Value>) -> Node<Value> {
        match self {
            Op::Rev => Node::Rev(Box::new(n)),
            Op::Speed(f) => pattern::speed(n, f),
            Op::Mute => Node::Rest,
            Op::Degrade(p) => Node::Degrade(Box::new(n), p, 0xD15C),
            Op::Ply(k) => Node::Ply(Box::new(n), k),
            Op::Off(d, semis) => {
                let copy = if semis == 0.0 {
                    n.clone()
                } else {
                    let up: Result<Node<Value>, ()> = n.try_map(&mut |v: &Value| {
                        Ok(match *v {
                            Value::Note(x) => Value::Note(x + semis),
                            other => other,
                        })
                    });
                    up.unwrap_or_else(|_| n.clone())
                };
                Node::Stack(vec![n, Node::Shift(Box::new(copy), d)])
            }
        }
    }

    /// Lit une opération à partir de son nom (`fast 2`, `off 1/8 12`…).
    fn parse(word: &str, toks: &[Tok], i: &mut usize, ln: usize, ctx: &str) -> Result<Op, LangError> {
        Ok(match word {
            "rev" => Op::Rev,
            "fast" => Op::Speed(speed_at(toks, i, ln, "fast")?),
            "slow" => Op::Speed(1.0 / speed_at(toks, i, ln, "slow")?),
            "mute" => Op::Mute,
            "degrade" => Op::Degrade(num_at(toks, i, ln, "degrade")?.clamp(0.0, 1.0)),
            "ply" => {
                let k = int_at(toks, i, ln, "ply")?;
                if k > 16 {
                    return err(ln, "'ply' : 16 répétitions au plus");
                }
                Op::Ply(k)
            }
            "off" => {
                let d = time_at(toks, i, ln)?;
                // Un nombre juste après : la copie est transposée d'autant de demi-tons.
                let semis = match toks.get(*i) {
                    Some(Tok::Word(w)) if w.parse::<f32>().is_ok() => {
                        *i += 1;
                        w.parse::<f32>().unwrap().clamp(-48.0, 48.0)
                    }
                    _ => 0.0,
                };
                Op::Off(d, semis)
            }
            o => return err(ln, format!("{ctx} : opération inconnue '{o}' ({}){}", "rev, fast N, slow N, mute, degrade P, ply N, off T", did_you_mean(o, OPS))),
        })
    }
}

/// Facteur de `fast` ou `slow` : un entier (`2`) ou un nombre à virgule (`1.5`).
fn speed_at(toks: &[Tok], i: &mut usize, ln: usize, what: &str) -> Result<f64, LangError> {
    let v = num_at(toks, i, ln, what)? as f64;
    if !(v.is_finite() && v > 0.0) || (v.fract() != 0.0 && !(0.01..=256.0).contains(&v)) {
        return err(ln, format!("'{what}' attend un nombre positif (ex. 2 ou 1.5)"));
    }
    Ok(v)
}

/// Le décalage de `off`, en fraction de mesure : `1/8`, `0.125`, `-1/16`.
fn time_at(toks: &[Tok], i: &mut usize, ln: usize) -> Result<f64, LangError> {
    let Some(Tok::Word(w)) = toks.get(*i) else { return err(ln, "'off' attend un décalage en fraction de mesure (ex. off 1/8)") };
    *i += 1;
    let v = match w.split_once('/') {
        Some((a, b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(a), Ok(b)) if b != 0.0 => Some(a / b),
            _ => None,
        },
        None => w.parse::<f64>().ok(),
    };
    match v {
        Some(v) if v.is_finite() && v != 0.0 && v.abs() < 1.0 => Ok(v),
        Some(_) => err(ln, "'off' : le décalage doit rester dans la mesure (entre -1 et 1, pas 0), ex. off 1/8"),
        None => err(ln, format!("'off' : décalage illisible '{w}' (ex. off 1/8 ou off 0.125)")),
    }
}

/// `every 4`, `every 4+3` ou `every 4 last` : la longueur du groupe et la mesure visée dedans.
fn every_at(toks: &[Tok], i: &mut usize, ln: usize) -> Result<(u32, u32), LangError> {
    let Some(Tok::Word(w)) = toks.get(*i) else { return err(ln, "valeur manquante après 'every'") };
    *i += 1;
    let bad = || err(ln, format!("'every' attend un nombre de mesures (`every 4`), avec un décalage au besoin (`every 4+3`, `every 4 last`) — trouvé '{w}'"));
    let (n, mut at) = match w.split_once('+') {
        Some((n, k)) => match (n.parse::<u32>(), k.parse::<u32>()) {
            (Ok(n), Ok(k)) => (n, k),
            _ => return bad(),
        },
        None => match w.parse::<u32>() {
            Ok(n) => (n, 0),
            Err(_) => return bad(),
        },
    };
    if n == 0 {
        return err(ln, "'every' attend un entier ≥ 1");
    }
    if at >= n {
        return err(ln, format!("'every {n}+{at}' : le décalage va de 0 à {}", n - 1));
    }
    if matches!(toks.get(*i), Some(Tok::Word(l)) if l.eq_ignore_ascii_case("last")) {
        *i += 1;
        at = n - 1;
    }
    Ok((n, at))
}

fn num(t: &Tok, ln: usize, what: &str) -> Result<f32, LangError> {
    match t {
        Tok::Word(w) => w.parse().or_else(|_| err(ln, format!("'{what}' : nombre attendu, trouvé '{w}'"))),
        _ => err(ln, format!("'{what}' : nombre attendu")),
    }
}

fn num_at(toks: &[Tok], i: &mut usize, ln: usize, what: &str) -> Result<f32, LangError> {
    let Some(t) = toks.get(*i) else { return err(ln, format!("valeur manquante après '{what}'")) };
    *i += 1;
    num(t, ln, what)
}

fn int_at(toks: &[Tok], i: &mut usize, ln: usize, what: &str) -> Result<u32, LangError> {
    let v = num_at(toks, i, ln, what)?;
    if v < 1.0 || v.fract() != 0.0 {
        return err(ln, format!("'{what}' attend un entier ≥ 1"));
    }
    Ok(v as u32)
}

fn word_at(toks: &[Tok], i: &mut usize, ln: usize, what: &str) -> Result<String, LangError> {
    match toks.get(*i) {
        Some(Tok::Word(w)) => {
            *i += 1;
            Ok(w.to_lowercase())
        }
        _ => err(ln, format!("mot attendu après '{what}'")),
    }
}

fn parse_param(toks: &[Tok], i: &mut usize, ln: usize, key: &str) -> Result<Param, LangError> {
    match toks.get(*i) {
        Some(Tok::Angle(s)) => {
            *i += 1;
            let vals: Result<Vec<f32>, _> = s.split_whitespace().map(str::parse).collect();
            match vals {
                Ok(v) if !v.is_empty() => Ok(Param::Seq(v)),
                _ => err(ln, format!("'{key}' : <…> doit contenir des nombres, ex. <200 800>")),
            }
        }
        Some(Tok::Word(w)) => {
            let shape = match w.as_str() {
                "sin" => Some(Shape::Sin),
                "tri" => Some(Shape::Tri),
                "saw" => Some(Shape::Saw),
                "sqr" => Some(Shape::Sqr),
                _ => None,
            };
            if let Some(shape) = shape {
                *i += 1;
                let min = num_at(toks, i, ln, key)?;
                let max = num_at(toks, i, ln, key)?;
                let bars = match toks.get(*i) {
                    Some(Tok::Word(b)) if b.parse::<f32>().is_ok() => {
                        *i += 1;
                        b.parse::<f32>().unwrap().max(0.01)
                    }
                    _ => 1.0,
                };
                Ok(Param::Lfo { shape, min, max, bars })
            } else if w == "rand" {
                *i += 1;
                let min = num_at(toks, i, ln, key)?;
                let max = num_at(toks, i, ln, key)?;
                Ok(Param::Rand { min, max })
            } else {
                Ok(Param::Const(num_at(toks, i, ln, key)?))
            }
        }
        _ => err(ln, format!("valeur attendue après '{key}'")),
    }
}

fn parse_track(name: &str, toks: &[Tok], ln: usize, bank: &SampleBank, warns: &mut Vec<String>) -> Result<(Track, Option<(String, f32)>), LangError> {
    let name = name.trim_end_matches(':').to_string();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return err(ln, format!("nom de piste invalide '{name}' (lettres, chiffres, _ ou -)"));
    }
    let mut i = 1;
    let mut kind = TrackKind::Drums;
    if let Some(Tok::Word(w)) = toks.get(i) {
        let w = w.to_lowercase();
        if w == "synth" {
            i += 1;
            let wn = word_at(toks, &mut i, ln, "synth")?;
            let Some(wave) = Wave::from_name(&wn) else {
                return err(ln, format!("forme d'onde inconnue '{wn}' (choix : {}){}", Wave::NAMES, did_you_mean(&wn, Wave::NAMES.split(' '))));
            };
            kind = TrackKind::Synth(wave);
        } else if let Some(wave) = Wave::from_name(&w) {
            kind = TrackKind::Synth(wave);
            i += 1;
        }
    }
    let (pat_src, pline, pcol) = match toks.get(i) {
        Some(Tok::Str { text, line, col }) => (text.clone(), *line, *col),
        _ => {
            return err(ln, format!("piste '{name}' : motif entre guillemets attendu, ex. {name} \"bd*4\""));
        }
    };
    i += 1;

    let mut params = Params::defaults(kind);
    let (mut fast, mut slow, mut rev, mut degrade) = (1.0f64, 1.0f64, false, 0f32);
    let (mut ply, mut off): (u32, Option<Op>) = (1, None);
    let mut vary: Vec<(When, Op)> = Vec::new();
    let mut duck = None;
    let mut scale: Option<&'static [i32]> = None;
    let mut root = 60.0;
    let mut sample: Option<(String, Vec<u32>)> = None;
    let mut slices = 1u32;
    let mut arp = None;
    // Paramètres écrits sur la ligne (pour les remarques non bloquantes).
    let mut seen: Vec<String> = Vec::new();

    while i < toks.len() {
        let key = match &toks[i] {
            Tok::Word(w) => w.to_lowercase(),
            _ => return err(ln, format!("piste '{name}' : nom de paramètre attendu (un seul motif par piste)")),
        };
        i += 1;
        match key.as_str() {
            "fast" => fast = speed_at(toks, &mut i, ln, "fast")?,
            "slow" => slow = speed_at(toks, &mut i, ln, "slow")?,
            "ply" => {
                if let Op::Ply(k) = Op::parse("ply", toks, &mut i, ln, "ply")? {
                    ply = k;
                }
            }
            "off" => off = Some(Op::parse("off", toks, &mut i, ln, "off")?),
            "rev" => rev = true,
            "degrade" => degrade = num_at(toks, &mut i, ln, "degrade")?.clamp(0.0, 1.0),
            "every" | "sometimes" => {
                if vary.len() == MAX_VARY {
                    return err(ln, format!("piste '{name}' : {MAX_VARY} variations au plus (`every`, `sometimes`)"));
                }
                let when = if key == "every" {
                    let (n, at) = every_at(toks, &mut i, ln)?;
                    When::Every { n, at }
                } else {
                    // Un nombre juste après : la part des mesures concernées (une sur deux sinon).
                    let p = match toks.get(i) {
                        Some(Tok::Word(w)) if w.parse::<f32>().is_ok() => {
                            i += 1;
                            w.parse::<f32>().unwrap().clamp(0.0, 1.0)
                        }
                        _ => 0.5,
                    };
                    When::Chance { p, seed: name_hash(&name) ^ (vary.len() as u64 + 1).wrapping_mul(0x5EED_5EED_5EED) }
                };
                let ctx = if key == "every" { "every N" } else { "sometimes" };
                let word = word_at(toks, &mut i, ln, ctx)?;
                vary.push((when, Op::parse(&word, toks, &mut i, ln, ctx.split(' ').next().unwrap_or(ctx))?));
            }
            "duck" => {
                let src = word_at(toks, &mut i, ln, "duck")?;
                let amt = match toks.get(i) {
                    Some(Tok::Word(w)) if w.parse::<f32>().is_ok() => {
                        i += 1;
                        w.parse().unwrap()
                    }
                    _ => 0.7,
                };
                duck = Some((src, amt));
            }
            "sample" => {
                let s = word_at(toks, &mut i, ln, "sample")?;
                let Some(ids) = bank.names.get(&s) else {
                    let known = bank.describe();
                    let hint = did_you_mean(&s, bank.names.keys().map(String::as_str));
                    return err(ln, format!("sample inconnu '{s}' ({}){hint}", if known.is_empty() { "le dossier samples/ est vide".to_string() } else { format!("disponibles : {known}") }));
                };
                sample = Some((s, ids.clone()));
            }
            "arp" => {
                let m = word_at(toks, &mut i, ln, "arp")?;
                arp = Some(Arp::from_name(&m).ok_or_else(|| LangError {
                    line: ln,
                    msg: format!("arp : mode inconnu '{m}' (choix : {}){}", Arp::NAMES, did_you_mean(&m, Arp::NAMES.split(' '))),
                })?);
            }
            "slice" => {
                slices = int_at(toks, &mut i, ln, "slice")?;
                if slices > 1024 {
                    return err(ln, "slice : 1024 tranches maximum");
                }
            }
            "scale" => {
                let s = word_at(toks, &mut i, ln, "scale")?;
                scale = Some(scale_by_name(&s).ok_or_else(|| LangError {
                    line: ln,
                    msg: format!("gamme inconnue '{s}' ({SCALE_NAMES}){}", did_you_mean(&s, SCALE_NAMES.split(' '))),
                })?);
            }
            "root" => {
                let w = word_at(toks, &mut i, ln, "root")?;
                root = parse_note(&w).or_else(|| w.parse().ok()).ok_or_else(|| LangError { line: ln, msg: format!("root : note invalide '{w}'") })?;
            }
            k => {
                let Some(slot) = params.slot(k) else {
                    let hint = did_you_mean(k, PARAM_NAMES.split(' ').chain(TRACK_KEYS.split(' ')).chain(["synth"]));
                    if hint.is_empty() {
                        return err(ln, format!("paramètre inconnu '{k}' (possibles : {PARAM_NAMES} {TRACK_KEYS})"));
                    }
                    return err(ln, format!("paramètre inconnu '{k}'{hint}"));
                };
                seen.push(k.to_string());
                *slot = parse_param(toks, &mut i, ln, k)?;
            }
        }
    }

    let raw = pattern::parse(&pat_src).map_err(|e| LangError {
        line: pline,
        msg: format!("motif de '{name}', colonne {} : {}", pcol + e.col - 1, e.msg),
    })?;
    if slices > 1 && sample.is_none() {
        return err(ln, format!("piste '{name}' : 'slice' va avec 'sample', ex. sample brk slice 8"));
    }
    if sample.is_some() && kind != TrackKind::Drums {
        return err(ln, format!("piste '{name}' : 'sample' ne s'utilise pas sur une piste de synthé"));
    }
    let mut leaf = |w: &String| -> Result<Vec<Value>, String> {
        match (&sample, kind) {
            (Some((sname, ids)), _) => {
                let n: i64 = w.parse().map_err(|_| format!("avec 'sample {sname}', le motif contient des numéros de tranche ou de variante (trouvé '{w}')"))?;
                Ok(vec![if slices > 1 {
                    Value::Slice { sample: ids[0], slice: n.rem_euclid(slices as i64) as u16, of: slices as u16 }
                } else {
                    Value::Sample(ids[n.rem_euclid(ids.len() as i64) as usize])
                }])
            }
            (None, TrackKind::Drums) => {
                if w.contains('\'') {
                    return Err(format!("accord '{w}' sur une piste de batterie : ajoute une forme d'onde (ex. pad saw \"{w}\")"));
                }
                drum_value(w, bank).map(|v| vec![v])
            }
            (None, TrackKind::Synth(_)) => match chord_notes(w)? {
                Some(notes) => Ok(notes.into_iter().map(Value::Note).collect()),
                None => note_value(w, scale, root).map(|v| vec![v]),
            },
        }
    };
    let mut base = raw.try_map_multi(&mut leaf).map_err(|m| LangError { line: pline, msg: format!("piste '{name}' : {m}") })?;
    // Toujours dans cet ordre, quel que soit celui de la ligne : vitesse, sens, répétition, copie décalée, trous.
    base = pattern::speed(base, fast);
    base = pattern::speed(base, 1.0 / slow);
    if rev {
        base = Node::Rev(Box::new(base));
    }
    if ply > 1 {
        base = Node::Ply(Box::new(base), ply);
    }
    if let Some(op) = off {
        base = op.apply(base);
    }
    if degrade > 0.0 {
        base = Node::Degrade(Box::new(base), degrade, 0xDE6);
    }
    // Une variante par combinaison de variations actives (bit j : la j-ième s'applique), dans l'ordre de la ligne.
    let variants: Vec<Node<Value>> = (1..1usize << vary.len())
        .map(|mask| vary.iter().enumerate().filter(|(j, _)| mask >> j & 1 == 1).fold(base.clone(), |n, (_, (_, op))| op.apply(n)))
        .collect();
    let vary: Vec<When> = vary.into_iter().map(|(w, _)| w).collect();
    // Le motif est évalué sur le fil audio à chaque mesure : sa densité doit rester bornée.
    let cost = variants.iter().map(Node::cost).fold(base.cost(), f64::max);
    if cost > pattern::MAX_COST {
        return err(pline, format!("piste '{name}' : motif trop dense ({cost:.0} coups ou pas par mesure, au plus {:.0}) — réduis les `*N` imbriqués", pattern::MAX_COST));
    }
    let hash = name_hash(&name);
    let track = Track { name, hash, kind, pattern: base, vary, variants, params, duck: None, muted: false, fader: 1.0, arp };
    if arp.is_some() && !matches!(kind, TrackKind::Synth(_)) {
        warns.push(format!("ligne {ln} : 'arp' égrène des accords : il sert sur une piste de synthé"));
    }
    let has = |k: &str| seen.iter().any(|s| s == k);
    if matches!(kind, TrackKind::Synth(_)) {
        for k in ["fit", "stretch", "begin", "end"].into_iter().filter(|k| has(k)) {
            warns.push(format!("ligne {ln} : '{k}' n'agit que sur les samples, pas sur une piste de synthé"));
        }
    }
    if has("fit") && has("stretch") {
        warns.push(format!("ligne {ln} : 'fit' et 'stretch' ensemble — stretch l'emporte"));
    }
    // Motif qui ne produit jamais rien (tout en silences ou probabilités nulles).
    let mut evs = Vec::new();
    if (0..16).all(|c| {
        evs.clear();
        track.query(c, &mut evs);
        evs.is_empty()
    }) {
        warns.push(format!("ligne {ln} : la piste '{}' ne joue aucune note sur 16 mesures", track.name));
    }
    Ok((track, duck))
}

fn drum_value(w: &str, bank: &SampleBank) -> Result<Value, String> {
    let (name, var) = match w.split_once(':') {
        Some((n, v)) => (n, v.parse::<usize>().map_err(|_| format!("variante invalide dans '{w}'"))?),
        None => (w, 0),
    };
    let name = name.to_lowercase();
    if let Some(ids) = bank.names.get(&name) {
        return Ok(Value::Sample(ids[var % ids.len()]));
    }
    if let Some(d) = Drum::from_name(&name) {
        return Ok(Value::Drum(d));
    }
    let hint = did_you_mean(&name, Drum::NAMES.split(' ').chain(["kick", "snare", "clap", "hat", "crash", "shaker"]).chain(bank.names.keys().map(String::as_str)));
    if !hint.is_empty() {
        return Err(format!("son inconnu '{w}'{hint}"));
    }
    Err(format!("son inconnu '{w}' (intégrés : {} — ou un .wav dans samples/)", Drum::NAMES))
}

fn note_value(w: &str, scale: Option<&[i32]>, root: f32) -> Result<Value, String> {
    if let Some(m) = parse_note(w) {
        return Ok(Value::Note(m));
    }
    if let Ok(n) = w.parse::<f32>() {
        return Ok(Value::Note(match scale {
            Some(sc) => {
                let d = n.round() as i64;
                let len = sc.len() as i64;
                root + sc[d.rem_euclid(len) as usize] as f32 + 12.0 * d.div_euclid(len) as f32
            }
            None => n,
        }));
    }
    Err(format!("note inconnue '{w}' (ex. c3, eb2, f#4, 60, ou un degré si 'scale' est défini)"))
}

/// `c4` = 60. Dièse `#` ou `s`, bémol `b`. Octave 4 par défaut.
pub fn parse_note(w: &str) -> Option<f32> {
    let b = w.as_bytes();
    let pc = match b.first()?.to_ascii_lowercase() {
        b'c' => 0,
        b'd' => 2,
        b'e' => 4,
        b'f' => 5,
        b'g' => 7,
        b'a' => 9,
        b'b' => 11,
        _ => return None,
    };
    let mut i = 1;
    let mut acc = 0;
    while i < b.len() {
        match b[i] {
            b'#' | b's' => acc += 1,
            b'b' => acc -= 1,
            _ => break,
        }
        i += 1;
    }
    let rest = &w[i..];
    let oct: i32 = if rest.is_empty() { 4 } else { rest.parse().ok()? };
    Some((12 * (oct + 1) + pc + acc) as f32)
}

const SCALE_NAMES: &str = "major minor dorian phrygian lydian mixolydian harmonic pentamin pentamaj blues chromatic";

/// Distance d'édition (insertion, suppression, substitution, inversion de deux lettres voisines).
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Le candidat le plus proche d'une faute de frappe, s'il est assez proche.
pub fn suggest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let w = word.to_lowercase();
    let max = match w.chars().count() {
        0..=2 => 1,
        3..=5 => 2,
        _ => 3,
    };
    let scored: Vec<(usize, &str)> = candidates.into_iter().map(|c| (distance(&w, c), c)).collect();
    if scored.iter().any(|(d, _)| *d == 0) {
        return None; // le mot existe : ce n'est pas une faute de frappe
    }
    scored.into_iter().filter(|(d, _)| *d <= max).min_by_key(|(d, _)| *d).map(|(_, c)| c)
}

/// « — tu voulais dire « x » ? » ou rien.
pub fn did_you_mean<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    suggest(word, candidates).map(|c| format!(" — tu voulais dire « {c} » ?")).unwrap_or_default()
}

fn scale_by_name(s: &str) -> Option<&'static [i32]> {
    Some(match s {
        "major" | "maj" | "ionian" => &[0, 2, 4, 5, 7, 9, 11],
        "minor" | "min" | "aeolian" => &[0, 2, 3, 5, 7, 8, 10],
        "dorian" => &[0, 2, 3, 5, 7, 9, 10],
        "phrygian" => &[0, 1, 3, 5, 7, 8, 10],
        "lydian" => &[0, 2, 4, 6, 7, 9, 11],
        "mixolydian" => &[0, 2, 4, 5, 7, 9, 10],
        "harmonic" => &[0, 2, 3, 5, 7, 8, 11],
        "pentamin" => &[0, 3, 5, 7, 10],
        "pentamaj" => &[0, 2, 4, 7, 9],
        "blues" => &[0, 3, 5, 6, 7, 10],
        "chromatic" => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(src: &str) -> Result<Set, LangError> {
        parse(src, Arc::new(SampleBank::default()))
    }

    #[test]
    fn notes() {
        assert_eq!(parse_note("c4"), Some(60.0));
        assert_eq!(parse_note("a4"), Some(69.0));
        assert_eq!(parse_note("eb2"), Some(39.0));
        assert_eq!(parse_note("f#3"), Some(54.0));
        assert_eq!(parse_note("b3"), Some(59.0));
        assert_eq!(parse_note("bb3"), Some(58.0));
        assert_eq!(parse_note("x"), None);
    }

    #[test]
    fn variables_et_presets() {
        let s = p("let groove = \"bd ~ [~ bd] ~\"\nlet riff = \"c2 ~ eb2\"\nlet coupe = 800\npreset dub = lpf 400 res 0.6\nkick $groove\nbass saw \"g1 $riff\" lpf $coupe\nsub sine \"c1\" preset dub gain 0.8").unwrap();
        assert_eq!(s.tracks.len(), 3);
        let same = p("kick \"bd ~ [~ bd] ~\"").unwrap();
        let ev = |s: &Set, t: usize| {
            let mut v = Vec::new();
            s.tracks[t].query(0, &mut v);
            v.len()
        };
        assert_eq!(ev(&s, 0), ev(&same, 0), "$groove = le motif lui-même");
        // Dans un motif, la variable garde la place d'un seul pas.
        let two = p("bass saw \"g1 [c2 ~ eb2]\"").unwrap();
        assert_eq!(ev(&s, 1), ev(&two, 0));
        assert_eq!(s.tracks[1].params.lpf.at(0.0), 800.0);
        assert_eq!(s.tracks[2].params.lpf.at(0.0), 400.0);
        assert_eq!(s.tracks[2].params.res.at(0.0), 0.6);
        assert_eq!(s.tracks[2].params.gain.at(0.0), 0.8);
        // Une piste peut toujours s'appeler let ou preset.
        assert!(p("let \"bd*4\"\npreset \"hh*8\"").is_ok());
        // Erreurs claires.
        let e = p("kick $grove").err().unwrap();
        assert!(e.msg.contains("inconnue"), "{}", e.msg);
        let e = p("let groove = \"bd\"\nkick $grove").err().unwrap();
        assert!(e.msg.contains("groove"), "suggestion : {}", e.msg);
        assert!(p("kick $a\nlet a = \"bd\"").is_err(), "définie avant usage");
        assert!(p("let a = \"bd\"\nlet a = \"sd\"").is_err(), "deux fois");
        assert!(p("let 9a = \"bd\"").is_err());
        assert!(p("let a =").is_err());
        // Emboîtement : borné.
        let mut src = String::from("let a0 = \"bd bd\"\n");
        for i in 1..40 {
            src.push_str(&format!("let a{i} = \"$a{} $a{}\"\n", i - 1, i - 1));
        }
        assert!(p(&src).is_err());
    }

    #[test]
    fn motif_trop_dense_refuse() {
        let e = p("kick \"bd*1000000000\"").err().expect("refusé");
        assert!(e.msg.contains("trop dense"), "{}", e.msg);
        let e = p("hats \"[hh*64]*64\"").err().expect("refusé");
        assert!(e.msg.contains("trop dense"), "{}", e.msg);
        assert!(p("hats \"[hh*16]*4\"").is_ok());
        assert!(p("hats \"hh*2048\"").is_ok());
        assert!(p("kick \"bd*1024\" every 2 fast 4").is_err(), "la variante compte aussi");
        assert!(p("kick \"bd*1024\" every 2 rev").is_ok());
        assert!(p("kick \"bd\" fast 100000").is_err(), "fast de piste compris");
    }

    #[test]
    fn set_complet() {
        let s = p("bpm 128\nkick \"bd*4\" gain 1.1\nbass saw \"c2 ~ eb2\" lpf sin 200 2000 8\n  duck kick 0.8 // commentaire\n").unwrap();
        assert_eq!(s.bpm, 128.0);
        assert_eq!(s.tracks.len(), 2);
        assert_eq!(s.tracks[1].duck.map(|d| d.0), Some(0));
        assert_eq!(s.tracks[1].kind, TrackKind::Synth(Wave::Saw));
    }

    #[test]
    fn erreurs_lisibles() {
        let e = p("kick \"bd*4\"\nhats \"hh [hh\"").err().unwrap();
        assert_eq!(e.line, 2);
        assert!(p("kick \"zz\"").is_err());
        assert!(p("kick \"bd\" foo 1").is_err());
        assert!(p("bass saw \"c2\" duck nope").is_err());
    }

    fn chord_events(src: &str, cyc: i64) -> Vec<(f64, f32)> {
        let set = p(src).unwrap();
        let mut out = Vec::new();
        set.tracks[0].query(cyc, &mut out);
        let mut v: Vec<(f64, f32)> = out.iter().map(|e| (e.t, if let Value::Note(n) = e.v { n } else { -1.0 })).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        v
    }

    #[test]
    fn accords_nommes() {
        assert_eq!(chord_events("pad saw \"c3'min7\"", 0), [(0.0, 48.0), (0.0, 51.0), (0.0, 55.0), (0.0, 58.0)]);
        assert_eq!(chord_events("pad saw \"c3'maj'1\"", 0), [(0.0, 52.0), (0.0, 55.0), (0.0, 60.0)], "1er renversement");
        assert_eq!(chord_events("pad saw \"<c3'maj a2'min>\"", 1), [(0.0, 45.0), (0.0, 48.0), (0.0, 52.0)]);
        let e = p("pad saw \"c3'mni7\"").err().unwrap().msg;
        assert!(e.contains("« min7 »"), "{e}");
        assert!(p("k \"c3'maj\"").err().unwrap().msg.contains("forme d'onde"));
    }

    /// Les coups d'une piste de batterie sur une mesure : (début, durée), au millième.
    fn hits(src: &str, cyc: i64) -> Vec<(f64, f64)> {
        let set = p(src).unwrap();
        let mut out = Vec::new();
        set.tracks[0].query(cyc, &mut out);
        let mut v: Vec<(f64, f64)> = out.iter().map(|e| ((e.t * 1000.0).round() / 1000.0, (e.dur * 1000.0).round() / 1000.0)).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    }
    fn starts(src: &str, cyc: i64) -> Vec<f64> {
        hits(src, cyc).into_iter().map(|h| h.0).collect()
    }

    #[test]
    fn cles_de_piste_fast_slow_rev_degrade() {
        assert_eq!(starts("k \"bd sn\" fast 2", 0), [0.0, 0.25, 0.5, 0.75]);
        assert_eq!(starts("k \"bd sn\" slow 2", 0), [0.0]);
        assert_eq!(starts("k \"bd sn\" slow 2", 1), [0.0], "la caisse claire, une mesure plus tard");
        assert_eq!(starts("k \"bd ~ ~ ~\" rev", 0), [0.75]);
        // Vitesses à virgule : trois passages en deux mesures, ou l'inverse.
        assert_eq!(starts("k \"bd sn\" fast 1.5", 0), [0.0, 0.333, 0.667]);
        assert_eq!(starts("k \"bd sn\" slow 1.5", 1), [0.5]);
        assert!(p("k \"bd\" fast 0").is_err() && p("k \"bd\" slow -2").is_err() && p("k \"bd\" fast x").is_err());
        // L'ordre de la ligne ne compte pas : vitesse d'abord, sens ensuite.
        assert_eq!(starts("k \"bd ~ ~ ~\" rev fast 2", 0), starts("k \"bd ~ ~ ~\" fast 2 rev", 0));
        // degrade : une part des coups, les mêmes à chaque passage de la même mesure, pas d'une mesure à l'autre.
        let all: usize = (0..64).map(|c| starts("k \"hh*16\" degrade 0.25", c).len()).sum();
        assert!((700..=840).contains(&all), "{all} coups sur 1024 : un quart en moins");
        assert_eq!(starts("k \"hh*16\" degrade 0.25", 5), starts("k \"hh*16\" degrade 0.25", 5));
        assert_ne!(starts("k \"hh*16\" degrade 0.25", 5), starts("k \"hh*16\" degrade 0.25", 6));
        assert_eq!(starts("k \"hh*16\" degrade 0", 0).len(), 16);
        assert!(starts("k \"hh*16\" degrade 1", 0).is_empty());
    }

    #[test]
    fn every_plusieurs_et_decales() {
        let dense = |src: &str| (0..8).map(|c| starts(src, c).len()).collect::<Vec<_>>();
        // La première mesure de chaque groupe, comme avant.
        assert_eq!(dense("k \"bd*4\" every 4 fast 2"), [8, 4, 4, 4, 8, 4, 4, 4]);
        // Décalée : `4+3` et `4 last` visent la dernière mesure du groupe.
        assert_eq!(dense("k \"bd*4\" every 4+3 fast 2"), [4, 4, 4, 8, 4, 4, 4, 8]);
        assert_eq!(dense("k \"bd*4\" every 4 last fast 2"), dense("k \"bd*4\" every 4+3 fast 2"));
        assert_eq!(dense("k \"bd*4\" every 4+1 mute"), [4, 0, 4, 4, 4, 0, 4, 4]);
        // Plusieurs sur la même piste ; quand deux tombent ensemble, elles se cumulent dans l'ordre de la ligne.
        assert_eq!(dense("k \"bd*4\" every 2 fast 2 every 4+3 mute"), [8, 4, 8, 0, 8, 4, 8, 0]);
        assert_eq!(dense("k \"bd*4\" every 2 fast 2 every 4 fast 2"), [16, 4, 8, 4, 16, 4, 8, 4]);
        assert_eq!(dense("k \"bd*4\" every 4 mute every 4 fast 2"), [0, 4, 4, 4, 0, 4, 4, 4]);
        // Mesures négatives (avant le début) : même règle.
        assert_eq!(starts("k \"bd*4\" every 4 last mute", -1).len(), 0);
        let set = p("k \"bd\" every 4 last rev every 3 fast 2").unwrap();
        assert_eq!(set.tracks[0].vary, [When::Every { n: 4, at: 3 }, When::Every { n: 3, at: 0 }]);
        assert_eq!(set.tracks[0].variants.len(), 3, "une variante par combinaison");
        // Erreurs lisibles.
        assert!(p("k \"bd\" every 4+4 rev").err().unwrap().msg.contains("0 à 3"));
        assert!(p("k \"bd\" every 0 rev").is_err() && p("k \"bd\" every x rev").is_err() && p("k \"bd\" every 4").is_err());
        assert!(p("k \"bd\" every 4 revv").err().unwrap().msg.contains("rev"));
        let five = "k \"bd\" every 2 rev every 3 rev every 4 rev every 5 rev every 6 rev";
        assert!(p(five).err().unwrap().msg.contains("4 variations"));
        assert!(p("k \"bd*400\" every 2 fast 2 every 3 fast 2 every 5 fast 2").is_err(), "le cumul compte dans la densité");
    }

    #[test]
    fn sometimes_tire_par_mesure() {
        let src = "k \"bd*4\" sometimes fast 2";
        let n: Vec<usize> = (0..200).map(|c| starts(src, c).len()).collect();
        assert!(n.iter().all(|x| *x == 4 || *x == 8));
        let fast = n.iter().filter(|x| **x == 8).count();
        assert!((70..=130).contains(&fast), "{fast} mesures sur 200 : une sur deux à peu près");
        assert_eq!(starts(src, 17), starts(src, 17), "la même mesure donne toujours le même tirage");
        let rare = (0..200).filter(|c| starts("k \"bd*4\" sometimes 0.1 mute", *c).is_empty()).count();
        assert!((5..=40).contains(&rare), "{rare}");
        assert!((0..50).all(|c| starts("k \"bd*4\" sometimes 0 mute", c).len() == 4));
        assert!((0..50).all(|c| starts("k \"bd*4\" sometimes 1 mute", c).is_empty()));
        // Deux pistes, ou deux `sometimes` sur la même, ne tirent pas ensemble.
        let other: Vec<usize> = (0..200).map(|c| starts("j \"bd*4\" sometimes fast 2", c).len()).collect();
        assert_ne!(n, other);
        let both: Vec<usize> = (0..200).map(|c| starts("k \"bd*4\" sometimes fast 2 sometimes mute", c).len()).collect();
        assert!([0usize, 4, 8].iter().all(|x| both.contains(x)), "aucune, l'une, l'autre");
        assert!(p("k \"bd\" sometimes").is_err() && p("k \"bd\" sometimes 0.5").is_err() && p("k \"bd\" sometimes maybe").is_err());
    }

    #[test]
    fn ply_et_off() {
        assert_eq!(hits("k \"bd sn\" ply 2", 0), [(0.0, 0.25), (0.25, 0.25), (0.5, 0.25), (0.75, 0.25)]);
        assert_eq!(hits("k \"bd ~ sn ~\" ply 3", 0).len(), 6);
        assert_eq!(starts("k \"bd sn\" every 2 ply 2", 0).len(), 4);
        assert_eq!(starts("k \"bd sn\" every 2 ply 2", 1).len(), 2);
        assert!(p("k \"bd\" ply 0").is_err() && p("k \"bd\" ply 17").is_err() && p("k \"bd\" ply 1.5").is_err());
        // off : une copie décalée s'ajoute, et ce qui dépasse la mesure revient au début de la suivante.
        assert_eq!(starts("k \"bd ~ ~ ~\" off 1/8", 0), [0.0, 0.125]);
        assert_eq!(starts("k \"bd ~ ~ ~\" off 0.125", 0), [0.0, 0.125]);
        assert_eq!(starts("k \"~ ~ ~ bd\" off 1/2", 0), [0.25, 0.75]);
        // Mesures paires : `bd` au début ; impaires : `sn` à la fin, dont la copie tombe dans la mesure paire suivante.
        assert_eq!(starts("k \"<bd ~> ~ ~ <~ sn>\" off 1/2", 0), [0.0, 0.25, 0.5], "0.25 : la caisse claire de la mesure d'avant");
        assert_eq!(starts("k \"<bd ~> ~ ~ <~ sn>\" off 1/2", 1), [0.75], "sa copie sort de la mesure, celle du kick est restée dans la précédente");
        assert_eq!(starts("k \"bd ~ ~ ~\" off -1/8", 0), [0.0, 0.875]);
        // Sur un synthé, la copie peut être transposée.
        assert_eq!(chord_events("a pluck \"c3 ~ ~ ~\" off 1/8 12", 0), [(0.0, 48.0), (0.125, 60.0)]);
        assert_eq!(chord_events("a pluck \"c3 ~ ~ ~\" off 1/8 -5", 0), [(0.0, 48.0), (0.125, 43.0)]);
        assert_eq!(chord_events("a pluck \"c3 ~ ~ ~\" off 1/8", 0), [(0.0, 48.0), (0.125, 48.0)]);
        // En variation : seulement les mesures visées.
        assert_eq!(starts("k \"bd ~ ~ ~\" every 4 last off 1/8", 2), [0.0]);
        assert_eq!(starts("k \"bd ~ ~ ~\" every 4 last off 1/8", 3), [0.0, 0.125]);
        for bad in ["off", "off 0", "off 1", "off 3/2", "off 1/0", "off x"] {
            assert!(p(&format!("k \"bd\" {bad}")).is_err(), "{bad}");
        }
        // La densité compte les copies.
        assert!(p("k \"bd*1024\" off 1/8").is_err() && p("k \"bd*600\" ply 4").is_err());
    }

    #[test]
    fn parametres_en_suite_et_au_hasard() {
        let set = p("k \"bd\" gain <0.2 0.4 0.8> pan rand -1 1 lpf <200 800>").unwrap();
        let pr = &set.tracks[0].params;
        // Une valeur par mesure, qui boucle ; lue à la mesure du coup, pas au milieu.
        assert_eq!([0.0, 1.0, 2.0, 3.0, 1.99, -1.0].map(|c| pr.gain.at(c)), [0.2, 0.4, 0.8, 0.2, 0.4, 0.8]);
        assert_eq!([0.5, 1.5].map(|c| pr.lpf.at(c)), [200.0, 800.0]);
        // Au hasard : dans les bornes, le même tirage au même instant, pas le même d'un coup à l'autre.
        let draws: Vec<f32> = (0..200).map(|i| pr.pan.at(i as f64 * 0.25)).collect();
        assert!(draws.iter().all(|v| (-1.0..=1.0).contains(v)));
        assert_eq!(pr.pan.at(3.25), pr.pan.at(3.25));
        let (lo, hi) = draws.iter().fold((1.0f32, -1.0f32), |(l, h), v| (l.min(*v), h.max(*v)));
        assert!(lo < -0.8 && hi > 0.8, "{lo} … {hi}");
        let mean = draws.iter().sum::<f32>() / draws.len() as f32;
        assert!(mean.abs() < 0.2, "{mean}");
        assert!(p("k \"bd\" gain <>").is_err() && p("k \"bd\" gain <a b>").is_err());
    }

    #[test]
    fn arpegiateur() {
        let third = 1.0 / 3.0;
        let up = chord_events("a pluck \"c3'maj\" arp up", 0);
        assert_eq!(up.iter().map(|x| x.1).collect::<Vec<_>>(), [48.0, 52.0, 55.0]);
        assert!((up[1].0 - third).abs() < 1e-9 && (up[2].0 - 2.0 * third).abs() < 1e-9);
        let down = chord_events("a pluck \"c3'maj\" arp down", 0);
        assert_eq!(down[0].1, 55.0, "descend : la plus haute d'abord");
        // updown : monte une mesure, descend la suivante.
        assert_eq!(chord_events("a pluck \"c3'maj\" arp updown", 0)[0].1, 48.0);
        assert_eq!(chord_events("a pluck \"c3'maj\" arp updown", 1)[0].1, 55.0);
        // Deux accords par mesure : chacun s'égrène dans son demi-temps.
        let two = chord_events("a pluck \"c3'maj f3'maj\" arp up", 0);
        assert_eq!(two.len(), 6);
        assert!((two[3].0 - 0.5).abs() < 1e-9 && two[3].1 == 53.0);
        // Le hasard est reproductible.
        assert_eq!(chord_events("a pluck \"c3'min7\" arp random", 3), chord_events("a pluck \"c3'min7\" arp random", 3));
        assert!(p("a pluck \"c3\" arp sideways").err().unwrap().msg.contains("mode inconnu"));
    }

    #[test]
    fn scenes() {
        let set = p("kick \"bd*4\"\nhats \"hh*8\"\nbass saw \"c2\"\nscene intro kick hats\nscene drop kick hats bass\nmap note 40 scene drop").unwrap();
        assert_eq!(set.scenes[0], ("intro".to_string(), vec!["kick".to_string(), "hats".to_string()]));
        assert_eq!(set.scenes.len(), 2);
        let e = p("kick \"bd\"\nscene intro kik").err().unwrap();
        assert!(e.msg.contains("« kick »") && e.line == 2, "{e:?}");
        assert!(p("kick \"bd\"\nscene a kick\nmap note 1 scene b").is_err());
        assert!(p("kick \"bd\"\nscene all kick").is_err());
    }

    #[test]
    fn suggestions() {
        let msg = |src: &str| p(src).err().unwrap().msg;
        assert!(msg("kick \"bd kcik\"").contains("« kick »"), "{}", msg("kick \"bd kcik\""));
        assert!(msg("kick \"bd\" gian 0.5").contains("« gain »"));
        assert!(msg("bass sqaure \"c2\"").contains("« square »") || msg("bass sqaure \"c2\"").contains("motif"));
        assert!(msg("bass synth sqaure \"c2\"").contains("« square »"));
        assert!(msg("bmp 128").contains("« bpm »"));
        assert!(msg("lead saw \"0 2\" scale minro").contains("« minor »"));
        assert!(msg("kick \"bd\"\nbass saw \"c2\" duck kik").contains("« kick »"));
        assert!(!msg("kick \"bd\" zzzzzz 1").contains("tu voulais"), "rien de proche : pas de suggestion");
        assert_eq!(suggest("hh", ["hh", "oh"]), None, "un mot exact n'est pas une faute");
        assert_eq!(distance("kcik", "kick"), 1, "inversion = 1");
    }

    #[test]
    fn remarques_non_bloquantes() {
        let set = p("swing 2\nmaster 0\nkick \"~ ~\"\nbass saw \"c2\" fit 1 duck bass\nmap cc 1 filter\nmap cc 1 eq low").unwrap();
        let w = set.warnings.join("\n");
        for needle in ["swing 2 ramené à 0.9", "master 0", "'kick' ne joue aucune note", "'fit' n'agit que sur les samples", "elle-même", "cc 1 est affecté plusieurs fois"] {
            assert!(w.contains(needle), "manque « {needle} » dans :\n{w}");
        }
        assert!(p("kick \"bd*4\"").unwrap().warnings.is_empty());
    }

    #[test]
    fn affectations_midi() {
        let s = p("kick \"bd\"\nmap cc 21 filter\nmap cc 22 fader kick\nmap note 36 kill low\nmap cc 7 bpm 100 140").unwrap();
        assert_eq!(s.maps.len(), 4);
        assert_eq!(s.maps[1], Mapping { src: MidiSrc::Cc(22), ch: None, action: MapAction::Fader("kick".into()) });
        let d = p("map cc 19 ch 2 vol b\nmap note 11 ch 1 play a\nmap bend ch 1 pitch a 8\nmap cc 33 jog c\nmap note 2 hot d 3\nmap cc 4 eq b low\nmap note 5 keylock b\nmap note 6 loop a /2\nmap note 7 loop b x2\nmap note 8 loop a 8\nmap note 9 echo b\nmap note 10 echoout a\nmap note 12 brake b\nmap note 13 roll a 1/8\nmap note 14 slip b\nmap note 15 pad 2\nmap note 16 fx a flanger\nmap cc 17 fxamt a\nmap note 18 spinback b\nmap note 19 sample 5\nmap note 20 sample 6 2\nmap note 21 keysync b\nmap note 22 repeat a 1/2\nmap note 23 freeze b\nmap cc 24 macro montee").unwrap();
        assert_eq!(d.maps[0], Mapping { src: MidiSrc::Cc(19), ch: Some(2), action: MapAction::Vol(1) });
        assert_eq!(d.maps[1].action, MapAction::DeckPlay(0));
        assert_eq!(d.maps[2], Mapping { src: MidiSrc::Bend, ch: Some(1), action: MapAction::Pitch(0, 8.0) });
        assert_eq!(d.maps[5].action, MapAction::DeckEq(1, 0));
        assert_eq!(d.maps[6].action, MapAction::Keylock(1));
        assert_eq!(d.maps[7].action, MapAction::LoopScale(0, 0.5));
        assert_eq!(d.maps[8].action, MapAction::LoopScale(1, 2.0));
        assert_eq!(d.maps[9].action, MapAction::Loop(0, 8.0));
        assert_eq!(d.maps[10].action, MapAction::Echo(1));
        assert_eq!(d.maps[11].action, MapAction::EchoOut(0));
        assert_eq!(d.maps[12].action, MapAction::Brake(1));
        assert_eq!(d.maps[13].action, MapAction::Roll(0, 0.125));
        assert_eq!(d.maps[14].action, MapAction::Slip(1));
        assert_eq!(d.maps[15].action, MapAction::Pad(2));
        assert_eq!(d.maps[16].action, MapAction::Fx(0, 2));
        assert_eq!(d.maps[17].action, MapAction::FxAmt(0));
        assert_eq!(d.maps[18].action, MapAction::Spinback(1));
        assert_eq!(d.maps[19].action, MapAction::Sample(5, 4));
        assert_eq!(d.maps[20].action, MapAction::Sample(6, 2));
        assert_eq!(d.maps[21].action, MapAction::KeySync(1));
        assert_eq!(d.maps[22].action, MapAction::Repeat(0, 0.5));
        assert_eq!(d.maps[23].action, MapAction::Freeze(1));
        assert_eq!(d.maps[24].action, MapAction::Macro("montee".into()));
        // Réécriture fidèle (pour `learn`).
        let again = p(&d.maps.iter().map(map_line).collect::<Vec<_>>().join("\n")).unwrap();
        assert_eq!(again.maps, d.maps);
        assert!(p("map cc 1 ch 17 vol a").is_err());
        assert!(p("map cc 1 vol e").is_err());
        assert!(p("map cc 21 tap").is_err(), "tap est un bouton");
        assert!(p("map note 36 mute personne").is_err(), "piste inconnue");
        assert!(p("map cc 200 filter").is_err());
        let r = p("map note 43 reverse b\nmap note 44 censor a").unwrap();
        assert_eq!((r.maps[0].action.clone(), r.maps[1].action.clone()), (MapAction::Reverse(1), MapAction::Reverse(0)));
        assert_eq!(map_line(&r.maps[0]), "map note 43 reverse b");
        assert!(p("map cc 43 reverse b").is_err(), "reverse est un bouton");
    }

    #[test]
    fn gamme() {
        let s = p("x saw \"0 2 7\" scale minor root c3").unwrap();
        let mut ev = Vec::new();
        s.tracks[0].query(0, &mut ev);
        let notes: Vec<f32> = ev.iter().map(|e| if let Value::Note(n) = e.v { n } else { 0.0 }).collect();
        assert_eq!(notes, vec![48.0, 51.0, 60.0]);
    }
}
