//! Morceaux à mixer : décodage (MP3, FLAC, OGG, AAC/M4A, ALAC, WAV, AIFF), analyse
//! du tempo et de la grille, mémoire des hot cues entre deux sessions.

use std::path::{Path, PathBuf};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::analysis;

/// Un morceau décodé en entier, stéréo entrelacé.
pub struct Audio {
    pub data: Vec<f32>,
    pub sr: f32,
}

impl Audio {
    pub fn frames(&self) -> usize {
        self.data.len() / 2
    }
    pub fn secs(&self) -> f64 {
        self.frames() as f64 / self.sr as f64
    }
}

/// Extensions reconnues par `load`.
pub const EXTENSIONS: [&str; 9] = ["mp3", "flac", "ogg", "oga", "wav", "m4a", "aac", "aif", "aiff"];

pub fn is_media(p: &Path) -> bool {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

pub fn decode(path: &Path) -> Result<Audio, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{} : {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("format non reconnu : {e}"))?;
    let track = format.default_track(TrackType::Audio).ok_or("aucune piste audio dans le fichier")?;
    let track_id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("piste audio illisible")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| format!("codec non géré : {e}"))?;
    let mut data = Vec::new();
    let mut sr = 0u32;
    let mut buf: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(Error::IoError(_)) => break, // fin de fichier tronquée : on garde ce qui a été lu
            Err(e) => return Err(format!("lecture : {e}")),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(b) => {
                let ch = b.spec().channels().count().max(1);
                sr = b.spec().rate();
                buf.resize(b.samples_interleaved(), 0.0);
                b.copy_to_slice_interleaved(&mut buf);
                // Ramené en stéréo : mono dupliqué, multicanal réduit aux deux premiers canaux.
                for fr in buf.chunks(ch) {
                    let l = fr[0];
                    let r = if ch > 1 { fr[1] } else { l };
                    data.push(l);
                    data.push(r);
                }
            }
            Err(Error::DecodeError(_)) => {} // trame abîmée : on continue
            Err(e) => return Err(format!("décodage : {e}")),
        }
    }
    if data.is_empty() || sr == 0 {
        return Err("fichier vide".into());
    }
    Ok(Audio { data, sr: sr as f32 })
}

/// Mono pour l'analyse.
pub fn mono(a: &Audio) -> Vec<f32> {
    a.data.chunks(2).map(|c| (c[0] + c[1]) * 0.5).collect()
}

/// Ce qu'on retient d'un morceau d'une session à l'autre.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub bpm: f64,
    /// Premier temps de mesure, en secondes.
    pub first_beat: f64,
    /// Point de cue (secondes).
    pub cue: f64,
    /// Hot cues 1 à 8 (secondes).
    pub hot: [Option<f64>; 8],
    /// Vrai si la grille a été corrigée à la main (pas de nouvelle analyse).
    pub manual: bool,
}

impl Meta {
    pub fn from_grid(g: analysis::Grid) -> Meta {
        Meta { bpm: g.bpm, first_beat: g.first_beat, cue: g.first_beat, hot: [None; 8], manual: false }
    }

    /// Battement (temps) du morceau à `secs` ; 0 = premier temps de mesure.
    pub fn beat_at(&self, secs: f64) -> f64 {
        (secs - self.first_beat) * self.bpm / 60.0
    }
    pub fn secs_at(&self, beat: f64) -> f64 {
        self.first_beat + beat * 60.0 / self.bpm
    }
    /// Instant ramené sur le temps le plus proche de la grille.
    pub fn snap(&self, secs: f64) -> f64 {
        self.secs_at(self.beat_at(secs).round()).max(0.0)
    }

    fn to_text(&self) -> String {
        let mut s = format!("bpm {:.4}\nfirst {:.5}\ncue {:.5}\n", self.bpm, self.first_beat, self.cue);
        for (i, h) in self.hot.iter().enumerate() {
            if let Some(t) = h {
                s.push_str(&format!("hot {} {t:.5}\n", i + 1));
            }
        }
        if self.manual {
            s.push_str("manual\n");
        }
        s
    }

