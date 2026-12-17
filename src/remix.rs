//! Remix : capture de boucles, mashups, et transcription d'un morceau en code `.dj`.
//!
//! Tout part du fichier décodé et de ses stems, pas de ce qui sort des enceintes : une capture est
//! instantanée et propre (la phrase en cours, prise dans le fichier, même la partie pas encore
//! jouée), un mashup sait où la voix entre, et la transcription lit la batterie et la basse séparées.
//!
//! Transcription : la phrase est découpée en doubles-croches sur la grille du morceau. Batterie :
//! trois bandes (graves → kick, médiums → caisse claire / clap, aigus → charleston) ; la force d'un
//! coup est la montée du niveau juste après le pas par rapport à juste avant ; les coups sont séparés
//! du reste par le seuil qui écarte le mieux les deux groupes (Otsu sur les logarithmes), et le kick
//! qui « bave » dans les médiums est retiré avant de chercher les claps. Basse : hauteur par YIN sur
//! un signal ramené à ~2,4 kHz, ramenée dans la gamme du morceau, une note nouvelle quand la hauteur
//! change ou que le niveau remonte, sinon `_` (la note tient).

use crate::key::Key;
use crate::media::{Audio, Meta, Stems};

/// Dosage des stems d'un mot : un stem seul, `acapella` (voix), `instru` (tout sauf la voix).
pub fn gains_of(word: &str) -> Option<([f32; 4], &'static str)> {
    match crate::library::fold(word).as_str() {
        "acapella" | "acap" | "vocal" => Some(([1.0, 0.0, 0.0, 0.0], "acapella")),
        "instru" | "instrumental" | "sansvoix" => Some(([0.0, 1.0, 1.0, 1.0], "instru")),
        _ => crate::stems::stem_of(word).map(|k| {
            let mut g = [0.0; 4];
            g[k] = 1.0;
            (g, crate::stems::NAMES[k])
        }),
    }
}

/// Début (en temps de la grille) de la phrase de `bars` mesures qui contient l'instant `secs` :
/// une boucle de 4 mesures commence sur une mesure multiple de 4, comme la musique.
pub fn phrase_start(meta: &Meta, secs: f64, bars: u32) -> f64 {
    let len = 4.0 * bars.max(1) as f64;
    let mut b = (meta.beat_at(secs) / len).floor() * len;
    while meta.secs_at(b) < 0.0 {
        b += len;
    }
    b
}

/// Frame d'un instant (bornée au morceau).
fn frame(audio: &Audio, secs: f64) -> usize {
    ((secs.max(0.0) * audio.sr as f64).round() as usize).min(audio.frames())
}

/// Le son du morceau de `from` à `to` (secondes), stems dosés par `g` comme le fait le lecteur
/// (mélodie = morceau − voix − batterie − basse) ; stéréo entrelacé.
pub fn render(audio: &Audio, stems: Option<&Stems>, g: [f32; 4], from: f64, to: f64) -> Vec<f32> {
    let (a, b) = (frame(audio, from), frame(audio, to));
    let mut out = Vec::with_capacity((b - a) * 2);
    for j in a * 2..b * 2 {
        let x = audio.data[j];
        out.push(match stems {
            Some(s) if j < s.data[0].len() => {
                let mut y = g[3] * x;
                for (k, st) in s.data.iter().enumerate() {
                    y += (g[k] - g[3]) * st[j] as f32 / 32768.0;
                }
                y
            }
            _ => x,
        });
    }
    out
}

/// Part de la voix dans le morceau (0 … 1, en énergie), d'après ses stems.
pub fn vocal_share(audio: &Audio, stems: &Stems) -> f32 {
    let n = stems.data[0].len().min(audio.data.len());
    let (mut v, mut m) = (0.0f64, 0.0f64);
    for j in (0..n).step_by(62) {
        let a = stems.data[0][j] as f64 / 32768.0;
        let b = audio.data[j] as f64;
        v += a * a;
        m += b * b;
    }
    if m <= 0.0 { 0.0 } else { (v / m).min(1.0) as f32 }
}

/// Niveau efficace d'un stem entre deux instants (sous-échantillonné).
fn stem_rms(st: &[i16], sr: f32, from: f64, to: f64) -> f32 {
    let a = ((from.max(0.0) * sr as f64) as usize * 2).min(st.len());
    let b = ((to.max(0.0) * sr as f64) as usize * 2).min(st.len());
    let (mut s, mut n) = (0.0f64, 0usize);
    for j in (a..b).step_by(16) {
        let x = st[j] as f64 / 32768.0;
        s += x * x;
        n += 1;
    }
    if n == 0 { 0.0 } else { (s / n as f64).sqrt() as f32 }
}

/// Le premier temps d'une phrase de `phrase` mesures où la voix entre vraiment (None : pas de voix).
pub fn vocal_entry(meta: &Meta, stems: &Stems, sr: f32, phrase: u32) -> Option<f64> {
    let secs = stems.frames() as f64 / sr as f64;
    let bars = (meta.beat_at(secs) / 4.0).floor().max(0.0) as i64;
    let lv: Vec<f32> = (0..bars).map(|k| stem_rms(&stems.data[0], sr, meta.secs_at(k as f64 * 4.0), meta.secs_at(k as f64 * 4.0 + 4.0))).collect();
    let max = lv.iter().copied().fold(0.0f32, f32::max);
    if max < 0.01 {
        return None;
    }
    let k = lv.iter().position(|x| *x > (0.3 * max).max(0.01))? as i64;
    let p = phrase.max(1) as i64;
    Some((k / p * p) as f64 * 4.0)
}

// ─── Transcription ──────────────────────────────────────────────────────────

/// Ce qu'on a entendu dans une phrase, en doubles-croches (16 par mesure).
#[derive(Debug, Default)]
pub struct Transcript {
    pub bars: u32,
    pub kick: Vec<bool>,
    pub snare: Vec<bool>,
    pub hats: Vec<bool>,
    /// Basse : None = silence ; Some((note MIDI, nouvelle note)).
    pub bass: Vec<Option<(i32, bool)>>,
    /// Mélodie principale, comme la basse.
    pub lead: Vec<Option<(i32, bool)>>,
    /// La voix, note par note (la mélodie chantée).
    pub voice: Vec<Option<(i32, bool)>>,
    /// Accords : un par demi-mesure (None : rien de net).
    pub chords: Vec<Option<Chord>>,
}

