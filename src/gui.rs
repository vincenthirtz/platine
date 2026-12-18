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
}

/// Où se tient l'éditeur de code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dock {
    /// Fenêtre flottante.
    Float,
    /// Panneau à droite des decks.
    Side,
    /// À la place des decks.
    Center,
}

/// Place de la bibliothèque (et de ses onglets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LibSize {
    Hidden,
    Normal,
    /// Toute la hauteur, sauf ce que gardent les decks.
    Big,
}

/// Ce que montre la fenêtre dans un espace de travail.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    waves: bool,
    decks: bool,
    library: LibSize,
    editor: Dock,
    /// Hauteur de la console de commandes (journal + saisie).
    console: f32,
}

/// Espace de travail : la même Platine, rangée pour ce qu'on est en train de faire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Workspace {
    /// Mixer : ondes, decks, console de mixage, bibliothèque.
    #[default]
    Performance,
    /// Coder : l'éditeur prend la place des decks, le journal s'agrandit.
    Code,
    /// Les deux : decks et mixage, l'éditeur ancré à droite.
    Hybrid,
    /// Préparer : la bibliothèque en grand (notes, tags, listes), les decks pour caler.
    Prep,
    /// Relire : la timeline du mix en grand, le diagnostic audio ouvert.
    Analyse,
}

impl Workspace {
    const ALL: [Workspace; 5] = [Workspace::Performance, Workspace::Code, Workspace::Hybrid, Workspace::Prep, Workspace::Analyse];

    fn key(self) -> &'static str {
        match self {
            Workspace::Performance => "performance",
            Workspace::Code => "code",
            Workspace::Hybrid => "hybride",
            Workspace::Prep => "preparation",
            Workspace::Analyse => "analyse",
        }
    }
    fn from_key(s: &str) -> Workspace {
        Workspace::ALL.into_iter().find(|w| w.key() == s).unwrap_or_default()
    }
    fn label(self) -> &'static str {
        match self {
            Workspace::Performance => "PERFORMANCE DJ",
            Workspace::Code => "LIVE CODING",
            Workspace::Hybrid => "HYBRIDE",
            Workspace::Prep => "PRÉPARATION",
            Workspace::Analyse => "ANALYSE",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Workspace::Performance => "Mixer : ondes, decks, console de mixage, bibliothèque",
            Workspace::Code => "Coder : l'éditeur à la place des decks, le journal en grand",
            Workspace::Hybrid => "Mixer et coder : les decks, et l'éditeur ancré à droite",
            Workspace::Prep => "Préparer : la bibliothèque en grand (notes, tags, listes), les decks pour caler",
            Workspace::Analyse => "Relire : la timeline du mix en grand, le diagnostic audio ouvert",
        }
    }
    fn layout(self) -> Layout {
        let base = Layout { waves: true, decks: true, library: LibSize::Normal, editor: Dock::Float, console: 104.0 };
        match self {
            Workspace::Performance => base,
            Workspace::Code => Layout { waves: false, decks: false, library: LibSize::Hidden, editor: Dock::Center, console: 190.0 },
            Workspace::Hybrid => Layout { editor: Dock::Side, ..base },
            Workspace::Prep => Layout { library: LibSize::Big, ..base },
            Workspace::Analyse => Layout { waves: false, library: LibSize::Big, ..base },
        }
    }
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
    /// Reverse tenu (deck), relâché quand le bouton l'est ; et Alt+V tenu.
    reversing: Option<usize>,
    rev_key: bool,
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
    client_id: String,
    music_edit: String,
    /// Sampler qui enregistre : (pad 0 … 7, fin prévue).
    sampling: Option<(usize, Instant)>,
    /// Alt+R tenu : roll en cours depuis le clavier.
    roll_key: bool,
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
        Gui {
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
            rev_key: false,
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
            client_id: String::new(),
            music_edit: String::new(),
            sampling: None,
            roll_key: false,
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
            code_first: [None; DECKS],
            code_rest: Default::default(),
            code_nudge: None,
            code_edit: None,
            code_wheel: 0.0,
            code_solo: None,
            capture_bars: 4,
            edits: Default::default(),
            steps_src: Default::default(),
            plan_open: false,
            plan_minutes: 120.0,
            plan_curve: crate::plan::Curve::Plateau,
            plan_list: None,
            screen_style: 0,
            screen_text: true,
            screen_lv: [0.0; 3],
            screen_hist: VecDeque::new(),
        }
    }

    /// Préférences de la fenêtre, en texte (`clé=valeur` par ligne).
    fn prefs(&self) -> String {
        let pads: Vec<&str> = self.pads.iter().map(|m| m.key()).collect();
        format!(
            "left={}\nright={}\nzoom={}\nbands3={}\nvinyl={}\ntab={}\npads={}\ntrbars={}\nespace={}\n",
            self.left,
            self.right,
            self.zoom,
            self.bands3,
            self.vinyl,
            self.tab.key(),
            pads.join(","),
            self.tr_bars,
            self.ws.key()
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
                "vinyl" => self.vinyl = v != "false",
                "tab" => self.tab = Tab::from_key(v),
                "espace" => self.ws = Workspace::from_key(v),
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
            code: if c.screen || self.code_live.iter().any(|x| *x) {
                (0..DECKS)
                    .filter_map(|d| {
                        let f = c.decks[d].as_ref()?;
                        let v = f.history.get(f.cursor)?;
                        let prev = f.cursor.checked_sub(1).and_then(|i| f.history.get(i)).map(|p| p.src.as_str());
                        let tracks: Vec<_> = f.tracks.iter().map(|t| (t.name.clone(), t.slot, c.mutes.contains(&t.name), t.track.clone())).collect();
                        Some(crate::vj::code_deck(d, &f.file_name, &v.src, prev, v.at.elapsed().as_secs_f32(), &tracks, f.error.clone()))
                    })
                    .collect()
            } else {
                Vec::new()
            },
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
        let lay = self.ws.layout();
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
                LibSize::Big => (format!("bibliotheque-{}", self.ws.key()), max),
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

/// Aide des raccourcis de la fenêtre (F1).
const KEYS_HELP: [(&str, &str); 27] = [
    ("Espace", "lecture / pause du deck actif"),
    ("1 … 8", "hot cues du deck actif (touches du haut du clavier, AZERTY ou QWERTY)"),
    ("Alt+← / Alt+→", "change de deck actif (cadre lumineux) ; un clic sur un deck aussi"),
    ("Alt+P / Alt+C", "lecture / CUE"),
    ("Alt+S / Alt+K", "SYNC / KEYLOCK"),
    ("Alt+T", "KEY SYNC : s'accorde au morceau qui joue"),
    ("Alt+L · Alt+, · Alt+.", "boucle (taille réglée) · ÷2 · ×2"),
    ("Alt+R (tenu)", "roll, retour en place au lâcher"),
    ("Alt+V (tenu)", "reverse (censor) : le morceau à l'envers, retour en place au lâcher"),
    ("Alt+↑ / Alt+↓", "saut en avant / en arrière (jumpsize)"),
    ("Alt+G", "SLIP"),
    ("Alt+E / Alt+O", "écho / echo out"),
    ("Alt+B / Alt+W", "brake / spinback"),
    ("Alt+F", "effet : gate → flanger → rien"),
    ("Alt+M", "MIX : transition vers le deck actif"),
    ("Alt+H", "pré-écoute du deck actif au casque"),
    ("Maj+F1 … F8", "hot cues du deck actif"),
    ("Ctrl+F1 … F8", "pads du sampler"),
    ("Ctrl+Maj+F1 … F8", "sampler : enregistre 4 mesures dans le pad"),
    ("Ctrl+1 … 5", "effets du master : écho, reverb, phaser, flanger, filtre"),
    ("Alt+1 … 5", "espace de travail : performance DJ, live coding, hybride, préparation, analyse"),
    ("← / →  ·  Échap", "filtre master  ·  filtre au neutre"),
    ("PgPréc / PgSuiv", "crossfader vers A / vers B ; Début / Fin : tout A / tout B"),
    ("F3", "tap tempo"),
    ("F6 F7 F8", "kill basses / médiums / aigus du master"),
    ("F9 / F10", "nudge -5 / +5 ms"),
    ("F1 · F5", "cette aide · relire le set .dj"),
];

impl Gui {
    /// Raccourcis : ceux du mode terminal (Alt+lettre, Maj/Ctrl+F1…F8), plus Espace, 1…8 et les flèches
    /// quand aucun champ de texte n'a la main.
    fn keys(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        use egui::Key;
        let typing = ctx.egui_wants_keyboard_input();
        let events = ctx.input(|i| i.events.clone());
        let d = self.focus;
        for ev in events {
            let egui::Event::Key { key, physical_key, pressed, repeat, modifiers: m } = ev else {
                continue;
            };
            // Clavier virtuel ouvert : les lettres jouent des notes (jamais pendant qu'on tape).
            if self.piano_open && self.piano_kbd && !typing && !m.alt && !m.ctrl && !m.command && self.piano_event(physical_key.unwrap_or(key), pressed, repeat, acts) {
                continue;
            }
            if !pressed {
                if key == Key::R && self.roll_key {
                    self.roll_key = false;
                    acts.op(move |c, sh| c.roll(d, 0.0, sh));
                }
                if key == Key::V && self.rev_key {
                    self.rev_key = false;
                    acts.op(move |c, sh| c.reverse(d, Some(false), sh));
                }
                continue;
            }
            // AltGr (Ctrl+Alt) sert à taper des caractères : jamais un raccourci.
            let alt = m.alt && !m.ctrl;
            if let Some(n) = fkey(key) {
                match n {
                    1..=8 if m.ctrl && m.shift => self.start_sample(n, 4.0, s.bpm, acts),
                    1..=8 if m.shift => acts.op(move |c, sh| c.hot(d, n, sh)),
                    1..=8 if m.ctrl => acts.op(move |c, _| c.pad(n)),
                    1 => self.help = !self.help,
                    3 => acts.op(|c, sh| c.tap(sh)),
                    5 => acts.cmd("reload"),
                    6..=8 => acts.op(move |c, _| c.toggle_kill(n - 6)),
                    9 => acts.op(|c, sh| c.nudge(-5.0, sh)),
                    10 => acts.op(|c, sh| c.nudge(5.0, sh)),
                    _ => {}
                }
                continue;
            }
            match key {
                Key::ArrowLeft | Key::ArrowRight if alt => {
                    let n = if key == Key::ArrowLeft { (d + DECKS - 1) % DECKS } else { (d + 1) % DECKS };
                    self.set_focus(n);
                }
                Key::ArrowUp | Key::ArrowDown if alt => {
                    let up = key == Key::ArrowUp;
                    acts.op(move |c, sh| {
                        let size = c.jump_size;
                        c.jump(d, if up { size } else { -size }, sh);
                    });
                }
                Key::PageUp | Key::PageDown => {
                    let x = ((s.xf + if key == Key::PageUp { -0.1 } else { 0.1 }) * 10.0).round() / 10.0;
                    acts.op(move |c, _| c.set_xf(x.clamp(0.0, 1.0), 0.0));
                }
                _ if alt => {
                    if repeat && key != Key::R {
                        continue;
                    }
                    match key {
                        Key::P => acts.op(move |c, sh| c.play_deck(d, sh)),
                        Key::C => acts.op(move |c, sh| c.cue_point(d, sh)),
                        Key::S => acts.op(move |c, sh| c.toggle_sync(d, None, sh)),
                        Key::K => acts.op(move |c, _| c.set_keylock(d, None)),
                        Key::T => acts.op(move |c, sh| c.key_match(d, sh)),
                        Key::L => acts.op(move |c, sh| {
                            let beats = c.loop_size;
                            c.toggle_loop(d, beats, sh);
                        }),
                        Key::Comma => acts.op(move |c, sh| c.scale_loop(d, 0.5, sh)),
                        Key::Period => acts.op(move |c, sh| c.scale_loop(d, 2.0, sh)),
                        Key::G => acts.op(move |c, _| c.set_slip(d, None)),
                        Key::E => acts.op(move |c, _| c.toggle_echo(d)),
                        Key::O => acts.op(move |c, sh| c.echo_out(d, sh)),
                        Key::B => acts.op(move |c, sh| c.brake(d, 2.0, sh)),
                        Key::W => acts.op(move |c, sh| c.spinback(d, 1.0, sh)),
                        Key::F => acts.op(move |c, _| c.cycle_fx(d)),
                        Key::M => acts.op(move |c, sh| mix_into(c, d, sh)),
                        Key::H => {
                            let letter = deck_letter(d).to_ascii_lowercase().to_string();
                            acts.op(move |c, _| c.cue(&letter));
                        }
                        Key::V if !self.rev_key => {
                            self.rev_key = true;
                            acts.op(move |c, sh| c.reverse(d, Some(true), sh));
                        }
                        Key::R if !self.roll_key => {
                            self.roll_key = true;
                            acts.op(move |c, sh| {
                                let b = c.roll_size;
                                c.roll(d, b, sh);
                            });
                        }
                        _ => {}
                    }
                }
                // Alt+1 … 5 : espaces de travail.
                _ if alt && !m.shift && !repeat && physical_key.and_then(digit).is_some_and(|n| n <= 5) => {
                    let n = physical_key.and_then(digit).unwrap_or(1);
                    self.set_workspace(Workspace::ALL[n - 1], s);
                }
                // Ctrl+1 … 5 : effets du rack du master.
                _ if m.ctrl && !m.alt && !repeat && physical_key.and_then(digit).is_some_and(|n| n <= 5) => {
                    let slot = physical_key.and_then(digit).unwrap_or(1) - 1;
                    let on = !s.mfx[slot].0;
                    acts.op(move |c, _| c.set_mfx(slot, Some(on), None, None, true));
                }
                // Le reste : seulement quand on ne tape pas une commande ou une recherche.
                _ if typing || m.ctrl || m.alt || repeat => {}
                Key::Space => acts.op(move |c, sh| c.play_deck(d, sh)),
                Key::ArrowLeft | Key::ArrowRight => {
                    let step = if key == Key::ArrowLeft { -0.05 } else { 0.05 };
                    acts.op(move |c, _| {
                        let f = ((c.filter + step) * 20.0).round() / 20.0;
                        c.set_filter(f.clamp(-1.0, 1.0));
                    });
                }
                Key::Escape => acts.op(|c, _| c.set_filter(0.0)),
                Key::Home => acts.op(|c, _| c.set_xf(0.0, 0.0)),
                Key::End => acts.op(|c, _| c.set_xf(1.0, 0.0)),
                _ => {
                    if let Some(n) = physical_key.and_then(digit) {
                        acts.op(move |c, sh| c.hot(d, n, sh));
                    }
                }
            }
        }
    }

    /// Deck actif ; s'il n'est pas affiché, il prend la place de son voisin (A/C à gauche, B/D à droite).
    fn set_focus(&mut self, d: usize) {
        self.focus = d;
        if d.is_multiple_of(2) {
            self.left = d;
        } else {
            self.right = d;
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.help;
        egui::Window::new("Raccourcis clavier")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(260.0, 260.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Deck actif : {} — un clic sur un deck le rend actif.", deck_letter(self.focus))).color(DECK[self.focus]));
                ui.add_space(4.0);
                egui::Grid::new("raccourcis").striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
                    for (k, what) in KEYS_HELP {
                        ui.label(RichText::new(k).monospace().strong());
                        ui.label(what);
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Les raccourcis Alt et F marchent même pendant la saisie d'une commande.").small().color(DIM));
            });
        self.help = open;
    }
}

// ─── Diagnostic audio ───────────────────────────────────────────────────────

impl Gui {
    /// Bandeau d'erreurs : les lignes « ✗ » du journal, quelques secondes sous la barre du haut.
    /// Un clic sur × le ferme ; la souris dessus le retient.
    fn alerts_banner(&mut self, ctx: &egui::Context) {
        if self.alerts.is_empty() {
            return;
        }
        let now = Instant::now();
        let (mut close, mut hold) = (None, None);
        egui::Area::new(egui::Id::unique("bandeau d'erreurs")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, [0.0, 76.0]).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                for (i, a) in self.alerts.iter().enumerate() {
                    let r = ui
                        .scope(|ui| {
                            ui.set_opacity(a.opacity(now));
                            egui::Frame::new()
                                .fill(Color32::from_rgb(64, 20, 24))
                                .stroke(Stroke::new(1.5, RED))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(14, 8))
                                .show(ui, |ui| {
                                    ui.set_max_width(760.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("✗").size(16.0).strong().color(RED));
                                        ui.add(egui::Label::new(RichText::new(&a.text).size(14.0).color(TEXT)).wrap());
                                        if a.count > 1 {
                                            ui.label(RichText::new(format!("×{}", a.count)).small().color(ORANGE)).on_hover_text("La même erreur, revenue plusieurs fois");
                                        }
                                        if ui.small_button("×").on_hover_text("Fermer (l'erreur reste dans le journal)").clicked() {
                                            close = Some(i);
                                        }
                                    });
                                });
                        })
                        .response;
                    if r.contains_pointer() {
                        hold = Some(i);
                    }
                }
                if self.alerts.more() > 0 {
                    ui.label(RichText::new(format!("+ {} autre(s) erreur(s) dans le journal", self.alerts.more())).small().color(RED));
                }
            });
        });
        if let Some(i) = hold {
            self.alerts.hold(i, now);
        }
        if let Some(i) = close {
            self.alerts.close(i);
        }
    }

    fn diag_window(&mut self, ctx: &egui::Context, s: &Snap) {
        let v = &s.diag;
        let mut open = self.diag_open;
        egui::Window::new("Diagnostic audio")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(240.0, 220.0))
            .show(ctx, |ui| {
                section(ui, "Chaîne audio");
                egui::Grid::new("diag_chaine").spacing([18.0, 3.0]).show(ui, |ui| {
                    let row = |ui: &mut Ui, k: &str, val: String| {
                        ui.label(RichText::new(k).color(DIM));
                        ui.label(RichText::new(val).monospace());
                        ui.end_row();
                    };
                    row(ui, "Sortie", if v.out.is_empty() { "?".into() } else { v.out.clone() });
                    row(ui, "Casque", v.cue.clone().unwrap_or_else(|| "aucun".into()));
                    row(ui, "Entrée", v.input_deck.map_or("aucune".into(), |d| format!("sur le deck {}", deck_letter(d))));
                    row(ui, "Fréquence", format!("{} Hz", v.sr));
                    row(ui, "Tampon", format!("{} échantillons · {:.1} ms", v.block, v.buffer_ms()));
                    row(ui, "Latence", v.latency_text());
                    if let Some(t) = v.input_text() {
                        row(ui, "Latence d'entrée", t);
                    }
                    row(
                        ui,
                        "Synchro",
                        match (v.link, v.external) {
                            (_, true) => "horloge MIDI externe".into(),
                            (Some(n), _) => format!("Ableton Link · {n} autre(s)"),
                            _ => "interne".into(),
                        },
                    );
                    row(ui, "Transport", if v.running { "en marche".into() } else { "arrêté".into() });
                });
                ui.label(RichText::new("La latence est celle que la carte son annonce (tampon en attente + délai du périphérique) ; ce qui vient après elle reste invisible.").small().color(DIM));
                section(ui, "Charge");
                let (last, peak) = self.cpu_show;
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(peak.min(1.0)).desired_width(220.0).text(format!("{:.0} % (crête), {:.0} % maintenant", peak * 100.0, last * 100.0)));
                });
                ui.label(format!("{} voix · limiteur {}", v.voices, if self.limiter > 0.5 { format!("-{:.1} dB", self.limiter) } else { "au repos".into() }));
                section(ui, "Incidents");
                egui::Grid::new("diag_incidents").striped(true).spacing([18.0, 3.0]).show(ui, |ui| {
                    ui.label(RichText::new("").small());
                    ui.label(RichText::new("depuis le lancement").small().color(DIM));
                    ui.label(RichText::new("depuis la remise à zéro").small().color(DIM));
                    ui.end_row();
                    for (d, n) in crate::engine::Diag::ALL.iter().zip(v.counts) {
                        let new = n.saturating_sub(self.diag_base[*d as usize]);
                        ui.label(d.label());
                        ui.label(RichText::new(n.to_string()).monospace().color(if n > 0 { ORANGE } else { DIM }));
                        ui.label(RichText::new(new.to_string()).monospace().color(if new > 0 { RED } else { DIM }));
                        ui.end_row();
                    }
                });
                if let Some(a) = v.advice(&self.diag_base) {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("→ {a}")).color(ORANGE));
                } else if v.counts.iter().zip(self.diag_base).all(|(n, b)| *n <= b) {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Aucun incident depuis la remise à zéro ✓").color(GREEN));
                }
                ui.add_space(4.0);
                if ui.button("Remettre à zéro").on_hover_text("Compter les incidents à partir de maintenant (les totaux restent)").clicked() {
                    self.diag_base = v.counts;
                    self.cpu_show.1 = 0.0;
                }
            });
        self.diag_open = open;
    }
}

// ─── Réglages ───────────────────────────────────────────────────────────────

impl Gui {
    fn settings_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let set = &s.set;
        let mut open = self.settings;
        egui::Window::new("Réglages")
            .open(&mut open)
            .collapsible(false)
            .default_width(520.0)
            .default_pos(ctx.content_rect().center() - Vec2::new(260.0, 300.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 160.0).show(ui, |ui| {
                    section(ui, "Musique");
                    let shown = set.music.as_ref().map(|p| p.display().to_string().trim_start_matches(r"\\?\").to_string());
                    ui.label(RichText::new(shown.unwrap_or_else(|| "aucun dossier choisi".into())).monospace());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.music_edit).hint_text("D:\\mix").desired_width(300.0));
                        if ui.add_enabled(!self.music_edit.trim().is_empty(), egui::Button::new("Changer de dossier")).clicked() {
                            acts.cmd(format!("music {}", self.music_edit.trim()));
                            self.music_edit.clear();
                        }
                    });
                    ui.label(RichText::new("Gardé pour les prochaines fois ; la bibliothèque est relue aussitôt.").small().color(DIM));

                    section(ui, "Sortie audio");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("salle : {}", set.out_name)).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("⟳ actualiser").on_hover_text("Relire la liste (après avoir branché une carte son)").clicked() {
                                self.devices = None;
                            }
                        });
                    });
                    ui.label(format!("casque : {}", set.cue_name.as_deref().unwrap_or("aucun")));
                    let devices = self.devices.get_or_insert_with(crate::live::output_names);
                    egui::Grid::new("sorties").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                        for (name, default) in devices.iter() {
                            let main = *name == set.out_name;
                            let cue = set.cue_name.as_deref() == Some(name.as_str());
                            let shown = if *default { format!("{name}  (par défaut)") } else { name.clone() };
                            ui.label(RichText::new(shown).monospace());
                            if ui.add(pill("salle", main, ORANGE)).on_hover_text("Envoyer le master ici").clicked() && !main {
                                acts.cmd(format!("sortie {name}"));
                            }
                            if ui.add(pill("casque", cue, TEAL)).on_hover_text("Pré-écoute ici").clicked() && !cue {
                                acts.cmd(format!("casque {name}"));
                            }
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(set.cue_name.is_some(), egui::Button::new("Pas de casque")).clicked() {
                            acts.cmd("casque off");
                        }
                        if ui.button("Sortie par défaut de Windows").clicked() {
                            acts.cmd("sortie défaut");
                        }
                    });
                    ui.label(RichText::new("Change à chaud (la musique continue) et c'est retenu pour les prochains lancements.").small().color(DIM));

                    section(ui, "Casque (pré-écoute)");
                    match &set.cue_name {
                        Some(name) => {
                            ui.label(format!("sortie casque : {name}"));
                            let mut mix = set.cue_mix;
                            if ui.add(egui::Slider::new(&mut mix, 0.0..=1.0).text("dosage (0 : pré-écoute, 1 : master)")).changed() {
                                acts.op(move |c, _| c.set_cue_mix(Some(mix), false, true));
                            }
                            let mut vol = set.cue_vol;
                            if ui.add(egui::Slider::new(&mut vol, 0.0..=1.5).text("volume du casque")).changed() {
                                acts.op(move |c, _| c.set_cue_vol(vol, true));
                            }
                            let mut split = set.cue_split;
                            if ui.checkbox(&mut split, "split : pré-écoute à gauche, master à droite").changed() {
                                acts.op(move |c, _| c.set_cue_mix(None, split, true));
                            }
                        }
                        None => {
                            ui.label(RichText::new("Pas de casque : choisis-en un ci-dessus (bouton « casque »).").color(DIM));
                        }
                    }

                    section(ui, "Mix");
                    let mut v = set.autogain;
                    if ui.checkbox(&mut v, "gain automatique : tous les morceaux au même niveau").changed() {
                        acts.cmd(format!("autogain {}", on_off(v)));
                    }
                    let mut v = set.autocue;
                    if ui.checkbox(&mut v, "cues automatiques au chargement (un par section)").changed() {
                        acts.cmd(format!("autocue {}", on_off(v)));
                    }
                    let mut v = set.quantize;
                    if ui.checkbox(&mut v, "quantize : cues posés sur le temps le plus proche").changed() {
                        acts.cmd(format!("quantize {}", on_off(v)));
                    }
                    let mut v = set.automix;
                    if ui.checkbox(&mut v, "automix : enchaîne seul (suggestions) pendant une pause").changed() {
                        acts.cmd(format!("automix {}", on_off(v)));
                    }
                    ui.horizontal(|ui| {
                        ui.label("transition MIX :");
                        for bars in [4.0, 8.0, 16.0, 32.0] {
                            if ui.add(pill(&format!("{bars} mes."), set.mix_bars == bars, ORANGE)).clicked() {
                                acts.cmd(format!("mixbars {bars}"));
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("saut (◀◀ ▶▶, Alt+↑/↓) :");
                        for beats in [4.0, 8.0, 16.0, 32.0, 64.0] {
                            if ui.add(pill(&format!("{beats} t"), set.jump_size == beats, BLUE)).clicked() {
                                acts.cmd(format!("jumpsize {beats}"));
                            }
                        }
                    });

                    section(ui, "Formes d'onde");
                    ui.checkbox(&mut self.bands3, "trois couches : basses (rouge), médiums (ambre), aigus (bleu)");
                    ui.label(RichText::new("Molette sur une forme d'onde : zoom (les deux decks gardent la même échelle, les grilles s'alignent).").small().color(DIM));

                    section(ui, "Contrôleur et partage");
                    ui.label(match &set.map {
                        Some(p) => format!("affectations : {}", p.display()),
                        None => "pas de fichier d'affectations (controleur.map)".into(),
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apprendre mon contrôleur").on_hover_text("Bouton par bouton, suivi dans le journal (learn)").clicked() {
                            acts.cmd("learn");
                        }
                        if ui.button("Moniteur MIDI").clicked() {
                            acts.cmd("midi monitor");
                        }
                    });
                    let mut v = s.link.is_some();
                    if ui.checkbox(&mut v, "Ableton Link (Rekordbox, Traktor, Serato, Ableton… sur le même réseau)").changed() {
                        acts.cmd(if v { "link" } else { "link off" });
                    }
                    let mut v = set.now;
                    if ui.checkbox(&mut v, "page « en ce moment » pour OBS ou un écran (sur ce PC)").changed() {
                        acts.cmd(if v { "now on" } else { "now off" });
                    }
                });
            });
        self.settings = open;
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title.to_uppercase()).small().strong().color(DECK[0]));
    ui.separator();
}

fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

/// F1 … F12 → 1 … 12.
fn fkey(k: egui::Key) -> Option<usize> {
    use egui::Key::*;
    [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12].iter().position(|f| *f == k).map(|i| i + 1)
}

/// Touches 1 … 8 du haut du clavier (position physique : marche aussi en AZERTY, sans Maj).
fn digit(k: egui::Key) -> Option<usize> {
    use egui::Key::*;
    [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8].iter().position(|n| *n == k).map(|i| i + 1)
}

/// MIX / Alt+M : transition vers `d` depuis le deck qui joue.
fn mix_into(c: &mut Control, d: usize, sh: &Shared) {
    match c.mix_target(sh).map(|(f, _)| f).filter(|f| *f != d) {
        Some(from) => {
            let bars = c.mix_bars;
            c.mix(from, d, bars, sh);
        }
        None => say("  MIX : lance d'abord un morceau sur un autre deck"),
    }
}

// ─── Barre du haut ──────────────────────────────────────────────────────────

