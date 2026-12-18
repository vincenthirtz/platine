//! Analyse, stems, capture, mashup, transcription, pont codé, edits.

use super::*;

impl Control {
    /// Analyse en arrière-plan les morceaux de la bibliothèque pas encore (ou pas entièrement)
    /// analysés : tempo, tonalité, gain, énergie, ambiance. Un seul à la fois, pour laisser la main
    /// au son ; `analyse stop` l'arrête. `force` : tout refaire.
    pub fn analyse_library(&mut self, force: bool) {
        if self.analysing.load(Ordering::Relaxed) {
            say("  analyse déjà en cours (`analyse stop` pour l'arrêter)");
            return;
        }
        let todo: Vec<PathBuf> = self.library.iter().filter(|e| force || !e.meta.as_ref().is_some_and(media::Meta::is_complete)).map(|e| e.path.clone()).collect();
        if todo.is_empty() {
            if force {
                say("  bibliothèque vide");
            }
            return;
        }
        let Some(root) = self.music_root.clone() else { return };
        say(format!("  ⟳ analyse de {} morceau(x) en arrière-plan (tempo, tonalité, énergie, ambiance) — `analyse stop` pour l'arrêter", todo.len()));
        let (me, flag) = (self.me.clone(), self.analysing.clone());
        flag.store(true, Ordering::Relaxed);
        thread::spawn(move || {
            let (mut done, mut failed) = (0usize, 0usize);
            for (i, p) in todo.iter().enumerate() {
                if !flag.load(Ordering::Relaxed) {
                    say(format!("  analyse arrêtée : {done} morceau(x) faits, {} restant(s)", todo.len() - i));
                    return;
                }
                match media::prepare(p, force) {
                    Ok(_) => done += 1,
                    Err(_) => failed += 1,
                }
                let Some(c) = me.upgrade() else { return };
                let mut c = c.lock().unwrap();
                if c.music_root.as_ref() != Some(&root) {
                    return; // autre dossier choisi entre-temps
                }
                if let Some(e) = c.library.iter_mut().find(|e| e.path == *p) {
                    // L'analyse refaite : les notes, les tags donnés et ceux du fichier restent.
                    let (note, tags, file) = (e.note, std::mem::take(&mut e.tags), e.file.take());
                    *e = crate::library::Entry::new(&root, p.clone());
                    e.note = note;
                    e.set_tags(tags);
                    if let Some(f) = file {
                        e.set_file(f);
                    }
                }
                if (i + 1) % 25 == 0 {
                    say(format!("  ⟳ analyse : {} / {}", i + 1, todo.len()));
                }
            }
            flag.store(false, Ordering::Relaxed);
            let more = if failed > 0 { format!(" ({failed} illisible(s) ou sans tempo)") } else { String::new() };
            say(format!("  ✓ analyse finie : {done} morceau(x){more} — énergie, ambiance et style estimés (survole les barres d'énergie ; `find hypnotique`, `find techno`…)"));
        });
    }

    // ─── Stems ──────────────────────────────────────────────────────────────

    /// Ajoute des morceaux à la file de séparation (`front` : avant les autres) et la lance.
    /// Chaque morceau séparé est rattaché aux decks qui le portent. Rend le nombre ajouté.
    pub fn stems_want(&mut self, paths: Vec<PathBuf>, front: bool) -> usize {
        let busy = crate::stems::progress().map(|p| p.path);
        let added = {
            let mut q = self.stems_q.lock().unwrap();
            let fresh: Vec<PathBuf> = paths.into_iter().filter(|p| !q.waiting.contains(p) && busy.as_ref() != Some(p)).collect();
            let n = fresh.len();
            if front {
                for p in fresh.into_iter().rev() {
                    q.waiting.push_front(p);
                }
            } else {
                q.waiting.extend(fresh);
            }
            n
        };
        let me = self.me.clone();
        let tx = self.tx.clone();
        crate::stems::run(&self.stems_q, say, move |path, s| {
            let Some(ctl) = me.upgrade() else { return };
            let mut c = ctl.lock().unwrap();
            for d in 0..DECKS {
                if c.media[d].as_ref().is_some_and(|m| !m.loading && m.path == path) {
                    if let Some(snd) = c.sound[d].as_mut().filter(|x| x.path == path) {
                        snd.stems = Some(s.clone());
                    }
                    let _ = tx.send(Cmd::Stems { deck: d, stems: Some(s.clone()) });
                    let l = deck_letter(d).to_ascii_lowercase();
                    say(format!("  ✓ {} : stems en place — `stem {l} acapella`, `stem {l} instru`, `stem {l} voix off`, `tr stems`", deck_letter(d)));
                }
            }
        });
        added
    }

    /// `stems a` : sépare le morceau du deck, ou rattache ses stems déjà calculés.
    pub fn stems_deck(&mut self, d: usize, shared: &Shared) {
        let dl = deck_letter(d);
        let Some(m) = self.track(d) else {
            say(format!("  stems : pas de morceau sur {dl}"));
            return;
        };
        if shared.deck(d).stems.is_some() {
            say(format!("  {dl} : stems déjà en place — `stem {} acapella`, `stem {} voix off`…", dl.to_ascii_lowercase(), dl.to_ascii_lowercase()));
            return;
        }
        let (path, name, mins) = (m.path.clone(), m.name.clone(), (m.secs / 60.0).ceil().max(1.0));
        let cached = crate::stems::cached(&path);
        self.stems_want(vec![path], true);
        if cached {
            say(format!("  ⏳ {dl} : stems de « {name} » déjà calculés, chargement…"));
        } else if !crate::stems::installed() {
            say("  ⏳ stems : première séparation — Platine télécharge d'abord ONNX Runtime (Microsoft, 78 Mo) et le modèle HT-Demucs (210 Mo), une seule fois ; ensuite, de l'ordre d'une minute de calcul par minute de musique, en fond");
        } else {
            say(format!("  ⏳ {dl} : séparation de « {name} » en fond (≈ {mins:.0} min) — la musique continue"));
        }
    }

