//! Mode live : sortie audio, rechargement à chaud du fichier, commandes,
//! synchro MIDI, enregistrement du set en WAV.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Weak;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use notify::Watcher;

use crate::engine::{Cmd, CueTarget, DECKS, DeckOp, Engine, Garbage, Notice, SIDE_A, SIDE_B, Shared, TAP_DECIM, THRU, Timed};
use crate::lang::MAX_TRACKS;
use crate::lang::{self, TrackKind, deck_of, name_hash};
use crate::media;
use crate::player::Player;
use crate::midi;
use crate::samples::SampleBank;

mod file;
mod pilote;
mod console;
mod transitions;
mod diffusion;
mod remix;
mod jeu;
mod pads;
mod reglages;
mod commandes;
mod generatif;
mod diag;
mod instantanes;
mod biblio;
mod lancement;
mod audio;
#[cfg(test)]
mod tests;

use self::audio::*;
pub use self::commandes::*;
pub use self::diag::*;
pub use self::generatif::*;
pub use self::instantanes::*;
pub use self::lancement::*;


// ─── Journal : console simple ou panneau de l'interface ─────────────────────

static LOG: OnceLock<Sender<String>> = OnceLock::new();

thread_local! {
    /// Messages gardés au lieu d'être dits (une transition rejouée à blanc, voir `dry_run`).
    static HEARD: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// Affiche un message : dans le journal de l'interface si elle tourne, sinon sur la console.
pub fn say(msg: impl Into<String>) {
    let msg = msg.into();
    let Some(msg) = HEARD.with(|h| match h.borrow_mut().as_mut() {
        Some(v) => {
            v.push(msg);
            None
        }
        None => Some(msg),
    }) else {
        return;
    };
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
    let default_in = host.default_input_device().and_then(|d| d.description().ok()).map(|d| d.to_string());
    println!("Entrées audio (--input) :");
    if let Ok(inputs) = host.input_devices() {
        for (i, d) in inputs.enumerate() {
            let name = d.description().map(|d| d.to_string()).unwrap_or_else(|_| "?".into());
            let mark = if Some(&name) == default_in.as_ref() { "  (par défaut)" } else { "" };
            println!("  {i}: {name}{mark}");
        }
    }
    println!("  pc:<sortie> : capte ce que joue une sortie du PC (ex. --input \"pc:Casque\")");
    Ok(())
}

/// Noms des sorties audio, dans l'ordre des numéros, et laquelle est celle par défaut de Windows.
pub fn output_names() -> Vec<(String, bool)> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.description().ok()).map(|d| d.to_string());
    host.output_devices()
        .map(|it| {
            it.map(|d| {
                let n = d.description().map(|x| x.to_string()).unwrap_or_else(|_| "?".into());
                let def = Some(&n) == default.as_ref();
                (n, def)
            })
            .collect()
        })
        .unwrap_or_default()
}

/// Sortie audio : `spec` (numéro, nom ou morceau de nom, comme `platine devices`), sinon celle par défaut.
fn output_device(spec: Option<&str>) -> Result<(Device, String), String> {
    match spec {
        Some(s) => find_output(s),
        None => {
            let d = cpal::default_host().default_output_device().ok_or_else(|| "aucune sortie audio".to_string())?;
            let name = d.description().map(|x| x.to_string()).unwrap_or_default();
            Ok((d, name))
        }
    }
}

/// Sorties choisies pendant une soirée (`sortie`, `casque`), reprises au lancement suivant
/// quand ni `--device` ni `--cue` ne sont donnés. Gardées par leur nom (les numéros changent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedOutputs {
    pub main: Option<String>,
    pub cue: Option<String>,
}

impl SavedOutputs {
    fn file() -> PathBuf {
        media::data_dir().join("sorties.txt")
    }
    pub fn load() -> SavedOutputs {
        std::fs::read_to_string(Self::file()).map(|t| Self::parse(&t)).unwrap_or_default()
    }
    fn parse(t: &str) -> SavedOutputs {
        let get = |k: &str| t.lines().find_map(|l| l.strip_prefix(k)).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        SavedOutputs { main: get("sortie="), cue: get("casque=") }
    }
    fn text(&self) -> String {
        format!("sortie={}\ncasque={}\n", self.main.as_deref().unwrap_or(""), self.cue.as_deref().unwrap_or(""))
    }
    pub fn save(&self) {
        let _ = std::fs::create_dir_all(media::data_dir());
        let _ = std::fs::write(Self::file(), self.text());
    }
}

/// Demande au gardien de la sortie audio : changer de sortie principale, ou de casque (None : plus de casque).
pub enum OutReq {
    Main(Option<String>),
    Cue(Option<String>),
}

/// Effet maître posé par une transition : (deck, temps de fin, slot, état d'avant à remettre).
type MixFx = (usize, f32, usize, (bool, f32, f32));

#[derive(Default)]
pub struct LiveOpts {
    pub rec: Option<PathBuf>,
    pub device: Option<usize>,
    pub midi_in: Option<String>,
    pub midi_out: Option<String>,
    /// Contrôleur MIDI (potentiomètres / boutons affectés par `map` dans le set).
    pub midi_ctl: Option<String>,
    /// Sortie MIDI pour les LED du contrôleur (par défaut : même nom que `midi_ctl`).
    pub midi_led: Option<String>,
    /// Dossier de musique (bibliothèque).
    pub music: Option<PathBuf>,
    /// Décalage de l'horloge MIDI sortante, en ms (positif = plus tard).
    pub midi_offset: f64,
    /// Sortie casque pour la pré-écoute (numéro ou morceau de nom, voir `platine devices`).
    pub cue: Option<String>,
    /// Console texte simple au lieu de l'interface plein écran.
    pub plain: bool,
    /// Interface du terminal (ratatui) au lieu de la fenêtre graphique.
    pub tui: bool,
    /// Entrée audio (platine vinyle, autre table, « pc:<sortie> » pour capter ce que joue le PC).
    pub input: Option<String>,
    /// Ableton Link dès le départ.
    pub link: bool,
    /// Fichier d'affectations du contrôleur (sinon controleur.map à côté du set, s'il existe).
    pub map: Option<PathBuf>,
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

/// La porte vers le moteur : tout ce que le contrôle lui envoie passe ici, et le journal du mix
/// (`script on`, ou `rec on`) note ce qui se rejoue (voir `mixcode`).
#[derive(Clone)]
pub struct Tx {
    inner: Sender<Cmd>,
    journal: Arc<Mutex<Option<crate::mixcode::Journal>>>,
}

impl Tx {
    pub fn new(inner: Sender<Cmd>) -> Tx {
        Tx { inner, journal: Default::default() }
    }

    pub fn send(&self, c: Cmd) -> Result<(), mpsc::SendError<Cmd>> {
        if let Ok(mut j) = self.journal.lock()
            && let Some(j) = j.as_mut()
            && let Some(line) = crate::mixcode::cmd_text(&c)
        {
            j.push(line);
        }
        self.inner.send(c)
    }

    /// Une ligne du journal que la commande ne peut pas porter (le morceau chargé, la source d'un set).
    pub fn note(&self, line: String) {
        if let Ok(mut j) = self.journal.lock()
            && let Some(j) = j.as_mut()
        {
            j.push(line);
        }
    }
}

/// Lettre d'un deck pour l'affichage.
pub fn deck_letter(d: usize) -> char {
    ['A', 'B', 'C', 'D'][d.min(3)]
}

/// Nom de piste vu de la console : les pistes du deck B sont préfixées « b. ».
fn qualify(deck: usize, name: &str) -> String {
    if deck == 0 { name.to_string() } else { format!("{}.{name}", deck_letter(deck).to_ascii_lowercase()) }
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
    /// Erreur de la dernière lecture du fichier (l'ancienne version joue toujours).
    pub error: Option<String>,
    /// Code de passage qui joue à la place de celui du fichier (variation, morphing).
    pub passing: Option<Passing>,
}

/// Un code de passage : proposé par Platine, il joue sans être écrit dans le fichier.
pub struct Passing {
    pub src: String,
    /// « variation 3 », « morphing vers b · 50 % ».
    pub label: String,
}

impl DeckFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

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
            error: None,
            passing: None,
        }
    }
}

/// Un morceau sur un deck.
/// Le son décodé d'un morceau chargé, et ses stems s'il les a (capture, mashup, transcription).
pub struct Sound {
    pub path: PathBuf,
    pub audio: Arc<media::Audio>,
    pub stems: Option<Arc<media::Stems>>,
}

/// Où va une capture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CaptureTo {
    /// Un pad (None : le premier libre).
    Pad(Option<usize>),
    /// Le dossier samples/ du set .dj chargé, avec une piste ajoutée au set.
    Set,
}

/// Une capture demandée : la phrase qui commence au temps `start` de la grille du deck.
#[derive(Clone, Copy, Debug)]
pub struct Capture {
    pub deck: usize,
    pub start: f64,
    pub bars: u32,
    /// Stems demandés (None : ce qu'on entend sur le deck).
    pub gains: Option<([f32; 4], &'static str)>,
    pub to: CaptureTo,
}

/// Ce qu'on fera quand les stems seront là.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    /// Mashup entre `a` et `b` ; `voc` : le deck qui donne la voix (None : celui qui en a le plus).
    Mashup { voc: Option<usize>, a: usize, b: usize },
    Transcribe { deck: usize, start: f64, bars: u32 },
    Capture(Capture),
    /// Pont codé de `a` vers `b` sur `bars` mesures.
    Bridge { a: usize, b: usize, bars: u32 },
}

/// Un pont codé en cours : ses decks (le code est sur `c`), les volumes à rendre si on l'annule,
/// et la tranche du deck du code d'avant le pont (volume, côté du crossfader).
#[derive(Clone, Copy, Debug)]
pub struct BridgeRun {
    pub a: usize,
    pub b: usize,
    pub c: usize,
    pub va: f32,
    pub vb: f32,
    pub keep: (f32, u8),
}

/// Une action qui attend les stems de certains morceaux.
pub struct AfterStems {
    pub need: Vec<(usize, PathBuf)>,
    pub then: Then,
}


/// Une touche enfoncée : l'instant (en pas) et les notes qu'elle joue, avec leur pas dans la prise.
type Held = (f64, Vec<(u8, Option<usize>)>);

/// Le clavier MIDI : la piste où il joue, ce que joue une touche, l'enregistrement en cours.
pub struct Keys {
    pub deck: usize,
    pub track: String,
    /// Piste dans le moteur (deck × MAX_TRACKS + rang dans le set).
    slot: usize,
    /// Piste de batterie ou de samples : chaque touche joue ce son (et l'écrit sous ce nom).
    drum: Option<(lang::Value, String)>,
    pub rec: Option<KeyRec>,
    /// Touches enfoncées : position (mesures du maître), et les notes qu'elles jouent (avec leur pas enregistré).
    down: std::collections::HashMap<u8, Held>,
    /// Harmonie : la touche seule, ramenée dans la gamme, ou l'accord du degré ; et la tonalité
    /// imposée (sinon celle du morceau qui s'entend).
    pub harm: crate::clavier::Harm,
    pub harm_key: Option<crate::key::Key>,
}

