//! Séquenceur, listes, entrée audio, tranches de console et transport des morceaux.

use super::*;

impl Control {
    // ─── Séquenceur ────────────────────────────────────────────────────────

    /// Réécrit sur 16 pas le motif d'une piste du set du deck `deck` (il entre à la prochaine mesure).
    pub fn write_steps(&mut self, deck: usize, track: &str, steps: &[Option<String>]) -> Result<(), String> {
        let path = self.decks[deck].as_ref().map(|d| d.path.clone()).ok_or("pas de set sur ce deck")?;
        let src = std::fs::read_to_string(&path).map_err(|e| format!("{} : {e}", path.display()))?;
        let row = crate::steps::rows(&src).into_iter().find(|r| r.name == track).ok_or_else(|| format!("piste « {track} » introuvable dans le fichier"))?;
        if crate::steps::to_steps(&row.pattern).is_none() {
            return Err(format!("le motif de « {track} » est avancé : modifie-le dans ✎ CODE"));
        }
        let new = crate::steps::replace(&src, &row, &crate::steps::from_steps(steps));
        // Un clic ne casse pas un set qui se lit (un set déjà en erreur, lui, reste modifiable).
        if let Err(e) = self.check_set_src(deck, &new)
            && self.check_set_src(deck, &src).is_ok()
        {
            return Err(format!("séquenceur : rien n'est écrit, le set ne se lirait plus ({})", e.msg));
        }
        self.save_set_src(deck, &new)
    }

    /// Ajoute un morceau à une liste de Platine (créée au besoin).
    pub fn crate_add(&mut self, name: &str, path: &Path) {
        let name = self.find_crate(name).map(|c| c.name.clone()).unwrap_or_else(|| name.to_string());
        let i = match self.crates.iter().position(|c| c.name == name) {
            Some(i) => i,
            None => {
                self.crates.insert(0, crate::library::Crate::new(&name));
                0
            }
        };
        let c = &mut self.crates[i];
        let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if c.paths.iter().any(|p| p == path) {
            say(format!("  « {title} » est déjà dans « {name} »"));
            return;
        }
        c.paths.push(path.to_path_buf());
        match c.save() {
            Ok(()) => say(format!("  + « {title} » → liste « {name} » ({} morceaux)", c.paths.len())),
            Err(e) => {
                c.paths.pop();
                say(format!("  ✗ {e}"));
            }
        }
        self.crate_cur = name;
    }

    pub fn crate_remove(&mut self, name: &str, path: &Path) {
        let Some(i) = self.find_crate(name).and_then(|c| self.crates.iter().position(|x| x.name == c.name)) else {
            say(format!("  liste « {name} » introuvable (`list` les montre)"));
            return;
        };
        let c = &mut self.crates[i];
        let Some(k) = c.paths.iter().position(|p| p == path) else { return };
        let old = c.paths.remove(k);
        match c.save() {
            Ok(()) => say(format!("  − « {} » retiré de « {} »", old.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default(), c.name)),
            Err(e) => {
                c.paths.insert(k, old);
                say(format!("  ✗ {e}"));
            }
        }
    }

    /// `list` : les listes ; `list nom` : son contenu, numéroté pour `load b 3`.
    pub fn show_crates(&mut self, name: Option<&str>, shared: &Shared) {
        match name {
            None if self.crates.is_empty() => say("  aucune liste : `list add soiree b` met le morceau du deck B dans la liste « soiree »"),
            None => {
                let v: Vec<String> = self.crates.iter().map(|c| format!("{} ({}{})", c.name, c.paths.len(), if c.foreign { ", importée" } else { "" })).collect();
                say(format!("  listes : {}   — `list nom` pour la voir, `@nom` dans la bibliothèque (Tab)", v.join(" · ")));
                if !self.smart.is_empty() {
                    say(format!("  listes intelligentes : {}", self.smart.iter().map(|s| format!("{} ({})", s.name, s.query)).collect::<Vec<_>>().join(" · ")));
                }
            }
            Some(n) => match self.find_crate(n).map(|c| c.name.clone()) {
                Some(name) => {
                    self.crate_cur = name.clone();
                    self.list_hits(&format!("@{name}"), crate::library::Sort::Name, shared, &format!("  liste « {name} » :"));
                }
                None => match self.find_smart(n).cloned() {
                    Some(s) => self.list_hits(&format!("@{}", s.name), crate::library::Sort::Name, shared, &format!("  liste intelligente « {} » ({}) :", s.name, s.query)),
                    None => say(format!("  liste « {n} » introuvable (`list` les montre)")),
                },
            },
        }
    }

