//! Détection de la tonalité d'un morceau, pour le mixage harmonique (roue de Camelot).
//!
//! Chaîne : sous-échantillonnage à ~11 kHz (FIR en sinus cardinal fenêtré, calculé seulement
//! pour les trames analysées) ; au plus 256 trames de 8192 points (~0,74 s, résolution ~1,35 Hz,
//! assez fine pour séparer les demi-tons dès C2) réparties sur tout le morceau ; FFT radix 2
//! maison, deux trames réelles par FFT complexe ; pics spectraux interpolés entre C2 et C7,
//! repliés sur une octave au dixième de demi-ton (profil de hauteur, façon HPCP) ; accordage
//! estimé par moyenne circulaire des écarts au demi-ton (morceaux à A = 432..448 Hz) ;
//! chromagramme à 12 classes ; corrélation avec les 24 profils de tonalité.
//!
//! La FFT plutôt qu'un banc de Goertzel : 60 demi-tons × plusieurs cases par demi-ton coûteraient
//! plus cher qu'une FFT, et les pics interpolés donnent l'accordage gratuitement.
//!
//! Profils : Krumhansl-Kessler (robustes sur l'audio, où les harmoniques brouillent les
//! profils « symboliques » plus pointus comme ceux de Temperley), le profil mineur étant adapté
//! au mineur naturel (éolien) qui domine la house et la techno : septième mineure renforcée,
//! sensible affaiblie, dans l'esprit des profils EDM de Faraldo et de KeyFinder.
//! Uniquement `std`, ne panique jamais.

use std::f64::consts::PI;

/// Tonalité détectée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// Tonique : 0 = C … 11 = B.
    pub tonic: u8,
    /// Mode mineur (sinon majeur).
    pub minor: bool,
    /// 0..1 : netteté de la tonalité trouvée (corrélation et écart avec la deuxième).
    pub confidence: f32,
}

/// Noms usuels des DJ (bémols partout sauf F#, comme sur la roue de Camelot).
const MAJOR_NAMES: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
const MINOR_NAMES: [&str; 12] = ["Cm", "Dbm", "Dm", "Ebm", "Em", "Fm", "F#m", "Gm", "Abm", "Am", "Bbm", "Bm"];

impl Key {
    /// Numéro (1..=12) sur la roue de Camelot.
    fn number(&self) -> u8 {
        let major = if self.minor { (self.tonic % 12 + 3) % 12 } else { self.tonic % 12 };
        // Un pas sur la roue = une quinte ; C majeur = 8B.
        (major * 7 + 7) % 12 + 1
    }

    /// Code Camelot : « 8A » = A mineur, « 8B » = C majeur, « 1A » = Ab mineur…
    pub fn camelot(&self) -> String {
        format!("{}{}", self.number(), if self.minor { 'A' } else { 'B' })
    }

    /// Nom usuel : « Am », « C », « F#m », « Bb »…
    pub fn name(&self) -> String {
        let t = usize::from(self.tonic % 12);
        (if self.minor { MINOR_NAMES[t] } else { MAJOR_NAMES[t] }).to_string()
    }

    /// Inverse de [`Key::camelot`] (insensible à la casse, « 8a »), confiance 1.
    pub fn from_camelot(s: &str) -> Option<Key> {
        let s = s.trim();
        let letter = s.chars().last()?;
        let minor = match letter.to_ascii_uppercase() {
            'A' => true,
            'B' => false,
            _ => return None,
        };
        let n: u8 = s[..s.len() - letter.len_utf8()].trim().parse().ok()?;
        if !(1..=12).contains(&n) {
            return None;
        }
        // Nombre de quintes depuis C, puis tonique majeure ; la relative mineure est 3 demi-tons sous.
        let major = ((n + 4) % 12) * 7 % 12;
        let tonic = if minor { (major + 9) % 12 } else { major };
        Some(Key { tonic, minor, confidence: 1.0 })
    }