impl Transcript {
    /// Tout transposé de `semis` demi-tons (le deck joue transposé : on écrit ce qu'on entend).
    pub fn transpose(&mut self, semis: i32) {
        for n in self.bass.iter_mut().chain(self.lead.iter_mut()).chain(self.voice.iter_mut()).flatten() {
            n.0 += semis;
        }
        for c in self.chords.iter_mut().flatten() {
            c.root = (c.root + semis).rem_euclid(12);
        }
    }
}

/// Passe-bas à un pôle, appliqué `passes` fois.
fn lowpass(x: &[f32], sr: f32, fc: f32, passes: usize) -> Vec<f32> {
    let a = 1.0 - (-std::f32::consts::TAU * fc / sr).exp();
    let mut y = x.to_vec();
    for _ in 0..passes {
        let mut s = 0.0;
        for v in y.iter_mut() {
            s += a * (*v - s);
            *v = s;
        }
    }
    y
}

fn rms(x: &[f32], a: isize, b: isize) -> f32 {
    let (a, b) = (a.clamp(0, x.len() as isize) as usize, b.clamp(0, x.len() as isize) as usize);
    if b <= a {
        return 0.0;
    }
    (x[a..b].iter().map(|v| v * v).sum::<f32>() / (b - a) as f32).sqrt()
}

/// Enveloppe d'un signal (niveau efficace lissé sur `tau_ms`).
fn envelope(x: &[f32], sr: f32, tau_ms: f32) -> Vec<f32> {
    let a = 1.0 - (-1000.0 / (tau_ms * sr)).exp();
    let mut s = 0.0f32;
    x.iter()
        .map(|v| {
            s += a * (v * v - s);
            s.sqrt()
        })
        .collect()
}

/// Force d'un coup au point `c` : la plus forte montée de l'enveloppe (sur `lag_ms`) autour du pas.
/// Une attaque monte d'un coup même par-dessus un son qui s'éteint (un tom qui traîne avant un
/// kick) ; un son qui décroît ne monte jamais.
fn strength(env: &[f32], sr: f32, c: isize, lag_ms: f32) -> f32 {
    let ms = |m: f32| (m * sr / 1000.0) as isize;
    let lag = ms(lag_ms).max(1);
    let (a, b) = ((c - ms(12.0)).max(lag), (c + ms(30.0)).min(env.len() as isize - 1));
    (a..=b).map(|k| env[k as usize] - env[(k - lag) as usize]).fold(0.0f32, f32::max)
}

/// Les pas joués d'une bande : seuil qui sépare le mieux les coups du reste (Otsu sur les
/// logarithmes). Si rien ne se détache (même force partout), on garde tous les coups.
fn hits(s: &[f32], floor: f32, min_ratio: f32) -> Vec<bool> {
    let max = s.iter().copied().fold(0.0f32, f32::max);
    if max < floor {
        return vec![false; s.len()];
    }
    // Seuls comptent les pas où il se passe quelque chose : sinon le silence écrase le calcul,
    // et deux sons différents (clap fort, fuite du charleston) finiraient dans le même groupe.
    let cand = |x: f32| x > 0.05 * max;
    let mut sorted: Vec<f32> = s.iter().copied().filter(|x| cand(*x)).map(|x| (x / max).ln()).collect();
    sorted.sort_by(f32::total_cmp);
    let n = sorted.len() as f32;
    let (mut best, mut thr, mut gap) = (-1.0f32, f32::MIN, 0.0f32);
    for k in 1..sorted.len() {
        let (lo, hi) = sorted.split_at(k);
        let (m0, m1) = (lo.iter().sum::<f32>() / lo.len() as f32, hi.iter().sum::<f32>() / hi.len() as f32);
        let v = lo.len() as f32 / n * hi.len() as f32 / n * (m1 - m0).powi(2);
        if v > best {
            (best, thr, gap) = (v, (sorted[k - 1] + sorted[k]) / 2.0, m1 - m0);
        }
    }
    // Deux groupes nets (au moins `min_ratio` d'écart) : les forts seulement ; sinon tous les candidats.
    let thr = if gap >= min_ratio.ln() { thr } else { f32::MIN };
    s.iter().map(|x| cand(*x) && (x / max).ln() > thr).collect()
}

/// Les pas joués d'une bande sur plusieurs mesures : décidés position par position (le 1er temps,
/// la 2e double-croche…) d'après la moyenne des mesures, où le bruit s'efface et le motif ressort ;
/// puis chaque mesure garde ses écarts nets (un coup absent, un coup en plus très fort).
fn pattern_hits(s: &[f32], bars: usize, floor: f32) -> Vec<bool> {
    if bars <= 1 {
        return hits(s, floor, 2.5);
    }
    let pos: Vec<f32> = (0..16).map(|p| (0..bars).map(|b| s[b * 16 + p]).sum::<f32>() / bars as f32).collect();
    let on = hits(&pos, floor, 1.8);
    let strong = (0..16).filter(|&p| on[p]).map(|p| pos[p]).sum::<f32>() / on.iter().filter(|x| **x).count().max(1) as f32;
    (0..s.len())
        .map(|i| {
            let p = i % 16;
            if on[p] { s[i] > 0.35 * pos[p] } else { strong > 0.0 && s[i] > 0.8 * strong && s[i] > 2.5 * pos[p] }
        })
        .collect()
}

/// Hauteur par YIN (fréquence, apériodicité), entre `fmin` et `fmax`.
fn yin(x: &[f32], sr: f32, fmin: f32, fmax: f32) -> Option<(f32, f32)> {
    let (lmin, lmax) = ((sr / fmax).floor().max(2.0) as usize, (sr / fmin).ceil() as usize);
    let w = x.len().checked_sub(lmax)?;
    if w < lmax {
        return None;
    }
    let mut d = vec![0.0f32; lmax + 1];
    for (tau, dv) in d.iter_mut().enumerate().skip(1) {
        *dv = (0..w).map(|j| (x[j] - x[j + tau]).powi(2)).sum();
    }
    let mut cm = vec![1.0f32; lmax + 1];
    let mut acc = 0.0;
    for tau in 1..=lmax {
        acc += d[tau];
        cm[tau] = if acc > 0.0 { d[tau] * tau as f32 / acc } else { 1.0 };
    }
    let mut tau = (lmin..lmax).find(|&t| cm[t] < 0.2 && cm[t] <= cm[t + 1]);
    if tau.is_none() {
        tau = (lmin..=lmax).min_by(|a, b| cm[*a].total_cmp(&cm[*b]));
    }
    let t = tau?;
    // Interpolation parabolique autour du creux.
    let shift = if t > 1 && t < lmax {
        let (a, b, c) = (cm[t - 1], cm[t], cm[t + 1]);
        let den = a - 2.0 * b + c;
        if den.abs() > 1e-9 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 }
    } else {
        0.0
    };
    Some((sr / (t as f32 + shift), cm[t]))
}

