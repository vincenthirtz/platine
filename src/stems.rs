//! Stems : un morceau séparé en voix, batterie, basse et mélodie, pour les doser en direct.
//!
//! La séparation passe par HT-Demucs (Meta, licence MIT), un réseau de neurones exécuté par ONNX
//! Runtime (Microsoft, licence MIT) via `stem-splitter-core`. Rien n'est livré avec Platine : à la
//! première séparation, ONNX Runtime (l'archive officielle de Microsoft, 78 Mo, dont on ne garde
//! que la DLL) et le modèle (210 Mo) sont téléchargés une fois, leur empreinte SHA-256 vérifiée.
//!
//! La séparation se fait en fond, sur la moitié des cœurs (le son en direct garde le reste) : de
//! l'ordre d'une minute de calcul pour une minute de musique. Le résultat est gardé en FLAC dans
//! `%LOCALAPPDATA%\platine\stems` : la fois suivante, les stems se chargent en une seconde.
//!
//! Seules la voix, la batterie et la basse sont gardées : la mélodie est le morceau moins les trois,
//! et tous stems ouverts, c'est le fichier d'origine qui joue, intact.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::media::{Audio, Stems};

/// Noms des stems, dans l'ordre des niveaux du lecteur.
pub const NAMES: [&str; 4] = ["voix", "batterie", "basse", "mélodie"];
/// Les trois gardés sur disque (la mélodie est le reste).
const FILES: [&str; 3] = ["voix.flac", "batterie.flac", "basse.flac"];

const ORT_URL: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.23.2/onnxruntime-win-x64-1.23.2.zip";
const ORT_SHA256: &str = "0b38df9af21834e41e73d602d90db5cb06dbd1ca618948b8f1d66d607ac9f3cd";
const ORT_IN_ZIP: &str = "onnxruntime-win-x64-1.23.2/lib/";
const ORT_DLLS: [&str; 2] = ["onnxruntime.dll", "onnxruntime_providers_shared.dll"];
const ORT_MAX_BYTES: u64 = 120 << 20;
const MODEL: &str = "htdemucs_ort_v1";

/// Le stem d'après son nom (voix, batterie, basse, mélodie, et quelques synonymes).
pub fn stem_of(word: &str) -> Option<usize> {
    Some(match crate::library::fold(word).as_str() {
        "voix" | "vocal" | "vocals" | "chant" | "v" => 0,
        "batterie" | "batt" | "drums" | "drum" | "kick" | "b" => 1,
        "basse" | "bass" | "basses" => 2,
        "melodie" | "melo" | "other" | "autres" | "instruments" | "m" => 3,
        _ => return None,
    })
}

pub fn dir() -> PathBuf {
    crate::media::data_dir().join("stems")
}

fn cache_root() -> PathBuf {
    dir().join("cache")
}

fn runtime_dll() -> PathBuf {
    dir().join("runtime").join(ORT_DLLS[0])
}

/// Dossier des stems d'un fichier : d'après son chemin, sa taille et sa date (un fichier remplacé
/// est séparé à nouveau).
pub fn cache_dir(path: &Path) -> PathBuf {
    let md = std::fs::metadata(path).ok();
    let len = md.as_ref().map_or(0, |m| m.len());
    let mtime = md.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let h = Sha256::digest(format!("{}|{len}|{mtime}", path.display()).as_bytes());
    cache_root().join(h.iter().take(10).map(|b| format!("{b:02x}")).collect::<String>())
}

pub fn cached(path: &Path) -> bool {
    let d = cache_dir(path);
    FILES.iter().all(|f| d.join(f).is_file())
}

/// Place prise par le cache (octets) et nombre de morceaux.
pub fn cache_size() -> (u64, usize) {
    let mut total = (0, 0);
    for e in std::fs::read_dir(cache_root()).into_iter().flatten().flatten() {
        total.1 += 1;
        for f in std::fs::read_dir(e.path()).into_iter().flatten().flatten() {
            total.0 += f.metadata().map_or(0, |m| m.len());
        }
    }
    total
}