    /// Met à jour l'entrée de la bibliothèque d'un morceau qu'on vient d'analyser.
    pub(crate) fn library_update(&mut self, path: &Path, meta: &media::Meta) {
        if let Some(e) = self.library.iter_mut().find(|e| e.path == path) {
            e.meta = Some(meta.clone());
        }
    }

    /// Branche l'entrée audio sur un deck.
    pub fn load_input(&mut self, deck: usize) {
        if !self.has_input {
            say("  pas d'entrée audio : relance avec --input <entrée> (voir `platine devices`)");
            return;
        }
        if self.decks[deck].take().is_some() {
            self.rebuild();
        }
        self.media[deck] = None;
        self.forget_deck(deck);
        self.input_deck = Some(deck);
        let _ = self.tx.send(Cmd::InputDeck(Some(deck)));
        say(format!("  {} : entrée audio (volume, EQ, filtre, casque et crossfader comme un deck)", deck_letter(deck)));
    }

    /// Au lancement avec `--input` : si le crossfader coupe le côté de l'entrée, il passe au milieu
    /// pour qu'on l'entende tout de suite (avec le set). Renvoie vrai s'il a bougé.
    pub fn center_for_input(&mut self, deck: usize) -> bool {
        let muted = match self.strips[deck].assign {
            SIDE_A => self.xf > 0.95,
            SIDE_B => self.xf < 0.05,
            _ => false,
        };
        if muted {
            self.set_xf(0.5, 0.0);
            say(format!("  crossfader au milieu : on entend le set et l'entrée ({}) — `xf a` / `xf b` pour n'en garder qu'un", deck_letter(deck)));
        }
        muted
    }

    pub fn eject(&mut self, deck: usize) {
        if !self.occupied(deck) {
            say(format!("  le deck {} est déjà vide", deck_letter(deck)));
            return;
        }
        self.decks[deck] = None;
        self.media[deck] = None;
        if self.input_deck == Some(deck) {
            self.input_deck = None;
        }
        let _ = self.tx.send(Cmd::Eject(deck));
        self.track_locks[deck].clear();
        self.forget_deck(deck);
        self.rebuild();
        if self.last_deck == deck {
            self.last_deck = (0..DECKS).find(|&d| self.decks[d].is_some()).unwrap_or(0);
        }
        say(format!("  deck {} éjecté", deck_letter(deck)));
    }

    // ─── Console : une tranche par deck ─────────────────────────────────────

