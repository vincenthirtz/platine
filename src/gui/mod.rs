//! Interface graphique (egui) : deux decks visibles (A/C à gauche, B/D à droite) avec platine,
//! transport et pads ; table de mixage ; formes d'onde ; bibliothèque ; journal et ligne de commande.
//!
//! La fenêtre ne garde aucune logique de mixage : à chaque image elle copie l'état de la console
//! (un verrou très court), dessine, puis rejoue les actions de l'utilisateur sur la console,
//! exactement comme le clavier, le contrôleur MIDI ou une commande tapée.

use crate::engine::{CueTarget, DECKS, DeckOp, DeckView, Shared};
use crate::key::Key;
use crate::lang::MAX_TRACKS;
use crate::library::Sort;
use crate::live::{Control, Strip, clock, deck_letter, exec, say};
use crate::media::{Meta, Wave};
use crate::raccourcis::{self, Act, Keys};
use crate::structure::{Part, Structure};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod barre;
mod bibliotheque;
mod code;
mod console;
mod courbes;
mod decks;
mod dispositions;
mod ecran;
mod editeur;
mod fenetres;
mod mixeur;
mod ondes;
mod pads;
mod piano;
mod pilote;
mod sampler;
mod services;
mod sets;
mod touches;
mod widgets;
#[cfg(test)]
mod tests;

use self::decks::*;
use self::dispositions::*;
use self::editeur::*;
use self::mixeur::*;
use self::services::*;
use self::widgets::*;

// ─── Couleurs ───────────────────────────────────────────────────────────────

const BG: Color32 = Color32::from_rgb(12, 13, 17);
const PANEL: Color32 = Color32::from_rgb(21, 23, 29);
const PANEL2: Color32 = Color32::from_rgb(30, 33, 41);
const PAD_OFF: Color32 = Color32::from_rgb(38, 41, 51);
const TEXT: Color32 = Color32::from_rgb(222, 226, 234);
const DIM: Color32 = Color32::from_rgb(118, 124, 140);
const GREEN: Color32 = Color32::from_rgb(52, 214, 120);
const ORANGE: Color32 = Color32::from_rgb(255, 150, 40);
const RED: Color32 = Color32::from_rgb(255, 72, 72);
const TEAL: Color32 = Color32::from_rgb(40, 190, 196);
const BLUE: Color32 = Color32::from_rgb(70, 140, 255);
const VIOLET: Color32 = Color32::from_rgb(190, 120, 255);
const GOLD: Color32 = Color32::from_rgb(255, 200, 60);
/// Couleur de chaque deck (A, B, C, D).
const DECK: [Color32; 4] = [
    Color32::from_rgb(64, 182, 255),
    Color32::from_rgb(255, 132, 58),
    Color32::from_rgb(92, 222, 142),
    Color32::from_rgb(222, 112, 255),
];

pub fn run(
    ctl: &Arc<Mutex<Control>>,
    tx: &Sender<crate::engine::Cmd>,
    shared: &Arc<Shared>,
    log_rx: Receiver<String>,
) -> Result<(), String> {
    let info = ctl.lock().map(|c| c.info.clone()).unwrap_or_default();
    let mut app = Gui::new(ctl.clone(), tx.clone(), shared.clone(), log_rx);
    app.log.extend(info);
    app.log.push_back("Bienvenue : glisse un morceau de la bibliothèque sur un deck, ou tape une commande en bas (`help`).".into());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Platine")
            .with_inner_size(WIN_SIZE)
            .with_min_inner_size(WIN_MIN),
        ..Default::default()
    };
    eframe::run_native(
        "Platine",
        opts,
        Box::new(move |cc| {
            style(&cc.egui_ctx);
            symbol_font(&cc.egui_ctx);
            let mut app = app;
            if let Some(p) = cc.storage.and_then(|s| s.get_string(PREFS)) {
                app.load_prefs(&p);
            }
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| {
        format!("fenêtre graphique : {e} (relance avec --tui pour l'interface du terminal)")
    })
}

fn style(ctx: &egui::Context) {
    // Toujours sombre, même si Windows est en thème clair (en salle, l'écran ne doit pas éblouir).
    ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(9, 10, 13);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = PANEL2;
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 48, 60);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(56, 61, 76);
    v.selection.bg_fill = Color32::from_rgb(40, 70, 120);
    v.override_text_color = Some(TEXT);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(6.0, 6.0);
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
    });
}

/// Les messages du journal utilisent ✓ ✗ ● ⚠ ⇄… que les polices intégrées n'ont pas toutes :
/// on ajoute en dernier recours la police de symboles du système, si on la trouve.
fn symbol_font(ctx: &egui::Context) {
    let windows = std::env::var("SystemRoot")
        .map(|r| format!("{r}\\Fonts\\seguisym.ttf"))
        .unwrap_or_default();
    let candidates = [
        windows.as_str(),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/System/Library/Fonts/Apple Symbols.ttf",
    ];
    let Some(bytes) = candidates
        .iter()
        .filter(|p| !p.is_empty())
        .find_map(|p| std::fs::read(p).ok())
    else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symboles".into(),
        Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("symboles".into());
    }
    ctx.set_fonts(fonts);
}

fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(10))
}

// ─── Copie de l'état, image par image ───────────────────────────────────────

#[derive(Clone)]
struct TrackSnap {
    name: String,
    path: PathBuf,
    meta: Meta,
    secs: f64,
    loading: bool,
    wave: Option<Arc<Wave>>,
    parts: Option<Arc<Structure>>,
}

#[derive(Clone)]
enum Content {
    Empty,
    /// Set .dj : nom, versions (nombre, en cours), pistes (nom qualifié, coupée).
    Set {
        name: String,
        versions: usize,
        cursor: usize,
        tracks: Vec<(String, bool)>,
        path: PathBuf,
        /// Scènes du fichier (noms courts) et erreur de la dernière lecture.
        scenes: Vec<String>,
        error: Option<String>,
    },
    Track(Box<TrackSnap>),
    Input {
        follow: bool,
    },
}

#[derive(Clone)]
struct DeckSnap {
    content: Content,
    view: DeckView,
    key: Option<Key>,
    /// La tonalité se mixe-t-elle avec ce qui joue ailleurs ? (None : rien à comparer)
    key_ok: Option<bool>,
    semis: i32,
    auto: [Option<(f64, Part)>; 8],
    strip: Strip,
    trim: f32,
    fx: (u8, f32, f32),
    echo: f32,
    slip: bool,
    cue_on: bool,
}

