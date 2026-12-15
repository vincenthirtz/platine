//! Mode live : sortie audio, rechargement à chaud du fichier, commandes,
//! synchro MIDI, enregistrement du set en WAV.

use std::collections::HashSet;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use notify::Watcher;

use crate::engine::{Cmd, CueTarget, Engine, Notice, Shared};
use crate::lang::MAX_TRACKS;
use crate::lang::{self, Set, TrackKind, name_hash};
use crate::midi;
use crate::samples::SampleBank;

// ─── Journal : console simple ou panneau de l'interface ─────────────────────

static LOG: OnceLock<Sender<String>> = OnceLock::new();

/// Affiche un message : dans le journal de l'interface si elle tourne, sinon sur la console.
pub fn say(msg: impl Into<String>) {
    let msg = msg.into();
    match LOG.get() {
        Some(tx) => {
            let _ = tx.send(msg);
        }
        None => println!("{msg}"),
    }
}

pub fn list_devices() -> Result<(), String> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.description().ok()).map(|d| d.to_string());
    let devices = host.output_devices().map_err(|e| e.to_string())?;
    println!("Sorties audio ({}) :", host.id().name());
    for (i, d) in devices.enumerate() {
        let name = d.description().map(|d| d.to_string()).unwrap_or_else(|_| "?".into());
        let mark = if Some(&name) == default.as_ref() { "  (par défaut)" } else { "" };
        println!("  {i}: {name}{mark}");
    }
    Ok(())
}

fn pick_device(index: Option<usize>) -> Result<Device, String> {
    let host = cpal::default_host();
    match index {
        None => host.default_output_device().ok_or_else(|| "aucune sortie audio".to_string()),
        Some(i) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .nth(i)
            .ok_or_else(|| format!("sortie {i} introuvable (voir `platine devices`)")),
    }
}

#[derive(Default)]
pub struct LiveOpts {
    pub rec: Option<PathBuf>,
    pub device: Option<usize>,
    pub midi_in: Option<String>,
    pub midi_out: Option<String>,
    /// Contrôleur MIDI (potentiomètres / boutons affectés par `map` dans le set).
    pub midi_ctl: Option<String>,
    /// Décalage de l'horloge MIDI sortante, en ms (positif = plus tard).
    pub midi_offset: f64,
    /// Sortie casque pour la pré-écoute (numéro ou morceau de nom, voir `platine devices`).
    pub cue: Option<String>,
    /// Console texte simple au lieu de l'interface plein écran.
    pub plain: bool,
}

/// Une version valide du set, telle qu'elle a été jouée.
pub struct Version {
    pub src: String,
    pub at: Instant,
    pub tracks: usize,
}

const HISTORY_MAX: usize = 200;

/// Lignes ajoutées / retirées entre deux versions (comparaison simple, ligne à ligne).
fn line_diff(old: &str, new: &str) -> (usize, usize) {
    let count = |a: &str, b: &str| {
        let mut pool: Vec<&str> = b.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        a.lines().map(str::trim).filter(|l| !l.is_empty()).filter(|l| {
            match pool.iter().position(|p| p == l) {
                Some(i) => {
                    pool.swap_remove(i);
                    false
                }
                None => true,
            }
        }).count()
    };
    (count(new, old), count(old, new))
}

fn ago(t: Instant) -> String {
    let s = t.elapsed().as_secs();
    if s < 60 { format!("il y a {s} s") } else { format!("il y a {} min {:02} s", s / 60, s % 60) }
}

/// Une piste telle que l'interface l'affiche.
pub struct TrackInfo {
    /// Nom qualifié : `kick` sur le deck A, `b.kick` sur le deck B.
    pub name: String,
    pub kind: String,
    /// Case du moteur (vumètre, déclenchements) : deck × MAX_TRACKS + piste.
    pub slot: usize,
    /// Copie du motif, pour dessiner la grille de la mesure en cours.
    pub track: Option<Arc<lang::Track>>,
}

/// Lettre d'un deck pour l'affichage.
pub fn deck_letter(d: usize) -> char {
    if d == 0 { 'A' } else { 'B' }
}

/// Nom de piste vu de la console : les pistes du deck B sont préfixées « b. ».
fn qualify(deck: usize, name: &str) -> String {
    if deck == 0 { name.to_string() } else { format!("b.{name}") }
}

/// Un fichier .dj chargé sur un deck, avec ses samples et son historique.
pub struct DeckFile {
    path: PathBuf,
    samples_dir: PathBuf,
    bank: Arc<SampleBank>,
    last_src: String,
    pub tracks: Vec<TrackInfo>,
    maps: Vec<lang::Mapping>,
    /// Scènes du fichier (noms de pistes qualifiés).
    pub scenes: Vec<(String, Vec<String>)>,
    /// Versions valides successives, et celle en cours de lecture.
    pub history: Vec<Version>,
    pub cursor: usize,
    /// Version qu'on vient de réécrire dans le fichier (back / fwd) : ne pas l'empiler.
    restoring: Option<usize>,
    pub file_name: String,
}

impl DeckFile {
    fn new(path: PathBuf) -> DeckFile {
        let samples_dir = path.parent().map(|p| p.join("samples")).unwrap_or_else(|| PathBuf::from("samples"));
        let file_name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        DeckFile {
            path,
            samples_dir,
            bank: Arc::new(SampleBank::default()),
            last_src: String::new(),
            tracks: Vec::new(),
            maps: Vec::new(),
            scenes: Vec::new(),
            history: Vec::new(),
            cursor: 0,
            restoring: None,
            file_name,
        }
    }
}

/// Tout ce que partagent les commandes, l'interface et le surveillant de fichier.
pub struct Control {
    tx: Sender<Cmd>,
    /// Deck A, deck B (vide tant qu'on n'a rien chargé dessus).
    pub decks: [Option<DeckFile>; 2],
    /// Dernier deck dont le fichier a changé : `back`, `history` agissent dessus.
    pub last_deck: usize,
    /// Pistes des deux decks, dans l'ordre d'affichage.
    pub tracks: Vec<TrackInfo>,
    pub mutes: HashSet<String>,
    pub faders: std::collections::HashMap<String, f32>,
    pub solo: Option<String>,
    maps: Vec<lang::Mapping>,
    /// Affiche les messages MIDI reçus (pour écrire ses `map`).
    monitor: bool,
    pub filter: f32,
    /// Isolateur DJ : basses, médiums, aigus (0 = coupé, 1 = neutre).
    pub eq: [f32; 3],
    /// Crossfader demandé (0 = A, 1 = B) ; la position réelle est dans `Shared::xf`.
    pub xf: f32,
    /// Tempo imposé par une horloge MIDI externe.
    pub external: bool,
    /// Instants des dernières frappes de tap tempo.
    taps: Vec<Instant>,
    /// Lignes d'état (sortie audio, MIDI, enregistrement) pour l'en-tête.
    pub info: Vec<String>,
    /// Pré-écoute au casque (si une sortie casque est ouverte).
    pub cue: CueTarget,
    pub cue_name: Option<String>,
    /// Dernière scène lancée.
    pub scene: Option<String>,
    /// Surveillance des dossiers des fichiers chargés (un `load b` ailleurs l'étend).
    watcher: Option<notify::RecommendedWatcher>,
    watched: Arc<Mutex<Vec<PathBuf>>>,
}

