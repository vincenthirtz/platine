//! Détection du tempo et de la grille de temps (BPM, phase, premier temps de mesure).
//!
//! Chaîne : enveloppe d'attaques (flux d'énergie log sur 3 bandes, ~400 trames/s) ;
//! autocorrélation → candidats ; affinage du BPM par repliement (« folding ») de l'enveloppe
//! sur la période ; choix de l'octave (a priori log-gaussien + densité des temps) ; phase ;
//! temps 1 de la mesure par l'accent grave. Uniquement `std`, ne panique jamais.

use std::f64::consts::PI;

/// Grille de temps détectée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    /// Tempo en battements par minute.
    pub bpm: f64,
    /// Instant (secondes depuis le début du signal) d'un premier temps de mesure (downbeat), le plus tôt possible (>= 0).
    pub first_beat: f64,
    /// 0..1 : netteté du tempo trouvé (pic d'autocorrélation / bruit).
    pub confidence: f32,
}

/// Cadence visée de l'enveloppe d'attaques (trames/s).
const FRAME_RATE: f64 = 400.0;
/// A priori log-gaussien sur le tempo : centre (BPM) et écart-type (octaves).
const PRIOR_CENTER: f64 = 122.0;
const PRIOR_WIDTH: f64 = 1.0;
/// Durée (s) de l'extrait le plus actif utilisé pour chercher les candidats.
const EXCERPT_S: f64 = 60.0;
/// Poids des bandes (grave, médium, aigu) dans l'enveloppe globale.
const BAND_WEIGHTS: [f32; 3] = [1.0, 0.6, 0.4];
/// Longueur (trames) de la fenêtre d'énergie de chaque bande.
const BAND_FRAMES: [usize; 3] = [5, 2, 2];
/// Retard de groupe (s) des deux passe-bas à 150 Hz de la bande grave.
const LOW_DELAY: f64 = 2.0 / (2.0 * PI * 150.0);

/// Analyse un signal mono complet (un morceau entier, ou une fenêtre de ~8-12 s d'une entrée live).
pub fn analyze(mono: &[f32], sr: f32) -> Option<Grid> {
    analyze_range(mono, sr, 70.0, 180.0)
}

