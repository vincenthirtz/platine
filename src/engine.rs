//! Moteur audio : séquenceur + voix + lecteurs de morceaux + console de mixage + effets.
//! Tourne dans le thread audio.
//!
//! Règles temps réel : pas de verrou, pas d'allocation dans `process` (les
//! buffers sont pré-alloués) ; les anciens sets et morceaux sont renvoyés à un
//! autre thread pour y être libérés.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc::SyncSender;
use std::time::Instant;

use crate::dsp::{ANTI_DENORMAL, Chorus, DcBlock, Delay, Echo, Flanger, Isolator, Limiter, Phaser, Reverb, Svf, midi_to_hz, soft_clip};
use crate::lang::{MAX_TRACKS, Set, TrackKind, Value};
use crate::pattern::Event;
use crate::player::Player;
use crate::voice::{Kind, Voice, VoiceParams};

pub const MAX_VOICES: usize = 64;
/// Quatre decks (A à D) sur la même horloge. Chacun reçoit un set .dj, un morceau ou l'entrée audio.
pub const DECKS: usize = 4;
/// Une case par piste et par deck : slot = deck × MAX_TRACKS + piste.
pub const SLOTS: usize = DECKS * MAX_TRACKS;

/// Affectation au crossfader : côté A, côté B, ou hors crossfader.
pub const SIDE_A: u8 = 0;
pub const SIDE_B: u8 = 1;
pub const THRU: u8 = 2;

pub enum Cmd {
    /// Nouveau code pour un deck : appliqué au début de la prochaine mesure (ou multiple de `quant`).
    Load { deck: usize, set: Box<Set> },
    /// Un morceau sur un deck (remplace ce qu'il y avait), à l'arrêt sur son point de cue.
    LoadPlayer { deck: usize, player: Box<Player> },
    /// Vide un deck.
    Eject(usize),
    /// Stems du morceau d'un deck (None : les retirer). Ignorés s'ils n'ont pas la longueur du morceau chargé.
    Stems { deck: usize, stems: Option<Arc<crate::media::Stems>> },
    /// Crossfader : 0 = côté A, 1 = côté B ; instantané (`bars` = 0) ou fondu sur N mesures.
    Xfade { to: f32, bars: f32 },
    /// Action datée : jouée quand le maître atteint le temps `beat` (transitions automatiques).
    At { beat: f64, what: Timed },
    /// Oublie les actions datées pas encore jouées.
    AtClear,
    /// Action datée d'un groupe (1 … 255) : comme `At`, mais `AtCancel` peut oublier ce groupe
    /// seul (un fondu d'instantané s'annule sans toucher à la transition en cours).
    AtGroup { beat: f64, what: Timed, group: u8 },
    /// Oublie les actions datées d'un groupe pas encore jouées.
    AtCancel(u8),
    /// Change le tempo, instantanément (`bars` = 0) ou en rampe sur N mesures.
    Bpm { bpm: f32, bars: f32 },
    Mute { hash: u64, on: bool },
    /// Fader de piste (0..1), appliqué en continu.
    Fader { hash: u64, gain: f32 },
    Solo(Option<u64>),
    /// Filtre DJ du master : -1 (passe-bas fermé) … 0 (neutre) … 1 (passe-haut).
    Filter(f32),
    /// `true` : (re)part de la mesure 1 ; `false` : arrêt (les morceaux se mettent en pause).
    Play(bool),
    /// Reprend là où on s'était arrêté (MIDI Continue).
    Resume,
    /// Saute à une position (en mesures), sans rejouer les notes déjà passées.
    Seek(f64),
    /// Horloge externe : `pos` est la position attendue à l'instant `at`.
    /// Le moteur rattrape l'écart en douceur (PLL) ou saute s'il est trop grand.
    Phase { pos: f64, at: Instant },
    /// Le tempo vient d'une horloge MIDI : le `bpm` du fichier est ignoré.
    External(bool),
    /// Recale la phase en douceur (jamais de saut) : `pos` attendue à l'instant `at`.
    Align { pos: f64, at: Instant },
    /// Pousse (+) ou retient (-) la lecture de N mesures, sans changer le tempo.
    Nudge(f64),
    /// Isolateur DJ du master : bande 0 = basses, 1 = médiums, 2 = aigus ; gain 0 (kill) … 1 (neutre) … 1.5.
    Eq { band: usize, gain: f32 },
    /// Mute appliqué au début de la prochaine mesure (scènes).
    QueueMute { hash: u64, on: bool },
    /// Ce qui part dans le casque.
    Cue(CueTarget),
    /// Casque : dosage pré-écoute / master (0 = pré-écoute seule, 1 = master seul),
    /// volume, et mode split (pré-écoute à gauche, master à droite, en mono).
    CueMix { mix: f32, vol: f32, split: bool },
    /// Son d'un pad (None : vide le pad). `bars` > 0 : boucle de tant de mesures, calée sur le maître.
    PadLoad { n: usize, audio: Option<Arc<crate::media::Audio>>, bars: f32 },
    /// Déclenche un pad (le relance s'il joue déjà ; une boucle : la lance ou l'arrête).
    Pad(usize),
    /// Répétition d'une transition (rendue hors-ligne) : jouée dans le casque à la place de la
    /// pré-écoute, une fois (None : l'arrête). La salle n'entend rien.
    Rehearse(Option<Arc<crate::media::Audio>>),
    /// Clavier : la note `value` jouée tout de suite sur la piste `slot` (deck × MAX_TRACKS + piste),
    /// tenue jusqu'au même message avec `value: None` (touche relâchée).
    Live { slot: usize, key: u8, value: Option<Value>, vel: f32 },
    /// Sampler : enregistre le master (sans les pads) dans `buf` pendant `bars` mesures à partir de
    /// la prochaine, puis le rend par une notice. Le tampon est alloué par l'appelant.
    Capture { pad: usize, bars: f32, buf: Vec<f32> },
    PadVol(f32),
    /// Rack d'effets du master : effet `slot` (voir `MFX`), en marche, dosage (0 … 1), période ou retard en temps.
    MasterFx { slot: usize, on: bool, amt: f32, beats: f32 },
    /// Réglage de console ou transport d'un deck.
    Deck { deck: usize, op: DeckOp },
    /// Deck qui reçoit l'entrée audio (None : entrée coupée).
    InputDeck(Option<usize>),
    /// Ableton Link : le temps `beat` de la session (compté modulo la mesure) doit
    /// tomber à l'instant `at` sur le son *audible*.
    LinkPhase { beat: f64, at: Instant },
    /// Session Link avec d'autres pairs : ils mènent le tempo et la phase.
    LinkActive(bool),
    /// Le tempo du maître suit ce morceau (joué sans sync, au pitch), comme un vinyle qu'on suit.
    Leader(Option<usize>),
}

/// Ce qu'une action datée fait.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Timed {
    Deck(usize, DeckOp),
    Xfade { to: f32, bars: f32 },
    /// Rack d'effets du master (emplacement de `MFX`) : marche, dosage, durée en temps.
    Mfx { slot: usize, on: bool, amt: f32, beats: f32 },
    /// Tempo maître sauté d'un coup (sortie franche vers un morceau d'un autre tempo).
    Bpm(f32),
    /// Tempo maître amené en douceur sur N mesures (pont de tempo entre deux morceaux).
    BpmRamp { bpm: f32, bars: f32 },
    /// Isolateur du master (rappel d'un instantané en fondu).
    Eq { band: usize, gain: f32 },
    /// Filtre du master.
    Filter(f32),
}

/// Actions datées en attente (tableau fixe : pas d'allocation dans le thread audio).
pub const AT_MAX: usize = 256;
/// Échantillons perdus par l'entrée audio (son callback n'a pas accès à `Shared`).
pub static INPUT_DROPS: AtomicU32 = AtomicU32::new(0);
/// Âge du son de l'entrée audio quand il arrive dans Platine, en ns : le temps entre la capture
/// par la carte son et son rappel, lissé (0 : la carte ne date pas ses captures).
pub static INPUT_LAT_NS: AtomicU64 = AtomicU64::new(0);

/// Places de la corbeille de secours du moteur (voir `Engine::dispose`).
const SPILL: usize = 64;

/// Incidents comptés pour le diagnostic audio (depuis le lancement).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diag {
    /// La carte son a rappelé en retard (un bloc probablement manqué : craquement).
    LateCallback,
    /// Le calcul d'un bloc a pris plus que sa durée.
    Overload,
    /// Bloc rendu muet : le moteur était pris par un autre fil (changement de casque…).
    SilentBlock,
    /// Échantillons perdus par l'enregistreur (disque trop lent).
    RecDrop,
    /// Échantillons perdus de l'entrée audio (le moteur ne suivait pas).
    InputDrop,
    /// Coups non joués : trop d'évènements sur une mesure, tous decks confondus.
    EventsDropped,
    /// Action datée perdue : la table des actions était pleine.
    AtFull,
    /// Objet libéré sur le fil audio faute de place dans la corbeille.
    FreedOnAudio,
    /// Rappel de la carte son pendant lequel le fil audio a appelé l'allocateur (voir `alloc`).
    AudioAlloc,
}

/// Nombre de sortes d'incidents (voir `Diag`).
pub const DIAGS: usize = 9;

impl Diag {
    pub const ALL: [Diag; DIAGS] = [Diag::LateCallback, Diag::Overload, Diag::SilentBlock, Diag::RecDrop, Diag::InputDrop, Diag::EventsDropped, Diag::AtFull, Diag::FreedOnAudio, Diag::AudioAlloc];
    pub fn label(self) -> &'static str {
        match self {
            Diag::LateCallback => "rappels en retard de la carte son",
            Diag::Overload => "blocs trop longs à calculer",
            Diag::SilentBlock => "blocs muets (moteur occupé)",
            Diag::RecDrop => "pertes de l'enregistreur",
            Diag::InputDrop => "pertes de l'entrée audio",
            Diag::EventsDropped => "coups non joués (mesure trop chargée)",
            Diag::AtFull => "actions datées perdues",
            Diag::FreedOnAudio => "libérations sur le fil audio",
            Diag::AudioAlloc => "rappels où le fil audio a alloué de la mémoire",
        }
    }
}

