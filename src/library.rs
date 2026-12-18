//! Bibliothèque de morceaux : un dossier de musique parcouru récursivement, avec ce que
//! Platine sait déjà de chaque morceau (tempo, tonalité, durée, gardés en cache).

use std::collections::{HashMap, HashSet};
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
    /// Tags donnés à la main (« peak », « warmup », « vocal »…), en minuscules sans accents.
    pub tags: Vec<String>,
    /// Ce que disent les tags du fichier (artiste, titre, album, genre…), s'ils ont été lus.
    pub file: Option<FileTags>,
    /// Texte de recherche : nom, dossier et tags, en minuscules et sans accents.
    hay: String,
}

/// Les tags lus dans un fichier (ID3, Vorbis, MP4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileTags {
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    /// Tempo et tonalité écrits dans le fichier (par un autre logiciel) : une indication, pas une analyse.
    pub bpm: Option<f64>,
    pub key: Option<String>,
}

impl FileTags {
    pub fn is_empty(&self) -> bool {
        *self == FileTags::default()
    }

    /// « Artiste — Titre » (ou le titre seul) ; rien si le fichier ne donne pas de titre.
    pub fn label(&self) -> Option<String> {
        let title = self.title.as_ref()?;
        Some(match &self.artist {
            Some(a) => format!("{a} — {title}"),
            None => title.clone(),
        })
    }

    /// Tout ce que le fichier dit, en une ligne (bulle d'aide).
    pub fn describe(&self) -> String {
        let mut v: Vec<String> = [&self.artist, &self.title, &self.album, &self.genre].into_iter().flatten().cloned().collect();
        if let Some(b) = self.bpm {
            v.push(format!("{b:.1} bpm"));
        }
        if let Some(k) = &self.key {
            v.push(format!("tonalité {k}"));
        }
        v.join(" · ")
    }

    fn to_fields(&self) -> String {
        let f = |o: &Option<String>| o.clone().unwrap_or_default();
        format!("{}\t{}\t{}\t{}\t{}\t{}", f(&self.artist), f(&self.title), f(&self.album), f(&self.genre), self.bpm.map(|b| b.to_string()).unwrap_or_default(), f(&self.key))
    }

    fn from_fields(f: &[&str]) -> FileTags {
        let s = |i: usize| f.get(i).map(|x| x.trim()).filter(|x| !x.is_empty()).map(str::to_string);
        FileTags { artist: s(0), title: s(1), album: s(2), genre: s(3), bpm: s(4).and_then(|b| b.parse().ok()), key: s(5) }
    }
}

/// Fichier où sont gardés les tags lus (un fichier n'est relu que si sa taille change).
pub fn file_tags_file() -> PathBuf {
    media::data_dir().join("fichiers.txt")
}

/// `chemin ⇥ taille ⇥ artiste ⇥ titre ⇥ album ⇥ genre ⇥ bpm ⇥ tonalité`, une ligne par fichier.
pub fn parse_file_tags(t: &str) -> HashMap<PathBuf, (u64, FileTags)> {
    t.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let size = f.get(1)?.parse().ok()?;
            Some((PathBuf::from(f.first()?), (size, FileTags::from_fields(&f[2..]))))
        })
        .collect()
}

pub fn file_tags_text(tags: &HashMap<PathBuf, (u64, FileTags)>) -> String {
    let mut lines: Vec<String> = tags.iter().map(|(p, (size, t))| format!("{}\t{size}\t{}\n", p.display(), t.to_fields())).collect();
    lines.sort();
    lines.concat()
}