impl Control {
    fn new(tx: Sender<Cmd>, external: bool, info: Vec<String>) -> Control {
        Control {
            tx,
            decks: [None, None],
            last_deck: 0,
            tracks: Vec::new(),
            mutes: HashSet::new(),
            faders: Default::default(),
            solo: None,
            maps: Vec::new(),
            monitor: false,
            filter: 0.0,
            eq: [1.0; 3],
            xf: 0.0,
            external,
            taps: Vec::new(),
            info,
            watcher: None,
            watched: Arc::new(Mutex::new(Vec::new())),
            cue: CueTarget::Off,
            cue_name: None,
            scene: None,
        }
    }

    /// Lance une scène : à la prochaine mesure, seules ses pistes jouent sur son deck.
    /// `all` remet toutes les pistes ; `b.drop` vise une scène du deck B.
    pub fn scene(&mut self, name: &str) {
        if name == "all" {
            for t in &self.tracks {
                self.mutes.remove(&t.name);
                let _ = self.tx.send(Cmd::QueueMute { hash: name_hash(&t.name), on: false });
            }
            self.scene = Some("all".into());
            say("  scène all — toutes les pistes à la prochaine mesure");
            return;
        }
        let (deck, short) = match name.strip_prefix("b.") {
            Some(n) => (1, n),
            None => (0, name),
        };
        let found = self.decks[deck].as_ref().and_then(|d| d.scenes.iter().find(|(n, _)| n == short).cloned().map(|s| (s, d.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>())));
        let Some(((_, keep), names)) = found else {
            let all: Vec<String> = self.scene_names();
            say(format!("  ? scène inconnue '{name}'{}", lang::did_you_mean(name, all.iter().map(String::as_str))));
            return;
        };
        for t in names {
            let on = !keep.contains(&t);
            if on {
                self.mutes.insert(t.clone());
            } else {
                self.mutes.remove(&t);
            }
            let _ = self.tx.send(Cmd::QueueMute { hash: name_hash(&t), on });
        }
        self.scene = Some(name.to_string());
        say(format!("  scène {name} : {} — à la prochaine mesure", if keep.is_empty() { "silence".into() } else { keep.join(" ") }));
    }

    /// Noms des scènes des deux decks (`b.` devant celles du deck B).
    pub fn scene_names(&self) -> Vec<String> {
        let mut v = Vec::new();
        for (d, deck) in self.decks.iter().enumerate() {
            if let Some(deck) = deck {
                v.extend(deck.scenes.iter().map(|(n, _)| qualify(d, n)));
            }
        }
        v
    }

    /// Pré-écoute au casque : `a`, `b`, une piste, ou `off`.
    pub fn cue(&mut self, what: &str) {
        if self.cue_name.is_none() {
            say("  pas de sortie casque : relance avec --cue <sortie> (voir `platine devices`)");
            return;
        }
        let target = match what {
            "off" => CueTarget::Off,
            "a" | "A" => CueTarget::Deck(0),
            "b" | "B" => CueTarget::Deck(1),
            t if self.tracks.iter().any(|x| x.name == t) => CueTarget::Track(name_hash(t)),
            t => {
                say(format!("  ? piste inconnue '{t}'{} (cue a | b | PISTE | off)", lang::did_you_mean(t, self.tracks.iter().map(|t| t.name.as_str()))));
                return;
            }
        };
        // Appuyer deux fois sur le même bouton coupe la pré-écoute.
        self.cue = if self.cue == target { CueTarget::Off } else { target };
        let _ = self.tx.send(Cmd::Cue(self.cue));
        say(match self.cue {
            CueTarget::Off => "  casque : pré-écoute coupée".to_string(),
            CueTarget::Deck(d) => format!("  casque : deck {}", deck_letter(d)),
            CueTarget::Track(_) => format!("  casque : {what}"),
        });
    }

    /// Le deck sur lequel agissent `back`, `fwd`, `history`.
    pub fn current(&self) -> Option<&DeckFile> {
        self.decks[self.last_deck].as_ref().or(self.decks[0].as_ref()).or(self.decks[1].as_ref())
    }

    /// Les deux decks sont chargés.
    pub fn dual(&self) -> bool {
        self.decks.iter().all(Option::is_some)
    }

    fn rescan(&mut self) {
        for d in self.decks.iter_mut().flatten() {
            let (bank, warns) = SampleBank::load(&d.samples_dir);
            for w in warns {
                say(format!("  ! sample ignoré : {w}"));
            }
            if !bank.list.is_empty() {
                say(format!("  samples ({}) : {}", d.file_name, bank.describe()));
            }
            d.bank = Arc::new(bank);
        }
    }

    /// Relit les fichiers des decks (seulement ceux qui ont changé, sauf `force`).
    fn reload(&mut self, force: bool) {
        for deck in 0..2 {
            self.reload_deck(deck, force);
        }
    }

