//! Une voix = un son en train de jouer (coup de batterie, note de synthé, sample).
//! Les voix sont pré-allouées par le moteur et recyclées : pas d'allocation en jeu.

use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::dsp::{Rng, Svf, poly_blep};
use crate::samples::SampleData;

/// Batterie synthétisée intégrée (aucun fichier nécessaire).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drum {
    Bd,
    Sn,
    Cp,
    Hh,
    Oh,
    Cy,
    Sh,
    Rim,
    Lt,
    Mt,
    Ht,
    Cb,
    /// Grosse caisse 808 : longue, grave, accordable avec `speed`.
    Bd808,
    Rd,
    Cl,
}

impl Drum {
    pub const NAMES: &'static str = "bd sn cp hh oh cy sh rim lt mt ht cb 808 rd cl";

    pub fn from_name(s: &str) -> Option<Drum> {
        use Drum::*;
        Some(match s {
            "bd" | "kick" => Bd,
            "sn" | "snare" => Sn,
            "cp" | "clap" => Cp,
            "hh" | "hat" => Hh,
            "oh" => Oh,
            "cy" | "crash" => Cy,
            "sh" | "shaker" => Sh,
            "rim" | "rs" => Rim,
            "lt" => Lt,
            "mt" => Mt,
            "ht" => Ht,
            "cb" | "cowbell" => Cb,
            "808" | "bd808" | "sub" => Bd808,
            "rd" | "ride" => Rd,
            "cl" | "claves" => Cl,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Tri,
    Saw,
    Square,
    Supersaw,
    Pluck,
    Fm,
}

impl Wave {
    pub const NAMES: &'static str = "sine tri saw square supersaw pluck fm";

    pub fn from_name(s: &str) -> Option<Wave> {
        use Wave::*;
        Some(match s {
            "sine" | "sin" => Sine,
            "tri" => Tri,
            "saw" => Saw,
            "square" | "sqr" | "pulse" => Square,
            "supersaw" => Supersaw,
            "pluck" => Pluck,
            "fm" => Fm,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Drum(Drum),
    Sample,
    Synth(Wave),
}

/// Paramètres figés au déclenchement de la note.
#[derive(Clone, Copy, Default)]
pub struct VoiceParams {
    pub gain: f32,
    pub pan: f32,
    pub lpf: f32,
    pub res: f32,
    pub hpf: f32,
    pub att: f32,
    pub dec: f32,
    pub sus: f32,
    pub rel: f32,
    pub env: f32,
    /// Durée de note tenue (secondes).
    pub gate: f32,
    pub speed: f32,
    pub delay: f32,
    pub verb: f32,
    pub detune: f32,
    pub ratio: f32,
    pub index: f32,
    pub dist: f32,
    /// Samples : durée cible en secondes en changeant la vitesse (et donc la hauteur). 0 = off.
    pub fit: f32,
    /// Samples : durée cible en secondes en gardant la hauteur (granulaire). 0 = off.
    pub stretch: f32,
    /// Groupe de coupure (0 = aucun) : une note coupe les autres du même groupe.
    pub cut: f32,
    /// Portion jouée du sample, en fraction de sa longueur (0..1).
    pub begin: f32,
    pub end: f32,
    /// Réduction de résolution (bits, 0 = off) et sous-échantillonnage (facteur, ≤ 1 = off).
    pub crush: f32,
    pub coarse: f32,
}

const KS_MAX: usize = 4096;
const SUPERSAW: [f32; 7] = [-1.0, -0.62, -0.3, 0.0, 0.3, 0.62, 1.0];
const HAT_FREQS: [f32; 6] = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0];

pub struct Voice {
    pub active: bool,
    pub track: usize,
    pub age: u64,
    pub pan_l: f32,
    pub pan_r: f32,
    pub delay: f32,
    pub verb: f32,
    /// Groupe de coupure de la note en cours.
    pub cut: i32,
    /// Note jouée seulement au casque (piste coupée mais pré-écoutée).
    pub cue_only: bool,
    /// Note tenue par une touche du clavier (sa note MIDI), relâchée avec elle ; -1 sinon.
    pub held: i16,
    /// Extinction rapide en cours (vol de voix, groupe de coupure) : gain qui descend vers 0.
    kill_gain: f32,
    killing: bool,
    kind: Kind,
    sample: Option<Arc<SampleData>>,
    p: VoiceParams,
    sr: f32,
    dt: f32,
    t: f32,
    freq: f32,
    ph: [f32; 7],
    ph2: f32,
    pos: f64,
    /// Bornes de lecture du sample (en échantillons).
    s_begin: f64,
    s_end: f64,
    hold_v: f32,
    hold_i: u32,
    gate_level: f32,
    lp: Svf,
    hp: Svf,
    f1: Svf,
    rng: Rng,
    ks: Vec<f32>,
    ks_len: usize,
    ks_idx: usize,
    /// Time-stretch granulaire : avance de la tête de lecture par échantillon de sortie,
    /// et deux grains qui se chevauchent (position source de départ, âge en échantillons).
    st_rate: f64,
    g_src: [f64; 2],
    g_t: [f32; 2],
    g_len: f32,
}

impl Voice {
    pub fn new(sr: f32, seed: u32) -> Self {
        Voice {
            active: false,
            track: 0,
            age: 0,
            pan_l: 0.7,
            pan_r: 0.7,
            delay: 0.0,
            verb: 0.0,
            cut: 0,
            cue_only: false,
            held: -1,
            kill_gain: 1.0,
            killing: false,
            kind: Kind::Drum(Drum::Bd),
            sample: None,
            p: VoiceParams::default(),
            sr,
            dt: 1.0 / sr,
            t: 0.0,
            freq: 0.0,
            ph: [0.0; 7],
            ph2: 0.0,
            pos: 0.0,
            s_begin: 0.0,
            s_end: 0.0,
            hold_v: 0.0,
            hold_i: 0,
            gate_level: 0.0,
            lp: Svf::default(),
            hp: Svf::default(),
            f1: Svf::default(),
            rng: Rng::new(seed.wrapping_mul(2_654_435_761).wrapping_add(12345)),
            ks: vec![0.0; KS_MAX],
            ks_len: 2,
            ks_idx: 0,
            st_rate: 0.0,
            g_src: [0.0; 2],
            g_t: [0.0; 2],
            g_len: (0.05 * sr).max(64.0),
        }
    }

    /// Le sample de la voix, quelle que soit son état (la voix va être réutilisée).
    pub fn force_take_sample(&mut self) -> Option<Arc<SampleData>> {
        self.sample.take()
    }

    /// Le sample d'une voix éteinte, rendu au moteur (qui le fait libérer hors du fil audio).
    pub fn take_sample(&mut self) -> Option<Arc<SampleData>> {
        if self.active { None } else { self.sample.take() }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start(&mut self, kind: Kind, sample: Option<Arc<SampleData>>, track: usize, age: u64, freq: f32, mut p: VoiceParams) {
        p.att = p.att.max(0.001);
        p.dec = p.dec.max(0.001);
        p.rel = p.rel.max(0.003);
        p.sus = p.sus.clamp(0.0, 1.0);
        self.active = true;
        self.killing = false;
        self.held = -1;
        self.kill_gain = 1.0;
        self.cut = p.cut.round() as i32;
        self.kind = kind;
        self.track = track;
        self.age = age;
        self.freq = freq;
        self.t = 0.0;
        self.ph2 = 0.0;
        for ph in &mut self.ph {
            *ph = if kind == Kind::Synth(Wave::Supersaw) { self.rng.uni() } else { 0.0 };
        }
        let a = (p.pan.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
        self.pan_l = a.cos();
        self.pan_r = a.sin();
        self.delay = p.delay.max(0.0);
        self.verb = p.verb.max(0.0);
        self.lp.reset();
        self.hp.reset();
        self.f1.reset();
        self.p = p;
        self.gate_level = self.adsr_on(p.gate);
        self.st_rate = 0.0;
        if kind == Kind::Sample {
            let (len, ssr) = sample.as_ref().map_or((0, 1.0), |s| (s.data.len(), s.sr));
            let secs = len as f32 / ssr;
            let (b, e) = (p.begin.clamp(0.0, 1.0), p.end.clamp(0.0, 1.0));
            self.s_begin = (b.min(e) * len as f32) as f64;
            self.s_end = (b.max(e) * len as f32) as f64;
            if p.stretch > 0.0 && secs > 0.0 {
                // La tête avance pour couvrir le sample en `stretch` secondes ;
                // les grains, eux, jouent à la hauteur `speed`.
                self.st_rate = (secs / p.stretch * ssr / self.sr) as f64;
                self.pos = self.s_begin;
                let half = self.g_len * 0.5;
                // Grain 0 commence au sommet de sa fenêtre : l'attaque du 1er temps reste nette.
                self.g_t = [half, 0.0];
                self.g_src = [self.s_begin - (half * p.speed.abs() * ssr / self.sr) as f64, self.s_begin];
            } else {
                if p.fit > 0.0 && secs > 0.0 {
                    self.p.speed = p.speed * secs / p.fit;
                }
                self.pos = if self.p.speed < 0.0 { self.s_end - 2.0 } else { self.s_begin };
            }
        }
        self.sample = sample;
        if kind == Kind::Synth(Wave::Pluck) {
            self.ks_len = ((self.sr / freq.max(1.0)).round() as usize).clamp(2, KS_MAX);
            self.ks_idx = 0;
            for i in 0..self.ks_len {
                self.ks[i] = self.rng.bi();
            }
        }
    }

    /// Touche relâchée : la note part dans son relâchement (`rel`) dès maintenant.
    pub fn release(&mut self) {
        if self.t < self.p.gate {
            self.gate_level = self.adsr(self.t);
            self.p.gate = self.t;
        }
        self.held = -1;
    }

    /// Vélocité : le volume de la note (0..1).
    pub fn velocity(&mut self, v: f32) {
        self.p.gain *= v.clamp(0.0, 1.0);
    }

    /// Éteint la voix en 4 ms au lieu de la couper net (pas de clic).
    pub fn kill(&mut self) {
        self.killing = true;
    }

    pub fn is_killing(&self) -> bool {
        self.killing
    }

    fn adsr_on(&self, t: f32) -> f32 {
        let p = &self.p;
        if t < p.att {
            t / p.att
        } else if t < p.att + p.dec {
            1.0 - (1.0 - p.sus) * (t - p.att) / p.dec
        } else {
            p.sus
        }
    }

    fn adsr(&self, t: f32) -> f32 {
        if t < self.p.gate {
            self.adsr_on(t)
        } else {
            (self.gate_level * (1.0 - (t - self.p.gate) / self.p.rel)).max(0.0)
        }
    }

    /// Un échantillon mono. Désactive la voix quand le son est terminé.
    pub fn render(&mut self) -> f32 {
        let (mut x, done) = match self.kind {
            Kind::Drum(d) => self.drum(d),
            Kind::Sample => self.sample_tick(),
            Kind::Synth(w) => self.synth(w),
        };
        if done {
            // Le sample reste accroché à la voix éteinte : le moteur le reprend en fin de bloc
            // pour qu'il ne soit jamais libéré sur le fil audio.
            self.active = false;
            return 0.0;
        }
        let mut fc = self.p.lpf;
        if matches!(self.kind, Kind::Synth(_)) && self.p.env != 0.0 {
            // Enveloppe de filtre : le « wouw » de la bassline acid.
            fc *= (self.p.env * 6.0 * (-self.t / self.p.dec.max(0.005)).exp()).exp2();
        }
        if fc < 18000.0 {
            self.lp.set(fc, self.p.res, self.sr);
            x = self.lp.process(x).0;
        }
        if self.p.hpf > 20.0 {
            self.hp.set(self.p.hpf, 0.0, self.sr);
            x = self.hp.process(x).2;
        }
        if self.p.dist > 0.0 {
            let d = 1.0 + self.p.dist * 12.0;
            x = (x * d).tanh() * 0.8;
        }
        if self.p.coarse > 1.0 {
            // Garde la même valeur N échantillons : repliement façon vieux sampler.
            if self.hold_i == 0 {
                self.hold_v = x;
            }
            self.hold_i = (self.hold_i + 1) % self.p.coarse as u32;
            x = self.hold_v;
        }
        if self.p.crush > 0.0 {
            let q = (self.p.crush.clamp(1.0, 16.0) - 1.0).exp2();
            x = (x * q).round() / q;
        }
        self.t += self.dt;
        if self.killing {
            self.kill_gain -= self.dt / 0.004;
            if self.kill_gain <= 0.0 {
                self.active = false;
                return 0.0;
            }
            x *= self.kill_gain;
        }
        x * self.p.gain
    }

    fn sample_tick(&mut self) -> (f32, bool) {
        let Some(s) = self.sample.as_ref() else { return (0.0, true) };
        let d = &s.data;
        if self.st_rate > 0.0 {
            if self.pos >= self.s_end {
                return (0.0, true);
            }
            let read = |x: f64| -> f32 {
                if x < 0.0 || x >= d.len() as f64 - 1.0 {
                    return 0.0;
                }
                let i = x as usize;
                let fr = (x - i as f64) as f32;
                d[i] + (d[i + 1] - d[i]) * fr
            };
            let pitch = (self.p.speed.abs() * s.sr / self.sr) as f64;
            let mut out = 0.0;
            for k in 0..2 {
                if self.g_t[k] >= self.g_len {
                    self.g_t[k] -= self.g_len;
                    self.g_src[k] = self.pos;
                }
                // Fenêtres de Hann à 50 % de recouvrement : leur somme vaut 1.
                let w = 0.5 - 0.5 * (self.g_t[k] / self.g_len * TAU).cos();
                out += read(self.g_src[k] + self.g_t[k] as f64 * pitch) * w;
                self.g_t[k] += 1.0;
            }
            self.pos += self.st_rate;
            return (out, false);
        }
        if self.pos < self.s_begin || self.pos >= self.s_end.min(d.len() as f64 - 1.0) {
            return (0.0, true);
        }
        let i = self.pos as usize;
        let fr = (self.pos - i as f64) as f32;
        let x = d[i] + (d[i + 1] - d[i]) * fr;
        self.pos += (self.p.speed * s.sr / self.sr) as f64;
        (x, false)
    }

    fn synth(&mut self, w: Wave) -> (f32, bool) {
        let t = self.t;
        let amp = self.adsr(t);
        if t >= self.p.gate && amp <= 0.0 {
            return (0.0, true);
        }
        let f = self.freq;
        let dt = f * self.dt;
        let x = match w {
            Wave::Sine => {
                self.ph[0] = (self.ph[0] + dt).fract();
                (self.ph[0] * TAU).sin()
            }
            Wave::Tri => {
                self.ph[0] = (self.ph[0] + dt).fract();
                4.0 * (self.ph[0] - 0.5).abs() - 1.0
            }
            Wave::Saw => {
                self.ph[0] = (self.ph[0] + dt).fract();
                2.0 * self.ph[0] - 1.0 - poly_blep(self.ph[0], dt)
            }
            Wave::Square => {
                self.ph[0] = (self.ph[0] + dt).fract();
                let p = self.ph[0];
                let sq = if p < 0.5 { 1.0 } else { -1.0 };
                sq + poly_blep(p, dt) - poly_blep((p + 0.5).fract(), dt)
            }
            Wave::Supersaw => {
                let mut s = 0.0;
                for (i, off) in SUPERSAW.iter().enumerate() {
                    let d = dt * (1.0 + off * self.p.detune * 0.02);
                    self.ph[i] = (self.ph[i] + d).fract();
                    s += 2.0 * self.ph[i] - 1.0 - poly_blep(self.ph[i], d);
                }
                s * 0.3
            }
            Wave::Pluck => {
                // Karplus-Strong : une ligne à retard filtrée imite une corde pincée.
                let i = self.ks_idx;
                let j = (i + 1) % self.ks_len;
                let out = self.ks[i];
                self.ks[i] = (self.ks[i] + self.ks[j]) * 0.4985;
                self.ks_idx = j;
                out * 1.4
            }
            Wave::Fm => {
                self.ph[0] = (self.ph[0] + dt).fract();
                self.ph2 = (self.ph2 + dt * self.p.ratio).fract();
                let idx = self.p.index * (0.15 + 0.85 * (-t / (self.p.dec * 2.0).max(0.01)).exp());
                (self.ph[0] * TAU + idx * (self.ph2 * TAU).sin()).sin()
            }
        };
        (x * amp * 0.5, false)
    }

    fn drum(&mut self, d: Drum) -> (f32, bool) {
        let t = self.t;
        let dm = self.p.dec.max(0.05); // pour la batterie, `dec` multiplie la longueur
        let sp = self.p.speed.abs().max(0.05); // et `speed` accorde
        let sr = self.sr;
        match d {
            Drum::Bd => {
                let f = (48.0 + 150.0 * (-t * 30.0).exp()) * sp;
                self.ph[0] = (self.ph[0] + f * self.dt).fract();
                let amp = (-t * 5.5 / dm).exp();
                let click = self.rng.bi() * (-t * 300.0).exp() * 0.25;
                (((self.ph[0] * TAU).sin() * amp * 1.6).tanh() + click, amp < 0.0005)
            }
            Drum::Sn => {
                let tone = ((t * 185.0 * sp * TAU).sin() * 0.6 + (t * 330.0 * sp * TAU).sin() * 0.25) * (-t * 22.0 / dm).exp();
                self.f1.set(1800.0 * sp, 0.2, sr);
                let env = (-t * 13.0 / dm).exp();
                let n = self.f1.process(self.rng.bi()).2 * env * 0.8;
                (tone + n, env < 0.0005)
            }
            Drum::Cp => {
                let mut env = 0.0;
                for k in 0..3 {
                    let o = k as f32 * 0.010;
                    if t >= o {
                        env += (-(t - o) * 200.0).exp();
                    }
                }
                let tail = if t >= 0.03 { (-(t - 0.03) * 12.0 / dm).exp() * 0.7 } else { 0.7 };
                self.f1.set(1200.0 * sp, 0.4, sr);
                let n = self.f1.process(self.rng.bi()).1;
                (n * (env + if t >= 0.03 { tail } else { 0.0 }) * 2.0, t > 0.03 && tail < 0.0005)
            }
            Drum::Hh | Drum::Oh | Drum::Cy => {
                let mut m = 0.0;
                for (i, hf) in HAT_FREQS.iter().enumerate() {
                    self.ph[i] = (self.ph[i] + hf * 1.8 * sp * self.dt).fract();
                    m += if self.ph[i] < 0.5 { 1.0 } else { -1.0 };
                }
                let x = m / 6.0 * 0.6 + self.rng.bi() * 0.4;
                let (fc, rate) = match d {
                    Drum::Hh => (7500.0, 50.0),
                    Drum::Oh => (7000.0, 6.0),
                    _ => (5500.0, 2.2),
                };
                self.f1.set(fc, 0.3, sr);
                let env = (-t * rate / dm).exp();
                (self.f1.process(x).2 * env * 0.9, env < 0.0005)
            }
            Drum::Sh => {
                self.f1.set(6500.0 * sp, 0.3, sr);
                let env = (t / 0.008).min(1.0) * (-t * 28.0 / dm).exp();
                (self.f1.process(self.rng.bi()).1 * env * 1.5, t > 0.01 && env < 0.0005)
            }
            Drum::Rim => {
                self.f1.set(2000.0, 0.0, sr);
                let n = self.f1.process(self.rng.bi()).2 * (-t * 150.0).exp() * 0.3;
                let s = (t * 1650.0 * sp * TAU).sin() * (-t * 80.0 / dm).exp() * 0.5
                    + (t * 520.0 * sp * TAU).sin() * (-t * 60.0 / dm).exp() * 0.4;
                (s + n, t > 0.25 * dm)
            }
            Drum::Lt | Drum::Mt | Drum::Ht => {
                let base = match d {
                    Drum::Lt => 85.0,
                    Drum::Mt => 125.0,
                    _ => 180.0,
                };
                let f = base * sp * (1.0 + 0.5 * (-t * 18.0).exp());
                self.ph[0] = (self.ph[0] + f * self.dt).fract();
                let amp = (-t * 7.0 / dm).exp();
                ((self.ph[0] * TAU).sin() * amp, amp < 0.0005)
            }
            Drum::Bd808 => {
                // Sinus qui tombe vite d'une octave, longue queue : la « basse » du hip-hop / trap.
                let f = (49.0 + 70.0 * (-t * 38.0).exp()) * sp;
                self.ph[0] = (self.ph[0] + f * self.dt).fract();
                let amp = (-t * 1.4 / dm).exp() * (t / 0.002).min(1.0);
                let click = self.rng.bi() * (-t * 400.0).exp() * 0.15;
                (((self.ph[0] * TAU).sin() * amp * 1.3).tanh() + click, t > 0.01 && amp < 0.0005)
            }
            Drum::Rd => {
                // Cymbale ride : partiels métalliques aigus + « ping » de cloche, longue décroissance.
                let mut m = 0.0;
                for (i, hf) in HAT_FREQS.iter().enumerate() {
                    self.ph[i] = (self.ph[i] + hf * 4.1 * sp * self.dt).fract();
                    m += if self.ph[i] < 0.5 { 1.0 } else { -1.0 };
                }
                self.ph[6] = (self.ph[6] + 3200.0 * sp * self.dt).fract();
                let bell = (self.ph[6] * TAU).sin() * (-t * 6.0 / dm).exp() * 0.25;
                self.f1.set(8000.0 * sp, 0.25, sr);
                let env = (-t * 3.0 / dm).exp();
                ((self.f1.process(m / 6.0 * 0.7 + self.rng.bi() * 0.3).2 * env + bell) * 0.6, env < 0.0005)
            }
            Drum::Cl => {
                let env = (-t * 45.0 / dm).exp();
                ((t * 2500.0 * sp * TAU).sin() * env * 0.7, env < 0.0005)
            }
            Drum::Cb => {
                self.ph[0] = (self.ph[0] + 560.0 * sp * self.dt).fract();
                self.ph[1] = (self.ph[1] + 845.0 * sp * self.dt).fract();
                let sq = |p: f32| if p < 0.5 { 1.0 } else { -1.0 };
                let x = (sq(self.ph[0]) + sq(self.ph[1])) * 0.5;
                self.f1.set(2600.0 * sp, 0.5, sr);
                let env = (-t * 10.0 / dm).exp();
                (self.f1.process(x).1 * env * 1.2, env < 0.0005)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp_voice(begin: f32, end: f32, speed: f32) -> (Voice, Vec<f32>) {
        let data: Vec<f32> = (0..1000).map(|i| i as f32 / 1000.0).collect();
        let s = Arc::new(SampleData { data, sr: 48000.0 });
        let mut v = Voice::new(48000.0, 1);
        let p = VoiceParams { gain: 1.0, lpf: 20000.0, speed, begin, end, gate: 1.0, ..Default::default() };
        v.start(Kind::Sample, Some(s), 0, 1, 0.0, p);
        let mut out = Vec::new();
        while v.active && out.len() < 5000 {
            out.push(v.render());
        }
        (v, out)
    }

    #[test]
    fn portion_de_sample() {
        let (_, out) = ramp_voice(0.5, 0.75, 1.0);
        assert!((out[0] - 0.5).abs() < 0.002, "début {}", out[0]);
        assert!((out.len() as i32 - 250).abs() <= 2, "longueur {}", out.len());
    }

    #[test]
    fn portion_a_l_envers() {
        let (_, out) = ramp_voice(0.25, 0.5, -1.0);
        assert!(out[0] > 0.49 && out[0] < 0.5, "début {}", out[0]);
        assert!(out[out.len() - 2] < 0.26);
    }
}
