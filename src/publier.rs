//! Mix prêt à publier : à partir d'un enregistrement (`rec`), un fichier propre pour Mixcloud,
//! SoundCloud ou YouTube, avec sa tracklist.
//!
//! 1. Les silences du début et de la fin sont retirés.
//! 2. Le niveau est amené à une sonie visée (LUFS, EBU R128), la même pour tous tes mixes.
//! 3. Un limiteur à anticipation garde les crêtes sous -1 dBFS (pas d'écrêtage à l'encodage).
//! 4. Fondu de sortie, puis encodage en FLAC (sans perte, moitié moins lourd que le WAV).
//! 5. Tracklist horodatée (`.txt`, à coller sur Mixcloud) et `.cue`, recalées sur le début coupé.
//!
//! Tout se fait au fil de l'eau (deux lectures du WAV) : un mix de trois heures ne tient pas en mémoire.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use flacenc::bitsink::MemSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::error::Verify;
use flacenc::source::{Context, Fill, FrameBuf};

/// Sonie visée par défaut : celle des morceaux dans Platine (gain automatique).
pub const TARGET_LUFS: f32 = -11.0;
/// Plafond des crêtes (dBFS).
pub const CEILING_DB: f32 = -1.0;
/// En dessous (crête, ~-50 dBFS), c'est du silence à couper.
const SILENCE: f32 = 0.003;
const BLOCK: usize = 4096;

#[derive(Debug)]
pub struct Published {
    pub file: PathBuf,
    pub secs: f64,
    /// Secondes retirées au début et à la fin.
    pub cut: (f64, f64),
    pub lufs_in: f32,
    pub lufs_out: f32,
    /// Plus forte réduction du limiteur (dB).
    pub limited_db: f32,
    pub chapters: usize,
    /// MP3 en plus (si ffmpeg est installé).
    pub mp3: Option<PathBuf>,
}

/// Chapitres d'un `.txt` d'enregistrement : « 0:00 Nom », « 1:02:03 Nom ».
pub fn parse_chapters(text: &str) -> Vec<(f64, String)> {
    text.lines()
        .filter_map(|l| {
            let (stamp, name) = l.trim().split_once(' ')?;
            let mut secs = 0f64;
            for part in stamp.split(':') {
                secs = secs * 60.0 + part.parse::<u32>().ok()? as f64;
            }
            stamp.contains(':').then(|| (secs, name.trim().to_string()))
        })
        .collect()
}

/// Limiteur crête à anticipation (stéréo lié) : le gain baisse juste avant une crête, remonte en 150 ms.
struct Limiter {
    ceil: f32,
    la: usize,
    rel: f32,
    g: f32,
    delay: std::collections::VecDeque<[f32; 2]>,
    /// File monotone (n° d'échantillon, gain voulu) : le minimum sur la fenêtre d'anticipation.
    mins: std::collections::VecDeque<(u64, f32)>,
    n: u64,
    pub max_db: f32,
}

impl Limiter {
    fn new(sr: f32) -> Limiter {
        let la = ((sr * 0.005) as usize).max(1);
        Limiter {
            ceil: 10f32.powf(CEILING_DB / 20.0),
            la,
            rel: 1.0 - (-1.0 / (sr * 0.15)).exp(),
            g: 1.0,
            delay: std::collections::VecDeque::with_capacity(la + 1),
            mins: std::collections::VecDeque::new(),
            n: 0,
            max_db: 0.0,
        }
    }

    /// Un échantillon entre ; sort (avec `la` de retard) l'échantillon limité, s'il y en a un.
    fn push(&mut self, fr: [f32; 2]) -> Option<[f32; 2]> {
        let peak = fr[0].abs().max(fr[1].abs());
        let want = if peak > self.ceil { self.ceil / peak } else { 1.0 };
        while self.mins.back().is_some_and(|(_, v)| *v >= want) {
            self.mins.pop_back();
        }
        self.mins.push_back((self.n, want));
        self.n += 1;
        self.delay.push_back(fr);
        if self.delay.len() <= self.la {
            return None;
        }
        let out = self.delay.pop_front()?;
        let oldest = self.n - 1 - self.la as u64;
        while self.mins.front().is_some_and(|(i, _)| *i < oldest) {
            self.mins.pop_front();
        }
        let wmin = self.mins.front().map_or(1.0, |(_, v)| *v);
        self.g = if wmin < self.g { wmin } else { self.g + (wmin - self.g) * self.rel };
        if self.g < 1.0 {
            self.max_db = self.max_db.max(-20.0 * self.g.log10());
        }
        Some([(out[0] * self.g).clamp(-self.ceil, self.ceil), (out[1] * self.g).clamp(-self.ceil, self.ceil)])
    }

