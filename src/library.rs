//! Bibliothèque de morceaux : un dossier de musique parcouru récursivement, avec ce que
//! Platine sait déjà de chaque morceau (tempo, tonalité, durée, gardés en cache).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::key::Key;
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
    /// Étoiles et énergie données à la main (préparation).
    pub note: Note,
    /// Texte de recherche : nom et dossier, en minuscules et sans accents.
    hay: String,
}

impl Entry {
    pub fn new(root: &Path, path: PathBuf) -> Entry {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let meta = media::load_meta(&path);
        // L'ambiance et le style estimés se cherchent aussi (« find hypnotique », « find techno »).
        let vibe = meta.as_ref().map(|m| format!("{} {}", m.mood.as_deref().unwrap_or(""), m.style.as_deref().unwrap_or(""))).unwrap_or_default();
        let hay = fold(&format!("{folder} {name} {vibe}"));
        Entry { path, name, folder, meta, note: Note::default(), hay }
    }
    pub fn bpm(&self) -> Option<f64> {
        self.meta.as_ref().map(|m| m.bpm)
    }
    pub fn key(&self) -> Option<&str> {
        self.meta.as_ref().and_then(|m| m.key.as_deref())
    }
    /// Énergie 1 … 5 : la note donnée à la main, sinon celle estimée d'après le son.
    pub fn energy(&self) -> Option<f32> {
        if self.note.energy > 0 { Some(self.note.energy as f32) } else { self.meta.as_ref().and_then(|m| m.energy) }
    }
    /// Énergie arrondie pour les tris et l'affichage (0 : inconnue).
    pub fn energy_level(&self) -> u8 {
        self.energy().map_or(0, |e| e.round().clamp(1.0, 5.0) as u8)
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

/// Dossier de musique par défaut : le dernier choisi (`--music`), sinon « Musique » de l'utilisateur.
pub fn default_root() -> Option<PathBuf> {
    let remembered = std::fs::read_to_string(media::data_dir().join("musique.txt")).ok().map(|s| PathBuf::from(s.trim()));
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join("Music"));
    remembered.into_iter().chain(home).find(|p| p.is_dir())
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
    /// Les mieux notés d'abord (étoiles).
    Stars,
    /// Les plus énergiques d'abord.
    Energy,
    /// Ce qui se mixe le mieux après le morceau qui joue (tempo, tonalité, pas encore joué).
    Suggest,
}

impl Sort {
    pub fn next(self) -> Sort {
        match self {
            Sort::Name => Sort::Bpm,
            Sort::Bpm => Sort::Key,
            Sort::Key => Sort::Stars,
            Sort::Stars => Sort::Energy,
            Sort::Energy => Sort::Suggest,
            Sort::Suggest => Sort::Name,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Sort::Name => "nom",
            Sort::Bpm => "tempo",
            Sort::Key => "tonalité",
            Sort::Stars => "note",
            Sort::Energy => "énergie",
            Sort::Suggest => "suggestions",
        }
    }
}

/// Le morceau qui joue, auquel on compare les autres pour les suggestions.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub bpm: f64,
    pub key: Option<Key>,
}

/// Note de mix d'un morceau après `t` (0 … 1) ; None s'il n'est pas encore analysé.
/// Tempo : plein à ±6 % (en comptant le double et la moitié), nul à ±16 %. Tonalité : roue de Camelot.
pub fn score(e: &Entry, t: &Target) -> Option<f32> {
    let m = e.meta.as_ref()?;
    // Le double ou la moitié se mixent, mais moins naturellement : un peu pénalisés.
    let r = [(m.bpm, 0.0), (m.bpm * 2.0, 0.03), (m.bpm / 2.0, 0.03)].iter().map(|(b, p)| (b / t.bpm - 1.0).abs() + p).fold(f64::MAX, f64::min) as f32;
    let tempo = if r <= 0.06 { 1.0 - r / 0.06 * 0.4 } else { (0.6 - (r - 0.06) * 6.0).max(0.0) };
    let key = match (t.key, m.tonality()) {
        // Key sync : une transposition d'un ou deux demi-tons peut accorder un morceau, un peu pénalisée.
        (Some(a), Some(b)) => match b.best_shift(&a) {
            (0, sc) => sc,
            (s, sc) => (sc - 0.15 * s.unsigned_abs() as f32).max(a.mix_score(&b)),
        },
        _ => 0.4,
    };
    Some(0.55 * tempo + 0.45 * key)
}

