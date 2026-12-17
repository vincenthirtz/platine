//! Profil d'un morceau d'après son son : énergie (1 à 5), ambiance et style probable.
//!
//! Rien de magique ni d'appris : quelques mesures simples, pondérées.
//! - sonie (un morceau masterisé fort pousse) ;
//! - tempo ;
//! - « punch » : comment le niveau remonte d'une tranche de 23 ms à l'autre (attaques, kicks) ;
//! - part des aigus (charleys, brillance) et des basses ;
//! - « plein » : part du morceau jouée près de son maximum (un morceau qui reste à fond).
//!
//! L'énergie sert au pilote, au planificateur et aux suggestions quand tu n'as pas noté le morceau
//! à la main. L'ambiance mêle le mode (mineur / majeur, d'après la tonalité) et la brillance ; le style
//! est une estimation d'après le tempo et le son, affichée comme telle.

/// Ce que Platine estime d'un morceau.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    /// 1.0 (calme) … 5.0 (à fond).
    pub energy: f32,
    pub mood: &'static str,
    pub style: &'static str,
}

/// Mesures brutes (pour le réglage et les tests).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Features {
    /// Niveau (LUFS si connu, sinon dBFS moyen).
    pub loud: f32,
    /// Remontée moyenne du niveau d'une tranche à l'autre (dB).
    pub punch: f32,
    /// Part d'énergie au-dessus de ~4 kHz et sous ~150 Hz.
    pub bright: f32,
    pub bass: f32,
    /// Part des tranches à moins de 6 dB du maximum du morceau.
    pub full: f32,
}

fn alpha(fc: f32, sr: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * fc / sr).exp()
}

/// Mesure les caractéristiques d'un signal mono ; `lufs` remplace le niveau moyen s'il est connu.
pub fn features(mono: &[f32], sr: f32, lufs: Option<f32>) -> Option<Features> {
    let hop = ((sr * 0.023) as usize).max(64);
    let (a_low, a_high) = (alpha(150.0, sr), alpha(4000.0, sr));
    let (mut lp_low, mut lp_high) = (0f32, 0f32);
    let (mut acc, mut acc_low, mut acc_high) = (0f64, 0f64, 0f64);
    let mut frames: Vec<(f64, f64, f64)> = Vec::with_capacity(mono.len() / hop + 1);
    for (i, &x) in mono.iter().enumerate() {
        lp_low += a_low * (x - lp_low);
        lp_high += a_high * (x - lp_high);
        let high = x - lp_high;
        acc += (x * x) as f64;
        acc_low += (lp_low * lp_low) as f64;
        acc_high += (high * high) as f64;
        if (i + 1) % hop == 0 {
            frames.push((acc / hop as f64, acc_low / hop as f64, acc_high / hop as f64));
            (acc, acc_low, acc_high) = (0.0, 0.0, 0.0);
        }
    }
    // Les silences (début, fin, coupures) ne comptent pas.
    let live: Vec<(f64, f64, f64)> = frames.into_iter().filter(|f| f.0 > 1e-6).collect();
    if live.len() < 20 {
        return None;
    }
    let db = |e: f64| (10.0 * e.max(1e-12).log10()) as f32;
    let dbs: Vec<f32> = live.iter().map(|f| db(f.0)).collect();
    let total: f64 = live.iter().map(|f| f.0).sum();
    let loud = lufs.unwrap_or_else(|| db(total / live.len() as f64));
    let punch = dbs.windows(2).map(|w| (w[1] - w[0]).max(0.0)).sum::<f32>() / (dbs.len() - 1) as f32;
    let bright = (live.iter().map(|f| f.2).sum::<f64>() / total) as f32;
    let bass = (live.iter().map(|f| f.1).sum::<f64>() / total) as f32;
    let mut sorted = dbs.clone();
    sorted.sort_by(f32::total_cmp);
    let top = sorted[(sorted.len() as f32 * 0.95) as usize - 1];
    let full = dbs.iter().filter(|&&d| d > top - 6.0).count() as f32 / dbs.len() as f32;
    Some(Features { loud, punch, bright, bass, full })
}