    fn reload_deck(&mut self, deck: usize, force: bool) {
        let dual = self.dual();
        let Some(d) = self.decks[deck].as_mut() else { return };
        // Les éditeurs verrouillent parfois le fichier un instant pendant l'écriture.
        let mut src = None;
        for _ in 0..5 {
            if let Ok(s) = std::fs::read_to_string(&d.path) {
                src = Some(s);
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        let Some(src) = src else {
            say(format!("  ✗ impossible de lire {}", d.path.display()));
            return;
        };
        if src == d.last_src && !force {
            return;
        }
        d.last_src = src.clone();
        let tag = if dual || deck == 1 { format!("[{}] ", deck_letter(deck)) } else { String::new() };
        match lang::parse(&src, d.bank.clone()) {
            Ok(mut set) => {
                for t in &mut set.tracks {
                    t.name = qualify(deck, &t.name);
                    t.hash = name_hash(&t.name);
                    t.muted = self.mutes.contains(&t.name);
                    t.fader = self.faders.get(&t.name).copied().unwrap_or(1.0);
                }
                d.maps = set.maps.clone();
                d.scenes = set.scenes.iter().map(|(n, ts)| (n.clone(), ts.iter().map(|t| qualify(deck, t)).collect())).collect();
                if deck == 1 {
                    use lang::MapAction as A;
                    for m in &mut d.maps {
                        if let A::Fader(t) | A::Mute(t) | A::Solo(t) = &mut m.action {
                            *t = qualify(1, t);
                        }
                    }
                }
                set.solo = self.solo.as_deref().map(name_hash);
                d.tracks = set
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| TrackInfo {
                        name: t.name.clone(),
                        kind: match t.kind {
                            TrackKind::Drums => "perc".into(),
                            TrackKind::Synth(w) => format!("{w:?}").to_lowercase(),
                        },
                        slot: deck * MAX_TRACKS + i,
                        track: Some(Arc::new(t.clone())),
                    })
                    .collect();
                match d.restoring.take() {
                    Some(i) if d.history.get(i).is_some_and(|v| v.src == src) => {
                        d.cursor = i;
                        say(format!("  {tag}↶ version #{} remise en place — en lecture à la prochaine mesure", i + 1));
                    }
                    _ => {
                        let (plus, minus) = d.history.last().map_or((0, 0), |v| line_diff(&v.src, &src));
                        d.history.push(Version { src: src.clone(), at: Instant::now(), tracks: set.tracks.len() });
                        if d.history.len() > HISTORY_MAX {
                            d.history.remove(0);
                        }
                        d.cursor = d.history.len() - 1;
                        let delta = if d.history.len() > 1 { format!(" (+{plus}/-{minus} lignes)") } else { String::new() };
                        say(format!("  {tag}✓ v{} : {} piste(s){delta} — en lecture à la prochaine mesure", d.history.len(), set.tracks.len()));
                    }
                }
                for w in &set.warnings {
                    say(format!("  {tag}⚠ {w}"));
                }
                self.last_deck = deck;
                let _ = self.tx.send(Cmd::Load { deck, set: Box::new(set) });
                self.rebuild();
            }
            Err(e) => say(format!("  {tag}✗ {e}   (l'ancien code continue de jouer)")),
        }
    }

    /// Recompose la liste des pistes et des affectations à partir des deux decks.
    fn rebuild(&mut self) {
        self.tracks.clear();
        self.maps.clear();
        for d in self.decks.iter().flatten() {
            self.tracks.extend(d.tracks.iter().map(|t| TrackInfo { name: t.name.clone(), kind: t.kind.clone(), slot: t.slot, track: t.track.clone() }));
            self.maps.extend(d.maps.iter().cloned());
        }
    }

    /// Charge un fichier sur un deck (`load b morceau.dj`) ; il entre sur la prochaine mesure.
    pub fn load(&mut self, deck: usize, path: &Path) -> Result<(), String> {
        let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {}", path.display()))?;
        if self.decks[1 - deck].as_ref().is_some_and(|d| d.path == path) {
            return Err("ce fichier est déjà sur l'autre deck".into());
        }
        self.decks[deck] = Some(DeckFile::new(path.clone()));
        self.watch(&path);
        // Banque de samples du nouveau deck seulement.
        if let Some(d) = self.decks[deck].as_mut() {
            let (bank, warns) = SampleBank::load(&d.samples_dir);
            for w in warns {
                say(format!("  ! sample ignoré : {w}"));
            }
            d.bank = Arc::new(bank);
        }
        self.reload_deck(deck, true);
        Ok(())
    }

    pub fn eject(&mut self, deck: usize) {
        if self.decks[deck].take().is_none() {
            say(format!("  le deck {} est déjà vide", deck_letter(deck)));
            return;
        }
        let _ = self.tx.send(Cmd::Eject(deck));
        if deck == 1 {
            self.mutes.retain(|n| !n.starts_with("b."));
            self.faders.retain(|n, _| !n.starts_with("b."));
        }
        self.rebuild();
        self.last_deck = 1 - deck;
        say(format!("  deck {} éjecté", deck_letter(deck)));
    }

    /// Ajoute le fichier à la surveillance (et son dossier, s'il est nouveau).
    fn watch(&mut self, path: &Path) {
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut watched = self.watched.lock().unwrap();
        let new_dir = !watched.iter().any(|p| p.parent() == Some(dir.as_path()));
        if !watched.iter().any(|p| p == path) {
            watched.push(path.to_path_buf());
        }
        drop(watched);
        if new_dir
            && let Some(w) = self.watcher.as_mut()
            && let Err(e) = w.watch(&dir, notify::RecursiveMode::NonRecursive)
        {
            say(format!("  ! surveillance impossible de {} : {e}", dir.display()));
        }
    }

    /// Charge sur le deck A le fichier .dj suivant (ou précédent) du même dossier :
    /// sert au tutoriel, et à enchaîner des morceaux rangés par numéro.
    pub fn step_file(&mut self, delta: i64) {
        let Some(cur) = self.decks[0].as_ref().map(|d| d.path.clone()) else { return };
        let dir = cur.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "dj")).collect())
            .unwrap_or_default();
        files.sort();
        let i = files.iter().position(|p| std::fs::canonicalize(p).ok().as_ref() == Some(&cur)).unwrap_or(0) as i64 + delta;
        match usize::try_from(i).ok().and_then(|i| files.get(i)) {
            Some(next) => {
                let next = next.clone();
                if let Err(e) = self.load(0, &next) {
                    say(format!("  ✗ {e}"));
                } else {
                    say(format!("  ▶ {} — ouvre-le dans ton éditeur", next.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
                }
            }
            None => say(if delta > 0 { "  c'était le dernier fichier du dossier" } else { "  c'était le premier fichier du dossier" }),
        }
    }

    /// Crossfader : 0 = deck A, 1 = deck B, instantané ou sur N mesures.
    pub fn set_xf(&mut self, to: f32, bars: f32) {
        self.xf = to.clamp(0.0, 1.0);
        let _ = self.tx.send(Cmd::Xfade { to: self.xf, bars });
    }

    /// Remet la version `cursor + delta` du dernier deck modifié dans son fichier ; le surveillant la recharge.
    fn travel(&mut self, delta: i64) {
        let deck = if self.decks[self.last_deck].is_some() { self.last_deck } else { 1 - self.last_deck };
        let Some(d) = self.decks[deck].as_mut() else { return };
        let target = d.cursor as i64 + delta;
        if d.history.is_empty() || target < 0 || target >= d.history.len() as i64 {
            say(format!("  pas de version {}", if delta < 0 { "plus ancienne" } else { "plus récente" }));
            return;
        }
        let i = target as usize;
        d.restoring = Some(i);
        match std::fs::write(&d.path, &d.history[i].src) {
            Ok(()) => say(format!("  ↶ {} : retour à la version #{} ({}) — le fichier a été réécrit", d.file_name, i + 1, ago(d.history[i].at))),
            Err(e) => {
                d.restoring = None;
                say(format!("  ✗ écriture impossible : {e}"));
            }
        }
    }

    fn list_history(&self) {
        let Some(d) = self.current().filter(|d| !d.history.is_empty()) else {
            say("  historique vide");
            return;
        };
        say(format!("  historique de {} :", d.file_name));
        let from = d.history.len().saturating_sub(10);
        for (i, v) in d.history.iter().enumerate().skip(from) {
            let mark = if i == d.cursor { "▶" } else { " " };
            let delta = if i > 0 {
                let (p, m) = line_diff(&d.history[i - 1].src, &v.src);
                format!(" · +{p}/-{m} lignes")
            } else {
                String::new()
            };
            say(format!("  {mark} #{:<3} {} · {} piste(s){delta}", i + 1, ago(v.at), v.tracks));
        }
    }

    fn known(&self, n: &str) -> bool {
        let ok = self.tracks.iter().any(|t| t.name == n);
        if !ok {
            say(format!("  ? piste inconnue '{n}'{}", lang::did_you_mean(n, self.tracks.iter().map(|t| t.name.as_str()))));
        }
        ok
    }

    pub fn set_mute(&mut self, name: &str, on: bool) {
        if on {
            self.mutes.insert(name.to_string());
        } else {
            self.mutes.remove(name);
        }
        let _ = self.tx.send(Cmd::Mute { hash: name_hash(name), on });
    }

    pub fn set_fader(&mut self, name: &str, gain: f32) {
        let g = gain.clamp(0.0, 1.0);
        self.faders.insert(name.to_string(), g);
        let _ = self.tx.send(Cmd::Fader { hash: name_hash(name), gain: g });
    }

    /// Message MIDI du contrôleur → action affectée par `map` dans le set.
    pub fn on_midi(&mut self, msg: &[u8], shared: &Shared) {
        use lang::{MapAction as A, MidiSrc};
        let (src, v) = match *msg {
            [s, n, v] if s & 0xF0 == 0xB0 => (MidiSrc::Cc(n), v),
            [s, n, v] if s & 0xF0 == 0x90 && v > 0 => (MidiSrc::Note(n), v),
            _ => return,
        };
        if self.monitor {
            let ch = msg[0] & 0x0F;
            say(match src {
                MidiSrc::Cc(n) => format!("  MIDI cc {n} = {v} (canal {})", ch + 1),
                MidiSrc::Note(n) => format!("  MIDI note {n} vélocité {v} (canal {})", ch + 1),
            });
        }
        let x = v as f32 / 127.0;
        for m in self.maps.clone().into_iter().filter(|m| m.src == src) {
            match m.action {
                // Zone morte au centre : le potard « au milieu » remet vraiment le filtre au neutre.
                A::Filter => self.set_filter(if (62..=65).contains(&v) { 0.0 } else { x * 2.0 - 1.0 }),
                A::Fader(t) => self.set_fader(&t, x),
                // Comme sur une table DJ : centre = neutre, à gauche jusqu'au kill, à droite +50 %.
                A::Eq(b) => self.set_eq(b, if v <= 64 { v as f32 / 64.0 } else { 1.0 + (v - 64) as f32 / 63.0 * 0.5 }),
                A::Bpm(lo, hi) => {
                    if !self.external {
                        let _ = self.tx.send(Cmd::Bpm { bpm: lo + (hi - lo) * x, bars: 0.0 });
                    }
                }
                A::Xfade => self.set_xf(x, 0.0),
                A::Mute(t) => {
                    let on = !self.mutes.contains(&t);
                    self.set_mute(&t, on);
                }
                A::Solo(t) => {
                    self.solo = if self.solo.as_ref() == Some(&t) { None } else { Some(t) };
                    let _ = self.tx.send(Cmd::Solo(self.solo.as_deref().map(name_hash)));
                }
                A::Kill(b) => self.toggle_kill(b),
                A::Tap => self.tap(shared),
                A::Back => self.travel(-1),
                A::Play => {
                    let _ = self.tx.send(Cmd::Play(!shared.playing.load(Ordering::Relaxed)));
                }
                A::Nudge(ms) => self.nudge(ms, shared),
                A::Scene(n) => self.scene(&n),
                A::Cue(t) => self.cue(&t),
            }
        }
    }

    pub fn set_eq(&mut self, band: usize, gain: f32) {
        self.eq[band] = gain.clamp(0.0, 1.5);
        let _ = self.tx.send(Cmd::Eq { band, gain: self.eq[band] });
    }

    /// Coupe la bande, ou la rétablit si elle était coupée.
    pub fn toggle_kill(&mut self, band: usize) {
        let g = if self.eq[band] < 0.01 { 1.0 } else { 0.0 };
        self.set_eq(band, g);
    }

    /// Tap tempo : dès 4 frappes, fixe le tempo (médiane des intervalles) et cale
    /// les temps de Platine sur les frappes.
    pub fn tap(&mut self, shared: &Shared) {
        if self.external {
            say("  le tempo suit l'horloge MIDI externe");
            return;
        }
        let now = Instant::now();
        if self.taps.last().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(2)) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 9 {
            self.taps.remove(0);
        }
        let secs: Vec<f64> = self.taps.iter().map(|t| t.duration_since(self.taps[0]).as_secs_f64()).collect();
        match bpm_from_taps(&secs) {
            Some(bpm) => {
                let _ = self.tx.send(Cmd::Bpm { bpm, bars: 0.0 });
                // On entend le son une période audio après l'avoir calculé : on vise la
                // position *audible* au moment de la frappe.
                let latency = shared.block.load(Ordering::Relaxed) as f64 / shared.sr.load(Ordering::Relaxed).max(1) as f64 * bpm as f64 / 240.0;
                let beat = ((shared.pos_now() - latency) * 4.0).round() / 4.0;
                let _ = self.tx.send(Cmd::Align { pos: beat + latency, at: now });
                say(format!("  tap : {bpm:.1} bpm ({} frappes)", self.taps.len()));
            }
            None => say(format!("  tap {}…", self.taps.len())),
        }
    }

    pub fn nudge(&self, ms: f32, shared: &Shared) {
        let cycles = ms as f64 / 1000.0 * shared.bpm() as f64 / 240.0;
        let _ = self.tx.send(Cmd::Nudge(cycles));
    }

    pub fn set_filter(&mut self, x: f32) {
        self.filter = x.clamp(-1.0, 1.0);
        let _ = self.tx.send(Cmd::Filter(self.filter));
    }
}