/// Comme [`analyze`], en limitant le tempo à `min_bpm..=max_bpm` (bornée à 30..300) ;
/// l'a priori (centré sur ~122 BPM) départage les octaves possibles dans la plage.
pub fn analyze_range(mono: &[f32], sr: f32, min_bpm: f64, max_bpm: f64) -> Option<Grid> {
    let sr = f64::from(sr);
    if !(sr.is_finite() && sr >= 2000.0 && min_bpm.is_finite() && max_bpm.is_finite()) {
        return None;
    }
    let (lo, hi) = (min_bpm.max(30.0), max_bpm.min(300.0));
    if lo >= hi || (mono.len() as f64) < 4.0 * sr {
        return None;
    }
    let (all, low, fr) = envelope(mono, sr)?;
    let n = all.len();

    // Extrait le plus riche en attaques (≤ 60 s) pour les candidats.
    let w = n.min((EXCERPT_S * fr) as usize);
    let mut pre = vec![0.0f64; n + 1];
    for (i, &v) in all.iter().enumerate() {
        pre[i + 1] = pre[i] + f64::from(v);
    }
    let s0 = (0..=n - w)
        .step_by(((5.0 * fr) as usize).max(1))
        .max_by(|&a, &b| (pre[a + w] - pre[a]).total_cmp(&(pre[b + w] - pre[b])))
        .unwrap_or(0);
    let ex = &all[s0..s0 + w];

    // Autocorrélation sur les retards de la plage de tempo.
    let lag = |bpm: f64| 60.0 * fr / bpm;
    let (lmin, lmax) = ((lag(hi).floor() as usize).saturating_sub(1).max(1), lag(lo).ceil() as usize + 1);
    if lmax * 2 >= w {
        return None;
    }
    let r = autocorr(ex, fr, lmin, lmax)?;
    let mut peaks: Vec<(f64, f64)> = (1..r.len() - 1)
        .filter(|&k| r[k] > 0.0 && r[k] >= r[k - 1] && r[k] > r[k + 1])
        .map(|k| {
            let bpm = 60.0 * fr / ((lmin + k) as f64 + parabolic(r[k - 1], r[k], r[k + 1]));
            (bpm, r[k] * prior(bpm))
        })
        .filter(|&(b, _)| (lo..=hi).contains(&b))
        .collect();
    peaks.sort_by(|a, b| b.1.total_cmp(&a.1));

    // Candidats (pics + octaves), notés par contraste du repliement × densité × a priori.
    let mut best = (0.0, f64::MIN);
    for &(b0, _) in peaks.iter().take(3) {
        let t = refine(ex, fr, b0, 0.01 * b0, 0.005);
        for c in [t, 2.0 * t, 0.5 * t] {
            if (lo..=hi).contains(&c) {
                let (pk, mean, _) = fold(ex, fr, c);
                let s = (pk - mean) * c.sqrt() * prior(c);
                if s > best.1 {
                    best = (c, s);
                }
            }
        }
    }
    if best.0 <= 0.0 {
        return None;
    }
    let bpm = refine(&all, fr, best.0, 0.1, 0.001);

    // Confiance : autocorrélation normalisée au retard du tempo retenu.
    let li = lag(bpm) - lmin as f64;
    let k = li.floor().max(0.0) as usize;
    let rc = r.get(k).copied().unwrap_or(0.0).max(r.get(k + 1).copied().unwrap_or(0.0));
    let min_r = 0.03 + 3.5 * (3.0 / w as f64).sqrt();
    if rc < min_r {
        return None;
    }
    let confidence = ((rc - min_r) / 0.5).clamp(0.0, 1.0) as f32;

    // Phase des temps, puis temps 1 : accent grave moyen sur chacune des 4 positions de la mesure.
    let pf = lag(bpm);
    let (_, _, ph) = fold(&all, fr, bpm);
    let wmax = |v: &[f32], i: usize| v[i.saturating_sub(2)..(i + 3).min(n)].iter().fold(0.0f32, |a, &b| a.max(b));
    let (mut acc, mut cnt) = ([0.0f64; 4], [0u32; 4]);
    for k in 0.. {
        let i = (ph + k as f64 * pf).round() as usize;
        if i >= n {
            break;
        }
        acc[k % 4] += f64::from(wmax(&low, i) + 0.3 * wmax(&all, i));
        cnt[k % 4] += 1;
    }
    let j = (0..4)
        .max_by(|&a, &b| (acc[a] / f64::from(cnt[a].max(1))).total_cmp(&(acc[b] / f64::from(cnt[b].max(1)))))
        .unwrap_or(0);
    let bar = 4.0 * 60.0 / bpm;
    // Trame i centrée sur (i + 0.5)/fr ; on retire le retard de groupe des passe-bas graves.
    let first_beat = ((ph + j as f64 * pf + 0.5) / fr - LOW_DELAY).rem_euclid(bar);
    Some(Grid { bpm, first_beat, confidence })
}

/// A priori log-gaussien sur le tempo.
fn prior(bpm: f64) -> f64 {
    (-0.5 * ((bpm / PRIOR_CENTER).log2() / PRIOR_WIDTH).powi(2)).exp()
}

/// Décalage sous-échantillon du sommet d'une parabole passant par (-1,a), (0,b), (1,c).
fn parabolic(a: f64, b: f64, c: f64) -> f64 {
    let d = a - 2.0 * b + c;
    if d.abs() < 1e-12 { 0.0 } else { (0.5 * (a - c) / d).clamp(-0.5, 0.5) }
}

