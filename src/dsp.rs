//! Briques de traitement du signal : bruit, filtres, delay, reverb.
//! Rien ici n'alloue après la construction : tout est utilisable dans le thread audio.

use std::f32::consts::PI;

/// Générateur pseudo-aléatoire xorshift (rapide, sans allocation).
#[derive(Clone, Copy)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Rng(seed | 1)
    }
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    /// Uniforme dans [0, 1).
    pub fn uni(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }
    /// Uniforme dans [-1, 1).
    pub fn bi(&mut self) -> f32 {
        self.uni() * 2.0 - 1.0
    }
}

/// Hachage déterministe → [0, 1). Sert aux variations aléatoires reproductibles.
pub fn hash01(x: u64) -> f32 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

pub fn midi_to_hz(m: f32) -> f32 {
    440.0 * 2f32.powf((m - 69.0) / 12.0)
}

/// Correction PolyBLEP : réduit l'aliasing des ondes en dents de scie / carrées.
pub fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

/// Filtre à variable d'état (topologie TPT, Cytomic) : stable même modulé vite.
#[derive(Clone, Copy, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
    last_fc: f32,
    last_res: f32,
}

impl Svf {
    /// `res` de 0 (neutre) à 1 (très résonant).
    pub fn set(&mut self, fc: f32, res: f32, sr: f32) {
        if fc == self.last_fc && res == self.last_res && self.k != 0.0 {
            return;
        }
        self.last_fc = fc;
        self.last_res = res;
        let fc = fc.clamp(10.0, sr * 0.45);
        let g = (PI * fc / sr).tan();
        let k = (1.0 - res.clamp(0.0, 1.0) * 0.97) * std::f32::consts::SQRT_2;
        self.k = k;
        self.a1 = 1.0 / (1.0 + g * (g + k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
    }

    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }

    /// Renvoie (passe-bas, passe-bande, passe-haut).
    pub fn process(&mut self, v0: f32) -> (f32, f32, f32) {
        let v3 = v0 - self.ic2;
        let v1 = self.a1 * self.ic1 + self.a2 * v3;
        let v2 = self.ic2 + self.a2 * self.ic1 + self.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        (v2, v1, v0 - self.k * v1 - v2)
    }
}

/// Delay stéréo ping-pong, temps lissé (pas de craquement quand le BPM change).
/// Écho stéréo d'un deck (effet de transition) : répétitions calées sur le tempo,
/// un peu plus sombres à chaque passage.
pub struct Echo {
    l: Vec<f32>,
    r: Vec<f32>,
    w: usize,
    time: f32,
    lp: (f32, f32),
}

impl Echo {
    pub fn new(max_samples: usize) -> Self {
        Echo { l: vec![0.0; max_samples.max(4)], r: vec![0.0; max_samples.max(4)], w: 0, time: 0.0, lp: (0.0, 0.0) }
    }

