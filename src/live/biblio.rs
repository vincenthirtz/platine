//! Bibliothèque : tags, listes intelligentes, doublons et morceaux mal analysés.

use super::*;
use crate::library::{self, Smart};

impl Control {
    /// Tags gardés (lus dans `tags.txt` au premier besoin).
    fn tags_mut(&mut self) -> &mut HashMap<PathBuf, Vec<String>> {
        let file = self.tags_file.clone();
        self.tags.get_or_insert_with(|| library::load_tags(&file))
    }

    /// Recopie les tags dans la bibliothèque (après l'avoir parcourue).
    pub(crate) fn apply_tags(&mut self) {
        let tags = self.tags_mut().clone();
        for e in &mut self.library {
            e.set_tags(tags.get(&e.path).cloned().unwrap_or_default());
        }
    }

    /// Ajoute et retire des tags sur un morceau ; renvoie ceux qu'il porte ensuite.
    pub fn set_tags(&mut self, path: &Path, add: &[String], remove: &[String]) -> Vec<String> {
        let tags = self.tags_mut();
        let cur = tags.entry(path.to_path_buf()).or_default();
        cur.retain(|t| !remove.contains(t));
        for t in add {
            if !cur.contains(t) && cur.len() < 12 {
                cur.push(t.clone());
            }
        }
        cur.sort();
        let now = cur.clone();
        if now.is_empty() {
            tags.remove(path);
        }
        if let Err(e) = library::save_tags(&self.tags_file, self.tags.as_ref().unwrap()) {
            say(format!("  ✗ {e}"));
        }
        for e in self.library.iter_mut().filter(|e| e.path == path) {
            e.set_tags(now.clone());
        }
        now
    }