/// Enveloppes d'attaques (globale, grave) et cadence en trames/s. `None` si silence.
fn envelope(x: &[f32], sr: f64) -> Option<(Vec<f32>, Vec<f32>, f64)> {
    let hop = (sr / FRAME_RATE).round().max(1.0) as usize;
    let coef = |fc: f64| (1.0 - (-2.0 * PI * fc / sr).exp()) as f32;
    let (a1, a2) = (coef(150.0), coef(3000.0));
    let (mut l1, mut l2, mut m) = (0.0f32, 0.0f32, 0.0f32);
    let mut e: Vec<[f64; 3]> = Vec::with_capacity(x.len() / hop);
    let mut mean = [0.0f64; 3];
    for chunk in x.chunks_exact(hop) {
        let mut acc = [0.0f32; 3];
        for &s in chunk {
            // Petit décalage continu : évite les nombres dénormalisés dans le silence.
            let s = if s.is_finite() { s.clamp(-1e3, 1e3) } else { 0.0 } + 1e-15;
            l1 += a1 * (s - l1);
            l2 += a1 * (l1 - l2);
            m += a2 * (s - m);
            let (b0, b1, b2) = (l2, m - l2, s - m);
            acc[0] += b0 * b0;
            acc[1] += b1 * b1;
            acc[2] += b2 * b2;
        }
        let v = acc.map(f64::from);
        (0..3).for_each(|b| mean[b] += v[b]);
        e.push(v);
    }
    let n = e.len().max(1) as f64;
    let mean = mean.map(|v| v / n);
    let total = mean.iter().sum::<f64>();
    if total / hop as f64 <= 1e-10 {
        return None;
    }
    // Énergie sur une fenêtre causale (≥ demi-période des graves, sinon l'énergie ondule),
    // compression log relative au niveau moyen de la bande, puis flux redressé.
    let refs = mean.map(|v| v.max(1e-3 * total));
    let (mut all, mut low) = (Vec::with_capacity(e.len()), Vec::with_capacity(e.len()));
    let mut prev = [0.0f64; 3];
    for i in 0..e.len() {
        let mut f = [0.0f32; 3];
        for b in 0..3 {
            let w = BAND_FRAMES[b];
            let en: f64 = e[i.saturating_sub(w - 1)..=i].iter().map(|v| v[b]).sum::<f64>() / w as f64;
            let l = (en / refs[b]).ln_1p();
            f[b] = (l - prev[b]).max(0.0) as f32;
            prev[b] = l;
        }
        all.push(f.iter().zip(BAND_WEIGHTS).map(|(a, w)| a * w).sum::<f32>());
        low.push(f[0]);
    }
    Some((smooth(&all), smooth(&low), sr / hop as f64))
}

/// Lissage symétrique (noyau triangulaire 1-2-3-2-1), sans décalage temporel.
fn smooth(v: &[f32]) -> Vec<f32> {
    const K: [f32; 5] = [1.0, 2.0, 3.0, 2.0, 1.0];
    (0..v.len())
        .map(|i| {
            let (mut s, mut w) = (0.0, 0.0);
            for (j, k) in K.iter().enumerate() {
                if let Some(&x) = (i + j).checked_sub(2).and_then(|p| v.get(p)) {
                    s += x * k;
                    w += k;
                }
            }
            s / w
        })
        .collect()
}

/// Autocorrélation normalisée (après retrait de la moyenne locale ~1 s) pour `lmin..=lmax`.
fn autocorr(x: &[f32], fr: f64, lmin: usize, lmax: usize) -> Option<Vec<f64>> {
    let n = x.len();
    let h = (fr as usize / 2).max(1);
    let mut pre = vec![0.0f64; n + 1];
    for (i, &v) in x.iter().enumerate() {
        pre[i + 1] = pre[i] + f64::from(v);
    }
    let e: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(h), (i + h + 1).min(n));
            x[i] - ((pre[b] - pre[a]) / (b - a) as f64) as f32
        })
        .collect();
    let e0: f64 = e.iter().map(|&v| f64::from(v * v)).sum();
    if e0 <= 1e-12 || lmax >= n {
        return None;
    }
    Some(
        (lmin..=lmax)
            .map(|l| {
                let s: f32 = e[..n - l].iter().zip(&e[l..]).map(|(a, b)| a * b).sum();
                f64::from(s) / e0 * n as f64 / (n - l) as f64
            })
            .collect(),
    )
}