    /// `target` : retard en échantillons ; `fb` : réinjection (0 … 0.9).
    pub fn process(&mut self, x: f32, y: f32, target: f32, fb: f32) -> (f32, f32) {
        let n = self.l.len();
        let target = target.clamp(1.0, (n - 2) as f32);
        if self.time <= 0.0 {
            self.time = target;
        } else {
            self.time += (target - self.time) * 0.0005;
        }
        let mut rp = self.w as f32 - self.time;
        if rp < 0.0 {
            rp += n as f32;
        }
        let i = rp as usize % n;
        let j = (i + 1) % n;
        let fr = rp - rp.floor();
        let ol = self.l[i] + (self.l[j] - self.l[i]) * fr;
        let or = self.r[i] + (self.r[j] - self.r[i]) * fr;
        self.lp.0 += (ol - self.lp.0) * 0.55 + ANTI_DENORMAL;
        self.lp.1 += (or - self.lp.1) * 0.55 + ANTI_DENORMAL;
        self.l[self.w] = x + self.lp.0 * fb;
        self.r[self.w] = y + self.lp.1 * fb;
        self.w = (self.w + 1) % n;
        (ol, or)
    }
}

/// Flanger stéréo d'un deck : un retard très court (0,5 … 5 ms) qui balaie, réinjecté.
pub struct Flanger {
    l: [f32; 1024],
    r: [f32; 1024],
    w: usize,
}

impl Default for Flanger {
    fn default() -> Self {
        Flanger { l: [0.0; 1024], r: [0.0; 1024], w: 0 }
    }
}

impl Flanger {
    /// `delay` : retard en échantillons (1 … 1000) ; `amt` : dosage (0 … 1).
    pub fn process(&mut self, x: f32, y: f32, delay: f32, amt: f32) -> (f32, f32) {
        let n = self.l.len();
        let d = delay.clamp(1.0, (n - 2) as f32);
        let mut rp = self.w as f32 - d;
        if rp < 0.0 {
            rp += n as f32;
        }
        let i = rp as usize % n;
        let j = (i + 1) % n;
        let fr = rp - rp.floor();
        let dl = self.l[i] + (self.l[j] - self.l[i]) * fr;
        let dr = self.r[i] + (self.r[j] - self.r[i]) * fr;
        // Réinjection : creux et bosses du filtre en peigne bien marqués (le « jet »).
        self.l[self.w] = x + dl * 0.6 * amt + ANTI_DENORMAL;
        self.r[self.w] = y + dr * 0.6 * amt + ANTI_DENORMAL;
        self.w = (self.w + 1) % n;
        let k = 0.5 * amt;
        (x * (1.0 - k) + dl * k, y * (1.0 - k) + dr * k)
    }
}

pub struct Delay {
    l: Vec<f32>,
    r: Vec<f32>,
    w: usize,
    time: f32,
    dl: f32,
    dr: f32,
}

impl Delay {
    pub fn new(max_samples: usize) -> Self {
        Delay { l: vec![0.0; max_samples], r: vec![0.0; max_samples], w: 0, time: 0.0, dl: 0.0, dr: 0.0 }
    }

    pub fn process(&mut self, x: f32, target: f32, fb: f32) -> (f32, f32) {
        let n = self.l.len();
        let target = target.clamp(1.0, (n - 2) as f32);
        if self.time <= 0.0 {
            self.time = target;
        } else {
            self.time += (target - self.time) * 0.0002;
        }
        let mut rp = self.w as f32 - self.time;
        if rp < 0.0 {
            rp += n as f32;
        }
        let i = rp as usize % n;
        let j = (i + 1) % n;
        let fr = rp - rp.floor();
        let ol = self.l[i] + (self.l[j] - self.l[i]) * fr;
        let or = self.r[i] + (self.r[j] - self.r[i]) * fr;
        // Léger passe-bas dans la boucle : les répétitions s'assombrissent.
        self.dl += (ol - self.dl) * 0.45 + ANTI_DENORMAL;
        self.dr += (or - self.dr) * 0.45 + ANTI_DENORMAL;
        self.l[self.w] = x + self.dr * fb;
        self.r[self.w] = self.dl * fb;
        self.w = (self.w + 1) % n;
        (ol, or)
    }
}

struct Comb {
    buf: Vec<f32>,
    idx: usize,
    store: f32,
}

impl Comb {
    fn process(&mut self, x: f32, fb: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.idx] = x + self.store * fb;
        self.idx = (self.idx + 1) % self.buf.len();
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    idx: usize,
}

impl Allpass {
    fn process(&mut self, x: f32) -> f32 {
        let b = self.buf[self.idx];
        self.buf[self.idx] = x + b * 0.5;
        self.idx = (self.idx + 1) % self.buf.len();
        b - x
    }
}

/// Reverb de type Freeverb (8 filtres en peigne + 4 passe-tout par canal).
pub struct Reverb {
    cl: Vec<Comb>,
    cr: Vec<Comb>,
    al: Vec<Allpass>,
    ar: Vec<Allpass>,
}

impl Reverb {
    pub fn new(sr: f32) -> Self {
        const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        const APS: [usize; 4] = [556, 441, 341, 225];
        const SPREAD: usize = 23;
        let s = sr / 44100.0;
        let sz = |n: usize| ((n as f32 * s) as usize).max(1);
        let comb = |n| Comb { buf: vec![0.0; sz(n)], idx: 0, store: 0.0 };
        let ap = |n| Allpass { buf: vec![0.0; sz(n)], idx: 0 };
        Reverb {
            cl: COMBS.iter().map(|&n| comb(n)).collect(),
            cr: COMBS.iter().map(|&n| comb(n + SPREAD)).collect(),
            al: APS.iter().map(|&n| ap(n)).collect(),
            ar: APS.iter().map(|&n| ap(n + SPREAD)).collect(),
        }
    }

