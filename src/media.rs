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

/// Stems d'un morceau : voix, batterie et basse, stéréo entrelacé en 16 bits, à la fréquence et à la
/// longueur du morceau. La mélodie (tout le reste) n'est pas gardée : c'est le morceau moins les trois.
pub struct Stems {
    pub data: [Vec<i16>; 3],
}

impl Stems {
    pub fn frames(&self) -> usize {
        self.data[0].len() / 2
    }
}

/// Forme d'onde réduite, pour l'affichage : une colonne par 10 ms environ.
pub struct Wave {
    /// Colonnes par seconde.
    pub rate: f64,
    /// Par colonne : niveau des basses (< 200 Hz), médiums et aigus (> 2,5 kHz), 0 … 255,
    /// relatif à la colonne la plus forte du morceau.
    pub bins: Vec<[u8; 3]>,
}

impl Wave {
    /// Résumé des colonnes entre deux instants : (niveau 0 … 1, part de chaque bande).
    /// None hors du morceau.
    pub fn span(&self, from: f64, to: f64) -> Option<(f32, [f32; 3])> {
        let i0 = (from * self.rate).floor();
        if i0 < 0.0 || i0 as usize >= self.bins.len() {
            return None;
        }
        let i0 = i0 as usize;
        let i1 = ((to * self.rate).floor() as usize).clamp(i0 + 1, self.bins.len());
        let (mut level, mut e) = (0f32, [0f32; 3]);
        for b in &self.bins[i0..i1] {
            let v = b.map(|x| x as f32 / 255.0);
            level = level.max((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt());
            for k in 0..3 {
                e[k] += v[k] * v[k];
            }
        }
        let sum = (e[0] + e[1] + e[2]).max(1e-9);
        Some((level.min(1.0), e.map(|x| x / sum)))
    }

    /// Crête de chaque bande (basses, médiums, aigus ; 0 … 1) entre deux instants. None hors du morceau.
    pub fn bands(&self, from: f64, to: f64) -> Option<[f32; 3]> {
        let i0 = (from * self.rate).floor();
        if i0 < 0.0 || i0 as usize >= self.bins.len() {
            return None;
        }
        let i0 = i0 as usize;
        let i1 = ((to * self.rate).floor() as usize).clamp(i0 + 1, self.bins.len());
        let mut m = [0u8; 3];
        for b in &self.bins[i0..i1] {
            for k in 0..3 {
                m[k] = m[k].max(b[k]);
            }
        }
        Some(m.map(|x| x as f32 / 255.0))
    }
}

/// Calcule la forme d'onde (trois bandes) d'un morceau décodé.
pub fn wave(a: &Audio) -> Wave {
    let sr = a.sr as f64;
    let per = (sr / 100.0).max(1.0) as usize;
    let coef = |fc: f64| (1.0 - (-std::f64::consts::TAU * fc / sr).exp()) as f32;
    let (k_low, k_mid) = (coef(200.0), coef(2500.0));
    let (mut low, mut below) = (0f32, 0f32);
    let mut acc = [0f32; 3];
    let mut raw: Vec<[f32; 3]> = Vec::with_capacity(a.frames() / per + 1);
    for (i, fr) in a.data.as_chunks::<2>().0.iter().enumerate() {
        let x = (fr[0] + fr[1]) * 0.5;
        low += (x - low) * k_low;
        below += (x - below) * k_mid;
        let bands = [low, below - low, x - below];
        for k in 0..3 {
            acc[k] += bands[k] * bands[k];
        }
        if (i + 1) % per == 0 {
            raw.push(acc.map(|e| (e / per as f32).sqrt()));
            acc = [0.0; 3];
        }
    }
    let max = raw.iter().map(|b| (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt()).fold(1e-6, f32::max);
    let bins = raw.iter().map(|b| b.map(|v| (v / max * 255.0).round().min(255.0) as u8)).collect();
    Wave { rate: sr / per as f64, bins }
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
#[derive(Clone, Debug, PartialEq, Default)]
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
    /// Tonalité, en notation Camelot (« 8A » = la mineur).
    pub key: Option<String>,
    /// Gain qui amène le morceau au niveau commun (dB), d'après sa sonie.
    pub gain_db: Option<f32>,
    /// Durée (secondes), pour la bibliothèque.
    pub secs: Option<f64>,
    /// Énergie estimée d'après le son (1 … 5), ambiance et style probable (voir `profil`).
    pub energy: Option<f32>,
    pub mood: Option<String>,
    pub style: Option<String>,
}

impl Meta {
    pub fn from_grid(g: analysis::Grid) -> Meta {
        Meta { bpm: g.bpm, first_beat: g.first_beat, cue: g.first_beat, ..Meta::default() }
    }

    /// Battement (temps) du morceau à `secs` ; 0 = premier temps de mesure.
    pub fn beat_at(&self, secs: f64) -> f64 {
        (secs - self.first_beat) * self.bpm / 60.0
    }
    pub fn secs_at(&self, beat: f64) -> f64 {
        self.first_beat + beat * 60.0 / self.bpm
    }
    /// Tout est déjà analysé (rien à recalculer au chargement).
    pub fn is_complete(&self) -> bool {
        self.secs.is_some() && self.gain_db.is_some() && self.key.is_some() && self.energy.is_some()
    }

    /// Tonalité, si elle est connue.
    pub fn tonality(&self) -> Option<crate::key::Key> {
        self.key.as_deref().and_then(crate::key::Key::from_camelot)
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
        if let Some(k) = &self.key {
            s.push_str(&format!("key {k}\n"));
        }
        if let Some(g) = self.gain_db {
            s.push_str(&format!("gain {g:.2}\n"));
        }
        if let Some(d) = self.secs {
            s.push_str(&format!("secs {d:.2}\n"));
        }
        if let Some(e) = self.energy {
            s.push_str(&format!("energy {e:.1}\n"));
        }
        if let Some(m) = &self.mood {
            s.push_str(&format!("mood {m}\n"));
        }
        if let Some(st) = &self.style {
            s.push_str(&format!("style {st}\n"));
        }
        s
    }

    fn from_text(t: &str) -> Option<Meta> {
        let mut m = Meta::default();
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
                Some("key") => m.key = w.get(1).map(|k| k.to_string()),
                Some("gain") => m.gain_db = num(1).map(|g| g as f32),
                Some("secs") => m.secs = num(1),
                Some("energy") => m.energy = num(1).map(|e| e as f32),
                Some("mood") => m.mood = w.get(1).map(|x| x.to_string()),
                Some("style") => m.style = line.split_once(' ').map(|(_, s)| s.trim().to_string()),
                _ => {}
            }
        }
        (m.bpm > 20.0 && m.bpm < 400.0).then_some(m)
    }
}