    pub fn set_vol(&mut self, d: usize, v: f32) {
        self.strips[d].vol = v.clamp(0.0, 1.0);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Vol(self.strips[d].vol) });
    }

    pub fn set_deck_eq(&mut self, d: usize, band: usize, g: f32) {
        self.strips[d].eq[band] = g.clamp(0.0, 1.5);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Eq(band, self.strips[d].eq[band]) });
    }

    pub fn toggle_deck_kill(&mut self, d: usize, band: usize) {
        let g = if self.strips[d].eq[band] < 0.01 { 1.0 } else { 0.0 };
        self.set_deck_eq(d, band, g);
    }

    pub fn set_deck_filter(&mut self, d: usize, x: f32) {
        self.strips[d].filter = x.clamp(-1.0, 1.0);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Filter(self.strips[d].filter) });
    }

    pub fn set_assign(&mut self, d: usize, side: u8) {
        self.strips[d].assign = side;
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Assign(side) });
    }

    // ─── Morceaux : transport ───────────────────────────────────────────────

    /// Le morceau du deck, s'il est prêt.
    pub(crate) fn track(&self, d: usize) -> Option<&TrackDeck> {
        match self.media[d].as_ref() {
            Some(m) if !m.loading => Some(m),
            Some(_) => {
                say(format!("  {} : chargement en cours…", deck_letter(d)));
                None
            }
            None => {
                say(format!("  pas de morceau sur le deck {} (load {} morceau.mp3)", deck_letter(d), deck_letter(d).to_ascii_lowercase()));
                None
            }
        }
    }

    pub(crate) fn deck_cmd(&self, d: usize, op: DeckOp) {
        let _ = self.tx.send(Cmd::Deck { deck: d, op });
    }

    pub fn play_deck(&mut self, d: usize, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let v = shared.deck(d);
        self.deck_cmd(d, DeckOp::Toggle);
        if !v.playing && !v.waiting && v.sync && (0..DECKS).any(|k| k != d && (self.decks[k].is_some() || shared.deck(k).playing)) {
            say(format!("  {} : part sur le bon temps du maître (sync)", deck_letter(d)));
        }
    }

    /// Bouton CUE : à l'arrêt, pose le point de cue (calé sur la grille) ; en lecture, y revient et s'arrête.
    pub fn cue_point(&mut self, d: usize, shared: &Shared) {
        let v = shared.deck(d);
        let Some(m) = self.track(d) else { return };
        if v.playing || v.waiting {
            let secs = m.meta.cue;
            self.deck_cmd(d, DeckOp::Cue { secs, play: false });
        } else {
            let secs = if self.quantize { m.meta.snap(v.secs) } else { v.secs };
            let path = m.path.clone();
            if let Some(m) = self.media[d].as_mut() {
                m.meta.cue = secs;
                media::save_meta(&path, &m.meta);
            }
            self.deck_cmd(d, DeckOp::Cue { secs, play: false });
            say(format!("  {} : point de cue à {}", deck_letter(d), clock(secs)));
        }
    }

    /// Hot cue N : la pose s'il est libre (sur la grille), sinon y saute.
    pub fn hot(&mut self, d: usize, n: usize, shared: &Shared) {
        let v = shared.deck(d);
        let Some(m) = self.track(d) else { return };
        let i = n.clamp(1, 8) - 1;
        match m.meta.hot[i].or(self.auto_cues[d][i].map(|c| c.0)) {
            Some(secs) => self.deck_cmd(d, DeckOp::Cue { secs, play: true }),
            None => {
                let secs = if self.quantize { m.meta.snap(v.secs) } else { v.secs };
                let path = m.path.clone();
                if let Some(m) = self.media[d].as_mut() {
                    m.meta.hot[i] = Some(secs);
                    media::save_meta(&path, &m.meta);
                }
                say(format!("  {} : hot cue {n} posé à {}", deck_letter(d), clock(secs)));
            }
        }
    }

    /// Cues automatiques : un par début de section, sur les emplacements que l'utilisateur n'a pas pris.
    /// Rien n'est écrit dans le cache du morceau. Renvoie le nombre de cues posés.
    pub fn place_auto_cues(&mut self, d: usize) -> usize {
        self.auto_cues[d] = [None; 8];
        let Some(m) = self.track(d) else { return 0 };
        let Some(s) = m.parts.clone() else { return 0 };
        let free: Vec<usize> = (0..8).filter(|&i| m.meta.hot[i].is_none()).collect();
        let cues = s.cues(&m.meta);
        let n = free.len().min(cues.len());
        for (&i, cue) in free.iter().zip(cues) {
            self.auto_cues[d][i] = Some(cue);
        }
        n
    }

    /// `cues D` : les 8 emplacements, les tiens (★) et les automatiques (nom de la section).
    pub fn cues_line(&self, d: usize) -> String {
        let Some(m) = self.track(d) else { return "pas de morceau".into() };
        let all: Vec<String> = (0..8)
            .filter_map(|i| match (m.meta.hot[i], self.auto_cues[d][i]) {
                (Some(secs), _) => Some(format!("{} ★ {}", i + 1, clock(secs))),
                (None, Some((secs, part))) => Some(format!("{} {} {}", i + 1, part.label(), clock(secs))),
                _ => None,
            })
            .collect();
        if all.is_empty() { "aucun cue".into() } else { all.join(" · ") }
    }

    pub fn hot_delete(&mut self, d: usize, n: usize) {
        self.auto_cues[d][n.clamp(1, 8) - 1] = None;
        if let Some(m) = self.media[d].as_mut() {
            m.meta.hot[n.clamp(1, 8) - 1] = None;
            media::save_meta(&m.path, &m.meta);
            say(format!("  {} : hot cue {n} effacé", deck_letter(d)));
        }
    }

    /// Boucle de N temps (même bouton : sortie de boucle).
    pub fn toggle_loop(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let on = !shared.deck(d).looping;
        self.deck_cmd(d, DeckOp::Loop(if on { beats as f64 } else { 0.0 }));
    }

    pub fn toggle_sync(&mut self, d: usize, on: Option<bool>, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let on = on.unwrap_or(!shared.deck(d).sync);
        self.deck_cmd(d, DeckOp::Sync(on));
        say(format!("  {} : sync {}", deck_letter(d), if on { "active (tempo et phase du maître)" } else { "coupée (joue au pitch)" }));
    }

    /// Saut de N temps (négatif = en arrière), sans perdre la phase.
    /// En boucle, c'est la boucle qui se déplace (comme sur les logiciels de DJ).
    pub fn jump(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() {
            let op = if shared.deck(d).looping { DeckOp::LoopMove(beats as f64) } else { DeckOp::Jump(beats as f64) };
            self.deck_cmd(d, op);
        }
    }

    /// `struct D` : intro, breaks, drops, outro, et où en est la lecture.
    pub fn show_structure(&self, d: usize, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let Some(s) = &m.parts else {
            say(format!("  {} : structure pas encore calculée", deck_letter(d)));
            return;
        };
        let now = crate::structure::bar_at(&m.meta, shared.deck(d).secs);
        let here = s.at(now).map(|(x, left)| format!(" — ici : {} (encore {} mes.)", x.part.label(), left.ceil())).unwrap_or_default();
        say(format!("  {} : {}{here}", deck_letter(d), s.summary()));
    }

    /// `jump D drop` : saute au début de la prochaine section de ce type, à la même place dans la mesure.
    pub fn jump_to(&mut self, d: usize, what: &str, shared: &Shared) {
        use crate::structure::Part;
        let Some(m) = self.track(d) else { return };
        let Some(s) = m.parts.clone() else {
            say(format!("  {} : structure pas encore calculée", deck_letter(d)));
            return;
        };
        let now = crate::structure::bar_at(&m.meta, shared.deck(d).secs);
        let want: &[Part] = match what {
            "break" => &[Part::Break],
            "outro" => &[Part::Outro],
            // Un morceau sans break n'a pas de « drop » : le corps en tient lieu.
            _ => &[Part::Drop, Part::Main],
        };
        match s.sections.iter().find(|x| want.contains(&x.part) && x.bar as f64 > now.floor()) {
            Some(x) => {
                let beats = (x.bar as f64 - now.floor()) * 4.0;
                say(format!("  {} : → {} (mesure {}, {} mesures plus loin)", deck_letter(d), x.part.label(), x.bar + 1, x.bar as f64 - now.floor()));
                self.jump(d, beats as f32, shared);
            }
            None => say(format!("  {} : pas de {what} plus loin ({})", deck_letter(d), s.summary())),
        }
    }

    /// Boucle active ÷2 (k = 0.5) ou ×2 (k = 2) ; sans boucle, en pose une de `loop_size`.
    pub fn scale_loop(&mut self, d: usize, k: f32, shared: &Shared) {
        if self.track(d).is_none() {
            return;
        }
        let v = shared.deck(d);
        if v.looping {
            self.deck_cmd(d, DeckOp::LoopScale(k as f64));
            let beats = (v.loop_beats * k).clamp(1.0 / 32.0, 64.0);
            say(format!("  {} : boucle {}", deck_letter(d), beats_label(beats)));
        } else {
            // Pas de boucle : on règle la taille de la prochaine.
            self.loop_size = (self.loop_size * k).clamp(1.0 / 32.0, 64.0);
            say(format!("  taille de boucle : {} (Alt+L / loop D pour la poser)", beats_label(self.loop_size)));
        }
    }

    /// Écho du deck : `level` 0 = coupé (la traîne finit seule), sinon niveau envoyé (0 … 1).
    pub fn set_echo(&mut self, d: usize, level: f32) {
        self.echo[d] = level.clamp(0.0, 1.0);
        self.send_echo(d);
        say(if self.echo[d] > 0.0 {
            format!("  {} : écho {} ({:.0}%) — `echo {} off` pour le couper", deck_letter(d), beats_label(self.echo_beats[d]), self.echo[d] * 100.0, deck_letter(d).to_ascii_lowercase())
        } else {
            format!("  {} : écho coupé", deck_letter(d))
        });
    }

    pub fn toggle_echo(&mut self, d: usize) {
        self.set_echo(d, if self.echo[d] > 0.0 { 0.0 } else { 0.6 });
    }

    pub fn set_echo_time(&mut self, d: usize, beats: f32) {
        self.echo_beats[d] = beats.clamp(0.125, 2.0);
        self.send_echo(d);
        say(format!("  {} : écho tous les {}", deck_letter(d), beats_label(self.echo_beats[d])));
    }

    pub(crate) fn send_echo(&self, d: usize) {
        self.deck_cmd(d, DeckOp::Echo { send: self.echo[d], fb: 0.45, beats: self.echo_beats[d] });
    }

    /// Echo out : écho à fond, le morceau s'arrête sur le temps suivant, la traîne s'éteint seule.
    pub fn echo_out(&mut self, d: usize, shared: &Shared) {
        if self.track(d).is_none() || !shared.deck(d).playing {
            say(format!("  {} : rien ne joue (echo out arrête un morceau en lecture)", deck_letter(d)));
            return;
        }
        self.echo[d] = 0.0;
        self.deck_cmd(d, DeckOp::EchoOut);
        say(format!("  {} : echo out", deck_letter(d)));
    }

    /// Freinage vinyle sur N temps (le morceau s'arrête).
    pub fn brake(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() && shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Brake(beats));
            say(format!("  {} : freinage ({})", deck_letter(d), beats_label(beats)));
        }
    }

    /// Mode slip : après une boucle ou un roll, le morceau repart où il en serait.
    pub fn set_slip(&mut self, d: usize, on: Option<bool>) {
        let on = on.unwrap_or(!self.slip[d]);
        self.slip[d] = on;
        self.deck_cmd(d, DeckOp::Slip(on));
        say(format!(
            "  {} : slip {}",
            deck_letter(d),
            if on { "actif (en sortant d'une boucle, le morceau reprend où il en serait)" } else { "coupé" }
        ));
    }

    /// Roll de `beats` temps (0 = relâché) : boucle courte, puis retour où le morceau en serait.
    pub fn roll(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_none() || (beats > 0.0 && !shared.deck(d).playing) {
            return;
        }
        self.deck_cmd(d, DeckOp::Roll(beats as f64));
    }

    /// Beat repeat : les `beats` derniers temps déjà joués, rejoués tant qu'on tient (0 = relâché,
    /// retour là où le morceau en serait).
    pub fn repeat(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_none() || (beats > 0.0 && !shared.deck(d).playing) {
            return;
        }
        self.deck_cmd(d, DeckOp::Repeat(beats as f64));
    }

    /// Freeze : le son du deck se fige (nuage de grains) ; la lecture continue dessous.
    /// `None` bascule.
    pub fn freeze(&mut self, d: usize, on: Option<bool>, shared: &Shared) {
        if self.track(d).is_none() {
            say(format!("  {} : pas de morceau à figer", deck_letter(d)));
            return;
        }
        let on = on.unwrap_or(!shared.deck(d).frozen);
        self.deck_cmd(d, DeckOp::Freeze(on));
    }

    /// Reverse tenu (censor) : le morceau est lu à l'envers tant qu'on tient ; au relâchement,
    /// il reprend là où il en serait sans le geste. `None` bascule.
    pub fn reverse(&mut self, d: usize, on: Option<bool>, shared: &Shared) {
        if self.track(d).is_none() {
            say(format!("  {} : pas de morceau à retourner", deck_letter(d)));
            return;
        }
        let v = shared.deck(d);
        let on = on.unwrap_or(!v.reversed);
        if on && !v.playing {
            return;
        }
        self.deck_cmd(d, DeckOp::Reverse(on));
    }

    /// Stutter : des rolls de plus en plus courts (½, ¼, ⅛, 1/16 de temps), chacun sur un quart de
    /// `beats`, à partir du prochain temps du maître ; puis le morceau reprend où il en serait.
    pub fn stutter(&mut self, d: usize, beats: f64, shared: &Shared) {
        if self.track(d).is_none() || !shared.deck(d).playing {
            say(format!("  {} : stutter sur un morceau qui joue seulement", deck_letter(d)));
            return;
        }
        let start = (shared.pos_now() * 4.0).floor() + 1.0;
        for (k, r) in STUTTER.into_iter().enumerate() {
            self.timed(start + k as f64 * beats / 4.0, Timed::Deck(d, DeckOp::Roll(r)));
        }
        self.timed(start + beats, Timed::Deck(d, DeckOp::Roll(0.0)));
        say(format!("  {} : stutter sur {} au prochain temps", deck_letter(d), beats_label(beats as f32)));
    }
}

/// Les rolls successifs d'un stutter, en temps.
pub(crate) const STUTTER: [f64; 4] = [0.5, 0.25, 0.125, 0.0625];