    pub fn process(&mut self, x: f32) -> (f32, f32) {
        // Un soupçon de bruit continu évite les nombres dénormalisés (très lents) dans les queues.
        let inp = x * 0.015 + ANTI_DENORMAL;
        let (mut l, mut r) = (0.0, 0.0);
        for c in &mut self.cl {
            l += c.process(inp, 0.84, 0.25);
        }
        for c in &mut self.cr {
            r += c.process(inp, 0.84, 0.25);
        }
        for a in &mut self.al {
            l = a.process(l);
        }
        for a in &mut self.ar {
            r = a.process(r);
        }
        (l * 3.0, r * 3.0)
    }
}

/// Chorus stéréo : deux lignes à retard modulées en quadrature (épaissit, élargit).
pub struct Chorus {
    buf: [Vec<f32>; 2],
    w: usize,
    ph: f32,
}

impl Chorus {
    pub fn new(sr: f32) -> Chorus {
        let n = (sr * 0.05) as usize + 4; // 50 ms
        Chorus { buf: [vec![0.0; n], vec![0.0; n]], w: 0, ph: 0.0 }
    }

    pub fn process(&mut self, l: f32, r: f32, amount: f32, sr: f32) -> (f32, f32) {
        let n = self.buf[0].len();
        self.buf[0][self.w] = l;
        self.buf[1][self.w] = r;
        self.ph = (self.ph + 0.7 / sr).fract();
        let mut out = [0.0; 2];
        for (k, o) in out.iter_mut().enumerate() {
            let lfo = ((self.ph + k as f32 * 0.25) * std::f32::consts::TAU).sin();
            let d = (0.012 + 0.004 * lfo) * sr; // 8 à 16 ms
            let pos = self.w as f32 - d + n as f32;
            let (i, f) = (pos.floor() as usize, pos.fract());
            let b = &self.buf[k];
            *o = b[i % n] * (1.0 - f) + b[(i + 1) % n] * f;
        }
        self.w = (self.w + 1) % n;
        let a = amount.clamp(0.0, 1.0);
        // Le signal retardé de chaque côté vient de l'autre canal : élargit l'image.
        (l * (1.0 - 0.4 * a) + out[1] * 0.7 * a, r * (1.0 - 0.4 * a) + out[0] * 0.7 * a)
    }
}

/// Phaser : 4 passe-tout dont la fréquence balaie 300 Hz – 3 kHz, avec réinjection.
pub struct Phaser {
    z: [[f32; 4]; 2],
    fb: [f32; 2],
    ph: f32,
}

impl Phaser {
    pub fn new() -> Phaser {
        Phaser { z: [[0.0; 4]; 2], fb: [0.0; 2], ph: 0.0 }
    }

    pub fn process(&mut self, l: f32, r: f32, amount: f32, sr: f32) -> (f32, f32) {
        self.ph = (self.ph + 0.25 / sr).fract();
        self.process_at(l, r, amount, sr, self.ph)
    }

