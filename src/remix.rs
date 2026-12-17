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
pub fn transcribe(meta: &Meta, stems: &Stems, sr: f32, start: f64, bars: u32, key: Option<Key>) -> Transcript {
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

    // Basse : niveau par pas ; une note commence quand le son revient ou remonte nettement, et sa
    // hauteur est mesurée par YIN de 40 ms après l'attaque (le kick qui bave s'est éteint) à 220 ms, sur un signal ramené à ~2,4 kHz :
    // le « pompage » d'un sidechain sous le kick ne la fausse plus.
    let bass_sig = mono(&stems.data[2]);
    let dn = (sr / 2400.0).round().max(1.0) as usize;
    let srd = sr / dn as f32;
    let low_b = lowpass(&bass_sig, sr, 400.0, 2);
    let down: Vec<f32> = low_b.chunks(dn).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let step_len = at(1) - at(0);
    let lv: Vec<f32> = (0..n).map(|i| rms(&low_b, at(i), at(i) + step_len)).collect();
    let eb = envelope(&low_b, sr, 8.0);
    let max_lv = lv.iter().copied().fold(0.0f32, f32::max);
    let active: Vec<bool> = lv.iter().map(|l| max_lv >= 0.003 && *l >= (0.12 * max_lv).max(0.003)).collect();
    let onset: Vec<bool> = (0..n).map(|i| active[i] && (i == 0 || !active[i - 1] || strength(&eb, sr, at(i), 10.0) > 0.5 * lv[i])).collect();
    let ms = |m: f32| (m * sr / 1000.0) as isize;
    // None : fenêtre trop courte ; Some(None) : hauteur douteuse (le kick qui bave, un bruit) → silence.
    let pitch = |a: isize, b: isize| -> Option<Option<i32>> {
        let (a, b) = (a.max(0) as usize / dn, b.max(0) as usize / dn);
        let w = down.get(a..b.min(down.len()))?;
        yin(w, srd, 38.0, 320.0).map(|(f, ap)| (ap < 0.25).then(|| {
            let mut m = snap_to_key(69.0 + 12.0 * (f / 440.0).log2(), key);
            while m > 55 {
                m -= 12;
            }
            while m < 24 {
                m += 12;
            }
            m
        }))
    };
    let mut bass = vec![None; n];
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
        let a = at(i) + ms(40.0);
        let b = at(j).min(at(i) + ms(220.0)).max(a + ms(60.0));
        if let Some(m) = pitch(a, b).unwrap_or(prev) {
            bass[i] = Some((m, true));
            for x in bass.iter_mut().take(j).skip(i + 1) {
                *x = Some((m, false));
            }
            prev = Some(m);
        }
        i = j;
    }
    Transcript { bars, kick, snare, hats, bass }
}

/// Nom de note pour les motifs : `c2`, `eb2`… (c4 = 60).
pub fn note_name(m: i32) -> String {
    const N: [&str; 12] = ["c", "db", "d", "eb", "e", "f", "gb", "g", "ab", "a", "bb", "b"];
    format!("{}{}", N[m.rem_euclid(12) as usize], m.div_euclid(12) - 1)
}

/// Motif d'une piste sur plusieurs mesures : une mesure seule si elles sont pareilles, sinon
/// `<[…] […]>` sur la plus courte période qui se répète.
fn lane(steps: &[Option<String>], bars: usize) -> String {
    let per: Vec<String> = (0..bars).map(|b| crate::steps::from_steps(&steps[b * 16..b * 16 + 16])).collect();
    let p = (1..=bars).find(|p| bars.is_multiple_of(*p) && (0..bars).all(|i| per[i] == per[i % p])).unwrap_or(bars);
    if p == 1 {
        return per[0].clone();
    }
    format!("<{}>", per[..p].iter().map(|s| format!("[{s}]")).collect::<Vec<_>>().join(" "))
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
    let n = t.bars as usize * 16;
    let rot = |i: usize| (i + info.rot) % n.max(1);
    let drum = |v: &[bool], s: &str| -> Option<String> {
        v.iter().any(|x| *x).then(|| lane(&(0..n).map(|i| v[rot(i)].then(|| s.to_string())).collect::<Vec<_>>(), t.bars as usize))
    };
    let bass = t.bass.iter().any(Option::is_some).then(|| {
        let steps: Vec<Option<String>> = (0..n)
            .map(|i| {
                t.bass[rot(i)].map(|(m, new)| if new || i % 16 == 0 || t.bass[rot((i + n - 1) % n)].is_none() { note_name(m) } else { "_".to_string() })
            })
            .collect();
        lane(&steps, t.bars as usize)
    });
    let l = info.deck.to_ascii_lowercase();
    let mut s = format!(
        "// « {} » (deck {}) transcrit par Platine : batterie et basse des mesures {} à {}, lues dans les stems.\n\
         // Il joue calé sur le morceau. Essaie `stem {l} batterie off` puis `stem {l} basse off` :\n\
         // ce code prend la place du groove d'origine, et tout se change en direct.\n\
         bpm {:.2}\n\n",
        info.name,
        info.deck,
        info.first_bar,
        info.first_bar + t.bars as i64 - 1,
        info.bpm
    );
    let mut line = |name: &str, pat: Option<String>, rest: &str| match pat {
        Some(p) => s.push_str(&format!("{name:<6}\"{p}\"  {rest}\n")),
        None => s.push_str(&format!("// {name} : rien entendu\n")),
    };
    line("kick", drum(&t.kick, "bd"), "gain 0.95");
    line("clap", drum(&t.snare, "cp"), "gain 0.6 verb 0.2");
    line("hats", drum(&t.hats, "hh"), "gain 0.4 hpf 7000");
    match bass {
        Some(p) => s.push_str(&format!("bass  saw \"{p}\"  lpf 700 res 0.25 att 0.005 dec 0.25 sus 0.7 rel 0.05 gain 0.45\n")),
        None => s.push_str("// bass : rien entendu\n"),
    }
    s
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
        let t = transcribe(&m, &st, sr, 0.0, bars, key);
        let on = |v: &[bool]| (0..v.len()).filter(|&i| v[i]).collect::<Vec<_>>();
        assert_eq!(on(&t.kick), (0..32).step_by(4).collect::<Vec<_>>(), "kick à chaque temps");
        assert_eq!(on(&t.snare), vec![4, 12, 20, 28], "clap sur 2 et 4");
        assert_eq!(on(&t.hats), (2..32).step_by(4).collect::<Vec<_>>(), "charleston sur les contretemps");
        let notes: Vec<Option<i32>> = (0..32).step_by(4).map(|i| t.bass[i].map(|(m, _)| m)).collect();
        assert_eq!(notes, [36, 39, 36, 39, 36, 39, 36, 39].map(Some).to_vec(), "basse c2 / eb2");
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm, rot: 0 });
        assert!(src.contains("kick  \"bd*4\""), "{src}");
        assert!(src.contains("clap  \"~ cp ~ cp\""), "{src}");
        assert!(src.contains("hats  \"[~ hh]*4\"") || src.contains("hats  \"~ hh ~ hh ~ hh ~ hh\""), "{src}");
        let bank = std::sync::Arc::new(crate::samples::SampleBank::default());
        crate::lang::parse(&src, bank).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        // Décalé d'un temps : le kick reste sur les temps, le clap passe sur 1 et 3.
        let src = to_dj(&t, &DjInfo { name: "test", deck: 'A', first_bar: 1, bpm, rot: 4 });
        assert!(src.contains("clap  \"cp*2\""), "{src}");
    }
}