/// Clavier armé : deck, piste, et l'enregistrement en cours (mesures, notes).
type KeysPill = (usize, String, Option<(u32, usize)>, crate::clavier::Harm);

struct Snap {
    decks: Vec<DeckSnap>,
    xf: f32,
    filter: f32,
    bpm: f32,
    has_cue: bool,
    /// Le tempo suit une horloge MIDI externe.
    external: bool,
    rec: bool,
    crowd: bool,
    live_url: Option<String>,
    live: Option<crate::spotify::LiveState>,
    link: Option<usize>,
    crates: Vec<String>,
    /// Listes intelligentes : nom, recherche.
    smart: Vec<(String, String)>,
    /// Séparation de stems en cours, et morceaux en attente.
    stems_job: Option<crate::stems::Progress>,
    stems_waiting: Vec<PathBuf>,
    /// Diagnostic audio : sortie, tampon, charge, incidents.
    diag: crate::live::DiagView,
    lib_len: usize,
    scanning: bool,
    mixing: bool,
    loop_size: f32,
    /// Page des demandes ouverte : adresse et demandes (les plus votées d'abord).
    requests: Option<(String, Vec<ReqSnap>)>,
    /// Écran public ouvert : les sets qui jouent, pour la vue « code ».
    code: Vec<crate::vj::CodeDeck>,
    /// Le code du fichier des decks où un code de passage joue (variation, morphing).
    code_file: Vec<crate::vj::CodeDeck>,
    /// Le code qui joue sur le deck de l'éditeur ouvert.
    ed_playing: Option<String>,
    /// Mashup en cours (voix, instru).
    mashup: Option<(usize, usize)>,
    /// Répétition : rendu en cours, ou avancée dans le casque (‰).
    rehearse: (bool, Option<u32>),
    /// Le script du mix (en train de s'écrire ?).
    script: Option<(PathBuf, bool)>,
    /// Clavier armé : deck, piste, et l'enregistrement (mesures, notes).
    keys: Option<KeysPill>,
    /// Séquenceur en « nouveau set » : deck et fichier de la copie de travail de chaque deck.
    forks: [Option<(usize, PathBuf)>; DECKS],
    /// Decks qui varient tout seuls, montée en cours, style appris (résumé, en marche).
    varies: [bool; DECKS],
    montee: bool,
    style: Option<(String, bool)>,
    /// Pads du sampler : nom du son (None : vide), en boucle ?
    pads: Vec<Option<(String, bool)>>,
    pads_on: u32,
    pad_vol: f32,
    spotify: bool,
    /// Rack d'effets du master : (en marche, dosage, temps).
    mfx: [(bool, f32, f32); 5],
    /// Instantanés de console : 0 vide, 1 gardé, 2 la console y est en ce moment.
    snaps: [u8; crate::live::SNAPS],
    /// Rappel en fondu en cours : l'instantané visé et l'avancement (0 … 1).
    snap_fade: Option<(usize, f32)>,
    /// Pistes verrouillées de chaque deck (ni variations ni morphing).
    locks: [Vec<String>; DECKS],
    /// Macros : nom, position, ce qu'elle pilote.
    macros: Vec<(String, f32, String)>,
    /// Scène en cours (nom qualifié).
    scene: Option<String>,
    /// File d'attente (détaillée seulement quand son onglet est ouvert) et son chargement automatique.
    queue: Vec<QueueRow>,
    queue_len: usize,
    queue_auto: bool,
    /// Plan de soirée : courbe, morceaux (début, durée, énergie visée, énergie), où on en est.
    plan: Option<PlanSnap>,
    /// Écran public ouvert ; morceau qu'on entend (deck, nom) et le suivant de la file.
    screen: bool,
    now_playing: Option<(usize, String)>,
    next_up: Option<String>,
    /// Pilote automatique : style, animations, le suivant prévu, la transition (genre, mesures, attente), le journal.
    pilot: Option<PilotSnap>,
    /// Règles du pilote, une ligne par règle (vide : aucune).
    pilot_rules: Vec<String>,
    /// Liste d'achats (à acheter seulement), dossier surveillé par l'import automatique, derniers rangements.
    achats: Vec<crate::achats::Wanted>,
    /// Dernière note du coach (texte, note sur 10), affichée 30 s.
    coach: Option<(String, f32)>,
    inbox: Option<PathBuf>,
    imported: Vec<String>,
    set: Settings,
}

struct PilotSnap {
    style: crate::pilot::Style,
    fx: u8,
    next: Option<(String, usize, String)>,
    transition: Option<(String, f32, f64, String)>,
    log: Vec<String>,
}

struct PlanSnap {
    curve: crate::plan::Curve,
    items: Vec<(f64, f64, f32, f32)>,
    status: crate::live::PlanStatus,
}

/// Un morceau de la file d'attente.
#[derive(Clone)]
struct QueueRow {
    path: PathBuf,
    name: String,
    bpm: Option<f64>,
    key: Option<String>,
    energy: u8,
    missing: bool,
}

#[derive(Clone)]
struct ReqSnap {
    id: u32,
    text: String,
    votes: u32,
    at: String,
    played: bool,
    found: Option<String>,
}

/// Réglages affichés dans la fenêtre « Réglages ».
#[derive(Clone)]
struct Settings {
    music: Option<PathBuf>,
    out_name: String,
    cue_name: Option<String>,
    cue_mix: f32,
    cue_vol: f32,
    cue_split: bool,
    autogain: bool,
    autocue: bool,
    quantize: bool,
    mix_bars: f32,
    jump_size: f32,
    now: bool,
    map: Option<PathBuf>,
    /// Profils de contrôleur gardés, et celui en service.
    profiles: Vec<String>,
    profile: Option<String>,
    automix: bool,
}

/// Une ligne de la bibliothèque.
#[derive(Clone)]
struct Row {
    path: PathBuf,
    name: String,
    folder: String,
    bpm: Option<f64>,
    key: Option<String>,
    secs: Option<f64>,
    played: bool,
    loaded: bool,
    score: Option<f32>,
    note: crate::library::Note,
    /// Énergie estimée d'après le son (0 : inconnue) et sa description (« 3.4 · hypnotique · techno »).
    auto: u8,
    vibe: String,
    tags: Vec<String>,
    /// « Artiste — Titre » d'après les tags du fichier, et tout ce qu'ils disent (bulle d'aide).
    label: Option<String>,
    file: String,
}

/// Une action à rejouer sur la console.
type Op = Box<dyn FnOnce(&mut Control, &Shared)>;
/// Aperçu d'un morceau : chemin, nombre de colonnes, (niveau, couleur) par colonne.
type Overview = Option<(PathBuf, usize, Vec<(f32, Color32)>)>;