    /// `stems file` : prépare les stems des morceaux de la file d'attente.
    pub fn stems_prepare_queue(&mut self) {
        let todo: Vec<PathBuf> = self.queue.iter().filter(|p| !crate::stems::cached(p)).cloned().collect();
        if todo.is_empty() {
            say(if self.queue.is_empty() { "  stems : la file d'attente est vide" } else { "  stems : tous les morceaux de la file ont déjà leurs stems" });
            return;
        }
        let n = self.stems_want(todo, false);
        say(format!("  ⏳ stems : {n} morceau(x) de la file à séparer, l'un après l'autre en fond (`stems` pour suivre, `stems stop` pour arrêter)"));
    }

    pub fn stems_stop(&mut self) {
        self.after_stems.clear();
        let mut q = self.stems_q.lock().unwrap();
        let n = q.waiting.len();
        q.stop = true;
        q.waiting.clear();
        say(if crate::stems::progress().is_some() {
            format!("  stems : {n} en attente annulé(s) ; le morceau en cours finit sa séparation")
        } else {
            format!("  stems : {n} en attente annulé(s)")
        });
    }

    pub fn stems_show(&self, shared: &Shared) {
        let (bytes, n) = crate::stems::cache_size();
        say(format!(
            "  stems : {} — cache : {n} morceau(x), {:.1} Go ({})",
            if crate::stems::installed() { "séparateur installé" } else { "séparateur pas encore installé (téléchargé à la première séparation : 290 Mo)" },
            bytes as f64 / 1e9,
            crate::stems::dir().display()
        ));
        if let Some(p) = crate::stems::progress() {
            let name = p.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            say(format!("  en cours : « {name} » — {}{}", p.stage, p.frac.map(|f| format!(" {:.0} %", f * 100.0)).unwrap_or_default()));
        }
        let waiting = self.stems_q.lock().unwrap().waiting.len();
        if waiting > 0 {
            say(format!("  en attente : {waiting} morceau(x)"));
        }
        for d in 0..DECKS {
            if let (Some(m), Some(g)) = (self.track(d), shared.deck(d).stems) {
                say(format!("  {} « {} » : {}", deck_letter(d), m.name, stems_line(g)));
            }
        }
        say("  `stems a` sépare le morceau de A · `stems file` prépare la file d'attente · `stem a acapella|instru|tout` · `stem a voix off|on|solo|0.5` · `stems stop` · `stems vider`");
    }

    /// Règle les stems d'un deck (None : inchangé).
    pub fn set_stems(&mut self, d: usize, want: [Option<f32>; 4], shared: &Shared) {
        let Some(mut g) = shared.deck(d).stems else {
            let l = deck_letter(d).to_ascii_lowercase();
            say(format!("  pas de stems sur {} : `stems {l}` les calcule", deck_letter(d)));
            return;
        };
        for (k, w) in want.iter().enumerate() {
            if let Some(x) = w {
                g[k] = x.clamp(0.0, 1.0);
                self.deck_cmd(d, DeckOp::Stem(k, g[k]));
            }
        }
        say(format!("  {} : {}", deck_letter(d), stems_line(g)));
    }

    /// Un stem allumé / éteint (clic dans la fenêtre).
    pub fn toggle_stem(&mut self, d: usize, k: usize, shared: &Shared) {
        if let Some(g) = shared.deck(d).stems {
            let mut want = [None; 4];
            want[k] = Some(if g[k] > 0.5 { 0.0 } else { 1.0 });
            self.set_stems(d, want, shared);
        }
    }

    // ─── Remix : capture, mashup, du morceau au code ────────────────────────

    /// Le son décodé du morceau d'un deck (None : rien, ou pas fini de charger).
    pub fn sound(&self, d: usize) -> Option<&Sound> {
        let m = self.media[d].as_ref().filter(|m| !m.loading)?;
        self.sound[d].as_ref().filter(|s| s.path == m.path)
    }

    /// Lance les stems qui manquent (en tête de file) et garde l'action pour quand ils arrivent.
    /// Rend vrai si tout est déjà là.
    pub(crate) fn with_stems(&mut self, decks: &[usize], then: Then, shared: &Shared) -> bool {
        let missing: Vec<usize> = decks.iter().copied().filter(|&d| shared.deck(d).stems.is_none()).collect();
        if missing.is_empty() {
            return true;
        }
        let paths: Vec<PathBuf> = missing.iter().filter_map(|&d| self.media[d].as_ref().map(|m| m.path.clone())).collect();
        self.stems_want(paths, true);
        let need = decks.iter().filter_map(|&d| self.media[d].as_ref().map(|m| (d, m.path.clone()))).collect();
        self.after_stems.push(AfterStems { need, then });
        let who: Vec<String> = missing.iter().map(|d| deck_letter(*d).to_string()).collect();
        say(format!("  ⏳ stems de {} en préparation (`stems` pour l'avancée) : je m'y mets dès qu'ils sont prêts", who.join(" et ")));
        false
    }