/// Ramène une note dans la gamme de la tonalité (la note voisine la plus proche).
fn snap_to_key(midi: f32, key: Option<Key>) -> i32 {
    let n = midi.round() as i32;
    let Some(k) = key else { return n };
    let scale: &[i32] = if k.minor { &[0, 2, 3, 5, 7, 8, 10] } else { &[0, 2, 4, 5, 7, 9, 11] };
    let ok = |m: i32| scale.contains(&(m - k.tonic as i32).rem_euclid(12));
    if ok(n) {
        return n;
    }
    if midi >= n as f32 { if ok(n + 1) { n + 1 } else { n - 1 } } else if ok(n - 1) { n - 1 } else { n + 1 }
}

/// Transcrit la batterie et la basse de `bars` mesures à partir du temps `start` (grille du morceau).
pub fn transcribe(meta: &Meta, audio: &Audio, stems: &Stems, start: f64, bars: u32, key: Option<Key>) -> Transcript {
    let sr = audio.sr;
    let n = bars as usize * 16;
    let t0 = meta.secs_at(start) - 0.1;
    let t1 = meta.secs_at(start + bars as f64 * 4.0) + 0.2;
    let mono = |st: &[i16]| -> Vec<f32> {
        let a = ((t0.max(0.0) * sr as f64) as usize).min(st.len() / 2);
        let b = ((t1.max(0.0) * sr as f64) as usize).min(st.len() / 2);
        (a..b).map(|f| (st[2 * f] as f32 + st[2 * f + 1] as f32) / 65536.0).collect()
    };
    // Position (dans la région extraite) du pas `i`.
    let origin = (t0.max(0.0) * sr as f64) as isize;
    let at = |i: usize| (meta.secs_at(start + i as f64 / 4.0) * sr as f64) as isize - origin;

    // Batterie : trois bandes.
    let drums = mono(&stems.data[1]);
    let low = lowpass(&drums, sr, 150.0, 2);
    let lo_mid = lowpass(&drums, sr, 700.0, 2);
    let mid: Vec<f32> = lowpass(&drums, sr, 3500.0, 2).iter().zip(&lo_mid).map(|(a, b)| a - b).collect();
    let top = lowpass(&drums, sr, 7000.0, 2);
    let high: Vec<f32> = drums.iter().zip(&top).map(|(a, b)| a - b).collect();
    let (el, em, eh) = (envelope(&low, sr, 8.0), envelope(&mid, sr, 3.0), envelope(&high, sr, 2.0));
    let sl: Vec<f32> = (0..n).map(|i| strength(&el, sr, at(i), 10.0)).collect();
    let mut sm: Vec<f32> = (0..n).map(|i| strength(&em, sr, at(i), 5.0)).collect();
    let sh: Vec<f32> = (0..n).map(|i| strength(&eh, sr, at(i), 4.0)).collect();
    let b = bars as usize;
    let kick = pattern_hits(&sl, b, 0.01);
    // Une bande « bave » dans l'autre (le kick dans les médiums, le clap dans les aigus) : on retire leur part, la plus petite vue sur leurs coups, avant de chercher les suivants.
    let unleak = |target: &mut [f32], src: &[f32], on: &[bool]| {
        let leak = (0..n).filter(|&i| on[i] && src[i] > 0.0).map(|i| target[i] / src[i]).fold(f32::MAX, f32::min);
        if leak < f32::MAX {
            for i in 0..n {
                target[i] = (target[i] - 1.2 * leak * src[i]).max(0.0);
            }
        }
    };
    unleak(&mut sm, &sl, &kick);
    let snare = pattern_hits(&sm, b, 0.004);
    let mut sh2 = sh.clone();
    unleak(&mut sh2, &sm, &snare);
    let hats = pattern_hits(&sh2, b, 0.003);

    // Basse et mélodie : des lignes de notes (voir `notes`). La mélodie est le reste du morceau
    // (morceau − voix − batterie − basse), comme pour le lecteur.
    let bass = notes(&mono(&stems.data[2]), sr, &at, n, &BASS, key);
    let melody = melody_mono(audio, stems, t0, t1);
    let lead = notes(&melody, sr, &at, n, &LEAD, key);
    let voice = notes(&mono(&stems.data[0]), sr, &at, n, &VOICE, key);
    // Accords : un par demi-mesure, sur la mélodie, la note de basse aidant à trouver la fondamentale.
    let total = melody.len();
    let seg = |h: usize| -> &[f32] {
        let a = (at(h * 8).max(0) as usize).min(total);
        let b = (at(h * 8 + 8).max(0) as usize).min(total);
        &melody[a..b.max(a)]
    };
    let halves = bars as usize * 2;
    let lv: Vec<f32> = (0..halves).map(|h| rms(seg(h), 0, seg(h).len() as isize)).collect();
    let max_lv = lv.iter().copied().fold(0.0f32, f32::max);
    let chords = (0..halves)
        .map(|h| {
            if lv[h] < (0.15 * max_lv).max(0.003) {
                return None;
            }
            let root = most_common(bass[h * 8..h * 8 + 8].iter().flatten().map(|x| x.0.rem_euclid(12)));
            chord_of(&crate::key::chroma(seg(h), sr)?, root, key)
        })
        .collect();
    Transcript { bars, kick, snare, hats, bass, lead, voice, chords }
}

/// La note la plus fréquente.
fn most_common(it: impl Iterator<Item = i32>) -> Option<i32> {
    let mut c = [0usize; 12];
    for x in it {
        c[x.rem_euclid(12) as usize] += 1;
    }
    let (k, &m) = c.iter().enumerate().max_by_key(|(_, v)| **v)?;
    (m > 0).then_some(k as i32)
}

/// La mélodie (morceau − voix − batterie − basse), en mono, de `t0` à `t1` secondes.
fn melody_mono(audio: &Audio, stems: &Stems, t0: f64, t1: f64) -> Vec<f32> {
    let n = audio.frames().min(stems.data[0].len() / 2);
    let a = ((t0.max(0.0) * audio.sr as f64) as usize).min(n);
    let b = ((t1.max(0.0) * audio.sr as f64) as usize).min(n);
    (a..b)
        .map(|f| {
            let mut y = 0.0;
            for c in [2 * f, 2 * f + 1] {
                y += audio.data[c] - stems.data.iter().map(|s| s[c] as f32 / 32768.0).sum::<f32>();
            }
            y / 2.0
        })
        .collect()
}