/// Ce que l'utilisateur a fait pendant l'image : rejoué ensuite sur la console.
#[derive(Default)]
struct Acts {
    ops: Vec<Op>,
    lines: Vec<String>,
}

impl Acts {
    fn op(&mut self, f: impl FnOnce(&mut Control, &Shared) + 'static) {
        self.ops.push(Box::new(f));
    }
    fn cmd(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }
}

/// Onglets sous les decks.
/// Un nombre réglé à la molette dans la vue code, pas encore écrit.
struct CodeNudge {
    deck: usize,
    line: usize,
    /// Position du nombre dans la ligne.
    pos: usize,
    /// La ligne telle qu'elle est dans le fichier.
    seen: String,
    text: String,
    at: Instant,
}

/// Une ligne ouverte dans la vue code.
struct CodeEdit {
    deck: usize,
    line: usize,
    seen: String,
    text: String,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Tracks,
    Pilot,
    Queue,
    Spotify,
    Achats,
    Requests,
    Sampler,
    Fx,
    Timeline,
    /// Les sets tout faits et les sets du dossier, à poser sur un deck.
    Sets,
}

/// Un set tout fait qu'on glisse de l'onglet SETS vers un deck.
#[derive(Clone, Copy)]
struct StylePick(&'static str);

/// La timeline ouverte : le script, son fichier, et le point qu'on déplace.
struct TlView {
    file: PathBuf,
    tl: crate::timeline::Timeline,
    changed: bool,
    drag: Option<crate::timeline::Point>,
    /// Pixels par seconde.
    zoom: f32,
}

/// Panneau Spotify : playlists lues en arrière-plan (le réseau ne bloque jamais la fenêtre).
#[derive(Default)]
struct SpotPanel {
    busy: bool,
    lists: Option<Result<Vec<(String, u64)>, String>>,
}

/// Clé des préférences de la fenêtre (taille et panneaux : gardés par eframe).
const PREFS: &str = "platine";

#[derive(Clone, Copy, PartialEq)]
enum PadMode {
    Hot,
    Loop,
    Roll,
    /// Beat repeat, freeze et stutter.
    Repeat,
    Fx,
    /// Les sections du morceau : un edit DJ (intro ×2, break coupé…).
    Edit,
    /// Les accords justes sur le morceau (sa tonalité), tenus tant que le pad est enfoncé.
    Accords,
}

impl PadMode {
    fn key(self) -> &'static str {
        match self {
            PadMode::Hot => "hot",
            PadMode::Loop => "loop",
            PadMode::Roll => "roll",
            PadMode::Repeat => "repeat",
            PadMode::Fx => "fx",
            PadMode::Edit => "edit",
            PadMode::Accords => "accords",
        }
    }
    fn from_key(s: &str) -> PadMode {
        match s {
            "loop" => PadMode::Loop,
            "roll" => PadMode::Roll,
            "repeat" => PadMode::Repeat,
            "fx" => PadMode::Fx,
            "edit" => PadMode::Edit,
            "accords" => PadMode::Accords,
            _ => PadMode::Hot,
        }
    }
}

impl Tab {
    fn key(self) -> &'static str {
        match self {
            Tab::Tracks => "morceaux",
            Tab::Pilot => "pilote",
            Tab::Queue => "file",
            Tab::Spotify => "spotify",
            Tab::Achats => "achats",
            Tab::Requests => "demandes",
            Tab::Sampler => "sampler",
            Tab::Fx => "effets",
            Tab::Timeline => "timeline",
            Tab::Sets => "sets",
        }
    }
    fn from_key(s: &str) -> Tab {
        match s {
            "file" => Tab::Queue,
            "pilote" => Tab::Pilot,
            "spotify" => Tab::Spotify,
            "achats" => Tab::Achats,
            "demandes" => Tab::Requests,
            "sampler" => Tab::Sampler,
            "effets" => Tab::Fx,
            "timeline" => Tab::Timeline,
            "sets" => Tab::Sets,
            _ => Tab::Tracks,
        }
    }
}

/// Largeurs possibles des formes d'onde défilantes (temps), molette pour passer de l'une à l'autre.
const ZOOMS: [f32; 6] = [2.0, 4.0, 8.0, 16.0, 32.0, 64.0];