    /// Vide le retard en fin de fichier.
    fn flush(&mut self) -> Vec<[f32; 2]> {
        (0..self.la).filter_map(|_| self.push([0.0, 0.0])).collect()
    }
}

/// Les octets d'un élément FLAC (en-tête, trame).
fn bytes<T: BitRepr>(x: &T) -> Result<Vec<u8>, String> {
    let mut sink = MemSink::<u8>::new();
    x.write(&mut sink).map_err(|e| format!("FLAC : {e:?}"))?;
    Ok(sink.into_inner())
}

/// Écrit le FLAC trame par trame ; l'en-tête (durée, empreinte MD5) est réécrit à la fin.
pub(crate) struct FlacOut {
    file: std::io::BufWriter<std::fs::File>,
    stream: Stream,
    fb: FrameBuf,
    ctx: Context,
    cfg: flacenc::error::Verified<flacenc::config::Encoder>,
    block: Vec<i32>,
    head_len: usize,
}

impl FlacOut {
    pub(crate) fn create(path: &Path, sr: u32) -> Result<FlacOut, String> {
        let err = |e: &dyn std::fmt::Debug| format!("FLAC : {e:?}");
        let mut stream = Stream::new(sr as usize, 2, 16).map_err(|e| err(&e))?;
        stream.stream_info_mut().set_block_sizes(BLOCK, BLOCK).map_err(|e| err(&e))?;
        let head = bytes(&stream)?;
        let mut file = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| format!("{} : {e}", path.display()))?);
        file.write_all(&head).map_err(|e| e.to_string())?;
        Ok(FlacOut {
            file,
            stream,
            fb: FrameBuf::with_size(2, BLOCK).map_err(|e| err(&e))?,
            ctx: Context::new(16, 2),
            cfg: flacenc::config::Encoder::default().into_verified().map_err(|e| err(&e.1))?,
            block: Vec::with_capacity(BLOCK * 2),
            head_len: head.len(),
        })
    }

    pub(crate) fn push(&mut self, l: i32, r: i32) -> Result<(), String> {
        self.block.push(l);
        self.block.push(r);
        if self.block.len() == BLOCK * 2 { self.frame() } else { Ok(()) }
    }

    fn frame(&mut self) -> Result<(), String> {
        if self.block.is_empty() {
            return Ok(());
        }
        (&mut self.fb, &mut self.ctx).fill_interleaved(&self.block).map_err(|e| format!("FLAC : {e:?}"))?;
        let n = self.ctx.current_frame_number().unwrap_or(0);
        let frame = flacenc::encode_fixed_size_frame(&self.cfg, &self.fb, n, self.stream.stream_info()).map_err(|e| format!("FLAC : {e:?}"))?;
        self.stream.stream_info_mut().update_frame_info(&frame);
        self.file.write_all(&bytes(&frame)?).map_err(|e| e.to_string())?;
        self.block.clear();
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<(), String> {
        self.frame()?;
        let info = self.stream.stream_info_mut();
        // La dernière trame, plus courte, ne compte pas dans la taille minimale (norme FLAC) : sans
        // cette remise, les lecteurs prennent le flux pour un flux à taille variable et le refusent.
        info.set_block_sizes(BLOCK, BLOCK).map_err(|e| format!("FLAC : {e:?}"))?;
        info.set_md5_digest(&self.ctx.md5_digest());
        info.set_total_samples(self.ctx.total_samples());
        let head = bytes(&self.stream)?;
        if head.len() != self.head_len {
            return Err("FLAC : en-tête de taille inattendue".into());
        }
        self.file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        self.file.write_all(&head).map_err(|e| e.to_string())?;
        self.file.flush().map_err(|e| e.to_string())
    }
}

fn reader(wav: &Path) -> Result<hound::WavReader<std::io::BufReader<std::fs::File>>, String> {
    hound::WavReader::open(wav).map_err(|e| format!("{} : {e}", wav.display()))
}