/// Ce qu'on fait sur un deck.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeckOp {
    /// Volume de la tranche (0 … 1).
    Vol(f32),
    /// EQ de la tranche : bande, gain (0 = kill … 1 = neutre … 1.5).
    Eq(usize, f32),
    /// Filtre de la tranche : -1 … 0 … 1.
    Filter(f32),
    /// Côté du crossfader : SIDE_A, SIDE_B ou THRU.
    Assign(u8),
    Pause,
    Toggle,
    /// Va à un point de cue (secondes). `play` : hot cue (la lecture continue / démarre) ;
    /// sinon retour au cue et pause.
    Cue { secs: f64, play: bool },
    /// Saut à un instant du morceau (secondes) ; la phase est gardée si la sync est active.
    Seek(f64),
    /// Saut de N temps (négatif = en arrière).
    Jump(f64),
    /// Boucle de N temps depuis le temps en cours (0 = sortie de boucle).
    Loop(f64),
    /// Boucle active ÷2 (0.5) ou ×2 (2).
    LoopScale(f64),
    /// Déplace la boucle active de N temps.
    LoopMove(f64),
    Sync(bool),
    /// Pitch sans sync : +0.02 = 2 % plus vite.
    Pitch(f64),
    /// Coup de jog pendant la lecture (vitesse relative, retombe seule).
    Bend(f64),
    /// Jog à l'arrêt : déplace la tête de lecture de N secondes.
    Scrub(f64),
    /// Scratch (mode vinyle) : la main amène le disque à cet instant (secondes) ; None : elle le lâche.
    Scratch(Option<f64>),
    /// Grille corrigée : tempo d'origine et premier temps (secondes).
    Grid { bpm: f64, first_beat: f64 },
    /// Keylock : le pitch change le tempo sans changer la hauteur.
    Keylock(bool),
    /// Key sync : transposition en demi-tons (−6 … +6), sans changer le tempo.
    Transpose(i32),
    /// Gain du morceau (linéaire), lissé.
    Gain(f32),
    /// Écho du deck (après le fader) : niveau envoyé (0 = coupé), réinjection, retard en temps.
    Echo { send: f32, fb: f32, beats: f32 },
    /// Echo out : écho à fond, puis le morceau s'arrête sur le temps suivant ; la traîne continue.
    EchoOut,
    /// Freinage vinyle sur N temps.
    Brake(f32),
    /// Mode slip (voir `Player::slip`).
    Slip(bool),
    /// Roll de N temps tant qu'on tient (0 = relâché).
    Roll(f64),
    /// Beat repeat : les N derniers temps répétés tant qu'on tient (0 = relâché).
    Repeat(f64),
    /// Freeze : le son figé sur l'instant, la lecture continue dessous.
    Freeze(bool),
    /// Reverse tenu (censor) : lu à l'envers tant qu'on tient, puis retour là où le morceau en serait.
    Reverse(bool),
    /// Effet rythmique de la tranche : 0 = aucun, 1 = gate, 2 = flanger ; période en temps, dosage.
    Fx { kind: u8, beats: f32, amt: f32 },
    /// Spinback sur N temps.
    Spinback(f32),
    /// Niveau d'un stem : 0 voix, 1 batterie, 2 basse, 3 mélodie ; 0 … 1, lissé.
    Stem(usize, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueTarget {
    Off,
    Deck(usize),
    Track(u64),
}

/// Ce que le moteur rend à libérer hors du thread audio.
pub enum Garbage {
    Set(#[allow(dead_code)] Box<Set>),
    Player(#[allow(dead_code)] Box<Player>),
    Audio(#[allow(dead_code)] Arc<crate::media::Audio>),
    Stems(#[allow(dead_code)] Arc<crate::media::Stems>),
    Buffer(#[allow(dead_code)] Vec<f32>),
    Sample(#[allow(dead_code)] Arc<crate::samples::SampleData>),
}

/// Mutes en attente de la prochaine mesure (tableau fixe : pas d'allocation dans le thread audio).
const QUEUE_MAX: usize = 128;

pub enum Notice {
    Applied { deck: usize, bar: i64 },
    /// Fin d'une capture du sampler (tampon stéréo entrelacé, à la fréquence du moteur).
    Captured { pad: usize, bars: f32, buf: Vec<f32>, sr: f32 },
}

/// État d'un deck à morceau, tel que l'interface le lit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeckView {
    /// Position de lecture (secondes).
    pub secs: f64,
    /// Tempo auquel il joue réellement.
    pub bpm: f32,
    pub playing: bool,
    pub sync: bool,
    pub looping: bool,
    /// Attend le bon temps du maître pour partir.
    pub waiting: bool,
    pub leader: bool,
    pub player: bool,
    pub input: bool,
    pub keylock: bool,
    /// Longueur de la boucle en temps (0 = pas de boucle).
    pub loop_beats: f32,
    pub slip: bool,
    pub rolling: bool,
    /// Freeze en cours (le son est figé, la lecture continue dessous).
    pub frozen: bool,
    /// Reverse tenu en cours (le morceau est lu à l'envers).
    pub reversed: bool,
    /// Décalage des temps du morceau sur ceux du maître, en temps (-0.5 … 0.5) ; NaN s'il ne joue pas.
    pub phase: f32,
    /// Stems prêts : niveau de la voix, de la batterie, de la basse et de la mélodie.
    pub stems: Option<[f32; 4]>,
}

const F_PLAYING: u32 = 1;
const F_SYNC: u32 = 2;
const F_LOOP: u32 = 4;
const F_WAIT: u32 = 8;
const F_LEADER: u32 = 16;
const F_PLAYER: u32 = 32;
const F_INPUT: u32 = 64;
const F_KEYLOCK: u32 = 128;
const F_SLIP: u32 = 256;
const F_ROLL: u32 = 512;
const F_STEMS: u32 = 1024;
const F_FREEZE: u32 = 2048;
const F_REVERSE: u32 = 4096;

/// État lisible depuis les autres threads (interface, horloge MIDI, Link).
pub struct Shared {
    epoch: Instant,
    /// Horloge imposée (ns depuis `epoch`) pour les tests ; u64::MAX : l'horloge réelle.
    fake_ns: AtomicU64,
    bpm: AtomicU32,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    pub playing: AtomicBool,
    /// Vrai quand la position avance (lecture + une source chargée).
    pub running: AtomicBool,
    /// Incrémenté à chaque départ depuis la mesure 1 (→ MIDI Start).
    pub starts: AtomicU32,
    /// Taille du dernier bloc audio en échantillons (la latence de sortie, faute de mesure).
    pub block: AtomicU32,
    /// Latence de sortie mesurée par la carte son, en ns (u64::MAX : pas de mesure).
    out_lat_ns: AtomicU64,
    /// Attente moyenne du son de l'entrée dans sa file avant le mixage, en ns (u64::MAX : pas d'entrée).
    in_wait_ns: AtomicU64,
    /// Nombre de blocs rendus par la carte son (le gardien du flux voit s'il s'arrête).
    pub callbacks: AtomicU32,
    pub sr: AtomicU32,
    // Instantané (position, horodatage) protégé par un seqlock : lecture cohérente sans verrou.
    seq: AtomicU64,
    pos_bits: AtomicU64,
    time_ns: AtomicU64,
    track_peak: [AtomicU32; SLOTS],
    pub track_hits: [AtomicU32; SLOTS],
    xf: AtomicU32,
    /// Charge audio (durée du calcul / durée du tampon), crête depuis la dernière lecture.
    cpu: AtomicU32,
    /// Réduction max du limiteur (1 - gain) depuis la dernière lecture.
    gr: AtomicU32,
    /// La même, lue seulement par le bilan de soirée (l'écran remet l'autre à zéro).
    gr_night: AtomicU32,
    /// Niveau moyen de la sortie (puissance, moyenne glissante sur ~1 s).
    level: AtomicU32,
    /// Voix actives.
    pub voices: AtomicU32,
    /// Pads en train de jouer (un bit par pad).
    pub pads_on: AtomicU32,
    /// Enregistrement en cours : le callback audio pousse la sortie vers l'enregistreur.
    pub recording: AtomicBool,
    /// Répétition dans le casque : avancée en millièmes (u32::MAX : aucune).
    pub rehearse: AtomicU32,
    deck_secs: [AtomicU64; DECKS],
    deck_bpm: [AtomicU32; DECKS],
    deck_flags: [AtomicU32; DECKS],
    /// Niveaux des stems de chaque deck, 4 × 8 bits (voix, batterie, basse, mélodie).
    deck_stems: [AtomicU32; DECKS],
    deck_loop: [AtomicU32; DECKS],
    deck_phase: [AtomicU32; DECKS],
    /// Écoute de l'entrée (pour `follow`) : échantillons poussés, et position du maître au dernier.
    tap_count: AtomicU64,
    tap_pos: AtomicU64,
    /// Incidents du diagnostic (index : `Diag as usize`), cumulés depuis le lancement.
    diag: [AtomicU32; DIAGS],
    /// Charge audio pour le diagnostic : crête depuis sa dernière lecture, et dernière valeur.
    cpu_diag: AtomicU32,
    cpu_last: AtomicU32,
}

impl Default for Shared {
    fn default() -> Self {
        Self::new()
    }
}

impl Shared {
    pub fn new() -> Self {
        Shared {
            epoch: Instant::now(),
            fake_ns: AtomicU64::new(u64::MAX),
            bpm: AtomicU32::new(120f32.to_bits()),
            peak_l: AtomicU32::new(0),
            peak_r: AtomicU32::new(0),
            playing: AtomicBool::new(true),
            running: AtomicBool::new(false),
            starts: AtomicU32::new(0),
            block: AtomicU32::new(512),
            out_lat_ns: AtomicU64::new(u64::MAX),
            in_wait_ns: AtomicU64::new(u64::MAX),
            callbacks: AtomicU32::new(0),
            sr: AtomicU32::new(48000),
            seq: AtomicU64::new(0),
            pos_bits: AtomicU64::new(0),
            time_ns: AtomicU64::new(0),
            track_peak: std::array::from_fn(|_| AtomicU32::new(0)),
            track_hits: std::array::from_fn(|_| AtomicU32::new(0)),
            xf: AtomicU32::new(0),
            cpu: AtomicU32::new(0),
            gr: AtomicU32::new(0),
            gr_night: AtomicU32::new(0),
            level: AtomicU32::new(0),
            voices: AtomicU32::new(0),
            pads_on: AtomicU32::new(0),
            recording: AtomicBool::new(false),
            rehearse: AtomicU32::new(u32::MAX),
            deck_secs: std::array::from_fn(|_| AtomicU64::new(0)),
            deck_bpm: std::array::from_fn(|_| AtomicU32::new(0)),
            deck_flags: std::array::from_fn(|_| AtomicU32::new(0)),
            deck_stems: std::array::from_fn(|_| AtomicU32::new(u32::MAX)),
            deck_loop: std::array::from_fn(|_| AtomicU32::new(0)),
            deck_phase: std::array::from_fn(|_| AtomicU32::new(f32::NAN.to_bits())),
            tap_count: AtomicU64::new(0),
            tap_pos: AtomicU64::new(0),
            diag: std::array::from_fn(|_| AtomicU32::new(0)),
            cpu_diag: AtomicU32::new(0),
            cpu_last: AtomicU32::new(0),
        }
    }
    /// Compte un incident (sans allocation : appelable depuis le fil audio).
    pub fn diag_count(&self, d: Diag) {
        self.diag[d as usize].fetch_add(1, Relaxed);
    }
    /// Les incidents cumulés, dans l'ordre de `Diag::ALL`.
    pub fn diag_counts(&self) -> [u32; DIAGS] {
        let mut v: [u32; DIAGS] = std::array::from_fn(|i| self.diag[i].load(Relaxed));
        v[Diag::InputDrop as usize] += INPUT_DROPS.load(Relaxed);
        v
    }
    /// Charge audio : (dernier bloc, crête récente). La crête retombe d'elle-même (demi-vie de
    /// ~140 blocs) : la lire ne la remet pas à zéro, la fenêtre et la console voient la même.
    pub fn cpu_diag(&self) -> (f32, f32) {
        (f32::from_bits(self.cpu_last.load(Relaxed)), f32::from_bits(self.cpu_diag.load(Relaxed)))
    }
    /// Charge audio : 1.0 = le calcul prend tout le temps du tampon (décrochages).
    pub fn take_cpu(&self) -> f32 {
        f32::from_bits(self.cpu.swap(0, SeqCst))
    }
    pub fn report_cpu(&self, load: f32) {
        Shared::hold_max(&self.cpu, load);
        // Un seul écrivain (le fil audio) : lire puis écrire suffit.
        let peak = (f32::from_bits(self.cpu_diag.load(Relaxed)) * 0.995).max(load);
        self.cpu_diag.store(peak.to_bits(), Relaxed);
        self.cpu_last.store(load.to_bits(), Relaxed);
        if load > 1.0 {
            self.diag_count(Diag::Overload);
        }
    }
    /// Réduction du limiteur en dB (0 = n'agit pas).
    pub fn take_limiter_db(&self) -> f32 {
        let red = f32::from_bits(self.gr.swap(0, SeqCst));
        20.0 * (1.0 / (1.0 - red).max(1e-4)).log10()
    }
    /// Pour le bilan : réduction max du limiteur (dB) depuis sa dernière lecture.
    pub fn take_limiter_night_db(&self) -> f32 {
        let red = f32::from_bits(self.gr_night.swap(0, SeqCst));
        20.0 * (1.0 / (1.0 - red).max(1e-4)).log10()
    }
    /// Niveau moyen de la sortie, en dB (≈ -90 : silence).
    pub fn level_db(&self) -> f32 {
        10.0 * f32::from_bits(self.level.load(SeqCst)).max(1e-9).log10()
    }
    /// Position réelle du crossfader (suit les fondus automatiques).
    pub fn xf(&self) -> f32 {
        f32::from_bits(self.xf.load(SeqCst))
    }
    pub fn bpm(&self) -> f32 {
        f32::from_bits(self.bpm.load(SeqCst))
    }
    /// Origine de l'horloge de `now_ns`.
    pub fn epoch(&self) -> Instant {
        self.epoch
    }
    pub fn now_ns(&self) -> u64 {
        match self.fake_ns.load(Relaxed) {
            u64::MAX => self.epoch.elapsed().as_nanos() as u64,
            t => t,
        }
    }
    /// Instant (même horloge que `now_ns`) d'un `Instant`.
    pub fn ns_of(&self, t: Instant) -> u64 {
        t.saturating_duration_since(self.epoch).as_nanos() as u64
    }
    /// Secondes écoulées depuis l'instant `t` (ns, horloge de `now_ns`) ; négatif si `t` est à venir.
    pub fn secs_since(&self, t: u64) -> f64 {
        (self.now_ns() as i128 - t as i128) as f64 * 1e-9
    }
    fn publish_pos(&self, pos: f64, t: u64) {
        self.seq.fetch_add(1, SeqCst);
        self.pos_bits.store(pos.to_bits(), SeqCst);
        self.time_ns.store(t, SeqCst);
        self.seq.fetch_add(1, SeqCst);
    }
    /// Position (en mesures) et horodatage (ns) du début du dernier bloc calculé. Quand la carte
    /// son demande plusieurs blocs d'un coup, l'horodatage des suivants est un peu dans le futur.
    pub fn pos_snapshot(&self) -> (f64, u64) {
        loop {
            let s1 = self.seq.load(SeqCst);
            if s1 % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let p = f64::from_bits(self.pos_bits.load(SeqCst));
            let t = self.time_ns.load(SeqCst);
            if self.seq.load(SeqCst) == s1 {
                return (p, t);
            }
        }
    }
    /// Position estimée à l'instant présent (extrapolée depuis le dernier bloc).
    pub fn pos_now(&self) -> f64 {
        let (p, t) = self.pos_snapshot();
        if !self.running.load(SeqCst) {
            return p;
        }
        p + self.secs_since(t) * self.bpm() as f64 / 240.0
    }
    /// Latence de sortie (s) : le temps entre le calcul d'un bloc et le moment où on l'entend.
    /// Celle que mesure la carte son quand elle la donne ; sinon une période audio.
    pub fn latency(&self) -> f64 {
        self.measured_latency().unwrap_or_else(|| self.block.load(SeqCst) as f64 / self.sr.load(SeqCst).max(1) as f64)
    }
    /// Latence de sortie mesurée par la carte son (None : elle ne la donne pas).
    pub fn measured_latency(&self) -> Option<f64> {
        match self.out_lat_ns.load(Relaxed) {
            u64::MAX => None,
            ns => Some(ns as f64 * 1e-9),
        }
    }
    /// Attente moyenne du son de l'entrée audio dans sa file, avant le mixage (None : pas d'entrée).
    pub fn input_wait(&self) -> Option<f64> {
        match self.in_wait_ns.load(Relaxed) {
            u64::MAX => None,
            ns => Some(ns as f64 * 1e-9),
        }
    }
    /// Fil audio : la latence de sortie que la carte son vient d'annoncer (None : inconnue).
    pub fn set_output_latency(&self, secs: Option<f64>) {
        self.out_lat_ns.store(secs.map_or(u64::MAX, |s| (s * 1e9) as u64), Relaxed);
    }
    /// Position *audible* maintenant (en mesures).
    pub fn pos_audible(&self) -> f64 {
        self.pos_now() - self.latency() * self.bpm() as f64 / 240.0
    }
    /// Crêtes depuis la dernière lecture (remises à zéro).
    pub fn take_peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.peak_l.swap(0, SeqCst)), f32::from_bits(self.peak_r.swap(0, SeqCst)))
    }
    pub fn take_track_peak(&self, i: usize) -> f32 {
        f32::from_bits(self.track_peak[i].swap(0, SeqCst))
    }
    pub fn deck(&self, d: usize) -> DeckView {
        let f = self.deck_flags[d].load(SeqCst);
        DeckView {
            secs: f64::from_bits(self.deck_secs[d].load(SeqCst)),
            bpm: f32::from_bits(self.deck_bpm[d].load(SeqCst)),
            playing: f & F_PLAYING != 0,
            sync: f & F_SYNC != 0,
            looping: f & F_LOOP != 0,
            waiting: f & F_WAIT != 0,
            leader: f & F_LEADER != 0,
            player: f & F_PLAYER != 0,
            input: f & F_INPUT != 0,
            keylock: f & F_KEYLOCK != 0,
            loop_beats: f32::from_bits(self.deck_loop[d].load(SeqCst)),
            slip: f & F_SLIP != 0,
            rolling: f & F_ROLL != 0,
            frozen: f & F_FREEZE != 0,
            reversed: f & F_REVERSE != 0,
            phase: f32::from_bits(self.deck_phase[d].load(SeqCst)),
            stems: (f & F_STEMS != 0).then(|| {
                let g = self.deck_stems[d].load(SeqCst);
                [0, 8, 16, 24].map(|s| ((g >> s) & 255) as f32 / 255.0)
            }),
        }
    }
    /// Tests : stems prêts sur `d`, à ces niveaux.
    #[cfg(test)]
    pub fn test_stems(&self, d: usize, g: [f32; 4]) {
        self.deck_flags[d].fetch_or(F_STEMS, SeqCst);
        let g = g.map(|x| (x * 255.0).round() as u32);
        self.deck_stems[d].store(g[0] | g[1] << 8 | g[2] << 16 | g[3] << 24, SeqCst);
    }
    /// Tests : un morceau qui joue sur `d` à `bpm`, synchronisé ou non, meneur ou non.
    #[cfg(test)]
    pub fn test_deck(&self, d: usize, bpm: f32, sync: bool, leader: bool) {
        let f = F_PLAYER | F_PLAYING | if sync { F_SYNC } else { 0 } | if leader { F_LEADER } else { 0 };
        self.deck_flags[d].store(f, SeqCst);
        self.deck_bpm[d].store(bpm.to_bits(), SeqCst);
    }
    /// Tests : fait croire qu'un morceau joue sur le deck `d`.
    #[cfg(test)]
    pub fn test_playing(&self, d: usize, on: bool) {
        self.deck_flags[d].store(if on { F_PLAYER | F_PLAYING } else { F_PLAYER }, SeqCst);
    }
    /// Tests : position (secondes) du morceau du deck `d`.
    #[cfg(test)]
    pub fn test_secs(&self, d: usize, secs: f64) {
        self.deck_secs[d].store(secs.to_bits(), SeqCst);
    }
    /// Tests : place le maître à `pos` mesures.
    #[cfg(test)]
    pub fn test_pos(&self, pos: f64) {
        self.publish_pos(pos, self.now_ns());
    }
    /// Tests : l'horloge ne bouge plus que sur demande (`test_advance`), quelle que soit la charge de la machine.
    #[cfg(test)]
    pub fn test_freeze_clock(&self) {
        self.fake_ns.store(self.epoch.elapsed().as_nanos() as u64, Relaxed);
    }
    #[cfg(test)]
    pub fn test_advance(&self, secs: f64) {
        let t = self.now_ns();
        self.fake_ns.store(t + (secs * 1e9) as u64, Relaxed);
    }
    /// Écoute de l'entrée : (échantillons poussés au total, position du maître au dernier).
    pub fn tap_state(&self) -> (u64, f64) {
        let n = self.tap_count.load(SeqCst);
        (n, f64::from_bits(self.tap_pos.load(SeqCst)))
    }
    fn hold_max(a: &AtomicU32, v: f32) {
        if v > f32::from_bits(a.load(SeqCst)) {
            a.store(v.to_bits(), SeqCst);
        }
    }
}

/// Les nombres dénormalisés (queues de filtres et de reverb qui s'éteignent) sont calculés
/// jusqu'à 100 fois plus lentement : le processeur les ramène à zéro (FTZ + DAZ) sur ce fil.
/// Appelé à chaque bloc (quelques nanosecondes) : vaut aussi pour un flux rouvert sur un autre fil.
#[inline]
pub fn flush_denormals() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY : lit puis écrit le registre de contrôle SSE du fil courant ; seuls les bits FTZ
    // (15) et DAZ (6) changent, ce qui n'affecte que les valeurs plus petites que 1e-38.
    unsafe {
        let mut csr: u32 = 0;
        std::arch::asm!("stmxcsr [{}]", in(reg) &mut csr, options(nostack, preserves_flags));
        let want = csr | 0x8040;
        if want != csr {
            std::arch::asm!("ldmxcsr [{}]", in(reg) &want, options(nostack, preserves_flags, readonly));
        }
    }
}

/// Décimation de l'écoute de l'entrée (analyse du tempo à sr / 4).
pub const TAP_DECIM: u32 = 4;

pub struct Engine {
    sr: f32,
    set: [Option<Box<Set>>; DECKS],
    pending: [Option<Box<Set>>; DECKS],
    players: [Option<Box<Player>>; DECKS],
    playing: bool,
    external: bool,
    link: bool,
    leader: Option<usize>,
    /// Position en cycles (1 cycle = 1 mesure de 4 temps).
    pos: f64,
    /// Horodatage (ns) du prochain bloc, quand le rappel de la carte son le donne (voir `stamp`).
    stamp: Option<u64>,
    cur: i64,
    /// Après un saut : ne pas rejouer les notes antérieures à la position.
    skip_past: bool,
    events: Vec<(usize, Event<Value>)>,
    scratch: Vec<Event<Value>>,
    next: usize,
    voices: Vec<Voice>,
    age: u64,
    bpm: f32,
    bpm_target: f32,
    bpm_rate: f32,
    /// Correction de phase (horloge externe) : vitesse relative en plus, et durée restante.
    pll: f64,
    pll_left: u32,
    duck_tgt: [f32; SLOTS],
    duck_cur: [f32; SLOTS],
    duck_rel: f32,
    duck_att: f32,
    track_peak: [f32; SLOTS],
    fader: [f32; SLOTS],
    xf: f32,
    xf_goal: f32,
    xf_rate: f32,
    /// Effets de piste (chorus, phaser) : le son de la piste passe par un bus.
    fx_amt: [[f32; 2]; SLOTS],
    fx_slots: [u8; SLOTS],
    fx_n: usize,
    bus: [(f32, f32); SLOTS],
    queued: [(u64, bool); QUEUE_MAX],
    queued_n: usize,
    cue: CueTarget,
    cue_slot: [bool; SLOTS],
    cue_out: Option<rtrb::Producer<f32>>,
    cue_lr: (f32, f32),
    /// Répétition jouée dans le casque, et l'image où on en est.
    rehearse: Option<(Arc<crate::media::Audio>, usize)>,
    cue_mix: f32,
    cue_mix_cur: f32,
    cue_vol: f32,
    cue_vol_cur: f32,
    cue_split: bool,
    // Console : une tranche par deck.
    dbus: [(f32, f32); DECKS],
    vol: [f32; DECKS],
    vol_cur: [f32; DECKS],
    deq: [[f32; 3]; DECKS],
    deq_cur: [[f32; 3]; DECKS],
    dfilt: [f32; DECKS],
    dfilt_cur: [f32; DECKS],
    dsvf: [[Svf; 2]; DECKS],
    diso: [[Isolator; 2]; DECKS],
    assign: [u8; DECKS],
    /// Échantillons muets d'affilée, par tranche.
    quiet: [u32; DECKS],
    // Écho de transition, par tranche.
    echo: Vec<Echo>,
    echo_send: [f32; DECKS],
    echo_cur: [f32; DECKS],
    echo_fb: [f32; DECKS],
    echo_beats: [f32; DECKS],
    /// Échantillons encore à calculer pour laisser finir la traîne.
    echo_tail: [u32; DECKS],
    /// Echo out : temps du maître où arrêter le morceau.
    echo_cut: [Option<f64>; DECKS],
    // Effet rythmique par tranche.
    fx_kind: [u8; DECKS],
    fx_beats: [f32; DECKS],
    bfx_amt: [f32; DECKS],
    fx_cur: [f32; DECKS],
    gate_g: [f32; DECKS],
    flanger: Vec<Flanger>,
    // Pads : sons, position de lecture (négative = à l'arrêt), volume.
    pads: [Option<Arc<crate::media::Audio>>; crate::pads::PADS],
    pad_pos: [f64; crate::pads::PADS],
    pad_vol: f32,
    pads_on: u32,
    /// Boucles du sampler : longueur en mesures (0 = coup unique), fondu, arrêt demandé.
    pad_bars: [f32; crate::pads::PADS],
    pad_gain: [f32; crate::pads::PADS],
    pad_stop: [bool; crate::pads::PADS],
    /// Capture en cours : (pad, mesure de départ, mesures, tampon).
    capture: Option<(usize, f64, f32, Vec<f32>)>,
    at: [Option<(f64, Timed)>; AT_MAX],
    /// Groupe de chaque action datée (0 : aucun).
    at_group: [u8; AT_MAX],
    at_n: usize,
    /// Plus proche échéance des actions datées (temps du maître) : la table n'est parcourue
    /// qu'à partir de là, pas à chaque échantillon.
    at_next: f64,
    /// Corbeille de secours préallouée : ce qui n'a pas pu partir au fil de libération (canal
    /// plein) attend ici le bloc suivant, au lieu d'être libéré sur le fil audio.
    spill: Vec<Garbage>,
    // Entrée audio (platine vinyle, autre table…).
    input: Option<rtrb::Consumer<f32>>,
    /// Attente moyenne dans la file de l'entrée, en secondes, lissée (négatif : pas encore mesurée).
    in_wait: f64,
    input_deck: Option<usize>,
    tap: Option<rtrb::Producer<f32>>,
    tap_acc: f32,
    tap_n: u32,
    tap_count: u64,
    chorus: Vec<Chorus>,
    phaser: Vec<Phaser>,
    delay: Delay,
    reverb: Reverb,
    /// Rack d'effets du master (après le filtre et l'isolateur, avant les pads).
    mfx: [FxUnit; MFX.len()],
    mfx_echo: Echo,
    mfx_reverb: Reverb,
    mfx_phaser: Phaser,
    mfx_flanger: Flanger,
    mfx_svf: [Svf; 2],
    /// Traîne de l'écho et de la reverb encore à calculer (échantillons).
    mfx_tail: [u32; 2],
    dj: [Svf; 2],
    filt: f32,
    filt_target: f32,
    limiter: Limiter,
    dc: [DcBlock; 2],
    iso: [Isolator; 2],
    eq: [f32; 3],
    eq_target: [f32; 3],
    shared: Arc<Shared>,
    trash: Option<SyncSender<Garbage>>,
    notices: Option<SyncSender<Notice>>,
}

/// Effets du rack du master, dans l'ordre des emplacements : nom et période (ou retard) par défaut, en temps.
pub const MFX: [(&str, f32); 5] = [("écho", 0.75), ("reverb", 1.0), ("phaser", 8.0), ("flanger", 8.0), ("filtre", 4.0)];

/// Un effet du rack : dosage voulu et dosage entendu (lissé, sans clic).
#[derive(Clone, Copy)]
struct FxUnit {
    on: bool,
    amt: f32,
    beats: f32,
    cur: f32,
}

/// Filtre DJ : -1 … 0 … 1 → (passe-bas | passe-haut), résonance qui monte avec l'amplitude.
#[inline]
fn dj_filter(svf: &mut [Svf; 2], f: f32, sr: f32, l: &mut f32, r: &mut f32) {
    let res = 0.35 * (f.abs() * 5.0).min(1.0);
    let fc = if f < 0.0 { 20000.0 * (f * 9.5).exp2() } else { 20.0 * (f * 9.5).exp2() };
    for (k, x) in [l, r].into_iter().enumerate() {
        svf[k].set(fc, res, sr);
        let (lo, _, hi) = svf[k].process(*x);
        *x = if f < 0.0 { lo } else { hi };
    }
}

impl Engine {
    pub fn new(sr: f32, shared: Arc<Shared>, trash: Option<SyncSender<Garbage>>, notices: Option<SyncSender<Notice>>) -> Self {
        shared.sr.store(sr as u32, SeqCst);
        Engine {
            sr,
            set: Default::default(),
            pending: Default::default(),
            players: Default::default(),
            playing: true,
            external: false,
            link: false,
            leader: None,
            pos: 0.0,
            stamp: None,
            cur: i64::MIN,
            skip_past: false,
            events: Vec::with_capacity(4096),
            scratch: Vec::with_capacity(4096),
            next: 0,
            voices: (0..MAX_VOICES).map(|i| Voice::new(sr, i as u32 + 1)).collect(),
            age: 0,
            bpm: 120.0,
            bpm_target: 120.0,
            bpm_rate: 0.0,
            pll: 0.0,
            pll_left: 0,
            duck_tgt: [0.0; SLOTS],
            duck_cur: [0.0; SLOTS],
            duck_rel: (-1.0 / (0.16 * sr)).exp(),
            duck_att: 1.0 - (-1.0 / (0.003 * sr)).exp(),
            track_peak: [0.0; SLOTS],
            fader: [1.0; SLOTS],
            xf: 0.0,
            xf_goal: 0.0,
            xf_rate: 0.0,
            fx_amt: [[0.0; 2]; SLOTS],
            fx_slots: [0; SLOTS],
            fx_n: 0,
            bus: [(0.0, 0.0); SLOTS],
            queued: [(0, false); QUEUE_MAX],
            queued_n: 0,
            cue: CueTarget::Off,
            cue_slot: [false; SLOTS],
            cue_out: None,
            cue_lr: (0.0, 0.0),
            rehearse: None,
            cue_mix: 0.0,
            cue_mix_cur: 0.0,
            cue_vol: 1.0,
            cue_vol_cur: 1.0,
            cue_split: false,
            dbus: [(0.0, 0.0); DECKS],
            vol: [1.0; DECKS],
            vol_cur: [1.0; DECKS],
            deq: [[1.0; 3]; DECKS],
            deq_cur: [[1.0; 3]; DECKS],
            dfilt: [0.0; DECKS],
            dfilt_cur: [0.0; DECKS],
            dsvf: [[Svf::default(); 2]; DECKS],
            diso: [[Isolator::default(); 2]; DECKS],
            assign: [SIDE_A, SIDE_B, THRU, THRU],
            quiet: [u32::MAX; DECKS],
            echo: (0..DECKS).map(|_| Echo::new((sr * 2.1) as usize)).collect(),
            echo_send: [0.0; DECKS],
            echo_cur: [0.0; DECKS],
            echo_fb: [0.45; DECKS],
            echo_beats: [0.75; DECKS],
            echo_tail: [0; DECKS],
            echo_cut: [None; DECKS],
            fx_kind: [0; DECKS],
            fx_beats: [0.25; DECKS],
            bfx_amt: [0.0; DECKS],
            fx_cur: [0.0; DECKS],
            gate_g: [1.0; DECKS],
            flanger: (0..DECKS).map(|_| Flanger::default()).collect(),
            pads: Default::default(),
            pad_pos: [-1.0; crate::pads::PADS],
            pad_vol: 1.0,
            pads_on: 0,
            pad_bars: [0.0; crate::pads::PADS],
            pad_gain: [0.0; crate::pads::PADS],
            pad_stop: [false; crate::pads::PADS],
            capture: None,
            at: [None; AT_MAX],
            at_group: [0; AT_MAX],
            at_n: 0,
            at_next: f64::INFINITY,
            spill: Vec::with_capacity(SPILL),
            input: None,
            in_wait: -1.0,
            input_deck: None,
            tap: None,
            tap_acc: 0.0,
            tap_n: 0,
            tap_count: 0,
            chorus: (0..SLOTS).map(|_| Chorus::new(sr)).collect(),
            phaser: (0..SLOTS).map(|_| Phaser::new()).collect(),
            delay: Delay::new((sr * 4.0) as usize),
            reverb: Reverb::new(sr),
            mfx: MFX.map(|(_, beats)| FxUnit { on: false, amt: 0.5, beats, cur: 0.0 }),
            mfx_echo: Echo::new((sr * 4.5) as usize),
            mfx_reverb: Reverb::new(sr),
            mfx_phaser: Phaser::new(),
            mfx_flanger: Flanger::default(),
            mfx_svf: [Svf::default(); 2],
            mfx_tail: [0; 2],
            dj: [Svf::default(); 2],
            filt: 0.0,
            filt_target: 0.0,
            limiter: Limiter::new(sr, 0.89), // plafond ≈ -1 dBFS
            dc: [DcBlock::default(); 2],
            iso: [Isolator::default(); 2],
            eq: [1.0; 3],
            eq_target: [1.0; 3],
            shared,
            trash,
            notices,
        }
    }

    /// Rack d'effets du master, calé sur les temps : filtre balayé, flanger, phaser, puis écho et reverb
    /// ajoutés au son (leur traîne continue quand on les coupe).
    #[inline]
    fn master_fx(&mut self, mut l: f32, mut r: f32) -> (f32, f32) {
        for u in self.mfx.iter_mut() {
            let target = if u.on { u.amt } else { 0.0 };
            u.cur += (target - u.cur) * 0.002;
        }
        let beat = (self.pos * 4.0) as f32;
        let phase = |beats: f32| (beat / beats).rem_euclid(1.0);
        let [echo, reverb, phaser, flanger, filter] = self.mfx;
        if filter.cur > 1e-3 {
            // Passe-bas qui s'ouvre et se referme sur la période.
            let v = -filter.cur * 0.8 * (0.5 - 0.5 * (std::f32::consts::TAU * phase(filter.beats)).cos());
            if v.abs() > 0.002 {
                dj_filter(&mut self.mfx_svf, v, self.sr, &mut l, &mut r);
            }
        }
        if flanger.cur > 1e-3 {
            let ms = 0.5 + 4.5 * (0.5 - 0.5 * (std::f32::consts::TAU * phase(flanger.beats)).cos());
            (l, r) = self.mfx_flanger.process(l, r, ms * 0.001 * self.sr, flanger.cur);
        }
        if phaser.cur > 1e-3 {
            (l, r) = self.mfx_phaser.process_at(l, r, phaser.cur * 1.6, self.sr, phase(phaser.beats));
        }
        let tail = (self.sr * 10.0) as u32;
        for (k, u) in [echo, reverb].into_iter().enumerate() {
            if u.cur > 1e-4 {
                self.mfx_tail[k] = tail;
            } else if self.mfx_tail[k] == 0 {
                continue;
            } else {
                self.mfx_tail[k] -= 1;
            }
            let (wl, wr) = if k == 0 {
                let time = u.beats * 60.0 / self.bpm * self.sr;
                self.mfx_echo.process(l * u.cur, r * u.cur, time, 0.55)
            } else {
                self.mfx_reverb.process((l + r) * u.cur * 2.0)
            };
            l += wl;
            r += wr;
        }
        (l, r)
    }

    fn samples_per_cycle(&self) -> f32 {
        240.0 / self.bpm * self.sr
    }

    /// Sortie casque : le moteur y pousse la pré-écoute (tampon circulaire sans verrou).
    /// Un échantillon du casque : pré-écoute et master (`l`, `r` : sortie principale) dosés.
    #[inline]
    fn headphones(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.cue_mix_cur += (self.cue_mix - self.cue_mix_cur) * 0.002;
        self.cue_vol_cur += (self.cue_vol - self.cue_vol_cur) * 0.002;
        if let Some((a, pos)) = self.rehearse.as_mut() {
            let v = self.cue_vol_cur;
            let frames = a.data.len() / 2;
            if *pos < frames {
                let (x, y) = (a.data[2 * *pos], a.data[2 * *pos + 1]);
                *pos += 1;
                if (*pos).is_multiple_of(1024) {
                    self.shared.rehearse.store((*pos * 1000 / frames.max(1)) as u32, SeqCst);
                }
                if self.cue_split {
                    // Split : la répétition à gauche, la salle à droite.
                    return (soft_clip((x + y) * 0.5 * v), soft_clip((l + r) * 0.5 * v));
                }
                return (soft_clip(x * v), soft_clip(y * v));
            }
            if let Some((a, _)) = self.rehearse.take() {
                self.dispose(Garbage::Audio(a));
            }
            self.shared.rehearse.store(u32::MAX, SeqCst);
        }
        let (a, b) = (self.cue_lr.0 * 0.7, self.cue_lr.1 * 0.7);
        let v = self.cue_vol_cur;
        if self.cue_split {
            // Split : pré-écoute à gauche, master à droite (chacun en mono).
            return (soft_clip((a + b) * 0.5 * v), soft_clip((l + r) * 0.5 * v));
        }
        // Fondu à puissance constante : à mi-course, les deux s'entendent autant.
        let m = self.cue_mix_cur * std::f32::consts::FRAC_PI_2;
        let (gc, gm) = (m.cos(), m.sin());
        (soft_clip((a * gc + l * gm) * v), soft_clip((b * gc + r * gm) * v))
    }

    pub fn set_cue_output(&mut self, p: rtrb::Producer<f32>) {
        self.cue_out = Some(p);
    }

    /// Plus de casque (le tampon est rendu à l'appelant, hors du thread audio).
    pub fn clear_cue_output(&mut self) {
        self.cue_out = None;
    }

    /// Entrée audio (stéréo entrelacé) et écoute décimée pour l'analyse du tempo.
    pub fn set_input(&mut self, input: rtrb::Consumer<f32>, tap: Option<rtrb::Producer<f32>>) {
        self.input = Some(input);
        self.tap = tap;
    }

    /// Entrée rouverte après une coupure : nouveau tampon, même écoute pour le tempo.
    pub fn replace_input(&mut self, input: rtrb::Consumer<f32>) {
        self.input = Some(input);
        self.in_wait = -1.0;
    }

    fn apply_mute(&mut self, hash: u64, on: bool) {
        for s in self.set.iter_mut().chain(self.pending.iter_mut()).flatten() {
            for t in s.tracks.iter_mut().filter(|t| t.hash == hash) {
                t.muted = on;
            }
        }
    }

    fn update_cue(&mut self) {
        for slot in 0..SLOTS {
            let (d, ti) = (slot / MAX_TRACKS, slot % MAX_TRACKS);
            self.cue_slot[slot] = match self.cue {
                CueTarget::Off => false,
                CueTarget::Deck(k) => k == d && self.set[d].as_ref().is_some_and(|s| ti < s.tracks.len()),
                CueTarget::Track(h) => self.set[d].as_ref().and_then(|s| s.tracks.get(ti)).is_some_and(|t| t.hash == h),
            };
        }
    }

    /// Le deck a quelque chose : un set, un morceau ou l'entrée.
    fn active(&self, d: usize) -> bool {
        self.set[d].is_some() || self.players[d].is_some() || self.input_deck == Some(d)
    }

    fn any_source(&self) -> bool {
        (0..DECKS).any(|d| self.active(d))
    }

    /// Le deck produit du son en ce moment (un morceau en pause ne compte pas).
    fn sounding(&self, d: usize) -> bool {
        self.set[d].is_some() || self.input_deck == Some(d) || self.players[d].as_ref().is_some_and(|p| p.playing || p.start_at.is_some())
    }

    /// Set « dominant » (du côté vers lequel penche le crossfader) : ses réglages
    /// globaux (delay, master) s'appliquent.
    fn main_set(&self) -> Option<&Set> {
        let side = if self.xf < 0.5 { SIDE_A } else { SIDE_B };
        (0..DECKS)
            .find(|&d| self.assign[d] == side && self.set[d].is_some())
            .or_else(|| (0..DECKS).find(|&d| self.set[d].is_some()))
            .and_then(|d| self.set[d].as_deref())
    }

    /// Envoie au fil de libération ce que le moteur remplace (jamais libéré sur le fil audio,
    /// sauf si la corbeille de secours est elle aussi pleine : compté dans le diagnostic).
    fn dispose(&mut self, g: Garbage) {
        let Some(tx) = &self.trash else { return };
        if let Err(std::sync::mpsc::TrySendError::Full(g)) = tx.try_send(g) {
            if self.spill.len() < SPILL {
                self.spill.push(g);
            } else {
                self.shared.diag_count(Diag::FreedOnAudio);
                drop(g);
            }
        }
    }

    /// Un sample lâché par une voix : s'il n'appartient plus à personne d'autre (son set a été
    /// remplacé), il part au fil de libération ; sinon on rend seulement la référence.
    fn retire(&mut self, s: Arc<crate::samples::SampleData>) {
        if Arc::strong_count(&s) == 1 {
            self.dispose(Garbage::Sample(s));
        }
    }

    /// Fin de bloc : reprend les samples des voix éteintes.
    fn collect_samples(&mut self) {
        for i in 0..self.voices.len() {
            if let Some(s) = self.voices[i].take_sample() {
                self.retire(s);
            }
        }
    }

    /// Renvoie au fil de libération ce qui attendait dans la corbeille de secours.
    fn flush_spill(&mut self) {
        let Some(tx) = &self.trash else { return };
        while let Some(g) = self.spill.pop() {
            if let Err(std::sync::mpsc::TrySendError::Full(g)) = tx.try_send(g) {
                self.spill.push(g);
                break;
            }
        }
    }

    fn restart(&mut self) {
        self.pos = 0.0;
        self.cur = i64::MIN;
        self.skip_past = false;
        self.pll_left = 0;
        self.shared.starts.fetch_add(1, SeqCst);
    }

    /// Rattrape `err` mesures en jouant au plus 5 % plus vite / plus lentement :
    /// en un temps si l'écart est petit, plus longtemps sinon. Inaudible, jamais de saut.
    fn soft_correct(&mut self, err: f64) {
        if err.abs() < 1e-9 {
            return;
        }
        let rate = (err / 0.25).clamp(-0.05, 0.05);
        self.pll = rate;
        self.pll_left = (err / rate * self.samples_per_cycle() as f64) as u32;
    }

    fn seek(&mut self, pos: f64) {
        self.pos = pos.max(0.0);
        self.cur = i64::MIN;
        self.skip_past = true;
    }

    /// Vide un deck (set, morceau, entrée).
    fn clear_deck(&mut self, deck: usize) {
        for old in [self.set[deck].take(), self.pending[deck].take()].into_iter().flatten() {
            self.dispose(Garbage::Set(old));
        }
        if let Some(p) = self.players[deck].take() {
            self.dispose(Garbage::Player(p));
        }
        if self.input_deck == Some(deck) {
            self.input_deck = None;
        }
        if self.leader == Some(deck) {
            self.leader = None;
        }
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { deck, set } => {
                let deck = deck.min(DECKS - 1);
                if !self.any_source() {
                    // Premier code valide : on démarre proprement en début de mesure.
                    if !self.external && !self.link {
                        self.bpm = set.bpm;
                        self.bpm_target = set.bpm;
                    }
                    // Faders pris tels quels (pas de fondu depuis 1 au démarrage).
                    for (j, t) in set.tracks.iter().enumerate().take(MAX_TRACKS) {
                        self.fader[deck * MAX_TRACKS + j] = t.fader;
                    }
                    self.set[deck] = Some(set);
                    self.restart();
                    if let Some(tx) = &self.notices {
                        let _ = tx.try_send(Notice::Applied { deck, bar: 0 });
                    }
                } else if let Some(old) = self.pending[deck].replace(set) {
                    // Un deck vide qui arrive attend lui aussi la frontière de mesure.
                    self.dispose(Garbage::Set(old));
                }
            }
            Cmd::LoadPlayer { deck, player } => {
                let deck = deck.min(DECKS - 1);
                let alone = !self.any_source();
                self.clear_deck(deck);
                if alone && !self.external && !self.link {
                    self.bpm = player.bpm as f32;
                    self.bpm_target = self.bpm;
                    self.bpm_rate = 0.0;
                }
                self.players[deck] = Some(player);
            }
            Cmd::Eject(deck) => self.clear_deck(deck.min(DECKS - 1)),
            Cmd::Stems { deck, stems } => {
                let fits = |p: &Player| stems.as_ref().is_none_or(|s| s.frames() == p.audio.frames());
                match self.players.get_mut(deck).and_then(|p| p.as_deref_mut()) {
                    Some(p) if fits(p) => {
                        if stems.is_none() {
                            p.stem_gain = [1.0; 4];
                        }
                        if let Some(old) = std::mem::replace(&mut p.stems, stems) {
                            self.dispose(Garbage::Stems(old));
                        }
                    }
                    _ => {
                        if let Some(s) = stems {
                            self.dispose(Garbage::Stems(s));
                        }
                    }
                }
            }
            Cmd::At { beat, what } => self.at_add(beat, what, 0),
            Cmd::AtGroup { beat, what, group } => self.at_add(beat, what, group),
            Cmd::AtCancel(group) => {
                let mut next = f64::INFINITY;
                for i in 0..AT_MAX {
                    match self.at[i] {
                        Some(_) if self.at_group[i] == group && group != 0 => {
                            self.at[i] = None;
                            self.at_n -= 1;
                        }
                        Some((beat, _)) => next = next.min(beat),
                        None => {}
                    }
                }
                self.at_next = next;
            }
            Cmd::AtClear => {
                self.at = [None; AT_MAX];
                self.at_n = 0;
                self.at_next = f64::INFINITY;
            }
            Cmd::Xfade { to, bars } => {
                self.xf_goal = to.clamp(0.0, 1.0);
                self.xf_rate = if bars > 0.0 { (self.xf_goal - self.xf) / (bars * self.samples_per_cycle()) } else { 0.0 };
            }
            Cmd::Bpm { bpm, bars } => {
                let bpm = bpm.clamp(20.0, 400.0);
                self.bpm_target = bpm;
                if bars <= 0.0 {
                    self.bpm = bpm;
                    self.bpm_rate = 0.0;
                } else {
                    self.bpm_rate = (bpm - self.bpm) / (bars * self.samples_per_cycle());
                }
            }
            Cmd::Mute { hash, on } => self.apply_mute(hash, on),
            Cmd::Fader { hash, gain } => {
                for s in self.set.iter_mut().chain(self.pending.iter_mut()).flatten() {
                    for t in s.tracks.iter_mut().filter(|t| t.hash == hash) {
                        t.fader = gain.clamp(0.0, 1.0);
                    }
                }
            }
            Cmd::Solo(h) => {
                for s in self.set.iter_mut().chain(self.pending.iter_mut()).flatten() {
                    s.solo = h;
                }
            }
            Cmd::Filter(x) => self.filt_target = x.clamp(-1.0, 1.0),
            Cmd::Play(on) => {
                if on {
                    self.restart();
                } else {
                    for p in self.players.iter_mut().flatten() {
                        p.pause();
                    }
                }
                self.playing = on;
            }
            Cmd::Resume => self.playing = true,
            Cmd::Seek(p) => self.seek(p),
            Cmd::Phase { pos, at } => {
                if !self.playing || !self.any_source() {
                    return;
                }
                let target = pos + at.elapsed().as_secs_f64() * self.bpm as f64 / 240.0;
                let err = target - self.pos;
                if err.abs() > 0.06 {
                    self.seek(target); // trop loin (> ~1/4 de temps) : on saute
                } else {
                    self.soft_correct(err);
                }
            }
            Cmd::Align { pos, at } => {
                let target = pos + at.elapsed().as_secs_f64() * self.bpm as f64 / 240.0;
                // Ramène l'écart dans ±1/2 temps : on vise le temps le plus proche.
                let err = (target - self.pos + 0.125).rem_euclid(0.25) - 0.125;
                self.soft_correct(err);
            }
            Cmd::LinkPhase { beat, at } => {
                if !self.playing || !self.any_source() {
                    return;
                }
                // Position calculée = position audible + latence de sortie.
                let lat = self.shared.latency();
                let target = beat / 4.0 + (at.elapsed().as_secs_f64() + lat) * self.bpm as f64 / 240.0;
                // Phase dans la mesure seulement : le compteur de mesures de Platine est gardé.
                let err = (target - self.pos + 0.5).rem_euclid(1.0) - 0.5;
                if err.abs() > 0.06 {
                    self.seek(self.pos + err);
                } else if err.abs() > 0.0005 {
                    self.soft_correct(err);
                }
            }
            Cmd::LinkActive(on) => self.link = on,
            Cmd::Leader(d) => self.leader = d.filter(|d| *d < DECKS),
            Cmd::Nudge(cycles) => self.soft_correct(cycles),
            Cmd::Eq { band, gain } => {
                if band < 3 {
                    self.eq_target[band] = gain.clamp(0.0, 1.5);
                }
            }
            Cmd::QueueMute { hash, on } => {
                if self.queued_n < QUEUE_MAX {
                    self.queued[self.queued_n] = (hash, on);
                    self.queued_n += 1;
                } else {
                    self.apply_mute(hash, on);
                }
            }
            Cmd::Cue(t) => {
                self.cue = t;
                self.update_cue();
            }
            Cmd::PadLoad { n, audio, bars } if n < crate::pads::PADS => {
                self.pad_pos[n] = -1.0;
                self.pad_bars[n] = bars.max(0.0);
                if let Some(old) = std::mem::replace(&mut self.pads[n], audio) {
                    self.dispose(Garbage::Audio(old));
                }
            }
            Cmd::PadLoad { .. } => {}
            Cmd::Rehearse(audio) => {
                if let Some((old, _)) = self.rehearse.take() {
                    self.dispose(Garbage::Audio(old));
                }
                self.shared.rehearse.store(if audio.is_some() { 0 } else { u32::MAX }, SeqCst);
                self.rehearse = audio.map(|a| (a, 0));
            }
            Cmd::Pad(n) if n < crate::pads::PADS && self.pads[n].is_some() => {
                if self.pad_bars[n] > 0.0 {
                    // Boucle : bascule (fondu de ~10 ms à l'entrée et à la sortie).
                    if self.pad_pos[n] >= 0.0 && !self.pad_stop[n] {
                        self.pad_stop[n] = true;
                    } else {
                        self.pad_pos[n] = 0.0;
                        self.pad_stop[n] = false;
                    }
                } else {
                    self.pad_pos[n] = 0.0;
                    self.pad_gain[n] = 1.0;
                    self.pad_stop[n] = false;
                }
            }
            Cmd::Capture { pad, bars, buf } => {
                // Part sur la prochaine mesure ; une capture en cours est abandonnée.
                if let Some((_, _, _, old)) = self.capture.take() {
                    self.dispose(Garbage::Buffer(old));
                }
                self.capture = Some((pad, self.pos.floor() + 1.0, bars.max(0.25), buf));
            }
            Cmd::Pad(_) => {}
            Cmd::PadVol(v) => self.pad_vol = v.clamp(0.0, 2.0),
            Cmd::Live { slot, key, value: Some(v), vel } => {
                // Une note de synthé tient jusqu'au relâché ; un son de batterie joue sa durée.
                let synth = matches!(v, Value::Note(_));
                let before = self.age;
                self.trigger(slot, Event { t: 0.0, dur: if synth { 64.0 } else { 0.25 }, v }, self.cur);
                let age = self.age;
                if age != before
                    && let Some(voice) = self.voices.iter_mut().find(|x| x.active && x.age == age)
                {
                    voice.velocity(vel);
                    if synth {
                        voice.held = key as i16;
                    }
                }
            }
            Cmd::Live { slot, key, value: None, .. } => {
                for v in self.voices.iter_mut().filter(|v| v.active && v.track == slot && v.held == key as i16) {
                    v.release();
                }
            }
            Cmd::MasterFx { slot, on, amt, beats } => {
                if let Some(u) = self.mfx.get_mut(slot) {
                    u.on = on;
                    u.amt = amt.clamp(0.0, 1.0);
                    u.beats = beats.clamp(1.0 / 16.0, 32.0);
                }
            }
            Cmd::CueMix { mix, vol, split } => {
                self.cue_mix = mix.clamp(0.0, 1.0);
                self.cue_vol = vol.clamp(0.0, 1.5);
                self.cue_split = split;
            }
            Cmd::External(on) => {
                self.external = on;
                if on {
                    self.playing = false; // attend le Start de la machine maître
                }
            }
            Cmd::InputDeck(d) => {
                if let Some(d) = d.filter(|d| *d < DECKS) {
                    self.clear_deck(d);
                    self.input_deck = Some(d);
                } else {
                    self.input_deck = None;
                }
            }
            Cmd::Deck { deck, op } if deck < DECKS => self.deck_op(deck, op),
            Cmd::Deck { .. } => {}
        }
        self.shared.playing.store(self.playing, SeqCst);
    }

    /// Range une action datée dans une place libre (table pleine : comptée, pas jouée).
    fn at_add(&mut self, beat: f64, what: Timed, group: u8) {
        if let Some(i) = self.at.iter().position(Option::is_none) {
            self.at[i] = Some((beat, what));
            self.at_group[i] = group;
            self.at_n += 1;
            self.at_next = self.at_next.min(beat);
        } else {
            self.shared.diag_count(Diag::AtFull);
        }
    }

    /// Joue les actions datées arrivées à échéance.
    fn run_due(&mut self) {
        let now = self.pos * 4.0;
        let mut next = f64::INFINITY;
        for i in 0..AT_MAX {
            if let Some((beat, _)) = self.at[i]
                && now < beat
            {
                next = next.min(beat);
                continue;
            }
            if let Some((beat, what)) = self.at[i]
                && now >= beat
            {
                self.at[i] = None;
                self.at_n -= 1;
                match what {
                    Timed::Deck(d, op) if d < DECKS => self.deck_op(d, op),
                    Timed::Deck(..) => {}
                    Timed::Xfade { to, bars } => self.handle(Cmd::Xfade { to, bars }),
                    Timed::Mfx { slot, on, amt, beats } => self.handle(Cmd::MasterFx { slot, on, amt, beats }),
                    Timed::Bpm(bpm) => self.handle(Cmd::Bpm { bpm, bars: 0.0 }),
                    Timed::BpmRamp { bpm, bars } => self.handle(Cmd::Bpm { bpm, bars }),
                    Timed::Eq { band, gain } => self.handle(Cmd::Eq { band, gain }),
                    Timed::Filter(x) => self.handle(Cmd::Filter(x)),
                }
            }
        }
        self.at_next = next;
    }

    fn deck_op(&mut self, d: usize, op: DeckOp) {
        match op {
            DeckOp::Vol(v) => self.vol[d] = v.clamp(0.0, 1.0),
            DeckOp::Eq(b, g) if b < 3 => self.deq[d][b] = g.clamp(0.0, 1.5),
            DeckOp::Eq(..) => {}
            DeckOp::Filter(x) => self.dfilt[d] = x.clamp(-1.0, 1.0),
            DeckOp::Assign(s) => self.assign[d] = s.min(THRU),
            DeckOp::Echo { send, fb, beats } => {
                self.echo_send[d] = send.clamp(0.0, 1.0);
                self.echo_fb[d] = fb.clamp(0.0, 0.9);
                self.echo_beats[d] = beats.clamp(0.125, 2.0);
                self.echo_cut[d] = None;
            }
            DeckOp::Fx { kind, beats, amt } => {
                self.fx_kind[d] = kind.min(2);
                self.fx_beats[d] = beats.clamp(1.0 / 32.0, 32.0);
                self.bfx_amt[d] = if kind == 0 { 0.0 } else { amt.clamp(0.0, 1.0) };
            }
            DeckOp::EchoOut => {
                self.echo_send[d] = 1.0;
                self.echo_fb[d] = 0.65;
                // Morceau qui joue : il s'arrête un demi-temps après le temps le plus proche, pour que
                // ce dernier coup parte dans l'écho (sans maître qui tourne : tout de suite).
                if self.players[d].as_ref().is_some_and(|p| p.playing) {
                    let mb = self.pos * 4.0;
                    let mut cut = mb.round() + 0.5;
                    if cut < mb + 0.25 {
                        cut += 1.0;
                    }
                    self.echo_cut[d] = Some(if self.playing { cut } else { f64::NEG_INFINITY });
                }
            }

            DeckOp::Toggle => {
                if self.players[d].as_ref().is_some_and(|p| p.playing || p.start_at.is_some()) {
                    self.deck_op(d, DeckOp::Pause);
                } else {
                    self.start_player(d);
                }
            }
            op => {
                let Some(p) = self.players[d].as_mut() else { return };
                match op {
                    DeckOp::Pause => p.pause(),
                    DeckOp::Cue { secs, play: false } => {
                        p.jump_to(secs * p.audio.sr as f64);
                        p.pause();
                    }
                    DeckOp::Cue { secs, play: true } => {
                        if p.playing {
                            p.seek_secs(secs);
                        } else {
                            p.jump_to(secs * p.audio.sr as f64);
                            self.start_player(d);
                        }
                    }
                    DeckOp::Seek(s) => p.seek_secs(s),
                    DeckOp::Jump(b) => p.jump_beats(b),
                    DeckOp::Loop(b) => p.set_loop(b),
                    DeckOp::LoopScale(k) => p.scale_loop(k),
                    DeckOp::LoopMove(b) => p.move_loop(b),
                    DeckOp::Sync(on) => {
                        p.sync = on;
                        p.offset = 0.0;
                    }
                    DeckOp::Pitch(x) => p.pitch = x.clamp(-0.5, 0.5),
                    DeckOp::Bend(x) => {
                        if p.sync && p.playing {
                            // Avec la sync, le jog décale la phase pour de bon (caler à l'oreille).
                            p.offset = (p.offset + x * 0.5).clamp(-0.5, 0.5);
                        }
                        p.nudge(x);
                    }
                    DeckOp::Scratch(s) => p.scratch(s),
                    DeckOp::Scrub(s) => {
                        if !p.playing {
                            p.scrub(s);
                        }
                    }
                    DeckOp::Grid { bpm, first_beat } => {
                        p.bpm = bpm.clamp(20.0, 400.0);
                        p.first_beat = first_beat;
                    }
                    DeckOp::Keylock(on) => p.set_keylock(on),
                    DeckOp::Transpose(s) => p.set_transpose(s),
                    DeckOp::Gain(g) => p.gain = g.clamp(0.0, 8.0),
                    DeckOp::Slip(on) => p.set_slip(on),
                    DeckOp::Spinback(beats) => p.spinback(beats.clamp(0.25, 8.0) as f64 * 60.0 / self.bpm as f64 * self.sr as f64),
                    DeckOp::Roll(b) => p.roll(b.clamp(0.0, 4.0)),
                    DeckOp::Repeat(b) => p.beat_repeat(b.clamp(0.0, 8.0)),
                    DeckOp::Freeze(on) => p.freeze(on),
                    DeckOp::Reverse(on) => p.reverse(on),
                    DeckOp::Brake(beats) => p.brake(beats.clamp(0.25, 16.0) as f64 * 60.0 / self.bpm as f64 * self.sr as f64),
                    DeckOp::Stem(k, g) if k < 4 => p.stem_gain[k] = g.clamp(0.0, 1.0),
                    _ => {}
                }
            }
        }
    }

    /// Lance un morceau. Synchronisé, il part sur le bon temps du maître ; s'il est seul
    /// à jouer, c'est le maître qui se cale sur lui (départ immédiat).
    fn start_player(&mut self, d: usize) {
        let alone = !(0..DECKS).any(|k| k != d && self.sounding(k));
        let follows = self.external || self.link;
        let Some(p) = self.players[d].as_mut() else { return };
        if p.playing {
            return;
        }
        if !p.sync {
            p.play();
            return;
        }
        if alone && !follows {
            let (bpm, tb) = (p.bpm as f32, p.beat());
            p.play();
            self.bpm = bpm;
            self.bpm_target = bpm;
            self.bpm_rate = 0.0;
            // Le maître prend la place du morceau dans la mesure.
            let frac = (tb / 4.0).rem_euclid(1.0);
            let base = self.pos.floor();
            self.seek(base + frac);
            self.playing = true;
        } else if self.playing {
            let mb = self.pos * 4.0;
            p.queue_start(mb);
        } else {
            p.play();
        }
    }

    /// Fil audio : l'instant (ns, horloge de `Shared::now_ns`) où le prochain bloc est censé être
    /// calculé. Quand la carte son demande plusieurs blocs d'un coup, ils sont calculés à la suite
    /// mais se suivent dans le temps : sans cet horodatage, la position publiée sauterait en avant.
    pub fn stamp(&mut self, ns: u64) {
        self.stamp = Some(ns);
    }

    /// Remplit un buffer stéréo entrelacé [g, d, g, d, …].
    pub fn process(&mut self, out: &mut [f32]) {
        flush_denormals();
        if !self.spill.is_empty() {
            self.flush_spill();
        }
        self.collect_samples();
        let running = self.playing && self.any_source();
        // L'instant où ce bloc est calculé : donné par le rappel de la carte son, sinon maintenant.
        let t = self.stamp.take().unwrap_or_else(|| self.shared.now_ns());
        self.shared.publish_pos(self.pos, t);
        self.shared.running.store(running, SeqCst);
        // Entrée : si les deux cartes son dérivent, on jette l'excédent (latence bornée à ~20 ms).
        if let Some(c) = self.input.as_mut() {
            let max = (self.sr as usize / 50) * 2 + out.len();
            while c.slots() > max {
                let _ = c.pop();
            }
            // Attente moyenne dans la file = remplissage moyen / débit. Relevé avant de lire ce bloc :
            // la moitié du bloc en moins donne le remplissage au milieu du bloc.
            let wait = (c.slots() as f64 - out.len() as f64 * 0.5).max(0.0) / 2.0 / self.sr as f64;
            self.in_wait = if self.in_wait < 0.0 { wait } else { self.in_wait + (wait - self.in_wait) * 0.02 };
            self.shared.in_wait_ns.store((self.in_wait * 1e9) as u64, Relaxed);
        }
        let (mut pl, mut pr, mut gmin, mut ss) = (0f32, 0f32, 1f32, 0f32);
        for fr in out.as_chunks_mut::<2>().0 {
            if running && self.at_n > 0 && self.pos * 4.0 >= self.at_next {
                self.run_due();
            }
            if running {
                self.tick();
            }
            let (l, r) = self.mix(running);
            fr[0] = l;
            fr[1] = r;
            if self.cue_out.as_ref().is_some_and(|p| p.slots() >= 2) {
                let (a, b) = self.headphones(l, r);
                if let Some(p) = self.cue_out.as_mut() {
                    let _ = p.push(a);
                    let _ = p.push(b);
                }
            }
            pl = pl.max(l.abs());
            pr = pr.max(r.abs());
            ss += l * l + r * r;
            gmin = gmin.min(self.limiter.gain());
        }
        Shared::hold_max(&self.shared.gr, 1.0 - gmin);
        Shared::hold_max(&self.shared.gr_night, 1.0 - gmin);
        // Niveau moyen (bilan) : moyenne glissante de la puissance, constante de temps ~1 s.
        let frames = out.len() / 2;
        if frames > 0 {
            let k = (frames as f32 / self.sr).min(1.0);
            let prev = f32::from_bits(self.shared.level.load(SeqCst));
            let now = prev + (ss / (2 * frames) as f32 - prev) * k;
            self.shared.level.store(now.to_bits(), SeqCst);
        }
        self.shared.voices.store(self.voices.iter().filter(|v| v.active).count() as u32, SeqCst);
        self.shared.pads_on.store(self.pads_on, SeqCst);
        Shared::hold_max(&self.shared.peak_l, pl);
        Shared::hold_max(&self.shared.peak_r, pr);
        for (i, p) in self.track_peak.iter_mut().enumerate() {
            if *p > 0.0 {
                Shared::hold_max(&self.shared.track_peak[i], *p);
                *p = 0.0;
            }
        }
        self.shared.bpm.store(self.bpm.to_bits(), SeqCst);
        self.shared.xf.store(self.xf.to_bits(), SeqCst);
        self.shared.tap_pos.store(self.pos.to_bits(), SeqCst);
        self.shared.tap_count.store(self.tap_count, SeqCst);
        for d in 0..DECKS {
            let mut f = 0;
            if let Some(p) = &self.players[d] {
                f |= F_PLAYER;
                f |= if p.playing { F_PLAYING } else { 0 };
                f |= if p.sync { F_SYNC } else { 0 };
                f |= if p.looping.is_some() { F_LOOP } else { 0 };
                f |= if p.start_at.is_some() { F_WAIT } else { 0 };
                f |= if p.keylock { F_KEYLOCK } else { 0 };
                f |= if p.slip { F_SLIP } else { 0 };
                f |= if p.stems.is_some() { F_STEMS } else { 0 };
                let g = p.stem_gain.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u32);
                self.shared.deck_stems[d].store(g[0] | g[1] << 8 | g[2] << 16 | g[3] << 24, SeqCst);
                f |= if p.rolling() { F_ROLL } else { 0 };
                f |= if p.frozen() { F_FREEZE } else { 0 };
                f |= if p.reversed() { F_REVERSE } else { 0 };
                let phase = if self.playing && p.playing { ((p.beat() - self.pos * 4.0 + 0.5).rem_euclid(1.0) - 0.5) as f32 } else { f32::NAN };
                self.shared.deck_phase[d].store(phase.to_bits(), SeqCst);
                self.shared.deck_secs[d].store(p.secs().to_bits(), SeqCst);
                self.shared.deck_bpm[d].store((p.tempo(self.bpm as f64) as f32).to_bits(), SeqCst);
                self.shared.deck_loop[d].store((p.loop_beats() as f32).to_bits(), SeqCst);
            } else {
                self.shared.deck_phase[d].store(f32::NAN.to_bits(), SeqCst);
            }
            if self.leader == Some(d) {
                f |= F_LEADER;
            }
            if self.input_deck == Some(d) {
                f |= F_INPUT;
            }
            self.shared.deck_flags[d].store(f, SeqCst);
        }
    }

    fn tick(&mut self) {
        if self.bpm_rate != 0.0 {
            self.bpm += self.bpm_rate;
            if (self.bpm_rate > 0.0 && self.bpm >= self.bpm_target) || (self.bpm_rate < 0.0 && self.bpm <= self.bpm_target) {
                self.bpm = self.bpm_target;
                self.bpm_rate = 0.0;
            }
        }
        // Le maître suit un morceau joué au pitch (tempo et phase), comme on suit un vinyle.
        if let Some(d) = self.leader
            && !self.external
            && !self.link
            && let Some(p) = self.players[d].as_deref()
            && p.playing
            && !p.sync
        {
            self.bpm = p.tempo(self.bpm as f64) as f32;
            self.bpm_target = self.bpm;
            self.bpm_rate = 0.0;
            let err = ((p.beat() - self.pos * 4.0 + 0.5).rem_euclid(1.0) - 0.5) / 4.0;
            self.pos += err * 2e-4;
        }
        let c = self.pos.floor() as i64;
        let frac = self.pos - c as f64;
        if c != self.cur {
            self.new_cycle(c);
            if self.skip_past {
                self.skip_past = false;
                self.next = self.events.partition_point(|e| e.1.t < frac - 1e-9);
            }
        }
        while self.next < self.events.len() && self.events[self.next].1.t <= frac {
            let (ti, ev) = self.events[self.next];
            self.next += 1;
            self.trigger(ti, ev, c);
        }
        let mut inc = self.bpm as f64 / 240.0 / self.sr as f64;
        if self.pll_left > 0 {
            inc *= 1.0 + self.pll;
            self.pll_left -= 1;
        }
        self.pos += inc;
    }

    fn new_cycle(&mut self, c: i64) {
        // Scènes : les mutes en attente tombent pile sur la mesure.
        for k in 0..self.queued_n {
            let (h, on) = self.queued[k];
            self.apply_mute(h, on);
        }
        self.queued_n = 0;
        for d in 0..DECKS {
            if let Some(p) = &self.pending[d]
                && c.rem_euclid(p.quant.max(1) as i64) == 0
            {
                let new = self.pending[d].take().unwrap();
                let others = (0..DECKS).any(|k| k != d && self.active(k));
                if let Some(p) = self.players[d].take() {
                    self.dispose(Garbage::Player(p));
                }
                if self.input_deck == Some(d) {
                    self.input_deck = None;
                }
                let old = self.set[d].replace(new);
                let set = self.set[d].as_ref().unwrap();
                // Le BPM du fichier ne s'impose que s'il a été modifié dans le fichier
                // (une rampe lancée à la main survit aux sauvegardes), et un deck qui
                // arrive à côté d'un autre ne change pas le tempo en cours.
                let apply = match &old {
                    Some(o) => o.bpm != set.bpm,
                    None => !others,
                };
                if !self.external && !self.link && apply {
                    self.bpm = set.bpm;
                    self.bpm_target = set.bpm;
                    self.bpm_rate = 0.0;
                }
                if let Some(old) = old {
                    self.dispose(Garbage::Set(old));
                }
                if let Some(tx) = &self.notices {
                    let _ = tx.try_send(Notice::Applied { deck: d, bar: c });
                }
            }
        }
        self.update_cue();
        self.cur = c;
        self.events.clear();
        for d in 0..DECKS {
            let Some(set) = self.set[d].as_deref() else { continue };
            for (ti, tr) in set.tracks.iter().enumerate() {
                self.scratch.clear();
                tr.query(c, &mut self.scratch);
                for ev in &self.scratch {
                    let mut ev = *ev;
                    if !(0.0..1.0).contains(&ev.t) {
                        continue;
                    }
                    if set.swing > 0.0 {
                        // Retarde les doubles-croches « faibles » (2e, 4e… de chaque temps).
                        let x = ev.t * 16.0;
                        let r = x.round();
                        if (x - r).abs() < 1e-6 && (r as i64) % 2 == 1 {
                            ev.t += set.swing as f64 / 16.0;
                        }
                    }
                    // Jamais au-delà de la place réservée : pas d'allocation sur le fil audio.
                    if self.events.len() < self.events.capacity() {
                        self.events.push((d * MAX_TRACKS + ti, ev));
                    } else {
                        self.shared.diag_count(Diag::EventsDropped);
                    }
                }
            }
        }
        self.events.sort_unstable_by(|a, b| a.1.t.total_cmp(&b.1.t));
        self.next = 0;
        // Effets de piste : quantité évaluée à chaque mesure (suit aussi les LFO lents).
        self.fx_n = 0;
        for slot in 0..SLOTS {
            let (d, ti) = (slot / MAX_TRACKS, slot % MAX_TRACKS);
            let amt = match self.set[d].as_deref().and_then(|s| s.tracks.get(ti)) {
                Some(t) => [t.params.chorus.at(c as f64).clamp(0.0, 1.0), t.params.phaser.at(c as f64).clamp(0.0, 1.0)],
                None => [0.0; 2],
            };
            self.fx_amt[slot] = amt;
            if amt[0] > 0.0 || amt[1] > 0.0 {
                self.fx_slots[self.fx_n] = slot as u8;
                self.fx_n += 1;
            }
        }
    }

    fn trigger(&mut self, slot: usize, ev: Event<Value>, c: i64) {
        let (deck, ti) = (slot / MAX_TRACKS, slot % MAX_TRACKS);
        let Some(set) = self.set[deck].as_deref() else { return };
        // Piste coupée mais pré-écoutée : elle joue quand même, au casque seulement.
        let cue_only = !set.audible(ti);
        if cue_only && !(self.cue_slot[slot] && self.cue_out.is_some()) {
            return;
        }
        let tr = &set.tracks[ti];
        let p = &tr.params;
        let at = c as f64 + ev.t;
        let secs_per_cycle = 240.0 / self.bpm;
        let vp = VoiceParams {
            gain: p.gain.at(at),
            pan: p.pan.at(at),
            lpf: p.lpf.at(at),
            res: p.res.at(at),
            hpf: p.hpf.at(at),
            att: p.att.at(at),
            dec: p.dec.at(at),
            sus: p.sus.at(at),
            rel: p.rel.at(at),
            env: p.env.at(at),
            gate: ev.dur as f32 * secs_per_cycle * p.legato.at(at),
            speed: p.speed.at(at),
            delay: p.delay.at(at),
            verb: p.verb.at(at),
            detune: p.detune.at(at),
            ratio: p.ratio.at(at),
            index: p.index.at(at),
            dist: p.dist.at(at),
            fit: p.fit.at(at).max(0.0) * secs_per_cycle,
            stretch: p.stretch.at(at).max(0.0) * secs_per_cycle,
            cut: p.cut.at(at),
            begin: p.begin.at(at),
            end: p.end.at(at),
            crush: p.crush.at(at),
            coarse: p.coarse.at(at),
        };
        let mut vp = vp;
        let (kind, freq, sample) = match ev.v {
            Value::Slice { sample, slice, of } => match set.bank.list.get(sample as usize) {
                Some(s) => {
                    vp.begin = slice as f32 / of as f32;
                    vp.end = (slice + 1) as f32 / of as f32;
                    (Kind::Sample, 0.0, Some(s.clone()))
                }
                None => return,
            },
            Value::Drum(d) => (Kind::Drum(d), 0.0, None),
            Value::Sample(i) => match set.bank.list.get(i as usize) {
                Some(s) => (Kind::Sample, 0.0, Some(s.clone())),
                None => return,
            },
            Value::Note(n) => {
                let TrackKind::Synth(w) = tr.kind else { return };
                let m = n + 12.0 * p.oct.at(at).round() + p.trans.at(at);
                (Kind::Synth(w), midi_to_hz(m), None)
            }
        };
        // Sidechain : chaque piste qui « duck » sur celle-ci baisse de volume.
        for (j, t2) in set.tracks.iter().enumerate().take(if cue_only { 0 } else { MAX_TRACKS }) {
            if let Some((src, amt)) = t2.duck
                && src == ti
            {
                let k = deck * MAX_TRACKS + j;
                self.duck_tgt[k] = self.duck_tgt[k].max(amt);
            }
        }
        if !cue_only {
            self.shared.track_hits[slot].fetch_add(1, SeqCst);
        }
        // Groupe de coupure : la nouvelle note éteint (en douceur) celles du même groupe.
        let cut = if cue_only { 0 } else { vp.cut.round() as i32 };
        if cut != 0 {
            for v in self.voices.iter_mut().filter(|v| v.active && v.cut == cut) {
                v.kill();
            }
        }
        // Presque plus de voix libres : on éteint la plus ancienne en douceur dès maintenant,
        // pour ne jamais avoir à en couper une net (clic).
        let active = self.voices.iter().filter(|v| v.active).count();
        if active >= MAX_VOICES - 8
            && let Some(old) = self.voices.iter_mut().filter(|v| v.active && !v.is_killing()).min_by_key(|v| v.age)
        {
            old.kill();
        }
        let idx = match self.voices.iter().position(|v| !v.active) {
            Some(i) => i,
            None => (0..self.voices.len()).min_by_key(|&i| self.voices[i].age).unwrap_or(0),
        };
        self.age += 1;
        // La voix réutilisée lâche son ancien sample : pas sur le fil audio s'il était le dernier.
        let old = self.voices[idx].force_take_sample();
        if let Some(s) = old {
            self.retire(s);
        }
        self.voices[idx].start(kind, sample, slot, self.age, freq, vp);
        self.voices[idx].cue_only = cue_only;
    }

    fn mix(&mut self, running: bool) -> (f32, f32) {
        for j in 0..SLOTS {
            self.duck_tgt[j] *= self.duck_rel;
            self.duck_cur[j] += (self.duck_tgt[j] - self.duck_cur[j]) * self.duck_att;
        }
        for d in 0..DECKS {
            if let Some(set) = self.set[d].as_deref() {
                for (j, t) in set.tracks.iter().enumerate().take(MAX_TRACKS) {
                    let k = d * MAX_TRACKS + j;
                    self.fader[k] += (t.fader - self.fader[k]) * 0.002; // ~10 ms : pas de zip
                }
            }
        }
        // Crossfader : fondu linéaire programmé, sinon suit le bouton en ~10 ms.
        if self.xf_rate != 0.0 {
            self.xf += self.xf_rate;
            if (self.xf_rate > 0.0 && self.xf >= self.xf_goal) || (self.xf_rate < 0.0 && self.xf <= self.xf_goal) {
                self.xf = self.xf_goal;
                self.xf_rate = 0.0;
            }
        } else {
            self.xf += (self.xf_goal - self.xf) * 0.002;
        }
        // Courbe à puissance constante (pas de creux au centre). Si un seul côté a
        // quelque chose, il joue toujours à fond.
        let mut side = [false; 2];
        for d in 0..DECKS {
            if self.active(d) && self.assign[d] < THRU {
                side[self.assign[d] as usize] = true;
            }
        }
        let xg = if side[0] && side[1] {
            let a = self.xf * std::f32::consts::FRAC_PI_2;
            [a.cos(), a.sin()]
        } else {
            [1.0, 1.0]
        };
        // Gain de sortie de chaque tranche : volume × crossfader.
        let mut g = [0f32; DECKS];
        for d in 0..DECKS {
            self.vol_cur[d] += (self.vol[d] - self.vol_cur[d]) * 0.002;
            g[d] = self.vol_cur[d] * if self.assign[d] < THRU { xg[self.assign[d] as usize] } else { 1.0 };
        }
        let (mut ds, mut vs) = (0.0, 0.0);
        let (mut cl, mut cr) = (0.0, 0.0);
        self.dbus = [(0.0, 0.0); DECKS];
        for v in self.voices.iter_mut() {
            if !v.active {
                continue;
            }
            let raw = v.render() * (1.0 - self.duck_cur[v.track]);
            // Casque : avant fader et crossfader, comme sur une table de mixage DJ.
            if self.cue_slot[v.track] {
                cl += raw * v.pan_l;
                cr += raw * v.pan_r;
            }
            if v.cue_only {
                continue;
            }
            let d = v.track / MAX_TRACKS;
            let s = raw * self.fader[v.track];
            let tp = &mut self.track_peak[v.track];
            *tp = tp.max((s * g[d]).abs());
            let fx = self.fx_amt[v.track];
            if fx[0] > 0.0 || fx[1] > 0.0 {
                let b = &mut self.bus[v.track];
                b.0 += s * v.pan_l;
                b.1 += s * v.pan_r;
            } else {
                self.dbus[d].0 += s * v.pan_l;
                self.dbus[d].1 += s * v.pan_r;
            }
            ds += s * g[d] * v.delay;
            vs += s * g[d] * v.verb;
        }
        for k in 0..self.fx_n {
            let slot = self.fx_slots[k] as usize;
            let (mut bl, mut br) = std::mem::take(&mut self.bus[slot]);
            let [ch, ph] = self.fx_amt[slot];
            if ch > 0.0 {
                (bl, br) = self.chorus[slot].process(bl, br, ch, self.sr);
            }
            if ph > 0.0 {
                (bl, br) = self.phaser[slot].process(bl, br, ph, self.sr);
            }
            let d = slot / MAX_TRACKS;
            self.dbus[d].0 += bl;
            self.dbus[d].1 += br;
        }
        // Morceaux.
        let mb = running.then_some(self.pos * 4.0);
        for d in 0..DECKS {
            if let Some(p) = self.players[d].as_mut() {
                // Echo out : arrêt sur le temps prévu, l'écho continue seul.
                if let Some(at) = self.echo_cut[d]
                    && mb.is_none_or(|b| b >= at)
                {
                    p.pause();
                    self.echo_cut[d] = None;
                    self.echo_send[d] = 0.0;
                }
                let (a, b) = p.render(self.bpm as f64, mb, self.sr as f64);
                self.dbus[d].0 += a;
                self.dbus[d].1 += b;
            }
        }
        // Entrée audio, et son écoute décimée pour l'analyse du tempo (`follow`).
        if let Some(c) = self.input.as_mut() {
            let a = c.pop().unwrap_or(0.0);
            let b = c.pop().unwrap_or(0.0);
            if let Some(d) = self.input_deck {
                self.dbus[d].0 += a;
                self.dbus[d].1 += b;
            }
            if let Some(t) = self.tap.as_mut() {
                self.tap_acc += (a + b) * 0.5;
                self.tap_n += 1;
                if self.tap_n == TAP_DECIM {
                    let _ = t.push(self.tap_acc / TAP_DECIM as f32);
                    self.tap_acc = 0.0;
                    self.tap_n = 0;
                    self.tap_count += 1;
                }
            }
        }
        // Tranches de console : filtre → EQ → (casque) → volume × crossfader.
        let (mut l, mut r) = (0.0, 0.0);
        // Sortie de chaque tranche après le fader (ce qu'on envoie dans son écho).
        let mut post = [(0.0f32, 0.0f32); DECKS];
        #[allow(clippy::needless_range_loop)] // d indexe plusieurs tableaux de la console
        for d in 0..DECKS {
            let (mut x, mut y) = self.dbus[d];
            // Tranche muette depuis 0,5 s (deck vide, morceau en pause) : on ne la calcule plus, et ses
            // filtres repartent de zéro. Sinon leurs queues finissent en nombres dénormalisés (CPU).
            if x == 0.0 && y == 0.0 {
                if !self.active(d) {
                    continue;
                }
                self.quiet[d] = self.quiet[d].saturating_add(1);
                if self.quiet[d] as f32 > self.sr * 0.5 {
                    if self.quiet[d] as f32 <= self.sr * 0.5 + 1.0 {
                        self.dsvf[d] = Default::default();
                        self.diso[d] = Default::default();
                    }
                    self.dfilt_cur[d] = self.dfilt[d];
                    self.deq_cur[d] = self.deq[d];
                    continue;
                }
            } else {
                self.quiet[d] = 0;
            }
            x += ANTI_DENORMAL;
            y += ANTI_DENORMAL;
            self.dfilt_cur[d] += (self.dfilt[d] - self.dfilt_cur[d]) * 0.0008;
            if self.dfilt_cur[d].abs() > 0.002 {
                dj_filter(&mut self.dsvf[d], self.dfilt_cur[d], self.sr, &mut x, &mut y);
            }
            for b in 0..3 {
                self.deq_cur[d][b] += (self.deq[d][b] - self.deq_cur[d][b]) * 0.004;
            }
            x = self.diso[d][0].process(x, self.deq_cur[d], self.sr);
            y = self.diso[d][1].process(y, self.deq_cur[d], self.sr);
            // Effet rythmique (calé sur les temps du maître), dosage lissé.
            self.fx_cur[d] += (self.bfx_amt[d] - self.fx_cur[d]) * 0.002;
            if self.fx_cur[d] > 1e-3 {
                let ph = ((self.pos * 4.0) as f32 / self.fx_beats[d]).rem_euclid(1.0);
                match self.fx_kind[d] {
                    1 => {
                        // Gate : la 2e moitié de chaque pas coupée ; 2 ms d'attaque et de relâche.
                        let target = if ph < 0.5 { 1.0 } else { 1.0 - self.fx_cur[d] };
                        self.gate_g[d] += (target - self.gate_g[d]) * 0.01;
                        x *= self.gate_g[d];
                        y *= self.gate_g[d];
                    }
                    _ => {
                        // Flanger : le retard balaie de 0,5 à 5 ms sur la période.
                        let ms = 0.5 + 4.5 * (0.5 - 0.5 * (std::f32::consts::TAU * ph).cos());
                        (x, y) = self.flanger[d].process(x, y, ms * 0.001 * self.sr, self.fx_cur[d]);
                    }
                }
            } else {
                self.gate_g[d] = 1.0;
            }
            if self.set[d].is_none() {
                // Morceau ou entrée : casque après l'EQ, avant le volume.
                if self.cue == CueTarget::Deck(d) {
                    cl += x;
                    cr += y;
                }
                let tp = &mut self.track_peak[d * MAX_TRACKS];
                *tp = tp.max((x.abs().max(y.abs())) * g[d]);
            }
            post[d] = (x * g[d], y * g[d]);
            l += x * g[d];
            r += y * g[d];
        }
        // Écho des tranches : après le fader, donc la traîne continue quand on baisse le volume
        // ou que le morceau s'arrête. Calculé tant qu'il reste de la traîne (10 s).
        #[allow(clippy::needless_range_loop)] // d indexe les tableaux de l'écho
        for d in 0..DECKS {
            self.echo_cur[d] += (self.echo_send[d] - self.echo_cur[d]) * 0.002;
            if self.echo_cur[d] > 1e-4 {
                self.echo_tail[d] = (self.sr * 10.0) as u32;
            } else if self.echo_tail[d] == 0 {
                continue;
            } else {
                self.echo_tail[d] -= 1;
            }
            let s = self.echo_cur[d];
            let time = self.echo_beats[d] * 60.0 / self.bpm * self.sr;
            let (el, er) = self.echo[d].process(post[d].0 * s, post[d].1 * s, time, self.echo_fb[d]);
            l += el;
            r += er;
        }
        self.cue_lr = (cl, cr);
        let (dt, fb, master) = match self.main_set() {
            Some(s) => (s.delay_time, s.delay_fb, s.master),
            None => (0.75, 0.4, 1.0),
        };
        let (dl, dr) = self.delay.process(ds, dt * 60.0 / self.bpm * self.sr, fb);
        let (rl, rr) = self.reverb.process(vs);
        l += dl + rl;
        r += dr + rr;

        l += ANTI_DENORMAL;
        r += ANTI_DENORMAL;
        // Filtre DJ, lissé pour éviter les « zips » quand on tourne le bouton.
        self.filt += (self.filt_target - self.filt) * 0.0008;
        if self.filt.abs() > 0.002 {
            dj_filter(&mut self.dj, self.filt, self.sr, &mut l, &mut r);
        }
        // Isolateur : gains lissés (~5 ms) pour que les kills ne claquent pas.
        for b in 0..3 {
            self.eq[b] += (self.eq_target[b] - self.eq[b]) * 0.004;
        }
        // Toujours actif (somme plate en amplitude) : aucun saut de phase quand on coupe une bande.
        l = self.iso[0].process(l, self.eq, self.sr);
        r = self.iso[1].process(r, self.eq, self.sr);
        (l, r) = self.master_fx(l, r);
        // Sampler : enregistre le master avant les pads (un pad ne se réenregistre pas lui-même).
        if let Some((_, start, bars, buf)) = &mut self.capture
            && self.playing
            && self.pos >= *start
        {
            if self.pos < *start + *bars as f64 && buf.len() + 2 <= buf.capacity() {
                buf.push(l); // sans allocation : la place est réservée
                buf.push(r);
            } else if let Some((pad, _, bars, buf)) = self.capture.take() {
                // Fini : le tampon part vers la console (ou, si le canal est plein, vers la poubelle).
                let n = Notice::Captured { pad, bars, buf, sr: self.sr };
                let back = match &self.notices {
                    Some(tx) => tx.try_send(n).err().map(|e| match e {
                        std::sync::mpsc::TrySendError::Full(n) | std::sync::mpsc::TrySendError::Disconnected(n) => n,
                    }),
                    None => Some(n),
                };
                if let Some(Notice::Captured { buf, .. }) = back {
                    self.dispose(Garbage::Buffer(buf));
                }
            }
        }
        // Pads : par-dessus tout, après les filtres du master.
        let mut pads_on = 0u32;
        for n in 0..crate::pads::PADS {
            if self.pad_pos[n] < 0.0 {
                continue;
            }
            let Some(a) = self.pads[n].as_deref() else { continue };
            let frames = a.data.len() / 2;
            if frames < 2 {
                self.pad_pos[n] = -1.0;
                continue;
            }
            let bars = self.pad_bars[n] as f64;
            let p = if bars > 0.0 {
                // Boucle : sa place suit la position du maître (pas de dérive, suit le tempo).
                if !self.playing {
                    self.pad_pos[n] = -1.0;
                    continue;
                }
                let target = if self.pad_stop[n] { 0.0 } else { 1.0 };
                self.pad_gain[n] += (target - self.pad_gain[n]) * 0.003;
                if self.pad_stop[n] && self.pad_gain[n] < 1e-3 {
                    self.pad_pos[n] = -1.0;
                    self.pad_gain[n] = 0.0;
                    continue;
                }
                (self.pos / bars).rem_euclid(1.0) * frames as f64
            } else {
                self.pad_pos[n]
            };
            let i = p as usize;
            if bars <= 0.0 && i + 1 >= frames {
                self.pad_pos[n] = -1.0;
                continue;
            }
            let (i, j) = (i.min(frames - 1), (i + 1) % frames);
            let fr = (p - p.floor()) as f32;
            let g = self.pad_vol * self.pad_gain[n];
            l += (a.data[i * 2] + (a.data[j * 2] - a.data[i * 2]) * fr) * g;
            r += (a.data[i * 2 + 1] + (a.data[j * 2 + 1] - a.data[i * 2 + 1]) * fr) * g;
            if bars <= 0.0 {
                self.pad_pos[n] += a.sr as f64 / self.sr as f64;
            }
            pads_on |= 1 << n;
        }
        self.pads_on = pads_on;
        // 0.7 : marge de mixage ; le limiteur tient les crêtes, la saturation douce
        // n'est plus qu'un filet de sécurité.
        let g = master * 0.7;
        let (l, r) = (self.dc[0].process(l * g), self.dc[1].process(r * g));
        let (l, r) = self.limiter.process(l, r);
        (soft_clip(l), soft_clip(r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::SampleBank;

    fn engine(src: &str) -> (Engine, Arc<Shared>) {
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        let set = crate::lang::parse(src, Arc::new(SampleBank::default())).unwrap();
        e.handle(Cmd::Load { deck: 0, set: Box::new(set) });
        (e, shared)
    }

    fn run(e: &mut Engine, secs: f32) {
        let mut buf = vec![0f32; 1024];
        for _ in 0..(secs * 48000.0 / 512.0) as usize {
            e.process(&mut buf);
        }
    }

    #[test]
    fn position_et_declenchements() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 2.0); // 120 bpm : 1 mesure = 2 s
        let p = sh.pos_snapshot().0;
        assert!((p - 1.0).abs() < 0.02, "position {p}");
        assert_eq!(sh.track_hits[0].load(SeqCst), 4);
    }

    #[test]
    fn saut_sans_rejouer_le_passe() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        e.handle(Cmd::Seek(3.6)); // après le 3e temps de la mesure 4
        run(&mut e, 0.5);
        assert_eq!(sh.track_hits[0].load(SeqCst), 1, "seul le 4e temps doit sonner");
    }

    #[test]
    fn groupe_de_coupure() {
        let _cpu = crate::heavy_test();
        // L'open hat (oh, long) est coupé par le closed hat suivant du même groupe.
        let (mut e, _) = engine("bpm 120\noh \"oh ~\" cut 1\nhh \"~ hh\" cut 1");
        run(&mut e, 1.05); // juste après le hh (à 1 s)
        let alive: Vec<usize> = e.voices.iter().filter(|v| v.active).map(|v| v.track).collect();
        assert_eq!(alive, vec![1], "seul le hh doit sonner");
    }

    #[test]
    fn jamais_a_court_de_voix() {
        let _cpu = crate::heavy_test();
        // 96 notes longues par mesure : bien plus que 64 voix, sans jamais couper net.
        let (mut e, sh) = engine("bpm 120\npad sine \"c3*96\" rel 3 sus 1");
        run(&mut e, 2.0);
        assert!(e.voices.iter().filter(|v| v.active).count() <= MAX_VOICES);
        assert!(sh.track_hits[0].load(SeqCst) >= 90);
    }

    #[test]
    fn nudge_decale_sans_changer_le_tempo() {
        let _cpu = crate::heavy_test();
        let (mut a, _) = engine("bpm 120\nkick \"bd*4\"");
        let (mut b, _) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut a, 0.5);
        run(&mut b, 0.5);
        b.handle(Cmd::Nudge(0.01)); // 20 ms en avance à 120 bpm
        run(&mut a, 2.0);
        run(&mut b, 2.0);
        assert!((b.pos - a.pos - 0.01).abs() < 1e-4, "écart {}", b.pos - a.pos);
        assert_eq!(a.bpm, b.bpm);
    }

    #[test]
    fn fader_coupe_la_piste() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"\nhats \"hh*8\"");
        e.handle(Cmd::Fader { hash: crate::lang::name_hash("kick"), gain: 0.0 });
        run(&mut e, 0.1);
        sh.take_track_peak(0);
        sh.take_track_peak(1);
        run(&mut e, 1.0);
        assert!(sh.take_track_peak(0) < 1e-4, "kick muet");
        assert!(sh.take_track_peak(1) > 0.01, "hats intacts");
    }

    fn load(e: &mut Engine, deck: usize, src: &str) {
        let set = crate::lang::parse(src, Arc::new(SampleBank::default())).unwrap();
        e.handle(Cmd::Load { deck, set: Box::new(set) });
    }

    #[test]
    fn deck_b_entre_sur_la_mesure_sans_changer_le_tempo() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 0.7); // au milieu de la mesure 1
        load(&mut e, 1, "bpm 140\nhats \"hh*4\"");
        run(&mut e, 1.0); // fin de la mesure 1 (2 s)
        assert_eq!(sh.track_hits[MAX_TRACKS].load(SeqCst), 0, "B attend la mesure suivante");
        run(&mut e, 1.0);
        assert!(sh.track_hits[MAX_TRACKS].load(SeqCst) >= 1, "B joue");
        assert_eq!(e.bpm, 120.0, "le tempo de B ne s'impose pas");
    }

    #[test]
    fn crossfader_automatique() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        load(&mut e, 1, "hats \"hh*8\"");
        run(&mut e, 2.1);
        e.handle(Cmd::Xfade { to: 1.0, bars: 2.0 });
        run(&mut e, 2.0);
        assert!((sh.xf() - 0.5).abs() < 0.03, "à mi-chemin : {}", sh.xf());
        run(&mut e, 2.2);
        assert_eq!(sh.xf(), 1.0);
        sh.take_track_peak(0);
        run(&mut e, 1.0);
        assert!(sh.take_track_peak(0) < 1e-4, "A coupé");
        assert!(sh.take_track_peak(MAX_TRACKS) > 0.01, "B audible");
    }

    #[test]
    fn deck_seul_jamais_coupe_par_le_crossfader() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        e.handle(Cmd::Xfade { to: 1.0, bars: 0.0 });
        run(&mut e, 1.0);
        assert!(sh.take_track_peak(0) > 0.1);
    }

    #[test]
    fn rack_du_master_traines_et_balayage() {
        let _cpu = crate::heavy_test();
        // Énergie de la sortie juste après avoir coupé la piste, avec l'effet `slot` (ou aucun).
        let after_cut = |slot: Option<usize>| {
            let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
            if let Some(s) = slot {
                e.handle(Cmd::MasterFx { slot: s, on: true, amt: 1.0, beats: MFX[s].1 });
            }
            run(&mut e, 2.0);
            e.handle(Cmd::Fader { hash: crate::lang::name_hash("kick"), gain: 0.0 });
            run(&mut e, 0.05);
            let mut buf = vec![0f32; 1024];
            let mut energy = 0f64;
            for _ in 0..(0.4 * 48000.0 / 512.0) as usize {
                e.process(&mut buf);
                for x in &buf {
                    assert!(x.is_finite() && x.abs() < 2.0, "son stable");
                    energy += (*x as f64).powi(2);
                }
            }
            energy
        };
        let dry = after_cut(None);
        assert!(after_cut(Some(0)) > dry * 10.0 + 1e-3, "la traîne de l'écho continue");
        assert!(after_cut(Some(1)) > dry * 10.0 + 1e-4, "la traîne de la reverb continue");
        // Phaser, flanger et filtre : le son change, sans exploser.
        for (s, (name, beats)) in MFX.iter().enumerate().skip(2) {
            let (mut a, _) = engine("bpm 120\nkick \"bd*4\"\nhats \"hh*8\"");
            let (mut b, _) = engine("bpm 120\nkick \"bd*4\"\nhats \"hh*8\"");
            b.handle(Cmd::MasterFx { slot: s, on: true, amt: 1.0, beats: *beats });
            let (mut ba, mut bb) = (vec![0f32; 1024], vec![0f32; 1024]);
            let mut diff = 0f64;
            for _ in 0..(3.0 * 48000.0 / 512.0) as usize {
                a.process(&mut ba);
                b.process(&mut bb);
                for (x, y) in ba.iter().zip(&bb) {
                    assert!(y.is_finite() && y.abs() < 2.0, "{name} stable");
                    diff += ((x - y) as f64).powi(2);
                }
            }
            assert!(diff > 1e-2, "{name} change le son ({diff})");
        }
    }

    /// Énergie (mid, side) d'un rendu de `secs` secondes.
    fn mid_side(src: &str, secs: f32) -> (f64, f64) {
        let (mut e, _) = engine(src);
        let mut buf = vec![0f32; 1024];
        let (mut m, mut sd) = (0f64, 0f64);
        for _ in 0..(secs * 48000.0 / 512.0) as usize {
            e.process(&mut buf);
            for fr in buf.chunks(2) {
                assert!(fr[0].is_finite() && fr[0].abs() < 2.0, "son stable");
                m += ((fr[0] + fr[1]) as f64 / 2.0).powi(2);
                sd += ((fr[0] - fr[1]) as f64 / 2.0).powi(2);
            }
        }
        (m, sd)
    }

    #[test]
    fn chorus_et_phaser() {
        let _cpu = crate::heavy_test();
        let pad = "bpm 120\npad saw \"c3'min7\" sus 1 rel 0.2";
        let (m0, s0) = mid_side(pad, 2.0);
        assert!(m0 > 1.0 && s0 < 1e-6, "sans effet : son centré");
        let (m1, s1) = mid_side(&format!("{pad} chorus 1"), 2.0);
        assert!(s1 > m1 * 0.02, "le chorus élargit : side {s1} / mid {m1}");
        let (m2, s2) = mid_side(&format!("{pad} phaser 1"), 2.0);
        assert!((m2 - m0).abs() > m0 * 0.02 || s2 > 1e-3, "le phaser change le son");
        let (m3, s3) = mid_side(&format!("{pad} chorus 0"), 2.0);
        assert!((m3 - m0).abs() < 1e-9 && s3 == s0, "chorus 0 = pas d'effet");
    }

    #[test]
    fn nouveaux_sons_de_batterie() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nk \"808 rd cl ~\"");
        let mut buf = vec![0f32; 1024];
        let mut peaks = [0f32; 3];
        for blk in 0..(2.0 * 48000.0 / 512.0) as usize {
            e.process(&mut buf);
            let t = blk as f32 * 512.0 / 48000.0;
            let i = ((t / 0.5) as usize).min(2);
            peaks[i] = peaks[i].max(buf.iter().fold(0f32, |a, x| a.max(x.abs())));
        }
        assert_eq!(sh.track_hits[0].load(SeqCst), 3);
        assert!(peaks.iter().all(|p| *p > 0.05), "les trois sons s'entendent : {peaks:?}");
    }

    #[test]
    fn scene_a_la_mesure_suivante() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"\nhats \"hh*4\"");
        run(&mut e, 0.5);
        e.handle(Cmd::QueueMute { hash: crate::lang::name_hash("hats"), on: true });
        let before = sh.track_hits[1].load(SeqCst);
        run(&mut e, 1.45); // reste de la mesure 1
        assert_eq!(sh.track_hits[1].load(SeqCst), before + 3, "la mesure en cours finit normalement");
        run(&mut e, 2.0);
        assert_eq!(sh.track_hits[1].load(SeqCst), before + 3, "coupé dès la mesure 2");
        assert!(sh.track_hits[0].load(SeqCst) >= 8, "le kick continue");
    }

    /// Rend `secs` secondes ; renvoie l'énergie de la sortie principale et du casque.
    fn with_cue(e: &mut Engine, secs: f32) -> (f64, f64) {
        let (prod, mut cons) = rtrb::RingBuffer::<f32>::new(1 << 20);
        e.set_cue_output(prod);
        let mut buf = vec![0f32; 1024];
        let mut main = 0f64;
        for _ in 0..(secs * 48000.0 / 512.0) as usize {
            e.process(&mut buf);
            main += buf.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        }
        let mut cue = 0f64;
        while let Ok(x) = cons.pop() {
            cue += (x as f64).powi(2);
        }
        (main, cue)
    }

    #[test]
    fn repetition_dans_le_casque() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"~\"");
        assert_eq!(sh.rehearse.load(SeqCst), u32::MAX);
        // Une seconde de son : il passe dans le casque seulement, puis le casque retrouve la pré-écoute.
        let a = crate::media::Audio { data: vec![0.3; 2 * 48000], sr: 48000.0 };
        e.handle(Cmd::Rehearse(Some(Arc::new(a))));
        assert_eq!(sh.rehearse.load(SeqCst), 0);
        let (main, cue) = with_cue(&mut e, 0.5);
        assert!(main < 1e-3, "la salle n'entend rien ({main})");
        assert!(cue > 10.0, "la répétition dans le casque ({cue})");
        assert!((400..=600).contains(&sh.rehearse.load(SeqCst)), "à mi-chemin : {}", sh.rehearse.load(SeqCst));
        let _ = with_cue(&mut e, 0.6);
        assert_eq!(sh.rehearse.load(SeqCst), u32::MAX, "finie");
        let (_, cue) = with_cue(&mut e, 0.5);
        assert!(cue < 1e-3, "plus rien après ({cue})");
        // Arrêtée avant la fin.
        e.handle(Cmd::Rehearse(Some(Arc::new(crate::media::Audio { data: vec![0.3; 2 * 48000], sr: 48000.0 }))));
        e.handle(Cmd::Rehearse(None));
        assert_eq!(sh.rehearse.load(SeqCst), u32::MAX);
        let (_, cue) = with_cue(&mut e, 0.3);
        assert!(cue < 1e-3, "arrêtée ({cue})");
    }

    #[test]
    fn pre_ecoute_du_deck_b() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"~\"");
        load(&mut e, 1, "hats \"hh*8\"");
        e.handle(Cmd::Xfade { to: 0.0, bars: 0.0 });
        e.handle(Cmd::Cue(CueTarget::Deck(1)));
        let (main, cue) = with_cue(&mut e, 4.0);
        assert!(main < 1e-3, "crossfader sur A : B absent de la sortie ({main})");
        assert!(cue > 1.0, "B dans le casque ({cue})");
    }

    #[test]
    fn dosage_et_split_du_casque() {
        let _cpu = crate::heavy_test();
        // A (dans la salle) : kick ; B (au casque seulement, crossfader sur A) : charleston.
        let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
        load(&mut e, 1, "hats \"hh*8\"");
        e.handle(Cmd::Xfade { to: 0.0, bars: 0.0 });
        e.handle(Cmd::Cue(CueTarget::Deck(1)));
        // Casque : (gauche, droite) sur 2 s, après 0,5 s pour que les réglages se posent.
        let ears = |e: &mut Engine| {
            let (prod, mut cons) = rtrb::RingBuffer::<f32>::new(1 << 20);
            e.set_cue_output(prod);
            run(e, 0.5);
            while cons.pop().is_ok() {}
            run(e, 2.0);
            let (mut l, mut r) = (0f64, 0f64);
            while let (Ok(a), Ok(b)) = (cons.pop(), cons.pop()) {
                l += (a as f64).powi(2);
                r += (b as f64).powi(2);
            }
            (l, r)
        };
        let (cue_l, _) = ears(&mut e);
        e.handle(Cmd::CueMix { mix: 1.0, vol: 1.0, split: false });
        let (master_l, _) = ears(&mut e);
        e.handle(Cmd::CueMix { mix: 0.0, vol: 0.0, split: false });
        let (muted, _) = ears(&mut e);
        e.handle(Cmd::CueMix { mix: 0.0, vol: 1.0, split: true });
        let (split_l, split_r) = ears(&mut e);
        assert!(cue_l > 1.0 && master_l > 1.0, "{cue_l} {master_l}");
        assert!(muted < 1e-6, "volume 0 : {muted}");
        // Split : deux signaux différents de chaque côté (charleston à gauche, kick à droite).
        assert!(split_l > 0.1 && split_r > 0.1);
        assert!((split_l / split_r - cue_l / master_l).abs() < (cue_l / master_l) * 0.6, "{split_l} {split_r}");
    }

    #[test]
    fn piste_coupee_ecoutee_au_casque() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nbass saw \"c2*4\" duck kick 1\nkick \"bd*4\"");
        e.handle(Cmd::Mute { hash: crate::lang::name_hash("kick"), on: true });
        e.handle(Cmd::Cue(CueTarget::Track(crate::lang::name_hash("kick"))));
        let (main, cue) = with_cue(&mut e, 2.0);
        assert!(cue > 1.0, "le kick coupé s'entend au casque");
        assert_eq!(sh.track_hits[1].load(SeqCst), 0, "mais pas dans la salle");
        assert!(main > 1.0, "la basse joue…");
        assert!(e.duck_tgt[0] < 1e-6 && e.duck_cur[0] < 0.01, "…sans être tassée par un kick qu'on n'entend pas");
    }

    #[test]
    fn mesures_de_sante() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\" gain 4 dist 0.5");
        run(&mut e, 1.0);
        assert!(sh.take_limiter_db() > 1.0, "le limiteur travaille sur un set trop fort");
        assert!(sh.voices.load(SeqCst) >= 1);
        let (mut e, sh) = engine("bpm 120\nmaster 0.3\nhats \"hh*4\" gain 0.3");
        run(&mut e, 1.0);
        assert!(sh.take_limiter_db() < 0.05, "transparent quand le niveau est raisonnable");
    }

    #[test]
    fn correction_de_phase() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 1.0);
        // L'horloge maître est 10 ms en avance : rattrapé en douceur.
        let _ = sh;
        let target = e.pos + 0.005;
        e.handle(Cmd::Phase { pos: target, at: Instant::now() });
        run(&mut e, 1.0);
        let expected = target + (1.0f64 * 48000.0 / 512.0).floor() * 512.0 / 48000.0 * 0.5;
        assert!((e.pos - expected).abs() < 0.001, "écart {}", e.pos - expected);
    }

    /// Morceau de test : un clic grave par temps à `bpm`, premier temps à `first` s.
    fn clicks(bpm: f64, first: f64, secs: f64) -> Box<Player> {
        let sr = 44100.0;
        let n = (secs * sr) as usize;
        let mut data = vec![0f32; n * 2];
        let mut t = first;
        while t < secs {
            let i = (t * sr) as usize;
            for k in 0..400.min(n - i) {
                let x = (k as f32 * 0.01).sin() * (1.0 - k as f32 / 400.0);
                data[(i + k) * 2] = x;
                data[(i + k) * 2 + 1] = x;
            }
            t += 60.0 / bpm;
        }
        let audio = Arc::new(crate::media::Audio { data, sr: sr as f32 });
        Box::new(Player::new(audio, bpm, first, first))
    }

    fn energy(e: &mut Engine, secs: f32) -> f64 {
        let mut buf = vec![0f32; 1024];
        let mut s = 0f64;
        for _ in 0..(secs * 48000.0 / 512.0) as usize {
            e.process(&mut buf);
            s += buf.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        }
        s
    }

    #[test]
    fn morceau_synchronise_avec_le_set() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 128\nkick \"bd*4\"");
        e.handle(Cmd::LoadPlayer { deck: 1, player: clicks(124.0, 0.25, 60.0) });
        assert_eq!(e.bpm, 128.0, "le set garde son tempo");
        run(&mut e, 0.7);
        e.handle(Cmd::Deck { deck: 1, op: DeckOp::Toggle });
        assert!(e.players[1].as_ref().unwrap().start_at.is_some(), "attend le bon temps");
        run(&mut e, 6.0);
        let p = e.players[1].as_ref().unwrap();
        assert!(p.playing);
        let err = ((e.pos * 4.0 - p.beat()) + 0.5).rem_euclid(1.0) - 0.5;
        assert!(err.abs() < 0.01, "en phase avec le set : {err}");
        // Même place dans la mesure : le « 1 » du morceau tombe sur le « 1 » du set.
        assert!(((e.pos * 4.0 - p.beat()).rem_euclid(4.0) - 0.0).abs() < 0.02 || ((e.pos * 4.0 - p.beat()).rem_euclid(4.0) - 4.0).abs() < 0.02);
        assert!((p.tempo(e.bpm as f64) - 128.0).abs() < 1e-6);
        // L'indicateur de phase le voit calé ; sans sync et 2 % plus vite, il dérive.
        assert!(e.shared.deck(1).phase.abs() < 0.02, "phase : {}", e.shared.deck(1).phase);
        e.handle(Cmd::Deck { deck: 1, op: DeckOp::Sync(false) });
        e.handle(Cmd::Deck { deck: 1, op: DeckOp::Pitch(128.0 / 124.0 * 1.02 - 1.0) });
        run(&mut e, 2.0);
        // 2,56 bpm d'écart pendant 2 s : 0,085 temps d'avance.
        assert!((e.shared.deck(1).phase - 0.085).abs() < 0.01, "en avance : {}", e.shared.deck(1).phase);
        assert!(e.shared.deck(2).phase.is_nan(), "deck vide");
    }

    #[test]
    fn morceau_seul_mene_le_tempo() {
        let _cpu = crate::heavy_test();
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        e.handle(Cmd::LoadPlayer { deck: 0, player: clicks(126.0, 0.1, 30.0) });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Toggle });
        assert!(e.players[0].as_ref().unwrap().playing, "seul : part tout de suite");
        assert_eq!(e.bpm, 126.0);
        run(&mut e, 3.0);
        let p = e.players[0].as_ref().unwrap();
        let err = ((e.pos * 4.0 - p.beat()) + 0.5).rem_euclid(1.0) - 0.5;
        assert!(err.abs() < 0.005, "le maître s'est calé sur le morceau : {err}");
        assert!(shared.deck(0).playing && shared.deck(0).sync && shared.deck(0).player);
    }

    #[test]
    fn tranche_volume_eq_et_crossfader() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
        e.handle(Cmd::LoadPlayer { deck: 2, player: clicks(120.0, 0.0, 30.0) });
        e.handle(Cmd::Deck { deck: 2, op: DeckOp::Sync(false) });
        e.handle(Cmd::Deck { deck: 2, op: DeckOp::Toggle });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Vol(0.0) });
        run(&mut e, 0.3);
        let full = energy(&mut e, 2.0);
        assert!(full > 1.0, "C (hors crossfader) s'entend");
        e.handle(Cmd::Deck { deck: 2, op: DeckOp::Eq(0, 0.0) });
        run(&mut e, 0.2);
        let killed = energy(&mut e, 2.0);
        assert!(killed < full * 0.2, "kill des basses : {killed} / {full}");
        e.handle(Cmd::Deck { deck: 2, op: DeckOp::Eq(0, 1.0) });
        // C passe côté B, crossfader tout à gauche (A, volume 0) : C se tait.
        e.handle(Cmd::Deck { deck: 2, op: DeckOp::Assign(SIDE_B) });
        e.handle(Cmd::Xfade { to: 0.0, bars: 0.0 });
        run(&mut e, 0.2);
        assert!(energy(&mut e, 1.0) < 1e-3, "côté B coupé par le crossfader");
    }

    #[test]
    fn actions_datees_sur_les_temps() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 0.1);
        let now = e.pos * 4.0;
        e.handle(Cmd::At { beat: now + 4.0, what: Timed::Deck(1, DeckOp::Vol(0.25)) });
        e.handle(Cmd::At { beat: now + 8.0, what: Timed::Xfade { to: 1.0, bars: 0.0 } });
        e.handle(Cmd::At { beat: now + 400.0, what: Timed::Deck(1, DeckOp::Vol(0.0)) });
        assert_eq!(e.at_n, 3);
        // 120 bpm : un temps = 0,5 s.
        run(&mut e, 1.9);
        assert_eq!(e.vol[1], 1.0, "pas encore");
        run(&mut e, 0.2);
        assert_eq!(e.vol[1], 0.25, "au 4e temps");
        assert!(e.xf < 0.99);
        run(&mut e, 2.0);
        assert!(e.xf > 0.99, "au 8e temps : {}", e.xf);
        assert_eq!(e.at_n, 1);
        e.handle(Cmd::AtClear);
        assert_eq!(e.at_n, 0);
        assert!(e.at.iter().all(Option::is_none));
        // Un groupe s'annule seul : les autres actions datées restent, l'échéance est recalculée.
        let now = e.pos * 4.0;
        e.handle(Cmd::AtGroup { beat: now + 1.0, what: Timed::Deck(1, DeckOp::Vol(0.1)), group: 7 });
        e.handle(Cmd::AtGroup { beat: now + 2.0, what: Timed::Deck(1, DeckOp::Vol(0.2)), group: 7 });
        e.handle(Cmd::AtGroup { beat: now + 2.0, what: Timed::Deck(1, DeckOp::Vol(0.6)), group: 3 });
        e.handle(Cmd::At { beat: now + 3.0, what: Timed::Deck(1, DeckOp::Vol(0.9)) });
        assert_eq!((e.at_n, e.at_next), (4, now + 1.0));
        e.handle(Cmd::AtCancel(0));
        assert_eq!(e.at_n, 4, "le groupe 0 n'en est pas un : `AtClear` sert à tout oublier");
        e.handle(Cmd::AtCancel(7));
        assert_eq!((e.at_n, e.at_next), (2, now + 2.0));
        run(&mut e, 1.1);
        assert_eq!(e.vol[1], 0.6, "le groupe 3 a joué, pas le 7");
        run(&mut e, 0.5);
        assert_eq!((e.vol[1], e.at_n), (0.9, 0));
        // Une place libérée par une action de groupe ne garde pas son groupe.
        e.handle(Cmd::At { beat: e.pos * 4.0 + 100.0, what: Timed::Deck(1, DeckOp::Vol(0.3)) });
        e.handle(Cmd::AtCancel(3));
        e.handle(Cmd::AtCancel(7));
        assert_eq!(e.at_n, 1);
    }

    #[test]
    fn actions_datees_prochaine_echeance() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
        assert_eq!(e.at_next, f64::INFINITY);
        run(&mut e, 0.1);
        let now = e.pos * 4.0;
        e.handle(Cmd::At { beat: now + 8.0, what: Timed::Deck(1, DeckOp::Vol(0.5)) });
        e.handle(Cmd::At { beat: now + 2.0, what: Timed::Deck(1, DeckOp::Vol(0.25)) });
        assert_eq!(e.at_next, now + 2.0, "la plus proche des deux");
        run(&mut e, 1.1);
        assert_eq!(e.vol[1], 0.25);
        assert_eq!(e.at_next, now + 8.0, "recalculée après l'échéance");
        e.handle(Cmd::AtClear);
        assert_eq!(e.at_next, f64::INFINITY);
        // Une action déjà passée part au bloc suivant.
        e.handle(Cmd::At { beat: 0.0, what: Timed::Deck(1, DeckOp::Vol(0.75)) });
        run(&mut e, 0.02);
        assert_eq!(e.vol[1], 0.75);
        assert_eq!(e.at_n, 0);
    }

    #[test]
    fn table_des_actions_pleine_comptee() {
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        for i in 0..AT_MAX + 3 {
            e.handle(Cmd::At { beat: 1000.0 + i as f64, what: Timed::Deck(1, DeckOp::Vol(0.5)) });
        }
        assert_eq!(e.at_n, AT_MAX);
        assert_eq!(sh.diag_counts()[Diag::AtFull as usize], 3);
    }

    #[test]
    fn corbeille_de_secours_sans_liberer_sur_le_fil_audio() {
        let shared = Arc::new(Shared::new());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut e = Engine::new(48000.0, shared.clone(), Some(tx), None);
        // Fil de libération bloqué : la première part, les suivantes attendent dans la réserve.
        for _ in 0..SPILL + 1 {
            e.dispose(Garbage::Buffer(vec![0.0; 8]));
        }
        assert_eq!(e.spill.len(), SPILL);
        assert_eq!(shared.diag_counts()[Diag::FreedOnAudio as usize], 0, "rien libéré sur le fil audio");
        // Encore une : réserve pleine, libérée sur place mais comptée.
        e.dispose(Garbage::Buffer(vec![0.0; 8]));
        assert_eq!(shared.diag_counts()[Diag::FreedOnAudio as usize], 1);
        // Le fil de libération reprend : la réserve se vide au fil des blocs.
        let mut buf = vec![0f32; 1024];
        for _ in 0..SPILL + 2 {
            while rx.try_recv().is_ok() {}
            e.process(&mut buf);
        }
        assert!(e.spill.is_empty(), "réserve vidée : {}", e.spill.len());
        assert_eq!(e.spill.capacity(), SPILL, "jamais réallouée");
    }

    #[test]
    fn sample_libere_hors_du_fil_audio() {
        let _cpu = crate::heavy_test();
        let shared = Arc::new(Shared::new());
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let mut e = Engine::new(48000.0, shared.clone(), Some(tx), None);
        let mut bank = SampleBank::default();
        bank.list.push(Arc::new(crate::samples::SampleData { data: vec![0.2; 48000 * 4], sr: 48000.0 }));
        bank.names.insert("vox".into(), vec![0]);
        let weak = Arc::downgrade(&bank.list[0]);
        let set = crate::lang::parse("bpm 120\nv \"vox\"", Arc::new(bank)).unwrap();
        e.handle(Cmd::Load { deck: 0, set: Box::new(set) });
        run(&mut e, 0.05);
        assert_eq!(e.voices.iter().filter(|v| v.active).count(), 1, "le sample joue");
        // Le set est remplacé (à la mesure suivante, 2 s) pendant que la voix (4 s) joue :
        // le fil de libération (ici le test) jette l'ancien set.
        let other = crate::lang::parse("bpm 120\nk \"~\"", Arc::new(SampleBank::default())).unwrap();
        e.handle(Cmd::Load { deck: 0, set: Box::new(other) });
        run(&mut e, 2.1);
        while rx.try_recv().is_ok() {}
        assert!(weak.upgrade().is_some(), "la voix le tient encore");
        // La voix finit : le sample revient au fil de libération, jamais libéré dans le moteur.
        run(&mut e, 2.2);
        let got: Vec<Garbage> = rx.try_iter().collect();
        assert!(got.iter().any(|g| matches!(g, Garbage::Sample(_))), "rendu au fil de libération");
        assert!(weak.upgrade().is_some(), "toujours vivant tant que le fil ne l'a pas jeté");
        drop(got);
        assert!(weak.upgrade().is_none(), "libéré par le fil de libération");
        assert_eq!(shared.diag_counts()[Diag::FreedOnAudio as usize], 0);
    }

    #[test]
    fn mesure_trop_chargee_comptee_sans_allouer() {
        let _cpu = crate::heavy_test();
        let (mut e, sh) = engine("bpm 120\na \"bd*2048\"\nb \"bd*2048\"\nc \"bd*2048\"");
        let cap = e.events.capacity();
        run(&mut e, 0.05);
        assert_eq!(e.events.capacity(), cap, "pas de réallocation sur le fil audio");
        assert!(sh.diag_counts()[Diag::EventsDropped as usize] >= 6144 - cap as u32);
    }

    #[test]
    fn horloge_imposee_pour_les_tests() {
        let sh = Shared::new();
        sh.test_freeze_clock();
        sh.test_deck(0, 120.0, true, true);
        sh.running.store(true, SeqCst);
        sh.test_pos(2.0);
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert_eq!(sh.pos_now(), 2.0, "le temps réel ne compte plus");
        sh.test_advance(2.0); // 120 bpm : 2 s = 1 mesure
        assert!((sh.pos_now() - 3.0).abs() < 1e-9, "{}", sh.pos_now());
    }

    #[test]
    fn latence_mesuree_sinon_estimee() {
        let sh = Shared::new();
        sh.block.store(480, SeqCst);
        assert_eq!(sh.measured_latency(), None);
        assert!((sh.latency() - 0.010).abs() < 1e-9, "sans mesure : un tampon");
        sh.set_output_latency(Some(0.0234));
        assert!((sh.latency() - 0.0234).abs() < 1e-9, "la mesure de la carte son passe devant");
        sh.set_output_latency(None);
        assert!((sh.latency() - 0.010).abs() < 1e-9, "mesure perdue : retour à l'estimation");
        // La position audible recule de la latence.
        sh.test_freeze_clock();
        sh.running.store(true, SeqCst);
        sh.test_pos(4.0);
        sh.set_output_latency(Some(0.5)); // 120 bpm : 0,5 s = 1/4 de mesure
        assert!((sh.pos_audible() - 3.75).abs() < 1e-9, "{}", sh.pos_audible());
    }

    #[test]
    fn blocs_d_un_meme_rappel_horodates_a_la_suite() {
        // La carte son demande 3 blocs d'un coup : ils sont calculés dans la foulée, mais chacun
        // porte l'instant où il aurait été calculé seul. La position « maintenant » ne saute pas.
        let shared = Arc::new(Shared::new());
        shared.test_freeze_clock();
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        e.handle(Cmd::Load { deck: 0, set: Box::new(crate::lang::parse("bpm 120\nkick \"bd*4\"\n", Arc::new(crate::samples::SampleBank::default())).unwrap()) });
        let mut buf = vec![0f32; 480 * 2];
        e.process(&mut buf); // mise en route : le set entre à la mesure suivante
        let t0 = shared.now_ns();
        let p0 = e.pos;
        for k in 0..3u64 {
            e.stamp(t0 + k * 10_000_000);
            e.process(&mut buf);
            // Juste après le calcul de chaque bloc, l'horloge n'a pas bougé : on est toujours en p0.
            assert!((shared.pos_now() - p0).abs() < 1e-9, "bloc {k} : {} au lieu de {p0}", shared.pos_now());
        }
        // 30 ms plus tard, les trois blocs sont « passés » : la position vaut celle du moteur.
        shared.test_advance(0.030);
        assert!((shared.pos_now() - e.pos).abs() < 1e-9, "{} au lieu de {}", shared.pos_now(), e.pos);
        // Sans horodatage : l'instant du calcul, comme avant.
        e.process(&mut buf);
        assert_eq!(shared.pos_snapshot().1, shared.now_ns());
    }

    #[test]
    fn meme_son_apres_six_heures() {
        // La mesure 10 808 (6 h à 120 bpm) doit sonner comme la mesure 8 : si une position ou une
        // phase était calculée avec trop peu de chiffres, les coups glisseraient au fil de la nuit.
        let src = "bpm 120\nkick \"bd*4\" gain 1.1\nhats \"[~ hh]*4\" gain 0.6\nclap \"~ cp ~ cp\"\nbass saw \"c2 ~ eb2 [g1 c2]\" lpf sin 300 3000 8 res 0.6 env 0.5 duck kick 0.8\nlead pluck \"<c4 eb4 g4 bb4>*8\" delay 0.4\n";
        let render = |from: f64| -> Vec<f32> {
            let mut e = Engine::new(48000.0, Arc::new(Shared::new()), None, None);
            e.handle(Cmd::Load { deck: 0, set: Box::new(crate::lang::parse(src, Arc::new(SampleBank::default())).unwrap()) });
            let mut buf = vec![0f32; 512 * 2];
            // Le set entre à la mesure suivante : on la laisse passer, puis on saute.
            while e.pos < 1.5 {
                e.process(&mut buf);
            }
            e.handle(Cmd::Seek(from));
            // 4 mesures à 120 bpm : 8 s, soit 750 blocs.
            let mut out = Vec::with_capacity(750 * buf.len());
            for _ in 0..750 {
                e.process(&mut buf);
                out.extend_from_slice(&buf);
            }
            out
        };
        let (a, b) = (render(8.0), render(10808.0));
        // Niveau par fenêtre de 10 ms. On ne compare pas échantillon par échantillon : selon
        // l'arrondi de la position, un coup tombe à un échantillon près (21 µs), ce qui suffit à
        // changer chaque valeur d'un bruit sans rien changer à ce qu'on entend.
        let env = |v: &[f32]| -> Vec<f64> { v.chunks(960).map(|w| (w.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / w.len() as f64).sqrt()).collect() };
        let (ea, eb) = (env(&a), env(&b));
        let top = ea.iter().cloned().fold(0.0, f64::max);
        assert!(top > 0.1, "le set joue : {top}");
        let worst = ea.iter().zip(&eb).map(|(x, y)| (x - y).abs()).fold(0.0, f64::max);
        assert!(worst < top * 0.01, "le son a changé : écart de niveau {worst:.3e} pour une crête de {top:.3e}");
        // Et un coup ne glisse jamais de plus d'un échantillon : décalé d'un cran, le son de la
        // mesure 10 808 retombe sur celui de la mesure 8, ou il lui était déjà identique.
        let rms = |v: &mut dyn Iterator<Item = f32>| -> f64 {
            let (mut s, mut n) = (0.0f64, 0usize);
            for x in v {
                s += (x as f64).powi(2);
                n += 1;
            }
            (s / n.max(1) as f64).sqrt()
        };
        let gap = |shift: usize| rms(&mut a[shift * 2..].iter().zip(&b).map(|(x, y)| x - y)).min(rms(&mut b[shift * 2..].iter().zip(&a).map(|(x, y)| x - y)));
        let best = gap(0).min(gap(1));
        eprintln!("écart de niveau {worst:.3e} (crête {top:.3e}) · écart du son : {:.3e} tel quel, {:.3e} à un échantillon près", gap(0), gap(1));
        assert!(best < rms(&mut a.iter().copied()) * 0.05, "les coups ont glissé de plus d'un échantillon : {best:.3e}");
    }

    #[test]
    fn surcharge_comptee() {
        let sh = Shared::new();
        sh.report_cpu(0.4);
        sh.report_cpu(1.3);
        sh.report_cpu(0.2);
        assert_eq!(sh.diag_counts()[Diag::Overload as usize], 1);
        let (last, peak) = sh.cpu_diag();
        assert_eq!(last, 0.2);
        assert!((peak - 1.3 * 0.995).abs() < 1e-6, "{peak}");
        assert_eq!(sh.cpu_diag().1, peak, "la lire ne la remet pas à zéro");
        for _ in 0..1000 {
            sh.report_cpu(0.1);
        }
        assert!((sh.cpu_diag().1 - 0.1).abs() < 0.01, "elle retombe : {}", sh.cpu_diag().1);
    }

    #[test]
    fn sampler_capture_puis_boucle() {
        let _cpu = crate::heavy_test();
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, Some(tx));
        let set = crate::lang::parse("bpm 120\nkick \"bd*4\"", Arc::new(SampleBank::default())).unwrap();
        e.handle(Cmd::Load { deck: 0, set: Box::new(set) });
        run(&mut e, 0.3);
        e.handle(Cmd::Capture { pad: 2, bars: 1.0, buf: Vec::with_capacity(48000 * 2 * 3) });
        let captured = |rx: &std::sync::mpsc::Receiver<Notice>| rx.try_iter().find_map(|n| match n {
            Notice::Captured { pad, bars, buf, sr } => Some((pad, bars, buf, sr)),
            _ => None,
        });
        assert!(captured(&rx).is_none(), "rien avant la prochaine mesure");
        // Départ à la mesure suivante (≤ 2 s), puis une mesure (2 s à 120 bpm).
        run(&mut e, 4.5);
        let (pad, bars, buf, sr) = captured(&rx).expect("pas de capture");
        assert_eq!((pad, bars, sr), (2, 1.0, 48000.0));
        let frames = buf.len() / 2;
        assert!((frames as i64 - 96_000).abs() <= 2, "une mesure exacte : {frames}");
        assert!(buf.iter().any(|x| x.abs() > 0.1), "le kick est dedans");
        // Le tampon n'a pas été réalloué (la place réservée suffisait).
        assert!(buf.capacity() >= 48000 * 2 * 3);
        // Boucle : se lance, joue, et s'arrête en fondu au 2e appui.
        e.handle(Cmd::PadLoad { n: 2, audio: Some(Arc::new(crate::media::Audio { data: buf, sr })), bars: 1.0 });
        e.handle(Cmd::Pad(2));
        run(&mut e, 0.5);
        assert_eq!(shared.pads_on.load(SeqCst) & 4, 4, "la boucle joue");
        assert!(e.pad_gain[2] > 0.99, "fondu d'entrée fini");
        e.handle(Cmd::Pad(2));
        run(&mut e, 0.2);
        assert_eq!(shared.pads_on.load(SeqCst) & 4, 0, "arrêtée");
        assert_eq!(e.pad_pos[2], -1.0);
    }

    /// Clavier : une note tenue sonne tant que la touche est enfoncée, et s'éteint au relâché.
    #[test]
    fn note_tenue_au_clavier() {
        let (mut e, _) = engine("bpm 120\nlead saw \"~\" att 0.005 sus 0.8 rel 0.05\n");
        e.handle(Cmd::Play(true));
        run(&mut e, 0.1);
        assert!(energy(&mut e, 0.2) < 1e-6, "rien ne joue");
        e.handle(Cmd::Live { slot: 0, key: 60, value: Some(Value::Note(60.0)), vel: 1.0 });
        run(&mut e, 0.5);
        let held = energy(&mut e, 0.5);
        assert!(held > 1.0, "la note tient : {held}");
        e.handle(Cmd::Live { slot: 0, key: 61, value: None, vel: 0.0 });
        assert!(energy(&mut e, 0.5) > 0.5 * held, "une autre touche relâchée ne l'arrête pas");
        e.handle(Cmd::Live { slot: 0, key: 60, value: None, vel: 0.0 });
        run(&mut e, 0.2);
        assert!(energy(&mut e, 0.3) < 1e-4, "relâchée : elle s'éteint");
    }

    #[test]
    fn gate_et_pads() {
        let _cpu = crate::heavy_test();
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        // Un son continu : le gate en coupe la moitié.
        let n = 48000 * 20;
        let data: Vec<f32> = (0..n).flat_map(|i| {
            let v = (i as f32 * 0.05).sin() * 0.3;
            [v, v]
        }).collect();
        let audio = Arc::new(crate::media::Audio { data, sr: 48000.0 });
        e.handle(Cmd::LoadPlayer { deck: 0, player: Box::new(Player::new(audio, 120.0, 0.0, 0.0)) });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Toggle });
        run(&mut e, 0.5);
        let open = energy(&mut e, 2.0);
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Fx { kind: 1, beats: 0.25, amt: 1.0 } });
        run(&mut e, 0.5);
        let gated = energy(&mut e, 2.0);
        assert!((gated / open - 0.5).abs() < 0.08, "gate : {gated} / {open}");
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Fx { kind: 0, beats: 0.25, amt: 0.0 } });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Pause });
        run(&mut e, 1.0);
        // Pad : la corne de brume s'entend, se signale, puis s'arrête seule.
        e.handle(Cmd::PadLoad { n: 0, audio: Some(Arc::new(crate::pads::airhorn(48000.0))), bars: 0.0 });
        e.handle(Cmd::Pad(0));
        let mut buf = vec![0f32; 1024];
        e.process(&mut buf);
        assert_eq!(shared.pads_on.load(SeqCst), 1);
        assert!(energy(&mut e, 1.0) > 1.0);
        run(&mut e, 1.0);
        assert_eq!(shared.pads_on.load(SeqCst), 0, "fini");
        assert!(energy(&mut e, 0.5) < 1e-3);
        e.handle(Cmd::Pad(5));
        assert_eq!(e.pad_pos[5], -1.0, "pad vide : rien");
    }

    #[test]
    fn echo_out_et_traine() {
        let _cpu = crate::heavy_test();
        let shared = Arc::new(Shared::new());
        let mut e = Engine::new(48000.0, shared.clone(), None, None);
        e.handle(Cmd::LoadPlayer { deck: 0, player: clicks(120.0, 0.0, 30.0) });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Toggle });
        run(&mut e, 1.0);
        let dry = energy(&mut e, 1.0);
        run(&mut e, 0.2); // on appuie un peu après un temps (4.4) : le morceau joue le temps 5, puis s'arrête
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::EchoOut });
        run(&mut e, 0.5);
        assert!(e.players[0].as_ref().unwrap().playing, "joue encore le temps suivant");
        run(&mut e, 0.4);
        assert!(!e.players[0].as_ref().unwrap().playing, "puis s'arrête");
        // Le morceau s'est arrêté, mais la traîne de l'écho s'entend encore…
        let tail = energy(&mut e, 1.0);
        assert!(tail > dry * 0.05, "traîne : {tail} / {dry}");
        // … et s'éteint.
        run(&mut e, 6.0);
        assert!(energy(&mut e, 1.0) < tail * 0.01);
        // L'écho repart à zéro pour la suite.
        assert_eq!(e.echo_send[0], 0.0);
    }

    #[test]
    fn entree_audio_sur_un_deck() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"~\"");
        let (mut prod, cons) = rtrb::RingBuffer::<f32>::new(48000 * 4);
        let (tap_p, mut tap_c) = rtrb::RingBuffer::<f32>::new(48000);
        e.set_input(cons, Some(tap_p));
        e.handle(Cmd::InputDeck(Some(3)));
        let mut buf = vec![0f32; 1024];
        let mut sum = 0f64;
        for b in 0..40 {
            for k in 0..512 {
                let x = ((b * 512 + k) as f32 * 0.03).sin() * 0.5;
                let _ = prod.push(x);
                let _ = prod.push(x);
            }
            e.process(&mut buf);
            sum += buf.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        }
        assert!(sum > 10.0, "l'entrée sort par le deck D : {sum}");
        // La file est lue aussi vite qu'elle se remplit : un bloc y entre, le même bloc en sort. Son
        // remplissage moyen est d'un demi-bloc, soit 256 images = 5,3 ms d'attente.
        let wait = e.shared.input_wait().expect("l'entrée est là : son attente est mesurée");
        assert!((wait - 256.0 / 48000.0).abs() < 1e-4, "{wait}");
        let mut n = 0;
        while tap_c.pop().is_ok() {
            n += 1;
        }
        assert_eq!(n, 40 * 512 / TAP_DECIM as usize, "écoute décimée pour `follow`");
        // Un bloc d'avance dans la file : l'attente monte d'autant (16 ms), lissée.
        for _ in 0..1024 {
            let _ = prod.push(0.0);
        }
        for _ in 0..400 {
            for _ in 0..1024 {
                let _ = prod.push(0.0);
            }
            e.process(&mut buf);
        }
        let wait = e.shared.input_wait().unwrap();
        assert!((wait - (256.0 + 512.0) / 48000.0).abs() < 2e-4, "{wait}");
        e.handle(Cmd::Eject(3));
        assert_eq!(e.input_deck, None);
    }

    #[test]
    fn phase_link_dans_la_mesure() {
        let _cpu = crate::heavy_test();
        let (mut e, _) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 3.0); // mesure 2
        let before = e.pos;
        // La session Link est 1/2 temps devant nous (et compte ses temps autrement).
        let audible = e.pos - e.shared.latency() * 120.0 / 240.0;
        let beat = 1000.0 + (audible * 4.0).rem_euclid(4.0) + 0.5;
        e.handle(Cmd::LinkActive(true));
        e.handle(Cmd::LinkPhase { beat, at: Instant::now() });
        let jumped = e.pos - before;
        assert!((jumped - 0.125).abs() < 0.01, "saut d'un demi-temps dans la mesure, pas vers la mesure 250 : {jumped}");
        // Le set ne change plus le tempo quand Link mène.
        load(&mut e, 0, "bpm 90\nkick \"bd*4\"");
        run(&mut e, 2.5);
        assert_eq!(e.bpm, 120.0);
    }
    #[test]
    fn stems_rattaches_et_doses() {
        let shared = Arc::new(Shared::new());
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let mut e = Engine::new(48000.0, shared.clone(), Some(tx), None);
        let p = clicks(120.0, 0.0, 4.0);
        let frames = p.audio.frames();
        e.handle(Cmd::LoadPlayer { deck: 0, player: p });
        let stems = |n: usize| Some(Arc::new(crate::media::Stems { data: std::array::from_fn(|_| vec![0i16; n * 2]) }));
        // D'une autre longueur : ce ne sont pas les siens, renvoyés pour être libérés ailleurs.
        e.handle(Cmd::Stems { deck: 0, stems: stems(frames - 10) });
        run(&mut e, 0.02);
        assert!(shared.deck(0).stems.is_none());
        assert!(matches!(rx.try_recv(), Ok(Garbage::Stems(_))));
        e.handle(Cmd::Stems { deck: 0, stems: stems(frames) });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Stem(0, 0.0) });
        e.handle(Cmd::Deck { deck: 0, op: DeckOp::Stem(2, 0.5) });
        run(&mut e, 0.02);
        let g = shared.deck(0).stems.expect("stems publiés");
        assert_eq!(g[0], 0.0);
        assert!((g[2] - 0.5).abs() < 0.01 && g[1] == 1.0 && g[3] == 1.0);
        // Retirés : niveaux remis, ancien tampon libéré hors du thread audio.
        e.handle(Cmd::Stems { deck: 0, stems: None });
        run(&mut e, 0.02);
        assert!(shared.deck(0).stems.is_none());
        assert!(matches!(rx.try_recv(), Ok(Garbage::Stems(_))));
        assert_eq!(e.players[0].as_ref().unwrap().stem_gain, [1.0; 4]);
    }
}