impl Gui {
    fn top_bar(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("PLATINE").size(20.0).strong().color(DECK[0]));
            ui.add_space(8.0);
            let mut ws = self.ws;
            egui::ComboBox::from_id_salt("espace")
                .selected_text(RichText::new(ws.label()).small().strong().color(GOLD))
                .width(128.0)
                .show_ui(ui, |ui| {
                    for (i, w) in Workspace::ALL.into_iter().enumerate() {
                        ui.selectable_value(&mut ws, w, w.label()).on_hover_text(format!("{} (Alt+{})", w.hint(), i + 1));
                    }
                })
                .response
                .on_hover_text("Espace de travail : la même Platine, rangée pour ce qu'on fait (Alt+1 … 5)");
            if ws != self.ws {
                self.set_workspace(ws, s);
            }
            ui.add_space(10.0);
            let locked = s.external.then_some("Le tempo suit l'horloge MIDI externe");
            if let Some(b) = self.bpm_number(ui, DECKS, s.bpm, 24.0, locked) {
                acts.op(move |c, sh| c.set_tempo(None, b, sh));
            }
            ui.label(RichText::new("BPM").color(DIM));
            if ui
                .add(pill("TAP", false, DIM))
                .on_hover_text("4 frappes en rythme : tempo et calage")
                .clicked()
            {
                acts.cmd("tap");
            }
            ui.add_space(12.0);
            // Fenêtre étroite : les vumètres rétrécissent pour que la barre tienne.
            let mw = ((ui.ctx().content_rect().width() - 1200.0) / 2.0).clamp(60.0, 140.0);
            meter_h(ui, self.master.0, mw);
            meter_h(ui, self.master.1, mw);
            let lim = self.limiter;
            ui.label(
                RichText::new(if lim > 0.5 {
                    format!("LIM {lim:.1} dB")
                } else {
                    "LIM".into()
                })
                .small()
                .color(if lim > 3.0 {
                    RED
                } else if lim > 0.5 {
                    ORANGE
                } else {
                    DIM
                }),
            );
            ui.add_space(8.0);
            // Charge audio : part du temps de chaque tampon passée à calculer le son.
            self.cpu_show = (s.diag.cpu.0, s.diag.cpu.1.max(self.cpu_show.1 * 0.97));
            let fresh = s.diag.counts.iter().zip(self.diag_base).any(|(n, b)| *n > b);
            let peak = self.cpu_show.1;
            let col = if fresh || peak > 0.9 {
                RED
            } else if peak > 0.6 {
                ORANGE
            } else {
                DIM
            };
            let cpu_txt = format!("CPU {:.0}%{}", peak * 100.0, if fresh { " ⚠" } else { "" });
            if ui
                .add(egui::Label::new(RichText::new(cpu_txt).small().monospace().color(col)).sense(egui::Sense::click()))
                .on_hover_text("Charge audio (crête récente) — clic : diagnostic audio (tampon, incidents, synchro)")
                .clicked()
            {
                self.diag_open = !self.diag_open;
            }
            ui.add_space(12.0);
            if let Some(n) = s.link {
                ui.label(RichText::new(format!("LINK ⏺ {n}")).color(GREEN));
            }
            // Effets du master en marche : visibles même quand l'onglet est fermé.
            let names: Vec<&str> = crate::engine::MFX.iter().zip(s.mfx).filter(|(_, u)| u.0).map(|((n, _), _)| *n).collect();
            if !names.is_empty() && ui.add(pill(&format!("FX : {}", names.join(" · ")), true, TEAL)).on_hover_text("Effets du master en marche — clic : l'onglet EFFETS").clicked() {
                self.tab = Tab::Fx;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(crate::session::clock_now())
                        .monospace()
                        .color(DIM),
                );
                if ui
                    .add(pill("⏺ REC", s.rec, RED))
                    .on_hover_text("Enregistrer tout ce qui sort (avec chapitres)")
                    .clicked()
                {
                    acts.cmd(if s.rec { "rec off" } else { "rec on" });
                }
                if ui
                    .add(pill("DEMANDES", s.crowd, VIOLET))
                    .on_hover_text(
                        "Page des demandes du public (réseau local, QR code dans le journal)",
                    )
                    .clicked()
                {
                    acts.cmd(if s.crowd {
                        "demandes off"
                    } else {
                        "demandes on"
                    });
                }
                let pilot_label = match s.pilot.as_ref().and_then(|p| p.transition.as_ref()) {
                    Some((kind, _, wait, _)) if *wait > 0.0 => format!("PILOTE · {kind} {}", crate::live::clock(*wait)),
                    _ => "PILOTE".into(),
                };
                if ui
                    .add(pill(&pilot_label, s.pilot.is_some(), GREEN))
                    .on_hover_text("Pilote automatique : Platine choisit, charge, cale et enchaîne seule (onglet PILOTE pour la régler)")
                    .clicked()
                {
                    acts.cmd(if s.pilot.is_some() { "pilote off" } else { "pilote on" });
                    self.tab = Tab::Pilot;
                }
                if ui
                    .add(pill("ÉCRAN", s.screen, TEAL))
                    .on_hover_text("Écran public pour un projecteur ou une TV : visuels, titre en cours, QR des demandes")
                    .clicked()
                {
                    acts.cmd(if s.screen { "ecran off" } else { "ecran on" });
                }
                let live = s.live_url.is_some();
                if ui
                    .add(pill("SPOTIFY LIVE", live, GREEN))
                    .on_hover_text(
                        s.live_url
                            .clone()
                            .unwrap_or_else(|| "Playlist de la soirée remplie en direct".into()),
                    )
                    .clicked()
                {
                    acts.cmd(if live {
                        "spotify live ?"
                    } else {
                        "spotify live"
                    });
                }
                if ui.add(pill("?", self.help, DIM)).on_hover_text("Raccourcis clavier (F1)").clicked() {
                    self.help = !self.help;
                }
                if ui.add(pill("⚙ RÉGLAGES", self.settings, DIM)).clicked() {
                    self.settings = !self.settings;
                }
                if ui.add(pill("BILAN", false, DIM)).clicked() {
                    acts.cmd("bilan");
                }
            });
        });
    }

    // ─── Formes d'onde ──────────────────────────────────────────────────────

    fn waves(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        let h = (full.height() - 6.0) / 2.0;
        for (row, d) in [self.left, self.right].into_iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(full.left(), full.top() + row as f32 * (h + 6.0)),
                Vec2::new(full.width(), h),
            );
            self.wave_row(ui, r, d, &s.decks[d], acts);
        }
        ui.allocate_rect(full, Sense::hover());
    }

    fn wave_row(&mut self, ui: &mut Ui, r: Rect, d: usize, ds: &DeckSnap, acts: &mut Acts) {
        let p = ui.painter_at(r);
        p.rect_filled(r, CornerRadius::same(8), PANEL);
        let tag = Rect::from_min_size(r.min, Vec2::new(28.0, r.height()));
        p.rect_filled(
            tag,
            CornerRadius {
                nw: 8,
                sw: 8,
                ne: 0,
                se: 0,
            },
            DECK[d].gamma_multiply(0.35),
        );
        p.text(
            tag.center(),
            Align2::CENTER_CENTER,
            deck_letter(d),
            FontId::proportional(18.0),
            DECK[d],
        );
        let inner = Rect::from_min_max(
            Pos2::new(tag.right() + 6.0, r.top() + 4.0),
            Pos2::new(r.right() - 6.0, r.bottom() - 4.0),
        );
        let Content::Track(t) = &ds.content else {
            let msg = match &ds.content {
                Content::Set { name, .. } => format!("set {name} — codé en direct"),
                Content::Input { .. } => "entrée audio en direct".to_string(),
                _ => "glisse un morceau ici depuis la bibliothèque".to_string(),
            };
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(14.0),
                DIM,
            );
            let resp = ui.interact(r, ui.scope_id().with(("onde", d)), Sense::hover());
            drop_track(&resp, d, acts);
            return;
        };
        let Some(w) = t.wave.as_ref() else {
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                if t.loading {
                    "analyse du morceau…"
                } else {
                    ""
                },
                FontId::proportional(14.0),
                DIM,
            );
            return;
        };
        let over = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 18.0));
        let zoom = Rect::from_min_max(Pos2::new(inner.left(), over.bottom() + 4.0), inner.max);
        self.draw_overview(&p, over, d, t, w, ds.view.secs);
        draw_zoom(&p, zoom, t, w, ds, self.zoom, self.bands3);
        p.text(zoom.right_top() + Vec2::new(-6.0, 3.0), Align2::RIGHT_TOP, format!("{} temps", self.zoom), FontId::proportional(10.0), DIM);
        // Clic sur l'aperçu : on y va.
        let resp = ui.interact(over, ui.scope_id().with(("apercu", d)), Sense::click());
        if let Some(pos) = resp.interact_pointer_pos()
            && resp.clicked()
            && t.secs > 0.0
        {
            let secs = ((pos.x - over.left()) / over.width()).clamp(0.0, 1.0) as f64 * t.secs;
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Seek(secs)));
        }
        let zr = ui.interact(zoom, ui.scope_id().with(("zoom", d)), Sense::click_and_drag());
        drop_track(&zr, d, acts);
        // Molette : zoom commun aux deux decks.
        if zr.hovered() {
            let wheel: f32 = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y) } else { None }).sum());
            if wheel != 0.0 {
                let i = ZOOMS.iter().position(|z| *z == self.zoom).unwrap_or(2);
                let i = if wheel > 0.0 { i.saturating_sub(1) } else { (i + 1).min(ZOOMS.len() - 1) };
                self.zoom = ZOOMS[i];
            }
        }
        // Glisser la forme d'onde : à l'arrêt, on se déplace au temps près ; en lecture, on pousse ou retient.
        // En mode vinyle : la forme d'onde se scratche comme le disque (la main la tient, le son suit).
        if zr.drag_started() {
            self.scrub[d] = 0.0;
            self.focus = d;
            if self.vinyl {
                let at = ds.view.secs;
                self.scratch_at[d] = Some(at);
                acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
            }
        }
        if zr.drag_stopped() && self.scratch_at[d].take().is_some() {
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(None)));
        }
        if zr.dragged() && t.secs > 0.0 {
            let dx = zr.drag_delta().x;
            let spp = self.zoom as f64 * 60.0 / t.meta.bpm.max(1.0) / zoom.width() as f64;
            if let Some(at) = self.scratch_at[d] {
                if dx != 0.0 {
                    let at = (at - dx as f64 * spp).clamp(0.0, t.secs);
                    self.scratch_at[d] = Some(at);
                    acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                }
            } else if ds.view.playing {
                self.scrub[d] -= dx;
                let steps = (self.scrub[d] / 4.0).trunc();
                if steps != 0.0 {
                    self.scrub[d] -= steps * 4.0;
                    let steps = steps as i32;
                    acts.op(move |c, sh| c.jog(d, steps, sh));
                }
            } else if dx != 0.0 {
                let to = (ds.view.secs - dx as f64 * spp).clamp(0.0, t.secs);
                acts.op(move |c, _| c.deck_cmd(d, DeckOp::Seek(to)));
            }
        }
        zr.on_hover_text(if self.vinyl {
            "VINYL : glisse pour scratcher (le son suit ta main) · molette : zoom"
        } else {
            "Glisse : à l'arrêt, déplace la lecture ; en lecture, pousse ou retient · molette : zoom"
        });
    }

    fn draw_overview(
        &mut self,
        p: &egui::Painter,
        r: Rect,
        d: usize,
        t: &TrackSnap,
        w: &Wave,
        secs: f64,
    ) {
        let cols = (r.width() / 2.0).max(1.0) as usize;
        let stale =
            !matches!(&self.overview[d], Some((path, n, _)) if *path == t.path && *n == cols);
        if stale && t.secs > 0.0 {
            let v = (0..cols)
                .map(|c| {
                    let (t0, t1) = (
                        t.secs * c as f64 / cols as f64,
                        t.secs * (c + 1) as f64 / cols as f64,
                    );
                    w.span(t0, t1)
                        .map(|(lv, mix)| (lv, band(lv, mix)))
                        .unwrap_or((0.0, DIM))
                })
                .collect();
            self.overview[d] = Some((t.path.clone(), cols, v));
        }
        let Some((_, _, v)) = &self.overview[d] else {
            return;
        };
        // Fond des sections : breaks en bleu, intro et outro en gris.
        if let Some(parts) = &t.parts {
            for sct in &parts.sections {
                let color = match sct.part {
                    Part::Break => Some(Color32::from_rgb(18, 40, 78)),
                    Part::Intro | Part::Outro => Some(Color32::from_rgb(34, 36, 46)),
                    _ => None,
                };
                if let Some(color) = color {
                    let x0 = r.left()
                        + (t.meta.secs_at(sct.bar as f64 * 4.0) / t.secs) as f32 * r.width();
                    let x1 = r.left()
                        + (t.meta.secs_at((sct.bar + sct.bars) as f64 * 4.0) / t.secs) as f32
                            * r.width();
                    p.rect_filled(
                        Rect::from_x_y_ranges(x0..=x1, r.y_range()),
                        CornerRadius::ZERO,
                        color,
                    );
                }
            }
        }
        let head = (secs / t.secs.max(1e-9)) as f32;
        for (c, (lv, col)) in v.iter().enumerate() {
            let x = r.left() + c as f32 * 2.0;
            let hh = (lv * r.height()).max(1.0);
            let col = if (c as f32 / v.len() as f32) < head {
                col.gamma_multiply(0.4)
            } else {
                *col
            };
            p.rect_filled(
                Rect::from_min_size(Pos2::new(x, r.bottom() - hh), Vec2::new(1.5, hh)),
                CornerRadius::ZERO,
                col,
            );
        }
        let x = r.left() + head.clamp(0.0, 1.0) * r.width();
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(2.0, Color32::WHITE),
        );
        let cue = r.left() + (t.meta.cue / t.secs) as f32 * r.width();
        p.line_segment(
            [Pos2::new(cue, r.top()), Pos2::new(cue, r.bottom())],
            Stroke::new(1.5, ORANGE),
        );
    }
}

/// Couleur d'une colonne : basses en rouge, médiums en ambre, aigus en bleu.
fn band(level: f32, mix: [f32; 3]) -> Color32 {
    const RGB: [[f32; 3]; 3] = [
        [255.0, 60.0, 40.0],
        [255.0, 190.0, 50.0],
        [90.0, 190.0, 255.0],
    ];
    let k = 0.45 + 0.55 * level;
    let ch = |i: usize| {
        ((mix[0] * RGB[0][i] + mix[1] * RGB[1][i] + mix[2] * RGB[2][i]) * k).min(255.0) as u8
    };
    Color32::from_rgb(ch(0), ch(1), ch(2))
}

/// Forme d'onde défilante : 8 temps autour de la tête de lecture, grille, cues et sections.
/// `beats` : largeur en temps du morceau (les deux decks à la même échelle : calés, leurs grilles coïncident).
/// `bands3` : basses, médiums et aigus en trois couches superposées.
fn draw_zoom(p: &egui::Painter, r: Rect, t: &TrackSnap, w: &Wave, ds: &DeckSnap, beats: f32, bands3: bool) {
    let spb = 60.0 / t.meta.bpm.max(1.0);
    let win = beats as f64 * spb;
    let from = ds.view.secs - win / 2.0;
    let x_of = |secs: f64| r.left() + ((secs - from) / win) as f32 * r.width();
    // Grille : temps en gris, premier temps de chaque mesure plus clair, débuts de section en couleur.
    let b0 = ((from - t.meta.first_beat) / spb).ceil() as i64;
    for b in b0..b0 + beats as i64 + 2 {
        let secs = t.meta.first_beat + b as f64 * spb;
        let x = x_of(secs);
        if x < r.left() || x > r.right() {
            continue;
        }
        let bar_start = b.rem_euclid(4) == 0;
        // De loin, seulement les mesures.
        if beats >= 32.0 && !bar_start {
            continue;
        }
        let section = if bar_start {
            t.parts.as_ref().and_then(|s| s.starts((b / 4) as u32))
        } else {
            None
        };
        let color = match section {
            Some(Part::Break) => BLUE,
            Some(Part::Drop | Part::Main) => VIOLET,
            Some(Part::Intro | Part::Outro) => Color32::from_rgb(200, 190, 60),
            None if bar_start => Color32::from_rgb(90, 94, 110),
            None => Color32::from_rgb(44, 47, 58),
        };
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(if section.is_some() { 2.0 } else { 1.0 }, color),
        );
        if let Some(part) = section {
            p.text(
                Pos2::new(x + 3.0, r.top() + 2.0),
                Align2::LEFT_TOP,
                part.label().to_uppercase(),
                FontId::proportional(10.0),
                color,
            );
        }
    }
    let cols = (r.width() / 2.0) as usize;
    let mid = r.center().y;
    for c in 0..cols {
        let t0 = from + win * c as f64 / cols as f64;
        let t1 = from + win * (c + 1) as f64 / cols as f64;
        let x0 = r.left() + c as f32 * 2.0;
        let played = t1 < ds.view.secs;
        if bands3 {
            if let Some([lo, mi, hi]) = w.bands(t0, t1) {
                // Basses en dessous (larges), médiums puis aigus par-dessus, plus fins.
                for (v, scale, rgb) in [(lo, 0.46, [235, 64, 52]), (mi, 0.36, [255, 176, 48]), (hi, 0.26, [130, 205, 255])] {
                    let hh = (v * r.height() * scale).max(0.4);
                    let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let col = if played { col.gamma_multiply(0.5) } else { col };
                    p.rect_filled(Rect::from_min_max(Pos2::new(x0, mid - hh), Pos2::new(x0 + 1.6, mid + hh)), CornerRadius::ZERO, col);
                }
            }
            continue;
        }
        if let Some((lv, mix)) = w.span(t0, t1) {
            let hh = (lv * r.height() * 0.46).max(0.5);
            let col = band(lv, mix);
            let col = if t1 < ds.view.secs {
                col.gamma_multiply(0.55)
            } else {
                col
            };
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(r.left() + c as f32 * 2.0, mid - hh),
                    Pos2::new(r.left() + c as f32 * 2.0 + 1.6, mid + hh),
                ),
                CornerRadius::ZERO,
                col,
            );
        }
    }
    // Cues : point de cue (orange), hot cues (vert), cues automatiques (turquoise).
    let mark = |secs: f64, label: String, color: Color32| {
        let x = x_of(secs);
        if x >= r.left() && x <= r.right() {
            p.line_segment(
                [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
                Stroke::new(1.5, color),
            );
            let tag = Rect::from_min_size(Pos2::new(x, r.bottom() - 14.0), Vec2::new(14.0, 14.0));
            p.rect_filled(tag, CornerRadius::same(3), color);
            p.text(
                tag.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.0),
                Color32::BLACK,
            );
        }
    };
    mark(t.meta.cue, "C".into(), ORANGE);
    for i in 0..8 {
        match (t.meta.hot[i], ds.auto[i]) {
            (Some(secs), _) => mark(secs, (i + 1).to_string(), GREEN),
            (None, Some((secs, _))) => mark(secs, (i + 1).to_string(), TEAL),
            _ => {}
        }
    }
    let x = r.center().x;
    p.line_segment(
        [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
        Stroke::new(2.0, Color32::WHITE),
    );
}

/// Un morceau lâché depuis la bibliothèque sur cette zone : chargé sur le deck.
fn drop_track(resp: &egui::Response, d: usize, acts: &mut Acts) {
    if let Some(pick) = resp.dnd_release_payload::<StylePick>() {
        acts.cmd(load_style_line(d, pick.0));
    }
    if resp.dnd_hover_payload::<PathBuf>().is_some() || resp.dnd_hover_payload::<StylePick>().is_some() {
        resp.ctx
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, resp.id))
            .rect_stroke(
                resp.rect,
                CornerRadius::same(8),
                Stroke::new(2.0, DECK[d]),
                StrokeKind::Inside,
            );
    }
    if let Some(path) = resp.dnd_release_payload::<PathBuf>() {
        let path = (*path).clone();
        acts.op(move |c, sh| {
            if let Err(e) = c.load_checked(d, &path, sh, false) {
                say(format!("  ✗ {e}"));
            }
        });
    }
}

/// La ligne de console qui pose un set tout fait sur un deck.
fn load_style_line(d: usize, name: &str) -> String {
    format!("load {} {name}", deck_letter(d).to_ascii_lowercase())
}

/// Charge un fichier (set du dossier, morceau) sur un deck.
fn load_file(d: usize, path: PathBuf, acts: &mut Acts) {
    acts.op(move |c, sh| {
        if let Err(e) = c.load_checked(d, &path, sh, false) {
            say(format!("  ✗ {e}"));
        }
    });
}

/// Une couleur par famille de sets tout faits.
const SET_COLORS: [Color32; crate::catalogue::FAMILIES.len()] = [GOLD, DECK[0], VIOLET, ORANGE, GREEN, TEAL];

/// Étiquette d'un set dans l'onglet SETS : elle se glisse sur un deck ; rend ses clics.
fn set_chip<P: std::any::Any + Send + Sync>(ui: &mut Ui, id: egui::Id, payload: P, name: &str, bpm: Option<f32>, color: Color32) -> egui::Response {
    let resp = ui
        .dnd_drag_source(id, payload, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(24, 27, 36))
                .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(7, 1))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(egui::Label::new(RichText::new(name).color(TEXT)).selectable(false));
                        if let Some(b) = bpm {
                            ui.add(egui::Label::new(RichText::new(format!("{b:.0}")).small().color(color)).selectable(false));
                        }
                    });
                });
        })
        .response;
    ui.interact(resp.rect, id.with("clic"), Sense::click())
}

/// Menu du clic droit d'un set : le deck où le poser.
fn deck_choice(ui: &mut Ui) -> Option<usize> {
    let mut pick = None;
    for (d, color) in DECK.iter().enumerate().take(DECKS) {
        if ui.button(RichText::new(format!("Poser sur le deck {}", deck_letter(d))).color(*color)).clicked() {
            pick = Some(d);
            ui.close();
        }
    }
    pick
}