/// Replie l'enveloppe sur la période du tempo : (pic, moyenne, phase du pic en trames).
fn fold(env: &[f32], fr: f64, bpm: f64) -> (f64, f64, f64) {
    let pf = 60.0 * fr / bpm;
    let nb = (pf.ceil() as usize).clamp(4, 1 << 16);
    let inc = nb as f64 / pf;
    let (mut sum, mut pos_sum, mut cnt) = (vec![0.0f64; nb], vec![0.0f64; nb], vec![0u32; nb]);
    let mut pos = 0.0f64;
    for &v in env {
        let b = (pos as usize).min(nb - 1);
        sum[b] += f64::from(v);
        pos_sum[b] += pos;
        cnt[b] += 1;
        pos += inc;
        if pos >= nb as f64 {
            pos -= nb as f64;
        }
    }
    let prof: Vec<f64> = sum.iter().zip(&cnt).map(|(s, &c)| if c > 0 { s / f64::from(c) } else { 0.0 }).collect();
    let mean = prof.iter().sum::<f64>() / nb as f64;
    let k = (0..nb).max_by(|&a, &b| prof[a].total_cmp(&prof[b])).unwrap_or(0);
    let d = parabolic(prof[(k + nb - 1) % nb], prof[k], prof[(k + 1) % nb]);
    let centre = if cnt[k] > 0 { pos_sum[k] / f64::from(cnt[k]) } else { k as f64 + 0.5 };
    (prof[k], mean, ((centre + d) / inc).rem_euclid(pf))
}