/// Réglages d'une ligne de notes.
struct Line {
    /// Passe-bas avant tout (Hz) et fréquence de travail de YIN.
    lp: f32,
    work_sr: f32,
    fmin: f32,
    fmax: f32,
    /// Notes MIDI ramenées dans cette plage (à l'octave près).
    lo: i32,
    hi: i32,
    /// Début de la mesure de hauteur après l'attaque (le kick qui bave s'est éteint).
    skip_ms: f32,
    /// Apériodicité maximale : au-delà, ce n'est pas une note (un accord, un bruit).
    max_ap: f32,
    /// Une hauteur qui change sans que le son retombe commence une note (voix, lead liés) ; pas pour
    /// la basse, dont la fin de note qui s'éteint donnerait de fausses notes.
    split: bool,
}

const BASS: Line = Line { lp: 400.0, work_sr: 2400.0, fmin: 38.0, fmax: 320.0, lo: 24, hi: 55, skip_ms: 40.0, max_ap: 0.25, split: false };
const LEAD: Line = Line { lp: 2500.0, work_sr: 8000.0, fmin: 140.0, fmax: 1200.0, lo: 55, hi: 84, skip_ms: 25.0, max_ap: 0.2, split: true };
const VOICE: Line = Line { lp: 1500.0, work_sr: 6000.0, fmin: 80.0, fmax: 1000.0, lo: 55, hi: 84, skip_ms: 30.0, max_ap: 0.3, split: true };

/// Une ligne de notes : niveau par pas ; une note commence quand le son revient ou remonte
/// nettement, et sa hauteur est mesurée par YIN de `skip_ms` après l'attaque à 220 ms, sur un
/// signal sous-échantillonné (le « pompage » d'un sidechain sous le kick ne la fausse plus).
/// Une hauteur douteuse (accord, bruit) donne un silence.
fn notes(sig: &[f32], sr: f32, at: &dyn Fn(usize) -> isize, n: usize, cfg: &Line, key: Option<Key>) -> Vec<Option<(i32, bool)>> {
    let dn = (sr / cfg.work_sr).round().max(1.0) as usize;
    let srd = sr / dn as f32;
    let low = lowpass(sig, sr, cfg.lp, 2);
    let down: Vec<f32> = low.chunks(dn).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let step_len = at(1) - at(0);
    let lv: Vec<f32> = (0..n).map(|i| rms(&low, at(i), at(i) + step_len)).collect();
    let env = envelope(&low, sr, 8.0);
    let max_lv = lv.iter().copied().fold(0.0f32, f32::max);
    let active: Vec<bool> = lv.iter().map(|l| max_lv >= 0.003 && *l >= (0.12 * max_lv).max(0.003)).collect();
    let onset: Vec<bool> = (0..n).map(|i| active[i] && (i == 0 || !active[i - 1] || strength(&env, sr, at(i), 10.0) > 0.5 * lv[i])).collect();
    let ms = |m: f32| (m * sr / 1000.0) as isize;
    // None : fenêtre trop courte ; Some(None) : hauteur douteuse → silence.
    let pitch = |a: isize, b: isize| -> Option<Option<i32>> {
        let (a, b) = (a.max(0) as usize / dn, b.max(0) as usize / dn);
        let w = down.get(a..b.min(down.len()))?;
        yin(w, srd, cfg.fmin, cfg.fmax).map(|(f, ap)| {
            (ap < cfg.max_ap).then(|| {
                let mut m = snap_to_key(69.0 + 12.0 * (f / 440.0).log2(), key);
                while m > cfg.hi {
                    m -= 12;
                }
                while m < cfg.lo {
                    m += 12;
                }
                m
            })
        })
    };
    let mut out = vec![None; n];
    let (mut i, mut prev) = (0, None);
    while i < n {
        if !onset[i] {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < n && active[j] && !onset[j] {
            j += 1;
        }
        let a = at(i) + ms(cfg.skip_ms);
        let b = at(j).min(at(i) + ms(220.0)).max(a + ms(60.0));
        if let Some(m) = pitch(a, b).unwrap_or(prev) {
            out[i] = Some((m, true));
            // Dans une note tenue, une hauteur qui change sans que le son retombe (voix liée, glissé)
            // commence une nouvelle note : nette, différente, et confirmée au pas suivant.
            let ps: Vec<Option<i32>> = (i + 1..j).filter(|_| cfg.split).map(|k| pitch(at(k) + ms(cfg.skip_ms), at(k + 1).max(at(k) + ms(cfg.skip_ms + 60.0))).flatten()).collect();
            let mut cur = m;
            for (k, slot) in out.iter_mut().enumerate().take(j).skip(i + 1) {
                let p = ps.get(k - i - 1).copied().flatten();
                let new = p.is_some_and(|p| p != cur) && ps.get(k - i).is_none_or(|q| *q == p);
                if new {
                    cur = p.unwrap_or(cur);
                }
                *slot = Some((cur, new));
            }
            prev = Some(cur);
        }
        i = j;
    }
    out
}

/// Un accord entendu : fondamentale (0 = C) et type, écrit `a3'min`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chord {
    pub root: i32,
    pub kind: &'static str,
}

impl Chord {
    pub fn name(&self) -> String {
        format!("{}'{}", note_name(48 + self.root.rem_euclid(12)), self.kind)
    }
}

/// Types d'accords cherchés (intervalles depuis la fondamentale) et handicap des accords à 4 sons,
/// pour qu'un simple accord parfait ne devienne pas une septième à cause d'une harmonique.
/// Les accords suspendus (sans tierce) et add9 ont un petit handicap : il faut que la tierce manque
/// vraiment (ou que la seconde s'entende nettement) pour qu'ils passent devant l'accord simple.
const CHORDS: [(&str, &[i32], f64); 8] = [
    ("maj", &[0, 4, 7], 0.0),
    ("min", &[0, 3, 7], 0.0),
    ("7", &[0, 4, 7, 10], 0.05),
    ("maj7", &[0, 4, 7, 11], 0.05),
    ("min7", &[0, 3, 7, 10], 0.05),
    ("sus2", &[0, 2, 7], 0.03),
    ("sus4", &[0, 5, 7], 0.03),
    ("add9", &[0, 2, 4, 7], 0.06),
];