impl Entry {
    pub fn new(root: &Path, path: PathBuf) -> Entry {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.parent().and_then(|p| p.strip_prefix(root).ok()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let meta = media::load_meta(&path);
        // L'ambiance et le style estimés se cherchent aussi (« find hypnotique », « find techno »).
        let vibe = meta.as_ref().map(|m| format!("{} {}", m.mood.as_deref().unwrap_or(""), m.style.as_deref().unwrap_or(""))).unwrap_or_default();
        let hay = fold(&format!("{folder} {name} {vibe}"));
        Entry { path, name, folder, meta, note: Note::default(), tags: Vec::new(), file: None, hay }
    }
    /// Pose les tags (ils se cherchent aussi comme des mots).
    pub fn set_tags(&mut self, tags: Vec<String>) {
        self.tags = tags;
        self.rehay();
    }
    /// Pose ce que disent les tags du fichier : artiste, titre, album et genre se cherchent aussi.
    pub fn set_file(&mut self, file: FileTags) {
        self.file = (!file.is_empty()).then_some(file);
        self.rehay();
    }
    /// Refait le texte de recherche : dossier, nom, ambiance et style, tags du fichier, puis les tags donnés (« #peak »).
    fn rehay(&mut self) {
        let vibe = self.meta.as_ref().map(|m| format!("{} {}", m.mood.as_deref().unwrap_or(""), m.style.as_deref().unwrap_or(""))).unwrap_or_default();
        let file = self.file.as_ref().map(|f| [&f.artist, &f.title, &f.album, &f.genre].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        self.hay = fold(&format!("{} {} {vibe} {file}", self.folder, self.name));
        for t in &self.tags {
            self.hay.push_str(" #");
            self.hay.push_str(t);
        }
    }
    /// Le nom à afficher : « Artiste — Titre » d'après les tags du fichier, sinon le nom du fichier.
    pub fn label(&self) -> String {
        self.file.as_ref().and_then(FileTags::label).unwrap_or_else(|| self.name.clone())
    }
    /// Durée en minutes, si elle est connue.
    pub fn mins(&self) -> Option<f64> {
        self.meta.as_ref().and_then(|m| m.secs).map(|s| s / 60.0)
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
    /// Mots à trouver dans le nom ou le dossier, et critères (`bpm:120-128`, `#tag`… voir `Query`).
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
    let q = Query::parse(f.query);
    // Les doublons se cherchent sur toute la bibliothèque, pas seulement sur ce qui correspond.
    let dups: HashSet<usize> = if q.is.iter().any(|(k, _)| *k == Is::Dup) { duplicates(entries).into_iter().flatten().collect() } else { HashSet::new() };
    let mut v: Vec<usize> = (0..entries.len())
        .filter(|&i| q.matches(&entries[i], dups.contains(&i)))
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

/// Un état qu'on peut demander avec `est:` (ou refuser avec `pas:`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    /// Le même titre existe ailleurs dans la bibliothèque.
    Dup,
    /// L'analyse a l'air fausse (voir `doubt`).
    Doubt,
    /// Pas encore analysé.
    New,
    /// Noté (étoiles).
    Rated,
    /// Au moins un tag.
    Tagged,
}

/// Une recherche : des mots, et des critères.
///
/// `bpm:120-128` · `ton:8A` (`ton:8A+` : les tonalités qui se mixent avec) · `energie:4+` ·
/// `etoiles:3+` · `dur:5-8` (minutes) · `#peak` · `-mot` et `-#tag` excluent ·
/// `est:doublon`, `est:douteux`, `est:nouveau`, `est:noté`, `est:tagué` (et `pas:…`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub not: Vec<String>,
    pub bpm: Option<(f64, f64)>,
    pub keys: Vec<String>,
    pub energy: Option<(f64, f64)>,
    pub stars: Option<(f64, f64)>,
    pub mins: Option<(f64, f64)>,
    pub tags: Vec<String>,
    pub not_tags: Vec<String>,
    pub is: Vec<(Is, bool)>,
}

/// `120-128`, `4+`, `>6`, `<3`, `124` (à `slack` près).
fn range(v: &str, slack: f64) -> Option<(f64, f64)> {
    let num = |s: &str| s.replace(',', ".").parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0);
    if let Some(a) = v.strip_suffix('+') {
        return Some((num(a)?, f64::MAX));
    }
    if let Some(a) = v.strip_prefix(">=").or_else(|| v.strip_prefix('>')) {
        return Some((num(a)?, f64::MAX));
    }
    if let Some(a) = v.strip_prefix("<=").or_else(|| v.strip_prefix('<')) {
        return Some((0.0, num(a)?));
    }
    if let Some((a, b)) = v.split_once('-') {
        let (a, b) = (num(a)?, num(b)?);
        return Some((a.min(b), a.max(b)));
    }
    let a = num(v)?;
    Some((a - slack, a + slack))
}

/// `8a` → [8A] ; `8a+` → [8A, 8B, 7A, 9A] (la roue de Camelot) ; `8a,9a` → les deux.
fn keys(v: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for k in v.split(',').filter(|k| !k.is_empty()) {
        let (k, wide) = match k.strip_suffix('+') {
            Some(k) => (k, true),
            None => (k, false),
        };
        let letter = k.chars().last().filter(|c| matches!(c, 'a' | 'b'))?.to_ascii_uppercase();
        let n: u32 = k[..k.len() - 1].parse().ok().filter(|n| (1..=12).contains(n))?;
        out.push(format!("{n}{letter}"));
        if wide {
            out.push(format!("{n}{}", if letter == 'A' { 'B' } else { 'A' }));
            out.push(format!("{}{letter}", (n + 10) % 12 + 1));
            out.push(format!("{}{letter}", n % 12 + 1));
        }
    }
    (!out.is_empty()).then_some(out)
}

impl Query {
    pub fn parse(text: &str) -> Query {
        let mut q = Query::default();
        for raw in text.split_whitespace() {
            let w = fold(raw);
            let (neg, body) = match w.strip_prefix('-') {
                Some(b) if !b.is_empty() => (true, b),
                _ => (false, w.as_str()),
            };
            if let Some(t) = body.strip_prefix('#').and_then(clean_tag) {
                if neg { q.not_tags.push(t) } else { q.tags.push(t) }
                continue;
            }
            // Un critère reconnu ; sinon c'est un mot comme un autre (un titre avec « : »).
            let known = !neg
                && body.split_once(':').is_some_and(|(k, v)| match k {
                    "bpm" | "tempo" => range(v, 0.5).map(|r| q.bpm = Some(r)).is_some(),
                    "ton" | "key" | "cle" | "tonalite" => keys(v).map(|k| q.keys = k).is_some(),
                    "energie" | "energy" | "e" => range(v, 0.0).map(|r| q.energy = Some(r)).is_some(),
                    "etoiles" | "stars" | "note" => range(v, 0.0).map(|r| q.stars = Some(r)).is_some(),
                    "dur" | "duree" | "min" => range(v, 0.5).map(|r| q.mins = Some(r)).is_some(),
                    "tag" => clean_tag(v).map(|t| q.tags.push(t)).is_some(),
                    "est" | "is" | "pas" | "sauf" => {
                        let is = match v {
                            "doublon" | "doublons" | "dup" => Some(Is::Dup),
                            "douteux" | "suspect" => Some(Is::Doubt),
                            "nouveau" | "inconnu" | "nonanalyse" => Some(Is::New),
                            "note" | "notes" => Some(Is::Rated),
                            "tague" | "tag" | "tagues" => Some(Is::Tagged),
                            _ => None,
                        };
                        is.map(|i| q.is.push((i, matches!(k, "est" | "is")))).is_some()
                    }
                    _ => false,
                });
            if known {
                continue;
            }
            if neg { q.not.push(body.to_string()) } else { q.words.push(w) }
        }
        q
    }