/// Un enregistrement au clavier : la prise, la mesure du maître où la boucle commence, le motif
/// d'avant (pour `clavier efface`), et le dernier tour écrit dans le set.
pub struct KeyRec {
    pub take: crate::clavier::Take,
    pub start: f64,
    before: String,
    dirty: bool,
    written: i64,
}
/// Un edit écrit, à charger sur `target` s'il est toujours dans l'état d'alors (`was` : son morceau) et ne joue pas.
pub struct EditDone {
    pub file: PathBuf,
    pub target: Option<usize>,
    pub was: Option<PathBuf>,
}

pub struct TrackDeck {
    pub path: PathBuf,
    pub name: String,
    /// Grille, point de cue et hot cues (gardés d'une session à l'autre).
    pub meta: media::Meta,
    /// Durée (secondes) ; 0 pendant le chargement.
    pub secs: f64,
    pub loading: bool,
    /// Forme d'onde pour l'interface (calculée au chargement).
    pub wave: Option<Arc<media::Wave>>,
    /// Intro, breaks, drops, outro (calculés avec la forme d'onde, sur la grille).
    pub parts: Option<Arc<crate::structure::Structure>>,
}

type Wav = hound::WavWriter<std::io::BufWriter<std::fs::File>>;

/// Ordres pour le thread qui écrit l'enregistrement.
pub enum RecMsg {
    Start(Wav),
    Stop,
}

/// Un enregistrement en cours, et ses chapitres (un par morceau entendu dans la salle).
pub struct Recording {
    pub file: PathBuf,
    pub started: Instant,
    /// (secondes depuis le début, nom du morceau, chemin).
    pub marks: Vec<(f64, String, PathBuf)>,
}

impl Recording {
    /// Chapitres à côté du WAV : `.cue` (standard) et `.txt` (« 0:00 Artiste - Titre », Mixcloud / YouTube).
    pub fn write_chapters(&self) -> Result<(), String> {
        let wav = self.file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let title = self.file.file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let q = |s: &str| s.replace('"', "'");
        let mut cue = format!("PERFORMER \"Platine\"\nTITLE \"{}\"\nFILE \"{}\" WAVE\n", q(&title), q(&wav));
        let mut txt = String::new();
        for (i, (at, name, _)) in self.marks.iter().enumerate() {
            let (artist, t) = crate::now::split_artist(name);
            let frames = (at * 75.0).round() as u64; // le .cue compte en 1/75 s
            cue.push_str(&format!("  TRACK {:02} AUDIO\n    TITLE \"{}\"\n", i + 1, q(t)));
            if let Some(a) = artist {
                cue.push_str(&format!("    PERFORMER \"{}\"\n", q(a)));
            }
            cue.push_str(&format!("    INDEX 01 {:02}:{:02}:{:02}\n", frames / 75 / 60, frames / 75 % 60, frames % 75));
            let s = *at as u64;
            let stamp = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) };
            txt.push_str(&format!("{stamp} {name}\n"));
        }
        std::fs::write(self.file.with_extension("cue"), cue).map_err(|e| e.to_string())?;
        std::fs::write(self.file.with_extension("txt"), txt).map_err(|e| e.to_string())
    }
}

/// Dossier par défaut des enregistrements : « Musique\Platine », sinon le dossier de Platine.
/// Un WAV (entier ou flottant) en audio stéréo entrelacé.
fn read_wav(path: &Path) -> Result<media::Audio, String> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{} : {e}", path.display()))?;
    let spec = r.spec();
    let mono: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().filter_map(Result::ok).collect(),
        hound::SampleFormat::Int => {
            let k = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().filter_map(Result::ok).map(|x| x as f32 * k).collect()
        }
    };
    let data = if spec.channels == 1 { mono.iter().flat_map(|x| [*x, *x]).collect() } else { mono.chunks(spec.channels as usize).flat_map(|c| [c[0], c[1]]).collect() };
    Ok(media::Audio { data, sr: spec.sample_rate as f32 })
}

fn rec_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Music"))
        .filter(|m| m.is_dir())
        .map(|m| m.join("Platine"))
        .unwrap_or_else(|| media::data_dir().join("enregistrements"))
}

/// Changement de console prévu par une transition (l'affichage suit le moteur).
#[derive(Clone, Copy, Debug)]
enum Planned {
    Eq(usize, usize, f32),
    Vol(usize, f32),
    Xf(f32),
    Filter(usize, f32),
    Mfx(usize, bool, f32),
}

/// Une tranche de la console.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strip {
    pub vol: f32,
    pub eq: [f32; 3],
    pub filter: f32,
    pub assign: u8,
}

impl Default for Strip {
    fn default() -> Self {
        Strip { vol: 1.0, eq: [1.0; 3], filter: 0.0, assign: THRU }
    }
}

/// Apprentissage d'un contrôleur : on bouge chaque commande à son tour.
struct Learn {
    steps: Vec<lang::MapAction>,
    i: usize,
    got: Vec<lang::Mapping>,
    path: PathBuf,
    /// Dernier message capturé : on l'ignore un instant (un potard envoie une rafale).
    last: Option<(lang::MidiSrc, u8, Instant)>,
}

/// Ce qu'on demande pendant `learn`, pour un contrôleur à deux decks.
fn learn_steps() -> Vec<lang::MapAction> {
    use lang::MapAction as A;
    let mut v = Vec::new();
    for d in 0..2 {
        v.extend([
            A::DeckPlay(d),
            A::CuePoint(d),
            A::Sync(d),
            A::Keylock(d),
            A::Cue(["a", "b"][d].into()),
            A::Hot(d, 1),
            A::Hot(d, 2),
            A::Hot(d, 3),
            A::Hot(d, 4),
            A::Loop(d, 4.0),
            A::Vol(d),
            A::DeckEq(d, 2),
            A::DeckEq(d, 1),
            A::DeckEq(d, 0),
            A::DeckFilter(d),
            A::Pitch(d, 8.0),
            A::Jog(d),
        ]);
    }
    v.push(A::Xfade);
    v
}

/// Ce que l'action attend : un bouton (note) ou un potard (cc / pitch bend).
fn wants_button(a: &lang::MapAction) -> bool {
    use lang::MapAction as A;
    matches!(
        a,
        A::Mute(_) | A::Solo(_) | A::Kill(_) | A::Tap | A::Back | A::Play | A::Nudge(_) | A::Scene(_) | A::Cue(_) | A::DeckPlay(_) | A::CuePoint(_) | A::Sync(_) | A::Keylock(_) | A::Hot(..) | A::Loop(..) | A::LoopScale(..) | A::Jump(..) | A::Echo(_) | A::EchoOut(_) | A::Brake(_) | A::Roll(..) | A::Repeat(..) | A::Freeze(_) | A::Reverse(_) | A::Slip(_) | A::Pad(_) | A::Sample(..) | A::KeySync(_) | A::Spinback(_) | A::Fx(..)
    )
}

fn describe_action(a: &lang::MapAction) -> String {
    let line = lang::map_line(&lang::Mapping { src: lang::MidiSrc::Cc(0), ch: None, action: a.clone() });
    let act = line.trim_start_matches("map cc 0 ").to_string();
    let kind = if wants_button(a) { "bouton" } else if matches!(a, lang::MapAction::Jog(_)) { "jog (tourne-le)" } else { "potard / fader" };
    format!("{act}  [{kind}]")
}

/// « 4 mesures », « 1 mesure », ou en temps sous la mesure.
/// « (+1) » après une tonalité transposée, rien sinon.
pub fn semis_label(s: i32) -> String {
    if s == 0 { String::new() } else { format!(" ({s:+})") }
}

pub fn bars_label(bars: f32) -> String {
    if bars < 0.99 {
        beats_label(bars * 4.0)
    } else if (bars - 1.0).abs() < 0.01 {
        "1 mesure".into()
    } else {
        format!("{} mesures", bars.round() as u32)
    }
}

/// Longueur en temps lisible : « 1/4 », « 1 temps », « 8 temps ».
/// Retard ou période d'un effet : « 3/4 temps », « 1/2 temps », « 8 temps ».
/// « ★★★☆☆ » (0 : « pas noté »).
pub fn stars_text(n: u8) -> String {
    if n == 0 { "pas noté".into() } else { (0..5).map(|i| if i < n { '★' } else { '☆' }).collect() }
}

pub fn fx_time(b: f32) -> String {
    let q = b * 4.0;
    if b < 1.0 && (q - q.round()).abs() < 0.01 && q.round() as u32 % 2 == 1 {
        format!("{}/4 temps", q.round() as u32)
    } else if b < 0.99 {
        format!("{} temps", beats_label(b))
    } else {
        beats_label(b)
    }
}

pub fn beats_label(b: f32) -> String {
    if b < 0.99 {
        format!("1/{}", (1.0 / b).round() as u32)
    } else if (b - 1.0).abs() < 0.01 {
        "1 temps".into()
    } else if b.fract().abs() < 0.01 {
        format!("{} temps", b.round() as u32)
    } else {
        format!("{b:.2} temps")
    }
}

/// Le morceau visé par `list add` : deck (`b`), n° de résultat (`3`), sinon celui qui joue.
fn list_target(c: &Control, what: &[&str], shared: &Shared) -> Option<PathBuf> {
    match what {
        [] => c.mix_target(shared).and_then(|(d, _)| c.media[d].as_ref()).map(|m| m.path.clone()),
        [w] => match (deck_of(w), w.parse::<usize>()) {
            (Some(d), _) => c.media[d].as_ref().map(|m| m.path.clone()),
            (None, Ok(n)) => c.found.get(n.wrapping_sub(1)).cloned(),
            _ => None,
        },
        _ => None,
    }
}

/// Pilote automatique en marche : il choisit, charge, prépare et enchaîne les morceaux.
pub struct Pilot {
    pub style: crate::pilot::Style,
    /// Animations pendant les transitions : 0 aucune … 3 beaucoup.
    pub fx: u8,
    /// Le morceau suivant, choisi (et sa transition une fois chargé).
    pub next: Option<NextUp>,
    /// Dernières décisions, la plus récente en dernier.
    pub log: std::collections::VecDeque<String>,
    /// Le journal du mix : chaque décision y est notée, à son instant (`// pilote : …`).
    tx: Tx,
    /// Morceaux écartés pour ce choix (« autre », chargement raté).
    skip: Vec<PathBuf>,
    /// Silence entendu pendant la lecture (secondes) : filet de sécurité.
    quiet: f32,
    /// Tempo à rejoindre en douceur une fois la transition finie.
    glide: Option<f64>,
    /// Le morceau qui sort boucle en attendant le suivant.
    holding: bool,
    /// Transitions faites : fait tourner les genres de mélange d'une fois à l'autre.
    mixes: u32,
    /// Morceaux que le pilote a déjà fait jouer (même moins de 30 s).
    played: Vec<PathBuf>,
    /// Rien à jouer : déjà dit.
    starved: bool,
}

