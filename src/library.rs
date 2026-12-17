//! Bibliothèque de morceaux : un dossier de musique parcouru récursivement, avec ce que
//! Platine sait déjà de chaque morceau (tempo, tonalité, durée, gardés en cache).

use std::path::{Path, PathBuf};

use crate::media;

/// Au-delà, on arrête de parcourir (un disque entier choisi par erreur).
const MAX_FILES: usize = 50_000;
const MAX_DEPTH: usize = 12;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    /// Nom du fichier sans extension.
    pub name: String,
    /// Dossier relatif à la racine (« Techno/2024 »), pour la recherche.
    pub folder: String,
    /// Ce qu'on sait du morceau (s'il a déjà été chargé ou analysé).
    pub meta: Option<media::Meta>,
    /// Texte de recherche : nom et dossier, en minuscules et sans accents.
    hay: String,
}

impl Entry {
    pub fn new(root: &Path, path: PathBuf) -> Entry {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let hay = fold(&format!("{folder} {name}"));
        let meta = media::load_meta(&path);
        Entry { path, name, folder, meta, hay }
    }
    pub fn bpm(&self) -> Option<f64> {
        self.meta.as_ref().map(|m| m.bpm)
    }
    pub fn key(&self) -> Option<&str> {
        self.meta.as_ref().and_then(|m| m.key.as_deref())
    }
}

/// Minuscules, sans accents : « Café Del Mar » → « cafe del mar ».
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ÿ' => 'y',
            c => c,
        })
        .collect()
}

/// Tous les morceaux sous `root`, triés par dossier puis par nom.
pub fn scan(root: &Path) -> Vec<Entry> {
    let mut files = Vec::new();
    walk(root, 0, &mut files);
    files.sort_by_key(|p| fold(&p.to_string_lossy()));
    files.into_iter().map(|p| Entry::new(root, p)).collect()
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            // Dossiers cachés ou système : on passe.
            if !e.file_name().to_string_lossy().starts_with(['.', '$']) {
                walk(&p, depth + 1, out);
            }
        } else if media::is_media(&p) {
            out.push(p);
            if out.len() >= MAX_FILES {
                return;
            }
        }
    }
}

/// Tri de la liste.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Sort {
    #[default]
    Name,
    Bpm,
    Key,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Name => Sort::Bpm,
            Sort::Bpm => Sort::Key,
            Sort::Key => Sort::Name,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "nom",
            Sort::Bpm => "tempo",
            Sort::Key => "tonalité",
        }
    }
}

/// Indices des morceaux dont le nom (ou le dossier) contient tous les mots de `query`, triés.
pub fn search(entries: &[Entry], query: &str, sort: Sort) -> Vec<usize> {
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    let mut v: Vec<usize> = (0..entries.len()).filter(|&i| words.iter().all(|w| entries[i].hay.contains(w.as_str()))).collect();
    // Clé Camelot « 8A » → (8, A) : la roue dans l'ordre.
    let camelot = |k: Option<&str>| -> (u32, String) {
        k.map(|k| {
            let n: String = k.chars().take_while(char::is_ascii_digit).collect();
            (n.parse().unwrap_or(99), k.trim_start_matches(char::is_numeric).to_string())
        })
        .unwrap_or((99, String::new()))
    };
    match sort {
        Sort::Name => {}
        // Les morceaux pas encore analysés à la fin.
        Sort::Bpm => v.sort_by(|&a, &b| entries[a].bpm().unwrap_or(f64::MAX).total_cmp(&entries[b].bpm().unwrap_or(f64::MAX))),
        Sort::Key => v.sort_by_key(|&i| camelot(entries[i].key())),
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recherche_et_tri() {
        let dir = std::env::temp_dir().join(format!("platine-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Techno").join(".cache")).unwrap();
        std::fs::create_dir_all(dir.join("House")).unwrap();
        for f in ["Techno/Acid Rain.mp3", "Techno/Été Noir.flac", "House/Café Groove.wav", "House/notes.txt", "Techno/.cache/x.mp3"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let lib = scan(&dir);
        assert_eq!(lib.len(), 3, "seulement les morceaux, sans les dossiers cachés");
        assert_eq!(lib[0].name, "Café Groove");
        assert_eq!(lib[0].folder, "House");
        let names = |v: Vec<usize>| v.into_iter().map(|i| lib[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(search(&lib, "cafe", Sort::Name)), ["Café Groove"], "sans accents ni majuscules");
        assert_eq!(names(search(&lib, "techno ete", Sort::Name)), ["Été Noir"], "tous les mots, dossier compris");
        assert_eq!(search(&lib, "", Sort::Name).len(), 3);
        // Tri par tempo et par tonalité (analyses factices).
        let mut lib = lib;
        for (e, (bpm, key)) in lib.iter_mut().zip([(124.0, "8A"), (132.0, "11B"), (128.0, "2A")]) {
            e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
        }
        let order = |s| search(&lib, "", s).into_iter().map(|i| lib[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(order(Sort::Bpm), ["Café Groove", "Été Noir", "Acid Rain"]);
        assert_eq!(order(Sort::Key), ["Été Noir", "Café Groove", "Acid Rain"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