    /// Le morceau correspond-il ? `dup` : il a un doublon dans la bibliothèque.
    pub fn matches(&self, e: &Entry, dup: bool) -> bool {
        let within = |r: Option<(f64, f64)>, v: Option<f64>| r.is_none_or(|(a, b)| v.is_some_and(|v| v >= a - 1e-9 && v <= b + 1e-9));
        self.words.iter().all(|w| e.hay.contains(w.as_str()))
            && !self.not.iter().any(|w| e.hay.contains(w.as_str()))
            && within(self.bpm, e.bpm())
            && (self.keys.is_empty() || e.key().is_some_and(|k| self.keys.iter().any(|x| x.eq_ignore_ascii_case(k))))
            && within(self.energy, Some(e.energy_level() as f64).filter(|l| *l > 0.0))
            && within(self.stars, Some(e.note.stars as f64))
            && within(self.mins, e.mins())
            && self.tags.iter().all(|t| e.tags.contains(t))
            && !self.not_tags.iter().any(|t| e.tags.contains(t))
            && self.is.iter().all(|(k, want)| {
                *want
                    == match k {
                        Is::Dup => dup,
                        Is::Doubt => doubt(e).is_some(),
                        Is::New => e.meta.is_none(),
                        Is::Rated => e.note.stars > 0,
                        Is::Tagged => !e.tags.is_empty(),
                    }
            })
    }
}

/// Un tag propre : minuscules sans accents, lettres, chiffres, « - » et « _ » (24 au plus).
pub fn clean_tag(s: &str) -> Option<String> {
    let t: String = fold(s.trim_start_matches('#')).chars().filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).take(24).collect();
    (!t.is_empty()).then_some(t)
}