/// Nom d'un set du dossier, sans son extension.
fn set_name(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ─── Decks et table de mixage ──────────────────────────────────────────────

impl Gui {
    fn decks_and_mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        // Trop étroit pour deux decks (éditeur ancré à côté) : le deck actif et la console de mixage.
        if full.width() < 1060.0 {
            let mix_w = 320.0f32.min(full.width() * 0.4);
            let deck = Rect::from_min_size(full.min, Vec2::new(full.width() - mix_w - 8.0, full.height()));
            let mixer = Rect::from_min_size(Pos2::new(deck.right() + 8.0, full.top()), Vec2::new(mix_w, full.height()));
            let d = if self.focus == self.right { self.right } else { self.left };
            ui.scope_builder(egui::UiBuilder::new().max_rect(deck), |ui| self.deck(ui, d, s, acts));
            ui.scope_builder(egui::UiBuilder::new().max_rect(mixer), |ui| self.mixer(ui, s, acts));
            ui.allocate_rect(full, Sense::hover());
            return;
        }
        let mix_w = 330.0f32.min(full.width() * 0.27);
        let deck_w = (full.width() - mix_w - 16.0) / 2.0;
        let left = Rect::from_min_size(full.min, Vec2::new(deck_w, full.height()));
        let mixer = Rect::from_min_size(
            Pos2::new(left.right() + 8.0, full.top()),
            Vec2::new(mix_w, full.height()),
        );
        let right = Rect::from_min_size(
            Pos2::new(mixer.right() + 8.0, full.top()),
            Vec2::new(deck_w, full.height()),
        );
        let (l, r) = (self.left, self.right);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            self.deck(ui, l, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(mixer), |ui| {
            self.mixer(ui, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            self.deck(ui, r, s, acts)
        });
        ui.allocate_rect(full, Sense::hover());
    }

    fn deck(&mut self, ui: &mut Ui, d: usize, s: &Snap, acts: &mut Acts) {
        let ds = &s.decks[d];
        // Deck actif (clavier) : cadre lumineux.
        let stroke = if d == self.focus { Stroke::new(2.0, DECK[d].gamma_multiply(0.9)) } else { Stroke::new(1.0, DECK[d].gamma_multiply(0.3)) };
        let frame = panel_frame().stroke(stroke);
        let resp = frame
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                // En-tête : lettre, titre, choix du deck (A/C ou B/D).
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(deck_letter(d))
                            .size(22.0)
                            .strong()
                            .color(DECK[d]),
                    );
                    let (title, artist) = match &ds.content {
                        Content::Track(t) => {
                            let (a, ti) = crate::now::split_artist(&t.name);
                            (ti.to_string(), a.unwrap_or("").to_string())
                        }
                        Content::Set { name, .. } => (name.clone(), "set .dj".into()),
                        Content::Input { .. } => ("Entrée audio".into(), "en direct".into()),
                        Content::Empty => ("Deck vide".into(), "glisse un morceau ici".into()),
                    };
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(16.0).strong());
                        ui.label(RichText::new(artist).color(DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let other = if d.is_multiple_of(2) { [0, 2] } else { [1, 3] };
                        for o in other.into_iter().rev() {
                            if ui
                                .add(pill(deck_letter(o).to_string().as_str(), o == d, DECK[o]))
                                .on_hover_text("Deck affiché de ce côté")
                                .clicked()
                            {
                                self.set_focus(o);
                            }
                        }
                        ui.add_space(8.0);
                        let sets = ui.add(pill("SETS", false, DECK[d])).on_hover_text("Poser un set sur ce deck : un set tout fait (36 styles, par famille) ou un de tes sets .dj");
                        egui::Popup::menu(&sets).show(|ui| self.sets_menu(ui, d, acts));
                        if matches!(ds.content, Content::Track(_)) {
                            ui.add_space(8.0);
                            if ui.add(pill("VINYL", self.vinyl, TEAL)).on_hover_text("Mode vinyle (tous les decks) : le disque et la forme d'onde scratchent. Coupé : ils poussent ou retiennent le morceau (pour caler à l'oreille)").clicked() {
                                self.vinyl = !self.vinyl;
                            }
                            if ui.add(pill("GRILLE", self.grid_open[d], ORANGE)).on_hover_text("Corriger le tempo et le premier temps du morceau (gardé pour la suite)").clicked() {
                                self.grid_open[d] = !self.grid_open[d];
                                self.grid_bpm[d].clear();
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                match &ds.content {
                    Content::Track(t) => self.track_deck(ui, d, t, ds, s, acts),
                    Content::Set { name, versions, cursor, tracks, path, scenes, error } => {
                        let editing = self.editor.as_ref().is_some_and(|e| e.deck == d);
                        match set_deck(ui, d, (*versions, *cursor), tracks, (scenes, s.scene.as_deref()), error.as_deref(), (editing, self.steps_open[d], self.code_live[d], s.varies[d], self.piano_open), s.keys.as_ref().filter(|k| k.0 == d).map(|k| (k.1.as_str(), k.2)), &s.locks[d], acts) {
                            Some(SetOpen::Code) if editing => self.editor = None,
                            Some(SetOpen::Code) => self.open_editor(d, path, name),
                            Some(SetOpen::Steps) => self.steps_open[d] = !self.steps_open[d],
                            Some(SetOpen::Live) => self.code_live[d] = !self.code_live[d],
                            Some(SetOpen::Piano) => {
                                self.piano_open = !self.piano_open;
                                if !self.piano_open {
                                    self.piano_release(acts);
                                } else if s.keys.is_none() {
                                    // Rien d'armé : le clavier virtuel joue la piste `lead` de ce set.
                                    acts.cmd(format!("clavier {} lead", deck_letter(d).to_ascii_lowercase()));
                                }
                            }
                            None => {}
                        }
                        if self.steps_open[d] {
                            // En « nouveau set », la fenêtre montre et modifie la copie (une fois faite).
                            let fork = s.forks[d].clone().filter(|_| self.steps_new[d]);
                            let shown = fork.as_ref().and_then(|(k, _)| match &s.decks.get(*k)?.content {
                                Content::Set { tracks, .. } => Some(tracks.clone()),
                                _ => None,
                            });
                            self.steps_window(ui.ctx(), d, path, name, shown.as_deref().unwrap_or(tracks), fork, acts);
                        }
                        if self.code_live[d] {
                            self.code_view(ui, d, s, acts);
                        }
                    }
                    Content::Input { follow } => input_deck(ui, *follow, self.meters[d], acts),
                    Content::Empty => {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("⬇").size(40.0).color(DIM));
                            ui.label(
                                RichText::new(
                                    "Glisse un morceau de la bibliothèque, ou double-clique dessus",
                                )
                                .color(DIM),
                            );
                            ui.add_space(14.0);
                            let sets = ui.add(big("POSER UN SET TOUT FAIT", false, DECK[d])).on_hover_text("36 sets prêts à jouer, par famille, et tes sets .dj : le set choisi entre sur la prochaine mesure");
                            egui::Popup::menu(&sets).show(|ui| self.sets_menu(ui, d, acts));
                            ui.add_space(4.0);
                            ui.label(RichText::new(format!("ou dans la console : load {} jungle   ·   sets en donne la liste", deck_letter(d).to_ascii_lowercase())).small().color(DIM));
                        });
                    }
                }
            })
            .response;
        if self.grid_open[d]
            && let Content::Track(t) = &ds.content
        {
            self.grid_window(ui.ctx(), d, t, resp.rect, acts);
        }
        let zone = ui.interact(resp.rect, ui.scope_id().with(("deck", d)), Sense::hover());
        drop_track(&zone, d, acts);
        if ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| resp.rect.contains(p))) {
            self.focus = d;
        }
    }

    /// Menu « SETS » d'un deck : les sets tout faits par famille, puis les .dj du dossier.
    fn sets_menu(&mut self, ui: &mut Ui, d: usize, acts: &mut Acts) {
        self.sets_wanted = true;
        ui.set_min_width(210.0);
        ui.label(RichText::new(format!("Poser sur le deck {}", deck_letter(d))).small().color(DECK[d]));
        for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
            ui.menu_button(*title, |ui| {
                for st in crate::catalogue::family(f) {
                    let bpm = st.bpm().map(|b| format!("   {b:.0} bpm")).unwrap_or_default();
                    if ui.button(format!("{}{bpm}", st.name)).on_hover_text(st.blurb()).clicked() {
                        acts.cmd(load_style_line(d, st.name));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        let (dir, mine) = (self.my_sets.0.clone(), self.my_sets.1.clone());
        ui.menu_button(format!("Tes sets ({})", mine.len()), |ui| {
            if mine.is_empty() {
                ui.label(RichText::new("Aucun fichier .dj dans le dossier des sets pour l'instant.").small().color(DIM));
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for p in &mine {
                    if ui.button(set_name(p)).on_hover_text(crate::catalogue::shown(p)).clicked() {
                        load_file(d, p.clone(), acts);
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text(format!("Les fichiers .dj de {}", crate::catalogue::shown(&dir)));
    }

    /// Onglet SETS : tout le catalogue, avec sa présentation, et les sets du dossier. Chaque
    /// ligne se glisse sur un deck, se pose par double-clic sur le deck actif, ou par A B C D.
    fn sets_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        self.sets_wanted = true;
        let focus = self.focus;
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.label(
                RichText::new(format!("Glisse un set sur un deck · double-clic : deck actif ({}) · clic droit : choisir le deck. Il entre sur la prochaine mesure.", deck_letter(focus)))
                    .small()
                    .color(DIM),
            );
        });
        const H: f32 = 22.0;
        let w = ui.available_width();
        let text_w = (w - 150.0 - 60.0 - 4.0 * 34.0 - 40.0).max(160.0);
        // Les quatre boutons de deck d'une ligne ; rend le deck choisi.
        let deck_buttons = |ui: &mut Ui| -> Option<usize> {
            let mut pick = None;
            for (d, color) in DECK.iter().enumerate().take(DECKS) {
                if ui.add(pill(&deck_letter(d).to_string(), false, *color)).on_hover_text(format!("Poser sur le deck {}", deck_letter(d))).clicked() {
                    pick = Some(d);
                }
            }
            pick
        };
        let (dir, mine) = (self.my_sets.0.clone(), self.my_sets.1.clone());
        // Panneau bas (le cas en soirée) : tout le catalogue en étiquettes, sur quelques lignes.
        if ui.available_height() < 260.0 {
            egui::ScrollArea::vertical().id_salt("sets serrés").auto_shrink([false; 2]).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
                    ui.set_row_height(21.0);
                    // Une étiquette est une petite zone à elle : egui ne la renvoie pas à la ligne
                    // tout seul, on passe donc à la ligne quand elle ne tiendrait plus.
                    let chip_w = |name: &str| name.chars().count() as f32 * 8.0 + 46.0;
                    let fit = |ui: &mut Ui, w: f32| {
                        if ui.available_size_before_wrap().x < w {
                            ui.end_row();
                        }
                    };
                    let title_w = |t: &str| t.chars().count() as f32 * 6.0 + 12.0;
                    for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
                        // Le titre d'une famille ne reste pas seul en bout de ligne.
                        fit(ui, title_w(title) + crate::catalogue::family(f).next().map_or(0.0, |st| chip_w(st.name)));
                        ui.label(RichText::new(title.to_uppercase()).small().strong().color(SET_COLORS[f]));
                        for st in crate::catalogue::family(f) {
                            fit(ui, chip_w(st.name));
                            let id = ui.scope_id().with(("étiquette", st.name));
                            let r = set_chip(ui, id, StylePick(st.name), st.name, st.bpm(), SET_COLORS[f]).on_hover_text(st.blurb());
                            if r.double_clicked() {
                                acts.cmd(load_style_line(focus, st.name));
                            }
                            r.context_menu(|ui| {
                                if let Some(d) = deck_choice(ui) {
                                    acts.cmd(load_style_line(d, st.name));
                                }
                            });
                        }
                        ui.add_space(8.0);
                    }
                    fit(ui, title_w("TES SETS") + mine.first().map_or(0.0, |p| chip_w(&set_name(p))));
                    ui.label(RichText::new("TES SETS").small().strong().color(TEXT)).on_hover_text(format!("Les fichiers .dj de {}", crate::catalogue::shown(&dir)));
                    for p in &mine {
                        fit(ui, chip_w(&set_name(p)));
                        let id = ui.scope_id().with(("mon étiquette", p));
                        let r = set_chip(ui, id, p.clone(), &set_name(p), None, DIM).on_hover_text(crate::catalogue::shown(p));
                        if r.double_clicked() {
                            load_file(focus, p.clone(), acts);
                        }
                        r.context_menu(|ui| {
                            if let Some(d) = deck_choice(ui) {
                                load_file(d, p.clone(), acts);
                            }
                        });
                    }
                });
            });
            return;
        }
        egui::ScrollArea::vertical().id_salt("sets").auto_shrink([false; 2]).show(ui, |ui| {
            for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
                ui.add_space(4.0);
                ui.label(RichText::new(title.to_uppercase()).small().strong().color(SET_COLORS[f]));
                for st in crate::catalogue::family(f) {
                    ui.horizontal(|ui| {
                        let id = ui.scope_id().with(("set tout fait", st.name));
                        let resp = ui
                            .dnd_drag_source(id, StylePick(st.name), |ui| {
                                ui.horizontal(|ui| {
                                    cell(ui, 150.0, H, false, RichText::new(st.name).strong().color(TEXT));
                                    cell(ui, 60.0, H, true, RichText::new(st.bpm().map(|b| format!("{b:.0}")).unwrap_or_default()).monospace().color(DIM));
                                    ui.add_space(10.0);
                                    cell(ui, text_w, H, false, RichText::new(st.blurb()).color(DIM));
                                });
                            })
                            .response;
                        if ui.interact(resp.rect, id.with("clic"), Sense::click()).double_clicked() {
                            acts.cmd(load_style_line(focus, st.name));
                        }
                        if let Some(d) = deck_buttons(ui) {
                            acts.cmd(load_style_line(d, st.name));
                        }
                    });
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new(format!("TES SETS  ·  {}", crate::catalogue::shown(&dir))).small().strong().color(TEXT));
            if mine.is_empty() {
                ui.label(RichText::new("Aucun fichier .dj ici pour l'instant : un set tout fait posé sur un deck y est écrit, et tu peux le retoucher.").small().color(DIM));
            }
            for p in &mine {
                ui.horizontal(|ui| {
                    let id = ui.scope_id().with(("mon set", p));
                    let on = s.decks.iter().position(|ds| matches!(&ds.content, Content::Set { path, .. } if path == p));
                    let resp = ui
                        .dnd_drag_source(id, p.clone(), |ui| {
                            ui.horizontal(|ui| {
                                cell(ui, 150.0 + 60.0, H, false, RichText::new(set_name(p)).strong().color(TEXT));
                                ui.add_space(10.0);
                                let note = match on {
                                    Some(d) => RichText::new(format!("sur le deck {}", deck_letter(d))).color(DECK[d]),
                                    None => RichText::new("").color(DIM),
                                };
                                cell(ui, text_w, H, false, note);
                            });
                        })
                        .response;
                    if ui.interact(resp.rect, id.with("clic"), Sense::click()).double_clicked() {
                        load_file(focus, p.clone(), acts);
                    }
                    if let Some(d) = deck_buttons(ui) {
                        load_file(d, p.clone(), acts);
                    }
                });
            }
        });
    }

    /// Petite fenêtre de correction de la grille d'un deck (tempo, premier temps).
    /// Écrit le nombre réglé à la molette dans la vue code, une fois qu'on a fini de tourner
    /// (une seule version du fichier, pas une par cran).
    fn flush_code(&mut self, acts: &mut Acts, now: bool) {
        if self.code_nudge.as_ref().is_some_and(|n| now || n.at.elapsed() > Duration::from_millis(350))
            && let Some(n) = self.code_nudge.take()
        {
            acts.op(move |c, _| {
                if let Err(e) = c.edit_set_line(n.deck, n.line, &n.seen, &n.text) {
                    say(format!("  ✗ {e}"));
                }
            });
        }
    }

    /// Une ligne du set réécrite depuis la vue code.
    fn code_write(&mut self, d: usize, line: usize, seen: String, text: String, acts: &mut Acts) {
        self.flush_code(acts, true);
        acts.op(move |c, _| {
            if let Err(e) = c.edit_set_line(d, line, &seen, &text) {
                say(format!("  ✗ {e}"));
            }
        });
    }

    /// Le code du set en action, comme sur l'écran public, mais qu'on touche : un pas cliqué
    /// devient un silence (et revient), le nom coupe la piste (clic droit : solo), la molette règle
    /// un nombre, un double-clic ouvre la ligne. Chaque changement réécrit le fichier, qui se recharge.
    fn code_view(&mut self, ui: &mut Ui, d: usize, s: &Snap, acts: &mut Acts) {
        let Some(base) = s.code.iter().find(|c| c.deck == d) else { return };
        let mut deck = base.clone();
        // Un nombre en cours de réglage s'affiche déjà, avant d'être écrit.
        if let Some(n) = self.code_nudge.as_ref().filter(|n| n.deck == d)
            && deck.lines.get(n.line) == Some(&n.seen)
        {
            let delta = n.text.len() as isize - n.seen.len() as isize;
            if let Some(t) = deck.tracks.iter_mut().find(|t| t.line == n.line)
                && n.pos < t.pat.start
            {
                t.pat = t.pat.start.saturating_add_signed(delta)..t.pat.end.saturating_add_signed(delta);
            }
            deck.lines[n.line] = n.text.clone();
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Code en direct — clic sur un pas : coup ⇄ silence · sur le nom : coupe (clic droit : solo) · molette sur un nombre (Maj : plus fin) · double-clic : modifier la ligne")
                .small()
                .color(DIM),
        );
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail.x, avail.y.max(140.0)), Sense::click());
        let p = ui.painter_at(rect);
        let running = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let m = crate::vj::Moment { beats: self.shared.pos_now() * 4.0, running, t: ui.input(|i| i.time) as f32, energy: 3.0, ..Default::default() };
        let lv = &self.track_lv;
        let lay = crate::vj::code(&p, rect, std::slice::from_ref(&deck), &[], &[], &m, &|slot| lv.get(slot).copied().unwrap_or(0.0), &|k| DECK[k.min(DECKS - 1)], GOLD, Some(15.0), self.code_first[d]);
        enum Spot {
            Name,
            Step(usize, std::ops::Range<usize>),
            Num(std::ops::Range<usize>),
        }
        let pos = resp.hover_pos();
        let hit = pos.and_then(|q| lay.hits.iter().find(|h| h.row.contains(q)));
        let spot = hit.zip(pos).and_then(|(h, q)| {
            if h.name.contains(q) {
                return Some((Spot::Name, h.name));
            }
            if let Some((i, (r, range))) = h.steps.iter().enumerate().find(|(_, (r, _))| r.contains(q)) {
                return Some((Spot::Step(i, range.clone()), *r));
            }
            h.nums.iter().find(|(r, _)| r.contains(q)).map(|(r, range)| (Spot::Num(range.clone()), *r))
        });
        if let Some((kind, r)) = &spot {
            let (col, icon) = match kind {
                Spot::Name => (DECK[d], egui::CursorIcon::PointingHand),
                Spot::Step(..) => (GOLD, egui::CursorIcon::PointingHand),
                Spot::Num(_) => (TEAL, egui::CursorIcon::ResizeVertical),
            };
            p.rect_stroke(*r, CornerRadius::same(3), Stroke::new(1.5, col), StrokeKind::Outside);
            ui.ctx().set_cursor_icon(icon);
        } else if hit.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        // Molette : sur un nombre, il monte ou descend ; ailleurs, les lignes défilent.
        if resp.hovered() {
            let (notches, fine) = ui.input(|i| {
                let mut n = 0.0;
                for e in &i.events {
                    if let egui::Event::MouseWheel { unit, delta, .. } = e {
                        let v = delta.y + delta.x;
                        n += if *unit == egui::MouseWheelUnit::Point { v / 50.0 } else { v };
                    }
                }
                (n, i.modifiers.shift)
            });
            self.code_wheel += notches;
            let whole = self.code_wheel.trunc();
            self.code_wheel -= whole;
            if whole != 0.0 {
                match (&spot, hit) {
                    (Some((Spot::Num(r), _)), Some(h)) => {
                        let line = deck.lines[h.line].clone();
                        let num = crate::vj::nudge(&line[r.clone()], whole as i32, fine);
                        let text = format!("{}{num}{}", &line[..r.start], &line[r.end..]);
                        let same = self.code_nudge.as_ref().is_some_and(|n| n.deck == d && n.line == h.line);
                        if !same {
                            self.flush_code(acts, true);
                        }
                        let seen = self.code_nudge.take().filter(|_| same).map_or(line, |n| n.seen);
                        self.code_nudge = Some(CodeNudge { deck: d, line: h.line, pos: r.start, seen, text, at: Instant::now() });
                    }
                    _ => {
                        let start = lay.hits.first().map_or(0, |h| h.line);
                        self.code_first[d] = Some(start.saturating_add_signed(-(whole as isize) * 3));
                    }
                }
            }
        }
        // Clics.
        if let (Some(h), Some((kind, _))) = (hit, &spot) {
            let line = deck.lines[h.line].clone();
            let track = h.track.map(|i| deck.tracks[i].clone());
            match kind {
                Spot::Name if resp.secondary_clicked() => {
                    if let Some(t) = track {
                        let on = self.code_solo.as_deref() == Some(t.name.as_str());
                        acts.cmd(if on { "unsolo".to_string() } else { format!("solo {}", t.name) });
                        self.code_solo = (!on).then_some(t.name);
                    }
                }
                Spot::Name if resp.clicked() => {
                    if let Some(t) = track {
                        acts.cmd(format!("{} {}", if t.muted { "unmute" } else { "mute" }, t.name));
                    }
                }
                Spot::Step(i, r) if resp.clicked() => {
                    let key = (d, h.line, *i);
                    let tok = &line[r.clone()];
                    let new = if tok == "~" {
                        let pat = track.as_ref().map_or("", |t| &line[t.pat.clone()]);
                        let short = track.as_ref().map_or("x", |t| t.name.rsplit('.').next().unwrap_or("x"));
                        self.code_rest.remove(&key).or_else(|| crate::vj::common_word(pat)).unwrap_or_else(|| short.to_string())
                    } else {
                        self.code_rest.insert(key, tok.to_string());
                        "~".to_string()
                    };
                    let text = format!("{}{new}{}", &line[..r.start], &line[r.end..]);
                    self.code_write(d, h.line, line, text, acts);
                }
                _ => {}
            }
        }
        if resp.double_clicked()
            && let Some(h) = hit
            && !matches!(spot, Some((Spot::Step(..) | Spot::Name, _)))
        {
            self.flush_code(acts, true);
            let line = deck.lines[h.line].clone();
            self.code_edit = Some(CodeEdit { deck: d, line: h.line, text: line.clone(), seen: line, focused: false });
        }
        // La ligne ouverte : Entrée l'écrit, Échap l'abandonne.
        if let Some(mut e) = self.code_edit.take() {
            let row = lay.hits.iter().find(|h| h.line == e.line).map(|h| h.row);
            match row {
                Some(row) if e.deck == d => {
                    let te = egui::TextEdit::singleline(&mut e.text).font(FontId::monospace(lay.size)).desired_width(row.width()).text_color(TEXT);
                    let r = ui.put(row.expand2(Vec2::new(0.0, 2.0)), te);
                    if !e.focused {
                        r.request_focus();
                        e.focused = true;
                    }
                    if r.lost_focus() {
                        if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && e.text != e.seen {
                            self.code_write(d, e.line, e.seen, e.text, acts);
                        }
                    } else {
                        self.code_edit = Some(e);
                    }
                }
                _ if e.deck != d => self.code_edit = Some(e),
                _ => {}
            }
        }
    }

    /// Séquenceur 16 pas du set du deck `d` : les motifs simples deviennent des grilles à cliquer.
    #[allow(clippy::too_many_arguments)]
    fn steps_window(&mut self, ctx: &egui::Context, d: usize, path: &Path, name: &str, tracks: &[(String, bool)], fork: Option<(usize, PathBuf)>, acts: &mut Acts) {
        use crate::steps::{STEPS, from_steps, main_sound, replace, rows, to_steps};
        let new_set = self.steps_new[d];
        // Le deck dont on montre le code : celui du set, ou celui de sa copie de travail.
        let (sd, path) = match &fork {
            Some((k, p)) => (*k, p.as_path()),
            None => (d, path),
        };
        // Le fichier est relu souvent : l'éditeur, VS Code ou une sauvegarde le changent.
        let fresh = self.steps_src[d].as_ref().is_some_and(|(p, _, at)| p == path && at.elapsed() < Duration::from_millis(400));
        if !fresh {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            self.steps_src[d] = Some((path.to_path_buf(), text, Instant::now()));
        }
        let src = self.steps_src[d].as_ref().map(|(_, t, _)| t.clone()).unwrap_or_default();
        let on = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let head = on.then(|| ((self.shared.pos_now().rem_euclid(1.0)) * STEPS as f64) as usize);
        let screen = ctx.content_rect();
        let x = if self.left == d { screen.center().x + 8.0 } else { screen.left() + 16.0 };
        let mut open = true;
        let mut write: Option<(String, Vec<Option<String>>)> = None;
        egui::Window::new(RichText::new(format!("Séquenceur — {name} (deck {})", deck_letter(d))).color(GOLD))
            .open(&mut open)
            .default_pos(egui::pos2(x, screen.top() + 120.0))
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Modifier").small().color(DIM));
                    if ui.add(pill("SUR LE SET", !new_set, GOLD)).on_hover_text("Les coups posés changent le set qui joue, à la prochaine mesure").clicked() {
                        self.steps_new[d] = false;
                    }
                    let other = fork.as_ref().map(|(k, _)| format!("NOUVEAU SET → {}", deck_letter(*k))).unwrap_or_else(|| "NOUVEAU SET".into());
                    if ui
                        .add(pill(&other, new_set, TEAL))
                        .on_hover_text("Le premier coup posé copie le set (« … (copie).dj ») sur un deck libre, en face sur le crossfader (ou muet) : tu le prépares à côté, puis tu l'amènes")
                        .clicked()
                    {
                        self.steps_new[d] = true;
                    }
                });
                ui.label(
                    RichText::new(if new_set && fork.is_none() {
                        "Clic : pose ou enlève un coup · le premier coup crée la copie sur un deck libre, le set qui joue ne change pas"
                    } else if new_set {
                        "Clic : pose ou enlève un coup dans la copie · amène-la au crossfader (ou à son fader) quand elle est prête"
                    } else {
                        "Clic : pose ou enlève un coup · le motif est réécrit dans le fichier et joue à la prochaine mesure"
                    })
                    .small()
                    .color(DIM),
                );
                ui.add_space(4.0);
                let all = rows(&src);
                if all.is_empty() {
                    ui.label(RichText::new("Aucune piste dans ce set.").color(DIM));
                }
                const CELL: f32 = 22.0;
                for row in &all {
                    let full = if sd == 0 { row.name.clone() } else { format!("{}.{}", deck_letter(sd).to_ascii_lowercase(), row.name) };
                    let muted = tracks.iter().any(|(n, m)| *n == full && *m);
                    ui.horizontal(|ui| {
                        let label = RichText::new(&row.name).monospace().color(if muted { DIM } else { DECK[d] });
                        let r = ui.add_sized(Vec2::new(70.0, CELL), egui::Button::new(label).frame(false)).on_hover_text("Clic : coupe / rétablit la piste");
                        if r.clicked() {
                            acts.cmd(format!("{} {full}", if muted { "unmute" } else { "mute" }));
                        }
                        let Some(steps) = to_steps(&row.pattern) else {
                            let text = if row.pattern.chars().count() > 46 { format!("{}…", row.pattern.chars().take(46).collect::<String>()) } else { row.pattern.clone() };
                            ui.label(RichText::new(format!("\"{text}\"")).monospace().color(DIM))
                                .on_hover_text("Motif avancé (crochets, alternances, euclidiens…) : modifie-le dans ✎ CODE");
                            return;
                        };
                        let sound = main_sound(&steps, &row.name);
                        for (i, st) in steps.iter().enumerate() {
                            if i > 0 && i % 4 == 0 {
                                ui.add_space(5.0);
                            }
                            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
                            let p = ui.painter();
                            let base = if i % 4 == 0 { Color32::from_gray(52) } else { Color32::from_gray(38) };
                            let fill = match st {
                                Some(t) if *t == sound => DECK[d],
                                Some(_) => DECK[d].gamma_multiply(0.6),
                                None => base,
                            };
                            let fill = if muted && st.is_some() { fill.gamma_multiply(0.4) } else { fill };
                            p.rect_filled(rect.shrink(1.0), CornerRadius::same(3), fill);
                            if head == Some(i) {
                                p.rect_stroke(rect.shrink(0.5), CornerRadius::same(3), Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
                            } else if resp.hovered() {
                                p.rect_stroke(rect.shrink(0.5), CornerRadius::same(3), Stroke::new(1.0, TEXT), StrokeKind::Inside);
                            }
                            let resp = resp.on_hover_text(match st {
                                Some(t) => format!("pas {} : {t}", i + 1),
                                None => format!("pas {} : silence (clic : {sound})", i + 1),
                            });
                            if resp.clicked() {
                                let mut new = steps.clone();
                                new[i] = if st.is_some() { None } else { Some(sound.clone()) };
                                write = Some((row.name.clone(), new));
                            }
                        }
                        ui.add_space(6.0);
                        if ui.add(pill("×", false, DIM)).on_hover_text("Vider la piste (silence)").clicked() {
                            write = Some((row.name.clone(), vec![None; STEPS]));
                        }
                        ui.label(RichText::new(format!("\"{}\"", row.pattern)).small().monospace().color(DIM));
                    });
                }
            });
        if let Some((track, steps)) = write {
            // Affiché aussitôt, écrit ensuite (et relu dans 400 ms).
            if let Some(row) = rows(&src).into_iter().find(|r| r.name == track) {
                let text = replace(&src, &row, &from_steps(&steps));
                self.steps_src[d] = Some((path.to_path_buf(), text, Instant::now()));
            }
            acts.op(move |c, _| {
                if let Err(e) = c.steps_edit(d, new_set, &track, &steps) {
                    say(format!("  ✗ {e}"));
                }
            });
        }
        if !open {
            self.steps_open[d] = false;
        }
    }

    fn grid_window(&mut self, ctx: &egui::Context, d: usize, t: &TrackSnap, at: egui::Rect, acts: &mut Acts) {
        let l = deck_letter(d).to_ascii_lowercase();
        let mut open = true;
        egui::Window::new(RichText::new(format!("Grille du deck {}", deck_letter(d))).color(DECK[d]))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(at.left_top() + Vec2::new(24.0, at.height() * 0.55))
            .show(ctx, |ui| {
                let m = &t.meta;
                let how = if m.manual { "corrigée à la main" } else { "analyse automatique" };
                ui.label(RichText::new(format!("{:.2} bpm · 1er temps à {:.3} s · {how}", m.bpm, m.first_beat)).monospace());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Tempo :");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.grid_bpm[d]).hint_text(format!("{:.2}", m.bpm)).desired_width(70.0));
                    let typed = self.grid_bpm[d].trim().replace(',', ".").parse::<f64>().ok().filter(|b| (40.0..=300.0).contains(b));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if let Some(b) = typed
                        && (ui.button("Appliquer").clicked() || enter)
                    {
                        acts.cmd(format!("grid {l} bpm {b}"));
                        self.grid_bpm[d].clear();
                    }
                    if ui.button("×2").on_hover_text("Tempo doublé (analyse à la moitié)").clicked() {
                        acts.cmd(format!("grid {l} x2"));
                    }
                    if ui.button("÷2").on_hover_text("Tempo divisé par deux (analyse au double)").clicked() {
                        acts.cmd(format!("grid {l} /2"));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Premier temps :");
                    for (label, ms) in [("◀ 10 ms", -10), ("◀ 1", -1), ("1 ▶", 1), ("10 ms ▶", 10)] {
                        if ui.button(label).on_hover_text("Décale la grille (millisecondes)").clicked() {
                            acts.cmd(format!("grid {l} {ms:+}"));
                        }
                    }
                    if ui.add(pill("ICI", false, ORANGE)).on_hover_text("La position actuelle devient un premier temps de mesure").clicked() {
                        acts.cmd(format!("grid {l} here"));
                    }
                });
                ui.label(RichText::new("Arrête le morceau sur le coup de grosse caisse qui ouvre une mesure, puis ICI. La forme d'onde zoomée montre la grille ; c'est gardé pour les prochaines fois.").small().color(DIM));
            });
        if !open {
            self.grid_open[d] = false;
        }
    }

    /// La bibliothèque sera relue à la prochaine image (après une note ou un ajout à une liste).
    /// Le chiffre du tempo, réglable sur place : glisser vers le haut ou le bas (Maj : au centième),
    /// molette (Ctrl : au bpm entier), double-clic pour taper la valeur, clic droit pour l'arrondir.
    /// `who` : `DECKS` pour le maître, sinon le deck. Rend le tempo voulu.
    fn bpm_number(&mut self, ui: &mut Ui, who: usize, bpm: f32, size: f32, locked: Option<&str>) -> Option<f32> {
        if let Some((w, text)) = &mut self.bpm_edit
            && *w == who
        {
            let r = ui.add(egui::TextEdit::singleline(text).font(FontId::monospace(size * 0.75)).desired_width(size * 3.0).hint_text(format!("{bpm:.1}")));
            if self.bpm_focus {
                r.request_focus();
                self.bpm_focus = false;
            }
            if r.lost_focus() {
                let typed = text.trim().replace(',', ".").parse::<f32>().ok().filter(|b| b.is_finite() && *b > 0.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                self.bpm_edit = None;
                return if enter { typed } else { None };
            }
            return None;
        }
        let r = ui.add(egui::Label::new(RichText::new(format!("{bpm:.1}")).size(size).strong().monospace()).sense(Sense::click_and_drag()));
        if let Some(why) = locked {
            r.on_hover_text(why);
            return None;
        }
        let r = r.on_hover_cursor(egui::CursorIcon::ResizeVertical).on_hover_text(
            "Tempo : glisse vers le haut ou le bas (Maj : plus fin) · molette ±0,1 (Ctrl : ±1) · double-clic : taper la valeur · clic droit : arrondir",
        );
        let round = |b: f32| (b * 100.0).round() / 100.0;
        if r.double_clicked() {
            self.bpm_edit = Some((who, format!("{bpm:.2}")));
            self.bpm_focus = true;
            return None;
        }
        if r.secondary_clicked() {
            return Some(bpm.round());
        }
        if r.drag_started() {
            self.bpm_drag = bpm;
        }
        if r.dragged() {
            let dy = r.drag_delta().y;
            if dy != 0.0 {
                let rate = if ui.input(|i| i.modifiers.shift) { 0.01 } else { 0.05 };
                self.bpm_drag -= dy * rate;
                return Some(round(self.bpm_drag));
            }
            return None;
        }
        if r.hovered() {
            let (notches, coarse) = ui.input(|i| {
                let mut n = 0.0;
                for e in &i.events {
                    match e {
                        egui::Event::MouseWheel { unit, delta, .. } => {
                            let v = delta.y + delta.x;
                            n += if *unit == egui::MouseWheelUnit::Point { v / 50.0 } else { v };
                        }
                        egui::Event::Zoom(f) if *f != 1.0 => n += if *f > 1.0 { 1.0 } else { -1.0 },
                        _ => {}
                    }
                }
                (n, i.modifiers.ctrl || i.events.iter().any(|e| matches!(e, egui::Event::Zoom(_))))
            });
            self.bpm_wheel += notches;
            let whole = self.bpm_wheel.trunc();
            if whole != 0.0 {
                self.bpm_wheel -= whole;
                return Some(round(bpm + whole * if coarse { 1.0 } else { 0.1 }));
            }
        } else {
            self.bpm_wheel = 0.0;
        }
        None
    }

    fn refresh_rows(&mut self) {
        self.rows_key.0 = "\u{0}".into();
    }

    fn track_deck(
        &mut self,
        ui: &mut Ui,
        d: usize,
        t: &TrackSnap,
        ds: &DeckSnap,
        s: &Snap,
        acts: &mut Acts,
    ) {
        let v = ds.view;
        // Infos : tempo, tonalité, temps, phase.
        ui.horizontal(|ui| {
            let locked = (s.external && v.sync).then_some("Synchronisé sur l'horloge MIDI externe : coupe la sync pour régler son pitch");
            if let Some(b) = self.bpm_number(ui, d, v.bpm, 26.0, locked) {
                acts.op(move |c, sh| c.set_tempo(Some(d), b, sh));
            }
            let pct = if t.meta.bpm > 0.0 { (v.bpm as f64 / t.meta.bpm - 1.0) * 100.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{:+.1} %", pct)).small().color(DIM));
                ui.label(RichText::new(format!("{:.1} orig.", t.meta.bpm)).small().color(DIM));
            });
            ui.add_space(8.0);
            if let Some(k) = ds.key {
                let color = match ds.key_ok {
                    Some(true) => GREEN,
                    Some(false) => RED,
                    None => VIOLET,
                };
                let semis = if ds.semis != 0 { format!(" {:+}", ds.semis) } else { String::new() };
                egui::Frame::new().fill(color.gamma_multiply(0.2)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                    ui.label(RichText::new(format!("{}{semis}", k.camelot())).strong().color(color)).on_hover_text("Tonalité entendue (vert : se mixe avec ce qui joue, rouge : risque de fausse note)");
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let left = (t.secs - v.secs).max(0.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                    ui.label(RichText::new(format!("-{}", clock(left))).size(18.0).monospace().color(if left < 30.0 && v.playing { RED } else { TEXT }));
                    ui.label(RichText::new(clock(v.secs)).small().monospace().color(DIM));
                });
                phase_meter(ui, v.phase, v.bpm);
            });
        });
        ui.add_space(6.0);
        // Platine, transport et pitch.
        ui.horizontal(|ui| {
            let size = (ui.available_height() - 180.0).clamp(110.0, 190.0);
            self.platter(ui, d, size, v, t, acts);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                let btn = Vec2::new(70.0, 34.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_sized(btn, big("CUE", v.waiting, ORANGE))
                        .on_hover_text("À l'arrêt : pose le point de cue. En lecture : y revient")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.cue_point(d, sh));
                    }
                    let play = if v.playing { "⏸" } else { "▶" };
                    if ui.add_sized(btn, big(play, v.playing, GREEN)).clicked() {
                        acts.op(move |c, sh| c.play_deck(d, sh));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("SYNC", v.sync, BLUE))
                        .on_hover_text("Tempo et phase calés sur le maître")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.toggle_sync(d, None, sh));
                    }
                    if ui
                        .add_sized(small, pill("KEYLOCK", v.keylock, BLUE))
                        .on_hover_text("Le tempo change sans changer la hauteur")
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_keylock(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("KEY SYNC", ds.semis != 0, VIOLET))
                        .on_hover_text("Transpose pour s'accorder avec le morceau qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.key_match(d, sh));
                    }
                    if ui
                        .add_sized(small, pill("SLIP", ds.slip, BLUE))
                        .on_hover_text(
                            "En sortant d'une boucle, le morceau reprend où il en serait",
                        )
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_slip(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(46.0, 24.0);
                    let jump = s.loop_size.max(4.0) * 4.0;
                    if ui
                        .add_sized(small, pill("◀◀", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en arrière"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, -jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("▶▶", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en avant"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("MIX", s.mixing, ORANGE))
                        .on_hover_text("Transition automatique vers ce deck depuis celui qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| mix_into(c, d, sh));
                    }
                });
                // Stems : voix, batterie, basse, mélodie (clic : coupe / rétablit ; clic droit : seul).
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    match v.stems {
                        Some(g) => {
                            const LABELS: [&str; 4] = ["VOIX", "BATT", "BASSE", "MÉLO"];
                            const COLORS: [Color32; 4] = [VIOLET, ORANGE, RED, BLUE];
                            let solo = |k: usize| (0..4).all(|i| (g[i] > 0.5) == (i == k));
                            for k in 0..4 {
                                let name = crate::stems::NAMES[k];
                                let r = ui
                                    .add_sized(Vec2::new(35.0, 24.0), pill(LABELS[k], g[k] > 0.5, COLORS[k]))
                                    .on_hover_text(format!("{name} : clic pour couper ou rétablir, clic droit pour l'écouter seule (re-clic droit : tout)"));
                                if r.clicked() {
                                    acts.op(move |c, sh| c.toggle_stem(d, k, sh));
                                } else if r.secondary_clicked() {
                                    let want: [Option<f32>; 4] = if solo(k) { [Some(1.0); 4] } else { std::array::from_fn(|i| Some(if i == k { 1.0 } else { 0.0 })) };
                                    acts.op(move |c, sh| c.set_stems(d, want, sh));
                                }
                            }
                        }
                        None => {
                            let job = s.stems_job.as_ref().filter(|p| p.path == t.path);
                            let (label, tip) = match job {
                                Some(p) => (
                                    p.frac.map_or_else(|| "STEMS …".to_string(), |f| format!("STEMS {:.0} %", f * 100.0)),
                                    format!("{} en cours, en fond : la musique continue", p.stage),
                                ),
                                None if s.stems_waiting.contains(&t.path) => ("STEMS (en attente)".into(), "Dans la file de séparation".into()),
                                None => (
                                    "STEMS".into(),
                                    "Sépare le morceau en voix, batterie, basse et mélodie (en fond, gardé en cache). La première fois, Platine télécharge le séparateur (290 Mo)".into(),
                                ),
                            };
                            if ui.add_sized(Vec2::new(148.0, 24.0), pill(&label, job.is_some(), VIOLET)).on_hover_text(tip).clicked() && job.is_none() {
                                acts.op(move |c, sh| c.stems_deck(d, sh));
                            }
                        }
                    }
                });
                // Capture de la phrase en cours (pad ou set .dj) et transcription en code.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let bars = self.capture_bars;
                    let r = ui.add_sized(Vec2::new(84.0, 22.0), pill(&format!("⤓ CAPT {bars}m"), false, TEAL)).on_hover_text(format!(
                        "Capture la phrase de {bars} mesure(s) en cours, prise dans le fichier (avec les stems tels que tu les entends) :\nclic : boucle calée sur le premier pad libre · clic droit : sample et piste du set .dj chargé\nmolette : longueur (1 à 16 mesures) · en console : `capture {} {bars} voix`",
                        deck_letter(d).to_ascii_lowercase()
                    ));
                    if r.hovered() {
                        let wheel: f32 = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y) } else { None }).sum());
                        const LENS: [u32; 5] = [1, 2, 4, 8, 16];
                        let i = LENS.iter().position(|l| *l == bars).unwrap_or(2);
                        if wheel > 0.0 {
                            self.capture_bars = LENS[(i + 1).min(LENS.len() - 1)];
                        } else if wheel < 0.0 {
                            self.capture_bars = LENS[i.saturating_sub(1)];
                        }
                    }
                    if r.clicked() {
                        acts.op(move |c, sh| c.capture(d, bars, None, crate::live::CaptureTo::Pad(None), sh));
                    } else if r.secondary_clicked() {
                        acts.op(move |c, sh| c.capture(d, bars, None, crate::live::CaptureTo::Set, sh));
                    }
                    if ui
                        .add_sized(Vec2::new(61.0, 22.0), pill("→ CODE", false, GOLD))
                        .on_hover_text(format!("Du morceau au code : la batterie et la basse de la phrase en cours ({bars} mesures) écrites en set .dj, calé sur ce morceau et chargé sur un deck libre (stems calculés au besoin)"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.transcribe(d, bars, sh));
                    }
                });
            });
            // Pitch.
            let pct = if t.meta.bpm > 0.0 {
                ((v.bpm as f64 / t.meta.bpm - 1.0) * 100.0) as f32
            } else {
                0.0
            };
            if let Some(nv) = vfader(
                ui,
                ui.scope_id().with(("pitch", d)),
                (pct + 8.0) / 16.0,
                Vec2::new(30.0, (ui.available_height() - 180.0).clamp(110.0, 190.0)),
                DECK[d],
                true,
            ) {
                let p = nv * 16.0 - 8.0;
                let sync = v.sync;
                acts.op(move |c, sh| {
                    if sync {
                        c.toggle_sync(d, Some(false), sh);
                    }
                    c.deck_cmd(d, DeckOp::Pitch(p as f64 / 100.0));
                });
            }
        });
        ui.add_space(6.0);
        self.pads(ui, d, t, ds, acts);
    }

    /// Platine : disque qui tourne avec la lecture ; on l'attrape pour pousser, retenir ou se déplacer.
    fn platter(
        &mut self,
        ui: &mut Ui,
        d: usize,
        size: f32,
        v: DeckView,
        t: &TrackSnap,
        acts: &mut Acts,
    ) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::drag());
        let p = ui.painter_at(rect);
        let c = rect.center();
        let r = size / 2.0 - 2.0;
        p.circle_filled(c, r, Color32::from_rgb(16, 17, 21));
        for k in 1..7 {
            p.circle_stroke(
                c,
                r * (0.42 + k as f32 * 0.08),
                Stroke::new(1.0, Color32::from_rgb(28, 30, 36)),
            );
        }
        // Anneau de progression.
        if t.secs > 0.0 {
            let frac = (v.secs / t.secs).clamp(0.0, 1.0) as f32;
            arc(
                &p,
                c,
                r,
                -std::f32::consts::FRAC_PI_2,
                -std::f32::consts::FRAC_PI_2 + frac * std::f32::consts::TAU,
                Stroke::new(4.0, DECK[d]),
            );
        }
        p.circle_filled(c, r * 0.32, DECK[d].gamma_multiply(0.85));
        p.circle_filled(c, 3.0, BG);
        // 33 ⅓ tours par minute.
        let angle =
            (v.secs * 33.333 / 60.0 * std::f64::consts::TAU) as f32 - std::f32::consts::FRAC_PI_2;
        let dir = Vec2::new(angle.cos(), angle.sin());
        p.line_segment(
            [c + dir * r * 0.34, c + dir * r * 0.95],
            Stroke::new(3.0, Color32::WHITE),
        );
        let vinyl = self.vinyl;
        if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let a = (pos.y - c.y).atan2(pos.x - c.x);
            match self.jog[d] {
                Some(prev) => {
                    let mut delta = a - prev;
                    if delta > std::f32::consts::PI {
                        delta -= std::f32::consts::TAU;
                    } else if delta < -std::f32::consts::PI {
                        delta += std::f32::consts::TAU;
                    }
                    if vinyl {
                        // Un tour de disque = 1,8 s de musique (33 ⅓ tours par minute).
                        let at = (self.scratch_at[d].unwrap_or(v.secs) + delta as f64 / std::f64::consts::TAU * 1.8).clamp(0.0, t.secs);
                        self.scratch_at[d] = Some(at);
                        self.jog[d] = Some(a);
                        acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                    } else {
                        let steps = (delta.to_degrees() / 3.0).round() as i32;
                        if steps != 0 {
                            acts.op(move |c, sh| c.jog(d, steps, sh));
                            self.jog[d] = Some(a);
                        }
                    }
                }
                None => {
                    self.jog[d] = Some(a);
                    if vinyl {
                        // La main se pose : le disque s'arrête sous elle.
                        let at = v.secs;
                        self.scratch_at[d] = Some(at);
                        acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                    }
                }
            }
        } else if self.jog[d].take().is_some() && self.scratch_at[d].take().is_some() {
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(None)));
        }
        resp.on_hover_text(if vinyl {
            "VINYL : attrape le disque pour scratcher (le son suit ta main) ; lâche-le, il repart (en SLIP : là où il en serait)"
        } else {
            "Attrape le disque : en lecture, pousse ou retient ; à l'arrêt, avance ou recule"
        });
    }

    fn pads(&mut self, ui: &mut Ui, d: usize, t: &TrackSnap, ds: &DeckSnap, acts: &mut Acts) {
        let secs = t.parts.as_deref().map(crate::edit::sections).unwrap_or_default();
        if self.edits[d].0 != t.path || self.edits[d].1.len() != secs.len() {
            self.edits[d] = (t.path.clone(), vec![1; secs.len()]);
        }
        ui.horizontal(|ui| {
            for (m, label) in [
                (PadMode::Hot, "HOT CUE"),
                (PadMode::Loop, "LOOP"),
                (PadMode::Roll, "ROLL"),
                (PadMode::Repeat, "REPEAT"),
                (PadMode::Fx, "FX"),
                (PadMode::Edit, "EDIT"),
                (PadMode::Accords, "ACCORDS"),
            ] {
                if ui.add(pill(label, self.pads[d] == m, DECK[d])).clicked() {
                    self.pads[d] = m;
                }
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match self.pads[d] {
                    PadMode::Loop => {
                        if ui.add(pill("×2", false, DIM)).clicked() {
                            acts.op(move |c, sh| c.scale_loop(d, 2.0, sh));
                        }
                        if ui.add(pill("½", false, DIM)).clicked() {
                            acts.op(move |c, sh| c.scale_loop(d, 0.5, sh));
                        }
                        let state = if ds.view.looping {
                            format!("boucle {}", beats_txt(ds.view.loop_beats))
                        } else {
                            "pas de boucle".into()
                        };
                        ui.label(RichText::new(state).small().color(if ds.view.looping {
                            GREEN
                        } else {
                            DIM
                        }));
                    }
                    PadMode::Edit => {
                        let amounts = self.edits[d].1.clone();
                        let words: Vec<String> = amounts
                            .iter()
                            .enumerate()
                            .filter(|(_, k)| **k != 1)
                            .flat_map(|(i, k)| [format!("{}", i + 1), if *k == 0 { "0".to_string() } else { format!("x{k}") }])
                            .collect();
                        let changed = !words.is_empty();
                        if ui
                            .add_enabled(changed, pill("CRÉER", changed, GREEN))
                            .on_hover_text("Rend l'edit (en fond) en FLAC dans « Edits Platine », avec la même grille ; chargé sur ce deck s'il ne joue pas, sinon sur un deck libre")
                            .clicked()
                        {
                            acts.op(move |c, sh| c.edit_track(d, &words.iter().map(String::as_str).collect::<Vec<_>>(), sh));
                            self.edits[d].1.fill(1);
                        }
                        if ui.add(pill("COURT", false, DIM)).on_hover_text("Edit court : intro, breaks et outro ramenés à 8 mesures").clicked() {
                            acts.op(move |c, sh| c.edit_track(d, &["court"], sh));
                        }
                        if ui.add(pill("LONG", false, DIM)).on_hover_text("Edit long (extended) : intro et outro doublées, pour mixer plus longtemps").clicked() {
                            acts.op(move |c, sh| c.edit_track(d, &["long"], sh));
                        }
                        let total: u32 = secs.iter().map(|s| s.bars).sum();
                        let bars: u32 = secs.iter().zip(&amounts).map(|(s, k)| s.bars * *k as u32).sum();
                        let txt = if changed { format!("{total} → {bars} mes.") } else { format!("{total} mes.") };
                        ui.label(RichText::new(txt).small().color(if changed { GREEN } else { DIM }));
                    }
                    PadMode::Accords => {
                        use crate::clavier::Harm;
                        let cur = self.keys_harm;
                        for (h, label, tip) in [
                            (Harm::Accords, "ACCORDS", "Chaque touche du clavier MIDI joue l'accord de son degré dans la tonalité du morceau"),
                            (Harm::Gamme, "GAMME", "Une touche hors de la gamme du morceau joue la note voisine : plus de fausse note"),
                            (Harm::Libre, "LIBRE", "Chaque touche joue sa note"),
                        ] {
                            if ui.add(pill(label, cur == Some(h), VIOLET)).on_hover_text(tip).clicked() {
                                acts.op(move |c, sh| c.keys_harm(h, None, sh));
                            }
                        }
                        let txt = match ds.key {
                            Some(k) => format!("{} ({}) · clavier :", k.name(), k.camelot()),
                            None => "clavier :".into(),
                        };
                        ui.label(RichText::new(txt).small().color(DIM));
                    }
                    PadMode::Fx => {
                        let mut amt = ds.fx.2;
                        if ds.fx.0 != 0
                            && ui
                                .add(egui::Slider::new(&mut amt, 0.0..=1.0).show_value(false))
                                .changed()
                        {
                            let kind = ds.fx.0;
                            acts.op(move |c, _| c.set_fx(d, kind, None, Some(amt)));
                        }
                    }
                    _ => {}
                },
            );
        });
        let avail = ui.available_width();
        let gap = 6.0;
        let pad_w = ((avail - gap * 3.0) / 4.0).max(40.0);
        let pad_h = ((ui.available_height() - gap) / 2.0).clamp(34.0, 64.0);
        let pad = Vec2::new(pad_w, pad_h);
        for row in 0..2 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..4 {
                    let i = row * 4 + col;
                    match self.pads[d] {
                        PadMode::Hot => {
                            let (label, color, set) = match (t.meta.hot[i], ds.auto[i]) {
                                (Some(secs), _) => {
                                    (format!("{}\n{}", i + 1, clock(secs)), GREEN, true)
                                }
                                (None, Some((secs, part))) => (
                                    format!("{}  {}\n{}", i + 1, part.label(), clock(secs)),
                                    TEAL,
                                    true,
                                ),
                                _ => (format!("{}", i + 1), PAD_OFF, false),
                            };
                            let r = pad_button(ui, pad, &label, color, set);
                            if r.clicked() {
                                acts.op(move |c, sh| c.hot(d, i + 1, sh));
                            }
                            if r.secondary_clicked() {
                                acts.op(move |c, _| c.hot_delete(d, i + 1));
                            }
                            r.on_hover_text(if set {
                                "Clic : saute au cue · clic droit : l'efface"
                            } else {
                                "Clic : pose un hot cue ici"
                            });
                        }
                        PadMode::Loop => {
                            const SIZES: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
                            let b = SIZES[i];
                            let on = ds.view.looping && (ds.view.loop_beats - b).abs() < 1e-3;
                            if pad_button(
                                ui,
                                pad,
                                &beats_txt(b),
                                if on { GREEN } else { PAD_OFF },
                                on,
                            )
                            .clicked()
                            {
                                acts.op(move |c, sh| {
                                    if sh.deck(d).looping && !on {
                                        c.toggle_loop(d, b, sh); // sortie de l'ancienne boucle
                                    }
                                    c.toggle_loop(d, b, sh);
                                });
                            }
                        }
                        PadMode::Roll => {
                            const SIZES: [f32; 8] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
                            let b = SIZES[i];
                            let on = ds.view.rolling && (ds.view.loop_beats - b).abs() < 1e-3;
                            let r = pad_button(
                                ui,
                                pad,
                                &beats_txt(b),
                                if on { ORANGE } else { PAD_OFF },
                                on,
                            );
                            if r.is_pointer_button_down_on() && self.rolling.is_none() {
                                self.rolling = Some(d);
                                acts.op(move |c, sh| c.roll(d, b, sh));
                            }
                        }
                        // Repeat : 5 tailles de beat repeat (tenues), le freeze et le reverse (tenus), le stutter.
                        PadMode::Repeat => match i {
                            0..=4 => {
                                let b = [0.25f32, 0.5, 1.0, 2.0, 4.0][i];
                                let on = ds.view.rolling && (ds.view.loop_beats - b).abs() < 1e-3;
                                let r = pad_button(ui, pad, &format!("⟲ {}", beats_txt(b)), if on { VIOLET } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.rolling.is_none() {
                                    self.rolling = Some(d);
                                    acts.op(move |c, sh| c.repeat(d, b, sh));
                                }
                            }
                            5 => {
                                let on = ds.view.frozen;
                                let r = pad_button(ui, pad, "❄ FREEZE", if on { TEAL } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.freezing.is_none() {
                                    self.freezing = Some(d);
                                    acts.op(move |c, sh| c.freeze(d, Some(true), sh));
                                }
                            }
                            6 => {
                                let on = ds.view.reversed;
                                let r = pad_button(ui, pad, "◀◀ REVERSE", if on { RED } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.reversing.is_none() {
                                    self.reversing = Some(d);
                                    acts.op(move |c, sh| c.reverse(d, Some(true), sh));
                                }
                                r.on_hover_text("Maintiens : le morceau est lu à l'envers ; lâche, il reprend là où il en serait (Alt+V tenu, `reverse a`)");
                            }
                            _ => {
                                let r = pad_button(ui, pad, "STUTTER", ORANGE, false);
                                if r.clicked() || r.secondary_clicked() {
                                    let n = if r.clicked() { 4.0 } else { 8.0 };
                                    acts.op(move |c, sh| c.stutter(d, n, sh));
                                }
                                r.on_hover_text("Clic : stutter sur 4 temps · clic droit : sur 8 temps");
                            }
                        },
                        PadMode::Edit => match secs.get(i) {
                            Some(s) => {
                                use crate::structure::Part;
                                let k = self.edits[d].1[i];
                                let color = match s.part {
                                    Part::Intro | Part::Outro => TEAL,
                                    Part::Main => BLUE,
                                    Part::Break => VIOLET,
                                    Part::Drop => ORANGE,
                                };
                                let what = match k {
                                    0 => "✕ coupé".to_string(),
                                    k => format!("×{k}"),
                                };
                                let label = format!("{}  {} · {what}\nm.{}–{} ({})", i + 1, s.part.label(), s.bar + 1, s.bar + s.bars, s.bars);
                                let r = pad_button(ui, pad, &label, if k == 0 { RED } else { color }, k == 2);
                                if r.clicked() {
                                    self.edits[d].1[i] = match k {
                                        1 => 2,
                                        2 => 0,
                                        _ => 1,
                                    };
                                } else if r.secondary_clicked() {
                                    self.edits[d].1[i] = 1;
                                }
                                r.on_hover_text("Clic : ×1 → ×2 → coupée · clic droit : ×1 · puis CRÉER");
                            }
                            None => {
                                let more = if i == 7 && secs.len() > 8 { format!("+{} (`edit {}`)", secs.len() - 7, deck_letter(d).to_ascii_lowercase()) } else { String::new() };
                                pad_button(ui, pad, &more, PAD_OFF, false);
                            }
                        },
                        PadMode::Accords => match ds.key.map(|k| crate::clavier::pad_chords(&k)) {
                            Some(list) => {
                                let (roman, name, _) = &list[i];
                                let held = self.chording == Some((d, i));
                                let color = match i {
                                    0 | 7 => GREEN,
                                    3 | 4 => BLUE,
                                    _ => VIOLET,
                                };
                                let r = pad_button(ui, pad, &format!("{roman}\n{}", chord_human(name)), if held { GOLD } else { color }, held);
                                if r.is_pointer_button_down_on() && self.chording.is_none() {
                                    self.chording = Some((d, i));
                                    acts.op(move |c, sh| c.keys_chord(d, i, true, sh));
                                }
                                r.on_hover_text("Maintiens le pad : l'accord joue sur la piste du clavier (une piste `accords` est créée dans le set .dj au besoin) ; avec `clavier rec 4`, il s'écrit dans le code");
                            }
                            None => {
                                pad_button(ui, pad, if i == 0 { "tonalité\ninconnue" } else { "" }, PAD_OFF, false);
                            }
                        },
                        PadMode::Fx => {
                            let fx = ds.fx.0;
                            let (label, on, color) = match i {
                                0 => ("GATE", fx == 1, VIOLET),
                                1 => ("FLANGER", fx == 2, VIOLET),
                                2 => ("ÉCHO", ds.echo > 0.0, BLUE),
                                3 => ("ÉCHO OUT", false, BLUE),
                                4 => ("BRAKE", false, RED),
                                5 => ("SPINBACK", false, RED),
                                6 => ("FILTRE ×", ds.strip.filter != 0.0, TEAL),
                                _ => ("KILL BASSES", ds.strip.eq[0] < 0.01, RED),
                            };
                            if pad_button(ui, pad, label, if on { color } else { PAD_OFF }, on)
                                .clicked()
                            {
                                match i {
                                    0 => acts.op(move |c, _| {
                                        c.set_fx(d, if fx == 1 { 0 } else { 1 }, None, None)
                                    }),
                                    1 => acts.op(move |c, _| {
                                        c.set_fx(d, if fx == 2 { 0 } else { 2 }, None, None)
                                    }),
                                    2 => acts.op(move |c, _| c.toggle_echo(d)),
                                    3 => acts.op(move |c, sh| c.echo_out(d, sh)),
                                    4 => acts.op(move |c, sh| c.brake(d, 2.0, sh)),
                                    5 => acts.op(move |c, sh| c.spinback(d, 1.0, sh)),
                                    6 => acts.op(move |c, _| c.set_deck_filter(d, 0.0)),
                                    _ => acts.op(move |c, _| c.toggle_deck_kill(d, 0)),
                                }
                            }
                        }
                    }
                }
            });
        }
    }

    fn mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        panel_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| ui.label(RichText::new("MIXER").small().strong().color(DIM)));
            // Fenêtre minuscule (réduite, ou pas encore affichée) : jamais de taille négative.
            let strips_h = (ui.available_height() - 126.0).max(0.0);
            ui.horizontal(|ui| {
                let w = ((ui.available_width() - 40.0) / 2.0).max(0.0);
                let (l, r) = (self.left, self.right);
                ui.allocate_ui(Vec2::new(w, strips_h), |ui| {
                    self.strip(ui, l, &s.decks[l], s, acts)
                });
                // Master : filtre et vumètres.
                ui.allocate_ui(Vec2::new(28.0, strips_h), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("MST").small().color(DIM));
                        meter_v(
                            ui,
                            self.master.0.max(self.master.1),
                            Vec2::new(10.0, (strips_h - 40.0).max(60.0)),
                        );
                    });
                });
                ui.allocate_ui(Vec2::new(w, strips_h), |ui| {
                    self.strip(ui, r, &s.decks[r], s, acts)
                });
            });
            // Crossfader.
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(deck_letter(self.left)).color(DECK[self.left]));
                let w = ui.available_width() - 22.0;
                if let Some(nv) = hfader(ui, ui.scope_id().with("xf"), s.xf, Vec2::new(w, 30.0)) {
                    acts.op(move |c, _| c.set_xf(nv, 0.0));
                }
                ui.label(RichText::new(deck_letter(self.right)).color(DECK[self.right]));
            });
            // Transitions en un geste, du morceau qui joue vers l'autre deck prêt.
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
                ui.spacing_mut().button_padding = Vec2::new(3.0, 1.0);
                let bars = self.tr_bars;
                let essai = self.rehearse_mode;
                let (rendering, heard) = s.rehearse;
                let label = match (rendering, heard) {
                    (true, _) => "🎧 ESSAI …".to_string(),
                    (_, Some(p)) => format!("🎧 ESSAI {} %", p / 10),
                    _ => "🎧 ESSAI".to_string(),
                };
                let r = ui.add(pill_sized(&label, essai || heard.is_some(), TEAL, 10.5)).on_hover_text(if heard.is_some() {
                    "Répétition dans le casque — clic : l'arrêter"
                } else if essai {
                    "Mode essai : un bouton de transition la rend depuis l'état d'ici et la joue dans le casque, la salle n'entend rien — clic : retour au mode normal"
                } else {
                    "Mode essai : répéter une transition dans le casque avant de la lancer pour de vrai (rendue en quelques secondes ; sans casque, écrite en WAV)"
                });
                if r.clicked() {
                    if heard.is_some() {
                        acts.op(|c, _| c.rehearse_stop());
                    } else {
                        self.rehearse_mode = !essai;
                    }
                }
                let tips = [
                    ("AUTO", "auto", "Platine choisit la transition qui va le mieux aux deux morceaux (tempo, tonalité, énergie, structure)"),
                    ("FONDU", "fondu", "Fondu au crossfader, basses échangées à mi-chemin"),
                    ("BASSES", "basses", "Le suivant entre plein sans basses, les basses passent d'un coup sur le « 1 » de la mi-temps"),
                    ("FILTRE", "filtre", "Le sortant monte en passe-haut pendant le fondu"),
                    ("ÉCHO", "echo", "Écho sur le dernier temps, le suivant tombe sur le « 1 »"),
                    ("BOUCLE", "boucle", "Le sortant se fige en boucle qui raccourcit (1 → ½ → ¼ mesure) et s'efface"),
                    ("ROLL", "roll", "Roll qui s'accélère sur une mesure, puis le suivant claque sur le « 1 »"),
                    ("DROP", "drop", "Une mesure de montée, puis le suivant entre directement dans son drop"),
                    ("HACHE", "hachage", "Gate en croches de plus en plus marqué sur le sortant pendant que le suivant monte"),
                    ("JET", "jet", "Le flanger du master balaie le sortant, puis le suivant"),
                    ("REVERB", "reverb", "La reverb du master monte, le suivant entre quand elle se coupe"),
                    ("PONT", "pont", "Tempos différents : le tempo glisse vers celui du suivant pendant le fondu (keylock)"),
                    ("STEMS", "stems", "Couche par couche : le suivant entre par sa batterie, puis prend la basse, la mélodie et la voix (il faut ses stems)"),
                    ("FREIN", "frein", "Une mesure de freinage de platine, puis le suivant"),
                    ("SPIN", "spinback", "Spinback, puis le suivant sur la mesure d'après"),
                    ("COUPE", "coupure", "Coupure nette sur la prochaine mesure"),
                ];
                for (label, kind, tip) in tips {
                    let long = matches!(kind, "fondu" | "basses" | "filtre" | "boucle" | "hachage" | "jet" | "reverb" | "pont" | "stems");
                    let tip = if long { format!("{tip} — sur {bars} mesures") } else { tip.to_string() };
                    let tip = if essai { format!("Essai dans le casque — {tip}") } else { tip };
                    if ui.add(pill_sized(label, false, if essai { TEAL } else if kind == "auto" { GREEN } else if long { ORANGE } else { VIOLET }, 10.5)).on_hover_text(tip).clicked() {
                        acts.op(move |c, sh| {
                            if essai {
                                c.rehearse(kind, (None, None), long.then_some(bars), sh);
                            } else {
                                c.transition(kind, (None, None), long.then_some(bars), sh);
                            }
                        });
                    }
                }
                let r = ui
                    .add(pill_sized(&format!("{bars} m"), false, DIM, 10.5))
                    .on_hover_text("Longueur des transitions longues (orange) — clic : suivante, clic droit : précédente");
                const LENS: [f32; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
                let i = LENS.iter().position(|l| *l == bars).unwrap_or(2);
                if r.clicked() {
                    self.tr_bars = LENS[(i + 1) % LENS.len()];
                } else if r.secondary_clicked() {
                    self.tr_bars = LENS[(i + LENS.len() - 1) % LENS.len()];
                }
                let on = s.mashup.is_some();
                let r = ui.add(pill_sized("◆ MASHUP", on, GOLD, 10.5)).on_hover_text(if on {
                    "Mashup en cours — clic : chaque morceau retrouve toutes ses couches".to_string()
                } else {
                    "La voix d'un morceau sur l'instru de l'autre : tempo, tonalité et phrase calés (stems calculés au besoin) — clic droit : idées dans la bibliothèque".to_string()
                });
                if r.clicked() {
                    acts.op(move |c, sh| if on { c.mashup_off() } else { c.mashup(None, None, sh) });
                } else if r.secondary_clicked() {
                    acts.op(|c, sh| c.mashup_ideas(None, sh));
                }
                let pb = (bars as u32).clamp(4, 32);
                if ui
                    .add(pill_sized("⌬ PONT CODÉ", false, TEAL, 10.5))
                    .on_hover_text(format!(
                        "Un set .dj écrit pour l'occasion fait le pont sur {pb} mesures : il rejoue la batterie, la basse et les accords du morceau qui part, puis ceux du suivant qui entre dessous (accord pivot si les tonalités se heurtent ; stems calculés au besoin)"
                    ))
                    .clicked()
                {
                    acts.op(move |c, sh| c.bridge(None, None, pb, sh));
                }
                let mb = (bars as u32).clamp(2, 8);
                let r = ui.add(pill_sized("▲ MONTÉE", s.montee, RED, 10.5)).on_hover_text(if s.montee {
                    "Montée en cours — clic : l'annuler".to_string()
                } else {
                    format!("Une montée codée de {mb} mesures (caisse claire qui se resserre, riser, un temps de silence) qui finit pile sur le prochain drop du morceau qui s'entend ; le morceau monte au passe-haut et revient au drop")
                });
                if r.clicked() {
                    let on = s.montee;
                    acts.op(move |c, sh| {
                        if on {
                            c.montee_stop(sh);
                        } else {
                            c.montee(None, mb, sh);
                        }
                    });
                }
                if s.mixing && ui.add(pill("✕ ANNULER", true, RED)).on_hover_text("Arrête la transition en cours").clicked() {
                    acts.op(|c, _| c.mix_cancel());
                }
            });
            if let Some((text, score)) = &s.coach {
                let col = if *score >= 8.0 { GREEN } else if *score >= 5.0 { GOLD } else { RED };
                let first = text.lines().next().unwrap_or("");
                let tips: Vec<&str> = text.lines().skip(1).map(|l| l.trim_start().trim_start_matches("→ ")).collect();
                let r = ui.label(RichText::new(format!("◆ {first}")).small().color(col));
                if !tips.is_empty() {
                    r.on_hover_text(tips.join("\n"));
                    ui.label(RichText::new(format!("→ {}", tips[0])).small().color(DIM));
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("filtre master").small().color(DIM));
                if let Some(nv) = knob(
                    ui,
                    ui.scope_id().with("mfilter"),
                    s.filter,
                    -1.0,
                    1.0,
                    0.0,
                    TEAL,
                    26.0,
                ) {
                    acts.op(move |c, _| c.set_filter(nv));
                }
            });
        });
    }

    fn strip(&mut self, ui: &mut Ui, d: usize, ds: &DeckSnap, s: &Snap, acts: &mut Acts) {
        // Colonne de boutons (gain, EQ, filtre) et, à côté, le fader de volume sur toute la hauteur.
        let full_h = ui.available_height();
        ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(deck_letter(d)).size(16.0).strong().color(DECK[d]));
            if s.has_cue {
                let letter = deck_letter(d).to_ascii_lowercase().to_string();
                if ui.add(pill("🎧", ds.cue_on, ORANGE)).on_hover_text("Pré-écoute au casque").clicked() {
                    acts.op(move |c, _| c.cue(&letter));
                }
            }
        });
        let k = ((full_h - 30.0) / 5.0 - 8.0).clamp(20.0, 32.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let row = |ui: &mut Ui, name: &str, red: bool, hover: &str| {
                    ui.add(egui::Label::new(RichText::new(name).small().color(if red { RED } else { DIM })).sense(Sense::click())).on_hover_text(hover)
                };
                ui.horizontal(|ui| {
                    if let Some(nv) = knob(ui, ui.scope_id().with(("gain", d)), ds.trim, -12.0, 12.0, 0.0, TEXT, k) {
                        acts.op(move |c, _| c.set_trim(d, nv));
                    }
                    row(ui, "GAIN", false, "Niveau d'entrée (±12 dB) · double-clic : 0");
                });
                for (band, name) in [(2usize, "HIGH"), (1, "MID"), (0, "LOW")] {
                    let g = ds.strip.eq[band];
                    let killed = g < 0.01;
                    ui.horizontal(|ui| {
                        if let Some(nv) = knob(ui, ui.scope_id().with(("eq", d, band)), g, 0.0, 1.5, 1.0, if killed { RED } else { DECK[d] }, k) {
                            acts.op(move |c, _| c.set_deck_eq(d, band, nv));
                        }
                        if row(ui, name, killed, "Clic : coupe / rétablit la bande (kill) · double-clic sur le bouton : neutre").clicked() {
                            acts.op(move |c, _| c.toggle_deck_kill(d, band));
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if let Some(nv) = knob(ui, ui.scope_id().with(("filtre", d)), ds.strip.filter, -1.0, 1.0, 0.0, TEAL, k) {
                        acts.op(move |c, _| c.set_deck_filter(d, nv));
                    }
                    row(ui, "FILTRE", false, "À gauche passe-bas, à droite passe-haut · double-clic : neutre");
                });
            });
            let h = (full_h - 30.0).max(60.0);
            meter_v(ui, self.meters[d], Vec2::new(8.0, h));
            if let Some(nv) = vfader(ui, ui.scope_id().with(("vol", d)), ds.strip.vol, Vec2::new(26.0, h), DECK[d], false) {
                acts.op(move |c, _| c.set_vol(d, nv));
            }
        });
        });
    }

    // ─── Bibliothèque ───────────────────────────────────────────────────────

    fn library(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        // Le panneau prend exactement la hauteur choisie, quel que soit l'onglet : le contenu
        // est dessiné dans une zone fixe, rognée. S'il débordait, egui agrandirait le panneau
        // à chaque image (jusqu'à cacher les decks).
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        inner.shrink_clip_rect(rect);
        let ui = &mut inner;
        match self.tab {
            Tab::Tracks => self.tracks_tab(ui, s, acts),
            Tab::Queue => self.queue_tab(ui, s, acts),
            Tab::Pilot => self.pilot_tab(ui, s, acts),
            Tab::Spotify => self.spotify_tab(ui, s, acts),
            Tab::Achats => self.achats_tab(ui, s, acts),
            Tab::Requests => self.requests_tab(ui, s, acts),
            Tab::Sampler => self.sampler_tab(ui, s, acts),
            Tab::Fx => self.fx_tab(ui, s, acts),
            Tab::Timeline => self.timeline_tab(ui, s, acts),
            Tab::Sets => self.sets_tab(ui, s, acts),
        }
    }

    /// Onglets, en tête de chaque panneau.
    fn tabs(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let waiting = s.requests.as_ref().map_or(0, |(_, r)| r.iter().filter(|r| !r.played).count());
        let req = if waiting > 0 { format!("DEMANDES ({waiting})") } else { "DEMANDES".into() };
        let sampler = if self.sampling.is_some() { "SAMPLER ●".to_string() } else { "SAMPLER".into() };
        let on = s.mfx.iter().filter(|u| u.0).count();
        let fx = if on > 0 { format!("EFFETS ({on})") } else { "EFFETS".into() };
        let queue = if s.queue_len > 0 { format!("FILE ({})", s.queue_len) } else { "FILE".into() };
        let achats = if s.achats.is_empty() { "ACHATS".to_string() } else { format!("ACHATS ({})", s.achats.len()) };
        for (tab, label, color) in [(Tab::Tracks, "MORCEAUX".to_string(), DECK[0]), (Tab::Queue, queue, GOLD), (Tab::Pilot, if s.pilot.is_some() { "PILOTE ●".into() } else { "PILOTE".into() }, GREEN), (Tab::Spotify, "SPOTIFY".into(), GREEN), (Tab::Achats, achats, GOLD), (Tab::Requests, req, VIOLET), (Tab::Sampler, sampler, ORANGE), (Tab::Fx, fx, TEAL), (Tab::Timeline, "TIMELINE".into(), VIOLET), (Tab::Sets, "SETS".into(), DECK[2])] {
            let r = ui.add(pill(&label, self.tab == tab, color));
            if r.clicked() {
                self.tab = tab;
            }
            // Un morceau lâché sur l'onglet FILE rejoint la file.
            if tab == Tab::Queue {
                if r.dnd_hover_payload::<PathBuf>().is_some() {
                    ui.painter().rect_stroke(r.rect, CornerRadius::same(6), egui::Stroke::new(2.0, GOLD), egui::StrokeKind::Outside);
                }
                if let Some(p) = r.dnd_release_payload::<PathBuf>() {
                    let p = (*p).clone();
                    acts.op(move |c, _| c.queue_add(&p));
                }
                r.on_hover_text("File d'attente de la soirée : glisse un morceau ici pour l'ajouter");
            }
        }
        ui.add_space(8.0);
    }

    // ─── Timeline du mix ────────────────────────────────────────────────────

    fn timeline_open(&mut self, file: &Path) {
        match std::fs::read_to_string(file) {
            Ok(src) => {
                self.timeline = Some(TlView { file: file.to_path_buf(), tl: crate::timeline::Timeline::parse(&src), changed: false, drag: None, zoom: 6.0 });
            }
            Err(e) => say(format!("  ✗ timeline : {} : {e}", file.display())),
        }
    }

    /// Enregistre la timeline ; un script encore en train de s'écrire n'est pas écrasé (copie « édité »).
    fn timeline_save(&mut self, live: bool) -> Option<PathBuf> {
        let v = self.timeline.as_mut()?;
        let file = if live {
            let stem = v.file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            v.file.with_file_name(format!("{stem} (édité).mix"))
        } else {
            v.file.clone()
        };
        match std::fs::write(&file, v.tl.text()) {
            Ok(()) => {
                v.file = file.clone();
                v.changed = false;
                say(format!("  ✓ timeline enregistrée : {}", file.display()));
                Some(file)
            }
            Err(e) => {
                say(format!("  ✗ timeline : {} : {e}", file.display()));
                None
            }
        }
    }

    fn timeline_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let live = |f: &Path| s.script.as_ref().is_some_and(|(g, l)| *l && g == f);
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            let tip = match &s.script {
                Some((f, true)) => format!("Le mix en train de s'écrire : {} (son état d'ici ; enregistré à part, en « (édité) »)", f.display()),
                Some((f, false)) => format!("Le dernier script : {}", f.display()),
                None => "Aucun script : `script on` (ou `rec on`) écrit le mix en code ; `essai` écrit une répétition de transition".into(),
            };
            if ui.add(pill("OUVRIR", false, TEAL)).on_hover_text(tip).clicked() {
                match s.script.clone() {
                    Some((f, _)) => self.timeline_open(&f),
                    None => say("  timeline : aucun script — `script on` écrit le mix en code, `essai fondu` une répétition"),
                }
            }
            let Some(v) = self.timeline.as_mut() else { return };
            let name = v.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(if v.changed { format!("{name} ●") } else { name }).color(if v.changed { GOLD } else { DIM }));
            ui.add(egui::Slider::new(&mut v.zoom, 0.5..=40.0).logarithmic(true).show_value(false)).on_hover_text("Zoom (pixels par seconde)");
            let changed = v.changed;
            let file = v.file.clone();
            if ui.add_enabled(changed, pill("ENREGISTRER", changed, GOLD)).clicked() {
                self.timeline_save(live(&file));
            }
            if ui.add(pill("RENDU", false, GREEN)).on_hover_text("Rejoue le script hors-ligne en WAV 24 bits, à côté (enregistré d'abord s'il a changé)").clicked() {
                let f = if changed { self.timeline_save(live(&file)) } else { Some(file) };
                if let Some(f) = f {
                    acts.op(move |c, _| c.script_render(Some(f)));
                }
            }
        });
        let Some(v) = self.timeline.as_mut() else {
            ui.add_space(12.0);
            ui.label(RichText::new("Le mix en courbes : volume, EQ et filtre de chaque deck, crossfader — un point par geste du script `.mix`.").color(DIM));
            ui.label(RichText::new("OUVRIR prend le script en cours (`script on`, `rec on`) ou le dernier (une répétition `essai` aussi). Glisse un point pour changer son instant ou sa valeur, clic droit le supprime, double-clic en ajoute un ; RENDU refait le mix.").color(DIM));
            return;
        };
        use crate::timeline::Lane;
        let pts = v.tl.points();
        let marks = v.tl.marks();
        let lanes: Vec<Lane> = Lane::all().into_iter().filter(|l| *l == Lane::Xf || pts.iter().any(|p| p.lane == *l)).collect();
        let (label_w, lane_h, gap, top) = (96.0f32, 30.0f32, 4.0f32, 18.0f32);
        let zoom = v.zoom;
        let len = v.tl.length().max(10.0) + 8.0;
        let color = |l: Lane| match l {
            Lane::Vol(d) | Lane::Eq(d, _) | Lane::Filter(d) => DECK[d],
            Lane::Xf => GOLD,
        };
        let default = |l: Lane| match l {
            Lane::Filter(_) => 0.0,
            Lane::Xf => 0.5,
            _ => 1.0,
        };
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let size = Vec2::new((label_w + len as f32 * zoom).max(ui.available_width()), top + lanes.len() as f32 * (lane_h + gap));
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            let x_of = |t: f64| rect.left() + label_w + t as f32 * zoom;
            let t_of = |x: f32| f64::from((x - rect.left() - label_w) / zoom).max(0.0);
            let lane_rect = |i: usize| Rect::from_min_size(Pos2::new(rect.left() + label_w, rect.top() + top + i as f32 * (lane_h + gap)), Vec2::new(rect.width() - label_w, lane_h));
            let y_of = |i: usize, l: Lane, x: f32| {
                let (lo, hi) = l.range();
                let r = lane_rect(i);
                r.bottom() - (x - lo) / (hi - lo) * r.height()
            };
            let v_of = |i: usize, l: Lane, y: f32| {
                let (lo, hi) = l.range();
                let r = lane_rect(i);
                lo + (r.bottom() - y) / r.height() * (hi - lo)
            };
            // Graduation : un trait toutes les N secondes (au moins ~70 px entre deux).
            let step = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0].into_iter().find(|s| *s as f32 * zoom >= 70.0).unwrap_or(600.0);
            let mut t = 0.0;
            while t <= len {
                let x = x_of(t);
                painter.line_segment([Pos2::new(x, rect.top() + top - 4.0), Pos2::new(x, rect.bottom())], Stroke::new(1.0, PANEL2));
                painter.text(Pos2::new(x + 2.0, rect.top() + top - 4.0), Align2::LEFT_BOTTOM, clock(t), FontId::proportional(10.0), DIM);
                t += step;
            }
            for m in &marks {
                let x = x_of(m.t);
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, if m.text == "fin" { RED } else { VIOLET }));
                painter.text(Pos2::new(x + 3.0, rect.top()), Align2::LEFT_TOP, &m.text, FontId::proportional(10.5), if m.text == "fin" { RED } else { VIOLET });
            }
            for (i, &l) in lanes.iter().enumerate() {
                let r = lane_rect(i);
                painter.rect_filled(r, CornerRadius::same(3), PANEL);
                painter.text(Pos2::new(rect.left() + 4.0, r.center().y), Align2::LEFT_CENTER, l.label(), FontId::proportional(11.0), color(l));
                let first = pts.iter().find(|p| p.lane == l).map(|p| p.t);
                if let Some(t0) = first {
                    let mut line = Vec::new();
                    let mut x = x_of(t0);
                    while x <= rect.right() {
                        let val = v.tl.value_at(&pts, l, t_of(x), default(l));
                        line.push(Pos2::new(x, y_of(i, l, val)));
                        x += 2.0;
                    }
                    painter.add(egui::Shape::line(line, Stroke::new(1.5, color(l).gamma_multiply(0.8))));
                }
                for p in pts.iter().filter(|p| p.lane == l) {
                    let c = Pos2::new(x_of(p.t), y_of(i, l, p.v));
                    if p.beat.is_some() {
                        painter.circle_stroke(c, 4.0, Stroke::new(1.5, color(l)));
                    } else {
                        painter.circle_filled(c, 4.0, color(l));
                    }
                }
            }
            // Le point le plus proche du pointeur (à moins de 8 px), et sa courbe.
            let near = |pos: Pos2| -> Option<(usize, crate::timeline::Point)> {
                pts.iter()
                    .filter_map(|p| {
                        let i = lanes.iter().position(|l| *l == p.lane)?;
                        let d = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v)).distance(pos);
                        (d < 8.0).then_some((d, i, *p))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, i, p)| (i, p))
            };
            let lane_at = |pos: Pos2| (0..lanes.len()).find(|&i| lane_rect(i).expand2(Vec2::new(0.0, gap / 2.0)).contains(pos));
            if let Some(pos) = resp.hover_pos()
                && let Some((i, p)) = near(pos)
            {
                let c = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v));
                painter.circle_stroke(c, 7.0, Stroke::new(1.0, TEXT));
                let what = format!("{}  {:.2}{}", clock(p.t), p.v, p.beat.map(|b| format!("  (temps {b:.1} du maître)")).unwrap_or_default());
                painter.text(c + Vec2::new(9.0, -9.0), Align2::LEFT_BOTTOM, what, FontId::proportional(10.5), TEXT);
            }
            if resp.drag_started()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                v.drag = near(pos).map(|(_, p)| p);
            }
            if resp.dragged()
                && let (Some(p), Some(pos)) = (v.drag, resp.interact_pointer_pos())
                && let Some(i) = lanes.iter().position(|l| *l == p.lane)
            {
                // Un geste presque horizontal ne change que l'instant, presque vertical que la valeur.
                let origin = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v));
                let d = pos - origin;
                if d.x.abs() > 3.0 {
                    v.tl.set_time(&p, t_of(pos.x));
                }
                if d.y.abs() > 3.0 {
                    v.tl.set_value(&p, v_of(i, p.lane, pos.y));
                }
                v.changed = true;
            }
            if resp.drag_stopped() {
                v.drag = None;
            }
            if resp.secondary_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
                && let Some((_, p)) = near(pos)
            {
                v.tl.delete(&p);
                v.changed = true;
            } else if resp.double_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
                && near(pos).is_none()
                && let Some(i) = lane_at(pos)
            {
                let l = lanes[i];
                v.tl.add(l, t_of(pos.x), v_of(i, l, pos.y));
                v.changed = true;
            }
        });
    }

    // ─── Écran public ───────────────────────────────────────────────────────

    /// Seconde fenêtre, pour un projecteur ou une TV : visuels calés sur la musique, titre, QR des demandes.
    fn screen_viewport(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let builder = egui::ViewportBuilder::default()
            .with_title("Platine — écran public")
            .with_inner_size([960.0, 540.0])
            .with_min_inner_size([320.0, 180.0]);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("platine-ecran"), builder, |ui, _| self.screen_ui(ui, s, acts));
    }

    /// Niveaux (basses, médiums, aigus) de ce qu'on entend : d'après la forme d'onde des morceaux qui jouent,
    /// sinon le niveau du master (sets .dj, entrée audio).
    fn screen_levels(&mut self, s: &Snap) -> [f32; 3] {
        let mut lv = [0.0f32; 3];
        let mut from_wave = false;
        for (d, ds) in s.decks.iter().enumerate() {
            let Content::Track(t) = &ds.content else { continue };
            let (Some(w), true) = (&t.wave, ds.view.playing) else { continue };
            let side = match ds.strip.assign {
                crate::engine::SIDE_A => 1.0 - s.xf,
                crate::engine::SIDE_B => s.xf,
                _ => 1.0,
            };
            let gain = ds.strip.vol * side.clamp(0.0, 1.0).sqrt() * (self.meters[d] * 1.5).clamp(0.25, 1.0);
            if let Some((level, parts)) = w.span(ds.view.secs - 0.04, ds.view.secs + 0.04) {
                from_wave = true;
                for b in 0..3 {
                    lv[b] = lv[b].max(level * parts[b] * 2.2 * gain);
                }
            }
        }
        if !from_wave {
            let m = self.master.0.max(self.master.1).min(1.2);
            lv = [m, m * 0.75, m * 0.55];
        }
        for (cur, new) in self.screen_lv.iter_mut().zip(lv) {
            let k = if new > *cur { 0.55 } else { 0.12 };
            *cur += (new.min(1.0) - *cur) * k;
        }
        self.screen_lv
    }

    fn screen_ui(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            acts.cmd("ecran off");
        }
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let rect = ui.max_rect();
        let resp = ui.allocate_rect(rect, Sense::click());
        let (f11, esc, keys) = ctx.input(|i| {
            let k = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6].map(|k| i.key_pressed(k));
            (i.key_pressed(egui::Key::F11), i.key_pressed(egui::Key::Escape), (k, i.key_pressed(egui::Key::T), i.key_pressed(egui::Key::A)))
        });
        if f11 || resp.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        } else if esc && full {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        for (i, on) in keys.0.iter().enumerate() {
            if *on {
                self.screen_style = i as u8;
            }
        }
        if keys.2 {
            self.vj_auto = !self.vj_auto;
        }
        if keys.1 || resp.secondary_clicked() {
            self.screen_text = !self.screen_text;
        }
        if resp.clicked() {
            self.screen_style = (self.screen_style + 1) % 6;
        }
        let [bass, mid, high] = self.screen_levels(s);
        let running = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let beats = self.shared.pos_now() * 4.0;
        let frac = beats.rem_euclid(1.0) as f32;
        let pulse = if running { (1.0 - frac).powi(3) } else { 0.0 };
        let color = s.now_playing.as_ref().map_or(DECK[0], |(d, _)| DECK[*d]);
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        let c = rect.center();
        let h = rect.height().min(rect.width());
        let t = ctx.input(|i| i.time) as f32;
        // Ce qu'on entend : énergie, ambiance et section du morceau qui passe dans la salle.
        let heard = s.now_playing.as_ref().and_then(|(d, _)| match &s.decks[*d].content {
            Content::Track(tr) => Some((tr, s.decks[*d].view.secs)),
            _ => None,
        });
        let (energy, mood, part) = heard.map_or((3.0, None, None), |(tr, secs)| {
            let bar = (tr.meta.beat_at(secs) / 4.0).floor().max(0.0) as u32;
            let part = tr.parts.as_ref().and_then(|p| p.sections.iter().find(|x| bar >= x.bar && bar < x.bar + x.bars)).map(|x| x.part);
            (tr.meta.energy.unwrap_or(3.0), tr.meta.mood.clone(), part)
        });
        let now = ctx.input(|i| i.time);
        let dt = (now - self.vj_clock).clamp(0.0, 0.1) as f32;
        self.vj_clock = now;
        // VJ automatique : un autre visuel toutes les 16 mesures et à chaque changement de section.
        let order: &[u8] = if s.code.is_empty() { &[0, 3, 1, 4] } else { &[0, 3, 5, 1, 4, 5] };
        let next = order.iter().position(|x| *x == self.screen_style).map_or(order[0], |i| order[(i + 1) % order.len()]);
        let bar = beats.div_euclid(4.0) as i64;
        if part != self.vj_part {
            if part == Some(Part::Drop) && running {
                self.vj_flash = 1.0;
            }
            if self.vj_auto && self.vj_part.is_some() {
                self.screen_style = next;
            }
            self.vj_part = part;
        } else if self.vj_auto && running && bar != self.vj_bar && bar.rem_euclid(16) == 0 {
            self.screen_style = next;
        }
        self.vj_bar = bar;
        self.vj_flash = (self.vj_flash - dt * 1.6).max(0.0);
        let m = crate::vj::Moment { beats, running, bass, mid, high, t, energy, part, flash: self.vj_flash };
        let pal = crate::vj::palette(mood.as_deref(), color);
        match self.screen_style {
            // Pulsations : un cœur qui bat sur les temps, des anneaux qui s'éloignent, des rayons pour les aigus.
            0 => {
                for k in 0..6 {
                    let age = (frac + k as f32) / 6.0;
                    let r = h * (0.14 + age * 0.75);
                    let a = ((1.0 - age) * (0.25 + bass) * 0.9).clamp(0.0, 1.0);
                    p.circle_stroke(c, r, Stroke::new(2.0 + 6.0 * bass * (1.0 - age), color.gamma_multiply(a)));
                }
                let n = 64;
                for i in 0..n {
                    let ang = i as f32 / n as f32 * std::f32::consts::TAU + t * 0.15;
                    let wob = 0.5 + 0.5 * (i as f32 * 7.3 + t * 3.1).sin();
                    let r0 = h * 0.16;
                    let len = h * (0.04 + 0.35 * high * wob);
                    let dir = Vec2::angled(ang);
                    p.line_segment([c + dir * r0, c + dir * (r0 + len)], Stroke::new(2.0, VIOLET.gamma_multiply(0.25 + 0.6 * high)));
                }
                let r = h * (0.08 + 0.05 * bass + 0.04 * pulse);
                p.circle_filled(c, r, color.gamma_multiply(0.35 + 0.65 * pulse.max(bass)));
                p.circle_filled(c, r * 0.45, Color32::WHITE.gamma_multiply(0.15 + 0.5 * mid));
            }
            // Onde : l'histoire des dernières secondes, en miroir, basses en bas de chaque barre.
            1 => {
                let hist = &self.screen_hist;
                let n = hist.len().max(1);
                let w = rect.width() / n as f32;
                for (i, lv) in hist.iter().enumerate() {
                    let x = rect.left() + i as f32 * w;
                    let tot = (lv[0] + lv[1] + lv[2]).max(0.001);
                    let height = rect.height() * 0.42 * tot.min(1.6) / 1.6;
                    let mut y = 0.0;
                    for (b, col) in [(0usize, RED), (1, ORANGE), (2, BLUE)] {
                        let part = height * lv[b] / tot;
                        let fade = 0.3 + 0.7 * (i as f32 / n as f32);
                        for sign in [-1.0f32, 1.0] {
                            let r = Rect::from_x_y_ranges(x..=x + w.max(1.0), if sign < 0.0 { c.y - y - part..=c.y - y } else { c.y + y..=c.y + y + part });
                            p.rect_filled(r, CornerRadius::ZERO, col.gamma_multiply(fade));
                        }
                        y += part;
                    }
                }
                p.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], Stroke::new(1.0 + 3.0 * pulse, color.gamma_multiply(0.4 + 0.6 * pulse)));
            }
            // Tunnel et étoiles, aux couleurs de l'ambiance du morceau.
            3 => crate::vj::tunnel(&p, rect, &m, pal),
            4 => self.vj_stars.draw(&p, rect, &m, dt, pal),
            // Le code en action : le set qui joue (ou l'état de la console), sur fond d'étoiles.
            5 => {
                self.vj_stars.draw(&p, rect, &m, dt, pal);
                let top = if self.screen_text { h * 0.16 } else { h * 0.04 };
                let bottom = if self.screen_text && s.now_playing.is_some() { h * 0.2 } else { h * 0.04 };
                let area = Rect::from_min_max(egui::pos2(rect.left() + h * 0.04, rect.top() + top), egui::pos2(rect.right() - h * 0.04, rect.bottom() - bottom));
                let state = screen_state(s);
                let cmds: Vec<String> = self.history.iter().rev().take(3).rev().cloned().collect();
                let lv = &self.track_lv;
                crate::vj::code(&p, area, &s.code, &state, &cmds, &m, &|slot| lv.get(slot).copied().unwrap_or(0.0), &|d| DECK[d.min(DECKS - 1)], pal[2], None, None);
            }
            // Sobre : quatre temps qui s'allument.
            _ => {
                let beat = beats.rem_euclid(4.0) as usize;
                let size = h * 0.09;
                for i in 0..4 {
                    let x = c.x + (i as f32 - 1.5) * size * 1.5;
                    let r = Rect::from_center_size(egui::pos2(x, c.y - h * 0.12), Vec2::splat(size));
                    let lit = running && i == beat;
                    let col = if lit { if i == 0 { color } else { TEXT } } else { Color32::from_gray(30) };
                    p.rect_filled(r, CornerRadius::same(6), if lit { col.gamma_multiply(0.4 + 0.6 * pulse) } else { col });
                }
            }
        }
        crate::vj::flash(&p, rect, &m);
        if self.screen_text {
            let big = (h * 0.075).clamp(18.0, 72.0);
            let margin = h * 0.05;
            if let Some((_, name)) = &s.now_playing {
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin - big * 1.1), Align2::LEFT_BOTTOM, "EN CE MOMENT", FontId::proportional(big * 0.3), DIM);
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin - big * 0.15), Align2::LEFT_BOTTOM, name, FontId::proportional(big), TEXT);
            }
            if let Some(next) = &s.next_up {
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin * 0.6), Align2::LEFT_BOTTOM, format!("ensuite : {next}"), FontId::proportional(big * 0.32), DIM);
            }
            if running {
                p.text(egui::pos2(rect.right() - margin, rect.top() + margin), Align2::RIGHT_TOP, format!("{:.0}", s.bpm), FontId::monospace(big * 0.9), color);
                p.text(egui::pos2(rect.right() - margin, rect.top() + margin + big), Align2::RIGHT_TOP, "BPM", FontId::proportional(big * 0.28), DIM);
            }
            if let Some((url, _)) = &s.requests {
                let size = (h * 0.24).clamp(90.0, 260.0);
                let at = Rect::from_min_size(egui::pos2(rect.right() - margin - size, rect.bottom() - margin - size), Vec2::splat(size));
                p.text(egui::pos2(at.center().x, at.top() - 8.0), Align2::CENTER_BOTTOM, "Demande ta chanson", FontId::proportional((size * 0.11).max(12.0)), TEXT);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
                qr_code(&mut child, url, size);
            }
        }
        if !full && ctx.input(|i| i.pointer.time_since_last_movement() < 3.0) {
            p.text(
                egui::pos2(c.x, rect.top() + 14.0),
                Align2::CENTER_TOP,
                if self.vj_auto { "double-clic ou F11 : plein écran · clic ou 1 … 6 : visuels (6 : le code) · A : VJ AUTO (actif) · clic droit ou T : textes" } else { "double-clic ou F11 : plein écran · clic ou 1 … 6 : visuels (6 : le code) · A : VJ automatique · clic droit ou T : textes" },
                FontId::proportional(13.0),
                DIM,
            );
        }
        // Historique des niveaux (visuel « onde ») : 6 s environ.
        self.screen_hist.push_back([bass, mid, high]);
        while self.screen_hist.len() > 360 {
            self.screen_hist.pop_front();
        }
    }

    /// Onglet PILOTE : marche, style, animations, ce qui est prévu, et pourquoi.
    fn pilot_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            let on = s.pilot.is_some();
            if ui
                .add(pill(if on { "● AUX COMMANDES" } else { "PRENDRE LES COMMANDES" }, on, GREEN))
                .on_hover_text("Platine choisit, charge, cale et enchaîne les morceaux toute seule")
                .clicked()
            {
                acts.cmd(if on { "pilote off" } else { "pilote on" });
            }
            let Some(p) = &s.pilot else { return };
            ui.separator();
            for st in crate::pilot::STYLES {
                if ui.add(pill(st.label(), p.style == st, VIOLET)).clicked() {
                    acts.cmd(format!("pilote style {}", st.key()));
                }
            }
            ui.separator();
            ui.label(RichText::new("animations").small().color(DIM));
            for n in 0..=3u8 {
                if ui
                    .add(pill(&n.to_string(), p.fx == n, ORANGE))
                    .on_hover_text(match n {
                        0 => "Aucune",
                        1 => "Écho sur la fin du morceau qui sort",
                        2 => "+ le suivant entre filtré et s'ouvre",
                        _ => "+ un éclat de reverb quand les basses changent",
                    })
                    .clicked()
                {
                    acts.cmd(format!("pilote fx {n}"));
                }
            }
            ui.separator();
            if ui.add(pill("MAINTENANT", false, RED)).on_hover_text("Enchaîner à la prochaine mesure").clicked() {
                acts.cmd("pilote maintenant");
            }
            if ui.add(pill("+8 MESURES", false, TEAL)).on_hover_text("Rester un peu plus sur ce morceau").clicked() {
                acts.cmd("pilote prolonger");
            }
            if ui.add(pill("AUTRE", false, GOLD)).on_hover_text("Choisir un autre morceau suivant").clicked() {
                acts.cmd("pilote autre");
            }
            if ui.add(pill("🎧 ESSAI", false, VIOLET)).on_hover_text("Écouter d'avance, au casque, la transition qu'il a prévue (la salle n'entend rien) — `essai stop` l'arrête").clicked() {
                acts.cmd("pilote essai");
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("TON STYLE").small().color(VIOLET));
            match &s.style {
                Some((text, on)) => {
                    if ui.add(pill(if *on { "● EN MARCHE" } else { "COUPÉ" }, *on, VIOLET)).on_hover_text("Le pilote et AUTO choisissent les transitions comme toi quand rien n'en impose une").clicked() {
                        acts.cmd(if *on { "style off" } else { "style on" });
                    }
                    ui.label(RichText::new(text).small().color(if *on { TEXT } else { DIM }));
                }
                None => {
                    ui.label(RichText::new("rien d'appris : Platine relit tes scripts de soirée (.mix) et retient tes transitions").small().color(DIM));
                }
            }
            if ui.add(pill("APPRENDRE", false, VIOLET)).on_hover_text("Relire les scripts de soirée (Musique\\Platine, `script on` pendant un mix pour en écrire)").clicked() {
                acts.cmd("style apprends");
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("RÈGLES").small().color(GOLD)).on_hover_text(
                "Dans la console :\n\
                 pilote interdit echo frein — transitions jamais faites\n\
                 pilote seulement fondu basses — rien d'autre\n\
                 pilote bpm 120 130 — tempo des morceaux choisis\n\
                 pilote evite MOTS / prefere MOTS — artiste, titre, dossier\n\
                 pilote verrou a|b|c|d|tempo|ton — ce qu'il ne touche pas\n\
                 pilote regles off — tout effacer\n\n\
                 Elles sont gardées d'une soirée à l'autre, sauf les verrous de deck.",
            );
            if s.pilot_rules.is_empty() {
                ui.label(RichText::new("aucune — le pilote choisit librement (survole RÈGLES pour les commandes)").small().color(DIM));
            } else {
                ui.label(RichText::new(s.pilot_rules.join(" · ")).small().color(TEXT));
                if ui.add(pill("EFFACER", false, DIM)).on_hover_text("Retirer toutes les règles (elles ne reviendront pas au prochain lancement)").clicked() {
                    acts.cmd("pilote regles off");
                }
            }
            if ui.add(pill("SIMULER", false, GOLD)).on_hover_text("Les 8 prochains choix du pilote avec ces règles, dans le journal — rien n'est chargé").clicked() {
                acts.cmd("pilote simule 8");
            }
        });
        ui.add_space(4.0);
        let Some(p) = &s.pilot else {
            ui.label(
                RichText::new(
                    "Le pilote choisit le suivant (ta file d'abord, sinon le meilleur de la bibliothèque : tempo, tonalité, énergie, variété, demandes du public), \
                     décide la transition d'après la structure des deux morceaux, la cale sur les phrases, accorde les tonalités, fait glisser le tempo, \
                     et ne laisse jamais de silence. Pose toi-même un morceau sur l'autre deck : il le prend.",
                )
                .color(DIM),
            );
            return;
        };
        egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            match &p.next {
                Some((name, d, why)) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("ENSUITE").small().color(DIM));
                        ui.label(RichText::new(name).strong().color(DECK[*d]));
                        ui.label(RichText::new(format!("sur {} — {why}", deck_letter(*d))).color(DIM));
                    });
                    match &p.transition {
                        Some((kind, bars, wait, why)) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("TRANSITION").small().color(DIM));
                                ui.label(RichText::new(format!("{kind} · {bars} mesure{}", if *bars > 1.0 { "s" } else { "" })).strong().color(GREEN));
                                ui.label(RichText::new(if *wait > 0.0 { format!("dans {}", crate::live::clock(*wait)) } else { "maintenant".into() }).monospace().color(TEXT));
                                ui.label(RichText::new(why).color(DIM));
                            });
                        }
                        None => {
                            ui.label(RichText::new("chargement et analyse du suivant…").color(DIM));
                        }
                    }
                }
                None => {
                    ui.label(RichText::new(if s.mixing { "transition en cours…" } else { "je choisis le suivant…" }).color(DIM));
                }
            }
        });
        ui.add_space(2.0);
        egui::ScrollArea::vertical().id_salt("pilote-journal").auto_shrink([false; 2]).stick_to_bottom(true).show(ui, |ui| {
            for l in &p.log {
                ui.label(RichText::new(l).small().monospace().color(DIM));
            }
        });
    }

    /// Fenêtre du planificateur : durée, courbe, source, puis la file d'attente est remplie.
    fn plan_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let mut open = self.plan_open;
        let mut build = false;
        egui::Window::new(RichText::new("Planifier la soirée").color(GOLD))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Durée :");
                    ui.add(egui::Slider::new(&mut self.plan_minutes, 30.0..=360.0).step_by(15.0).custom_formatter(|m, _| crate::live::fmt_minutes(m * 60.0)));
                });
                ui.add_space(4.0);
                ui.label("Courbe d'énergie :");
                ui.horizontal(|ui| {
                    for c in crate::plan::CURVES {
                        let sel = self.plan_curve == c;
                        let (rect, r) = ui.allocate_exact_size(Vec2::new(120.0, 62.0), Sense::click());
                        let p = ui.painter();
                        p.rect_filled(rect, CornerRadius::same(6), if sel { Color32::from_rgb(48, 40, 16) } else { PANEL });
                        if sel || r.hovered() {
                            p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.5, if sel { GOLD } else { DIM }), StrokeKind::Inside);
                        }
                        let chart = Rect::from_min_max(rect.min + Vec2::new(8.0, 6.0), rect.max - Vec2::new(8.0, 20.0));
                        curve_line(p, chart, c, if sel { GOLD } else { DIM });
                        p.text(egui::pos2(rect.center().x, rect.bottom() - 10.0), Align2::CENTER_CENTER, c.label(), FontId::proportional(12.0), if sel { TEXT } else { DIM });
                        if r.clicked() {
                            self.plan_curve = c;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Morceaux :");
                    let label = self.plan_list.clone().map_or("toute la bibliothèque".into(), |l| format!("liste « {l} »"));
                    egui::ComboBox::from_id_salt("plan-source").selected_text(label).show_ui(ui, |ui| {
                        if ui.selectable_label(self.plan_list.is_none(), "toute la bibliothèque").clicked() {
                            self.plan_list = None;
                        }
                        for name in &s.crates {
                            if ui.selectable_label(self.plan_list.as_ref() == Some(name), name).clicked() {
                                self.plan_list = Some(name.clone());
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Chaque morceau suit le précédent en tempo et en tonalité, au plus près de l'énergie voulue (notée à la main, sinon estimée d'après le tempo). Ce qui est déjà passé est écarté.")
                        .small()
                        .color(DIM),
                );
                ui.add_space(6.0);
                let warn = if s.queue_len > 0 { format!(" (remplace les {} morceaux de la file)", s.queue_len) } else { String::new() };
                if ui.add(pill(&format!("CRÉER LE PLAN{warn}"), true, GOLD)).clicked() {
                    build = true;
                }
            });
        if build {
            let (m, c, l) = (self.plan_minutes, self.plan_curve, self.plan_list.clone());
            acts.op(move |ctl, sh| {
                ctl.plan_build(m, c, l.as_deref(), sh);
            });
            self.tab = Tab::Queue;
            open = false;
        }
        self.plan_open = open;
    }

    /// Bandeau du plan dans l'onglet FILE : la courbe, les morceaux, où on en est.
    fn plan_strip(&mut self, ui: &mut Ui, p: &PlanSnap, acts: &mut Acts) {
        let st = &p.status;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(300.0, 34.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), PANEL);
            let span = st.planned.max(st.total).max(1.0);
            let x = |t: f64| rect.left() + (t / span) as f32 * rect.width();
            let y = |e: f32| rect.bottom() - 3.0 - (e - 1.0) / 4.0 * (rect.height() - 6.0);
            for (i, (at, len, _, energy)) in p.items.iter().enumerate() {
                let col = if st.index == Some(i) { GOLD } else if st.index.is_some_and(|c| i < c) { DIM } else { DECK[0] };
                painter.line_segment([egui::pos2(x(*at) + 1.0, y(*energy)), egui::pos2(x(at + len) - 1.0, y(*energy))], Stroke::new(3.0, col));
            }
            let chart = Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 3.0), egui::pos2(x(st.total), rect.bottom() - 3.0));
            curve_line(&painter, chart, p.curve, GOLD.gamma_multiply(0.6));
            if st.elapsed > 0.0 {
                let nx = x(st.elapsed.min(span));
                painter.line_segment([egui::pos2(nx, rect.top()), egui::pos2(nx, rect.bottom())], Stroke::new(1.5, RED));
            }
            let mut text = format!("plan {} · {} prévues · {} passées", p.curve.label(), crate::live::fmt_minutes(st.planned), crate::live::fmt_minutes(st.elapsed));
            if st.elapsed > 0.0 {
                text.push_str(&format!(" · énergie visée {:.1}/5", st.want));
            }
            let color = match st.delta {
                Some(dl) if dl.abs() >= 60.0 => {
                    text.push_str(&format!(" · {}", crate::live::delta_text(dl)));
                    if dl.abs() >= 300.0 { RED } else { ORANGE }
                }
                Some(_) => {
                    text.push_str(" · dans les temps");
                    GREEN
                }
                None if st.elapsed == 0.0 => {
                    text.push_str(" · démarre avec le premier morceau");
                    DIM
                }
                None => {
                    text.push_str(" · le morceau qui joue n'est pas du plan");
                    DIM
                }
            };
            ui.label(RichText::new(text).color(color));
            if ui.add(pill("✕", false, DIM)).on_hover_text("Terminer le plan (la file reste)").clicked() {
                acts.op(|c, _| c.plan_off());
            }
        });
    }

    /// File d'attente de la soirée : glisser pour réordonner, charger, ordonner automatiquement.
    fn queue_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui
                .add(pill("ORDONNER", false, GOLD))
                .on_hover_text("Range la file pour enchaîner en douceur : tempo et tonalité compatibles avec ce qui joue, énergie qui monte")
                .clicked()
            {
                acts.op(|c, sh| c.queue_order(sh));
            }
            if ui
                .add(pill("CHARGER LE SUIVANT", false, GREEN))
                .on_hover_text("Le premier de la file part sur un deck libre")
                .clicked()
            {
                acts.op(|c, sh| {
                    c.queue_next(None, sh);
                });
            }
            let mut auto = s.queue_auto;
            if ui
                .checkbox(&mut auto, "chargement auto")
                .on_hover_text("Le deck d'en face reçoit le suivant dès qu'il est libre (l'automix suit aussi la file)")
                .changed()
            {
                acts.cmd(format!("file auto {}", on_off(auto)));
            }
            if ui
                .add(pill("PLANIFIER…", self.plan_open, GOLD))
                .on_hover_text("Une durée et une courbe d'énergie : Platine remplit la file pour la soirée")
                .clicked()
            {
                self.plan_open = !self.plan_open;
            }
            if !s.queue.is_empty() && ui.add(pill("VIDER", false, RED)).clicked() {
                acts.op(|c, _| c.queue_clear());
            }
        });
        if let Some(p) = &s.plan {
            self.plan_strip(ui, p, acts);
        }
        ui.add_space(2.0);
        if s.queue.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                let r = ui.label(
                    RichText::new("File vide : glisse des morceaux ici (ou sur l'onglet FILE), ou clic droit → « Ajouter à la file d'attente »")
                        .color(DIM),
                );
                drop_into_queue(ui, &r, 0, acts);
            });
            return;
        }
        let (left, right) = (self.left, self.right);
        const ROW: f32 = 24.0;
        egui::ScrollArea::vertical()
            .id_salt("file")
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, s.queue.len(), |ui, range| {
                for i in range {
                    let q = &s.queue[i];
                    let id = ui.scope_id().with(("file", i));
                    let resp = ui
                        .dnd_drag_source(id, q.path.clone(), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(ROW - 4.0);
                                cell(ui, 18.0, ROW - 4.0, false, RichText::new("≡").color(DIM));
                                cell(ui, 26.0, ROW - 4.0, true, RichText::new(format!("{}", i + 1)).color(if i == 0 { GOLD } else { DIM }));
                                let name = RichText::new(&q.name).color(if q.missing { RED } else if i == 0 { TEXT } else { TEXT.gamma_multiply(0.85) });
                                let w = (ui.available_width() - 340.0).max(120.0);
                                cell(ui, w, ROW - 4.0, false, if i == 0 { name.strong() } else { name });
                                cell(ui, 54.0, ROW - 4.0, true, RichText::new(q.bpm.map(|b| format!("{b:.1}")).unwrap_or_else(|| "?".into())).monospace());
                                cell(ui, 40.0, ROW - 4.0, true, RichText::new(q.key.clone().unwrap_or_default()).color(TEAL));
                                ui.add_space(6.0);
                                energy_bars(ui, Vec2::new(40.0, 13.0), q.energy, Sense::hover());
                            })
                            .response
                        })
                        .response;
                    drop_into_queue(ui, &resp, i, acts);
                    // Boutons à droite de la ligne (hors de la zone qu'on attrape).
                    let r = resp.rect;
                    let mut x = ui.max_rect().right() - 4.0;
                    let buttons = [
                        ("×".to_string(), RED, None),
                        (format!("→{}", deck_letter(right)), DECK[right], Some(right)),
                        (format!("→{}", deck_letter(left)), DECK[left], Some(left)),
                    ];
                    for (text, color, deck) in buttons {
                        let w = if deck.is_none() { 26.0 } else { 44.0 };
                        let b = egui::Rect::from_min_size(egui::pos2(x - w, r.top() + 1.0), Vec2::new(w, r.height() - 2.0));
                        x -= w + 4.0;
                        let hover = match deck {
                            None => "Retirer de la file".to_string(),
                            Some(d) => format!("Charger sur le deck {}", deck_letter(d)),
                        };
                        if ui.place(b, pill(&text, false, color)).on_hover_text(hover).clicked() {
                            let p = q.path.clone();
                            match deck {
                                None => acts.op(move |c, _| {
                                    if let Some(n) = c.queue.iter().position(|x| *x == p) {
                                        c.queue_remove(n);
                                    }
                                }),
                                Some(d) => acts.op(move |c, sh| {
                                    if let Err(e) = c.load_checked(d, &p, sh, false) {
                                        crate::live::say(format!("  ✗ {e}"));
                                    }
                                }),
                            }
                        }
                    }
                }
            });

    }

    fn tracks_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("🔍 titre, dossier, #tag, bpm:120-128…  (@liste)")
                    .desired_width(320.0),
            )
            .on_hover_text("Des mots, et des critères :\n  bpm:120-128 · ton:8A (ton:8A+ : celles qui se mixent avec) · energie:4+ · etoiles:3+ · dur:5-8 (minutes)\n  #peak · -mot et -#tag excluent\n  est:doublon · est:douteux (analyse à vérifier) · est:nouveau (pas analysé) · pas:noté\n  @liste mots : dans une liste seulement");
            if !self.query.is_empty() && ui.small_button("×").clicked() {
                self.query.clear();
            }
            egui::ComboBox::from_id_salt("tri")
                .selected_text(format!("tri : {}", self.sort.label()))
                .show_ui(ui, |ui| {
                    for so in [Sort::Name, Sort::Bpm, Sort::Key, Sort::Stars, Sort::Energy, Sort::Suggest] {
                        ui.selectable_value(&mut self.sort, so, so.label());
                    }
                });
            let n = self.rows.len();
            ui.label(
                RichText::new(if s.scanning {
                    "lecture du dossier…".to_string()
                } else {
                    format!("{n} / {}", s.lib_len)
                })
                .color(DIM),
            );
        });
        ui.horizontal_top(|ui| {
            // Listes à gauche.
            ui.allocate_ui_with_layout(Vec2::new(170.0, ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("listes")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.query.is_empty() && self.sort != Sort::Suggest,
                                "♪ Tous les morceaux",
                            )
                            .clicked()
                        {
                            self.query.clear();
                            self.sort = Sort::Name;
                        }
                        if ui
                            .selectable_label(self.sort == Sort::Suggest, "★ Suggestions")
                            .on_hover_text("Ce qui se mixe le mieux après le morceau qui joue")
                            .clicked()
                        {
                            self.sort = Sort::Suggest;
                        }
                        ui.separator();
                        let mut dirty = false;
                        for name in &s.crates {
                            let q = format!("@{name}");
                            let r = ui
                                .selectable_label(self.query.trim() == q, format!("☰ {name}"))
                                .on_hover_text("Glisse un morceau ici pour l'ajouter à la liste");
                            if r.dnd_hover_payload::<PathBuf>().is_some() {
                                ui.painter().rect_stroke(r.rect, CornerRadius::same(4), Stroke::new(1.5, DECK[0]), egui::StrokeKind::Inside);
                            }
                            if let Some(p) = r.dnd_release_payload::<PathBuf>() {
                                let (n, p) = (name.clone(), (*p).clone());
                                acts.op(move |c, _| c.crate_add(&n, &p));
                                dirty = true;
                            }
                            if r.clicked() {
                                self.query = q;
                            }
                        }
                        // Listes intelligentes : une recherche gardée, recalculée à chaque fois.
                        for (name, query) in &s.smart {
                            let q = format!("@{name}");
                            let r = ui.selectable_label(self.query.trim() == q, format!("✦ {name}")).on_hover_text(format!("Liste intelligente : {query}\nClic droit : la retirer"));
                            if r.clicked() {
                                self.query = q;
                            } else if r.secondary_clicked() {
                                let n = name.clone();
                                acts.op(move |c, _| c.smart_remove(&n));
                            }
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(&mut self.new_list).hint_text("nouvelle liste…").desired_width(118.0));
                            let name = self.new_list.trim().to_string();
                            // La recherche en cours, gardée sous ce nom.
                            let keep = self.query.trim().to_string();
                            if !name.is_empty() && !keep.is_empty() && !keep.starts_with('@') && !name.contains(' ') && ui.button("✦").on_hover_text(format!("Garder la recherche « {keep} » comme liste intelligente « {name} »")).clicked() {
                                let n = name.clone();
                                acts.op(move |c, sh| {
                                    c.smart_new(&n, &keep, sh);
                                });
                                self.query = format!("@{name}");
                                self.new_list.clear();
                                return;
                            }
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if !name.is_empty() && (ui.button("+").on_hover_text("Créer la liste").clicked() || enter) {
                                acts.op(move |c, _| c.crate_new(&name));
                                self.new_list.clear();
                            } else if let Some(p) = r.dnd_release_payload::<PathBuf>()
                                && !name.is_empty()
                            {
                                // Un morceau lâché sur le nom tapé : la liste est créée avec lui.
                                let p = (*p).clone();
                                acts.op(move |c, _| c.crate_add(&name, &p));
                                self.new_list.clear();
                            }
                        });
                        if dirty {
                            self.refresh_rows();
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                self.prep_bar(ui, s, acts);
                self.track_table(ui, s, acts);
            });
        });
    }

    /// Préparation du morceau choisi dans la liste : étoiles, énergie, listes.
    fn prep_bar(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let row = self.selected.as_ref().and_then(|p| self.rows.iter().find(|r| r.path == *p)).cloned();
        let Some(row) = row else {
            ui.label(RichText::new("Clique un morceau pour le noter (étoiles, énergie) ou le ranger ; glisse-le sur une liste à gauche.").small().color(DIM));
            return;
        };
        let viewed = self.query.trim().strip_prefix('@').map(|q| q.split(' ').next().unwrap_or(q).to_string());
        let mut dirty = false;
        egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
            ui.horizontal(|ui| {
                cell(ui, 220.0, 18.0, false, RichText::new(&row.name).strong());
                ui.separator();
                if let Some(n) = star_picker(ui, row.note.stars) {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.set_note(&p, Some(n), None));
                    dirty = true;
                }
                ui.separator();
                ui.label(RichText::new("énergie").small().color(DIM));
                if let Some(n) = energy_picker(ui, row.note.energy) {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.set_note(&p, None, Some(n)));
                    dirty = true;
                }
                ui.separator();
                // Tags : le champ suit le morceau choisi ; Entrée les enregistre.
                if self.tag_edit.0 != row.path {
                    self.tag_edit = (row.path.clone(), row.tags.join(" "));
                }
                let r = ui.add(egui::TextEdit::singleline(&mut self.tag_edit.1).hint_text("tags : peak vocal…").desired_width(130.0)).on_hover_text("Tags du morceau, séparés par des espaces — Entrée pour les garder ; ensuite `#peak` dans la recherche");
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let (p, t) = (row.path.clone(), self.tag_edit.1.clone());
                    acts.op(move |c, _| c.tags_replace(&p, &t));
                    self.tag_edit.0 = PathBuf::new();
                    dirty = true;
                }
                ui.separator();
                if ui.add(pill("+ FILE", false, GOLD)).on_hover_text("Ajoute ce morceau à la file d'attente de la soirée").clicked() {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.queue_add(&p));
                }
                egui::ComboBox::from_id_salt("dans-liste").selected_text("+ liste").width(110.0).show_ui(ui, |ui| {
                    if s.crates.is_empty() {
                        ui.label(RichText::new("crée d'abord une liste (à gauche)").color(DIM));
                    }
                    for name in &s.crates {
                        if ui.button(name).clicked() {
                            let (n, p) = (name.clone(), row.path.clone());
                            acts.op(move |c, _| c.crate_add(&n, &p));
                            dirty = true;
                        }
                    }
                });
                if let Some(l) = &viewed
                    && ui.button(format!("Retirer de « {l} »")).clicked()
                {
                    let (n, p) = (l.clone(), row.path.clone());
                    acts.op(move |c, _| c.crate_remove(&n, &p));
                    dirty = true;
                }
            });
        });
        if dirty {
            self.refresh_rows();
        }
    }

    fn track_table(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        const ROW: f32 = 22.0;
        if s.lib_len == 0 && !s.scanning {
            ui.add_space(12.0);
            ui.label(RichText::new("Aucun morceau : choisis ton dossier de musique avec `music D:\\mix` dans la ligne de commande.").color(DIM));
            return;
        }
        let w = ui.available_width();
        let name_w = (w - 500.0).max(160.0);
        ui.horizontal(|ui| {
            for (label, width) in [
                ("", 24.0),
                ("BPM", 54.0),
                ("TON", 40.0),
                ("DURÉE", 52.0),
                ("NOTE", 70.0),
                ("ÉNERGIE", 50.0),
                ("TITRE", name_w),
                ("DOSSIER", 120.0),
            ] {
                cell(
                    ui,
                    width,
                    16.0,
                    label == "BPM",
                    RichText::new(label).small().color(DIM),
                );
            }
        });
        let master = s.bpm as f64;
        let (left, right) = (self.left, self.right);
        let mut dirty = false;
        egui::ScrollArea::vertical()
            .id_salt("morceaux")
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, self.rows.len(), |ui, range| {
                for i in range {
                    let row = self.rows[i].clone();
                    let selected = self.selected.as_ref() == Some(&row.path);
                    let id = ui.scope_id().with(("morceau", i));
                    let resp = ui
                        .dnd_drag_source(id, row.path.clone(), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(ROW - 4.0);
                                let mark = match row.score {
                                    Some(sc) if sc >= 0.8 => RichText::new("★★★").color(GREEN),
                                    Some(sc) if sc >= 0.55 => RichText::new("★★☆").color(ORANGE),
                                    Some(_) => RichText::new("★☆☆").color(DIM),
                                    None if row.played => RichText::new("✓").color(DIM),
                                    None => RichText::new(""),
                                };
                                cell(ui, 24.0, ROW - 4.0, false, mark.small());
                                let bpm = row
                                    .bpm
                                    .map(|b| format!("{b:.1}"))
                                    .unwrap_or_else(|| "?".into());
                                let near = row.bpm.is_some_and(|b| {
                                    [b, b * 2.0, b / 2.0]
                                        .iter()
                                        .any(|x| (x / master - 1.0).abs() <= 0.06)
                                });
                                cell(
                                    ui,
                                    54.0,
                                    ROW - 4.0,
                                    true,
                                    RichText::new(bpm).monospace().color(if near {
                                        TEXT
                                    } else {
                                        DIM
                                    }),
                                );
                                cell(
                                    ui,
                                    40.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.key.clone().unwrap_or_default())
                                        .color(VIOLET),
                                );
                                cell(
                                    ui,
                                    52.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.secs.map(clock).unwrap_or_default())
                                        .monospace()
                                        .color(DIM),
                                );
                                let stars = if row.note.stars > 0 { crate::live::stars_text(row.note.stars) } else { String::new() };
                                cell(ui, 70.0, ROW - 4.0, false, RichText::new(stars).color(GOLD));
                                ui.allocate_ui(Vec2::new(50.0, ROW - 4.0), |ui| {
                                    ui.set_min_size(Vec2::new(50.0, ROW - 4.0));
                                    if row.note.energy > 0 {
                                        let (r, _) = energy_bars(ui, Vec2::new(40.0, ROW - 9.0), row.note.energy, Sense::hover());
                                        if !row.vibe.is_empty() {
                                            r.on_hover_text(format!("énergie notée à la main : {}/5 — estimée d'après le son : {}", row.note.energy, row.vibe));
                                        }
                                    } else if row.auto > 0 {
                                        let (r, _) = energy_bars(ui, Vec2::new(40.0, ROW - 9.0), row.auto, Sense::hover());
                                        r.on_hover_text(format!("estimée d'après le son : énergie {} (note-la à la main pour la remplacer)", row.vibe));
                                    }
                                });
                                let color = if row.loaded {
                                    DECK[0]
                                } else if row.played {
                                    DIM
                                } else {
                                    TEXT
                                };
                                cell(
                                    ui,
                                    name_w,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(&row.name).color(color),
                                );
                                cell(
                                    ui,
                                    120.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(&row.folder).small().color(DIM),
                                );
                            })
                        })
                        .response;
                    if selected {
                        ui.painter().rect_filled(
                            resp.rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(70, 120, 220, 40),
                        );
                    }
                    let click = ui.interact(resp.rect, id.with("clic"), Sense::click());
                    if click.clicked() {
                        self.selected = Some(row.path.clone());
                    }
                    let load = |d: usize, acts: &mut Acts| {
                        let path = row.path.clone();
                        acts.op(move |c, sh| {
                            if let Err(e) = c.load_checked(d, &path, sh, false) {
                                say(format!("  ✗ {e}"));
                            }
                        });
                    };
                    if click.double_clicked() {
                        let path = row.path.clone();
                        acts.op(move |c, sh| match c.free_deck(sh) {
                            Some(d) => {
                                if let Err(e) = c.load_checked(d, &path, sh, false) {
                                    say(format!("  ✗ {e}"));
                                }
                            }
                            None => {
                                say("  aucun deck libre : glisse le morceau sur un deck à l'arrêt")
                            }
                        });
                    }
                    click.context_menu(|ui| {
                        if ui
                            .button(format!("Charger sur {}", deck_letter(left)))
                            .clicked()
                        {
                            load(left, acts);
                            ui.close();
                        }
                        if ui
                            .button(format!("Charger sur {}", deck_letter(right)))
                            .clicked()
                        {
                            load(right, acts);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Ajouter à la file d'attente").clicked() {
                            let p = row.path.clone();
                            acts.op(move |c, _| c.queue_add(&p));
                            ui.close();
                        }
                        if !s.crates.is_empty() {
                            ui.separator();
                            ui.menu_button("Ajouter à une liste", |ui| {
                                for name in &s.crates {
                                    if ui.button(name).clicked() {
                                        let (n, p) = (name.clone(), row.path.clone());
                                        acts.op(move |c, _| c.crate_add(&n, &p));
                                        dirty = true;
                                        ui.close();
                                    }
                                }
                            });
                        }
                        ui.menu_button("Étoiles", |ui| {
                            for n in (0..=5u8).rev() {
                                let label = if n == 0 { "effacer".to_string() } else { crate::live::stars_text(n) };
                                if ui.button(label).clicked() {
                                    let p = row.path.clone();
                                    acts.op(move |c, _| c.set_note(&p, Some(n), None));
                                    dirty = true;
                                    ui.close();
                                }
                            }
                        });
                    });
                }
            });
        if dirty {
            self.refresh_rows();
        }
    }

    // ─── Journal et ligne de commande ───────────────────────────────────────

    fn console(&mut self, ui: &mut Ui, acts: &mut Acts) {
        let input_h = 28.0;
        egui::ScrollArea::vertical()
            .id_salt("journal")
            .stick_to_bottom(true)
            .auto_shrink([false; 2])
            .max_height(ui.available_height() - input_h - 6.0)
            .show(ui, |ui| {
                for l in &self.log {
                    let color = if l.contains('✗') {
                        RED
                    } else if l.contains('✓') || l.contains('♪') {
                        GREEN
                    } else if l.starts_with('>') {
                        DECK[0]
                    } else {
                        Color32::from_rgb(170, 175, 190)
                    };
                    ui.label(RichText::new(l).monospace().size(12.0).color(color));
                }
            });
        ui.horizontal(|ui| {
            ui.label(RichText::new("›").strong().color(DECK[0]));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("commande (help, load b 3, mix a b 16, demandes on…)")
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            if resp.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                if up && !self.history.is_empty() {
                    let i = self
                        .hist
                        .map_or(self.history.len() - 1, |h| h.saturating_sub(1));
                    self.hist = Some(i);
                    self.input = self.history[i].clone();
                }
                if down && let Some(h) = self.hist {
                    if h + 1 < self.history.len() {
                        self.hist = Some(h + 1);
                        self.input = self.history[h + 1].clone();
                    } else {
                        self.hist = None;
                        self.input.clear();
                    }
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = self.input.trim().to_string();
                if !line.is_empty() {
                    self.log.push_back(format!("> {line}"));
                    self.history.push(line.clone());
                    acts.cmd(line);
                }
                self.input.clear();
                self.hist = None;
                resp.request_focus();
            }
        });
    }
}