/// Les tags du fichier (ID3 des MP3, commentaires Vorbis des FLAC et OGG, atomes des M4A) : seul
/// l'en-tête est lu, rien n'est décodé. Vide si le fichier ne se lit pas ou n'en porte pas.
pub fn read_tags(path: &Path) -> crate::library::FileTags {
    use symphonia::core::meta::{RawValue, StandardTag};
    let mut out = crate::library::FileTags::default();
    let Ok(file) = std::fs::File::open(path) else { return out };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let Ok(mut format) = symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()) else { return out };
    let clean = |s: &str| {
        let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let t = t.trim();
        (!t.is_empty()).then(|| t.to_string())
    };
    let mut md = format.metadata();
    loop {
        if let Some(rev) = md.current() {
            for tag in rev.media.tags.iter().chain(rev.per_track.iter().flat_map(|t| t.metadata.tags.iter())) {
                let raw = match &tag.raw.value {
                    RawValue::String(s) => Some(s.to_string()),
                    RawValue::StringList(l) => l.first().cloned(),
                    RawValue::UnsignedInt(n) => Some(n.to_string()),
                    RawValue::SignedInt(n) => Some(n.to_string()),
                    RawValue::Float(x) => Some(x.to_string()),
                    _ => None,
                };
                match &tag.std {
                    Some(StandardTag::Artist(s)) => out.artist = out.artist.take().or_else(|| clean(s)),
                    Some(StandardTag::TrackTitle(s)) => out.title = out.title.take().or_else(|| clean(s)),
                    Some(StandardTag::Album(s)) => out.album = out.album.take().or_else(|| clean(s)),
                    Some(StandardTag::Genre(s)) => out.genre = out.genre.take().or_else(|| clean(s)),
                    Some(StandardTag::InitialKey(s)) => out.key = out.key.take().or_else(|| clean(s)),
                    Some(StandardTag::Bpm(n)) => out.bpm = out.bpm.or(Some(*n as f64)),
                    _ => {}
                }
                // Tempo à virgule (« 127.5 ») et tonalité : selon le format, seulement dans le tag brut.
                let key = tag.raw.key.to_ascii_uppercase();
                if let Some(v) = raw {
                    if matches!(key.as_str(), "TBPM" | "BPM" | "TEMPO" | "TMPO") {
                        out.bpm = out.bpm.or_else(|| v.trim().replace(',', ".").parse::<f64>().ok());
                    } else if matches!(key.as_str(), "TKEY" | "KEY" | "INITIALKEY" | "INITIAL KEY") {
                        out.key = out.key.take().or_else(|| clean(&v));
                    }
                }
            }
        }
        if md.is_latest() {
            break;
        }
        md.pop();
    }
    out.bpm = out.bpm.filter(|b| *b > 20.0 && *b < 400.0);
    out
}