/// Ce qu'on cherche dans la bibliothèque.
pub struct Filter<'a> {
    /// Mots à trouver dans le nom ou le dossier.
    pub query: &'a str,
    pub sort: Sort,
    /// Référence des suggestions (sans elle, le tri « suggestions » revient au nom).
    pub target: Option<Target>,
    /// Seulement ces morceaux (une liste).
    pub only: Option<&'a [PathBuf]>,
    /// Morceaux déjà joués ou chargés : relégués en fin de suggestions.
    pub skip: &'a dyn Fn(&Path) -> bool,
}

impl<'a> Filter<'a> {
    pub fn new(query: &'a str, sort: Sort) -> Filter<'a> {
        Filter { query, sort, target: None, only: None, skip: &|_| false }
    }
}

/// Indices des morceaux dont le nom (ou le dossier) contient tous les mots cherchés, triés.
pub fn search(entries: &[Entry], f: &Filter) -> Vec<usize> {
    let words: Vec<String> = fold(f.query).split_whitespace().map(str::to_string).collect();
    let mut v: Vec<usize> = (0..entries.len())
        .filter(|&i| words.iter().all(|w| entries[i].hay.contains(w.as_str())))
        .filter(|&i| f.only.is_none_or(|o| o.contains(&entries[i].path)))
        .collect();
    // Clé Camelot « 8A » → (8, A) : la roue dans l'ordre.
    let camelot = |k: Option<&str>| -> (u32, String) {
        k.map(|k| {
            let n: String = k.chars().take_while(char::is_ascii_digit).collect();
            (n.parse().unwrap_or(99), k.trim_start_matches(char::is_numeric).to_string())
        })
        .unwrap_or((99, String::new()))
    };
    match (f.sort, f.target) {
        // Une liste garde son ordre ; le dossier entier est déjà trié par nom.
        (Sort::Name, _) | (Sort::Suggest, None) => {}
        // Les morceaux pas encore analysés à la fin.
        (Sort::Bpm, _) => v.sort_by(|&a, &b| entries[a].bpm().unwrap_or(f64::MAX).total_cmp(&entries[b].bpm().unwrap_or(f64::MAX))),
        (Sort::Key, _) => v.sort_by_key(|&i| camelot(entries[i].key())),
        // Tri stable : à note égale, l'ordre des noms reste ; les morceaux pas notés (0) à la fin.
        (Sort::Stars, _) => v.sort_by_key(|&i| std::cmp::Reverse((entries[i].note.stars, entries[i].energy_level()))),
        (Sort::Energy, _) => v.sort_by_key(|&i| std::cmp::Reverse((entries[i].energy_level(), entries[i].note.stars))),
        (Sort::Suggest, Some(t)) => {
            let rank = |i: usize| {
                let s = score(&entries[i], &t).unwrap_or(-1.0);
                if (f.skip)(&entries[i].path) { s - 2.0 } else { s }
            };
            let mut keyed: Vec<(f32, usize)> = v.iter().map(|&i| (rank(i), i)).collect();
            keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
            v = keyed.into_iter().map(|(_, i)| i).collect();
        }
    }
    v
}

/// Note donnée à la main pendant la préparation : étoiles et énergie, de 1 à 5 (0 : pas noté).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub stars: u8,
    pub energy: u8,
}

impl Note {
    pub fn is_empty(self) -> bool {
        self.stars == 0 && self.energy == 0
    }
}

/// Fichier des notes (à part des analyses : une nouvelle analyse ne les efface pas).
pub fn notes_file() -> PathBuf {
    media::data_dir().join("notes.txt")
}