// ─── Spotify, demandes du public, sampler ──────────────────────────────────

impl Gui {
    fn spotify_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let (busy, fetched) = {
            let p = self.spot.lock().unwrap();
            (p.busy, p.lists.is_some())
        };
        // Premier passage sur l'onglet : on lit les playlists.
        if s.spotify && !busy && !fetched {
            self.fetch_playlists();
        }
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if s.spotify {
                if ui.add_enabled(!busy, egui::Button::new(if busy { "lecture…" } else { "↻ Mes playlists" })).clicked() {
                    self.fetch_playlists();
                }
                if ui.button("♥ Titres likés → liste").on_hover_text("Tes titres likés deviennent la liste « Titres likés », associée à tes fichiers").clicked() {
                    acts.cmd("spotify import likes");
                }
                if ui.button("⟲ Synchroniser").on_hover_text("Réimporte les playlists modifiées sur Spotify, et cherche à nouveau les manquants").clicked() {
                    acts.cmd("spotify sync");
                }
                if ui.button("Exporter la soirée").on_hover_text("Les morceaux joués ce soir → une playlist Spotify privée").clicked() {
                    acts.cmd("spotify export");
                }
            }
        });
        if !s.spotify {
            self.spotify_login(ui);
            return;
        }
        // Jamais plus que la place restante : sinon le panneau grandit à chaque image.
        let h = ui.available_height().max(0.0);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 300.0).max(300.0);
            ui.allocate_ui_with_layout(Vec2::new(w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                let lists = self.spot.lock().unwrap().lists.clone();
                match lists {
                    None => {
                        ui.label(RichText::new("lecture de tes playlists…").color(DIM));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("✗ {e}")).color(RED));
                    }
                    Some(Ok(pls)) => {
                        egui::ScrollArea::vertical().id_salt("playlists").auto_shrink([false; 2]).show(ui, |ui| {
                            for (i, (name, count)) in pls.iter().enumerate() {
                                let crate_name = crate::spotify::safe_name(name);
                                let imported = s.crates.contains(&crate_name);
                                ui.horizontal(|ui| {
                                    cell(ui, 34.0, 20.0, true, RichText::new(format!("{}.", i + 1)).monospace().color(DIM));
                                    cell(ui, (w - 290.0).max(120.0), 20.0, false, RichText::new(name).color(if imported { GREEN } else { TEXT }));
                                    cell(ui, 90.0, 20.0, true, RichText::new(format!("{count} morceaux")).small().color(DIM));
                                    let label = if imported { "Réimporter" } else { "Importer" };
                                    if ui.small_button(label).on_hover_text("En faire une liste Platine, associée à tes fichiers (les manquants sont notés à côté)").clicked() {
                                        acts.cmd(format!("spotify import {}", i + 1));
                                    }
                                    if imported && ui.small_button("Voir").clicked() {
                                        self.query = format!("@{crate_name}");
                                        self.tab = Tab::Tracks;
                                    }
                                });
                            }
                        });
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("PLAYLIST DE LA SOIRÉE").small().strong().color(GREEN));
                match &s.live {
                    Some(l) if l.error.is_none() => {
                        if l.url.is_empty() {
                            ui.label("création en cours…");
                        } else {
                            ui.label(format!("{} · {} morceau(x) ajouté(s)", if l.public { "publique" } else { "privée" }, l.added));
                            ui.hyperlink_to("ouvrir sur Spotify", &l.url);
                            if !l.missing.is_empty() {
                                ui.label(RichText::new(format!("introuvables : {}", l.missing.len())).small().color(ORANGE)).on_hover_text(l.missing.join("\n"));
                            }
                            if l.public {
                                qr_code(ui, &l.url, (h - 90.0).clamp(60.0, 150.0));
                            }
                        }
                        if ui.small_button("Arrêter").clicked() {
                            acts.cmd("spotify live off");
                        }
                    }
                    other => {
                        if let Some(Some(e)) = other.as_ref().map(|l| l.error.as_ref()) {
                            ui.label(RichText::new(format!("✗ {e}")).color(RED));
                        }
                        ui.label(RichText::new("Remplie à chaque morceau joué (après 30 s dans la salle).").small().color(DIM));
                        if ui.button("Lancer (publique, QR code)").on_hover_text("Visible sur ton profil : le public peut la suivre").clicked() {
                            acts.cmd("spotify live");
                        }
                        if ui.button("Lancer (privée)").clicked() {
                            acts.cmd("spotify live prive");
                        }
                    }
                }
            });
        });
    }

    /// Liste d'achats : les morceaux de tes playlists Spotify absents de ta bibliothèque, à chercher
    /// sur Bandcamp ou Beatport ; à droite, l'import automatique de ce que tu télécharges.
    fn achats_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui.button("Ouvrir la page").on_hover_text("liste-achats.html dans ton dossier de musique : tous les liens, dans le navigateur").clicked() {
                acts.cmd("achats page");
            }
            if ui.button("⟲ Mettre à jour").on_hover_text("Sort de la liste ce qui est arrivé dans ta bibliothèque (et relit tes playlists Spotify)").clicked() {
                acts.cmd("achats maj");
            }
        });
        let h = ui.available_height().max(0.0);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 300.0).max(300.0);
            ui.allocate_ui_with_layout(Vec2::new(w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                if s.achats.is_empty() {
                    ui.add_space(6.0);
                    ui.label("Rien à acheter pour l'instant.");
                    ui.label(
                        RichText::new("Importe une playlist dans l'onglet SPOTIFY : les morceaux qui ne sont pas dans ta bibliothèque arrivent ici, avec un lien Bandcamp et un lien Beatport.")
                            .small()
                            .color(DIM),
                    );
                    return;
                }
                egui::ScrollArea::vertical().id_salt("achats").auto_shrink([false; 2]).show(ui, |ui| {
                    for (i, it) in s.achats.iter().enumerate() {
                        ui.horizontal(|ui| {
                            cell(ui, 34.0, 20.0, true, RichText::new(format!("{}.", i + 1)).monospace().color(DIM));
                            let who = format!("{}  ·  {}", it.artists.join(", "), it.sources.join(", "));
                            let text = (w - 330.0).max(140.0);
                            cell(ui, text * 0.62, 20.0, false, RichText::new(&it.title).color(TEXT));
                            cell(ui, text * 0.38, 20.0, false, RichText::new(who).small().color(DIM));
                            ui.hyperlink_to(RichText::new("Bandcamp").small().color(GREEN), it.bandcamp()).on_hover_text(format!("Chercher « {} » sur Bandcamp", it.query()));
                            ui.hyperlink_to(RichText::new("Beatport").small().color(DECK[1]), it.beatport()).on_hover_text(format!("Chercher « {} » sur Beatport", it.query()));
                            if ui.small_button("✕").on_hover_text("Ne plus le proposer (il ne reviendra pas aux prochaines synchros)").clicked() {
                                acts.cmd(format!("achats retire {}", i + 1));
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("IMPORT AUTOMATIQUE").small().strong().color(GOLD));
                match &s.inbox {
                    Some(d) => {
                        ui.label(format!("● surveille {}", d.display()));
                        ui.label(RichText::new("Archives Bandcamp (.zip) et morceaux Beatport : copiés dans ta musique (Artiste/Album), analysés, puis sortis de la liste. L'original reste dans Téléchargements.").small().color(DIM));
                        if ui.small_button("Couper").clicked() {
                            acts.cmd("achats import off");
                        }
                    }
                    None => {
                        ui.label(RichText::new("coupé").color(DIM));
                        if ui.button("Activer").on_hover_text("Surveille Téléchargements tant que Platine est ouverte").clicked() {
                            acts.cmd("achats import on");
                        }
                    }
                }
                if !s.imported.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("RANGÉS CETTE SESSION").small().strong().color(DIM));
                    for l in s.imported.iter().take(8) {
                        ui.label(RichText::new(l).small());
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Déjà téléchargés ? En console : achats import CHEMIN (un fichier ou un dossier).").small().color(DIM));
            });
        });
    }

    fn fetch_playlists(&mut self) {
        let spot = self.spot.clone();
        spot.lock().unwrap().busy = true;
        std::thread::spawn(move || {
            let r = crate::spotify::Session::open()
                .and_then(|mut s| s.playlists())
                .map(|v| v.into_iter().map(|p| (p.name, p.count)).collect());
            let mut p = spot.lock().unwrap();
            p.busy = false;
            p.lists = Some(r);
        });
    }

    /// Pas encore connecté : la marche à suivre, et la connexion depuis la fenêtre.
    fn spotify_login(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        ui.label("Spotify n'est pas connecté. Platine lit tes playlists et tes titres likés (pas le son) pour en faire des listes de tes fichiers.");
        ui.horizontal(|ui| {
            ui.label("1. Crée une appli (Web API) sur");
            ui.hyperlink_to("developer.spotify.com/dashboard", "https://developer.spotify.com/dashboard");
            ui.label("avec l'adresse de retour");
            ui.label(RichText::new("http://127.0.0.1:8888/callback").monospace());
        });
        ui.horizontal(|ui| {
            ui.label("2. Colle son Client ID :");
            ui.add(egui::TextEdit::singleline(&mut self.client_id).desired_width(300.0).font(egui::TextStyle::Monospace));
            let busy = self.spot.lock().unwrap().busy;
            if ui.add_enabled(!busy && self.client_id.trim().len() >= 16, egui::Button::new(if busy { "dans le navigateur…" } else { "Se connecter" })).clicked() {
                let (id, spot) = (self.client_id.trim().to_string(), self.spot.clone());
                spot.lock().unwrap().busy = true;
                std::thread::spawn(move || {
                    match crate::spotify::login(&id) {
                        Ok(who) => say(format!("  ✓ connecté à Spotify : {who}")),
                        Err(e) => say(format!("  ✗ Spotify : {e}")),
                    }
                    let mut p = spot.lock().unwrap();
                    p.busy = false;
                    p.lists = None;
                });
            }
        });
        ui.label(RichText::new("Le navigateur s'ouvre pour autoriser l'accès ; seul un jeton est gardé sur ce PC (jamais de mot de passe ni de secret).").small().color(DIM));
    }

    fn requests_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            match &s.requests {
                Some((url, reqs)) => {
                    ui.hyperlink_to(url, url);
                    if ui.button("Fermer la page").clicked() {
                        acts.cmd("demandes off");
                    }
                    if !reqs.is_empty() && ui.button("Tout effacer").clicked() {
                        acts.cmd("demandes clear");
                    }
                }
                None => {
                    if ui.button("Ouvrir la page des demandes").on_hover_text("Les invités du même Wi-Fi scannent un QR code, proposent un morceau et votent").clicked() {
                        acts.cmd("demandes on");
                    }
                }
            }
        });
        let Some((url, reqs)) = &s.requests else {
            ui.add_space(6.0);
            ui.label(RichText::new("Page sur le réseau local seulement. À la première ouverture, le pare-feu de Windows peut demander d'autoriser Platine.").color(DIM));
            return;
        };
        let h = ui.available_height();
        let (left, right) = (self.left, self.right);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - h - 20.0).max(300.0);
            ui.allocate_ui(Vec2::new(w, h), |ui| {
                if reqs.is_empty() {
                    ui.label(RichText::new("Aucune demande pour l'instant.").color(DIM));
                    return;
                }
                egui::ScrollArea::vertical().id_salt("demandes").auto_shrink([false; 2]).show(ui, |ui| {
                    for r in reqs {
                        ui.horizontal(|ui| {
                            cell(ui, 40.0, 20.0, false, RichText::new(format!("#{}", r.id)).monospace().color(DIM));
                            cell(ui, 46.0, 20.0, false, RichText::new(format!("♥ {}", r.votes)).color(VIOLET));
                            cell(ui, 44.0, 20.0, false, RichText::new(&r.at).small().color(DIM));
                            let text = RichText::new(&r.text).color(if r.played { DIM } else { TEXT });
                            cell(ui, (w - 470.0).max(120.0), 20.0, false, if r.played { text.strikethrough() } else { text });
                            let found = match (&r.found, r.played) {
                                (_, true) => RichText::new("✓ jouée").color(GREEN),
                                (Some(f), _) => RichText::new(format!("→ {f}")).color(DECK[0]),
                                (None, _) => RichText::new("pas dans ta bibliothèque").color(DIM),
                            };
                            cell(ui, 160.0, 20.0, false, found.small());
                            let can = r.found.is_some() && !r.played;
                            for d in [left, right] {
                                if ui.add_enabled(can, egui::Button::new(RichText::new(format!("→ {}", deck_letter(d))).color(DECK[d])).small()).on_hover_text(format!("Charger sur le deck {}", deck_letter(d))).clicked() {
                                    acts.cmd(format!("demandes load {} {}", deck_letter(d).to_ascii_lowercase(), r.id));
                                }
                            }
                            if !r.played && ui.small_button("✓").on_hover_text("Marquer jouée").clicked() {
                                acts.cmd(format!("demandes ok {}", r.id));
                            }
                            if ui.small_button("×").on_hover_text("Retirer de la page").clicked() {
                                acts.cmd(format!("demandes del {}", r.id));
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                qr_code(ui, url, (h - 30.0).clamp(60.0, 170.0));
                ui.label(RichText::new("à montrer au public").small().color(DIM));
            });
        });
    }

    fn sampler_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.label(RichText::new("volume").color(DIM));
            let mut vol = s.pad_vol;
            if ui.add(egui::Slider::new(&mut vol, 0.0..=2.0).show_value(false)).changed() {
                acts.op(move |c, _| c.set_pad_vol(vol));
            }
            ui.add_space(12.0);
            ui.label(RichText::new("enregistrer").color(DIM));
            for bars in [1.0, 2.0, 4.0, 8.0] {
                if ui.add(pill(&format!("{bars} mes."), self.sample_bars == bars, RED)).on_hover_text("Longueur enregistrée par « ● Enregistrer » (clic droit sur un pad)").clicked() {
                    self.sample_bars = bars;
                }
            }
        });
        let gap = 8.0;
        let h = (ui.available_height() - 24.0).max(40.0);
        let w = ((ui.available_width() - gap * 7.0) / 8.0).max(60.0);
        let selected = self.selected.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for i in 0..crate::pads::PADS {
                let n = i + 1;
                let on = s.pads_on & (1 << i) != 0;
                let recording = self.sampling.is_some_and(|(p, _)| p == i);
                let (label, color) = match (&s.pads[i], recording) {
                    (_, true) => (format!("{n}\n● REC"), RED),
                    (Some((name, looped)), _) => (format!("{n}{}\n{name}", if *looped { "  ⟲" } else { "" }), if *looped { TEAL } else { ORANGE }),
                    (None, _) => (format!("{n}\nvide"), PAD_OFF),
                };
                let r = pad_button(ui, Vec2::new(w, h), &label, if on || recording { color } else { color.gamma_multiply(0.45) }, on || recording);
                if r.clicked() {
                    acts.op(move |c, _| c.pad(n));
                }
                // Un morceau lâché sur un pad : le son du pad.
                if let Some(path) = r.dnd_release_payload::<PathBuf>() {
                    let path = (*path).clone();
                    acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::File(path))));
                }
                let bars = self.sample_bars;
                let bpm = s.bpm;
                let mut sample = false;
                r.context_menu(|ui| {
                    if ui.button(format!("● Enregistrer {bars} mesure(s) du master ici")).clicked() {
                        sample = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Corne de brume").clicked() {
                        acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Airhorn)));
                        ui.close();
                    }
                    if ui.button("Sirène").clicked() {
                        acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Siren)));
                        ui.close();
                    }
                    if let Some(path) = &selected {
                        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        let p = path.clone();
                        if ui.button(format!("« {name} » (coup unique)")).clicked() {
                            acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::File(p))));
                            ui.close();
                        }
                        let p = path.clone();
                        if ui.button(format!("« {name} » en boucle de 4 mesures")).clicked() {
                            acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Loop { path: p, bars: 4 })));
                            ui.close();
                        }
                    }
                    if s.pads[i].is_some() && ui.button("Vider").clicked() {
                        acts.op(move |c, _| c.set_pad(n, None));
                        ui.close();
                    }
                });
                if sample {
                    self.start_sample(n, bars, bpm, acts);
                }
                r.on_hover_text("Clic : joue (une boucle : lance / arrête) · clic droit : choisir le son ou enregistrer · glisse un morceau dessus");
            }
        });
        ui.label(RichText::new("Les boucles (⟲) jouent calées sur le tempo ; « Enregistrer » capte ce qui sort, à partir de la mesure suivante. Ctrl+F1…F8 : jouer · Ctrl+Maj+F1…F8 : enregistrer 4 mesures.").small().color(DIM));
    }

    /// Rack d'effets du master : un bloc par effet (marche, dosage, temps), calés sur le tempo.
    fn fx_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui.add_enabled(s.mfx.iter().any(|u| u.0), egui::Button::new("Tout couper")).clicked() {
                acts.cmd("effet off");
            }
            ui.label(RichText::new("sur le master, après le filtre · Ctrl+1…5 · double-clic sur un bouton : 50 %").small().color(DIM));
        });
        // Temps proposés : retards pour l'écho, périodes de balayage pour les autres.
        const TIMES: [&[f32]; 5] = [&[0.25, 0.5, 0.75, 1.0, 2.0], &[], &[2.0, 4.0, 8.0, 16.0, 32.0], &[2.0, 4.0, 8.0, 16.0, 32.0], &[1.0, 2.0, 4.0, 8.0, 16.0]];
        const HINT: [&str; 5] = [
            "répétitions calées sur le tempo ; la traîne continue quand on coupe",
            "salle : la traîne continue quand on coupe",
            "balayage de phase sur la période",
            "le « jet » qui balaie sur la période",
            "passe-bas qui s'ouvre et se ferme sur la période",
        ];
        // Instantanés de la console et macros.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("INSTANTANÉS").small().strong().color(DIM));
            let shift = ui.input(|i| i.modifiers.shift);
            for (i, st) in s.snaps.iter().enumerate() {
                let (n, st) = (i + 1, *st);
                let r = ui
                    .add(pill(&format!(" {n} "), st == 2, if st == 0 { DIM } else { GOLD }))
                    .on_hover_text(if st == 0 { "Vide — clic : garde la console actuelle ici (volumes, EQ, filtres, crossfader, effets)" } else { "Clic : rappelle · Maj+clic : en 4 mesures · clic droit : garde la console actuelle ici" });
                if r.clicked() && st != 0 {
                    acts.op(move |c, sh| {
                        c.snap_recall(n, if shift { 4.0 } else { 0.0 }, sh);
                    });
                } else if r.clicked() || r.secondary_clicked() {
                    acts.op(move |c, _| c.snap_save(n));
                }
            }
            // Rappel en fondu : où il en est, et de quoi l'arrêter seul (les curseurs le suivent).
            if let Some((n, t)) = s.snap_fade {
                ui.label(RichText::new(format!("▸ {n} · {:.0} %", t * 100.0)).small().strong().color(GOLD));
                if ui.add(pill("STOP", false, RED)).on_hover_text("Le fondu s'arrête où il en est : la console y reste (`rappel stop`)").clicked() {
                    acts.cmd("rappel stop");
                }
                if ui.add(pill("ANNULER", false, DIM)).on_hover_text("Retour d'un coup à la console d'avant le rappel (`rappel annule`)").clicked() {
                    acts.cmd("rappel annule");
                }
            }
            ui.separator();
            ui.label(RichText::new("MACROS").small().strong().color(DIM));
            if s.macros.is_empty() {
                ui.label(RichText::new("un geste, plusieurs réglages — dans la console : macro montee filtre a 0..0.8, echo a 0..0.5").small().color(DIM));
            }
            for (name, value, text) in &s.macros {
                let mut v = *value;
                ui.label(RichText::new(name).small().strong().color(TEAL));
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false)).on_hover_text(text).changed() {
                    let name = name.clone();
                    acts.op(move |c, _| {
                        c.macro_set(&name, v);
                    });
                }
            }
        });
        let gap = 8.0;
        let w = ((ui.available_width() - gap * 4.0) / 5.0).max(120.0);
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (slot, (name, _)) in crate::engine::MFX.iter().enumerate() {
                let (on, amt, beats) = s.mfx[slot];
                let frame = egui::Frame::new()
                    .fill(if on { TEAL.gamma_multiply(0.12) } else { PANEL })
                    .stroke(Stroke::new(1.0, if on { TEAL } else { PANEL2 }))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(8));
                ui.allocate_ui(Vec2::new(w, h), |ui| {
                    frame.show(ui, |ui| {
                        ui.set_width(w - 18.0);
                        ui.horizontal(|ui| {
                            if ui.add(pill(&format!("{} {}", slot + 1, name.to_uppercase()), on, TEAL)).on_hover_text(HINT[slot]).clicked() {
                                acts.op(move |c, _| c.set_mfx(slot, Some(!on), None, None, true));
                            }
                            if let Some(v) = knob(ui, ui.scope_id().with(("mfx", slot)), amt, 0.0, 1.0, 0.5, TEAL, 30.0) {
                                acts.op(move |c, _| c.set_mfx(slot, None, Some(v), None, false));
                            }
                            ui.label(RichText::new(format!("{:.0} %", amt * 100.0)).small().color(DIM));
                        });
                        ui.horizontal_wrapped(|ui| {
                            for &b in TIMES[slot] {
                                let label = crate::live::fx_time(b).replace(" temps", "");
                                if ui.add(pill(&label, (beats - b).abs() < 1e-3, TEAL)).on_hover_text(crate::live::fx_time(b)).clicked() {
                                    acts.op(move |c, _| c.set_mfx(slot, None, None, Some(b), true));
                                }
                            }
                        });
                    });
                });
            }
        });
    }

    /// Sampler : enregistre `bars` mesures du master dans le pad `n` (1 … 8) ; le pad clignote jusqu'à la fin.
    fn start_sample(&mut self, n: usize, bars: f32, bpm: f32, acts: &mut Acts) {
        let bar = 240.0 / bpm.max(20.0) as f64;
        self.sampling = Some((n - 1, Instant::now() + Duration::from_secs_f64(bar * (bars as f64 + 1.0) + 0.5)));
        acts.op(move |c, sh| c.sample(n, bars, sh));
    }
}

