//! Mode live : sortie audio, rechargement à chaud du fichier, commandes,
//! synchro MIDI, enregistrement du set en WAV.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
#[derive(Clone, Copy, Debug)]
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
        A::Mute(_) | A::Solo(_) | A::Kill(_) | A::Tap | A::Back | A::Play | A::Nudge(_) | A::Scene(_) | A::Cue(_) | A::DeckPlay(_) | A::CuePoint(_) | A::Sync(_) | A::Keylock(_) | A::Hot(..) | A::Loop(..) | A::LoopScale(..) | A::Jump(..) | A::Echo(_) | A::EchoOut(_) | A::Brake(_) | A::Roll(..) | A::Slip(_) | A::Pad(_) | A::Sample(..) | A::KeySync(_) | A::Spinback(_) | A::Fx(..)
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
    fn new(style: crate::pilot::Style) -> Pilot {
        Pilot { style, fx: 1, next: None, log: Default::default(), skip: Vec::new(), quiet: 0.0, glide: None, holding: false, played: Vec::new(), starved: false, mixes: 0 }
    }

    fn note(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        say(format!("  pilote : {msg}"));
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
    /// Transition en cours (de, vers, premier et dernier temps du maître).
    pub mixing: Option<(usize, usize, f64, f64)>,
    /// Pont codé en cours (avec `mixing`).
    pub bridge: Option<BridgeRun>,
    /// Séquenceur en « nouveau set » : pour chaque deck, le deck de sa copie de travail et son fichier.
    pub forks: [Option<(usize, PathBuf)>; DECKS],
    /// Variations génératives par deck, morphing et montée en cours.
    pub varies: [Option<Varie>; DECKS],
    pub morph: Option<Morph>,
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
        Control {
            tx,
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
            montee: None,
            style: style_at_start(),
            style_n: Default::default(),
            rehearse_busy: Arc::new(AtomicBool::new(false)),
            mix_fx: None,
            jump_tempo: None,
            pilot: None,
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
        self.maps.extend(self.ctl_maps.iter().cloned());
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
        let v = shared.deck(deck);
        if !force && v.player && (v.playing || v.waiting) {
            let dl = deck_letter(deck).to_ascii_lowercase();
            return Err(format!("{} joue : `pause {dl}` d'abord (ou `load! {dl} …` pour forcer)", deck_letter(deck)));
        }
        self.load(deck, path)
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
            say(format!("  {:>2}. {bpm}{key}  {}  ({}){done}", n + 1, e.name, e.folder));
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
        if query.starts_with('@') && list.is_none() {
            return Vec::new();
        }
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

    // ─── File d'attente de la soirée ────────────────────────────────────────

    /// Relit la file gardée (un .m3u8, lisible par les autres logiciels).
    pub fn queue_load(&mut self) {
        if let Some(c) = crate::library::Crate::read(&self.queue_file, false) {
            self.queue = c.paths;
        }
    }

    fn queue_save(&self) {
        let mut s = String::from("#EXTM3U\n");
        for p in &self.queue {
            s.push_str(&p.to_string_lossy());
            s.push('\n');
        }
        if let Some(dir) = self.queue_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&self.queue_file, s) {
            say(format!("  ✗ file d'attente non enregistrée : {e}"));
        }
    }

    pub fn queue_add(&mut self, path: &Path) {
        if let Some(i) = self.queue.iter().position(|p| p == path) {
            say(format!("  « {} » est déjà dans la file (n° {})", title_of(path), i + 1));
            return;
        }
        self.queue.push(path.to_path_buf());
        self.queue_save();
        say(format!("  + « {} » → file d'attente (n° {})", title_of(path), self.queue.len()));
    }

    pub fn queue_remove(&mut self, i: usize) {
        if i < self.queue.len() {
            let p = self.queue.remove(i);
            self.queue_save();
            say(format!("  − « {} » retiré de la file", title_of(&p)));
        }
    }

    /// Place un morceau à la position `at` de la file (glissé depuis la bibliothèque ou dans la file).
    pub fn queue_insert(&mut self, path: &Path, at: usize) {
        self.queue.retain(|q| q != path);
        let at = at.min(self.queue.len());
        self.queue.insert(at, path.to_path_buf());
        self.queue_save();
    }

    /// Déplace le morceau `from` à la place `to` (glisser dans la liste).
    pub fn queue_move(&mut self, from: usize, to: usize) {
        if from < self.queue.len() && to < self.queue.len() && from != to {
            let p = self.queue.remove(from);
            self.queue.insert(to, p);
            self.queue_save();
        }
    }

    pub fn queue_clear(&mut self) {
        self.queue.clear();
        self.queue_save();
        say("  file d'attente vidée");
    }

    pub fn show_queue(&self) {
        if self.queue.is_empty() {
            say("  file d'attente vide : `file add b` (le morceau du deck B), `file add 3` (n° de find / suggest)");
            return;
        }
        let mut s = format!("  file d'attente ({}){} :", self.queue.len(), if self.queue_auto { ", chargement auto" } else { "" });
        for (i, p) in self.queue.iter().enumerate() {
            s.push_str(&format!("\n   {:>2}. {}", i + 1, title_of(p)));
        }
        say(s);
    }

    /// Charge le premier morceau de la file sur `deck` (sinon un deck libre) et le retire de la file.
    pub fn queue_next(&mut self, deck: Option<usize>, shared: &Shared) -> bool {
        while let Some(p) = self.queue.first().cloned() {
            if !p.is_file() {
                self.queue.remove(0);
                self.queue_save();
                say(format!("  ✗ « {} » introuvable : retiré de la file", title_of(&p)));
                continue;
            }
            let Some(d) = deck.or_else(|| self.free_deck(shared)) else {
                say("  file : aucun deck libre (arrête ou éjecte un deck)");
                return false;
            };
            return match self.load_checked(d, &p, shared, false) {
                Ok(()) => {
                    if self.queue.contains(&p) {
                        self.queue.retain(|q| *q != p);
                        self.queue_save();
                    }
                    say(format!("  file → {} : « {} »{}", deck_letter(d), title_of(&p), if self.queue.is_empty() { " (c'était le dernier)".to_string() } else { format!(" ({} encore)", self.queue.len()) }));
                    true
                }
                Err(e) => {
                    say(format!("  ✗ {e}"));
                    false
                }
            };
        }
        say("  file d'attente vide");
        false
    }

    /// Réordonne la file : chaque morceau après celui qui se mixe le mieux avec le précédent
    /// (tempo, tonalité), en préférant une énergie qui monte doucement. Part du morceau qui joue.
    pub fn queue_order(&mut self, shared: &Shared) {
        if self.queue.len() < 2 {
            say("  file : rien à ordonner");
            return;
        }
        let notes = self.notes_mut().clone();
        let entry = |p: &PathBuf| self.library.iter().find(|e| e.path == *p).cloned().unwrap_or_else(|| crate::library::Entry::new(p.parent().unwrap_or(Path::new("")), p.clone()));
        let lib = &self.library;
        let energy = |p: &Path| match notes.get(p).map_or(0, |n| n.energy) {
            0 => lib.iter().find(|e| e.path == p).map_or(0, |e| e.energy_level()),
            n => n,
        };
        let mut rest: Vec<(PathBuf, crate::library::Entry)> = self.queue.iter().map(|p| (p.clone(), entry(p))).collect();
        let mut cur = self.mix_target(shared).map(|(d, t)| (t, self.media[d].as_ref().map_or(0, |m| energy(&m.path))));
        let mut out = Vec::new();
        while !rest.is_empty() {
            let rank = |(p, e): &(PathBuf, crate::library::Entry)| -> f32 {
                let en = energy(p);
                match &cur {
                    // Pas de point de départ : on commence calme.
                    None => -(en as f32) * 0.1 + e.meta.as_ref().map_or(-1.0, |_| 0.0),
                    Some((t, e0)) => {
                        let mix = crate::library::score(e, t).unwrap_or(-0.5);
                        let step = if en == 0 || *e0 == 0 {
                            0.0
                        } else {
                            match en as i32 - *e0 as i32 {
                                0 | 1 => 0.15,
                                d if d < 0 => -0.1 * (-d) as f32,
                                d => -0.05 * (d - 1) as f32,
                            }
                        };
                        mix + step
                    }
                }
            };
            let best = (0..rest.len()).max_by(|&a, &b| rank(&rest[a]).total_cmp(&rank(&rest[b])).then(b.cmp(&a))).unwrap_or(0);
            let (p, e) = rest.remove(best);
            if let Some(m) = &e.meta {
                cur = Some((crate::library::Target { bpm: m.bpm, key: m.tonality() }, energy(&p)));
            }
            out.push(p);
        }
        self.queue = out;
        self.queue_save();
        let names: Vec<String> = self.queue.iter().take(6).map(|p| title_of(p)).collect();
        say(format!("  file ordonnée (tempo, tonalité, énergie qui monte) : {}{}", names.join(" → "), if self.queue.len() > 6 { " → …" } else { "" }));
    }

    /// Chargement automatique : le deck d'en face reçoit le suivant de la file dès qu'il est libre.
    fn queue_tick(&mut self, shared: &Shared) {
        if self.pilot.is_some() {
            return;
        }
        if !self.queue_auto || self.queue.is_empty() || self.mixing.is_some() || self.automix.is_some() {
            return;
        }
        let Some((cur, _)) = self.mix_target(shared) else { return };
        let next = if cur == 0 { 1 } else { 0 };
        if self.decks[next].is_some() || self.input_deck == Some(next) || shared.deck(next).playing || shared.deck(next).waiting {
            return;
        }
        let free = match &self.media[next] {
            None => true,
            Some(m) if m.loading => false,
            // Un morceau déjà passé ce soir : on le remplace.
            Some(m) => self.tracklist.contains(&m.path),
        };
        if free {
            self.queue_next(Some(next), shared);
        }
    }

    // ─── Pilote automatique ─────────────────────────────────────────────────

    pub fn pilot_set(&mut self, on: bool, shared: &Shared) {
        match (on, self.pilot.is_some()) {
            (true, false) => {
                let style = crate::pilot::Style::Equilibre;
                self.automix = None;
                self.autogain = true;
                let mut p = Pilot::new(style);
                p.note(format!(
                    "aux commandes ({}) : je choisis, charge et enchaîne les morceaux{} — `pilote off` pour reprendre la main",
                    style.label(),
                    if self.plan.is_some() { ", en suivant le plan de soirée" } else if !self.queue.is_empty() { ", en commençant par la file" } else { "" }
                ));
                self.pilot = Some(p);
                self.pilot_tick(shared, 0.0);
            }
            (false, true) => {
                self.pilot = None;
                say("  pilote coupé : tu as la main (la transition en cours continue)");
            }
            _ => {}
        }
    }

    /// Le morceau à passer ensuite : la file d'abord, sinon le meilleur de la bibliothèque
    /// (tempo, tonalité, énergie voulue, variété, étoiles, demandes du public).
    fn pilot_choose(&self, p: &Pilot, shared: &Shared) -> Option<(PathBuf, String, Option<u32>)> {
        let loaded = |path: &Path| self.media.iter().flatten().any(|m| m.path == path);
        let skip = |path: &Path| self.tracklist.contains(path) || loaded(path) || p.skip.iter().any(|s| s == path) || p.played.iter().any(|s| s == path);
        if let Some(q) = self.queue.iter().find(|q| q.is_file() && !skip(q)) {
            let why = if self.plan.is_some() { "suivant du plan de soirée" } else { "suivant de ta file d'attente" };
            return Some((q.clone(), why.into(), None));
        }
        let votes: HashMap<PathBuf, (u32, u32)> = self
            .crowd
            .as_ref()
            .and_then(|srv| srv.board.lock().ok().map(|b| b.reqs.iter().filter(|r| !r.played).filter_map(|r| Some((r.found.clone()?, (r.id, r.votes)))).collect()))
            .unwrap_or_default();
        // Les morceaux pas encore analysés restent possibles (moins bien notés) : ils le sont au chargement.
        let pool: Vec<&crate::library::Entry> = self.library.iter().filter(|e| !skip(&e.path)).collect();
        if pool.is_empty() {
            return None;
        }
        let bpms: Vec<f64> = pool.iter().filter_map(|e| e.bpm()).collect();
        let range = if bpms.is_empty() { (120.0, 130.0) } else { (bpms.iter().copied().fold(f64::MAX, f64::min), bpms.iter().copied().fold(0.0, f64::max)) };
        let cur = self.mix_target(shared);
        let cur_energy = cur
            .and_then(|(d, _)| {
                let path = &self.media[d].as_ref()?.path;
                self.library.iter().find(|e| e.path == *path).map(|e| crate::plan::energy_of(e, range))
            })
            .unwrap_or(2.5);
        let want = match self.plan_status(shared) {
            Some(st) if self.plan.as_ref().is_some_and(|pl| pl.started.is_some()) => st.want,
            _ if cur.is_none() => 2.0,
            _ => p.style.next_energy(cur_energy),
        };
        let mut recent = crate::pilot::Recent::default();
        for pl in self.tracklist.played.iter().rev().take(6).rev() {
            recent.artists.extend(crate::pilot::artist_of(&pl.name));
            if let Some(e) = self.library.iter().find(|e| e.path == pl.path) {
                recent.folders.push(e.folder.clone());
            }
        }
        let cands: Vec<crate::pilot::Cand> = pool
            .iter()
            .map(|e| crate::pilot::Cand { entry: e, energy: crate::plan::energy_of(e, range), votes: votes.get(&e.path).map(|v| v.1) })
            .collect();
        let (i, why) = crate::pilot::pick(&cands, cur.as_ref().map(|c| &c.1), want, &recent)?;
        let e = cands[i].entry;
        let detail = match e.bpm() {
            Some(b) => format!("{why} · {b:.1} bpm{}", e.key().map(|k| format!(" · {k}")).unwrap_or_default()),
            None => "pas encore analysé : je le découvre au chargement".into(),
        };
        Some((e.path.clone(), detail, votes.get(&e.path).map(|v| v.0)))
    }

    fn pilot_tick(&mut self, shared: &Shared, dt: f32) {
        let Some(mut p) = self.pilot.take() else { return };
        self.pilot_step(&mut p, shared, dt);
        self.pilot = Some(p);
    }

    fn pilot_step(&mut self, p: &mut Pilot, shared: &Shared, dt: f32) {
        // Transition finie : le tempo rejoint en douceur celui du morceau qui joue (0,3 % par mesure).
        if self.mixing.is_none()
            && let Some(b) = p.glide.take()
        {
            let cur = shared.bpm() as f64;
            let gap = crate::pilot::tempo_gap(cur, b);
            if gap > 0.002 {
                let bars = (gap / 0.003).ceil().clamp(4.0, 64.0) as f32;
                let _ = self.tx.send(Cmd::Bpm { bpm: b as f32, bars });
                p.note(format!("le tempo glisse de {cur:.1} à {b:.1} bpm sur {bars} mesures"));
            }
        }
        if self.mixing.is_some() {
            p.quiet = 0.0;
            return;
        }
        let Some((cd, _)) = self.mix_target(shared) else {
            self.pilot_restart(p, shared);
            return;
        };
        let v = shared.deck(cd);
        if shared.level_db() < -55.0 && v.playing {
            p.quiet += dt;
        } else {
            p.quiet = 0.0;
        }
        // Le deck du suivant : de l'autre côté (B ou D en face de A ou C), sans set .dj ni entrée audio.
        let free = |d: usize| d != cd && self.decks[d].is_none() && self.input_deck != Some(d);
        let others = if cd % 2 == 0 { [1, 3, 2, 0] } else { [0, 2, 3, 1] };
        let Some(nd) = p.next.as_ref().map(|n| n.deck).filter(|d| free(*d)).or_else(|| others.into_iter().find(|&d| free(d))) else { return };
        let master = shared.pos_now() * 4.0;
        // Le morceau qui sort va finir avant que le suivant soit prêt : ses 4 dernières mesures bouclent.
        if let Some(outm) = self.media[cd].as_ref() {
            let beat = outm.meta.beat_at(v.secs);
            let left = outm.meta.beat_at(outm.secs) - beat;
            let ready = p.next.as_ref().is_some_and(|n| n.plan.is_some());
            if !ready && !v.looping && (17.0..40.0).contains(&left) && beat.rem_euclid(4.0) < 0.3 {
                self.deck_cmd(cd, DeckOp::Loop(16.0));
                p.holding = true;
                p.note(format!("« {} » finit avant que le suivant soit prêt : ses 4 dernières mesures bouclent", outm.name));
            }
        }
        // Le suivant : celui que le DJ a posé, sinon le choix du pilote.
        let still = p.next.as_ref().is_some_and(|n| n.deck == nd && self.media[nd].as_ref().is_some_and(|m| m.path == n.path));
        if !still {
            p.next = None;
            match &self.media[nd] {
                Some(m) if m.loading => return,
                _ if shared.deck(nd).playing => return,
                Some(m) if !self.tracklist.contains(&m.path) && !p.played.contains(&m.path) => {
                    let (path, name) = (m.path.clone(), m.name.clone());
                    p.note(format!("je garde « {name} », posé sur le deck {} : il passe ensuite", deck_letter(nd)));
                    p.next = Some(NextUp { deck: nd, path, name, why: "posé par toi".into(), request: None, plan: None, start: None });
                }
                _ => {
                    match self.pilot_choose(p, shared) {
                        Some((path, why, request)) => match self.load_checked(nd, &path, shared, false) {
                            Ok(()) => {
                                let name = title_of(&path);
                                p.note(format!("ensuite « {name} » sur {} — {why}", deck_letter(nd)));
                                p.starved = false;
                                p.next = Some(NextUp { deck: nd, path, name, why, request, plan: None, start: None });
                            }
                            Err(e) => {
                                p.note(format!("✗ « {} » : {e} — j'en prends un autre", title_of(&path)));
                                p.skip.push(path);
                            }
                        },
                        None if !p.starved => {
                            p.starved = true;
                            p.note("plus rien à proposer (tout est passé) : je laisse finir");
                        }
                        None => {}
                    }
                    return;
                }
            }
        }
        // Le suivant est chargé : la transition se décide une fois, avec la structure des deux morceaux.
        if p.next.as_ref().is_some_and(|n| n.plan.is_none()) {
            let (Some(outm), Some(inm)) = (self.media[cd].as_ref(), self.media[nd].as_ref().filter(|m| !m.loading)) else { return };
            let energy = |path: &Path| self.library.iter().find(|e| e.path == path).and_then(|e| e.energy()).unwrap_or(3.0);
            let out_side = crate::pilot::Side { bpm: outm.meta.bpm, key: self.deck_key(cd), energy: energy(&outm.path), beats: outm.meta.beat_at(outm.secs), parts: outm.parts.as_deref() };
            let in_side = crate::pilot::Side { bpm: inm.meta.bpm, key: inm.meta.tonality(), energy: energy(&inm.path), beats: inm.meta.beat_at(inm.secs), parts: inm.parts.as_deref() };
            let beat = outm.meta.beat_at(v.secs);
            let mut t = crate::pilot::plan(&out_side, &in_side, p.style, beat / 4.0);
            t.kind = crate::pilot::vary(t.kind, p.style, p.mixes, &out_side, &in_side);
            // Rien n'impose de transition particulière : on la choisit comme tu les fais.
            let room = (out_side.beats / 4.0 - t.out_bar as f64).max(1.0) as f32;
            if t.kind == "fondu"
                && !t.tempo_jump
                && let Some((k, b, pct)) = self.style_pick(shared, cd, nd)
            {
                t.kind = k;
                t.bars = b.min(room).max(1.0);
                t.why = format!("{} ; ton style : {k} ({pct} % de tes transitions)", t.why);
            }
            if matches!(t.kind, "fondu" | "basses") && p.mixes % 2 == 1 && shared.deck(cd).stems.is_some() && shared.deck(nd).stems.is_some() {
                t.kind = "stems";
            }
            let mut start = ((master + (t.out_bar as f64 * 4.0 - beat)) / 4.0).round() * 4.0;
            if v.looping {
                start = ((master + 1.5) / 4.0).ceil() * 4.0;
            }
            let entry = inm.meta.secs_at(t.in_bar as f64 * 4.0).max(0.0);
            let (out_name, in_name) = (outm.name.clone(), inm.name.clone());
            if t.semis != 0 {
                self.transpose(nd, t.semis);
            }
            self.keylock[nd] = true;
            self.deck_cmd(nd, DeckOp::Keylock(true));
            self.deck_cmd(nd, DeckOp::Cue { secs: entry, play: false });
            let wait = (start - master) * 60.0 / (shared.bpm().max(1.0) as f64);
            p.note(format!(
                "« {out_name} » → « {in_name} » : {} sur {} mesure{}, mesure {} (dans {}) — {}",
                t.kind,
                t.bars,
                if t.bars > 1.0 { "s" } else { "" },
                t.out_bar + 1,
                clock(wait),
                t.why
            ));
            if let Some(n) = p.next.as_mut() {
                n.plan = Some(t);
                n.start = Some(start);
            }
        }
        let Some(n) = p.next.as_mut() else { return };
        let (Some(t), Some(mut start)) = (n.plan.clone(), n.start) else { return };
        // Filet de sécurité : un blanc de plus de 4 s, on enchaîne tout de suite.
        if p.quiet > 4.0 && !self.audible(cd, shared) {
            p.quiet = 0.0;
            self.pilot_audible(cd, shared);
            p.note(format!("{} jouait sans qu'on l'entende (crossfader ou volume) : je le remonte", deck_letter(cd)));
            return;
        }
        if p.quiet > 4.0 {
            p.quiet = 0.0;
            start = ((master + 1.5) / 4.0).ceil() * 4.0;
            n.start = Some(start);
            p.note("blanc de plus de 4 s : j'enchaîne tout de suite");
            return;
        }
        if start - master < 1.5 {
            // Raté (le DJ a déplacé la lecture, une boucle…) : la prochaine mesure.
            n.start = Some(((master + 1.5) / 4.0).ceil() * 4.0);
            return;
        }
        if start - master >= 5.5 {
            return;
        }
        let (to, request) = (n.deck, n.request);
        let in_bpm = self.media[to].as_ref().map_or(0.0, |m| m.meta.bpm);
        if t.tempo_jump {
            self.jump_tempo = Some(in_bpm as f32);
        }
        let ok = self.transition(t.kind, (Some(cd), Some(to)), Some(t.bars), shared);
        self.jump_tempo = None;
        if !ok {
            p.note("transition refusée : nouvel essai 4 mesures plus tard");
            if let Some(n) = p.next.as_mut() {
                n.start = Some(start + 16.0);
            }
            return;
        }
        if !t.tempo_jump {
            p.glide = Some(in_bpm);
        }
        p.mixes += 1;
        if let Some(m) = &self.media[cd] {
            p.played.push(m.path.clone());
        }
        if let Some(m) = &self.media[to] {
            p.played.push(m.path.clone());
        }
        self.pilot_fx(p.fx, t.kind);
        if let Some(id) = request
            && let Some(srv) = &self.crowd
            && let Ok(mut b) = srv.board.lock()
            && let Some(r) = b.reqs.iter_mut().find(|r| r.id == id)
        {
            r.played = true;
            p.note(format!("demande #{id} exaucée"));
        }
        p.holding = false;
        p.skip.clear();
        p.next = None;
    }

    /// Que le deck `d` s'entende : volume remonté, crossfader de son côté.
    fn pilot_audible(&mut self, d: usize, shared: &Shared) {
        if self.strips[d].vol < 0.05 {
            self.set_vol(d, 0.8);
        }
        if !self.audible(d, shared) {
            match self.strips[d].assign {
                SIDE_A => self.set_xf(0.0, 0.0),
                SIDE_B => self.set_xf(1.0, 0.0),
                _ => {}
            }
        }
    }

    /// Rien ne joue : on lance le morceau prêt, sinon on en charge un.
    fn pilot_restart(&mut self, p: &mut Pilot, shared: &Shared) {
        if (0..DECKS).any(|d| self.media[d].as_ref().is_some_and(|m| m.loading) || shared.deck(d).waiting) {
            return;
        }
        let ready = (0..DECKS).find(|&d| self.input_deck != Some(d) && self.media[d].as_ref().is_some_and(|m| !self.tracklist.contains(&m.path) && !p.played.contains(&m.path)));
        if let Some(d) = ready {
            let (bpm, name) = self.media[d].as_ref().map(|m| (m.meta.bpm, m.name.clone())).unwrap_or_default();
            if bpm > 0.0 {
                let _ = self.tx.send(Cmd::Bpm { bpm: bpm as f32, bars: 0.0 });
            }
            self.deck_cmd(d, DeckOp::Toggle);
            self.pilot_audible(d, shared);
            if let Some(m) = &self.media[d] {
                p.played.push(m.path.clone());
            }
            p.note(format!("rien ne joue : « {name} » démarre sur {}", deck_letter(d)));
            p.next = None;
            return;
        }
        let Some((path, why, _)) = self.pilot_choose(p, shared) else {
            if !p.starved {
                p.starved = true;
                p.note("rien à jouer : la bibliothèque est vide ou pas encore analysée");
            }
            return;
        };
        let d = self.free_deck(shared).unwrap_or(0);
        match self.load_checked(d, &path, shared, false) {
            Ok(()) => {
                p.starved = false;
                p.note(format!("j'ouvre avec « {} » sur {} — {why}", title_of(&path), deck_letter(d)));
            }
            Err(e) => {
                p.note(format!("✗ « {} » : {e}", title_of(&path)));
                p.skip.push(path);
            }
        }
    }

    /// Animations dosées sur la transition qui vient de partir.
    fn pilot_fx(&mut self, level: u8, kind: &str) {
        let Some((from, to, b0, end)) = self.mixing else { return };
        if level == 0 || !matches!(kind, "fondu" | "filtre") {
            return;
        }
        // 1 : l'écho prend la fin du morceau qui sort, sa traîne passe sous le suivant.
        self.timed((end - 4.0).max(b0), Timed::Deck(from, DeckOp::Echo { send: 0.35, fb: 0.45, beats: 0.75 }));
        self.timed(end + 8.0, Timed::Deck(from, DeckOp::Echo { send: 0.0, fb: 0.45, beats: 0.75 }));
        if level >= 2 && kind == "fondu" {
            // 2 : le suivant entre filtré (passe-bas) et s'ouvre sur la première moitié.
            let half = ((end - b0) / 2.0).max(4.0);
            let steps = (half / 4.0).ceil() as usize;
            self.timed_filter(b0, to, -0.55);
            for k in 1..=steps {
                self.timed_filter(b0 + k as f64 * half / steps as f64, to, -0.55 * (1.0 - k as f32 / steps as f32));
            }
        }
        if level >= 3 && kind == "fondu" {
            // 3 : un éclat de reverb du master quand les basses changent de morceau.
            let mid = b0 + (((end - b0) / 2.0) / 4.0).round() * 4.0;
            let (was_on, amt, beats) = self.mfx[1];
            self.timed(mid, Timed::Mfx { slot: 1, on: true, amt: 0.5, beats: crate::engine::MFX[1].1 });
            self.timed(mid + 4.0, Timed::Mfx { slot: 1, on: was_on, amt, beats });
        }
    }

    /// `pilote ?` : réglages, le suivant prévu, les dernières décisions.
    pub fn pilot_show(&self, shared: &Shared) {
        let Some(p) = &self.pilot else {
            say("  pilote coupé — `pilote on` : Platine choisit, charge et enchaîne seule");
            return;
        };
        let mut s = format!("  pilote {} · animations {}/3", p.style.label(), p.fx);
        if let Some(n) = &p.next {
            s.push_str(&format!("\n  ensuite « {} » ({}) — {}", n.name, deck_letter(n.deck), n.why));
            if let (Some(t), Some(start)) = (&n.plan, n.start) {
                let wait = (start - shared.pos_now() * 4.0) * 60.0 / shared.bpm().max(1.0) as f64;
                s.push_str(&format!("\n  {} sur {} mesure(s) dans {} — {}", t.kind, t.bars, clock(wait), t.why));
            }
        }
        for l in p.log.iter().rev().take(8).rev() {
            s.push_str(&format!("\n   {l}"));
        }
        say(s);
    }

    /// `pilote maintenant | prolonger | autre`.
    pub fn pilot_cmd(&mut self, what: &str, shared: &Shared) {
        let Some(mut p) = self.pilot.take() else {
            say("  pilote coupé (`pilote on`)");
            return;
        };
        let master = shared.pos_now() * 4.0;
        match what {
            "maintenant" => match p.next.as_mut() {
                Some(n) if n.plan.is_some() => {
                    n.start = Some(((master + 1.5) / 4.0).ceil() * 4.0);
                    p.note("tout de suite : la transition part à la prochaine mesure");
                }
                _ => say("  pilote : le suivant n'est pas encore prêt"),
            },
            "prolonger" => {
                let room = self.mix_target(shared).and_then(|(d, _)| {
                    let m = self.media[d].as_ref()?;
                    Some(m.meta.beat_at(m.secs) - m.meta.beat_at(shared.deck(d).secs))
                });
                match (p.next.as_mut(), room) {
                    (Some(n), Some(left)) if n.plan.is_some() => {
                        let start = n.start.unwrap_or(master);
                        let bars = n.plan.as_ref().map_or(0.0, |t| t.bars as f64);
                        if start - master + 32.0 + bars * 4.0 <= left {
                            n.start = Some(start + 32.0);
                            p.note("on reste 8 mesures de plus sur ce morceau");
                        } else {
                            say("  pilote : plus assez de morceau pour prolonger (une boucle `loop` le peut)");
                        }
                    }
                    _ => say("  pilote : rien de prévu à repousser pour l'instant"),
                }
            }
            "autre" => match p.next.take() {
                Some(n) => {
                    p.skip.push(n.path.clone());
                    if !shared.deck(n.deck).playing {
                        self.eject(n.deck);
                    }
                    p.note(format!("pas « {} » : j'en cherche un autre", n.name));
                }
                None => say("  pilote : pas encore de suivant choisi"),
            },
            _ => {}
        }
        self.pilot = Some(p);
    }

    // ─── Plan de soirée ────────────────────────────────────────────────────

    /// Relit le plan gardé (au démarrage).
    pub fn plan_load(&mut self) {
        if let Some((curve, total, started, items)) = std::fs::read_to_string(&self.plan_file).ok().as_deref().and_then(crate::plan::parse) {
            self.plan = Some(Plan { curve, total, started, items });
        }
    }

    fn plan_save(&self) {
        let text = self.plan.as_ref().map(|p| crate::plan::to_text(p.curve, p.total, p.started, &p.items));
        if let Some(dir) = self.plan_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let r = match text {
            Some(t) => std::fs::write(&self.plan_file, t),
            None => std::fs::remove_file(&self.plan_file).or(Ok(())),
        };
        if let Err(e) = r {
            say(format!("  ✗ plan non enregistré : {e}"));
        }
    }

    /// Prépare la soirée : `minutes` de musique qui suivent la courbe, depuis la bibliothèque ou une liste.
    /// La file d'attente est remplacée par le plan.
    pub fn plan_build(&mut self, minutes: f64, curve: crate::plan::Curve, list: Option<&str>, shared: &Shared) -> bool {
        let only = match list {
            Some(name) => match self.find_crate(name) {
                Some(c) => Some(c.paths.clone()),
                None => {
                    say(format!("  liste « {name} » introuvable (`list` les montre)"));
                    return false;
                }
            },
            None => None,
        };
        let pool: Vec<&crate::library::Entry> = self.library.iter().filter(|e| only.as_ref().is_none_or(|o| o.contains(&e.path))).collect();
        let skip = |p: &Path| self.tracklist.contains(p) || self.media.iter().flatten().any(|m| m.path == p);
        let start = self.mix_target(shared).map(|(_, t)| t);
        let total = minutes.clamp(10.0, 720.0) * 60.0;
        let items = crate::plan::build(&pool, start, total, curve, &skip);
        if items.is_empty() {
            say("  plan : aucun morceau analysé à proposer (laisse la bibliothèque finir son analyse, ou choisis une autre liste)");
            return false;
        }
        let planned = items.last().map_or(0.0, |i| i.at + i.len);
        let short = planned < total - 300.0;
        self.queue = items.iter().map(|i| i.path.clone()).collect();
        self.queue_save();
        let started = self.mix_target(shared).is_some().then(unix_now);
        self.plan = Some(Plan { curve, total, started, items });
        self.plan_save();
        say(format!(
            "  plan de soirée : {} morceaux, {} en {} — la file d'attente le suit{}",
            self.queue.len(),
            fmt_minutes(planned),
            curve.label(),
            if short { " (pas assez de morceaux pour toute la durée)" } else { "" }
        ));
        true
    }

    pub fn plan_off(&mut self) {
        if self.plan.take().is_some() {
            self.plan_save();
            say("  plan de soirée terminé (la file d'attente reste)");
        }
    }

    /// Où en est la soirée par rapport au plan.
    pub fn plan_status(&self, shared: &Shared) -> Option<PlanStatus> {
        let p = self.plan.as_ref()?;
        let elapsed = p.started.map_or(0.0, |s| unix_now().saturating_sub(s) as f64);
        let cur = self.mix_target(shared).and_then(|(d, _)| {
            let path = &self.media[d].as_ref()?.path;
            let i = p.items.iter().position(|it| it.path == *path)?;
            Some((i, shared.deck(d).secs))
        });
        let delta = match (p.started, cur) {
            (Some(_), Some((i, pos))) => Some(elapsed - (p.items[i].at + pos.min(p.items[i].len))),
            _ => None,
        };
        let end = p.items.last().map_or(p.total, |i| i.at + i.len);
        Some(PlanStatus { elapsed, total: p.total, planned: end, delta, index: cur.map(|c| c.0), want: p.curve.at(elapsed / p.total) })
    }

    pub fn show_plan(&self, shared: &Shared) {
        let (Some(p), Some(st)) = (&self.plan, self.plan_status(shared)) else {
            say("  pas de plan : `plan 120 montee` (minutes, courbe montee|plateau|vague, [@liste]) remplit la file pour la soirée");
            return;
        };
        let mut s = format!("  plan {} · {} prévues · {} passées", p.curve.label(), fmt_minutes(st.planned), fmt_minutes(st.elapsed));
        if let Some(d) = st.delta {
            s.push_str(&format!(" · {}", delta_text(d)));
        }
        if p.started.is_none() {
            s.push_str(" · commence quand le premier morceau joue");
        }
        for (i, it) in p.items.iter().enumerate().take(40) {
            let mark = if st.index == Some(i) { "▶" } else { " " };
            s.push_str(&format!("\n  {mark}{:>3} min  énergie {:.0}→{:.1}  {}", (it.at / 60.0) as u32, it.energy, it.want, title_of(&it.path)));
        }
        say(s);
    }

    /// Le plan démarre avec le premier morceau qui joue.
    fn plan_tick(&mut self, shared: &Shared) {
        if self.plan.as_ref().is_some_and(|p| p.started.is_none()) && self.mix_target(shared).is_some() {
            if let Some(p) = &mut self.plan {
                p.started = Some(unix_now());
            }
            self.plan_save();
            say("  ⏱ plan de soirée lancé");
        }
    }

    // ─── Séquenceur ────────────────────────────────────────────────────────

    /// Réécrit sur 16 pas le motif d'une piste du set du deck `deck` (il entre à la prochaine mesure).
    pub fn write_steps(&mut self, deck: usize, track: &str, steps: &[Option<String>]) -> Result<(), String> {
        let path = self.decks[deck].as_ref().map(|d| d.path.clone()).ok_or("pas de set sur ce deck")?;
        let src = std::fs::read_to_string(&path).map_err(|e| format!("{} : {e}", path.display()))?;
        let row = crate::steps::rows(&src).into_iter().find(|r| r.name == track).ok_or_else(|| format!("piste « {track} » introuvable dans le fichier"))?;
        if crate::steps::to_steps(&row.pattern).is_none() {
            return Err(format!("le motif de « {track} » est avancé : modifie-le dans ✎ CODE"));
        }
        let new = crate::steps::replace(&src, &row, &crate::steps::from_steps(steps));
        self.save_set_src(deck, &new)
    }

    /// Ajoute un morceau à une liste de Platine (créée au besoin).
    pub fn crate_add(&mut self, name: &str, path: &Path) {
        let name = self.find_crate(name).map(|c| c.name.clone()).unwrap_or_else(|| name.to_string());
        let i = match self.crates.iter().position(|c| c.name == name) {
            Some(i) => i,
            None => {
                self.crates.insert(0, crate::library::Crate::new(&name));
                0
            }
        };
        let c = &mut self.crates[i];
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if c.paths.iter().any(|p| p == path) {
            say(format!("  « {title} » est déjà dans « {name} »"));
            return;
        }
        c.paths.push(path.to_path_buf());
        match c.save() {
            Ok(()) => say(format!("  + « {title} » → liste « {name} » ({} morceaux)", c.paths.len())),
            Err(e) => {
                c.paths.pop();
                say(format!("  ✗ {e}"));
            }
        }
        self.crate_cur = name;
    }

    pub fn crate_remove(&mut self, name: &str, path: &Path) {
        let Some(i) = self.find_crate(name).and_then(|c| self.crates.iter().position(|x| x.name == c.name)) else {
            say(format!("  liste « {name} » introuvable (`list` les montre)"));
            return;
        };
        let c = &mut self.crates[i];
        let Some(k) = c.paths.iter().position(|p| p == path) else { return };
        let old = c.paths.remove(k);
        match c.save() {
            Ok(()) => say(format!("  − « {} » retiré de « {} »", old.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default(), c.name)),
            Err(e) => {
                c.paths.insert(k, old);
                say(format!("  ✗ {e}"));
            }
        }
    }

    /// `list` : les listes ; `list nom` : son contenu, numéroté pour `load b 3`.
    pub fn show_crates(&mut self, name: Option<&str>, shared: &Shared) {
        match name {
            None if self.crates.is_empty() => say("  aucune liste : `list add soiree b` met le morceau du deck B dans la liste « soiree »"),
            None => {
                let v: Vec<String> = self.crates.iter().map(|c| format!("{} ({}{})", c.name, c.paths.len(), if c.foreign { ", importée" } else { "" })).collect();
                say(format!("  listes : {}   — `list nom` pour la voir, `@nom` dans la bibliothèque (Tab)", v.join(" · ")));
            }
            Some(n) => match self.find_crate(n).map(|c| c.name.clone()) {
                Some(name) => {
                    self.crate_cur = name.clone();
                    self.list_hits(&format!("@{name}"), crate::library::Sort::Name, shared, &format!("  liste « {name} » :"));
                }
                None => say(format!("  liste « {n} » introuvable (`list` les montre)")),
            },
        }
    }

    /// Met à jour l'entrée de la bibliothèque d'un morceau qu'on vient d'analyser.
    fn library_update(&mut self, path: &Path, meta: &media::Meta) {
        if let Some(e) = self.library.iter_mut().find(|e| e.path == path) {
            e.meta = Some(meta.clone());
        }
    }

    /// Branche l'entrée audio sur un deck.
    pub fn load_input(&mut self, deck: usize) {
        if !self.has_input {
            say("  pas d'entrée audio : relance avec --input <entrée> (voir `platine devices`)");
            return;
        }
        if self.decks[deck].take().is_some() {
            self.rebuild();
        }
        self.media[deck] = None;
        self.forget_deck(deck);
        self.input_deck = Some(deck);
        let _ = self.tx.send(Cmd::InputDeck(Some(deck)));
        say(format!("  {} : entrée audio (volume, EQ, filtre, casque et crossfader comme un deck)", deck_letter(deck)));
    }

    /// Au lancement avec `--input` : si le crossfader coupe le côté de l'entrée, il passe au milieu
    /// pour qu'on l'entende tout de suite (avec le set). Renvoie vrai s'il a bougé.
    pub fn center_for_input(&mut self, deck: usize) -> bool {
        let muted = match self.strips[deck].assign {
            SIDE_A => self.xf > 0.95,
            SIDE_B => self.xf < 0.05,
            _ => false,
        };
        if muted {
            self.set_xf(0.5, 0.0);
            say(format!("  crossfader au milieu : on entend le set et l'entrée ({}) — `xf a` / `xf b` pour n'en garder qu'un", deck_letter(deck)));
        }
        muted
    }

    pub fn eject(&mut self, deck: usize) {
        if !self.occupied(deck) {
            say(format!("  le deck {} est déjà vide", deck_letter(deck)));
            return;
        }
        self.decks[deck] = None;
        self.media[deck] = None;
        if self.input_deck == Some(deck) {
            self.input_deck = None;
        }
        let _ = self.tx.send(Cmd::Eject(deck));
        self.forget_deck(deck);
        self.rebuild();
        if self.last_deck == deck {
            self.last_deck = (0..DECKS).find(|&d| self.decks[d].is_some()).unwrap_or(0);
        }
        say(format!("  deck {} éjecté", deck_letter(deck)));
    }

    // ─── Console : une tranche par deck ─────────────────────────────────────

    pub fn set_vol(&mut self, d: usize, v: f32) {
        self.strips[d].vol = v.clamp(0.0, 1.0);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Vol(self.strips[d].vol) });
    }

    pub fn set_deck_eq(&mut self, d: usize, band: usize, g: f32) {
        self.strips[d].eq[band] = g.clamp(0.0, 1.5);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Eq(band, self.strips[d].eq[band]) });
    }

    pub fn toggle_deck_kill(&mut self, d: usize, band: usize) {
        let g = if self.strips[d].eq[band] < 0.01 { 1.0 } else { 0.0 };
        self.set_deck_eq(d, band, g);
    }

    pub fn set_deck_filter(&mut self, d: usize, x: f32) {
        self.strips[d].filter = x.clamp(-1.0, 1.0);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Filter(self.strips[d].filter) });
    }

    pub fn set_assign(&mut self, d: usize, side: u8) {
        self.strips[d].assign = side;
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Assign(side) });
    }

    // ─── Morceaux : transport ───────────────────────────────────────────────

    /// Le morceau du deck, s'il est prêt.
    fn track(&self, d: usize) -> Option<&TrackDeck> {
        match self.media[d].as_ref() {
            Some(m) if !m.loading => Some(m),
            Some(_) => {
                say(format!("  {} : chargement en cours…", deck_letter(d)));
                None
            }
            None => {
                say(format!("  pas de morceau sur le deck {} (load {} morceau.mp3)", deck_letter(d), deck_letter(d).to_ascii_lowercase()));
                None
            }
        }
    }

    pub(crate) fn deck_cmd(&self, d: usize, op: DeckOp) {
        let _ = self.tx.send(Cmd::Deck { deck: d, op });
    }

    pub fn play_deck(&mut self, d: usize, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let v = shared.deck(d);
        self.deck_cmd(d, DeckOp::Toggle);
        if !v.playing && !v.waiting && v.sync && (0..DECKS).any(|k| k != d && (self.decks[k].is_some() || shared.deck(k).playing)) {
            say(format!("  {} : part sur le bon temps du maître (sync)", deck_letter(d)));
        }
    }

    /// Bouton CUE : à l'arrêt, pose le point de cue (calé sur la grille) ; en lecture, y revient et s'arrête.
    pub fn cue_point(&mut self, d: usize, shared: &Shared) {
        let v = shared.deck(d);
        let Some(m) = self.track(d) else { return };
        if v.playing || v.waiting {
            let secs = m.meta.cue;
            self.deck_cmd(d, DeckOp::Cue { secs, play: false });
        } else {
            let secs = if self.quantize { m.meta.snap(v.secs) } else { v.secs };
            let path = m.path.clone();
            if let Some(m) = self.media[d].as_mut() {
                m.meta.cue = secs;
                media::save_meta(&path, &m.meta);
            }
            self.deck_cmd(d, DeckOp::Cue { secs, play: false });
            say(format!("  {} : point de cue à {}", deck_letter(d), clock(secs)));
        }
    }

    /// Hot cue N : la pose s'il est libre (sur la grille), sinon y saute.
    pub fn hot(&mut self, d: usize, n: usize, shared: &Shared) {
        let v = shared.deck(d);
        let Some(m) = self.track(d) else { return };
        let i = n.clamp(1, 8) - 1;
        match m.meta.hot[i].or(self.auto_cues[d][i].map(|c| c.0)) {
            Some(secs) => self.deck_cmd(d, DeckOp::Cue { secs, play: true }),
            None => {
                let secs = if self.quantize { m.meta.snap(v.secs) } else { v.secs };
                let path = m.path.clone();
                if let Some(m) = self.media[d].as_mut() {
                    m.meta.hot[i] = Some(secs);
                    media::save_meta(&path, &m.meta);
                }
                say(format!("  {} : hot cue {n} posé à {}", deck_letter(d), clock(secs)));
            }
        }
    }

    /// Cues automatiques : un par début de section, sur les emplacements que l'utilisateur n'a pas pris.
    /// Rien n'est écrit dans le cache du morceau. Renvoie le nombre de cues posés.
    pub fn place_auto_cues(&mut self, d: usize) -> usize {
        self.auto_cues[d] = [None; 8];
        let Some(m) = self.track(d) else { return 0 };
        let Some(s) = m.parts.clone() else { return 0 };
        let free: Vec<usize> = (0..8).filter(|&i| m.meta.hot[i].is_none()).collect();
        let cues = s.cues(&m.meta);
        let n = free.len().min(cues.len());
        for (&i, cue) in free.iter().zip(cues) {
            self.auto_cues[d][i] = Some(cue);
        }
        n
    }

    /// `cues D` : les 8 emplacements, les tiens (★) et les automatiques (nom de la section).
    pub fn cues_line(&self, d: usize) -> String {
        let Some(m) = self.track(d) else { return "pas de morceau".into() };
        let all: Vec<String> = (0..8)
            .filter_map(|i| match (m.meta.hot[i], self.auto_cues[d][i]) {
                (Some(secs), _) => Some(format!("{} ★ {}", i + 1, clock(secs))),
                (None, Some((secs, part))) => Some(format!("{} {} {}", i + 1, part.label(), clock(secs))),
                _ => None,
            })
            .collect();
        if all.is_empty() { "aucun cue".into() } else { all.join(" · ") }
    }

    pub fn hot_delete(&mut self, d: usize, n: usize) {
        self.auto_cues[d][n.clamp(1, 8) - 1] = None;
        if let Some(m) = self.media[d].as_mut() {
            m.meta.hot[n.clamp(1, 8) - 1] = None;
            media::save_meta(&m.path, &m.meta);
            say(format!("  {} : hot cue {n} effacé", deck_letter(d)));
        }
    }

    /// Boucle de N temps (même bouton : sortie de boucle).
    pub fn toggle_loop(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let on = !shared.deck(d).looping;
        self.deck_cmd(d, DeckOp::Loop(if on { beats as f64 } else { 0.0 }));
    }

    pub fn toggle_sync(&mut self, d: usize, on: Option<bool>, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let on = on.unwrap_or(!shared.deck(d).sync);
        self.deck_cmd(d, DeckOp::Sync(on));
        say(format!("  {} : sync {}", deck_letter(d), if on { "active (tempo et phase du maître)" } else { "coupée (joue au pitch)" }));
    }

    /// Saut de N temps (négatif = en arrière), sans perdre la phase.
    /// En boucle, c'est la boucle qui se déplace (comme sur les logiciels de DJ).
    pub fn jump(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() {
            let op = if shared.deck(d).looping { DeckOp::LoopMove(beats as f64) } else { DeckOp::Jump(beats as f64) };
            self.deck_cmd(d, op);
        }
    }

    /// `struct D` : intro, breaks, drops, outro, et où en est la lecture.
    pub fn show_structure(&self, d: usize, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let Some(s) = &m.parts else {
            say(format!("  {} : structure pas encore calculée", deck_letter(d)));
            return;
        };
        let now = crate::structure::bar_at(&m.meta, shared.deck(d).secs);
        let here = s.at(now).map(|(x, left)| format!(" — ici : {} (encore {} mes.)", x.part.label(), left.ceil())).unwrap_or_default();
        say(format!("  {} : {}{here}", deck_letter(d), s.summary()));
    }

    /// `jump D drop` : saute au début de la prochaine section de ce type, à la même place dans la mesure.
    pub fn jump_to(&mut self, d: usize, what: &str, shared: &Shared) {
        use crate::structure::Part;
        let Some(m) = self.track(d) else { return };
        let Some(s) = m.parts.clone() else {
            say(format!("  {} : structure pas encore calculée", deck_letter(d)));
            return;
        };
        let now = crate::structure::bar_at(&m.meta, shared.deck(d).secs);
        let want: &[Part] = match what {
            "break" => &[Part::Break],
            "outro" => &[Part::Outro],
            // Un morceau sans break n'a pas de « drop » : le corps en tient lieu.
            _ => &[Part::Drop, Part::Main],
        };
        match s.sections.iter().find(|x| want.contains(&x.part) && x.bar as f64 > now.floor()) {
            Some(x) => {
                let beats = (x.bar as f64 - now.floor()) * 4.0;
                say(format!("  {} : → {} (mesure {}, {} mesures plus loin)", deck_letter(d), x.part.label(), x.bar + 1, x.bar as f64 - now.floor()));
                self.jump(d, beats as f32, shared);
            }
            None => say(format!("  {} : pas de {what} plus loin ({})", deck_letter(d), s.summary())),
        }
    }

    /// Boucle active ÷2 (k = 0.5) ou ×2 (k = 2) ; sans boucle, en pose une de `loop_size`.
    pub fn scale_loop(&mut self, d: usize, k: f32, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let v = shared.deck(d);
        if v.looping {
            self.deck_cmd(d, DeckOp::LoopScale(k as f64));
            let beats = (v.loop_beats * k).clamp(1.0 / 32.0, 64.0);
            say(format!("  {} : boucle {}", deck_letter(d), beats_label(beats)));
        } else {
            // Pas de boucle : on règle la taille de la prochaine.
            self.loop_size = (self.loop_size * k).clamp(1.0 / 32.0, 64.0);
            say(format!("  taille de boucle : {} (Alt+L / loop D pour la poser)", beats_label(self.loop_size)));
        }
    }

    /// Écho du deck : `level` 0 = coupé (la traîne finit seule), sinon niveau envoyé (0 … 1).
    pub fn set_echo(&mut self, d: usize, level: f32) {
        self.echo[d] = level.clamp(0.0, 1.0);
        self.send_echo(d);
        say(if self.echo[d] > 0.0 {
            format!("  {} : écho {} ({:.0}%) — `echo {} off` pour le couper", deck_letter(d), beats_label(self.echo_beats[d]), self.echo[d] * 100.0, deck_letter(d).to_ascii_lowercase())
        } else {
            format!("  {} : écho coupé", deck_letter(d))
        });
    }

    pub fn toggle_echo(&mut self, d: usize) {
        self.set_echo(d, if self.echo[d] > 0.0 { 0.0 } else { 0.6 });
    }

    pub fn set_echo_time(&mut self, d: usize, beats: f32) {
        self.echo_beats[d] = beats.clamp(0.125, 2.0);
        self.send_echo(d);
        say(format!("  {} : écho tous les {}", deck_letter(d), beats_label(self.echo_beats[d])));
    }

    fn send_echo(&self, d: usize) {
        self.deck_cmd(d, DeckOp::Echo { send: self.echo[d], fb: 0.45, beats: self.echo_beats[d] });
    }

    /// Echo out : écho à fond, le morceau s'arrête sur le temps suivant, la traîne s'éteint seule.
    pub fn echo_out(&mut self, d: usize, shared: &Shared) {
        if self.track(d).is_none() || !shared.deck(d).playing {
            say(format!("  {} : rien ne joue (echo out arrête un morceau en lecture)", deck_letter(d)));
            return;
        }
        self.echo[d] = 0.0;
        self.deck_cmd(d, DeckOp::EchoOut);
        say(format!("  {} : echo out", deck_letter(d)));
    }

    /// Freinage vinyle sur N temps (le morceau s'arrête).
    pub fn brake(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() && shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Brake(beats));
            say(format!("  {} : freinage ({})", deck_letter(d), beats_label(beats)));
        }
    }

    /// Mode slip : après une boucle ou un roll, le morceau repart où il en serait.
    pub fn set_slip(&mut self, d: usize, on: Option<bool>) {
        let on = on.unwrap_or(!self.slip[d]);
        self.slip[d] = on;
        self.deck_cmd(d, DeckOp::Slip(on));
        say(format!(
            "  {} : slip {}",
            deck_letter(d),
            if on { "actif (en sortant d'une boucle, le morceau reprend où il en serait)" } else { "coupé" }
        ));
    }

    /// Roll de `beats` temps (0 = relâché) : boucle courte, puis retour où le morceau en serait.
    pub fn roll(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_none() || (beats > 0.0 && !shared.deck(d).playing) {
            return;
        }
        self.deck_cmd(d, DeckOp::Roll(beats as f64));
    }

    // ─── Transitions automatiques ───────────────────────────────────────────

    fn timed(&self, beat: f64, what: Timed) {
        let _ = self.tx.send(Cmd::At { beat, what });
    }

    /// Filtre d'un deck programmé, suivi par la console affichée.
    fn timed_filter(&mut self, beat: f64, d: usize, x: f32) {
        self.timed(beat, Timed::Deck(d, DeckOp::Filter(x)));
        self.planned.push((beat, Planned::Filter(d, x)));
    }

    /// `mix a b 16` : transition de `from` vers `to` sur `bars` mesures, à partir de la
    /// prochaine mesure. `to` part synchronisé, basses coupées ; crossfader (ou volumes) en
    /// fondu ; à mi-chemin les basses passent de l'un à l'autre ; à la fin, `from` s'arrête.
    pub fn mix(&mut self, from: usize, to: usize, bars: f32, shared: &Shared) -> bool {
        let (fl, tl) = (deck_letter(from), deck_letter(to));
        if from == to {
            say("  mix : deux decks différents (`mix a b 16`)");
            return false;
        }
        if self.track(to).is_none() {
            say(format!("  mix : pas de morceau prêt sur {tl}"));
            return false;
        }
        if !shared.running.load(Ordering::Relaxed) {
            say("  mix : rien ne joue — lance d'abord un morceau");
            return false;
        }
        if self.mixing.is_some() {
            say("  mix : une transition est déjà en cours (`mix cancel` pour l'arrêter)");
            return false;
        }
        let bars = bars.clamp(1.0, 64.0) as f64;
        let mb = shared.pos_now() * 4.0;
        let mut b0 = (mb / 4.0).ceil() * 4.0;
        if b0 - mb < 1.0 {
            b0 += 4.0;
        }
        let len = bars * 4.0;
        let end = b0 + len;
        // Celui qui entre : synchronisé, sans basses, lancé (il part sur son « un »).
        if !shared.deck(to).sync {
            self.deck_cmd(to, DeckOp::Sync(true));
        }
        self.set_deck_eq(to, 0, 0.0);
        if !shared.deck(to).playing && !shared.deck(to).waiting {
            self.deck_cmd(to, DeckOp::Toggle);
        }
        // Le fondu : au crossfader si les deux decks sont de part et d'autre, sinon aux volumes.
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let target = if sb == SIDE_B { 1.0 } else { 0.0 };
            self.timed(b0, Timed::Xfade { to: target, bars: bars as f32 });
            self.planned.push((end, Planned::Xf(target)));
        } else {
            let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
            self.set_vol(to, 0.0);
            let steps = (bars * 4.0) as usize;
            for k in 1..=steps {
                let t = k as f32 / steps as f32;
                let at = b0 + len * t as f64;
                self.timed(at, Timed::Deck(to, DeckOp::Vol(vt * t)));
                self.timed(at, Timed::Deck(from, DeckOp::Vol(vf * (1.0 - t))));
            }
            self.planned.push((end, Planned::Vol(to, vt)));
            self.planned.push((end, Planned::Vol(from, 0.0)));
            // Le volume de `from` revient une fois arrêté (pour le prochain morceau).
            self.timed(end + 1.0, Timed::Deck(from, DeckOp::Vol(vf)));
            self.planned.push((end + 1.0, Planned::Vol(from, vf)));
        }
        // Échange des basses, sur une mesure, à mi-chemin.
        let mid = b0 + ((len / 2.0) / 4.0).round() * 4.0;
        self.timed(mid, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
        self.timed(mid, Timed::Deck(to, DeckOp::Eq(0, 1.0)));
        self.planned.push((mid, Planned::Eq(from, 0, 0.0)));
        self.planned.push((mid, Planned::Eq(to, 0, 1.0)));
        // Fin : `from` s'arrête, puis ses basses reviennent (prêt pour le morceau suivant).
        self.timed(end, Timed::Deck(from, DeckOp::Pause));
        self.timed(end + 1.0, Timed::Deck(from, DeckOp::Eq(0, 1.0)));
        self.planned.push((end + 1.0, Planned::Eq(from, 0, 1.0)));
        self.mixing = Some((from, to, b0, end));
        say(format!("  ⇄ mix {fl} → {tl} sur {bars} mesures : départ à la mesure {}, basses échangées à mi-chemin", (b0 / 4.0) as i64 + 1));
        true
    }

    /// L'autre deck d'une transition : un morceau prêt, de préférence à l'arrêt et de l'autre côté du crossfader.
    pub fn other_deck(&self, from: usize, shared: &Shared) -> Option<usize> {
        let ready = |d: usize| d != from && self.media[d].as_ref().is_some_and(|m| !m.loading);
        let side = self.strips[from].assign;
        let opposite = |d: usize| matches!((side, self.strips[d].assign), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A));
        let mut v: Vec<usize> = (0..DECKS).filter(|&d| ready(d)).collect();
        v.sort_by_key(|&d| (shared.deck(d).playing, !opposite(d), d));
        v.first().copied()
    }

    /// Passe la salle de `from` à `to` à partir du temps `at`, en `bars` mesures (0 : coupure nette).
    fn plan_fade(&mut self, from: usize, to: usize, at: f64, bars: f64) {
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        let end = at + bars * 4.0;
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let target = if sb == SIDE_B { 1.0 } else { 0.0 };
            self.timed(at, Timed::Xfade { to: target, bars: bars as f32 });
            self.planned.push((end, Planned::Xf(target)));
            return;
        }
        let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
        self.set_vol(to, 0.0);
        let steps = ((bars * 4.0) as usize).max(1);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let when = if bars == 0.0 { at } else { at + bars * 4.0 * t as f64 };
            self.timed(when, Timed::Deck(to, DeckOp::Vol(vt * t)));
            self.timed(when, Timed::Deck(from, DeckOp::Vol(vf * (1.0 - t))));
        }
        self.planned.push((end, Planned::Vol(to, vt)));
        // Le volume de `from` revient une fois arrêté (pour le prochain morceau).
        self.timed(end + 2.0, Timed::Deck(from, DeckOp::Vol(vf)));
        self.planned.push((end + 2.0, Planned::Vol(from, vf)));
    }

    /// Lance `to` pile sur le temps `at` (son « 1 » sur le « 1 » du set).
    fn plan_start(&mut self, to: usize, at: f64, shared: &Shared) {
        // Le pilote a demandé un saut de tempo : il tombe quand le morceau entre.
        if let Some(b) = self.jump_tempo.take() {
            self.timed(at, Timed::Bpm(b));
        }
        if !shared.deck(to).playing && !shared.deck(to).waiting {
            self.timed(at - 0.5, Timed::Deck(to, DeckOp::Toggle));
        }
    }

    /// Amène la salle de `from` vers `to` : équilibre `t0` → `t1` (0 = tout `from`, 1 = tout `to`)
    /// à partir du temps `at`, en `bars` mesures. Au crossfader si les decks sont de part et d'autre,
    /// sinon aux volumes (les deux pleins au milieu, comme un DJ qui monte l'un avant de baisser l'autre).
    fn plan_blend(&mut self, from: usize, to: usize, at: f64, bars: f64, t0: f32, t1: f32) {
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        let end = at + bars * 4.0;
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let pos = |t: f32| if sb == SIDE_B { t } else { 1.0 - t };
            if (t0 - t1).abs() > 0.0 {
                self.timed(at - 0.01, Timed::Xfade { to: pos(t0), bars: 0.0 });
            }
            self.timed(at, Timed::Xfade { to: pos(t1), bars: bars as f32 });
            self.planned.push((end, Planned::Xf(pos(t1))));
            return;
        }
        let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
        // Au plus 16 pas : le moteur garde un nombre limité d'actions datées.
        let steps = ((bars * 4.0) as usize).clamp(1, 16);
        for k in 0..=steps {
            let t = t0 + (t1 - t0) * k as f32 / steps as f32;
            let when = at + bars * 4.0 * k as f64 / steps as f64;
            self.timed(when, Timed::Deck(to, DeckOp::Vol(vt * (2.0 * t).min(1.0))));
            self.timed(when, Timed::Deck(from, DeckOp::Vol(vf * (2.0 * (1.0 - t)).min(1.0))));
        }
        self.planned.push((end, Planned::Vol(to, vt * (2.0 * t1).min(1.0))));
        self.planned.push((end, Planned::Vol(from, vf * (2.0 * (1.0 - t1)).min(1.0))));
    }

    /// Fin d'une transition : `from` s'arrête au temps `end`, puis tout ce que la transition a
    /// touché sur lui revient (volume, basses, filtre, effet, boucle), prêt pour le morceau suivant.
    fn plan_release(&mut self, from: usize, to: usize, end: f64, vol: f32) {
        self.timed(end, Timed::Deck(from, DeckOp::Pause));
        let after = end + 1.0;
        self.timed(after, Timed::Deck(from, DeckOp::Loop(0.0)));
        self.timed(after, Timed::Deck(from, DeckOp::Roll(0.0)));
        self.timed(after, Timed::Deck(from, DeckOp::Fx { kind: 0, beats: 0.5, amt: 0.0 }));
        self.timed(after, Timed::Deck(from, DeckOp::Eq(0, 1.0)));
        self.planned.push((after, Planned::Eq(from, 0, 1.0)));
        self.timed_filter(after, from, 0.0);
        for k in 0..4 {
            self.timed(after, Timed::Deck(from, DeckOp::Stem(k, 1.0)));
        }
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        if !((sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A)) {
            let v = vol.max(0.5);
            self.timed(after + 1.0, Timed::Deck(from, DeckOp::Vol(v)));
            self.planned.push((after + 1.0, Planned::Vol(from, v)));
        }
    }

    /// Échange des basses sur le « 1 » du temps `at` (arrondi à la mesure).
    fn plan_bass_swap(&mut self, from: usize, to: usize, at: f64) {
        let at = (at / 4.0).round() * 4.0;
        self.timed(at, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
        self.timed(at, Timed::Deck(to, DeckOp::Eq(0, 1.0)));
        self.planned.push((at, Planned::Eq(from, 0, 0.0)));
        self.planned.push((at, Planned::Eq(to, 0, 1.0)));
    }

    /// Effet du master monté sur `bars` mesures (reverb, flanger…), puis remis comme avant au temps `end`.
    fn plan_master_rise(&mut self, slot: usize, from: usize, b0: f64, bars: f64, filter_to: f32) -> f64 {
        let len = bars * 4.0;
        let beats = crate::engine::MFX[slot].1;
        let steps = (len as usize).clamp(1, 32);
        for k in 0..steps {
            let t = (k + 1) as f32 / steps as f32;
            let at = b0 + len * k as f64 / steps as f64;
            let amt = 0.25 + 0.75 * t;
            self.timed(at, Timed::Mfx { slot, on: true, amt, beats });
            self.planned.push((at, Planned::Mfx(slot, true, amt)));
            if filter_to != 0.0 {
                self.timed_filter(at, from, filter_to * t);
            }
        }
        let end = b0 + len;
        let (was_on, amt, beats) = self.mfx[slot];
        self.timed(end, Timed::Mfx { slot, on: was_on, amt, beats });
        self.planned.push((end, Planned::Mfx(slot, was_on, amt)));
        end
    }

    /// Les deux côtés d'une transition, pour `tr auto` (tempo, tonalité entendue, énergie, structure).
    fn mix_side(&self, d: usize) -> Option<crate::pilot::Side<'_>> {
        let m = self.media[d].as_ref().filter(|m| !m.loading)?;
        let energy = self.library.iter().find(|e| e.path == m.path).and_then(|e| e.energy()).or(m.meta.energy).unwrap_or(3.0);
        Some(crate::pilot::Side { bpm: m.meta.bpm, key: self.deck_key(d), energy, beats: m.meta.beat_at(m.secs), parts: m.parts.as_deref() })
    }

    /// Transitions toutes prêtes, sur la prochaine mesure (voir `TRANSITIONS`), ou `auto` : la mieux
    /// adaptée aux deux morceaux. `decks` : (de, vers) ; sinon du morceau qui mène vers l'autre deck prêt.
    /// `bars` : durée (transitions longues).
    pub fn transition(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) -> bool {
        let Some(kind) = transition_kind(kind) else {
            say(format!("  transition inconnue '{kind}' — {}{}", TRANSITIONS.join(", "), lang::did_you_mean(kind, TRANSITIONS)));
            return false;
        };
        let from = decks.0.or_else(|| self.mix_target(shared).map(|(d, _)| d));
        let Some(from) = from else {
            say("  transition : rien ne joue");
            return false;
        };
        let Some(to) = decks.1.or_else(|| self.other_deck(from, shared)) else {
            say("  transition : charge d'abord le morceau suivant sur un autre deck");
            return false;
        };
        if kind == "auto" {
            let (Some(o), Some(i)) = (self.mix_side(from), self.mix_side(to)) else {
                say("  transition : il faut un morceau sur chacun des deux decks");
                return false;
            };
            let (k, b, why) = crate::pilot::choose(&o, &i);
            // Le choix par défaut (rien de particulier entre les deux morceaux) : ton style d'abord.
            let (k, b, why) = match (k, self.style_pick(shared, from, to)) {
                ("basses", Some((s, sb, pct))) => (s, sb, format!("{why} ; ton style : {s} ({pct} % de tes transitions)")),
                _ => (k, b, why),
            };
            // Deux morceaux séparés : on passe la main couche par couche plutôt que par les seules basses.
            let (k, why) = if k == "basses" && shared.deck(from).stems.is_some() && shared.deck(to).stems.is_some() { ("stems", format!("{why} ; les deux ont leurs stems : couche par couche")) } else { (k, why) };
            say(format!("  auto → {} : {why}", transition_label(k, b as f64)));
            return self.transition(k, (Some(from), Some(to)), Some(bars.unwrap_or(b)), shared);
        }
        if kind == "fondu" {
            return self.mix(from, to, bars.unwrap_or(self.mix_bars), shared);
        }
        let (fl, tl) = (deck_letter(from), deck_letter(to));
        if from == to || self.track(to).is_none() || self.track(from).is_none() {
            say("  transition : il faut un morceau sur chacun des deux decks");
            return false;
        }
        if !shared.deck(from).playing {
            say(format!("  transition : {fl} ne joue pas"));
            return false;
        }
        if kind == "stems" && shared.deck(to).stems.is_none() {
            say(format!("  transition par stems : {tl} n'a pas encore ses stems (`stems {}`, ou `tr basses`)", tl.to_ascii_lowercase()));
            return false;
        }
        if self.mixing.is_some() {
            say("  transition : une autre est déjà en cours (`mix cancel` pour l'arrêter)");
            return false;
        }
        let default = match kind {
            "filtre" | "reverb" | "boucle" => 4.0,
            "basses" | "stems" => 8.0,
            "pont" => 16.0,
            "jet" | "hachage" => 2.0,
            _ => 1.0,
        };
        let bars = bars.unwrap_or(default).clamp(1.0, 64.0) as f64;
        let mb = shared.pos_now() * 4.0;
        let mut b0 = (mb / 4.0).ceil() * 4.0;
        if b0 - mb < 1.5 {
            b0 += 4.0;
        }
        if !shared.deck(to).sync {
            self.deck_cmd(to, DeckOp::Sync(true));
        }
        let slot = match kind {
            "reverb" => Some(1),
            "jet" => Some(3),
            _ => None,
        };
        self.mix_fx = matches!(kind, "filtre" | "reverb" | "jet" | "boucle" | "roll" | "drop" | "hachage").then(|| (from, self.strips[from].filter, slot.unwrap_or(1), self.mfx[slot.unwrap_or(1)]));
        self.set_deck_eq(to, 0, 1.0);
        let vol = self.strips[from].vol;
        let len = bars * 4.0;
        let mut note = String::new();
        let end = match kind {
            // Le morceau entre d'un coup sur le « 1 », l'autre s'arrête.
            "coupure" => {
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, 0.0);
                self.timed(b0, Timed::Deck(from, DeckOp::Pause));
                b0
            }
            // L'écho prend le dernier temps, puis sa traîne passe sur le morceau qui entre.
            "echo" => {
                self.echo[from] = 0.0;
                self.timed(b0 - 1.0, Timed::Deck(from, DeckOp::EchoOut));
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, 0.0);
                b0
            }
            // Une mesure de freinage (ou de spinback), puis le suivant tombe sur le « 1 ».
            "frein" | "spinback" => {
                let op = if kind == "frein" { DeckOp::Brake(4.0) } else { DeckOp::Spinback(2.0) };
                self.timed(b0, Timed::Deck(from, op));
                self.plan_start(to, b0 + 4.0, shared);
                self.plan_fade(from, to, b0 + 4.0, 0.0);
                b0 + 4.0
            }
            // Le sortant monte en passe-haut pendant le fondu ; les basses s'échangent à mi-chemin.
            "filtre" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, bars);
                let steps = (len as usize).clamp(1, 32);
                for k in 1..=steps {
                    let x = 0.85 * k as f32 / steps as f32;
                    self.timed_filter(b0 + len * k as f64 / steps as f64, from, x);
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // La reverb du master monte sur le sortant, qui s'éclaircit ; le suivant entre sur le « 1 »,
            // la reverb s'arrête avec lui (sa traîne s'éteint seule).
            "reverb" => {
                let end = self.plan_master_rise(1, from, b0, bars, 0.6);
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Jet : le flanger du master balaie le sortant, le suivant tombe sur le « 1 ».
            "jet" => {
                let end = self.plan_master_rise(3, from, b0, bars, 0.0);
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Échange des basses : le suivant entre plein, sans basses, sur une mesure ; les deux jouent
            // ensemble ; sur le « 1 » de la mi-temps, les basses passent d'un coup ; le sortant s'efface.
            "basses" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                let half = (bars / 2.0).max(1.0).round();
                self.plan_blend(from, to, b0, 1.0, 0.0, 0.5);
                self.plan_bass_swap(from, to, b0 + half * 4.0);
                self.plan_blend(from, to, b0 + half * 4.0, (bars - half).max(1.0), 0.5, 1.0);
                let end = b0 + half * 4.0 + (bars - half).max(1.0) * 4.0;
                self.plan_release(from, to, end, vol);
                note = format!(", basses échangées à la mesure {}", ((b0 + half * 4.0) / 4.0) as i64 + 1);
                end
            }
            // Sortie en boucle : le sortant se fige sur une mesure qui raccourcit (1 → ½ → ¼),
            // s'éclaircit et s'efface pendant que le suivant entre.
            "boucle" => {
                self.set_deck_eq(to, 0, 0.0);
                self.timed(b0, Timed::Deck(from, DeckOp::Loop(4.0)));
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                self.timed(b0 + len * 0.5, Timed::Deck(from, DeckOp::LoopScale(0.5)));
                if len >= 8.0 {
                    self.timed(b0 + len * 0.75, Timed::Deck(from, DeckOp::LoopScale(0.5)));
                }
                for k in 1..=4 {
                    self.timed_filter(b0 + len * k as f64 / 4.0 - 0.01, from, 0.2 * k as f32);
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // Roll qui s'accélère sur la dernière mesure (1 → ½ → ¼ → ⅛ de temps), puis le suivant claque sur le « 1 ».
            "roll" => {
                for (k, beats) in [1.0, 0.5, 0.25, 0.125].iter().enumerate() {
                    self.timed(b0 + k as f64, Timed::Deck(from, DeckOp::Roll(*beats)));
                    self.timed_filter(b0 + k as f64, from, 0.15 * (k + 1) as f32);
                }
                let end = b0 + 4.0;
                self.timed(end, Timed::Deck(from, DeckOp::Roll(0.0)));
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Montée d'une mesure (passe-haut et écho qui grimpent), puis le suivant entre directement dans son drop.
            "drop" => {
                let entry = self.media[to].as_ref().and_then(|m| {
                    let p = m.parts.as_deref()?;
                    let s = p.sections.iter().find(|s| s.part == crate::structure::Part::Drop).or_else(|| p.sections.iter().find(|s| s.part == crate::structure::Part::Main))?;
                    Some((m.meta.secs_at(s.bar as f64 * 4.0).max(0.0), s.bar))
                });
                match entry {
                    Some((secs, bar)) if !shared.deck(to).playing => {
                        self.deck_cmd(to, DeckOp::Cue { secs, play: false });
                        note = format!(", il entre à sa mesure {}", bar + 1);
                    }
                    _ => note = " (pas de drop repéré : il entre où il est)".into(),
                }
                for k in 0..4 {
                    self.timed_filter(b0 + k as f64, from, 0.2 * (k + 1) as f32);
                    self.timed(b0 + k as f64, Timed::Deck(from, DeckOp::Echo { send: 0.15 * (k + 1) as f32, fb: 0.5, beats: 0.5 }));
                }
                let end = b0 + 4.0;
                self.timed(end, Timed::Deck(from, DeckOp::Echo { send: self.echo[from], fb: 0.45, beats: self.echo_beats[from] }));
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Hachage : un gate en croches de plus en plus marqué sur le sortant pendant que le suivant monte.
            "hachage" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                let steps = (bars as usize).clamp(1, 16);
                for k in 0..steps {
                    let amt = 0.5 + 0.5 * (k + 1) as f32 / steps as f32;
                    self.timed(b0 + 4.0 * k as f64, Timed::Deck(from, DeckOp::Fx { kind: 1, beats: 0.5, amt }));
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // Passage par stems : le suivant entre par sa batterie ; au quart, les basses changent de
            // deck ; à la moitié, sa mélodie entre et la batterie du sortant se tait ; aux trois quarts,
            // sa voix prend la place de celle du sortant, qui finit de s'effacer.
            "stems" => {
                let out_stems = shared.deck(from).stems.is_some();
                for (k, g) in [0.0, 1.0, 0.0, 0.0].into_iter().enumerate() {
                    self.deck_cmd(to, DeckOp::Stem(k, g));
                }
                self.plan_start(to, b0, shared);
                let q = (bars / 4.0).max(0.25).round().max(1.0) * 4.0;
                let q = if q * 4.0 > len { (len / 4.0).max(1.0) } else { q };
                self.plan_blend(from, to, b0, 1.0, 0.0, 0.5);
                self.timed(b0 + q, Timed::Deck(to, DeckOp::Stem(2, 1.0)));
                self.timed(b0 + q, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
                self.planned.push((b0 + q, Planned::Eq(from, 0, 0.0)));
                self.timed(b0 + 2.0 * q, Timed::Deck(to, DeckOp::Stem(3, 1.0)));
                if out_stems {
                    self.timed(b0 + 2.0 * q, Timed::Deck(from, DeckOp::Stem(1, 0.0)));
                }
                self.timed(b0 + 3.0 * q, Timed::Deck(to, DeckOp::Stem(0, 1.0)));
                if out_stems {
                    self.timed(b0 + 3.0 * q, Timed::Deck(from, DeckOp::Stem(0, 0.0)));
                    self.timed(b0 + 3.0 * q, Timed::Deck(from, DeckOp::Stem(3, 0.0)));
                }
                let end = b0 + len;
                self.plan_blend(from, to, (end - 4.0).max(b0 + 3.0 * q), 1.0, 0.5, 1.0);
                self.plan_release(from, to, end, vol);
                note = if out_stems { ", couche par couche".into() } else { format!(", couche par couche ({fl} sans stems : ses basses puis son volume)") };
                end
            }
            // Pont de tempo : fondu avec basses échangées, pendant que le tempo glisse vers celui du suivant.
            _ => {
                let target = self.media[to].as_ref().map_or(shared.bpm(), |m| m.meta.bpm as f32);
                for d in [from, to] {
                    if !shared.deck(d).keylock {
                        self.deck_cmd(d, DeckOp::Keylock(true));
                    }
                }
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                self.timed(b0, Timed::BpmRamp { bpm: target, bars: bars as f32 });
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                note = format!(", tempo {:.1} → {target:.1} bpm (keylock)", shared.bpm());
                b0 + len
            }
        };
        self.mixing = Some((from, to, b0, end));
        say(format!("  ⇄ transition {} {fl} → {tl} : à la mesure {}{note}", transition_label(kind, bars), (b0 / 4.0) as i64 + 1));
        true
    }


    /// Tempo réglé depuis le chiffre de la fenêtre. Pour le maître (`None`) ou un deck synchronisé,
    /// c'est le tempo de la soirée qui change (calé sur ce que joue ce deck) ; pour un deck libre,
    /// son pitch. Rien n'est écrit au journal : on glisse, ça suit.
    pub fn set_tempo(&mut self, d: Option<usize>, bpm: f32, shared: &Shared) {
        if !bpm.is_finite() || bpm <= 0.0 {
            return;
        }
        // Un deck meneur joué au pitch entraîne le tempo de la soirée : c'est lui qu'on règle.
        if d.is_none()
            && let Some(l) = (0..DECKS).find(|&k| { let v = shared.deck(k); v.leader && v.playing && !v.sync && v.player })
        {
            return self.set_tempo(Some(l), bpm, shared);
        }
        let master = shared.bpm();
        let target = match d {
            Some(d) if !shared.deck(d).sync => {
                let Some(orig) = self.track(d).map(|t| t.meta.bpm).filter(|b| *b > 0.0) else { return };
                let p = (bpm as f64 / orig - 1.0).clamp(-0.5, 0.5);
                self.deck_cmd(d, DeckOp::Pitch(p));
                return;
            }
            // Un morceau à 70 calé sur 140 joue à la moitié : on garde ce rapport.
            Some(d) => {
                let now = shared.deck(d).bpm;
                if now > 0.0 { master * bpm / now } else { bpm }
            }
            None => bpm,
        };
        if self.external {
            return;
        }
        let _ = self.tx.send(Cmd::Bpm { bpm: target.clamp(20.0, 400.0), bars: 0.0 });
    }


    // ─── Répétition d'une transition ────────────────────────────────────────

    /// Rejoue `f` à blanc : ce qu'elle envoie au moteur est gardé (rien ne joue), ce qu'elle dit
    /// aussi, et la console revient exactement comme avant. Rend son résultat, les commandes, les messages.
    fn dry_run<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<Cmd>, Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let real = std::mem::replace(&mut self.tx, Tx::new(tx));
        let saved = (self.strips, self.xf, self.eq, self.filter, self.mfx, self.echo, self.echo_beats, self.mixing, self.mix_fx, self.jump_tempo, self.keylock, self.semis, self.bridge);
        let (planned, waiting) = (self.planned.clone(), self.after_stems.len());
        HEARD.with(|h| *h.borrow_mut() = Some(Vec::new()));
        let r = f(self);
        let heard = HEARD.with(|h| h.borrow_mut().take()).unwrap_or_default();
        self.tx = real;
        (self.strips, self.xf, self.eq, self.filter, self.mfx, self.echo, self.echo_beats, self.mixing, self.mix_fx, self.jump_tempo, self.keylock, self.semis, self.bridge) = saved;
        self.planned = planned;
        self.after_stems.truncate(waiting);
        (r, rx.try_iter().collect(), heard)
    }

    /// Le script `.mix` d'une répétition : l'état d'ici (decks, console), puis la transition telle
    /// qu'elle partirait maintenant, jusqu'à deux mesures après sa fin. Rend le script et sa durée.
    pub fn rehearse_script(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) -> Option<(String, f64)> {
        if self.mixing.is_some() {
            say("  essai : une transition est déjà en cours — l'essai se fait avant");
            return None;
        }
        let snap = self.script_snapshot(shared);
        let ((ok, mixing), cmds, heard) = self.dry_run(|c| {
            let ok = c.transition(kind, decks, bars, shared);
            (ok, c.mixing)
        });
        for h in heard {
            say(format!("  🎧 essai · {}", h.trim_start()));
        }
        if !ok {
            return None;
        }
        let now = shared.pos_now() * 4.0;
        let end = mixing.map_or(now + 16.0, |m| m.3);
        let secs = ((end + 8.0 - now) * 60.0 / f64::from(shared.bpm().max(20.0))).clamp(4.0, 120.0);
        let mut j = crate::mixcode::Journal::new(PathBuf::new());
        for l in snap {
            j.push_at_start(l);
        }
        for c in &cmds {
            if let Some(l) = crate::mixcode::cmd_text(c) {
                j.push_at_start(l);
            }
        }
        let head = "// Répétition d'une transition par Platine : l'état de la console au moment de l'essai,\n\
                    // puis la transition. `script rendu` le rejoue ; corrige une ligne pour essayer autre chose.\n\n";
        let mut text = j.text(head, false);
        text.push_str(&format!("{:<10}fin\n", crate::mixcode::time_text(secs)));
        Some((text, secs))
    }

    /// `essai fondu b 16` : la transition, rendue hors-ligne depuis l'état d'ici, jouée dans le
    /// casque (la salle n'entend rien) ; sans casque, écrite en WAV. Rien ne change sur la console.
    pub fn rehearse(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) {
        if self.rehearse_busy.load(Ordering::SeqCst) {
            say("  essai : un rendu est déjà en cours");
            return;
        }
        let Some((src, secs)) = self.rehearse_script(kind, decks, bars, shared) else { return };
        let dir = media::data_dir().join("repetitions");
        let (mix, wav) = (dir.join("essai.mix"), dir.join("essai.wav"));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&mix, &src)) {
            say(format!("  ✗ essai : {} : {e}", mix.display()));
            return;
        }
        self.last_script = Some(mix);
        let sr = self.sr.round() as u32;
        let tx = self.tx.inner.clone();
        let headphones = self.cue_name.is_some();
        let busy = self.rehearse_busy.clone();
        busy.store(true, Ordering::SeqCst);
        say(format!("  🎧 essai : rendu de {} de transition…", clock(secs)));
        thread::spawn(move || {
            let r = crate::mixcode::render(&src, &wav, sr, |_| {});
            busy.store(false, Ordering::SeqCst);
            let r = match r {
                Ok(r) => r,
                Err(e) => return say(format!("  ✗ essai : {e}")),
            };
            for m in r.missing {
                say(format!("    ⚠ essai : {m}"));
            }
            if !headphones {
                return say(format!("  🎧 essai rendu (pas de casque branché : `casque <sortie>`) → {}", wav.display()));
            }
            match read_wav(&wav) {
                Ok(a) => {
                    let _ = tx.send(Cmd::Rehearse(Some(Arc::new(a))));
                    say(format!("  🎧 essai dans le casque ({}, la salle n'entend rien) — `essai stop` l'arrête, `script rendu` le refait après correction", clock(r.secs)));
                }
                Err(e) => say(format!("  ✗ essai : {e}")),
            }
        });
    }

    /// Arrête la répétition dans le casque.
    pub fn rehearse_stop(&mut self) {
        let _ = self.tx.send(Cmd::Rehearse(None));
        say("  🎧 essai arrêté : le casque retrouve la pré-écoute");
    }

    pub fn mix_cancel(&mut self) {
        let _ = self.tx.send(Cmd::AtClear);
        self.planned.clear();
        if let Some((d, filter, slot, (on, amt, beats))) = self.mix_fx.take() {
            self.set_deck_filter(d, filter);
            self.mfx[slot] = (on, amt, beats);
            let _ = self.tx.send(Cmd::MasterFx { slot, on, amt, beats });
            // Boucle, roll, gate ou écho (réglage d'avant) laissés par la transition : le sortant repart normalement.
            for op in [DeckOp::Loop(0.0), DeckOp::Roll(0.0), DeckOp::Fx { kind: 0, beats: 0.5, amt: 0.0 }] {
                self.deck_cmd(d, op);
            }
            self.deck_cmd(d, DeckOp::Echo { send: self.echo[d], fb: 0.45, beats: self.echo_beats[d] });
        }
        if let Some(r) = self.bridge.take() {
            self.set_vol(r.a, r.va);
            self.set_vol(r.b, r.vb);
            say(format!("  pont codé annulé : le code continue sur {} (`eject {}` pour l'arrêter)", deck_letter(r.c), deck_letter(r.c).to_ascii_lowercase()));
        }
        if let Some((from, to, ..)) = self.mixing.take() {
            // On laisse les deux decks entendus, basses rétablies.
            self.set_deck_eq(from, 0, 1.0);
            self.set_deck_eq(to, 0, 1.0);
            for (d, k) in [from, to].into_iter().flat_map(|d| (0..4).map(move |k| (d, k))) {
                self.deck_cmd(d, DeckOp::Stem(k, 1.0));
            }
            say(format!("  mix annulé : {} et {} jouent tous les deux (crossfader et volumes à reprendre à la main)", deck_letter(from), deck_letter(to)));
        }
    }

    /// Fait suivre à la console affichée ce que le moteur a fait (et la fin des transitions).
    fn mix_tick(&mut self, shared: &Shared) {
        let now = shared.pos_now() * 4.0;
        let mut due = Vec::new();
        self.planned.retain(|(at, p)| {
            if now >= *at {
                due.push(*p);
                false
            } else {
                true
            }
        });
        for p in due {
            match p {
                Planned::Eq(d, b, g) => self.strips[d].eq[b] = g,
                Planned::Vol(d, v) => self.strips[d].vol = v,
                Planned::Xf(x) => self.xf = x,
                Planned::Filter(d, x) => self.strips[d].filter = x,
                Planned::Mfx(s, on, amt) => {
                    self.mfx[s].0 = on;
                    self.mfx[s].1 = amt;
                }
            }
        }
        if let Some((_, to, _, end)) = self.mixing
            && now >= end + 1.0
        {
            self.mix_fx = None;
            self.mixing = None;
            if let Some(r) = self.bridge.take() {
                // Le pont a fini son travail : son deck se libère et retrouve sa tranche.
                if self.decks[r.c].is_some() {
                    self.eject(r.c);
                }
                self.set_vol(r.c, r.keep.0);
                self.set_assign(r.c, r.keep.1);
            }
            say(format!("  ✓ transition finie : {} joue", deck_letter(to)));
        }
    }

    /// Automix : prépare le morceau suivant sur l'autre deck, et lance la transition à temps.
    fn automix_tick(&mut self, shared: &Shared) {
        if self.pilot.is_some() {
            return;
        }
        let Some(list) = self.automix.clone() else { return };
        if self.mixing.is_some() {
            return;
        }
        let Some((cur, _)) = self.mix_target(shared) else { return };
        let next = if cur == 0 { 1 } else { 0 };
        let ready = match &self.media[next] {
            None => false,
            Some(m) if m.loading => return,
            // Un morceau déjà passé ce soir sur l'autre deck : on le remplace.
            Some(m) => !(self.tracklist.contains(&m.path) && !shared.deck(next).playing),
        };
        if !ready {
            let skip = |p: &Path| self.tracklist.contains(p) || self.media.iter().flatten().any(|m| m.path == p);
            // Sans liste : la file d'attente passe avant les suggestions.
            let queued = if list.is_none() {
                while self.queue.first().is_some_and(|p| !p.is_file() || skip(p)) {
                    self.queue.remove(0);
                }
                self.queue.first().cloned()
            } else {
                None
            };
            let from_queue = queued.is_some();
            let pick = match &list {
                _ if from_queue => queued,
                Some(name) => self.find_crate(name).and_then(|c| c.paths.iter().find(|p| !skip(p) && p.is_file()).cloned()),
                None => self.browse("", crate::library::Sort::Suggest, shared).into_iter().map(|i| self.library[i].path.clone()).find(|p| !skip(p)),
            };
            match pick {
                Some(p) => {
                    if let Err(e) = self.load(next, &p) {
                        say(format!("  ✗ automix : {e}"));
                        self.automix = None;
                    } else if from_queue && self.queue.contains(&p) {
                        self.queue.retain(|q| *q != p);
                        self.queue_save();
                    }
                }
                None => {
                    say("  automix : plus rien à jouer (tout est passé) — automix coupé");
                    self.automix = None;
                }
            }
            return;
        }
        if shared.deck(next).playing {
            return;
        }
        let (Some(m), v) = (self.track(cur), shared.deck(cur)) else { return };
        if v.looping {
            return;
        }
        if let Some((bars, why)) = automix_plan(m, v.secs, self.mix_bars, self.media[next].as_ref().and_then(|n| n.parts.as_deref()))
            && self.mix(cur, next, bars, shared)
        {
            say(format!("  automix : {why}"));
        }
    }

    pub fn set_automix(&mut self, on: Option<Option<String>>, shared: &Shared) {
        if let Some(Some(name)) = &on
            && self.find_crate(name).is_none()
        {
            say(format!("  liste « {name} » introuvable (`list` les montre)"));
            return;
        }
        self.automix = on;
        match &self.automix {
            None => say("  automix coupé"),
            Some(l) => {
                let from = l.as_ref().map(|n| format!("la liste « {n} »")).unwrap_or_else(|| "les suggestions".into());
                say(format!(
                    "  automix : je prépare le suivant ({from}) sur l'autre deck et j'enchaîne sur {} mesures — `automix off` pour reprendre la main",
                    self.mix_bars
                ));
                if self.mix_target(shared).is_none() {
                    say("  (lance un morceau : l'automix part de lui)");
                }
            }
        }
    }

    // ─── Enregistrer et diffuser ────────────────────────────────────────────

    /// `rec on [fichier.wav]` : enregistre ce qui sort, avec les chapitres (.cue, .txt) à côté.
    pub fn rec_start(&mut self, file: Option<PathBuf>, shared: &Shared) -> Result<(), String> {
        if let Some(r) = &self.rec {
            return Err(format!("déjà en train d'enregistrer : {}", r.file.display()));
        }
        let Some(tx) = self.rec_tx.clone() else { return Err("enregistreur indisponible".into()) };
        let file = file.unwrap_or_else(|| {
            let (y, mo, d, h, mi, _) = crate::session::local_now();
            rec_dir().join(format!("Set {y:04}-{mo:02}-{d:02} {h:02}h{mi:02}.wav"))
        });
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("dossier {} : {e}", dir.display()))?;
        }
        let sr = shared.sr.load(Ordering::Relaxed).max(8000);
        let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let w = hound::WavWriter::create(&file, spec).map_err(|e| format!("enregistrement impossible : {e}"))?;
        let _ = tx.send(RecMsg::Start(w));
        shared.recording.store(true, Ordering::Relaxed);
        // Le morceau qui joue déjà ouvre le premier chapitre.
        let marks = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref()).map(|m| (0.0, m.name.clone(), m.path.clone())).into_iter().collect();
        let r = Recording { file, started: Instant::now(), marks };
        let _ = r.write_chapters();
        say(format!("  ● enregistrement : {} (chapitres .cue et .txt à côté) — `rec off` pour arrêter", r.file.display()));
        // Le mix s'écrit aussi en code, à côté : il se rejoue et se corrige après la soirée.
        if self.tx.journal.lock().unwrap().is_none() {
            match self.script_start(Some(r.file.with_extension("mix")), shared) {
                Ok(f) => say(format!("  ● et en code : {} (`script rendu` le rejoue après)", f.display())),
                Err(e) => say(format!("  ⚠ mix en code : {e}")),
            }
        }
        self.rec = Some(r);
        Ok(())
    }

    pub fn rec_stop(&mut self, shared: &Shared) {
        let Some(r) = self.rec.take() else {
            say("  pas d'enregistrement en cours (`rec on`)");
            return;
        };
        shared.recording.store(false, Ordering::Relaxed);
        if let Some(tx) = &self.rec_tx {
            let _ = tx.send(RecMsg::Stop);
        }
        if self.tx.journal.lock().unwrap().as_ref().is_some_and(|j| j.file == r.file.with_extension("mix")) {
            self.script_stop();
        }
        let _ = r.write_chapters();
        say(format!("  ■ enregistrement arrêté : {} ({}, {} chapitre(s))", r.file.display(), clock(r.started.elapsed().as_secs_f64()), r.marks.len()));
        self.last_rec = Some(r.file.clone());
        // Le mix publiable se prépare tout seul (le WAV d'origine reste intact).
        if self.publish_auto && r.started.elapsed() > Duration::from_secs(20) {
            let marks = r.marks.iter().map(|(at, name, _)| (*at, name.clone())).collect();
            let wav = r.file.clone();
            // Laisse le temps à l'enregistreur de finir d'écrire le WAV.
            let me = self.me.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(600));
                if let Some(c) = me.upgrade() {
                    c.lock().unwrap().publish_mix(wav, marks, crate::publier::TARGET_LUFS);
                }
            });
        }
    }

    // ─── Le mix devient du code ─────────────────────────────────────────────

    /// `script on [fichier.mix]` : note chaque geste dans un script qui se rejoue (voir `mixcode`).
    /// Le script commence par l'état des decks : il se rejoue seul, même pris en cours de route.
    pub fn script_start(&mut self, file: Option<PathBuf>, shared: &Shared) -> Result<PathBuf, String> {
        if let Some(j) = self.tx.journal.lock().unwrap().as_ref() {
            return Err(format!("déjà en train d'écrire le mix : {}", j.file.display()));
        }
        let file = file.unwrap_or_else(|| {
            let (y, mo, d, h, mi, _) = crate::session::local_now();
            rec_dir().join(format!("Set {y:04}-{mo:02}-{d:02} {h:02}h{mi:02}.mix"))
        });
        self.script_head = self.script_header();
        let mut j = crate::mixcode::Journal::new(file.clone());
        for line in self.script_snapshot(shared) {
            j.push_at_start(line);
        }
        j.save(&self.script_head, false)?;
        *self.tx.journal.lock().unwrap() = Some(j);
        self.script_saved = Some(Instant::now());
        Ok(file)
    }

    /// L'état de la console et des decks, en gestes : ce qu'il faut pour repartir d'ici.
    fn script_snapshot(&self, shared: &Shared) -> Vec<String> {
        use crate::mixcode::op_text;
        let mut out = vec![format!("tempo {} 0", shared.bpm())];
        let on = |b: bool| if b { "on" } else { "off" };
        for d in 0..DECKS {
            let l = deck_letter(d).to_ascii_lowercase();
            if let Some(m) = self.media[d].as_ref().filter(|m| !m.loading) {
                let v = shared.deck(d);
                out.push(format!("charge {l} \"{}\"  gain {} keylock {}", m.path.display(), self.gain_for(&m.meta, d), on(self.keylock[d])));
                out.push(format!("{l} {}", op_text(&DeckOp::Sync(v.sync))));
                if !v.sync && m.meta.bpm > 0.0 && v.bpm > 0.0 {
                    out.push(format!("{l} {}", op_text(&DeckOp::Pitch(f64::from(v.bpm) / m.meta.bpm - 1.0))));
                }
                if self.semis[d] != 0 {
                    out.push(format!("{l} {}", op_text(&DeckOp::Transpose(self.semis[d]))));
                }
                if let Some(g) = v.stems {
                    out.push(format!("stems {l} on"));
                    for (k, x) in g.iter().enumerate().filter(|(_, x)| **x < 1.0) {
                        out.push(format!("{l} {}", op_text(&DeckOp::Stem(k, *x))));
                    }
                }
                out.push(format!("{l} {}", op_text(&DeckOp::Cue { secs: v.secs, play: v.playing })));
            }
            if let Some(f) = &self.decks[d] {
                out.push(format!("code {l} \"{}\"\n{}", f.path.display(), f.last_src.trim_end()));
            }
            let s = &self.strips[d];
            out.push(format!("{l} {}", op_text(&DeckOp::Vol(s.vol))));
            for (k, g) in s.eq.iter().enumerate() {
                out.push(format!("{l} {}", op_text(&DeckOp::Eq(k, *g))));
            }
            out.push(format!("{l} {}", op_text(&DeckOp::Filter(s.filter))));
            out.push(format!("{l} {}", op_text(&DeckOp::Assign(s.assign))));
        }
        let hash = |n: &str| format!("{:016x}", lang::name_hash(n));
        let mut mutes: Vec<&String> = self.mutes.iter().collect();
        mutes.sort();
        for n in mutes {
            out.push(format!("mute {} on", hash(n)));
        }
        let mut faders: Vec<(&String, &f32)> = self.faders.iter().collect();
        faders.sort_by(|a, b| a.0.cmp(b.0));
        for (n, g) in faders {
            out.push(format!("fader {} {g}", hash(n)));
        }
        if let Some(n) = &self.solo {
            out.push(format!("solo {}", hash(n)));
        }
        out.push(format!("xf {} 0", self.xf));
        for (k, g) in self.eq.iter().enumerate() {
            out.push(format!("eq {k} {g}"));
        }
        out.push(format!("filtre {}", self.filter));
        for (n, p) in self.pads.iter().enumerate() {
            if let Some(p) = p {
                out.push(format!("padsrc {n} {}", p.to_text()));
            }
        }
        out.push(format!("play {}", on(shared.running.load(Ordering::Relaxed))));
        // Après `play` : le départ remet l'horloge du maître à zéro, les gestes datés (`à …`) en dépendent.
        out.push(format!("position {}", shared.pos_now()));
        out
    }

    fn script_header(&self) -> String {
        let (y, mo, d, h, mi, _) = crate::session::local_now();
        format!(
            "// Mix Platine du {d:02}/{mo:02}/{y:04} à {h:02}h{mi:02} : un geste par ligne, à la milliseconde.\n\
             // Corrige, supprime ou ajoute des lignes, puis `script rendu` (ou `platine script <fichier>`)\n\
             // refait le mix en WAV 24 bits. Les lignes `|` sont la source d'un set .dj à cet instant.\n\n"
        )
    }

    /// `script off` : ferme le script et l'écrit.
    pub fn script_stop(&mut self) -> Option<PathBuf> {
        let j = self.tx.journal.lock().unwrap().take()?;
        self.script_saved = None;
        match j.save(&self.script_head, true) {
            Ok(()) => {
                let l = j.lines.len();
                say(format!("  ■ mix en code : {} ({l} geste(s), {}) — `script rendu` le rejoue en WAV studio", j.file.display(), clock(j.secs())));
                self.last_script = Some(j.file.clone());
                Some(j.file)
            }
            Err(e) => {
                say(format!("  ✗ mix en code : {e}"));
                None
            }
        }
    }

    /// Le script du mix : celui qui s'écrit (vrai), sinon le dernier fermé (ou la dernière répétition).
    pub fn script_file(&self) -> Option<(PathBuf, bool)> {
        match self.tx.journal.lock().ok()?.as_ref() {
            Some(j) => Some((j.file.clone(), true)),
            None => self.last_script.clone().map(|f| (f, false)),
        }
    }

    pub fn script_show(&self) {
        match self.tx.journal.lock().unwrap().as_ref() {
            Some(j) => {
                say(format!("  ● mix en code : {} — {} geste(s) depuis {}", j.file.display(), j.lines.len(), clock(j.secs())));
                for (t, l) in j.lines.iter().rev().take(8).collect::<Vec<_>>().into_iter().rev() {
                    say(format!("    {:<10}{}", crate::mixcode::time_text(*t), l.lines().next().unwrap_or("")));
                }
            }
            None => say(match &self.last_script {
                Some(f) => format!("  pas de mix en code en cours (`script on`) — dernier : {} (`script rendu`)", f.display()),
                None => "  pas de mix en code en cours : `script on [fichier.mix]` (démarre aussi avec `rec on`)".into(),
            }),
        }
    }

    /// `script rendu [fichier.mix]` : rejoue le script hors-ligne en WAV 24 bits, à côté.
    pub fn script_render(&self, file: Option<PathBuf>) {
        let Some(file) = file.or_else(|| self.last_script.clone()) else {
            say("  rien à rendre : `script rendu <fichier.mix>` (ou `script on`, puis `script off`)");
            return;
        };
        let src = match std::fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) => return say(format!("  ✗ {} : {e}", file.display())),
        };
        let out = file.with_extension("rendu.wav");
        let sr = self.sr.round() as u32;
        say(format!("  ◌ rendu de {} en cours (WAV 24 bits, {sr} Hz)…", file.display()));
        thread::spawn(move || {
            let mut last = 0;
            let r = crate::mixcode::render(&src, &out, sr, |p| {
                let pc = (p * 100.0) as u32;
                if pc >= last + 25 {
                    last = pc / 25 * 25;
                    say(format!("    rendu : {last} %"));
                }
            });
            match r {
                Ok(r) => {
                    say(format!("  ✓ mix rendu : {} ({}, crête {:.1} dB, {} geste(s))", out.display(), clock(r.secs), r.peak_db, r.steps));
                    for m in r.missing {
                        say(format!("    ⚠ {m}"));
                    }
                }
                Err(e) => say(format!("  ✗ rendu : {e}")),
            }
        });
    }

    /// Écrit le script en cours toutes les 20 s (rien ne se perd si Platine s'arrête).
    fn script_tick(&mut self) {
        if self.script_saved.is_some_and(|t| t.elapsed() > Duration::from_secs(20)) {
            self.script_saved = Some(Instant::now());
            if let Some(j) = self.tx.journal.lock().unwrap().as_ref() {
                let _ = j.save(&self.script_head, false);
            }
        }
    }

    /// La source d'un pad, pour le script du mix (le son lui-même ne s'écrit pas).
    fn note_pad(&self, n: usize) {
        if let Some(p) = &self.pads[n] {
            self.tx.note(format!("padsrc {n} {}", p.to_text()));
        }
    }
    /// Prépare un mix à publier en arrière-plan (voir `publier`) : FLAC au bon niveau, tracklist, .cue.
    pub fn publish_mix(&self, wav: PathBuf, chapters: Vec<(f64, String)>, target: f32) {
        say(format!("  ⇪ mix à publier : préparation de {} (niveau, silences, limiteur, FLAC)…", wav.display()));
        thread::spawn(move || {
            let step = |s: String| {
                if !s.ends_with(" %") || s == "50 %" {
                    say(format!("    {s}"));
                }
            };
            match crate::publier::publish(&wav, &chapters, target, &step) {
                Ok(p) => {
                    let mp3 = p.mp3.as_ref().map(|m| format!(" + {}", m.display())).unwrap_or_default();
                    say(format!(
                        "  ✓ mix prêt à publier : {}{mp3} ({}, {:.1} → {:.1} LUFS, {:.0} s de silence retirées, crêtes ≤ {:.0} dBFS{})",
                        p.file.display(),
                        clock(p.secs),
                        p.lufs_in,
                        p.lufs_out,
                        p.cut.0 + p.cut.1,
                        crate::publier::CEILING_DB,
                        if p.limited_db > 0.5 { format!(", limiteur jusqu'à {:.1} dB", p.limited_db) } else { String::new() }
                    ));
                    say(format!(
                        "    tracklist à coller (Mixcloud, SoundCloud, YouTube) : {} ({} morceau(x)) · .cue à côté",
                        p.file.with_extension("txt").display(),
                        p.chapters
                    ));
                }
                Err(e) => say(format!("  ✗ mix à publier : {e}")),
            }
        });
    }

    /// `publier [FICHIER.wav] [lufs -14]` : le dernier enregistrement (ou celui donné), chapitres
    /// relus dans son `.txt`.
    pub fn publish_cmd(&self, file: Option<PathBuf>, target: f32) {
        let Some(wav) = file.or_else(|| self.last_rec.clone()) else {
            say("  rien à publier : enregistre d'abord (`rec on` … `rec off`), ou `publier FICHIER.wav`");
            return;
        };
        if self.rec.as_ref().is_some_and(|r| r.file == wav) {
            say("  l'enregistrement tourne encore : `rec off` d'abord (le mix se prépare alors tout seul)");
            return;
        }
        if !wav.is_file() {
            say(format!("  ✗ introuvable : {}", wav.display()));
            return;
        }
        let chapters = std::fs::read_to_string(wav.with_extension("txt")).map(|t| crate::publier::parse_chapters(&t)).unwrap_or_default();
        self.publish_mix(wav, chapters, target);
    }

    pub fn rec_status(&self) {
        match &self.rec {
            Some(r) => say(format!("  ● enregistre depuis {} : {} — {} chapitre(s)", clock(r.started.elapsed().as_secs_f64()), r.file.display(), r.marks.len())),
            None => say(format!("  pas d'enregistrement — `rec on` (dans {}) ou `rec on fichier.wav`", rec_dir().display())),
        }
    }

    /// Un morceau vient d'être entendu 30 s : chapitre au moment où il a commencé à s'entendre.
    fn rec_mark(&mut self, d: usize, heard: f32) {
        let Some(r) = self.rec.as_mut() else { return };
        let Some(m) = self.media[d].as_ref() else { return };
        if r.marks.iter().any(|(_, _, p)| *p == m.path) {
            return;
        }
        let last = r.marks.last().map_or(0.0, |x| x.0 + 1.0);
        let at = (r.started.elapsed().as_secs_f64() - heard as f64).max(last);
        r.marks.push((at, m.name.clone(), m.path.clone()));
        if let Err(e) = r.write_chapters() {
            say(format!("  ! chapitres : {e}"));
        }
    }

    /// `now on` : page « en ce moment » (et le fichier en-cours.txt) ; `now lan` : visible du réseau local.
    pub fn now_start(&mut self, lan: bool, port: u16) {
        self.now = None; // ferme l'ancienne
        match crate::now::Server::start(lan, port) {
            Ok(s) => {
                let url = s.url();
                s.set(&self.now_state);
                self.now = Some(s);
                let file = media::data_dir().join("en-cours.txt");
                let _ = std::fs::write(&file, self.now_state.line());
                say(format!("  ◉ en ce moment : {url} (OBS : source navigateur, fond transparent) · {url}?ecran (écran de la salle)"));
                say(format!("    source texte d'OBS : {}", file.display()));
                if lan {
                    say("    visible de tout le réseau local (lecture seule) — `now on` pour revenir à ce PC seul");
                }
            }
            Err(e) => say(format!("  ✗ now : {e}")),
        }
    }

    /// Met à jour la page quand le morceau qu'on entend change.
    fn now_tick(&mut self, shared: &Shared) {
        if self.now.is_none() {
            return;
        }
        let cur = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref().filter(|m| !m.loading).map(|m| (m.name.clone(), shared.deck(d).bpm, m.meta.key.clone())));
        let (name, bpm, key) = cur.unwrap_or_default();
        let history: Vec<String> = self.tracklist.played.iter().rev().map(|p| p.name.clone()).filter(|n| *n != name).take(5).collect();
        let playlist = self.spotify_live.as_ref().map(|l| l.snapshot()).filter(|s| s.public).map(|s| s.url).unwrap_or_default();
        let st = crate::now::State { name, bpm: (bpm * 10.0).round() / 10.0, key: key.filter(|k| k != "?"), history, playlist };
        if st != self.now_state {
            if st.name != self.now_state.name {
                let _ = std::fs::write(media::data_dir().join("en-cours.txt"), st.line());
            }
            if let Some(s) = &self.now {
                s.set(&st);
            }
            self.now_state = st;
        }
    }

    // ─── Demandes du public ─────────────────────────────────────────────────

    /// `demandes on` : la page des demandes sur le réseau local, avec son QR code.
    pub fn crowd_start(&mut self, port: u16) {
        self.crowd = None;
        match crate::demandes::Server::start(true, port) {
            Ok(s) => {
                let url = s.url();
                let mut out = format!("  ✉ demandes du public : {url}");
                if let Some(q) = crate::demandes::qr(&url) {
                    for l in q.lines() {
                        out.push_str(&format!("\n  {l}"));
                    }
                }
                out.push_str("\n    les invités du même Wi-Fi scannent le QR code, proposent un morceau et votent (une demande par minute et par téléphone)");
                if crate::spotify::connected() {
                    s.set_search(Some(std::sync::Arc::new(crate::spotify::searcher())));
                    out.push_str("\n    recherche Spotify sur la page : les invités choisissent dans le catalogue (20 recherches par minute et par téléphone, 60 en tout)");
                }
                out.push_str("\n    réseau local seulement · le pare-feu Windows peut demander d'autoriser Platine · `demandes` : la liste · `demandes off` : fermer");
                say(out);
                self.crowd = Some(s);
            }
            Err(e) => say(format!("  ✗ demandes : {e}")),
        }
    }

    /// Nouvelles demandes et votes dans la console ; morceaux joués cochés sur la page.
    fn crowd_tick(&mut self, shared: &Shared) {
        let Some(srv) = &self.crowd else { return };
        let now = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref().filter(|m| !m.loading).map(|m| m.name.clone())).unwrap_or_default();
        let playlist = self.spotify_live.as_ref().map(|l| l.snapshot()).filter(|s| s.public).map(|s| s.url).unwrap_or_default();
        let Ok(mut b) = srv.board.lock() else { return };
        b.now = now;
        b.playlist = playlist;
        for n in std::mem::take(&mut b.news) {
            match n {
                crate::demandes::News::New(id) => {
                    let Some((text, track)) = b.get(id).map(|r| (r.text.clone(), r.track.clone())) else { continue };
                    // Choisi dans le catalogue Spotify : la correspondance des imports ; sinon les mots du texte.
                    let hit = match &track {
                        Some(t) => crate::spotify::best_match(t, &self.library).map(|(i, _)| i),
                        None => crate::demandes::find(&text, &self.library),
                    };
                    let found = hit.map(|i| self.library[i].path.clone());
                    let what = match &found {
                        Some(p) => format!("dans ta bibliothèque : {} · `demandes load b {id}`", p.file_stem().unwrap_or_default().to_string_lossy()),
                        None if self.library.is_empty() => "bibliothèque vide : `music <dossier>`".into(),
                        None => "pas dans ta bibliothèque".into(),
                    };
                    if let Some(r) = b.reqs.iter_mut().find(|r| r.id == id) {
                        r.found = found;
                    }
                    say(format!("  ✉ demande #{id} : « {text} » → {what}"));
                }
                crate::demandes::News::Votes(id, v) => {
                    if let Some(r) = b.get(id) {
                        say(format!("  ♥ {v} votes pour « {} » (#{id})", r.text));
                    }
                }
            }
        }
        for r in b.reqs.iter_mut().filter(|r| !r.played) {
            if r.found.as_ref().is_some_and(|p| self.tracklist.contains(p)) {
                r.played = true;
                say(format!("  ✓ demande #{} jouée : « {} » ({} vote(s))", r.id, r.text, r.votes));
            }
        }
    }

    /// `demandes` : la liste, les plus demandées d'abord.
    pub fn crowd_list(&self) {
        let Some(srv) = &self.crowd else {
            say("  demandes fermées : `demandes on` ouvre la page sur le réseau local");
            return;
        };
        let Ok(b) = srv.board.lock() else { return };
        let mut out = format!("  demandes ({}) — {}", b.reqs.len(), srv.url());
        if b.reqs.is_empty() {
            out.push_str("\n  aucune pour l'instant · `demandes qr` réaffiche le QR code");
        }
        for r in b.ranked() {
            let file = match (&r.found, r.played) {
                (_, true) => "  ✓ jouée".to_string(),
                (Some(p), _) => format!("  → {}", p.file_stem().unwrap_or_default().to_string_lossy()),
                (None, _) => "  (pas trouvée)".into(),
            };
            out.push_str(&format!("\n  #{:<3} ♥ {:<3} {}  {}{file}", r.id, r.votes, r.at, r.text));
        }
        if !b.reqs.is_empty() {
            out.push_str("\n  `demandes load b 3` charge la #3 · `demandes ok 3` : jouée · `demandes del 3` : retirée");
        }
        say(out);
    }

    /// Une action sur la demande #id (chargement, jouée, retirée).
    fn crowd_do(&mut self, id: &str, what: &str, deck: Option<usize>, shared: &Shared) {
        let Some(srv) = &self.crowd else {
            say("  demandes fermées : `demandes on`");
            return;
        };
        let board = srv.board.clone();
        let Ok(id) = id.trim_start_matches('#').parse::<u32>() else {
            say("  usage : demandes load b 3 | demandes ok 3 | demandes del 3");
            return;
        };
        let Ok(mut b) = board.lock() else { return };
        let Some(r) = b.get(id).cloned() else {
            say(format!("  pas de demande #{id} (`demandes` pour la liste)"));
            return;
        };
        match what {
            "load" => match (r.found, deck) {
                (Some(p), Some(d)) => {
                    drop(b);
                    if let Err(e) = self.load_checked(d, &p, shared, false) {
                        say(format!("  ✗ {e}"));
                    }
                }
                _ => say(format!("  « {} » n'est pas dans ta bibliothèque : `find` pour chercher autrement", r.text)),
            },
            "ok" => {
                if let Some(r) = b.reqs.iter_mut().find(|r| r.id == id) {
                    r.played = true;
                }
                say(format!("  ✓ demande #{id} marquée jouée"));
            }
            _ => {
                b.remove(id);
                say(format!("  demande #{id} retirée de la page"));
            }
        }
    }

    // ─── Spotify (titres seulement, en arrière-plan : le réseau ne bloque jamais l'interface) ───

    pub fn spotify_playlists(&self) {
        say("  Spotify : lecture de tes playlists…");
        thread::spawn(|| match crate::spotify::Session::open().and_then(|mut s| s.playlists()) {
            Ok(pls) => {
                for (i, p) in pls.iter().enumerate() {
                    say(format!("  {:>3}. {}  ({} morceaux)", i + 1, p.name, p.count));
                }
                say("  `spotify import 3` (ou un nom) en fait une liste Platine, associée à tes fichiers");
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }

    pub fn spotify_import(&self, which: &str) {
        if self.library.is_empty() {
            say("  bibliothèque vide : choisis d'abord ton dossier (`music D:\\Musique`)");
            return;
        }
        let (lib, which, me) = (self.library.clone(), which.to_string(), self.me.clone());
        say(format!("  Spotify : import de « {which} »…"));
        thread::spawn(move || {
            match crate::spotify::Session::open().and_then(|mut s| crate::spotify::import(&mut s, &which, &lib, &crate::library::Crate::dir())) {
                Ok(r) => {
                    for l in r.report() {
                        say(format!("  {l}"));
                    }
                    if let Some(c) = me.upgrade() {
                        let mut c = c.lock().unwrap();
                        c.reload_crates();
                        c.achats_refresh();
                    }
                }
                Err(e) => say(format!("  ✗ {e}")),
            }
        });
    }

    pub fn spotify_export(&self) {
        let played: Vec<(String, String)> = self.tracklist.played.iter().map(|p| crate::spotify::name_and_folder(&p.path, &p.name)).collect();
        if played.is_empty() {
            say("  rien de joué ce soir pour l'instant (un morceau compte après 30 s dans la salle)");
            return;
        }
        let stamp = self.tracklist.file.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let title = format!("Platine — {}", stamp.unwrap_or_else(crate::session::clock_now));
        say(format!("  Spotify : recherche de {} morceau(x)…", played.len()));
        thread::spawn(move || match crate::spotify::Session::open().and_then(|mut s| crate::spotify::export(&mut s, &played, &title)) {
            Ok(r) => {
                say(format!("  ✓ playlist privée « {title} » : {} morceau(x) — {}", r.added, r.url));
                for m in &r.missing {
                    say(format!("    ✗ pas trouvé : {m}"));
                }
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }

    /// `spotify live` : la playlist de la soirée, remplie à chaque morceau noté (et ceux déjà joués).
    pub fn spotify_live_start(&mut self, public: bool) {
        if !crate::spotify::connected() {
            say(format!("  ✗ {}", crate::spotify::NOT_CONNECTED));
            return;
        }
        if self.spotify_live.as_ref().is_some_and(|l| l.snapshot().error.is_none()) {
            self.spotify_live_status();
            return;
        }
        let (y, mo, d, ..) = crate::session::local_now();
        let title = format!("Platine — soirée du {d:02}/{mo:02}/{y}");
        let catch_up: Vec<(String, String)> = self.tracklist.played.iter().map(|p| crate::spotify::name_and_folder(&p.path, &p.name)).collect();
        let vis = if public { "publique : visible sur ton profil, le public peut l'ouvrir" } else { "privée : pour toi seul" };
        say(format!("  ♪ Spotify : création de la playlist de la soirée ({vis}) ; {} morceau(x) déjà joué(s) à rattraper…", catch_up.len()));
        self.spotify_live = Some(crate::spotify::LiveList::start(title, public, None, catch_up));
    }

    pub fn spotify_live_status(&self) {
        let Some(l) = &self.spotify_live else {
            say("  playlist de la soirée : pas lancée — `spotify live` (publique) ou `spotify live prive`");
            return;
        };
        let st = l.snapshot();
        if let Some(e) = &st.error {
            say(format!("  ✗ playlist de la soirée : {e} — `spotify live` pour réessayer"));
            return;
        }
        if st.url.is_empty() {
            say("  playlist de la soirée : création en cours…");
            return;
        }
        let mut out = format!("  ♪ playlist de la soirée ({}) : {} morceau(x) ajouté(s) — {}", if st.public { "publique" } else { "privée" }, st.added, st.url);
        if !st.missing.is_empty() {
            out.push_str(&format!("\n    introuvables sur Spotify : {}", st.missing.join(" · ")));
        }
        if st.public
            && let Some(q) = crate::demandes::qr(&st.url)
        {
            for l in q.lines() {
                out.push_str(&format!("\n  {l}"));
            }
        }
        say(out);
    }

    /// `spotify sync` : réimporte ce qui a changé (playlists modifiées, manquants peut-être retrouvés).
    pub fn spotify_sync(&self) {
        if self.library.is_empty() {
            say("  bibliothèque vide : choisis d'abord ton dossier (`music D:\\Musique`)");
            return;
        }
        let (lib, me) = (self.library.clone(), self.me.clone());
        say("  Spotify : synchronisation des listes importées…");
        thread::spawn(move || match crate::spotify::Session::open().and_then(|mut s| crate::spotify::sync(&mut s, &lib, &crate::library::Crate::dir())) {
            Ok(lines) => {
                for l in lines {
                    say(format!("  {l}"));
                }
                if let Some(c) = me.upgrade() {
                    let mut c = c.lock().unwrap();
                    c.reload_crates();
                    c.achats_refresh();
                }
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }

    /// Analyse en arrière-plan les morceaux de la bibliothèque pas encore (ou pas entièrement)
    /// analysés : tempo, tonalité, gain, énergie, ambiance. Un seul à la fois, pour laisser la main
    /// au son ; `analyse stop` l'arrête. `force` : tout refaire.
    pub fn analyse_library(&mut self, force: bool) {
        if self.analysing.load(Ordering::Relaxed) {
            say("  analyse déjà en cours (`analyse stop` pour l'arrêter)");
            return;
        }
        let todo: Vec<PathBuf> = self.library.iter().filter(|e| force || !e.meta.as_ref().is_some_and(media::Meta::is_complete)).map(|e| e.path.clone()).collect();
        if todo.is_empty() {
            if force {
                say("  bibliothèque vide");
            }
            return;
        }
        let Some(root) = self.music_root.clone() else { return };
        say(format!("  ⟳ analyse de {} morceau(x) en arrière-plan (tempo, tonalité, énergie, ambiance) — `analyse stop` pour l'arrêter", todo.len()));
        let (me, flag) = (self.me.clone(), self.analysing.clone());
        flag.store(true, Ordering::Relaxed);
        thread::spawn(move || {
            let (mut done, mut failed) = (0usize, 0usize);
            for (i, p) in todo.iter().enumerate() {
                if !flag.load(Ordering::Relaxed) {
                    say(format!("  analyse arrêtée : {done} morceau(x) faits, {} restant(s)", todo.len() - i));
                    return;
                }
                match media::prepare(p, force) {
                    Ok(_) => done += 1,
                    Err(_) => failed += 1,
                }
                let Some(c) = me.upgrade() else { return };
                let mut c = c.lock().unwrap();
                if c.music_root.as_ref() != Some(&root) {
                    return; // autre dossier choisi entre-temps
                }
                if let Some(e) = c.library.iter_mut().find(|e| e.path == *p) {
                    let note = e.note;
                    *e = crate::library::Entry::new(&root, p.clone());
                    e.note = note;
                }
                if (i + 1) % 25 == 0 {
                    say(format!("  ⟳ analyse : {} / {}", i + 1, todo.len()));
                }
            }
            flag.store(false, Ordering::Relaxed);
            let more = if failed > 0 { format!(" ({failed} illisible(s) ou sans tempo)") } else { String::new() };
            say(format!("  ✓ analyse finie : {done} morceau(x){more} — énergie, ambiance et style estimés (survole les barres d'énergie ; `find hypnotique`, `find techno`…)"));
        });
    }

    // ─── Stems ──────────────────────────────────────────────────────────────

    /// Ajoute des morceaux à la file de séparation (`front` : avant les autres) et la lance.
    /// Chaque morceau séparé est rattaché aux decks qui le portent. Rend le nombre ajouté.
    pub fn stems_want(&mut self, paths: Vec<PathBuf>, front: bool) -> usize {
        let busy = crate::stems::progress().map(|p| p.path);
        let added = {
            let mut q = self.stems_q.lock().unwrap();
            let fresh: Vec<PathBuf> = paths.into_iter().filter(|p| !q.waiting.contains(p) && busy.as_ref() != Some(p)).collect();
            let n = fresh.len();
            if front {
                for p in fresh.into_iter().rev() {
                    q.waiting.push_front(p);
                }
            } else {
                q.waiting.extend(fresh);
            }
            n
        };
        let me = self.me.clone();
        let tx = self.tx.clone();
        crate::stems::run(&self.stems_q, say, move |path, s| {
            let Some(ctl) = me.upgrade() else { return };
            let mut c = ctl.lock().unwrap();
            for d in 0..DECKS {
                if c.media[d].as_ref().is_some_and(|m| !m.loading && m.path == path) {
                    if let Some(snd) = c.sound[d].as_mut().filter(|x| x.path == path) {
                        snd.stems = Some(s.clone());
                    }
                    let _ = tx.send(Cmd::Stems { deck: d, stems: Some(s.clone()) });
                    let l = deck_letter(d).to_ascii_lowercase();
                    say(format!("  ✓ {} : stems en place — `stem {l} acapella`, `stem {l} instru`, `stem {l} voix off`, `tr stems`", deck_letter(d)));
                }
            }
        });
        added
    }

    /// `stems a` : sépare le morceau du deck, ou rattache ses stems déjà calculés.
    pub fn stems_deck(&mut self, d: usize, shared: &Shared) {
        let dl = deck_letter(d);
        let Some(m) = self.track(d) else {
            say(format!("  stems : pas de morceau sur {dl}"));
            return;
        };
        if shared.deck(d).stems.is_some() {
            say(format!("  {dl} : stems déjà en place — `stem {} acapella`, `stem {} voix off`…", dl.to_ascii_lowercase(), dl.to_ascii_lowercase()));
            return;
        }
        let (path, name, mins) = (m.path.clone(), m.name.clone(), (m.secs / 60.0).ceil().max(1.0));
        let cached = crate::stems::cached(&path);
        self.stems_want(vec![path], true);
        if cached {
            say(format!("  ⏳ {dl} : stems de « {name} » déjà calculés, chargement…"));
        } else if !crate::stems::installed() {
            say("  ⏳ stems : première séparation — Platine télécharge d'abord ONNX Runtime (Microsoft, 78 Mo) et le modèle HT-Demucs (210 Mo), une seule fois ; ensuite, de l'ordre d'une minute de calcul par minute de musique, en fond");
        } else {
            say(format!("  ⏳ {dl} : séparation de « {name} » en fond (≈ {mins:.0} min) — la musique continue"));
        }
    }

    /// `stems file` : prépare les stems des morceaux de la file d'attente.
    pub fn stems_prepare_queue(&mut self) {
        let todo: Vec<PathBuf> = self.queue.iter().filter(|p| !crate::stems::cached(p)).cloned().collect();
        if todo.is_empty() {
            say(if self.queue.is_empty() { "  stems : la file d'attente est vide" } else { "  stems : tous les morceaux de la file ont déjà leurs stems" });
            return;
        }
        let n = self.stems_want(todo, false);
        say(format!("  ⏳ stems : {n} morceau(x) de la file à séparer, l'un après l'autre en fond (`stems` pour suivre, `stems stop` pour arrêter)"));
    }

    pub fn stems_stop(&mut self) {
        self.after_stems.clear();
        let mut q = self.stems_q.lock().unwrap();
        let n = q.waiting.len();
        q.stop = true;
        q.waiting.clear();
        say(if crate::stems::progress().is_some() {
            format!("  stems : {n} en attente annulé(s) ; le morceau en cours finit sa séparation")
        } else {
            format!("  stems : {n} en attente annulé(s)")
        });
    }

    pub fn stems_show(&self, shared: &Shared) {
        let (bytes, n) = crate::stems::cache_size();
        say(format!(
            "  stems : {} — cache : {n} morceau(x), {:.1} Go ({})",
            if crate::stems::installed() { "séparateur installé" } else { "séparateur pas encore installé (téléchargé à la première séparation : 290 Mo)" },
            bytes as f64 / 1e9,
            crate::stems::dir().display()
        ));
        if let Some(p) = crate::stems::progress() {
            let name = p.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            say(format!("  en cours : « {name} » — {}{}", p.stage, p.frac.map(|f| format!(" {:.0} %", f * 100.0)).unwrap_or_default()));
        }
        let waiting = self.stems_q.lock().unwrap().waiting.len();
        if waiting > 0 {
            say(format!("  en attente : {waiting} morceau(x)"));
        }
        for d in 0..DECKS {
            if let (Some(m), Some(g)) = (self.track(d), shared.deck(d).stems) {
                say(format!("  {} « {} » : {}", deck_letter(d), m.name, stems_line(g)));
            }
        }
        say("  `stems a` sépare le morceau de A · `stems file` prépare la file d'attente · `stem a acapella|instru|tout` · `stem a voix off|on|solo|0.5` · `stems stop` · `stems vider`");
    }

    /// Règle les stems d'un deck (None : inchangé).
    pub fn set_stems(&mut self, d: usize, want: [Option<f32>; 4], shared: &Shared) {
        let Some(mut g) = shared.deck(d).stems else {
            let l = deck_letter(d).to_ascii_lowercase();
            say(format!("  pas de stems sur {} : `stems {l}` les calcule", deck_letter(d)));
            return;
        };
        for (k, w) in want.iter().enumerate() {
            if let Some(x) = w {
                g[k] = x.clamp(0.0, 1.0);
                self.deck_cmd(d, DeckOp::Stem(k, g[k]));
            }
        }
        say(format!("  {} : {}", deck_letter(d), stems_line(g)));
    }

    /// Un stem allumé / éteint (clic dans la fenêtre).
    pub fn toggle_stem(&mut self, d: usize, k: usize, shared: &Shared) {
        if let Some(g) = shared.deck(d).stems {
            let mut want = [None; 4];
            want[k] = Some(if g[k] > 0.5 { 0.0 } else { 1.0 });
            self.set_stems(d, want, shared);
        }
    }

    // ─── Remix : capture, mashup, du morceau au code ────────────────────────

    /// Le son décodé du morceau d'un deck (None : rien, ou pas fini de charger).
    pub fn sound(&self, d: usize) -> Option<&Sound> {
        let m = self.media[d].as_ref().filter(|m| !m.loading)?;
        self.sound[d].as_ref().filter(|s| s.path == m.path)
    }

    /// Lance les stems qui manquent (en tête de file) et garde l'action pour quand ils arrivent.
    /// Rend vrai si tout est déjà là.
    fn with_stems(&mut self, decks: &[usize], then: Then, shared: &Shared) -> bool {
        let missing: Vec<usize> = decks.iter().copied().filter(|&d| shared.deck(d).stems.is_none()).collect();
        if missing.is_empty() {
            return true;
        }
        let paths: Vec<PathBuf> = missing.iter().filter_map(|&d| self.media[d].as_ref().map(|m| m.path.clone())).collect();
        self.stems_want(paths, true);
        let need = decks.iter().filter_map(|&d| self.media[d].as_ref().map(|m| (d, m.path.clone()))).collect();
        self.after_stems.push(AfterStems { need, then });
        let who: Vec<String> = missing.iter().map(|d| deck_letter(*d).to_string()).collect();
        say(format!("  ⏳ stems de {} en préparation (`stems` pour l'avancée) : je m'y mets dès qu'ils sont prêts", who.join(" et ")));
        false
    }

    /// Relance ce qui attendait des stems, dès qu'ils sont rattachés (abandonné si le morceau a changé).
    fn after_stems_tick(&mut self, shared: &Shared) {
        if self.after_stems.is_empty() {
            return;
        }
        for w in std::mem::take(&mut self.after_stems) {
            if w.need.iter().any(|(d, p)| self.media[*d].as_ref().is_none_or(|m| m.path != *p)) {
                say("  ✗ action en attente des stems abandonnée : le morceau a changé");
                continue;
            }
            if w.need.iter().all(|(d, _)| shared.deck(*d).stems.is_some() && self.sound(*d).is_some_and(|s| s.stems.is_some())) {
                match w.then {
                    Then::Mashup { voc, a, b } => self.mashup_go(voc, a, b, shared),
                    Then::Transcribe { deck, start, bars } => self.transcribe_go(deck, start, bars, shared),
                    Then::Capture(c) => self.capture_go(c, shared),
                    Then::Bridge { a, b, bars } => self.bridge_go(a, b, bars, shared),
                }
            } else {
                self.after_stems.push(w);
            }
        }
    }

    /// `capture a 4 voix` : la phrase de 4 mesures en cours sur A (ici la voix seule), prise dans
    /// le fichier, tout de suite, vers un pad (boucle calée) ou dans le set .dj (`set`).
    pub fn capture(&mut self, d: usize, bars: u32, stem: Option<&str>, to: CaptureTo, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let gains = match stem {
            None => None,
            Some(w) => match crate::remix::gains_of(w) {
                Some(g) => Some(g),
                None => {
                    say(format!("  capture : « {w} » ? — voix, batterie, basse, melodie, acapella ou instru"));
                    return;
                }
            },
        };
        let bars = bars.clamp(1, 16);
        let start = crate::remix::phrase_start(&m.meta, shared.deck(d).secs, bars);
        let req = Capture { deck: d, start, bars, gains, to };
        if gains.is_some() && !self.with_stems(&[d], Then::Capture(req), shared) {
            return;
        }
        self.capture_go(req, shared);
    }

    fn capture_go(&mut self, r: Capture, shared: &Shared) {
        let dl = deck_letter(r.deck);
        let (Some(s), Some(m)) = (self.sound(r.deck), self.media[r.deck].as_ref()) else {
            say(format!("  capture : le morceau de {dl} n'est pas prêt"));
            return;
        };
        let g = r.gains.map(|g| g.0).or(shared.deck(r.deck).stems).unwrap_or([1.0; 4]);
        let (from, to) = (m.meta.secs_at(r.start), m.meta.secs_at(r.start + 4.0 * r.bars as f64));
        let buf = crate::remix::render(&s.audio, s.stems.as_deref(), g, from, to);
        let sr = s.audio.sr;
        if buf.len() < 2 * (sr as usize / 20) {
            say(format!("  ✗ capture : rien à prendre à cet endroit de « {} »", m.name));
            return;
        }
        let bar0 = (r.start / 4.0).round() as i64 + 1;
        let what = r.gains.map_or("boucle", |g| g.1);
        let label = format!("« {} », mesures {bar0} à {}{}", m.name, bar0 + r.bars as i64 - 1, r.gains.map(|g| format!(" ({})", g.1)).unwrap_or_default());
        match r.to {
            CaptureTo::Pad(n) => {
                let Some(pad) = n.or_else(|| self.pads.iter().position(Option::is_none)) else {
                    say(format!("  capture : les 8 pads sont pris — `capture {} {} pad 5` remplace le pad 5", dl.to_ascii_lowercase(), r.bars));
                    return;
                };
                let path = media::data_dir().join("pads").join(format!("capture {}.wav", pad + 1));
                if let Err(e) = write_wav(&path, &buf, sr) {
                    say(format!("  ⚠ pad {} : pas gardé sur le disque ({e}), mais jouable ce soir", pad + 1));
                } else {
                    self.pads[pad] = Some(crate::pads::Source::Loop { path, bars: r.bars });
                    crate::pads::save(&self.pads);
                    self.note_pad(pad);
                }
                let audio = Arc::new(media::Audio { data: buf, sr });
                let _ = self.tx.send(Cmd::PadLoad { n: pad, audio: Some(audio), bars: r.bars as f32 });
                say(format!("  ✓ pad {} : {label} — boucle calée sur le tempo : `pad {}` (Ctrl+F{}) la lance et l'arrête", pad + 1, pad + 1, pad + 1));
            }
            CaptureTo::Set => {
                let Some(k) = (0..DECKS).find(|&k| self.decks[k].is_some()) else {
                    say("  capture vers un set : aucun set .dj chargé (`load c monset.dj`) — sans `set`, elle va sur un pad");
                    return;
                };
                let (dir, file) = match self.decks[k].as_ref() {
                    Some(f) => (f.samples_dir.clone(), f.path.clone()),
                    None => return,
                };
                let src = std::fs::read_to_string(&file).unwrap_or_default();
                let tracks: Vec<String> = crate::steps::rows(&src).into_iter().map(|r| r.name).collect();
                let base = format!("{}{}", crate::library::fold(what), dl.to_ascii_lowercase());
                let name = crate::remix::sample_name(&base, &|n| dir.join(format!("{n}.wav")).exists() || tracks.iter().any(|t| t == n));
                if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| write_wav(&dir.join(format!("{name}.wav")), &buf, sr)) {
                    say(format!("  ✗ capture : {e}"));
                    return;
                }
                if let Some(f) = self.decks[k].as_mut() {
                    let (bank, warns) = SampleBank::load(&dir);
                    for w in warns {
                        say(format!("  ! sample ignoré : {w}"));
                    }
                    f.bank = Arc::new(bank);
                }
                let sep = if src.is_empty() || src.ends_with('\n') { "" } else { "\n" };
                let b = r.bars;
                let new = format!("{src}{sep}\n// capturé de {label}\n{name:<6} \"{name}\" slow {b} stretch {b} gain 0.8\n");
                match self.save_set_src(k, &new) {
                    Ok(()) => say(format!(
                        "  ✓ {label} → sample « {name} » du set {} (deck {}) : la piste `{name}` entre à la prochaine mesure — clic sur son nom dans ◉ DIRECT pour la couper",
                        file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                        deck_letter(k)
                    )),
                    Err(e) => say(format!("  ✗ capture : {e}")),
                }
            }
        }
    }

    /// `mashup a b` : la voix de A sur l'instru de B. Sans decks : les deux morceaux chargés, la
    /// voix venant de celui qui en a le plus. Les stems manquants sont lancés, le mashup suit.
    pub fn mashup(&mut self, voc: Option<usize>, base: Option<usize>, shared: &Shared) {
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|m| !m.loading);
        let a = voc.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&d| loaded(d)));
        let Some(a) = a else {
            say("  mashup : charge deux morceaux (un sur chaque deck)");
            return;
        };
        let b = base.or_else(|| self.other_deck(a, shared)).or_else(|| (0..DECKS).find(|&d| d != a && loaded(d)));
        let Some(b) = b.filter(|b| *b != a) else {
            say("  mashup : il faut un deuxième morceau sur un autre deck");
            return;
        };
        if self.track(a).is_none() || self.track(b).is_none() {
            return;
        }
        let voc = voc.map(|_| a);
        if self.with_stems(&[a, b], Then::Mashup { voc, a, b }, shared) {
            self.mashup_go(voc, a, b, shared);
        }
    }

    fn mashup_go(&mut self, voc: Option<usize>, a: usize, b: usize, shared: &Shared) {
        let share = |d: usize| self.sound(d).and_then(|s| Some(crate::remix::vocal_share(&s.audio, s.stems.as_deref()?))).unwrap_or(0.0);
        let (v, i) = match voc {
            Some(v) => (v, if v == a { b } else { a }),
            None if share(b) > share(a) => (b, a),
            None => (a, b),
        };
        let (vl, il) = (deck_letter(v), deck_letter(i));
        let name = |d: usize| self.media[d].as_ref().map(|m| m.name.clone()).unwrap_or_default();
        let (vn, inn) = (name(v), name(i));
        let mut notes = Vec::new();
        if share(v) < 0.02 {
            notes.push(format!("peu de voix dans « {vn} » : le mashup risque d'être creux"));
        }
        // Tempo : les deux sur le maître ; la voix garde sa hauteur.
        for d in [v, i] {
            if !shared.deck(d).sync {
                self.deck_cmd(d, DeckOp::Sync(true));
            }
        }
        if !self.keylock[v] {
            self.keylock[v] = true;
            self.deck_cmd(v, DeckOp::Keylock(true));
        }
        // Tonalité : la voix suit l'instru (au plus deux demi-tons).
        let orig = self.media[v].as_ref().and_then(|m| m.meta.tonality());
        if let (Some(kv), Some(ki)) = (orig, self.deck_key(i)) {
            let (shift, _) = kv.best_shift(&ki);
            if shift != self.semis[v] {
                self.semis[v] = shift;
                self.deck_cmd(v, DeckOp::Transpose(shift));
            }
            let now = kv.transpose(shift);
            notes.push(if shift == 0 { format!("tonalités {} et {}", now.camelot(), ki.camelot()) } else { format!("{vl} transposé de {shift:+} → {} sur {} ({})", now.camelot(), ki.camelot(), ki.name()) });
        }
        // Les couches : la voix d'un côté, tout le reste de l'autre.
        for (k, x) in [1.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
            self.deck_cmd(v, DeckOp::Stem(k, x));
        }
        for (k, x) in [0.0, 1.0, 1.0, 1.0].into_iter().enumerate() {
            self.deck_cmd(i, DeckOp::Stem(k, x));
        }
        // Placement : ce qui ne joue pas encore part sur la prochaine phrase de ce qui joue.
        let mb = shared.pos_now() * 4.0;
        let (bv, bi) = {
            let beat = |d: usize| self.media[d].as_ref().map_or(0.0, |m| m.meta.beat_at(shared.deck(d).secs));
            (beat(v), beat(i))
        };
        let (pv, pi) = (shared.deck(v).playing || shared.deck(v).waiting, shared.deck(i).playing || shared.deck(i).waiting);
        let anchor = if pi { Some(i) } else if pv { Some(v) } else { None };
        let at = match anchor {
            Some(d) => {
                let ab = if d == v { bv } else { bi };
                let mut np = ((ab / 16.0).floor() + 1.0) * 16.0;
                if np - ab < 1.5 {
                    np += 16.0;
                }
                mb + (np - ab)
            }
            None => {
                let mut at = (mb / 4.0).ceil() * 4.0;
                if at - mb < 1.5 {
                    at += 4.0;
                }
                at
            }
        };
        if !pv {
            let m = self.media[v].as_ref();
            let entry = self.sound(v).and_then(|s| Some((s.stems.clone()?, s.audio.sr))).and_then(|(st, sr)| m.and_then(|m| crate::remix::vocal_entry(&m.meta, &st, sr, 4)));
            if let (Some(e), Some(m)) = (entry, m) {
                let secs = m.meta.secs_at(e);
                self.deck_cmd(v, DeckOp::Cue { secs, play: false });
                notes.push(format!("la voix de {vl} part de la mesure {} (là où elle entre)", (e / 4.0) as i64 + 1));
            }
            self.plan_start(v, at, shared);
        }
        if !pi {
            if let Some(m) = self.media[i].as_ref() {
                let secs = m.meta.secs_at(crate::remix::phrase_start(&m.meta, shared.deck(i).secs, 4));
                self.deck_cmd(i, DeckOp::Cue { secs, play: false });
            }
            self.plan_start(i, at, shared);
        }
        if pv && pi {
            let off = (bi.rem_euclid(16.0) - bv.rem_euclid(16.0)).round() as i64;
            let off = if off > 8 { off - 16 } else if off < -8 { off + 16 } else { off };
            if off != 0 && off % 4 == 0 {
                notes.push(format!("phrases décalées de {off:+} temps : `jump {} {off}` les aligne", vl.to_ascii_lowercase()));
            }
        } else {
            notes.push(format!("départ mesure {} sur la phrase", (at / 4.0).round() as i64 + 1));
        }
        if matches!((self.strips[v].assign, self.strips[i].assign), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A)) {
            self.set_xf(0.5, 1.0);
        }
        self.mashup = Some((v, i));
        say(format!("  ✓ mashup : la voix de {vl} « {vn} » sur l'instru de {il} « {inn} » · {} — `mashup off` pour revenir", notes.join(" · ")));
    }

    /// `mashup off` : chaque morceau retrouve toutes ses couches.
    pub fn mashup_off(&mut self) {
        let Some((v, i)) = self.mashup.take() else {
            say("  mashup : aucun en cours");
            return;
        };
        for d in [v, i] {
            for k in 0..4 {
                self.deck_cmd(d, DeckOp::Stem(k, 1.0));
            }
        }
        say(format!("  mashup fini : {} et {} retrouvent toutes leurs couches", deck_letter(v), deck_letter(i)));
    }

    /// `mashup ?` : les morceaux de la bibliothèque qui iraient sous la voix du deck (tempo et
    /// tonalité, transposition comprise), ceux dont les stems sont prêts d'abord.
    pub fn mashup_ideas(&mut self, d: Option<usize>, shared: &Shared) {
        let Some(d) = d.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&k| self.media[k].is_some())) else {
            say("  idées de mashup : charge d'abord le morceau qui donne la voix");
            return;
        };
        let Some(m) = self.track(d) else { return };
        let bpm = match shared.deck(d).bpm as f64 {
            b if b > 0.0 => b,
            _ => m.meta.bpm,
        };
        let me = m.path.clone();
        let t = crate::library::Target { bpm, key: self.deck_key(d) };
        let mut v: Vec<(f32, usize)> = self.library.iter().enumerate().filter(|(_, e)| e.path != me).filter_map(|(i, e)| crate::library::score(e, &t).map(|s| (s, i))).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(30);
        let mut v: Vec<(f32, usize, bool)> = v.into_iter().map(|(s, i)| (s, i, crate::stems::cached(&self.library[i].path))).map(|(s, i, r)| (s + if r { 0.08 } else { 0.0 }, i, r)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(12);
        if v.is_empty() {
            say(if self.library.is_empty() { "  bibliothèque vide : `music <dossier>`" } else { "  idées de mashup : rien d'analysé qui s'en approche (`analyse`)" });
            return;
        }
        let dl = deck_letter(d);
        say(format!("  sous la voix de {dl} « {} » ({bpm:.1} bpm{}) :", m.name, t.key.map(|k| format!(", {}", k.camelot())).unwrap_or_default()));
        self.found = v.iter().map(|(_, i, _)| self.library[*i].path.clone()).collect();
        for (n, (s, i, ready)) in v.iter().enumerate() {
            let e = &self.library[*i];
            let bpm = e.bpm().map(|b| format!("{b:6.2} bpm")).unwrap_or_else(|| "   ? bpm".into());
            let key = e.key().map(|k| format!(" {k:>3}")).unwrap_or_default();
            say(format!("  {:>2}. {bpm}{key}  {}  {:.0} %{}", n + 1, e.name, s.min(1.0) * 100.0, if *ready { "  ◆ stems prêts" } else { "" }));
        }
        let o = self.other_deck(d, shared).unwrap_or(if d == 0 { 1 } else { 0 });
        let (l, ol) = (dl.to_ascii_lowercase(), deck_letter(o).to_ascii_lowercase());
        say(format!("  `load {ol} 3` puis `mashup {l} {ol}` : la voix de {dl} sur l'instru du 3e"));
    }

    /// `transcris a 4` : la batterie et la basse de la phrase en cours sur A, écrites en set .dj
    /// calé sur le morceau et chargé sur un deck libre.
    pub fn transcribe(&mut self, d: usize, bars: u32, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let bars = bars.clamp(1, 16);
        let start = crate::remix::phrase_start(&m.meta, shared.deck(d).secs, bars);
        if self.with_stems(&[d], Then::Transcribe { deck: d, start, bars }, shared) {
            self.transcribe_go(d, start, bars, shared);
        }
    }

    fn transcribe_go(&mut self, d: usize, start: f64, bars: u32, shared: &Shared) {
        let dl = deck_letter(d);
        let (Some(s), Some(m)) = (self.sound(d), self.media[d].as_ref()) else { return };
        let Some(stems) = s.stems.clone() else { return };
        let mut t = crate::remix::transcribe(&m.meta, &s.audio, &stems, start, bars, m.meta.tonality());
        // Le deck transposé : les notes sont écrites comme on les entend.
        t.transpose(self.semis[d]);
        let v = shared.deck(d);
        let n = bars as i64 * 16;
        // Mesures du set = mesures du maître : décalage entre elles et celles du morceau.
        let rot = if v.playing { ((m.meta.beat_at(v.secs) - shared.pos_now() * 4.0 - start) * 4.0).round() as i64 } else { 0 };
        let rot = rot.rem_euclid(n) as usize;
        let name = m.name.clone();
        let first_bar = (start / 4.0).round() as i64 + 1;
        let src = crate::remix::to_dj(&t, &crate::remix::DjInfo { name: &name, deck: dl, first_bar, bpm: shared.bpm() as f64, rot });
        let dir = self.sets_dir();
        let file = dir.join(format!("{} (transcrit).dj", crate::remix::file_safe(&name)));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ transcription : {} : {e}", file.display()));
            return;
        }
        let count = |v: &[bool]| v.iter().filter(|x| **x).count();
        let notes = t.bass.iter().flatten().filter(|n| n.1).count();
        say(format!(
            "  ✓ « {name} », mesures {first_bar} à {} : {} kick, {} clap, {} charleston, {} notes de basse, {} accords, {} notes de mélodie → {}",
            first_bar + bars as i64 - 1,
            count(&t.kick),
            count(&t.snare),
            count(&t.hats),
            notes,
            t.chords.iter().flatten().count(),
            t.lead.iter().flatten().filter(|n| n.1).count(),
            file.display()
        ));
        if v.playing && !v.sync {
            say(format!("  ⚠ {dl} joue au pitch : `sync {}` pour que le code reste calé dessus", dl.to_ascii_lowercase()));
        }
        let free = |k: usize| self.media[k].is_none() && self.decks[k].as_ref().is_none_or(|f| f.path == file) && self.input_deck != Some(k);
        match [d ^ 1, d ^ 2, d ^ 3].into_iter().find(|&k| free(k)) {
            Some(k) => match self.load(k, &file) {
                Ok(()) => {
                    let l = dl.to_ascii_lowercase();
                    say(format!("  → sur le deck {}, calé sur {dl} : `stem {l} batterie off`, `stem {l} basse off`, `stem {l} melodie off` : le code prend le relais", deck_letter(k)));
                }
                Err(e) => say(format!("  ✗ {e}")),
            },
            None => say(format!("  aucun deck libre : `load c \"{}\"`", file.display())),
        }
    }

    /// Le dossier où écrire les sets fabriqués (transcriptions, ponts) : celui d'un set chargé,
    /// sinon `mes-sets` du dossier courant, sinon les données de Platine.
    fn sets_dir(&self) -> PathBuf {
        (0..DECKS)
            .find_map(|k| self.decks[k].as_ref().and_then(|f| f.path.parent().map(Path::to_path_buf)))
            .or_else(|| std::env::current_dir().ok().map(|c| c.join("mes-sets")).filter(|p| p.is_dir()))
            .unwrap_or_else(|| media::data_dir().join("sets"))
    }

    /// Un deck libre pour le code d'un pont (ni A, ni B, ni l'entrée audio).
    fn bridge_deck(&self, a: usize, b: usize) -> Option<usize> {
        (0..DECKS).find(|&k| k != a && k != b && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k))
    }

    /// Vérifie qu'un pont de A vers B peut partir ; rend le deck du code.
    fn bridge_ready(&self, a: usize, b: usize, shared: &Shared) -> Option<usize> {
        let (al, bl) = (deck_letter(a), deck_letter(b));
        if a == b {
            say("  pont codé : deux decks différents (`pontcode a b 16`)");
            return None;
        }
        self.track(a)?;
        self.track(b)?;
        if !shared.running.load(Ordering::Relaxed) || !shared.deck(a).playing {
            say(format!("  pont codé : {al} doit jouer (c'est lui qu'on quitte)"));
            return None;
        }
        if shared.deck(b).playing || shared.deck(b).waiting {
            say(format!("  pont codé : {bl} joue déjà — le pont l'amène, mets-le en pause sur son point de départ"));
            return None;
        }
        if self.mixing.is_some() {
            say("  pont codé : une transition est déjà en cours (`mix cancel` pour l'arrêter)");
            return None;
        }
        let c = self.bridge_deck(a, b);
        if c.is_none() {
            say("  pont codé : il faut un deck libre pour le code (`eject c`)");
        }
        c
    }

    /// `pontcode a b 16` : un set .dj écrit pour l'occasion fait le pont entre A et B. Il rejoue
    /// la batterie, la basse et les accords de A pendant que A s'efface, puis ceux de B, qui entre
    /// dessous ; un accord pivot (dominante de B) quand les tonalités ne vont pas ensemble.
    /// Sans decks : du morceau entendu vers l'autre deck prêt. Les stems manquants sont lancés.
    pub fn bridge(&mut self, a: Option<usize>, b: Option<usize>, bars: u32, shared: &Shared) {
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|m| !m.loading);
        let a = a.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&d| loaded(d) && shared.deck(d).playing));
        let Some(a) = a else {
            say("  pont codé : lance un morceau, charge le suivant sur un autre deck, puis `pontcode a b 16`");
            return;
        };
        let Some(b) = b.or_else(|| self.other_deck(a, shared)) else {
            say("  pont codé : il faut le morceau suivant sur un autre deck");
            return;
        };
        let bars = (bars.clamp(4, 32) / 2) * 2;
        if self.bridge_ready(a, b, shared).is_none() {
            return;
        }
        if self.with_stems(&[a, b], Then::Bridge { a, b, bars }, shared) {
            self.bridge_go(a, b, bars, shared);
        }
    }

    fn bridge_go(&mut self, a: usize, b: usize, bars: u32, shared: &Shared) {
        let Some(c) = self.bridge_ready(a, b, shared) else { return };
        let (al, bl, cl) = (deck_letter(a), deck_letter(b), deck_letter(c));
        let (Some(sa), Some(sb), Some(ma), Some(mb)) = (self.sound(a), self.sound(b), self.media[a].as_ref(), self.media[b].as_ref()) else { return };
        let (Some(sta), Some(stb)) = (sa.stems.clone(), sb.stems.clone()) else { return };
        // Départ : au moins une mesure devant, sur un « 1 », si possible au début d'une phrase de A.
        let now = shared.pos_now() * 4.0;
        let mut base = (now / 4.0).ceil() * 4.0;
        if base - now < 4.0 {
            base += 4.0;
        }
        let ca = ma.meta.beat_at(shared.deck(a).secs) - now;
        let p = (0..4).map(|k| base + 4.0 * k as f64).find(|x| ((x + ca).round() as i64).rem_euclid(16) == 0).unwrap_or(base);
        let q = p + bars as f64 * 2.0;
        let end = p + bars as f64 * 4.0;
        // Ce qu'on lit : A à partir du départ, B à partir de là où il partira (calé sur le « 1 »).
        let mat = 4.min(bars / 2);
        let mut ta = crate::remix::transcribe(&ma.meta, &sa.audio, &sta, p + ca, mat, ma.meta.tonality());
        ta.transpose(self.semis[a]);
        let vb = mb.meta.beat_at(shared.deck(b).secs);
        let late = if (vb - vb.round()).abs() < 0.03 { (vb.round() - q).rem_euclid(4.0) } else { 0.0 };
        let mut tb = crate::remix::transcribe(&mb.meta, &sb.audio, &stb, (vb - late).max(0.0), mat, mb.meta.tonality());
        tb.transpose(self.semis[b]);
        let (ka, kb) = (self.deck_key(a), self.deck_key(b));
        let pivot = match (ka, kb) {
            (Some(x), Some(y)) if !x.compatible(&y) => Some(y),
            _ => None,
        };
        let t = crate::remix::bridge(&ta, &tb, bars, pivot);
        let n = bars as i64 * 16;
        let rot = (-((p * 4.0).round() as i64)).rem_euclid(n) as usize;
        let pivot_name = pivot.map(|k| crate::remix::Chord { root: (k.tonic as i32 + 7).rem_euclid(12), kind: "7" }.name());
        let (na, nb) = (ma.name.clone(), mb.name.clone());
        let src = crate::remix::bridge_dj(&t, &crate::remix::BridgeInfo { from: (&na, al), to: (&nb, bl), bpm: shared.bpm() as f64, rot, pivot: pivot_name.clone() });
        let short = |s: &str| crate::remix::file_safe(s).chars().take(30).collect::<String>().trim().to_string();
        let dir = self.sets_dir();
        let file = dir.join(format!("{} → {} (pont codé).dj", short(&na), short(&nb)));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ pont codé : {} : {e}", file.display()));
            return;
        }
        // Le deck du code : muet, hors crossfader, puis chargé (il part calé sur le maître).
        let keep = (self.strips[c].vol, self.strips[c].assign);
        self.set_vol(c, 0.0);
        self.set_assign(c, THRU);
        if let Err(e) = self.load(c, &file) {
            self.set_vol(c, keep.0);
            self.set_assign(c, keep.1);
            say(format!("  ✗ pont codé : {e}"));
            return;
        }
        let (va, vbt, vc) = (self.strips[a].vol, self.strips[b].vol.max(0.5), 0.8f32);
        let ramp = |me: &Self, d: usize, from: f64, to: f64, v0: f32, v1: f32| {
            for k in 0..=8 {
                let t = k as f32 / 8.0;
                me.timed(from + (to - from) * k as f64 / 8.0, Timed::Deck(d, DeckOp::Vol(v0 + (v1 - v0) * t)));
            }
        };
        // Le code monte sur deux mesures, A s'efface jusqu'à la moitié et s'arrête.
        ramp(self, c, p, p + 8.0, 0.0, vc);
        self.planned.push((p + 8.0, Planned::Vol(c, vc)));
        ramp(self, a, p + ((q - p) / 2.0).min(8.0), q, va, 0.0);
        self.planned.push((q, Planned::Vol(a, 0.0)));
        self.plan_release(a, b, q, va);
        let (sa_side, sb_side) = (self.strips[a].assign, self.strips[b].assign);
        let opposite = matches!((sa_side, sb_side), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A));
        if opposite {
            // plan_release ne rend pas le volume quand le crossfader fait le travail : on le rend ici.
            self.timed(q + 3.0, Timed::Deck(a, DeckOp::Vol(va)));
            self.planned.push((q + 3.0, Planned::Vol(a, va)));
            let to = if sb_side == SIDE_B { 1.0 } else { 0.0 };
            self.timed(q - 0.01, Timed::Xfade { to, bars: 0.0 });
            self.planned.push((q, Planned::Xf(to)));
        }
        // B entre à la moitié, sous le code, et monte sur deux mesures ; le code s'efface ensuite.
        if !shared.deck(b).sync {
            self.deck_cmd(b, DeckOp::Sync(true));
        }
        self.set_vol(b, 0.0);
        self.plan_start(b, q, shared);
        ramp(self, b, q, q + 8.0, 0.0, vbt);
        self.planned.push((q + 8.0, Planned::Vol(b, vbt)));
        ramp(self, c, q + ((end - q) / 2.0).min(8.0), end, vc, 0.0);
        self.planned.push((end, Planned::Vol(c, 0.0)));
        self.mixing = Some((a, b, p, end));
        self.bridge = Some(BridgeRun { a, b, c, va, vb: vbt, keep });
        say(format!(
            "  🌉 pont codé {al} → {bl} sur {bars} mesures : le code part mesure {} sur {cl}, {bl} entre mesure {}{} — {}",
            (p / 4.0) as i64 + 1,
            (q / 4.0) as i64 + 1,
            pivot.map(|k| {
                let n = crate::remix::note_name(48 + (k.tonic as i32 + 7).rem_euclid(12));
                let n = n.trim_end_matches(|c: char| c.is_ascii_digit());
                let mut ch = n.chars();
                let up = ch.next().map(|f| f.to_ascii_uppercase().to_string() + ch.as_str()).unwrap_or_default();
                format!(", accord pivot {up}7 (dominante de {}) : les tonalités ne vont pas ensemble", k.name())
            })
            .unwrap_or_default(),
            file.display()
        ));
    }

    /// `edit a long` : un edit du morceau de A (intro et outro doublées, break coupé…) rendu en fond,
    /// écrit en FLAC dans « Edits Platine » de ta musique avec sa grille, puis chargé sur A s'il ne
    /// joue pas (sinon sur un deck libre). Sans mots : les sections, numérotées.
    pub fn edit_track(&mut self, d: usize, words: &[&str], shared: &Shared) {
        let dl = deck_letter(d);
        let Some(m) = self.track(d) else { return };
        let Some(parts) = m.parts.clone() else {
            say(format!("  {dl} : structure pas encore calculée"));
            return;
        };
        let secs = crate::edit::sections(&parts);
        if words.is_empty() {
            if secs.is_empty() {
                say(format!("  {dl} : structure inconnue (morceau trop court ?)"));
                return;
            }
            say(format!("  {dl} « {} » : {}", m.name, crate::edit::listing(&secs).join(" · ")));
            let l = dl.to_ascii_lowercase();
            say(format!("  `edit {l} long` intro et outro ×2 · `edit {l} court` · `edit {l} intro x2` · `edit {l} break 0` · `edit {l} 3 16` (section 3 sur 16 mesures) · `edit {l} 1-16 1-16 17-96`"));
            return;
        }
        let plan = match crate::edit::plan(words, &parts) {
            Ok(p) => p,
            Err(e) => {
                say(format!("  edit : {e}"));
                return;
            }
        };
        let Some(snd) = self.sound(d) else {
            say(format!("  edit : le morceau de {dl} n'est pas prêt"));
            return;
        };
        let audio = snd.audio.clone();
        let (meta, name) = (m.meta.clone(), m.name.clone());
        let dir = self.music_root.clone().map(|r| r.join("Edits Platine")).unwrap_or_else(|| media::data_dir().join("edits"));
        let what: String = crate::remix::file_safe(&plan.what.replace('×', "x")).chars().take(40).collect();
        let file = dir.join(format!("{} (edit {what}).flac", crate::remix::file_safe(&name)));
        let free = |k: usize| self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k);
        let target = if shared.deck(d).playing { [d ^ 1, d ^ 2, d ^ 3].into_iter().find(|&k| free(k)) } else { Some(d) };
        let was = target.and_then(|k| self.media[k].as_ref().map(|t| t.path.clone()));
        let bar_s = 240.0 / meta.bpm.max(1.0);
        say(format!(
            "  ⏳ edit de « {name} » : {} — {} mesures au lieu de {} ({} au lieu de {})…",
            plan.what,
            plan.bars(),
            parts.bars,
            clock(plan.bars() as f64 * bar_s),
            clock(parts.bars as f64 * bar_s)
        ));
        let done = self.edits_done.clone();
        let total = parts.bars;
        thread::spawn(move || match crate::edit::write(&audio, &meta, &plan, total, &file) {
            Ok(secs) => {
                say(format!("  ✓ edit « {name} » ({}) : {}", clock(secs), file.display()));
                done.lock().unwrap().push(EditDone { file, target, was });
            }
            Err(e) => say(format!("  ✗ edit : {e}")),
        });
    }

    fn edits_tick(&mut self, shared: &Shared) {
        let ready: Vec<EditDone> = std::mem::take(&mut *self.edits_done.lock().unwrap());
        for e in ready {
            let ok = e.target.filter(|&k| self.media[k].as_ref().map(|t| &t.path) == e.was.as_ref() && !shared.deck(k).playing && self.decks[k].is_none());
            match ok {
                Some(k) => match self.load(k, &e.file) {
                    Ok(()) => say(format!("  → chargé sur le deck {} (même grille, même tempo que l'original)", deck_letter(k))),
                    Err(err) => say(format!("  ✗ {err}")),
                },
                None => say(format!("  pour le jouer : `load c \"{}\"`", e.file.display())),
            }
        }
    }

    // ─── Clavier MIDI ───────────────────────────────────────────────────────

    /// `clavier a lead [saw]` : le clavier joue la piste `lead` du set de A (créée si elle
    /// n'existe pas, avec ce synthé) ; ouvre l'entrée MIDI s'il n'y en a qu'une.
    pub fn keys_arm(&mut self, d: usize, track: &str, synth: Option<&str>) {
        self.keys_arm_with(d, track, synth, "att 0.005 dec 0.2 sus 0.6 rel 0.25 gain 0.45");
    }

    /// Arme le clavier sur une piste, créée au besoin avec ce synthé et ces réglages.
    pub fn keys_arm_with(&mut self, d: usize, track: &str, synth: Option<&str>, params: &str) {
        let dl = deck_letter(d);
        let Some(path) = self.decks[d].as_ref().map(|f| f.path.clone()) else {
            say(format!("  clavier : pas de set .dj sur {dl} (`load {} monset.dj`, ou `platine new monset.dj`)", dl.to_ascii_lowercase()));
            return;
        };
        let track = crate::remix::sample_name(track, &|_| false);
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        if !crate::steps::rows(&src).iter().any(|r| r.name == track) {
            let w = synth.unwrap_or("pluck");
            if crate::voice::Wave::from_name(w).is_none() {
                say(format!("  clavier : « {w} » ? — sine tri saw square supersaw pluck fm"));
                return;
            }
            let sep = if src.is_empty() || src.ends_with('\n') { "" } else { "\n" };
            let new = format!("{src}{sep}\n// joué au clavier\n{track:<6} {w} \"~\"  {params}\n");
            if let Err(e) = self.save_set_src(d, &new) {
                say(format!("  ✗ clavier : {e}"));
                return;
            }
            say(format!("  + piste `{track}` ({w}) ajoutée au set de {dl}"));
        }
        let (harm, harm_key) = self.keys.as_ref().map_or((Default::default(), None), |k| (k.harm, k.harm_key));
        self.keys = Some(Keys { deck: d, track: track.clone(), slot: 0, drum: None, rec: None, down: Default::default(), harm, harm_key });
        if !self.keys_resolve() {
            self.keys = None;
            return;
        }
        let what = match self.keys.as_ref().and_then(|k| k.drum.as_ref()) {
            Some((_, s)) => format!("chaque touche joue « {s} »"),
            None => "les notes jouent".into(),
        };
        say(format!("  🎹 clavier → `{track}` du deck {dl} : {what} · `clavier rec 4` enregistre une boucle de 4 mesures · `clavier off`"));
        if self.keys_in.is_none() {
            self.keys_open(None);
        }
    }

    /// Retrouve la piste armée dans le set (son rang a pu changer) et ce que joue une touche.
    fn keys_resolve(&mut self) -> bool {
        let Some(k) = self.keys.as_ref() else { return false };
        let (d, name) = (k.deck, k.track.clone());
        let Some(f) = self.decks[d].as_ref() else { return false };
        let src = std::fs::read_to_string(&f.path).unwrap_or_default();
        let set = match lang::parse(&src, f.bank.clone()) {
            Ok(s) => s,
            Err(e) => {
                say(format!("  clavier : le set ne se lit pas ({})", e.msg));
                return false;
            }
        };
        let Some((ti, tr)) = set.tracks.iter().enumerate().find(|(_, t)| t.name == name) else {
            say(format!("  clavier : pas de piste `{name}` dans le set"));
            return false;
        };
        let drum = match tr.kind {
            lang::TrackKind::Synth(_) => None,
            lang::TrackKind::Drums => {
                let mut ev = Vec::new();
                tr.pattern.query(0, 0.0, 1.0, &mut ev);
                let row = crate::steps::rows(&src).into_iter().find(|r| r.name == name);
                let sound = row.and_then(|r| crate::steps::to_steps(&r.pattern).map(|s| crate::steps::main_sound(&s, &name))).unwrap_or_else(|| name.clone());
                let v = ev.first().map(|e| e.v).or_else(|| crate::voice::Drum::from_name(&sound).map(lang::Value::Drum)).unwrap_or(lang::Value::Drum(crate::voice::Drum::Bd));
                Some((v, sound))
            }
        };
        if let Some(k) = self.keys.as_mut() {
            k.slot = d * lang::MAX_TRACKS + ti;
            k.drum = drum;
        }
        true
    }

    /// Ouvre l'entrée MIDI du clavier : par numéro ou morceau de nom, ou la seule branchée.
    pub fn keys_open(&mut self, spec: Option<&str>) {
        let names: Vec<String> = match midir::MidiInput::new("platine") {
            Ok(mi) => mi.ports().iter().map(|p| mi.port_name(p).unwrap_or_default()).collect(),
            Err(e) => {
                say(format!("  clavier : MIDI indisponible ({e})"));
                return;
            }
        };
        let spec = match spec {
            Some(s) => s.to_string(),
            None if names.len() == 1 => "0".into(),
            None if names.is_empty() => {
                say("  clavier : aucune entrée MIDI branchée — le clavier virtuel ⌨ VIRTUEL (souris, clavier de l'ordinateur) et les touches libres d'un contrôleur ouvert avec --midi-ctl jouent aussi");
                return;
            }
            None => {
                let list: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{i}: {n}")).collect();
                say(format!("  clavier : plusieurs entrées MIDI — `clavier port N` : {}", list.join(" · ")));
                return;
            }
        };
        let (Some(me), Some(shared)) = (Some(self.me.clone()), self.shared_arc.clone()) else { return };
        let handler: crate::midi::Handler = Box::new(move |msg: &[u8]| {
            if let Some(c) = me.upgrade()
                && let Ok(mut c) = c.lock()
            {
                c.on_key_msg(msg, &shared);
            }
        });
        self.keys_in = None;
        match crate::midi::open_input(&spec, crate::midi::InputUse { clock: None, other: Some(handler) }, say) {
            Ok((conn, name)) => {
                say(format!("  🎹 entrée MIDI du clavier : {name}"));
                self.keys_in = Some((conn, name));
            }
            Err(e) => say(format!("  clavier : {e}")),
        }
    }

    fn on_key_msg(&mut self, msg: &[u8], shared: &Shared) {
        if let Some((k, vel, on)) = crate::clavier::note_msg(msg) {
            self.key_note(k, vel, on, shared);
        }
    }

    /// Une touche du clavier : la note s'entend tout de suite ; en enregistrement, elle s'écrit
    /// au pas le plus proche de la boucle, et sa longueur quand elle est relâchée.
    pub fn key_note(&mut self, key: u8, vel: f32, on: bool, shared: &Shared) {
        let Some(k) = self.keys.as_ref() else { return };
        let outs = if !on || k.drum.is_some() || k.harm == crate::clavier::Harm::Libre {
            vec![key]
        } else {
            crate::clavier::harmonize(key, k.harm, k.harm_key.or_else(|| self.harmony_key(shared)))
        };
        self.key_play(key, outs, vel, on, shared);
    }

    /// La tonalité sur laquelle le clavier joue juste : celle du morceau qui s'entend (transposé
    /// comme il sonne), sinon d'un morceau chargé.
    pub fn harmony_key(&self, shared: &Shared) -> Option<crate::key::Key> {
        let heard = self.mix_target(shared).map(|(d, _)| d);
        heard.into_iter().chain(0..DECKS).find_map(|d| self.deck_key(d))
    }


    /// `clavier gamme [Am]`, `clavier accords`, `clavier libre` : ce que joue une touche, et sur
    /// quelle tonalité (sinon celle du morceau qui s'entend, suivie en direct).
    pub fn keys_harm(&mut self, mode: crate::clavier::Harm, key: Option<&str>, shared: &Shared) {
        let fixed = match key {
            Some(s) => match crate::key::Key::parse(s) {
                Some(k) => Some(k),
                None => {
                    say(format!("  clavier : tonalité « {s} » ? — Am, F#m, Bb, ou en Camelot (8A)"));
                    return;
                }
            },
            None => None,
        };
        let Some(k) = self.keys.as_mut() else {
            say("  clavier : choisis d'abord la piste (`clavier a lead`)");
            return;
        };
        k.harm = mode;
        k.harm_key = fixed;
        let on = match fixed.or_else(|| self.harmony_key(shared)) {
            Some(t) if fixed.is_some() => format!("en {} ({})", t.name(), t.camelot()),
            Some(t) => format!("sur le morceau qui s'entend, en ce moment {} ({})", t.name(), t.camelot()),
            None => "dès qu'un morceau à la tonalité connue s'entendra".into(),
        };
        say(match mode {
            crate::clavier::Harm::Libre => "  🎹 clavier libre : chaque touche joue sa note".to_string(),
            crate::clavier::Harm::Gamme => format!("  🎹 clavier dans la gamme, {on} : une touche hors gamme joue la note voisine"),
            crate::clavier::Harm::Accords => format!("  🎹 clavier en accords, {on} : chaque touche joue l'accord de son degré (trois sons, toujours justes)"),
        });
    }

    /// Les accords des pads pour le deck `d` : sa tonalité entendue (sinon celle du clavier).
    pub fn pad_chords(&self, d: usize, shared: &Shared) -> Option<(crate::key::Key, Vec<crate::clavier::PadChord>)> {
        let k = self.deck_key(d).or_else(|| self.keys.as_ref().and_then(|k| k.harm_key)).or_else(|| self.harmony_key(shared))?;
        Some((k, crate::clavier::pad_chords(&k)))
    }

    /// `accords a` : les accords qui sonnent juste sur le morceau de A.
    pub fn chords_show(&self, d: usize, shared: &Shared) {
        match self.pad_chords(d, shared) {
            Some((k, list)) => {
                let l: Vec<String> = list.iter().map(|(r, n, _)| format!("{r} {n}")).collect();
                say(format!("  {} en {} ({}) : {}", deck_letter(d), k.name(), k.camelot(), l.join(" · ")));
                say("  pads ACCORDS sous le deck pour les jouer · `clavier accords` : chaque touche du clavier joue celui de son degré");
            }
            None => say(format!("  {} : tonalité inconnue", deck_letter(d))),
        }
    }

    /// Pad d'accord `i` (0 … 7) du deck `d`, enfoncé ou relâché : l'accord sur la piste du clavier
    /// (créée au besoin, `accords` en supersaw, dans le premier set .dj chargé).
    pub fn keys_chord(&mut self, d: usize, i: usize, on: bool, shared: &Shared) {
        if on && self.keys.is_none() {
            let Some(set) = (0..DECKS).find(|&k| self.decks[k].is_some()) else {
                say("  accords : il faut un set .dj chargé (les accords jouent sur une de ses pistes) — `platine new monset.dj`, puis `load c monset.dj`");
                return;
            };
            self.keys_arm_with(set, "accords", Some("supersaw"), "att 0.02 dec 0.3 sus 0.7 rel 0.5 lpf 3000 chorus 0.3 gain 0.16");
            if self.keys.is_none() {
                return;
            }
        }
        let id = 120 + i.min(7) as u8;
        let outs = match (on, self.pad_chords(d, shared)) {
            (true, Some((_, list))) => list.get(i).map(|c| c.2.iter().filter_map(|m| u8::try_from(*m).ok()).collect()).unwrap_or_default(),
            (true, None) => {
                say(format!("  accords : la tonalité de {} n'est pas connue", deck_letter(d)));
                return;
            }
            _ => Vec::new(),
        };
        self.key_play(id, outs, 0.8, on, shared);
    }
    /// Joue (ou relâche) les notes `outs` d'une touche `key` sur la piste armée, et les enregistre.
    /// Au relâchement, ce sont les notes que la touche a lancées qui s'arrêtent.
    fn key_play(&mut self, key: u8, outs: Vec<u8>, vel: f32, on: bool, shared: &Shared) {
        let Some(k) = self.keys.as_mut() else { return };
        let pos = shared.pos_now();
        if on {
            // Une touche rejouée sans avoir été relâchée : ses anciennes notes s'arrêtent d'abord.
            if let Some((_, old)) = k.down.remove(&key) {
                for (o, _) in old {
                    let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: None, vel: 0.0 });
                }
            }
            let mut played = Vec::new();
            for o in outs {
                let value = match &k.drum {
                    Some((v, _)) => *v,
                    None => lang::Value::Note(o as f32),
                };
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: Some(value), vel: vel.max(0.05) });
                let step = k.rec.as_mut().filter(|r| pos >= r.start - 1.0 / 32.0).map(|r| {
                    let s = r.take.push(crate::clavier::step_at(pos, r.start, r.take.bars), o as i32);
                    r.dirty = true;
                    s
                });
                played.push((o, step));
            }
            k.down.insert(key, (pos, played));
        } else if let Some((p0, played)) = k.down.remove(&key) {
            for (o, step) in played {
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: None, vel: 0.0 });
                if let (Some(s), Some(r)) = (step, k.rec.as_mut()) {
                    r.take.set_len(s, o as i32, crate::clavier::len_between(p0, pos));
                    r.dirty = true;
                }
            }
        }
    }

    /// `clavier rec 4` : enregistre une boucle de 4 mesures à partir de la prochaine mesure.
    pub fn keys_rec(&mut self, bars: u32, shared: &Shared) {
        let Some(k) = self.keys.as_ref() else {
            say("  clavier : choisis d'abord la piste (`clavier a lead`)");
            return;
        };
        if !shared.running.load(Ordering::Relaxed) {
            say("  clavier : lance la lecture (l'enregistrement suit les mesures du maître)");
            return;
        }
        let before = self.decks[k.deck]
            .as_ref()
            .and_then(|f| std::fs::read_to_string(&f.path).ok())
            .and_then(|src| crate::steps::rows(&src).into_iter().find(|r| r.name == k.track).map(|r| r.pattern))
            .unwrap_or_else(|| "~".into());
        let start = shared.pos_now().floor() + 1.0;
        let take = crate::clavier::Take::new(bars);
        say(format!(
            "  ● clavier : boucle de {} mesure(s) sur `{}`, à partir de la mesure {} — chaque tour s'écrit dans le set et rejoue ; `clavier rec off` pour finir",
            take.bars,
            k.track,
            start as i64 + 1
        ));
        if let Some(k) = self.keys.as_mut() {
            k.rec = Some(KeyRec { take, start, before, dirty: false, written: -1 });
        }
    }

    /// Fin de l'enregistrement : la dernière prise est écrite.
    pub fn keys_rec_off(&mut self) {
        if self.keys.as_ref().is_some_and(|k| k.rec.is_some()) {
            self.keys_write();
            if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.take()) {
                say(format!("  ■ clavier : {} note(s) gardée(s) dans le set — `back` pour revenir en arrière", r.take.notes()));
            }
        } else {
            say("  clavier : pas d'enregistrement en cours");
        }
    }

    /// `clavier efface` : la prise est oubliée, la piste reprend son motif d'avant.
    pub fn keys_clear(&mut self) {
        let Some((d, track, before)) = self.keys.as_mut().and_then(|k| k.rec.as_mut().map(|r| (k.deck, k.track.clone(), r.before.clone()))) else {
            say("  clavier : pas d'enregistrement en cours");
            return;
        };
        if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.as_mut()) {
            r.take.hits.clear();
            r.dirty = false;
        }
        if self.write_track(d, &track, &before) {
            say(format!("  clavier : prise effacée, `{track}` reprend « {before} »"));
        }
    }

    pub fn keys_off(&mut self) {
        if self.keys.as_ref().is_some_and(|k| k.rec.is_some()) {
            self.keys_rec_off();
        }
        if let Some(k) = self.keys.take() {
            for key in k.down.keys() {
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: *key, value: None, vel: 0.0 });
            }
        }
        self.keys_in = None;
        say("  clavier : off");
    }

    /// Juste avant la fin de chaque tour (un cinquième de mesure), la prise est écrite : le set
    /// relu tombe sur le début du tour suivant, qui la rejoue.
    fn keys_tick(&mut self, shared: &Shared) {
        let Some(r) = self.keys.as_ref().and_then(|k| k.rec.as_ref()) else { return };
        let rel = shared.pos_now() - r.start;
        if rel < 0.0 {
            return;
        }
        let bars = r.take.bars as f64;
        let pass = (rel / bars).floor() as i64;
        if r.dirty && rel - pass as f64 * bars >= bars - 0.2 && r.written != pass {
            if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.as_mut()) {
                r.written = pass;
            }
            self.keys_write();
        }
    }

    /// Écrit la prise dans la piste armée.
    fn keys_write(&mut self) {
        let Some(k) = self.keys.as_mut() else { return };
        let Some(r) = k.rec.as_mut() else { return };
        r.dirty = false;
        if r.take.hits.is_empty() {
            return;
        }
        let pattern = r.take.pattern(k.drum.as_ref().map(|(_, s)| s.as_str()));
        let (d, track) = (k.deck, k.track.clone());
        self.write_track(d, &track, &pattern);
    }

    /// Remplace le motif de la piste `track` du set de `d`.
    fn write_track(&mut self, d: usize, track: &str, pattern: &str) -> bool {
        let Some(path) = self.decks[d].as_ref().map(|f| f.path.clone()) else { return false };
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        let Some(row) = crate::steps::rows(&src).into_iter().find(|r| r.name == track) else {
            say(format!("  clavier : la piste `{track}` a disparu du set"));
            return false;
        };
        if row.pattern == pattern {
            return true;
        }
        match self.save_set_src(d, &crate::steps::replace(&src, &row, pattern)) {
            Ok(()) => true,
            Err(e) => {
                say(format!("  ✗ clavier : {e}"));
                false
            }
        }
    }

    /// `clavier` : où joue le clavier, son entrée, l'enregistrement, et les entrées MIDI.
    pub fn keys_show(&self) {
        match &self.keys {
            Some(k) => {
                let rec = k.rec.as_ref().map(|r| format!(" · ● boucle de {} mesure(s), {} note(s)", r.take.bars, r.take.notes())).unwrap_or_default();
                let harm = match (k.harm, k.harm_key) {
                    (crate::clavier::Harm::Libre, _) => String::new(),
                    (h, Some(t)) => format!(" · {} en {}", h.label(), t.name()),
                    (h, None) => format!(" · {} sur le morceau", h.label()),
                };
                say(format!("  🎹 clavier → `{}` du deck {}{harm}{rec}", k.track, deck_letter(k.deck)));
            }
            None => say("  clavier : off — `clavier a lead [saw]` le fait jouer la piste `lead` du set de A (créée au besoin)"),
        }
        match &self.keys_in {
            Some((_, n)) => say(format!("  entrée : {n}")),
            None => {
                let names: Vec<String> = midir::MidiInput::new("platine").map(|mi| mi.ports().iter().map(|p| mi.port_name(p).unwrap_or_default()).collect()).unwrap_or_default();
                if names.is_empty() {
                    say("  entrées MIDI : aucune");
                } else {
                    say(format!("  entrées MIDI (`clavier port N`) : {}", names.iter().enumerate().map(|(i, n)| format!("{i}: {n}")).collect::<Vec<_>>().join(" · ")));
                }
            }
        }
    }

    // ─── Liste d'achats et import des achats ────────────────────────────────

    /// Relit la liste d'achats (un import Spotify l'a peut-être changée), en sort ce que la
    /// bibliothèque contient maintenant, et réécrit la page du dossier de musique.
    pub fn achats_refresh(&mut self) {
        self.achats = crate::achats::Achats::load(&crate::library::Crate::dir());
        if !self.library.is_empty() && !self.scanning {
            for got in self.achats.settle(&self.library) {
                say(format!("  ✓ arrivé dans ta bibliothèque : {got} — sorti de la liste d'achats"));
            }
        }
        self.achats_publish();
    }

    /// Garde la liste et écrit « liste-achats.html » dans le dossier de musique ; rend la page.
    fn achats_publish(&self) -> Option<PathBuf> {
        let _ = self.achats.save(&crate::library::Crate::dir());
        let root = PathBuf::from(self.music_root.as_ref()?.to_string_lossy().trim_start_matches(r"\\?\"));
        let page = root.join("liste-achats.html");
        // Pas de page tant qu'il n'y a jamais rien eu à acheter.
        if self.achats.items.is_empty() && !page.exists() {
            return None;
        }
        let inbox = self.inbox_dir.clone();
        match std::fs::write(&page, self.achats.html(inbox.as_deref(), Some(&root))) {
            Ok(()) => Some(page),
            Err(e) => {
                say(format!("  ✗ liste d'achats : {} : {e}", page.display()));
                None
            }
        }
    }

    /// `achats` : la liste, numérotée pour `achats retire N`.
    pub fn achats_show(&self) {
        let wanted = self.achats.wanted();
        if wanted.is_empty() {
            say("  liste d'achats vide : importe une playlist Spotify (`spotify import N`) — ses morceaux absents de ta bibliothèque y arrivent");
            return;
        }
        say(format!("  liste d'achats : {} morceau(x) — `achats page` ouvre les liens Bandcamp / Beatport", wanted.len()));
        for (i, w) in wanted.iter().enumerate().take(30) {
            say(format!("  {:>3}. {}   ({})", i + 1, w.label(), w.sources.join(", ")));
        }
        if wanted.len() > 30 {
            say(format!("       … et {} autre(s) sur la page", wanted.len() - 30));
        }
        let auto = match &self.inbox_dir {
            Some(d) => format!("import automatique : ce qui arrive dans {} est rangé dans ta musique", d.display()),
            None => "import automatique coupé (`achats import on`)".into(),
        };
        say(format!("  {auto}"));
    }

    pub fn achats_page(&self) {
        match self.achats_publish() {
            Some(p) => {
                say(format!("  liste d'achats : {}", p.display()));
                crate::spotify::open_browser(&p.to_string_lossy());
            }
            None if self.music_root.is_none() => say("  pas de dossier de musique : choisis-le d'abord (`music D:\\mix`)"),
            None => say("  liste d'achats vide : rien à ouvrir"),
        }
    }

    pub fn achats_ignore(&mut self, n: usize) {
        match self.achats.ignore(n) {
            Some(name) => {
                say(format!("  « {name} » retiré de la liste d'achats (il ne reviendra pas aux prochaines synchros)"));
                self.achats_publish();
            }
            None => say(format!("  pas de n° {n} dans la liste d'achats (`achats` pour la voir)")),
        }
    }

    /// Import automatique au démarrage, sauf s'il a été coupé (`achats import off`).
    pub fn import_auto(&mut self) {
        let off = std::fs::read_to_string(media::data_dir().join("import-auto.txt")).is_ok_and(|s| s.trim() == "off");
        if !off && self.music_root.is_some() {
            self.import_on(false);
        }
    }

    fn import_remember(on: bool) {
        let _ = std::fs::create_dir_all(media::data_dir());
        let _ = std::fs::write(media::data_dir().join("import-auto.txt"), if on { "on" } else { "off" });
    }

    pub fn import_on(&mut self, remember: bool) {
        if remember {
            Control::import_remember(true);
        }
        if self.inbox.is_some() {
            self.import_status();
            return;
        }
        let Some(root) = self.music_root.clone() else {
            say("  import automatique : choisis d'abord ton dossier de musique (`music D:\\mix`)");
            return;
        };
        let Some(dir) = crate::achats::downloads_dir() else {
            say("  ✗ import automatique : dossier Téléchargements introuvable (`achats import CHEMIN` reste possible)");
            return;
        };
        let me = self.me.clone();
        match crate::achats::watch(&dir, move |p| import_paths(&me, vec![p], false)) {
            Ok(w) => {
                self.inbox = Some(w);
                say(format!(
                    "  ⬇ import automatique : archives Bandcamp et morceaux Beatport téléchargés dans {} → rangés dans {} (copiés, l'original reste)",
                    dir.display(),
                    root.to_string_lossy().trim_start_matches(r"\\?\")
                ));
                self.inbox_dir = Some(dir);
                self.achats_publish();
            }
            Err(e) => say(format!("  ✗ import automatique : {e}")),
        }
    }

    pub fn import_off(&mut self) {
        Control::import_remember(false);
        self.inbox = None;
        self.inbox_dir = None;
        say("  import automatique coupé (`achats import on` pour le remettre)");
        self.achats_publish();
    }

    pub fn import_status(&self) {
        match &self.inbox_dir {
            Some(d) => say(format!("  import automatique : surveille {} · {} rangement(s) cette session", d.display(), self.imported.len())),
            None => say("  import automatique coupé (`achats import on`)"),
        }
        for l in self.imported.iter().rev().take(5) {
            say(format!("    {l}"));
        }
    }

    /// `achats import CHEMIN` : un fichier, ou les archives et morceaux d'un dossier (sans sous-dossiers).
    pub fn import_now(&self, path: &Path) {
        if self.music_root.is_none() {
            say("  choisis d'abord ton dossier de musique (`music D:\\mix`)");
            return;
        }
        let paths: Vec<PathBuf> = if path.is_dir() {
            std::fs::read_dir(path)
                .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && crate::achats::classify(p) != crate::achats::Arrival::Skip).collect())
                .unwrap_or_default()
        } else if path.is_file() {
            vec![path.to_path_buf()]
        } else {
            say(format!("  ✗ introuvable : {}", path.display()));
            return;
        };
        if paths.is_empty() {
            say(format!("  rien à ranger dans {} (archives .zip ou morceaux)", path.display()));
            return;
        }
        say(format!("  ⬇ rangement de {} fichier(s)…", paths.len()));
        let me = self.me.clone();
        thread::spawn(move || import_paths(&me, paths, true));
    }

    /// Des morceaux viennent d'être rangés (et analysés) : ils entrent dans la bibliothèque,
    /// la liste d'achats se met à jour, les listes Spotify aussi (si connecté).
    fn imported_add(&mut self, root: &Path, files: &[PathBuf], from: &str) {
        if self.music_root.as_deref() == Some(root) {
            for f in files {
                if !self.library.iter().any(|e| e.path == *f) {
                    self.library.push(crate::library::Entry::new(root, f.clone()));
                }
            }
            self.library.sort_by_key(|e| crate::library::fold(&e.path.to_string_lossy()));
        }
        if self.imported.len() >= 20 {
            self.imported.pop_front();
        }
        self.imported.push_back(format!("{from} → {} morceau(x)", files.len()));
        self.achats_refresh();
        if crate::spotify::connected() {
            self.spotify_sync();
        }
    }

    // ─── Pads et effets rythmiques ──────────────────────────────────────────

    /// Charge les sons de tous les pads (en arrière-plan) et les envoie au moteur.
    pub fn load_pads(&mut self) {
        self.pads = crate::pads::load();
        self.render_pads((0..crate::pads::PADS).collect());
    }

    fn render_pads(&self, which: Vec<usize>) {
        for &n in &which {
            self.note_pad(n);
        }
        let (tx, sr) = (self.tx.clone(), self.sr);
        let list: Vec<(usize, Option<crate::pads::Source>)> = which.into_iter().map(|n| (n, self.pads[n].clone())).collect();
        thread::spawn(move || {
            for (n, src) in list {
                let bars = src.as_ref().map_or(0.0, crate::pads::Source::bars);
                let audio = match src.map(|s| (s.label(), s.render(sr))) {
                    Some((_, Ok(a))) => Some(Arc::new(a)),
                    Some((label, Err(e))) => {
                        say(format!("  ✗ pad {} (« {label} ») : {e}", n + 1));
                        None
                    }
                    None => None,
                };
                let _ = tx.send(Cmd::PadLoad { n, audio, bars });
            }
        });
    }

    /// Déclenche le pad `n` (1 … 8).
    pub fn pad(&self, n: usize) {
        match self.pads.get(n.wrapping_sub(1)) {
            Some(Some(_)) => {
                let _ = self.tx.send(Cmd::Pad(n - 1));
            }
            _ => say(format!("  pad {n} vide : `pad {n} fichier.wav` (ou airhorn, sirene)")),
        }
    }

    /// Met un son sur le pad `n` (None : le vide) et garde l'affectation.
    pub fn set_pad(&mut self, n: usize, src: Option<crate::pads::Source>) {
        let Some(slot) = self.pads.get_mut(n.wrapping_sub(1)) else { return };
        let src = match src {
            Some(crate::pads::Source::File(p)) => match std::fs::canonicalize(&p) {
                Ok(p) if media::is_media(&p) => Some(crate::pads::Source::File(p)),
                _ => {
                    say(format!("  ✗ fichier audio introuvable : {}", p.display()));
                    return;
                }
            },
            Some(crate::pads::Source::Loop { path, bars }) => match std::fs::canonicalize(&path) {
                Ok(path) if media::is_media(&path) => Some(crate::pads::Source::Loop { path, bars }),
                _ => {
                    say(format!("  ✗ fichier audio introuvable : {}", path.display()));
                    return;
                }
            },
            s => s,
        };
        say(match &src {
            Some(s) => format!("  pad {n} : {}", s.label()),
            None => format!("  pad {n} vidé"),
        });
        *slot = src;
        crate::pads::save(&self.pads);
        self.render_pads(vec![n - 1]);
    }

    /// `sample 5 4` : enregistre les 4 prochaines mesures du master dans le pad 5 (boucle calée).
    pub fn sample(&mut self, n: usize, bars: f32, shared: &Shared) {
        if !(1..=crate::pads::PADS).contains(&n) {
            say("  sample N [mesures] : pad 1 à 8");
            return;
        }
        if !shared.running.load(Ordering::Relaxed) {
            say("  sample : rien ne joue — le sampler enregistre ce qui sort, à partir de la prochaine mesure");
            return;
        }
        let bars = bars.clamp(0.25, 16.0);
        // Place réservée ici : le thread audio n'alloue jamais (marge pour un tempo qui ralentit).
        let secs = bars as f64 * 240.0 / (shared.bpm() as f64).max(20.0);
        let buf = Vec::with_capacity(((secs * 1.25 + 0.5) * self.sr as f64) as usize * 2);
        let _ = self.tx.send(Cmd::Capture { pad: n - 1, bars, buf });
        let start = shared.pos_now().floor() as i64 + 2;
        say(format!("  ● pad {n} : j'enregistre {} à partir de la mesure {start}…", bars_label(bars)));
    }

    /// Fin d'une capture : WAV gardé dans le dossier de Platine, pad en boucle, prêt à lancer.
    pub fn captured(&mut self, pad: usize, bars: f32, buf: Vec<f32>, sr: f32) {
        let n = pad + 1;
        if buf.len() < 2 * (sr as usize / 20) {
            say(format!("  ✗ pad {n} : capture trop courte (le master s'est arrêté ?)"));
            return;
        }
        let path = media::data_dir().join("pads").join(format!("sample {n}.wav"));
        let write = || -> Result<(), String> {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
            let spec = hound::WavSpec { channels: 2, sample_rate: sr as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
            let mut w = hound::WavWriter::create(&path, spec).map_err(|e| e.to_string())?;
            for x in &buf {
                w.write_sample(*x).map_err(|e| e.to_string())?;
            }
            w.finalize().map_err(|e| e.to_string())
        };
        // Les boucles d'une mesure ou plus restent des boucles ; moins, un coup unique (un « stab »).
        let loop_bars = (bars >= 1.0).then(|| bars.round() as u32);
        match write() {
            Ok(()) => {
                self.pads[pad] = Some(match loop_bars {
                    Some(b) => crate::pads::Source::Loop { path: path.clone(), bars: b },
                    None => crate::pads::Source::File(path.clone()),
                });
                crate::pads::save(&self.pads);
                self.note_pad(pad);
            }
            Err(e) => say(format!("  ⚠ pad {n} : pas gardé sur le disque ({e}), mais jouable ce soir")),
        }
        let audio = Arc::new(media::Audio { data: buf, sr });
        let _ = self.tx.send(Cmd::PadLoad { n: pad, audio: Some(audio), bars: loop_bars.map_or(0.0, |b| b as f32) });
        let how = if loop_bars.is_some() { "boucle calée sur le tempo : `pad N` (ou Ctrl+F) la lance et l'arrête" } else { "coup unique" };
        say(format!("  ✓ pad {n} : {} enregistrée{} — {how}", bars_label(bars), if bars > 1.0 { "s" } else { "" }));
    }

    pub fn show_pads(&self) {
        let v: Vec<String> = self.pads.iter().enumerate().map(|(i, s)| format!("{}:{}", i + 1, s.as_ref().map_or("—".into(), |s| s.label()))).collect();
        say(format!("  pads (Ctrl+F1…F8, `pad N`) : {}   · volume {:.0}%", v.join("  "), self.pad_vol * 100.0));
    }

    /// Règle un effet du rack du master (None : on garde) et l'annonce si `say_it`.
    pub fn set_mfx(&mut self, slot: usize, on: Option<bool>, amt: Option<f32>, beats: Option<f32>, say_it: bool) {
        let Some(u) = self.mfx.get_mut(slot) else { return };
        u.0 = on.unwrap_or(u.0);
        u.1 = amt.unwrap_or(u.1).clamp(0.0, 1.0);
        u.2 = beats.unwrap_or(u.2).clamp(1.0 / 16.0, 32.0);
        let (on, amt, beats) = *u;
        let _ = self.tx.send(Cmd::MasterFx { slot, on, amt, beats });
        if say_it {
            let name = crate::engine::MFX[slot].0;
            say(if on { format!("  effet {name} : {:.0} %, {}", amt * 100.0, fx_time(beats)) } else { format!("  effet {name} coupé") });
        }
    }

    /// `effet` : l'état du rack.
    pub fn show_mfx(&self) {
        let v: Vec<String> = self.mfx.iter().zip(crate::engine::MFX).map(|((on, amt, beats), (name, _))| if *on { format!("{name} {:.0} % · {}", amt * 100.0, fx_time(*beats)) } else { format!("{name} —") }).collect();
        say(format!("  effets du master : {}   (`effet echo 0.5`, `effet echo time 3/4`, `effet echo off`, `effet off`)", v.join("  ")));
    }

    pub fn set_pad_vol(&mut self, v: f32) {
        self.pad_vol = v.clamp(0.0, 2.0);
        let _ = self.tx.send(Cmd::PadVol(self.pad_vol));
    }

    /// Effet rythmique du deck : 0 aucun, 1 gate, 2 flanger ; `beats` période ; `amt` dosage.
    pub fn set_fx(&mut self, d: usize, kind: u8, beats: Option<f32>, amt: Option<f32>) {
        let (_, b, a) = self.fx[d];
        let beats = beats.unwrap_or(if kind == self.fx[d].0 { b } else if kind == 2 { 8.0 } else { 0.125 });
        self.fx[d] = (kind, beats, amt.unwrap_or(a).clamp(0.0, 1.0));
        let (kind, beats, amt) = self.fx[d];
        self.deck_cmd(d, DeckOp::Fx { kind, beats, amt });
    }

    /// Alt+F : gate → flanger → rien.
    pub fn cycle_fx(&mut self, d: usize) {
        let next = (self.fx[d].0 + 1) % 3;
        self.set_fx(d, next, None, None);
        say(format!("  {} : {}", deck_letter(d), fx_label(self.fx[d])));
    }

    /// Spinback sur N temps (le morceau s'arrête).
    pub fn spinback(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() && shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Spinback(beats));
            say(format!("  {} : spinback", deck_letter(d)));
        }
    }

    /// Décale la boucle active de N temps.
    pub fn move_loop(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() {
            if shared.deck(d).looping {
                self.deck_cmd(d, DeckOp::LoopMove(beats as f64));
            } else {
                say(format!("  {} : pas de boucle à déplacer", deck_letter(d)));
            }
        }
    }

    /// Gain (linéaire) d'un morceau sur le deck `d` : automatique + réglage du DJ.
    pub fn gain_for(&self, meta: &media::Meta, d: usize) -> f32 {
        let auto = if self.autogain { meta.gain_db.unwrap_or(0.0) } else { 0.0 };
        10f32.powf((auto + self.trim[d]) / 20.0)
    }

    /// Renvoie au moteur le gain du morceau du deck `d`.
    fn apply_gain(&self, d: usize) {
        if let Some(m) = self.media[d].as_ref().filter(|m| !m.loading) {
            self.deck_cmd(d, DeckOp::Gain(self.gain_for(&m.meta, d)));
        }
    }

    /// `gain D +2` : réglage du DJ, en dB (-12 … +12).
    pub fn set_trim(&mut self, d: usize, db: f32) {
        self.trim[d] = db.clamp(-12.0, 12.0);
        self.apply_gain(d);
        let auto = self.media[d].as_ref().and_then(|m| m.meta.gain_db).filter(|_| self.autogain);
        say(format!(
            "  {} : gain {:+.1} dB{}",
            deck_letter(d),
            self.trim[d],
            auto.map(|a| format!(" (+ automatique {a:+.1} dB)")).unwrap_or_default()
        ));
    }

    pub fn set_autogain(&mut self, on: bool) {
        self.autogain = on;
        for d in 0..DECKS {
            self.apply_gain(d);
        }
        say(if on { "  gain automatique actif : les morceaux sont ramenés au même niveau sonore" } else { "  gain automatique coupé : les morceaux jouent à leur niveau d'origine" });
    }

    /// Keylock : le pitch (ou la sync) change le tempo sans changer la hauteur.
    /// La tonalité qu'on entend sur le deck : celle du morceau, transposée.
    pub fn deck_key(&self, d: usize) -> Option<crate::key::Key> {
        self.media[d].as_ref()?.meta.tonality().map(|k| k.transpose(self.semis[d]))
    }

    /// `key b +1` : transpose le deck (sans changer son tempo).
    pub fn transpose(&mut self, d: usize, semis: i32) {
        let Some(m) = self.track(d) else { return };
        let semis = semis.clamp(-6, 6);
        let orig = m.meta.tonality();
        self.semis[d] = semis;
        self.deck_cmd(d, DeckOp::Transpose(semis));
        let key = orig.map(|k| format!(" : {} → {} ({})", k.camelot(), k.transpose(semis).camelot(), k.transpose(semis).name())).unwrap_or_default();
        say(format!("  {} : {}{key}", deck_letter(d), if semis == 0 { "tonalité d'origine".to_string() } else { format!("transposé de {semis:+} demi-ton(s)") }));
    }

    /// `key b match` (Alt+T) : la transposition (−2 … +2) qui accorde le deck au morceau qui joue.
    /// Encore une fois (déjà transposé) : retour à la tonalité d'origine.
    pub fn key_match(&mut self, d: usize, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        if self.semis[d] != 0 {
            self.transpose(d, 0);
            return;
        }
        let Some(mine) = m.meta.tonality() else {
            say(format!("  {} : tonalité inconnue (morceau pas encore analysé)", deck_letter(d)));
            return;
        };
        let other = self.mix_target(shared).filter(|(o, _)| *o != d).and_then(|(_, t)| t.key);
        let Some(playing) = other else {
            say(format!("  {} : rien d'autre ne joue — rien à quoi s'accorder", deck_letter(d)));
            return;
        };
        match mine.best_shift(&playing) {
            (0, sc) if sc >= 0.85 => say(format!("  {} : {} se mixe déjà avec {} — rien à changer", deck_letter(d), mine.camelot(), playing.camelot())),
            (0, _) => say(format!("  {} : aucune transposition de ±2 demi-tons n'accorde {} avec {}", deck_letter(d), mine.camelot(), playing.camelot())),
            (s, _) => self.transpose(d, s),
        }
    }

    pub fn set_keylock(&mut self, d: usize, on: Option<bool>) {
        let on = on.unwrap_or(!self.keylock[d]);
        self.keylock[d] = on;
        self.deck_cmd(d, DeckOp::Keylock(on));
        say(format!("  {} : keylock {}", deck_letter(d), if on { "actif (la hauteur ne bouge pas)" } else { "coupé (la hauteur suit le tempo, comme un vinyle)" }));
    }

    /// Jog : en lecture, freine / pousse ; à l'arrêt, déplace la tête de lecture.
    pub fn jog(&mut self, d: usize, delta: i32, shared: &Shared) {
        if shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Bend(delta as f64 * 0.004));
        } else {
            self.deck_cmd(d, DeckOp::Scrub(delta as f64 * 0.01));
        }
    }

    /// Corrige la grille d'un morceau (et la garde pour les prochaines fois).
    fn set_grid(&mut self, d: usize, bpm: f64, first_beat: f64) {
        let Some(m) = self.media[d].as_mut() else { return };
        m.meta.bpm = bpm.clamp(20.0, 400.0);
        m.meta.first_beat = first_beat.max(0.0);
        m.meta.manual = true;
        media::save_meta(&m.path, &m.meta);
        if let Some(w) = &m.wave {
            m.parts = Some(Arc::new(crate::structure::analyse(w, &m.meta, m.secs)));
        }
        let (path, meta) = (m.path.clone(), m.meta.clone());
        for e in self.library.iter_mut().filter(|e| e.path == path) {
            e.meta = Some(meta.clone());
        }
        let (bpm, first_beat) = (m.meta.bpm, m.meta.first_beat);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Grid { bpm, first_beat } });
        say(format!("  {} : grille {bpm:.2} bpm, 1er temps à {first_beat:.3} s", deck_letter(d)));
        if self.autocue {
            self.place_auto_cues(d);
        }
    }

    /// `grid D bpm 128 | here | +10 | -10 | x2 | /2`
    fn grid(&mut self, d: usize, args: &[&str], shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let (bpm, first) = (m.meta.bpm, m.meta.first_beat);
        let bar = 240.0 / bpm;
        let num = |s: &str| s.replace(',', ".").parse::<f64>().ok();
        match args {
            ["bpm", v] => match num(v) {
                Some(b) if b > 20.0 => self.set_grid(d, b, first),
                _ => say("  usage : grid D bpm 127.5"),
            },
            // La position actuelle devient un premier temps de mesure.
            ["here" | "ici"] => {
                let secs = shared.deck(d).secs;
                self.set_grid(d, bpm, secs.rem_euclid(bar));
            }
            ["x2"] => self.set_grid(d, bpm * 2.0, first),
            ["/2"] => self.set_grid(d, bpm / 2.0, first),
            [v] if v.starts_with('+') || v.starts_with('-') => match num(v) {
                Some(ms) => self.set_grid(d, bpm, (first + ms / 1000.0).rem_euclid(bar)),
                None => say("  usage : grid D +10 (ms)"),
            },
            _ => say("  usage : grid D bpm 128 | here | +10 | -10 | x2 | /2"),
        }
    }

    /// Le maître suit ce morceau (tempo et phase), joué au pitch : on mixe « à l'ancienne ».
    fn set_leader(&mut self, d: Option<usize>) {
        if let Some(d) = d {
            if self.track(d).is_none() {
                return;
            }
            self.deck_cmd(d, DeckOp::Sync(false));
            say(format!("  le tempo de Platine suit le deck {} (pitch, jog) — `master off` pour arrêter", deck_letter(d)));
        } else {
            say("  le tempo de Platine redevient libre");
        }
        let _ = self.tx.send(Cmd::Leader(d));
    }

    // ─── Contrôleur : apprentissage ─────────────────────────────────────────

    /// Démarre l'apprentissage du contrôleur, qui écrit ses `map` dans un fichier.
    pub fn learn_start(&mut self) {
        let path = self.map_path.clone().unwrap_or_else(|| {
            let dir = self.decks[0].as_ref().and_then(|d| d.path.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
            dir.join("controleur.map")
        });
        say(format!("  apprentissage du contrôleur → {} ; « skip » passe une commande, « learn stop » termine", path.display()));
        self.learn = Some(Learn { steps: learn_steps(), i: 0, got: Vec::new(), path, last: None });
        self.learn_prompt();
    }

    fn learn_prompt(&self) {
        if let Some(l) = &self.learn
            && let Some(a) = l.steps.get(l.i)
        {
            say(format!("  [{}/{}] touche : {}", l.i + 1, l.steps.len(), describe_action(a)));
        }
    }

    pub fn learn_skip(&mut self) {
        if let Some(l) = self.learn.as_mut() {
            l.i += 1;
            if l.i >= l.steps.len() {
                self.learn_finish();
            } else {
                self.learn_prompt();
            }
        }
    }

    fn learn_capture(&mut self, src: lang::MidiSrc, ch: u8) {
        let Some(l) = self.learn.as_mut() else { return };
        if l.last.is_some_and(|(s, c, t)| s == src && c == ch && t.elapsed() < Duration::from_millis(800)) {
            return;
        }
        let Some(a) = l.steps.get(l.i).cloned() else { return };
        let is_button = matches!(src, lang::MidiSrc::Note(_));
        if is_button != wants_button(&a) {
            say(format!("  (il faut un {} pour celle-ci — « skip » pour passer)", if wants_button(&a) { "bouton" } else { "potard, fader ou jog" }));
            return;
        }
        if matches!(src, lang::MidiSrc::Bend) && !matches!(a, lang::MapAction::Pitch(..)) {
            say("  (pitch bend : seulement pour le pitch fader)");
            return;
        }
        l.last = Some((src, ch, Instant::now()));
        // Une même commande déjà prise (autre étape) : on la remplace.
        l.got.retain(|m| !(m.src == src && m.ch == Some(ch)));
        let m = lang::Mapping { src, ch: Some(ch), action: a };
        say(format!("  ✓ {}", lang::map_line(&m)));
        l.got.push(m);
        self.learn_skip();
    }

    fn learn_finish(&mut self) {
        let Some(l) = self.learn.take() else { return };
        if l.got.is_empty() {
            say("  apprentissage annulé (rien de capté)");
            return;
        }
        // On garde les affectations existantes du fichier qui ne sont pas remplacées.
        let mut all: Vec<lang::Mapping> = self.ctl_maps.iter().filter(|m| !l.got.iter().any(|g| g.src == m.src && g.ch == m.ch)).cloned().collect();
        all.extend(l.got);
        let mut text = String::from("// Contrôleur MIDI — écrit par `learn`, modifiable à la main. Chargé avec --map, ou tout seul s'il est à côté du set.\n");
        for m in &all {
            text.push_str(&lang::map_line(m));
            text.push('\n');
        }
        match std::fs::write(&l.path, text) {
            Ok(()) => say(format!("  ✓ {} affectation(s) écrite(s) dans {}", all.len(), l.path.display())),
            Err(e) => say(format!("  ✗ écriture impossible : {e}")),
        }
        self.map_path = Some(l.path);
        self.ctl_maps = all;
        self.rebuild();
    }

    /// Lit un fichier d'affectations de contrôleur.
    pub fn load_map_file(&mut self, path: &Path) -> Result<usize, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{} : {e}", path.display()))?;
        let set = lang::parse(&src, Arc::new(SampleBank::default())).map_err(|e| format!("{} : {e}", path.display()))?;
        self.ctl_maps = set.maps;
        self.map_path = Some(path.to_path_buf());
        self.rebuild();
        Ok(self.ctl_maps.len())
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
        let deck = if self.decks[self.last_deck].is_some() { self.last_deck } else { (0..DECKS).find(|&d| self.decks[d].is_some()).unwrap_or(0) };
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

    /// Message MIDI du contrôleur → action affectée par `map` (set ou fichier de contrôleur).
    pub fn on_midi(&mut self, msg: &[u8], shared: &Shared) {
        use lang::{MapAction as A, MidiSrc};
        // Clavier armé : les notes qu'aucune affectation n'utilise le font jouer.
        if self.keys.is_some()
            && self.learn.is_none()
            && let Some((k, vel, on)) = crate::clavier::note_msg(msg)
            && !self.maps.iter().any(|m| m.src == MidiSrc::Note(k))
        {
            self.key_note(k, vel, on, shared);
            return;
        }
        let Some(&status) = msg.first() else { return };
        let ch = (status & 0x0F) + 1;
        // Relâchement d'un bouton : seul le roll s'en sert (on le tient, puis on lâche).
        if let [s, n, v] = *msg
            && (s & 0xF0 == 0x80 || (s & 0xF0 == 0x90 && v == 0))
        {
            let rolls: Vec<usize> = self
                .maps
                .iter()
                .filter(|m| m.src == MidiSrc::Note(n) && m.ch.is_none_or(|c| c == ch))
                .filter_map(|m| if let A::Roll(d, _) = m.action { Some(d) } else { None })
                .collect();
            for d in rolls {
                self.roll(d, 0.0, shared);
            }
            return;
        }
        // v : valeur 7 bits ; x : position 0..1 (14 bits pour le pitch bend).
        let (src, v, x) = match *msg {
            [s, n, v] if s & 0xF0 == 0xB0 => (MidiSrc::Cc(n), v, v as f32 / 127.0),
            [s, n, v] if s & 0xF0 == 0x90 && v > 0 => (MidiSrc::Note(n), v, v as f32 / 127.0),
            [s, lsb, msb] if s & 0xF0 == 0xE0 => (MidiSrc::Bend, msb, ((msb as u32) << 7 | lsb as u32) as f32 / 16383.0),
            _ => return,
        };
        if self.monitor {
            say(match src {
                MidiSrc::Cc(n) => format!("  MIDI cc {n} = {v} (canal {ch})"),
                MidiSrc::Note(n) => format!("  MIDI note {n} vélocité {v} (canal {ch})"),
                MidiSrc::Bend => format!("  MIDI pitch bend {:.3} (canal {ch})", x),
            });
        }
        if self.learn.is_some() {
            self.learn_capture(src, ch);
            return;
        }
        // Potard « au centre » : zone morte, pour revenir vraiment au neutre.
        let bipolar = |x: f32| if (x - 0.5).abs() < 0.012 { 0.0 } else { x * 2.0 - 1.0 };
        // Comme sur une table DJ : centre = neutre, à gauche jusqu'au kill, à droite +50 %.
        const MID: f32 = 64.0 / 127.0;
        let eq_curve = |x: f32| if x <= MID { x / MID } else { 1.0 + (x - MID) / (1.0 - MID) * 0.5 };
        // Jog : valeurs relatives, centrées sur 64 (65 = +1) ou en complément à deux (1 = +1, 127 = -1).
        let rel = |v: u8| -> i32 {
            match v {
                32..=95 => v as i32 - 64,
                0..=31 => v as i32,
                _ => v as i32 - 128,
            }
        };
        let maps: Vec<lang::Mapping> = self.maps.iter().filter(|m| m.src == src && m.ch.is_none_or(|c| c == ch)).cloned().collect();
        for m in maps {
            match m.action {
                A::Filter => self.set_filter(bipolar(x)),
                A::Fader(t) => self.set_fader(&t, x),
                A::Eq(b) => self.set_eq(b, eq_curve(x)),
                A::Bpm(lo, hi) => {
                    if !self.external {
                        let _ = self.tx.send(Cmd::Bpm { bpm: lo + (hi - lo) * x, bars: 0.0 });
                    }
                }
                A::Xfade => self.set_xf(x, 0.0),
                A::CueMix => self.set_cue_mix(Some(x), false, true),
                A::CueVol => self.set_cue_vol(x * 1.5, true),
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
                A::Vol(d) => self.set_vol(d, x),
                A::DeckEq(d, b) => self.set_deck_eq(d, b, eq_curve(x)),
                A::DeckFilter(d) => self.set_deck_filter(d, bipolar(x)),
                // Pitch fader : ± range %, zone morte au centre. Une plage négative inverse le sens.
                A::Pitch(d, range) => self.deck_cmd(d, DeckOp::Pitch(bipolar(x) as f64 * range as f64 / 100.0)),
                A::Jog(d) => {
                    if let MidiSrc::Cc(_) = src {
                        self.jog(d, rel(v), shared);
                    }
                }
                A::DeckPlay(d) => self.play_deck(d, shared),
                A::CuePoint(d) => self.cue_point(d, shared),
                A::Sync(d) => self.toggle_sync(d, None, shared),
                A::Keylock(d) => self.set_keylock(d, None),
                A::Hot(d, n) => self.hot(d, n as usize, shared),
                A::Loop(d, b) => self.toggle_loop(d, b, shared),
                A::LoopScale(d, k) => self.scale_loop(d, k, shared),
                A::Echo(d) => self.toggle_echo(d),
                A::EchoOut(d) => self.echo_out(d, shared),
                A::Brake(d) => self.brake(d, 2.0, shared),
                A::Roll(d, b) => self.roll(d, b, shared),
                A::Slip(d) => self.set_slip(d, None),
                A::KeySync(d) => self.key_match(d, shared),
                A::Pad(n) => self.pad(n as usize),
                A::Sample(n, b) => self.sample(n as usize, b as f32, shared),
                A::Spinback(d) => self.spinback(d, 1.0, shared),
                A::Fx(d, k) => {
                    let k = if self.fx[d].0 == k { 0 } else { k };
                    self.set_fx(d, k, None, None);
                }
                A::FxAmt(d) => {
                    let k = self.fx[d].0;
                    self.set_fx(d, k, None, Some(x));
                }
                A::Jump(d, b) => self.jump(d, b, shared),
            }
        }
    }

    /// LED du contrôleur : état voulu de chaque bouton affecté (statut Note On, note, allumé).
    /// `blink` : phase du clignotement (play en attente, cue hors de son point).
    pub fn led_states(&self, shared: &Shared, blink: bool) -> Vec<([u8; 2], bool)> {
        use lang::{MapAction as A, MidiSrc};
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|t| !t.loading);
        let running = shared.running.load(Ordering::Relaxed);
        let mut out: Vec<([u8; 2], bool)> = Vec::new();
        for m in &self.maps {
            let MidiSrc::Note(n) = m.src else { continue };
            let key = [0x90 | (m.ch.unwrap_or(1).clamp(1, 16) - 1), n];
            let on = match &m.action {
                A::DeckPlay(d) => {
                    let v = shared.deck(*d);
                    v.playing || (blink && (v.waiting || loaded(*d)))
                }
                A::CuePoint(d) => {
                    let v = shared.deck(*d);
                    let at_cue = self.media[*d].as_ref().is_some_and(|t| (v.secs - t.meta.cue).abs() < 0.05);
                    loaded(*d) && !v.playing && (at_cue || blink)
                }
                A::Sync(d) => loaded(*d) && shared.deck(*d).sync,
                A::Keylock(d) => self.keylock[*d],
                A::Hot(d, k) => {
                    let i = (*k as usize).clamp(1, 8) - 1;
                    self.auto_cues[*d][i].is_some() || self.media[*d].as_ref().is_some_and(|t| t.meta.hot[i].is_some())
                }
                A::Loop(d, _) | A::LoopScale(d, _) => shared.deck(*d).looping,
                A::Echo(d) => self.echo[*d] > 0.0,
                A::Roll(d, _) => shared.deck(*d).rolling,
                A::Slip(d) => self.slip[*d],
                A::KeySync(d) => self.semis[*d] != 0,
                A::Fx(d, k) => self.fx[*d].0 == *k,
                A::Pad(n) => shared.pads_on.load(Ordering::Relaxed) & (1 << (n.saturating_sub(1))) != 0,
                A::Mute(t) => self.mutes.contains(t),
                A::Solo(t) => self.solo.as_ref() == Some(t),
                A::Kill(b) => self.eq[*b] < 0.01,
                // Bat la mesure : un flash sur chaque temps.
                A::Tap => running && (shared.pos_now() * 4.0).fract() < 0.15,
                A::Play => running,
                A::Scene(s) => self.scene.as_ref() == Some(s),
                A::Cue(t) => match self.cue {
                    CueTarget::Deck(d) => deck_of(t) == Some(d),
                    CueTarget::Track(h) => name_hash(t) == h,
                    CueTarget::Off => false,
                },
                _ => false,
            };
            // Deux affectations sur le même bouton : allumé si l'une des deux l'est.
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some((_, v)) => *v |= on,
                None => out.push((key, on)),
            }
        }
        out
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

/// Range des téléchargements dans le dossier de musique, les analyse (tempo, tonalité) sans
/// tenir la console, puis les fait entrer dans la bibliothèque. `manual` : dire aussi les refus.
fn import_paths(me: &Weak<Mutex<Control>>, paths: Vec<PathBuf>, manual: bool) {
    let Some(root) = me.upgrade().and_then(|c| c.lock().unwrap().music_root.clone()) else { return };
    let shown = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    for p in paths {
        let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        match crate::achats::import(&p, &root) {
            Ok(files) if files.is_empty() => {
                if manual {
                    say(format!("  · {name} : rien de nouveau (déjà rangé, pas un morceau, ou moins de 1,5 Mo)"));
                }
            }
            Ok(files) => {
                let dir = files[0].parent().map(shown).unwrap_or_default();
                say(format!("  ⬇ « {name} » : {} morceau(x) rangé(s) dans {dir} — analyse du tempo et de la tonalité…", files.len()));
                for f in &files {
                    if let Err(e) = media::prepare(f, false) {
                        say(format!("  ✗ {} : {e}", shown(f)));
                    }
                }
                let Some(c) = me.upgrade() else { return };
                c.lock().unwrap().imported_add(&root, &files, &name);
                say(format!("  ✓ « {name} » : prêt à mixer ({} morceau(x))", files.len()));
            }
            Err(e) => say(format!("  ✗ {name} : {e}")),
        }
    }
}

pub const HELP: &str = "\
Commandes (le fichier reste la source de vérité : ce sont des « boutons » de live)
  bpm 130 | bpm 130 8      tempo immédiat | rampe sur 8 mesures
  filter -0.5 (f)          filtre DJ du master : <0 passe-bas, >0 passe-haut, 0 neutre
  tap                      tap tempo (4 frappes en rythme : tempo + calage des temps)
  nudge 10 | nudge -10     pousse / retient la lecture de N ms (sans changer le tempo)
  kill low|mid|high        coupe / rétablit une bande de l'isolateur du master
  eq low 0.5 | eq reset    gain d'une bande du master (0 … 1.5) | tout au neutre
  mute kick hats b.kick    unmute kick | unmute all   (b. c. d. = pistes des decks B, C, D)
  fader bass 0.6           volume de live d'une piste (0..1)
  load b suite.dj          charge un set, un morceau (mp3, flac, wav…) ou « input » sur un deck | eject b
  xf 0.5 | xf b 16         crossfader : position 0 (A) … 1 (B) | fondu vers B en 16 mesures
  scene drop | scene all   lance une scène du set à la prochaine mesure | toutes les pistes
  cue b | cue kick | cue off  pré-écoute au casque (avec --cue <sortie>)
  cuemix 0.3 | cuemix split dosage casque : 0 = pré-écoute seule, 1 = master | split : pré-écoute à gauche, master à droite
  cuevol 0.8               volume du casque (0 … 1.5)
  sortie | sortie 2 | sortie défaut   sorties audio | change la sortie principale en direct (numéro ou nom, retenue)
  casque 3 | casque off    sortie du casque en direct (retenue pour la prochaine fois)
Console (D = deck a, b, c ou d)
  vol D 0.8                volume de la tranche
  eq D low 0 | eq D reset  EQ de la tranche | kill D low : coupe / rétablit
  filter D -0.4            filtre de la tranche
  assign D a|b|thru        côté du crossfader (par défaut : A → a, B → b, C et D hors crossfader)
Morceaux
  play D | pause D         lecture / pause (synchronisé : part sur le bon temps du maître)
  cp D                     bouton CUE : à l'arrêt pose le point de cue, en lecture y revient
  hot D 1 | hot D 1 del    hot cue : le pose s'il est libre, sinon y saute | l'efface
  loop D 4 | loop D off    boucle de 4 temps | sortie de boucle (loop D : taille réglée, 4 au départ)
  loop D /2 | loop D x2    boucle active divisée / doublée (sans boucle : règle la taille)
  loop D move 4            décale la boucle de 4 temps (-4 : en arrière)
  jump D 16 | jump D -16   saut de 16 temps en avant / en arrière (jump D | jump D - : taille réglée)
  jump D drop|break|outro  saute à la prochaine section, à la même place dans la mesure (reste en phase)
  struct D                 structure du morceau : intro, breaks, drops, outro (mesures)
  cues D | cues D auto|clear cues : les tiens (★) et les automatiques (un par section, sur les emplacements libres)
  autocue on|off           poser les cues automatiques au chargement (actif au départ)
  loopsize 8 | jumpsize 32 tailles par défaut de la boucle et du saut (Alt+L, Alt+↑/↓)
  echo D [on|off|0.5]      écho calé sur le tempo, après le fader (la traîne continue quand on coupe)
  echo D time 3/4          retard de l'écho en temps (1/4, 1/2, 3/4, 1…)
  echo D out               echo out : écho à fond, le morceau s'arrête sur le temps suivant
  brake D [2]              freinage vinyle sur 2 temps (le morceau s'arrête)
  fx D gate 1/8 | fx D off effet rythmique calé sur le tempo : gate (coupe le son en rythme) ou flanger 8 (balayage sur 8 temps)
  fx D 0.6                 dosage de l'effet (Alt+F : gate → flanger → rien)
  spinback D [1]           le disque lancé en arrière jusqu'à l'arrêt (Alt+W)
  effet echo|reverb|phaser|flanger|filtre [on|off|0.5] [3/4]  rack d'effets du master, calés sur le tempo (Ctrl+1…5) | effet : état | effet off
  effet echo time 1/2      retard de l'écho, période du phaser, du flanger ou du filtre (en temps)
  pad 1 | pads | padvol 0.8  déclenche un pad (Ctrl+F1…F8) | liste | volume
  pad 3 jingle.wav         met un son sur le pad 3 (airhorn, sirene : sons fournis) | pad 3 off
  sample 5 [4]             sampler : enregistre les 4 prochaines mesures du master dans le pad 5, rejouées en boucle calée (Ctrl+Maj+F5)
  pad 3 loop 4 boucle.wav  met une boucle de 4 mesures sur le pad 3, jouée calée sur le tempo
  mix a b [16] | mix b     transition de A vers B sur 16 mesures : B part calé, crossfader en fondu, basses échangées à mi-chemin, A s'arrête
  mix cancel | mixbars 8   arrête la transition | longueur par défaut
  tr KIND [D] [D] [N]      transition en un geste (N mesures) : fondu basses filtre echo boucle roll drop hachage jet reverb pont frein spinback coupure
  tr stems [D] [N]         passage couche par couche : batterie, puis basse, mélodie et voix du suivant (stems des deux decks)
  tr auto [D]              Platine choisit selon les deux morceaux (tempo, tonalités, énergie, intro / outro) et dit pourquoi
  automix [on|off|liste]   enchaîne seul (la file d'attente, sinon les suggestions, ou une liste) pendant que tu fais une pause
  file | file add [D|N]    file d'attente de la soirée | ajoute le morceau du deck D (ou le n° N de find / suggest)
  file ordre | suivant [D] ordonne (tempo, tonalité, énergie qui monte) | charge le suivant
  file auto on|off         le deck d'en face reçoit le suivant dès qu'il est libre | file del N | move N M | clear
  pilote [on|off|?]        PILOTE AUTOMATIQUE : Platine choisit, charge, cale et enchaîne seule (style doux|equilibre|energique, fx 0..3)
  pilote maintenant|prolonger|autre   enchaîner tout de suite | 8 mesures de plus | un autre morceau
  plan 120 [courbe] [@L]   plan de soirée : 120 min qui suivent la courbe (montee, plateau, vague), dans la file | plan | plan off
  ecran                    écran public (projecteur, TV) : visuels qui suivent la musique, titre, QR des demandes
  slip D [on|off]          mode slip : après une boucle ou un roll, le morceau reprend où il en serait
  roll D 1/4 | roll D off  roll : boucle courte tenue, puis retour en place (Alt+R, ou un pad : map note N roll a 1/4)
  quantize on|off          cues et hot cues posés sur le temps le plus proche (actif)
  sync D [on|off]          calé sur le tempo et la phase du maître (ou joue au pitch)
  pitch D 2.5              pitch en % (sync coupée)
  key D [on|off]           keylock : le tempo change sans changer la hauteur (actif par défaut)
  key D +1 | key D match   key sync : transpose de ±N demi-tons sans changer le tempo | match : s'accorde au morceau qui joue (Alt+T) | key D 0
  gain D +2 | gain D 0      gain du morceau en dB, en plus du gain automatique
  autogain on|off          gain automatique : tous les morceaux au même niveau sonore (actif)
  tracklist                morceaux passés ce soir (notés après 30 s dans la salle, fichier dans l'historique)
  bilan                    bilan de la soirée : transitions hors phase, tonalités qui se heurtent, sauts de niveau, limiteur
  coach [on|off]           note sur 10 chaque transition (calage, basses superposées, creux ou bosse de niveau, tonalités) + conseil
  demandes on|off|qr       demandes du public : page sur le réseau local (QR code), les invités proposent et votent
  demandes [load D N|ok N|del N|clear]  la liste (plus demandées d'abord) | charge la #N | jouée | retirée | tout effacer
  suggest                  ce qui se mixe le mieux après le morceau qui joue (tempo, tonalité, pas encore joué)
  list | list NOM          listes de morceaux | contenu d'une liste (numéroté pour `load b 3`)
  list add NOM [D|N]       ajoute le morceau du deck D (ou le n° N de find / suggest) | list del NOM N
  list new NOM             crée une liste vide (dans la fenêtre : glisse des morceaux dessus)
  spotify | spotify import N  tes playlists Spotify | en faire une liste Platine (connexion : `platine spotify login`)
  spotify import likes     tes titres likés → liste « Titres likés » (si Spotify refuse : refais `platine spotify login` une fois)
  spotify sync             réimporte les playlists modifiées sur Spotify, et celles qui avaient des manquants
  spotify export           la tracklist de ce soir → playlist Spotify privée
  spotify live [prive|off] playlist de la soirée remplie en direct à chaque morceau noté (publique par défaut, QR code) | `spotify live ?`
  achats                   liste d'achats : les morceaux de tes playlists Spotify absents de ta bibliothèque | `achats page` : la page Bandcamp / Beatport
  achats retire N | maj     ne plus proposer le n° N | relire la bibliothèque (et Spotify) pour sortir ce qui est arrivé
  achats import [on|off|?]  import automatique : archives Bandcamp et fichiers Beatport téléchargés → rangés dans ta musique et analysés
  achats import CHEMIN      range tout de suite un fichier ou un dossier déjà téléchargé
  stems a | stems file       sépare le morceau de A en voix, batterie, basse, mélodie (en fond, gardé en cache) | prépare la file d'attente
  stem a acapella|instru|tout  voix seule | sans la voix | tout le morceau
  stem a voix off|on|solo|0.5  un stem coupé, rétabli, seul ou dosé (batterie, basse, melodie aussi) | `stems` : état, `stems stop`, `stems vider`
  capture a [4] [voix] [pad 5|set]  la phrase en cours de A (ou un seul stem), prise dans le fichier : boucle calée sur un pad, ou sample + piste du set .dj
  mashup [a b] | mashup ? | off la voix de A sur l'instru de B (tempo, tonalité, phrase calés) | idées dans la bibliothèque | retour
  transcris a [4]          batterie, basse, accords, mélodie et chant de la phrase en cours, en set .dj calé sur le morceau, chargé sur un deck libre
  essai [fondu] [a b] [16]  répète la transition dans le casque (rendue depuis l'état d'ici, la salle n'entend rien) | essai stop
  pontcode a b [16]        pont codé : un set .dj rejoue la batterie, la basse et les accords de A puis de B pendant que A part et que B entre (accord pivot si les tonalités se heurtent)
  montee [a] [4] | off       montée codée (caisse claire qui se resserre, riser, un temps de silence) qui finit pile sur le prochain drop de A
  varie c [0.3] [toutes 8]  le set de C varie tout seul autour de son code (coups ajoutés, enlevés, déplacés, notes qui bougent) | varie c off | varie c garde
  morph c d [8] | morph off  le set de C se transforme pas à pas en celui de D (ou en un fichier .dj) : motifs, réglages et tempo glissent
  style | style apprends [dossier] | on | off  Platine relit tes scripts de soirée (.mix) et apprend tes transitions : le pilote et AUTO choisissent comme toi
  edit a [long|court|intro x2|break 0|3 16]  edit DJ du morceau (sections : `edit a`), en FLAC dans « Edits Platine », même grille, chargé sur A s'il ne joue pas
  clavier a lead [saw]     ton clavier MIDI joue la piste `lead` du set de A (créée au besoin) ; les touches libres du contrôleur aussi
  clavier rec [4] | rec off | efface  boucle de 4 mesures : ce que tu joues est quantifié et écrit dans le set à chaque tour | fin | prise effacée
  clavier gamme [Am] | accords | libre  le clavier joue juste : notes ramenées dans la gamme du morceau, ou un accord par touche | accords a : ceux du morceau de A
  rec on [fichier.wav] | rec off  enregistre ce qui sort (Musique\\Platine par défaut), chapitres .cue et .txt à côté | rec : état
  script on [f.mix] | off  le mix devient du code : chaque geste noté à la ms (démarre aussi avec `rec on`) | script : état
  script rendu [f.mix]     rejoue le script corrigé hors-ligne en WAV 24 bits (`platine script f.mix` en ligne de commande)
  publier [FICHIER] [lufs N]  mix prêt à publier : silences coupés, fondus, sonie -11 LUFS, crêtes -1 dB, FLAC (+ MP3 si ffmpeg)
  publier auto on|off      publie seul à chaque `rec off` (activé par défaut)
  analyse [tout|stop]      estime énergie, ambiance et style des morceaux de la bibliothèque (en fond ; `find hypnotique`)
  now on | now lan | now off  page « en ce moment » pour OBS ou un écran (lan : visible du réseau local), et en-cours.txt
  restore | restore no      après un plantage : reprend morceaux (à leur place, en pause), console et effets | oublie
  seek D 1:30              va à 1 min 30
  grid D bpm 127.5         corrige la grille | grid D here (1er temps ici) | grid D +10 (ms) | x2 | /2
  note D 4 / energie D 3    note le morceau du deck D (étoiles, énergie de 0 à 5 ; tri « note » / « énergie » dans la bibliothèque)
  master D | master off    le tempo de Platine suit ce morceau joué au pitch
  decks                    état des quatre decks
Synchro
  follow | follow off      le tempo de Platine suit l'entrée audio (platine vinyle…)
  link | link off          Ableton Link : Rekordbox, Traktor, Serato, Ableton… sur le même réseau
Contrôleur
  learn | skip | learn stop   apprend ton contrôleur bouton par bouton (écrit controleur.map)
  midi monitor             affiche les messages MIDI reçus (pour écrire ses « map »)
Divers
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

/// Nom d'un effet du rack → emplacement.
fn mfx_slot(s: &str) -> Option<usize> {
    match s {
        "echo" | "écho" | "delay" => Some(0),
        "reverb" | "réverb" | "rev" => Some(1),
        "phaser" => Some(2),
        "flanger" => Some(3),
        "filtre" | "filter" | "sweep" => Some(4),
        _ => None,
    }
}

fn deck_index(s: &str) -> Option<usize> {
    deck_of(s)
}

/// « b.drop » → (deck B, « drop ») ; sans préfixe : deck A.
fn split_deck(name: &str) -> (usize, &str) {
    if let Some((p, rest)) = name.split_once('.')
        && let Some(d) = deck_of(p).filter(|d| *d > 0)
    {
        return (d, rest);
    }
    (0, name)
}

/// « 1:30 » ou « 90 » → secondes.
fn parse_time(s: &str) -> Option<f64> {
    match s.split_once(':') {
        Some((m, sec)) => Some(m.parse::<f64>().ok()? * 60.0 + sec.replace(',', ".").parse::<f64>().ok()?),
        None => s.replace(',', ".").parse().ok(),
    }
}

/// Commandes de deck (console et morceaux). Renvoie false si la ligne n'en est pas une.
fn exec_deck(parts: &[&str], c: &mut Control, shared: &Shared) -> bool {
    let num = |s: &str| s.replace(',', ".").parse::<f32>().ok();
    let Some(d) = parts.get(1).and_then(|w| deck_of(w)) else { return false };
    let usage = |u: &str| say(format!("  usage : {u}"));
    match parts {
        ["stem", _] => match shared.deck(d).stems {
            Some(g) => say(format!("  {} : {}", deck_letter(d), stems_line(g))),
            None => say(format!("  pas de stems sur {} : `stems {}` les calcule", deck_letter(d), deck_letter(d).to_ascii_lowercase())),
        },
        ["stem", _, "acapella" | "acap" | "vocal"] => c.set_stems(d, [Some(1.0), Some(0.0), Some(0.0), Some(0.0)], shared),
        ["stem", _, "instru" | "instrumental" | "sansvoix"] => c.set_stems(d, [Some(0.0), Some(1.0), Some(1.0), Some(1.0)], shared),
        ["stem", _, "tout" | "reset" | "all" | "on"] => c.set_stems(d, [Some(1.0); 4], shared),
        ["stem", _, name] => match crate::stems::stem_of(name) {
            Some(k) => c.toggle_stem(d, k, shared),
            None => usage("stem D acapella|instru|tout | stem D voix|batterie|basse|melodie [on|off|solo|0..1]"),
        },
        ["stem", _, name, v] => match (crate::stems::stem_of(name), *v) {
            (Some(k), "solo") => c.set_stems(d, std::array::from_fn(|i| Some(if i == k { 1.0 } else { 0.0 })), shared),
            (Some(k), v) => match (v, num(v.trim_end_matches('%'))) {
                ("on", _) => c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(1.0)), shared),
                ("off", _) => c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(0.0)), shared),
                (_, Some(x)) => {
                    let x = if v.ends_with('%') || x > 1.0 { x / 100.0 } else { x };
                    c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(x)), shared)
                }
                _ => usage("stem D voix|batterie|basse|melodie on|off|solo|0..1"),
            },
            _ => usage("stem D voix|batterie|basse|melodie on|off|solo|0..1"),
        },
        ["eq", _, "reset"] => {
            for b in 0..3 {
                c.set_deck_eq(d, b, 1.0);
            }
        }
        ["eq", _, band, v] => match (band_index(band), num(v)) {
            (Some(b), Some(g)) => c.set_deck_eq(d, b, g),
            _ => usage("eq D low|mid|high 0..1.5"),
        },
        ["kill", _, band] => match band_index(band) {
            Some(b) => c.toggle_deck_kill(d, b),
            None => usage("kill D low|mid|high"),
        },
        ["filter" | "f", _, "off"] => c.set_deck_filter(d, 0.0),
        ["filter" | "f", _, v] => match num(v) {
            Some(x) => c.set_deck_filter(d, x),
            None => usage("filter D -1..1"),
        },
        ["vol" | "volume", _, v] => match num(v) {
            Some(x) => c.set_vol(d, x),
            None => usage("vol D 0..1"),
        },
        ["assign", _, side] => match *side {
            "a" | "A" => c.set_assign(d, SIDE_A),
            "b" | "B" => c.set_assign(d, SIDE_B),
            "thru" | "off" | "-" => c.set_assign(d, THRU),
            _ => usage("assign D a|b|thru"),
        },
        ["play", _] => c.play_deck(d, shared),
        ["pause", _] => {
            if c.track(d).is_some() {
                c.deck_cmd(d, DeckOp::Pause);
            }
        }
        ["cp" | "cuepoint", _] => c.cue_point(d, shared),
        ["hot", _, n] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.hot(d, n, shared),
            _ => usage("hot D 1..8"),
        },
        ["hot", _, n, "del" | "x" | "efface"] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.hot_delete(d, n),
            _ => usage("hot D 1..8 del"),
        },
        ["loop", _, "off"] => {
            if c.track(d).is_some() {
                c.deck_cmd(d, DeckOp::Loop(0.0));
            }
        }
        ["loop", _] => {
            let b = c.loop_size;
            c.toggle_loop(d, b, shared);
        }
        ["loop", _, "/2" | "half"] => c.scale_loop(d, 0.5, shared),
        ["loop", _, "x2" | "*2" | "double"] => c.scale_loop(d, 2.0, shared),
        ["loop", _, "move", n] => match num(n) {
            Some(b) => c.move_loop(d, b, shared),
            None => usage("loop D move 4 | loop D move -4"),
        },
        ["loop", _, n] => match num(n) {
            Some(b) if b > 0.0 => {
                if c.track(d).is_some() {
                    c.deck_cmd(d, DeckOp::Loop(b as f64));
                }
            }
            _ => usage("loop D [4] | loop D /2 | loop D x2 | loop D move 4 | loop D off"),
        },
        ["jump", _] => {
            let b = c.jump_size;
            c.jump(d, b, shared);
        }
        ["jump", _, "-" | "back"] => {
            let b = c.jump_size;
            c.jump(d, -b, shared);
        }
        ["jump", _, w @ ("drop" | "break" | "outro" | "corps" | "main")] => c.jump_to(d, w, shared),
        ["jump", _, n] => match num(n) {
            Some(b) => c.jump(d, b, shared),
            None => usage("jump D [16] | jump D - | jump D -16"),
        },
        ["echo", _] => c.toggle_echo(d),
        ["echo", _, "on"] => c.set_echo(d, 0.6),
        ["echo", _, "off"] => c.set_echo(d, 0.0),
        ["echo", _, "out"] => c.echo_out(d, shared),
        ["echoout", _] => c.echo_out(d, shared),
        ["echo", _, "time", n] => match beats_arg(n) {
            Some(b) => c.set_echo_time(d, b),
            None => usage("echo D time 3/4 (en temps : 1/4 … 2)"),
        },
        ["echo", _, v] => match num(v) {
            Some(x) => c.set_echo(d, x),
            None => usage("echo D [on|off|0.5|out] | echo D time 3/4"),
        },
        ["fx", _, "off"] => {
            c.set_fx(d, 0, None, None);
            say(format!("  {} : effet coupé", deck_letter(d)));
        }
        ["fx", _, kind @ ("gate" | "flanger"), rest @ ..] => {
            let k = if *kind == "gate" { 1 } else { 2 };
            match rest {
                [] => c.set_fx(d, k, None, None),
                [b] => match beats_arg(b) {
                    Some(b) => c.set_fx(d, k, Some(b), None),
                    None => return { usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"); true },
                },
                _ => return { usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"); true },
            }
            say(format!("  {} : {}", deck_letter(d), fx_label(c.fx[d])));
        }
        ["fx", _, v] => match num(v) {
            Some(a) => {
                let k = c.fx[d].0;
                c.set_fx(d, k, None, Some(a));
                say(format!("  {} : {}", deck_letter(d), fx_label(c.fx[d])));
            }
            None => usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"),
        },
        ["struct" | "structure", _] => c.show_structure(d, shared),
        ["cues", _] => say(format!("  {} : {}", deck_letter(d), c.cues_line(d))),
        ["cues", _, "auto"] => {
            let n = c.place_auto_cues(d);
            say(format!("  {} : {n} cue(s) automatique(s) — {}", deck_letter(d), c.cues_line(d)));
        }
        ["cues", _, "clear" | "off"] => {
            c.auto_cues[d] = [None; 8];
            say(format!("  {} : cues automatiques retirés — {}", deck_letter(d), c.cues_line(d)));
        }
        ["spinback" | "spin", _] => c.spinback(d, 1.0, shared),
        ["spinback" | "spin", _, n] => match beats_arg(n) {
            Some(b) => c.spinback(d, b, shared),
            None => usage("spinback D [1] (en temps)"),
        },
        ["slip", _] => c.set_slip(d, None),
        ["slip", _, "on"] => c.set_slip(d, Some(true)),
        ["slip", _, "off"] => c.set_slip(d, Some(false)),
        ["roll", _, "off"] => c.roll(d, 0.0, shared),
        ["roll", _, n] => match beats_arg(n).filter(|b| *b <= 4.0) {
            Some(b) => {
                c.roll_size = b;
                c.roll(d, b, shared);
            }
            None => usage("roll D 1/4 | roll D off (de 1/32 à 4 temps ; Alt+R au clavier, tant qu'on tient)"),
        },
        ["brake" | "frein", _] => c.brake(d, 2.0, shared),
        ["brake" | "frein", _, n] => match beats_arg(n) {
            Some(b) => c.brake(d, b, shared),
            None => usage("brake D [2] (en temps)"),
        },
        ["sync", _] => c.toggle_sync(d, None, shared),
        ["sync", _, "on"] => c.toggle_sync(d, Some(true), shared),
        ["sync", _, "off"] => c.toggle_sync(d, Some(false), shared),
        ["gain", _, v] => match v.replace(',', ".").trim_end_matches("db").parse::<f32>() {
            Ok(db) => c.set_trim(d, db),
            Err(_) => usage("gain D +2 (dB, -12 … 12 ; 0 = neutre)"),
        },
        ["key" | "keylock", _] => c.set_keylock(d, None),
        ["key" | "keylock", _, "on"] => c.set_keylock(d, Some(true)),
        ["key" | "keylock", _, "off"] => c.set_keylock(d, Some(false)),
        ["key", _, "match" | "sync" | "auto"] => c.key_match(d, shared),
        ["key", _, n] => match n.trim_start_matches('+').parse::<i32>() {
            Ok(s) if (-6..=6).contains(&s) => c.transpose(d, s),
            _ => usage("key D on|off (keylock) | key D +1 | key D -2 | key D 0 | key D match"),
        },
        ["pitch", _, v] => match num(v) {
            Some(p) if p.abs() <= 50.0 => {
                if c.track(d).is_some() {
                    if shared.deck(d).sync {
                        say(format!("  ({} est synchronisé : le pitch agira avec `sync {} off`)", deck_letter(d), deck_letter(d).to_ascii_lowercase()));
                    }
                    c.deck_cmd(d, DeckOp::Pitch(p as f64 / 100.0));
                }
            }
            _ => usage("pitch D -50..50 (%)"),
        },
        ["seek", _, t] => match parse_time(t) {
            Some(s) => {
                if c.track(d).is_some() {
                    c.deck_cmd(d, DeckOp::Seek(s));
                }
            }
            None => usage("seek D 1:30"),
        },
        ["grid", _, rest @ ..] => c.grid(d, rest, shared),
        ["note" | "etoiles" | "étoiles", _, n] => match (n.parse::<u8>().ok().filter(|v| *v <= 5), c.media[d].as_ref().map(|m| m.path.clone())) {
            (Some(v), Some(p)) => c.set_note(&p, Some(v), None),
            (None, _) => usage("note D 0..5 (étoiles ; 0 efface)"),
            _ => say(format!("  pas de morceau sur le deck {}", deck_letter(d))),
        },
        ["energie" | "énergie" | "energy", _, n] => match (n.parse::<u8>().ok().filter(|v| *v <= 5), c.media[d].as_ref().map(|m| m.path.clone())) {
            (Some(v), Some(p)) => c.set_note(&p, None, Some(v)),
            (None, _) => usage("energie D 0..5 (0 efface)"),
            _ => say(format!("  pas de morceau sur le deck {}", deck_letter(d))),
        },
        ["master", _] => c.set_leader(Some(d)),
        _ => return false,
    }
    true
}

impl Control {
    /// Ableton Link : rejoint (ou fonde) une session sur le réseau local.
    pub fn enable_link(&mut self, shared: &Shared) {
        if self.link.is_some() {
            say("  Link déjà actif");
            return;
        }
        let epoch = shared.epoch();
        let now = Arc::new(move || epoch.elapsed().as_micros() as i64);
        match crate::link::Link::start(now, shared.bpm() as f64, shared.pos_audible() * 4.0) {
            Ok(l) => {
                self.link = Some(Arc::new(l));
                say("  Link actif : Platine rejoint les applis Link du réseau (Rekordbox, Traktor, Serato, Ableton…)");
            }
            Err(e) => say(format!("  ✗ Link : {e}")),
        }
    }

    pub fn disable_link(&mut self) {
        if self.link.take().is_some() {
            self.link_peers = 0;
            let _ = self.tx.send(Cmd::LinkActive(false));
            say("  Link coupé");
        }
    }

    /// État des quatre decks.
    fn list_decks(&self, shared: &Shared) {
        for d in 0..DECKS {
            let s = &self.strips[d];
            let side = match s.assign {
                SIDE_A => "côté A",
                SIDE_B => "côté B",
                _ => "hors crossfader",
            };
            let what = if let Some(f) = &self.decks[d] {
                format!("set {}", f.file_name)
            } else if let Some(m) = &self.media[d] {
                if m.loading {
                    format!("« {} » (chargement…)", m.name)
                } else {
                    let v = shared.deck(d);
                    format!(
                        "« {} » {} {} / {} · {:.2} → {:.2} bpm{}{}{}{}",
                        m.name,
                        if v.playing { "▶" } else if v.waiting { "…" } else { "■" },
                        clock(v.secs),
                        clock(m.secs),
                        m.meta.bpm,
                        v.bpm,
                        if v.sync { " · sync" } else { " · pitch" },
                        if v.looping { " · boucle" } else { "" },
                        if v.keylock { " · keylock" } else { "" },
                        self.deck_key(d).map(|k| format!(" · {} ({}){}", k.camelot(), k.name(), semis_label(self.semis[d]))).unwrap_or_default()
                    )
                }
            } else if self.input_deck == Some(d) {
                "entrée audio".into()
            } else {
                "vide".into()
            };
            say(format!("  {} : {what} · vol {:.2} · {side}", deck_letter(d), s.vol));
        }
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
pub fn exec(line: &str, ctl: &Mutex<Control>, _tx: &Sender<Cmd>, shared: &Shared) -> bool {
    let parts: Vec<&str> = line.split_whitespace().collect();
    // Par la porte du contrôle : le journal du mix note aussi ces gestes.
    let jtx = ctl.lock().unwrap().tx.clone();
    let send = |c: Cmd| {
        let _ = jtx.send(c);
    };
    let num = |s: &str| s.replace(',', ".").parse::<f32>().ok();
    let mut c = ctl.lock().unwrap();
    match parts.as_slice() {
        [] => {}
        ["q" | "quit" | "exit"] => return true,
        ["help" | "aide" | "?"] => say(HELP),
        _ if exec_deck(&parts, &mut c, shared) => {}
        ["skip" | "passer"] if c.learn.is_some() => c.learn_skip(),
        ["learn"] => c.learn_start(),
        ["learn", "stop"] => c.learn_finish(),
        ["music" | "musique"] => match &c.music_root {
            Some(r) => say(format!("  bibliothèque : {} morceau(x) dans {}{}", c.library.len(), r.display().to_string().trim_start_matches(r"\\?\"), if c.scanning { " (lecture en cours…)" } else { "" })),
            None => say("  pas de dossier de musique : `music <dossier>`"),
        },
        ["music" | "musique", dir @ ..] => c.set_music(Path::new(dir.join(" ").trim_matches('"')), true),
        ["find" | "cherche", q @ ..] if !q.is_empty() => c.find(&q.join(" "), shared),
        ["loopsize", n] => match beats_arg(n) {
            Some(b) => {
                c.loop_size = b;
                say(format!("  taille de boucle : {}", beats_label(b)));
            }
            None => say("  usage : loopsize 4 (temps, de 1/32 à 64 ; 1/4 accepté)"),
        },
        ["jumpsize", n] => match beats_arg(n) {
            Some(b) => {
                c.jump_size = b;
                say(format!("  taille de saut : {}", beats_label(b)));
            }
            None => say("  usage : jumpsize 16 (temps, de 1/32 à 64)"),
        },
        ["cuemix" | "cuemixe"] => c.set_cue_mix(None, false, false),
        ["cuemix" | "cuemixe", "split"] => c.set_cue_mix(None, true, false),
        ["cuemix" | "cuemixe", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => c.set_cue_mix(Some(x), false, false),
            Err(_) => say("  usage : cuemix 0.3 (0 = pré-écoute seule, 1 = master seul) | cuemix split"),
        },
        ["cuevol", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => c.set_cue_vol(x, false),
            Err(_) => say("  usage : cuevol 0.8 (0 … 1.5)"),
        },
        ["tracklist" | "setlist" | "joues"] => c.show_tracklist(),
        ["bilan" | "rapport" | "debrief"] => c.show_bilan(),
        ["demandes" | "requests"] => c.crowd_list(),
        ["demandes" | "requests", "on"] => c.crowd_start(crate::demandes::PORT),
        ["demandes" | "requests", "on", p] => match p.parse::<u16>() {
            Ok(p) if p >= 1024 => c.crowd_start(p),
            _ => say("  usage : demandes on [port] (1024 à 65535)"),
        },
        ["demandes" | "requests", "off"] => {
            c.crowd = None;
            say("  page des demandes fermée");
        }
        ["demandes" | "requests", "qr"] => match &c.crowd {
            Some(s) => {
                let url = s.url();
                let q = crate::demandes::qr(&url).unwrap_or_default();
                say(format!("  {url}{}", q.lines().map(|l| format!("\n  {l}")).collect::<String>()));
            }
            None => say("  demandes fermées : `demandes on`"),
        },
        ["demandes" | "requests", "clear"] => {
            if let Some(s) = &c.crowd
                && let Ok(mut b) = s.board.lock()
            {
                b.clear();
            }
            say("  demandes effacées");
        }
        ["demandes" | "requests", "load", deck, id] => match deck_index(deck) {
            Some(d) => c.crowd_do(id, "load", Some(d), shared),
            None => say("  usage : demandes load a|b|c|d N"),
        },
        ["demandes" | "requests", what @ ("ok" | "joue" | "del" | "x"), id] => c.crowd_do(id, if matches!(*what, "ok" | "joue") { "ok" } else { "del" }, None, shared),
        ["mix", "cancel" | "stop" | "annule"] => c.mix_cancel(),
        ["mix", a, rest @ ..] if deck_of(a).is_some() => {
            let a = deck_of(a).unwrap_or(0);
            // `mix b [16]` : depuis le morceau qu'on entend ; `mix a b [16]`.
            let (from, to, rest) = match rest.first().and_then(|w| deck_of(w)) {
                Some(b) => (Some(a), b, &rest[1..]),
                None => (c.mix_target(shared).map(|(d, _)| d).filter(|d| *d != a), a, rest),
            };
            let bars = match rest {
                [] => Some(c.mix_bars),
                [n] => n.parse::<f32>().ok().filter(|b| (1.0..=64.0).contains(b)),
                _ => None,
            };
            match (from, bars) {
                (Some(from), Some(bars)) => {
                    c.mix(from, to, bars, shared);
                }
                (None, _) => say("  mix : depuis quel deck ? `mix a b 16`"),
                (_, None) => say("  usage : mix a b 16 | mix b (depuis ce qui joue) | mix cancel"),
            }
        }
        ["transition" | "tr"] => say(format!(
            "  transitions : {} — `tr echo b` (vers B depuis ce qui joue), `tr filtre a b 8` (8 mesures), `tr auto` (Platine choisit), `mix cancel` pour annuler",
            TRANSITIONS.join(" ")
        )),
        ["transition" | "tr", kind, rest @ ..] => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<f32> = rest.iter().filter_map(|w| w.parse::<f32>().ok()).collect();
            if decks.len() > 2 || nums.len() > 1 || decks.len() + nums.len() != rest.len() {
                say(format!("  usage : transition {} [D] [D] [mesures]", TRANSITIONS.join("|")));
            } else {
                let pair = match decks[..] {
                    [] => (None, None),
                    [to] => (None, Some(to)),
                    [from, to] => (Some(from), Some(to)),
                    _ => unreachable!(),
                };
                c.transition(kind, pair, nums.first().copied(), shared);
            }
        }
        ["essai" | "repete" | "répète" | "rehearse", "stop" | "off" | "fin"] => c.rehearse_stop(),
        ["essai" | "repete" | "répète" | "rehearse", rest @ ..] => {
            let kind = rest.first().filter(|w| deck_of(w).is_none() && w.parse::<f32>().is_err()).copied();
            let rest = if kind.is_some() { &rest[1..] } else { rest };
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<f32> = rest.iter().filter_map(|w| w.parse::<f32>().ok()).collect();
            if decks.len() > 2 || nums.len() > 1 || decks.len() + nums.len() != rest.len() {
                say(format!("  usage : essai [{}] [D] [D] [mesures] | essai stop — la transition rendue dans le casque, la salle n'entend rien", TRANSITIONS.join("|")));
            } else {
                let pair = match decks[..] {
                    [] => (None, None),
                    [to] => (None, Some(to)),
                    [from, to] => (Some(from), Some(to)),
                    _ => unreachable!(),
                };
                c.rehearse(kind.unwrap_or("auto"), pair, nums.first().copied(), shared);
            }
        }
        ["ecran" | "écran" | "screen", rest @ ..] => {
            c.screen = match rest {
                ["on"] => true,
                ["off"] => false,
                _ => !c.screen,
            };
            say(if c.screen {
                "  écran public ouvert (dans la fenêtre graphique) : glisse-le sur le projecteur, double-clic ou F11 pour le plein écran"
            } else {
                "  écran public fermé"
            });
        }
        ["pilote" | "pilot"] => {
            let on = c.pilot.is_none();
            c.pilot_set(on, shared);
        }
        ["pilote" | "pilot", "on"] => c.pilot_set(true, shared),
        ["pilote" | "pilot", "off"] => c.pilot_set(false, shared),
        ["pilote" | "pilot", "?" | "status" | "etat" | "état"] => c.pilot_show(shared),
        ["pilote" | "pilot", "style", s] => match (crate::pilot::Style::from_key(s), c.pilot.as_mut()) {
            (Some(st), Some(p)) => {
                p.style = st;
                p.next.iter_mut().for_each(|n| n.plan = None);
                p.note(format!("style {} (la prochaine transition est recalculée)", st.label()));
            }
            (Some(_), None) => say("  pilote coupé (`pilote on`)"),
            (None, _) => say("  styles : doux, equilibre, energique"),
        },
        ["pilote" | "pilot", "fx", n] => match (n.parse::<u8>().ok().filter(|n| *n <= 3), c.pilot.as_mut()) {
            (Some(n), Some(p)) => {
                p.fx = n;
                p.note(format!("animations {n}/3"));
            }
            (Some(_), None) => say("  pilote coupé (`pilote on`)"),
            (None, _) => say("  usage : pilote fx 0..3"),
        },
        ["pilote" | "pilot", w @ ("maintenant" | "now" | "prolonger" | "plus" | "autre" | "skip")] => {
            let what = match *w {
                "now" => "maintenant",
                "plus" => "prolonger",
                "skip" => "autre",
                w => w,
            };
            c.pilot_cmd(what, shared);
        }
        ["pilote" | "pilot", ..] => say("  usage : pilote [on|off|?] | pilote style doux|equilibre|energique | pilote fx 0..3 | pilote maintenant|prolonger|autre"),
        ["plan"] => c.show_plan(shared),
        ["plan", "off" | "fin" | "stop"] => c.plan_off(),
        ["plan", n, rest @ ..] if n.parse::<f64>().is_ok() => {
            let minutes = n.parse::<f64>().unwrap_or(120.0);
            let mut curve = crate::plan::Curve::Montee;
            let mut list = None;
            let mut ok = true;
            for w in rest {
                if let Some(l) = w.strip_prefix('@') {
                    list = Some(l.to_string());
                } else if let Some(cv) = crate::plan::Curve::from_key(w) {
                    curve = cv;
                } else {
                    ok = false;
                }
            }
            if ok {
                c.plan_build(minutes, curve, list.as_deref(), shared);
            } else {
                say("  usage : plan 120 [montee|plateau|vague] [@liste]");
            }
        }
        ["plan", ..] => say("  usage : plan | plan 120 [montee|plateau|vague] [@liste] | plan off"),
        ["file" | "queue"] => c.show_queue(),
        ["file" | "queue", "add" | "ajoute", what @ ..] => match list_target(&c, what, shared) {
            Some(p) => c.queue_add(&p),
            None => say("  usage : file add [D | N] (morceau du deck D, ou n° de `find` / `suggest` ; par défaut celui qui joue)"),
        },
        ["file" | "queue", "del" | "retire", n] => match n.parse::<usize>() {
            Ok(n) if (1..=c.queue.len()).contains(&n) => c.queue_remove(n - 1),
            _ => say("  usage : file del N (n° affiché par `file`)"),
        },
        ["file" | "queue", "move" | "bouge", a, b] => match (a.parse::<usize>(), b.parse::<usize>()) {
            (Ok(a), Ok(b)) if (1..=c.queue.len()).contains(&a) && (1..=c.queue.len()).contains(&b) => {
                c.queue_move(a - 1, b - 1);
                c.show_queue();
            }
            _ => say("  usage : file move N M"),
        },
        ["file" | "queue", "clear" | "vide"] => c.queue_clear(),
        ["file" | "queue", "ordre" | "order" | "ordonne"] => c.queue_order(shared),
        ["file" | "queue", "suivant" | "next", what @ ..] => match what {
            [] => {
                c.queue_next(None, shared);
            }
            [d] if deck_of(d).is_some() => {
                c.queue_next(deck_of(d), shared);
            }
            _ => say("  usage : file suivant [D]"),
        },
        ["file" | "queue", "auto", on @ ("on" | "off")] => {
            c.queue_auto = *on == "on";
            say(if c.queue_auto {
                "  file : le deck d'en face reçoit le suivant dès qu'il est libre"
            } else {
                "  file : chargement automatique coupé"
            });
        }
        ["file" | "queue", ..] => say("  usage : file | file add [D|N] | file del N | file move N M | file ordre | file suivant [D] | file auto on|off | file clear"),
        ["automix" | "auto"] => {
            let on = if c.automix.is_some() { None } else { Some(None) };
            c.set_automix(on, shared);
        }
        ["automix" | "auto", "off"] => c.set_automix(None, shared),
        ["automix" | "auto", "on"] => c.set_automix(Some(None), shared),
        ["automix" | "auto", name] => c.set_automix(Some(Some(name.trim_start_matches('@').to_string())), shared),
        ["mixbars", n] => match n.parse::<f32>() {
            Ok(b) if (1.0..=64.0).contains(&b) => {
                c.mix_bars = b;
                say(format!("  transitions sur {b} mesures"));
            }
            _ => say("  usage : mixbars 16 (de 1 à 64)"),
        },
        ["pads"] => c.show_pads(),
        ["sample" | "sampler", n, rest @ ..] if rest.len() <= 1 => match (n.parse::<usize>(), rest.first().map_or(Some(4.0), |b| beats_arg(b))) {
            (Ok(n), Some(bars)) => c.sample(n, bars, shared),
            _ => say("  usage : sample N [4] (pad 1 à 8, mesures : 1, 2, 4, 8, 1/2…)"),
        },
        ["pad", n] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.pad(n),
            _ => say("  usage : pad 1 … 8"),
        },
        ["pad", n, "off" | "del"] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.set_pad(n, None),
            _ => say("  usage : pad N off"),
        },
        ["pad", n, src @ ..] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.set_pad(n, Some(crate::pads::Source::parse(&src.join(" ")))),
            _ => say("  usage : pad N fichier.wav | airhorn | sirene"),
        },
        ["sortie" | "sorties" | "output" | "outputs" | "casque"] => c.list_outputs(),
        ["sortie" | "output", "défaut" | "defaut" | "default"] => c.switch_output(false, None),
        ["casque", "off" | "non" | "aucun"] => c.switch_output(true, None),
        [w @ ("sortie" | "output" | "casque"), rest @ ..] => c.switch_output(*w == "casque", Some(rest.join(" ").trim_matches('"').to_string())),
        ["effet" | "effets" | "mfx"] => c.show_mfx(),
        ["effet" | "effets" | "mfx", "off"] => {
            for s in 0..c.mfx.len() {
                c.set_mfx(s, Some(false), None, None, false);
            }
            say("  effets du master coupés");
        }
        ["effet" | "effets" | "mfx", name, rest @ ..] => match (mfx_slot(name), rest) {
            (Some(s), []) => {
                let on = !c.mfx[s].0;
                c.set_mfx(s, Some(on), None, None, true);
            }
            (Some(s), [v @ ("on" | "off")]) => c.set_mfx(s, Some(*v == "on"), None, None, true),
            (Some(s), ["time" | "temps", b]) => match beats_arg(b) {
                Some(b) => c.set_mfx(s, None, None, Some(b), true),
                None => say("  usage : effet echo time 3/4 (temps : 1/16 … 32)"),
            },
            (Some(s), [v, b @ ..]) if b.len() <= 1 => match (v.replace(',', ".").parse::<f32>(), b.first().map(|b| beats_arg(b))) {
                (Ok(x), None) => c.set_mfx(s, Some(x > 0.0), Some(x), None, true),
                (Ok(x), Some(Some(b))) => c.set_mfx(s, Some(x > 0.0), Some(x), Some(b), true),
                _ => say("  usage : effet echo 0.5 [3/4] (dosage 0 … 1, temps)"),
            },
            _ => say("  usage : effet echo|reverb|phaser|flanger|filtre [on|off|0.5] [3/4] | effet echo time 1/2 | effet off"),
        },
        ["padvol", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => {
                c.set_pad_vol(x);
                say(format!("  volume des pads : {:.0}%", c.pad_vol * 100.0));
            }
            Err(_) => say("  usage : padvol 0.8"),
        },
        ["autocue"] => say(format!("  cues automatiques au chargement : {} (`autocue on|off`)", if c.autocue { "oui" } else { "non" })),
        ["autocue", v @ ("on" | "off")] => {
            c.autocue = *v == "on";
            say(format!("  cues automatiques au chargement : {}", if c.autocue { "oui" } else { "non" }));
        }
        ["quantize" | "quantise"] => say(format!("  quantize {} (`quantize on|off`)", if c.quantize { "actif : cues posés sur le temps" } else { "coupé" })),
        ["quantize" | "quantise", v @ ("on" | "off")] => {
            c.quantize = *v == "on";
            say(if c.quantize { "  quantize actif : cues et hot cues posés sur le temps le plus proche" } else { "  quantize coupé : cues posés à l'endroit exact" });
        }
        ["suggest" | "propose"] => c.suggest(shared),
        ["rec"] => c.rec_status(),
        ["rec", "on" | "start", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ")));
            if let Err(e) = c.rec_start(file, shared) {
                say(format!("  ✗ {e}"));
            }
        }
        ["rec", "off" | "stop"] => c.rec_stop(shared),
        ["script" | "mixcode"] => c.script_show(),
        ["script" | "mixcode", "on" | "start", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ").trim_matches('"')));
            match c.script_start(file, shared) {
                Ok(f) => say(format!("  ● mix en code : {} — chaque geste y est noté ; `script off` pour fermer, `script rendu` pour rejouer", f.display())),
                Err(e) => say(format!("  ✗ {e}")),
            }
        }
        ["script" | "mixcode", "off" | "stop" | "fin"] => {
            if c.script_stop().is_none() {
                say("  pas de mix en code en cours (`script on`)");
            }
        }
        ["script" | "mixcode", "rendu" | "render", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ").trim_matches('"')));
            c.script_render(file);
        }
        ["script" | "mixcode", ..] => say("  usage : script on [fichier.mix] | script off | script rendu [fichier.mix] | script (état)"),
        ["now"] | ["now", "on"] => c.now_start(false, crate::now::PORT),
        ["now", "lan"] => c.now_start(true, crate::now::PORT),
        ["now", "on", p] => match p.parse::<u16>() {
            Ok(p) if p >= 1024 => c.now_start(false, p),
            _ => say("  usage : now on [port ≥ 1024]"),
        },
        ["now", "off"] => {
            c.now = None;
            say("  page « en ce moment » fermée");
        }
        ["spotify"] => c.spotify_playlists(),
        ["spotify", "import", which @ ..] if !which.is_empty() => c.spotify_import(&which.join(" ")),
        ["spotify", "export"] => c.spotify_export(),
        ["spotify", "live"] | ["spotify", "live", "on" | "public" | "publique"] => c.spotify_live_start(true),
        ["spotify", "live", "prive" | "privé" | "private"] => c.spotify_live_start(false),
        ["spotify", "live", "off"] => {
            if let Some(l) = c.spotify_live.take() {
                let st = l.snapshot();
                say(format!("  ♪ playlist de la soirée arrêtée ({} morceau(x)) — elle reste dans ton compte : {}", st.added, st.url));
            } else {
                say("  playlist de la soirée : pas lancée");
            }
        }
        ["spotify", "live", "?" | "status"] => c.spotify_live_status(),
        ["spotify", "sync"] => c.spotify_sync(),
        ["publier" | "publish"] => c.publish_cmd(None, crate::publier::TARGET_LUFS),
        ["publier" | "publish", "auto", on @ ("on" | "off")] => {
            c.publish_auto = *on == "on";
            say(if c.publish_auto { "  à chaque `rec off`, le mix à publier se prépare tout seul" } else { "  préparation automatique coupée (`publier` quand tu veux)" });
        }
        ["publier" | "publish", rest @ ..] => {
            let mut target = crate::publier::TARGET_LUFS;
            let mut words: Vec<&str> = rest.to_vec();
            if let Some(i) = words.iter().position(|w| *w == "lufs") {
                match words.get(i + 1).and_then(|v| v.replace(',', ".").parse::<f32>().ok()).filter(|v| (-30.0..=-5.0).contains(v)) {
                    Some(v) => target = v,
                    None => {
                        say("  usage : publier [FICHIER.wav] [lufs -14] (entre -30 et -5)");
                        return false;
                    }
                }
                words.drain(i..(i + 2).min(words.len()));
            }
            let file = (!words.is_empty()).then(|| PathBuf::from(words.join(" ").trim_matches('"')));
            c.publish_cmd(file, target);
        }
        ["coach"] => c.coach_show(),
        ["coach", "on"] => {
            c.coach = true;
            say("  coach : chaque transition est notée dans la console");
        }
        ["coach", "off"] => {
            c.coach = false;
            say("  coach discret : les notes restent dans le bilan (`bilan`) et sous le crossfader");
        }
        ["analyse" | "analyze"] => c.analyse_library(false),
        ["analyse" | "analyze", "tout" | "all" | "force"] => c.analyse_library(true),
        ["analyse" | "analyze", "stop" | "off"] => {
            c.analysing.store(false, Ordering::Relaxed);
            say("  analyse : arrêt demandé (le morceau en cours se termine)");
        }
        ["capture", w, rest @ ..] if deck_of(w).is_some() => {
            let d = deck_of(w).unwrap_or(0);
            let (mut bars, mut stem, mut to, mut bad) = (4u32, None, CaptureTo::Pad(None), false);
            let mut it = rest.iter();
            while let Some(x) = it.next() {
                match *x {
                    "pad" => match it.next().and_then(|n| n.parse::<usize>().ok()) {
                        Some(n @ 1..=8) => to = CaptureTo::Pad(Some(n - 1)),
                        _ => bad = true,
                    },
                    "set" | "dj" | "code" => to = CaptureTo::Set,
                    n if n.parse::<u32>().is_ok_and(|b| (1..=16).contains(&b)) => bars = n.parse().unwrap_or(4),
                    w => stem = Some(w),
                }
            }
            if bad {
                say("  usage : capture a [4] [voix|batterie|basse|melodie|acapella|instru] [pad 1..8|set]");
            } else {
                c.capture(d, bars, stem, to, shared);
            }
        }
        ["capture", ..] => say("  usage : capture a [4] [voix|batterie|basse|melodie|acapella|instru] [pad 1..8|set]"),
        ["mashup"] => c.mashup(None, None, shared),
        ["mashup", "off" | "stop" | "fin"] => c.mashup_off(),
        ["mashup", "?" | "idees" | "idées" | "ideas" | "suggest", rest @ ..] if rest.len() <= 1 => c.mashup_ideas(rest.first().and_then(|w| deck_of(w)), shared),
        ["mashup", a] => match deck_of(a) {
            Some(a) => c.mashup(Some(a), None, shared),
            None => say("  usage : mashup [a b] (la voix de A sur l'instru de B) | mashup ? | mashup off"),
        },
        ["mashup", a, b] => match (deck_of(a), deck_of(b)) {
            (Some(a), Some(b)) if a != b => c.mashup(Some(a), Some(b), shared),
            _ => say("  usage : mashup a b — la voix de A sur l'instru de B"),
        },
        ["clavier" | "keys" | "keyboard"] => c.keys_show(),
        ["clavier" | "keys" | "keyboard", "off"] => c.keys_off(),
        ["clavier" | "keys" | "keyboard", "port", p] => c.keys_open(Some(p)),
        ["clavier" | "keys" | "keyboard", "rec"] => c.keys_rec(4, shared),
        ["clavier" | "keys" | "keyboard", "rec", "off" | "stop" | "fin"] => c.keys_rec_off(),
        ["clavier" | "keys" | "keyboard", "rec", n] if n.parse::<u32>().is_ok_and(|n| (1..=16).contains(&n)) => c.keys_rec(n.parse().unwrap_or(4), shared),
        ["clavier" | "keys" | "keyboard", "efface" | "clear" | "annule"] => c.keys_clear(),
        ["clavier" | "keys" | "keyboard", "libre" | "free"] => c.keys_harm(crate::clavier::Harm::Libre, None, shared),
        ["clavier" | "keys" | "keyboard", "gamme" | "scale", k @ ..] if k.len() <= 1 => c.keys_harm(crate::clavier::Harm::Gamme, k.first().copied(), shared),
        ["clavier" | "keys" | "keyboard", "accords" | "chords", k @ ..] if k.len() <= 1 => c.keys_harm(crate::clavier::Harm::Accords, k.first().copied(), shared),
        ["clavier" | "keys" | "keyboard", w, track, rest @ ..] if deck_of(w).is_some() && rest.len() <= 1 => c.keys_arm(deck_of(w).unwrap_or(0), track, rest.first().copied()),
        ["clavier" | "keys" | "keyboard", ..] => say("  usage : clavier a lead [saw] | clavier rec [4] | clavier rec off | clavier efface | clavier port N | clavier off | clavier gamme [Am] | clavier accords | clavier libre"),
        ["accords" | "chords", w] if deck_of(w).is_some() => c.chords_show(deck_of(w).unwrap_or(0), shared),
        ["accords" | "chords", ..] => say("  usage : accords a (les accords justes sur le morceau de A)"),
        ["edit", w, rest @ ..] if deck_of(w).is_some() => c.edit_track(deck_of(w).unwrap_or(0), rest, shared),
        ["edit", ..] => say("  usage : edit a (ses sections) | edit a long | edit a court | edit a intro x2 | edit a break 0 | edit a 3 16 | edit a 1-16 1-16 17-96"),
        ["pontcode" | "pont-code" | "passerelle" | "bridge", rest @ ..] if rest.len() <= 3 => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<u32> = rest.iter().filter_map(|w| w.parse::<u32>().ok()).collect();
            if decks.len() + nums.len() != rest.len() || decks.len() > 2 || nums.len() > 1 {
                say("  usage : pontcode [a b] [16] — un set .dj écrit pour passer de A à B (batterie, basse, accords des deux)");
            } else {
                c.bridge(decks.first().copied(), decks.get(1).copied(), nums.first().copied().unwrap_or(16), shared);
            }
        }
        ["montee" | "montée" | "build" | "buildup", "off" | "stop"] => c.montee_stop(shared),
        ["montee" | "montée" | "build" | "buildup", rest @ ..] if rest.len() <= 2 => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<u32> = rest.iter().filter_map(|w| w.parse::<u32>().ok()).collect();
            if decks.len() + nums.len() != rest.len() || decks.len() > 1 || nums.len() > 1 {
                say("  usage : montee [a] [4] — une montée codée qui finit pile sur le prochain drop (montee off pour l'annuler)");
            } else {
                c.montee(decks.first().copied(), nums.first().copied().unwrap_or(4), shared);
            }
        }
        ["varie" | "variations" | "vary", w, "off" | "stop" | "origine" | "origin"] if deck_of(w).is_some() => c.varie_stop(deck_of(w).unwrap_or(0), false),
        ["varie" | "variations" | "vary", w, "garde" | "keep"] if deck_of(w).is_some() => c.varie_stop(deck_of(w).unwrap_or(0), true),
        ["varie" | "variations" | "vary", w, rest @ ..] if deck_of(w).is_some() && rest.len() <= 3 => {
            let mut audace = 0.3f32;
            let mut every = 8u32;
            let mut ok = true;
            let mut i = 0;
            while i < rest.len() {
                match (rest[i], rest.get(i + 1).and_then(|n| n.parse::<u32>().ok())) {
                    ("toutes" | "every" | "chaque", Some(n)) => {
                        every = n;
                        i += 2;
                    }
                    (x, _) => {
                        match x.trim_end_matches('%').parse::<f32>() {
                            Ok(a) => audace = if a > 1.0 { a / 100.0 } else { a },
                            Err(_) => ok = false,
                        }
                        i += 1;
                    }
                }
            }
            if ok {
                c.varie(deck_of(w).unwrap_or(0), audace, every, shared);
            } else {
                say("  usage : varie c [0.3] [toutes 8] | varie c off | varie c garde");
            }
        }
        ["varie" | "variations" | "vary", ..] => say("  usage : varie c [0.3] [toutes 8] — le set varie tout seul autour de son code | varie c off (retour au code) | varie c garde (écrit la variation)"),
        ["morph" | "morphing", "off" | "stop"] => c.morph_stop(),
        ["morph" | "morphing", w, to @ .., n] if deck_of(w).is_some() && !to.is_empty() && n.parse::<u32>().is_ok() => c.morph_start(deck_of(w).unwrap_or(0), &to.join(" "), n.parse().unwrap_or(8), shared),
        ["morph" | "morphing", w, to @ ..] if deck_of(w).is_some() && !to.is_empty() => c.morph_start(deck_of(w).unwrap_or(0), &to.join(" "), 8, shared),
        ["morph" | "morphing", ..] => say("  usage : morph c d [8] | morph c \"autre set.dj\" [8] — le set de C se transforme pas à pas | morph off"),
        ["style"] => c.style_show(),
        ["style", "apprends" | "apprendre" | "learn", dir @ ..] => c.style_learn((!dir.is_empty()).then(|| dir.join(" ")).as_deref().map(|d| d.trim_matches('"'))),
        ["style", "on"] => c.style_set(true),
        ["style", "off"] => c.style_set(false),
        ["style", ..] => say("  usage : style (ce que Platine a appris) | style apprends [dossier des scripts .mix] | style on | style off"),
        ["transcris" | "transcrire" | "transcribe", w, rest @ ..] if rest.len() <= 1 => match (deck_of(w), rest.first().map_or(Some(4), |n| n.parse::<u32>().ok())) {
            (Some(d), Some(b)) => c.transcribe(d, b, shared),
            _ => say("  usage : transcris a [4] — batterie, basse, accords, mélodie et chant de la phrase en cours écrits en set .dj"),
        },
        ["stems"] => c.stems_show(shared),
        ["stems", "file" | "queue" | "prepare" | "prepa"] => c.stems_prepare_queue(),
        ["stems", "stop"] => c.stems_stop(),
        ["stems", "vider" | "clear"] => {
            if crate::stems::progress().is_some() {
                say("  stems : une séparation est en cours (`stems stop`, puis réessaie)");
            } else {
                match crate::stems::clear_cache() {
                    Ok(()) => say("  stems : cache vidé (les morceaux seront séparés à nouveau à la demande)"),
                    Err(e) => say(format!("  stems : {e}")),
                }
            }
        }
        ["stems", w] => match deck_of(w) {
            Some(d) => c.stems_deck(d, shared),
            None => say("  usage : stems [a|b|c|d|file|stop|vider]"),
        },
        ["achats"] => c.achats_show(),
        ["achats", "page" | "ouvrir" | "html"] => c.achats_page(),
        ["achats", "retire" | "ignore", n] if n.parse::<usize>().is_ok() => c.achats_ignore(n.parse().unwrap_or(0)),
        ["achats", "maj" | "sync"] => {
            c.achats_refresh();
            if crate::spotify::connected() {
                c.spotify_sync();
            }
            c.achats_show();
        }
        ["achats", "import"] | ["achats", "import", "?" | "status"] => c.import_status(),
        ["achats", "import", "on"] => c.import_on(true),
        ["achats", "import", "off"] => c.import_off(),
        ["achats", "import", path @ ..] if !path.is_empty() => c.import_now(Path::new(&path.join(" ").trim_matches('"'))),
        ["achats", ..] => say("  usage : achats | achats page | achats retire N | achats maj | achats import [on|off|?|CHEMIN]"),
        ["spotify", ..] => say("  usage : spotify | spotify import N|likes | spotify sync | spotify export | spotify live [prive|off] (connexion : `platine spotify login <client-id>` dans un terminal)"),
        ["list" | "liste"] => c.show_crates(None, shared),
        ["list" | "liste", "add" | "ajoute", name, what @ ..] => match list_target(&c, what, shared) {
            Some(p) => c.crate_add(name, &p),
            None => say("  usage : list add NOM [D | N] (morceau du deck D, ou n° de `find` / `suggest` ; par défaut celui qui joue)"),
        },
        ["list" | "liste", "new" | "nouvelle" | "cree" | "crée", name @ ..] if !name.is_empty() => c.crate_new(&name.join(" ")),
        ["list" | "liste", "del" | "retire", name, n] => match n.parse::<usize>().ok().and_then(|n| c.found.get(n.wrapping_sub(1)).cloned()) {
            Some(p) => c.crate_remove(name, &p),
            None => say("  usage : list del NOM N (n° affiché par `list NOM`)"),
        },
        ["list" | "liste", name] => c.show_crates(Some(name), shared),
        ["restore" | "reprendre"] => match c.restorable.take() {
            Some(t) => c.restore_session(&t),
            None => say("  pas de session interrompue à reprendre"),
        },
        ["restore" | "reprendre", "no" | "non"] => {
            c.restorable = None;
            say("  session précédente oubliée");
        }
        ["autogain", "on"] => c.set_autogain(true),
        ["autogain", "off"] => c.set_autogain(false),
        ["decks" | "d"] => c.list_decks(shared),
        ["master", "off"] => c.set_leader(None),
        ["follow"] => {
            if c.has_input {
                c.follow = true;
                say("  le tempo et la phase de Platine suivent l'entrée audio (nouvelle mesure toutes les 2 s) — `follow off`");
            } else {
                say("  pas d'entrée audio : relance avec --input <entrée> (voir `platine devices`)");
            }
        }
        ["follow", "off"] => {
            c.follow = false;
            say("  follow coupé : le tempo reste où il est");
        }
        ["link"] => c.enable_link(shared),
        ["link", "off"] => c.disable_link(),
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
        [verb @ ("load" | "load!"), deck, file @ ..] if !file.is_empty() => match deck_index(deck) {
            Some(d) if file == ["input"] || file == ["entree"] => c.load_input(d),
            Some(d) => {
                let file = file.join(" ");
                let mut p = PathBuf::from(file.trim_matches('"'));
                // Numéro d'un résultat de `find`.
                if let Ok(n) = file.parse::<usize>()
                    && (1..=c.found.len()).contains(&n)
                {
                    p = c.found[n - 1].clone();
                }
                // Chemin relatif : d'abord à côté du fichier du deck A, sinon le dossier courant.
                if p.is_relative()
                    && let Some(dir) = c.decks[0].as_ref().and_then(|d| d.path.parent())
                    && dir.join(&p).exists()
                {
                    p = dir.join(&p);
                }
                if let Err(e) = c.load_checked(d, &p, shared, *verb == "load!") {
                    say(format!("  ✗ {e}"));
                }
            }
            None => say("  usage : load a|b|c|d fichier.dj | morceau.mp3 | N (résultat de find) | input"),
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
            None => say("  usage : eject a|b|c|d"),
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
            const CMDS: [&str; 117] = [
                "quit", "help", "bpm", "filter", "back", "undo", "fwd", "redo", "history", "tap", "nudge", "eq", "kill", "mute", "unmute", "fader",
                "midi", "solo", "unsolo", "stop", "play", "reload", "status", "xf", "load", "eject", "crossfader", "scene", "cue", "suivant", "precedent",
                "vol", "assign", "pause", "cp", "hot", "loop", "jump", "sync", "pitch", "seek", "grid", "master", "decks", "follow", "link", "learn", "skip", "cuepoint", "key", "keylock", "gain", "autogain", "music", "find", "load!", "loopsize", "jumpsize", "echo", "echoout", "brake", "cuemix", "cuevol", "tracklist", "restore", "suggest", "list", "slip", "roll", "quantize", "fx", "spinback", "pad", "pads", "padvol", "mix", "automix", "mixbars", "spotify", "struct", "sample", "rec", "now", "cues", "autocue", "bilan", "demandes", "effet", "sortie", "casque", "note", "energie", "transition", "tr", "file", "plan", "ecran", "pilote", "achats", "analyse", "coach", "publier", "stems", "stem", "capture", "mashup", "transcris", "edit", "clavier", "script", "accords", "pontcode", "essai", "montee", "varie", "morph", "style",
            ];
            match lang::suggest(cmd, CMDS) {
                Some(c) => say(format!("  commande inconnue '{cmd}' — tu voulais dire « {c} » ? (ou mauvais arguments : 'help')")),
                _ => say("  commande inconnue ou mauvais arguments — tape 'help'"),
            }
        }
    }
    false
}

/// Variations génératives d'un set (`varie c`) : toutes les `every` mesures, une nouvelle
/// variation du code du fichier (jamais écrite dedans).
pub struct Varie {
    /// Le code du fichier, d'où part chaque variation.
    pub base: String,
    pub audace: f32,
    pub every: u32,
    /// Temps du maître où entre la prochaine variation.
    next: f64,
    n: u64,
    /// La variation qui joue, et ce qu'elle a changé.
    pub playing: String,
    pub last: Vec<String>,
}

/// Morphing en cours (`morph c d 8`) : le set du deck glisse vers un autre, mesure par mesure.
pub struct Morph {
    pub deck: usize,
    from: String,
    to: String,
    pub bars: u32,
    /// Temps du maître de la première mesure, et la prochaine étape (1 … bars).
    start: f64,
    step: u32,
    pub label: String,
}

/// Montée en cours (`montee`) : le deck de son code (éjecté après le drop) et sa tranche d'avant.
pub struct Montee {
    pub deck: usize,
    pub drop: f64,
    keep: (f32, u8),
}

/// Le style par défaut : rien d'appris tant qu'on n'a pas lancé `style apprends`.
fn style_at_start() -> Option<crate::style::Profile> {
    if cfg!(test) { None } else { crate::style::Profile::load(&crate::style::Profile::file()) }
}

impl Control {
    // ─── Séquenceur : sur le set, ou sur une copie dans un autre deck ───────

    /// La copie de travail du set du deck `deck` : faite au premier besoin à côté de l'original
    /// (`… (copie).dj`) et chargée sur un deck libre, en face sur le crossfader (ou muette si
    /// l'original n'est sur aucun côté) ; c'est elle que le séquenceur modifie ensuite.
    pub fn fork_deck(&mut self, deck: usize) -> Result<usize, String> {
        if let Some((k, p)) = &self.forks[deck]
            && self.decks[*k].as_ref().is_some_and(|f| f.path == *p)
        {
            return Ok(*k);
        }
        let f = self.decks[deck].as_ref().ok_or("pas de set sur ce deck")?;
        let src = std::fs::read_to_string(&f.path).map_err(|e| format!("{} : {e}", f.path.display()))?;
        let dir = f.path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.sets_dir());
        let stem = f.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "set".into());
        let k = (0..DECKS)
            .find(|&k| k != deck && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k))
            .ok_or("nouveau set : aucun deck libre (éjecte-en un, ou modifie le set qui joue)")?;
        let file = (1..1000)
            .map(|n| dir.join(if n == 1 { format!("{stem} (copie).dj") } else { format!("{stem} (copie {n}).dj") }))
            .find(|p| !p.exists())
            .ok_or("nouveau set : trop de copies")?;
        std::fs::write(&file, &src).map_err(|e| format!("{} : {e}", file.display()))?;
        let (assign, vol) = match self.strips[deck].assign {
            SIDE_A => (SIDE_B, 1.0),
            SIDE_B => (SIDE_A, 1.0),
            _ => (THRU, 0.0),
        };
        let keep = (self.strips[k].vol, self.strips[k].assign);
        self.set_assign(k, assign);
        self.set_vol(k, vol);
        if let Err(e) = self.load(k, &file) {
            self.set_vol(k, keep.0);
            self.set_assign(k, keep.1);
            return Err(e);
        }
        let path = self.decks[k].as_ref().map(|f| f.path.clone()).unwrap_or(file.clone());
        self.forks[deck] = Some((k, path));
        let name = file.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let how = if vol > 0.0 { "de l'autre côté du crossfader : amène-le quand il est prêt".to_string() } else { "volume à 0 : monte son fader quand il est prêt".to_string() };
        say(format!("  séquenceur : nouveau set « {name} » sur {} — {how}", deck_letter(k)));
        Ok(k)
    }

    /// Le séquenceur pose une piste : sur le set du deck (`fork` faux) ou sur sa copie de travail.
    pub fn steps_edit(&mut self, deck: usize, fork: bool, track: &str, steps: &[Option<String>]) -> Result<usize, String> {
        let target = if fork { self.fork_deck(deck)? } else { deck };
        self.write_steps(target, track, steps)?;
        Ok(target)
    }

    // ─── Montée codée avant un drop ─────────────────────────────────────────

    /// `montee [a] [4]` : une montée codée de `bars` mesures (caisse claire qui se resserre,
    /// riser, un temps de silence) qui finit pile sur le prochain drop du morceau de `deck` (ou
    /// de celui qui s'entend) ; sans drop repéré, elle part à la prochaine mesure. Le morceau
    /// passe peu à peu au passe-haut et se tait le dernier temps ; au drop, tout revient.
    pub fn montee(&mut self, deck: Option<usize>, bars: u32, shared: &Shared) -> bool {
        let bars = bars.clamp(2, 16);
        if !shared.running.load(Ordering::Relaxed) {
            say("  montée : le maître ne tourne pas (play)");
            return false;
        }
        if self.montee.is_some() {
            say("  montée : il y en a déjà une en cours");
            return false;
        }
        let now = shared.pos_now() * 4.0;
        let under = deck.or_else(|| self.mix_target(shared).map(|(d, _)| d)).filter(|&d| self.media[d].as_ref().is_some_and(|m| !m.loading) && shared.deck(d).playing);
        let mut drop = None;
        let mut name = "maître".to_string();
        if let Some(d) = under
            && let Some(m) = self.media[d].as_ref()
        {
            name = m.name.clone();
            let here = m.meta.beat_at(shared.deck(d).secs);
            if let Some(s) = m.parts.as_ref() {
                drop = s
                    .sections
                    .iter()
                    .filter(|x| x.part == crate::structure::Part::Drop)
                    .map(|x| ((now + x.bar as f64 * 4.0 - here) / 4.0).round() * 4.0)
                    .find(|b| *b - now >= bars as f64 * 4.0 + 1.0);
            }
        }
        let drop = match drop {
            Some(b) => b,
            None => {
                if under.is_some() {
                    say("  montée : pas de drop repéré plus loin dans le morceau — elle part à la prochaine mesure");
                }
                ((now + 1.0) / 4.0).ceil() * 4.0 + bars as f64 * 4.0
            }
        };
        let start = drop - bars as f64 * 4.0;
        let Some(c) = (0..DECKS).find(|&k| Some(k) != under && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k)) else {
            say("  montée : il faut un deck libre pour son code (`eject c`)");
            return false;
        };
        let bpm = shared.bpm() as f64;
        let src = crate::montee::build_dj(bars, (start / 4.0).round() as i64, bpm, &name);
        let dir = self.sets_dir();
        let short: String = crate::remix::file_safe(&name).chars().take(30).collect::<String>().trim().to_string();
        let file = dir.join(format!("montée — {short}.dj"));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ montée : {} : {e}", file.display()));
            return false;
        }
        let keep = (self.strips[c].vol, self.strips[c].assign);
        self.set_vol(c, 0.0);
        self.set_assign(c, THRU);
        if let Err(e) = self.load(c, &file) {
            self.set_vol(c, keep.0);
            self.set_assign(c, keep.1);
            say(format!("  ✗ montée : {e}"));
            return false;
        }
        // Le code s'entend de la première mesure de la montée jusqu'à la fin de celle du drop.
        self.timed(start, Timed::Deck(c, DeckOp::Vol(0.8)));
        self.timed(drop + 3.9, Timed::Deck(c, DeckOp::Vol(0.0)));
        if let Some(d) = under {
            let (f0, v0) = (self.strips[d].filter, self.strips[d].vol);
            let n = bars * 4;
            for k in 1..=n {
                let x = f0 + (0.5f32.max(f0) - f0) * k as f32 / n as f32;
                self.timed(start + k as f64 - 1.0, Timed::Deck(d, DeckOp::Filter(x)));
            }
            self.timed(drop - 1.0, Timed::Deck(d, DeckOp::Vol(0.0)));
            self.timed(drop, Timed::Deck(d, DeckOp::Filter(f0)));
            self.timed(drop, Timed::Deck(d, DeckOp::Vol(v0)));
        }
        self.montee = Some(Montee { deck: c, drop, keep });
        let wait = (start - now) * 60.0 / bpm.max(1.0);
        let on = under.map(|d| format!(" sur {}", deck_letter(d))).unwrap_or_default();
        say(format!("  ▲ montée de {bars} mesures{on} : départ dans {}, drop dans {} (code sur {})", clock(wait), clock((drop - now) * 60.0 / bpm.max(1.0)), deck_letter(c)));
        true
    }

    /// Annule la montée en cours (son code s'éjecte, le morceau revient tout de suite).
    pub fn montee_stop(&mut self, shared: &Shared) {
        let Some(m) = self.montee.take() else {
            say("  montée : aucune en cours");
            return;
        };
        let _ = shared;
        self.montee_end(m);
        say("  montée annulée (les gestes déjà programmés sur le morceau passent quand même : `filter`/`vol` pour reprendre la main)");
    }

    fn montee_end(&mut self, m: Montee) {
        if self.decks[m.deck].is_some() {
            self.eject(m.deck);
        }
        self.set_vol(m.deck, m.keep.0);
        self.set_assign(m.deck, m.keep.1);
    }

    fn montee_tick(&mut self, shared: &Shared) {
        let Some(m) = self.montee.as_ref() else { return };
        // Le code a été remplacé ou éjecté entre-temps : la montée n'est plus à nous.
        if self.decks[m.deck].is_none() {
            self.montee = None;
            return;
        }
        if shared.pos_now() * 4.0 >= m.drop + 3.95
            && let Some(m) = self.montee.take()
        {
            self.montee_end(m);
        }
    }

    // ─── Variations génératives ─────────────────────────────────────────────

    /// `varie c [0.3] [toutes 8]` : toutes les `every` mesures, le set du deck joue une nouvelle
    /// variation de son code (quelques coups ajoutés, enlevés, déplacés, une note qui bouge) ;
    /// le fichier ne change pas.
    pub fn varie(&mut self, d: usize, audace: f32, every: u32, shared: &Shared) {
        let Some(f) = self.decks[d].as_ref() else {
            say(format!("  varie : pas de set .dj sur {}", deck_letter(d)));
            return;
        };
        let base = f.last_src.clone();
        let mut probe = crate::varie::Rng::new(1);
        if crate::varie::mutate(&base, 1.0, &mut probe, None).1.is_empty() {
            say(format!("  varie : rien à faire varier sur {} (aucune piste à motif simple)", deck_letter(d)));
            return;
        }
        if self.morph.as_ref().is_some_and(|m| m.deck == d) {
            self.morph = None;
            say("  morphing arrêté (les variations prennent la main)");
        }
        let now = shared.pos_now() * 4.0;
        let (audace, every) = (audace.clamp(0.05, 1.0), every.clamp(1, 64));
        self.varies[d] = Some(Varie { base: base.clone(), audace, every, next: ((now + 0.5) / 4.0).ceil() * 4.0, n: 0, playing: base, last: Vec::new() });
        say(format!(
            "  ✱ {} varie : audace {:.0} %, une variation toutes les {every} mesure{} — `varie {} off` pour revenir au code, `varie {} garde` pour l'écrire",
            deck_letter(d),
            audace * 100.0,
            if every > 1 { "s" } else { "" },
            deck_letter(d).to_ascii_lowercase(),
            deck_letter(d).to_ascii_lowercase()
        ));
    }

    /// `varie c off` : retour au code du fichier ; `garde` : la variation qui joue est écrite dedans.
    pub fn varie_stop(&mut self, d: usize, keep: bool) {
        let Some(v) = self.varies[d].take() else {
            say(format!("  varie : {} ne varie pas", deck_letter(d)));
            return;
        };
        if keep && v.playing != v.base {
            match self.save_set_src(d, &v.playing) {
                Ok(()) => say(format!("  ✱ {} : variation gardée (écrite dans le fichier)", deck_letter(d))),
                Err(e) => say(format!("  ✗ {e}")),
            }
        } else {
            let _ = self.apply_src(d, v.base, true);
            say(format!("  ✱ {} : retour au code du fichier, à la prochaine mesure", deck_letter(d)));
        }
    }

    fn varie_tick(&mut self, shared: &Shared) {
        if !shared.running.load(Ordering::Relaxed) || self.varies.iter().all(Option::is_none) {
            return;
        }
        let now = shared.pos_now() * 4.0;
        let key = self.harmony_key(shared);
        for d in 0..DECKS {
            let Some(file) = self.decks[d].as_ref().map(|f| f.last_src.clone()) else {
                self.varies[d] = None;
                continue;
            };
            let Some(v) = self.varies[d].as_mut() else { continue };
            // Le fichier a changé (éditeur, séquenceur) : on varie autour du nouveau code.
            if v.base != file {
                v.base = file;
            }
            if now < v.next - 0.5 {
                continue;
            }
            v.n += 1;
            v.next = if now > v.next { ((now + 0.5) / 4.0).ceil() * 4.0 } else { v.next } + v.every as f64 * 4.0;
            let mut rng = crate::varie::Rng::new(0x5eed ^ v.n.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (d as u64) << 56);
            let (src, what) = crate::varie::mutate(&v.base, v.audace, &mut rng, key);
            v.playing = src.clone();
            v.last = what.clone();
            let n = v.n;
            if self.apply_src(d, src, true) {
                say(format!("  ✱ {} variation {n} : {}", deck_letter(d), what.join(" · ")));
            }
        }
    }

    // ─── Morphing entre deux sets ───────────────────────────────────────────

    /// `morph c d 8` (ou `morph c "autre.dj" 8`) : le set de C se transforme en `to` sur `bars`
    /// mesures, un pas par mesure (motifs, réglages, tempo). Le fichier de C ne change pas.
    pub fn morph_start(&mut self, d: usize, to: &str, bars: u32, shared: &Shared) {
        let Some(f) = self.decks[d].as_ref() else {
            say(format!("  morph : pas de set .dj sur {}", deck_letter(d)));
            return;
        };
        let from = self.varies[d].as_ref().map_or_else(|| f.last_src.clone(), |v| v.playing.clone());
        let (target, label) = match deck_of(to) {
            Some(k) if k != d => match self.decks[k].as_ref() {
                Some(g) => (g.last_src.clone(), format!("le set de {}", deck_letter(k))),
                None => {
                    say(format!("  morph : pas de set .dj sur {}", deck_letter(k)));
                    return;
                }
            },
            Some(_) => {
                say("  morph : vers un autre deck, ou un fichier .dj");
                return;
            }
            None => {
                let p = PathBuf::from(to.trim_matches('"'));
                let p = if p.is_absolute() || p.exists() { p } else { self.sets_dir().join(&p) };
                let p = if p.extension().is_none() { p.with_extension("dj") } else { p };
                match std::fs::read_to_string(&p) {
                    Ok(s) => (s, format!("« {} »", p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())),
                    Err(e) => {
                        say(format!("  morph : {} : {e}", p.display()));
                        return;
                    }
                }
            }
        };
        let bank = f.bank.clone();
        if let Err(e) = lang::parse(&target, bank) {
            say(format!("  morph : le set d'arrivée ne se lit pas : {e}"));
            return;
        }
        if self.varies[d].take().is_some() {
            say(format!("  variations de {} arrêtées (le morphing prend la main)", deck_letter(d)));
        }
        let bars = bars.clamp(1, 64);
        let now = shared.pos_now() * 4.0;
        let start = ((now + 0.5) / 4.0).ceil() * 4.0;
        say(format!("  ⇝ {} se transforme en {label} sur {bars} mesure{} — `morph off` pour revenir", deck_letter(d), if bars > 1 { "s" } else { "" }));
        self.morph = Some(Morph { deck: d, from, to: target, bars, start, step: 1, label });
    }

    pub fn morph_stop(&mut self) {
        let Some(m) = self.morph.take() else {
            say("  morph : aucun en cours");
            return;
        };
        let src = self.decks[m.deck].as_ref().map(|f| f.last_src.clone()).unwrap_or(m.from);
        let _ = self.apply_src(m.deck, src, true);
        say(format!("  ⇝ morphing arrêté : {} revient à son code, à la prochaine mesure", deck_letter(m.deck)));
    }

    fn morph_tick(&mut self, shared: &Shared) {
        let Some(m) = self.morph.as_mut() else { return };
        if self.decks[m.deck].is_none() {
            self.morph = None;
            return;
        }
        let now = shared.pos_now() * 4.0;
        let at = m.start + (m.step as f64 - 1.0) * 4.0;
        if !shared.running.load(Ordering::Relaxed) || now < at - 0.5 {
            return;
        }
        let x = m.step as f32 / m.bars as f32;
        let src = crate::varie::morph(&m.from, &m.to, x, 0x6d6f_7270 ^ m.start.to_bits());
        let (d, step, bars, done) = (m.deck, m.step, m.bars, m.step >= m.bars);
        let label = m.label.clone();
        m.step += 1;
        if done {
            self.morph = None;
        }
        if self.apply_src(d, src, true) {
            if done {
                say(format!("  ⇝ {} joue {label} (morphing fini ; le fichier de {} n'a pas changé : `reload` pour y revenir)", deck_letter(d), deck_letter(d)));
            } else if step % 2 == 0 || bars <= 4 {
                say(format!("  ⇝ {} : {:.0} %", deck_letter(d), x * 100.0));
            }
        }
    }

    // ─── Le style du DJ ─────────────────────────────────────────────────────

    /// `style apprends [dossier]` : relit les scripts de soirée (`.mix`) et apprend tes transitions.
    pub fn style_learn(&mut self, dir: Option<&str>) {
        let dir = dir.map(PathBuf::from).unwrap_or_else(rec_dir);
        let files = crate::style::scripts_in(&dir);
        if files.is_empty() {
            say(format!("  style : aucun script de soirée (.mix) dans {} — `script on` pendant un mix pour en écrire", dir.display()));
            return;
        }
        let texts: Vec<String> = files.iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect();
        let p = crate::style::Profile::learn(&texts);
        if p.kinds.is_empty() {
            say(format!("  style : {} script(s) lus, mais aucune transition retrouvée", texts.len()));
            return;
        }
        if let Err(e) = p.save(&crate::style::Profile::file()) {
            say(format!("  ! style : {e}"));
        }
        self.style = Some(p);
        self.style_show();
    }

    pub fn style_show(&self) {
        let Some(p) = self.style.as_ref() else {
            say("  style : rien d'appris (`style apprends` relit tes scripts de soirée)");
            return;
        };
        let total = p.total().max(1);
        let list: Vec<String> = p.kinds.iter().map(|(k, n, b)| format!("{k} {} % ({} mes.)", n * 100 / total, b)).collect();
        say(format!("  style ({} transitions, {} soirée(s), {}) : {}", p.total(), p.scripts, if p.on { "le pilote et AUTO s'en servent" } else { "coupé" }, list.join(" · ")));
    }

    pub fn style_set(&mut self, on: bool) {
        let Some(p) = self.style.as_mut() else {
            say("  style : rien d'appris (`style apprends`)");
            return;
        };
        p.on = on;
        if let Err(e) = p.save(&crate::style::Profile::file()) {
            say(format!("  ! style : {e}"));
        }
        say(format!("  style {}", if on { "en marche : le pilote et AUTO choisissent comme toi" } else { "coupé" }));
    }

    /// Une transition comme tu les fais (si le style est appris et en marche) : genre, mesures, part (%).
    fn style_pick(&self, shared: &Shared, from: usize, to: usize) -> Option<(&'static str, f32, u32)> {
        let p = self.style.as_ref().filter(|p| p.on)?;
        let stems = shared.deck(from).stems.is_some() && shared.deck(to).stems.is_some();
        let (k, b, pct) = p.pick(self.style_n.get(), |k| !matches!(k, "pont" | "auto" | "drop") && (k != "stems" || stems))?;
        let k = TRANSITIONS.iter().copied().find(|x| *x == k)?;
        self.style_n.set(self.style_n.get() + 1);
        Some((k, b, pct))
    }
}

pub fn run(path: &Path, path_b: Option<&Path>, opts: LiveOpts) -> Result<(), String> {
    let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {} (crée-le avec `platine new {}`)", path.display(), path.display()))?;
    let shown = path.display().to_string().trim_start_matches(r"\\?\").to_string();
    // Fenêtre graphique par défaut ; --tui : interface du terminal ; --plain : console texte.
    let term = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    let gui = !opts.plain && !opts.tui;
    let tui = gui || (!opts.plain && term);
    let (log_tx, log_rx) = mpsc::channel::<String>();
    if tui {
        let _ = LOG.set(log_tx);
    }

    // Sortie principale : `--device`, sinon celle choisie à la dernière soirée (`sortie`), sinon celle par défaut.
    let saved = SavedOutputs::load();
    let mut notes: Vec<String> = Vec::new();
    let mut main_spec = opts.device.map(|i| i.to_string()).or_else(|| saved.main.clone());
    let (device, dev_name) = match output_device(main_spec.as_deref()) {
        Ok(x) => x,
        Err(e) if opts.device.is_none() => {
            notes.push(format!("sortie retenue indisponible ({e}) : sortie par défaut — `sortie N` pour en choisir une"));
            main_spec = None;
            output_device(None)?
        }
        Err(e) => return Err(e),
    };
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config: StreamConfig = supported.into();
    let sr = config.sample_rate as f32;

    let shared = Arc::new(Shared::new());
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (trash_tx, trash_rx) = mpsc::sync_channel::<Garbage>(16);
    let (note_tx, note_rx) = mpsc::sync_channel::<Notice>(64);
    // Les anciens sets sont libérés ici, hors du thread audio.
    thread::spawn(move || for _old in trash_rx {});
    // Les notices ont besoin de la console (créée plus bas) pour les captures du sampler.
    let console: Arc<std::sync::OnceLock<Weak<Mutex<Control>>>> = Arc::default();
    let console2 = console.clone();
    thread::spawn(move || {
        for n in note_rx {
            match n {
                Notice::Captured { pad, bars, buf, sr } => match console2.get().and_then(Weak::upgrade) {
                    Some(c) => c.lock().unwrap().captured(pad, bars, buf, sr),
                    None => say("  ✗ sampler : console indisponible"),
                },
                Notice::Applied { deck, bar } => {
                    let tag = if deck > 0 { format!(" (deck {})", deck_letter(deck)) } else { String::new() };
                    say(format!("  ▶ mesure {} : nouveau code en lecture{tag}", bar + 1))
                }
            }
        }
    });

    let mut engine = Engine::new(sr, shared.clone(), Some(trash_tx), Some(note_tx));

    // Casque : deuxième sortie audio, alimentée par le moteur via un tampon sans verrou.
    // Celui de la ligne de commande doit s'ouvrir ; celui retenu d'une soirée précédente, si possible.
    let mut cue_stream = None;
    let mut cue_name = None;
    let cue_spec = opts.cue.clone().or_else(|| saved.cue.clone());
    if let Some(spec) = &cue_spec {
        match open_cue(spec, config.sample_rate) {
            Ok((st, name, prod)) => {
                engine.set_cue_output(prod);
                cue_stream = Some(st);
                cue_name = Some(name);
            }
            Err(e) if opts.cue.is_some() => return Err(e),
            Err(e) => notes.push(format!("casque retenu « {spec} » indisponible ({e}) : `casque N` pour en choisir un")),
        }
    }

    // Entrée audio : un deck de plus (platine vinyle, autre table, ou ce que joue le PC).
    let mut input_stream = None;
    let mut input_name = None;
    let mut tap_cons = None;
    if let Some(spec) = &opts.input {
        let (st, name, cons) = open_input(spec, config.sample_rate, &dev_name)?;
        let (tap_p, tap_c) = rtrb::RingBuffer::<f32>::new(sr as usize / TAP_DECIM as usize * 12);
        engine.set_input(cons, Some(tap_p));
        input_stream = Some(st);
        input_name = Some(name);
        tap_cons = Some(tap_c);
    }

    // Enregistrement : pendant `rec on` (ou --rec), le thread audio pousse dans un tampon
    // circulaire sans verrou ; un autre thread écrit le fichier.
    let stop = Arc::new(AtomicBool::new(false));
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize * 2 * 4);
    let (rec_tx, rec_rx) = mpsc::channel::<RecMsg>();
    let rec_thread = {
        let stop = stop.clone();
        Some(thread::spawn(move || recorder(cons, rec_rx, stop)))
    };

    let core = Arc::new(Mutex::new(AudioCore { engine, rx: cmd_rx, rec: Some(prod), buf: vec![0f32; 1024] }));

    let mut info = vec![format!("sortie : {dev_name} · {} Hz", sr as u32)];
    info.append(&mut notes);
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
    // La sortie principale, tenue par son gardien (qui la rouvre si la carte son décroche).
    let (out_tx, out_rx) = mpsc::channel::<OutReq>();
    let keeper_stop = Arc::new(AtomicBool::new(false));
    let keeper = {
        let (ready_tx, ready_rx) = mpsc::channel();
        let keeper = Keeper {
            spec: main_spec.clone(),
            name: dev_name.clone(),
            want_sr: config.sample_rate,
            core: core.clone(),
            shared: shared.clone(),
            stop: keeper_stop.clone(),
            cue: cue_stream.take(),
            cue_name: cue_name.clone(),
            switch: out_rx,
            console: console.clone(),
        };
        let h = thread::spawn(move || keeper.run(ready_tx));
        ready_rx.recv().map_err(|_| "sortie audio : échec à l'ouverture".to_string())??;
        h
    };

    let ctl = Arc::new(Mutex::new(Control::new(cmd_tx.clone(), opts.midi_in.is_some(), info.clone())));
    {
        let mut c = ctl.lock().unwrap();
        c.cue_name = cue_name.clone();
        c.me = Arc::downgrade(&ctl);
        c.shared_arc = Some(shared.clone());
        c.out_tx = Some(out_tx);
        c.out_name = dev_name.clone();
        let _ = console.set(Arc::downgrade(&ctl));
        c.rec_tx = Some(rec_tx.clone());
        if let Some(r) = &opts.rec {
            c.rec_start(Some(r.clone()), &shared)?;
        }
        c.has_input = input_stream.is_some();
        if let Some(n) = &input_name {
            c.info.push(format!("entrée : {n}"));
        }
    }
    if let Some(s) = &input_stream {
        s.play().map_err(|e| e.to_string())?;
    }
    // LED du contrôleur : sa sortie MIDI (souvent du même nom que son entrée).
    let mut led_thread = None;
    if let Some(spec) = opts.midi_led.as_ref().or(opts.midi_ctl.as_ref()) {
        match midi::open_output(spec) {
            Ok((conn, name)) => {
                ctl.lock().unwrap().info.push(format!("LED du contrôleur → {name}"));
                let (ctl, shared, stop) = (ctl.clone(), shared.clone(), stop.clone());
                led_thread = Some(thread::spawn(move || led_loop(&ctl, &shared, conn, &stop)));
            }
            Err(e) if opts.midi_led.is_some() => return Err(format!("LED du contrôleur : {e}")),
            Err(_) => ctl.lock().unwrap().info.push("LED du contrôleur : pas de sortie MIDI à ce nom (--midi-led <port>)".into()),
        }
    }

    if !tui {
        println!("Platine — {shown}");
        for l in &ctl.lock().unwrap().info {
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
        // L'entrée prend le premier deck libre.
        if c.has_input
            && let Some(d) = (1..DECKS).find(|&d| !c.occupied(d))
        {
            c.load_input(d);
            c.center_for_input(d);
        }
        // Contrôleur : fichier donné, sinon controleur.map à côté du set.
        let map = opts.map.clone().or_else(|| path.parent().map(|p| p.join("controleur.map")).filter(|p| p.exists()));
        if let Some(m) = map {
            match c.load_map_file(&m) {
                Ok(n) => say(format!("  contrôleur : {n} affectation(s) lues dans {}", m.display())),
                Err(e) if opts.map.is_some() => return Err(e),
                Err(e) => say(format!("  ✗ {e}")),
            }
        }
        if opts.link {
            c.enable_link(&shared);
        }
        c.default_music(opts.music.as_deref());
        c.achats = crate::achats::Achats::load(&crate::library::Crate::dir());
        c.import_auto();
    c.queue_load();
    c.plan_load();
        c.sr = sr;
        c.load_pads();
        c.reload_crates();
        // Session : la précédente ne s'est pas fermée normalement (plantage, coupure de courant) ?
        let file = media::data_dir().join("session.txt");
        if let Ok(text) = std::fs::read_to_string(&file)
            && text.lines().any(|l| l.starts_with("track ") || l.starts_with("set "))
        {
            c.restorable = Some(text);
            say("  ⟲ la dernière session s'est arrêtée brutalement : `restore` pour retrouver morceaux, positions, console et historique (en pause) — `restore no` pour l'oublier");
        }
        c.session_file = Some(file);
    }
    let ctl_w = ctl.clone();
    thread::spawn(move || {
        while fs_rx.recv().is_ok() {
            // Regroupe les rafales d'évènements d'une même sauvegarde.
            while fs_rx.recv_timeout(Duration::from_millis(60)).is_ok() {}
            ctl_w.lock().unwrap().reload(false);
        }
    });
    {
        let (ctl, shared, tx, stop) = (ctl.clone(), shared.clone(), cmd_tx.clone(), stop.clone());
        thread::spawn(move || link_loop(&ctl, &shared, &tx, &stop));
    }
    if let Some(tap) = tap_cons {
        let (ctl, shared, tx, stop) = (ctl.clone(), shared.clone(), cmd_tx.clone(), stop.clone());
        thread::spawn(move || follow_loop(&ctl, &shared, &tx, tap, sr, &stop));
    }
    {
        let (ctl, shared, stop) = (ctl.clone(), shared.clone(), stop.clone());
        thread::spawn(move || session_loop(&ctl, &shared, &stop));
    }

    if gui {
        crate::gui::run(&ctl, &cmd_tx, &shared, log_rx)?;
    } else if tui {
        crate::tui::run(&ctl, &cmd_tx, &shared, log_rx).map_err(|e| e.to_string())?;
    } else {
        repl(&ctl, &cmd_tx, &shared);
    }

    if let Some(f) = ctl.lock().unwrap().save_bilan() {
        println!("bilan de la soirée : {} (`bilan` pendant la soirée)", f.display());
    }
    // Sortie normale : pas de session à reprendre.
    if let Some(f) = ctl.lock().unwrap().session_file.take() {
        let _ = std::fs::remove_file(f);
    }
    keeper_stop.store(true, Ordering::Relaxed);
    let _ = keeper.join(); // ferme la sortie principale et le casque
    drop(input_stream);
    let rec_file = {
        let mut c = ctl.lock().unwrap();
        c.watcher = None;
        c.link = None; // Link dit au revoir aux autres pairs
        c.now = None;
        c.crowd = None;
        c.rec.take().map(|r| {
            let _ = r.write_chapters();
            r.file
        })
    };
    stop.store(true, Ordering::Relaxed);
    if let Some(h) = led_thread {
        let _ = h.join(); // éteint les LED avant de partir
    }
    if let Some(h) = rec_thread {
        let _ = h.join();
        if let Some(r) = &rec_file {
            println!("● enregistrement terminé : {} (chapitres : .cue et .txt à côté)", r.display());
        }
    }
    Ok(())
}

/// Allume les LED du contrôleur selon l'état de Platine (play, cue, sync, hot cues…).
/// N'envoie que les changements, et tout l'état toutes les 2 s (contrôleur rebranché).
fn led_loop(ctl: &Mutex<Control>, shared: &Shared, mut out: midir::MidiOutputConnection, stop: &AtomicBool) {
    let mut sent: Vec<([u8; 2], bool)> = Vec::new();
    let mut refresh = Instant::now();
    let t0 = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        // Clignotement : sur les temps quand le maître joue, sinon 2 fois par seconde.
        let blink = if shared.running.load(Ordering::Relaxed) {
            (shared.pos_now() * 4.0).fract() < 0.5
        } else {
            (t0.elapsed().as_millis() / 250).is_multiple_of(2)
        };
        let now = ctl.lock().unwrap().led_states(shared, blink);
        if refresh.elapsed() > Duration::from_secs(2) {
            sent.clear();
            refresh = Instant::now();
        }
        // Boutons qui ne sont plus affectés : on les éteint.
        for (k, _) in sent.iter().filter(|(k, on)| *on && !now.iter().any(|(n, _)| n == k)) {
            let _ = out.send(&[k[0], k[1], 0]);
        }
        sent.retain(|(k, _)| now.iter().any(|(n, _)| n == k));
        for &(k, on) in &now {
            if !sent.iter().any(|&(s, v)| s == k && v == on) {
                let _ = out.send(&[k[0], k[1], if on { 127 } else { 0 }]);
                sent.retain(|(s, _)| *s != k);
                sent.push((k, on));
            }
        }
        thread::sleep(Duration::from_millis(30));
    }
    for (k, _) in sent {
        let _ = out.send(&[k[0], k[1], 0]);
    }
}

/// Ableton Link ↔ moteur : tempo dans les deux sens, phase dictée par la session.
fn link_loop(ctl: &Mutex<Control>, shared: &Shared, tx: &Sender<Cmd>, stop: &AtomicBool) {
    let mut known: Option<f64> = None;
    let mut remote_seen = 0u64;
    let mut peers_prev = 0usize;
    let mut last_phase = Instant::now();
    // Après un tempo venu du réseau, le moteur met un bloc à l'appliquer : ne pas le prendre pour un changement local.
    let mut quiet_until = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(20));
        let Some(link) = ctl.lock().unwrap().link.clone() else {
            known = None;
            peers_prev = 0;
            continue;
        };
        let now = Instant::now();
        let host = |t: Instant| (shared.ns_of(t) / 1000) as i64;
        let peers = link.peers();
        if peers != peers_prev {
            let _ = tx.send(Cmd::LinkActive(peers > 0));
            ctl.lock().unwrap().link_peers = peers;
            say(match peers {
                0 => "  Link : plus aucun pair — le tempo redevient libre".to_string(),
                n => format!("  Link : {n} pair(s) dans la session — tempo {:.2} bpm, Platine se cale sur la mesure", link.tempo()),
            });
            peers_prev = peers;
        }
        let ours = shared.bpm() as f64;
        let theirs = link.tempo();
        let k = *known.get_or_insert(theirs);
        let rc = link.remote_changes();
        if rc != remote_seen || (theirs - k).abs() > 0.001 {
            remote_seen = rc;
            known = Some(theirs);
            if (theirs - ours).abs() > 0.001 {
                let _ = tx.send(Cmd::Bpm { bpm: theirs as f32, bars: 0.0 });
                quiet_until = now + Duration::from_millis(200);
            }
        } else if now > quiet_until && (ours - k).abs() > 0.001 {
            link.set_tempo(ours, host(now));
            known = Some(ours);
        }
        if peers > 0 && last_phase.elapsed() > Duration::from_millis(250) {
            last_phase = now;
            let _ = tx.send(Cmd::LinkPhase { beat: link.beat_at(host(now)), at: now });
        }
    }
}

/// La soirée, deux fois par seconde : historique des morceaux joués ; toutes les 5 s, la session.
fn session_loop(ctl: &Mutex<Control>, shared: &Shared, stop: &AtomicBool) {
    let mut last = Instant::now();
    let mut n = 0u32;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(500));
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();
        let mut c = ctl.lock().unwrap();
        c.tick(shared, dt);
        n += 1;
        if n.is_multiple_of(10) {
            c.save_session(shared);
        }
    }
}

/// `follow` : mesure le tempo et la phase de l'entrée audio sur les 10 dernières secondes,
/// toutes les 2 s, et y cale le maître.
fn follow_loop(ctl: &Mutex<Control>, shared: &Shared, tx: &Sender<Cmd>, mut tap: rtrb::Consumer<f32>, sr: f32, stop: &AtomicBool) {
    let rate = sr / TAP_DECIM as f32;
    let cap = (rate * 10.0) as usize;
    let mut win: std::collections::VecDeque<f32> = std::collections::VecDeque::with_capacity(cap + 4096);
    let mut popped = 0u64;
    let mut last = Instant::now();
    let mut lost = false;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
        let (count, pos) = shared.tap_state();
        while popped < count {
            match tap.pop() {
                Ok(x) => {
                    win.push_back(x);
                    popped += 1;
                }
                Err(_) => break,
            }
        }
        while win.len() > cap {
            win.pop_front();
        }
        if !ctl.lock().unwrap().follow || last.elapsed() < Duration::from_secs(2) || win.len() < cap / 2 {
            continue;
        }
        last = Instant::now();
        let buf: Vec<f32> = win.iter().copied().collect();
        let grid = crate::analysis::analyze(&buf, rate).filter(|g| g.confidence > 0.2);
        let Some(g) = grid else {
            if !lost {
                say("  follow : pas de tempo net dans l'entrée (break, silence ?) — le tempo reste où il est");
                lost = true;
            }
            continue;
        };
        lost = false;
        let bpm = shared.bpm() as f64;
        if (g.bpm - bpm).abs() > 0.05 {
            let _ = tx.send(Cmd::Bpm { bpm: g.bpm as f32, bars: 0.0 });
        }
        // Dernier temps entendu dans la fenêtre → position du maître à cet instant.
        let period = 60.0 / g.bpm;
        let len = buf.len() as f64 / rate as f64;
        let t_last = g.first_beat + ((len - g.first_beat) / period).floor() * period;
        let pos_at = pos - (len - t_last) * bpm / 240.0;
        let err = (pos_at * 4.0 + 0.5).rem_euclid(1.0) - 0.5; // en temps ; > 0 : Platine en avance
        if err.abs() > 0.02 {
            let _ = tx.send(Cmd::Nudge(-err / 4.0));
        }
    }
}

/// Ouvre l'entrée audio. `pc` ou `pc:<sortie>` : capte ce que joue une sortie du PC (loopback WASAPI).
fn open_input(spec: &str, sr: u32, out_name: &str) -> Result<(Stream, String, rtrb::Consumer<f32>), String> {
    let loop_spec = if spec == "pc" { Some("") } else { spec.strip_prefix("pc:") };
    let (dev, name, sup) = match loop_spec {
        Some(out) => {
            let (dev, name) = if out.is_empty() {
                let d = cpal::default_host().default_output_device().ok_or("aucune sortie audio à capter")?;
                let n = d.description().map(|x| x.to_string()).unwrap_or_default();
                (d, n)
            } else {
                find_output(out)?
            };
            if name == out_name {
                return Err(format!(
                    "« {name} » est aussi la sortie de Platine : la capter ferait boucler le son. Envoie la musique du PC vers une autre sortie (ou un câble virtuel), ou choisis une autre sortie pour Platine avec --device"
                ));
            }
            let sup = dev.default_output_config().map_err(|e| e.to_string())?;
            (dev, format!("{name} (ce que joue le PC)"), sup)
        }
        None => {
            let (dev, name) = find_input(spec)?;
            let sup = dev.default_input_config().map_err(|e| e.to_string())?;
            (dev, name, sup)
        }
    };
    if sup.sample_rate() != sr {
        return Err(format!(
            "entrée « {name} » à {} Hz, sortie à {sr} Hz : règle-les sur la même fréquence (Paramètres son de Windows → Propriétés → Format)",
            sup.sample_rate()
        ));
    }
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize); // 500 ms stéréo
    let fmt = sup.sample_format();
    let cfg: StreamConfig = sup.into();
    let st = match fmt {
        SampleFormat::F32 => build_in::<f32>(&dev, cfg, prod),
        SampleFormat::I16 => build_in::<i16>(&dev, cfg, prod),
        SampleFormat::U16 => build_in::<u16>(&dev, cfg, prod),
        SampleFormat::I32 => build_in::<i32>(&dev, cfg, prod),
        SampleFormat::F64 => build_in::<f64>(&dev, cfg, prod),
        f => return Err(format!("format audio de l'entrée non géré : {f}")),
    }?;
    Ok((st, name, cons))
}

fn build_in<T>(device: &Device, config: StreamConfig, mut prod: rtrb::Producer<f32>) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = config.channels as usize;
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                for fr in data.chunks(ch) {
                    let l = <f32 as FromSample<T>>::from_sample_(fr[0]);
                    let r = if ch > 1 { <f32 as FromSample<T>>::from_sample_(fr[1]) } else { l };
                    if prod.slots() >= 2 {
                        let _ = prod.push(l);
                        let _ = prod.push(r);
                    }
                }
            },
            |e| say(format!("  ! entrée audio : {e}")),
            None,
        )
        .map_err(|e| e.to_string())
}

/// Entrée audio par numéro ou morceau de nom.
fn find_input(spec: &str) -> Result<(Device, String), String> {
    let host = cpal::default_host();
    let devs: Vec<(Device, String)> = host
        .input_devices()
        .map_err(|e| e.to_string())?
        .map(|d| {
            let n = d.description().map(|x| x.to_string()).unwrap_or_default();
            (d, n)
        })
        .collect();
    if let Ok(i) = spec.parse::<usize>() {
        return devs.into_iter().nth(i).ok_or_else(|| format!("entrée {i} introuvable (voir `platine devices`)"));
    }
    let s = spec.to_lowercase();
    devs.into_iter().find(|(_, n)| n.to_lowercase().contains(&s)).ok_or_else(|| format!("aucune entrée audio ne contient '{spec}' (voir `platine devices`)"))
}

/// Ce que possède le thread audio. Le verrou n'est jamais disputé : seul le flux en cours le
/// prend (`try_lock`, sans attente) ; après une coupure, un nouveau flux le reprend.
struct AudioCore {
    engine: Engine,
    rx: Receiver<Cmd>,
    rec: Option<rtrb::Producer<f32>>,
    buf: Vec<f32>,
}

/// Ouvre la sortie (numéro `spec`, sinon celle par défaut) à la fréquence du moteur.
fn open_output(spec: Option<&str>, want_sr: u32, core: &Arc<Mutex<AudioCore>>, shared: &Arc<Shared>, lost: &Arc<AtomicBool>) -> Result<(Stream, String), String> {
    let (device, name) = output_device(spec)?;
    let sup = device.default_output_config().map_err(|e| e.to_string())?;
    if sup.sample_rate() != want_sr {
        return Err(format!("« {name} » est à {} Hz, Platine tourne à {want_sr} Hz", sup.sample_rate()));
    }
    let format = sup.sample_format();
    let config: StreamConfig = sup.into();
    let (c, s, l) = (core.clone(), shared.clone(), lost.clone());
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, c, s, l),
        SampleFormat::I16 => build::<i16>(&device, config, c, s, l),
        SampleFormat::U16 => build::<u16>(&device, config, c, s, l),
        SampleFormat::I32 => build::<i32>(&device, config, c, s, l),
        SampleFormat::F64 => build::<f64>(&device, config, c, s, l),
        f => return Err(format!("format audio non géré : {f}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, name))
}

/// Gardien des sorties audio (thread à part) : il tient la sortie principale et le casque.
/// Si la carte son décroche (erreur, ou plus aucun bloc demandé pendant 2 s), il rouvre la même
/// sortie dès qu'elle revient ; sur demande (`sortie`, `casque`), il passe sur une autre en direct.
/// Le set continue d'avancer dans le moteur : on retombe dans la musique là où elle en est.
struct Keeper {
    /// Sortie principale demandée (None : celle par défaut) et son nom.
    spec: Option<String>,
    name: String,
    want_sr: u32,
    core: Arc<Mutex<AudioCore>>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    cue: Option<Stream>,
    cue_name: Option<String>,
    switch: Receiver<OutReq>,
    console: Arc<OnceLock<Weak<Mutex<Control>>>>,
}

impl Keeper {
    fn run(mut self, ready: Sender<Result<(), String>>) {
        let lost = Arc::new(AtomicBool::new(false));
        let mut stream = match open_output(self.spec.as_deref(), self.want_sr, &self.core, &self.shared, &lost) {
            Ok((s, name)) => {
                self.name = name;
                let _ = ready.send(Ok(()));
                Some(s)
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let (mut seen, mut still) = (self.shared.callbacks.load(Ordering::Relaxed), 0u32);
        while !self.stop.load(Ordering::Relaxed) {
            match self.switch.recv_timeout(Duration::from_millis(250)) {
                Ok(req) => {
                    self.on_request(req, &mut stream, &lost);
                    (seen, still) = (self.shared.callbacks.load(Ordering::Relaxed), 0);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(250)),
            }
            let n = self.shared.callbacks.load(Ordering::Relaxed);
            if n != seen {
                (seen, still) = (n, 0);
            } else {
                still += 1;
            }
            if !lost.swap(false, Ordering::Relaxed) && still < 8 {
                continue;
            }
            say("  ! sortie audio perdue : reconnexion… (le set continue)");
            drop(stream.take());
            let mut tries = 0u32;
            while !self.stop.load(Ordering::Relaxed) {
                match open_output(self.spec.as_deref(), self.want_sr, &self.core, &self.shared, &lost) {
                    Ok((s, name)) => {
                        say(format!("  ✓ son rétabli sur « {name} »"));
                        stream = Some(s);
                        break;
                    }
                    Err(e) => {
                        if tries.is_multiple_of(10) {
                            say(format!("  … sortie audio indisponible ({e}) : nouvel essai chaque seconde"));
                        }
                        tries += 1;
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
            (seen, still) = (self.shared.callbacks.load(Ordering::Relaxed), 0);
        }
        drop(stream);
        drop(self.cue.take());
    }

    /// Changement de sortie demandé : la nouvelle s'ouvre d'abord, l'ancienne se ferme ensuite
    /// (au pire un bloc de silence). En cas d'échec, on garde celle qui marche.
    fn on_request(&mut self, req: OutReq, stream: &mut Option<Stream>, lost: &Arc<AtomicBool>) {
        match req {
            OutReq::Main(spec) => match open_output(spec.as_deref(), self.want_sr, &self.core, &self.shared, lost) {
                Ok((s, name)) => {
                    drop(stream.replace(s));
                    say(format!("  ✓ sortie principale : « {name} »"));
                    self.spec = spec.map(|_| name.clone());
                    self.name = name;
                }
                Err(e) => say(format!("  ✗ sortie : {e} — on reste sur « {} »", self.name)),
            },
            OutReq::Cue(Some(spec)) => match open_cue(&spec, self.want_sr) {
                Ok((st, name, prod)) => {
                    // Le verrou du moteur, un instant : le thread audio joue un bloc de silence au pire.
                    self.core.lock().unwrap().engine.set_cue_output(prod);
                    drop(self.cue.replace(st));
                    say(format!("  ✓ casque : « {name} » (`cue a` pour pré-écouter un deck)"));
                    self.cue_name = Some(name);
                }
                Err(e) => say(format!("  ✗ casque : {e}")),
            },
            OutReq::Cue(None) => {
                self.core.lock().unwrap().engine.clear_cue_output();
                drop(self.cue.take());
                self.cue_name = None;
                say("  casque débranché de Platine");
            }
        }
        // La console connaît les noms ; le choix est retenu pour les prochaines soirées.
        if let Some(c) = self.console.get().and_then(Weak::upgrade) {
            let mut c = c.lock().unwrap();
            c.out_name = self.name.clone();
            if c.cue_name.is_some() && self.cue_name.is_none() {
                c.cue = CueTarget::Off;
                let _ = c.tx.send(Cmd::Cue(CueTarget::Off));
            }
            c.cue_name = self.cue_name.clone();
        }
        SavedOutputs { main: self.spec.clone(), cue: self.cue_name.clone() }.save();
    }
}

fn build<T>(device: &Device, config: StreamConfig, core: Arc<Mutex<AudioCore>>, shared: Arc<Shared>, lost: Arc<AtomicBool>) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels as usize;
    let sr = config.sample_rate as f32;
    const BLOCK: usize = 512;
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let t0 = Instant::now();
                let frames = data.len() / ch;
                shared.block.store(frames as u32, Ordering::Relaxed);
                shared.callbacks.fetch_add(1, Ordering::Relaxed);
                let Ok(mut core) = core.try_lock() else {
                    data.fill(T::EQUILIBRIUM);
                    return;
                };
                let AudioCore { engine, rx, rec, buf } = &mut *core;
                let recording = shared.recording.load(Ordering::Relaxed);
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
                        if recording
                            && let Some(p) = rec.as_mut()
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
            move |e| {
                // Carte débranchée ou changée : le gardien rouvre la sortie.
                if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::DeviceChanged) {
                    lost.store(true, Ordering::Relaxed);
                } else {
                    say(format!("  ! audio : {e}"));
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Sortie audio par numéro ou morceau de nom (comme les ports MIDI).
fn find_output(spec: &str) -> Result<(Device, String), String> {
    let host = cpal::default_host();
    let mut devs: Vec<(Device, String)> = host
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
    // Le nom exact d'abord (« Haut-parleurs » ne doit pas prendre « Haut-parleurs (2) »), sinon un morceau du nom.
    let s = spec.to_lowercase();
    if let Some(i) = devs.iter().position(|(_, n)| n.to_lowercase() == s) {
        return Ok(devs.swap_remove(i));
    }
    devs.into_iter().find(|(_, n)| n.to_lowercase().contains(&s)).ok_or_else(|| format!("aucune sortie audio ne contient '{spec}' (voir `platine devices`)"))
}

/// Ouvre le casque `spec` à la fréquence du moteur, déjà en lecture ; le moteur y écrira par le producteur rendu.
fn open_cue(spec: &str, want_sr: u32) -> Result<(Stream, String, rtrb::Producer<f32>), String> {
    let (dev, name) = find_output(spec)?;
    let sup = dev.default_output_config().map_err(|e| e.to_string())?;
    if sup.sample_rate() != want_sr {
        return Err(format!(
            "casque « {name} » à {} Hz, sortie principale à {want_sr} Hz : règle-les sur la même fréquence (Paramètres son de Windows → Propriétés → Format)",
            sup.sample_rate()
        ));
    }
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(want_sr as usize / 5 * 2); // 200 ms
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
    st.play().map_err(|e| e.to_string())?;
    Ok((st, name, prod))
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

/// Thread de l'enregistreur : vide le tampon circulaire dans le WAV en cours (`rec on` / `rec off`).
fn recorder(mut cons: rtrb::Consumer<f32>, rx: Receiver<RecMsg>, stop: Arc<AtomicBool>) {
    let mut w: Option<Wav> = None;
    let mut last_flush = Instant::now();
    let drain = |cons: &mut rtrb::Consumer<f32>, w: &mut Option<Wav>| {
        while let Ok(x) = cons.pop() {
            if let Some(w) = w.as_mut() {
                let _ = w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
        }
    };
    loop {
        while let Ok(m) = rx.try_recv() {
            match m {
                RecMsg::Start(new) => {
                    drain(&mut cons, &mut w);
                    if let Some(old) = w.replace(new) {
                        let _ = old.finalize();
                    }
                }
                RecMsg::Stop => {
                    drain(&mut cons, &mut w);
                    if let Some(old) = w.take() {
                        let _ = old.finalize();
                    }
                }
            }
        }
        drain(&mut cons, &mut w);
        if stop.load(Ordering::Relaxed) && cons.slots() == 0 {
            break;
        }
        // Met l'en-tête à jour régulièrement : le fichier reste lisible même après un crash.
        if last_flush.elapsed() > Duration::from_secs(1) {
            if let Some(w) = w.as_mut() {
                let _ = w.flush();
            }
            last_flush = Instant::now();
        }
        thread::sleep(Duration::from_millis(20));
    }
    if let Some(w) = w {
        let _ = w.finalize();
    }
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

    #[test]
    fn morceau_charge_et_analyse() {
        let dir = std::env::temp_dir().join(format!("platine-morceau-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("piste.wav");
        // 20 s de kick à 125 bpm, premier temps à 0.2 s.
        let spec = hound::WavSpec { channels: 2, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        let period = 60.0 / 125.0;
        for i in 0..44100 * 20 {
            let t = i as f64 / 44100.0 - 0.2;
            let ph = if t >= 0.0 { t % period } else { 1.0 };
            let x = if ph < 0.15 { (ph * 55.0 * std::f64::consts::TAU).sin() * (1.0 - ph / 0.15) } else { 0.0 };
            let s = (x * 20000.0) as i16;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let (tx, rx) = mpsc::channel();
        let ctl = Arc::new(Mutex::new(Control::new(tx, false, Vec::new())));
        ctl.lock().unwrap().me = Arc::downgrade(&ctl);
        ctl.lock().unwrap().load(2, &wav).unwrap();
        assert!(ctl.lock().unwrap().media[2].as_ref().unwrap().loading);
        let player = rx.recv_timeout(Duration::from_secs(20)).ok().and_then(|m| if let Cmd::LoadPlayer { deck, player } = m { Some((deck, player)) } else { None });
        let (deck, player) = player.expect("le morceau arrive au moteur");
        assert_eq!(deck, 2);
        assert!((player.bpm - 125.0).abs() < 0.05, "tempo détecté : {}", player.bpm);
        assert!(((player.first_beat - 0.2) / period).fract().abs() < 0.03 || ((player.first_beat - 0.2) / period).fract() > 0.97, "grille : {}", player.first_beat);
        // Laisse le thread finir de mettre à jour le deck.
        for _ in 0..50 {
            if !ctl.lock().unwrap().media[2].as_ref().unwrap().loading {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let c = ctl.lock().unwrap();
        let m = c.media[2].as_ref().unwrap();
        assert!(!m.loading && (m.secs - 20.0).abs() < 0.01);
        // L'analyse est gardée : la prochaine fois, pas de nouvelle analyse.
        let canon = std::fs::canonicalize(&wav).unwrap();
        assert!(media::load_meta(&canon).is_some_and(|x| (x.bpm - m.meta.bpm).abs() < 1e-3));
        drop(c);
        media::forget_meta(&canon);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chargement_protege_et_deck_libre() {
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        let sh = Shared::new();
        let track = |name: &str| Some(TrackDeck { path: name.into(), name: name.into(), meta: media::Meta::default(), secs: 100.0, loading: false, wave: None, parts: None });
        assert_eq!(c.free_deck(&sh), Some(0), "A vide");
        c.media[0] = track("a.mp3");
        sh.test_playing(0, true);
        assert_eq!(c.free_deck(&sh), Some(1), "A joue : B");
        c.media[1] = track("b.mp3");
        sh.test_playing(1, true);
        assert_eq!(c.free_deck(&sh), Some(2), "A et B jouent : C");
        sh.test_playing(1, false);
        assert_eq!(c.free_deck(&sh), Some(1), "B est arrêté : on le remplace");
        // Un morceau qui joue n'est pas remplacé par erreur.
        let err = c.load_checked(0, Path::new("ailleurs.mp3"), &sh, false).unwrap_err();
        assert!(err.contains("pause a") && err.contains("load!"), "{err}");
        assert!(c.media[0].as_ref().is_some_and(|m| m.name == "a.mp3"));
    }

    #[test]
    fn gain_automatique_et_reglage() {
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let meta = media::Meta { bpm: 128.0, gain_db: Some(-3.0), ..Default::default() };
        assert!((c.gain_for(&meta, 1) - 10f32.powf(-3.0 / 20.0)).abs() < 1e-6, "gain automatique");
        c.media[1] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta: meta.clone(), secs: 100.0, loading: false, wave: None, parts: None });
        c.set_trim(1, 1.0);
        assert!((c.gain_for(&meta, 1) - 10f32.powf(-2.0 / 20.0)).abs() < 1e-6, "automatique + réglage");
        assert!(rx.try_iter().any(|cmd| matches!(cmd, Cmd::Deck { deck: 1, op: DeckOp::Gain(g) } if (g - 10f32.powf(-0.1)).abs() < 1e-6)));
        c.set_autogain(false);
        assert!((c.gain_for(&meta, 1) - 10f32.powf(1.0 / 20.0)).abs() < 1e-6, "réglage seul");
        c.set_trim(1, 40.0);
        assert_eq!(c.trim[1], 12.0, "borné");
    }

    #[test]
    fn sorties_retenues_et_changees_en_direct() {
        let s = SavedOutputs::parse("sortie=Haut-parleurs (Realtek)\ncasque=\n");
        assert_eq!(s.main.as_deref(), Some("Haut-parleurs (Realtek)"));
        assert_eq!(s.cue, None, "vide : pas de casque");
        let back = SavedOutputs::parse(&SavedOutputs { main: None, cue: Some("Casque USB".into()) }.text());
        assert_eq!((back.main, back.cue.as_deref()), (None, Some("Casque USB")));

        let (tx, _rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let (otx, orx) = mpsc::channel();
        ctl.lock().unwrap().out_tx = Some(otx);
        exec("casque a", &ctl, &tx, &sh);
        assert!(orx.try_recv().is_err(), "« casque a » : sûrement `cue a`, on ne touche pas aux sorties");
        exec("sortie 2", &ctl, &tx, &sh);
        exec("casque Casque USB", &ctl, &tx, &sh);
        exec("casque off", &ctl, &tx, &sh);
        exec("sortie défaut", &ctl, &tx, &sh);
        let got: Vec<OutReq> = orx.try_iter().collect();
        assert!(matches!(&got[..], [OutReq::Main(Some(a)), OutReq::Cue(Some(b)), OutReq::Cue(None), OutReq::Main(None)] if a == "2" && b == "Casque USB"));
    }

    #[test]
    fn preparation_notes_tri_et_grille() {
        use crate::library::{Note, Sort};
        let notes = crate::library::parse_notes("4 2\tC:/m/a.mp3\n0 0\tC:/m/vide.mp3\nfaux\n9 3\tC:/m/b.mp3\n");
        assert_eq!(notes.len(), 2, "les notes vides et les lignes abîmées sont ignorées");
        assert_eq!(notes[Path::new("C:/m/b.mp3")], Note { stars: 5, energy: 3 }, "plafonné à 5");
        assert_eq!(crate::library::parse_notes(&crate::library::notes_text(&notes)), notes);

        let dir = std::env::temp_dir().join(format!("platine-notes-{}", std::process::id()));
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        c.notes_file = dir.join("notes.txt");
        let sh = Shared::new();
        let root = Path::new("C:/m");
        c.library = ["Calme.mp3", "Banger.mp3", "Moyen.mp3", "Rien.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
        c.apply_notes();
        let p = |i: usize, c: &Control| c.library[i].path.clone();
        c.set_note(&p(0, &c), Some(3), Some(1));
        c.set_note(&p(1, &c), Some(5), Some(5));
        c.set_note(&p(2, &c), Some(3), Some(3));
        c.set_note(&p(1, &c), None, Some(4));
        assert_eq!(c.library[1].note, Note { stars: 5, energy: 4 }, "l'énergie seule ne touche pas aux étoiles");
        let names = |v: Vec<usize>, c: &Control| v.iter().map(|&i| c.library[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(c.browse("", Sort::Stars, &sh), &c), ["Banger", "Moyen", "Calme", "Rien"]);
        assert_eq!(names(c.browse("", Sort::Energy, &sh), &c), ["Banger", "Moyen", "Calme", "Rien"]);
        // Gardé dans le fichier, relu au prochain parcours de la bibliothèque.
        let mut again = Control::new(mpsc::channel().0, false, Vec::new());
        again.notes_file = c.notes_file.clone();
        again.library = c.library.iter().map(|e| crate::library::Entry::new(root, e.path.clone())).collect();
        again.apply_notes();
        assert_eq!(again.library[2].note, Note { stars: 3, energy: 3 });
        // Reclique sur la même valeur dans la fenêtre : 0 efface ; tout effacé, la ligne disparaît.
        c.set_note(&p(0, &c), Some(0), Some(0));
        assert!(!std::fs::read_to_string(&c.notes_file).unwrap().contains("Calme"));
        let _ = std::fs::remove_dir_all(&dir);

        // Grille corrigée sur un deck : la bibliothèque affiche aussitôt le nouveau tempo.
        let track = root.join("Test grille platine.mp3");
        c.library.push(crate::library::Entry::new(root, track.clone()));
        c.media[0] = Some(TrackDeck { path: track.clone(), name: "t".into(), meta: media::Meta { bpm: 64.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        c.grid(0, &["x2"], &sh);
        media::forget_meta(&track);
        assert_eq!(c.library.last().unwrap().bpm(), Some(128.0));
    }

    #[test]
    fn rack_d_effets_en_console() {
        assert_eq!(fx_time(0.75), "3/4 temps");
        assert_eq!(fx_time(0.5), "1/2 temps");
        assert_eq!(fx_time(0.125), "1/8 temps");
        assert_eq!(fx_time(8.0), "8 temps");
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        exec("effet echo 0.6 1/2", &ctl, &tx, &sh);
        exec("effet reverb", &ctl, &tx, &sh);
        exec("effet phaser time 16", &ctl, &tx, &sh);
        exec("effet filtre on", &ctl, &tx, &sh);
        {
            let c = ctl.lock().unwrap();
            assert_eq!(c.mfx[0], (true, 0.6, 0.5));
            assert!(c.mfx[1].0, "reverb basculée");
            assert_eq!(c.mfx[2], (false, 0.5, 16.0), "la période ne met pas en marche");
            assert!(c.mfx[4].0);
        }
        exec("effet off", &ctl, &tx, &sh);
        assert!(ctl.lock().unwrap().mfx.iter().all(|u| !u.0));
        let sent: Vec<Cmd> = rx.try_iter().collect();
        assert!(sent.iter().any(|m| matches!(m, Cmd::MasterFx { slot: 0, on: true, beats, .. } if *beats == 0.5)));
        assert!(matches!(sent.last(), Some(Cmd::MasterFx { on: false, .. })));
    }

    #[test]
    fn boucles_et_sauts_reglables() {
        assert_eq!(beats_arg("1/4"), Some(0.25));
        assert_eq!(beats_arg("8"), Some(8.0));
        assert_eq!(beats_arg("0,5"), Some(0.5));
        assert_eq!(beats_arg("128"), None);
        assert_eq!(beats_arg("1/0"), None);
        assert_eq!(beats_label(0.25), "1/4");
        assert_eq!(beats_label(1.0), "1 temps");
        assert_eq!(beats_label(16.0), "16 temps");
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        exec("loopsize 1/2", &ctl, &tx, &sh);
        exec("jumpsize 32", &ctl, &tx, &sh);
        {
            let mut c = ctl.lock().unwrap();
            assert_eq!((c.loop_size, c.jump_size), (0.5, 32.0));
            c.media[0] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta: media::Meta { bpm: 128.0, ..Default::default() }, secs: 100.0, loading: false, wave: None, parts: None });
            // Sans boucle : ÷2 règle la taille de la prochaine.
            c.scale_loop(0, 0.5, &sh);
            assert_eq!(c.loop_size, 0.25);
        }
        rx.try_iter().count();
        exec("loop a", &ctl, &tx, &sh);
        exec("jump a -", &ctl, &tx, &sh);
        exec("loop a x2", &ctl, &tx, &sh);
        exec("loop a move -4", &ctl, &tx, &sh);
        let ops: Vec<DeckOp> = rx.try_iter().filter_map(|c| if let Cmd::Deck { deck: 0, op } = c { Some(op) } else { None }).collect();
        // Le moteur ne tourne pas : le deck ne boucle pas, donc x2 règle la taille et move ne fait rien.
        assert!(matches!(ops.as_slice(), [DeckOp::Loop(l), DeckOp::Jump(j)] if *l == 0.25 && *j == -32.0), "{ops:?}");
        assert_eq!(ctl.lock().unwrap().loop_size, 0.5);
    }

    #[test]
    fn session_sauvee_et_reprise() {
        let dir = std::env::temp_dir().join(format!("platine-session-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("Mon morceau.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        for _ in 0..4410 {
            w.write_sample(0i16).unwrap();
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
        let wav = std::fs::canonicalize(&wav).unwrap();
        let sh = Shared::new();
        let mut a = Control::new(mpsc::channel().0, false, Vec::new());
        a.session_file = Some(dir.join("session.txt"));
        a.media[1] = Some(TrackDeck { path: wav.clone(), name: "Mon morceau".into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 0.1, loading: true, wave: None, parts: None });
        a.pending_seek[1] = Some(83.25);
        a.set_xf(0.3, 0.0);
        a.set_vol(1, 0.7);
        a.set_deck_eq(1, 0, 0.0);
        a.set_deck_filter(1, -0.25);
        a.keylock[1] = false;
        a.trim[1] = -2.5;
        a.echo[0] = 0.6;
        a.echo_beats[0] = 0.5;
        a.loop_size = 8.0;
        a.save_session(&sh);
        let text = std::fs::read_to_string(dir.join("session.txt")).unwrap();
        assert!(text.contains(&format!("track b 83.250 {}", wav.display())), "{text}");

        let mut b = Control::new(mpsc::channel().0, false, Vec::new());
        b.restore_session(&text);
        assert_eq!(b.xf, 0.3);
        assert_eq!((b.strips[1].vol, b.strips[1].eq[0], b.strips[1].filter), (0.7, 0.0, -0.25));
        assert!(!b.keylock[1] && b.keylock[0]);
        assert_eq!((b.trim[1], b.echo[0], b.echo_beats[0], b.loop_size), (-2.5, 0.6, 0.5, 8.0));
        // Le morceau se recharge, et retrouvera sa position une fois décodé.
        assert!(b.media[1].as_ref().is_some_and(|m| m.loading && m.path == wav));
        assert_eq!(b.pending_seek[1], Some(83.25));
        // Même état → rien de neuf à écrire.
        b.session_file = Some(dir.join("session.txt"));
        b.session_saved = b.session_text(&sh);
        assert_eq!(b.session_saved, text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn historique_de_la_soiree() {
        let dir = std::env::temp_dir().join(format!("platine-soiree-{}", std::process::id()));
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        c.tracklist.file = Some(dir.join("soiree.txt"));
        let sh = Shared::new();
        let meta = media::Meta { bpm: 126.0, key: Some("8A".into()), ..Default::default() };
        c.media[0] = Some(TrackDeck { path: "C:/m/Acid Rain.mp3".into(), name: "Acid Rain".into(), meta: meta.clone(), secs: 300.0, loading: false, wave: None, parts: None });
        c.media[1] = Some(TrackDeck { path: "C:/m/Deep.mp3".into(), name: "Deep".into(), meta, secs: 300.0, loading: false, wave: None, parts: None });
        sh.test_playing(0, true);
        sh.test_playing(1, true);
        // B joue mais au volume 0 (pré-écoute) : il ne compte pas.
        c.strips[1].vol = 0.0;
        for _ in 0..50 {
            c.tick(&sh, 0.5);
        }
        assert!(c.tracklist.played.is_empty(), "pas encore 30 s");
        for _ in 0..20 {
            c.tick(&sh, 0.5);
        }
        assert_eq!(c.tracklist.played.len(), 1, "noté une seule fois");
        assert_eq!(c.tracklist.played[0].name, "Acid Rain");
        assert!(c.tracklist.contains(Path::new("C:/m/Acid Rain.mp3")));
        assert!(std::fs::read_to_string(dir.join("soiree.txt")).unwrap().contains("Acid Rain  (126.0 bpm · 8A)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transition_programmee() {
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let track = || Some(TrackDeck { path: "b.mp3".into(), name: "b".into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        assert!(!c.mix(0, 1, 8.0, &sh), "pas de morceau sur B");
        c.media[1] = track();
        assert!(!c.mix(0, 1, 8.0, &sh), "rien ne joue");
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        // Mesure 3, à moins d'un temps de la suivante : on part à la mesure 5 (temps 16).
        sh.test_pos(2.9);
        assert!(c.mix(0, 1, 8.0, &sh));
        assert!(!c.mix(0, 1, 8.0, &sh), "une seule à la fois");
        let cmds: Vec<Cmd> = rx.try_iter().collect();
        let at: Vec<(f64, Timed)> = cmds.iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((*beat, *what)) } else { None }).collect();
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Sync(true) })));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Toggle })));
        assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Eq(0, g) } if *g == 0.0)), "B entre sans basses");
        // A à gauche, B à droite : le crossfader fait le fondu.
        assert_eq!(
            at,
            [
                (16.0, Timed::Xfade { to: 1.0, bars: 8.0 }),
                (32.0, Timed::Deck(0, DeckOp::Eq(0, 0.0))),
                (32.0, Timed::Deck(1, DeckOp::Eq(0, 1.0))),
                (48.0, Timed::Deck(0, DeckOp::Pause)),
                (49.0, Timed::Deck(0, DeckOp::Eq(0, 1.0))),
            ]
        );
        assert_eq!(c.strips[1].eq[0], 0.0);
        // La console affichée suit le moteur.
        sh.test_pos(8.01);
        c.mix_tick(&sh);
        assert_eq!((c.strips[0].eq[0], c.strips[1].eq[0]), (0.0, 1.0), "basses échangées à mi-chemin");
        assert!(c.mixing.is_some());
        sh.test_pos(12.3);
        c.mix_tick(&sh);
        assert!(c.mixing.is_none(), "finie");
        assert_eq!((c.xf, c.strips[0].eq[0]), (1.0, 1.0));

        // Deux decks du même côté : fondu aux volumes, un pas par temps ; et `mix cancel`.
        c.strips[0].assign = SIDE_B;
        c.media[0] = track();
        sh.test_pos(20.0);
        assert!(c.mix(1, 0, 2.0, &sh));
        let at: Vec<(f64, Timed)> = rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect();
        let vols = at.iter().filter(|(_, w)| matches!(w, Timed::Deck(_, DeckOp::Vol(_)))).count();
        assert_eq!(vols, 2 * 8 + 1, "8 pas pour chacun, puis le volume de B revient");
        assert_eq!(at.iter().find(|(_, w)| matches!(w, Timed::Deck(1, DeckOp::Pause))).unwrap().0, 84.0 + 8.0);
        c.mix_cancel();
        assert!(c.mixing.is_none() && c.planned.is_empty());
        assert!(rx.try_iter().any(|c| matches!(c, Cmd::AtClear)));
        assert_eq!((c.strips[0].eq[0], c.strips[1].eq[0]), (1.0, 1.0));
    }

    /// Répéter une transition : elle est rejouée à blanc (rien n'est envoyé au moteur, la console
    /// ne bouge pas), puis écrite en script `.mix` depuis l'état d'ici, prêt à rendre.
    #[test]
    fn repeter_la_transition() {
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        let mut c = ctl.lock().unwrap();
        c.media[0] = track("a");
        c.media[1] = track("b");
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        sh.test_pos(2.9);
        c.set_vol(0, 0.7);
        c.set_vol(1, 0.6);
        let _ = rx.try_iter().count();
        let strips = c.strips;
        let (src, secs) = c.rehearse_script("filtre", (Some(0), Some(1)), Some(4.0), &sh).expect("la transition est possible");
        assert_eq!(rx.try_iter().count(), 0, "rien n'est parti au moteur");
        assert!(c.mixing.is_none() && c.planned.is_empty(), "aucune transition en cours");
        assert!(c.strips.iter().zip(&strips).all(|(a, b)| a.vol == b.vol && a.eq == b.eq && a.filter == b.filter && a.assign == b.assign), "la console n'a pas bougé");
        assert!(src.contains("charge a \"a.mp3\"") && src.contains("charge b \"b.mp3\""), "{src}");
        assert!(src.find("play on").unwrap() < src.find("position 2.9").unwrap(), "repart d'ici, après le départ (qui remet l'horloge à zéro) : {src}");
        assert!(src.contains("à 16 "), "la transition part à la mesure 5 (temps 16) : {src}");
        assert!(src.trim_end().ends_with("fin"), "{src}");
        // Mesure 3 presque finie → départ temps 16, 4 mesures (fin temps 32), +2 mesures : 32 + 8 - 11,6 temps à 120 bpm.
        assert!((secs - (40.0 - 11.6) * 0.5).abs() < 0.2, "{secs}");
        assert!(crate::mixcode::parse(&src).is_ok(), "le script se relit");
        // Une transition impossible (pas de deck B prêt) : rien.
        c.media[1] = None;
        assert!(c.rehearse_script("fondu", (Some(0), Some(1)), None, &sh).is_none());
        assert!(c.mixing.is_none());
        // La vraie transition marche toujours ensuite.
        c.media[1] = track("b");
        assert!(c.transition("filtre", (Some(0), Some(1)), Some(4.0), &sh));
        assert!(c.mixing.is_some());
    }

    #[test]
    fn transitions_en_un_geste() {
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
        {
            let mut c = ctl.lock().unwrap();
            c.media[0] = track("a");
            c.media[1] = track("b");
        }
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        sh.test_pos(2.9);
        exec("tr reverb", &ctl, &tx, &sh);
        assert!(ctl.lock().unwrap().mixing.is_some(), "A joue, B est prêt : la reverb part de la console");
        let _ = at(&rx);
        // Mesure 3, presque finie : on part à la mesure 5 (temps 16). Écho : le dernier temps de A, puis B tombe sur le « 1 ».
        let mut c = ctl.lock().unwrap();
        c.mix_cancel();
        let _ = at(&rx);
        assert!(c.transition("echo", (None, None), None, &sh));
        let v = at(&rx);
        assert_eq!(v[0], (15.0, Timed::Deck(0, DeckOp::EchoOut)));
        assert!(v.contains(&(15.5, Timed::Deck(1, DeckOp::Toggle))), "B lancé un demi-temps avant, pour partir pile sur le temps 16");
        assert!(v.contains(&(16.0, Timed::Xfade { to: 1.0, bars: 0.0 })), "coupure nette au crossfader");
        assert!(!c.transition("frein", (None, None), None, &sh), "une seule à la fois");
        c.mix_cancel();
        let _ = rx.try_iter().count();

        // Frein : une mesure de freinage, puis B sur la mesure suivante.
        assert!(c.transition("brake", (Some(0), Some(1)), None, &sh));
        let v = at(&rx);
        assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Brake(4.0)))));
        assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))));
        assert_eq!(c.mixing, Some((0, 1, 16.0, 20.0)));
        c.mix_cancel();
        let _ = rx.try_iter().count();

        // Filtre sur 2 mesures : A monte en passe-haut, basses échangées à mi-chemin ; la console suit.
        assert!(c.transition("filtre", (None, Some(1)), Some(2.0), &sh));
        let v = at(&rx);
        assert!(v.contains(&(16.0, Timed::Xfade { to: 1.0, bars: 2.0 })));
        assert!(v.contains(&(24.0, Timed::Deck(0, DeckOp::Filter(0.85)))));
        assert!(v.contains(&(20.0, Timed::Deck(0, DeckOp::Eq(0, 0.0)))) && v.contains(&(20.0, Timed::Deck(1, DeckOp::Eq(0, 1.0)))));
        assert!(v.contains(&(24.0, Timed::Deck(0, DeckOp::Pause))) && v.contains(&(25.0, Timed::Deck(0, DeckOp::Filter(0.0)))));
        sh.test_pos(5.6);
        c.mix_tick(&sh);
        assert!(c.strips[0].filter > 0.5 && c.strips[1].eq[0] == 1.0);
        // Annulée en route : le filtre de A revient.
        c.mix_cancel();
        assert_eq!(c.strips[0].filter, 0.0);
        let _ = rx.try_iter().count();

        // Reverb : la reverb du master monte sur 1 mesure, puis s'arrête quand B entre.
        sh.test_pos(6.0);
        assert!(c.transition("reverb", (None, None), Some(1.0), &sh));
        let v = at(&rx);
        let rev: Vec<_> = v.iter().filter(|(_, w)| matches!(w, Timed::Mfx { slot: 1, .. })).collect();
        assert_eq!(rev.len(), 5, "4 temps qui montent, puis l'arrêt");
        assert!(matches!(rev[3], (b, Timed::Mfx { on: true, amt, .. }) if *b == 31.0 && *amt == 1.0));
        assert!(matches!(rev[4], (b, Timed::Mfx { on: false, .. }) if *b == 32.0));
        sh.test_pos(8.3);
        c.mix_tick(&sh);
        assert!(c.mixing.is_none() && !c.mfx[1].0 && c.strips[0].filter == 0.0, "finie, tout est rangé");
        drop(c);
        exec("tr nimporte", &ctl, &tx, &sh);
        assert!(ctl.lock().unwrap().mixing.is_none());
    }

    #[test]
    fn transitions_riches_et_annulees() {
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let track = |n: &str, bpm: f64| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
        let mut c = ctl.lock().unwrap();
        c.media[0] = track("a", 124.0);
        c.media[1] = track("b", 124.0);
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        sh.test_pos(2.9);
        let _ = rx.try_iter().count();
        // Départ à la mesure 5 (temps 16) pour toutes.
        let run = |c: &mut Control, kind: &str, bars: Option<f32>| -> Vec<(f64, Timed)> {
            assert!(c.transition(kind, (None, None), bars, &sh), "{kind}");
            let v = at(&rx);
            assert!(v.len() <= 256, "{kind} : {} actions, plus que le moteur n'en garde", v.len());
            c.mix_cancel();
            let rest: Vec<_> = rx.try_iter().collect();
            assert!(rest.iter().any(|x| matches!(x, Cmd::AtClear)), "{kind} : annulée, les actions datées partent");
            assert!(c.mixing.is_none());
            v
        };

        // Basses (8 mesures) : mi-volume, échange franc sur le « 1 » de la mesure 4 de la transition.
        let v = run(&mut c, "basses", None);
        assert!(v.contains(&(32.0, Timed::Deck(0, DeckOp::Eq(0, 0.0)))) && v.contains(&(32.0, Timed::Deck(1, DeckOp::Eq(0, 1.0)))));
        assert!(v.contains(&(48.0, Timed::Deck(0, DeckOp::Pause))));
        // Boucle (4 mesures) : 4 temps figés, puis 2.
        let v = run(&mut c, "boucle", None);
        assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Loop(4.0)))) && v.contains(&(24.0, Timed::Deck(0, DeckOp::LoopScale(0.5)))));
        assert!(v.contains(&(33.0, Timed::Deck(0, DeckOp::Loop(0.0)))), "la boucle est rendue après");
        // Roll : 1, ½, ¼, ⅛ de temps sur une mesure, puis le suivant sur le « 1 ».
        let v = run(&mut c, "roll", None);
        let rolls: Vec<_> = v.iter().filter_map(|(b, w)| if let Timed::Deck(0, DeckOp::Roll(r)) = w { Some((*b, *r)) } else { None }).collect();
        assert_eq!(&rolls[..5], &[(16.0, 1.0), (17.0, 0.5), (18.0, 0.25), (19.0, 0.125), (20.0, 0.0)]);
        assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))));
        // Hachage : gate en croches qui se renforce ; annulé en route, le gate est coupé.
        let v = run(&mut c, "hachage", None);
        assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Fx { kind: 1, beats: 0.5, amt: 0.75 }))));
        assert!(v.contains(&(20.0, Timed::Deck(0, DeckOp::Fx { kind: 1, beats: 0.5, amt: 1.0 }))));
        // Jet : le flanger du master (emplacement 3) monte, puis revient comme avant à l'annulation.
        let before = c.mfx[3];
        let v = run(&mut c, "jet", None);
        assert!(v.iter().any(|(_, w)| matches!(w, Timed::Mfx { slot: 3, on: true, .. })));
        assert_eq!(c.mfx[3], before);
        // Pont sur 32 mesures, vers un morceau à 128 : keylock, le tempo glisse, sans dépasser le moteur.
        c.media[1] = track("b", 128.0);
        let v = run(&mut c, "pont", Some(32.0));
        assert!(v.contains(&(16.0, Timed::BpmRamp { bpm: 128.0, bars: 32.0 })));
        // Drop sans structure connue : il entre où il est, après une mesure de montée.
        let v = run(&mut c, "drop", None);
        assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))) && v.contains(&(20.0, Timed::Deck(0, DeckOp::Pause))));
        // Auto : 124 → 128, c'est un pont.
        assert!(c.transition("auto", (None, None), None, &sh));
        assert!(at(&rx).iter().any(|(_, w)| matches!(w, Timed::BpmRamp { .. })));
        c.mix_cancel();
        assert!(transition_kind("hache").is_some() && transition_kind("bass").is_some(), "alias");
    }

    #[test]
    fn tempo_regle_depuis_le_chiffre() {
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx.clone(), false, Vec::new());
        let sh = Shared::new();
        let track = |n: &str, bpm: f64| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        c.media[0] = track("a", 120.0);
        c.media[1] = track("b", 60.0);
        let _ = rx.try_iter().count();
        // Le chiffre du haut : le tempo de la soirée (120 au départ).
        c.set_tempo(None, 126.5, &sh);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Bpm { bpm, bars }) if bpm == 126.5 && bars == 0.0));
        // Deck libre : son pitch (+5 % sur un morceau à 120).
        sh.test_deck(0, 120.0, false, false);
        c.set_tempo(Some(0), 126.0, &sh);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Deck { deck: 0, op: DeckOp::Pitch(p) }) if (p - 0.05).abs() < 1e-6));
        // Deck synchronisé qui joue à moitié (60 sur 120) : 61 → la soirée passe à 122.
        sh.test_deck(1, 60.0, true, false);
        c.set_tempo(Some(1), 61.0, &sh);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Bpm { bpm, .. }) if (bpm - 122.0).abs() < 1e-3));
        // Un deck meneur au pitch entraîne la soirée : le chiffre du haut règle son pitch.
        sh.test_deck(0, 120.0, false, true);
        c.set_tempo(None, 108.0, &sh);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Deck { deck: 0, op: DeckOp::Pitch(p) }) if (p + 0.1).abs() < 1e-6));
        // Horloge MIDI externe : le tempo n'est pas à nous.
        sh.test_deck(0, 120.0, true, false);
        c.external = true;
        c.set_tempo(None, 130.0, &sh);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn ligne_remplacee_si_inchangee() {
        let src = "bpm 124\r\nkick \"bd*4\"\n\thats \"~ hh\"";
        assert_eq!(replace_line(src, 1, "kick \"bd*4\"", "kick \"bd ~ bd ~\"").as_deref(), Some("bpm 124\r\nkick \"bd ~ bd ~\"\n\thats \"~ hh\""));
        assert_eq!(replace_line(src, 0, "bpm 124", "bpm 126").as_deref(), Some("bpm 126\r\nkick \"bd*4\"\n\thats \"~ hh\""));
        // Vue code : tabulation = deux espaces ; la ligne vue n'est plus là → rien.
        assert!(replace_line(src, 2, "  hats \"~ hh\"", "  hats \"hh*8\"").is_some());
        assert!(replace_line(src, 1, "kick \"bd*2\"", "x").is_none());
        assert!(replace_line(src, 9, "", "x").is_none());
    }

    /// `script on` : l'état de départ puis chaque geste, dans un script qui se relit.
    #[test]
    fn le_mix_s_ecrit_en_code() {
        let dir = std::env::temp_dir().join(format!("platine-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let set = dir.join("jam.dj");
        std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(0, &set).unwrap();
        c.strips[1].vol = 0.7;
        let file = dir.join("soir.mix");
        let _ = rx.try_iter().count();
        assert_eq!(c.script_start(Some(file.clone()), &sh).unwrap(), file);
        assert!(c.script_start(None, &sh).is_err(), "un seul script à la fois");
        c.deck_cmd(0, DeckOp::Eq(0, 0.0));
        let _ = c.tx.send(Cmd::Xfade { to: 1.0, bars: 8.0 });
        assert_eq!(rx.try_iter().count(), 2, "le moteur reçoit les gestes");
        assert_eq!(c.script_stop(), Some(file.clone()));
        assert_eq!(c.script_stop(), None);
        let txt = std::fs::read_to_string(&file).unwrap();
        for want in ["tempo ", "position ", "code a \"", "          | kick \"bd*4\"", "b vol 0.7", "a eq 0 0", "xf 1 8", "play off", "fin"] {
            assert!(txt.contains(want), "« {want} » manque :\n{txt}");
        }
        let steps = crate::mixcode::parse(&txt).unwrap();
        assert!(steps.iter().any(|(_, s)| matches!(s, crate::mixcode::Step::Code { deck: 0, src, .. } if src.contains("bpm 120"))));
        assert!(matches!(steps.last(), Some((_, crate::mixcode::Step::End))));
        assert_eq!(c.last_script.as_deref(), Some(file.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Harmonie au clavier : une touche hors gamme joue la voisine, une touche en mode accords
    /// joue son accord (et le relâchement arrête ces trois notes), un pad d'accord crée sa piste.
    #[test]
    fn clavier_joue_juste() {
        let dir = std::env::temp_dir().join(format!("platine-harm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let set = dir.join("jam.dj");
        std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(0, &set).unwrap();
        // Pad d'accord sans tonalité connue : la piste est créée, rien ne joue.
        c.keys_chord(0, 0, true, &sh);
        assert!(std::fs::read_to_string(&set).unwrap().contains("accords supersaw \"~\""));
        let _ = rx.try_iter().count();
        let live = |rx: &mpsc::Receiver<Cmd>| rx.try_iter().filter_map(|m| if let Cmd::Live { key, value, .. } = m { Some((key, value.is_some())) } else { None }).collect::<Vec<_>>();
        c.keys_harm(crate::clavier::Harm::Gamme, Some("Am"), &sh);
        c.key_note(61, 0.9, true, &sh);
        c.key_note(61, 0.0, false, &sh);
        assert_eq!(live(&rx), [(62, true), (62, false)], "do# → ré en la mineur");
        c.keys_harm(crate::clavier::Harm::Accords, Some("Am"), &sh);
        c.key_note(60, 0.9, true, &sh);
        c.key_note(60, 0.0, false, &sh);
        assert_eq!(live(&rx), [(60, true), (64, true), (67, true), (60, false), (64, false), (67, false)], "do majeur");
        c.keys_chord(0, 0, true, &sh);
        c.keys_chord(0, 0, false, &sh);
        assert_eq!(live(&rx), [(45, true), (48, true), (52, true), (45, false), (48, false), (52, false)], "la mineur, pad i");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Clavier : armer une piste (créée), enregistrer une boucle de 2 mesures, jouer des notes à
    /// des positions connues ; à la fin du tour la prise est écrite dans le set. Sans clavier MIDI
    /// (les notes arrivent par `key_note`), dans un dossier temporaire.
    #[test]
    fn clavier_enregistre_dans_le_set() {
        let dir = std::env::temp_dir().join(format!("platine-clavier-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let set = dir.join("jam.dj");
        std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(0, &set).unwrap();
        let lead = |set: &Path| crate::steps::rows(&std::fs::read_to_string(set).unwrap()).into_iter().find(|r| r.name == "lead").map(|r| r.pattern);
        c.keys_arm(0, "lead", Some("saw"));
        assert!(std::fs::read_to_string(&set).unwrap().contains("lead   saw \"~\""));
        assert_eq!(c.keys.as_ref().map(|k| k.slot), Some(1), "deuxième piste du deck A");
        c.keys_rec(2, &sh);
        assert!(c.keys.as_ref().unwrap().rec.is_none(), "pas d'enregistrement à l'arrêt");
        sh.running.store(true, Ordering::SeqCst);
        sh.test_pos(4.5);
        c.keys_rec(2, &sh);
        assert_eq!(c.keys.as_ref().unwrap().rec.as_ref().unwrap().start, 5.0, "à partir de la prochaine mesure");
        let _ = rx.try_iter().count();
        // Avant le départ : entendue, pas écrite.
        sh.test_pos(4.8);
        c.key_note(50, 0.8, true, &sh);
        c.key_note(50, 0.0, false, &sh);
        for (pos, key, on) in [(5.0, 60, true), (5.125, 60, false), (5.25, 64, true), (5.5, 64, false), (6.0, 67, true), (6.0, 71, true), (7.0, 67, false), (7.0, 71, false)] {
            sh.test_pos(pos);
            c.key_note(key, 0.9, on, &sh);
        }
        let live: Vec<(u8, bool)> = rx.try_iter().filter_map(|m| if let Cmd::Live { key, value, slot: 1, .. } = m { Some((key, value.is_some())) } else { None }).collect();
        assert_eq!(live.len(), 10, "chaque touche s'entend : {live:?}");
        assert_eq!(c.keys.as_ref().unwrap().rec.as_ref().unwrap().take.notes(), 4);
        // Pas encore la fin du tour : rien d'écrit.
        sh.test_pos(6.5);
        c.keys_tick(&sh);
        assert_eq!(lead(&set).as_deref(), Some("~"));
        sh.test_pos(6.85);
        c.keys_tick(&sh);
        let p = lead(&set).unwrap();
        assert_eq!(p, "<[c4 ~ e4 _ ~ ~ ~ ~] [g4,b4]>");
        // Effacer : la piste reprend son motif d'avant.
        c.keys_clear();
        assert_eq!(lead(&set).as_deref(), Some("~"));
        // Batterie : la touche joue le son de la piste.
        c.keys_rec_off();
        c.keys_arm(0, "kick", None);
        let _ = rx.try_iter().count();
        c.key_note(36, 1.0, true, &sh);
        assert!(matches!(rx.try_iter().next(), Some(Cmd::Live { slot: 0, value: Some(lang::Value::Drum(crate::voice::Drum::Bd)), .. })));
        c.keys_off();
        assert!(c.keys.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Séquenceur : sur le set qui joue, ou sur une copie chargée sur un deck libre (en face sur le
    /// crossfader), réutilisée ensuite ; une nouvelle copie si la première a été éjectée.
    #[test]
    fn sequenceur_sur_le_set_ou_nouveau_set() {
        let dir = std::env::temp_dir().join(format!("platine-fork-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let set = dir.join("monset.dj");
        let v1 = "bpm 120\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\n";
        std::fs::write(&set, v1).unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.load(0, &set).unwrap();
        c.set_assign(0, SIDE_A);
        let mut steps: Vec<Option<String>> = (0..16).map(|i| (i % 4 == 0).then(|| "bd".to_string())).collect();
        steps[2] = Some("bd".into());
        let k = c.steps_edit(0, true, "kick", &steps).unwrap();
        assert_eq!(k, 1, "la copie sur le premier deck libre");
        assert_eq!(std::fs::read_to_string(&set).unwrap(), v1, "le set qui joue n'a pas changé");
        let copy = dir.join("monset (copie).dj");
        let cs = std::fs::read_to_string(&copy).unwrap();
        assert!(cs.contains("bd ~ bd ~ bd"), "{cs}");
        assert_eq!(c.decks[1].as_ref().unwrap().path, std::fs::canonicalize(&copy).unwrap());
        assert_eq!((c.strips[1].assign, c.strips[1].vol), (SIDE_B, 1.0), "en face sur le crossfader");
        // Deuxième coup : la même copie.
        steps[6] = Some("bd".into());
        assert_eq!(c.steps_edit(0, true, "kick", &steps).unwrap(), 1);
        assert!(!dir.join("monset (copie 2).dj").exists());
        let kick = |p: &Path| crate::steps::rows(&std::fs::read_to_string(p).unwrap()).into_iter().find(|r| r.name == "kick").and_then(|r| crate::steps::to_steps(&r.pattern));
        assert_eq!(kick(&copy), Some(steps.clone()), "la copie a les deux coups");
        // Sur le set : c'est l'original qui change.
        assert_eq!(c.steps_edit(0, false, "kick", &steps).unwrap(), 0);
        assert_ne!(std::fs::read_to_string(&set).unwrap(), v1);
        // Copie éjectée : une nouvelle, numérotée.
        c.eject(1);
        assert_eq!(c.steps_edit(0, true, "kick", &steps).unwrap(), 1);
        assert!(dir.join("monset (copie 2).dj").exists());
        // Sans deck libre : refusé, rien n'est écrit.
        for d in 2..DECKS {
            let f = dir.join(format!("autre{d}.dj"));
            std::fs::write(&f, v1).unwrap();
            c.load(d, &f).unwrap();
        }
        c.eject(1);
        c.load(1, &dir.join("autre2.dj")).unwrap_err();
        let f1 = dir.join("autre1.dj");
        std::fs::write(&f1, v1).unwrap();
        c.load(1, &f1).unwrap();
        assert!(c.steps_edit(0, true, "kick", &steps).unwrap_err().contains("aucun deck libre"));
        assert!(!dir.join("monset (copie 3).dj").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Variations : en mémoire, juste avant la mesure, sans toucher au fichier ni à l'historique ;
    /// retour au code, ou variation gardée. Morphing : un pas par mesure jusqu'au set d'arrivée.
    #[test]
    fn variations_et_morphing_en_direct() {
        let dir = std::env::temp_dir().join(format!("platine-varie-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.dj"), dir.join("b.dj"));
        let va = "bpm 120\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\nhats \"~ hh ~ hh ~ hh ~ hh ~ hh ~ hh ~ hh ~ hh\"\n";
        std::fs::write(&a, va).unwrap();
        std::fs::write(&b, "bpm 124\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\npad saw \"c3 ~ ~ ~ ~ ~ ~ ~ eb3 ~ ~ ~ ~ ~ ~ ~\"\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.load(0, &a).unwrap();
        c.load(1, &b).unwrap();
        let sh = Shared::new();
        sh.running.store(true, Ordering::SeqCst);
        let loads = |rx: &Receiver<Cmd>| rx.try_iter().filter_map(|m| if let Cmd::Load { deck: 0, set } = m { Some(set) } else { None }).collect::<Vec<_>>();
        let _ = loads(&rx);
        sh.test_pos(2.1);
        c.varie(0, 0.5, 4, &sh);
        c.tick(&sh, 0.0);
        assert!(loads(&rx).is_empty(), "rien avant la fin de la mesure");
        sh.test_pos(2.9);
        c.tick(&sh, 0.0);
        assert_eq!(loads(&rx).len(), 1, "la variation part juste avant la mesure");
        let v = c.varies[0].as_ref().unwrap();
        assert_ne!(v.playing, va);
        assert!(!v.last.is_empty());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), va, "le fichier ne change pas");
        assert_eq!(c.decks[0].as_ref().unwrap().history.len(), 1, "ni l'historique");
        c.tick(&sh, 0.0);
        assert!(loads(&rx).is_empty(), "une seule par période");
        c.varie_stop(0, false);
        assert_eq!(loads(&rx).len(), 1, "retour au code");
        assert!(c.varies[0].is_none());
        c.varie(0, 0.5, 4, &sh);
        sh.test_pos(3.9);
        c.tick(&sh, 0.0);
        let kept = c.varies[0].as_ref().unwrap().playing.clone();
        c.varie_stop(0, true);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), kept, "variation gardée dans le fichier");
        assert_eq!(c.decks[0].as_ref().unwrap().history.len(), 2);
        std::fs::write(&a, va).unwrap();
        c.reload(false);
        let _ = loads(&rx);
        // Morphing de A vers le set de B en 2 mesures.
        sh.test_pos(5.2);
        c.morph_start(0, "b", 2, &sh);
        c.tick(&sh, 0.0);
        assert!(loads(&rx).is_empty());
        sh.test_pos(5.92);
        c.tick(&sh, 0.0);
        let half = loads(&rx);
        assert_eq!(half.len(), 1, "premier pas");
        sh.test_pos(6.92);
        c.tick(&sh, 0.0);
        let end = loads(&rx);
        assert_eq!(end.len(), 1, "dernier pas");
        assert!(c.morph.is_none(), "fini");
        assert!(end[0].tracks.iter().any(|t| t.name == "pad"), "A joue le set de B");
        assert!(!end[0].tracks.iter().any(|t| t.name == "hats"));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), va);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Montée : calée pour finir sur le prochain drop du morceau, code sur un deck libre muet
    /// jusqu'au départ, passe-haut qui monte sur le morceau, silence du dernier temps, tout revient
    /// au drop ; le deck du code s'éjecte à la fin de la mesure du drop.
    #[test]
    fn montee_jusqu_au_drop() {
        use crate::structure::{Part, Section, Structure};
        let dir = std::env::temp_dir().join(format!("platine-montee-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        // Un set ailleurs (D) : les sets écrits vont dans son dossier, jamais chez l'utilisateur.
        let other = dir.join("autre.dj");
        std::fs::write(&other, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(3, &other).unwrap();
        let parts = Structure { bars: 32, sections: vec![Section { bar: 0, bars: 16, part: Part::Main }, Section { bar: 16, bars: 16, part: Part::Drop }] };
        let meta = media::Meta { bpm: 120.0, ..Default::default() };
        c.media[0] = Some(TrackDeck { path: dir.join("a.wav"), name: "a".into(), meta, secs: 64.0, loading: false, wave: None, parts: Some(Arc::new(parts)) });
        let sh = Shared::new();
        sh.running.store(true, Ordering::SeqCst);
        sh.test_deck(0, 120.0, true, true);
        sh.test_secs(0, 16.0);
        sh.test_pos(10.0);
        c.set_vol(0, 0.9);
        let _ = rx.try_iter().count();
        assert!(c.montee(Some(0), 4, &sh));
        let m = c.montee.as_ref().unwrap();
        assert_eq!((m.deck, m.drop), (1, 72.0), "le drop du morceau (mesure 16) tombe au temps 72 du maître");
        let file = dir.join("montée — a.dj");
        let src = std::fs::read_to_string(&file).unwrap();
        assert!(c.decks[1].as_ref().is_some_and(|f| f.error.is_none()), "{src}");
        assert_eq!(c.strips[1].assign, THRU);
        let all: Vec<Cmd> = rx.try_iter().collect();
        let at = |d: usize, f: &dyn Fn(&DeckOp) -> bool| all.iter().filter_map(|m| if let Cmd::At { beat, what: Timed::Deck(k, op) } = m { (*k == d && f(op)).then_some(*beat) } else { None }).collect::<Vec<_>>();
        assert_eq!(at(1, &|o| matches!(o, DeckOp::Vol(v) if *v > 0.5)), [56.0], "le code s'entend à partir du départ");
        let filt = at(0, &|o| matches!(o, DeckOp::Filter(x) if *x > 0.0));
        assert_eq!((filt.first(), filt.len()), (Some(&56.0), 16), "le passe-haut monte sur les 16 temps");
        assert_eq!(at(0, &|o| matches!(o, DeckOp::Vol(v) if *v == 0.0)), [71.0], "silence du dernier temps");
        assert_eq!(at(0, &|o| matches!(o, DeckOp::Vol(v) if (*v - 0.9).abs() < 1e-6)), [72.0], "tout revient au drop");
        assert!(!c.montee(Some(0), 4, &sh), "une seule à la fois");
        sh.test_pos(18.0);
        c.tick(&sh, 0.0);
        assert!(c.montee.is_some());
        sh.test_pos(18.995);
        c.tick(&sh, 0.0);
        assert!(c.montee.is_none() && c.decks[1].is_none(), "le code s'éjecte après le drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Le style choisit parmi tes transitions celles qui sont possibles (pas de stems sans stems).
    #[test]
    fn style_choisit_comme_toi() {
        let mut c = test_control(&[]);
        let sh = Shared::new();
        assert!(c.style_pick(&sh, 0, 1).is_none(), "rien d'appris : rien d'imposé");
        c.style = Some(crate::style::Profile { kinds: vec![("stems".into(), 9, 8.0), ("filtre".into(), 1, 4.0)], scripts: 1, on: true });
        for _ in 0..5 {
            assert_eq!(c.style_pick(&sh, 0, 1), Some(("filtre", 4.0, 100)), "sans stems, seulement le filtre");
        }
        sh.test_stems(0, [1.0; 4]);
        sh.test_stems(1, [1.0; 4]);
        let picks: Vec<&str> = (0..10).filter_map(|_| c.style_pick(&sh, 0, 1)).map(|p| p.0).collect();
        assert_eq!(picks.iter().filter(|k| **k == "stems").count(), 9, "{picks:?}");
        c.style.as_mut().unwrap().on = false;
        assert!(c.style_pick(&sh, 0, 1).is_none());
    }

    /// Pont codé : de A (qui joue) vers B (en pause), écrit à côté du set chargé, joué sur le deck
    /// libre, muet au départ et hors crossfader ; accord pivot quand les tonalités se heurtent ;
    /// annulation. Tout dans un dossier temporaire (rien de l'utilisateur).
    #[test]
    fn pont_code_entre_deux_morceaux() {
        let dir = std::env::temp_dir().join(format!("platine-pont-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let mut c = ctl.lock().unwrap();
        // 32 mesures à 120 bpm, 8 kHz, un kick à chaque temps ; A en 8A (la mineur), B en 3A (si bémol mineur).
        let (sr, frames) = (8000.0f32, 64 * 8000usize);
        let kick: Vec<i16> = (0..frames).flat_map(|f| {
            let k = f % 4000;
            let x = if k < 1600 { 0.8 * (-(k as f32) / 400.0).exp() * (std::f32::consts::TAU * 55.0 * k as f32 / sr).sin() } else { 0.0 };
            [(x * 32767.0) as i16; 2]
        }).collect();
        for (d, name, key) in [(0usize, "a", "8A"), (1, "b", "3A")] {
            let path = dir.join(format!("{name}.wav"));
            let meta = media::Meta { bpm: 120.0, key: Some(key.into()), ..Default::default() };
            c.media[d] = Some(TrackDeck { path: path.clone(), name: name.into(), meta, secs: 64.0, loading: false, wave: None, parts: None });
            let stems = media::Stems { data: [vec![0; frames * 2], kick.clone(), vec![0; frames * 2]] };
            c.sound[d] = Some(Sound { path, audio: Arc::new(media::Audio { data: vec![0.0; frames * 2], sr }), stems: Some(Arc::new(stems)) });
        }
        let set = dir.join("set.dj");
        std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(2, &set).unwrap();
        // Rien à faire sans deck libre pour le code, ni quand B joue déjà.
        sh.running.store(true, Ordering::SeqCst);
        sh.test_deck(0, 120.0, true, true);
        sh.test_stems(0, [1.0; 4]);
        sh.test_stems(1, [1.0; 4]);
        sh.test_secs(0, 9.0);
        sh.test_pos(4.5);
        c.set_vol(0, 0.9);
        let _ = rx.try_iter().count();
        c.bridge(Some(0), Some(1), 8, &sh);
        assert!(c.mixing.is_some(), "le pont part");
        let file = dir.join("a → b (pont codé).dj");
        let src = std::fs::read_to_string(&file).unwrap();
        assert!(src.starts_with("// Pont codé par Platine : « a » (deck A) → « b » (deck B), 8 mesures."), "{src}");
        assert!(src.contains("accord pivot f3'7"), "8A et 3A se heurtent : dominante de si bémol (fa 7) — {src}");
        assert!(src.contains("bpm 120.00"));
        assert!(src.contains("kick ") && src.contains("bd"), "{src}");
        assert!(src.contains("bass   saw \"") && src.contains("f2"), "la basse sur la fondamentale du pivot : {src}");
        assert!(src.contains("f3'7"), "l'accord pivot dans la piste d'accords : {src}");
        let f = c.decks[3].as_ref().expect("le pont sur le deck libre (D)");
        assert_eq!(f.path, std::fs::canonicalize(&file).unwrap());
        assert!(f.error.is_none(), "{:?}", f.error);
        assert_eq!(c.strips[3].assign, THRU, "le code ne dépend pas du crossfader");
        // Départ : A est au temps 18, le premier « 1 » de phrase à au moins une mesure est le temps 32.
        let (a, b, p, end) = c.mixing.unwrap();
        assert_eq!((a, b, p, end), (0, 1, 32.0, 64.0));
        let all: Vec<Cmd> = rx.try_iter().collect();
        let vols = |d: usize| all.iter().filter_map(|m| if let Cmd::At { beat, what: Timed::Deck(k, DeckOp::Vol(v)) } = m { (*k == d).then_some((*beat, *v)) } else { None }).collect::<Vec<_>>();
        assert!(vols(3).contains(&(32.0, 0.0)) && vols(3).contains(&(40.0, 0.8)), "le code monte sur deux mesures : {:?}", vols(3));
        assert!(vols(3).contains(&(64.0, 0.0)), "puis s'efface à la fin : {:?}", vols(3));
        assert!(vols(0).contains(&(48.0, 0.0)), "A s'efface jusqu'à la moitié : {:?}", vols(0));
        assert!(vols(1).contains(&(48.0, 0.0)) && vols(1).iter().any(|(t, v)| *t == 56.0 && *v > 0.4), "B entre à la moitié : {:?}", vols(1));
        assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(1, DeckOp::Toggle) } if *beat == 47.5)), "B lancé pile à la moitié");
        assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(0, DeckOp::Pause) } if *beat == 48.0)), "A s'arrête à la moitié");
        assert!(all.iter().filter(|m| matches!(m, Cmd::At { .. })).count() <= crate::engine::AT_MAX);
        // Un deuxième pont pendant le premier : refusé.
        c.bridge(Some(0), Some(1), 8, &sh);
        assert_eq!(c.mixing.map(|m| m.2), Some(32.0));
        // Annulé : A et B retrouvent leur volume, le code continue (on le dit).
        let _ = rx.try_iter().count();
        c.mix_cancel();
        assert!(c.bridge.is_none() && c.mixing.is_none());
        let back: Vec<Cmd> = rx.try_iter().collect();
        assert!(back.iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Vol(v) } if (*v - 0.9).abs() < 1e-6)));
        assert!(back.iter().any(|m| matches!(m, Cmd::Deck { deck: 1, op: DeckOp::Vol(v) } if *v >= 0.5)));
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Capture vers un set, mashup, transcription, et action qui attend des stems — sur deux
    /// morceaux fabriqués (aucun fichier de l'utilisateur touché : tout va dans un dossier temporaire).
    #[test]
    fn capture_mashup_et_transcription() {
        let dir = std::env::temp_dir().join(format!("platine-remix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let mut c = ctl.lock().unwrap();
        // 16 mesures à 120 bpm (32 s), 8 kHz : A chante (voix 0,25) sur un kick à chaque temps, B n'a pas de voix.
        let (sr, frames) = (8000.0f32, 32 * 8000usize);
        let kick: Vec<i16> = (0..frames).flat_map(|f| {
            let k = f % 4000;
            let x = if k < 1600 { 0.8 * (-(k as f32) / 400.0).exp() * (std::f32::consts::TAU * 55.0 * k as f32 / sr).sin() } else { 0.0 };
            [(x * 32767.0) as i16; 2]
        }).collect();
        for (d, name, key, voice) in [(0usize, "a", "8A", 8192i16), (1, "b", "3A", 0)] {
            let path = dir.join(format!("{name}.wav"));
            let meta = media::Meta { bpm: 120.0, key: Some(key.into()), ..Default::default() };
            c.media[d] = Some(TrackDeck { path: path.clone(), name: name.into(), meta, secs: 32.0, loading: false, wave: None, parts: None });
            let stems = media::Stems { data: [vec![voice; frames * 2], kick.clone(), vec![0; frames * 2]] };
            c.sound[d] = Some(Sound { path, audio: Arc::new(media::Audio { data: vec![0.5; frames * 2], sr }), stems: Some(Arc::new(stems)) });
            sh.test_stems(d, [1.0; 4]);
        }
        let set = dir.join("set.dj");
        std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
        c.load(2, &set).unwrap();
        sh.running.store(true, Ordering::SeqCst);
        sh.test_deck(0, 120.0, true, true);
        sh.test_stems(0, [1.0; 4]);
        sh.test_secs(0, 9.0);
        sh.test_pos(4.5);
        let _ = rx.try_iter().count();

        // Capture de la voix de A vers le set : sample + piste ajoutée, le set se recompile.
        c.capture(0, 4, Some("voix"), CaptureTo::Set, &sh);
        let src = std::fs::read_to_string(&set).unwrap();
        assert!(src.contains("voixa  \"voixa\" slow 4 stretch 4"), "{src}");
        let wav = hound::WavReader::open(dir.join("samples").join("voixa.wav")).unwrap();
        assert_eq!(wav.duration(), 8 * 8000, "4 mesures à 120 bpm = 8 s");
        let first: f32 = hound::WavReader::open(dir.join("samples").join("voixa.wav")).unwrap().samples::<f32>().next().unwrap().unwrap();
        assert!((first - 0.25).abs() < 1e-3, "la voix seule : {first}");
        let f = c.decks[2].as_ref().unwrap();
        assert!(f.error.is_none(), "{:?}", f.error);
        assert!(f.tracks.iter().any(|t| t.name == "c.voixa"));
        // Une deuxième capture ne réutilise pas le nom.
        c.capture(0, 4, Some("voix"), CaptureTo::Set, &sh);
        assert!(std::fs::read_to_string(&set).unwrap().contains("voixa2 \"voixa2\""));

        // Mashup automatique : A chante, donc la voix vient de A ; B part sur la prochaine phrase de A.
        let _ = rx.try_iter().count();
        c.mashup(None, None, &sh);
        assert_eq!(c.mashup, Some((0, 1)));
        let all: Vec<Cmd> = rx.try_iter().collect();
        let stems = |d: usize| all.iter().filter_map(|m| if let Cmd::Deck { deck, op: DeckOp::Stem(k, g) } = m { (*deck == d).then_some((*k, *g)) } else { None }).collect::<Vec<_>>();
        assert_eq!(stems(0), [(0, 1.0), (1, 0.0), (2, 0.0), (3, 0.0)], "A : la voix seule");
        assert_eq!(stems(1), [(0, 0.0), (1, 1.0), (2, 1.0), (3, 1.0)], "B : l'instru");
        assert!(all.iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Transpose(1) })), "8A monté d'un demi-ton sur 3A");
        assert!(c.keylock[0], "la voix garde sa hauteur");
        // A est au temps 18 de sa grille : prochaine phrase au temps 32, soit 14 temps plus loin (maître : 18 → 32,
        // lancé un demi-temps avant ; l'horloge du maître avance pendant le test).
        assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(1, DeckOp::Toggle) } if (31.5..31.9).contains(beat))));
        c.mashup_off();
        assert_eq!(rx.try_iter().filter(|m| matches!(m, Cmd::Deck { op: DeckOp::Stem(_, g), .. } if *g == 1.0)).count(), 8);
        assert!(c.mashup.is_none());

        // Transcription : le kick de A, écrite à côté du set, chargée sur le deck libre (D).
        // (Horloge du maître arrêtée : dans le test, la position du morceau ne la suit pas.)
        sh.running.store(false, Ordering::SeqCst);
        c.transcribe(0, 4, &sh);
        let file = dir.join("a (transcrit).dj");
        let src = std::fs::read_to_string(&file).unwrap();
        assert!(src.contains("kick   \"bd*4\""), "{src}");
        assert_eq!(c.decks[3].as_ref().map(|f| f.path.clone()), Some(std::fs::canonicalize(&file).unwrap()));
        assert!(c.decks[3].as_ref().unwrap().error.is_none());

        // Sans stems : l'action attend, puis part dès qu'ils sont là ; abandonnée si le morceau change.
        let sh2 = Shared::new();
        c.after_stems.push(AfterStems { need: vec![(0, dir.join("a.wav"))], then: Then::Capture(Capture { deck: 0, start: 16.0, bars: 4, gains: Some(([1.0, 0.0, 0.0, 0.0], "voix")), to: CaptureTo::Set }) });
        c.after_stems_tick(&sh2);
        assert_eq!(c.after_stems.len(), 1, "pas encore de stems sur le moteur : on attend");
        sh2.test_stems(0, [1.0; 4]);
        c.after_stems_tick(&sh2);
        assert!(c.after_stems.is_empty());
        assert!(std::fs::read_to_string(&set).unwrap().contains("voixa3"));
        c.after_stems.push(AfterStems { need: vec![(0, dir.join("autre.wav"))], then: Then::Transcribe { deck: 0, start: 0.0, bars: 4 } });
        c.after_stems_tick(&sh2);
        assert!(c.after_stems.is_empty(), "morceau changé : abandonnée");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transition_par_stems() {
        let (tx, rx) = mpsc::channel();
        let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
        let sh = Shared::new();
        let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
        let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
        let mut c = ctl.lock().unwrap();
        c.media[0] = track("a");
        c.media[1] = track("b");
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        sh.test_pos(2.9);
        let _ = rx.try_iter().count();
        // Sans stems sur le deck qui entre : refusé, rien n'est programmé.
        assert!(!c.transition("stems", (None, None), None, &sh));
        assert!(c.mixing.is_none());
        sh.test_stems(0, [1.0; 4]);
        sh.test_stems(1, [1.0; 4]);
        let _ = rx.try_iter().count();
        // 8 mesures depuis le temps 16 : basse du suivant au temps 24, mélodie à 32, voix à 40, fin à 48.
        assert!(c.transition("stems", (None, None), None, &sh));
        let all: Vec<Cmd> = rx.try_iter().collect();
        let now: Vec<_> = all.iter().filter_map(|m| if let Cmd::Deck { deck: 1, op: DeckOp::Stem(k, g) } = m { Some((*k, *g)) } else { None }).collect();
        assert_eq!(now, [(0, 0.0), (1, 1.0), (2, 0.0), (3, 0.0)], "il entre par sa batterie seule");
        let v: Vec<(f64, Timed)> = all.into_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect();
        for want in [(24.0, Timed::Deck(1, DeckOp::Stem(2, 1.0))), (24.0, Timed::Deck(0, DeckOp::Eq(0, 0.0))), (32.0, Timed::Deck(1, DeckOp::Stem(3, 1.0))), (32.0, Timed::Deck(0, DeckOp::Stem(1, 0.0))), (40.0, Timed::Deck(1, DeckOp::Stem(0, 1.0))), (40.0, Timed::Deck(0, DeckOp::Stem(0, 0.0))), (48.0, Timed::Deck(0, DeckOp::Pause)), (49.0, Timed::Deck(0, DeckOp::Stem(1, 1.0)))] {
            assert!(v.contains(&want), "{want:?} manque");
        }
        // Annulée : les stems des deux decks reviennent.
        c.mix_cancel();
        let back: Vec<_> = rx.try_iter().filter_map(|m| if let Cmd::Deck { deck, op: DeckOp::Stem(k, g) } = m { Some((deck, k, g)) } else { None }).collect();
        assert_eq!(back.len(), 8);
        assert!(back.iter().all(|(_, _, g)| *g == 1.0));
        // Auto entre deux morceaux séparés, même tempo et même tonalité : couche par couche.
        assert!(c.transition("auto", (None, None), None, &sh));
        assert!(at(&rx).iter().any(|(_, w)| matches!(w, Timed::Deck(1, DeckOp::Stem(0, 1.0)))));
        c.mix_cancel();
    }

    #[test]
    fn file_d_attente_ordonnee_et_gardee() {
        let dir = std::env::temp_dir().join(format!("platine-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |n: &str| {
            let p = dir.join(format!("{n}.mp3"));
            std::fs::write(&p, b"x").unwrap();
            // Comme la bibliothèque et les listes : chemins canoniques.
            std::fs::canonicalize(&p).unwrap()
        };
        let (p1, p2, p3) = (mk("Lent 8A"), mk("Proche 9A"), mk("Loin 3B"));
        let (tx, _rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.queue_file = dir.join("file-attente.m3u8");
        let sh = Shared::new();
        let entry = |p: &Path, bpm: f64, key: &str| {
            let mut e = crate::library::Entry::new(&dir, p.to_path_buf());
            e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
            e
        };
        c.library = vec![entry(&p1, 100.0, "8A"), entry(&p2, 125.0, "9A"), entry(&p3, 140.0, "3B")];
        c.queue_add(&p3);
        c.queue_add(&p1);
        c.queue_add(&p2);
        c.queue_add(&p2);
        assert_eq!(c.queue.len(), 3, "pas de doublon");
        c.queue_move(2, 0);
        assert_eq!(c.queue, [p2.clone(), p3.clone(), p1.clone()]);
        // Ce qui joue : 124 bpm en 8A → le plus proche d'abord, et la suite enchaîne de proche en proche.
        c.media[0] = Some(TrackDeck { path: dir.join("joue.mp3"), name: "joue".into(), meta: media::Meta { bpm: 124.0, key: Some("8A".into()), ..Default::default() }, secs: 300.0, loading: false, wave: None, parts: None });
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        c.queue_order(&sh);
        assert_eq!(c.queue[0], p2, "même tempo, tonalité voisine");
        // Gardée sur disque, relue au démarrage.
        let mut again = Control::new(mpsc::channel().0, false, Vec::new());
        again.queue_file = c.queue_file.clone();
        again.queue_load();
        assert_eq!(again.queue, c.queue);
        // Un fichier disparu est sauté ; le suivant va sur le deck demandé.
        std::fs::remove_file(&p2).unwrap();
        c.queue_remove(5);
        assert_eq!(c.queue.len(), 3);
        let before = c.queue.clone();
        let ok = c.queue_next(Some(1), &sh);
        assert!(!c.queue.contains(&p2), "introuvable : retiré");
        if ok {
            assert_eq!(c.queue.len(), 1, "le suivant chargé sort de la file");
            assert_eq!(c.media[1].as_ref().map(|m| m.path.clone()), Some(before[1].clone()));
        }
        c.queue_clear();
        assert!(c.queue.is_empty() && !c.queue_next(None, &sh));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn code_du_set_dans_la_fenetre() {
        let dir = std::env::temp_dir().join(format!("platine-code-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("b.dj");
        std::fs::write(&a, "kick \"bd*4\"\nhats \"hh*8\"\nscene intro kick\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.load(1, &a).unwrap();
        // Vérifié sans être joué : pistes et remarques, ou la ligne fautive.
        assert_eq!(c.check_set_src(1, "kick \"bd*4\"\nbass saw \"c2\"\n").unwrap().0, 2);
        assert_eq!(c.check_set_src(1, "kick \"bd*4\"\nkick zzz\n").unwrap_err().line, 2);
        assert_eq!(c.decks[1].as_ref().unwrap().history.len(), 1, "vérifier ne change rien");
        // Enregistré : le fichier est écrit et la nouvelle version entre.
        c.save_set_src(1, "kick \"bd*4\"\nhats \"hh*8\"\nclap \"~ cp\"\nscene intro kick\nscene full kick hats clap\n").unwrap();
        let f = c.decks[1].as_ref().unwrap();
        assert_eq!((f.history.len(), f.tracks.len(), f.scenes.len()), (2, 3, 2));
        assert!(std::fs::read_to_string(&a).unwrap().contains("clap"));
        // Une erreur est gardée pour la fenêtre, l'ancienne version reste.
        c.save_set_src(1, "kick \"bd*4\"\nkick zzz\n").unwrap();
        let f = c.decks[1].as_ref().unwrap();
        assert!(f.error.as_deref().is_some_and(|e| e.starts_with("ligne 2")));
        assert_eq!(f.tracks.len(), 3);
        c.save_set_src(1, "kick \"bd*4\"\nhats \"hh*8\"\nscene intro kick\n").unwrap();
        assert!(c.decks[1].as_ref().unwrap().error.is_none(), "corrigée : l'erreur disparaît");
        // Scène du deck B, puis « tout » sur ce deck seulement.
        c.scene("b.intro");
        assert!(c.mutes.contains("b.hats"));
        let _ = rx.try_iter().count();
        c.scene_all_deck(1);
        assert!(c.mutes.is_empty() && c.scene.is_none());
        assert_eq!(rx.try_iter().filter(|m| matches!(m, Cmd::QueueMute { on: false, .. })).count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_de_soiree_et_sequenceur() {
        let dir = std::env::temp_dir().join(format!("platine-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.queue_file = dir.join("file.m3u8");
        c.plan_file = dir.join("plan.txt");
        let sh = Shared::new();
        let root = Path::new("C:/m");
        c.library = (0..30)
            .map(|i| {
                let mut e = crate::library::Entry::new(root, root.join(format!("t{i}.mp3")));
                e.meta = Some(media::Meta { bpm: 118.0 + i as f64 * 0.4, key: Some("8A".into()), secs: Some(320.0), ..Default::default() });
                e.note.energy = (1 + i % 5) as u8;
                e
            })
            .collect();
        assert!(!c.plan_build(60.0, crate::plan::Curve::Montee, Some("nulle"), &sh), "liste inconnue");
        assert!(c.plan_build(60.0, crate::plan::Curve::Plateau, None, &sh));
        let p = c.plan.as_ref().unwrap();
        assert_eq!(p.items.len(), 15, "60 min de morceaux joués 4 min chacun");
        assert!(p.started.is_none(), "rien ne joue : il démarrera avec le premier morceau");
        assert_eq!(c.queue.len(), 15, "la file suit le plan");
        let st = c.plan_status(&sh).unwrap();
        assert_eq!((st.elapsed, st.delta), (0.0, None));
        let mut again = Control::new(mpsc::channel().0, false, Vec::new());
        again.plan_file = c.plan_file.clone();
        again.plan_load();
        assert_eq!(again.plan.as_ref().unwrap().items, c.plan.as_ref().unwrap().items);
        // Le premier morceau joue : le plan démarre, dans les temps.
        let first = c.plan.as_ref().unwrap().items[0].path.clone();
        c.media[0] = Some(TrackDeck { path: first, name: "t".into(), meta: media::Meta { bpm: 120.0, ..Default::default() }, secs: 320.0, loading: false, wave: None, parts: None });
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        c.plan_tick(&sh);
        let st = c.plan_status(&sh).unwrap();
        assert_eq!(st.index, Some(0));
        assert!(st.delta.is_some_and(|d| d.abs() < 5.0));
        assert_eq!(delta_text(-400.0), "en avance de 7 min → laisse respirer les morceaux");
        assert_eq!(fmt_minutes(3900.0), "1 h 05");
        c.plan_off();
        assert!(c.plan.is_none() && !c.plan_file.exists());

        // Séquenceur : un pas allumé réécrit le motif dans le fichier.
        let set = dir.join("s.dj");
        std::fs::write(&set, "kick \"bd*4\" gain 1\nhats \"[~ hh]*4\"\n").unwrap();
        c.load(1, &set).unwrap();
        let mut st = crate::steps::to_steps("bd*4").unwrap();
        st[14] = Some("bd".into());
        c.write_steps(1, "kick", &st).unwrap();
        assert!(std::fs::read_to_string(&set).unwrap().starts_with("kick \"bd ~ bd ~ bd ~ bd bd\" gain 1\n"));
        assert_eq!(c.decks[1].as_ref().unwrap().history.len(), 2, "nouvelle version jouée");
        assert!(c.write_steps(1, "hats", &st).is_err(), "motif avancé : laissé au code");
        assert!(c.write_steps(1, "clap", &st).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pilote_automatique() {
        use crate::structure::{Part, Section, Structure};
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let parts = Arc::new(Structure {
            sections: vec![
                Section { bar: 0, bars: 16, part: Part::Intro },
                Section { bar: 16, bars: 64, part: Part::Main },
                Section { bar: 80, bars: 16, part: Part::Outro },
            ],
            bars: 96,
        });
        let track = |name: &str, bpm: f64| {
            let secs = 96.0 * 4.0 * 60.0 / bpm;
            Some(TrackDeck {
                path: format!("{name}.mp3").into(),
                name: name.into(),
                meta: media::Meta { bpm, key: Some("8A".into()), ..Default::default() },
                secs,
                loading: false,
                wave: None,
                parts: Some(parts.clone()),
            })
        };
        c.media[0] = track("A", 124.0);
        c.media[1] = track("B", 126.0);
        sh.running.store(true, Ordering::SeqCst);
        sh.test_playing(0, true);
        c.pilot_set(true, &sh);
        let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|m| if let Cmd::At { beat, what } = m { Some((beat, what)) } else { None }).collect() };
        // Il garde le morceau posé sur B et décide : fondu de 16 mesures au début de l'outro (mesure 81, temps 320).
        {
            let n = c.pilot.as_ref().unwrap().next.as_ref().unwrap();
            assert_eq!(n.why, "posé par toi");
            let t = n.plan.as_ref().unwrap();
            assert_eq!((t.kind, t.bars, t.out_bar), ("fondu", 16.0, 80));
            assert_eq!(n.start, Some(320.0));
        }
        let _ = rx.try_iter().count();
        // Trop tôt : rien. Une mesure avant : la transition part pile au temps 320, avec l'écho sur la fin.
        sh.test_pos(70.0);
        c.pilot_tick(&sh, 0.1);
        assert!(c.mixing.is_none());
        sh.test_pos(79.2);
        c.pilot_tick(&sh, 0.1);
        assert_eq!(c.mixing, Some((0, 1, 320.0, 384.0)));
        let v = at(&rx);
        assert!(v.contains(&(320.0, Timed::Xfade { to: 1.0, bars: 16.0 })));
        assert!(v.contains(&(380.0, Timed::Deck(0, DeckOp::Echo { send: 0.35, fb: 0.45, beats: 0.75 }))), "animation : écho sur la sortie");
        assert!(c.pilot.as_ref().unwrap().next.is_none());
        // Finie : le tempo glisse vers celui de B.
        sh.test_pos(96.5);
        c.mix_tick(&sh);
        assert!(c.mixing.is_none());
        let _ = rx.try_iter().count();
        sh.test_playing(0, false);
        sh.test_playing(1, true);
        c.media[0] = None;
        c.pilot_tick(&sh, 0.1);
        let glide: Vec<(f32, f32)> = rx.try_iter().filter_map(|m| if let Cmd::Bpm { bpm, bars } = m { Some((bpm, bars)) } else { None }).collect();
        assert_eq!(glide.len(), 1);
        assert_eq!(glide[0].0, 126.0);
        assert!(glide[0].1 >= 4.0);

        // Un morceau à 174 bpm posé sur A : écho, et le tempo saute quand il entre.
        c.media[0] = track("C", 174.0);
        sh.test_pos(97.0);
        c.pilot_tick(&sh, 0.1);
        {
            let t = c.pilot.as_ref().unwrap().next.as_ref().unwrap().plan.clone().unwrap();
            assert_eq!((t.kind, t.tempo_jump, t.in_bar), ("echo", true, 16));
        }
        let start = c.pilot.as_ref().unwrap().next.as_ref().unwrap().start.unwrap();
        let _ = rx.try_iter().count();
        sh.test_pos((start - 3.0) / 4.0);
        c.pilot_tick(&sh, 0.1);
        let v = at(&rx);
        assert!(v.contains(&(start, Timed::Bpm(174.0))), "{v:?}");
        assert!(v.contains(&(start - 1.0, Timed::Deck(1, DeckOp::EchoOut))));
        // `pilote ?` et off.
        c.pilot_show(&sh);
        c.pilot_set(false, &sh);
        assert!(c.pilot.is_none());
    }

    #[test]
    fn key_sync_sur_le_morceau_qui_joue() {
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let track = |key: &str| Some(TrackDeck {
            path: format!("{key}.mp3").into(),
            name: key.into(),
            meta: media::Meta { bpm: 124.0, key: Some(key.into()), ..Default::default() },
            secs: 300.0,
            loading: false,
            wave: None,
            parts: None,
        });
        c.media[0] = track("8A");
        c.media[1] = track("3A");
        c.key_match(1, &sh);
        assert_eq!(c.semis[1], 0, "rien ne joue : rien à quoi s'accorder");
        sh.test_playing(0, true);
        c.key_match(1, &sh);
        assert_eq!(c.semis[1], -1, "3A (Bbm) un demi-ton plus bas = 8A (Am)");
        assert_eq!(c.deck_key(1).unwrap().camelot(), "8A");
        assert!(rx.try_iter().any(|m| matches!(m, Cmd::Deck { deck: 1, op: DeckOp::Transpose(-1) })));
        // Les suggestions comparent à la tonalité entendue.
        assert_eq!(c.mix_target(&sh).unwrap().1.key.unwrap().camelot(), "8A");
        // Encore : retour à l'origine.
        c.key_match(1, &sh);
        assert_eq!(c.semis[1], 0);
        // Déjà compatible : on ne touche à rien.
        c.media[1] = track("9A");
        c.key_match(1, &sh);
        assert_eq!(c.semis[1], 0);
        c.transpose(1, 9);
        assert_eq!(c.semis[1], 6, "limité à ±6");
    }

    #[test]
    fn cues_automatiques_sur_les_emplacements_libres() {
        use crate::structure::{Part, Section, Structure};
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let sec = |bar, bars, part| Section { bar, bars, part };
        // 120 bpm : une mesure = 2 s.
        let parts = Structure { bars: 64, sections: vec![sec(0, 8, Part::Intro), sec(8, 24, Part::Main), sec(32, 8, Part::Break), sec(40, 24, Part::Drop)] };
        let mut meta = media::Meta { bpm: 120.0, ..Default::default() };
        meta.hot[0] = Some(5.0); // le tien, sur l'emplacement 1
        c.media[0] = Some(TrackDeck { path: "a.mp3".into(), name: "a".into(), meta, secs: 128.0, loading: false, wave: None, parts: Some(Arc::new(parts)) });
        assert_eq!(c.place_auto_cues(0), 4);
        assert_eq!(c.auto_cues[0][0], None, "l'emplacement 1 reste le tien");
        assert_eq!(c.auto_cues[0][1], Some((0.0, Part::Intro)));
        assert_eq!(c.auto_cues[0][4], Some((80.0, Part::Drop)));
        let l = |p: Part| p.label();
        assert_eq!(c.cues_line(0), format!("1 ★ {} · 2 {} {} · 3 {} {} · 4 {} {} · 5 {} {}", clock(5.0), l(Part::Intro), clock(0.0), l(Part::Main), clock(16.0), l(Part::Break), clock(64.0), l(Part::Drop), clock(80.0)));
        // `hot A 5` saute au drop, sans rien écrire.
        c.hot(0, 5, &sh);
        assert!(rx.try_iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Cue { secs, play: true } } if secs == 80.0)));
        assert_eq!(c.media[0].as_ref().unwrap().meta.hot[4], None, "jamais dans le cache du morceau");
        // Au chargement d'un autre morceau, ils disparaissent avec lui.
        c.auto_cues[0] = [None; 8];
        assert_eq!(c.cues_line(0), format!("1 ★ {}", clock(5.0)));
    }

    #[test]
    fn crossfader_centre_pour_l_entree() {
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.strips[1].assign = SIDE_B;
        assert!(c.center_for_input(1), "crossfader sur A : l'entrée (côté B) serait muette");
        assert_eq!(c.xf, 0.5);
        assert!(rx.try_iter().any(|m| matches!(m, Cmd::Xfade { to, bars } if to == 0.5 && bars == 0.0)));
        assert!(!c.center_for_input(1), "déjà audible : on ne touche à rien");
        c.set_xf(1.0, 0.0);
        assert!(!c.center_for_input(1), "crossfader sur B : l'entrée s'entend déjà");
        c.strips[2].assign = THRU;
        c.set_xf(0.0, 0.0);
        assert!(!c.center_for_input(2), "hors crossfader : toujours audible");
    }

    #[test]
    fn demandes_du_public_dans_la_console() {
        let (tx, _rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        let sh = Shared::new();
        let root = Path::new("/m");
        c.library = vec![crate::library::Entry::new(root, root.join("Deadmau5 - Strobe.mp3"))];
        // Sur ce PC seulement (pas de pare-feu à ouvrir pendant les tests).
        c.crowd = Some(crate::demandes::Server::start(false, 18_191).unwrap());
        let board = c.crowd.as_ref().unwrap().board.clone();
        let ip = std::net::IpAddr::from([192, 168, 1, 7]);
        board.lock().unwrap().ask(ip, "strobe deadmau5", None, std::time::Instant::now(), "23:00:00");
        c.crowd_tick(&sh);
        let found = board.lock().unwrap().get(1).unwrap().found.clone();
        assert_eq!(found.as_deref(), Some(root.join("Deadmau5 - Strobe.mp3").as_path()));
        assert!(board.lock().unwrap().news.is_empty(), "annoncée une fois");
        // Passée 30 s dans la salle : cochée sur la page.
        c.tracklist.played.push(crate::session::Played { at: "23:10:00".into(), deck: 0, path: root.join("Deadmau5 - Strobe.mp3"), name: "Deadmau5 - Strobe".into(), bpm: 128.0, key: None });
        c.crowd_tick(&sh);
        assert!(board.lock().unwrap().get(1).unwrap().played);
        c.crowd_do("#1", "del", None, &sh);
        assert!(board.lock().unwrap().reqs.is_empty());
    }

    #[test]
    fn automix_sur_l_outro() {
        use crate::structure::{Part, Section, Structure};
        let sec = |bar, bars, part| Section { bar, bars, part };
        // 120 bpm : une mesure = 2 s ; outro de 24 mesures à partir de la mesure 96 (192 s), fin à 240 s.
        let parts = Structure { bars: 120, sections: vec![sec(0, 16, Part::Intro), sec(16, 80, Part::Main), sec(96, 24, Part::Outro)] };
        let track = |parts: Option<Structure>| TrackDeck {
            path: "a.mp3".into(),
            name: "a".into(),
            meta: media::Meta { bpm: 120.0, ..Default::default() },
            secs: 240.0,
            loading: false,
            wave: None,
            parts: parts.map(Arc::new),
        };
        let m = track(Some(parts));
        assert!(automix_plan(&m, 180.0, 16.0, None).is_none(), "trop tôt");
        let (bars, why) = automix_plan(&m, 191.5, 16.0, None).unwrap();
        assert_eq!(bars, 16.0);
        assert!(why.contains("outro"), "{why}");
        // Le suivant a une intro de 8 mesures : la transition dure 8 mesures.
        let next = Structure { bars: 100, sections: vec![sec(0, 8, Part::Intro), sec(8, 92, Part::Main)] };
        assert_eq!(automix_plan(&m, 191.5, 16.0, Some(&next)).unwrap().0, 8.0);
        // Sans structure : on attend la fin (16 mesures + 12 temps avant).
        let plain = track(None);
        assert!(automix_plan(&plain, 191.5, 16.0, None).is_none());
        let (bars, why) = automix_plan(&plain, 202.0, 16.0, None).unwrap();
        assert_eq!(bars, 16.0);
        assert!(why.contains("fin"));
        // Très près de la fin : transition raccourcie.
        assert_eq!(automix_plan(&plain, 230.0, 16.0, None).unwrap().0, 2.0);
    }

    #[test]
    fn listes_dans_la_bibliotheque() {
        let dir = std::env::temp_dir().join(format!("platine-crates-{}", std::process::id()));
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        let sh = Shared::new();
        let root = Path::new("C:/musique");
        c.library = ["Techno/Acid Rain.mp3", "House/Acid House.mp3", "House/Deep.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
        let soiree = crate::library::Crate { file: dir.join("Soirée.m3u8"), ..crate::library::Crate::new("Soirée") };
        c.crates.push(soiree);
        let (deep, rain) = (c.library[2].path.clone(), c.library[0].path.clone());
        c.crate_add("soiree", &deep);
        c.crate_add("soi", &rain);
        c.crate_add("soiree", &rain);
        assert_eq!(c.crates[0].paths, [deep.clone(), rain.clone()], "sans doublon, nom sans accent ou début");
        assert_eq!(c.crate_cur, "Soirée");
        // @liste : seulement ses morceaux, dans l'ordre de la liste ; et la recherche dedans.
        let names = |v: Vec<usize>, c: &Control| v.into_iter().map(|i| c.library[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(c.browse("@soiree", crate::library::Sort::Name, &sh), &c), ["Deep", "Acid Rain"]);
        assert_eq!(names(c.browse("@soiree acid", crate::library::Sort::Name, &sh), &c), ["Acid Rain"]);
        assert!(c.browse("@inconnue", crate::library::Sort::Name, &sh).is_empty());
        assert_eq!(c.browse("acid", crate::library::Sort::Name, &sh).len(), 2);
        c.crate_remove("Soirée", &deep);
        assert_eq!(c.crates[0].paths, [rain]);
        assert!(std::fs::read_to_string(dir.join("Soirée.m3u8")).unwrap().contains("Acid Rain.mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recherche_numerotee() {
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        let root = Path::new("C:/musique");
        c.library = ["Techno/Acid Rain.mp3", "House/Acid House.mp3", "House/Deep.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
        c.find("acid", &Shared::new());
        assert_eq!(c.found.len(), 2);
        assert!(c.found[0].ends_with("Acid Rain.mp3"));
    }

    #[test]
    fn led_du_controleur() {
        let dir = std::env::temp_dir().join(format!("platine-led-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let map = dir.join("controleur.map");
        std::fs::write(&map, "map note 11 ch 1 play a\nmap note 12 ch 1 cuepoint a\nmap note 13 ch 2 sync b\nmap note 14 ch 1 hot a 1\nmap note 15 keylock a\nmap note 16 kill low\nmap cc 19 vol a\n").unwrap();
        let mut c = Control::new(mpsc::channel().0, false, Vec::new());
        c.load_map_file(&map).unwrap();
        let sh = Shared::new();
        let led = |s: &[([u8; 2], bool)], status: u8, note: u8| s.iter().find(|(k, _)| *k == [status, note]).map(|x| x.1);
        let s = c.led_states(&sh, true);
        assert_eq!(s.len(), 6, "les potards n'ont pas de LED");
        assert_eq!(led(&s, 0x90, 15), Some(true), "keylock actif par défaut");
        assert_eq!(led(&s, 0x90, 11), Some(false), "pas de morceau : play éteint");
        assert_eq!(led(&s, 0x91, 13), Some(false), "canal 2");
        // Un morceau chargé, à l'arrêt sur son point de cue, avec un hot cue.
        let mut meta = media::Meta { bpm: 120.0, ..Default::default() };
        meta.hot[0] = Some(32.0);
        c.media[0] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta, secs: 200.0, loading: false, wave: None, parts: None });
        c.toggle_kill(0);
        c.set_keylock(0, Some(false));
        let on = c.led_states(&sh, true);
        let off = c.led_states(&sh, false);
        assert_eq!((led(&on, 0x90, 11), led(&off, 0x90, 11)), (Some(true), Some(false)), "play clignote à l'arrêt");
        assert_eq!(led(&off, 0x90, 12), Some(true), "cue fixe sur son point");
        assert_eq!(led(&off, 0x90, 14), Some(true), "hot cue posé");
        assert_eq!(led(&off, 0x90, 16), Some(true), "kill");
        assert_eq!(led(&off, 0x90, 15), Some(false), "keylock coupé");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apprentissage_du_controleur() {
        let dir = std::env::temp_dir().join(format!("platine-learn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut c = Control::new(tx, false, Vec::new());
        c.map_path = Some(dir.join("controleur.map"));
        let sh = Shared::new();
        c.learn_start();
        c.on_midi(&[0xB0, 7, 10], &sh); // un potard alors qu'on attend un bouton : refusé
        c.on_midi(&[0x90, 11, 127], &sh); // play A
        c.on_midi(&[0x90, 12, 127], &sh); // cuepoint A
        for _ in 0..8 {
            c.learn_skip(); // sync, keylock, casque, 4 hot cues, boucle
        }
        c.on_midi(&[0xB0, 19, 100], &sh); // vol A
        c.on_midi(&[0xB0, 19, 101], &sh); // même potard en rafale : ignoré
        c.learn_finish();
        let text = std::fs::read_to_string(dir.join("controleur.map")).unwrap();
        assert!(text.contains("map note 11 ch 1 play a") && text.contains("map note 12 ch 1 cuepoint a") && text.contains("map cc 19 ch 1 vol a"), "{text}");
        let _ = rx.try_iter().count();
        // Après l'apprentissage, le potard pilote la tranche, sur son canal seulement.
        c.on_midi(&[0xB0, 19, 0], &sh);
        assert_eq!(c.strips[0].vol, 0.0);
        c.on_midi(&[0xB1, 19, 127], &sh); // canal 2 : rien
        assert_eq!(c.strips[0].vol, 0.0);
        // Le fichier se relit.
        let mut c2 = Control::new(mpsc::channel().0, false, Vec::new());
        assert_eq!(c2.load_map_file(&dir.join("controleur.map")).unwrap(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