/// Pourquoi l'analyse d'un morceau a l'air fausse (None : rien à signaler, ou pas encore analysé).
/// Une grille corrigée à la main n'est jamais mise en doute.
pub fn doubt(e: &Entry) -> Option<&'static str> {
    let m = e.meta.as_ref()?;
    if m.manual {
        return None;
    }
    if m.bpm < 70.0 {
        Some("tempo très lent : peut-être la moitié du vrai")
    } else if m.bpm > 185.0 {
        Some("tempo très rapide : peut-être le double du vrai")
    } else if e.file.as_ref().and_then(|f| f.bpm).is_some_and(|t| (m.bpm / t - 2.0).abs() < 0.06) {
        Some("le double du tempo écrit dans le fichier")
    } else if e.file.as_ref().and_then(|f| f.bpm).is_some_and(|t| (m.bpm / t - 0.5).abs() < 0.03) {
        Some("la moitié du tempo écrit dans le fichier")
    } else if m.secs.is_some_and(|s| s > 60.0) && m.key.is_none() {
        Some("tonalité introuvable")
    } else if m.first_beat < 0.0 || m.first_beat > 30.0 {
        Some("premier temps improbable")
    } else {
        None
    }
}

/// Le titre ramené à l'essentiel, pour reconnaître deux copies du même morceau :
/// sans numéro de piste, sans « (1) », « copie », « original mix », ponctuation ni accents.
pub fn dup_key(name: &str) -> String {
    let f = fold(name);
    let mut t: Vec<&str> = f.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    // « 01 - Artiste - Titre » : le numéro de piste (2 chiffres au plus) ne compte pas.
    if t.len() > 2 && t[0].len() <= 2 && t[0].chars().all(|c| c.is_ascii_digit()) {
        t.remove(0);
    }
    // « Titre (1) », « Titre - Copie ».
    while t.len() > 1 && (matches!(*t.last().unwrap(), "copie" | "copy") || (t.last().unwrap().len() == 1 && t.last().unwrap().chars().all(|c| c.is_ascii_digit()))) {
        t.pop();
    }
    let mut out: Vec<&str> = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        if t[i] == "original" && t.get(i + 1) == Some(&"mix") {
            i += 2;
            continue;
        }
        out.push(t[i]);
        i += 1;
    }
    out.join(" ")
}

/// Groupes de doublons : même titre (voir `dup_key`) et même durée à 3 s près (quand on la connaît).
pub fn duplicates(entries: &[Entry]) -> Vec<Vec<usize>> {
    let mut by: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let k = dup_key(&e.name);
        if k.len() >= 4 {
            by.entry(k).or_default().push(i);
        }
    }
    let secs = |i: usize| entries[i].meta.as_ref().and_then(|m| m.secs);
    let mut out = Vec::new();
    for (_, mut g) in by {
        if g.len() < 2 {
            continue;
        }
        // Les durées connues, dans l'ordre : un écart de plus de 3 s sépare deux versions.
        g.sort_by(|&a, &b| secs(a).unwrap_or(f64::MAX).total_cmp(&secs(b).unwrap_or(f64::MAX)));
        let mut cur: Vec<usize> = Vec::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for i in g {
            let split = match (cur.last().and_then(|&l| secs(l)), secs(i)) {
                (Some(a), Some(b)) => b - a > 3.0,
                _ => false,
            };
            if split {
                groups.push(std::mem::take(&mut cur));
            }
            cur.push(i);
        }
        groups.push(cur);
        for mut g in groups.into_iter().filter(|g| g.len() >= 2) {
            g.sort_unstable();
            out.push(g);
        }
    }
    out.sort();
    out
}

/// Fichier des tags (à part, comme les notes).
pub fn tags_file() -> PathBuf {
    media::data_dir().join("tags.txt")
}