    /// Mixable sans dissonance : même tonalité, ±1 sur la roue avec la même lettre,
    /// ou même numéro avec l'autre lettre (relative).
    pub fn compatible(&self, other: &Key) -> bool {
        let (a, b) = (self.number(), other.number());
        if self.minor == other.minor { matches!((a + 12 - b) % 12, 0 | 1 | 11) } else { a == b }
    }

    /// La même tonalité, `semis` demi-tons plus haut (négatif : plus bas).
    pub fn transpose(&self, semis: i32) -> Key {
        Key { tonic: (self.tonic as i32 + semis).rem_euclid(12) as u8, ..*self }
    }

    /// La gamme (intervalles depuis la tonique) : majeure, ou mineure naturelle.
    pub fn scale(&self) -> [i32; 7] {
        if self.minor { [0, 2, 3, 5, 7, 8, 10] } else { [0, 2, 4, 5, 7, 9, 11] }
    }

    /// Une tonalité écrite par un DJ : « Am », « F#m », « Bb », « c#min », ou en Camelot (« 8A »).
    pub fn parse(s: &str) -> Option<Key> {
        let s = s.trim();
        if let Some(k) = Key::from_camelot(s) {
            return Some(k);
        }
        let low = s.to_ascii_lowercase();
        let mut chars = low.chars();
        let base = match chars.next()? {
            'c' => 0i32,
            'd' => 2,
            'e' => 4,
            'f' => 5,
            'g' => 7,
            'a' => 9,
            'b' => 11,
            _ => return None,
        };
        let rest = chars.as_str();
        let (shift, rest) = match rest.chars().next() {
            Some('#') => (1, &rest[1..]),
            Some('b') => (-1, &rest[1..]),
            _ => (0, rest),
        };
        let minor = match rest {
            "" | "maj" | "major" | "dur" => false,
            "m" | "min" | "minor" | "moll" => true,
            _ => return None,
        };
        Some(Key { tonic: (base + shift).rem_euclid(12) as u8, minor, confidence: 1.0 })
    }

    /// Key sync : la transposition de `self` (−2 … +2 demi-tons) qui se mixe le mieux après `playing`.
    /// À note égale, la plus petite (0 si rien ne s'améliore).
    pub fn best_shift(&self, playing: &Key) -> (i32, f32) {
        let mut best = (0, playing.mix_score(self));
        for s in [1, -1, 2, -2] {
            let sc = playing.mix_score(&self.transpose(s));
            if sc > best.1 + 1e-6 {
                best = (s, sc);
            }
        }
        best
    }

    /// Note de mix vers `next` (0 … 1) : même tonalité 1, voisine ou relative 0.85,
    /// « energy boost » (+2 sur la roue) 0.5, le reste 0.1.
    pub fn mix_score(&self, next: &Key) -> f32 {
        let (a, b) = (self.number(), next.number());
        let d = (b + 12 - a) % 12;
        match (self.minor == next.minor, d) {
            (true, 0) => 1.0,
            (true, 1 | 11) | (false, 0) => 0.85,
            (true, 2) => 0.5,
            _ => 0.1,
        }
    }
}

/// Fréquence d'échantillonnage visée après sous-échantillonnage (Hz).
const TARGET_SR: f64 = 11025.0;
/// Taille des trames (points) : ~0,74 s à 11 kHz.
const N: usize = 8192;
/// Nombre maximal de trames analysées (réparties sur tout le morceau).
const MAX_FRAMES: usize = 256;
/// Bande analysée : un peu sous C2 (65,4 Hz) jusqu'un peu au-dessus de C7 (2093 Hz).
const F_LO: f64 = 63.5;
const F_HI: f64 = 2150.0;
/// Sous-cases par demi-ton du profil de hauteur replié.
const SUB: usize = 10;
/// C0 en Hz (A4 = 440 Hz).
const C0: f64 = 16.351_597_831_287_414;
/// Pics retenus : au-dessus de ce rapport au pic le plus fort de la trame (-40 dB).
const PEAK_REL: f32 = 0.01;
/// Trame ignorée si son pic le plus fort est sous ce niveau (sinus d'amplitude ~1e-4).
const SILENCE: f32 = 0.2;
/// Coefficient de variation minimal du chromagramme (sinon : bruit, pas de tonalité).
const MIN_CV: f64 = 0.3;
/// Corrélation minimale avec le meilleur profil.
const MIN_R: f64 = 0.5;

