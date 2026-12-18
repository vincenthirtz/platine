//! Boucles, gain, tonalité, grille, apprentissage du contrôleur, mutes, MIDI, EQ, tap.

use super::*;

impl Control {
    /// Décale la boucle active de N temps.
    pub fn move_loop(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() {
            if shared.deck(d).looping {
                self.deck_cmd(d, DeckOp::LoopMove(beats as f64));
            } else {
                say(format!("  {} : pas de boucle à déplacer", deck_letter(d)));
            }
        }
    }

    /// Gain (linéaire) d'un morceau sur le deck `d` : automatique + réglage du DJ.
    pub fn gain_for(&self, meta: &media::Meta, d: usize) -> f32 {
        let auto = if self.autogain { meta.gain_db.unwrap_or(0.0) } else { 0.0 };
        10f32.powf((auto + self.trim[d]) / 20.0)
    }

    /// Renvoie au moteur le gain du morceau du deck `d`.
    pub(crate) fn apply_gain(&self, d: usize) {
        if let Some(m) = self.media[d].as_ref().filter(|m| !m.loading) {
            self.deck_cmd(d, DeckOp::Gain(self.gain_for(&m.meta, d)));
        }
    }

    /// `gain D +2` : réglage du DJ, en dB (-12 … +12).
    pub fn set_trim(&mut self, d: usize, db: f32) {
        self.trim[d] = db.clamp(-12.0, 12.0);
        self.apply_gain(d);
        let auto = self.media[d].as_ref().and_then(|m| m.meta.gain_db).filter(|_| self.autogain);
        say(format!(
            "  {} : gain {:+.1} dB{}",
            deck_letter(d),
            self.trim[d],
            auto.map(|a| format!(" (+ automatique {a:+.1} dB)")).unwrap_or_default()
        ));
    }

    pub fn set_autogain(&mut self, on: bool) {
        self.autogain = on;
        for d in 0..DECKS {
            self.apply_gain(d);
        }
        say(if on { "  gain automatique actif : les morceaux sont ramenés au même niveau sonore" } else { "  gain automatique coupé : les morceaux jouent à leur niveau d'origine" });
    }

    /// Keylock : le pitch (ou la sync) change le tempo sans changer la hauteur.
    /// La tonalité qu'on entend sur le deck : celle du morceau, transposée.
    pub fn deck_key(&self, d: usize) -> Option<crate::key::Key> {
        self.media[d].as_ref()?.meta.tonality().map(|k| k.transpose(self.semis[d]))
    }

    /// `key b +1` : transpose le deck (sans changer son tempo).
    pub fn transpose(&mut self, d: usize, semis: i32) {
        let Some(m) = self.track(d) else { return };
        let semis = semis.clamp(-6, 6);
        let orig = m.meta.tonality();
        self.semis[d] = semis;
        self.deck_cmd(d, DeckOp::Transpose(semis));
        let key = orig.map(|k| format!(" : {} → {} ({})", k.camelot(), k.transpose(semis).camelot(), k.transpose(semis).name())).unwrap_or_default();
        say(format!("  {} : {}{key}", deck_letter(d), if semis == 0 { "tonalité d'origine".to_string() } else { format!("transposé de {semis:+} demi-ton(s)") }));
    }

    /// `key b match` (Alt+T) : la transposition (−2 … +2) qui accorde le deck au morceau qui joue.
    /// Encore une fois (déjà transposé) : retour à la tonalité d'origine.
    pub fn key_match(&mut self, d: usize, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        if self.semis[d] != 0 {
            self.transpose(d, 0);
            return;
        }
        let Some(mine) = m.meta.tonality() else {
            say(format!("  {} : tonalité inconnue (morceau pas encore analysé)", deck_letter(d)));
            return;
        };
        let other = self.mix_target(shared).filter(|(o, _)| *o != d).and_then(|(_, t)| t.key);
        let Some(playing) = other else {
            say(format!("  {} : rien d'autre ne joue — rien à quoi s'accorder", deck_letter(d)));
            return;
        };
        match mine.best_shift(&playing) {
            (0, sc) if sc >= 0.85 => say(format!("  {} : {} se mixe déjà avec {} — rien à changer", deck_letter(d), mine.camelot(), playing.camelot())),
            (0, _) => say(format!("  {} : aucune transposition de ±2 demi-tons n'accorde {} avec {}", deck_letter(d), mine.camelot(), playing.camelot())),
            (s, _) => self.transpose(d, s),
        }
    }

    pub fn set_keylock(&mut self, d: usize, on: Option<bool>) {
        let on = on.unwrap_or(!self.keylock[d]);
        self.keylock[d] = on;
        self.deck_cmd(d, DeckOp::Keylock(on));
        say(format!("  {} : keylock {}", deck_letter(d), if on { "actif (la hauteur ne bouge pas)" } else { "coupé (la hauteur suit le tempo, comme un vinyle)" }));
    }