/// Dossier de données de Platine (analyses, réglages).
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("platine")
}

/// Dossier où Platine range ses analyses (rien n'est écrit à côté de ta musique).
fn cache_dir() -> PathBuf {
    // Pendant les tests, jamais le vrai dossier.
    if cfg!(test) {
        return std::env::temp_dir().join(format!("platine-test-pistes-{}", std::process::id()));
    }
    data_dir().join("pistes")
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
    if let Some(mut m) = load_meta(path) {
        // Analyse gardée par une version plus ancienne : on complète ce qui manque.
        if complete(&mut m, &audio) {
            save_meta(path, &m);
        }
        return Ok((audio, m, false));
    }
    let grid = analysis::analyze(&mono(&audio), audio.sr).ok_or("tempo introuvable (morceau sans rythme ?) — règle-le avec « grid D bpm 128 »")?;
    let mut m = Meta::from_grid(grid);
    complete(&mut m, &audio);
    save_meta(path, &m);
    Ok((audio, m, true))
}

/// Pré-analyse d'un morceau, sans garder le son : tempo, gain, durée… Sans `force`,
/// un morceau déjà complet n'est pas relu. Les cues et une grille corrigée à la main sont gardés.
pub fn prepare(path: &Path, force: bool) -> Result<(Meta, bool), String> {
    let old = load_meta(path);
    if !force
        && let Some(m) = old.as_ref().filter(|m| m.is_complete())
    {
        return Ok((m.clone(), false));
    }
    let audio = decode(path)?;
    let mut m = match old {
        Some(m) if m.manual || !force => m,
        old => {
            let grid = analysis::analyze(&mono(&audio), audio.sr).ok_or("tempo introuvable")?;
            let mut m = Meta::from_grid(grid);
            if let Some(o) = old {
                (m.cue, m.hot) = (o.cue, o.hot);
            }
            m
        }
    };
    if force {
        (m.key, m.gain_db, m.secs, m.energy) = (None, None, None, None);
    }
    complete(&mut m, &audio);
    save_meta(path, &m);
    Ok((m, true))
}

/// Niveau commun visé par le gain automatique (LUFS) : sous les masters de club,
/// ce qui laisse de la marge au limiteur.
pub const TARGET_LUFS: f32 = -11.0;

/// Gain (dB) qui amène un morceau de sonie `lufs` au niveau commun, borné : on ne pousse
/// pas un morceau très calme de plus de 9 dB.
pub fn auto_gain(lufs: f32) -> f32 {
    (TARGET_LUFS - lufs).clamp(-12.0, 9.0)
}

/// Sonie intégrée d'un morceau (LUFS, norme EBU R128 / BS.1770) : pondération K,
/// blocs de 400 ms tous les 100 ms, porte absolue à -70 LUFS puis relative à -10 LU.
/// None si le morceau est silencieux.
pub fn loudness(a: &Audio) -> Option<f32> {
    let mut m = Meter::new(a.sr)?;
    for fr in a.data.as_chunks::<2>().0 {
        m.push(fr[0], fr[1]);
    }
    m.lufs()
}