pub const HELP: &str = "\
Commandes (le fichier reste la source de vérité : ce sont des « boutons » de live)
  bpm 130 | bpm 130 8      tempo immédiat | rampe sur 8 mesures
  filter -0.5 (f)          filtre DJ : <0 passe-bas, >0 passe-haut, 0 neutre
  tap                      tap tempo (4 frappes en rythme : tempo + calage des temps)
  nudge 10 | nudge -10     pousse / retient la lecture de N ms (sans changer le tempo)
  kill low|mid|high        coupe / rétablit une bande de l'isolateur
  eq low 0.5 | eq reset    gain d'une bande (0 … 1.5) | tout au neutre
  mute kick hats b.kick    unmute kick | unmute all   (b. = pistes du deck B)
  fader bass 0.6           volume de live d'une piste (0..1)
  load b morceau.dj        charge un fichier sur le deck B (ou A) | eject b
  xf 0.5 | xf b 16         crossfader : position 0 (A) … 1 (B) | fondu vers B en 16 mesures
  scene drop | scene all   lance une scène du set à la prochaine mesure | toutes les pistes
  cue b | cue kick | cue off  pré-écoute au casque (avec --cue <sortie>)
  midi monitor             affiche les messages MIDI reçus (pour écrire ses « map »)
  solo bass | unsolo       n'écouter qu'une piste
  stop | play              arrêt | reprise depuis la mesure 1
  back [n] | fwd [n]       revient à la version précédente / suivante du dernier fichier modifié
  history (h)              les dernières versions jouées (dernier fichier modifié)
  suivant | precedent      charge le fichier .dj suivant / précédent du dossier (tutoriel)
  reload (r)               relit le fichier et samples/
  status (s)               position, tempo, pistes
  quit (q)                 quitter";

/// Tempo à partir des instants de frappe (secondes), robuste à une frappe ratée. Il faut au moins 4 frappes.
pub fn bpm_from_taps(t: &[f64]) -> Option<f32> {
    if t.len() < 4 {
        return None;
    }
    let iv: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.15 && *d < 2.0).collect();
    if iv.len() < 3 {
        return None;
    }
    let mut sorted = iv.clone();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let med = if n.is_multiple_of(2) { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 } else { sorted[n / 2] };
    // La médiane écarte les frappes ratées ; la moyenne des autres est plus précise.
    let good: Vec<f64> = iv.into_iter().filter(|d| (d - med).abs() < med * 0.2).collect();
    let period = good.iter().sum::<f64>() / good.len().max(1) as f64;
    Some(((60.0 / period) as f32).clamp(20.0, 400.0))
}

