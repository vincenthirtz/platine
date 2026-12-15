//! Banque de samples : tous les .wav du dossier `samples/` à côté du set.
//!
//! - `samples/kick.wav`        → son `kick`
//! - `samples/vox/*.wav`       → sons `vox:0`, `vox:1`… (ordre alphabétique)

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

pub struct SampleData {
    pub data: Vec<f32>,
    pub sr: f32,
}

#[derive(Default)]
pub struct SampleBank {
    pub list: Vec<Arc<SampleData>>,
    pub names: HashMap<String, Vec<u32>>,
}

impl SampleBank {
    /// Charge le dossier ; renvoie aussi les avertissements (fichiers illisibles…).
    pub fn load(dir: &Path) -> (SampleBank, Vec<String>) {
        let mut bank = SampleBank::default();
        let mut warns = Vec::new();
        let Ok(rd) = std::fs::read_dir(dir) else { return (bank, warns) };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                let Ok(sub) = std::fs::read_dir(&p) else { continue };
                let mut files: Vec<_> = sub.flatten().map(|e| e.path()).filter(|f| is_wav(f)).collect();
                files.sort();
                let name = clean_name(&p);
                for f in files {
                    bank.add(&name, &f, &mut warns);
                }
            } else if is_wav(&p) {
                bank.add(&clean_name(&p), &p, &mut warns);
            }
        }
        (bank, warns)
    }

    fn add(&mut self, name: &str, path: &Path, warns: &mut Vec<String>) {
        match read_wav(path) {
            Ok(s) => {
                self.names.entry(name.to_string()).or_default().push(self.list.len() as u32);
                self.list.push(Arc::new(s));
            }
            Err(e) => warns.push(format!("{} : {e}", path.display())),
        }
    }

    pub fn describe(&self) -> String {
        let mut v: Vec<String> = self
            .names
            .iter()
            .map(|(k, ids)| if ids.len() > 1 { format!("{k}:0..{}", ids.len() - 1) } else { k.clone() })
            .collect();
        v.sort();
        v.join(" ")
    }
}

fn is_wav(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

/// Nom utilisable dans un motif : minuscules, lettres/chiffres/_/-.
fn clean_name(p: &Path) -> String {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    stem.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn read_wav(path: &Path) -> Result<SampleData, String> {
    let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        }
    };
    // Mixage en mono : plus simple à rejouer et à panoramiser.
    let data = raw.chunks(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
    Ok(SampleData { data, sr: spec.sample_rate as f32 })
}