/// Affine le BPM autour de `bpm0` (±`half`) par recherche en grille de plus en plus fine,
/// en maximisant le pic du repliement.
fn refine(env: &[f32], fr: f64, bpm0: f64, half: f64, min_step: f64) -> f64 {
    let (mut best, mut step) = (bpm0, half / 4.0);
    loop {
        let c = best;
        best = (-4..=4)
            .map(|k| c + f64::from(k) * step)
            .filter(|&b| b > 1.0)
            .map(|b| (b, fold(env, fr, b).0))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(c, |p| p.0);
        if step <= min_step {
            return best;
        }
        step /= 4.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 44100.0;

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
    fn kick(b: &mut [f32], t: f64, amp: f32) {
        add(b, t, 0.3, |x| {
            let ph = 2.0 * PI * (50.0 * x + 100.0 / 30.0 * (1.0 - (-30.0 * x).exp()));
            amp * (ph.sin() * (-x / 0.12).exp()) as f32
        });
    }
    fn tone(b: &mut [f32], t: f64, f: f64, amp: f32, decay: f64) {
        add(b, t, decay * 4.0, |x| amp * ((2.0 * PI * f * x).sin() * (-x / decay).exp()) as f32);
    }
    /// Bruit (aigu si `bright`, par différence première) à décroissance exponentielle.
    fn noise(b: &mut [f32], rng: &mut Rng, t: f64, amp: f32, decay: f64, bright: bool) {
        let mut last = 0.0;
        add(b, t, decay * 4.0, |x| {
            let v = rng.next();
            let o = if bright { v - last } else { v };
            last = v;
            amp * o * (-x / decay).exp() as f32
        });
    }

    /// House : grosse caisse sur chaque temps, charley à contretemps, basse ; `first` = position
    /// dans la mesure du premier temps joué (0 = temps 1). Le temps 1 porte une note grave (accent).
    fn house(bpm: f64, start: f64, dur: f64, first: usize) -> Vec<f32> {
        let (mut b, mut rng, p) = (vec![0.0; (dur * f64::from(SR)) as usize], Rng(0x9E37_79B9), 60.0 / bpm);
        for k in 0.. {
            let t = start + k as f64 * p;
            if t >= dur {
                break;
            }
            kick(&mut b, t, 0.7);
            noise(&mut b, &mut rng, t + p / 2.0, 0.25, 0.02, true);
            if (k + first).is_multiple_of(4) {
                tone(&mut b, t, 45.0, 0.6, 0.15);
            } else {
                tone(&mut b, t + p / 2.0, 70.0, 0.25, 0.06);
            }
        }
        b
    }

    /// Breakbeat : GC sur 1 et le « et » de 3, caisse claire sur 2 et 4, charley en croches ;
    /// `swing` = retard des contretemps (fraction de temps).
    fn breaks(bpm: f64, dur: f64, swing: f64) -> Vec<f32> {
        let (mut b, mut rng, p) = (vec![0.0; (dur * f64::from(SR)) as usize], Rng(0x1234_5678), 60.0 / bpm);
        for e in 0.. {
            let t = 0.2 + (e as f64 / 2.0 + if e % 2 == 1 { swing } else { 0.0 }) * p;
            if t >= dur {
                break;
            }
            noise(&mut b, &mut rng, t, 0.15, 0.02, true);
            match e % 8 {
                0 | 5 => kick(&mut b, t, 0.8),
                2 | 6 => {
                    tone(&mut b, t, 190.0, 0.35, 0.05);
                    noise(&mut b, &mut rng, t, 0.35, 0.06, false);
                }
                _ => {}
            }
        }
        b
    }

    fn check(sig: &[f32], bpm: f64, tol: f64) -> Grid {
        let g = analyze(sig, SR).expect("tempo attendu");
        eprintln!("attendu {bpm} → {g:?} (écart {:+.4})", g.bpm - bpm);
        assert!((g.bpm - bpm).abs() <= tol, "{g:?}");
        g
    }

    #[test]
    fn house_128() {
        let _cpu = crate::heavy_test();
        let g = check(&house(128.0, 0.37, 60.0, 0), 128.0, 0.03);
        assert!((g.first_beat - 0.37).abs() < 0.008, "{g:?}");
    }

    #[test]
    fn dnb_174_pas_87() {
        let _cpu = crate::heavy_test();
        let g = check(&breaks(174.0, 60.0, 0.0), 174.0, 0.03);
        assert!((g.first_beat - 0.2).abs() < 0.008, "{g:?}");
    }

    #[test]
    fn hiphop_90_swing() {
        let _cpu = crate::heavy_test();
        let g = check(&breaks(90.0, 60.0, 0.12), 90.0, 0.03);
        assert!((g.first_beat - 0.2).abs() < 0.008, "{g:?}");
    }

    #[test]
    fn tempo_non_entier() {
        let _cpu = crate::heavy_test();
        check(&house(123.45, 0.1, 60.0, 0), 123.45, 0.03);
    }

    #[test]
    fn temps_un_apres_depart_sur_3() {
        let _cpu = crate::heavy_test();
        let p = 60.0 / 124.0;
        let g = check(&house(124.0, 0.5, 40.0, 2), 124.0, 0.03);
        assert!((g.first_beat - (0.5 + 2.0 * p)).abs() < 0.008, "{g:?}");
    }

    #[test]
    fn fenetre_live_10s() {
        let _cpu = crate::heavy_test();
        let s = house(126.0, 0.0, 20.0, 0);
        let a = (7.13 * SR) as usize;
        let g = check(&s[a..a + (10.0 * SR) as usize], 126.0, 0.3);
        // Temps 1 suivant 7,13 s : 16e temps à 7,619 s.
        assert!((g.first_beat - (16.0 * 60.0 / 126.0 - 7.13)).abs() < 0.02, "{g:?}");
    }

    #[test]
    fn rejets_et_robustesse() {
        let _cpu = crate::heavy_test();
        let mut rng = Rng(42);
        for secs in [10.0, 30.0] {
            let n: Vec<f32> = (0..(secs * SR) as usize).map(|_| 0.5 * rng.next()).collect();
            assert_eq!(analyze(&n, SR), None, "bruit {secs} s");
        }
        assert_eq!(analyze(&vec![0.0; 30 * SR as usize], SR), None);
        assert_eq!(analyze(&house(128.0, 0.0, 1.0, 0), SR), None);
        assert_eq!(analyze(&[], SR), None);
        let mut weird = house(128.0, 0.0, 8.0, 0);
        weird.iter_mut().step_by(7).for_each(|v| *v = f32::NAN);
        weird.iter_mut().step_by(11).for_each(|v| *v = 1e30);
        weird[5] = f32::INFINITY;
        let _ = analyze(&weird, SR);
        let _ = analyze(&weird, f32::NAN);
        let _ = analyze(&weird, 0.0);
        let _ = analyze_range(&weird, SR, f64::NAN, 1e9);
        let _ = analyze_range(&weird, SR, 200.0, 100.0);
    }

    #[test]
    fn duree_6_minutes() {
        let _cpu = crate::heavy_test();
        let s = house(128.0, 0.0, 360.0, 0);
        let t = std::time::Instant::now();
        let g = analyze(&s, SR);
        eprintln!("6 min : {:?} → {g:?}", t.elapsed());
        assert!(g.is_some_and(|g| (g.bpm - 128.0).abs() < 0.03));
    }
}