fn deck_index(s: &str) -> Option<usize> {
    match s {
        "a" | "A" => Some(0),
        "b" | "B" => Some(1),
        _ => None,
    }
}

fn band_index(s: &str) -> Option<usize> {
    match s {
        "low" | "bass" | "b" | "l" => Some(0),
        "mid" | "m" => Some(1),
        "high" | "hi" | "h" | "treble" => Some(2),
        _ => None,
    }
}

/// Exécute une commande. Renvoie `true` pour quitter.
pub fn exec(line: &str, ctl: &Mutex<Control>, tx: &Sender<Cmd>, shared: &Shared) -> bool {
    let parts: Vec<&str> = line.split_whitespace().collect();
    let send = |c: Cmd| {
        let _ = tx.send(c);
    };
    let num = |s: &str| s.replace(',', ".").parse::<f32>().ok();
    let mut c = ctl.lock().unwrap();
    match parts.as_slice() {
        [] => {}
        ["q" | "quit" | "exit"] => return true,
        ["help" | "aide" | "?"] => say(HELP),
        ["bpm", ..] if c.external => say("  le tempo suit l'horloge MIDI externe"),
        ["bpm", v] | ["bpm", v, _] => match (num(v), parts.get(2).map(|b| num(b))) {
            (Some(b), None) => send(Cmd::Bpm { bpm: b, bars: 0.0 }),
            (Some(b), Some(Some(bars))) => {
                send(Cmd::Bpm { bpm: b, bars });
                say(format!("  rampe vers {b} bpm sur {bars} mesure(s)"));
            }
            _ => say("  usage : bpm 128 [mesures]"),
        },
        ["filter" | "f", "off"] => c.set_filter(0.0),
        ["filter" | "f", v] => match num(v) {
            Some(x) => c.set_filter(x),
            None => say("  usage : filter -1..1"),
        },
        ["back" | "undo" | "b"] => c.travel(-1),
        ["fwd" | "redo"] => c.travel(1),
        ["back" | "undo" | "b", n] | ["fwd" | "redo", n] => match n.parse::<i64>() {
            Ok(k) if k > 0 => c.travel(if matches!(parts[0], "fwd" | "redo") { k } else { -k }),
            _ => say("  usage : back 2"),
        },
        ["history" | "h"] => c.list_history(),
        ["xf" | "crossfader" | "x", v] | ["xf" | "crossfader" | "x", v, _] => {
            let bars = match parts.get(2) {
                None => Some(0.0),
                Some(b) => num(b).filter(|b| *b >= 0.0),
            };
            let to = match *v {
                "a" | "A" => Some(0.0),
                "b" | "B" => Some(1.0),
                "mid" | "centre" | "center" => Some(0.5),
                v => num(v).filter(|x| (0.0..=1.0).contains(x)),
            };
            match (to, bars) {
                (Some(to), Some(bars)) => {
                    if !c.dual() {
                        say("  (un seul deck chargé : il joue toujours à fond — `load b fichier.dj`)");
                    }
                    c.set_xf(to, bars);
                    if bars > 0.0 {
                        say(format!("  fondu vers {to:.2} sur {bars} mesure(s)"));
                    }
                }
                _ => say("  usage : xf 0..1 | xf a|b [mesures]"),
            }
        }
        ["load", deck, file @ ..] if !file.is_empty() => match deck_index(deck) {
            Some(d) => {
                let file = file.join(" ");
                let mut p = PathBuf::from(file.trim_matches('"'));
                // Chemin relatif : d'abord à côté du fichier du deck A, sinon le dossier courant.
                if p.is_relative()
                    && let Some(dir) = c.decks[0].as_ref().and_then(|d| d.path.parent())
                    && dir.join(&p).exists()
                {
                    p = dir.join(&p);
                }
                if let Err(e) = c.load(d, &p) {
                    say(format!("  ✗ {e}"));
                }
            }
            None => say("  usage : load a|b fichier.dj"),
        },
        ["scene"] => {
            let names = c.scene_names();
            if names.is_empty() {
                say("  aucune scène : écris par ex. « scene drop kick hats bass » dans le set");
            } else {
                say(format!("  scènes : {}   (scene NOM, scene all)", names.join(" ")));
            }
        }
        ["scene", name] => c.scene(name),
        ["cue", what] => c.cue(what),
        ["suivant" | "next"] => c.step_file(1),
        ["precedent" | "précédent" | "prev"] => c.step_file(-1),
        ["eject", deck] => match deck_index(deck) {
            Some(d) => c.eject(d),
            None => say("  usage : eject a|b"),
        },
        ["tap" | "t"] => c.tap(shared),
        ["nudge" | "n", v] => match num(v) {
            Some(ms) if ms.abs() <= 500.0 => c.nudge(ms, shared),
            _ => say("  usage : nudge -500..500 (ms)"),
        },
        ["eq", "reset"] => {
            for b in 0..3 {
                c.set_eq(b, 1.0);
            }
        }
        ["eq", band, v] => match (band_index(band), num(v)) {
            (Some(b), Some(g)) => c.set_eq(b, g),
            _ => say("  usage : eq low|mid|high 0..1.5"),
        },
        ["kill", band] => match band_index(band) {
            Some(b) => c.toggle_kill(b),
            None => say("  usage : kill low|mid|high"),
        },
        ["unmute", "all"] => {
            for n in c.mutes.clone() {
                c.set_mute(&n, false);
            }
        }
        ["mute", names @ ..] | ["unmute", names @ ..] if !names.is_empty() => {
            let on = parts[0] == "mute";
            for n in names {
                if c.known(n) {
                    c.set_mute(n, on);
                }
            }
        }
        ["fader", name, v] => match num(v) {
            Some(g) if c.known(name) => c.set_fader(name, g),
            Some(_) => {}
            None => say("  usage : fader PISTE 0..1"),
        },
        ["midi", "monitor"] => {
            c.monitor = !c.monitor;
            say(if c.monitor { "  moniteur MIDI activé" } else { "  moniteur MIDI coupé" });
        }
        ["solo", name] => {
            if c.known(name) {
                c.solo = Some(name.to_string());
                send(Cmd::Solo(Some(name_hash(name))));
            }
        }
        ["unsolo"] => {
            c.solo = None;
            send(Cmd::Solo(None));
        }
        ["stop"] => send(Cmd::Play(false)),
        ["play" | "start"] => send(Cmd::Play(true)),
        ["reload" | "r"] => {
            c.rescan();
            c.reload(true);
        }
        ["status" | "s"] => {
            let pos = shared.pos_now();
            let state = if shared.playing.load(Ordering::Relaxed) { "▶" } else { "■" };
            say(format!(
                "  {state} mesure {} temps {} · {:.1} bpm · filtre {:+.2}{}",
                pos.floor() as i64 + 1,
                (pos.fract() * 4.0).floor() as i64 + 1,
                shared.bpm(),
                c.filter,
                if c.dual() { format!(" · crossfader {:.2}", shared.xf()) } else { String::new() }
            ));
            let lim = shared.take_limiter_db();
            say(format!(
                "  charge audio {:.0} % · {} voix · limiteur {}",
                shared.take_cpu() * 100.0,
                shared.voices.load(Ordering::Relaxed),
                if lim < 0.05 { "au repos".to_string() } else { format!("-{lim:.1} dB") }
            ));
            let list: Vec<String> = c
                .tracks
                .iter()
                .map(|t| {
                    if c.mutes.contains(&t.name) {
                        format!("({})", t.name)
                    } else if c.solo.as_ref() == Some(&t.name) {
                        format!("[{}]", t.name)
                    } else {
                        t.name.clone()
                    }
                })
                .collect();
            say(format!("  pistes : {}   ((x) = mute, [x] = solo)", list.join(" ")));
        }
        [cmd, ..] => {
            const CMDS: [&str; 31] = [
                "quit", "help", "bpm", "filter", "back", "undo", "fwd", "redo", "history", "tap", "nudge", "eq", "kill", "mute", "unmute", "fader",
                "midi", "solo", "unsolo", "stop", "play", "reload", "status", "xf", "load", "eject", "crossfader", "scene", "cue", "suivant", "precedent",
            ];
            match lang::suggest(cmd, CMDS) {
                Some(c) => say(format!("  commande inconnue '{cmd}' — tu voulais dire « {c} » ? (ou mauvais arguments : 'help')")),
                _ => say("  commande inconnue ou mauvais arguments — tape 'help'"),
            }
        }
    }
    false
}