/// Une ligne par morceau : « tag1 tag2<TAB>chemin ».
pub fn parse_tags(t: &str) -> HashMap<PathBuf, Vec<String>> {
    t.lines()
        .filter_map(|l| {
            let (tags, path) = l.split_once('\t')?;
            let mut tags: Vec<String> = tags.split_whitespace().filter_map(clean_tag).collect();
            tags.sort();
            tags.dedup();
            (!tags.is_empty() && !path.trim().is_empty()).then(|| (PathBuf::from(path.trim()), tags))
        })
        .collect()
}

pub fn tags_text(tags: &HashMap<PathBuf, Vec<String>>) -> String {
    let mut v: Vec<(&PathBuf, &Vec<String>)> = tags.iter().filter(|(_, t)| !t.is_empty()).collect();
    v.sort_by(|a, b| a.0.cmp(b.0));
    v.iter().map(|(p, t)| format!("{}\t{}\n", t.join(" "), p.display())).collect()
}

pub fn load_tags(file: &Path) -> HashMap<PathBuf, Vec<String>> {
    std::fs::read_to_string(file).map(|t| parse_tags(&t)).unwrap_or_default()
}

pub fn save_tags(file: &Path, tags: &HashMap<PathBuf, Vec<String>>) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(file, tags_text(tags)).map_err(|e| format!("tags non enregistrés : {e}"))
}

/// Une liste intelligente : un nom et une recherche, recalculée à chaque fois (`@nom`).
#[derive(Clone, Debug, PartialEq)]
pub struct Smart {
    pub name: String,
    pub query: String,
}

pub fn smart_file() -> PathBuf {
    media::data_dir().join("listes-intelligentes.txt")
}

/// Une ligne par liste : « nom<TAB>recherche ».
pub fn parse_smart(t: &str) -> Vec<Smart> {
    t.lines()
        .filter_map(|l| {
            let (name, query) = l.split_once('\t')?;
            (!name.trim().is_empty() && !query.trim().is_empty()).then(|| Smart { name: name.trim().to_string(), query: query.trim().to_string() })
        })
        .collect()
}

