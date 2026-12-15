//! Moteur audio : séquenceur + voix + effets. Tourne dans le thread audio.
//!
//! Règles temps réel : pas de verrou, pas d'allocation dans `process` (les
//! buffers sont pré-alloués) ; les anciens sets sont renvoyés à un autre
//! thread pour y être libérés.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::SyncSender;
use std::time::Instant;

use crate::dsp::{ANTI_DENORMAL, Chorus, DcBlock, Delay, Isolator, Limiter, Phaser, Reverb, Svf, midi_to_hz, soft_clip};
use crate::lang::{MAX_TRACKS, Set, TrackKind, Value};
use crate::pattern::Event;
use crate::voice::{Kind, Voice, VoiceParams};

pub const MAX_VOICES: usize = 64;
/// Deux decks (A, B) qui jouent sur la même horloge.
pub const DECKS: usize = 2;
/// Une case par piste et par deck : slot = deck × MAX_TRACKS + piste.
pub const SLOTS: usize = DECKS * MAX_TRACKS;

pub enum Cmd {
    /// Nouveau code pour un deck : appliqué au début de la prochaine mesure (ou multiple de `quant`).
    Load { deck: usize, set: Box<Set> },
    /// Retire le set d'un deck.
    Eject(usize),
    /// Crossfader : 0 = deck A, 1 = deck B ; instantané (`bars` = 0) ou fondu sur N mesures.
    Xfade { to: f32, bars: f32 },
    /// Change le tempo, instantanément (`bars` = 0) ou en rampe sur N mesures.
    Bpm { bpm: f32, bars: f32 },
    Mute { hash: u64, on: bool },
    /// Fader de piste (0..1), appliqué en continu.
    Fader { hash: u64, gain: f32 },
    Solo(Option<u64>),
    /// Filtre DJ : -1 (passe-bas fermé) … 0 (neutre) … 1 (passe-haut).
    Filter(f32),
    /// `true` : (re)part de la mesure 1 ; `false` : arrêt.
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
    /// Isolateur DJ : bande 0 = basses, 1 = médiums, 2 = aigus ; gain 0 (kill) … 1 (neutre) … 1.5.
    Eq { band: usize, gain: f32 },
    /// Mute appliqué au début de la prochaine mesure (scènes).
    QueueMute { hash: u64, on: bool },
    /// Ce qui part dans le casque.
    Cue(CueTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueTarget {
    Off,
    Deck(usize),
    Track(u64),
}

/// Mutes en attente de la prochaine mesure (tableau fixe : pas d'allocation dans le thread audio).
const QUEUE_MAX: usize = 128;

pub enum Notice {
    Applied { deck: usize, bar: i64 },
}

/// État lisible depuis les autres threads (interface, horloge MIDI).
pub struct Shared {
    epoch: Instant,
    bpm: AtomicU32,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    pub playing: AtomicBool,
    /// Vrai quand la position avance (lecture + un set chargé).
    pub running: AtomicBool,
    /// Incrémenté à chaque départ depuis la mesure 1 (→ MIDI Start).
    pub starts: AtomicU32,
    /// Taille du dernier bloc audio en échantillons (≈ latence de sortie).
    pub block: AtomicU32,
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
    /// Voix actives.
    pub voices: AtomicU32,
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
            bpm: AtomicU32::new(120f32.to_bits()),
            peak_l: AtomicU32::new(0),
            peak_r: AtomicU32::new(0),
            playing: AtomicBool::new(true),
            running: AtomicBool::new(false),
            starts: AtomicU32::new(0),
            block: AtomicU32::new(512),
            sr: AtomicU32::new(48000),
            seq: AtomicU64::new(0),
            pos_bits: AtomicU64::new(0),
            time_ns: AtomicU64::new(0),
            track_peak: std::array::from_fn(|_| AtomicU32::new(0)),
            track_hits: std::array::from_fn(|_| AtomicU32::new(0)),
            xf: AtomicU32::new(0),
            cpu: AtomicU32::new(0),
            gr: AtomicU32::new(0),
            voices: AtomicU32::new(0),
        }
    }
    /// Charge audio : 1.0 = le calcul prend tout le temps du tampon (décrochages).
    pub fn take_cpu(&self) -> f32 {
        f32::from_bits(self.cpu.swap(0, SeqCst))
    }
    pub fn report_cpu(&self, load: f32) {
        Shared::hold_max(&self.cpu, load);
    }
    /// Réduction du limiteur en dB (0 = n'agit pas).
    pub fn take_limiter_db(&self) -> f32 {
        let red = f32::from_bits(self.gr.swap(0, SeqCst));
        20.0 * (1.0 / (1.0 - red).max(1e-4)).log10()
    }
    /// Position réelle du crossfader (suit les fondus automatiques).
    pub fn xf(&self) -> f32 {
        f32::from_bits(self.xf.load(SeqCst))
    }
    pub fn bpm(&self) -> f32 {
        f32::from_bits(self.bpm.load(SeqCst))
    }
    pub fn now_ns(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }
    fn publish_pos(&self, pos: f64) {
        self.seq.fetch_add(1, SeqCst);
        self.pos_bits.store(pos.to_bits(), SeqCst);
        self.time_ns.store(self.now_ns(), SeqCst);
        self.seq.fetch_add(1, SeqCst);
    }
    /// Position (en mesures) et horodatage (ns) du début du dernier bloc calculé.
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
        let dt = self.now_ns().saturating_sub(t) as f64 * 1e-9;
        p + dt * self.bpm() as f64 / 240.0
    }
    /// Crêtes depuis la dernière lecture (remises à zéro).
    pub fn take_peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.peak_l.swap(0, SeqCst)), f32::from_bits(self.peak_r.swap(0, SeqCst)))
    }
    pub fn take_track_peak(&self, i: usize) -> f32 {
        f32::from_bits(self.track_peak[i].swap(0, SeqCst))
    }
    fn hold_max(a: &AtomicU32, v: f32) {
        if v > f32::from_bits(a.load(SeqCst)) {
            a.store(v.to_bits(), SeqCst);
        }
    }
}