/// L'accord qui ressemble le plus au chromagramme (cosinus avec son modèle), un peu aidé par la
/// note de basse (souvent la fondamentale) et par la tonalité ; None si rien ne ressemble assez.
fn chord_of(ch: &[f64; 12], bass: Option<i32>, key: Option<Key>) -> Option<Chord> {
    let norm = ch.iter().map(|v| v * v).sum::<f64>().sqrt();
    if norm <= 1e-12 {
        return None;
    }
    let in_key = |pc: i32| {
        key.is_none_or(|k| {
            let scale: &[i32] = if k.minor { &[0, 2, 3, 5, 7, 8, 10] } else { &[0, 2, 4, 5, 7, 9, 11] };
            scale.contains(&(pc - k.tonic as i32).rem_euclid(12))
        })
    };
    let mut best: Option<(f64, f64, Chord)> = None;
    for root in 0..12 {
        for (kind, iv, penalty) in CHORDS {
            let sum: f64 = iv.iter().map(|i| ch[((root + i) % 12) as usize]).sum();
            let cos = sum / (norm * (iv.len() as f64).sqrt());
            let mut score = cos - penalty;
            if bass == Some(root) {
                score += 0.15;
            }
            if iv.iter().all(|i| in_key(root + i)) {
                score += 0.04;
            }
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, cos, Chord { root, kind }));
            }
        }
    }
    best.filter(|b| b.1 >= 0.6).map(|b| b.2)
}

/// Nom de note pour les motifs : `c2`, `eb2`… (c4 = 60).
pub fn note_name(m: i32) -> String {
    const N: [&str; 12] = ["c", "db", "d", "eb", "e", "f", "gb", "g", "ab", "a", "bb", "b"];
    format!("{}{}", N[m.rem_euclid(12) as usize], m.div_euclid(12) - 1)
}

/// Motif d'une piste sur plusieurs mesures : une mesure seule si elles sont pareilles, sinon
/// `<[…] […]>` sur la plus courte période qui se répète. `bar` écrit une mesure de 16 pas.
pub(crate) fn lane_with(steps: &[Option<String>], bars: usize, bar: fn(&[Option<String>]) -> String) -> String {
    let per: Vec<String> = (0..bars).map(|b| bar(&steps[b * 16..b * 16 + 16])).collect();
    let p = (1..=bars).find(|p| bars.is_multiple_of(*p) && (0..bars).all(|i| per[i] == per[i % p])).unwrap_or(bars);
    if p == 1 {
        return per[0].clone();
    }
    let one = |s: &String| if s.contains(' ') { format!("[{s}]") } else { s.clone() };
    format!("<{}>", per[..p].iter().map(one).collect::<Vec<_>>().join(" "))
}

/// Batterie : un coup ne dure pas, `bd ~ ~ ~` × 4 s'écrit `bd*4`.
pub(crate) fn lane(steps: &[Option<String>], bars: usize) -> String {
    lane_with(steps, bars, crate::steps::from_steps)
}

/// Une mesure de notes tenues (`_` = la note continue) sur la division la plus grosse où rien ne
/// change entre deux points : `a3'min _ _ _ _ _ _ _ f3'maj _ …` s'écrit `a3'min f3'maj`.
pub(crate) fn held_bar(s: &[Option<String>]) -> String {
    let tok = |i: usize| s[i].as_deref().unwrap_or("~");
    let n = [1, 2, 4, 8, 16]
        .into_iter()
        .find(|&n| {
            let w = 16 / n;
            (0..16).all(|i| {
                let g = tok(i - i % w);
                i % w == 0 || if g == "~" { tok(i) == "~" } else { tok(i) == "_" }
            })
        })
        .unwrap_or(16);
    (0..n).map(|k| tok(k * 16 / n)).collect::<Vec<_>>().join(" ")
}

/// Notes tenues : le nom au début de la note (et au début de chaque mesure), `_` ensuite.
fn held(v: &[Option<String>], bars: usize) -> String {
    let n = v.len();
    let steps: Vec<Option<String>> = (0..n)
        .map(|i| {
            let prev = (i % 16 != 0).then(|| &v[i - 1]);
            v[i].as_ref().map(|x| if prev.is_some_and(|p| p.as_ref() == Some(x)) { "_".to_string() } else { x.clone() })
        })
        .collect();
    lane_with(&steps, bars, held_bar)
}

/// Ce qu'il faut savoir pour écrire le set.
pub struct DjInfo<'a> {
    pub name: &'a str,
    pub deck: char,
    /// Mesures transcrites (numérotées depuis 1).
    pub first_bar: i64,
    pub bpm: f64,
    /// Décalage en doubles-croches entre les mesures du set (celles du maître) et celles du morceau.
    pub rot: usize,
}

/// Le set `.dj` qui rejoue la transcription, calé sur le morceau.
pub fn to_dj(t: &Transcript, info: &DjInfo) -> String {
    let l = info.deck.to_ascii_lowercase();
    let head = format!(
        "// « {} » (deck {}) transcrit par Platine : batterie, basse, accords, mélodie et chant\n\
         // des mesures {} à {}, lus dans les stems. Il joue calé sur le morceau.\n\
         // Coupe un stem (`stem {l} batterie off`, `basse`, `melodie`, `voix`) : sa piste prend le relais.\n\
         // Tout se change en direct.\n\
         bpm {:.2}\n\n",
        info.name,
        info.deck,
        info.first_bar,
        info.first_bar + t.bars as i64 - 1,
        info.bpm
    );
    head + &dj_body(t, info.rot)
}

/// Les pistes du set (kick, clap, hats, basse, accords, lead, chant), `shift` : décalage en
/// doubles-croches entre les mesures du set et le début de la transcription.
pub fn dj_body(t: &Transcript, shift: usize) -> String {
    let n = t.bars as usize * 16;
    let bars = t.bars as usize;
    let rot = |i: usize| (i + shift) % n.max(1);
    let drum = |v: &[bool], s: &str| -> Option<String> { v.iter().any(|x| *x).then(|| lane(&(0..n).map(|i| v[rot(i)].then(|| s.to_string())).collect::<Vec<_>>(), bars)) };
    // Une ligne de notes : une note qui recommence (même hauteur) garde son nom, sinon `_`.
    let line = |v: &[Option<(i32, bool)>]| -> Option<String> {
        v.iter().any(Option::is_some).then(|| {
            let steps: Vec<Option<String>> = (0..n)
                .map(|i| {
                    v[rot(i)].map(|(m, new)| if new || i % 16 == 0 || v[rot((i + n - 1) % n)].is_none() { note_name(m) } else { "_".to_string() })
                })
                .collect();
            lane_with(&steps, bars, held_bar)
        })
    };
    let chords = t.chords.iter().any(Option::is_some).then(|| held(&(0..n).map(|i| t.chords.get(rot(i) / 8).copied().flatten().map(|c| c.name())).collect::<Vec<_>>(), bars));
    let mut s = String::new();
    let mut put = |name: &str, synth: &str, pat: Option<String>, rest: &str| match pat {
        Some(p) => s.push_str(&format!("{name:<6} {synth}\"{p}\"  {rest}\n")),
        None => s.push_str(&format!("// {name} : rien entendu\n")),
    };
    put("kick", "", drum(&t.kick, "bd"), "gain 0.95");
    put("clap", "", drum(&t.snare, "cp"), "gain 0.6 verb 0.2");
    put("hats", "", drum(&t.hats, "hh"), "gain 0.4 hpf 7000");
    put("bass", "saw ", line(&t.bass), "lpf 700 res 0.25 att 0.005 dec 0.25 sus 0.7 rel 0.05 gain 0.45");
    put("chords", "supersaw ", chords, "lpf 2400 att 0.04 sus 0.8 rel 0.3 chorus 0.4 gain 0.22");
    put("lead", "square ", line(&t.lead), "lpf 3200 att 0.005 dec 0.2 sus 0.5 rel 0.12 delay 0.2 gain 0.2");
    put("chant", "tri ", line(&t.voice), "att 0.01 sus 0.8 rel 0.1 gain 0.3");
    s
}