/// La courbe d'énergie d'une soirée, dans un rectangle (1 en bas, 5 en haut).
fn curve_line(p: &egui::Painter, rect: Rect, curve: crate::plan::Curve, color: Color32) {
    let pts: Vec<Pos2> = (0..=48)
        .map(|i| {
            let x = i as f64 / 48.0;
            let e = curve.at(x);
            egui::pos2(rect.left() + x as f32 * rect.width(), rect.bottom() - (e - 1.0) / 4.0 * rect.height())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}

/// QR code dessiné (carré blanc, modules noirs), pour la page des demandes ou la playlist de la soirée.
fn qr_code(ui: &mut Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else { return };
    let n = code.width();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(4), Color32::WHITE);
    let quiet = 2.0;
    let m = size / (n as f32 + quiet * 2.0);
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % n) as f32 + quiet, (i / n) as f32 + quiet);
            p.rect_filled(Rect::from_min_size(rect.min + Vec2::new(x * m, y * m), Vec2::splat(m + 0.3)), CornerRadius::ZERO, Color32::BLACK);
        }
    }
}

/// Éditeur du code d'un set .dj, dans la fenêtre.
struct Editor {
    deck: usize,
    path: PathBuf,
    name: String,
    text: String,
    /// Le fichier tel qu'on l'a lu ou enregistré : pour voir s'il change ailleurs (VS Code…).
    disk: String,
    /// Vérification du texte : pistes et remarques, ou (ligne, erreur).
    check: Result<(usize, Vec<String>), (usize, String)>,
    checked: String,
    /// Le fichier a changé sur le disque pendant qu'on modifiait ici.
    conflict: Option<String>,
    polled: Instant,
    /// Rechercher (Ctrl+F) : le texte cherché, le remplacement, l'occurrence courante.
    find: Option<String>,
    replace: String,
    hit: usize,
    find_focus: bool,
    /// Aller à une ligne (erreur, occurrence) : ligne, sélection en caractères, donner le focus au code.
    goto: Option<Goto>,
    /// Fermeture demandée avec des modifications non enregistrées.
    closing: bool,
}