pub fn clear_cache() -> std::io::Result<()> {
    match std::fs::remove_dir_all(cache_root()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Le moteur de séparation est-il installé (ONNX Runtime et modèle) ?
pub fn installed() -> bool {
    runtime_dll().is_file() && model_present()
}

/// Le modèle est-il déjà téléchargé ? (Son empreinte est vérifiée au chargement.)
fn model_present() -> bool {
    let Ok(d) = stem_splitter_core::io::paths::models_cache_dir() else { return false };
    std::fs::read_dir(d).into_iter().flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        n.starts_with("manifest-") && n.ends_with(".json")
    })
}

// ─── Avancement, lu par l'interface ─────────────────────────────────────────

/// Ce que fait le séparateur en ce moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// Fichier en cours.
    pub path: PathBuf,
    /// « téléchargement d'ONNX Runtime », « séparation »…
    pub stage: String,
    /// 0 … 1 (None : on ne sait pas).
    pub frac: Option<f32>,
}

static NOW: Mutex<Option<Progress>> = Mutex::new(None);

pub fn progress() -> Option<Progress> {
    NOW.lock().ok().and_then(|g| g.clone())
}

fn set_progress(stage: &str, frac: Option<f32>) {
    if let Ok(mut g) = NOW.lock()
        && let Some(p) = g.as_mut()
    {
        p.stage = stage.into();
        p.frac = frac;
    }
}

// ─── Installation ───────────────────────────────────────────────────────────

static READY: Mutex<bool> = Mutex::new(false);

/// Installe (la première fois) et prépare ONNX Runtime et le modèle. Bloquant : appelé du thread
/// de séparation.
fn ready(say: &dyn Fn(String)) -> Result<(), String> {
    let mut ok = READY.lock().map_err(|_| "séparateur indisponible")?;
    if *ok {
        return Ok(());
    }
    let dll = runtime_dll();
    if !dll.is_file() {
        say("  ⬇ stems : téléchargement d'ONNX Runtime 1.23.2 (Microsoft, 78 Mo, une seule fois)…".into());
        set_progress("téléchargement d'ONNX Runtime", Some(0.0));
        install_runtime(dll.parent().unwrap_or(Path::new(".")))?;
    }
    // Le calcul prend la moitié des cœurs : l'autre moitié reste au son en direct et à l'interface.
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).div_ceil(2).max(2);
    // SAFETY : lu une seule fois par le séparateur, à sa création ci-dessous ; sous Windows,
    // l'environnement du processus est protégé par un verrou du système.
    if std::env::var_os("STEMMER_ORT_INTRA_THREADS").is_none() {
        unsafe { std::env::set_var("STEMMER_ORT_INTRA_THREADS", threads.to_string()) };
    }
    let env = ort::init_from(&dll).map_err(|e| format!("ONNX Runtime ne se charge pas ({}) : {e}", dll.display()))?;
    env.with_name("platine").commit();
    if !model_present() {
        say("  ⬇ stems : téléchargement du modèle HT-Demucs (210 Mo, une seule fois)…".into());
    }
    stem_splitter_core::set_download_progress_callback(|done, total| {
        if total > 0 {
            set_progress("téléchargement du modèle", Some(done as f32 / total as f32));
        }
    });
    stem_splitter_core::set_split_progress_callback(|p| match p {
        stem_splitter_core::SplitProgress::Chunks { percent, .. } => set_progress("séparation", Some(percent / 100.0)),
        stem_splitter_core::SplitProgress::Stage(s) if s != "read_audio" => set_progress("séparation", None),
        _ => {}
    });
    set_progress("préparation du modèle", None);
    stem_splitter_core::prepare_model(MODEL, None).map_err(|e| format!("modèle de séparation : {e}"))?;
    *ok = true;
    Ok(())
}