    /// Jog : en lecture, freine / pousse ; à l'arrêt, déplace la tête de lecture.
    pub fn jog(&mut self, d: usize, delta: i32, shared: &Shared) {
        if shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Bend(delta as f64 * 0.004));
        } else {
            self.deck_cmd(d, DeckOp::Scrub(delta as f64 * 0.01));
        }
    }

    /// Corrige la grille d'un morceau (et la garde pour les prochaines fois).
    pub(crate) fn set_grid(&mut self, d: usize, bpm: f64, first_beat: f64) {
        let Some(m) = self.media[d].as_mut() else { return };
        m.meta.bpm = bpm.clamp(20.0, 400.0);
        m.meta.first_beat = first_beat.max(0.0);
        m.meta.manual = true;
        media::save_meta(&m.path, &m.meta);
        if let Some(w) = &m.wave {
            m.parts = Some(Arc::new(crate::structure::analyse(w, &m.meta, m.secs)));
        }
        let (path, meta) = (m.path.clone(), m.meta.clone());
        for e in self.library.iter_mut().filter(|e| e.path == path) {
            e.meta = Some(meta.clone());
        }
        let (bpm, first_beat) = (m.meta.bpm, m.meta.first_beat);
        let _ = self.tx.send(Cmd::Deck { deck: d, op: DeckOp::Grid { bpm, first_beat } });
        say(format!("  {} : grille {bpm:.2} bpm, 1er temps à {first_beat:.3} s", deck_letter(d)));
        if self.autocue {
            self.place_auto_cues(d);
        }
    }

    /// `grid D bpm 128 | here | +10 | -10 | x2 | /2`
    pub(crate) fn grid(&mut self, d: usize, args: &[&str], shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let (bpm, first) = (m.meta.bpm, m.meta.first_beat);
        let bar = 240.0 / bpm;
        let num = |s: &str| s.replace(',', ".").parse::<f64>().ok();
        match args {
            ["bpm", v] => match num(v) {
                Some(b) if b > 20.0 => self.set_grid(d, b, first),
                _ => say("  usage : grid D bpm 127.5"),
            },
            // La position actuelle devient un premier temps de mesure.
            ["here" | "ici"] => {
                let secs = shared.deck(d).secs;
                self.set_grid(d, bpm, secs.rem_euclid(bar));
            }
            ["x2"] => self.set_grid(d, bpm * 2.0, first),
            ["/2"] => self.set_grid(d, bpm / 2.0, first),
            [v] if v.starts_with('+') || v.starts_with('-') => match num(v) {
                Some(ms) => self.set_grid(d, bpm, (first + ms / 1000.0).rem_euclid(bar)),
                None => say("  usage : grid D +10 (ms)"),
            },
            _ => say("  usage : grid D bpm 128 | here | +10 | -10 | x2 | /2"),
        }
    }

    /// Le maître suit ce morceau (tempo et phase), joué au pitch : on mixe « à l'ancienne ».
    pub(crate) fn set_leader(&mut self, d: Option<usize>) {
        if let Some(d) = d {
            if self.track(d).is_none() {
                return;
            }
            self.deck_cmd(d, DeckOp::Sync(false));
            say(format!("  le tempo de Platine suit le deck {} (pitch, jog) — `master off` pour arrêter", deck_letter(d)));
        } else {
            say("  le tempo de Platine redevient libre");
        }
        let _ = self.tx.send(Cmd::Leader(d));
    }

    // ─── Contrôleur : apprentissage ─────────────────────────────────────────

    /// Démarre l'apprentissage du contrôleur, qui écrit ses `map` dans un fichier.
    pub fn learn_start(&mut self) {
        let path = self.map_path.clone().unwrap_or_else(|| {
            let dir = self.decks[0].as_ref().and_then(|d| d.path.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
            dir.join("controleur.map")
        });
        say(format!("  apprentissage du contrôleur → {} ; « skip » passe une commande, « learn stop » termine", path.display()));
        self.learn = Some(Learn { steps: learn_steps(), i: 0, got: Vec::new(), path, last: None });
        self.learn_prompt();
    }

    pub(crate) fn learn_prompt(&self) {
        if let Some(l) = &self.learn
            && let Some(a) = l.steps.get(l.i)
        {
            say(format!("  [{}/{}] touche : {}", l.i + 1, l.steps.len(), describe_action(a)));
        }
    }

    pub fn learn_skip(&mut self) {
        if let Some(l) = self.learn.as_mut() {
            l.i += 1;
            if l.i >= l.steps.len() {
                self.learn_finish();
            } else {
                self.learn_prompt();
            }
        }
    }

    pub(crate) fn learn_capture(&mut self, src: lang::MidiSrc, ch: u8) {
        let Some(l) = self.learn.as_mut() else { return };
        if l.last.is_some_and(|(s, c, t)| s == src && c == ch && t.elapsed() < Duration::from_millis(800)) {
            return;
        }
        let Some(a) = l.steps.get(l.i).cloned() else { return };
        let is_button = matches!(src, lang::MidiSrc::Note(_));
        if is_button != wants_button(&a) {
            say(format!("  (il faut un {} pour celle-ci — « skip » pour passer)", if wants_button(&a) { "bouton" } else { "potard, fader ou jog" }));
            return;
        }
        if matches!(src, lang::MidiSrc::Bend) && !matches!(a, lang::MapAction::Pitch(..)) {
            say("  (pitch bend : seulement pour le pitch fader)");
            return;
        }
        l.last = Some((src, ch, Instant::now()));
        // Une même commande déjà prise (autre étape) : on la remplace.
        l.got.retain(|m| !(m.src == src && m.ch == Some(ch)));
        let m = lang::Mapping { src, ch: Some(ch), action: a };
        say(format!("  ✓ {}", lang::map_line(&m)));
        l.got.push(m);
        self.learn_skip();
    }

    pub(crate) fn learn_finish(&mut self) {
        let Some(l) = self.learn.take() else { return };
        if l.got.is_empty() {
            say("  apprentissage annulé (rien de capté)");
            return;
        }
        // On garde les affectations existantes du fichier qui ne sont pas remplacées.
        let mut all: Vec<lang::Mapping> = self.ctl_maps.iter().filter(|m| !l.got.iter().any(|g| g.src == m.src && g.ch == m.ch)).cloned().collect();
        all.extend(l.got);
        let mut text = String::from("// Contrôleur MIDI — écrit par `learn`, modifiable à la main. Chargé avec --map, ou tout seul s'il est à côté du set.\n");
        for m in &all {
            text.push_str(&lang::map_line(m));
            text.push('\n');
        }
        match std::fs::write(&l.path, text) {
            Ok(()) => say(format!("  ✓ {} affectation(s) écrite(s) dans {}", all.len(), l.path.display())),
            Err(e) => say(format!("  ✗ écriture impossible : {e}")),
        }
        self.map_path = Some(l.path);
        self.ctl_maps = all;
        self.rebuild();
    }

    /// Lit un fichier d'affectations de contrôleur.
    pub fn load_map_file(&mut self, path: &Path) -> Result<usize, String> {
        let src = std::fs::read_to_string(path).map_err(|e| format!("{} : {e}", path.display()))?;
        let set = lang::parse(&src, Arc::new(SampleBank::default())).map_err(|e| format!("{} : {e}", path.display()))?;
        self.ctl_maps = set.maps;
        self.map_path = Some(path.to_path_buf());
        self.rebuild();
        Ok(self.ctl_maps.len())
    }

    // ─── Profils de contrôleur ──────────────────────────────────────────────

    /// Nom de profil : lettres, chiffres, tiret, souligné (un espace devient un tiret).
    fn profile_name(name: &str) -> Result<String, String> {
        let n: String = name.trim().chars().map(|c| if c.is_whitespace() { '-' } else { c }).collect();
        if n.is_empty() || n.starts_with('.') || !n.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            return Err(format!("nom de profil « {name} » : des lettres, des chiffres, - ou _"));
        }
        Ok(n)
    }

    fn profile_path(&self, name: &str) -> PathBuf {
        self.profiles_dir.join(format!("{name}.map"))
    }

    /// Relit la liste des profils gardés.
    pub fn profiles_refresh(&mut self) {
        let mut names: Vec<String> = std::fs::read_dir(&self.profiles_dir)
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "map")).filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).collect())
            .unwrap_or_default();
        names.sort_by_key(|n| n.to_lowercase());
        self.profiles = names;
    }

    /// Le profil en service, si le fichier d'affectations en est un.
    pub fn profile_active(&self) -> Option<String> {
        let p = self.map_path.as_ref()?;
        (p.parent() == Some(self.profiles_dir.as_path())).then(|| p.file_stem().map(|s| s.to_string_lossy().into_owned())).flatten()
    }

    /// Le dernier profil mis en service (repris au lancement quand aucun fichier n'est donné).
    pub fn profile_remembered(&self) -> Option<PathBuf> {
        let name = std::fs::read_to_string(self.profiles_dir.join("actif.txt")).ok()?;
        Some(self.profile_path(name.trim())).filter(|p| p.exists())
    }

    fn profile_remember(&self, name: &str) {
        let _ = std::fs::write(self.profiles_dir.join("actif.txt"), name);
    }

    /// `controleur` : le fichier en service et les profils gardés.
    pub fn profiles_show(&mut self) {
        self.profiles_refresh();
        match (&self.map_path, self.profile_active()) {
            (_, Some(n)) => say(format!("  contrôleur : profil « {n} », {} affectation(s)", self.ctl_maps.len())),
            (Some(p), None) => say(format!("  contrôleur : {} ({} affectation(s)) — `controleur garde nom` en fait un profil", p.display(), self.ctl_maps.len())),
            (None, None) => say("  contrôleur : pas de fichier d'affectations — `learn` l'apprend, `controleur nom` charge un profil"),
        }
        if self.profiles.is_empty() {
            say(format!("  aucun profil gardé dans {}", self.profiles_dir.display()));
        } else {
            say(format!("  profils : {} — `controleur nom` le charge, `controleur exporte nom [dossier]` le sort en fichier", self.profiles.join(" · ")));
        }
    }

    /// `controleur garde nom` : les affectations en vigueur (fichier de contrôleur et `map` des sets
    /// chargés) deviennent un profil, repris tout seul aux prochains lancements. Celles qui visent une
    /// piste ou une scène d'un set (`fader kick`, `scene drop`) n'ont de sens que dans ce set : elles y restent.
    pub fn profile_save(&mut self, name: &str) -> Result<PathBuf, String> {
        use lang::MapAction as A;
        let name = Self::profile_name(name)?;
        let (mut all, mut left): (Vec<lang::Mapping>, usize) = (Vec::new(), 0);
        for m in self.ctl_maps.iter().chain(self.decks.iter().flatten().flat_map(|d| d.maps.iter())) {
            let of_set = match &m.action {
                A::Fader(_) | A::Mute(_) | A::Solo(_) => true,
                A::Scene(s) => s != "all",
                _ => false,
            };
            if of_set {
                left += 1;
            } else if !all.contains(m) {
                all.push(m.clone());
            }
        }
        if all.is_empty() {
            return Err(if left > 0 {
                format!("rien à garder : les {left} affectation(s) en vigueur visent des pistes ou des scènes du set, elles restent dans le set")
            } else {
                "aucune affectation à garder : `learn` apprend le contrôleur, ou écris des lignes `map` dans le set".into()
            });
        }
        let mut text = format!("// Profil de contrôleur « {name} » — Platine {}. {} affectation(s), modifiables à la main.\n", env!("CARGO_PKG_VERSION"), all.len());
        text.push_str("// Chargé par `controleur ");
        text.push_str(&name);
        text.push_str("`, ou donné avec --map. `controleur importe fichier` l'installe sur une autre machine.\n");
        for m in &all {
            text.push_str(&lang::map_line(m));
            text.push('\n');
        }
        let path = self.profile_path(&name);
        std::fs::create_dir_all(&self.profiles_dir).and_then(|_| std::fs::write(&path, text)).map_err(|e| format!("{} : {e}", path.display()))?;
        self.ctl_maps = all;
        self.map_path = Some(path.clone());
        self.profile_remember(&name);
        self.profiles_refresh();
        self.rebuild();
        let kept = if left > 0 { format!(" ({left} liée(s) aux pistes ou aux scènes du set restent dans le set)") } else { String::new() };
        say(format!("  ✓ profil « {name} » gardé : {} affectation(s){kept} — repris tout seul au prochain lancement", self.ctl_maps.len()));
        Ok(path)
    }

    /// `controleur nom` : met un profil gardé en service (à la place du fichier d'affectations).
    pub fn profile_load(&mut self, name: &str) -> Result<usize, String> {
        let name = Self::profile_name(name)?;
        let path = self.profile_path(&name);
        if !path.exists() {
            self.profiles_refresh();
            let known = if self.profiles.is_empty() { "aucun profil gardé".to_string() } else { format!("profils : {}", self.profiles.join(" · ")) };
            let hint = lang::suggest(&name, self.profiles.iter().map(String::as_str)).map(|s| format!(" — tu voulais dire « {s} » ?")).unwrap_or_default();
            return Err(format!("pas de profil « {name} »{hint} ({known})"));
        }
        let n = self.load_map_file(&path)?;
        self.profile_remember(&name);
        say(format!("  ✓ contrôleur : profil « {name} », {n} affectation(s)"));
        Ok(n)
    }

    /// `controleur exporte nom [dossier ou fichier]` : copie le profil là où on peut le donner.
    pub fn profile_export(&mut self, name: &str, to: Option<&Path>) -> Result<PathBuf, String> {
        let name = Self::profile_name(name)?;
        let from = self.profile_path(&name);
        if !from.exists() {
            return Err(format!("pas de profil « {name} » — `controleur garde {name}` d'abord"));
        }
        let dir = || self.decks[0].as_ref().and_then(|d| d.path.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."));
        let dest = match to {
            Some(p) if p.is_dir() => p.join(format!("{name}.map")),
            Some(p) => p.to_path_buf(),
            None => dir().join(format!("{name}.map")),
        };
        if dest == from {
            return Err("c'est déjà le fichier du profil : donne un autre dossier".into());
        }
        std::fs::copy(&from, &dest).map_err(|e| format!("{} : {e}", dest.display()))?;
        say(format!("  ✓ profil « {name} » exporté : {}", dest.display().to_string().trim_start_matches(r"\\?\")));
        Ok(dest)
    }

    /// `controleur importe fichier [nom]` : vérifie le fichier, le range dans les profils et le met en service.
    pub fn profile_import(&mut self, file: &Path, name: Option<&str>) -> Result<usize, String> {
        let src = std::fs::read_to_string(file).map_err(|e| format!("{} : {e}", file.display()))?;
        let set = lang::parse(&src, Arc::new(SampleBank::default())).map_err(|e| format!("{} : {e}", file.display()))?;
        if set.maps.is_empty() {
            return Err(format!("{} : aucune ligne `map` dedans", file.display()));
        }
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = Self::profile_name(name.unwrap_or(&stem))?;
        let path = self.profile_path(&name);
        std::fs::create_dir_all(&self.profiles_dir).and_then(|_| std::fs::write(&path, &src)).map_err(|e| format!("{} : {e}", path.display()))?;
        self.profiles_refresh();
        self.profile_load(&name)
    }

    /// Ajoute le fichier à la surveillance (et son dossier, s'il est nouveau).
    pub(crate) fn watch(&mut self, path: &Path) {
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut watched = self.watched.lock().unwrap();
        let new_dir = !watched.iter().any(|p| p.parent() == Some(dir.as_path()));
        if !watched.iter().any(|p| p == path) {
            watched.push(path.to_path_buf());
        }
        drop(watched);
        if new_dir
            && let Some(w) = self.watcher.as_mut()
            && let Err(e) = w.watch(&dir, notify::RecursiveMode::NonRecursive)
        {
            say(format!("  ! surveillance impossible de {} : {e}", dir.display()));
        }
    }

    /// Charge sur le deck A le fichier .dj suivant (ou précédent) du même dossier :
    /// sert au tutoriel, et à enchaîner des morceaux rangés par numéro.
    pub fn step_file(&mut self, delta: i64) {
        let Some(cur) = self.decks[0].as_ref().map(|d| d.path.clone()) else { return };
        let dir = cur.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "dj")).collect())
            .unwrap_or_default();
        files.sort();
        let i = files.iter().position(|p| std::fs::canonicalize(p).ok().as_ref() == Some(&cur)).unwrap_or(0) as i64 + delta;
        match usize::try_from(i).ok().and_then(|i| files.get(i)) {
            Some(next) => {
                let next = next.clone();
                if let Err(e) = self.load(0, &next) {
                    say(format!("  ✗ {e}"));
                } else {
                    say(format!("  ▶ {} — ouvre-le dans ton éditeur", next.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
                }
            }
            None => say(if delta > 0 { "  c'était le dernier fichier du dossier" } else { "  c'était le premier fichier du dossier" }),
        }
    }

    /// Crossfader : 0 = deck A, 1 = deck B, instantané ou sur N mesures.
    pub fn set_xf(&mut self, to: f32, bars: f32) {
        self.xf = to.clamp(0.0, 1.0);
        let _ = self.tx.send(Cmd::Xfade { to: self.xf, bars });
    }

    /// Remet la version `cursor + delta` du dernier deck modifié dans son fichier ; le surveillant la recharge.
    pub(crate) fn travel(&mut self, delta: i64) {
        let deck = if self.decks[self.last_deck].is_some() { self.last_deck } else { (0..DECKS).find(|&d| self.decks[d].is_some()).unwrap_or(0) };
        let Some(d) = self.decks[deck].as_mut() else { return };
        let target = d.cursor as i64 + delta;
        if d.history.is_empty() || target < 0 || target >= d.history.len() as i64 {
            say(format!("  pas de version {}", if delta < 0 { "plus ancienne" } else { "plus récente" }));
            return;
        }
        let i = target as usize;
        d.restoring = Some(i);
        match std::fs::write(&d.path, &d.history[i].src) {
            Ok(()) => say(format!("  ↶ {} : retour à la version #{} ({}) — le fichier a été réécrit", d.file_name, i + 1, ago(d.history[i].at))),
            Err(e) => {
                d.restoring = None;
                say(format!("  ✗ écriture impossible : {e}"));
            }
        }
    }

    pub(crate) fn list_history(&self) {
        let Some(d) = self.current().filter(|d| !d.history.is_empty()) else {
            say("  historique vide");
            return;
        };
        say(format!("  historique de {} :", d.file_name));
        let from = d.history.len().saturating_sub(10);
        for (i, v) in d.history.iter().enumerate().skip(from) {
            let mark = if i == d.cursor { "▶" } else { " " };
            let delta = if i > 0 {
                let (p, m) = line_diff(&d.history[i - 1].src, &v.src);
                format!(" · +{p}/-{m} lignes")
            } else {
                String::new()
            };
            say(format!("  {mark} #{:<3} {} · {} piste(s){delta}", i + 1, ago(v.at), v.tracks));
        }
    }

    pub(crate) fn known(&self, n: &str) -> bool {
        let ok = self.tracks.iter().any(|t| t.name == n);
        if !ok {
            say(format!("  ? piste inconnue '{n}'{}", lang::did_you_mean(n, self.tracks.iter().map(|t| t.name.as_str()))));
        }
        ok
    }

    pub fn set_mute(&mut self, name: &str, on: bool) {
        if on {
            self.mutes.insert(name.to_string());
        } else {
            self.mutes.remove(name);
        }
        let _ = self.tx.send(Cmd::Mute { hash: name_hash(name), on });
    }

    pub fn set_fader(&mut self, name: &str, gain: f32) {
        let g = gain.clamp(0.0, 1.0);
        self.faders.insert(name.to_string(), g);
        let _ = self.tx.send(Cmd::Fader { hash: name_hash(name), gain: g });
    }

    /// Message MIDI du contrôleur → action affectée par `map` (set ou fichier de contrôleur).
    pub fn on_midi(&mut self, msg: &[u8], shared: &Shared) {
        use lang::{MapAction as A, MidiSrc};
        // Clavier armé : les notes qu'aucune affectation n'utilise le font jouer.
        if self.keys.is_some()
            && self.learn.is_none()
            && let Some((k, vel, on)) = crate::clavier::note_msg(msg)
            && !self.maps.iter().any(|m| m.src == MidiSrc::Note(k))
        {
            self.key_note(k, vel, on, shared);
            return;
        }
        let Some(&status) = msg.first() else { return };
        let ch = (status & 0x0F) + 1;
        // Relâchement d'un bouton : roll, beat repeat, freeze et reverse s'en servent (on tient, puis on lâche).
        if let [s, n, v] = *msg
            && (s & 0xF0 == 0x80 || (s & 0xF0 == 0x90 && v == 0))
        {
            let held: Vec<A> = self
                .maps
                .iter()
                .filter(|m| m.src == MidiSrc::Note(n) && m.ch.is_none_or(|c| c == ch))
                .filter(|m| matches!(m.action, A::Roll(..) | A::Repeat(..) | A::Freeze(_) | A::Reverse(_)))
                .map(|m| m.action.clone())
                .collect();
            for a in held {
                match a {
                    A::Freeze(d) => self.freeze(d, Some(false), shared),
                    A::Reverse(d) => self.reverse(d, Some(false), shared),
                    A::Roll(d, _) | A::Repeat(d, _) => self.roll(d, 0.0, shared),
                    _ => {}
                }
            }
            return;
        }
        // v : valeur 7 bits ; x : position 0..1 (14 bits pour le pitch bend).
        let (src, v, x) = match *msg {
            [s, n, v] if s & 0xF0 == 0xB0 => (MidiSrc::Cc(n), v, v as f32 / 127.0),
            [s, n, v] if s & 0xF0 == 0x90 && v > 0 => (MidiSrc::Note(n), v, v as f32 / 127.0),
            [s, lsb, msb] if s & 0xF0 == 0xE0 => (MidiSrc::Bend, msb, ((msb as u32) << 7 | lsb as u32) as f32 / 16383.0),
            _ => return,
        };
        if self.monitor {
            say(match src {
                MidiSrc::Cc(n) => format!("  MIDI cc {n} = {v} (canal {ch})"),
                MidiSrc::Note(n) => format!("  MIDI note {n} vélocité {v} (canal {ch})"),
                MidiSrc::Bend => format!("  MIDI pitch bend {:.3} (canal {ch})", x),
            });
        }
        if self.learn.is_some() {
            self.learn_capture(src, ch);
            return;
        }
        // Potard « au centre » : zone morte, pour revenir vraiment au neutre.
        let bipolar = |x: f32| if (x - 0.5).abs() < 0.012 { 0.0 } else { x * 2.0 - 1.0 };
        // Comme sur une table DJ : centre = neutre, à gauche jusqu'au kill, à droite +50 %.
        const MID: f32 = 64.0 / 127.0;
        let eq_curve = |x: f32| if x <= MID { x / MID } else { 1.0 + (x - MID) / (1.0 - MID) * 0.5 };
        // Jog : valeurs relatives, centrées sur 64 (65 = +1) ou en complément à deux (1 = +1, 127 = -1).
        let rel = |v: u8| -> i32 {
            match v {
                32..=95 => v as i32 - 64,
                0..=31 => v as i32,
                _ => v as i32 - 128,
            }
        };
        let maps: Vec<lang::Mapping> = self.maps.iter().filter(|m| m.src == src && m.ch.is_none_or(|c| c == ch)).cloned().collect();
        for m in maps {
            match m.action {
                A::Filter => self.set_filter(bipolar(x)),
                A::Fader(t) => self.set_fader(&t, x),
                A::Eq(b) => self.set_eq(b, eq_curve(x)),
                A::Bpm(lo, hi) => {
                    if !self.external {
                        let _ = self.tx.send(Cmd::Bpm { bpm: lo + (hi - lo) * x, bars: 0.0 });
                    }
                }
                A::Xfade => self.set_xf(x, 0.0),
                A::CueMix => self.set_cue_mix(Some(x), false, true),
                A::CueVol => self.set_cue_vol(x * 1.5, true),
                A::Mute(t) => {
                    let on = !self.mutes.contains(&t);
                    self.set_mute(&t, on);
                }
                A::Solo(t) => {
                    self.solo = if self.solo.as_ref() == Some(&t) { None } else { Some(t) };
                    let _ = self.tx.send(Cmd::Solo(self.solo.as_deref().map(name_hash)));
                }
                A::Kill(b) => self.toggle_kill(b),
                A::Tap => self.tap(shared),
                A::Back => self.travel(-1),
                A::Play => {
                    let _ = self.tx.send(Cmd::Play(!shared.playing.load(Ordering::Relaxed)));
                }
                A::Nudge(ms) => self.nudge(ms, shared),
                A::Scene(n) => self.scene(&n),
                A::Cue(t) => self.cue(&t),
                A::Vol(d) => self.set_vol(d, x),
                A::DeckEq(d, b) => self.set_deck_eq(d, b, eq_curve(x)),
                A::DeckFilter(d) => self.set_deck_filter(d, bipolar(x)),
                // Pitch fader : ± range %, zone morte au centre. Une plage négative inverse le sens.
                A::Pitch(d, range) => self.deck_cmd(d, DeckOp::Pitch(bipolar(x) as f64 * range as f64 / 100.0)),
                A::Jog(d) => {
                    if let MidiSrc::Cc(_) = src {
                        self.jog(d, rel(v), shared);
                    }
                }
                A::DeckPlay(d) => self.play_deck(d, shared),
                A::CuePoint(d) => self.cue_point(d, shared),
                A::Sync(d) => self.toggle_sync(d, None, shared),
                A::Keylock(d) => self.set_keylock(d, None),
                A::Hot(d, n) => self.hot(d, n as usize, shared),
                A::Loop(d, b) => self.toggle_loop(d, b, shared),
                A::LoopScale(d, k) => self.scale_loop(d, k, shared),
                A::Echo(d) => self.toggle_echo(d),
                A::EchoOut(d) => self.echo_out(d, shared),
                A::Brake(d) => self.brake(d, 2.0, shared),
                A::Roll(d, b) => self.roll(d, b, shared),
                A::Repeat(d, b) => self.repeat(d, b, shared),
                A::Freeze(d) => self.freeze(d, Some(true), shared),
                A::Reverse(d) => self.reverse(d, Some(true), shared),
                A::Slip(d) => self.set_slip(d, None),
                A::KeySync(d) => self.key_match(d, shared),
                A::Pad(n) => self.pad(n as usize),
                A::Sample(n, b) => self.sample(n as usize, b as f32, shared),
                A::Spinback(d) => self.spinback(d, 1.0, shared),
                A::Fx(d, k) => {
                    let k = if self.fx[d].0 == k { 0 } else { k };
                    self.set_fx(d, k, None, None);
                }
                A::FxAmt(d) => {
                    let k = self.fx[d].0;
                    self.set_fx(d, k, None, Some(x));
                }
                A::Macro(name) => {
                    self.macro_set(&name, x);
                }
                A::Jump(d, b) => self.jump(d, b, shared),
            }
        }
    }

    /// LED du contrôleur : état voulu de chaque bouton affecté (statut Note On, note, allumé).
    /// `blink` : phase du clignotement (play en attente, cue hors de son point).
    pub fn led_states(&self, shared: &Shared, blink: bool) -> Vec<([u8; 2], bool)> {
        use lang::{MapAction as A, MidiSrc};
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|t| !t.loading);
        let running = shared.running.load(Ordering::Relaxed);
        let mut out: Vec<([u8; 2], bool)> = Vec::new();
        for m in &self.maps {
            let MidiSrc::Note(n) = m.src else { continue };
            let key = [0x90 | (m.ch.unwrap_or(1).clamp(1, 16) - 1), n];
            let on = match &m.action {
                A::DeckPlay(d) => {
                    let v = shared.deck(*d);
                    v.playing || (blink && (v.waiting || loaded(*d)))
                }
                A::CuePoint(d) => {
                    let v = shared.deck(*d);
                    let at_cue = self.media[*d].as_ref().is_some_and(|t| (v.secs - t.meta.cue).abs() < 0.05);
                    loaded(*d) && !v.playing && (at_cue || blink)
                }
                A::Sync(d) => loaded(*d) && shared.deck(*d).sync,
                A::Keylock(d) => self.keylock[*d],
                A::Hot(d, k) => {
                    let i = (*k as usize).clamp(1, 8) - 1;
                    self.auto_cues[*d][i].is_some() || self.media[*d].as_ref().is_some_and(|t| t.meta.hot[i].is_some())
                }
                A::Loop(d, _) | A::LoopScale(d, _) => shared.deck(*d).looping,
                A::Echo(d) => self.echo[*d] > 0.0,
                A::Roll(d, _) | A::Repeat(d, _) => shared.deck(*d).rolling,
                A::Freeze(d) => shared.deck(*d).frozen,
                A::Reverse(d) => shared.deck(*d).reversed,
                A::Slip(d) => self.slip[*d],
                A::KeySync(d) => self.semis[*d] != 0,
                A::Fx(d, k) => self.fx[*d].0 == *k,
                A::Pad(n) => shared.pads_on.load(Ordering::Relaxed) & (1 << (n.saturating_sub(1))) != 0,
                A::Mute(t) => self.mutes.contains(t),
                A::Solo(t) => self.solo.as_ref() == Some(t),
                A::Kill(b) => self.eq[*b] < 0.01,
                // Bat la mesure : un flash sur chaque temps.
                A::Tap => running && (shared.pos_now() * 4.0).fract() < 0.15,
                A::Play => running,
                A::Scene(s) => self.scene.as_ref() == Some(s),
                A::Cue(t) => match self.cue {
                    CueTarget::Deck(d) => deck_of(t) == Some(d),
                    CueTarget::Track(h) => name_hash(t) == h,
                    CueTarget::Off => false,
                },
                _ => false,
            };
            // Deux affectations sur le même bouton : allumé si l'une des deux l'est.
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some((_, v)) => *v |= on,
                None => out.push((key, on)),
            }
        }
        out
    }

    pub fn set_eq(&mut self, band: usize, gain: f32) {
        self.eq[band] = gain.clamp(0.0, 1.5);
        let _ = self.tx.send(Cmd::Eq { band, gain: self.eq[band] });
    }

    /// Coupe la bande, ou la rétablit si elle était coupée.
    pub fn toggle_kill(&mut self, band: usize) {
        let g = if self.eq[band] < 0.01 { 1.0 } else { 0.0 };
        self.set_eq(band, g);
    }

    /// Tap tempo : dès 4 frappes, fixe le tempo (médiane des intervalles) et cale
    /// les temps de Platine sur les frappes.
    pub fn tap(&mut self, shared: &Shared) {
        if self.external {
            say("  le tempo suit l'horloge MIDI externe");
            return;
        }
        let now = Instant::now();
        if self.taps.last().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(2)) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 9 {
            self.taps.remove(0);
        }
        let secs: Vec<f64> = self.taps.iter().map(|t| t.duration_since(self.taps[0]).as_secs_f64()).collect();
        match bpm_from_taps(&secs) {
            Some(bpm) => {
                let _ = self.tx.send(Cmd::Bpm { bpm, bars: 0.0 });
                // On entend le son une période audio après l'avoir calculé : on vise la
                // position *audible* au moment de la frappe.
                let latency = shared.latency() * bpm as f64 / 240.0;
                let beat = ((shared.pos_now() - latency) * 4.0).round() / 4.0;
                let _ = self.tx.send(Cmd::Align { pos: beat + latency, at: now });
                say(format!("  tap : {bpm:.1} bpm ({} frappes)", self.taps.len()));
            }
            None => say(format!("  tap {}…", self.taps.len())),
        }
    }

    pub fn nudge(&self, ms: f32, shared: &Shared) {
        let cycles = ms as f64 / 1000.0 * shared.bpm() as f64 / 240.0;
        let _ = self.tx.send(Cmd::Nudge(cycles));
    }

    pub fn set_filter(&mut self, x: f32) {
        self.filter = x.clamp(-1.0, 1.0);
        let _ = self.tx.send(Cmd::Filter(self.filter));
    }
}
