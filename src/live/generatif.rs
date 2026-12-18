//! Variations, morphing, montée codée, style appris.

use super::*;

/// Variations génératives d'un set (`varie c`) : toutes les `every` mesures, une nouvelle
/// variation du code du fichier (jamais écrite dedans).
pub struct Varie {
    /// Le code du fichier, d'où part chaque variation.
    pub base: String,
    pub audace: f32,
    pub every: u32,
    /// Temps du maître où entre la prochaine variation.
    pub(crate) next: f64,
    pub(crate) n: u64,
    /// La variation qui joue, et ce qu'elle a changé.
    pub playing: String,
    pub last: Vec<String>,
}

/// Morphing en cours (`morph c d 8`) : le set du deck glisse vers un autre, mesure par mesure.
pub struct Morph {
    pub deck: usize,
    pub(crate) from: String,
    pub(crate) to: String,
    pub bars: u32,
    /// Temps du maître de la première mesure, et la prochaine étape (1 … bars).
    pub(crate) start: f64,
    pub(crate) step: u32,
    pub label: String,
}

/// Montée en cours (`montee`) : le deck de son code (éjecté après le drop) et sa tranche d'avant.
pub struct Montee {
    pub deck: usize,
    pub drop: f64,
    pub(crate) keep: (f32, u8),
}

/// Le style par défaut : rien d'appris tant qu'on n'a pas lancé `style apprends`.
pub(crate) fn style_at_start() -> Option<crate::style::Profile> {
    if cfg!(test) { None } else { crate::style::Profile::load(&crate::style::Profile::file()) }
}

impl Control {
    // ─── Séquenceur : sur le set, ou sur une copie dans un autre deck ───────