pub fn run(path: &Path, path_b: Option<&Path>, opts: LiveOpts) -> Result<(), String> {
    let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {} (crée-le avec `platine new {}`)", path.display(), path.display()))?;
    let shown = path.display().to_string().trim_start_matches(r"\\?\").to_string();
    let tui = !opts.plain && std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    let (log_tx, log_rx) = mpsc::channel::<String>();
    if tui {
        let _ = LOG.set(log_tx);
    }

    let device = pick_device(opts.device)?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let sr = config.sample_rate as f32;
    let dev_name = device.description().map(|d| d.to_string()).unwrap_or_default();

    let shared = Arc::new(Shared::new());
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (trash_tx, trash_rx) = mpsc::sync_channel::<Box<Set>>(16);
    let (note_tx, note_rx) = mpsc::sync_channel::<Notice>(64);
    // Les anciens sets sont libérés ici, hors du thread audio.
    thread::spawn(move || for _old in trash_rx {});
    thread::spawn(move || {
        for n in note_rx {
            match n {
                Notice::Applied { deck, bar } => {
                    let tag = if deck == 1 { " (deck B)" } else { "" };
                    say(format!("  ▶ mesure {} : nouveau code en lecture{tag}", bar + 1))
                }
            }
        }
    });

    let mut engine = Engine::new(sr, shared.clone(), Some(trash_tx), Some(note_tx));

    // Casque : deuxième sortie audio, alimentée par le moteur via un tampon sans verrou.
    let mut cue_stream = None;
    let mut cue_name = None;
    if let Some(spec) = &opts.cue {
        let (dev, name) = find_output(spec)?;
        let sup = dev.default_output_config().map_err(|e| e.to_string())?;
        if sup.sample_rate() != config.sample_rate {
            return Err(format!(
                "casque « {name} » à {} Hz, sortie principale à {} Hz : règle-les sur la même fréquence (Paramètres son de Windows → Propriétés → Format)",
                sup.sample_rate(),
                config.sample_rate
            ));
        }
        let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize / 5 * 2); // 200 ms
        engine.set_cue_output(prod);
        let fmt = sup.sample_format();
        let ccfg: StreamConfig = sup.into();
        let st = match fmt {
            SampleFormat::F32 => build_cue::<f32>(&dev, ccfg, cons),
            SampleFormat::I16 => build_cue::<i16>(&dev, ccfg, cons),
            SampleFormat::U16 => build_cue::<u16>(&dev, ccfg, cons),
            SampleFormat::I32 => build_cue::<i32>(&dev, ccfg, cons),
            SampleFormat::F64 => build_cue::<f64>(&dev, ccfg, cons),
            f => return Err(format!("format audio du casque non géré : {f}")),
        }?;
        cue_stream = Some(st);
        cue_name = Some(name);
    }

    // Enregistrement : le thread audio pousse dans un tampon circulaire sans verrou,
    // un autre thread écrit le fichier.
    let stop = Arc::new(AtomicBool::new(false));
    let mut rec_thread = None;
    let producer = match &opts.rec {
        Some(out) => {
            let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize * 2 * 4);
            let spec = hound::WavSpec { channels: 2, sample_rate: sr as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let writer = hound::WavWriter::create(out, spec).map_err(|e| format!("enregistrement impossible : {e}"))?;
            let stop = stop.clone();
            rec_thread = Some(thread::spawn(move || record(cons, writer, stop)));
            Some(prod)
        }
        None => None,
    };

    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, engine, cmd_rx, producer, shared.clone()),
        SampleFormat::I16 => build::<i16>(&device, config, engine, cmd_rx, producer, shared.clone()),
        SampleFormat::U16 => build::<u16>(&device, config, engine, cmd_rx, producer, shared.clone()),
        SampleFormat::I32 => build::<i32>(&device, config, engine, cmd_rx, producer, shared.clone()),
        SampleFormat::F64 => build::<f64>(&device, config, engine, cmd_rx, producer, shared.clone()),
        f => return Err(format!("format audio non géré : {f}")),
    }?;

    let mut info = vec![format!("sortie : {dev_name} · {} Hz", sr as u32)];
    if let Some(n) = &cue_name {
        info.push(format!("casque : {n}"));
    }
    // MIDI : connecté avant le premier chargement pour ne rater aucun Start.
    let _clock_out = match &opts.midi_out {
        Some(spec) => {
            let c = midi::clock_out(spec, shared.clone(), opts.midi_offset)?;
            info.push(format!("horloge MIDI → {}", c.name));
            Some(c)
        }
        None => None,
    };
    // Entrées MIDI : horloge et/ou contrôleur. Même port pour les deux → une seule connexion.
    let mut inputs = Vec::new();
    let same_port = opts.midi_in.is_some() && opts.midi_in == opts.midi_ctl;
    let ctl_cell: Arc<OnceLock<Arc<Mutex<Control>>>> = Arc::new(OnceLock::new());
    let ctl_handler = |cell: Arc<OnceLock<Arc<Mutex<Control>>>>, shared: Arc<Shared>| -> midi::Handler {
        Box::new(move |msg: &[u8]| {
            if let Some(c) = cell.get() {
                c.lock().unwrap().on_midi(msg, &shared);
            }
        })
    };
    if let Some(spec) = &opts.midi_in {
        let other = same_port.then(|| ctl_handler(ctl_cell.clone(), shared.clone()));
        let (conn, name) = midi::open_input(spec, midi::InputUse { clock: Some(cmd_tx.clone()), other }, say)?;
        info.push(format!("horloge MIDI ← {name} (attend Start){}", if same_port { " + contrôleur" } else { "" }));
        inputs.push(conn);
    }
    if let Some(spec) = opts.midi_ctl.as_ref().filter(|_| !same_port) {
        let other = Some(ctl_handler(ctl_cell.clone(), shared.clone()));
        let (conn, name) = midi::open_input(spec, midi::InputUse { clock: None, other }, say)?;
        info.push(format!("contrôleur MIDI ← {name}"));
        inputs.push(conn);
    }
    if let Some(r) = &opts.rec {
        info.push(format!("● enregistrement : {}", r.display()));
    }
    stream.play().map_err(|e| e.to_string())?;

    let ctl = Arc::new(Mutex::new(Control::new(cmd_tx.clone(), opts.midi_in.is_some(), info.clone())));
    ctl.lock().unwrap().cue_name = cue_name.clone();
    if let Some(s) = &cue_stream {
        s.play().map_err(|e| e.to_string())?;
    }

    if !tui {
        println!("Platine — {shown}");
        for l in &info {
            println!("{l}");
        }
        println!("Modifie le fichier et sauvegarde : le changement tombe sur la mesure suivante. Tape 'help' pour les commandes.\n");
    }
    let _ = ctl_cell.set(ctl.clone());

    // Surveillance des dossiers (plus fiable que le fichier : certains éditeurs
    // écrivent un fichier temporaire puis le renomment).
    let (fs_tx, fs_rx) = mpsc::channel::<()>();
    let watched = ctl.lock().unwrap().watched.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let w = watched.lock().unwrap();
            let names: Vec<_> = w.iter().filter_map(|p| p.file_name()).collect();
            if ev.paths.iter().any(|p| p.file_name().is_some_and(|f| names.contains(&f))) {
                let _ = fs_tx.send(());
            }
        }
    })
    .map_err(|e| e.to_string())?;
    {
        let mut c = ctl.lock().unwrap();
        c.watcher = Some(watcher);
        c.load(0, &path)?;
        if let Some(b) = path_b {
            c.load(1, b)?;
        }
    }
    let ctl_w = ctl.clone();
    thread::spawn(move || {
        while fs_rx.recv().is_ok() {
            // Regroupe les rafales d'évènements d'une même sauvegarde.
            while fs_rx.recv_timeout(Duration::from_millis(60)).is_ok() {}
            ctl_w.lock().unwrap().reload(false);
        }
    });

    if tui {
        crate::tui::run(&ctl, &cmd_tx, &shared, log_rx).map_err(|e| e.to_string())?;
    } else {
        repl(&ctl, &cmd_tx, &shared);
    }

    drop(stream);
    drop(cue_stream);
    ctl.lock().unwrap().watcher = None;
    stop.store(true, Ordering::Relaxed);
    if let Some(h) = rec_thread {
        let _ = h.join();
        if let Some(r) = &opts.rec {
            println!("● enregistrement terminé : {}", r.display());
        }
    }
    Ok(())
}