struct Gui {
    ctl: Arc<Mutex<Control>>,
    tx: Sender<crate::engine::Cmd>,
    shared: Arc<Shared>,
    log_rx: Receiver<String>,
    log: VecDeque<String>,
    input: String,
    history: Vec<String>,
    hist: Option<usize>,
    /// Decks affichés à gauche et à droite (A ou C, B ou D).
    left: usize,
    right: usize,
    pads: [PadMode; DECKS],
    meters: [f32; DECKS],
    /// Niveau récent de chaque piste des sets (case du moteur), pour la vue « code » de l'écran.
    track_lv: Vec<f32>,
    /// Écran public : étoiles, flash du drop, section en cours, mode VJ automatique, dernière mesure vue, horloge.
    vj_stars: crate::vj::Stars,
    vj_flash: f32,
    vj_part: Option<crate::structure::Part>,
    vj_auto: bool,
    vj_bar: i64,
    vj_clock: f64,
    master: (f32, f32),
    limiter: f32,
    query: String,
    sort: Sort,
    rows: Vec<Row>,
    rows_key: (String, Sort, usize, usize),
    rows_at: Instant,
    selected: Option<PathBuf>,
    /// Aperçu du morceau entier, calculé une fois par morceau et par largeur.
    overview: [Overview; DECKS],
    /// Roll tenu (deck), relâché quand le bouton l'est.
    rolling: Option<usize>,
    /// Freeze tenu (deck), relâché quand le bouton l'est.
    freezing: Option<usize>,
    /// Reverse tenu (deck), relâché quand le bouton l'est ; et au clavier (touche, deck).
    reversing: Option<usize>,
    rev_key: Option<(egui::Key, usize)>,
    /// Pad d'accord tenu (deck, pad) : relâché quand le bouton se lève.
    chording: Option<(usize, usize)>,
    /// Mode d'harmonie du clavier armé (None : pas armé).
    keys_harm: Option<crate::clavier::Harm>,
    /// Platine attrapée : dernier angle du pointeur.
    jog: [Option<f32>; DECKS],
    /// Mode vinyle : le disque et la forme d'onde scratchent (sinon ils poussent / retiennent).
    vinyl: bool,
    /// Scratch en cours : position de la main (secondes).
    scratch_at: [Option<f64>; DECKS],
    /// Deck actif pour le clavier (Espace, 1…8, Alt+lettre…).
    focus: usize,
    /// Largeur des formes d'onde défilantes, en temps (commune aux deux decks : les grilles s'alignent).
    zoom: f32,
    /// Formes d'onde en trois couches (basses, médiums, aigus) au lieu d'une couleur mêlée.
    bands3: bool,
    /// Glisser sur la forme d'onde : pixels pas encore envoyés.
    scrub: [f32; DECKS],
    tab: Tab,
    settings: bool,
    help: bool,
    /// Fenêtre « Diagnostic audio », incidents au moment de la remise à zéro, charge affichée (dernière, crête qui retombe).
    diag_open: bool,
    /// La taille de la fenêtre retrouvée au lancement a été vérifiée (voir `window_too_small`).
    size_checked: bool,
    diag_base: [u32; crate::engine::DIAGS],
    cpu_show: (f32, f32),
    spot: Arc<Mutex<SpotPanel>>,
    spot_ok: (bool, Instant),
    /// Les .dj du dossier des sets (« tes sets »), relus au plus toutes les 2 s tant qu'un
    /// menu ou l'onglet SETS les montre.
    my_sets: (PathBuf, Vec<PathBuf>, Option<Instant>),
    sets_wanted: bool,
    /// Les erreurs du journal, montrées quelques secondes en haut de la fenêtre.
    alerts: crate::alertes::Alerts,
    /// Ce qu'on vient de copier dans le presse-papiers, et quand : le bouton dit « ✓ copié » un instant.
    copied: Option<(String, Instant)>,
    client_id: String,
    music_edit: String,
    /// Sampler qui enregistre : (pad 0 … 7, fin prévue).
    sampling: Option<(usize, Instant)>,
    /// Roll tenu au clavier (touche, deck).
    roll_key: Option<(egui::Key, usize)>,
    /// Raccourcis en vigueur : la table d'origine, changée par `raccourcis.txt`.
    keymap: Keys,
    devices: Option<Vec<(String, bool)>>,
    /// Fenêtre « grille » ouverte par deck, et le tempo tapé dedans.
    grid_open: [bool; DECKS],
    grid_bpm: [String; DECKS],
    /// Chiffre du tempo en cours de saisie (`DECKS` : le maître) ; focus à donner ; glisser et molette en cours.
    bpm_edit: Option<(usize, String)>,
    bpm_focus: bool,
    bpm_drag: f32,
    bpm_wheel: f32,
    /// Espace de travail affiché.
    ws: Workspace,
    /// Nom de la liste à créer (panneau des listes).
    new_list: String,
    /// Tags en cours de saisie pour le morceau choisi (son chemin, le texte).
    tag_edit: (PathBuf, String),
    /// Mesures enregistrées par le sampler (menu des pads).
    sample_bars: f32,
    /// Longueur des transitions en un geste (fondu, filtre, reverb), en mesures.
    tr_bars: f32,
    /// Mode essai : les boutons de transition la répètent dans le casque au lieu de la lancer.
    rehearse_mode: bool,
    /// Timeline du mix ouverte.
    timeline: Option<TlView>,
    /// Éditeur de code d'un set ouvert.
    editor: Option<Editor>,
    /// Séquenceur ouvert par deck, et le fichier lu (chemin, texte, quand).
    steps_open: [bool; DECKS],
    /// Clavier virtuel : ouvert, le clavier de l'ordinateur joue aussi, octave du do de gauche,
    /// vélocité des touches, note tenue à la souris et notes tenues au clavier.
    piano_open: bool,
    piano_kbd: bool,
    piano_oct: i32,
    piano_vel: f32,
    piano_mouse: Option<u8>,
    piano_keys: std::collections::HashMap<egui::Key, u8>,
    /// Séquenceur : les modifications vont dans une copie du set sur un autre deck (vrai) ou dans le set qui joue.
    steps_new: [bool; DECKS],
    /// Vue code en direct dans le panneau d'un deck .dj, et ce qu'on y touche.
    code_live: [bool; DECKS],
    /// Bibliothèque : « artiste — titre » d'après les tags des fichiers, plutôt que le nom du fichier.
    lib_tags: bool,
    /// Ce que montre la fenêtre : la disposition de l'espace de travail, ou celle qu'on a réglée.
    layout: Layout,
    /// Dispositions gardées, celle en service, et la fenêtre qui les règle.
    layouts: Vec<Saved>,
    layout_name: Option<String>,
    layout_open: bool,
    layout_new: String,
    /// Vue code : montrer le fichier plutôt que le code de passage qui joue.
    code_file: [bool; DECKS],
    /// Éditeur : les mesures à venir dessinées à côté des lignes.
    ed_lanes: bool,
    code_first: [Option<usize>; DECKS],
    code_rest: std::collections::HashMap<(usize, usize, usize), String>,
    code_nudge: Option<CodeNudge>,
    code_edit: Option<CodeEdit>,
    code_wheel: f32,
    code_solo: Option<String>,
    /// Longueur des captures et transcriptions (mesures).
    capture_bars: u32,
    /// Edit en préparation, par deck : le morceau, et pour chaque section 0 (coupée), 1 ou 2 fois.
    edits: [(PathBuf, Vec<u8>); DECKS],
    steps_src: [Option<(PathBuf, String, Instant)>; DECKS],
    /// Séquenceur : le dernier son de chaque piste (set, piste), pour la retrouver après l'avoir vidée.
    steps_sound: std::collections::HashMap<(String, String), String>,
    /// Planificateur : fenêtre ouverte, durée (minutes), courbe, liste source.
    plan_open: bool,
    plan_minutes: f64,
    plan_curve: crate::plan::Curve,
    plan_list: Option<String>,
    /// Écran public : style de visuel, textes affichés, niveaux lissés (basses, médiums, aigus).
    screen_style: u8,
    screen_text: bool,
    screen_lv: [f32; 3],
    screen_hist: VecDeque<[f32; 3]>,
}