    /// Relance ce qui attendait des stems, dès qu'ils sont rattachés (abandonné si le morceau a changé).
    pub(crate) fn after_stems_tick(&mut self, shared: &Shared) {
        if self.after_stems.is_empty() {
            return;
        }
        for w in std::mem::take(&mut self.after_stems) {
            if w.need.iter().any(|(d, p)| self.media[*d].as_ref().is_none_or(|m| m.path != *p)) {
                say("  ✗ action en attente des stems abandonnée : le morceau a changé");
                continue;
            }
            if w.need.iter().all(|(d, _)| shared.deck(*d).stems.is_some() && self.sound(*d).is_some_and(|s| s.stems.is_some())) {
                match w.then {
                    Then::Mashup { voc, a, b } => self.mashup_go(voc, a, b, shared),
                    Then::Transcribe { deck, start, bars } => self.transcribe_go(deck, start, bars, shared),
                    Then::Capture(c) => self.capture_go(c, shared),
                    Then::Bridge { a, b, bars } => self.bridge_go(a, b, bars, shared),
                }
            } else {
                self.after_stems.push(w);
            }
        }
    }

    /// `capture a 4 voix` : la phrase de 4 mesures en cours sur A (ici la voix seule), prise dans
    /// le fichier, tout de suite, vers un pad (boucle calée) ou dans le set .dj (`set`).
    pub fn capture(&mut self, d: usize, bars: u32, stem: Option<&str>, to: CaptureTo, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let gains = match stem {
            None => None,
            Some(w) => match crate::remix::gains_of(w) {
                Some(g) => Some(g),
                None => {
                    say(format!("  capture : « {w} » ? — voix, batterie, basse, melodie, acapella ou instru"));
                    return;
                }
            },
        };
        let bars = bars.clamp(1, 16);
        let start = crate::remix::phrase_start(&m.meta, shared.deck(d).secs, bars);
        let req = Capture { deck: d, start, bars, gains, to };
        if gains.is_some() && !self.with_stems(&[d], Then::Capture(req), shared) {
            return;
        }
        self.capture_go(req, shared);
    }