fn build<T>(
    device: &Device,
    config: StreamConfig,
    mut engine: Engine,
    rx: Receiver<Cmd>,
    mut rec: Option<rtrb::Producer<f32>>,
    shared: Arc<Shared>,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels as usize;
    let sr = config.sample_rate as f32;
    const BLOCK: usize = 512;
    let mut buf = vec![0f32; BLOCK * 2];
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let t0 = Instant::now();
                let frames = data.len() / ch;
                shared.block.store(frames as u32, Ordering::Relaxed);
                while let Ok(c) = rx.try_recv() {
                    engine.handle(c);
                }
                for chunk in data.chunks_mut(ch * BLOCK) {
                    let frames = chunk.len() / ch;
                    let b = &mut buf[..frames * 2];
                    engine.process(b);
                    for (f, out) in chunk.chunks_mut(ch).enumerate() {
                        let (l, r) = (b[2 * f], b[2 * f + 1]);
                        if ch == 1 {
                            out[0] = T::from_sample((l + r) * 0.5);
                        } else {
                            out[0] = T::from_sample(l);
                            out[1] = T::from_sample(r);
                            for o in &mut out[2..] {
                                *o = T::from_sample(0.0);
                            }
                        }
                        if let Some(p) = rec.as_mut()
                            && p.slots() >= 2
                        {
                            let _ = p.push(l);
                            let _ = p.push(r);
                        }
                    }
                }
                if frames > 0 {
                    shared.report_cpu(t0.elapsed().as_secs_f32() * sr / frames as f32);
                }
            },
            |e| say(format!("  ! audio : {e}")),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Sortie audio par numéro ou morceau de nom (comme les ports MIDI).
fn find_output(spec: &str) -> Result<(Device, String), String> {
    let host = cpal::default_host();
    let devs: Vec<(Device, String)> = host
        .output_devices()
        .map_err(|e| e.to_string())?
        .map(|d| {
            let n = d.description().map(|x| x.to_string()).unwrap_or_default();
            (d, n)
        })
        .collect();
    if let Ok(i) = spec.parse::<usize>() {
        return devs.into_iter().nth(i).ok_or_else(|| format!("sortie {i} introuvable (voir `platine devices`)"));
    }
    let s = spec.to_lowercase();
    devs.into_iter().find(|(_, n)| n.to_lowercase().contains(&s)).ok_or_else(|| format!("aucune sortie audio ne contient '{spec}' (voir `platine devices`)"))
}

/// Flux du casque : lit la pré-écoute poussée par le moteur. Si les deux cartes son
/// dérivent, on saute l'excédent (latence bornée) ou on joue du silence (tampon vide).
fn build_cue<T>(device: &Device, config: StreamConfig, mut cons: rtrb::Consumer<f32>) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels as usize;
    let max_lag = (config.sample_rate as usize / 20) * 2; // 50 ms
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let want = data.len() / ch * 2;
                while cons.slots() > max_lag + want {
                    let _ = cons.pop();
                }
                for out in data.chunks_mut(ch) {
                    let l = cons.pop().unwrap_or(0.0);
                    let r = cons.pop().unwrap_or(0.0);
                    if ch == 1 {
                        out[0] = T::from_sample((l + r) * 0.5);
                    } else {
                        out[0] = T::from_sample(l);
                        out[1] = T::from_sample(r);
                        for o in &mut out[2..] {
                            *o = T::from_sample(0.0);
                        }
                    }
                }
            },
            |e| say(format!("  ! casque : {e}")),
            None,
        )
        .map_err(|e| e.to_string())
}