pub fn smart_text(v: &[Smart]) -> String {
    v.iter().map(|s| format!("{}\t{}\n", s.name, s.query)).collect()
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
        let mut e = Entry { path: PathBuf::from(format!("C:/m/{name}.mp3")), name: name.into(), folder: String::new(), meta: None, note: Note::default(), tags: Vec::new(), file: None, hay: fold(name) };
        e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
        e
    }

    #[test]
    fn recherche_a_criteres() {
        let q = Query::parse("Acid bpm:120-128 ton:8a+ energie:4+ etoiles:3 dur:5-8 #Peak -#vocal -radio est:doublon pas:douteux titre:bizarre");
        assert_eq!(q.words, ["acid", "titre:bizarre"], "un critère inconnu reste un mot");
        assert_eq!(q.not, ["radio"]);
        assert_eq!(q.bpm, Some((120.0, 128.0)));
        assert_eq!(q.keys, ["8A", "8B", "7A", "9A"]);
        assert_eq!(q.energy, Some((4.0, f64::MAX)));
        assert_eq!(q.stars, Some((3.0, 3.0)));
        assert_eq!(q.mins, Some((5.0, 8.0)));
        assert_eq!((q.tags.as_slice(), q.not_tags.as_slice()), (["peak".to_string()].as_slice(), ["vocal".to_string()].as_slice()));
        assert_eq!(q.is, [(Is::Dup, true), (Is::Doubt, false)]);
        assert_eq!(Query::parse("ton:12b+").keys, ["12B", "12A", "11B", "1B"], "la roue se referme");
        assert_eq!(Query::parse("bpm:124").bpm, Some((123.5, 124.5)));
        assert_eq!(Query::parse("bpm:>130 dur:<4").mins, Some((0.0, 4.0)));
        assert_eq!(Query::parse("bpm:vite ton:13a").words, ["bpm:vite", "ton:13a"], "valeurs invalides : des mots");

        let mut lib = vec![fake("Acid Peak", 126.0, "8A"), fake("Acid Vocal", 126.0, "8B"), fake("Lent", 62.0, "8A"), fake("Acid Loin", 140.0, "3B")];
        lib[0].set_tags(vec!["peak".into()]);
        lib[1].set_tags(vec!["peak".into(), "vocal".into()]);
        lib[0].note = Note { stars: 4, energy: 5 };
        lib[1].note = Note { stars: 2, energy: 2 };
        lib.push(Entry { meta: None, ..fake("Pas analysé", 0.0, "1A") });
        let names = |q: &str| search(&lib, &Filter::new(q, Sort::Name)).into_iter().map(|i| lib[i].name.as_str()).collect::<Vec<_>>();
        assert_eq!(names("acid bpm:120-128"), ["Acid Peak", "Acid Vocal"]);
        assert_eq!(names("ton:8a"), ["Acid Peak", "Lent"]);
        assert_eq!(names("ton:8a+ bpm:100+"), ["Acid Peak", "Acid Vocal"]);
        assert_eq!(names("#peak -#vocal"), ["Acid Peak"]);
        assert_eq!(names("peak"), ["Acid Peak", "Acid Vocal"], "un tag se trouve aussi comme un mot");
        assert_eq!(names("etoiles:3+"), ["Acid Peak"]);
        assert_eq!(names("energie:1-3"), ["Acid Vocal"]);
        assert_eq!(names("-acid"), ["Lent", "Pas analysé"]);
        assert_eq!(names("est:nouveau"), ["Pas analysé"]);
        assert_eq!(names("est:douteux"), ["Lent"], "62 bpm : sans doute la moitié");
        assert_eq!(names("pas:nouveau pas:douteux est:tagué"), ["Acid Peak", "Acid Vocal"]);
        assert_eq!(names("bpm:120-128 est:nouveau"), Vec::<&str>::new(), "un morceau pas analysé n'a pas de tempo");
        // Retirer les tags les retire aussi de la recherche.
        lib[1].set_tags(Vec::new());
        assert!(search(&lib, &Filter::new("vocal #peak", Sort::Name)).is_empty());
    }

    #[test]
    fn doublons_et_analyses_douteuses() {
        assert_eq!(dup_key("01 - Daft Punk - Around The World (Original Mix)"), "daft punk around the world");
        assert_eq!(dup_key("Daft Punk – Around the World (1)"), "daft punk around the world");
        assert_eq!(dup_key("daft_punk-around_the_world - Copie"), "daft punk around the world");
        assert_ne!(dup_key("Daft Punk - Around The World (Remix)"), dup_key("Daft Punk - Around The World"));
        assert_eq!(dup_key("808 State - Pacific 202"), "808 state pacific 202", "un nombre de 3 chiffres n'est pas un numéro de piste");
        let with = |name: &str, secs: Option<f64>| {
            let mut e = fake(name, 124.0, "8A");
            e.meta.as_mut().unwrap().secs = secs;
            e
        };
        let lib = vec![
            with("01 - Artiste - Titre (Original Mix)", Some(300.0)),
            with("Artiste - Titre", Some(301.5)),
            with("Artiste - Titre (1)", None),
            with("Artiste - Titre", Some(420.0)), // même titre, 2 min de plus : une autre version
            with("Autre - Chose", Some(300.0)),
            with("Abc", Some(10.0)),
            with("ABC", Some(10.0)), // titre trop court pour juger
        ];
        assert_eq!(duplicates(&lib), [vec![0, 1], vec![2, 3]], "à 3 s près ; la durée inconnue va avec le groupe voisin");
        assert_eq!(search(&lib, &Filter::new("est:doublon", Sort::Name)), [0, 1, 2, 3]);
        assert_eq!(search(&lib, &Filter::new("pas:doublon", Sort::Name)), [4, 5, 6]);
        // Analyses douteuses.
        let mut e = fake("x", 200.0, "8A");
        assert!(doubt(&e).unwrap().contains("double"));
        e.meta.as_mut().unwrap().manual = true;
        assert_eq!(doubt(&e), None, "une grille corrigée à la main n'est plus mise en doute");
        let mut e = fake("x", 124.0, "8A");
        assert_eq!(doubt(&e), None);
        e.meta.as_mut().unwrap().key = None;
        e.meta.as_mut().unwrap().secs = Some(300.0);
        assert_eq!(doubt(&e), Some("tonalité introuvable"));
        e.meta = None;
        assert_eq!(doubt(&e), None, "pas analysé : rien à mettre en doute");
        // Le tempo écrit dans le fichier contredit l'analyse : au double ou à la moitié.
        let mut e = fake("x", 87.0, "8A");
        e.set_file(FileTags { bpm: Some(174.0), ..Default::default() });
        assert_eq!(doubt(&e), Some("la moitié du tempo écrit dans le fichier"));
        e.meta.as_mut().unwrap().bpm = 174.2;
        assert_eq!(doubt(&e), None, "d'accord avec le fichier");
        e.set_file(FileTags { bpm: Some(87.0), ..Default::default() });
        assert_eq!(doubt(&e), Some("le double du tempo écrit dans le fichier"));
        e.meta.as_mut().unwrap().manual = true;
        assert_eq!(doubt(&e), None, "corrigé à la main : plus de doute");
    }

    #[test]
    fn tags_des_fichiers() {
        let t = FileTags { artist: Some("Jeff Mills".into()), title: Some("The Bells".into()), album: None, genre: Some("Techno".into()), bpm: Some(140.5), key: Some("8A".into()) };
        // Gardés dans un fichier texte, relus tels quels.
        let mut map = HashMap::new();
        map.insert(PathBuf::from("C:/m/a b.mp3"), (1234u64, t.clone()));
        map.insert(PathBuf::from("C:/m/vide.mp3"), (5, FileTags::default()));
        let text = file_tags_text(&map);
        assert_eq!(text.lines().count(), 2);
        assert_eq!(parse_file_tags(&text), map);
        assert!(parse_file_tags("n'importe quoi\n\n").is_empty());
        // Le nom affiché : « artiste — titre », le titre seul, sinon le nom du fichier.
        assert_eq!(t.label().as_deref(), Some("Jeff Mills — The Bells"));
        assert_eq!(FileTags { title: Some("Sans artiste".into()), ..Default::default() }.label().as_deref(), Some("Sans artiste"));
        assert_eq!(FileTags { artist: Some("Sans titre".into()), ..Default::default() }.label(), None);
        assert!(FileTags::default().is_empty() && !t.is_empty());
        let mut e = fake("01 - piste", 140.0, "8A");
        assert_eq!(e.label(), "01 - piste");
        e.set_tags(vec!["peak".into()]);
        e.set_file(t.clone());
        assert_eq!(e.label(), "Jeff Mills — The Bells");
        // L'artiste, le titre et le genre se cherchent ; les tags donnés à la main restent.
        let mut lib = vec![e, fake("autre", 126.0, "8A")];
        let names = |lib: &[Entry], q: &str| search(lib, &Filter::new(q, Sort::Name)).into_iter().map(|i| lib[i].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&lib, "jeff"), ["01 - piste"]);
        assert_eq!(names(&lib, "techno bells"), ["01 - piste"]);
        assert_eq!(names(&lib, "#peak"), ["01 - piste"]);
        assert_eq!(names(&lib, "piste"), ["01 - piste"]);
        assert_eq!(names(&lib, "-mills"), ["autre"]);
        // Un fichier relu sans tag : le nom du fichier revient, l'artiste ne se trouve plus.
        lib[0].set_file(FileTags::default());
        assert_eq!(lib[0].file, None);
        assert_eq!(lib[0].label(), "01 - piste");
        assert!(names(&lib, "jeff").is_empty());
        assert_eq!(names(&lib, "#peak"), ["01 - piste"]);
    }

    #[test]
    fn tags_et_listes_intelligentes_en_fichier() {
        let tags = parse_tags("Peak  vocal peak\tC:/m/a.mp3\n\tC:/m/vide.mp3\nsans tabulation\nÉté_2024 #b-side\tC:/m/b.mp3\n");
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[Path::new("C:/m/a.mp3")], ["peak", "vocal"], "triés, sans doublon, en minuscules");
        assert_eq!(tags[Path::new("C:/m/b.mp3")], ["b-side", "ete_2024"]);
        assert_eq!(parse_tags(&tags_text(&tags)), tags);
        assert_eq!(clean_tag("#  "), None);
        let smart = parse_smart("warmup\tbpm:118-124 energie:1-3\nvide\t\n\tsans nom\npeak\t#peak etoiles:4+\n");
        assert_eq!(smart, [Smart { name: "warmup".into(), query: "bpm:118-124 energie:1-3".into() }, Smart { name: "peak".into(), query: "#peak etoiles:4+".into() }]);
        assert_eq!(parse_smart(&smart_text(&smart)), smart);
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