    pub(crate) fn capture_go(&mut self, r: Capture, shared: &Shared) {
        let dl = deck_letter(r.deck);
        let (Some(s), Some(m)) = (self.sound(r.deck), self.media[r.deck].as_ref()) else {
            say(format!("  capture : le morceau de {dl} n'est pas prêt"));
            return;
        };
        let g = r.gains.map(|g| g.0).or(shared.deck(r.deck).stems).unwrap_or([1.0; 4]);
        let (from, to) = (m.meta.secs_at(r.start), m.meta.secs_at(r.start + 4.0 * r.bars as f64));
        let buf = crate::remix::render(&s.audio, s.stems.as_deref(), g, from, to);
        let sr = s.audio.sr;
        if buf.len() < 2 * (sr as usize / 20) {
            say(format!("  ✗ capture : rien à prendre à cet endroit de « {} »", m.name));
            return;
        }
        let bar0 = (r.start / 4.0).round() as i64 + 1;
        let what = r.gains.map_or("boucle", |g| g.1);
        let label = format!("« {} », mesures {bar0} à {}{}", m.name, bar0 + r.bars as i64 - 1, r.gains.map(|g| format!(" ({})", g.1)).unwrap_or_default());
        match r.to {
            CaptureTo::Pad(n) => {
                let Some(pad) = n.or_else(|| self.pads.iter().position(Option::is_none)) else {
                    say(format!("  capture : les 8 pads sont pris — `capture {} {} pad 5` remplace le pad 5", dl.to_ascii_lowercase(), r.bars));
                    return;
                };
                let path = media::data_dir().join("pads").join(format!("capture {}.wav", pad + 1));
                if let Err(e) = write_wav(&path, &buf, sr) {
                    say(format!("  ⚠ pad {} : pas gardé sur le disque ({e}), mais jouable ce soir", pad + 1));
                } else {
                    self.pads[pad] = Some(crate::pads::Source::Loop { path, bars: r.bars });
                    crate::pads::save(&self.pads);
                    self.note_pad(pad);
                }
                let audio = Arc::new(media::Audio { data: buf, sr });
                let _ = self.tx.send(Cmd::PadLoad { n: pad, audio: Some(audio), bars: r.bars as f32 });
                say(format!("  ✓ pad {} : {label} — boucle calée sur le tempo : `pad {}` (Ctrl+F{}) la lance et l'arrête", pad + 1, pad + 1, pad + 1));
            }
            CaptureTo::Set => {
                let Some(k) = (0..DECKS).find(|&k| self.decks[k].is_some()) else {
                    say("  capture vers un set : aucun set .dj chargé (`load c monset.dj`) — sans `set`, elle va sur un pad");
                    return;
                };
                let (dir, file) = match self.decks[k].as_ref() {
                    Some(f) => (f.samples_dir.clone(), f.path.clone()),
                    None => return,
                };
                let src = std::fs::read_to_string(&file).unwrap_or_default();
                let tracks: Vec<String> = crate::steps::rows(&src).into_iter().map(|r| r.name).collect();
                let base = format!("{}{}", crate::library::fold(what), dl.to_ascii_lowercase());
                let name = crate::remix::sample_name(&base, &|n| dir.join(format!("{n}.wav")).exists() || tracks.iter().any(|t| t == n));
                if let Err(e) = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| write_wav(&dir.join(format!("{name}.wav")), &buf, sr)) {
                    say(format!("  ✗ capture : {e}"));
                    return;
                }
                if let Some(f) = self.decks[k].as_mut() {
                    let (bank, warns) = SampleBank::load(&dir);
                    for w in warns {
                        say(format!("  ! sample ignoré : {w}"));
                    }
                    f.bank = Arc::new(bank);
                }
                let sep = if src.is_empty() || src.ends_with('\n') { "" } else { "\n" };
                let b = r.bars;
                let new = format!("{src}{sep}\n// capturé de {label}\n{name:<6} \"{name}\" slow {b} stretch {b} gain 0.8\n");
                match self.save_set_src(k, &new) {
                    Ok(()) => say(format!(
                        "  ✓ {label} → sample « {name} » du set {} (deck {}) : la piste `{name}` entre à la prochaine mesure — clic sur son nom dans ◉ DIRECT pour la couper",
                        file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
                        deck_letter(k)
                    )),
                    Err(e) => say(format!("  ✗ capture : {e}")),
                }
            }
        }
    }

    /// `mashup a b` : la voix de A sur l'instru de B. Sans decks : les deux morceaux chargés, la
    /// voix venant de celui qui en a le plus. Les stems manquants sont lancés, le mashup suit.
    pub fn mashup(&mut self, voc: Option<usize>, base: Option<usize>, shared: &Shared) {
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|m| !m.loading);
        let a = voc.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&d| loaded(d)));
        let Some(a) = a else {
            say("  mashup : charge deux morceaux (un sur chaque deck)");
            return;
        };
        let b = base.or_else(|| self.other_deck(a, shared)).or_else(|| (0..DECKS).find(|&d| d != a && loaded(d)));
        let Some(b) = b.filter(|b| *b != a) else {
            say("  mashup : il faut un deuxième morceau sur un autre deck");
            return;
        };
        if self.track(a).is_none() || self.track(b).is_none() {
            return;
        }
        let voc = voc.map(|_| a);
        if self.with_stems(&[a, b], Then::Mashup { voc, a, b }, shared) {
            self.mashup_go(voc, a, b, shared);
        }
    }

    pub(crate) fn mashup_go(&mut self, voc: Option<usize>, a: usize, b: usize, shared: &Shared) {
        let share = |d: usize| self.sound(d).and_then(|s| Some(crate::remix::vocal_share(&s.audio, s.stems.as_deref()?))).unwrap_or(0.0);
        let (v, i) = match voc {
            Some(v) => (v, if v == a { b } else { a }),
            None if share(b) > share(a) => (b, a),
            None => (a, b),
        };
        let (vl, il) = (deck_letter(v), deck_letter(i));
        let name = |d: usize| self.media[d].as_ref().map(|m| m.name.clone()).unwrap_or_default();
        let (vn, inn) = (name(v), name(i));
        let mut notes = Vec::new();
        if share(v) < 0.02 {
            notes.push(format!("peu de voix dans « {vn} » : le mashup risque d'être creux"));
        }
        // Tempo : les deux sur le maître ; la voix garde sa hauteur.
        for d in [v, i] {
            if !shared.deck(d).sync {
                self.deck_cmd(d, DeckOp::Sync(true));
            }
        }
        if !self.keylock[v] {
            self.keylock[v] = true;
            self.deck_cmd(v, DeckOp::Keylock(true));
        }
        // Tonalité : la voix suit l'instru (au plus deux demi-tons).
        let orig = self.media[v].as_ref().and_then(|m| m.meta.tonality());
        if let (Some(kv), Some(ki)) = (orig, self.deck_key(i)) {
            let (shift, _) = kv.best_shift(&ki);
            if shift != self.semis[v] {
                self.semis[v] = shift;
                self.deck_cmd(v, DeckOp::Transpose(shift));
            }
            let now = kv.transpose(shift);
            notes.push(if shift == 0 { format!("tonalités {} et {}", now.camelot(), ki.camelot()) } else { format!("{vl} transposé de {shift:+} → {} sur {} ({})", now.camelot(), ki.camelot(), ki.name()) });
        }
        // Les couches : la voix d'un côté, tout le reste de l'autre.
        for (k, x) in [1.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
            self.deck_cmd(v, DeckOp::Stem(k, x));
        }
        for (k, x) in [0.0, 1.0, 1.0, 1.0].into_iter().enumerate() {
            self.deck_cmd(i, DeckOp::Stem(k, x));
        }
        // Placement : ce qui ne joue pas encore part sur la prochaine phrase de ce qui joue.
        let mb = shared.pos_now() * 4.0;
        let (bv, bi) = {
            let beat = |d: usize| self.media[d].as_ref().map_or(0.0, |m| m.meta.beat_at(shared.deck(d).secs));
            (beat(v), beat(i))
        };
        let (pv, pi) = (shared.deck(v).playing || shared.deck(v).waiting, shared.deck(i).playing || shared.deck(i).waiting);
        let anchor = if pi { Some(i) } else if pv { Some(v) } else { None };
        let at = match anchor {
            Some(d) => {
                let ab = if d == v { bv } else { bi };
                let mut np = ((ab / 16.0).floor() + 1.0) * 16.0;
                if np - ab < 1.5 {
                    np += 16.0;
                }
                mb + (np - ab)
            }
            None => {
                let mut at = (mb / 4.0).ceil() * 4.0;
                if at - mb < 1.5 {
                    at += 4.0;
                }
                at
            }
        };
        if !pv {
            let m = self.media[v].as_ref();
            let entry = self.sound(v).and_then(|s| Some((s.stems.clone()?, s.audio.sr))).and_then(|(st, sr)| m.and_then(|m| crate::remix::vocal_entry(&m.meta, &st, sr, 4)));
            if let (Some(e), Some(m)) = (entry, m) {
                let secs = m.meta.secs_at(e);
                self.deck_cmd(v, DeckOp::Cue { secs, play: false });
                notes.push(format!("la voix de {vl} part de la mesure {} (là où elle entre)", (e / 4.0) as i64 + 1));
            }
            self.plan_start(v, at, shared);
        }
        if !pi {
            if let Some(m) = self.media[i].as_ref() {
                let secs = m.meta.secs_at(crate::remix::phrase_start(&m.meta, shared.deck(i).secs, 4));
                self.deck_cmd(i, DeckOp::Cue { secs, play: false });
            }
            self.plan_start(i, at, shared);
        }
        if pv && pi {
            let off = (bi.rem_euclid(16.0) - bv.rem_euclid(16.0)).round() as i64;
            let off = if off > 8 { off - 16 } else if off < -8 { off + 16 } else { off };
            if off != 0 && off % 4 == 0 {
                notes.push(format!("phrases décalées de {off:+} temps : `jump {} {off}` les aligne", vl.to_ascii_lowercase()));
            }
        } else {
            notes.push(format!("départ mesure {} sur la phrase", (at / 4.0).round() as i64 + 1));
        }
        if matches!((self.strips[v].assign, self.strips[i].assign), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A)) {
            self.set_xf(0.5, 1.0);
        }
        self.mashup = Some((v, i));
        say(format!("  ✓ mashup : la voix de {vl} « {vn} » sur l'instru de {il} « {inn} » · {} — `mashup off` pour revenir", notes.join(" · ")));
    }

    /// `mashup off` : chaque morceau retrouve toutes ses couches.
    pub fn mashup_off(&mut self) {
        let Some((v, i)) = self.mashup.take() else {
            say("  mashup : aucun en cours");
            return;
        };
        for d in [v, i] {
            for k in 0..4 {
                self.deck_cmd(d, DeckOp::Stem(k, 1.0));
            }
        }
        say(format!("  mashup fini : {} et {} retrouvent toutes leurs couches", deck_letter(v), deck_letter(i)));
    }

    /// `mashup ?` : les morceaux de la bibliothèque qui iraient sous la voix du deck (tempo et
    /// tonalité, transposition comprise), ceux dont les stems sont prêts d'abord.
    pub fn mashup_ideas(&mut self, d: Option<usize>, shared: &Shared) {
        let Some(d) = d.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&k| self.media[k].is_some())) else {
            say("  idées de mashup : charge d'abord le morceau qui donne la voix");
            return;
        };
        let Some(m) = self.track(d) else { return };
        let bpm = match shared.deck(d).bpm as f64 {
            b if b > 0.0 => b,
            _ => m.meta.bpm,
        };
        let me = m.path.clone();
        let t = crate::library::Target { bpm, key: self.deck_key(d) };
        let mut v: Vec<(f32, usize)> = self.library.iter().enumerate().filter(|(_, e)| e.path != me).filter_map(|(i, e)| crate::library::score(e, &t).map(|s| (s, i))).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(30);
        let mut v: Vec<(f32, usize, bool)> = v.into_iter().map(|(s, i)| (s, i, crate::stems::cached(&self.library[i].path))).map(|(s, i, r)| (s + if r { 0.08 } else { 0.0 }, i, r)).collect();
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.truncate(12);
        if v.is_empty() {
            say(if self.library.is_empty() { "  bibliothèque vide : `music <dossier>`" } else { "  idées de mashup : rien d'analysé qui s'en approche (`analyse`)" });
            return;
        }
        let dl = deck_letter(d);
        say(format!("  sous la voix de {dl} « {} » ({bpm:.1} bpm{}) :", m.name, t.key.map(|k| format!(", {}", k.camelot())).unwrap_or_default()));
        self.found = v.iter().map(|(_, i, _)| self.library[*i].path.clone()).collect();
        for (n, (s, i, ready)) in v.iter().enumerate() {
            let e = &self.library[*i];
            let bpm = e.bpm().map(|b| format!("{b:6.2} bpm")).unwrap_or_else(|| "   ? bpm".into());
            let key = e.key().map(|k| format!(" {k:>3}")).unwrap_or_default();
            say(format!("  {:>2}. {bpm}{key}  {}  {:.0} %{}", n + 1, e.name, s.min(1.0) * 100.0, if *ready { "  ◆ stems prêts" } else { "" }));
        }
        let o = self.other_deck(d, shared).unwrap_or(if d == 0 { 1 } else { 0 });
        let (l, ol) = (dl.to_ascii_lowercase(), deck_letter(o).to_ascii_lowercase());
        say(format!("  `load {ol} 3` puis `mashup {l} {ol}` : la voix de {dl} sur l'instru du 3e"));
    }

    /// `transcris a 4` : la batterie et la basse de la phrase en cours sur A, écrites en set .dj
    /// calé sur le morceau et chargé sur un deck libre.
    pub fn transcribe(&mut self, d: usize, bars: u32, shared: &Shared) {
        let Some(m) = self.track(d) else { return };
        let bars = bars.clamp(1, 16);
        let start = crate::remix::phrase_start(&m.meta, shared.deck(d).secs, bars);
        if self.with_stems(&[d], Then::Transcribe { deck: d, start, bars }, shared) {
            self.transcribe_go(d, start, bars, shared);
        }
    }

    pub(crate) fn transcribe_go(&mut self, d: usize, start: f64, bars: u32, shared: &Shared) {
        let dl = deck_letter(d);
        let (Some(s), Some(m)) = (self.sound(d), self.media[d].as_ref()) else { return };
        let Some(stems) = s.stems.clone() else { return };
        let mut t = crate::remix::transcribe(&m.meta, &s.audio, &stems, start, bars, m.meta.tonality());
        // Le deck transposé : les notes sont écrites comme on les entend.
        t.transpose(self.semis[d]);
        let v = shared.deck(d);
        let n = bars as i64 * 16;
        // Mesures du set = mesures du maître : décalage entre elles et celles du morceau.
        let rot = if v.playing { ((m.meta.beat_at(v.secs) - shared.pos_now() * 4.0 - start) * 4.0).round() as i64 } else { 0 };
        let rot = rot.rem_euclid(n) as usize;
        let name = m.name.clone();
        let first_bar = (start / 4.0).round() as i64 + 1;
        let src = crate::remix::to_dj(&t, &crate::remix::DjInfo { name: &name, deck: dl, first_bar, bpm: shared.bpm() as f64, rot });
        let dir = self.sets_dir();
        let file = dir.join(format!("{} (transcrit).dj", crate::remix::file_safe(&name)));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ transcription : {} : {e}", file.display()));
            return;
        }
        let count = |v: &[bool]| v.iter().filter(|x| **x).count();
        let notes = t.bass.iter().flatten().filter(|n| n.1).count();
        say(format!(
            "  ✓ « {name} », mesures {first_bar} à {} : {} kick, {} clap, {} charleston, {} notes de basse, {} accords, {} notes de mélodie → {}",
            first_bar + bars as i64 - 1,
            count(&t.kick),
            count(&t.snare),
            count(&t.hats),
            notes,
            t.chords.iter().flatten().count(),
            t.lead.iter().flatten().filter(|n| n.1).count(),
            file.display()
        ));
        if v.playing && !v.sync {
            say(format!("  ⚠ {dl} joue au pitch : `sync {}` pour que le code reste calé dessus", dl.to_ascii_lowercase()));
        }
        let free = |k: usize| self.media[k].is_none() && self.decks[k].as_ref().is_none_or(|f| f.path == file) && self.input_deck != Some(k);
        match [d ^ 1, d ^ 2, d ^ 3].into_iter().find(|&k| free(k)) {
            Some(k) => match self.load(k, &file) {
                Ok(()) => {
                    let l = dl.to_ascii_lowercase();
                    say(format!("  → sur le deck {}, calé sur {dl} : `stem {l} batterie off`, `stem {l} basse off`, `stem {l} melodie off` : le code prend le relais", deck_letter(k)));
                }
                Err(e) => say(format!("  ✗ {e}")),
            },
            None => say(format!("  aucun deck libre : `load c \"{}\"`", file.display())),
        }
    }

    /// Le dossier où écrire les sets fabriqués (transcriptions, ponts) : celui d'un set chargé,
    /// sinon `mes-sets` du dossier courant, sinon les données de Platine.
    pub(crate) fn sets_dir(&self) -> PathBuf {
        (0..DECKS)
            .find_map(|k| self.decks[k].as_ref().and_then(|f| f.path.parent().map(Path::to_path_buf)))
            .or_else(|| std::env::current_dir().ok().map(|c| c.join("mes-sets")).filter(|p| p.is_dir()))
            .unwrap_or_else(|| media::data_dir().join("sets"))
    }

    /// Un deck libre pour le code d'un pont (ni A, ni B, ni l'entrée audio).
    pub(crate) fn bridge_deck(&self, a: usize, b: usize) -> Option<usize> {
        (0..DECKS).find(|&k| k != a && k != b && self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k))
    }

    /// Vérifie qu'un pont de A vers B peut partir ; rend le deck du code.
    pub(crate) fn bridge_ready(&self, a: usize, b: usize, shared: &Shared) -> Option<usize> {
        let (al, bl) = (deck_letter(a), deck_letter(b));
        if a == b {
            say("  pont codé : deux decks différents (`pontcode a b 16`)");
            return None;
        }
        self.track(a)?;
        self.track(b)?;
        if !shared.running.load(Ordering::Relaxed) || !shared.deck(a).playing {
            say(format!("  pont codé : {al} doit jouer (c'est lui qu'on quitte)"));
            return None;
        }
        if shared.deck(b).playing || shared.deck(b).waiting {
            say(format!("  pont codé : {bl} joue déjà — le pont l'amène, mets-le en pause sur son point de départ"));
            return None;
        }
        if self.mixing.is_some() {
            say("  pont codé : une transition est déjà en cours (`mix cancel` pour l'arrêter)");
            return None;
        }
        let c = self.bridge_deck(a, b);
        if c.is_none() {
            say("  pont codé : il faut un deck libre pour le code (`eject c`)");
        }
        c
    }

    /// `pontcode a b 16` : un set .dj écrit pour l'occasion fait le pont entre A et B. Il rejoue
    /// la batterie, la basse et les accords de A pendant que A s'efface, puis ceux de B, qui entre
    /// dessous ; un accord pivot (dominante de B) quand les tonalités ne vont pas ensemble.
    /// Sans decks : du morceau entendu vers l'autre deck prêt. Les stems manquants sont lancés.
    pub fn bridge(&mut self, a: Option<usize>, b: Option<usize>, bars: u32, shared: &Shared) {
        let loaded = |d: usize| self.media[d].as_ref().is_some_and(|m| !m.loading);
        let a = a.or_else(|| self.mix_target(shared).map(|(d, _)| d)).or_else(|| (0..DECKS).find(|&d| loaded(d) && shared.deck(d).playing));
        let Some(a) = a else {
            say("  pont codé : lance un morceau, charge le suivant sur un autre deck, puis `pontcode a b 16`");
            return;
        };
        let Some(b) = b.or_else(|| self.other_deck(a, shared)) else {
            say("  pont codé : il faut le morceau suivant sur un autre deck");
            return;
        };
        let bars = (bars.clamp(4, 32) / 2) * 2;
        if self.bridge_ready(a, b, shared).is_none() {
            return;
        }
        if self.with_stems(&[a, b], Then::Bridge { a, b, bars }, shared) {
            self.bridge_go(a, b, bars, shared);
        }
    }

    pub(crate) fn bridge_go(&mut self, a: usize, b: usize, bars: u32, shared: &Shared) {
        let Some(c) = self.bridge_ready(a, b, shared) else { return };
        let (al, bl, cl) = (deck_letter(a), deck_letter(b), deck_letter(c));
        let (Some(sa), Some(sb), Some(ma), Some(mb)) = (self.sound(a), self.sound(b), self.media[a].as_ref(), self.media[b].as_ref()) else { return };
        let (Some(sta), Some(stb)) = (sa.stems.clone(), sb.stems.clone()) else { return };
        // Départ : au moins une mesure devant, sur un « 1 », si possible au début d'une phrase de A.
        let now = shared.pos_now() * 4.0;
        let mut base = (now / 4.0).ceil() * 4.0;
        if base - now < 4.0 {
            base += 4.0;
        }
        let ca = ma.meta.beat_at(shared.deck(a).secs) - now;
        let p = (0..4).map(|k| base + 4.0 * k as f64).find(|x| ((x + ca).round() as i64).rem_euclid(16) == 0).unwrap_or(base);
        let q = p + bars as f64 * 2.0;
        let end = p + bars as f64 * 4.0;
        // Ce qu'on lit : A à partir du départ, B à partir de là où il partira (calé sur le « 1 »).
        let mat = 4.min(bars / 2);
        let mut ta = crate::remix::transcribe(&ma.meta, &sa.audio, &sta, p + ca, mat, ma.meta.tonality());
        ta.transpose(self.semis[a]);
        let vb = mb.meta.beat_at(shared.deck(b).secs);
        let late = if (vb - vb.round()).abs() < 0.03 { (vb.round() - q).rem_euclid(4.0) } else { 0.0 };
        let mut tb = crate::remix::transcribe(&mb.meta, &sb.audio, &stb, (vb - late).max(0.0), mat, mb.meta.tonality());
        tb.transpose(self.semis[b]);
        let (ka, kb) = (self.deck_key(a), self.deck_key(b));
        let pivot = match (ka, kb) {
            (Some(x), Some(y)) if !x.compatible(&y) => Some(y),
            _ => None,
        };
        let t = crate::remix::bridge(&ta, &tb, bars, pivot);
        let n = bars as i64 * 16;
        let rot = (-((p * 4.0).round() as i64)).rem_euclid(n) as usize;
        let pivot_name = pivot.map(|k| crate::remix::Chord { root: (k.tonic as i32 + 7).rem_euclid(12), kind: "7" }.name());
        let (na, nb) = (ma.name.clone(), mb.name.clone());
        let src = crate::remix::bridge_dj(&t, &crate::remix::BridgeInfo { from: (&na, al), to: (&nb, bl), bpm: shared.bpm() as f64, rot, pivot: pivot_name.clone() });
        let short = |s: &str| crate::remix::file_safe(s).chars().take(30).collect::<String>().trim().to_string();
        let dir = self.sets_dir();
        let file = dir.join(format!("{} → {} (pont codé).dj", short(&na), short(&nb)));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, &src)) {
            say(format!("  ✗ pont codé : {} : {e}", file.display()));
            return;
        }
        // Le deck du code : muet, hors crossfader, puis chargé (il part calé sur le maître).
        let keep = (self.strips[c].vol, self.strips[c].assign);
        self.set_vol(c, 0.0);
        self.set_assign(c, THRU);
        if let Err(e) = self.load(c, &file) {
            self.set_vol(c, keep.0);
            self.set_assign(c, keep.1);
            say(format!("  ✗ pont codé : {e}"));
            return;
        }
        let (va, vbt, vc) = (self.strips[a].vol, self.strips[b].vol.max(0.5), 0.8f32);
        let ramp = |me: &Self, d: usize, from: f64, to: f64, v0: f32, v1: f32| {
            for k in 0..=8 {
                let t = k as f32 / 8.0;
                me.timed(from + (to - from) * k as f64 / 8.0, Timed::Deck(d, DeckOp::Vol(v0 + (v1 - v0) * t)));
            }
        };
        // Le code monte sur deux mesures, A s'efface jusqu'à la moitié et s'arrête.
        ramp(self, c, p, p + 8.0, 0.0, vc);
        self.planned.push((p + 8.0, Planned::Vol(c, vc)));
        ramp(self, a, p + ((q - p) / 2.0).min(8.0), q, va, 0.0);
        self.planned.push((q, Planned::Vol(a, 0.0)));
        self.plan_release(a, b, q, va);
        let (sa_side, sb_side) = (self.strips[a].assign, self.strips[b].assign);
        let opposite = matches!((sa_side, sb_side), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A));
        if opposite {
            // plan_release ne rend pas le volume quand le crossfader fait le travail : on le rend ici.
            self.timed(q + 3.0, Timed::Deck(a, DeckOp::Vol(va)));
            self.planned.push((q + 3.0, Planned::Vol(a, va)));
            let to = if sb_side == SIDE_B { 1.0 } else { 0.0 };
            self.timed(q - 0.01, Timed::Xfade { to, bars: 0.0 });
            self.planned.push((q, Planned::Xf(to)));
        }
        // B entre à la moitié, sous le code, et monte sur deux mesures ; le code s'efface ensuite.
        if !shared.deck(b).sync {
            self.deck_cmd(b, DeckOp::Sync(true));
        }
        self.set_vol(b, 0.0);
        self.plan_start(b, q, shared);
        ramp(self, b, q, q + 8.0, 0.0, vbt);
        self.planned.push((q + 8.0, Planned::Vol(b, vbt)));
        ramp(self, c, q + ((end - q) / 2.0).min(8.0), end, vc, 0.0);
        self.planned.push((end, Planned::Vol(c, 0.0)));
        self.mixing = Some((a, b, p, end));
        self.bridge = Some(BridgeRun { a, b, c, va, vb: vbt, keep });
        say(format!(
            "  🌉 pont codé {al} → {bl} sur {bars} mesures : le code part mesure {} sur {cl}, {bl} entre mesure {}{} — {}",
            (p / 4.0) as i64 + 1,
            (q / 4.0) as i64 + 1,
            pivot.map(|k| {
                let n = crate::remix::note_name(48 + (k.tonic as i32 + 7).rem_euclid(12));
                let n = n.trim_end_matches(|c: char| c.is_ascii_digit());
                let mut ch = n.chars();
                let up = ch.next().map(|f| f.to_ascii_uppercase().to_string() + ch.as_str()).unwrap_or_default();
                format!(", accord pivot {up}7 (dominante de {}) : les tonalités ne vont pas ensemble", k.name())
            })
            .unwrap_or_default(),
            file.display()
        ));
    }

    /// `edit a long` : un edit du morceau de A (intro et outro doublées, break coupé…) rendu en fond,
    /// écrit en FLAC dans « Edits Platine » de ta musique avec sa grille, puis chargé sur A s'il ne
    /// joue pas (sinon sur un deck libre). Sans mots : les sections, numérotées.
    pub fn edit_track(&mut self, d: usize, words: &[&str], shared: &Shared) {
        let dl = deck_letter(d);
        let Some(m) = self.track(d) else { return };
        let Some(parts) = m.parts.clone() else {
            say(format!("  {dl} : structure pas encore calculée"));
            return;
        };
        let secs = crate::edit::sections(&parts);
        if words.is_empty() {
            if secs.is_empty() {
                say(format!("  {dl} : structure inconnue (morceau trop court ?)"));
                return;
            }
            say(format!("  {dl} « {} » : {}", m.name, crate::edit::listing(&secs).join(" · ")));
            let l = dl.to_ascii_lowercase();
            say(format!("  `edit {l} long` intro et outro ×2 · `edit {l} court` · `edit {l} intro x2` · `edit {l} break 0` · `edit {l} 3 16` (section 3 sur 16 mesures) · `edit {l} 1-16 1-16 17-96`"));
            return;
        }
        let plan = match crate::edit::plan(words, &parts) {
            Ok(p) => p,
            Err(e) => {
                say(format!("  edit : {e}"));
                return;
            }
        };
        let Some(snd) = self.sound(d) else {
            say(format!("  edit : le morceau de {dl} n'est pas prêt"));
            return;
        };
        let audio = snd.audio.clone();
        let (meta, name) = (m.meta.clone(), m.name.clone());
        let dir = self.music_root.clone().map(|r| r.join("Edits Platine")).unwrap_or_else(|| media::data_dir().join("edits"));
        let what: String = crate::remix::file_safe(&plan.what.replace('×', "x")).chars().take(40).collect();
        let file = dir.join(format!("{} (edit {what}).flac", crate::remix::file_safe(&name)));
        let free = |k: usize| self.media[k].is_none() && self.decks[k].is_none() && self.input_deck != Some(k);
        let target = if shared.deck(d).playing { [d ^ 1, d ^ 2, d ^ 3].into_iter().find(|&k| free(k)) } else { Some(d) };
        let was = target.and_then(|k| self.media[k].as_ref().map(|t| t.path.clone()));
        let bar_s = 240.0 / meta.bpm.max(1.0);
        say(format!(
            "  ⏳ edit de « {name} » : {} — {} mesures au lieu de {} ({} au lieu de {})…",
            plan.what,
            plan.bars(),
            parts.bars,
            clock(plan.bars() as f64 * bar_s),
            clock(parts.bars as f64 * bar_s)
        ));
        let done = self.edits_done.clone();
        let total = parts.bars;
        thread::spawn(move || match crate::edit::write(&audio, &meta, &plan, total, &file) {
            Ok(secs) => {
                say(format!("  ✓ edit « {name} » ({}) : {}", clock(secs), file.display()));
                done.lock().unwrap().push(EditDone { file, target, was });
            }
            Err(e) => say(format!("  ✗ edit : {e}")),
        });
    }

    pub(crate) fn edits_tick(&mut self, shared: &Shared) {
        let ready: Vec<EditDone> = std::mem::take(&mut *self.edits_done.lock().unwrap());
        for e in ready {
            let ok = e.target.filter(|&k| self.media[k].as_ref().map(|t| &t.path) == e.was.as_ref() && !shared.deck(k).playing && self.decks[k].is_none());
            match ok {
                Some(k) => match self.load(k, &e.file) {
                    Ok(()) => say(format!("  → chargé sur le deck {} (même grille, même tempo que l'original)", deck_letter(k))),
                    Err(err) => say(format!("  ✗ {err}")),
                },
                None => say(format!("  pour le jouer : `load c \"{}\"`", e.file.display())),
            }
        }
    }
}