impl Gui {
    fn new(
        ctl: Arc<Mutex<Control>>,
        tx: Sender<crate::engine::Cmd>,
        shared: Arc<Shared>,
        log_rx: Receiver<String>,
    ) -> Gui {
        let mut gui = Gui {
            ctl,
            tx,
            shared,
            log_rx,
            log: VecDeque::new(),
            input: String::new(),
            history: Vec::new(),
            hist: None,
            left: 0,
            right: 1,
            pads: [PadMode::Hot; DECKS],
            meters: [0.0; DECKS],
            track_lv: vec![0.0; DECKS * MAX_TRACKS],
            vj_stars: Default::default(),
            vj_flash: 0.0,
            vj_part: None,
            vj_auto: false,
            vj_bar: 0,
            vj_clock: 0.0,
            master: (0.0, 0.0),
            limiter: 0.0,
            query: String::new(),
            sort: Sort::Name,
            rows: Vec::new(),
            rows_key: (String::from("\u{0}"), Sort::Name, 0, 0),
            rows_at: Instant::now(),
            selected: None,
            overview: Default::default(),
            rolling: None,
            freezing: None,
            reversing: None,
            rev_key: None,
            chording: None,
            keys_harm: None,
            jog: [None; DECKS],
            vinyl: true,
            scratch_at: [None; DECKS],
            focus: 0,
            zoom: 8.0,
            bands3: true,
            scrub: [0.0; DECKS],
            tab: Tab::Tracks,
            settings: false,
            help: false,
            diag_open: false,
            size_checked: false,
            diag_base: [0; crate::engine::DIAGS],
            cpu_show: (0.0, 0.0),
            spot: Arc::default(),
            spot_ok: (false, Instant::now() - Duration::from_secs(10)),
            my_sets: (PathBuf::new(), Vec::new(), None),
            sets_wanted: false,
            alerts: Default::default(),
            copied: None,
            client_id: String::new(),
            music_edit: String::new(),
            sampling: None,
            roll_key: None,
            keymap: Keys::default(),
            devices: None,
            grid_open: [false; DECKS],
            grid_bpm: Default::default(),
            bpm_edit: None,
            bpm_focus: false,
            bpm_drag: 0.0,
            bpm_wheel: 0.0,
            ws: Workspace::default(),
            new_list: String::new(),
            tag_edit: Default::default(),
            sample_bars: 4.0,
            tr_bars: 4.0,
            rehearse_mode: false,
            timeline: None,
            editor: None,
            steps_open: [false; DECKS],
            steps_new: [false; DECKS],
            piano_open: false,
            piano_kbd: true,
            piano_oct: 4,
            piano_vel: 0.8,
            piano_mouse: None,
            piano_keys: Default::default(),
            code_live: [true; DECKS],
            lib_tags: true,
            layout: Workspace::default().layout(),
            layouts: std::fs::read_to_string(layouts_file()).map(|t| parse_layouts(&t)).unwrap_or_default(),
            layout_name: None,
            layout_open: false,
            layout_new: String::new(),
            code_file: [false; DECKS],
            ed_lanes: true,
            code_first: [None; DECKS],
            code_rest: Default::default(),
            code_nudge: None,
            code_edit: None,
            code_wheel: 0.0,
            code_solo: None,
            capture_bars: 4,
            edits: Default::default(),
            steps_src: Default::default(),
            steps_sound: Default::default(),
            plan_open: false,
            plan_minutes: 120.0,
            plan_curve: crate::plan::Curve::Plateau,
            plan_list: None,
            screen_style: 0,
            screen_text: true,
            screen_lv: [0.0; 3],
            screen_hist: VecDeque::new(),
        };
        gui.reload_keys();
        gui
    }

    /// Préférences de la fenêtre, en texte (`clé=valeur` par ligne).
    fn prefs(&self) -> String {
        let pads: Vec<&str> = self.pads.iter().map(|m| m.key()).collect();
        format!(
            "left={}\nright={}\nzoom={}\nbands3={}\nvinyl={}\ntab={}\npads={}\ntrbars={}\nespace={}\nlibtags={}\ndisposition={}\n",
            self.left,
            self.right,
            self.zoom,
            self.bands3,
            self.vinyl,
            self.tab.key(),
            pads.join(","),
            self.tr_bars,
            self.ws.key(),
            self.lib_tags,
            self.layout_name.as_deref().unwrap_or("")
        )
    }