    /// `tag 3 peak -warmup`, `tag a vocal` : pose (ou retire avec « - ») des tags ; sans mot, les montre.
    pub fn tag_cmd(&mut self, path: &Path, words: &[&str]) {
        let (mut add, mut remove) = (Vec::new(), Vec::new());
        for w in words {
            match w.strip_prefix('-') {
                Some(t) => remove.extend(library::clean_tag(t)),
                None => add.extend(library::clean_tag(w.trim_start_matches('+'))),
            }
        }
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let now = if add.is_empty() && remove.is_empty() { self.tags_mut().get(path).cloned().unwrap_or_default() } else { self.set_tags(path, &add, &remove) };
        say(if now.is_empty() { format!("  « {title} » : pas de tag (`tag N peak vocal` en pose)") } else { format!("  « {title} » : {}", now.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")) });
    }

    /// Remplace tous les tags d'un morceau (champ de l'interface) : « peak vocal ».
    pub fn tags_replace(&mut self, path: &Path, text: &str) {
        let want: Vec<String> = text.split(|c: char| c.is_whitespace() || c == ',').filter_map(library::clean_tag).collect();
        let had = self.tags_mut().get(path).cloned().unwrap_or_default();
        let remove: Vec<String> = had.into_iter().filter(|t| !want.contains(t)).collect();
        self.set_tags(path, &want, &remove);
    }

    /// `tags` : tous les tags, du plus utilisé au moins utilisé.
    pub fn show_tags(&mut self) {
        let mut n: HashMap<&str, usize> = HashMap::new();
        for e in &self.library {
            for t in &e.tags {
                *n.entry(t.as_str()).or_default() += 1;
            }
        }
        if n.is_empty() {
            say("  pas encore de tag : `find texte` puis `tag 3 peak vocal` (ou `tag a warmup` pour le morceau du deck A) ; ensuite `find #peak`");
            return;
        }
        let mut v: Vec<(&str, usize)> = n.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        say(format!("  tags : {}   — `find #tag`, `find #peak -#vocal`", v.iter().map(|(t, n)| format!("#{t} ({n})")).collect::<Vec<_>>().join("  ")));
    }

    // ─── Listes intelligentes ──────────────────────────────────────────────

    pub fn find_smart(&self, name: &str) -> Option<&Smart> {
        let n = library::fold(name);
        self.smart.iter().find(|s| library::fold(&s.name) == n)
    }

    fn save_smart(&self) {
        if let Some(d) = self.smart_file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = std::fs::write(&self.smart_file, library::smart_text(&self.smart)) {
            say(format!("  ✗ listes intelligentes : {e}"));
        }
    }

    /// `list smart NOM recherche…` : une liste qui se recalcule (`@NOM`).
    pub fn smart_new(&mut self, name: &str, query: &str, shared: &Shared) -> bool {
        let (name, query) = (name.trim(), query.trim());
        if name.is_empty() || name.contains(char::is_whitespace) || name.starts_with('@') || query.is_empty() {
            say("  usage : list smart NOM recherche…   ex. `list smart warmup bpm:118-124 energie:1-3 -#vocal`");
            return false;
        }
        if query.starts_with('@') {
            say("  une liste intelligente cherche dans toute la bibliothèque (pas de `@liste` dedans)");
            return false;
        }
        if self.find_crate(name).is_some_and(|c| library::fold(&c.name) == library::fold(name)) {
            say(format!("  « {name} » est déjà une liste : choisis un autre nom"));
            return false;
        }
        let s = Smart { name: name.to_string(), query: query.to_string() };
        match self.smart.iter().position(|x| library::fold(&x.name) == library::fold(name)) {
            Some(i) => self.smart[i] = s,
            None => self.smart.push(s),
        }
        self.save_smart();
        let n = self.browse(&format!("@{name}"), library::Sort::Name, shared).len();
        say(format!("  ✓ liste intelligente « {name} » : {query} — {n} morceau(x) en ce moment (`list {name}`, ou `@{name}` dans la recherche)"));
        true
    }

    pub fn smart_remove(&mut self, name: &str) {
        let n = self.smart.len();
        let f = library::fold(name);
        self.smart.retain(|s| library::fold(&s.name) != f);
        if self.smart.len() < n {
            self.save_smart();
            say(format!("  liste intelligente « {name} » retirée"));
        } else {
            say(format!("  pas de liste intelligente « {name} »"));
        }
    }

    // ─── Santé de la bibliothèque ──────────────────────────────────────────

    /// `doublons` : les titres présents plusieurs fois (les 12 premiers groupes).
    pub fn show_duplicates(&mut self) {
        if self.library.is_empty() {
            say(if self.scanning { "  bibliothèque en cours de lecture…" } else { "  bibliothèque vide : `music <dossier>` (ou --music)" });
            return;
        }
        let groups = library::duplicates(&self.library);
        if groups.is_empty() {
            say("  pas de doublon : aucun titre en double dans la bibliothèque");
            return;
        }
        let extra: usize = groups.iter().map(|g| g.len() - 1).sum();
        say(format!("  {} titre(s) en double ({extra} fichier(s) en trop) — `find est:doublon` les liste tous :", groups.len()));
        self.found.clear();
        for g in groups.iter().take(12) {
            say(format!("  « {} »", self.library[g[0]].name));
            for &i in g {
                let e = &self.library[i];
                self.found.push(e.path.clone());
                let dur = e.meta.as_ref().and_then(|m| m.secs).map(|s| format!("{}:{:02}", s as u32 / 60, s as u32 % 60)).unwrap_or_else(|| "?:??".into());
                let ext = e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                say(format!("    {:>2}. {dur}  .{ext}  {}", self.found.len(), if e.folder.is_empty() { "(racine)" } else { e.folder.as_str() }));
            }
        }
        if groups.len() > 12 {
            say(format!("  … et {} autre(s) groupe(s)", groups.len() - 12));
        }
        say("  Platine ne supprime rien : à toi de garder la bonne copie (`load b 3` pour écouter)");
    }

    /// `douteux` : les morceaux dont l'analyse a l'air fausse, avec la raison.
    pub fn show_doubts(&mut self) {
        let v: Vec<(usize, &'static str)> = self.library.iter().enumerate().filter_map(|(i, e)| library::doubt(e).map(|w| (i, w))).collect();
        if v.is_empty() {
            say("  rien de douteux : les analyses ont l'air justes");
            return;
        }
        say(format!("  {} analyse(s) douteuse(s) — `find est:douteux` les liste toutes :", v.len()));
        self.found = v.iter().take(20).map(|(i, _)| self.library[*i].path.clone()).collect();
        for (n, (i, why)) in v.iter().take(20).enumerate() {
            let e = &self.library[*i];
            say(format!("  {:>2}. {:6.2} bpm  {} — {why}", n + 1, e.bpm().unwrap_or(0.0), e.name));
        }
        if v.len() > 20 {
            say(format!("  … et {} autre(s)", v.len() - 20));
        }
        say("  `load b 3` puis `grid b 124` (ou ×2 / ÷2 dans l'éditeur de grille) corrige ; une grille corrigée à la main n'est plus mise en doute");
    }

    /// `biblio` : l'état de la bibliothèque en une ligne par sujet.
    pub fn show_library(&mut self) {
        if self.library.is_empty() {
            say(if self.scanning { "  bibliothèque en cours de lecture…" } else { "  bibliothèque vide : `music <dossier>` (ou --music)" });
            return;
        }
        let s = library_health(&self.library);
        say(format!("  bibliothèque : {} morceau(x) · {} analysé(s) · {} à analyser", s.total, s.total - s.new, s.new));
        say(format!("  préparation : {} noté(s) · {} tagué(s) · {} liste(s) · {} liste(s) intelligente(s)", s.rated, s.tagged, self.crates.len(), self.smart.len()));
        say(format!("  à vérifier : {} analyse(s) douteuse(s) (`douteux`) · {} titre(s) en double (`doublons`)", s.doubt, s.dup_groups));
        say("  recherche : `find bpm:120-128 ton:8A+ energie:4+ #peak -#vocal` · `list smart NOM recherche…` la garde");
    }
}

/// Les chiffres de `biblio`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub total: usize,
    pub new: usize,
    pub rated: usize,
    pub tagged: usize,
    pub doubt: usize,
    pub dup_groups: usize,
}

pub fn library_health(lib: &[library::Entry]) -> Health {
    Health {
        total: lib.len(),
        new: lib.iter().filter(|e| e.meta.is_none()).count(),
        rated: lib.iter().filter(|e| e.note.stars > 0).count(),
        tagged: lib.iter().filter(|e| !e.tags.is_empty()).count(),
        doubt: lib.iter().filter(|e| library::doubt(e).is_some()).count(),
        dup_groups: library::duplicates(lib).len(),
    }
}