/// Mesure de sonie au fil de l'eau (pour un enregistrement trop long pour la mémoire) :
/// on pousse les échantillons, on lit le résultat à la fin. Même calcul que `loudness`.
pub struct Meter {
    shelf: [f64; 5],
    hp: [f64; 5],
    st: [[[f64; 2]; 2]; 2], // [canal][étage]
    hop: usize,
    n: usize,
    acc: f64,
    /// Énergie moyenne de chaque tranche de 100 ms.
    sub: Vec<f64>,
}

impl Meter {
    pub fn new(sr: f32) -> Option<Meter> {
        let fs = sr as f64;
        // Pondération K : étage « tête » (plateau aigu) puis passe-haut (coefficients de BS.1770, recalculés pour `fs`).
        let shelf = {
            let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
            let k = (std::f64::consts::PI * f0 / fs).tan();
            let vh = 10f64.powf(g / 20.0);
            let vb = vh.powf(0.4996667741545416);
            let a0 = 1.0 + k / q + k * k;
            [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0]
        };
        let hp = {
            let (f0, q) = (38.13547087602444, 0.5003270373238773);
            let k = (std::f64::consts::PI * f0 / fs).tan();
            let a0 = 1.0 + k / q + k * k;
            [1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0]
        };
        let hop = (fs * 0.1) as usize;
        (hop > 0).then(|| Meter { shelf, hp, st: [[[0.0; 2]; 2]; 2], hop, n: 0, acc: 0.0, sub: Vec::new() })
    }

    pub fn push(&mut self, l: f32, r: f32) {
        // Biquad (forme directe II transposée).
        fn run(c: &[f64; 5], s: &mut [f64; 2], x: f64) -> f64 {
            let y = c[0] * x + s[0];
            s[0] = c[1] * x - c[3] * y + s[1];
            s[1] = c[2] * x - c[4] * y;
            y
        }
        for (ch, x) in [l, r].into_iter().enumerate() {
            let k = run(&self.shelf, &mut self.st[ch][0], x as f64);
            let y = run(&self.hp, &mut self.st[ch][1], k);
            self.acc += y * y;
        }
        self.n += 1;
        if self.n == self.hop {
            self.sub.push(self.acc / self.hop as f64);
            (self.acc, self.n) = (0.0, 0);
        }
    }

    pub fn lufs(&self) -> Option<f32> {
        let lufs = |e: f64| -0.691 + 10.0 * e.max(1e-20).log10();
        let blocks: Vec<f64> = self.sub.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).filter(|&e| lufs(e) > -70.0).collect();
        if blocks.is_empty() {
            return None;
        }
        let mean = |v: &mut dyn Iterator<Item = f64>| {
            let (s, n) = v.fold((0.0, 0usize), |(s, n), e| (s + e, n + 1));
            s / n.max(1) as f64
        };
        let gate = lufs(mean(&mut blocks.iter().copied())) - 10.0;
        let loud = mean(&mut blocks.iter().copied().filter(|&e| lufs(e) > gate));
        Some(lufs(loud) as f32)
    }
}

