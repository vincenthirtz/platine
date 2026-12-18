//! File d'attente de la soirée.

use super::*;

impl Control {
    // ─── File d'attente de la soirée ────────────────────────────────────────

    /// Relit la file gardée (un .m3u8, lisible par les autres logiciels).
    pub fn queue_load(&mut self) {
        if let Some(c) = crate::library::Crate::read(&self.queue_file, false) {
            self.queue = c.paths;
        }
    }

    pub(crate) fn queue_save(&self) {
        let mut s = String::from("#EXTM3U\n");
        for p in &self.queue {
            s.push_str(&p.to_string_lossy());
            s.push('\n');
        }
        if let Some(dir) = self.queue_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&self.queue_file, s) {
            say(format!("  ✗ file d'attente non enregistrée : {e}"));
        }
    }

    pub fn queue_add(&mut self, path: &Path) {
        if let Some(i) = self.queue.iter().position(|p| p == path) {
            say(format!("  « {} » est déjà dans la file (n° {})", title_of(path), i + 1));
            return;
        }
        self.queue.push(path.to_path_buf());
        self.queue_save();
        say(format!("  + « {} » → file d'attente (n° {})", title_of(path), self.queue.len()));
    }

    pub fn queue_remove(&mut self, i: usize) {
        if i < self.queue.len() {
            let p = self.queue.remove(i);
            self.queue_save();
            say(format!("  − « {} » retiré de la file", title_of(&p)));
        }
    }

    /// Place un morceau à la position `at` de la file (glissé depuis la bibliothèque ou dans la file).
    pub fn queue_insert(&mut self, path: &Path, at: usize) {
        self.queue.retain(|q| q != path);
        let at = at.min(self.queue.len());
        self.queue.insert(at, path.to_path_buf());
        self.queue_save();
    }

    /// Déplace le morceau `from` à la place `to` (glisser dans la liste).
    pub fn queue_move(&mut self, from: usize, to: usize) {
        if from < self.queue.len() && to < self.queue.len() && from != to {
            let p = self.queue.remove(from);
            self.queue.insert(to, p);
            self.queue_save();
        }
    }

    pub fn queue_clear(&mut self) {
        self.queue.clear();
        self.queue_save();
        say("  file d'attente vidée");
    }

    pub fn show_queue(&self) {
        if self.queue.is_empty() {
            say("  file d'attente vide : `file add b` (le morceau du deck B), `file add 3` (n° de find / suggest)");
            return;
        }
        let mut s = format!("  file d'attente ({}){} :", self.queue.len(), if self.queue_auto { ", chargement auto" } else { "" });
        for (i, p) in self.queue.iter().enumerate() {
            s.push_str(&format!("\n   {:>2}. {}", i + 1, title_of(p)));
        }
        say(s);
    }

    /// Charge le premier morceau de la file sur `deck` (sinon un deck libre) et le retire de la file.
    pub fn queue_next(&mut self, deck: Option<usize>, shared: &Shared) -> bool {
        while let Some(p) = self.queue.first().cloned() {
            if !p.is_file() {
                self.queue.remove(0);
                self.queue_save();
                say(format!("  ✗ « {} » introuvable : retiré de la file", title_of(&p)));
                continue;
            }
            let Some(d) = deck.or_else(|| self.free_deck(shared)) else {
                say("  file : aucun deck libre (arrête ou éjecte un deck)");
                return false;
            };
            return match self.load_checked(d, &p, shared, false) {
                Ok(()) => {
                    if self.queue.contains(&p) {
                        self.queue.retain(|q| *q != p);
                        self.queue_save();
                    }
                    say(format!("  file → {} : « {} »{}", deck_letter(d), title_of(&p), if self.queue.is_empty() { " (c'était le dernier)".to_string() } else { format!(" ({} encore)", self.queue.len()) }));
                    true
                }
                Err(e) => {
                    say(format!("  ✗ {e}"));
                    false
                }
            };
        }
        say("  file d'attente vide");
        false
    }

    /// Réordonne la file : chaque morceau après celui qui se mixe le mieux avec le précédent
    /// (tempo, tonalité), en préférant une énergie qui monte doucement. Part du morceau qui joue.
    pub fn queue_order(&mut self, shared: &Shared) {
        if self.queue.len() < 2 {
            say("  file : rien à ordonner");
            return;
        }
        let notes = self.notes_mut().clone();
        let entry = |p: &PathBuf| self.library.iter().find(|e| e.path == *p).cloned().unwrap_or_else(|| crate::library::Entry::new(p.parent().unwrap_or(Path::new("")), p.clone()));
        let lib = &self.library;
        let energy = |p: &Path| match notes.get(p).map_or(0, |n| n.energy) {
            0 => lib.iter().find(|e| e.path == p).map_or(0, |e| e.energy_level()),
            n => n,
        };
        let mut rest: Vec<(PathBuf, crate::library::Entry)> = self.queue.iter().map(|p| (p.clone(), entry(p))).collect();
        let mut cur = self.mix_target(shared).map(|(d, t)| (t, self.media[d].as_ref().map_or(0, |m| energy(&m.path))));
        let mut out = Vec::new();
        while !rest.is_empty() {
            let rank = |(p, e): &(PathBuf, crate::library::Entry)| -> f32 {
                let en = energy(p);
                match &cur {
                    // Pas de point de départ : on commence calme.
                    None => -(en as f32) * 0.1 + e.meta.as_ref().map_or(-1.0, |_| 0.0),
                    Some((t, e0)) => {
                        let mix = crate::library::score(e, t).unwrap_or(-0.5);
                        let step = if en == 0 || *e0 == 0 {
                            0.0
                        } else {
                            match en as i32 - *e0 as i32 {
                                0 | 1 => 0.15,
                                d if d < 0 => -0.1 * (-d) as f32,
                                d => -0.05 * (d - 1) as f32,
                            }
                        };
                        mix + step
                    }
                }
            };
            let best = (0..rest.len()).max_by(|&a, &b| rank(&rest[a]).total_cmp(&rank(&rest[b])).then(b.cmp(&a))).unwrap_or(0);
            let (p, e) = rest.remove(best);
            if let Some(m) = &e.meta {
                cur = Some((crate::library::Target { bpm: m.bpm, key: m.tonality() }, energy(&p)));
            }
            out.push(p);
        }
        self.queue = out;
        self.queue_save();
        let names: Vec<String> = self.queue.iter().take(6).map(|p| title_of(p)).collect();
        say(format!("  file ordonnée (tempo, tonalité, énergie qui monte) : {}{}", names.join(" → "), if self.queue.len() > 6 { " → …" } else { "" }));
    }

    /// Chargement automatique : le deck d'en face reçoit le suivant de la file dès qu'il est libre.
    pub(crate) fn queue_tick(&mut self, shared: &Shared) {
        if self.pilot.is_some() {
            return;
        }
        if !self.queue_auto || self.queue.is_empty() || self.mixing.is_some() || self.automix.is_some() {
            return;
        }
        let Some((cur, _)) = self.mix_target(shared) else { return };
        let next = if cur == 0 { 1 } else { 0 };
        if self.decks[next].is_some() || self.input_deck == Some(next) || shared.deck(next).playing || shared.deck(next).waiting {
            return;
        }
        let free = match &self.media[next] {
            None => true,
            Some(m) if m.loading => false,
            // Un morceau déjà passé ce soir : on le remplace.
            Some(m) => self.tracklist.contains(&m.path),
        };
        if free {
            self.queue_next(Some(next), shared);
        }
    }
}