/// Le suivant prévu par le pilote.
pub struct NextUp {
    pub deck: usize,
    pub path: PathBuf,
    pub name: String,
    pub why: String,
    /// Demande du public qu'il exauce.
    pub request: Option<u32>,
    pub plan: Option<crate::pilot::Transition>,
    /// Temps du maître où la transition commence.
    pub start: Option<f64>,
}

impl Pilot {
    fn new(style: crate::pilot::Style, tx: Tx) -> Pilot {
        Pilot { style, fx: 1, next: None, log: Default::default(), tx, skip: Vec::new(), quiet: 0.0, glide: None, holding: false, played: Vec::new(), starved: false, mixes: 0 }
    }

    fn note(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        say(format!("  pilote : {msg}"));
        // Dans le script du mix : une note datée, que le rendu ignore (une seule ligne).
        self.tx.note(format!("// pilote : {}", msg.replace('\n', " ")));
        self.log.push_back(format!("{} {msg}", crate::session::clock_now()));
        while self.log.len() > 40 {
            self.log.pop_front();
        }
    }
}

/// Plan de soirée en cours.
pub struct Plan {
    pub curve: crate::plan::Curve,
    /// Durée voulue (secondes).
    pub total: f64,
    /// Début (secondes Unix) : quand le premier morceau a joué.
    pub started: Option<u64>,
    pub items: Vec<crate::plan::Item>,
}