/// Remplit les champs absents de l'analyse (durée…). Renvoie vrai si quelque chose a changé.
fn complete(m: &mut Meta, audio: &Audio) -> bool {
    let mut changed = false;
    if m.secs.is_none() {
        m.secs = Some(audio.secs());
        changed = true;
    }
    if m.key.is_none() {
        // « ? » : morceau sans tonalité nette (percussions…), pour ne pas le réanalyser à chaque fois.
        m.key = Some(crate::key::detect(&mono(audio), audio.sr).map_or_else(|| "?".to_string(), |k| k.camelot()));
        changed = true;
    }
    let lufs = if m.gain_db.is_none() || m.energy.is_none() { loudness(audio) } else { None };
    if m.gain_db.is_none() {
        m.gain_db = Some(lufs.map_or(0.0, auto_gain));
        changed = true;
    }
    if m.energy.is_none() {
        // Morceau sans profil possible (silence…) : énergie moyenne, pour ne pas le réanalyser.
        let p = crate::profil::analyse(&mono(audio), audio.sr, m.bpm, lufs, m.key.as_deref());
        m.energy = Some(p.as_ref().map_or(3.0, |p| p.energy));
        m.mood = p.as_ref().map(|p| p.mood.to_string());
        m.style = p.as_ref().map(|p| p.style.to_string());
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bandes_de_la_forme_d_onde() {
        let w = Wave { rate: 100.0, bins: vec![[255, 0, 0], [0, 128, 0], [0, 0, 51]] };
        assert_eq!(w.bands(0.0, 0.03), Some([1.0, 128.0 / 255.0, 0.2]));
        assert_eq!(w.bands(0.015, 0.016), Some([0.0, 128.0 / 255.0, 0.0]), "au moins une colonne");
        assert_eq!(w.bands(0.05, 0.06), None, "après la fin");
        assert_eq!(w.bands(-1.0, 0.0), None, "avant le début");
    }

    #[test]
    fn meta_aller_retour() {
        let _cpu = crate::heavy_test();
        let mut m = Meta { bpm: 127.98, first_beat: 0.372, cue: 12.5, manual: true, key: Some("8A".into()), gain_db: Some(-3.25), secs: Some(371.5), ..Meta::default() };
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

    #[test]
    fn sonie_ebu_r128() {
        let _cpu = crate::heavy_test();
        // Référence EBU : sinus 1 kHz à -23 dBFS sur les deux canaux = -23 LUFS.
        let sine = |db: f32, secs: usize, sr: f32| {
            let a = 10f32.powf(db / 20.0);
            let data = (0..(sr as usize * secs)).flat_map(|i| {
                let v = (std::f32::consts::TAU * 1000.0 * i as f32 / sr).sin() * a;
                [v, v]
            });
            Audio { data: data.collect(), sr }
        };
        for sr in [44100.0, 48000.0] {
            let l = loudness(&sine(-23.0, 5, sr)).unwrap();
            assert!((l + 23.0).abs() < 0.1, "{sr} Hz : {l} LUFS");
        }
        // 6 dB plus fort = 6 LU de plus ; le silence est ignoré (porte).
        let mut loud = sine(-17.0, 5, 48000.0);
        assert!((loudness(&loud).unwrap() + 17.0).abs() < 0.1);
        loud.data.extend(std::iter::repeat_n(0.0, 48000 * 2 * 10));
        assert!((loudness(&loud).unwrap() + 17.0).abs() < 0.2, "10 s de silence ne baissent pas la sonie");
        assert!(loudness(&Audio { data: vec![0.0; 96000], sr: 48000.0 }).is_none());
        assert_eq!(auto_gain(-8.0), -3.0);
        assert_eq!(auto_gain(-40.0), 9.0, "borné");
    }

    #[test]
    fn forme_d_onde_par_bandes() {
        let _cpu = crate::heavy_test();
        let sr = 44100.0;
        // 1 s de basse à 60 Hz, puis 1 s d'aigu à 6 kHz, plus faible.
        let data: Vec<f32> = (0..88200)
            .flat_map(|i| {
                let t = i as f32 / sr;
                let v = if i < 44100 { (std::f32::consts::TAU * 60.0 * t).sin() * 0.8 } else { (std::f32::consts::TAU * 6000.0 * t).sin() * 0.3 };
                [v, v]
            })
            .collect();
        let w = wave(&Audio { data, sr });
        assert!((w.rate - 100.0).abs() < 0.3 && (w.bins.len() as i64 - 200).abs() <= 1);
        let (lv, bass) = w.span(0.3, 0.6).unwrap();
        let (hv, treble) = w.span(1.3, 1.6).unwrap();
        assert!(bass[0] > 0.85 && treble[2] > 0.75, "{bass:?} {treble:?}");
        assert!(lv > 0.9 && hv < lv, "niveaux {lv} {hv}");
        assert!(w.span(-1.0, 0.0).is_none() && w.span(5.0, 6.0).is_none(), "hors du morceau");
    }

    /// Un WAV d'un quart de seconde, pour porter des tags.
    fn tiny_wav(path: &Path) {
        let spec = hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..22_050 {
            let v = ((i as f32 * 0.05).sin() * 8000.0) as i16;
            w.write_sample(v).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn tags_lus_dans_les_fichiers() {
        let dir = std::env::temp_dir().join(format!("platine-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Sans tag, ou sans fichier : rien, et pas d'erreur.
        let plain = dir.join("nu.wav");
        tiny_wav(&plain);
        assert!(read_tags(&plain).is_empty());
        assert!(read_tags(&dir.join("absent.mp3")).is_empty());

        // ID3v2.3 (celui des MP3) en tête de fichier : texte Latin-1 et UTF-16, tempo à virgule.
        let frame = |id: &str, body: Vec<u8>| {
            let mut f = id.as_bytes().to_vec();
            f.extend((body.len() as u32).to_be_bytes());
            f.extend([0, 0]);
            f.extend(body);
            f
        };
        let latin = |t: &str| [vec![0u8], t.bytes().collect()].concat();
        let utf16 = |t: &str| [vec![1u8, 0xff, 0xfe], t.encode_utf16().flat_map(u16::to_le_bytes).collect()].concat();
        let frames = [frame("TPE1", latin("Surgeon")), frame("TIT2", utf16("Été indien")), frame("TALB", latin("Force + Form")), frame("TCON", latin("Techno")), frame("TBPM", latin("127.5")), frame("TKEY", latin("Am"))].concat();
        let n = frames.len() as u32;
        let mut id3 = b"ID3\x03\x00\x00".to_vec();
        id3.extend([(n >> 21) as u8 & 0x7f, (n >> 14) as u8 & 0x7f, (n >> 7) as u8 & 0x7f, n as u8 & 0x7f]);
        id3.extend(frames);
        let tagged = dir.join("avec-id3.wav");
        std::fs::write(&tagged, [id3, std::fs::read(&plain).unwrap()].concat()).unwrap();
        let t = read_tags(&tagged);
        assert_eq!((t.artist.as_deref(), t.title.as_deref(), t.album.as_deref(), t.genre.as_deref()), (Some("Surgeon"), Some("Été indien"), Some("Force + Form"), Some("Techno")));
        assert_eq!((t.bpm, t.key.as_deref()), (Some(127.5), Some("Am")));
        assert_eq!(t.label().as_deref(), Some("Surgeon — Été indien"));
        assert!(decode(&tagged).is_ok(), "le fichier se lit toujours");

        // FLAC : un bloc de commentaires Vorbis glissé après STREAMINFO.
        let flac = dir.join("avec-vorbis.flac");
        let mut out = crate::publier::FlacOut::create(&flac, 44_100).unwrap();
        for i in 0..22_050 {
            let v = ((i as f32 * 0.05).sin() * 8000.0) as i32;
            out.push(v, v).unwrap();
        }
        out.finish().unwrap();
        let data = std::fs::read(&flac).unwrap();
        assert_eq!(&data[..4], b"fLaC");
        let si_len = u32::from_be_bytes([0, data[5], data[6], data[7]]) as usize;
        let mut body = Vec::new();
        body.extend(7u32.to_le_bytes());
        body.extend(b"platine");
        let comments = ["ARTIST=Jeff Mills", "TITLE=The Bells", "GENRE=Techno", "BPM=140", "INITIALKEY=8A", "ALBUM=Kat Moda"];
        body.extend((comments.len() as u32).to_le_bytes());
        for c in comments {
            body.extend((c.len() as u32).to_le_bytes());
            body.extend(c.bytes());
        }
        let mut with = data[..4].to_vec();
        with.push(data[4] & 0x7f);
        with.extend(&data[5..8 + si_len]);
        with.push(4 | (data[4] & 0x80));
        with.extend(&(body.len() as u32).to_be_bytes()[1..]);
        with.extend(body);
        with.extend(&data[8 + si_len..]);
        std::fs::write(&flac, with).unwrap();
        let t = read_tags(&flac);
        assert_eq!((t.artist.as_deref(), t.title.as_deref(), t.album.as_deref(), t.genre.as_deref()), (Some("Jeff Mills"), Some("The Bells"), Some("Kat Moda"), Some("Techno")));
        assert_eq!((t.bpm, t.key.as_deref()), (Some(140.0), Some("8A")));
        assert_eq!(t.describe(), "Jeff Mills · The Bells · Kat Moda · Techno · 140.0 bpm · tonalité 8A");
        assert!(decode(&flac).is_ok(), "le fichier se lit toujours");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