/// Le pont codé : `bars` mesures, la première moitié jouée avec ce qu'on a lu de A (qui part), la
/// seconde avec ce qu'on a lu de B (qui arrive). Les charlestons de B entrent deux mesures avant la
/// moitié, le kick respire sur le dernier temps avant elle. `pivot` (tonalité de B, si les deux ne
/// vont pas ensemble) : la dernière demi-mesure de A devient l'accord de dominante de B (V7), basse
/// sur sa fondamentale, pour que B arrive comme une résolution.
pub fn bridge(a: &Transcript, b: &Transcript, bars: u32, pivot: Option<Key>) -> Transcript {
    let bars = bars.max(2) & !1;
    let n = bars as usize * 16;
    let half = n / 2;
    let (an, bn) = ((a.bars as usize * 16).max(1), (b.bars as usize * 16).max(1));
    let pick = |i: usize| if i < half { (true, i % an) } else { (false, (i - half) % bn) };
    let notes = |fa: &[Option<(i32, bool)>], fb: &[Option<(i32, bool)>]| -> Vec<Option<(i32, bool)>> {
        (0..n)
            .map(|i| match pick(i) {
                (true, j) => fa.get(j).copied().flatten(),
                (false, j) => fb.get(j).copied().flatten(),
            })
            .collect()
    };
    let hits = |fa: &[bool], fb: &[bool]| -> Vec<bool> {
        (0..n)
            .map(|i| match pick(i) {
                (true, j) => fa.get(j).copied().unwrap_or(false),
                (false, j) => fb.get(j).copied().unwrap_or(false),
            })
            .collect()
    };
    let mut kick = hits(&a.kick, &b.kick);
    let snare = hits(&a.snare, &b.snare);
    let mut hats = hits(&a.hats, &b.hats);
    // Les charlestons de B, deux mesures (au plus la moitié de la moitié) avant leur entrée.
    let early = 32.min(half / 2);
    for (i, h) in hats.iter_mut().enumerate().take(half).skip(half - early) {
        *h = b.hats.get((i as isize - half as isize).rem_euclid(bn as isize) as usize).copied().unwrap_or(false);
    }
    // Une respiration : pas de kick sur le dernier temps avant la moitié.
    for k in kick.iter_mut().take(half).skip(half - 4) {
        *k = false;
    }
    let mut bass = notes(&a.bass, &b.bass);
    let mut lead = notes(&a.lead, &b.lead);
    let mut voice = notes(&a.voice, &b.voice);
    let (ah, bh) = ((a.bars as usize * 2).max(1), (b.bars as usize * 2).max(1));
    let mut chords: Vec<Option<Chord>> =
        (0..bars as usize * 2).map(|h| if h < bars as usize { a.chords.get(h % ah).copied().flatten() } else { b.chords.get((h - bars as usize) % bh).copied().flatten() }).collect();
    if let Some(k) = pivot {
        let root = (k.tonic as i32 + 7).rem_euclid(12);
        chords[bars as usize - 1] = Some(Chord { root, kind: "7" });
        for i in half - 8..half {
            bass[i] = Some((36 + root, i == half - 8));
            lead[i] = None;
            voice[i] = None;
        }
    }
    Transcript { bars, kick, snare, hats, bass, lead, voice, chords }
}

/// Ce qu'il faut savoir pour écrire le pont.
pub struct BridgeInfo<'a> {
    pub from: (&'a str, char),
    pub to: (&'a str, char),
    pub bpm: f64,
    /// Décalage en doubles-croches : le pas 0 du pont tombe sur le départ choisi.
    pub rot: usize,
    /// L'accord pivot, s'il y en a un (`g3'7`).
    pub pivot: Option<String>,
}

/// Le set `.dj` du pont codé.
pub fn bridge_dj(t: &Transcript, info: &BridgeInfo) -> String {
    let half = t.bars / 2;
    let pivot = info.pivot.as_ref().map(|p| format!("// Les tonalités ne vont pas ensemble : mesure {half}, accord pivot {p} (dominante de B), B arrive en résolution.\n")).unwrap_or_default();
    let head = format!(
        "// Pont codé par Platine : « {} » (deck {}) → « {} » (deck {}), {} mesures.\n\
         // Mesures 1 à {half} : la batterie, la basse et les accords de {}, joués en code pendant que le morceau s'efface.\n\
         // Mesures {} à {} : ceux de {}, qui entre dessous ; ses charlestons arrivent avant lui.\n\
         {pivot}\
         // Change ce que tu veux en direct : le pont se rejoue tel quel.\n\
         bpm {:.2}\n\n",
        info.from.0,
        info.from.1,
        info.to.0,
        info.to.1,
        t.bars,
        info.from.1,
        half + 1,
        t.bars,
        info.to.1,
        info.bpm
    );
    head + &dj_body(t, info.rot)
}

/// Nom de fichier sans caractères gênants.
pub fn file_safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || " -_'".contains(c) { c } else { ' ' }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.chars().take(60).collect::<String>().trim().to_string()
}