pub struct Engine {
    sr: f32,
    set: [Option<Box<Set>>; DECKS],
    pending: [Option<Box<Set>>; DECKS],
    playing: bool,
    external: bool,
    /// Position en cycles (1 cycle = 1 mesure de 4 temps).
    pos: f64,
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
    chorus: Vec<Chorus>,
    phaser: Vec<Phaser>,
    delay: Delay,
    reverb: Reverb,
    dj: [Svf; 2],
    filt: f32,
    filt_target: f32,
    limiter: Limiter,
    dc: [DcBlock; 2],
    iso: [Isolator; 2],
    eq: [f32; 3],
    eq_target: [f32; 3],
    shared: Arc<Shared>,
    trash: Option<SyncSender<Box<Set>>>,
    notices: Option<SyncSender<Notice>>,
}

impl Engine {
    pub fn new(sr: f32, shared: Arc<Shared>, trash: Option<SyncSender<Box<Set>>>, notices: Option<SyncSender<Notice>>) -> Self {
        shared.sr.store(sr as u32, SeqCst);
        Engine {
            sr,
            set: [None, None],
            pending: [None, None],
            playing: true,
            external: false,
            pos: 0.0,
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
            chorus: (0..SLOTS).map(|_| Chorus::new(sr)).collect(),
            phaser: (0..SLOTS).map(|_| Phaser::new()).collect(),
            delay: Delay::new((sr * 4.0) as usize),
            reverb: Reverb::new(sr),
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

    fn samples_per_cycle(&self) -> f32 {
        240.0 / self.bpm * self.sr
    }

    /// Sortie casque : le moteur y pousse la pré-écoute (tampon circulaire sans verrou).
    pub fn set_cue_output(&mut self, p: rtrb::Producer<f32>) {
        self.cue_out = Some(p);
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

    fn any_set(&self) -> bool {
        self.set.iter().any(Option::is_some)
    }

    /// Deck « dominant » (celui vers lequel penche le crossfader) : ses réglages
    /// globaux (delay, master) s'appliquent.
    fn main_set(&self) -> Option<&Set> {
        let d = if self.xf < 0.5 { 0 } else { 1 };
        self.set[d].as_deref().or(self.set[1 - d].as_deref())
    }

    fn dispose(&self, old: Box<Set>) {
        if let Some(tx) = &self.trash {
            let _ = tx.try_send(old); // si le canal est plein, libéré ici (rare)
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

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Load { deck, set } => {
                let deck = deck.min(DECKS - 1);
                if !self.any_set() {
                    // Premier code valide : on démarre proprement en début de mesure.
                    if !self.external {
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
                    self.dispose(old);
                }
            }
            Cmd::Eject(deck) => {
                let deck = deck.min(DECKS - 1);
                for old in [self.set[deck].take(), self.pending[deck].take()].into_iter().flatten() {
                    self.dispose(old);
                }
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
            Cmd::Mute { hash, on } => {
                for s in self.set.iter_mut().chain(self.pending.iter_mut()).flatten() {
                    for t in s.tracks.iter_mut().filter(|t| t.hash == hash) {
                        t.muted = on;
                    }
                }
            }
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
                }
                self.playing = on;
            }
            Cmd::Resume => self.playing = true,
            Cmd::Seek(p) => self.seek(p),
            Cmd::Phase { pos, at } => {
                if !self.playing || !self.any_set() {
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
            Cmd::External(on) => {
                self.external = on;
                if on {
                    self.playing = false; // attend le Start de la machine maître
                }
            }
        }
        self.shared.playing.store(self.playing, SeqCst);
    }

    /// Remplit un buffer stéréo entrelacé [g, d, g, d, …].
    pub fn process(&mut self, out: &mut [f32]) {
        let running = self.playing && self.any_set();
        self.shared.publish_pos(self.pos);
        self.shared.running.store(running, SeqCst);
        let (mut pl, mut pr, mut gmin) = (0f32, 0f32, 1f32);
        for fr in out.as_chunks_mut::<2>().0 {
            if running {
                self.tick();
            }
            let (l, r) = self.mix();
            fr[0] = l;
            fr[1] = r;
            if let Some(p) = self.cue_out.as_mut()
                && p.slots() >= 2
            {
                let (a, b) = self.cue_lr;
                let _ = p.push(soft_clip(a * 0.7));
                let _ = p.push(soft_clip(b * 0.7));
            }
            pl = pl.max(l.abs());
            pr = pr.max(r.abs());
            gmin = gmin.min(self.limiter.gain());
        }
        Shared::hold_max(&self.shared.gr, 1.0 - gmin);
        self.shared.voices.store(self.voices.iter().filter(|v| v.active).count() as u32, SeqCst);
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
    }

    fn tick(&mut self) {
        if self.bpm_rate != 0.0 {
            self.bpm += self.bpm_rate;
            if (self.bpm_rate > 0.0 && self.bpm >= self.bpm_target) || (self.bpm_rate < 0.0 && self.bpm <= self.bpm_target) {
                self.bpm = self.bpm_target;
                self.bpm_rate = 0.0;
            }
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
                let other_playing = self.set[1 - d].is_some();
                let old = self.set[d].replace(new);
                let set = self.set[d].as_ref().unwrap();
                // Le BPM du fichier ne s'impose que s'il a été modifié dans le fichier
                // (une rampe lancée à la main survit aux sauvegardes), et un deck qui
                // arrive à côté d'un autre ne change pas le tempo en cours.
                let apply = match &old {
                    Some(o) => o.bpm != set.bpm,
                    None => !other_playing,
                };
                if !self.external && apply {
                    self.bpm = set.bpm;
                    self.bpm_target = set.bpm;
                    self.bpm_rate = 0.0;
                }
                if let Some(old) = old {
                    self.dispose(old);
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
                    self.events.push((d * MAX_TRACKS + ti, ev));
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
        self.voices[idx].start(kind, sample, slot, self.age, freq, vp);
        self.voices[idx].cue_only = cue_only;
    }

    fn mix(&mut self) -> (f32, f32) {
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
        // Courbe à puissance constante (pas de creux au centre). Un deck seul joue toujours à fond.
        let deck_gain = match (self.set[0].is_some(), self.set[1].is_some()) {
            (true, true) => {
                let a = self.xf * std::f32::consts::FRAC_PI_2;
                [a.cos(), a.sin()]
            }
            _ => [1.0, 1.0],
        };
        let (mut l, mut r, mut ds, mut vs) = (0.0, 0.0, 0.0, 0.0);
        let (mut cl, mut cr) = (0.0, 0.0);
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
            let s = raw * self.fader[v.track] * deck_gain[v.track / MAX_TRACKS];
            let tp = &mut self.track_peak[v.track];
            *tp = tp.max(s.abs());
            let fx = self.fx_amt[v.track];
            if fx[0] > 0.0 || fx[1] > 0.0 {
                let b = &mut self.bus[v.track];
                b.0 += s * v.pan_l;
                b.1 += s * v.pan_r;
            } else {
                l += s * v.pan_l;
                r += s * v.pan_r;
            }
            ds += s * v.delay;
            vs += s * v.verb;
        }
        self.cue_lr = (cl, cr);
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
            l += bl;
            r += br;
        }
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
            let f = self.filt;
            let res = 0.35 * (f.abs() * 5.0).min(1.0);
            let fc = if f < 0.0 { 20000.0 * (f * 9.5).exp2() } else { 20.0 * (f * 9.5).exp2() };
            for (k, x) in [&mut l, &mut r].into_iter().enumerate() {
                self.dj[k].set(fc, res, self.sr);
                let (lo, _, hi) = self.dj[k].process(*x);
                *x = if f < 0.0 { lo } else { hi };
            }
        }
        // Isolateur : gains lissés (~5 ms) pour que les kills ne claquent pas.
        for b in 0..3 {
            self.eq[b] += (self.eq_target[b] - self.eq[b]) * 0.004;
        }
        // Toujours actif (somme plate en amplitude) : aucun saut de phase quand on coupe une bande.
        l = self.iso[0].process(l, self.eq, self.sr);
        r = self.iso[1].process(r, self.eq, self.sr);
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
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        run(&mut e, 2.0); // 120 bpm : 1 mesure = 2 s
        let p = sh.pos_snapshot().0;
        assert!((p - 1.0).abs() < 0.02, "position {p}");
        assert_eq!(sh.track_hits[0].load(SeqCst), 4);
    }

    #[test]
    fn saut_sans_rejouer_le_passe() {
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        e.handle(Cmd::Seek(3.6)); // après le 3e temps de la mesure 4
        run(&mut e, 0.5);
        assert_eq!(sh.track_hits[0].load(SeqCst), 1, "seul le 4e temps doit sonner");
    }

    #[test]
    fn groupe_de_coupure() {
        // L'open hat (oh, long) est coupé par le closed hat suivant du même groupe.
        let (mut e, _) = engine("bpm 120\noh \"oh ~\" cut 1\nhh \"~ hh\" cut 1");
        run(&mut e, 1.05); // juste après le hh (à 1 s)
        let alive: Vec<usize> = e.voices.iter().filter(|v| v.active).map(|v| v.track).collect();
        assert_eq!(alive, vec![1], "seul le hh doit sonner");
    }

    #[test]
    fn jamais_a_court_de_voix() {
        // 96 notes longues par mesure : bien plus que 64 voix, sans jamais couper net.
        let (mut e, sh) = engine("bpm 120\npad sine \"c3*96\" rel 3 sus 1");
        run(&mut e, 2.0);
        assert!(e.voices.iter().filter(|v| v.active).count() <= MAX_VOICES);
        assert!(sh.track_hits[0].load(SeqCst) >= 90);
    }

    #[test]
    fn nudge_decale_sans_changer_le_tempo() {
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
        let (mut e, sh) = engine("bpm 120\nkick \"bd*4\"");
        e.handle(Cmd::Xfade { to: 1.0, bars: 0.0 });
        run(&mut e, 1.0);
        assert!(sh.take_track_peak(0) > 0.1);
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
    fn pre_ecoute_du_deck_b() {
        let (mut e, _) = engine("bpm 120\nkick \"~\"");
        load(&mut e, 1, "hats \"hh*8\"");
        e.handle(Cmd::Xfade { to: 0.0, bars: 0.0 });
        e.handle(Cmd::Cue(CueTarget::Deck(1)));
        let (main, cue) = with_cue(&mut e, 4.0);
        assert!(main < 1e-3, "crossfader sur A : B absent de la sortie ({main})");
        assert!(cue > 1.0, "B dans le casque ({cue})");
    }

    #[test]
    fn piste_coupee_ecoutee_au_casque() {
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
}