    fn from_text(t: &str) -> Option<Meta> {
        let mut m = Meta { bpm: 0.0, first_beat: 0.0, cue: 0.0, hot: [None; 8], manual: false };
        for line in t.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| w.get(i).and_then(|x| x.parse::<f64>().ok());
            match w.first().copied() {
                Some("bpm") => m.bpm = num(1)?,
                Some("first") => m.first_beat = num(1)?,
                Some("cue") => m.cue = num(1)?,
                Some("hot") => {
                    let i = num(1)? as usize;
                    if (1..=8).contains(&i) {
                        m.hot[i - 1] = Some(num(2)?);
                    }
                }
                Some("manual") => m.manual = true,
                _ => {}
            }
        }
        (m.bpm > 20.0 && m.bpm < 400.0).then_some(m)
    }
}

/// Dossier où Platine range ses analyses (rien n'est écrit à côté de ta musique).
fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("platine").join("pistes")
}

/// Fichier d'analyse d'un morceau : nommé d'après son chemin et sa taille.
fn meta_path(track: &Path) -> PathBuf {
    let size = std::fs::metadata(track).map(|m| m.len()).unwrap_or(0);
    let key = crate::lang::name_hash(&format!("{}|{size}", track.display()));
    let stem = track.file_stem().map(|s| s.to_string_lossy().chars().filter(|c| c.is_alphanumeric()).take(24).collect::<String>()).unwrap_or_default();
    cache_dir().join(format!("{stem}-{key:016x}.txt"))
}

pub fn load_meta(track: &Path) -> Option<Meta> {
    Meta::from_text(&std::fs::read_to_string(meta_path(track)).ok()?)
}

/// Efface l'analyse gardée d'un morceau.
#[cfg(test)]
pub fn forget_meta(track: &Path) {
    let _ = std::fs::remove_file(meta_path(track));
}

pub fn save_meta(track: &Path, m: &Meta) {
    let p = meta_path(track);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, m.to_text());
}

/// Décode et analyse (ou relit l'analyse gardée). Long : à appeler hors du thread audio et de l'interface.
pub fn open(path: &Path) -> Result<(Audio, Meta, bool), String> {
    let audio = decode(path)?;
    if let Some(m) = load_meta(path) {
        return Ok((audio, m, false));
    }
    let grid = analysis::analyze(&mono(&audio), audio.sr).ok_or("tempo introuvable (morceau sans rythme ?) — règle-le avec « grid D bpm 128 »")?;
    let m = Meta::from_grid(grid);
    save_meta(path, &m);
    Ok((audio, m, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_aller_retour() {
        let _cpu = crate::heavy_test();
        let mut m = Meta { bpm: 127.98, first_beat: 0.372, cue: 12.5, hot: [None; 8], manual: true };
        m.hot[2] = Some(64.25);
        assert_eq!(Meta::from_text(&m.to_text()), Some(m.clone()));
        assert!(Meta::from_text("bpm 0").is_none());
        assert!(Meta::from_text("n'importe quoi").is_none());
        assert!((m.snap(m.secs_at(10.3)) - m.secs_at(10.0)).abs() < 1e-9);
    }

    #[test]
    fn decode_wav() {
        let _cpu = crate::heavy_test();
        let dir = std::env::temp_dir().join(format!("platine-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for i in 0..44100 {
            w.write_sample(((i as f32 * 0.05).sin() * 16000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        let a = decode(&p).unwrap();
        assert_eq!(a.sr, 44100.0);
        assert_eq!(a.frames(), 44100);
        assert_eq!(a.data[200], a.data[201], "mono dupliqué en stéréo");
        assert!(is_media(&p) && !is_media(Path::new("set.dj")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