/// Où en est la soirée : temps passé, durée voulue et prévue, écart (positif : en retard), morceau du plan.
#[derive(Clone, Copy, Debug)]
pub struct PlanStatus {
    pub elapsed: f64,
    pub total: f64,
    pub planned: f64,
    pub delta: Option<f64>,
    pub index: Option<usize>,
    pub want: f32,
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// « 1 h 05 » ou « 42 min ».
pub fn fmt_minutes(secs: f64) -> String {
    let m = (secs / 60.0).round() as u64;
    if m >= 60 { format!("{} h {:02}", m / 60, m % 60) } else { format!("{m} min") }
}

/// L'écart au plan, en mots (positif : en retard).
pub fn delta_text(d: f64) -> String {
    let m = (d.abs() / 60.0).round();
    if m < 1.0 {
        "dans les temps".into()
    } else if d > 0.0 {
        format!("en retard de {m} min → mixe plus tôt")
    } else {
        format!("en avance de {m} min → laisse respirer les morceaux")
    }
}

/// Nom d'un morceau d'après son fichier.
fn title_of(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Transitions toutes prêtes (`transition NOM`).
pub const TRANSITIONS: [&str; 16] = ["fondu", "basses", "filtre", "echo", "boucle", "roll", "drop", "hachage", "jet", "reverb", "pont", "frein", "spinback", "coupure", "stems", "auto"];

/// Nom de transition tapé (accents, anglais, abréviations) → nom de `TRANSITIONS`.
pub fn transition_kind(kind: &str) -> Option<&'static str> {
    Some(match crate::library::fold(kind).as_str() {
        "fondu" | "mix" | "fade" => "fondu",
        "basses" | "basse" | "bass" | "swap" => "basses",
        "filtre" | "filter" => "filtre",
        "echo" => "echo",
        "boucle" | "loop" => "boucle",
        "roll" | "stutter" => "roll",
        "drop" => "drop",
        "hachage" | "hache" | "gate" | "chop" => "hachage",
        "jet" | "flanger" => "jet",
        "reverb" => "reverb",
        "pont" | "tempo" | "bridge" => "pont",
        "frein" | "brake" => "frein",
        "spinback" | "spin" => "spinback",
        "coupure" | "coupe" | "cut" => "coupure",
        "stems" | "couches" | "layers" => "stems",
        "auto" => "auto",
        _ => return None,
    })
}

/// « voix ● · batterie ○ · basse ● · mélodie 50 % ».
/// Le texte avec la ligne `line` remplacée, si elle vaut toujours `seen` (tabulations comptées
/// comme deux espaces, comme dans la vue code). Les fins de ligne sont gardées.
/// WAV stéréo 32 bits flottants.
fn write_wav(path: &Path, buf: &[f32], sr: f32) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
    let spec = hound::WavSpec { channels: 2, sample_rate: sr as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for x in buf {
        w.write_sample(*x).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

pub fn replace_line(src: &str, line: usize, seen: &str, new: &str) -> Option<String> {
    let mut out = String::with_capacity(src.len() + new.len());
    let mut found = false;
    for (i, l) in src.split_inclusive('\n').enumerate() {
        if i == line {
            let body = l.trim_end_matches(['\n', '\r']);
            if body.replace('\t', "  ") != seen {
                return None;
            }
            out.push_str(new);
            out.push_str(&l[body.len()..]);
            found = true;
        } else {
            out.push_str(l);
        }
    }
    found.then_some(out)
}

pub fn stems_line(g: [f32; 4]) -> String {
    crate::stems::NAMES
        .iter()
        .zip(g)
        .map(|(n, x)| match x {
            x if x > 0.99 => format!("{n} ●"),
            x if x < 0.01 => format!("{n} ○"),
            x => format!("{n} {:.0} %", x * 100.0),
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// « filtre sur 4 mesures », « écho », « pont de tempo sur 16 mesures ».
pub fn transition_label(kind: &str, bars: f64) -> String {
    let name = match kind {
        "echo" => "écho",
        "basses" => "échange de basses",
        "boucle" => "sortie en boucle",
        "pont" => "pont de tempo",
        "hachage" => "hachage (gate)",
        "jet" => "jet (flanger)",
        "stems" => "passage par stems",
        k => k,
    };
    if matches!(kind, "fondu" | "basses" | "filtre" | "boucle" | "hachage" | "jet" | "reverb" | "pont" | "stems") {
        format!("{name} sur {bars} mesure{}", if bars > 1.0 { "s" } else { "" })
    } else {
        name.to_string()
    }
}

/// « gate 1/8 (80%) », « flanger 8 temps (80%) », « effet coupé ».
pub fn fx_label((kind, beats, amt): (u8, f32, f32)) -> String {
    match kind {
        1 => format!("gate {} ({:.0}%)", beats_label(beats).trim_end_matches(" temps"), amt * 100.0),
        2 => format!("flanger {} ({:.0}%)", beats_label(beats), amt * 100.0),
        _ => "effet coupé".into(),
    }
}

/// Nombre de temps tapé : « 8 », « 0.5 », « 1/4 » (de 1/32 à 64).
fn beats_arg(s: &str) -> Option<f32> {
    let v = match s.split_once('/') {
        Some((a, b)) => a.parse::<f32>().ok()? / b.parse::<f32>().ok().filter(|b| *b > 0.0)?,
        None => s.replace(',', ".").parse().ok()?,
    };
    (1.0 / 32.0..=64.0).contains(&v).then_some(v)
}

/// Automix : faut-il lancer la transition maintenant, et sur combien de mesures ?
/// Avec une outro repérée (8 mesures ou plus) : à son début. Sinon : pour finir 8 temps avant la fin.
/// La transition ne dure pas plus que l'intro du suivant, quand il en a une d'au moins 8 mesures.
fn automix_plan(m: &TrackDeck, secs: f64, mix_bars: f32, next: Option<&crate::structure::Structure>) -> Option<(f32, String)> {
    let beat_now = m.meta.beat_at(secs);
    let left = (m.secs - secs) * m.meta.bpm / 60.0; // temps qu'il reste au morceau
    let mut bars = mix_bars;
    let mut why = String::new();
    if let Some(n) = next.map(|s| s.intro_bars()).filter(|b| *b >= 8 && (*b as f32) < mix_bars) {
        bars = n as f32;
        why = format!(", calée sur l'intro de {n} mesures du suivant");
    }
    let outro = m.parts.as_ref().and_then(|s| s.outro()).filter(|o| o.bars >= 8);
    let at_outro = outro.is_some_and(|o| (-8.0..=6.0).contains(&(o.bar as f64 * 4.0 - beat_now)));
    let at_end = left <= bars as f64 * 4.0 + 12.0;
    if !at_outro && !at_end {
        return None;
    }
    let bars = bars.min(((left - 12.0) / 4.0).floor().max(1.0) as f32);
    let when = if at_outro { "début de l'outro" } else { "fin du morceau" };
    Some((bars, format!("{when} → transition sur {bars} mesures{why}")))
}

/// Temps « m:ss ».
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Tout ce que partagent les commandes, l'interface et le surveillant de fichier.
pub struct Control {
    tx: Tx,
    /// Sets .dj des decks A à D (vide tant qu'on n'a rien chargé dessus).
    pub decks: [Option<DeckFile>; DECKS],
    /// Morceaux chargés (MP3, FLAC…), par deck.
    pub media: [Option<TrackDeck>; DECKS],
    /// Deck qui reçoit l'entrée audio, et si une entrée est ouverte.
    pub input_deck: Option<usize>,
    pub has_input: bool,
    /// Tranches de console (volume, EQ, filtre, côté du crossfader).
    pub strips: [Strip; DECKS],
    /// Tempo calé sur l'entrée audio (`follow`).
    pub follow: bool,
    /// Ableton Link (Rekordbox, Traktor, Serato, Ableton…).
    pub link: Option<Arc<crate::link::Link>>,
    pub link_peers: usize,
    /// Bibliothèque : morceaux du dossier de musique (parcouru en arrière-plan).
    pub library: Vec<crate::library::Entry>,
    /// Listes de morceaux (« crates ») et celle où `Inser` ajoute dans la bibliothèque.
    pub crates: Vec<crate::library::Crate>,
    pub crate_cur: String,
    /// File d'attente de la soirée, chargement automatique, et son fichier.
    pub queue: Vec<PathBuf>,
    pub queue_auto: bool,
    pub queue_file: PathBuf,
    /// Plan de soirée (durée, courbe, morceaux) et son fichier.
    pub plan: Option<Plan>,
    pub plan_file: PathBuf,
    /// Écran public ouvert (fenêtre graphique seulement).
    pub screen: bool,
    /// Notes de préparation (étoiles, énergie), lues au premier besoin, et leur fichier.
    notes: Option<HashMap<PathBuf, crate::library::Note>>,
    pub notes_file: PathBuf,
    /// Tags des morceaux (lus au premier besoin) et leur fichier.
    tags: Option<HashMap<PathBuf, Vec<String>>>,
    pub tags_file: PathBuf,
    /// Tags lus dans les fichiers (taille du fichier à la lecture, tags), et où ils sont gardés.
    file_tags: Option<HashMap<PathBuf, (u64, crate::library::FileTags)>>,
    pub file_tags_file: PathBuf,
    /// Listes intelligentes (une recherche nommée) et leur fichier.
    pub smart: Vec<crate::library::Smart>,
    pub smart_file: PathBuf,
    /// Cues et hot cues posés sur le temps le plus proche de la grille.
    pub quantize: bool,
    /// Mode slip par deck : après une boucle ou un roll, on repart où le morceau en serait.
    pub slip: [bool; DECKS],
    /// Taille du roll d'Alt+R (en temps).
    pub roll_size: f32,
    /// Pads : ce qu'il y a sur chacun, et leur volume.
    pub pads: [Option<crate::pads::Source>; crate::pads::PADS],
    pub pad_vol: f32,
    /// Rack d'effets du master (ordre de `engine::MFX`) : en marche, dosage, période ou retard en temps.
    pub mfx: [(bool, f32, f32); 5],
    /// Fréquence de la sortie (pour fabriquer les sons des pads).
    pub sr: f32,
    /// Effet rythmique par deck : genre (0 aucun, 1 gate, 2 flanger), période en temps, dosage.
    pub fx: [(u8, f32, f32); DECKS],
    /// Instantanés de la console (`instant N`, `rappel N`) et macros.
    pub snaps: [Option<Snapshot>; SNAPS],
    /// Fondu d'instantané en cours : les curseurs affichés le suivent, `rappel stop` l'arrête.
    pub snap_fade: Option<SnapFade>,
    pub macros: Vec<Macro>,
    /// Transition en cours (de, vers, premier et dernier temps du maître).
    pub mixing: Option<(usize, usize, f64, f64)>,
    /// Pont codé en cours (avec `mixing`).
    pub bridge: Option<BridgeRun>,
    /// Séquenceur en « nouveau set » : pour chaque deck, le deck de sa copie de travail et son fichier.
    pub forks: [Option<(usize, PathBuf)>; DECKS],
    /// Variations génératives par deck, morphing et montée en cours.
    pub varies: [Option<Varie>; DECKS],
    pub morph: Option<Morph>,
    /// Pistes verrouillées par deck : ni les variations ni le morphing n'y touchent.
    pub track_locks: [Vec<String>; DECKS],
    pub montee: Option<Montee>,
    /// Ton style (appris sur tes scripts de soirée), et combien de transitions il a choisies.
    pub style: Option<crate::style::Profile>,
    style_n: std::cell::Cell<u32>,
    /// Une répétition est en train d'être rendue.
    pub rehearse_busy: Arc<AtomicBool>,
    /// Ce que la transition va changer sur la console, et quand (pour l'affichage).
    planned: Vec<(f64, Planned)>,
    /// Ce qu'une transition à effets (filtre, reverb) remet en place si on l'annule : deck, filtre, reverb du master.
    mix_fx: Option<MixFx>,
    /// Saut de tempo à faire quand le prochain morceau entre (pilote, sortie franche).
    jump_tempo: Option<f32>,
    /// Pilote automatique (None : coupé).
    pub pilot: Option<Pilot>,
    /// Règles du pilote (gardées quand il est coupé) : transitions, tempo, mots, verrous.
    pub pilot_rules: crate::pilot::Rules,
    /// Où les règles sont gardées d'une soirée à l'autre (vide : nulle part, comme dans les tests).
    pub pilot_rules_file: PathBuf,
    /// Dernier enregistrement fini (pour `publier`), et préparation automatique à l'arrêt.
    pub last_rec: Option<PathBuf>,
    /// Dernier script de mix écrit, et l'en-tête de celui en cours.
    pub last_script: Option<PathBuf>,
    script_head: String,
    pub publish_auto: bool,
    /// Coach : note chaque transition dans la console (la dernière reste affichée sous le crossfader).
    pub coach: bool,
    pub coach_last: Option<(String, f32, Instant)>,
    /// Analyse de la bibliothèque en arrière-plan (vrai : en cours ; faux : arrêt demandé).
    analysing: Arc<AtomicBool>,
    /// Liste d'achats (morceaux Spotify absents de la bibliothèque).
    pub achats: crate::achats::Achats,
    /// Séparation des stems : morceaux en attente (un seul calcul à la fois, dans un thread).
    pub stems_q: Arc<Mutex<crate::stems::Queue>>,
    /// Son décodé et stems des morceaux chargés (capture, mashup, transcription).
    pub sound: [Option<Sound>; DECKS],
    /// Mashup en cours : (deck qui donne la voix, deck qui donne l'instru).
    pub mashup: Option<(usize, usize)>,
    /// Actions qui attendent des stems (relancées dès qu'ils arrivent).
    pub after_stems: Vec<AfterStems>,
    /// Edits rendus, à charger au prochain tick.
    pub edits_done: std::sync::Arc<Mutex<Vec<EditDone>>>,
    /// Clavier MIDI (`clavier a lead`) et son entrée ouverte à la demande.
    pub keys: Option<Keys>,
    keys_in: Option<(midir::MidiInputConnection<()>, String)>,
    /// L'état partagé du moteur, pour les entrées ouvertes en cours de route.
    pub shared_arc: Option<Arc<Shared>>,
    /// Import automatique : surveillance de Téléchargements (None : coupé), son dossier, derniers rangés.
    inbox: Option<notify::RecommendedWatcher>,
    pub inbox_dir: Option<PathBuf>,
    pub imported: std::collections::VecDeque<String>,
    /// Automix : actif (avec une liste ou les suggestions), longueur des transitions en mesures.
    pub automix: Option<Option<String>>,
    pub mix_bars: f32,
    /// Enregistreur (thread qui écrit le WAV) et enregistrement en cours.
    rec_tx: Option<Sender<RecMsg>>,
    pub rec: Option<Recording>,
    /// Journal du mix en cours (`script on`) : dernière sauvegarde, pour l'écrire au fil de l'eau.
    script_saved: Option<Instant>,
    /// Page « en ce moment » (OBS, écran) et ce qu'elle affiche.
    pub now: Option<crate::now::Server>,
    /// Demandes du public (page sur le réseau local).
    pub crowd: Option<crate::demandes::Server>,
    /// Playlist Spotify de la soirée, tenue à jour en direct.
    pub spotify_live: Option<crate::spotify::LiveList>,
    now_state: crate::now::State,
    pub music_root: Option<PathBuf>,
    pub scanning: bool,
    /// Derniers résultats de `find` (pour `load b 3`).
    found: Vec<PathBuf>,
    /// Taille des sauts (Alt+↑/↓) et des boucles (Alt+L), en temps.
    pub jump_size: f32,
    pub loop_size: f32,
    /// Gain automatique (sonie des morceaux ramenée au même niveau).
    pub autogain: bool,
    /// Réglage de gain du DJ par deck (dB), en plus du gain automatique.
    pub trim: [f32; DECKS],
    /// Écho de transition par deck : niveau envoyé (0 = coupé) et retard en temps.
    pub echo: [f32; DECKS],
    pub echo_beats: [f32; DECKS],
    /// Morceaux passés dans la salle ce soir (et leur fichier d'historique).
    pub tracklist: crate::session::Tracklist,
    /// Bilan de la soirée : transitions, niveau, limiteur.
    pub night: crate::bilan::Night,
    /// Secondes d'écoute dans la salle du morceau de chaque deck, et s'il est déjà noté.
    heard: [f32; DECKS],
    logged: [bool; DECKS],
    /// Session (reprise après un plantage) : fichier, dernier état écrit, session interrompue
    /// trouvée au lancement, et positions à retrouver une fois les morceaux chargés.
    pub session_file: Option<PathBuf>,
    session_saved: String,
    pub restorable: Option<String>,
    pending_seek: [Option<f64>; DECKS],
    /// Keylock voulu par deck (gardé quand on change de morceau).
    pub keylock: [bool; DECKS],
    /// Key sync : transposition de chaque deck (demi-tons), remise à 0 au chargement.
    pub semis: [i32; DECKS],
    /// Cues automatiques (début des sections), sur les emplacements de hot cue libres ; jamais enregistrés.
    pub auto_cues: [[Option<(f64, crate::structure::Part)>; 8]; DECKS],
    /// Poser les cues automatiques au chargement.
    pub autocue: bool,
    /// Affectations du fichier de contrôleur (`learn`, `--map`).
    ctl_maps: Vec<lang::Mapping>,
    pub map_path: Option<PathBuf>,
    /// Dossier des profils de contrôleur gardés (`controleur garde nom`), et leurs noms.
    pub(crate) profiles_dir: PathBuf,
    pub profiles: Vec<String>,
    learn: Option<Learn>,
    /// Accès à soi-même pour les chargements en arrière-plan.
    me: Weak<Mutex<Control>>,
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
    /// Sortie principale en cours, et la ligne vers son gardien (changer de sortie en direct).
    pub out_name: String,
    out_tx: Option<Sender<OutReq>>,
    /// Casque : dosage pré-écoute → master (0 … 1), volume, mode split.
    pub cue_mix: f32,
    pub cue_vol: f32,
    pub cue_split: bool,
    /// Dernière scène lancée.
    pub scene: Option<String>,
    /// Surveillance des dossiers des fichiers chargés (un `load b` ailleurs l'étend).
    watcher: Option<notify::RecommendedWatcher>,
    watched: Arc<Mutex<Vec<PathBuf>>>,
}

impl Control {
    fn new(tx: Sender<Cmd>, external: bool, info: Vec<String>) -> Control {
        let tx = Tx::new(tx);
        let (snaps, macros) = load_console();
        Control {
            tx,
            snaps,
            snap_fade: None,
            macros,
            decks: Default::default(),
            media: Default::default(),
            input_deck: None,
            has_input: false,
            strips: std::array::from_fn(|d| Strip { assign: [SIDE_A, SIDE_B, THRU, THRU][d], ..Strip::default() }),
            follow: false,
            link: None,
            link_peers: 0,
            keylock: [true; DECKS],
            semis: [0; DECKS],
            auto_cues: [[None; 8]; DECKS],
            autocue: true,
            autogain: true,
            jump_size: 16.0,
            loop_size: 4.0,
            trim: [0.0; DECKS],
            echo: [0.0; DECKS],
            echo_beats: [0.75; DECKS],
            tracklist: Default::default(),
            night: Default::default(),
            heard: [0.0; DECKS],
            logged: [false; DECKS],
            session_file: None,
            session_saved: String::new(),
            restorable: None,
            pending_seek: [None; DECKS],
            library: Vec::new(),
            crates: Vec::new(),
            crate_cur: "favoris".into(),
            queue: Vec::new(),
            queue_auto: false,
            queue_file: media::data_dir().join("file-attente.m3u8"),
            plan: None,
            plan_file: media::data_dir().join("plan-soiree.txt"),
            screen: false,
            notes: None,
            notes_file: crate::library::notes_file(),
            tags: None,
            // Les tests ne lisent ni n'écrivent le vrai dossier de données (ils posent leurs fichiers).
            tags_file: if cfg!(test) { PathBuf::new() } else { crate::library::tags_file() },
            file_tags: None,
            file_tags_file: if cfg!(test) { PathBuf::new() } else { crate::library::file_tags_file() },
            smart: if cfg!(test) { Vec::new() } else { std::fs::read_to_string(crate::library::smart_file()).map(|t| crate::library::parse_smart(&t)).unwrap_or_default() },
            smart_file: if cfg!(test) { PathBuf::new() } else { crate::library::smart_file() },
            quantize: true,
            slip: [false; DECKS],
            roll_size: 0.25,
            pads: Default::default(),
            pad_vol: 1.0,
            mfx: crate::engine::MFX.map(|(_, beats)| (false, 0.5, beats)),
            sr: 48000.0,
            fx: [(0, 0.125, 0.8); DECKS],
            mixing: None,
            bridge: None,
            forks: Default::default(),
            varies: Default::default(),
            morph: None,
            track_locks: Default::default(),
            montee: None,
            style: style_at_start(),
            style_n: Default::default(),
            rehearse_busy: Arc::new(AtomicBool::new(false)),
            mix_fx: None,
            jump_tempo: None,
            pilot: None,
            pilot_rules: if cfg!(test) { Default::default() } else { Control::pilot_rules_read(&crate::pilot::rules_file()) },
            pilot_rules_file: if cfg!(test) { PathBuf::new() } else { crate::pilot::rules_file() },
            planned: Vec::new(),
            analysing: Arc::new(AtomicBool::new(false)),
            coach: true,
            last_rec: None,
            last_script: None,
            script_head: String::new(),
            publish_auto: true,
            coach_last: None,
            achats: Default::default(),
            stems_q: Default::default(),
            sound: Default::default(),
            mashup: None,
            after_stems: Vec::new(),
            edits_done: Default::default(),
            keys: None,
            keys_in: None,
            shared_arc: None,
            inbox: None,
            inbox_dir: None,
            imported: std::collections::VecDeque::new(),
            automix: None,
            mix_bars: 16.0,
            rec_tx: None,
            rec: None,
            script_saved: None,
            now: None,
            crowd: None,
            spotify_live: None,
            now_state: Default::default(),
            music_root: None,
            scanning: false,
            found: Vec::new(),
            ctl_maps: Vec::new(),
            map_path: None,
            // Pendant les tests, jamais le vrai dossier.
            profiles_dir: if cfg!(test) { std::env::temp_dir().join(format!("platine-test-controleurs-{}", std::process::id())) } else { crate::media::data_dir().join("controleurs") },
            profiles: Vec::new(),
            learn: None,
            me: Weak::new(),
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
            out_name: String::new(),
            out_tx: None,
            cue_mix: 0.0,
            cue_vol: 1.0,
            cue_split: false,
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
        let (deck, short) = split_deck(name);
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

    /// Toutes les pistes d'un seul deck reviennent (le bouton « tout » d'un deck).
    pub fn scene_all_deck(&mut self, deck: usize) {
        let Some(d) = self.decks[deck].as_ref() else { return };
        let names: Vec<String> = d.tracks.iter().map(|t| t.name.clone()).collect();
        for t in names {
            self.mutes.remove(&t);
            let _ = self.tx.send(Cmd::QueueMute { hash: name_hash(&t), on: false });
        }
        self.scene = None;
        say(format!("  {} : toutes les pistes à la prochaine mesure", deck_letter(deck)));
    }

    /// Vérifie un code de set sans le jouer (l'éditeur de la fenêtre) : pistes et remarques, ou l'erreur.
    pub fn check_set_src(&self, deck: usize, src: &str) -> Result<(usize, Vec<String>), lang::LangError> {
        let bank = self.decks[deck].as_ref().map(|d| d.bank.clone()).unwrap_or_default();
        lang::parse(src, bank).map(|s| (s.tracks.len(), s.warnings))
    }

    /// Le set du deck a-t-il un sample de ce nom (en minuscules) ?
    pub fn has_sample(&self, deck: usize, name: &str) -> bool {
        self.decks[deck].as_ref().is_some_and(|d| d.bank.names.contains_key(name))
    }

    /// Les pistes d'un code pas encore enregistré, avec leur ligne (0 : la première) : pour montrer
    /// dans l'éditeur ce qu'il jouera. Vide si le code ne se lit pas.
    pub fn preview_set_src(&self, deck: usize, src: &str) -> Vec<(usize, Arc<lang::Track>)> {
        let bank = self.decks[deck].as_ref().map(|d| d.bank.clone()).unwrap_or_default();
        let Ok(set) = lang::parse(src, bank) else { return Vec::new() };
        let starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
        crate::steps::rows(src)
            .into_iter()
            .filter_map(|row| {
                let line = starts.partition_point(|s| *s <= row.at.start).saturating_sub(1);
                set.tracks.iter().find(|t| t.name == row.name).map(|t| (line, Arc::new(t.clone())))
            })
            .collect()
    }

    /// Nomme le code de passage qui joue sur le deck (« variation 3 »).
    pub(crate) fn passing_label(&mut self, deck: usize, label: String) {
        if let Some(p) = self.decks[deck].as_mut().and_then(|d| d.passing.as_mut()) {
            p.label = label;
        }
    }

    /// Enregistre le code d'un set depuis l'éditeur de la fenêtre ; il entre à la prochaine mesure.
    pub fn save_set_src(&mut self, deck: usize, src: &str) -> Result<(), String> {
        let path = self.decks[deck].as_ref().map(|d| d.path.clone()).ok_or("pas de set sur ce deck")?;
        std::fs::write(&path, src).map_err(|e| format!("{} : {e}", path.display()))?;
        self.reload_deck(deck, false);
        Ok(())
    }

    /// Remplace une ligne du set du deck `deck` (vue code de la fenêtre), seulement si le fichier
    /// a toujours la ligne qu'on a vue : rien n'écrase une modification faite ailleurs.
    pub fn edit_set_line(&mut self, deck: usize, line: usize, seen: &str, new: &str) -> Result<(), String> {
        let path = self.decks[deck].as_ref().map(|d| d.path.clone()).ok_or("pas de set sur ce deck")?;
        let src = std::fs::read_to_string(&path).map_err(|e| format!("{} : {e}", path.display()))?;
        let out = replace_line(&src, line, seen, new).ok_or("le fichier a changé entre-temps : la vue se met à jour, recommence")?;
        if out == src {
            return Ok(());
        }
        self.save_set_src(deck, &out)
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

    /// `sortie` / `casque` sans argument : les sorties audio, numérotées, avec celles en service.
    pub fn list_outputs(&self) {
        let names = output_names();
        if names.is_empty() {
            say("  aucune sortie audio trouvée");
            return;
        }
        let mut out = String::from("  sorties audio :");
        for (i, (n, default)) in names.iter().enumerate() {
            let mut tags = Vec::new();
            if *n == self.out_name {
                tags.push("◀ principale");
            }
            if self.cue_name.as_ref() == Some(n) {
                tags.push("◀ casque");
            }
            if *default {
                tags.push("(par défaut)");
            }
            out.push_str(&format!("\n  {i:>3}: {n}  {}", tags.join(" ")));
        }
        out.push_str("\n  `sortie 2` change la sortie principale, `casque 3` celle du casque (`casque off`) — en direct, retenues pour la prochaine fois");
        say(out);
    }

    /// Demande au gardien des sorties de passer sur `spec` (None : sortie par défaut / plus de casque).
    pub fn switch_output(&self, cue: bool, spec: Option<String>) {
        // « casque a » : on voulait sûrement pré-écouter le deck A, pas envoyer le casque sur une sortie au hasard.
        if let Some(s) = &spec
            && s.chars().count() < 2
            && !s.chars().all(|ch| ch.is_ascii_digit())
        {
            say(format!("  « {s} » : donne le numéro ou le nom d'une sortie (`sortie` pour la liste) — pour pré-écouter un deck : `cue {s}`"));
            return;
        }
        let Some(tx) = &self.out_tx else {
            say("  sorties audio : pas disponible ici");
            return;
        };
        say(match (cue, &spec) {
            (false, Some(s)) => format!("  sortie principale → « {s} »…"),
            (false, None) => "  sortie principale → celle par défaut…".into(),
            (true, Some(s)) => format!("  casque → « {s} »…"),
            (true, None) => "  casque : arrêt…".into(),
        });
        let _ = tx.send(if cue { OutReq::Cue(spec) } else { OutReq::Main(spec) });
    }

    /// Pré-écoute au casque : `a`, `b`, une piste, ou `off`.
    pub fn cue(&mut self, what: &str) {
        if self.cue_name.is_none() {
            say("  pas de casque : `casque` liste les sorties, `casque 2` en choisit une");
            return;
        }
        let target = match what {
            "off" => CueTarget::Off,
            t if deck_of(t).is_some() => CueTarget::Deck(deck_of(t).unwrap_or(0)),
            t if self.tracks.iter().any(|x| x.name == t) => CueTarget::Track(name_hash(t)),
            t => {
                say(format!("  ? piste inconnue '{t}'{} (cue a|b|c|d | PISTE | off)", lang::did_you_mean(t, self.tracks.iter().map(|t| t.name.as_str()))));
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

    /// Le deck s'entend-il dans la salle (volume ouvert, crossfader de son côté) ?
    fn audible(&self, d: usize, shared: &Shared) -> bool {
        let s = &self.strips[d];
        let xf = shared.xf();
        s.vol > 0.05
            && match s.assign {
                SIDE_A => xf < 0.95,
                SIDE_B => xf > 0.05,
                _ => true,
            }
    }

    /// Appelé régulièrement : note dans l'historique un morceau qui a joué 30 s dans la salle.
    pub fn tick(&mut self, shared: &Shared, dt: f32) {
        self.mix_tick(shared);
        self.pilot_tick(shared, dt);
        self.automix_tick(shared);
        self.queue_tick(shared);
        self.plan_tick(shared);
        self.now_tick(shared);
        self.night_tick(shared, dt);
        self.crowd_tick(shared);
        self.after_stems_tick(shared);
        self.edits_tick(shared);
        self.keys_tick(shared);
        self.varie_tick(shared);
        self.morph_tick(shared);
        self.montee_tick(shared);
        self.snap_tick(shared);
        self.script_tick();
        const HEARD: f32 = 30.0;
        let mut logged = Vec::new();
        for d in 0..DECKS {
            let Some(m) = self.media[d].as_ref().filter(|m| !m.loading) else { continue };
            if self.logged[d] || !shared.deck(d).playing || !self.audible(d, shared) {
                continue;
            }
            self.heard[d] += dt;
            if self.heard[d] >= HEARD {
                self.logged[d] = true;
                logged.push(d);
                let p = crate::session::Played { at: crate::session::clock_now(), deck: d, path: m.path.clone(), name: m.name.clone(), bpm: m.meta.bpm, key: m.meta.key.clone() };
                if let Err(e) = self.tracklist.push(p) {
                    say(format!("  ! historique : {e}"));
                }
            }
        }
        for d in logged {
            self.rec_mark(d, self.heard[d]);
            if let (Some(l), Some(m)) = (&self.spotify_live, self.media[d].as_ref()) {
                let (name, folder) = crate::spotify::name_and_folder(&m.path, &m.name);
                l.push(name, folder);
            }
        }
    }

    /// Ce qui s'entend dans la salle, pour le bilan.
    fn night_tick(&mut self, shared: &Shared, dt: f32) {
        let xf = shared.xf();
        let side = |a: u8| match a {
            SIDE_A => (2.0 * (1.0 - xf)).min(1.0),
            SIDE_B => (2.0 * xf).min(1.0),
            _ => 1.0,
        };
        let heard: Vec<crate::bilan::Heard> = (0..DECKS)
            .filter_map(|d| {
                let m = self.media[d].as_ref().filter(|m| !m.loading)?;
                let v = shared.deck(d);
                (v.playing && self.audible(d, shared)).then(|| crate::bilan::Heard {
                    name: m.name.clone(),
                    phase: v.phase,
                    tempo: v.bpm,
                    bpm: m.meta.bpm,
                    key: self.deck_key(d),
                    bass: self.strips[d].vol * side(self.strips[d].assign) * self.strips[d].eq[0].min(1.0),
                })
            })
            .collect();
        let lim = shared.take_limiter_night_db();
        self.night.tick(&heard, lim, shared.level_db(), shared.bpm(), &crate::session::clock_now(), dt);
        for t in std::mem::take(&mut self.night.fresh) {
            if self.coach {
                say(format!("  ◆ coach — {}", t.coach_line()));
            }
            self.coach_last = Some((t.coach_line(), t.score, Instant::now()));
        }
    }

    /// `bilan` : le rapport, écrit à côté de l'historique de la soirée. Renvoie le fichier.
    pub fn save_bilan(&self) -> Option<PathBuf> {
        self.night.start.as_ref()?;
        let file = match &self.tracklist.file {
            Some(f) => f.with_file_name(format!("{} bilan.txt", f.file_stem()?.to_string_lossy())),
            None => {
                let (y, mo, d, h, mi, _) = crate::session::local_now();
                crate::session::Tracklist::dir().join(format!("{y:04}-{mo:02}-{d:02} {h:02}h{mi:02} bilan.txt"))
            }
        };
        std::fs::create_dir_all(file.parent()?).ok()?;
        std::fs::write(&file, format!("Platine — {}\n", self.night.report(self.tracklist.played.len()))).ok()?;
        Some(file)
    }

    /// `coach` : les notes de la soirée, la moyenne et ce qui revient le plus souvent.
    pub fn coach_show(&self) {
        let ts = &self.night.transitions;
        if ts.is_empty() {
            say(format!(
                "  coach {} : pas encore de transition notée (il juge chaque mélange de plus de 4 s : calage, basses, niveau, tonalités)",
                if self.coach { "actif" } else { "discret" }
            ));
            return;
        }
        let avg = ts.iter().map(|t| t.score).sum::<f32>() / ts.len() as f32;
        say(format!("  coach : {} transition(s), {avg:.1}/10 en moyenne", ts.len()));
        for t in ts.iter().rev().take(8).rev() {
            say(format!("  {}  {}", t.at, t.coach_line()));
        }
        // Le conseil qui revient le plus : ce qu'il faut travailler en premier.
        let mut count: Vec<(&str, usize)> = Vec::new();
        for tip in ts.iter().flat_map(|t| &t.tips) {
            let head = tip.split(" (").next().unwrap_or(tip).split(" :").next().unwrap_or(tip);
            match count.iter_mut().find(|(h, _)| *h == head) {
                Some((_, n)) => *n += 1,
                None => count.push((head, 1)),
            }
        }
        if let Some((head, n)) = count.iter().max_by_key(|(_, n)| *n).filter(|(_, n)| *n >= 2) {
            say(format!("  à travailler en premier : {head} ({n} fois)"));
        }
    }

    pub fn show_bilan(&self) {
        let mut out: String = self.night.report(self.tracklist.played.len()).lines().map(|l| format!("\n  {l}")).collect();
        if let Some(f) = self.save_bilan() {
            out.push_str(&format!("\n  → {}", f.display()));
        }
        say(out.trim_start_matches('\n').to_string());
    }

    pub fn show_tracklist(&self) {
        if self.tracklist.played.is_empty() {
            say("  rien encore : un morceau est noté après 30 s dans la salle (volume ouvert, crossfader de son côté)");
            return;
        }
        let mut out = format!("  ce soir ({}) :", self.tracklist.played.len());
        for (i, p) in self.tracklist.played.iter().enumerate() {
            out.push_str(&format!("\n  {:>3}. {}", i + 1, p.line()));
        }
        if let Some(f) = &self.tracklist.file {
            out.push_str(&format!("\n  → {}", f.display()));
        }
        say(out);
    }

    // ─── Session : reprise après un plantage ────────────────────────────────

    /// L'état à retrouver après un plantage (morceaux et positions, console, effets), en texte.
    pub fn session_text(&self, shared: &Shared) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let l = |d: usize| deck_letter(d).to_ascii_lowercase();
        let _ = writeln!(s, "xf {}", self.xf);
        let _ = writeln!(s, "autogain {}", u8::from(self.autogain));
        let _ = writeln!(s, "sizes {} {}", self.loop_size, self.jump_size);
        if let Some(f) = &self.tracklist.file {
            let _ = writeln!(s, "tracklist {}", f.display());
        }
        if let Some(l) = &self.spotify_live {
            let st = l.snapshot();
            if !st.id.is_empty() {
                let _ = writeln!(s, "spotify_live {} {} {}", u8::from(st.public), st.id, st.url);
            }
        }
        for d in 0..DECKS {
            let st = &self.strips[d];
            let _ = writeln!(s, "strip {} {} {} {} {} {} {}", l(d), st.vol, st.eq[0], st.eq[1], st.eq[2], st.filter, st.assign);
            let _ = writeln!(s, "deck {} {} {} {} {}", l(d), u8::from(self.keylock[d]), self.trim[d], self.echo[d], self.echo_beats[d]);
            if let Some(f) = &self.decks[d] {
                let _ = writeln!(s, "set {} {}", l(d), f.path.display());
            }
            if let Some(m) = &self.media[d] {
                let secs = if m.loading { self.pending_seek[d].unwrap_or(0.0) } else { shared.deck(d).secs };
                let _ = writeln!(s, "track {} {secs:.3} {}", l(d), m.path.display());
            }
        }
        s
    }

    /// Écrit la session si elle a changé (à côté puis renommé : jamais de fichier à moitié écrit).
    pub fn save_session(&mut self, shared: &Shared) {
        let Some(file) = self.session_file.clone() else { return };
        let text = self.session_text(shared);
        if text == self.session_saved {
            return;
        }
        let tmp = file.with_extension("tmp");
        let ok = file.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::write(&tmp, &text).is_ok() && std::fs::rename(&tmp, &file).is_ok();
        if ok {
            self.session_saved = text;
        }
    }

    /// Reprend une session : morceaux à leur place (en pause), console, effets, historique.
    pub fn restore_session(&mut self, text: &str) {
        let num = |s: &str| s.parse::<f32>().ok();
        let mut tracks = 0;
        for line in text.lines() {
            let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
            fn deck(r: &str) -> Option<(usize, &str)> {
                r.split_once(' ').and_then(|(d, r)| Some((deck_of(d)?, r)))
            }
            match cmd {
                "xf" => {
                    if let Some(x) = num(rest) {
                        self.set_xf(x, 0.0);
                    }
                }
                "autogain" => self.autogain = rest == "1",
                "sizes" => {
                    if let Some((a, b)) = rest.split_once(' ').and_then(|(a, b)| Some((num(a)?, num(b)?))) {
                        self.loop_size = a.clamp(1.0 / 32.0, 64.0);
                        self.jump_size = b.clamp(1.0 / 32.0, 64.0);
                    }
                }
                "tracklist" => {
                    if let Some(t) = crate::session::Tracklist::load(Path::new(rest)) {
                        self.tracklist = t;
                    }
                }
                "spotify_live" => {
                    let mut f = rest.splitn(3, ' ');
                    if let (Some(public), Some(id), Some(url)) = (f.next(), f.next(), f.next()) {
                        self.spotify_live = Some(crate::spotify::LiveList::start(String::new(), public == "1", Some((id.to_string(), url.to_string())), Vec::new()));
                    }
                }
                "strip" => {
                    let Some((d, r)) = deck(rest) else { continue };
                    let v: Vec<f32> = r.split(' ').filter_map(num).collect();
                    if let [vol, e0, e1, e2, filt, assign] = v[..] {
                        self.set_vol(d, vol);
                        for (b, g) in [e0, e1, e2].into_iter().enumerate() {
                            self.set_deck_eq(d, b, g);
                        }
                        self.set_deck_filter(d, filt);
                        self.set_assign(d, (assign as u8).min(THRU));
                    }
                }
                "deck" => {
                    let Some((d, r)) = deck(rest) else { continue };
                    let v: Vec<f32> = r.split(' ').filter_map(num).collect();
                    if let [kl, trim, echo, beats] = v[..] {
                        self.keylock[d] = kl > 0.5;
                        self.deck_cmd(d, DeckOp::Keylock(self.keylock[d]));
                        self.trim[d] = trim.clamp(-12.0, 12.0);
                        self.echo[d] = echo.clamp(0.0, 1.0);
                        self.echo_beats[d] = beats.clamp(0.125, 2.0);
                        self.send_echo(d);
                    }
                }
                "set" => {
                    let Some((d, p)) = deck(rest) else { continue };
                    let same = self.decks[d].as_ref().is_some_and(|f| std::fs::canonicalize(p).is_ok_and(|c| c == f.path));
                    if !same && let Err(e) = self.load(d, Path::new(p)) {
                        say(format!("  ✗ {} : {e}", deck_letter(d)));
                    }
                }
                "track" => {
                    let Some((d, r)) = deck(rest) else { continue };
                    let Some((secs, p)) = r.split_once(' ').and_then(|(s, p)| Some((s.parse::<f64>().ok()?, p))) else { continue };
                    self.pending_seek[d] = Some(secs.max(0.0));
                    match self.load(d, Path::new(p)) {
                        Ok(()) => tracks += 1,
                        Err(e) => {
                            self.pending_seek[d] = None;
                            say(format!("  ✗ {} : {e}", deck_letter(d)));
                        }
                    }
                }
                _ => {}
            }
        }
        say(format!(
            "  ⟲ session reprise : {tracks} morceau(x) à leur place, en pause · console et effets comme avant · {} morceau(x) dans l'historique",
            self.tracklist.played.len()
        ));
    }

    /// Casque : dosage pré-écoute → master (`None` : montre le réglage), mode split.
    /// `quiet` : depuis un potard (pas de message à chaque cran).
    pub fn set_cue_mix(&mut self, mix: Option<f32>, split: bool, quiet: bool) {
        if let Some(m) = mix {
            self.cue_mix = m.clamp(0.0, 1.0);
        }
        self.cue_split = split;
        let _ = self.tx.send(Cmd::CueMix { mix: self.cue_mix, vol: self.cue_vol, split });
        if quiet {
            return;
        }
        if self.cue_name.is_none() {
            say("  (pas de sortie casque : relance avec --cue <sortie>, voir `platine devices`)");
        }
        say(if split {
            "  casque en split : pré-écoute à gauche, master à droite (`cuemix 0` pour revenir)".to_string()
        } else {
            format!("  casque : {:.0}% pré-écoute / {:.0}% master (cuemix 0 … 1, ou split)", (1.0 - self.cue_mix) * 100.0, self.cue_mix * 100.0)
        });
    }

    pub fn set_cue_vol(&mut self, vol: f32, quiet: bool) {
        self.cue_vol = vol.clamp(0.0, 1.5);
        let _ = self.tx.send(Cmd::CueMix { mix: self.cue_mix, vol: self.cue_vol, split: self.cue_split });
        if !quiet {
            say(format!("  volume du casque : {:.0}%", self.cue_vol * 100.0));
        }
    }

    /// Le deck sur lequel agissent `back`, `fwd`, `history`.
    pub fn current(&self) -> Option<&DeckFile> {
        self.decks[self.last_deck].as_ref().or_else(|| self.decks.iter().flatten().next())
    }

    /// Le deck a quelque chose (set, morceau ou entrée).
    pub fn occupied(&self, d: usize) -> bool {
        self.decks[d].is_some() || self.media[d].is_some() || self.input_deck == Some(d)
    }

    /// Plusieurs decks sont occupés : on affiche les lettres de deck.
    pub fn dual(&self) -> bool {
        (0..DECKS).filter(|&d| self.occupied(d)).count() > 1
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
        for deck in 0..DECKS {
            self.reload_deck(deck, force);
        }
    }

    fn reload_deck(&mut self, deck: usize, force: bool) {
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
        let _ = self.apply_src(deck, src, false);
    }

    /// Fait jouer un code sur le deck `deck` (à la prochaine mesure). `transient` : un code de
    /// passage (variation, morphing) qui n'est ni écrit dans le fichier ni gardé dans l'historique.
    fn apply_src(&mut self, deck: usize, src: String, transient: bool) -> bool {
        let dual = self.dual();
        let Some(d) = self.decks[deck].as_mut() else { return false };
        let tag = if dual || deck > 0 { format!("[{}] ", deck_letter(deck)) } else { String::new() };
        match lang::parse(&src, d.bank.clone()) {
            Ok(mut set) => {
                d.error = None;
                d.passing = (transient && src != d.last_src).then(|| Passing { src: src.clone(), label: String::new() });
                for t in &mut set.tracks {
                    t.name = qualify(deck, &t.name);
                    t.hash = name_hash(&t.name);
                    t.muted = self.mutes.contains(&t.name);
                    t.fader = self.faders.get(&t.name).copied().unwrap_or(1.0);
                }
                d.maps = set.maps.clone();
                d.scenes = set.scenes.iter().map(|(n, ts)| (n.clone(), ts.iter().map(|t| qualify(deck, t)).collect())).collect();
                if deck > 0 {
                    use lang::MapAction as A;
                    for m in &mut d.maps {
                        if let A::Fader(t) | A::Mute(t) | A::Solo(t) = &mut m.action {
                            *t = qualify(deck, t);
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
                    _ if transient => {}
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
                let code = format!("code {} \"{}\"\n{}", deck_letter(deck).to_ascii_lowercase(), d.path.display(), src.trim_end());
                for w in &set.warnings {
                    say(format!("  {tag}⚠ {w}"));
                }
                self.last_deck = deck;
                self.tx.note(code);
                let _ = self.tx.send(Cmd::Load { deck, set: Box::new(set) });
                self.rebuild();
                true
            }
            Err(e) => {
                if !transient {
                    d.error = Some(e.to_string());
                }
                say(format!("  {tag}✗ {e}   (l'ancien code continue de jouer)"));
                false
            }
        }
    }

    /// Recompose la liste des pistes et des affectations à partir des decks et du fichier de contrôleur.
    fn rebuild(&mut self) {
        self.tracks.clear();
        self.maps.clear();
        for d in self.decks.iter().flatten() {
            self.tracks.extend(d.tracks.iter().map(|t| TrackInfo { name: t.name.clone(), kind: t.kind.clone(), slot: t.slot, track: t.track.clone() }));
            self.maps.extend(d.maps.iter().cloned());
        }
        // Une affectation écrite à la fois dans un set et dans le fichier de contrôleur ne compte qu'une
        // fois : sinon le bouton ferait deux fois son geste (lecture, puis pause).
        for m in &self.ctl_maps {
            if !self.maps.contains(m) {
                self.maps.push(m.clone());
            }
        }
    }

    /// Oublie mutes et faders des pistes d'un deck (il change de contenu).
    fn forget_deck(&mut self, deck: usize) {
        if deck > 0 {
            let p = format!("{}.", deck_letter(deck).to_ascii_lowercase());
            self.mutes.retain(|n| !n.starts_with(&p));
            self.faders.retain(|n, _| !n.starts_with(&p));
        }
    }

    /// Charge un fichier sur un deck : un set .dj (il entre sur la prochaine mesure)
    /// ou un morceau (décodé et analysé en arrière-plan).
    pub fn load(&mut self, deck: usize, path: &Path) -> Result<(), String> {
        let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {}", path.display()))?;
        if media::is_media(&path) {
            return self.load_track(deck, path);
        }
        if (0..DECKS).any(|k| k != deck && self.decks[k].as_ref().is_some_and(|d| d.path == path)) {
            return Err("ce fichier est déjà sur un autre deck".into());
        }
        if self.media[deck].take().is_some() || self.input_deck == Some(deck) {
            self.input_deck = self.input_deck.filter(|d| *d != deck);
        }
        self.forget_deck(deck);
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

    /// Morceau sur un deck : décodage + analyse du tempo dans un thread, puis envoi au moteur.
    fn load_track(&mut self, deck: usize, path: PathBuf) -> Result<(), String> {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if self.decks[deck].take().is_some() {
            self.rebuild();
        }
        self.forget_deck(deck);
        self.input_deck = self.input_deck.filter(|d| *d != deck);
        self.heard[deck] = 0.0;
        self.sound[deck] = None;
        if self.mashup.is_some_and(|(v, i)| v == deck || i == deck) {
            self.mashup = None;
        }
        self.semis[deck] = 0;
        self.auto_cues[deck] = [None; 8];
        self.logged[deck] = false;
        let placeholder = media::Meta { bpm: 120.0, ..Default::default() };
        self.media[deck] = Some(TrackDeck { path: path.clone(), name: name.clone(), meta: placeholder, secs: 0.0, loading: true, wave: None, parts: None });
        // Chargé (d'où qu'il vienne) : il sort de la file d'attente.
        if self.queue.contains(&path) {
            self.queue.retain(|q| *q != path);
            self.queue_save();
        }
        let dl = deck_letter(deck);
        say(format!("  ⏳ {dl} : chargement de « {name} » (décodage et analyse du tempo)…"));
        let me = self.me.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let t0 = Instant::now();
            let res = media::open(&path).map(|(audio, meta, fresh)| {
                let wave = media::wave(&audio);
                let parts = crate::structure::analyse(&wave, &meta, audio.secs());
                (audio, meta, fresh, wave, parts)
            });
            let Some(ctl) = me.upgrade() else { return };
            let mut c = ctl.lock().unwrap();
            // Entre-temps, autre chose a pu être chargé sur ce deck.
            if !c.media[deck].as_ref().is_some_and(|m| m.loading && m.path == path) {
                return;
            }
            match res {
                Ok((audio, meta, fresh, wave, parts)) => {
                    let secs = audio.secs();
                    let frames = audio.frames();
                    let audio = Arc::new(audio);
                    c.sound[deck] = Some(Sound { path: path.clone(), audio: audio.clone(), stems: None });
                    let mut p = Player::new(audio, meta.bpm, meta.first_beat, meta.cue);
                    p.keylock = c.keylock[deck];
                    let g = c.gain_for(&meta, deck);
                    tx.note(format!("charge {} \"{}\"  gain {g} keylock {}", dl.to_ascii_lowercase(), path.display(), if p.keylock { "on" } else { "off" }));
                    let p = p.with_gain(g);
                    let _ = tx.send(Cmd::LoadPlayer { deck, player: Box::new(p) });
                    // Stems déjà calculés : chargés à côté, puis rattachés (le moteur vérifie qu'ils vont avec).
                    if crate::stems::cached(&path) {
                        let (tx, path, me) = (tx.clone(), path.clone(), me.clone());
                        thread::spawn(move || {
                            if let Some(s) = crate::stems::load(&path, frames) {
                                let s = Arc::new(s);
                                if let Some(ctl) = me.upgrade()
                                    && let Some(snd) = ctl.lock().unwrap().sound[deck].as_mut().filter(|x| x.path == path)
                                {
                                    snd.stems = Some(s.clone());
                                }
                                let _ = tx.send(Cmd::Stems { deck, stems: Some(s) });
                            }
                        });
                    }
                    // Reprise de session : le morceau revient là où il en était (en pause).
                    if let Some(secs) = c.pending_seek[deck].take() {
                        let _ = tx.send(Cmd::Deck { deck, op: DeckOp::Cue { secs, play: false } });
                    }
                    let how = if fresh { format!("analysé en {:.1} s", t0.elapsed().as_secs_f32()) } else { "grille mémorisée".into() };
                    let hot = meta.hot.iter().filter(|h| h.is_some()).count();
                    say(format!(
                        "  ✓ {dl} : « {name} » · {} · {:.2} bpm ({how}){} — `play {}` (synchronisé), `sync {} off` pour jouer au pitch",
                        clock(secs),
                        meta.bpm,
                        if hot > 0 { format!(" · {hot} hot cue(s)") } else { String::new() },
                        dl.to_ascii_lowercase(),
                        dl.to_ascii_lowercase()
                    ));
                    c.library_update(&path, &meta);
                    if let Some(m) = c.media[deck].as_mut() {
                        m.meta = meta;
                        m.secs = secs;
                        m.loading = false;
                        m.wave = Some(Arc::new(wave));
                        m.parts = Some(Arc::new(parts));
                    }
                    if c.autocue {
                        let n = c.place_auto_cues(deck);
                        if n > 0 {
                            say(format!("  {dl} : {n} cue(s) automatique(s) sur la structure — {}", c.cues_line(deck)));
                        }
                    }
                    c.last_deck = deck;
                }
                Err(e) => {
                    c.media[deck] = None;
                    c.pending_seek[deck] = None;
                    say(format!("  ✗ {dl} : {e}"));
                }
            }
        });
        Ok(())
    }

    /// Charge un fichier, sauf sur un deck dont le morceau joue (`force` pour passer outre) :
    /// en soirée, une fausse manip ne coupe pas la musique.
    pub fn load_checked(&mut self, deck: usize, path: &Path, shared: &Shared, force: bool) -> Result<(), String> {
        self.loadable(deck, shared, force)?;
        self.load(deck, path)
    }

    /// Refuse de remplacer un morceau qui joue (sauf `load!`).
    fn loadable(&self, deck: usize, shared: &Shared, force: bool) -> Result<(), String> {
        let v = shared.deck(deck);
        if !force && v.player && (v.playing || v.waiting) {
            let dl = deck_letter(deck).to_ascii_lowercase();
            return Err(format!("{} joue : `pause {dl}` d'abord (ou `load! {dl} …` pour forcer)", deck_letter(deck)));
        }
        Ok(())
    }

    /// `load b jungle` : un set tout fait posé sur un deck. Son fichier est écrit dans le dossier
    /// des sets, avec les samples de démo, ou repris tel quel s'il y est déjà (rien n'est écrasé) ;
    /// si ce fichier joue sur un autre deck, une copie neuve (`jungle 2.dj`) est faite à côté.
    pub fn load_style(&mut self, deck: usize, name: &str, shared: &Shared, force: bool) -> Result<PathBuf, String> {
        let style = crate::catalogue::find(name)
            .ok_or_else(|| format!("set tout fait inconnu « {name} »{} — `sets` les liste", crate::lang::did_you_mean(name, crate::catalogue::names().into_iter())))?;
        self.loadable(deck, shared, force)?;
        let dir = self.sets_dir();
        let held: Vec<PathBuf> = (0..DECKS).filter(|k| *k != deck).filter_map(|k| self.decks[k].as_ref().map(|f| f.path.clone())).collect();
        let (file, created) = crate::catalogue::install(&dir, style, |p| std::fs::canonicalize(p).is_ok_and(|c| held.contains(&c)))?;
        self.load(deck, &file)?;
        let short = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if created {
            say(format!("  ＋ {} : {short} créé dans {} — {}", deck_letter(deck), crate::catalogue::shown(&dir), style.blurb()));
        } else {
            say(format!("  ✓ {} : {short} était déjà dans {} : repris tel quel (tes retouches sont gardées)", deck_letter(deck), crate::catalogue::shown(&dir)));
        }
        Ok(file)
    }

    /// Deck où charger le prochain morceau : A ou B vide, sinon A ou B arrêté, sinon C ou D.
    pub fn free_deck(&self, shared: &Shared) -> Option<usize> {
        let idle = |d: usize| {
            let v = shared.deck(d);
            self.decks[d].is_none() && self.input_deck != Some(d) && !v.playing && !v.waiting
        };
        (0..2).find(|&d| !self.occupied(d)).or_else(|| (0..DECKS).find(|&d| idle(d)))
    }

    /// Choisit le dossier de musique et le parcourt en arrière-plan.
    pub fn set_music(&mut self, root: &Path, remember: bool) {
        let root = match std::fs::canonicalize(root) {
            Ok(r) if r.is_dir() => r,
            _ => {
                say(format!("  ✗ dossier introuvable : {}", root.display()));
                return;
            }
        };
        if remember {
            let _ = std::fs::create_dir_all(media::data_dir());
            let _ = std::fs::write(media::data_dir().join("musique.txt"), root.to_string_lossy().as_bytes());
        }
        self.music_root = Some(root.clone());
        self.scanning = true;
        let me = self.me.clone();
        thread::spawn(move || {
            let lib = crate::library::scan(&root);
            let Some(ctl) = me.upgrade() else { return };
            let mut c = ctl.lock().unwrap();
            if c.music_root.as_ref() == Some(&root) {
                let known = lib.iter().filter(|e| e.meta.is_some()).count();
                say(format!(
                    "  bibliothèque : {} morceau(x) dans {} ({known} déjà analysé(s)) — Tab pour parcourir, `find texte` en console",
                    lib.len(),
                    root.display().to_string().trim_start_matches(r"\\?\")
                ));
                c.library = lib;
                c.apply_notes();
                c.read_file_tags();
                c.reload_crates();
                c.scanning = false;
                c.achats_refresh();
                c.analyse_library(false);
            }
        });
    }

    /// Dossier de musique au démarrage : celui donné, sinon le dernier choisi, sinon « Musique ».
    pub fn default_music(&mut self, given: Option<&Path>) {
        if let Some(p) = given {
            self.set_music(p, true);
            return;
        }
        if let Some(p) = crate::library::default_root() {
            self.set_music(&p, false);
        }
    }

    /// `find texte` : liste les morceaux trouvés, numérotés pour `load b 3`.
    pub fn find(&mut self, query: &str, shared: &Shared) {
        self.list_hits(query, crate::library::Sort::Name, shared, "");
    }

    /// `suggest` : ce qui se mixe le mieux après le morceau qui joue.
    pub fn suggest(&mut self, shared: &Shared) {
        match self.mix_target(shared) {
            Some((d, t)) => {
                let key = t.key.map(|k| format!(", {}", k.camelot())).unwrap_or_default();
                let head = format!("  après {} ({:.1} bpm{key}) :", deck_letter(d), t.bpm);
                self.list_hits("", crate::library::Sort::Suggest, shared, &head);
            }
            None => say("  rien ne joue : lance un morceau, les suggestions se calent sur lui"),
        }
    }

    /// Affiche les 20 premiers résultats, numérotés pour `load b 3`.
    fn list_hits(&mut self, query: &str, sort: crate::library::Sort, shared: &Shared, head: &str) {
        if self.library.is_empty() {
            say(if self.scanning { "  bibliothèque en cours de lecture…" } else { "  bibliothèque vide : `music <dossier>` (ou --music)" });
            return;
        }
        let hits = self.browse(query, sort, shared);
        self.found = hits.iter().take(20).map(|&i| self.library[i].path.clone()).collect();
        if hits.is_empty() {
            say(format!("  rien ne correspond à « {query} »"));
            return;
        }
        if !head.is_empty() {
            say(head);
        }
        for (n, &i) in hits.iter().take(20).enumerate() {
            let e = &self.library[i];
            let bpm = e.bpm().map(|b| format!("{b:6.2} bpm")).unwrap_or_else(|| "   ? bpm".into());
            let key = e.key().map(|k| format!(" {k:>3}")).unwrap_or_default();
            let done = if self.tracklist.contains(&e.path) { "  ✓ joué" } else { "" };
            say(format!("  {:>2}. {bpm}{key}  {}  ({}){done}", n + 1, e.label(), e.folder));
        }
        if hits.len() > 20 {
            say(format!("  … et {} autre(s) : précise la recherche", hits.len() - 20));
        }
        say("  `load b 3` charge le 3e");
    }

    /// Le morceau auquel comparer les suggestions : celui qui mène le tempo s'il joue,
    /// sinon le premier qu'on entend dans la salle, sinon le premier qui joue.
    pub fn mix_target(&self, shared: &Shared) -> Option<(usize, crate::library::Target)> {
        // Sans `track()` : appelé à chaque tick, il ne doit rien dire des decks vides.
        let ready = |d: usize| self.media[d].as_ref().is_some_and(|m| !m.loading);
        let playing: Vec<usize> = (0..DECKS).filter(|&d| ready(d) && shared.deck(d).playing).collect();
        let d = playing
            .iter()
            .copied()
            .find(|&d| shared.deck(d).leader)
            .or_else(|| playing.iter().copied().find(|&d| self.audible(d, shared)))
            .or_else(|| playing.first().copied())?;
        let bpm = match shared.deck(d).bpm as f64 {
            b if b > 0.0 => b,
            _ => self.media[d].as_ref().map_or(0.0, |m| m.meta.bpm),
        };
        Some((d, crate::library::Target { bpm, key: self.deck_key(d) }))
    }

    /// Recherche dans la bibliothèque. `@liste mots` : dans une liste seulement.
    pub fn browse(&self, query: &str, sort: crate::library::Sort, shared: &Shared) -> Vec<usize> {
        let (list, words) = match query.strip_prefix('@') {
            Some(q) => {
                let (name, rest) = q.split_once(' ').unwrap_or((q, ""));
                (self.find_crate(name), rest)
            }
            None => (None, query),
        };
        // `@nom` peut aussi être une liste intelligente : sa recherche, plus les mots ajoutés.
        let smart: String;
        let words = match (query.strip_prefix('@'), list) {
            (Some(q), None) => {
                let (name, rest) = q.split_once(' ').unwrap_or((q, ""));
                let Some(s) = self.find_smart(name) else { return Vec::new() };
                smart = format!("{} {rest}", s.query);
                smart.as_str()
            }
            _ => words,
        };
        let skip = |p: &Path| self.tracklist.contains(p) || self.media.iter().flatten().any(|m| m.path == p);
        let f = crate::library::Filter {
            target: self.mix_target(shared).map(|(_, t)| t),
            only: list.map(|c| c.paths.as_slice()),
            skip: &skip,
            ..crate::library::Filter::new(words, sort)
        };
        let hits = crate::library::search(&self.library, &f);
        // Une liste garde son ordre (celui où on l'a remplie).
        match (list, sort) {
            (Some(c), crate::library::Sort::Name) => {
                let mut v = hits;
                v.sort_by_key(|&i| c.paths.iter().position(|p| *p == self.library[i].path));
                v
            }
            _ => hits,
        }
    }

    /// Une liste par son nom (sans accents ni majuscules ; le début suffit s'il n'y a pas d'ambiguïté).
    pub fn find_crate(&self, name: &str) -> Option<&crate::library::Crate> {
        let n = crate::library::fold(name);
        self.crates.iter().find(|c| crate::library::fold(&c.name) == n).or_else(|| {
            let v: Vec<&crate::library::Crate> = self.crates.iter().filter(|c| crate::library::fold(&c.name).starts_with(&n)).collect();
            (v.len() == 1).then(|| v[0])
        })
    }

    /// Relit les listes (celles de Platine et celles du dossier de musique).
    pub fn reload_crates(&mut self) {
        self.crates = crate::library::load_crates(&crate::library::Crate::dir(), self.music_root.as_deref());
    }

    /// Notes gardées (lues dans `notes.txt` au premier besoin).
    fn notes_mut(&mut self) -> &mut HashMap<PathBuf, crate::library::Note> {
        let file = self.notes_file.clone();
        self.notes.get_or_insert_with(|| crate::library::load_notes(&file))
    }

    /// Recopie les notes dans la bibliothèque (après l'avoir parcourue).
    pub fn apply_notes(&mut self) {
        let notes = self.notes_mut().clone();
        for e in &mut self.library {
            e.note = notes.get(&e.path).copied().unwrap_or_default();
        }
        self.apply_tags();
    }

    /// Note un morceau : étoiles et/ou énergie (0 à 5 ; 0 efface).
    pub fn set_note(&mut self, path: &Path, stars: Option<u8>, energy: Option<u8>) {
        let notes = self.notes_mut();
        let n = notes.entry(path.to_path_buf()).or_default();
        if let Some(s) = stars {
            n.stars = s.min(5);
        }
        if let Some(e) = energy {
            n.energy = e.min(5);
        }
        let n = *n;
        if n.is_empty() {
            notes.remove(path);
        }
        if let Err(e) = crate::library::save_notes(&self.notes_file, self.notes.as_ref().unwrap()) {
            say(format!("  ✗ {e}"));
        }
        for e in self.library.iter_mut().filter(|e| e.path == path) {
            e.note = n;
        }
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        say(format!("  « {title} » : {} · énergie {}", stars_text(n.stars), if n.energy == 0 { "—".to_string() } else { format!("{}/5", n.energy) }));
    }

    /// Crée une liste vide (on la remplit ensuite en y glissant des morceaux, ou avec `list add`).
    pub fn crate_new(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
            say("  nom de liste invalide (pas de / \\ : * ? \" < > |)");
            return;
        }
        if self.crates.iter().any(|c| crate::library::fold(&c.name) == crate::library::fold(name)) {
            say(format!("  la liste « {name} » existe déjà"));
            return;
        }
        let c = crate::library::Crate::new(name);
        match c.save() {
            Ok(()) => {
                say(format!("  liste « {name} » créée : glisse-y des morceaux (ou `list add {name} b`)"));
                self.crates.insert(0, c);
                self.crate_cur = name.to_string();
            }
            Err(e) => say(format!("  ✗ {e}")),
        }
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
