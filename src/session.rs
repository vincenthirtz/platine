//! La soirée : historique des morceaux joués (tracklist, écrite au fil de l'eau) et heure locale.

use std::io::Write;
use std::path::{Path, PathBuf};

/// Date et heure locales : (année, mois, jour, heure, minute, seconde).
pub fn local_now() -> (u16, u16, u16, u16, u16, u16) {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
        }
        let mut t = SystemTime::default();
        // SAFETY : GetLocalTime remplit la structure (même disposition que SYSTEMTIME de Windows).
        unsafe { GetLocalTime(&mut t) };
        (t.year, t.month, t.day, t.hour, t.minute, t.second)
    }
    #[cfg(not(windows))]
    {
        // Sans bibliothèque de fuseaux : heure UTC.
        let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (days, rem) = ((s / 86400) as i64, s % 86400);
        // Jours depuis 1970 → date civile (algorithme de H. Hinnant).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        (y as u16, m as u16, d as u16, (rem / 3600) as u16, (rem / 60 % 60) as u16, (rem % 60) as u16)
    }
}

/// « 23:41:05 »
pub fn clock_now() -> String {
    let (_, _, _, h, m, s) = local_now();
    format!("{h:02}:{m:02}:{s:02}")
}

/// Un morceau passé dans la salle.
#[derive(Clone, Debug, PartialEq)]
pub struct Played {
    /// Heure de passage (« 23:41:05 »).
    pub at: String,
    pub deck: usize,
    pub path: PathBuf,
    pub name: String,
    pub bpm: f64,
    pub key: Option<String>,
}

impl Played {
    pub fn line(&self) -> String {
        let key = self.key.as_deref().filter(|k| *k != "?").map(|k| format!(" · {k}")).unwrap_or_default();
        format!("{}  {}  {}  ({:.1} bpm{key})", self.at, crate::live::deck_letter(self.deck), self.name, self.bpm)
    }

    /// Relit une ligne écrite par `line` (pour reprendre une soirée après un plantage).
    fn parse(line: &str, path: PathBuf) -> Option<Played> {
        let (at, rest) = line.split_once("  ")?;
        let (deck, rest) = rest.split_once("  ")?;
        let (name, tail) = rest.rsplit_once("  (")?;
        let tail = tail.strip_suffix(')')?;
        let (bpm, key) = match tail.split_once(" bpm") {
            Some((b, k)) => (b.parse().ok()?, k.strip_prefix(" · ").map(str::to_string)),
            None => return None,
        };
        let deck = crate::lang::deck_of(deck)?;
        Some(Played { at: at.to_string(), deck, path, name: name.to_string(), bpm, key })
    }
}

/// L'historique d'une soirée, recopié dans un fichier texte à chaque morceau.
#[derive(Default)]
pub struct Tracklist {
    pub played: Vec<Played>,
    /// Fichier de la soirée (créé au premier morceau).
    pub file: Option<PathBuf>,
}

impl Tracklist {
    /// Dossier des historiques.
    pub fn dir() -> PathBuf {
        crate::media::data_dir().join("historique")
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.played.iter().any(|p| p.path == path)
    }

    /// Ajoute un morceau et réécrit le fichier (chemins complets en fin de fichier, pour la reprise).
    pub fn push(&mut self, p: Played) -> Result<(), String> {
        self.played.push(p);
        let file = match &self.file {
            Some(f) => f.clone(),
            None => {
                let (y, mo, d, h, mi, _) = local_now();
                let f = Self::dir().join(format!("{y:04}-{mo:02}-{d:02} {h:02}h{mi:02}.txt"));
                self.file = Some(f.clone());
                f
            }
        };
        self.save(&file)
    }

    fn save(&self, file: &Path) -> Result<(), String> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let mut out = Vec::new();
        let _ = writeln!(out, "Platine — soirée ({} morceaux)\n", self.played.len());
        for (i, p) in self.played.iter().enumerate() {
            let _ = writeln!(out, "{:>3}. {}", i + 1, p.line());
        }
        let _ = writeln!(out, "\n# fichiers");
        for p in &self.played {
            let _ = writeln!(out, "# {}", p.path.display());
        }
        // Écrit à côté puis remplace : un plantage en pleine écriture ne perd pas l'historique.
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, file).map_err(|e| e.to_string())
    }

    /// Relit un historique (reprise après un plantage).
    pub fn load(file: &Path) -> Option<Tracklist> {
        let text = std::fs::read_to_string(file).ok()?;
        let lines: Vec<&str> = text.lines().collect();
        let entries: Vec<&str> = lines.iter().filter_map(|l| l.trim_start().split_once(". ").filter(|(n, _)| n.parse::<usize>().is_ok()).map(|(_, r)| r)).collect();
        let paths: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("# ")).filter(|l| *l != "fichiers").collect();
        let played: Vec<Played> = entries.iter().zip(paths).filter_map(|(e, p)| Played::parse(e, PathBuf::from(p))).collect();
        Some(Tracklist { played, file: Some(file.to_path_buf()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heure_locale_plausible() {
        let (y, mo, d, h, mi, s) = local_now();
        assert!(y >= 2024 && (1..=12).contains(&mo) && (1..=31).contains(&d) && h < 24 && mi < 60 && s < 61);
        assert_eq!(clock_now().len(), 8);
    }

    #[test]
    fn historique_ecrit_et_relu() {
        let dir = std::env::temp_dir().join(format!("platine-hist-{}", std::process::id()));
        let file = dir.join("soiree.txt");
        let mut t = Tracklist { played: Vec::new(), file: Some(file.clone()) };
        let a = Played { at: "23:41:05".into(), deck: 0, path: "C:/m/Acid Rain.mp3".into(), name: "Acid Rain".into(), bpm: 126.0, key: Some("8A".into()) };
        let b = Played { at: "23:46:10".into(), deck: 1, path: "C:/m/Deep  (live).mp3".into(), name: "Deep  (live)".into(), bpm: 124.5, key: Some("?".into()) };
        t.push(a.clone()).unwrap();
        t.push(b.clone()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("  1. 23:41:05  A  Acid Rain  (126.0 bpm · 8A)"), "{text}");
        assert!(text.contains("  2. 23:46:10  B  Deep  (live)  (124.5 bpm)"), "tonalité inconnue omise : {text}");
        let back = Tracklist::load(&file).unwrap();
        assert_eq!(back.played.len(), 2);
        assert_eq!(back.played[0], a);
        assert_eq!(back.played[1].name, "Deep  (live)");
        assert_eq!(back.played[1].key, None);
        assert!(back.contains(Path::new("C:/m/Deep  (live).mp3")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