/// Profils de tonalité (degrés depuis la tonique) : Krumhansl-Kessler majeur, et mineur
/// naturel adapté à la musique électronique (♭7 renforcée, sensible affaiblie).
const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 4.10, 2.40];

/// Tonalité d'un signal mono à `sr` Hz ; `None` si silence ou pas de contenu tonal.
pub fn detect(mono: &[f32], sr: f32) -> Option<Key> {
    let chroma = chroma(mono, sr)?;
    let mean = chroma.iter().sum::<f64>() / 12.0;
    let sd = (chroma.iter().map(|&c| (c - mean).powi(2)).sum::<f64>() / 12.0).sqrt();
    if sd / mean < MIN_CV {
        return None;
    }

    // Corrélation avec les 24 profils.
    let mut scores: Vec<(f64, u8, bool)> = Vec::with_capacity(24);
    for minor in [false, true] {
        let prof = if minor { &MINOR } else { &MAJOR };
        for t in 0..12u8 {
            let rot: [f64; 12] = std::array::from_fn(|i| chroma[(usize::from(t) + i) % 12]);
            scores.push((pearson(&rot, prof), t, minor));
        }
    }
    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (r1, tonic, minor) = scores[0];
    let r2 = scores[1].0;
    if r1.is_nan() || r1 < MIN_R {
        return None;
    }
    let confidence = (r1.clamp(0.0, 1.0) * ((r1 - r2) / 0.1).clamp(0.0, 1.0).sqrt()) as f32;
    Some(Key { tonic, minor, confidence })
}

/// Chromagramme d'un signal mono (énergie des 12 classes de hauteur, C = 0), corrigé de
/// l'accordage ; `None` si silence.
pub fn chroma(mono: &[f32], sr: f32) -> Option<[f64; 12]> {
    let sr = f64::from(sr);
    if !(sr.is_finite() && sr >= 1000.0) {
        return None;
    }
    let d = ((sr / TARGET_SR).round() as usize).max(1);
    let srd = sr / d as f64;
    let len = mono.len() / d;
    if len < N / 4 {
        return None;
    }
    let h = lowpass(d);
    let fft = Fft::new(N);
    let win: Vec<f32> = (0..N).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / N as f64).cos()) as f32).collect();
    let klo = ((F_LO * N as f64 / srd).floor() as usize).max(2);
    let khi = ((F_HI.min(0.45 * srd) * N as f64 / srd).ceil() as usize).min(N / 2 - 2);
    if klo >= khi {
        return None;
    }

    // Débuts des trames (dans le signal sous-échantillonné), régulièrement espacés.
    let starts: Vec<usize> = if len <= N {
        vec![0]
    } else {
        let count = ((len - N) / (N / 2) + 1).clamp(2, MAX_FRAMES);
        (0..count).map(|i| i * (len - N) / (count - 1)).collect()
    };

    let mut fine = [0.0f64; 12 * SUB];
    let (mut re, mut im) = (vec![0.0f32; N], vec![0.0f32; N]);
    let mut mag = vec![0.0f32; khi + 2];
    let mut frames = 0usize;
    for pair in starts.chunks(2) {
        decimate(mono, &h, d, pair[0], &win, &mut re);
        match pair.get(1) {
            Some(&s) => decimate(mono, &h, d, s, &win, &mut im),
            None => im.fill(0.0),
        }
        fft.run(&mut re, &mut im);
        // Séparation des deux spectres réels : A = (Z[k] + Z*[N-k]) / 2, B = (Z[k] - Z*[N-k]) / 2i.
        for which in 0..pair.len() {
            for (k, m) in mag.iter_mut().enumerate().skip(klo - 1) {
                let (zr, zi, wr, wi) = (re[k], im[k], re[N - k], im[N - k]);
                let (x, y) = if which == 0 { (zr + wr, zi - wi) } else { (zi + wi, wr - zr) };
                *m = 0.5 * (x * x + y * y).sqrt();
            }
            if frame_profile(&mag, klo, khi, srd, &mut fine) {
                frames += 1;
            }
        }
    }
    if frames == 0 {
        return None;
    }

    // Accordage : moyenne circulaire de la position des pics dans le demi-ton.
    let (mut sx, mut sy) = (0.0, 0.0);
    for (k, &v) in fine.iter().enumerate() {
        let a = 2.0 * PI * (k % SUB) as f64 / SUB as f64;
        sx += v * a.cos();
        sy += v * a.sin();
    }
    let tuning = if sx.hypot(sy) > 1e-12 { sy.atan2(sx) / (2.0 * PI) } else { 0.0 };

    // Chromagramme : chaque sous-case vers le demi-ton le plus proche (fenêtre cos²).
    let mut chroma = [0.0f64; 12];
    for (k, &v) in fine.iter().enumerate() {
        let p = (k as f64 / SUB as f64 - tuning).rem_euclid(12.0);
        let c = p.round();
        let w = (PI * (p - c)).cos().powi(2);
        chroma[(c as usize) % 12] += v * w;
    }
    let mean = chroma.iter().sum::<f64>() / 12.0;
    if !mean.is_finite() || mean <= 1e-12 {
        return None;
    }
    Some(chroma)
}