/// Les échantillons d'un WAV (16 ou 24 bits entiers, ou flottants), ramenés à ±1, deux par deux.
fn frames(r: &mut hound::WavReader<std::io::BufReader<std::fs::File>>) -> Box<dyn Iterator<Item = [f32; 2]> + '_> {
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let samples: Box<dyn Iterator<Item = f32> + '_> = match spec.sample_format {
        hound::SampleFormat::Float => Box::new(r.samples::<f32>().map(|s| s.unwrap_or(0.0))),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u32 << (spec.bits_per_sample - 1)) as f32;
            Box::new(r.samples::<i32>().map(move |s| s.unwrap_or(0) as f32 * scale))
        }
    };
    let mut it = samples;
    Box::new(std::iter::from_fn(move || {
        let l = it.next()?;
        let r = if ch > 1 { it.next()? } else { l };
        for _ in 2..ch {
            it.next();
        }
        Some([l, r])
    }))
}

/// Prépare le mix `wav` : rend le fichier publié (à côté : « NOM (publié).flac », `.txt`, `.cue`).
/// `chapters` : (secondes depuis le début du WAV, morceau). `progress` reçoit l'avancement.
pub fn publish(wav: &Path, chapters: &[(f64, String)], target: f32, progress: &dyn Fn(String)) -> Result<Published, String> {
    // 1re lecture : sonie, et où commence et finit la musique.
    let mut r = reader(wav)?;
    let sr = r.spec().sample_rate;
    let total = r.duration() as u64;
    if total == 0 {
        return Err("enregistrement vide".into());
    }
    let mut meter = crate::media::Meter::new(sr as f32).ok_or("fréquence d'échantillonnage invalide")?;
    let (mut first, mut last) = (None, 0u64);
    for (i, fr) in frames(&mut r).enumerate() {
        meter.push(fr[0], fr[1]);
        if fr[0].abs().max(fr[1].abs()) > SILENCE {
            first.get_or_insert(i as u64);
            last = i as u64;
        }
    }
    let first = first.ok_or("enregistrement silencieux")?;
    let lufs_in = meter.lufs().ok_or("enregistrement silencieux")?;
    let start = first.saturating_sub(sr as u64 / 10);
    let end = (last + sr as u64).min(total);
    let gain = 10f32.powf((target - lufs_in).clamp(-20.0, 20.0) / 20.0);
    progress(format!("niveau {lufs_in:.1} LUFS → {target:.1} LUFS ({:+.1} dB), {:.0} s de silence retirées", target - lufs_in, (start + total - end) as f64 / sr as f64));

    // 2e lecture : gain, limiteur, fondus, encodage.
    let stem = wav.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "mix".into());
    let out = wav.with_file_name(format!("{stem} (publié).flac"));
    let mut flac = FlacOut::create(&out, sr)?;
    let mut lim = Limiter::new(sr as f32);
    let mut after = crate::media::Meter::new(sr as f32).ok_or("fréquence invalide")?;
    let len = end - start;
    let (fade_in, fade_out) = ((sr as u64 / 100).max(1), (sr as u64 * 3).min(len / 4).max(1));
    let mut seed = 0x9E37_79B9u32;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32
    };
    let mut emit = |fr: [f32; 2], flac: &mut FlacOut, after: &mut crate::media::Meter| -> Result<(), String> {
        after.push(fr[0], fr[1]);
        // Dither triangulaire avant de passer en 16 bits.
        let q = |x: f32, d: f32| ((x * 32767.0 + d).round() as i32).clamp(-32768, 32767);
        let (d1, d2) = (noise() - noise(), noise() - noise());
        flac.push(q(fr[0], d1), q(fr[1], d2))
    };
    let mut r = reader(wav)?;
    let mut tenth = 0;
    for (i, fr) in frames(&mut r).enumerate().skip(start as usize).take(len as usize) {
        let k = i as u64 - start;
        let fade = (k as f32 / fade_in as f32).min(1.0) * ((len - k) as f32 / fade_out as f32).min(1.0);
        let g = gain * fade;
        if let Some(o) = lim.push([fr[0] * g, fr[1] * g]) {
            emit(o, &mut flac, &mut after)?;
        }
        if k * 10 / len > tenth {
            tenth = k * 10 / len;
            progress(format!("{}0 %", tenth));
        }
    }
    for o in lim.flush() {
        emit(o, &mut flac, &mut after)?;
    }
    flac.finish()?;

    // Tracklist recalée sur le début coupé.
    let shift = start as f64 / sr as f64;
    let marks: Vec<(f64, String, PathBuf)> = chapters.iter().map(|(at, name)| ((at - shift).max(0.0), name.clone(), PathBuf::new())).collect();
    let rec = crate::live::Recording { file: out.clone(), started: std::time::Instant::now(), marks };
    rec.write_chapters()?;
    let mp3 = mp3_copy(&out);
    Ok(Published {
        file: out,
        secs: len as f64 / sr as f64,
        cut: (shift, (total - end) as f64 / sr as f64),
        lufs_in,
        lufs_out: after.lufs().unwrap_or(target),
        limited_db: lim.max_db,
        chapters: chapters.len(),
        mp3,
    })
}