fn record(mut cons: rtrb::Consumer<f32>, mut w: hound::WavWriter<std::io::BufWriter<std::fs::File>>, stop: Arc<AtomicBool>) {
    let mut last_flush = Instant::now();
    loop {
        while let Ok(x) = cons.pop() {
            let _ = w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        if stop.load(Ordering::Relaxed) && cons.slots() == 0 {
            break;
        }
        // Met l'en-tête à jour régulièrement : le fichier reste lisible même après un crash.
        if last_flush.elapsed() > Duration::from_secs(1) {
            let _ = w.flush();
            last_flush = Instant::now();
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = w.finalize();
}

fn repl(ctl: &Mutex<Control>, tx: &Sender<Cmd>, shared: &Shared) {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if exec(&line, ctl, tx, shared) {
            break;
        }
        let _ = std::io::stdout().flush();
    }
}

#[cfg(test)]
pub fn test_control(tracks: &[(&str, &str)]) -> Control {
    let mut c = Control::new(mpsc::channel().0, false, vec!["sortie : test · 48000 Hz".into()]);
    let mut d = DeckFile::new(PathBuf::from("set.dj"));
    d.tracks = tracks.iter().enumerate().map(|(i, (n, k))| TrackInfo { name: n.to_string(), kind: k.to_string(), slot: i, track: None }).collect();
    c.decks[0] = Some(d);
    c.rebuild();
    c.mutes.insert("hats".into());
    c.filter = -0.35;
    c.eq = [0.0, 1.0, 1.0];
    c
}

#[cfg(test)]
pub fn test_add_deck_b(c: &mut Control, tracks: &[(&str, &str)]) {
    let mut d = DeckFile::new(PathBuf::from("suite.dj"));
    d.tracks = tracks.iter().enumerate().map(|(i, (n, k))| TrackInfo { name: qualify(1, n), kind: k.to_string(), slot: MAX_TRACKS + i, track: None }).collect();
    c.decks[1] = Some(d);
    c.rebuild();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historique_et_retour_arriere() {
        let dir = std::env::temp_dir().join(format!("platine-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("set.dj");
        let mut c = test_control(&[]);
        c.decks[0].as_mut().unwrap().path = path.clone();
        let v1 = "bpm 120\nkick \"bd*4\"\n";
        let v2 = "bpm 120\nkick \"bd*4\"\nhats \"hh*8\"\n";
        std::fs::write(&path, v1).unwrap();
        c.reload(false);
        std::fs::write(&path, v2).unwrap();
        c.reload(false);
        let hc = |c: &Control| (c.decks[0].as_ref().unwrap().history.len(), c.decks[0].as_ref().unwrap().cursor);
        assert_eq!(hc(&c), (2, 1));
        assert_eq!(line_diff(v1, v2), (1, 0));

        c.travel(-1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), v1, "le fichier contient la v1");
        c.reload(false); // ce que ferait le surveillant de fichier
        assert_eq!(hc(&c), (2, 0), "pas de nouvelle entrée");
        assert_eq!(c.tracks.len(), 1);

        c.travel(1);
        c.reload(false);
        assert_eq!(hc(&c), (2, 1));
        c.travel(1); // rien après la dernière
        assert_eq!(std::fs::read_to_string(&path).unwrap(), v2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controleur_midi() {
        let mut c = test_control(&[("kick", "perc"), ("bass", "saw")]);
        let set = lang::parse("kick \"bd\"\nbass saw \"c2\"\nmap cc 21 filter\nmap cc 22 fader bass\nmap cc 23 eq low\nmap note 36 mute kick", Arc::new(SampleBank::default())).unwrap();
        c.maps = set.maps;
        let sh = Shared::new();
        c.on_midi(&[0xB0, 21, 0], &sh);
        assert_eq!(c.filter, -1.0);
        c.on_midi(&[0xB3, 21, 64], &sh); // autre canal, centre : neutre
        assert_eq!(c.filter, 0.0);
        c.on_midi(&[0xB0, 22, 127], &sh);
        assert_eq!(c.faders["bass"], 1.0);
        c.on_midi(&[0xB0, 23, 0], &sh);
        assert_eq!(c.eq[0], 0.0, "potard à gauche = kill");
        c.on_midi(&[0xB0, 23, 64], &sh);
        assert_eq!(c.eq[0], 1.0, "au centre = neutre");
        c.on_midi(&[0x90, 36, 100], &sh);
        assert!(c.mutes.contains("kick"));
        c.on_midi(&[0x90, 36, 0], &sh); // note-on vélocité 0 = relâchement : ignoré
        assert!(c.mutes.contains("kick"));
        c.on_midi(&[0x90, 36, 90], &sh);
        assert!(!c.mutes.contains("kick"));
    }

    #[test]
    fn deux_decks_noms_qualifies() {
        let dir = std::env::temp_dir().join(format!("platine-decks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.dj"), dir.join("b.dj"));
        std::fs::write(&a, "kick \"bd*4\"\nbass saw \"c2\"\n").unwrap();
        std::fs::write(&b, "kick \"bd*2\"\nmap cc 7 fader kick\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.load(0, &a).unwrap();
        c.load(1, &b).unwrap();
        let names: Vec<_> = c.tracks.iter().map(|t| (t.name.as_str(), t.slot)).collect();
        assert_eq!(names, [("kick", 0), ("bass", 1), ("b.kick", MAX_TRACKS)]);
        assert!(c.load(1, &a).is_err(), "même fichier sur les deux decks");
        // Le set du deck B porte des noms qualifiés : `mute b.kick` ne touche pas A.
        let sets: Vec<_> = rx.try_iter().filter_map(|m| if let Cmd::Load { deck, set } = m { Some((deck, set)) } else { None }).collect();
        assert_eq!(sets[1].0, 1);
        assert_eq!(sets[1].1.tracks[0].hash, name_hash("b.kick"));
        assert_eq!(sets[0].1.tracks[0].hash, name_hash("kick"));
        // L'affectation MIDI du deck B vise sa propre piste.
        c.on_midi(&[0xB0, 7, 0], &Shared::new());
        assert_eq!(c.faders.get("b.kick"), Some(&0.0));
        assert!(!c.faders.contains_key("kick"));
        c.mutes.insert("b.kick".into());
        c.eject(1);
        assert!(c.mutes.is_empty() && c.tracks.len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scenes_et_casque() {
        let dir = std::env::temp_dir().join(format!("platine-scenes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.dj");
        std::fs::write(&a, "kick \"bd*4\"\nhats \"hh*8\"\nbass saw \"c2\"\nscene intro kick hats\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.load(0, &a).unwrap();
        let _ = rx.try_iter().count();
        c.scene("intro");
        assert!(c.mutes.contains("bass") && !c.mutes.contains("kick"));
        let queued: Vec<(u64, bool)> = rx.try_iter().filter_map(|m| if let Cmd::QueueMute { hash, on } = m { Some((hash, on)) } else { None }).collect();
        assert_eq!(queued.len(), 3);
        assert!(queued.contains(&(name_hash("bass"), true)) && queued.contains(&(name_hash("kick"), false)));
        c.scene("all");
        assert!(c.mutes.is_empty());
        c.scene("intor"); // faute de frappe : rien ne change
        assert!(c.mutes.is_empty());
        // Sans sortie casque, cue ne fait rien ; avec, deux appuis = on / off.
        c.cue("b");
        assert_eq!(c.cue, CueTarget::Off);
        c.cue_name = Some("casque".into());
        c.cue("kick");
        assert_eq!(c.cue, CueTarget::Track(name_hash("kick")));
        c.cue("kick");
        assert_eq!(c.cue, CueTarget::Off);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tap_tempo() {
        assert_eq!(bpm_from_taps(&[0.0, 0.5, 1.0]), None, "il faut 4 frappes");
        let b = bpm_from_taps(&[0.0, 0.5, 1.01, 1.49, 2.0]).unwrap();
        assert!((b - 120.0).abs() < 1.5, "{b}");
        // Une frappe ratée (trop tôt) ne fausse pas le résultat.
        let b = bpm_from_taps(&[0.0, 0.484, 0.968, 1.2, 1.452, 1.936]).unwrap();
        assert!((b - 124.0).abs() < 1.0, "{b}");
    }
}