/// Aller à une ligne de l'éditeur : (ligne, sélection en caractères, donner le focus au code).
type Goto = (usize, Option<(usize, usize)>, bool);

/// Les occurrences de `needle` dans `text` (octets, sans chevauchement, majuscules ignorées).
fn find_all(text: &str, needle: &str) -> Vec<std::ops::Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let (hay, pin) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(&pin) {
        let a = from + i;
        out.push(a..a + pin.len());
        from = a + pin.len();
    }
    out
}

/// Numéro de ligne (à partir de 1) de l'octet `at`.
fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

/// Début (en octets) de la ligne `line` (à partir de 1).
fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.match_indices('\n').nth(line - 2).map_or(text.len(), |(i, _)| i + 1)
}

/// Surligne les occurrences dans le texte coloré (`cur` : l'occurrence courante, plus vive).
fn highlight(job: &mut egui::text::LayoutJob, hits: &[std::ops::Range<usize>], cur: usize) {
    use egui::text::{ByteIndex as B, LayoutSection};
    if hits.is_empty() {
        return;
    }
    let mut out: Vec<LayoutSection> = Vec::with_capacity(job.sections.len() + hits.len() * 2);
    let mut j = 0;
    for sec in job.sections.drain(..) {
        let (first, end) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut start = first;
        while j < hits.len() && hits[j].end <= start {
            j += 1;
        }
        let mut k = j;
        while k < hits.len() && hits[k].start < end {
            let (a, b) = (hits[k].start.max(start), hits[k].end.min(end));
            if a > start {
                out.push(LayoutSection { leading_space: 0.0, byte_range: B(start)..B(a), format: sec.format.clone(), ..sec.clone() });
            }
            let mut f = sec.format.clone();
            if k == cur {
                f.background = GOLD;
                f.color = Color32::BLACK;
            } else {
                f.background = Color32::from_rgba_unmultiplied(230, 190, 90, 60);
            }
            out.push(LayoutSection { leading_space: 0.0, byte_range: B(a)..B(b), format: f, ..sec.clone() });
            start = b;
            if hits[k].end > end {
                break;
            }
            k += 1;
        }
        if start < end {
            out.push(LayoutSection { leading_space: if start == first { sec.leading_space } else { 0.0 }, byte_range: B(start)..B(end), ..sec });
        }
    }
    job.sections = out;
}