/// MP3 320 kb/s à côté, si ffmpeg est installé (sinon rien : le FLAC suffit pour Mixcloud et SoundCloud).
fn mp3_copy(flac: &Path) -> Option<PathBuf> {
    let ok = std::process::Command::new("ffmpeg").arg("-version").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().ok()?.success();
    if !ok {
        return None;
    }
    let mp3 = flac.with_extension("mp3");
    let st = std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-i"])
        .arg(flac)
        .args(["-codec:a", "libmp3lame", "-b:a", "320k"])
        .arg(&mp3)
        .status()
        .ok()?;
    st.success().then_some(mp3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapitres_relus() {
        let c = parse_chapters("0:00 Un - Premier\n4:05 Deux - Second\n1:02:03 Trois\npas une ligne\n");
        assert_eq!(c, vec![(0.0, "Un - Premier".into()), (245.0, "Deux - Second".into()), (3723.0, "Trois".into())]);
    }

    #[test]
    fn limiteur_sous_le_plafond() {
        let mut l = Limiter::new(48000.0);
        let mut out = Vec::new();
        for i in 0..48000 {
            let x = (i as f32 * 0.05).sin() * if (20000..20100).contains(&i) { 3.0 } else { 0.5 };
            out.extend(l.push([x, -x]));
        }
        out.extend(l.flush());
        assert_eq!(out.len(), 48000, "rien de perdu au retard");
        let ceil = 10f32.powf(CEILING_DB / 20.0);
        assert!(out.iter().all(|f| f[0].abs() <= ceil + 1e-6), "crête au-dessus du plafond");
        assert!(l.max_db > 9.0, "la crête a été réduite : {}", l.max_db);
        // Loin de la crête, le signal est intact.
        assert!((out[5000][0] - (5000f32 * 0.05).sin() * 0.5).abs() < 1e-4);
    }

    #[test]
    fn mix_publie() {
        let _cpu = crate::heavy_test();
        let dir = std::env::temp_dir().join(format!("platine-publier-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("Set test.wav");
        let sr = 44100;
        let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&wav, spec).unwrap();
        // 2 s de silence, 8 s de musique (calme), 2 s de silence.
        for i in 0..sr * 12 {
            let t = i as f32 / sr as f32;
            let x = if (2.0..10.0).contains(&t) { (std::f32::consts::TAU * 220.0 * t).sin() * 0.05 } else { 0.0 };
            let s = (x * 32767.0) as i16;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let p = publish(&wav, &[(2.0, "Un - Premier".into()), (6.0, "Deux - Second".into())], -14.0, &|_| {}).unwrap();
        assert!((p.cut.0 - 1.9).abs() < 0.05 && (p.cut.1 - 1.0).abs() < 0.05, "{p:?}");
        assert!((p.lufs_out + 14.0).abs() < 1.0, "{p:?}");
        assert!(p.file.ends_with("Set test (publié).flac"));
        // Le FLAC se relit : même durée.
        let a = crate::media::decode(&p.file).unwrap();
        assert!((a.secs() - p.secs).abs() < 0.01, "{} / {}", a.secs(), p.secs);
        let txt = std::fs::read_to_string(p.file.with_extension("txt")).unwrap();
        assert_eq!(txt, "0:00 Un - Premier\n4:04 Deux - Second\n".replace("4:04", "0:04"));
        let cue = std::fs::read_to_string(p.file.with_extension("cue")).unwrap();
        assert!(cue.contains("FILE \"Set test (publié).flac\""), "{cue}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}