/// Une ligne par morceau : « étoiles énergie<TAB>chemin ».
pub fn parse_notes(t: &str) -> HashMap<PathBuf, Note> {
    t.lines()
        .filter_map(|l| {
            let (nums, path) = l.split_once('\t')?;
            let mut it = nums.split_whitespace().map(|x| x.parse::<u8>().ok().map(|v| v.min(5)));
            let note = Note { stars: it.next()??, energy: it.next()?? };
            (!note.is_empty() && !path.trim().is_empty()).then(|| (PathBuf::from(path.trim()), note))
        })
        .collect()
}

pub fn notes_text(notes: &HashMap<PathBuf, Note>) -> String {
    let mut v: Vec<(&PathBuf, &Note)> = notes.iter().filter(|(_, n)| !n.is_empty()).collect();
    v.sort_by(|a, b| a.0.cmp(b.0));
    v.iter().map(|(p, n)| format!("{} {}\t{}\n", n.stars, n.energy, p.display())).collect()
}

pub fn load_notes(file: &Path) -> HashMap<PathBuf, Note> {
    std::fs::read_to_string(file).map(|t| parse_notes(&t)).unwrap_or_default()
}

pub fn save_notes(file: &Path, notes: &HashMap<PathBuf, Note>) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(file, notes_text(notes)).map_err(|e| format!("notes non enregistrées : {e}"))
}

/// Une liste de morceaux (« crate »), dans un fichier .m3u8.
#[derive(Clone, Debug, PartialEq)]
pub struct Crate {
    pub name: String,
    pub file: PathBuf,
    pub paths: Vec<PathBuf>,
    /// Liste d'un autre logiciel (dans le dossier de musique) : lue, jamais réécrite.
    pub foreign: bool,
}

impl Crate {
    /// Dossier des listes de Platine.
    pub fn dir() -> PathBuf {
        media::data_dir().join("listes")
    }

    pub fn new(name: &str) -> Crate {
        Crate { name: name.to_string(), file: Self::dir().join(format!("{name}.m3u8")), paths: Vec::new(), foreign: false }
    }

    /// Lit un .m3u / .m3u8 (chemins absolus ou relatifs au fichier).
    pub fn read(file: &Path, foreign: bool) -> Option<Crate> {
        let text = std::fs::read(file).ok()?;
        let text = String::from_utf8_lossy(&text);
        let base = file.parent().unwrap_or(Path::new("."));
        let paths = text
            .lines()
            .map(|l| l.trim().trim_start_matches('\u{feff}'))
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let p = PathBuf::from(l);
                let p = if p.is_absolute() { p } else { base.join(p) };
                std::fs::canonicalize(&p).unwrap_or(p)
            })
            .collect();
        let name = file.file_stem()?.to_string_lossy().into_owned();
        Some(Crate { name, file: file.to_path_buf(), paths, foreign })
    }

    pub fn save(&self) -> Result<(), String> {
        if self.foreign {
            return Err(format!("« {} » vient d'un autre logiciel : Platine ne la modifie pas", self.name));
        }
        if let Some(d) = self.file.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut out = String::from("#EXTM3U\n");
        for p in &self.paths {
            out.push_str(&p.to_string_lossy());
            out.push('\n');
        }
        std::fs::write(&self.file, out).map_err(|e| e.to_string())
    }
}