/// Nom de sample / de piste pour un set : lettres et chiffres seulement (`voixa`, `boucleb2`).
pub fn sample_name(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let b: String = crate::library::fold(base).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let b = if b.is_empty() || b.starts_with(|c: char| c.is_ascii_digit()) { format!("s{b}") } else { b };
    if !taken(&b) {
        return b;
    }
    (2..).map(|k| format!("{b}{k}")).find(|n| !taken(n)).unwrap_or(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(bpm: f64) -> Meta {
        Meta { bpm, first_beat: 0.0, ..Meta::default() }
    }

    #[test]
    fn phrases_et_dosages() {
        let m = meta(120.0);
        // 120 bpm : une mesure = 2 s ; à 9 s on est dans la 5e mesure, 2e phrase de 4 mesures (temps 16).
        assert_eq!(phrase_start(&m, 7.0, 4), 0.0);
        assert_eq!(phrase_start(&m, 9.0, 4), 16.0);
        assert_eq!(phrase_start(&m, 17.0, 4), 32.0);
        assert_eq!(phrase_start(&m, 9.0, 1), 16.0);
        let m2 = Meta { first_beat: 0.5, ..meta(120.0) };
        assert_eq!(phrase_start(&m2, 0.2, 4), 0.0, "avant le premier temps : la première phrase");
        assert_eq!(gains_of("acapella").unwrap().0, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(gains_of("instru").unwrap().0, [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(gains_of("basse").unwrap().0, [0.0, 0.0, 1.0, 0.0]);
        assert!(gains_of("guitare").is_none());
        // Rendu : stems à 1 → le morceau ; voix seule → le stem voix.
        let audio = Audio { data: vec![0.5, 0.5, 0.25, 0.25], sr: 2.0 };
        let st = Stems { data: [vec![8192, 8192, 0, 0], vec![0, 0, 8192, 8192], vec![0; 4]] };
        assert_eq!(render(&audio, Some(&st), [1.0; 4], 0.0, 1.0), vec![0.5, 0.5, 0.25, 0.25]);
        assert_eq!(render(&audio, Some(&st), [1.0, 0.0, 0.0, 0.0], 0.0, 1.0), vec![0.25, 0.25, 0.0, 0.0]);
        assert_eq!(note_name(36), "c2");
        assert_eq!(note_name(39), "eb2");
        assert_eq!(sample_name("Voix A", &|n| n == "voixa"), "voixa2");
        assert_eq!(file_safe("A/B: c'est \"top\""), "A B c'est top");
    }

    /// Une batterie et une basse fabriquées (kick à chaque temps, clap sur 2 et 4, charleston sur
    /// les contretemps, basse c2 puis eb2) sont retrouvées, et le set écrit se lit sans erreur.
    #[test]
    fn transcription_d_un_groove_fabrique() {
        let sr = 44100.0f32;
        let bpm = 125.0;
        let m = meta(bpm);
        let bars = 2u32;
        let secs = m.secs_at(bars as f64 * 4.0) + 0.5;
        let n = (secs * sr as f64) as usize;
        let (mut drums, mut bass) = (vec![0.0f32; n], vec![0.0f32; n]);
        let mut seed = 1u32;
        let (mut h1, mut h2) = (0.0f32, 0.0f32);
        let (mut c1, mut c2) = (0.0f32, 0.0f32);
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        for step in 0..bars as usize * 16 {
            let t = (m.secs_at(step as f64 / 4.0) * sr as f64) as usize;
            let beat = step % 4 == 0;
            for k in 0..(0.12 * sr) as usize {
                let (x, e) = (k as f32 / sr, (-(k as f32) / sr / 0.05).exp());
                if beat {
                    drums[t + k] += 0.8 * e * (std::f32::consts::TAU * 55.0 * x).sin();
                }
                if step % 16 == 4 || step % 16 == 12 {
                    // Clap : bruit filtré autour de 1,5 kHz.
                    let x = noise();
                    c1 += 0.2 * (x - c1);
                    c2 += 0.06 * (x - c2);
                    drums[t + k] += 1.5 * (-(k as f32) / sr / 0.03).exp() * (c1 - c2);
                }
                if step % 4 == 2 {
                    // Charleston : bruit très brillant (différence seconde entre échantillons successifs).
                    let x = noise();
                    let hp = x - 2.0 * h1 + h2;
                    (h2, h1) = (h1, x);
                    drums[t + k] += 0.15 * (-(k as f32) / sr / 0.01).exp() * hp;
                }
            }
            // Basse : une note par temps (c2 sur les mesures paires du temps, eb2 sinon).
            if beat {
                let f = if step % 8 == 0 { 65.41 } else { 77.78 };
                for k in 0..(0.4 * sr) as usize {
                    let x = k as f32 / sr;
                    bass[t + k] = 0.5 * (std::f32::consts::TAU * f * x).sin() * (1.0 - (-(k as f32) / 200.0).exp());
                }
            }
        }
        let to_i16 = |v: &[f32]| v.iter().flat_map(|x| [(x * 32767.0) as i16; 2]).collect::<Vec<i16>>();
        let st = Stems { data: [vec![0; n * 2], to_i16(&drums), to_i16(&bass)] };
        let key = Key::from_camelot("5A"); // C mineur
        // Le morceau = batterie + basse : la mélodie (le reste) est vide.
        let mix: Vec<f32> = drums.iter().zip(&bass).flat_map(|(a, b)| [a + b; 2]).collect();
        let t = transcribe(&m, &Audio { data: mix, sr }, &st, 0.0, bars, key);
        let on = |v: &[bool]| (0..v.len()).filter(|&i| v[i]).collect::<Vec<_>>();
        assert_eq!(on(&t.kick), (0..32).step_by(4).collect::<Vec<_>>(), "kick à chaque temps");
        assert_eq!(on(&t.snare), vec![4, 12, 20, 28], "clap sur 2 et 4");
        assert_eq!(on(&t.hats), (2..32).step_by(4).collect::<Vec<_>>(), "charleston sur les contretemps");
        let notes: Vec<Option<i32>> = (0..32).step_by(4).map(|i| t.bass[i].map(|(m, _)| m)).collect();
        assert_eq!(notes, [36, 39, 36, 39, 36, 39, 36, 39].map(Some).to_vec(), "basse c2 / eb2");
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm, rot: 0 });
        assert!(src.contains("kick   \"bd*4\""), "{src}");
        assert!(src.contains("clap   \"~ cp ~ cp\""), "{src}");
        assert!(src.contains("hats   \"[~ hh]*4\"") || src.contains("hats   \"~ hh ~ hh ~ hh ~ hh\""), "{src}");
        let bank = std::sync::Arc::new(crate::samples::SampleBank::default());
        crate::lang::parse(&src, bank).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        // Décalé d'un temps : le kick reste sur les temps, le clap passe sur 1 et 3.
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm, rot: 4 });
        assert!(src.contains("clap   \"cp*2\""), "{src}");
    }

    /// Une note de synthé (4 harmoniques en dents de scie) ajoutée à `out` de `t0` à `t1` secondes.
    fn synth(out: &mut [f32], sr: f32, midi: i32, t0: f64, t1: f64, amp: f32, decay: f32) {
        let f = 440.0 * 2f32.powf((midi - 69) as f32 / 12.0);
        let (a, b) = ((t0 * sr as f64) as usize, ((t1 * sr as f64) as usize).min(out.len()));
        for (k, o) in out[a..b].iter_mut().enumerate() {
            let x = k as f32 / sr;
            let e = (1.0 - (-x / 0.005).exp()) * if decay > 0.0 { (-x / decay).exp() } else { 1.0 };
            *o += amp * e * (1..=4).map(|h| (std::f32::consts::TAU * f * h as f32 * x).sin() / h as f32).sum::<f32>();
        }
    }

    /// Accords suspendus et add9 : reconnus quand la tierce manque (ou la seconde s'ajoute), et la
    /// basse départage Gsus4 de Csus2 (mêmes notes).
    #[test]
    fn accords_suspendus() {
        let ch = |pcs: &[usize]| {
            let mut c = [0.0f64; 12];
            for p in pcs {
                c[*p] = 1.0;
            }
            c
        };
        let name = |pcs: &[usize], bass: Option<i32>| chord_of(&ch(pcs), bass, None).map(|c| c.name());
        assert_eq!(name(&[0, 4, 7], Some(0)).as_deref(), Some("c3'maj"));
        assert_eq!(name(&[7, 0, 2], Some(7)).as_deref(), Some("g3'sus4"));
        assert_eq!(name(&[7, 0, 2], Some(0)).as_deref(), Some("c3'sus2"));
        assert_eq!(name(&[0, 2, 4, 7], Some(0)).as_deref(), Some("c3'add9"));
        // Une harmonique faible (la quinte de la quinte) ne change pas un accord parfait en add9.
        let mut c = ch(&[0, 4, 7]);
        c[2] = 0.3;
        assert_eq!(chord_of(&c, Some(0), None).map(|c| c.name()).as_deref(), Some("c3'maj"));
    }

    /// Des accords tenus (Cm, Ab, Fm, G, une demi-mesure chacun) sont reconnus ; une mélodie
    /// jouée seule (c5 eb5 g5, la dernière tenue) est retrouvée ; le set se lit sans erreur.
    #[test]
    fn accords_et_melodie() {
        let sr = 44100.0f32;
        let m = meta(120.0);
        let n = (4.5 * sr) as usize;
        let mut chords = vec![0.0f32; n];
        for (h, notes) in [[60, 63, 67], [56, 60, 63], [53, 56, 60], [55, 59, 62]].iter().enumerate() {
            for &p in notes {
                synth(&mut chords, sr, p, h as f64, h as f64 + 1.0, 0.12, 0.0);
            }
        }
        let silent = || Stems { data: [vec![0; n * 2], vec![0; n * 2], vec![0; n * 2]] };
        let stereo = |v: &[f32]| v.iter().flat_map(|x| [*x; 2]).collect::<Vec<f32>>();
        let key = Key::from_camelot("5A"); // C mineur
        let t = transcribe(&m, &Audio { data: stereo(&chords), sr }, &silent(), 0.0, 2, key);
        let names: Vec<String> = t.chords.iter().map(|c| c.map(|c| c.name()).unwrap_or_default()).collect();
        assert_eq!(names, ["c3'min", "ab3'maj", "f3'min", "g3'maj"]);
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm: 120.0, rot: 0 });
        assert!(src.contains("chords supersaw \"<[c3'min ab3'maj] [f3'min g3'maj]>\""), "{src}");
        let bank = std::sync::Arc::new(crate::samples::SampleBank::default());
        crate::lang::parse(&src, bank.clone()).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        // Décalé d'une demi-mesure : chaque mesure commence par le 2e accord de la précédente.
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm: 120.0, rot: 8 });
        assert!(src.contains("\"<[ab3'maj f3'min] [g3'maj c3'min]>\""), "{src}");

        // Mélodie : c5, eb5, g5 (tenue deux temps), à chaque mesure.
        let mut lead = vec![0.0f32; n];
        for bar in 0..2 {
            let b = bar as f64 * 2.0;
            synth(&mut lead, sr, 72, b, b + 0.48, 0.3, 0.25);
            synth(&mut lead, sr, 75, b + 0.5, b + 0.98, 0.3, 0.25);
            synth(&mut lead, sr, 79, b + 1.0, b + 1.95, 0.3, 0.0);
        }
        let t = transcribe(&m, &Audio { data: stereo(&lead), sr }, &silent(), 0.0, 2, key);
        let starts: Vec<(usize, i32)> = (0..32).filter_map(|i| t.lead[i].filter(|x| x.1).map(|x| (i, x.0))).collect();
        assert_eq!(starts, [(0, 72), (4, 75), (8, 79), (16, 72), (20, 75), (24, 79)]);
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm: 120.0, rot: 0 });
        assert!(src.contains("lead   square \"c5 eb5 g5 _\""), "{src}");
        crate::lang::parse(&src, bank).unwrap_or_else(|e| panic!("{e:?}\n{src}"));

        // Chant : eb4 puis g4 (une demi-mesure chacune), une voix douce avec du vibrato, dans le stem voix.
        let mut voc = vec![0.0f32; n];
        for (h, f) in [(0usize, 311.13f32), (1, 392.0), (2, 311.13), (3, 392.0)] {
            let a = (h as f32 * sr) as usize;
            for k in 0..(0.9 * sr) as usize {
                let x = k as f32 / sr;
                let ph = std::f32::consts::TAU * (f * x + 0.012 * f / 5.0 * (1.0 - (std::f32::consts::TAU * 5.0 * x).cos()) / std::f32::consts::TAU);
                voc[a + k] = 0.3 * (1.0 - (-x / 0.02).exp()) * (ph.sin() + 0.3 * (2.0 * ph).sin());
            }
        }
        let st = Stems { data: [voc.iter().flat_map(|x| [(x * 32767.0) as i16; 2]).collect(), vec![0; n * 2], vec![0; n * 2]] };
        let t = transcribe(&m, &Audio { data: stereo(&voc), sr }, &st, 0.0, 2, key);
        let starts: Vec<(usize, i32)> = (0..32).filter_map(|i| t.voice[i].filter(|x| x.1).map(|x| (i, x.0))).collect();
        assert_eq!(starts, [(0, 63), (8, 67), (16, 63), (24, 67)]);
        assert!(t.lead.iter().all(Option::is_none), "la voix n'est pas dans la mélodie");
    }
}