    fn load_prefs(&mut self, text: &str) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "left" => self.left = v.parse().ok().filter(|d| [0, 2].contains(d)).unwrap_or(0),
                "right" => self.right = v.parse().ok().filter(|d| [1, 3].contains(d)).unwrap_or(1),
                "zoom" => self.zoom = v.parse().ok().filter(|z| ZOOMS.contains(z)).unwrap_or(8.0),
                "bands3" => self.bands3 = v != "false",
                "libtags" => self.lib_tags = v != "false",
                "vinyl" => self.vinyl = v != "false",
                "tab" => self.tab = Tab::from_key(v),
                "espace" => {
                    self.ws = Workspace::from_key(v);
                    self.layout = self.ws.layout();
                }
                // La disposition gardée qui était en service (écrite après l'espace : elle le remplace).
                "disposition" => {
                    if let Some(s) = self.layouts.iter().find(|s| s.name == v).cloned() {
                        self.layout = s.layout;
                        self.layout_name = Some(s.name);
                    }
                }
                "trbars" => self.tr_bars = v.parse().ok().filter(|b| [1.0, 2.0, 4.0, 8.0, 16.0, 32.0].contains(b)).unwrap_or(4.0),
                "pads" => {
                    for (d, m) in v.split(',').take(DECKS).enumerate() {
                        self.pads[d] = PadMode::from_key(m);
                    }
                }
                _ => {}
            }
        }
        self.focus = self.left;
    }

    /// Journal et vumètres.
    fn pump(&mut self) {
        let now = Instant::now();
        while let Ok(m) = self.log_rx.try_recv() {
            for l in m.lines() {
                self.alerts.push_line(l, now);
                self.log.push_back(l.to_string());
            }
        }
        self.alerts.expire(now);
        while self.log.len() > 400 {
            self.log.pop_front();
        }
        for d in 0..DECKS {
            let mut peak = 0.0f32;
            for t in 0..MAX_TRACKS {
                let i = d * MAX_TRACKS + t;
                let v = self.shared.take_track_peak(i);
                self.track_lv[i] = v.max(self.track_lv[i] * 0.85);
                peak = peak.max(v);
            }
            self.meters[d] = peak.max(self.meters[d] * 0.85);
        }
        let (l, r) = self.shared.take_peaks();
        self.master = (l.max(self.master.0 * 0.85), r.max(self.master.1 * 0.85));
        self.limiter = self.shared.take_limiter_db().max(self.limiter * 0.9);
    }

    fn snapshot(&mut self) -> Snap {
        // Connexion Spotify : un fichier sur le disque, relu toutes les 2 s seulement.
        if self.spot_ok.1.elapsed() > Duration::from_secs(2) {
            self.spot_ok = (crate::spotify::connected(), Instant::now());
        }
        // Tes sets : un dossier à lire, seulement quand on les regarde.
        if std::mem::take(&mut self.sets_wanted) && self.my_sets.2.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            let dir = self.ctl.lock().unwrap().sets_dir();
            self.my_sets = (dir.clone(), crate::catalogue::folder(&dir), Some(Instant::now()));
        }
        let shared = self.shared.clone();
        let c = self.ctl.lock().unwrap();
        let playing_keys: Vec<(usize, Key)> = (0..DECKS)
            .filter(|&d| shared.deck(d).playing)
            .filter_map(|d| c.deck_key(d).map(|k| (d, k)))
            .collect();
        let decks = (0..DECKS)
            .map(|d| {
                let content = if c.input_deck == Some(d) {
                    Content::Input { follow: c.follow }
                } else if let Some(m) = &c.media[d] {
                    Content::Track(Box::new(TrackSnap {
                        name: m.name.clone(),
                        path: m.path.clone(),
                        meta: m.meta.clone(),
                        secs: m.secs,
                        loading: m.loading,
                        wave: m.wave.clone(),
                        parts: m.parts.clone(),
                    }))
                } else if let Some(f) = &c.decks[d] {
                    Content::Set {
                        name: f.file_name.clone(),
                        versions: f.history.len(),
                        cursor: f.cursor,
                        path: f.path().to_path_buf(),
                        scenes: f.scenes.iter().map(|(n, _)| n.clone()).collect(),
                        error: f.error.clone(),
                        tracks: f
                            .tracks
                            .iter()
                            .map(|t| (t.name.clone(), c.mutes.contains(&t.name)))
                            .collect(),
                    }
                } else {
                    Content::Empty
                };
                let key = c.deck_key(d);
                let others: Vec<&Key> = playing_keys
                    .iter()
                    .filter(|(o, _)| *o != d)
                    .map(|(_, k)| k)
                    .collect();
                let key_ok = key.and_then(|k| {
                    (!others.is_empty()).then(|| others.iter().any(|o| o.compatible(&k)))
                });
                DeckSnap {
                    content,
                    view: shared.deck(d),
                    key,
                    key_ok,
                    semis: c.semis[d],
                    auto: c.auto_cues[d],
                    strip: c.strips[d],
                    trim: c.trim[d],
                    fx: c.fx[d],
                    echo: c.echo[d],
                    slip: c.slip[d],
                    cue_on: c.cue == CueTarget::Deck(d),
                }
            })
            .collect();
        // Le code des sets : celui qui joue (un code de passage est marqué), et à côté celui du fichier.
        let (mut code, mut code_file) = (Vec::new(), Vec::new());
        if c.screen || self.code_live.iter().any(|x| *x) {
            for d in 0..DECKS {
                let Some((f, v)) = c.decks[d].as_ref().and_then(|f| f.history.get(f.cursor).map(|v| (f, v))) else { continue };
                let prev = f.cursor.checked_sub(1).and_then(|i| f.history.get(i)).map(|p| p.src.as_str());
                let tracks: Vec<_> = f.tracks.iter().map(|t| (t.name.clone(), t.slot, c.mutes.contains(&t.name), t.track.clone())).collect();
                let mut file = crate::vj::code_deck(d, &f.file_name, &v.src, prev, v.at.elapsed().as_secs_f32(), &tracks, f.error.clone());
                match f.passing.as_ref().filter(|p| p.src != v.src) {
                    Some(p) => {
                        let mut playing = crate::vj::code_deck(d, &f.file_name, &p.src, None, 0.0, &tracks, f.error.clone());
                        playing.passing = Some(crate::vj::Passing { label: p.label.clone(), lines: crate::vj::absent_lines(&p.src, &v.src), playing: true });
                        file.passing = Some(crate::vj::Passing { label: p.label.clone(), lines: crate::vj::absent_lines(&v.src, &p.src), playing: false });
                        code.push(playing);
                        code_file.push(file);
                    }
                    None => code.push(file),
                }
            }
        }
        let snap = Snap {
            decks,
            xf: shared.xf(),
            filter: c.filter,
            external: c.external,
            bpm: shared.bpm(),
            has_cue: c.cue_name.is_some(),
            rec: c.rec.is_some(),
            crowd: c.crowd.is_some(),
            live: c.spotify_live.as_ref().map(|l| l.snapshot()),
            live_url: c
                .spotify_live
                .as_ref()
                .map(|l| l.snapshot().url)
                .filter(|u| !u.is_empty()),
            link: c.link.as_ref().map(|_| c.link_peers),
            crates: c.crates.iter().map(|k| k.name.clone()).collect(),
            smart: c.smart.iter().map(|k| (k.name.clone(), k.query.clone())).collect(),
            stems_job: crate::stems::progress(),
            stems_waiting: c.stems_q.lock().map(|q| q.waiting.iter().cloned().collect()).unwrap_or_default(),
            diag: c.diag_view(&shared),
            lib_len: c.library.len(),
            scanning: c.scanning,
            mixing: c.mixing.is_some(),
            mashup: c.mashup,
            rehearse: (c.rehearse_busy.load(std::sync::atomic::Ordering::Relaxed), Some(shared.rehearse.load(std::sync::atomic::Ordering::Relaxed)).filter(|x| *x != u32::MAX)),
            script: c.script_file(),
            keys: c.keys.as_ref().map(|k| (k.deck, k.track.clone(), k.rec.as_ref().map(|r| (r.take.bars, r.take.notes())), k.harm)),
            forks: std::array::from_fn(|d| c.forks[d].clone().filter(|(k, p)| c.decks[*k].as_ref().is_some_and(|f| f.path() == p.as_path()))),
            varies: std::array::from_fn(|d| c.varies[d].is_some()),
            montee: c.montee.is_some(),
            style: c.style.as_ref().map(|p| {
                let total = p.total().max(1);
                let top: Vec<String> = p.kinds.iter().take(4).map(|(k, n, b)| format!("{k} {} % ({b} m)", n * 100 / total)).collect();
                (format!("{} transitions apprises sur {} soirée(s) : {}", p.total(), p.scripts, top.join(" · ")), p.on)
            }),
            loop_size: c.loop_size,
            code,
            code_file,
            ed_playing: self.editor.as_ref().and_then(|e| c.decks[e.deck].as_ref()).and_then(|f| f.passing.as_ref().map(|p| p.src.clone()).or_else(|| f.history.get(f.cursor).map(|v| v.src.clone()))),
            requests: c.crowd.as_ref().map(|srv| {
                let reqs = srv
                    .board
                    .lock()
                    .map(|b| {
                        b.ranked()
                            .into_iter()
                            .map(|r| ReqSnap {
                                id: r.id,
                                text: r.text.clone(),
                                votes: r.votes,
                                at: r.at.clone(),
                                played: r.played,
                                found: r.found.as_ref().map(|p| p.file_stem().unwrap_or_default().to_string_lossy().into_owned()),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                (srv.url(), reqs)
            }),
            pads: c.pads.iter().map(|p| p.as_ref().map(|s| (s.label(), s.bars() > 0.0))).collect(),
            pads_on: shared.pads_on.load(std::sync::atomic::Ordering::Relaxed),
            pad_vol: c.pad_vol,
            mfx: c.mfx,
            snaps: {
                let now = (self.tab == Tab::Fx).then(|| c.snapshot());
                std::array::from_fn(|i| match &c.snaps[i] {
                    None => 0,
                    Some(s) if now.as_ref() == Some(s) => 2,
                    Some(_) => 1,
                })
            },
            snap_fade: c.snap_fade.as_ref().map(|f| (f.n, f.t as f32)),
            locks: c.track_locks.clone(),
            macros: if self.tab == Tab::Fx { c.macros.iter().map(|m| (m.name.clone(), m.value, m.text())).collect() } else { Vec::new() },
            scene: c.scene.clone(),
            queue: if self.tab == Tab::Queue {
                c.queue
                    .iter()
                    .map(|p| {
                        let e = c.library.iter().find(|e| e.path == *p);
                        QueueRow {
                            path: p.clone(),
                            name: e.map(|e| e.name.clone()).unwrap_or_else(|| p.file_stem().unwrap_or_default().to_string_lossy().into_owned()),
                            bpm: e.and_then(|e| e.bpm()),
                            key: e.and_then(|e| e.key().map(str::to_string)),
                            energy: e.map_or(0, |e| e.energy_level()),
                            missing: e.is_none() && !p.is_file(),
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            },
            queue_len: c.queue.len(),
            queue_auto: c.queue_auto,
            plan: c.plan.as_ref().zip(c.plan_status(&shared)).map(|(p, status)| PlanSnap {
                curve: p.curve,
                items: p.items.iter().map(|i| (i.at, i.len, i.want, i.energy)).collect(),
                status,
            }),
            pilot_rules: c.pilot_rules.describe(),
            pilot: c.pilot.as_ref().map(|p| PilotSnap {
                style: p.style,
                fx: p.fx,
                next: p.next.as_ref().map(|n| (n.name.clone(), n.deck, n.why.clone())),
                transition: p.next.as_ref().and_then(|n| {
                    let (t, start) = (n.plan.as_ref()?, n.start?);
                    let wait = (start - shared.pos_now() * 4.0) * 60.0 / shared.bpm().max(1.0) as f64;
                    Some((t.kind.to_string(), t.bars, wait, t.why.clone()))
                }),
                log: p.log.iter().cloned().collect(),
            }),
            achats: c.achats.wanted().into_iter().cloned().collect(),
            coach: c.coach_last.as_ref().filter(|(_, _, at)| at.elapsed() < Duration::from_secs(30)).map(|(t, s, _)| (t.clone(), *s)),
            inbox: c.inbox_dir.clone(),
            imported: c.imported.iter().rev().cloned().collect(),
            screen: c.screen,
            now_playing: c.mix_target(&shared).map(|(d, _)| {
                let name = match (&c.media[d], &c.decks[d]) {
                    (Some(m), _) => m.name.clone(),
                    (None, Some(f)) => f.file_name.trim_end_matches(".dj").to_string(),
                    _ => String::new(),
                };
                (d, name)
            })
            .or_else(|| {
                // Un set .dj qui tourne (pas de morceau) : son nom.
                let on = shared.running.load(std::sync::atomic::Ordering::Relaxed);
                (0..DECKS).find(|&d| on && c.decks[d].is_some() && c.media[d].is_none()).map(|d| (d, c.decks[d].as_ref().map_or(String::new(), |f| f.file_name.trim_end_matches(".dj").to_string())))
            }),
            next_up: c.queue.first().map(|p| p.file_stem().unwrap_or_default().to_string_lossy().into_owned()),
            spotify: self.spot_ok.0,
            set: Settings {
                music: c.music_root.clone(),
                out_name: c.out_name.clone(),
                cue_name: c.cue_name.clone(),
                cue_mix: c.cue_mix,
                cue_vol: c.cue_vol,
                cue_split: c.cue_split,
                autogain: c.autogain,
                autocue: c.autocue,
                quantize: c.quantize,
                mix_bars: c.mix_bars,
                jump_size: c.jump_size,
                now: c.now.is_some(),
                map: c.map_path.clone(),
                profiles: c.profiles.clone(),
                profile: c.profile_active(),
                automix: c.automix.is_some(),
            },
        };
        // Bibliothèque : recalculée quand la recherche change, sinon toutes les 2 s.
        let key = (
            self.query.clone(),
            self.sort,
            c.library.len(),
            c.crates.len(),
        );
        if key != self.rows_key || self.rows_at.elapsed() > Duration::from_secs(2) {
            let hits = c.browse(&self.query, self.sort, &shared);
            let target = (self.sort == Sort::Suggest)
                .then(|| c.mix_target(&shared).map(|(_, t)| t))
                .flatten();
            self.rows = hits
                .iter()
                .map(|&i| {
                    let e = &c.library[i];
                    Row {
                        path: e.path.clone(),
                        name: e.name.clone(),
                        folder: e.folder.clone(),
                        bpm: e.bpm(),
                        key: e.key().map(str::to_string),
                        secs: e.meta.as_ref().and_then(|m| m.secs),
                        played: c.tracklist.contains(&e.path),
                        loaded: c.media.iter().flatten().any(|m| m.path == e.path),
                        score: target.as_ref().and_then(|t| crate::library::score(e, t)),
                        note: e.note,
                        auto: e.meta.as_ref().and_then(|m| m.energy).map_or(0, |x| x.round().clamp(1.0, 5.0) as u8),
                        vibe: e.meta.as_ref().and_then(|m| Some(format!("{:.1} · {} · {}", m.energy?, m.mood.as_deref().unwrap_or("?"), m.style.as_deref().unwrap_or("?")))).unwrap_or_default(),
                        tags: e.tags.clone(),
                        label: e.file.as_ref().and_then(crate::library::FileTags::label),
                        file: e.file.as_ref().map(crate::library::FileTags::describe).unwrap_or_default(),
                    }
                })
                .collect();
            self.rows_key = key;
            self.rows_at = Instant::now();
        }
        snap
    }

    fn apply(&mut self, acts: Acts, ctx: &egui::Context) {
        if !acts.ops.is_empty() {
            let mut c = self.ctl.lock().unwrap();
            for f in acts.ops {
                f(&mut c, &self.shared);
            }
        }
        for line in acts.lines {
            if exec(&line, &self.ctl, &self.tx, &self.shared) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

/// Taille de la fenêtre au premier lancement, et taille minimale (en points).
const WIN_SIZE: [f32; 2] = [1480.0, 940.0];
const WIN_MIN: [f32; 2] = [1180.0, 720.0];

/// La taille retrouvée au lancement est-elle inutilisable ? Une fenêtre fermée pendant qu'elle
/// était réduite est enregistrée en 0 × 0, et se rouvrirait grande comme un timbre.
fn window_too_small(size: Vec2) -> bool {
    size.x < WIN_MIN[0] - 1.0 || size.y < WIN_MIN[1] - 1.0
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Une seule fois, dès que la fenêtre est affichée : une taille enregistrée inutilisable
        // est remplacée par celle du premier lancement.
        if !self.size_checked {
            let (rect, minimized) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().minimized.unwrap_or(false)));
            if let Some(r) = rect.filter(|_| !minimized) {
                self.size_checked = true;
                if window_too_small(r.size()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(WIN_SIZE.into()));
                }
            }
        }
        self.pump();
        let snap = self.snapshot();
        let mut acts = Acts::default();
        self.keys_harm = snap.keys.as_ref().map(|k| k.3);
        self.keys(&ctx, &snap, &mut acts);
        if self.piano_open {
            self.piano_window(&ctx, &snap, &mut acts);
        }
        self.flush_code(&mut acts, false);
        // Pilote : les decks qu'il fait jouer ou prépare (C, D) s'affichent à la place d'un deck inactif.
        if let Some(p) = &snap.pilot {
            let busy = |d: usize| snap.decks[d].view.playing || p.next.as_ref().is_some_and(|n| n.1 == d);
            for (a, b) in [(0usize, 2usize), (1, 3)] {
                let shown = if a == 0 { self.left } else { self.right };
                let other = if shown == a { b } else { a };
                if busy(other) && !busy(shown) {
                    if a == 0 {
                        self.left = other;
                    } else {
                        self.right = other;
                    }
                }
            }
        }
        let bar = egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(12, 6));
        egui::Panel::top("barre")
            .exact_size(46.0)
            .frame(bar)
            .show(ui, |ui| self.top_bar(ui, &snap, &mut acts));
        // L'espace de travail décide des panneaux et de leur taille.
        let lay = self.layout;
        egui::Panel::bottom("console")
            .exact_size(lay.console)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ui, |ui| self.console(ui, &mut acts));
        if lay.library != LibSize::Hidden {
            // Les decks gardent toujours de la place (barre 46, console, formes d'onde 168).
            let max = (ctx.content_rect().height() - 46.0 - lay.console - if lay.waves { 168.0 } else { 0.0 } - 220.0).max(110.0);
            // Chaque espace « en grand » retient sa propre hauteur.
            let (id, size) = match lay.library {
                LibSize::Big => (format!("bibliotheque-{}", self.layout_name.as_deref().unwrap_or(self.ws.key())), max),
                _ => ("bibliotheque".to_string(), 190.0),
            };
            egui::Panel::bottom(id)
                .resizable(true)
                .default_size(size)
                .min_size(110.0)
                .max_size(max)
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::symmetric(8, 4)),
                )
                .show(ui, |ui| {
                    // « En grand » : le panneau garde sa hauteur même si son contenu est court.
                    if lay.library == LibSize::Big {
                        ui.set_min_height(ui.available_height());
                    }
                    self.library(ui, &snap, &mut acts)
                });
        }
        if lay.waves {
            egui::Panel::top("ondes")
                .exact_size(168.0)
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::symmetric(8, 6)),
                )
                .show(ui, |ui| self.waves(ui, &snap, &mut acts));
        }
        // L'éditeur ancré se pose avant le centre (à droite), ou le remplace.
        if lay.editor == Dock::Side {
            self.editor_window(ui, &snap, &mut acts, Dock::Side);
        }
        if !(lay.editor == Dock::Center && self.editor_window(ui, &snap, &mut acts, Dock::Center)) {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(BG)
                        .inner_margin(egui::Margin::symmetric(8, 4)),
                )
                .show(ui, |ui| if lay.decks { self.decks_and_mixer(ui, &snap, &mut acts) } else { self.code_home(ui, &snap) });
        }
        if self.help {
            self.help_window(&ctx);
        }
        if self.settings {
            self.settings_window(&ctx, &snap, &mut acts);
        }
        if self.diag_open {
            self.diag_window(&ctx, &snap);
        }
        if self.layout_open {
            self.layout_window(&ctx, &snap);
        }
        if lay.editor == Dock::Float {
            self.editor_window(ui, &snap, &mut acts, Dock::Float);
        }
        if self.plan_open {
            self.plan_window(&ctx, &snap, &mut acts);
        }
        if snap.screen {
            self.screen_viewport(&ctx, &snap, &mut acts);
        }
        self.alerts_banner(&ctx);
        // Sampler : fin de l'enregistrement prévue (ou le pad a reçu son son).
        if self.sampling.is_some_and(|(_, end)| Instant::now() > end) {
            self.sampling = None;
        }
        // Pad d'accord relâché.
        if let Some((d, i)) = self.chording
            && !ctx.input(|inp| inp.pointer.any_down())
        {
            self.chording = None;
            acts.op(move |c, sh| c.keys_chord(d, i, false, sh));
        }
        // Roll relâché (bouton lâché n'importe où).
        if let Some(d) = self.rolling
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.rolling = None;
            acts.op(move |c, sh| c.roll(d, 0.0, sh));
        }
        if let Some(d) = self.freezing
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.freezing = None;
            acts.op(move |c, sh| c.freeze(d, Some(false), sh));
        }
        if let Some(d) = self.reversing
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.reversing = None;
            acts.op(move |c, sh| c.reverse(d, Some(false), sh));
        }
        self.apply(acts, &ctx);
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(PREFS, self.prefs());
    }
}

// ─── Clavier ────────────────────────────────────────────────────────────────

// ─── Diagnostic audio ───────────────────────────────────────────────────────

// ─── Réglages ───────────────────────────────────────────────────────────────

// ─── Spotify, demandes du public, sampler ──────────────────────────────────