/// Coloration du code .dj : commentaires, motifs entre guillemets, nombres, noms de pistes, mots du langage.
fn dj_layout(text: &str, err_line: Option<usize>, track: Color32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let font = egui::FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    let keyword = |w: &str| crate::lang::PARAM_NAMES.split(' ').chain(crate::lang::TRACK_KEYS.split(' ')).any(|k| k == w);
    const SOUNDS: [&str; 14] = ["sine", "saw", "square", "tri", "supersaw", "noise", "pluck", "fm", "sin", "sqr", "rand", "up", "down", "updown"];
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let bg = if err_line == Some(n + 1) { Color32::from_rgba_unmultiplied(255, 72, 72, 46) } else { Color32::TRANSPARENT };
        let mut put = |s: &str, color: Color32| {
            job.append(s, 0.0, TextFormat { font_id: font.clone(), color, background: bg, ..Default::default() });
        };
        let indented = line.starts_with([' ', '\t']);
        let mut first = true;
        let mut rest = line;
        while !rest.is_empty() {
            let c = rest.chars().next().unwrap_or(' ');
            let take = |rest: &str, keep: &dyn Fn(char) -> bool| rest.char_indices().find(|(_, ch)| !keep(*ch)).map_or(rest.len(), |(i, _)| i);
            if rest.starts_with("//") {
                let end = rest.find('\n').unwrap_or(rest.len());
                put(&rest[..end], DIM);
                rest = &rest[end..];
            } else if c == '"' {
                let end = rest[1..].find(['"', '\n']).map_or(rest.len(), |i| i + 2).min(rest.len());
                put(&rest[..end], GOLD);
                rest = &rest[end..];
                first = false;
            } else if c.is_ascii_digit() || (matches!(c, '-' | '.') && rest[1..].starts_with(|d: char| d.is_ascii_digit())) {
                let end = 1 + take(&rest[1..], &|ch| ch.is_ascii_digit() || ch == '.');
                put(&rest[..end], TEAL);
                rest = &rest[end..];
                first = false;
            } else if c == '$' {
                // `$nom` : une variable définie par let / preset.
                let end = 1 + take(&rest[1..], &|ch| ch.is_alphanumeric() || ch == '_');
                put(&rest[..end], GOLD);
                rest = &rest[end..];
                first = false;
            } else if c.is_alphabetic() || c == '_' {
                let end = take(rest, &|ch| ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '.'));
                let w = &rest[..end];
                let color = if first && !indented {
                    if crate::lang::MASTER_KEYS.contains(&w) || matches!(w, "scene" | "map" | "let" | "preset") { BLUE } else { track }
                } else if keyword(w) || matches!(w, "preset" | "last") {
                    VIOLET
                } else if SOUNDS.contains(&w) {
                    ORANGE
                } else {
                    TEXT
                };
                put(w, color);
                rest = &rest[end..];
                first = false;
            } else {
                let end = c.len_utf8();
                put(&rest[..end], if c.is_whitespace() { TEXT } else { DIM });
                rest = &rest[end..];
            }
        }
    }
    job
}

impl Gui {
    /// Ouvre l'éditeur sur le set du deck `d`.
    /// Change d'espace de travail, et prépare ce qu'il montre.
    fn set_workspace(&mut self, ws: Workspace, s: &Snap) {
        self.ws = ws;
        match ws {
            Workspace::Prep => self.tab = Tab::Tracks,
            Workspace::Analyse => {
                self.tab = Tab::Timeline;
                self.diag_open = true;
            }
            // L'éditeur s'ouvre sur le set du deck actif (sinon le premier set chargé).
            Workspace::Code | Workspace::Hybrid if self.editor.is_none() => {
                let set = |d: usize| match &s.decks[d].content {
                    Content::Set { path, name, .. } => Some((d, path.clone(), name.clone())),
                    _ => None,
                };
                if let Some((d, path, name)) = set(self.focus).or_else(|| (0..DECKS).find_map(set)) {
                    self.open_editor(d, &path, &name);
                }
            }
            _ => {}
        }
    }

    /// Espace LIVE CODING sans éditeur ouvert : les sets chargés, à ouvrir d'un clic.
    fn code_home(&mut self, ui: &mut Ui, s: &Snap) {
        let sets: Vec<(usize, PathBuf, String)> = (0..DECKS)
            .filter_map(|d| match &s.decks[d].content {
                Content::Set { path, name, .. } => Some((d, path.clone(), name.clone())),
                _ => None,
            })
            .collect();
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("LIVE CODING").size(22.0).strong().color(GOLD));
            ui.add_space(8.0);
            if sets.is_empty() {
                ui.label(RichText::new("Aucun set .dj sur les decks : `load a mon-set.dj` dans la console, ou glisse un .dj sur un deck (espace PERFORMANCE DJ).").color(DIM));
            } else {
                ui.label(RichText::new("Quel set coder ?").color(DIM));
            }
            for (d, path, name) in sets {
                if ui.add(pill(&format!("✎ {} — {name}", deck_letter(d)), false, DECK[d])).clicked() {
                    self.open_editor(d, &path, &name);
                }
            }
        });
    }

    fn open_editor(&mut self, d: usize, path: &Path, name: &str) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                crate::live::say(format!("  ✗ {} : {e}", path.display()));
                return;
            }
        };
        let mut ed = Editor {
            deck: d,
            path: path.to_path_buf(),
            name: name.to_string(),
            disk: text.clone(),
            text,
            check: Ok((0, Vec::new())),
            checked: String::from("\u{0}"),
            conflict: None,
            polled: Instant::now(),
            find: None,
            replace: String::new(),
            hit: 0,
            find_focus: false,
            goto: None,
            closing: false,
        };
        self.recheck(&mut ed);
        self.editor = Some(ed);
    }

    fn recheck(&self, ed: &mut Editor) {
        if ed.checked == ed.text {
            return;
        }
        let r = self.ctl.lock().unwrap().check_set_src(ed.deck, &ed.text);
        ed.check = r.map_err(|e| (e.line, e.msg));
        ed.checked = ed.text.clone();
    }

    /// L'éditeur de code : fenêtre flottante, ou ancré (sur le côté, ou à la place des decks) selon
    /// l'espace de travail. Rend vrai s'il s'est affiché.
    fn editor_window(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts, dock: Dock) -> bool {
        let ctx = &ui.ctx().clone();
        let Some(mut ed) = self.editor.take() else { return false };
        // Le set a quitté le deck : l'éditeur se ferme, sauf s'il reste des modifications à enregistrer.
        let still = matches!(&s.decks[ed.deck].content, Content::Set { path, .. } if *path == ed.path);
        if !still && ed.text == ed.disk {
            return false;
        }
        // Le fichier modifié ailleurs : repris tel quel si on n'a rien changé ici, sinon on demande.
        if ed.polled.elapsed() > Duration::from_millis(800) {
            ed.polled = Instant::now();
            if let Ok(now) = std::fs::read_to_string(&ed.path)
                && now != ed.disk
            {
                if ed.text == ed.disk {
                    ed.text = now.clone();
                    ed.disk = now;
                } else if ed.conflict.as_ref() != Some(&now) && now != ed.text {
                    ed.conflict = Some(now);
                }
            }
        }
        self.recheck(&mut ed);
        let d = ed.deck;
        let dirty = ed.text != ed.disk;
        let mut open = true;
        let mut shut = false;
        let mut save = ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S)));
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F))) {
            // Le texte sélectionné devient la recherche.
            let id = egui::Id::unique(("code_edit", d));
            let sel = egui::text_edit::TextEditState::load(ctx, id).and_then(|st| st.cursor.char_range()).and_then(|r| {
                let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
                let t: String = ed.text.chars().skip(a).take(b - a).collect();
                (!t.is_empty() && !t.contains('\n')).then_some(t)
            });
            ed.find = Some(sel.or(ed.find.take()).unwrap_or_default());
            ed.find_focus = true;
        }
        let hits = ed.find.as_deref().map(|f| find_all(&ed.text, f)).unwrap_or_default();
        if ed.hit >= hits.len() {
            ed.hit = 0;
        }
        // Ouvert du côté de l'autre deck : celui qu'on code reste visible (scènes, pistes).
        let screen = ctx.content_rect();
        let x = if self.left == d { screen.center().x + 8.0 } else { screen.left() + 16.0 };
        let title = RichText::new(format!("Code — {} (deck {})", ed.name, deck_letter(d))).color(DECK[d]);
        let mut body = |ui: &mut Ui| {
                ui.horizontal(|ui| {
                    match &ed.check {
                        Ok((n, w)) if w.is_empty() => {
                            ui.label(RichText::new(format!("✓ {n} piste{}", if *n > 1 { "s" } else { "" })).color(GREEN));
                        }
                        Ok((n, w)) => {
                            ui.label(RichText::new(format!("✓ {n} piste{}", if *n > 1 { "s" } else { "" })).color(GREEN));
                            ui.label(RichText::new(format!("⚠ {}", w.join(" · "))).color(ORANGE));
                        }
                        Err((line, msg)) => {
                            let r = ui.add(egui::Label::new(RichText::new(format!("✗ ligne {line} : {msg}")).color(RED)).sense(egui::Sense::click()));
                            if r.on_hover_text("Clic : aller à la ligne").clicked() {
                                let at = ed.text[..line_start(&ed.text, *line)].chars().count();
                                ed.goto = Some((*line, Some((at, at)), true));
                            }
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if dirty { "ENREGISTRER (Ctrl+S)" } else { "ENREGISTRÉ" };
                        let tip = if ed.check.is_err() {
                            "Il reste une erreur : le fichier sera écrit, mais l'ancienne version continuera de jouer"
                        } else {
                            "Écrit le fichier : le nouveau code entre à la prochaine mesure"
                        };
                        if ui.add_enabled(dirty, pill(label, dirty, GREEN)).on_hover_text(tip).clicked() {
                            save = true;
                        }
                        if dirty && ui.add(pill("ANNULER LES MODIFS", false, DIM)).clicked() {
                            ed.text = ed.disk.clone();
                        }
                        if ui.add(pill("🔍", ed.find.is_some(), GOLD)).on_hover_text("Rechercher et remplacer (Ctrl+F)").clicked() {
                            if ed.find.is_some() {
                                ed.find = None;
                            } else {
                                ed.find = Some(String::new());
                                ed.find_focus = true;
                            }
                        }
                    });
                });
                if !still {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.label(RichText::new("Ce set n'est plus sur le deck : enregistre tes modifications ou ferme sans les garder.").color(ORANGE));
                    });
                }
                if ed.closing {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Modifications non enregistrées.").color(ORANGE));
                            if ui.button("Enregistrer et fermer").clicked() {
                                save = true;
                                shut = true;
                            }
                            if ui.button("Fermer sans enregistrer").clicked() {
                                ed.text = ed.disk.clone();
                                shut = true;
                            }
                            if ui.button("Continuer").clicked() {
                                ed.closing = false;
                            }
                        });
                    });
                }
                if let Some(needle) = ed.find.as_mut() {
                    // Recalculées ici : le texte a pu changer plus haut dans cette image.
                    let hits = find_all(&ed.text, needle);
                    // 0 : l'occurrence courante, 1 : la suivante, -1 : la précédente.
                    let mut step: Option<i32> = None;
                    let mut replace_one = false;
                    let mut replace_all = false;
                    let mut close = false;
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(needle).hint_text("rechercher").desired_width(180.0).font(egui::TextStyle::Monospace));
                        if ed.find_focus {
                            r.request_focus();
                            ed.find_focus = false;
                        }
                        if r.changed() {
                            ed.hit = 0;
                            step = Some(0);
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            step = Some(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 });
                            r.request_focus();
                        }
                        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                        let n = hits.len();
                        ui.label(RichText::new(if needle.is_empty() { String::new() } else if n == 0 { "aucune".into() } else { format!("{}/{n}", ed.hit + 1) }).small().color(if n == 0 && !needle.is_empty() { RED } else { DIM }));
                        if ui.small_button("▲").on_hover_text("Précédente (Maj+Entrée)").clicked() {
                            step = Some(-1);
                        }
                        if ui.small_button("▼").on_hover_text("Suivante (Entrée)").clicked() {
                            step = Some(1);
                        }
                        ui.add(egui::TextEdit::singleline(&mut ed.replace).hint_text("remplacer par").desired_width(140.0).font(egui::TextStyle::Monospace));
                        if ui.add_enabled(n > 0, egui::Button::new("Remplacer").small()).clicked() {
                            replace_one = true;
                        }
                        if ui.add_enabled(n > 0, egui::Button::new("Tout").small()).on_hover_text("Remplacer toutes les occurrences (Ctrl+Z pour revenir)").clicked() {
                            replace_all = true;
                        }
                        if ui.small_button("✖").clicked() {
                            close = true;
                        }
                    });
                    if replace_all {
                        let mut out = String::with_capacity(ed.text.len());
                        let mut last = 0;
                        for h in &hits {
                            out.push_str(&ed.text[last..h.start]);
                            out.push_str(&ed.replace);
                            last = h.end;
                        }
                        out.push_str(&ed.text[last..]);
                        ed.text = out;
                    } else if replace_one && let Some(h) = hits.get(ed.hit) {
                        ed.text.replace_range(h.clone(), &ed.replace);
                    } else if let Some(dir) = step
                        && !hits.is_empty()
                    {
                        let n = hits.len() as i32;
                        ed.hit = ((ed.hit as i32 + dir).rem_euclid(n)) as usize;
                        let h = &hits[ed.hit];
                        let (a, b) = (ed.text[..h.start].chars().count(), ed.text[..h.end].chars().count());
                        ed.goto = Some((line_of(&ed.text, h.start), Some((a, b)), false));
                    }
                    if close {
                        ed.find = None;
                    }
                }
                if let Some(other) = ed.conflict.clone() {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Le fichier a changé ailleurs pendant que tu modifiais ici.").color(ORANGE));
                            if ui.button("Prendre la version du disque").clicked() {
                                ed.text = other.clone();
                                ed.disk = other.clone();
                                ed.conflict = None;
                            }
                            if ui.button("Garder la mienne").clicked() {
                                ed.disk = other.clone();
                                ed.conflict = None;
                            }
                        });
                    });
                }
                let err_line = ed.check.as_ref().err().map(|(l, _)| *l);
                let color = DECK[d];
                // Pas de retour à la ligne : les colonnes des sets restent alignées (défilement horizontal).
                let needle = ed.find.clone().filter(|f| !f.is_empty());
                let cur = ed.hit;
                let cur_line = needle.as_deref().and_then(|f| find_all(&ed.text, f).get(cur).map(|h| line_of(&ed.text, h.start)));
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let mut job = dj_layout(buf.as_str(), err_line, color);
                    if let Some(f) = &needle {
                        highlight(&mut job, &find_all(buf.as_str(), f), cur);
                    }
                    job.wrap.max_width = f32::INFINITY;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let edit_id = egui::Id::unique(("code_edit", d));
                if let Some((_, Some((a, b)), focus)) = ed.goto {
                    let mut st = egui::text_edit::TextEditState::load(ui.ctx(), edit_id).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                    st.store(ui.ctx(), edit_id);
                    if focus {
                        ui.memory_mut(|m| m.request_focus(edit_id));
                    }
                }
                let font = egui::FontId::monospace(13.0);
                let row_h = ui.fonts_mut(|f| f.row_height(&font));
                egui::ScrollArea::both().id_salt(("code", d)).auto_shrink([false; 2]).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        // Numéros de ligne, alignés sur le code (même police, même marge).
                        let lines = ed.text.split('\n').count().max(1);
                        let digits = lines.to_string().len().max(2);
                        let mut job = egui::text::LayoutJob::default();
                        for n in 1..=lines {
                            let col = if err_line == Some(n) {
                                RED
                            } else if cur_line == Some(n) {
                                GOLD
                            } else {
                                Color32::from_gray(90)
                            };
                            job.append(&format!("{n:>digits$}{}", if n < lines { "\n" } else { "" }), 0.0, egui::text::TextFormat { font_id: font.clone(), color: col, ..Default::default() });
                        }
                        let g = ui.vertical(|ui| {
                            ui.add_space(2.0);
                            ui.add(egui::Label::new(job).selectable(false));
                        });
                        if let Some((line, _, _)) = ed.goto.take() {
                            let top = g.response.rect.top() + 2.0 + (line.max(1) - 1) as f32 * row_h;
                            ui.scroll_to_rect(Rect::from_min_size(egui::pos2(g.response.rect.left(), top), Vec2::new(1.0, row_h)), Some(egui::Align::Center));
                        }
                        ui.add(
                            egui::TextEdit::multiline(&mut ed.text)
                                .id(edit_id)
                                .code_editor()
                                .margin(egui::Margin::symmetric(4, 2))
                                .desired_width(f32::INFINITY)
                                .desired_rows(18)
                                .lock_focus(true)
                                .layouter(&mut layouter),
                        );
                    });
                });
            };
        match dock {
            Dock::Float => {
                egui::Window::new(title)
                    .open(&mut open)
                    .default_pos(egui::pos2(x, screen.top() + 90.0))
                    .default_size(Vec2::new(640.0, 460.0))
                    .min_size(Vec2::new(360.0, 200.0))
                    .collapsible(true)
                    .show(ctx, body);
            }
            Dock::Side | Dock::Center => {
                let frame = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::same(8));
                let inner = |ui: &mut Ui| {
                    ui.horizontal(|ui| {
                        ui.label(title.strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(pill("✕", false, DIM)).on_hover_text("Fermer l'éditeur").clicked() {
                                open = false;
                            }
                        });
                    });
                    body(ui);
                };
                if dock == Dock::Side {
                    // Les decks gardent 1100 px si la fenêtre le permet ; on peut élargir l'éditeur à la main
                    // (en dessous de 1060 px, un seul deck reste affiché à côté de la console de mixage).
                    let room = screen.width() - 1100.0;
                    egui::Panel::right("code-ancre").resizable(true).default_size(room.clamp(360.0, screen.width() * 0.42)).min_size(360.0).max_size((screen.width() - 620.0).max(360.0)).frame(frame).show(ui, inner);
                } else {
                    egui::CentralPanel::default().frame(frame).show(ui, inner);
                }
            }
        }
        if save && ed.text != ed.disk {
            let src = ed.text.clone();
            ed.disk = src.clone();
            ed.conflict = None;
            if still {
                acts.op(move |c, _| {
                    if let Err(e) = c.save_set_src(d, &src) {
                        crate::live::say(format!("  ✗ {e}"));
                    }
                });
            } else if let Err(e) = std::fs::write(&ed.path, &src) {
                // Le set n'est plus sur le deck : on écrit seulement le fichier.
                crate::live::say(format!("  ✗ {} : {e}", ed.path.display()));
            }
        }
        if shut {
            return true;
        }
        // Fermer avec des modifications : on demande d'abord.
        if !open && ed.text != ed.disk {
            ed.closing = true;
            open = true;
        }
        if open {
            self.editor = Some(ed);
        }
        true
    }
}

/// Une ligne de la file (ou la file vide) reçoit un morceau glissé : il prend cette place.
fn drop_into_queue(ui: &Ui, r: &egui::Response, at: usize, acts: &mut Acts) {
    if r.dnd_hover_payload::<PathBuf>().is_some() {
        let y = r.rect.top();
        ui.painter().hline(r.rect.x_range(), y, egui::Stroke::new(2.0, GOLD));
    }
    if let Some(p) = r.dnd_release_payload::<PathBuf>() {
        let p = (*p).clone();
        acts.op(move |c, _| c.queue_insert(&p, at));
    }
}

/// Ce qu'on ouvre depuis un deck .dj.
#[derive(Clone, Copy, PartialEq)]
enum SetOpen {
    Code,
    Steps,
    Live,
    Piano,
}