    /// Balayage piloté de l'extérieur : `ph` (0 … 1) avance au rythme voulu (calé sur les temps).
    pub fn process_at(&mut self, l: f32, r: f32, amount: f32, sr: f32, ph: f32) -> (f32, f32) {
        self.ph = ph;
        let mut out = [l, r];
        for (k, x) in out.iter_mut().enumerate() {
            // Les deux canaux balaient en décalé : effet plus large.
            let lfo = 0.5 + 0.5 * ((self.ph + k as f32 * 0.15) * std::f32::consts::TAU).sin();
            let fc = 300.0 * 10f32.powf(lfo);
            let t = (std::f32::consts::PI * fc / sr).tan();
            let c = (t - 1.0) / (t + 1.0);
            let mut y = *x + self.fb[k] * 0.5;
            for z in self.z[k].iter_mut() {
                let o = c * y + *z;
                *z = y - c * o + ANTI_DENORMAL;
                y = o;
            }
            self.fb[k] = y;
            let a = amount.clamp(0.0, 1.0) * 0.5;
            *x = *x * (1.0 - a) + y * a;
        }
        (out[0], out[1])
    }
}

pub const ANTI_DENORMAL: f32 = 1e-18;

/// Isolateur 3 bandes de table de mixage DJ (un canal).
///
/// Deux crossovers Linkwitz-Riley 24 dB/oct en cascade (basses | reste, puis
/// médiums | aigus) ; la bande basse passe aussi dans un passe-tout réglé sur le
/// 2e crossover pour rester en phase. Résultat : la somme des trois bandes est
/// plate en amplitude, et un kill coupe vraiment (> 40 dB à une octave).
#[derive(Default, Clone, Copy)]
pub struct Isolator {
    lp1: [Svf; 2],
    hp1: [Svf; 2],
    lp2: [Svf; 2],
    hp2: [Svf; 2],
    ap_lp: [Svf; 2],
    ap_hp: [Svf; 2],
}

/// Filtre Linkwitz-Riley d'ordre 4 = deux Butterworth d'ordre 2 en cascade.
fn lr4(f: &mut [Svf; 2], fc: f32, sr: f32, x: f32, high: bool) -> f32 {
    let mut y = x;
    for s in f.iter_mut() {
        s.set(fc, 0.0, sr);
        let (lo, _, hi) = s.process(y);
        y = if high { hi } else { lo };
    }
    y
}

impl Isolator {
    pub const LOW_HZ: f32 = 250.0;
    pub const HIGH_HZ: f32 = 2500.0;

    pub fn process(&mut self, x: f32, gains: [f32; 3], sr: f32) -> f32 {
        let (f1, f2) = (Self::LOW_HZ, Self::HIGH_HZ);
        let low0 = lr4(&mut self.lp1, f1, sr, x, false);
        let rest = lr4(&mut self.hp1, f1, sr, x, true);
        let mid = lr4(&mut self.lp2, f2, sr, rest, false);
        let high = lr4(&mut self.hp2, f2, sr, rest, true);
        let low = lr4(&mut self.ap_lp, f2, sr, low0, false) + lr4(&mut self.ap_hp, f2, sr, low0, true);
        low * gains[0] + mid * gains[1] + high * gains[2]
    }
}

/// Limiteur de crête stéréo avec anticipation (1,5 ms) : le gain baisse *avant*
/// que la crête n'arrive, au lieu d'écraser la forme d'onde.
pub struct Limiter {
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    need: Vec<f32>,
    i: usize,
    gain: f32,
    att: f32,
    rel: f32,
    thr: f32,
}

impl Limiter {
    pub fn new(sr: f32, thr: f32) -> Self {
        let n = ((sr * 0.0015) as usize).max(8);
        Limiter {
            buf_l: vec![0.0; n],
            buf_r: vec![0.0; n],
            need: vec![1.0; n],
            i: 0,
            gain: 1.0,
            att: 1.0 - (-1.0 / (sr * 0.0004)).exp(),
            rel: 1.0 - (-1.0 / (sr * 0.12)).exp(),
            thr,
        }
    }

    /// Gain appliqué en ce moment (1 = rien).
    pub fn gain(&self) -> f32 {
        self.gain
    }

    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        let target = if peak > self.thr { self.thr / peak } else { 1.0 };
        let (ol, or) = (self.buf_l[self.i], self.buf_r[self.i]);
        self.buf_l[self.i] = l;
        self.buf_r[self.i] = r;
        self.need[self.i] = target;
        self.i = (self.i + 1) % self.need.len();
        let want = self.need.iter().copied().fold(1.0f32, f32::min);
        let k = if want < self.gain { self.att } else { self.rel };
        self.gain += (want - self.gain) * k;
        (ol * self.gain, or * self.gain)
    }
}

/// Coupe la composante continue (décalage DC) qui mange la marge et fait claquer les coupures.
#[derive(Default, Clone, Copy)]
pub struct DcBlock {
    x1: f32,
    y1: f32,
}

impl DcBlock {
    pub fn process(&mut self, x: f32) -> f32 {
        let y = x - self.x1 + 0.9995 * self.y1;
        self.x1 = x;
        self.y1 = y;
        y
    }
}