fn norm(x: f32, lo: f32, hi: f32) -> f32 {
    ((x - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// Énergie 1 … 5 d'après les mesures et le tempo.
pub fn energy(f: &Features, bpm: f64) -> f32 {
    let raw = 0.30 * norm(f.loud, -20.0, -7.0) + 0.25 * norm(bpm as f32, 75.0, 140.0) + 0.25 * norm(f.punch, 0.5, 1.6) + 0.10 * norm(f.bright, 0.0, 0.06) + 0.10 * f.full;
    ((1.0 + 4.0 * raw) * 10.0).round() / 10.0
}

/// Ambiance : énergie, mode (Camelot « A » = mineur, « B » = majeur) et brillance.
pub fn mood(energy: f32, key: Option<&str>, bright: f32) -> &'static str {
    let minor = key.is_some_and(|k| k.ends_with('A'));
    let major = key.is_some_and(|k| k.ends_with('B'));
    match (energy, minor, major) {
        (e, _, true) if e < 2.5 => "chill",
        (e, _, _) if e < 2.5 => "planant",
        (e, _, true) if e < 3.7 => "groovy",
        (e, true, _) if e < 3.7 => "hypnotique",
        (e, _, _) if e < 3.7 => "groovy",
        (_, _, true) => "euphorique",
        (_, true, _) if bright < 0.02 => "sombre",
        _ => "intense",
    }
}

/// Style probable d'après le tempo et le son (une estimation, pas une étiquette sûre).
pub fn style(bpm: f64, f: &Features, minor: bool) -> &'static str {
    let b = bpm as f32;
    match b {
        b if b < 80.0 => if f.punch > 1.2 { "hip-hop" } else { "ambient / downtempo" },
        b if b < 100.0 => if f.bass > 0.35 || f.punch > 1.2 { "hip-hop / lo-fi" } else { "downtempo" },
        b if b < 115.0 => "afro / deep house",
        b if b < 126.0 => "house",
        b if b < 136.0 => if minor || f.bright < 0.02 { "techno" } else { "tech-house" },
        b if b < 150.0 => if minor { "trance / hard techno" } else { "trance" },
        b if b < 165.0 => "hardstyle / jungle",
        b if b < 185.0 => "drum & bass",
        _ => "hardcore",
    }
}

/// Le profil complet d'un morceau.
pub fn analyse(mono: &[f32], sr: f32, bpm: f64, lufs: Option<f32>, key: Option<&str>) -> Option<Profile> {
    let f = features(mono, sr, lufs)?;
    let e = energy(&f, bpm);
    Some(Profile { energy: e, mood: mood(e, key, f.bright), style: style(bpm, &f, key.is_some_and(|k| k.ends_with('A'))) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `secs` secondes : un kick (sinus grave qui décroît) tous les `beat` s, plus un charley et une nappe.
    fn track(sr: f32, secs: f32, beat: f32, kick: f32, hats: f32, pad: f32) -> Vec<f32> {
        let mut seed = 1u32;
        (0..(sr * secs) as usize)
            .map(|i| {
                let t = i as f32 / sr;
                let tb = t % beat;
                let k = kick * (std::f32::consts::TAU * 55.0 * tb).sin() * (-tb * 18.0).exp();
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0;
                let th = (t + beat / 2.0) % beat;
                let h = hats * noise * (-th * 60.0).exp();
                let p = pad * (std::f32::consts::TAU * 220.0 * t).sin() * 0.5;
                k + h + p
            })
            .collect()
    }

    #[test]
    fn energie_calme_et_energie_club() {
        let sr = 22050.0;
        let calm = track(sr, 12.0, 60.0 / 80.0, 0.0, 0.0, 0.15);
        let club = track(sr, 12.0, 60.0 / 130.0, 0.9, 0.35, 0.1);
        let (fc, fk) = (features(&calm, sr, None).unwrap(), features(&club, sr, None).unwrap());
        assert!(fk.punch > fc.punch * 3.0 && fk.bright > fc.bright, "{fc:?} {fk:?}");
        let (ec, ek) = (energy(&fc, 80.0), energy(&fk, 130.0));
        assert!(ec <= 2.0 && ek >= 3.0 && ek - ec >= 1.5, "calme {ec}, club {ek}");
        assert!((1.0..=5.0).contains(&ec) && (1.0..=5.0).contains(&ek));
        assert_eq!(mood(ec, Some("8B"), fc.bright), "chill");
        assert_eq!(mood(ek, Some("8A"), fk.bright), "hypnotique");
        assert_eq!(mood(4.4, Some("8A"), 0.01), "sombre");
        assert_eq!(mood(4.4, Some("8B"), 0.05), "euphorique");
        assert_eq!(style(128.0, &fk, true), "techno");
        assert_eq!(style(174.0, &fk, true), "drum & bass");
        assert!(features(&vec![0.0; 44100], sr, None).is_none(), "silence : rien à dire");
    }
}
