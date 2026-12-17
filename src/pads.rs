//! Pads : 8 sons courts déclenchés en direct (corne de brume, sirène, jingles, voix…).
//! Deux sons sont fabriqués ici, les autres viennent de fichiers ; l'affectation est gardée
//! dans `%LOCALAPPDATA%\platine\pads.txt`.

use std::f32::consts::TAU;
use std::path::PathBuf;

use crate::media::{self, Audio};

pub const PADS: usize = 8;

/// Ce qu'il y a sur un pad.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Airhorn,
    Siren,
    File(PathBuf),
    /// Boucle de `bars` mesures (capturée par le sampler, ou un fichier), jouée calée sur le maître.
    Loop { path: PathBuf, bars: u32 },
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Airhorn => "corne de brume".into(),
            Source::Siren => "sirène".into(),
            Source::File(p) => p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            Source::Loop { path, bars } => format!("boucle {bars} mes. · {}", path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
        }
    }

    /// Le son, à la fréquence `sr` pour les sons fabriqués (les fichiers gardent la leur).
    pub fn render(&self, sr: f32) -> Result<Audio, String> {
        match self {
            Source::Airhorn => Ok(airhorn(sr)),
            Source::Siren => Ok(siren(sr)),
            Source::File(p) => media::decode(p),
            Source::Loop { path, .. } => media::decode(path),
        }
    }

    pub(crate) fn to_text(&self) -> String {
        match self {
            Source::Airhorn => "airhorn".into(),
            Source::Siren => "sirene".into(),
            Source::File(p) => p.to_string_lossy().into_owned(),
            Source::Loop { path, bars } => format!("loop {bars} {}", path.to_string_lossy()),
        }
    }

    /// Mesures d'une boucle (0 : coup unique).
    pub fn bars(&self) -> f32 {
        match self {
            Source::Loop { bars, .. } => *bars as f32,
            _ => 0.0,
        }
    }

    /// `airhorn`, `sirene` / `siren`, `loop 4 fichier.wav`, sinon un chemin de fichier.
    pub fn parse(s: &str) -> Source {
        if let Some((n, p)) = s.trim().strip_prefix("loop ").and_then(|r| r.trim_start().split_once(' '))
            && let Ok(bars) = n.parse::<u32>()
            && (1..=32).contains(&bars)
        {
            return Source::Loop { path: PathBuf::from(p.trim().trim_matches('"')), bars };
        }
        match s.trim() {
            "airhorn" | "corne" => Source::Airhorn,
            "sirene" | "sirène" | "siren" => Source::Siren,
            p => Source::File(PathBuf::from(p.trim_matches('"'))),
        }
    }
}

/// Pads par défaut : la corne de brume sur 1, la sirène sur 2.
pub fn defaults() -> [Option<Source>; PADS] {
    let mut v: [Option<Source>; PADS] = Default::default();
    v[0] = Some(Source::Airhorn);
    v[1] = Some(Source::Siren);
    v
}

fn file() -> PathBuf {
    media::data_dir().join("pads.txt")
}

/// Affectation gardée (sinon celle par défaut).
pub fn load() -> [Option<Source>; PADS] {
    match std::fs::read_to_string(file()) {
        Ok(t) => parse_list(&t),
        Err(_) => defaults(),
    }
}

fn parse_list(text: &str) -> [Option<Source>; PADS] {
    let mut v: [Option<Source>; PADS] = Default::default();
    for line in text.lines() {
        if let Some((n, src)) = line.split_once(' ')
            && let Ok(n @ 1..=PADS) = n.parse::<usize>()
        {
            v[n - 1] = Some(Source::parse(src));
        }
    }
    v
}

fn list_text(v: &[Option<Source>; PADS]) -> String {
    v.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| format!("{} {}\n", i + 1, s.to_text()))).collect()
}

pub fn save(v: &[Option<Source>; PADS]) {
    let _ = std::fs::create_dir_all(media::data_dir());
    let _ = std::fs::write(file(), list_text(v));
}

/// Corne de brume façon sound system : trois coups brefs puis un long, en dents de scie
/// désaccordées qui tombent un peu en fin de note, saturées.
pub fn airhorn(sr: f32) -> Audio {
    let blasts = [(0.0, 0.11), (0.16, 0.11), (0.32, 0.11), (0.48, 0.75)];
    let len = ((0.48 + 0.75 + 0.05) * sr) as usize;
    let mut out = vec![0f32; len * 2];
    let mut ph = [0f32; 3];
    for (start, dur) in blasts {
        let (a, n) = ((start * sr) as usize, (dur * sr) as usize);
        for k in 0..n {
            let t = k as f32 / sr;
            let left = dur - t;
            // Attaque de 5 ms, relâche de 30 ms, et la note qui baisse d'un quart de ton à la fin.
            let env = (t / 0.005).min(1.0) * (left / 0.03).min(1.0);
            let drop = 1.0 - 0.015 * (1.0 - (left / 0.15).min(1.0));
            let mut s = 0.0;
            for (i, det) in [1.0f32, 1.006, 0.994].iter().enumerate() {
                ph[i] = (ph[i] + 466.0 * det * drop / sr).fract();
                s += ph[i] * 2.0 - 1.0;
            }
            let v = (s * 0.9).tanh() * 0.6 * env;
            out[(a + k) * 2] = v;
            out[(a + k) * 2 + 1] = v;
        }
    }
    Audio { data: out, sr }
}

/// Sirène : un carré adouci qui monte et descend quatre fois par seconde, sur 2,5 s.
pub fn siren(sr: f32) -> Audio {
    let len = (2.5 * sr) as usize;
    let mut out = vec![0f32; len * 2];
    let mut ph = 0f32;
    for k in 0..len {
        let t = k as f32 / sr;
        let f = 900.0 + 450.0 * (TAU * 4.0 * t).sin();
        ph = (ph + f / sr).fract();
        let env = (t / 0.01).min(1.0) * ((2.5 - t) / 0.2).min(1.0);
        let v = ((TAU * ph).sin() * 3.0).tanh() * 0.35 * env;
        out[k * 2] = v;
        out[k * 2 + 1] = v;
    }
    Audio { data: out, sr }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sons_fabriques() {
        let a = airhorn(48000.0);
        assert!((a.secs() - 1.28).abs() < 0.01);
        let peak = a.data.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 0.3 && peak < 1.0, "{peak}");
        // Les trois coups brefs sont séparés par du silence.
        let at = |t: f32| a.data[((t * 48000.0) as usize) * 2].abs();
        assert!(at(0.13) < 1e-6 && at(0.05) > 0.0);
        let s = siren(44100.0);
        assert!((s.secs() - 2.5).abs() < 0.01);
    }

    #[test]
    fn affectation_texte() {
        let mut v = defaults();
        v[4] = Some(Source::File(PathBuf::from("C:/jingles/Mon jingle.wav")));
        v[5] = Some(Source::Loop { path: PathBuf::from("C:/pads/pad 6.wav"), bars: 4 });
        let back = parse_list(&list_text(&v));
        assert_eq!(back, v);
        assert_eq!(back[4].as_ref().unwrap().label(), "Mon jingle");
        assert_eq!(Source::parse("sirène"), Source::Siren);
        assert_eq!(back[5].as_ref().unwrap().bars(), 4.0);
        assert_eq!(Source::parse("loop 2 D:/boucles/drums.wav"), Source::Loop { path: PathBuf::from("D:/boucles/drums.wav"), bars: 2 });
        assert!(matches!(Source::parse("loop 99 x.wav"), Source::File(_)), "hors limites : un fichier");
    }
}