/// Télécharge l'archive officielle d'ONNX Runtime, vérifie son empreinte et n'en garde que les DLL.
fn install_runtime(dest: &Path) -> Result<(), String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    std::fs::create_dir_all(dest).map_err(|e| format!("{} : {e}", dest.display()))?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .build()
        .into();
    let res = agent.get(ORT_URL).call().map_err(|e| format!("téléchargement d'ONNX Runtime : {e}"))?;
    let total = res.body().content_length().unwrap_or(78 << 20);
    let mut body = res.into_body().into_reader();
    let tmp = dest.join("onnxruntime.zip.part");
    let mut out = std::fs::File::create(&tmp).map_err(|e| format!("{} : {e}", tmp.display()))?;
    let (mut hash, mut got, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 16]);
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("téléchargement d'ONNX Runtime : {e}"))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > ORT_MAX_BYTES {
            let _ = std::fs::remove_file(&tmp);
            return Err("téléchargement d'ONNX Runtime : archive plus grosse que prévu, abandon".into());
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("{} : {e}", tmp.display()))?;
        set_progress("téléchargement d'ONNX Runtime", Some(got as f32 / total as f32));
    }
    drop(out);
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != ORT_SHA256 {
        let _ = std::fs::remove_file(&tmp);
        return Err("ONNX Runtime : empreinte inattendue, archive écartée".into());
    }
    let file = std::fs::File::open(&tmp).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("archive d'ONNX Runtime : {e}"))?;
    for name in ORT_DLLS {
        let mut f = zip.by_name(&format!("{ORT_IN_ZIP}{name}")).map_err(|e| format!("{name} absent de l'archive : {e}"))?;
        let mut w = std::fs::File::create(dest.join(name)).map_err(|e| format!("{name} : {e}"))?;
        std::io::copy(&mut f, &mut w).map_err(|e| format!("{name} : {e}"))?;
    }
    let _ = std::fs::remove_file(&tmp);
    Ok(())
}

// ─── Séparation et cache ────────────────────────────────────────────────────