/// Les listes de Platine, puis celles posées dans le dossier de musique (exports Rekordbox, Serato…).
pub fn load_crates(own: &Path, music: Option<&Path>) -> Vec<Crate> {
    let mut v = Vec::new();
    for (dir, foreign) in [(Some(own), false), (music, true)] {
        let Some(Ok(rd)) = dir.map(std::fs::read_dir) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("m3u8") || x.eq_ignore_ascii_case("m3u"))).collect();
        files.sort();
        v.extend(files.iter().filter_map(|f| Crate::read(f, foreign)));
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
        assert_eq!(names(search(&lib, &Filter::new("cafe", Sort::Name))), ["Café Groove"], "sans accents ni majuscules");
        assert_eq!(names(search(&lib, &Filter::new("techno ete", Sort::Name))), ["Été Noir"], "tous les mots, dossier compris");
        assert_eq!(search(&lib, &Filter::new("", Sort::Name)).len(), 3);
        // Tri par tempo et par tonalité (analyses factices).
        let mut lib = lib;
        for (e, (bpm, key)) in lib.iter_mut().zip([(124.0, "8A"), (132.0, "11B"), (128.0, "2A")]) {
            e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
        }
        let order = |s| search(&lib, &Filter::new("", s)).into_iter().map(|i| lib[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(order(Sort::Bpm), ["Café Groove", "Été Noir", "Acid Rain"]);
        assert_eq!(order(Sort::Key), ["Été Noir", "Café Groove", "Acid Rain"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fake(name: &str, bpm: f64, key: &str) -> Entry {
        let mut e = Entry { path: PathBuf::from(format!("C:/m/{name}.mp3")), name: name.into(), folder: String::new(), meta: None, note: Note::default(), hay: fold(name) };
        e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
        e
    }

    #[test]
    fn suggestions_apres_le_morceau_qui_joue() {
        // Ce qui joue : 126 bpm en 8A (la mineur).
        let t = Target { bpm: 126.0, key: Key::from_camelot("8A") };
        let lib = vec![
            fake("Loin en tempo", 100.0, "8A"),
            fake("Parfait", 125.0, "8A"),
            fake("Voisin", 127.0, "9A"),
            fake("Relatif", 128.0, "8B"),
            fake("Fausse note", 126.0, "3B"),
            fake("Moitié", 63.0, "8A"),
            fake("Déjà joué", 126.0, "8A"),
        ];
        let played = |p: &Path| p.ends_with("Déjà joué.mp3");
        let f = Filter { target: Some(t), skip: &played, ..Filter::new("", Sort::Suggest) };
        let names: Vec<&str> = search(&lib, &f).into_iter().map(|i| lib[i].name.as_str()).collect();
        assert_eq!(names[0], "Parfait");
        assert!(names[1..4].contains(&"Voisin") && names[1..4].contains(&"Relatif") && names[1..4].contains(&"Moitié"), "{names:?}");
        assert_eq!(names[names.len() - 1], "Déjà joué", "déjà joué : en dernier");
        let pos = |n| names.iter().position(|x| *x == n).unwrap();
        assert!(pos("Fausse note") > pos("Relatif") && pos("Loin en tempo") > pos("Relatif"));
        // Sans morceau de référence : ordre du dossier.
        let f = Filter::new("", Sort::Suggest);
        assert_eq!(search(&lib, &f), (0..lib.len()).collect::<Vec<_>>());
        // Une liste : seulement ses morceaux.
        let only = vec![PathBuf::from("C:/m/Voisin.mp3")];
        let f = Filter { only: Some(&only), ..Filter::new("", Sort::Name) };
        assert_eq!(search(&lib, &f), [2]);
    }

    #[test]
    fn listes_m3u() {
        let dir = std::env::temp_dir().join(format!("platine-listes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (own, music) = (dir.join("listes"), dir.join("Musique"));
        std::fs::create_dir_all(&music).unwrap();
        std::fs::write(music.join("a.mp3"), b"x").unwrap();
        // Export d'un autre logiciel : chemins relatifs, commentaires, BOM.
        std::fs::write(music.join("Warm up.m3u8"), "\u{feff}#EXTM3U\n#EXTINF:300,A - a\na.mp3\n\n").unwrap();
        let mut mine = Crate { file: own.join("Soirée.m3u8"), ..Crate::new("Soirée") };
        mine.paths.push(PathBuf::from("C:/m/x.mp3"));
        mine.save().unwrap();
        let all = load_crates(&own, Some(&music));
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].name.as_str(), all[0].foreign), ("Soirée", false));
        assert_eq!(all[0].paths, [PathBuf::from("C:/m/x.mp3")]);
        assert_eq!((all[1].name.as_str(), all[1].foreign), ("Warm up", true));
        assert_eq!(all[1].paths, [std::fs::canonicalize(music.join("a.mp3")).unwrap()]);
        assert!(all[1].save().is_err(), "liste d'un autre logiciel : jamais réécrite");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
