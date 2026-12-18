//! Enregistrer et diffuser : enregistrement, scripts .mix, page « en ce moment », demandes, Spotify.

use super::*;

impl Control {
    // ─── Enregistrer et diffuser ────────────────────────────────────────────

    /// `rec on [fichier.wav]` : enregistre ce qui sort, avec les chapitres (.cue, .txt) à côté.
    pub fn rec_start(&mut self, file: Option<PathBuf>, shared: &Shared) -> Result<(), String> {
        if let Some(r) = &self.rec {
            return Err(format!("déjà en train d'enregistrer : {}", r.file.display()));
        }
        let Some(tx) = self.rec_tx.clone() else { return Err("enregistreur indisponible".into()) };
        let file = file.unwrap_or_else(|| {
            let (y, mo, d, h, mi, _) = crate::session::local_now();
            rec_dir().join(format!("Set {y:04}-{mo:02}-{d:02} {h:02}h{mi:02}.wav"))
        });
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| format!("dossier {} : {e}", dir.display()))?;
        }
        let sr = shared.sr.load(Ordering::Relaxed).max(8000);
        let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let w = hound::WavWriter::create(&file, spec).map_err(|e| format!("enregistrement impossible : {e}"))?;
        let _ = tx.send(RecMsg::Start(w));
        shared.recording.store(true, Ordering::Relaxed);
        // Le morceau qui joue déjà ouvre le premier chapitre.
        let marks = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref()).map(|m| (0.0, m.name.clone(), m.path.clone())).into_iter().collect();
        let r = Recording { file, started: Instant::now(), marks };
        let _ = r.write_chapters();
        say(format!("  ● enregistrement : {} (chapitres .cue et .txt à côté) — `rec off` pour arrêter", r.file.display()));
        // Le mix s'écrit aussi en code, à côté : il se rejoue et se corrige après la soirée.
        if self.tx.journal.lock().unwrap().is_none() {
            match self.script_start(Some(r.file.with_extension("mix")), shared) {
                Ok(f) => say(format!("  ● et en code : {} (`script rendu` le rejoue après)", f.display())),
                Err(e) => say(format!("  ⚠ mix en code : {e}")),
            }
        }
        self.rec = Some(r);
        Ok(())
    }

    pub fn rec_stop(&mut self, shared: &Shared) {
        let Some(r) = self.rec.take() else {
            say("  pas d'enregistrement en cours (`rec on`)");
            return;
        };
        shared.recording.store(false, Ordering::Relaxed);
        if let Some(tx) = &self.rec_tx {
            let _ = tx.send(RecMsg::Stop);
        }
        if self.tx.journal.lock().unwrap().as_ref().is_some_and(|j| j.file == r.file.with_extension("mix")) {
            self.script_stop();
        }
        let _ = r.write_chapters();
        say(format!("  ■ enregistrement arrêté : {} ({}, {} chapitre(s))", r.file.display(), clock(r.started.elapsed().as_secs_f64()), r.marks.len()));
        self.last_rec = Some(r.file.clone());
        // Le mix publiable se prépare tout seul (le WAV d'origine reste intact).
        if self.publish_auto && r.started.elapsed() > Duration::from_secs(20) {
            let marks = r.marks.iter().map(|(at, name, _)| (*at, name.clone())).collect();
            let wav = r.file.clone();
            // Laisse le temps à l'enregistreur de finir d'écrire le WAV.
            let me = self.me.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(600));
                if let Some(c) = me.upgrade() {
                    c.lock().unwrap().publish_mix(wav, marks, crate::publier::TARGET_LUFS);
                }
            });
        }
    }

    // ─── Le mix devient du code ─────────────────────────────────────────────

    /// `script on [fichier.mix]` : note chaque geste dans un script qui se rejoue (voir `mixcode`).
    /// Le script commence par l'état des decks : il se rejoue seul, même pris en cours de route.
    pub fn script_start(&mut self, file: Option<PathBuf>, shared: &Shared) -> Result<PathBuf, String> {
        if let Some(j) = self.tx.journal.lock().unwrap().as_ref() {
            return Err(format!("déjà en train d'écrire le mix : {}", j.file.display()));
        }
        let file = file.unwrap_or_else(|| {
            let (y, mo, d, h, mi, _) = crate::session::local_now();
            rec_dir().join(format!("Set {y:04}-{mo:02}-{d:02} {h:02}h{mi:02}.mix"))
        });
        self.script_head = self.script_header();
        let mut j = crate::mixcode::Journal::new(file.clone());
        for line in self.script_snapshot(shared) {
            j.push_at_start(line);
        }
        j.save(&self.script_head, false)?;
        *self.tx.journal.lock().unwrap() = Some(j);
        self.script_saved = Some(Instant::now());
        Ok(file)
    }

    /// L'état de la console et des decks, en gestes : ce qu'il faut pour repartir d'ici.
    pub(crate) fn script_snapshot(&self, shared: &Shared) -> Vec<String> {
        use crate::mixcode::op_text;
        let mut out = vec![format!("tempo {} 0", shared.bpm())];
        let on = |b: bool| if b { "on" } else { "off" };
        for d in 0..DECKS {
            let l = deck_letter(d).to_ascii_lowercase();
            if let Some(m) = self.media[d].as_ref().filter(|m| !m.loading) {
                let v = shared.deck(d);
                out.push(format!("charge {l} \"{}\"  gain {} keylock {}", m.path.display(), self.gain_for(&m.meta, d), on(self.keylock[d])));
                out.push(format!("{l} {}", op_text(&DeckOp::Sync(v.sync))));
                if !v.sync && m.meta.bpm > 0.0 && v.bpm > 0.0 {
                    out.push(format!("{l} {}", op_text(&DeckOp::Pitch(f64::from(v.bpm) / m.meta.bpm - 1.0))));
                }
                if self.semis[d] != 0 {
                    out.push(format!("{l} {}", op_text(&DeckOp::Transpose(self.semis[d]))));
                }
                if let Some(g) = v.stems {
                    out.push(format!("stems {l} on"));
                    for (k, x) in g.iter().enumerate().filter(|(_, x)| **x < 1.0) {
                        out.push(format!("{l} {}", op_text(&DeckOp::Stem(k, *x))));
                    }
                }
                out.push(format!("{l} {}", op_text(&DeckOp::Cue { secs: v.secs, play: v.playing })));
            }
            if let Some(f) = &self.decks[d] {
                out.push(format!("code {l} \"{}\"\n{}", f.path.display(), f.last_src.trim_end()));
            }
            let s = &self.strips[d];
            out.push(format!("{l} {}", op_text(&DeckOp::Vol(s.vol))));
            for (k, g) in s.eq.iter().enumerate() {
                out.push(format!("{l} {}", op_text(&DeckOp::Eq(k, *g))));
            }
            out.push(format!("{l} {}", op_text(&DeckOp::Filter(s.filter))));
            out.push(format!("{l} {}", op_text(&DeckOp::Assign(s.assign))));
        }
        let hash = |n: &str| format!("{:016x}", lang::name_hash(n));
        let mut mutes: Vec<&String> = self.mutes.iter().collect();
        mutes.sort();
        for n in mutes {
            out.push(format!("mute {} on", hash(n)));
        }
        let mut faders: Vec<(&String, &f32)> = self.faders.iter().collect();
        faders.sort_by(|a, b| a.0.cmp(b.0));
        for (n, g) in faders {
            out.push(format!("fader {} {g}", hash(n)));
        }
        if let Some(n) = &self.solo {
            out.push(format!("solo {}", hash(n)));
        }
        out.push(format!("xf {} 0", self.xf));
        for (k, g) in self.eq.iter().enumerate() {
            out.push(format!("eq {k} {g}"));
        }
        out.push(format!("filtre {}", self.filter));
        for (n, p) in self.pads.iter().enumerate() {
            if let Some(p) = p {
                out.push(format!("padsrc {n} {}", p.to_text()));
            }
        }
        out.push(format!("play {}", on(shared.running.load(Ordering::Relaxed))));
        // Après `play` : le départ remet l'horloge du maître à zéro, les gestes datés (`à …`) en dépendent.
        out.push(format!("position {}", shared.pos_now()));
        out
    }

    pub(crate) fn script_header(&self) -> String {
        let (y, mo, d, h, mi, _) = crate::session::local_now();
        format!(
            "// Mix Platine du {d:02}/{mo:02}/{y:04} à {h:02}h{mi:02} : un geste par ligne, à la milliseconde.\n\
             // Corrige, supprime ou ajoute des lignes, puis `script rendu` (ou `platine script <fichier>`)\n\
             // refait le mix en WAV 24 bits. Les lignes `|` sont la source d'un set .dj à cet instant.\n\
             // Les lignes `// pilote : …` sont les décisions du pilote automatique et leur raison : le rendu les ignore.\n\n"
        )
    }

    /// `script off` : ferme le script et l'écrit.
    pub fn script_stop(&mut self) -> Option<PathBuf> {
        let j = self.tx.journal.lock().unwrap().take()?;
        self.script_saved = None;
        match j.save(&self.script_head, true) {
            Ok(()) => {
                let l = j.lines.len();
                say(format!("  ■ mix en code : {} ({l} geste(s), {}) — `script rendu` le rejoue en WAV studio", j.file.display(), clock(j.secs())));
                self.last_script = Some(j.file.clone());
                Some(j.file)
            }
            Err(e) => {
                say(format!("  ✗ mix en code : {e}"));
                None
            }
        }
    }

    /// Le script du mix : celui qui s'écrit (vrai), sinon le dernier fermé (ou la dernière répétition).
    pub fn script_file(&self) -> Option<(PathBuf, bool)> {
        match self.tx.journal.lock().ok()?.as_ref() {
            Some(j) => Some((j.file.clone(), true)),
            None => self.last_script.clone().map(|f| (f, false)),
        }
    }

    pub fn script_show(&self) {
        match self.tx.journal.lock().unwrap().as_ref() {
            Some(j) => {
                say(format!("  ● mix en code : {} — {} geste(s) depuis {}", j.file.display(), j.lines.len(), clock(j.secs())));
                for (t, l) in j.lines.iter().rev().take(8).collect::<Vec<_>>().into_iter().rev() {
                    say(format!("    {:<10}{}", crate::mixcode::time_text(*t), l.lines().next().unwrap_or("")));
                }
            }
            None => say(match &self.last_script {
                Some(f) => format!("  pas de mix en code en cours (`script on`) — dernier : {} (`script rendu`)", f.display()),
                None => "  pas de mix en code en cours : `script on [fichier.mix]` (démarre aussi avec `rec on`)".into(),
            }),
        }
    }

    /// `script rendu [fichier.mix]` : rejoue le script hors-ligne en WAV 24 bits, à côté.
    pub fn script_render(&self, file: Option<PathBuf>) {
        let Some(file) = file.or_else(|| self.last_script.clone()) else {
            say("  rien à rendre : `script rendu <fichier.mix>` (ou `script on`, puis `script off`)");
            return;
        };
        let src = match std::fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) => return say(format!("  ✗ {} : {e}", file.display())),
        };
        let out = file.with_extension("rendu.wav");
        let sr = self.sr.round() as u32;
        say(format!("  ◌ rendu de {} en cours (WAV 24 bits, {sr} Hz)…", file.display()));
        thread::spawn(move || {
            let mut last = 0;
            let r = crate::mixcode::render(&src, &out, sr, |p| {
                let pc = (p * 100.0) as u32;
                if pc >= last + 25 {
                    last = pc / 25 * 25;
                    say(format!("    rendu : {last} %"));
                }
            });
            match r {
                Ok(r) => {
                    say(format!("  ✓ mix rendu : {} ({}, crête {:.1} dB, {} geste(s))", out.display(), clock(r.secs), r.peak_db, r.steps));
                    for m in r.missing {
                        say(format!("    ⚠ {m}"));
                    }
                }
                Err(e) => say(format!("  ✗ rendu : {e}")),
            }
        });
    }

    /// Écrit le script en cours toutes les 20 s (rien ne se perd si Platine s'arrête).
    pub(crate) fn script_tick(&mut self) {
        if self.script_saved.is_some_and(|t| t.elapsed() > Duration::from_secs(20)) {
            self.script_saved = Some(Instant::now());
            if let Some(j) = self.tx.journal.lock().unwrap().as_ref() {
                let _ = j.save(&self.script_head, false);
            }
        }
    }

    /// La source d'un pad, pour le script du mix (le son lui-même ne s'écrit pas).
    pub(crate) fn note_pad(&self, n: usize) {
        if let Some(p) = &self.pads[n] {
            self.tx.note(format!("padsrc {n} {}", p.to_text()));
        }
    }
    /// Prépare un mix à publier en arrière-plan (voir `publier`) : FLAC au bon niveau, tracklist, .cue.
    pub fn publish_mix(&self, wav: PathBuf, chapters: Vec<(f64, String)>, target: f32) {
        say(format!("  ⇪ mix à publier : préparation de {} (niveau, silences, limiteur, FLAC)…", wav.display()));
        thread::spawn(move || {
            let step = |s: String| {
                if !s.ends_with(" %") || s == "50 %" {
                    say(format!("    {s}"));
                }
            };
            match crate::publier::publish(&wav, &chapters, target, &step) {
                Ok(p) => {
                    let mp3 = p.mp3.as_ref().map(|m| format!(" + {}", m.display())).unwrap_or_default();
                    say(format!(
                        "  ✓ mix prêt à publier : {}{mp3} ({}, {:.1} → {:.1} LUFS, {:.0} s de silence retirées, crêtes ≤ {:.0} dBFS{})",
                        p.file.display(),
                        clock(p.secs),
                        p.lufs_in,
                        p.lufs_out,
                        p.cut.0 + p.cut.1,
                        crate::publier::CEILING_DB,
                        if p.limited_db > 0.5 { format!(", limiteur jusqu'à {:.1} dB", p.limited_db) } else { String::new() }
                    ));
                    say(format!(
                        "    tracklist à coller (Mixcloud, SoundCloud, YouTube) : {} ({} morceau(x)) · .cue à côté",
                        p.file.with_extension("txt").display(),
                        p.chapters
                    ));
                }
                Err(e) => say(format!("  ✗ mix à publier : {e}")),
            }
        });
    }

    /// `publier [FICHIER.wav] [lufs -14]` : le dernier enregistrement (ou celui donné), chapitres
    /// relus dans son `.txt`.
    pub fn publish_cmd(&self, file: Option<PathBuf>, target: f32) {
        let Some(wav) = file.or_else(|| self.last_rec.clone()) else {
            say("  rien à publier : enregistre d'abord (`rec on` … `rec off`), ou `publier FICHIER.wav`");
            return;
        };
        if self.rec.as_ref().is_some_and(|r| r.file == wav) {
            say("  l'enregistrement tourne encore : `rec off` d'abord (le mix se prépare alors tout seul)");
            return;
        }
        if !wav.is_file() {
            say(format!("  ✗ introuvable : {}", wav.display()));
            return;
        }
        let chapters = std::fs::read_to_string(wav.with_extension("txt")).map(|t| crate::publier::parse_chapters(&t)).unwrap_or_default();
        self.publish_mix(wav, chapters, target);
    }

    pub fn rec_status(&self) {
        match &self.rec {
            Some(r) => say(format!("  ● enregistre depuis {} : {} — {} chapitre(s)", clock(r.started.elapsed().as_secs_f64()), r.file.display(), r.marks.len())),
            None => say(format!("  pas d'enregistrement — `rec on` (dans {}) ou `rec on fichier.wav`", rec_dir().display())),
        }
    }

    /// Un morceau vient d'être entendu 30 s : chapitre au moment où il a commencé à s'entendre.
    pub(crate) fn rec_mark(&mut self, d: usize, heard: f32) {
        let Some(r) = self.rec.as_mut() else { return };
        let Some(m) = self.media[d].as_ref() else { return };
        if r.marks.iter().any(|(_, _, p)| *p == m.path) {
            return;
        }
        let last = r.marks.last().map_or(0.0, |x| x.0 + 1.0);
        let at = (r.started.elapsed().as_secs_f64() - heard as f64).max(last);
        r.marks.push((at, m.name.clone(), m.path.clone()));
        if let Err(e) = r.write_chapters() {
            say(format!("  ! chapitres : {e}"));
        }
    }

    /// `now on` : page « en ce moment » (et le fichier en-cours.txt) ; `now lan` : visible du réseau local.
    pub fn now_start(&mut self, lan: bool, port: u16) {
        self.now = None; // ferme l'ancienne
        match crate::now::Server::start(lan, port) {
            Ok(s) => {
                let url = s.url();
                s.set(&self.now_state);
                self.now = Some(s);
                let file = media::data_dir().join("en-cours.txt");
                let _ = std::fs::write(&file, self.now_state.line());
                say(format!("  ◉ en ce moment : {url} (OBS : source navigateur, fond transparent) · {url}?ecran (écran de la salle)"));
                say(format!("    source texte d'OBS : {}", file.display()));
                if lan {
                    say("    visible de tout le réseau local (lecture seule) — `now on` pour revenir à ce PC seul");
                }
            }
            Err(e) => say(format!("  ✗ now : {e}")),
        }
    }

    /// Met à jour la page quand le morceau qu'on entend change.
    pub(crate) fn now_tick(&mut self, shared: &Shared) {
        if self.now.is_none() {
            return;
        }
        let cur = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref().filter(|m| !m.loading).map(|m| (m.name.clone(), shared.deck(d).bpm, m.meta.key.clone())));
        let (name, bpm, key) = cur.unwrap_or_default();
        let history: Vec<String> = self.tracklist.played.iter().rev().map(|p| p.name.clone()).filter(|n| *n != name).take(5).collect();
        let playlist = self.spotify_live.as_ref().map(|l| l.snapshot()).filter(|s| s.public).map(|s| s.url).unwrap_or_default();
        let st = crate::now::State { name, bpm: (bpm * 10.0).round() / 10.0, key: key.filter(|k| k != "?"), history, playlist };
        if st != self.now_state {
            if st.name != self.now_state.name {
                let _ = std::fs::write(media::data_dir().join("en-cours.txt"), st.line());
            }
            if let Some(s) = &self.now {
                s.set(&st);
            }
            self.now_state = st;
        }
    }

    // ─── Demandes du public ─────────────────────────────────────────────────

    /// `demandes on` : la page des demandes sur le réseau local, avec son QR code.
    pub fn crowd_start(&mut self, port: u16) {
        self.crowd = None;
        match crate::demandes::Server::start(true, port) {
            Ok(s) => {
                let url = s.url();
                let mut out = format!("  ✉ demandes du public : {url}");
                if let Some(q) = crate::demandes::qr(&url) {
                    for l in q.lines() {
                        out.push_str(&format!("\n  {l}"));
                    }
                }
                out.push_str("\n    les invités du même Wi-Fi scannent le QR code, proposent un morceau et votent (une demande par minute et par téléphone)");
                if crate::spotify::connected() {
                    s.set_search(Some(std::sync::Arc::new(crate::spotify::searcher())));
                    out.push_str("\n    recherche Spotify sur la page : les invités choisissent dans le catalogue (20 recherches par minute et par téléphone, 60 en tout)");
                }
                out.push_str("\n    réseau local seulement · le pare-feu Windows peut demander d'autoriser Platine · `demandes` : la liste · `demandes off` : fermer");
                say(out);
                self.crowd = Some(s);
            }
            Err(e) => say(format!("  ✗ demandes : {e}")),
        }
    }

    /// Nouvelles demandes et votes dans la console ; morceaux joués cochés sur la page.
    pub(crate) fn crowd_tick(&mut self, shared: &Shared) {
        let Some(srv) = &self.crowd else { return };
        let now = self.mix_target(shared).and_then(|(d, _)| self.media[d].as_ref().filter(|m| !m.loading).map(|m| m.name.clone())).unwrap_or_default();
        let playlist = self.spotify_live.as_ref().map(|l| l.snapshot()).filter(|s| s.public).map(|s| s.url).unwrap_or_default();
        let Ok(mut b) = srv.board.lock() else { return };
        b.now = now;
        b.playlist = playlist;
        for n in std::mem::take(&mut b.news) {
            match n {
                crate::demandes::News::New(id) => {
                    let Some((text, track)) = b.get(id).map(|r| (r.text.clone(), r.track.clone())) else { continue };
                    // Choisi dans le catalogue Spotify : la correspondance des imports ; sinon les mots du texte.
                    let hit = match &track {
                        Some(t) => crate::spotify::best_match(t, &self.library).map(|(i, _)| i),
                        None => crate::demandes::find(&text, &self.library),
                    };
                    let found = hit.map(|i| self.library[i].path.clone());
                    let what = match &found {
                        Some(p) => format!("dans ta bibliothèque : {} · `demandes load b {id}`", p.file_stem().unwrap_or_default().to_string_lossy()),
                        None if self.library.is_empty() => "bibliothèque vide : `music <dossier>`".into(),
                        None => "pas dans ta bibliothèque".into(),
                    };
                    if let Some(r) = b.reqs.iter_mut().find(|r| r.id == id) {
                        r.found = found;
                    }
                    say(format!("  ✉ demande #{id} : « {text} » → {what}"));
                }
                crate::demandes::News::Votes(id, v) => {
                    if let Some(r) = b.get(id) {
                        say(format!("  ♥ {v} votes pour « {} » (#{id})", r.text));
                    }
                }
            }
        }
        for r in b.reqs.iter_mut().filter(|r| !r.played) {
            if r.found.as_ref().is_some_and(|p| self.tracklist.contains(p)) {
                r.played = true;
                say(format!("  ✓ demande #{} jouée : « {} » ({} vote(s))", r.id, r.text, r.votes));
            }
        }
    }

    /// `demandes` : la liste, les plus demandées d'abord.
    pub fn crowd_list(&self) {
        let Some(srv) = &self.crowd else {
            say("  demandes fermées : `demandes on` ouvre la page sur le réseau local");
            return;
        };
        let Ok(b) = srv.board.lock() else { return };
        let mut out = format!("  demandes ({}) — {}", b.reqs.len(), srv.url());
        if b.reqs.is_empty() {
            out.push_str("\n  aucune pour l'instant · `demandes qr` réaffiche le QR code");
        }
        for r in b.ranked() {
            let file = match (&r.found, r.played) {
                (_, true) => "  ✓ jouée".to_string(),
                (Some(p), _) => format!("  → {}", p.file_stem().unwrap_or_default().to_string_lossy()),
                (None, _) => "  (pas trouvée)".into(),
            };
            out.push_str(&format!("\n  #{:<3} ♥ {:<3} {}  {}{file}", r.id, r.votes, r.at, r.text));
        }
        if !b.reqs.is_empty() {
            out.push_str("\n  `demandes load b 3` charge la #3 · `demandes ok 3` : jouée · `demandes del 3` : retirée");
        }
        say(out);
    }

    /// Une action sur la demande #id (chargement, jouée, retirée).
    pub(crate) fn crowd_do(&mut self, id: &str, what: &str, deck: Option<usize>, shared: &Shared) {
        let Some(srv) = &self.crowd else {
            say("  demandes fermées : `demandes on`");
            return;
        };
        let board = srv.board.clone();
        let Ok(id) = id.trim_start_matches('#').parse::<u32>() else {
            say("  usage : demandes load b 3 | demandes ok 3 | demandes del 3");
            return;
        };
        let Ok(mut b) = board.lock() else { return };
        let Some(r) = b.get(id).cloned() else {
            say(format!("  pas de demande #{id} (`demandes` pour la liste)"));
            return;
        };
        match what {
            "load" => match (r.found, deck) {
                (Some(p), Some(d)) => {
                    drop(b);
                    if let Err(e) = self.load_checked(d, &p, shared, false) {
                        say(format!("  ✗ {e}"));
                    }
                }
                _ => say(format!("  « {} » n'est pas dans ta bibliothèque : `find` pour chercher autrement", r.text)),
            },
            "ok" => {
                if let Some(r) = b.reqs.iter_mut().find(|r| r.id == id) {
                    r.played = true;
                }
                say(format!("  ✓ demande #{id} marquée jouée"));
            }
            _ => {
                b.remove(id);
                say(format!("  demande #{id} retirée de la page"));
            }
        }
    }

    // ─── Spotify (titres seulement, en arrière-plan : le réseau ne bloque jamais l'interface) ───

    pub fn spotify_playlists(&self) {
        say("  Spotify : lecture de tes playlists…");
        thread::spawn(|| match crate::spotify::Session::open().and_then(|mut s| s.playlists()) {
            Ok(pls) => {
                for (i, p) in pls.iter().enumerate() {
                    say(format!("  {:>3}. {}  ({} morceaux)", i + 1, p.name, p.count));
                }
                say("  `spotify import 3` (ou un nom) en fait une liste Platine, associée à tes fichiers");
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }

    pub fn spotify_import(&self, which: &str) {
        if self.library.is_empty() {
            say("  bibliothèque vide : choisis d'abord ton dossier (`music D:\\Musique`)");
            return;
        }
        let (lib, which, me) = (self.library.clone(), which.to_string(), self.me.clone());
        say(format!("  Spotify : import de « {which} »…"));
        thread::spawn(move || {
            match crate::spotify::Session::open().and_then(|mut s| crate::spotify::import(&mut s, &which, &lib, &crate::library::Crate::dir())) {
                Ok(r) => {
                    for l in r.report() {
                        say(format!("  {l}"));
                    }
                    if let Some(c) = me.upgrade() {
                        let mut c = c.lock().unwrap();
                        c.reload_crates();
                        c.achats_refresh();
                    }
                }
                Err(e) => say(format!("  ✗ {e}")),
            }
        });
    }

    pub fn spotify_export(&self) {
        let played: Vec<(String, String)> = self.tracklist.played.iter().map(|p| crate::spotify::name_and_folder(&p.path, &p.name)).collect();
        if played.is_empty() {
            say("  rien de joué ce soir pour l'instant (un morceau compte après 30 s dans la salle)");
            return;
        }
        let stamp = self.tracklist.file.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned());
        let title = format!("Platine — {}", stamp.unwrap_or_else(crate::session::clock_now));
        say(format!("  Spotify : recherche de {} morceau(x)…", played.len()));
        thread::spawn(move || match crate::spotify::Session::open().and_then(|mut s| crate::spotify::export(&mut s, &played, &title)) {
            Ok(r) => {
                say(format!("  ✓ playlist privée « {title} » : {} morceau(x) — {}", r.added, r.url));
                for m in &r.missing {
                    say(format!("    ✗ pas trouvé : {m}"));
                }
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }

    /// `spotify live` : la playlist de la soirée, remplie à chaque morceau noté (et ceux déjà joués).
    pub fn spotify_live_start(&mut self, public: bool) {
        if !crate::spotify::connected() {
            say(format!("  ✗ {}", crate::spotify::NOT_CONNECTED));
            return;
        }
        if self.spotify_live.as_ref().is_some_and(|l| l.snapshot().error.is_none()) {
            self.spotify_live_status();
            return;
        }
        let (y, mo, d, ..) = crate::session::local_now();
        let title = format!("Platine — soirée du {d:02}/{mo:02}/{y}");
        let catch_up: Vec<(String, String)> = self.tracklist.played.iter().map(|p| crate::spotify::name_and_folder(&p.path, &p.name)).collect();
        let vis = if public { "publique : visible sur ton profil, le public peut l'ouvrir" } else { "privée : pour toi seul" };
        say(format!("  ♪ Spotify : création de la playlist de la soirée ({vis}) ; {} morceau(x) déjà joué(s) à rattraper…", catch_up.len()));
        self.spotify_live = Some(crate::spotify::LiveList::start(title, public, None, catch_up));
    }

    pub fn spotify_live_status(&self) {
        let Some(l) = &self.spotify_live else {
            say("  playlist de la soirée : pas lancée — `spotify live` (publique) ou `spotify live prive`");
            return;
        };
        let st = l.snapshot();
        if let Some(e) = &st.error {
            say(format!("  ✗ playlist de la soirée : {e} — `spotify live` pour réessayer"));
            return;
        }
        if st.url.is_empty() {
            say("  playlist de la soirée : création en cours…");
            return;
        }
        let mut out = format!("  ♪ playlist de la soirée ({}) : {} morceau(x) ajouté(s) — {}", if st.public { "publique" } else { "privée" }, st.added, st.url);
        if !st.missing.is_empty() {
            out.push_str(&format!("\n    introuvables sur Spotify : {}", st.missing.join(" · ")));
        }
        if st.public
            && let Some(q) = crate::demandes::qr(&st.url)
        {
            for l in q.lines() {
                out.push_str(&format!("\n  {l}"));
            }
        }
        say(out);
    }

    /// `spotify sync` : réimporte ce qui a changé (playlists modifiées, manquants peut-être retrouvés).
    pub fn spotify_sync(&self) {
        if self.library.is_empty() {
            say("  bibliothèque vide : choisis d'abord ton dossier (`music D:\\Musique`)");
            return;
        }
        let (lib, me) = (self.library.clone(), self.me.clone());
        say("  Spotify : synchronisation des listes importées…");
        thread::spawn(move || match crate::spotify::Session::open().and_then(|mut s| crate::spotify::sync(&mut s, &lib, &crate::library::Crate::dir())) {
            Ok(lines) => {
                for l in lines {
                    say(format!("  {l}"));
                }
                if let Some(c) = me.upgrade() {
                    let mut c = c.lock().unwrap();
                    c.reload_crates();
                    c.achats_refresh();
                }
            }
            Err(e) => say(format!("  ✗ {e}")),
        });
    }
}