/// Corrélation de Pearson entre deux vecteurs de 12 valeurs.
fn pearson(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let (ma, mb) = (a.iter().sum::<f64>() / 12.0, b.iter().sum::<f64>() / 12.0);
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        let (x, y) = (x - ma, y - mb);
        sab += x * y;
        saa += x * x;
        sbb += y * y;
    }
    let den = (saa * sbb).sqrt();
    if den > 1e-20 { sab / den } else { 0.0 }
}

/// Ajoute au profil replié les pics d'une trame (normalisée à une somme de 1).
/// `false` si la trame est silencieuse.
fn frame_profile(mag: &[f32], klo: usize, khi: usize, srd: f64, fine: &mut [f64; 12 * SUB]) -> bool {
    let max = mag[klo..=khi].iter().fold(0.0f32, |a, &b| if b.is_finite() { a.max(b) } else { a });
    if max < SILENCE {
        return false;
    }
    let thr = max * PEAK_REL;
    let mut local = [0.0f64; 12 * SUB];
    let mut total = 0.0;
    for k in klo..=khi {
        let (a, b, c) = (mag[k - 1], mag[k], mag[k + 1]);
        if !(b > thr && b > a && b >= c && b.is_finite()) {
            continue;
        }
        // Interpolation parabolique sur le log de l'amplitude.
        let (la, lb, lc) = (f64::from(a.max(1e-20)).ln(), f64::from(b).ln(), f64::from(c.max(1e-20)).ln());
        let den = la - 2.0 * lb + lc;
        let dk = if den.abs() > 1e-12 { (0.5 * (la - lc) / den).clamp(-0.5, 0.5) } else { 0.0 };
        let amp = (lb - 0.25 * (la - lc) * dk).exp();
        let f = (k as f64 + dk) * srd / N as f64;
        if !(F_LO..=F_HI).contains(&f) || !amp.is_finite() {
            continue;
        }
        let pos = (12.0 * (f / C0).log2() * SUB as f64).rem_euclid((12 * SUB) as f64);
        let i0 = pos.floor() as usize % (12 * SUB);
        let fr = pos - pos.floor();
        local[i0] += amp * (1.0 - fr);
        local[(i0 + 1) % (12 * SUB)] += amp * fr;
        total += amp;
    }
    if !(total > 0.0 && total.is_finite()) {
        return false;
    }
    for (g, l) in fine.iter_mut().zip(local) {
        *g += l / total;
    }
    true
}