/// Saturation douce : transparente sous 0.9, arrondit au-delà (évite l'écrêtage dur).
pub fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 { x } else { x.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flanger_dose() {
        let mut f = Flanger::default();
        let sig = |i: usize| (i as f32 * 0.07).sin() * 0.5;
        // Dosage nul : transparent.
        for i in 0..2000 {
            let (l, r) = f.process(sig(i), sig(i), 200.0, 0.0);
            assert!((l - sig(i)).abs() < 1e-3 && (r - sig(i)).abs() < 1e-3);
        }
        // À fond : le filtre en peigne change le signal, sans s'emballer.
        let mut diff = 0f32;
        let mut peak = 0f32;
        for i in 2000..10000 {
            let (l, _) = f.process(sig(i), sig(i), 45.0, 1.0);
            diff = diff.max((l - sig(i)).abs());
            peak = peak.max(l.abs());
        }
        assert!(diff > 0.05 && peak < 1.5, "{diff} {peak}");
    }

    #[test]
    fn echo_repetitions_au_bon_retard() {
        let mut e = Echo::new(48000);
        let mut out = Vec::new();
        for i in 0..4000 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            out.push(e.process(x, x, 1000.0, 0.5).0);
        }
        let peak = |a: usize| out[a - 5..a + 5].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak(1000) > 0.9, "1re répétition après 1000 échantillons");
        assert!(peak(2000) > 0.1 && peak(2000) < 0.5, "2e, plus faible : {}", peak(2000));
        assert!(peak(3000) < peak(2000));
        assert!(out[10..990].iter().all(|v| v.abs() < 1e-6), "rien avant le retard");
    }

    #[test]
    fn limiteur_tient_le_plafond() {
        let mut lim = Limiter::new(48000.0, 0.9);
        let mut max_out = 0f32;
        for i in 0..48000 {
            let x = (i as f32 * 0.05).sin() * 3.0; // +10 dB au-dessus du plafond
            let (l, r) = lim.process(x, -x);
            if i > 200 {
                max_out = max_out.max(l.abs()).max(r.abs());
            }
        }
        assert!(max_out <= 0.92, "crête {max_out}");
    }

    #[test]
    fn limiteur_transparent_sous_le_seuil() {
        let mut lim = Limiter::new(48000.0, 0.9);
        for i in 0..2000 {
            let x = (i as f32 * 0.05).sin() * 0.5;
            let (l, _) = lim.process(x, x);
            assert!((lim.gain() - 1.0).abs() < 1e-6);
            let _ = l;
        }
    }

    fn rms_through(freq: f32, gains: [f32; 3]) -> f32 {
        let mut iso = Isolator::default();
        let mut sum = 0.0;
        for i in 0..48000 {
            let y = iso.process((i as f32 * freq / 48000.0 * std::f32::consts::TAU).sin(), gains, 48000.0);
            if i > 4800 {
                sum += y * y;
            }
        }
        (sum / 43200.0).sqrt()
    }

    #[test]
    fn isolateur() {
        let neutral = rms_through(60.0, [1.0, 1.0, 1.0]);
        assert!((neutral - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01, "neutre {neutral}");
        for f in [100.0, 250.0, 700.0, 2500.0, 6000.0] {
            let n = rms_through(f, [1.0, 1.0, 1.0]);
            assert!((n - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.02, "neutre plat à {f} Hz : {n}");
        }
        assert!(rms_through(60.0, [0.0, 1.0, 1.0]) < 0.007, "kill basses à 60 Hz : < -40 dB");
        assert!(rms_through(10000.0, [1.0, 1.0, 0.0]) < 0.01, "kill aigus à 10 kHz : < -37 dB");
        let mid_kept = rms_through(8000.0, [0.0, 1.0, 1.0]);
        assert!((mid_kept - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.03, "le kill basses ne touche pas 8 kHz : {mid_kept}");
    }

    #[test]
    fn dc_supprime() {
        let mut dc = DcBlock::default();
        let mut y = 0.0;
        for _ in 0..48000 {
            y = dc.process(0.5);
        }
        assert!(y.abs() < 1e-3);
    }
}