    /// La copie de travail du set du deck `deck` : faite au premier besoin à côté de l'original
    /// (`… (copie).dj`) et chargée sur un deck libre, en face sur le crossfader (ou muette si
    /// l'original n'est sur aucun côté) ; c'est elle que le séquenceur modifie ensuite.
    pub fn fork_deck(&mut self, deck: usize) -> Result<usize, String> {
        if let Some((k, p)) = &self.forks[deck]
            && self.decks[*k].as_ref().is_some_and(|f| f.path == *p)
        {
            return Ok(*k);
        }
        let f = self.decks[deck].as_ref().ok_or("pas de set sur ce deck")?;
        let src = std::fs::read_to_string(&f.path).map_err(|e| format!("{} : {e}", f.path.display()))?;
        let dir = f.path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.sets_dir());
        let stem = f.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "set".into());
        let k = (0..DECKS)
            .find(|&k| k != deck && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k))
            .ok_or("nouveau set : aucun deck libre (éjecte-en un, ou modifie le set qui joue)")?;
        let file = (1..1000)
            .map(|n| dir.join(if n == 1 { format!("{stem} (copie).dj") } else { format!("{stem} (copie {n}).dj") }))
            .find(|p| !p.exists())
            .ok_or("nouveau set : trop de copies")?;
        std::fs::write(&file, &src).map_err(|e| format!("{} : {e}", file.display()))?;
        let (assign, vol) = match self.strips[deck].assign {
            SIDE_A => (SIDE_B, 1.0),
            SIDE_B => (SIDE_A, 1.0),
            _ => (THRU, 0.0),
        };
        let keep = (self.strips[k].vol, self.strips[k].assign);
        self.set_assign(k, assign);
        self.set_vol(k, vol);
        if let Err(e) = self.load(k, &file) {
            self.set_vol(k, keep.0);
            self.set_assign(k, keep.1);
            return Err(e);
        }
        let path = self.decks[k].as_ref().map(|f| f.path.clone()).unwrap_or(file.clone());
        self.forks[deck] = Some((k, path));
        let name = file.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let how = if vol > 0.0 { "de l'autre côté du crossfader : amène-le quand il est prêt".to_string() } else { "volume à 0 : monte son fader quand il est prêt".to_string() };
        say(format!("  séquenceur : nouveau set « {name} » sur {} — {how}", deck_letter(k)));
        Ok(k)
    }

    /// Le séquenceur pose une piste : sur le set du deck (`fork` faux) ou sur sa copie de travail.
    pub fn steps_edit(&mut self, deck: usize, fork: bool, track: &str, steps: &[Option<String>]) -> Result<usize, String> {
        let target = if fork { self.fork_deck(deck)? } else { deck };
        self.write_steps(target, track, steps)?;
        Ok(target)
    }

    // ─── Montée codée avant un drop ─────────────────────────────────────────

    /// `montee [a] [4]` : une montée codée de `bars` mesures (caisse claire qui se resserre,
    /// riser, un temps de silence) qui finit pile sur le prochain drop du morceau de `deck` (ou
    /// de celui qui s'entend) ; sans drop repéré, elle part à la prochaine mesure. Le morceau
    /// passe peu à peu au passe-haut et se tait le dernier temps ; au drop, tout revient.
    pub fn montee(&mut self, deck: Option<usize>, bars: u32, shared: &Shared) -> bool {
        let bars = bars.clamp(2, 16);
        if !shared.running.load(Ordering::Relaxed) {
            say("  montée : le maître ne tourne pas (play)");
            return false;
        }
        if self.montee.is_some() {
            say("  montée : il y en a déjà une en cours");
            return false;
        }
        let now = shared.pos_now() * 4.0;
        let under = deck.or_else(|| self.mix_target(shared).map(|(d, _)| d)).filter(|&d| self.media[d].as_ref().is_some_and(|m| !m.loading) && shared.deck(d).playing);
        let mut drop = None;
        let mut name = "maître".to_string();
        if let Some(d) = under
            && let Some(m) = self.media[d].as_ref()
        {
            name = m.name.clone();
            let here = m.meta.beat_at(shared.deck(d).secs);
            if let Some(s) = m.parts.as_ref() {
                drop = s
                    .sections
                    .iter()
                    .filter(|x| x.part == crate::structure::Part::Drop)
                    .map(|x| ((now + x.bar as f64 * 4.0 - here) / 4.0).round() * 4.0)
                    .find(|b| *b - now >= bars as f64 * 4.0 + 1.0);
            }
        }
        let drop = match drop {
            Some(b) => b,
            None => {
                if under.is_some() {
                    say("  montée : pas de drop repéré plus loin dans le morceau — elle part à la prochaine mesure");
                }
                ((now + 1.0) / 4.0).ceil() * 4.0 + bars as f64 * 4.0
            }
        };
        let start = drop - bars as f64 * 4.0;
        let Some(c) = (0..DECKS).find(|&k| Some(k) != under && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k)) else {
            say("  montée : il faut un deck libre pour son code (`eject c`)");
            return false;
        };
        let bpm = shared.bpm() as f64;
        let src = crate::montee::build_dj(bars, (start / 4.0).round() as i64, bpm, &name);
        let dir = self.sets_dir();
        let short: String = crate::remix::file_safe(&name).chars().take(30).collect::<String>().trim().to_string();
        let file = dir.join(format!("montée — {short}.dj"));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ montée : {} : {e}", file.display()));
            return false;
        }
        let keep = (self.strips[c].vol, self.strips[c].assign);
        self.set_vol(c, 0.0);
        self.set_assign(c, THRU);
        if let Err(e) = self.load(c, &file) {
            self.set_vol(c, keep.0);
            self.set_assign(c, keep.1);
            say(format!("  ✗ montée : {e}"));
            return false;
        }
        // Le code s'entend de la première mesure de la montée jusqu'à la fin de celle du drop.
        self.timed(start, Timed::Deck(c, DeckOp::Vol(0.8)));
        self.timed(drop + 3.9, Timed::Deck(c, DeckOp::Vol(0.0)));
        if let Some(d) = under {
            let (f0, v0) = (self.strips[d].filter, self.strips[d].vol);
            let n = bars * 4;
            for k in 1..=n {
                let x = f0 + (0.5f32.max(f0) - f0) * k as f32 / n as f32;
                self.timed(start + k as f64 - 1.0, Timed::Deck(d, DeckOp::Filter(x)));
            }
            self.timed(drop - 1.0, Timed::Deck(d, DeckOp::Vol(0.0)));
            self.timed(drop, Timed::Deck(d, DeckOp::Filter(f0)));
            self.timed(drop, Timed::Deck(d, DeckOp::Vol(v0)));
        }
        self.montee = Some(Montee { deck: c, drop, keep });
        let wait = (start - now) * 60.0 / bpm.max(1.0);
        let on = under.map(|d| format!(" sur {}", deck_letter(d))).unwrap_or_default();
        say(format!("  ▲ montée de {bars} mesures{on} : départ dans {}, drop dans {} (code sur {})", clock(wait), clock((drop - now) * 60.0 / bpm.max(1.0)), deck_letter(c)));
        true
    }

    /// Annule la montée en cours (son code s'éjecte, le morceau revient tout de suite).
    pub fn montee_stop(&mut self, shared: &Shared) {
        let Some(m) = self.montee.take() else {
            say("  montée : aucune en cours");
            return;
        };
        let _ = shared;
        self.montee_end(m);
        say("  montée annulée (les gestes déjà programmés sur le morceau passent quand même : `filter`/`vol` pour reprendre la main)");
    }

    pub(crate) fn montee_end(&mut self, m: Montee) {
        if self.decks[m.deck].is_some() {
            self.eject(m.deck);
        }
        self.set_vol(m.deck, m.keep.0);
        self.set_assign(m.deck, m.keep.1);
    }

    pub(crate) fn montee_tick(&mut self, shared: &Shared) {
        let Some(m) = self.montee.as_ref() else { return };
        // Le code a été remplacé ou éjecté entre-temps : la montée n'est plus à nous.
        if self.decks[m.deck].is_none() {
            self.montee = None;
            return;
        }
        if shared.pos_now() * 4.0 >= m.drop + 3.95
            && let Some(m) = self.montee.take()
        {
            self.montee_end(m);
        }
    }

    // ─── Variations génératives ─────────────────────────────────────────────

    /// `varie c [0.3] [toutes 8]` : toutes les `every` mesures, le set du deck joue une nouvelle
    /// variation de son code (quelques coups ajoutés, enlevés, déplacés, une note qui bouge) ;
    /// le fichier ne change pas.
    pub fn varie(&mut self, d: usize, audace: f32, every: u32, shared: &Shared) {
        let Some(f) = self.decks[d].as_ref() else {
            say(format!("  varie : pas de set .dj sur {}", deck_letter(d)));
            return;
        };
        let base = f.last_src.clone();
        let mut probe = crate::varie::Rng::new(1);
        if crate::varie::mutate(&base, 1.0, &mut probe, None, &[]).1.is_empty() {
            say(format!("  varie : rien à faire varier sur {} (aucune piste à motif simple)", deck_letter(d)));
            return;
        }
        if crate::varie::mutate(&base, 1.0, &mut probe, None, &self.track_locks[d]).1.is_empty() {
            say(format!("  varie : toutes les pistes qui peuvent varier sur {} sont verrouillées (`varie {} libre`)", deck_letter(d), deck_letter(d).to_ascii_lowercase()));
            return;
        }
        if self.morph.as_ref().is_some_and(|m| m.deck == d) {
            self.morph = None;
            say("  morphing arrêté (les variations prennent la main)");
        }
        let now = shared.pos_now() * 4.0;
        let (audace, every) = (audace.clamp(0.05, 1.0), every.clamp(1, 64));
        self.varies[d] = Some(Varie { base: base.clone(), audace, every, next: ((now + 0.5) / 4.0).ceil() * 4.0, n: 0, playing: base, last: Vec::new() });
        say(format!(
            "  ✱ {} varie : audace {:.0} %, une variation toutes les {every} mesure{} — `varie {} off` pour revenir au code, `varie {} garde` pour l'écrire",
            deck_letter(d),
            audace * 100.0,
            if every > 1 { "s" } else { "" },
            deck_letter(d).to_ascii_lowercase(),
            deck_letter(d).to_ascii_lowercase()
        ));
    }

    /// `varie c off` : retour au code du fichier ; `garde` : la variation qui joue est écrite dedans.
    pub fn varie_stop(&mut self, d: usize, keep: bool) {
        let Some(v) = self.varies[d].take() else {
            say(format!("  varie : {} ne varie pas", deck_letter(d)));
            return;
        };
        if keep && v.playing != v.base {
            match self.save_set_src(d, &v.playing) {
                Ok(()) => say(format!("  ✱ {} : variation gardée (écrite dans le fichier)", deck_letter(d))),
                Err(e) => say(format!("  ✗ {e}")),
            }
        } else {
            let _ = self.apply_src(d, v.base, true);
            say(format!("  ✱ {} : retour au code du fichier, à la prochaine mesure", deck_letter(d)));
        }
    }

    pub(crate) fn varie_tick(&mut self, shared: &Shared) {
        if !shared.running.load(Ordering::Relaxed) || self.varies.iter().all(Option::is_none) {
            return;
        }
        let now = shared.pos_now() * 4.0;
        let key = self.harmony_key(shared);
        for d in 0..DECKS {
            let Some(file) = self.decks[d].as_ref().map(|f| f.last_src.clone()) else {
                self.varies[d] = None;
                continue;
            };
            let Some(v) = self.varies[d].as_mut() else { continue };
            // Le fichier a changé (éditeur, séquenceur) : on varie autour du nouveau code.
            if v.base != file {
                v.base = file;
            }
            if now < v.next - 0.5 {
                continue;
            }
            v.n += 1;
            v.next = if now > v.next { ((now + 0.5) / 4.0).ceil() * 4.0 } else { v.next } + v.every as f64 * 4.0;
            let mut rng = crate::varie::Rng::new(0x5eed ^ v.n.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (d as u64) << 56);
            let (src, what) = crate::varie::mutate(&v.base, v.audace, &mut rng, key, &self.track_locks[d]);
            if what.is_empty() {
                // Tout ce qui pouvait varier a été verrouillé en route : le code du fichier joue.
                if v.playing == v.base {
                    continue;
                }
                v.playing = src.clone();
                v.last.clear();
                if self.apply_src(d, src, true) {
                    say(format!("  ✱ {} : plus rien à faire varier (pistes verrouillées), le code du fichier joue", deck_letter(d)));
                }
                continue;
            }
            v.playing = src.clone();
            v.last = what.clone();
            let n = v.n;
            if self.apply_src(d, src, true) {
                self.passing_label(d, format!("variation {n}"));
                say(format!("  ✱ {} variation {n} : {}", deck_letter(d), what.join(" · ")));
            }
        }
    }

    // ─── Pistes verrouillées ────────────────────────────────────────────────

    /// `varie c verrou kick bass` : ces pistes ne bougent plus, ni par les variations ni par le
    /// morphing (elles restent telles qu'elles sont dans le code du deck). `varie c libre [kick]`
    /// les rend ; sans nom, toutes. Le verrou vaut pour la soirée, jusqu'à l'éjection du deck.
    pub fn track_lock(&mut self, d: usize, names: &[&str], on: bool) -> bool {
        let l = deck_letter(d);
        if !on {
            let before = self.track_locks[d].len();
            if names.is_empty() {
                self.track_locks[d].clear();
            } else {
                self.track_locks[d].retain(|n| !names.contains(&n.as_str()));
            }
            let freed = before - self.track_locks[d].len();
            if freed == 0 {
                say(format!("  {l} : aucune de ces pistes n'était verrouillée"));
                return false;
            }
            let s = if freed > 1 { "s" } else { "" };
            let rest = if self.track_locks[d].is_empty() { String::new() } else { format!(" — reste{}", self.track_locks_text(d)) };
            say(format!("  🔓 {l} : {freed} piste{s} libérée{s}{rest}"));
            return true;
        }
        let Some(f) = self.decks[d].as_ref() else {
            say(format!("  verrou : pas de set .dj sur {l}"));
            return false;
        };
        if names.is_empty() {
            say(format!("  {l}{}", if self.track_locks[d].is_empty() { format!(" : aucune piste verrouillée — `varie {} verrou kick bass`", l.to_ascii_lowercase()) } else { self.track_locks_text(d) }));
            return false;
        }
        let tracks: Vec<String> = match lang::parse(&f.last_src, f.bank.clone()) {
            Ok(set) => set.tracks.iter().map(|t| t.name.clone()).collect(),
            Err(_) => crate::steps::rows(&f.last_src).into_iter().map(|r| r.name).collect(),
        };
        for n in names {
            if !tracks.iter().any(|t| t == n) {
                let hint = lang::suggest(n, tracks.iter().map(String::as_str)).map(|s| format!(" — tu voulais « {s} » ?")).unwrap_or_default();
                say(format!("  verrou : pas de piste « {n} » sur {l}{hint} (pistes : {})", tracks.join(", ")));
                return false;
            }
        }
        for n in names {
            if !self.track_locks[d].iter().any(|t| t == n) {
                self.track_locks[d].push(n.to_string());
            }
        }
        say(format!("  🔒 {l}{} — les variations et le morphing n'y touchent plus (`varie {} libre` pour les rendre)", self.track_locks_text(d), l.to_ascii_lowercase()));
        true
    }

    fn track_locks_text(&self, d: usize) -> String {
        match self.track_locks[d].as_slice() {
            [] => " : aucune piste verrouillée".to_string(),
            v => format!(" : {} verrouillée{}", v.join(", "), if v.len() > 1 { "s" } else { "" }),
        }
    }

    // ─── Morphing entre deux sets ───────────────────────────────────────────

    /// `morph c d 8` (ou `morph c "autre.dj" 8`) : le set de C se transforme en `to` sur `bars`
    /// mesures, un pas par mesure (motifs, réglages, tempo). Le fichier de C ne change pas.
    pub fn morph_start(&mut self, d: usize, to: &str, bars: u32, shared: &Shared) {
        let Some(f) = self.decks[d].as_ref() else {
            say(format!("  morph : pas de set .dj sur {}", deck_letter(d)));
            return;
        };
        let from = self.varies[d].as_ref().map_or_else(|| f.last_src.clone(), |v| v.playing.clone());
        let (target, label) = match deck_of(to) {
            Some(k) if k != d => match self.decks[k].as_ref() {
                Some(g) => (g.last_src.clone(), format!("le set de {}", deck_letter(k))),
                None => {
                    say(format!("  morph : pas de set .dj sur {}", deck_letter(k)));
                    return;
                }
            },
            Some(_) => {
                say("  morph : vers un autre deck, ou un fichier .dj");
                return;
            }
            None => {
                let p = PathBuf::from(to.trim_matches('"'));
                let p = if p.is_absolute() || p.exists() { p } else { self.sets_dir().join(&p) };
                let p = if p.extension().is_none() { p.with_extension("dj") } else { p };
                match std::fs::read_to_string(&p) {
                    Ok(s) => (s, format!("« {} »", p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())),
                    Err(e) => {
                        say(format!("  morph : {} : {e}", p.display()));
                        return;
                    }
                }
            }
        };
        let bank = f.bank.clone();
        if let Err(e) = lang::parse(&target, bank) {
            say(format!("  morph : le set d'arrivée ne se lit pas : {e}"));
            return;
        }
        if self.varies[d].take().is_some() {
            say(format!("  variations de {} arrêtées (le morphing prend la main)", deck_letter(d)));
        }
        let bars = bars.clamp(1, 64);
        let now = shared.pos_now() * 4.0;
        let start = ((now + 0.5) / 4.0).ceil() * 4.0;
        say(format!("  ⇝ {} se transforme en {label} sur {bars} mesure{} — `morph off` pour revenir", deck_letter(d), if bars > 1 { "s" } else { "" }));
        self.morph = Some(Morph { deck: d, from, to: target, bars, start, step: 1, label });
    }

    pub fn morph_stop(&mut self) {
        let Some(m) = self.morph.take() else {
            say("  morph : aucun en cours");
            return;
        };
        let src = self.decks[m.deck].as_ref().map(|f| f.last_src.clone()).unwrap_or(m.from);
        let _ = self.apply_src(m.deck, src, true);
        say(format!("  ⇝ morphing arrêté : {} revient à son code, à la prochaine mesure", deck_letter(m.deck)));
    }

    pub(crate) fn morph_tick(&mut self, shared: &Shared) {
        let Some(m) = self.morph.as_mut() else { return };
        if self.decks[m.deck].is_none() {
            self.morph = None;
            return;
        }
        let now = shared.pos_now() * 4.0;
        let at = m.start + (m.step as f64 - 1.0) * 4.0;
        if !shared.running.load(Ordering::Relaxed) || now < at - 0.5 {
            return;
        }
        let x = m.step as f32 / m.bars as f32;
        let src = crate::varie::morph(&m.from, &m.to, x, 0x6d6f_7270 ^ m.start.to_bits(), &self.track_locks[m.deck]);
        let (d, step, bars, done) = (m.deck, m.step, m.bars, m.step >= m.bars);
        let label = m.label.clone();
        m.step += 1;
        if done {
            self.morph = None;
        }
        if self.apply_src(d, src, true) {
            self.passing_label(d, if done { format!("{label} (morphing fini)") } else { format!("morphing vers {label} · {:.0} %", x * 100.0) });
            if done {
                let kept = &self.track_locks[d];
                let kept = if kept.is_empty() { String::new() } else { format!(", sauf {} (verrouillée{})", kept.join(", "), if kept.len() > 1 { "s" } else { "" }) };
                say(format!("  ⇝ {} joue {label}{kept} (morphing fini ; le fichier de {} n'a pas changé : `reload` pour y revenir)", deck_letter(d), deck_letter(d)));
            } else if step % 2 == 0 || bars <= 4 {
                say(format!("  ⇝ {} : {:.0} %", deck_letter(d), x * 100.0));
            }
        }
    }

    // ─── Le style du DJ ─────────────────────────────────────────────────────

    /// `style apprends [dossier]` : relit les scripts de soirée (`.mix`) et apprend tes transitions.
    pub fn style_learn(&mut self, dir: Option<&str>) {
        let dir = dir.map(PathBuf::from).unwrap_or_else(rec_dir);
        let files = crate::style::scripts_in(&dir);
        if files.is_empty() {
            say(format!("  style : aucun script de soirée (.mix) dans {} — `script on` pendant un mix pour en écrire", dir.display()));
            return;
        }
        let texts: Vec<String> = files.iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect();
        let p = crate::style::Profile::learn(&texts);
        if p.kinds.is_empty() {
            say(format!("  style : {} script(s) lus, mais aucune transition retrouvée", texts.len()));
            return;
        }
        if let Err(e) = p.save(&crate::style::Profile::file()) {
            say(format!("  ! style : {e}"));
        }
        self.style = Some(p);
        self.style_show();
    }

    pub fn style_show(&self) {
        let Some(p) = self.style.as_ref() else {
            say("  style : rien d'appris (`style apprends` relit tes scripts de soirée)");
            return;
        };
        let total = p.total().max(1);
        let list: Vec<String> = p.kinds.iter().map(|(k, n, b)| format!("{k} {} % ({} mes.)", n * 100 / total, b)).collect();
        say(format!("  style ({} transitions, {} soirée(s), {}) : {}", p.total(), p.scripts, if p.on { "le pilote et AUTO s'en servent" } else { "coupé" }, list.join(" · ")));
    }

    pub fn style_set(&mut self, on: bool) {
        let Some(p) = self.style.as_mut() else {
            say("  style : rien d'appris (`style apprends`)");
            return;
        };
        p.on = on;
        if let Err(e) = p.save(&crate::style::Profile::file()) {
            say(format!("  ! style : {e}"));
        }
        say(format!("  style {}", if on { "en marche : le pilote et AUTO choisissent comme toi" } else { "coupé" }));
    }

    /// Une transition comme tu les fais (si le style est appris et en marche) : genre, mesures, part (%).
    pub(crate) fn style_pick(&self, shared: &Shared, from: usize, to: usize) -> Option<(&'static str, f32, u32)> {
        let p = self.style.as_ref().filter(|p| p.on)?;
        let stems = shared.deck(from).stems.is_some() && shared.deck(to).stems.is_some();
        let (k, b, pct) = p.pick(self.style_n.get(), |k| !matches!(k, "pont" | "auto" | "drop") && (k != "stems" || stems))?;
        let k = TRANSITIONS.iter().copied().find(|x| *x == k)?;
        self.style_n.set(self.style_n.get() + 1);
        Some((k, b, pct))
    }
}