/// Passe-bas anti-repliement (sinus cardinal, fenêtre de Blackman, 12·d + 1 coefficients,
/// coupure à la nouvelle fréquence de Nyquist) : ce qui se replie tombe au-dessus de C7,
/// hors de la bande analysée.
fn lowpass(d: usize) -> Vec<f32> {
    if d <= 1 {
        return vec![1.0];
    }
    let taps = 12 * d + 1;
    let m = (taps - 1) as f64 / 2.0;
    let fc = 0.5 / d as f64;
    let h: Vec<f64> = (0..taps)
        .map(|i| {
            let x = i as f64 - m;
            let sinc = if x == 0.0 { 2.0 * fc } else { (2.0 * PI * fc * x).sin() / (PI * x) };
            let t = 2.0 * PI * i as f64 / (taps - 1) as f64;
            sinc * (0.42 - 0.5 * t.cos() + 0.08 * (2.0 * t).cos())
        })
        .collect();
    let s: f64 = h.iter().sum();
    h.iter().map(|&v| (v / s) as f32).collect()
}

/// Trame fenêtrée de `N` échantillons sous-échantillonnés commençant à `start` (complétée de
/// zéros au-delà de la fin). Les valeurs non finies ou démesurées sont neutralisées.
fn decimate(x: &[f32], h: &[f32], d: usize, start: usize, win: &[f32], out: &mut [f32]) {
    let half = h.len() / 2;
    for (j, (o, &w)) in out.iter_mut().zip(win).enumerate() {
        let c = (start + j) * d;
        let v = match c.checked_sub(half) {
            Some(a) if a + h.len() <= x.len() => {
                let v: f32 = x[a..a + h.len()].iter().zip(h).map(|(s, k)| s * k).sum();
                if v.is_finite() && v.abs() < 1e3 { v } else { sane_dot(x, h, c as isize - half as isize) }
            }
            _ => sane_dot(x, h, c as isize - half as isize),
        };
        *o = v * w;
    }
}

/// Produit scalaire `h · x[a..]` avec bords à zéro et échantillons assainis.
fn sane_dot(x: &[f32], h: &[f32], a: isize) -> f32 {
    h.iter()
        .enumerate()
        .filter_map(|(t, &k)| {
            let i = usize::try_from(a + t as isize).ok()?;
            let s = *x.get(i)?;
            Some(k * if s.is_finite() { s.clamp(-1e3, 1e3) } else { 0.0 })
        })
        .sum()
}

/// FFT complexe radix 2, sur place (taille puissance de 2).
struct Fft {
    n: usize,
    rev: Vec<usize>,
    /// exp(-2iπk/n) pour k < n/2.
    tw: Vec<(f32, f32)>,
}