/// Deck qui joue un set .dj : versions, scènes, pistes, erreur. Rend la fenêtre à ouvrir ou fermer.
#[allow(clippy::too_many_arguments)]
fn set_deck(
    ui: &mut Ui,
    d: usize,
    (versions, cursor): (usize, usize),
    tracks: &[(String, bool)],
    (scenes, current): (&[String], Option<&str>),
    error: Option<&str>,
    (editing, stepping, live, varying, piano): (bool, bool, bool, bool, bool),
    keys: Option<(&str, Option<(u32, usize)>)>,
    locks: &[String],
    acts: &mut Acts,
) -> Option<SetOpen> {
    let mut open = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("version {} / {}", cursor + 1, versions.max(1))).color(DIM));
        if ui
            .add(pill("◀ back", false, DIM))
            .on_hover_text("Version précédente du fichier")
            .clicked()
        {
            acts.cmd("back");
        }
        if ui.add(pill("fwd ▶", false, DIM)).clicked() {
            acts.cmd("fwd");
        }
        if ui.add(pill("▶ play", false, GREEN)).clicked() {
            acts.cmd("play");
        }
        if ui.add(pill("■ stop", false, RED)).clicked() {
            acts.cmd("stop");
        }
        if ui
            .add(pill("✎ CODE", editing, VIOLET))
            .on_hover_text("Modifier le code du set ici, vérifié pendant qu'on tape")
            .clicked()
        {
            open = Some(SetOpen::Code);
        }
        if ui
            .add(pill("▦ PAS", stepping, GOLD))
            .on_hover_text("Séquenceur 16 pas : clique pour poser ou enlever un coup")
            .clicked()
        {
            open = Some(SetOpen::Steps);
        }
        if ui
            .add(pill("◉ DIRECT", live, TEAL))
            .on_hover_text("Le code en action, comme sur l'écran public, et qu'on touche : pas, pistes, nombres, lignes")
            .clicked()
        {
            open = Some(SetOpen::Live);
        }
        let l = deck_letter(d).to_ascii_lowercase();
        let r = ui.add(pill("✱ VARIE", varying, ORANGE)).on_hover_text(if varying {
            "Le set varie tout seul toutes les 8 mesures — clic : retour au code du fichier · clic droit : garder la variation qui joue (écrite dans le fichier)"
        } else {
            "Variations génératives : toutes les 8 mesures, quelques coups ajoutés, enlevés ou déplacés, une note qui bouge — le fichier ne change pas (`varie c 0.6 toutes 4` pour régler)"
        });
        if r.clicked() {
            acts.cmd(if varying { format!("varie {l} off") } else { format!("varie {l}") });
        } else if r.secondary_clicked() && varying {
            acts.cmd(format!("varie {l} garde"));
        }
        // Clavier MIDI : arme la piste `lead` (créée au besoin), puis enregistre une boucle.
        let (label, color) = match keys {
            Some((_, Some((b, n)))) => (format!("● REC {b}m · {n}"), RED),
            Some((t, None)) => (format!("♫ {t}"), BLUE),
            None => ("♫ CLAVIER".to_string(), BLUE),
        };
        let r = ui.add(pill(&label, keys.is_some(), color)).on_hover_text(match keys {
            None => "Ton clavier MIDI joue ce set : clic pour armer la piste `lead` (créée au besoin, `clavier a basse saw` pour une autre)",
            Some((_, None)) => "Clic : enregistre une boucle de 4 mesures (écrite dans le set à chaque tour) · clic droit : clavier off",
            Some(_) => "Clic : fin de l'enregistrement · `clavier efface` : oublie la prise · clic droit : clavier off",
        });
        if r.clicked() {
            acts.cmd(match keys {
                None => format!("clavier {l} lead"),
                Some((_, None)) => "clavier rec 4".to_string(),
                Some(_) => "clavier rec off".to_string(),
            });
        } else if r.secondary_clicked() {
            acts.cmd("clavier off");
        }
        if ui
            .add(pill("⌨ VIRTUEL", piano, BLUE))
            .on_hover_text("Clavier virtuel : joue à la souris ou au clavier de l'ordinateur (Q S D F… / Z E T…), comme un clavier MIDI branché")
            .clicked()
        {
            open = Some(SetOpen::Piano);
        }
    });
    if let Some(e) = error {
        ui.label(RichText::new(format!("✗ {e} — l'ancienne version joue toujours")).small().color(RED));
    }
    if !scenes.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new("Scènes (à la prochaine mesure)").small().color(DIM));
        ui.horizontal_wrapped(|ui| {
            for name in scenes {
                let full = if d == 0 { name.clone() } else { format!("{}.{name}", deck_letter(d).to_ascii_lowercase()) };
                if ui.add(pill(name, current == Some(full.as_str()), GOLD)).clicked() {
                    acts.cmd(format!("scene {full}"));
                }
            }
            if ui.add(pill("tout", false, DIM)).on_hover_text("Toutes les pistes de ce deck").clicked() {
                acts.op(move |c, _| c.scene_all_deck(d));
            }
        });
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new("Pistes (clic : coupe / rétablit · clic droit : verrouille contre les variations et le morphing)")
            .small()
            .color(DIM),
    );
    ui.horizontal_wrapped(|ui| {
        let l = deck_letter(d).to_ascii_lowercase();
        for (name, muted) in tracks {
            let short = name.split_once('.').map_or(name.as_str(), |(_, n)| n);
            let locked = locks.iter().any(|k| k == short);
            let label = if locked { format!("🔒 {short}") } else { short.to_string() };
            let r = ui.add(pill(&label, !*muted, DECK[d]));
            if r.clicked() {
                acts.cmd(format!("{} {name}", if *muted { "unmute" } else { "mute" }));
            } else if r.secondary_clicked() {
                acts.cmd(format!("varie {l} {} {short}", if locked { "libre" } else { "verrou" }));
            }
            if locked {
                r.on_hover_text("Verrouillée : ni les variations ni le morphing n'y touchent — clic droit pour la rendre");
            }
        }
    });
    open
}

fn input_deck(ui: &mut Ui, follow: bool, level: f32, acts: &mut Acts) {
    ui.label(
        RichText::new("Le son de l'entrée passe par la tranche : volume, EQ, filtre, crossfader.")
            .color(DIM),
    );
    ui.add_space(6.0);
    meter_h(ui, level, ui.available_width().min(320.0));
    ui.add_space(6.0);
    if ui
        .add(pill("FOLLOW", follow, BLUE))
        .on_hover_text("Le set suit le tempo de l'entrée (réanalysé toutes les 2 s)")
        .clicked()
    {
        acts.cmd(if follow { "follow off" } else { "follow" });
    }
}

// ─── Petits éléments dessinés ───────────────────────────────────────────────

/// Case de tableau de largeur fixe, texte calé à gauche (ou à droite pour les nombres), coupé s'il déborde.
/// Couleur d'un niveau d'énergie (1 calme … 5 explosif).
fn energy_color(n: u8) -> Color32 {
    match n {
        1 => BLUE,
        2 => TEAL,
        3 => GREEN,
        4 => ORANGE,
        _ => RED,
    }
}

/// Cinq barres de hauteur croissante ; `n` allumées. Rend la zone (pour la rendre cliquable).
fn energy_bars(ui: &mut Ui, size: Vec2, n: u8, sense: Sense) -> (egui::Response, Option<u8>) {
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let w = rect.width() / 5.0;
    let hover = resp.hover_pos().filter(|_| sense.senses_click()).map(|p| (((p.x - rect.left()) / w).floor() as u8 + 1).min(5));
    for i in 0..5u8 {
        let h = rect.height() * (0.35 + 0.13 * i as f32);
        let x = rect.left() + w * i as f32;
        let bar = egui::Rect::from_min_max(egui::pos2(x + 1.0, rect.bottom() - h), egui::pos2(x + w - 1.0, rect.bottom()));
        let lit = i < hover.unwrap_or(n);
        let color = if lit { energy_color(hover.unwrap_or(n)) } else { Color32::from_gray(48) };
        ui.painter().rect_filled(bar, CornerRadius::same(1), color);
    }
    let picked = resp.clicked().then_some(hover).flatten().map(|h| if h == n { 0 } else { h });
    (resp, picked)
}

/// Énergie à cliquer (même valeur : efface).
fn energy_picker(ui: &mut Ui, n: u8) -> Option<u8> {
    let (resp, picked) = energy_bars(ui, Vec2::new(60.0, 16.0), n, Sense::click());
    resp.on_hover_text("Énergie du morceau, de 1 (calme) à 5 (explosif) ; reclique pour effacer");
    picked
}

/// Étoiles à cliquer (même valeur : efface).
fn star_picker(ui: &mut Ui, n: u8) -> Option<u8> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for i in 1..=5u8 {
            let r = ui.add(egui::Label::new(RichText::new(if i <= n { "★" } else { "☆" }).size(17.0).color(if i <= n { GOLD } else { DIM })).sense(Sense::click()));
            if r.on_hover_text(format!("{i} étoile{} (reclique pour effacer)", if i > 1 { "s" } else { "" })).clicked() {
                picked = Some(if i == n { 0 } else { i });
            }
        }
    });
    picked
}

fn cell(ui: &mut Ui, w: f32, h: f32, right: bool, text: RichText) {
    let layout = if right {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    ui.allocate_ui_with_layout(Vec2::new(w, h), layout, |ui| {
        ui.set_min_size(Vec2::new(w, h));
        ui.add(egui::Label::new(text).truncate());
    });
}

fn beats_txt(b: f32) -> String {
    if b >= 1.0 {
        format!("{b}")
    } else {
        format!("1/{}", (1.0 / b).round())
    }
}

/// Bouton arrondi, allumé ou non.
fn pill(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    pill_sized(text, on, color, 12.0)
}

/// Pastille plus petite (rangées serrées : transitions).
fn pill_sized(text: &str, on: bool, color: Color32, size: f32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(size)
        .color(if on { Color32::BLACK } else { color });
    egui::Button::new(txt)
        .fill(if on { color } else { PANEL2 })
        .stroke(Stroke::new(
            1.0,
            color.gamma_multiply(if on { 1.0 } else { 0.4 }),
        ))
        .corner_radius(CornerRadius::same(6))
}

/// Gros bouton de transport.
fn big(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(18.0)
        .color(if on { Color32::BLACK } else { color });
    egui::Button::new(txt)
        .fill(if on { color } else { PANEL2 })
        .stroke(Stroke::new(2.0, color))
        .corner_radius(CornerRadius::same(8))
}

/// Un accord `.dj` (`a2'min`) écrit comme un musicien le lit : « Am ».
fn chord_human(name: &str) -> String {
    let (note, kind) = name.split_once('\'').unwrap_or((name, ""));
    let letters: String = note.chars().take_while(|c| !c.is_ascii_digit()).collect();
    let mut cs = letters.chars();
    let head = cs.next().map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_default();
    let acc = cs.as_str();
    let kind = match kind {
        "maj" => "",
        "min" => "m",
        "dim" => "°",
        k => k,
    };
    format!("{head}{acc}{kind}")
}

fn pad_button(ui: &mut Ui, size: Vec2, label: &str, color: Color32, lit: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let fill = if lit {
        color.gamma_multiply(if resp.is_pointer_button_down_on() {
            1.0
        } else {
            0.75
        })
    } else if resp.hovered() {
        Color32::from_rgb(48, 52, 64)
    } else {
        PAD_OFF
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, color.gamma_multiply(0.6)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.0),
        if lit { Color32::BLACK } else { TEXT },
    );
    resp
}

fn arc(p: &egui::Painter, c: Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = (((a1 - a0).abs() / 0.08) as usize).max(2);
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            c + Vec2::new(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(egui::Shape::line(pts, stroke));
}

/// Potard : glisser vers le haut / le bas, double-clic pour revenir au neutre.
#[allow(clippy::too_many_arguments)]
fn knob(
    ui: &mut Ui,
    id: egui::Id,
    value: f32,
    min: f32,
    max: f32,
    neutral: f32,
    color: Color32,
    size: f32,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let resp = ui.interact(rect, id, Sense::click_and_drag()).union(resp);
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let p = ui.painter_at(rect.expand(2.0));
    let c = rect.center();
    let r = size / 2.0 - 2.0;
    let (a0, a1) = (std::f32::consts::PI * 0.75, std::f32::consts::PI * 2.25);
    p.circle_filled(c, r, PANEL2);
    arc(
        &p,
        c,
        r,
        a0,
        a1,
        Stroke::new(3.0, Color32::from_rgb(50, 54, 66)),
    );
    let an = a0 + (a1 - a0) * ((neutral - min) / (max - min));
    let av = a0 + (a1 - a0) * frac;
    arc(&p, c, r, an.min(av), an.max(av), Stroke::new(3.0, color));
    p.line_segment(
        [c, c + Vec2::new(av.cos(), av.sin()) * (r - 2.0)],
        Stroke::new(2.0, TEXT),
    );
    let mut out = None;
    if resp.double_clicked() {
        out = Some(neutral);
    } else if resp.dragged() {
        let dv = -resp.drag_delta().y / 150.0 * (max - min);
        out = Some((value + dv).clamp(min, max));
    }
    resp.on_hover_text(format!("{value:.2} (double-clic : neutre)"));
    out
}

/// L'état de la console écrit comme du code, pour la vue « code » de l'écran quand aucun set ne joue.
fn screen_state(s: &Snap) -> Vec<String> {
    let mut out = Vec::new();
    for (d, ds) in s.decks.iter().enumerate() {
        if let Content::Track(t) = &ds.content {
            let l = deck_letter(d).to_ascii_lowercase();
            let key = ds.key.map(|k| k.camelot()).unwrap_or_else(|| "?".into());
            let play = if ds.view.playing { "  // ▶" } else { "" };
            out.push(format!("deck {l} \"{}\"  bpm {:.1}  key {key}  vol {:.2}{play}", t.name, ds.view.bpm, ds.strip.vol));
            if let Some(g) = ds.view.stems
                && g.iter().any(|x| *x < 0.99)
            {
                out.push(format!("  stem {l}  {}", crate::live::stems_line(g)));
            }
        }
    }
    out.push(format!("xf {:.2}", s.xf));
    if s.mixing {
        out.push("tr …  // transition en cours".into());
    }
    out
}

/// Fader vertical (0 en bas, 1 en haut) ; `center` : repère au milieu (pitch).
fn vfader(
    ui: &mut Ui,
    id: egui::Id,
    value: f32,
    size: Vec2,
    color: Color32,
    center: bool,
) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let p = ui.painter_at(rect.expand(2.0));
    let track = Rect::from_center_size(rect.center(), Vec2::new(4.0, rect.height() - 16.0));
    p.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    if center {
        p.line_segment(
            [
                Pos2::new(rect.left(), rect.center().y),
                Pos2::new(rect.right(), rect.center().y),
            ],
            Stroke::new(1.0, DIM),
        );
    }
    let y = track.bottom() - value.clamp(0.0, 1.0) * track.height();
    let cap = Rect::from_center_size(Pos2::new(rect.center().x, y), Vec2::new(size.x, 14.0));
    p.rect_filled(cap, CornerRadius::same(3), Color32::from_rgb(70, 74, 88));
    p.line_segment(
        [
            Pos2::new(cap.left() + 3.0, y),
            Pos2::new(cap.right() - 3.0, y),
        ],
        Stroke::new(2.0, color),
    );
    if resp.double_clicked() && center {
        return Some(0.5);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((track.bottom() - pos.y) / track.height()).clamp(0.0, 1.0));
    }
    None
}

/// Crossfader.
fn hfader(ui: &mut Ui, id: egui::Id, value: f32, size: Vec2) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let p = ui.painter_at(rect.expand(2.0));
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 20.0, 4.0));
    p.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    p.line_segment(
        [
            Pos2::new(rect.center().x, rect.top() + 4.0),
            Pos2::new(rect.center().x, rect.bottom() - 4.0),
        ],
        Stroke::new(1.0, DIM),
    );
    let x = track.left() + value.clamp(0.0, 1.0) * track.width();
    let cap = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(16.0, size.y));
    p.rect_filled(cap, CornerRadius::same(3), Color32::from_rgb(80, 84, 98));
    p.line_segment(
        [
            Pos2::new(x, cap.top() + 3.0),
            Pos2::new(x, cap.bottom() - 3.0),
        ],
        Stroke::new(2.0, TEXT),
    );
    if resp.double_clicked() {
        return Some(0.5);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((pos.x - track.left()) / track.width()).clamp(0.0, 1.0));
    }
    None
}

fn level_color(v: f32) -> Color32 {
    if v > 0.95 {
        RED
    } else if v > 0.7 {
        ORANGE
    } else {
        GREEN
    }
}

fn meter_v(ui: &mut Ui, v: f32, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    let h = v.clamp(0.0, 1.0) * rect.height();
    p.rect_filled(
        Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - h), rect.max),
        CornerRadius::same(2),
        level_color(v),
    );
}

fn meter_h(ui: &mut Ui, v: f32, w: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    p.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(v.clamp(0.0, 1.0) * w, rect.height())),
        CornerRadius::same(2),
        level_color(v),
    );
}

/// Calage sur le maître : un point sur ±¼ de temps (au centre = calé) et l'écart en ms.
fn phase_meter(ui: &mut Ui, phase: f32, bpm: f32) {
    let (full, _) = ui.allocate_exact_size(Vec2::new(160.0, 22.0), Sense::hover());
    let rect = Rect::from_min_size(full.min, Vec2::new(104.0, 22.0));
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(8, 9, 12));
    p.line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, DIM),
    );
    if phase.is_finite() {
        let ms = phase * 60_000.0 / bpm.max(1.0);
        let color = if ms.abs() < 8.0 {
            GREEN
        } else if ms.abs() < 25.0 {
            ORANGE
        } else {
            RED
        };
        let x = rect.center().x + (phase / 0.25).clamp(-1.0, 1.0) * (rect.width() / 2.0 - 5.0);
        p.circle_filled(Pos2::new(x, rect.center().y), 5.0, color);
        p.text(
            Pos2::new(rect.right() + 4.0, rect.center().y),
            Align2::LEFT_CENTER,
            format!("{ms:+.0} ms"),
            FontId::monospace(11.0),
            color,
        );
    }
}



/// Clavier de l'ordinateur → note du clavier virtuel (demi-tons au-dessus du do de base), par la
/// position des touches (comme sur un clavier QWERTY ; en AZERTY : Q S D F G H J K L M pour les
/// blanches, Z E T Y U O P pour les noires).
fn piano_key(k: egui::Key) -> Option<i32> {
    use egui::Key as K;
    Some(match k {
        K::A => 0,
        K::W => 1,
        K::S => 2,
        K::E => 3,
        K::D => 4,
        K::F => 5,
        K::T => 6,
        K::G => 7,
        K::Y => 8,
        K::H => 9,
        K::U => 10,
        K::J => 11,
        K::K => 12,
        K::O => 13,
        K::L => 14,
        K::P => 15,
        K::Semicolon => 16,
        _ => return None,
    })
}

/// Touches blanches d'une octave (demi-tons), et celles suivies d'une noire.
const WHITE: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
/// Lettres AZERTY des touches, par demi-ton au-dessus du do de base (affichées sur le clavier).
const PIANO_LABELS: [&str; 17] = ["Q", "Z", "S", "E", "D", "F", "T", "G", "Y", "H", "U", "J", "K", "O", "L", "P", "M"];

impl Gui {
    /// Coupe toutes les notes tenues par le clavier virtuel (fenêtre fermée, octave changée…).
    fn piano_release(&mut self, acts: &mut Acts) {
        let mut notes: Vec<u8> = self.piano_keys.drain().map(|(_, n)| n).collect();
        notes.extend(self.piano_mouse.take());
        for n in notes {
            acts.op(move |c, sh| c.key_note(n, 0.0, false, sh));
        }
    }

    /// Touches du clavier de l'ordinateur jouées sur le clavier virtuel (rend vrai si l'évènement est pris).
    fn piano_event(&mut self, key: egui::Key, pressed: bool, repeat: bool, acts: &mut Acts) -> bool {
        use egui::Key as K;
        if pressed && !repeat {
            match key {
                K::Z | K::X => {
                    self.piano_release(acts);
                    self.piano_oct = (self.piano_oct + if key == K::Z { -1 } else { 1 }).clamp(0, 8);
                    return true;
                }
                K::C | K::V => {
                    self.piano_vel = (self.piano_vel + if key == K::C { -0.1 } else { 0.1 }).clamp(0.1, 1.0);
                    return true;
                }
                _ => {}
            }
        }
        let Some(semi) = piano_key(key) else { return false };
        if repeat {
            return true;
        }
        if pressed {
            let note = (12 * (self.piano_oct + 1) + semi).clamp(0, 127) as u8;
            if self.piano_keys.insert(key, note).is_none() {
                let vel = self.piano_vel;
                acts.op(move |c, sh| c.key_note(note, vel, true, sh));
            }
        } else if let Some(note) = self.piano_keys.remove(&key) {
            acts.op(move |c, sh| c.key_note(note, 0.0, false, sh));
        }
        true
    }

    /// Le clavier virtuel : deux octaves à la souris (plus bas sur la touche = plus fort, on glisse
    /// d'une touche à l'autre), et le clavier de l'ordinateur. Il joue la piste armée (`♫ CLAVIER`),
    /// avec la gamme ou les accords choisis, et s'enregistre comme un vrai clavier MIDI.
    fn piano_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let mut open = true;
        let base = 12 * (self.piano_oct + 1);
        let held: Vec<u8> = self.piano_keys.values().copied().chain(self.piano_mouse).collect();
        let screen = ctx.content_rect();
        egui::Window::new(RichText::new("⌨ Clavier virtuel").color(BLUE))
            .open(&mut open)
            .default_pos(egui::pos2(screen.center().x - 200.0, screen.bottom() - 260.0))
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    match &s.keys {
                        Some(k) => {
                            let harm = match k.3 {
                                crate::clavier::Harm::Libre => "libre",
                                crate::clavier::Harm::Gamme => "dans la gamme",
                                crate::clavier::Harm::Accords => "en accords",
                            };
                            ui.label(RichText::new(format!("joue {} · {} — {harm}", deck_letter(k.0), k.1)).color(TEXT));
                            for (label, cmd, tip) in [("LIBRE", "clavier libre", "Chaque touche joue sa note"), ("GAMME", "clavier gamme", "Les notes hors de la gamme du morceau sont ramenées dedans"), ("ACCORDS", "clavier accords", "Chaque touche joue l'accord de la gamme")] {
                                let on = harm == match cmd {
                                    "clavier libre" => "libre",
                                    "clavier gamme" => "dans la gamme",
                                    _ => "en accords",
                                };
                                if ui.add(pill(label, on, VIOLET)).on_hover_text(tip).clicked() {
                                    acts.cmd(cmd);
                                }
                            }
                            let rec = k.2.is_some();
                            if ui.add(pill(if rec { "● REC" } else { "REC 4" }, rec, RED)).on_hover_text("Enregistre une boucle de 4 mesures, écrite dans le set à chaque tour").clicked() {
                                acts.cmd(if rec { "clavier rec off" } else { "clavier rec 4" });
                            }
                        }
                        None => {
                            ui.label(RichText::new("Aucune piste armée — jouer sur :").color(DIM));
                            for (d, ds) in s.decks.iter().enumerate() {
                                if matches!(ds.content, Content::Set { .. }) && ui.add(pill(&format!("{} · lead", deck_letter(d)), false, BLUE)).on_hover_text("Arme la piste `lead` du set (créée au besoin)").clicked() {
                                    acts.cmd(format!("clavier {} lead", deck_letter(d).to_ascii_lowercase()));
                                }
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add(pill("◀ oct", false, DIM)).on_hover_text("Octave plus bas (touche W)").clicked() {
                        self.piano_release(acts);
                        self.piano_oct = (self.piano_oct - 1).max(0);
                    }
                    ui.label(RichText::new(format!("do{}", self.piano_oct)).monospace().color(TEXT));
                    if ui.add(pill("oct ▶", false, DIM)).on_hover_text("Octave plus haut (touche X)").clicked() {
                        self.piano_release(acts);
                        self.piano_oct = (self.piano_oct + 1).min(8);
                    }
                    ui.separator();
                    ui.label(RichText::new("vélocité").small().color(DIM));
                    ui.add(egui::Slider::new(&mut self.piano_vel, 0.1..=1.0).show_value(false)).on_hover_text("Force des notes jouées au clavier de l'ordinateur (touches C / V)");
                    ui.separator();
                    if ui
                        .add(pill("⌨ CLAVIER", self.piano_kbd, TEAL))
                        .on_hover_text("Le clavier de l'ordinateur joue aussi (sauf pendant qu'on tape dans un champ) : Q S D F G H J K L M blanches, Z E T Y U O P noires, W / X octave, C / V vélocité")
                        .clicked()
                    {
                        self.piano_kbd = !self.piano_kbd;
                        if !self.piano_kbd {
                            self.piano_release(acts);
                        }
                    }
                });
                ui.add_space(4.0);
                const WW: f32 = 28.0;
                const WH: f32 = 120.0;
                let whites = 15;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(WW * whites as f32, WH), Sense::click_and_drag());
                let white_rect = |i: usize| egui::Rect::from_min_size(egui::pos2(rect.left() + i as f32 * WW, rect.top()), Vec2::new(WW, WH));
                let white_note = |i: usize| base + 12 * (i / 7) as i32 + WHITE[i % 7];
                // Les noires : après do, ré, fa, sol, la de chaque octave.
                let blacks: Vec<(egui::Rect, i32)> = (0..whites - 1)
                    .filter(|i| matches!(i % 7, 0 | 1 | 3 | 4 | 5))
                    .map(|i| {
                        let x = rect.left() + (i + 1) as f32 * WW;
                        (egui::Rect::from_min_max(egui::pos2(x - WW * 0.3, rect.top()), egui::pos2(x + WW * 0.3, rect.top() + WH * 0.62)), white_note(i) + 1)
                    })
                    .collect();
                let hit = |p: egui::Pos2| -> Option<(i32, f32)> {
                    if let Some((r, n)) = blacks.iter().find(|(r, _)| r.contains(p)) {
                        return Some((*n, ((p.y - r.top()) / r.height()).clamp(0.0, 1.0)));
                    }
                    (0..whites).find(|&i| white_rect(i).contains(p)).map(|i| (white_note(i), ((p.y - rect.top()) / WH).clamp(0.0, 1.0)))
                };
                let now = if resp.is_pointer_button_down_on() { resp.interact_pointer_pos().and_then(hit) } else { None };
                let note = now.map(|(n, _)| n.clamp(0, 127) as u8);
                if note != self.piano_mouse {
                    if let Some(old) = self.piano_mouse.take() {
                        acts.op(move |c, sh| c.key_note(old, 0.0, false, sh));
                    }
                    if let (Some(n), Some((_, y))) = (note, now) {
                        let vel = 0.35 + 0.65 * y;
                        acts.op(move |c, sh| c.key_note(n, vel, true, sh));
                    }
                    self.piano_mouse = note;
                }
                let p = ui.painter_at(rect);
                let is_held = |n: i32| held.contains(&(n.clamp(0, 127) as u8)) || note == Some(n.clamp(0, 127) as u8);
                for i in 0..whites {
                    let r = white_rect(i).shrink2(Vec2::new(1.0, 0.0));
                    let n = white_note(i);
                    p.rect_filled(r, CornerRadius::same(3), if is_held(n) { BLUE } else { Color32::from_gray(225) });
                    if let Some(l) = PIANO_LABELS.get((n - base) as usize).filter(|_| self.piano_kbd) {
                        p.text(egui::pos2(r.center().x, r.bottom() - 22.0), egui::Align2::CENTER_CENTER, *l, egui::FontId::monospace(10.0), Color32::from_gray(110));
                    }
                    if n % 12 == 0 {
                        p.text(egui::pos2(r.center().x, r.bottom() - 8.0), egui::Align2::CENTER_CENTER, format!("do{}", n / 12 - 1), egui::FontId::proportional(9.0), Color32::from_gray(70));
                    }
                }
                for (r, n) in &blacks {
                    p.rect_filled(*r, CornerRadius::same(2), if is_held(*n) { BLUE.gamma_multiply(0.8) } else { Color32::from_gray(28) });
                    if let Some(l) = PIANO_LABELS.get((n - base) as usize).filter(|_| self.piano_kbd) {
                        p.text(egui::pos2(r.center().x, r.bottom() - 10.0), egui::Align2::CENTER_CENTER, *l, egui::FontId::monospace(9.0), Color32::from_gray(160));
                    }
                }
                if s.keys.is_none() {
                    ui.label(RichText::new("Arme d'abord une piste (♫ CLAVIER sur un set, ou `clavier a lead`) : le clavier virtuel la joue.").small().color(DIM));
                }
            });
        if !open {
            self.piano_open = false;
            self.piano_release(acts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editeur_rechercher_et_lignes() {
        let t = "bpm 120\nKick \"bd*4\"\nkick2 \"bd ~\"\n";
        let h = find_all(t, "kick");
        assert_eq!(h, vec![8..12, 20..24], "majuscules ignorées");
        assert_eq!(&t[h[0].clone()], "Kick");
        assert!(find_all(t, "").is_empty());
        assert_eq!(find_all("aaaa", "aa").len(), 2, "sans chevauchement");
        assert_eq!(line_of(t, 0), 1);
        assert_eq!(line_of(t, 9), 2);
        assert_eq!(line_of(t, 999), 4, "borné à la fin du texte");
        assert_eq!(line_start(t, 1), 0);
        assert_eq!(line_start(t, 2), 8);
        assert_eq!(line_start(t, 3), 20);
        assert_eq!(line_start(t, 50), t.len());
        // Le texte accentué ne casse rien (octets ≠ caractères).
        let u = "// éé\nkick";
        let h = find_all(u, "kick");
        assert_eq!(line_of(u, h[0].start), 2);
    }

    #[test]
    fn editeur_surlignage_coupe_les_sections() {
        let t = "kick \"bd*4\" // kick\n";
        let mut job = dj_layout(t, None, TEXT);
        let before: String = job.sections.iter().map(|s| &t[s.byte_range.start.0..s.byte_range.end.0]).collect();
        let hits = find_all(t, "ick");
        highlight(&mut job, &hits, 1);
        let after: String = job.sections.iter().map(|s| &t[s.byte_range.start.0..s.byte_range.end.0]).collect();
        assert_eq!(before, after, "le texte reste entier et dans l'ordre");
        let lit: Vec<(&str, Color32)> = job.sections.iter().filter(|s| s.format.background != Color32::TRANSPARENT).map(|s| (&t[s.byte_range.start.0..s.byte_range.end.0], s.format.background)).collect();
        assert_eq!(lit.len(), 2);
        assert!(lit.iter().all(|(w, _)| *w == "ick"));
        assert_eq!(lit[1].1, GOLD, "l'occurrence courante plus vive");
    }

    #[test]
    fn fenetre_retrouvee_trop_petite() {
        assert!(window_too_small(Vec2::ZERO), "fermée réduite : 0 × 0");
        assert!(window_too_small(Vec2::new(64.0, 87.0)));
        assert!(window_too_small(Vec2::new(1480.0, 300.0)), "une seule dimension suffit");
        assert!(!window_too_small(WIN_MIN.into()));
        assert!(!window_too_small(WIN_SIZE.into()));
        assert!(!window_too_small(Vec2::new(2560.0, 1400.0)));
    }

    #[test]
    fn espaces_de_travail() {
        for w in Workspace::ALL {
            assert_eq!(Workspace::from_key(w.key()), w);
            let l = w.layout();
            // Toujours quelque chose au centre, et la console de commandes.
            assert!(l.decks || l.editor == Dock::Center, "{w:?}");
            assert!(l.console >= 100.0);
        }
        assert_eq!(Workspace::from_key("inconnu"), Workspace::Performance);
        assert_eq!(Workspace::Performance.layout(), Layout { waves: true, decks: true, library: LibSize::Normal, editor: Dock::Float, console: 104.0 }, "l'espace par défaut : la fenêtre d'avant");
        assert_eq!(Workspace::Code.layout().library, LibSize::Hidden);
        assert_eq!(Workspace::Hybrid.layout().editor, Dock::Side);
        assert!(!Workspace::Analyse.layout().waves && Workspace::Prep.layout().library == LibSize::Big);
    }

    #[test]
    fn onglets_et_modes_de_pads_aller_retour() {
        for t in [Tab::Tracks, Tab::Queue, Tab::Pilot, Tab::Spotify, Tab::Achats, Tab::Requests, Tab::Sampler, Tab::Fx, Tab::Timeline, Tab::Sets] {
            assert!(Tab::from_key(t.key()) == t);
        }
        for m in [PadMode::Hot, PadMode::Loop, PadMode::Roll, PadMode::Repeat, PadMode::Fx, PadMode::Edit, PadMode::Accords] {
            assert!(PadMode::from_key(m.key()) == m);
        }
        assert_eq!([chord_human("a2'min"), chord_human("bb3'maj"), chord_human("b2'dim"), chord_human("f#3'sus4")], ["Am", "Bb", "B°", "F#sus4"]);
        assert!(Tab::from_key("n'importe quoi") == Tab::Tracks);
    }

    #[test]
    fn touches_de_fonction_et_chiffres() {
        assert_eq!(fkey(egui::Key::F1), Some(1));
        assert_eq!(fkey(egui::Key::F10), Some(10));
        assert_eq!(fkey(egui::Key::A), None);
        assert_eq!(digit(egui::Key::Num1), Some(1));
        assert_eq!(digit(egui::Key::Num8), Some(8));
        assert_eq!(digit(egui::Key::Num9), None, "8 hot cues seulement");
        assert_eq!(on_off(true), "on");
        assert_eq!(KEYS_HELP.iter().filter(|(k, _)| k.is_empty()).count(), 0);
    }
}