/// Sépare un morceau (décodé dans `audio`) et garde le résultat en cache.
fn separate(path: &Path, audio: &Audio, say: &dyn Fn(String)) -> Result<Stems, String> {
    ready(say)?;
    let dir = cache_dir(path);
    let work = dir.with_extension("travail");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{} : {e}", work.display()))?;
    let result = (|| {
        // Le séparateur lit un WAV : le morceau tel que Platine l'a décodé (tous formats).
        let input = work.join("morceau.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: audio.sr as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&input, spec).map_err(|e| format!("WAV de travail : {e}"))?;
        for s in &audio.data {
            w.write_sample(to_i16(*s)).map_err(|e| format!("WAV de travail : {e}"))?;
        }
        w.finalize().map_err(|e| format!("WAV de travail : {e}"))?;
        set_progress("séparation", Some(0.0));
        let opts = stem_splitter_core::SplitOptions { output_dir: work.to_string_lossy().into_owned(), ..Default::default() };
        let r = stem_splitter_core::split_file(&input.to_string_lossy(), opts).map_err(|e| format!("séparation : {e}"))?;
        set_progress("enregistrement", None);
        let mut data: [Vec<i16>; 3] = Default::default();
        for (k, p) in [&r.vocals_path, &r.drums_path, &r.bass_path].into_iter().enumerate() {
            data[k] = fit(&read_wav(Path::new(p))?, audio.sr, audio.frames());
        }
        let stems = Stems { data };
        save(&dir, &stems, audio.sr as u32)?;
        Ok(stems)
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

/// Même échelle que la lecture des stems (`player::Sample`) : un 16 bits relu revient à l'identique.
fn to_i16(x: f32) -> i16 {
    (x * 32768.0).round().clamp(-32768.0, 32767.0) as i16
}

/// Un WAV 16 bits stéréo : (échantillons entrelacés, fréquence).
fn read_wav(p: &Path) -> Result<(Vec<i16>, u32), String> {
    let mut r = hound::WavReader::open(p).map_err(|e| format!("{} : {e}", p.display()))?;
    let spec = r.spec();
    if spec.channels != 2 || spec.bits_per_sample != 16 {
        return Err(format!("{} : format inattendu", p.display()));
    }
    let data = r.samples::<i16>().collect::<Result<Vec<_>, _>>().map_err(|e| format!("{} : {e}", p.display()))?;
    Ok((data, spec.sample_rate))
}

/// Ramène un stem à la fréquence et à la longueur du morceau (le modèle travaille à 44,1 kHz).
fn fit((data, sr): &(Vec<i16>, u32), to_sr: f32, frames: usize) -> Vec<i16> {
    let mut out = Vec::with_capacity(frames * 2);
    let n = data.len() / 2;
    if *sr as f32 == to_sr {
        out.extend_from_slice(&data[..(frames * 2).min(data.len())]);
    } else {
        let step = *sr as f64 / to_sr as f64;
        for i in 0..frames {
            let pos = i as f64 * step;
            if pos as usize >= n {
                break;
            }
            let (l, r) = crate::player::read(data, pos);
            out.push(to_i16(l));
            out.push(to_i16(r));
        }
    }
    out.resize(frames * 2, 0);
    out
}

fn save(dir: &Path, s: &Stems, sr: u32) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    for (k, name) in FILES.iter().enumerate() {
        let part = dir.join(format!("{name}.part"));
        let mut f = crate::publier::FlacOut::create(&part, sr)?;
        for fr in s.data[k].chunks(2) {
            f.push(fr[0] as i32, fr[1] as i32)?;
        }
        f.finish()?;
        std::fs::rename(&part, dir.join(name)).map_err(|e| format!("{name} : {e}"))?;
    }
    Ok(())
}

/// Les stems d'un morceau, s'ils sont en cache et vont avec lui (`frames` : sa longueur).
pub fn load(path: &Path, frames: usize) -> Option<Stems> {
    let dir = cache_dir(path);
    let mut data: [Vec<i16>; 3] = Default::default();
    for (k, name) in FILES.iter().enumerate() {
        let a = crate::media::decode(&dir.join(name)).ok()?;
        if a.frames() != frames {
            return None;
        }
        data[k] = a.data.iter().map(|x| to_i16(*x)).collect();
    }
    Some(Stems { data })
}

/// `platine stems FICHIER [--wav DOSSIER]` : sépare un morceau (gardé en cache) et, si demandé,
/// écrit ses quatre stems en WAV (pour un remix, un edit).
pub fn separate_file(path: &Path, wav_out: Option<&Path>) -> Result<(), String> {
    let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {}", path.display()))?;
    let audio = crate::media::decode(&path)?;
    let t0 = std::time::Instant::now();
    let stems = match cached(&path).then(|| load(&path, audio.frames())).flatten() {
        Some(s) => {
            eprintln!("stems déjà calculés ({})", cache_dir(&path).display());
            s
        }
        None => {
            if let Ok(mut g) = NOW.lock() {
                *g = Some(Progress { path: path.clone(), stage: "préparation".into(), frac: None });
            }
            let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let watch = done.clone();
            let shown = std::thread::spawn(move || {
                let mut last = String::new();
                while !watch.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Some(p) = progress() {
                        let line = format!("{}{}", p.stage, p.frac.map(|f| format!(" {:.0} %", (f * 10.0).floor() * 10.0)).unwrap_or_default());
                        if line != last {
                            eprintln!("  {line}");
                            last = line;
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            });
            let r = separate(&path, &audio, &|s| eprintln!("{}", s.trim_start()));
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = shown.join();
            if let Ok(mut g) = NOW.lock() {
                *g = None;
            }
            let s = r?;
            eprintln!("séparé en {:.0} s ({} de musique)", t0.elapsed().as_secs_f32(), crate::live::clock(audio.secs()));
            s
        }
    };
    if let Some(dir) = wav_out {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "morceau".into());
        let spec = hound::WavSpec { channels: 2, sample_rate: audio.sr as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        for (k, name) in NAMES.iter().enumerate() {
            let out = dir.join(format!("{stem} - {name}.wav"));
            let mut w = hound::WavWriter::create(&out, spec).map_err(|e| format!("{} : {e}", out.display()))?;
            for i in 0..audio.data.len() {
                let x = if k < 3 {
                    stems.data[k][i]
                } else {
                    // La mélodie : le morceau moins voix, batterie et basse.
                    let rest = audio.data[i] - stems.data.iter().map(|d| d[i] as f32 / 32768.0).sum::<f32>();
                    to_i16(rest)
                };
                w.write_sample(x).map_err(|e| format!("{} : {e}", out.display()))?;
            }
            w.finalize().map_err(|e| format!("{} : {e}", out.display()))?;
            println!("{}", out.display());
        }
    }
    Ok(())
}

// ─── File de séparation ─────────────────────────────────────────────────────

/// Morceaux à séparer, un à la fois, dans un thread à part.
#[derive(Default)]
pub struct Queue {
    pub waiting: std::collections::VecDeque<PathBuf>,
    pub running: bool,
    pub stop: bool,
}

/// Lance le thread de séparation s'il ne tourne pas. `done(chemin, stems)` est appelé pour chaque
/// morceau séparé (pour l'attacher aux decks qui le portent) ; `say` écrit au journal.
pub fn run(q: &Arc<Mutex<Queue>>, say: impl Fn(String) + Send + 'static, done: impl Fn(&Path, Arc<Stems>) + Send + 'static) {
    {
        let mut g = q.lock().unwrap();
        if g.running {
            return;
        }
        g.running = true;
        g.stop = false;
    }
    let q = q.clone();
    std::thread::spawn(move || {
        loop {
            let next = {
                let mut g = q.lock().unwrap();
                match (g.stop, g.waiting.pop_front()) {
                    (false, Some(p)) => Some(p),
                    _ => {
                        g.running = false;
                        g.waiting.clear();
                        None
                    }
                }
            };
            let Some(path) = next else { break };
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if let Ok(mut g) = NOW.lock() {
                *g = Some(Progress { path: path.clone(), stage: "décodage".into(), frac: None });
            }
            let t0 = std::time::Instant::now();
            let res = crate::media::decode(&path).and_then(|audio| {
                if cached(&path)
                    && let Some(s) = load(&path, audio.frames())
                {
                    return Ok((s, false));
                }
                separate(&path, &audio, &say).map(|s| (s, true))
            });
            if let Ok(mut g) = NOW.lock() {
                *g = None;
            }
            match res {
                Ok((s, fresh)) => {
                    if fresh {
                        say(format!("  ✓ stems de « {name} » prêts en {:.0} s (voix, batterie, basse, mélodie)", t0.elapsed().as_secs_f32()));
                    }
                    done(&path, Arc::new(s));
                }
                Err(e) => say(format!("  ✗ stems de « {name} » : {e}")),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms_et_mise_a_longueur() {
        assert_eq!(stem_of("Voix"), Some(0));
        assert_eq!(stem_of("drums"), Some(1));
        assert_eq!(stem_of("basse"), Some(2));
        assert_eq!(stem_of("mélodie"), Some(3));
        assert_eq!(stem_of("guitare"), None);
        // Même fréquence : recopié puis complété de silence.
        let src = (vec![1i16, 2, 3, 4], 48000);
        assert_eq!(fit(&src, 48000.0, 3), vec![1, 2, 3, 4, 0, 0]);
        // 44,1 → 48 kHz : une rampe reste une rampe, à la bonne longueur.
        let ramp: Vec<i16> = (0..4410).flat_map(|i| [i as i16, -(i as i16)]).collect();
        let out = fit(&(ramp, 44100), 48000.0, 4800);
        assert_eq!(out.len(), 9600);
        assert!((out[2 * 480] as f32 - 441.0).abs() <= 1.0, "{}", out[960]);
    }

    #[test]
    fn cache_en_flac_relu_a_l_identique() {
        let tmp = std::env::temp_dir().join(format!("platine-stems-test-{}", std::process::id()));
        let frames = 5000;
        let data: [Vec<i16>; 3] = std::array::from_fn(|k| (0..frames * 2).map(|i| ((i * (k + 3)) % 2000) as i16 - 1000).collect());
        let s = Stems { data };
        save(&tmp, &s, 44100).unwrap();
        for (k, name) in FILES.iter().enumerate() {
            let a = crate::media::decode(&tmp.join(name)).unwrap();
            assert_eq!(a.frames(), frames);
            let back: Vec<i16> = a.data.iter().map(|x| to_i16(*x)).collect();
            assert_eq!(back, s.data[k], "{name}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