impl Fft {
    fn new(n: usize) -> Fft {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (usize::BITS - bits) }).collect();
        let tw = (0..n / 2)
            .map(|k| {
                let a = -2.0 * PI * k as f64 / n as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        Fft { n, rev, tw }
    }

    fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        if re.len() != n || im.len() != n {
            return;
        }
        for i in 0..n {
            let j = self.rev[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                let (r0, r1) = re[start..start + len].split_at_mut(half);
                let (i0, i1) = im[start..start + len].split_at_mut(half);
                let pairs = r0.iter_mut().zip(i0.iter_mut()).zip(r1.iter_mut().zip(i1.iter_mut()));
                for (k, ((ar, ai), (br, bi))) in pairs.enumerate() {
                    let (wr, wi) = self.tw[k * step];
                    let xr = *br * wr - *bi * wi;
                    let xi = *br * wi + *bi * wr;
                    *br = *ar - xr;
                    *bi = *ai - xi;
                    *ar += xr;
                    *ai += xi;
                }
            }
            len <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 44100.0;
    /// 120 BPM : une mesure = 2 s, un temps = 0,5 s.
    const BEAT: f64 = 0.5;

    /// Générateur pseudo-aléatoire déterministe (xorshift), sortie dans [-1, 1).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        }
    }

    /// Ajoute le son `f(t local)` à l'instant `t`, pendant `len` secondes.
    fn add(buf: &mut [f32], t: f64, len: f64, mut f: impl FnMut(f64) -> f32) {
        let s0 = (t * f64::from(SR)).round().max(0.0) as usize;
        let s1 = (s0 + (len * f64::from(SR)) as usize).min(buf.len());
        for (i, o) in buf.iter_mut().enumerate().take(s1).skip(s0) {
            *o += f((i - s0) as f64 / f64::from(SR));
        }
    }

    /// Note à `nh` harmoniques (amplitude 1/h), attaque 10 ms, relâchement 40 ms.
    fn note(b: &mut [f32], t: f64, len: f64, hz: f64, amp: f32, nh: u32) {
        add(b, t, len, |x| {
            let env = (x / 0.01).min(1.0).min((len - x) / 0.04).max(0.0);
            let s: f64 = (1..=nh).map(|h| (2.0 * PI * hz * f64::from(h) * x).sin() / f64::from(h)).sum();
            amp * (env * s) as f32
        });
    }
    fn kick(b: &mut [f32], t: f64) {
        add(b, t, 0.3, |x| {
            let ph = 2.0 * PI * (50.0 * x + 100.0 / 30.0 * (1.0 - (-30.0 * x).exp()));
            0.6 * (ph.sin() * (-x / 0.12).exp()) as f32
        });
    }
    fn hat(b: &mut [f32], rng: &mut Rng, t: f64) {
        let mut last = 0.0;
        add(b, t, 0.08, |x| {
            let v = rng.next();
            let o = v - last;
            last = v;
            0.15 * o * (-x / 0.02).exp() as f32
        });
    }

    fn hz(midi: i32, a4: f64) -> f64 {
        a4 * 2f64.powf(f64::from(midi - 69) / 12.0)
    }

    /// Morceau synthétique à 120 BPM : une mesure par accord de `prog` ((degré en demi-tons
    /// depuis la tonique, accord mineur ?), en boucle), nappe en octave 4, basse en croches
    /// (fondamentale de l'accord au temps 1, tonique ailleurs), grosse caisse et charleston.
    fn track(tonic: u8, prog: &[(i32, bool)], a4: f64, secs: f64) -> Vec<f32> {
        let mut b = vec![0.0f32; (secs * f64::from(SR)) as usize];
        let mut rng = Rng(0x9E37_79B9 ^ u64::from(tonic));
        let t0 = i32::from(tonic);
        let bars = (secs / (4.0 * BEAT)).ceil() as usize;
        for bar in 0..bars {
            let t = bar as f64 * 4.0 * BEAT;
            let (deg, minor) = prog[bar % prog.len()];
            let root = 60 + (t0 + deg).rem_euclid(12);
            for iv in [0, if minor { 3 } else { 4 }, 7] {
                note(&mut b, t, 4.0 * BEAT, hz(root + iv, a4), 0.08, 6);
            }
            for e in 0..8 {
                let te = t + e as f64 * BEAT / 2.0;
                let m = if e == 0 { 36 + (t0 + deg).rem_euclid(12) } else { 36 + t0 };
                if e == 0 || e % 2 == 1 {
                    note(&mut b, te, BEAT / 2.0 * 0.9, hz(m, a4), 0.2, 5);
                }
                if e % 2 == 0 {
                    kick(&mut b, te);
                } else {
                    hat(&mut b, &mut rng, te);
                }
            }
        }
        b
    }

    const MIN_PROG_A: [(i32, bool); 4] = [(0, true), (8, false), (10, false), (0, true)];
    const MIN_PROG_B: [(i32, bool); 4] = [(0, true), (5, true), (7, true), (0, true)];
    const MAJ_PROG_A: [(i32, bool); 4] = [(0, false), (7, false), (9, true), (5, false)];
    const MAJ_PROG_B: [(i32, bool); 4] = [(0, false), (5, false), (7, false), (0, false)];

    fn check(sig: &[f32], expected: &str) -> Key {
        let k = detect(sig, SR).expect("tonalité attendue");
        eprintln!("attendu {expected} → {} ({}) {k:?}", k.name(), k.camelot());
        assert_eq!(k.name(), expected, "{k:?}");
        k
    }

    #[test]
    fn la_mineur() {
        let _cpu = crate::heavy_test();
        check(&track(9, &MIN_PROG_A, 440.0, 8.0), "Am");
    }

    #[test]
    fn do_majeur() {
        let _cpu = crate::heavy_test();
        check(&track(0, &MAJ_PROG_A, 440.0, 8.0), "C");
    }

    #[test]
    fn fa_diese_mineur() {
        let _cpu = crate::heavy_test();
        check(&track(6, &MIN_PROG_B, 440.0, 8.0), "F#m");
    }

    #[test]
    fn mi_bemol_majeur() {
        let _cpu = crate::heavy_test();
        check(&track(3, &MAJ_PROG_B, 440.0, 8.0), "Eb");
    }

    #[test]
    fn toutes_les_tonalites_transposees() {
        let _cpu = crate::heavy_test();
        let mut fails = Vec::new();
        for tonic in 0..12u8 {
            for (minor, prog) in [(true, &MIN_PROG_A), (true, &MIN_PROG_B), (false, &MAJ_PROG_A), (false, &MAJ_PROG_B)] {
                let k = detect(&track(tonic, prog, 440.0, 8.0), SR);
                let want = Key { tonic, minor, confidence: 1.0 };
                if k.is_none_or(|k| k.tonic != tonic || k.minor != minor) {
                    fails.push(format!("{} → {:?}", want.name(), k.map(|k| k.name())));
                }
            }
        }
        assert!(fails.is_empty(), "{fails:?}");
    }

    #[test]
    fn accordage_decale() {
        let _cpu = crate::heavy_test();
        // A = 446 Hz (+24 cents) puis 434 Hz (-24 cents).
        check(&track(7, &MIN_PROG_A, 446.0, 8.0), "Gm");
        check(&track(10, &MAJ_PROG_B, 434.0, 8.0), "Bb");
    }

    #[test]
    fn transposition_et_key_sync() {
        let k = |s: &str| Key::from_camelot(s).unwrap();
        // +1 demi-ton = +7 sur la roue (une quinte = 1 pas, un demi-ton = 7 pas).
        assert_eq!(k("8A").transpose(1).camelot(), "3A");
        assert_eq!(k("8A").transpose(-1).camelot(), "1A");
        assert_eq!(k("8B").transpose(12).camelot(), "8B");
        assert_eq!(k("8B").transpose(2).camelot(), "10B");
        // Am (8A) joue, F#m (11A) est chargé : parmi −2 … +2, le meilleur est −2 → Em (9A), voisin de 8A.
        assert_eq!(k("11A").best_shift(&k("8A")), (-2, 0.85));
        // Déjà compatible : on ne touche à rien.
        assert_eq!(k("9A").best_shift(&k("8A")), (0, 0.85));
        assert_eq!(k("8A").best_shift(&k("8A")), (0, 1.0));
        // Un demi-ton suffit : Bbm (3A) → −1 → Am (8A).
        assert_eq!(k("3A").best_shift(&k("8A")), (-1, 1.0));
    }

    #[test]
    fn camelot_aller_retour() {
        let _cpu = crate::heavy_test();
        for tonic in 0..12u8 {
            for minor in [false, true] {
                let k = Key { tonic, minor, confidence: 1.0 };
                assert_eq!(Key::from_camelot(&k.camelot()), Some(k));
                assert_eq!(Key::from_camelot(&k.camelot().to_lowercase()), Some(k));
            }
        }
        let k = |s: &str| Key::from_camelot(s).map(|k| k.name());
        assert_eq!(k("8A").as_deref(), Some("Am"));
        assert_eq!(k("8B").as_deref(), Some("C"));
        assert_eq!(k("11B").as_deref(), Some("A"));
        assert_eq!(k("1A").as_deref(), Some("Abm"));
        assert_eq!(k("11a").as_deref(), Some("F#m"));
        assert_eq!(k("5b").as_deref(), Some("Eb"));
        assert_eq!(k("12A").as_deref(), Some("Dbm"));
        for bad in ["", "A", "0A", "13B", "8C", "xB", "8", "-1A", "é"] {
            assert_eq!(Key::from_camelot(bad), None, "{bad}");
        }
    }

    #[test]
    fn compatibilite() {
        let _cpu = crate::heavy_test();
        let k = |s: &str| Key::from_camelot(s).expect(s);
        let am = k("8A");
        for ok in ["8A", "7A", "9A", "8B"] {
            assert!(am.compatible(&k(ok)), "{ok}");
        }
        for ko in ["6A", "10A", "7B", "9B", "2A", "3B"] {
            assert!(!am.compatible(&k(ko)), "{ko}");
        }
        // La roue boucle : 12 ↔ 1.
        assert!(k("12B").compatible(&k("1B")));
        assert!(k("1A").compatible(&k("12A")));
        assert!(!k("1A").compatible(&k("12B")));
    }

    #[test]
    fn silence_bruit_et_tampons_courts() {
        let _cpu = crate::heavy_test();
        assert_eq!(detect(&[], SR), None);
        assert_eq!(detect(&vec![0.0; 10 * SR as usize], SR), None);
        let mut rng = Rng(42);
        let noise: Vec<f32> = (0..(10.0 * SR) as usize).map(|_| 0.5 * rng.next()).collect();
        assert_eq!(detect(&noise, SR), None, "bruit blanc");
        let t = track(9, &MIN_PROG_A, 440.0, 3.0);
        for n in [1, 100, 1000, 4000, 9000, 20000, 40000, 100_000] {
            let _ = detect(&t[..n], SR);
        }
        let mut weird = t.clone();
        weird.iter_mut().step_by(7).for_each(|v| *v = f32::NAN);
        weird.iter_mut().step_by(11).for_each(|v| *v = 1e30);
        weird[5] = f32::INFINITY;
        let _ = detect(&weird, SR);
        let rates = [f32::NAN, 0.0, -44100.0, 1.0, 999.0, 1000.0, 8000.0, 22050.0, 48000.0, 96000.0, 192_000.0];
        for sr in rates.into_iter().chain([f32::INFINITY]) {
            let _ = detect(&t, sr);
        }
    }

    #[test]
    fn autres_frequences_d_echantillonnage() {
        let _cpu = crate::heavy_test();
        // Signal synthétisé pour être juste (A = 440 Hz) une fois lu à 48 kHz.
        let t = track(9, &MIN_PROG_A, 440.0 * 44100.0 / 48000.0, 8.0);
        let k = detect(&t, 48000.0).expect("tonalité attendue");
        assert_eq!(k.name(), "Am", "{k:?}");
    }

    #[test]
    fn duree_6_minutes() {
        let _cpu = crate::heavy_test();
        let base = track(2, &MIN_PROG_B, 440.0, 16.0);
        let s: Vec<f32> = base.iter().copied().cycle().take(360 * SR as usize).collect();
        let t = std::time::Instant::now();
        let k = detect(&s, SR);
        let dt = t.elapsed();
        eprintln!("6 min : {dt:?} → {k:?}");
        if !cfg!(debug_assertions) {
            assert!(dt.as_secs_f64() < 0.5, "{dt:?}");
        }
        assert_eq!(k.map(|k| k.name()).as_deref(), Some("Dm"));
    }
}
