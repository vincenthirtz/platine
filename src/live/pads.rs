//! Liste d'achats et import, sampler et effets.

use super::*;

impl Control {
    // ─── Liste d'achats et import des achats ────────────────────────────────

    /// Relit la liste d'achats (un import Spotify l'a peut-être changée), en sort ce que la
    /// bibliothèque contient maintenant, et réécrit la page du dossier de musique.
    pub fn achats_refresh(&mut self) {
        self.achats = crate::achats::Achats::load(&crate::library::Crate::dir());
        if !self.library.is_empty() && !self.scanning {
            for got in self.achats.settle(&self.library) {
                say(format!("  ✓ arrivé dans ta bibliothèque : {got} — sorti de la liste d'achats"));
            }
        }
        self.achats_publish();
    }

    /// Garde la liste et écrit « liste-achats.html » dans le dossier de musique ; rend la page.
    pub(crate) fn achats_publish(&self) -> Option<PathBuf> {
        let _ = self.achats.save(&crate::library::Crate::dir());
        let root = PathBuf::from(self.music_root.as_ref()?.to_string_lossy().trim_start_matches(r"\\?\"));
        let page = root.join("liste-achats.html");
        // Pas de page tant qu'il n'y a jamais rien eu à acheter.
        if self.achats.items.is_empty() && !page.exists() {
            return None;
        }
        let inbox = self.inbox_dir.clone();
        match std::fs::write(&page, self.achats.html(inbox.as_deref(), Some(&root))) {
            Ok(()) => Some(page),
            Err(e) => {
                say(format!("  ✗ liste d'achats : {} : {e}", page.display()));
                None
            }
        }
    }

    /// `achats` : la liste, numérotée pour `achats retire N`.
    pub fn achats_show(&self) {
        let wanted = self.achats.wanted();
        if wanted.is_empty() {
            say("  liste d'achats vide : importe une playlist Spotify (`spotify import N`) — ses morceaux absents de ta bibliothèque y arrivent");
            return;
        }
        say(format!("  liste d'achats : {} morceau(x) — `achats page` ouvre les liens Bandcamp / Beatport", wanted.len()));
        for (i, w) in wanted.iter().enumerate().take(30) {
            say(format!("  {:>3}. {}   ({})", i + 1, w.label(), w.sources.join(", ")));
        }
        if wanted.len() > 30 {
            say(format!("       … et {} autre(s) sur la page", wanted.len() - 30));
        }
        let auto = match &self.inbox_dir {
            Some(d) => format!("import automatique : ce qui arrive dans {} est rangé dans ta musique", d.display()),
            None => "import automatique coupé (`achats import on`)".into(),
        };
        say(format!("  {auto}"));
    }

    pub fn achats_page(&self) {
        match self.achats_publish() {
            Some(p) => {
                say(format!("  liste d'achats : {}", p.display()));
                crate::spotify::open_browser(&p.to_string_lossy());
            }
            None if self.music_root.is_none() => say("  pas de dossier de musique : choisis-le d'abord (`music D:\\mix`)"),
            None => say("  liste d'achats vide : rien à ouvrir"),
        }
    }

    pub fn achats_ignore(&mut self, n: usize) {
        match self.achats.ignore(n) {
            Some(name) => {
                say(format!("  « {name} » retiré de la liste d'achats (il ne reviendra pas aux prochaines synchros)"));
                self.achats_publish();
            }
            None => say(format!("  pas de n° {n} dans la liste d'achats (`achats` pour la voir)")),
        }
    }

    /// Import automatique au démarrage, sauf s'il a été coupé (`achats import off`).
    pub fn import_auto(&mut self) {
        let off = std::fs::read_to_string(media::data_dir().join("import-auto.txt")).is_ok_and(|s| s.trim() == "off");
        if !off && self.music_root.is_some() {
            self.import_on(false);
        }
    }

    pub(crate) fn import_remember(on: bool) {
        let _ = std::fs::create_dir_all(media::data_dir());
        let _ = std::fs::write(media::data_dir().join("import-auto.txt"), if on { "on" } else { "off" });
    }

    pub fn import_on(&mut self, remember: bool) {
        if remember {
            Control::import_remember(true);
        }
        if self.inbox.is_some() {
            self.import_status();
            return;
        }
        let Some(root) = self.music_root.clone() else {
            say("  import automatique : choisis d'abord ton dossier de musique (`music D:\\mix`)");
            return;
        };
        let Some(dir) = crate::achats::downloads_dir() else {
            say("  ✗ import automatique : dossier Téléchargements introuvable (`achats import CHEMIN` reste possible)");
            return;
        };
        let me = self.me.clone();
        match crate::achats::watch(&dir, move |p| import_paths(&me, vec![p], false)) {
            Ok(w) => {
                self.inbox = Some(w);
                say(format!(
                    "  ⬇ import automatique : archives Bandcamp et morceaux Beatport téléchargés dans {} → rangés dans {} (copiés, l'original reste)",
                    dir.display(),
                    root.to_string_lossy().trim_start_matches(r"\\?\")
                ));
                self.inbox_dir = Some(dir);
                self.achats_publish();
            }
            Err(e) => say(format!("  ✗ import automatique : {e}")),
        }
    }

    pub fn import_off(&mut self) {
        Control::import_remember(false);
        self.inbox = None;
        self.inbox_dir = None;
        say("  import automatique coupé (`achats import on` pour le remettre)");
        self.achats_publish();
    }

    pub fn import_status(&self) {
        match &self.inbox_dir {
            Some(d) => say(format!("  import automatique : surveille {} · {} rangement(s) cette session", d.display(), self.imported.len())),
            None => say("  import automatique coupé (`achats import on`)"),
        }
        for l in self.imported.iter().rev().take(5) {
            say(format!("    {l}"));
        }
    }

    /// `achats import CHEMIN` : un fichier, ou les archives et morceaux d'un dossier (sans sous-dossiers).
    pub fn import_now(&self, path: &Path) {
        if self.music_root.is_none() {
            say("  choisis d'abord ton dossier de musique (`music D:\\mix`)");
            return;
        }
        let paths: Vec<PathBuf> = if path.is_dir() {
            std::fs::read_dir(path)
                .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && crate::achats::classify(p) != crate::achats::Arrival::Skip).collect())
                .unwrap_or_default()
        } else if path.is_file() {
            vec![path.to_path_buf()]
        } else {
            say(format!("  ✗ introuvable : {}", path.display()));
            return;
        };
        if paths.is_empty() {
            say(format!("  rien à ranger dans {} (archives .zip ou morceaux)", path.display()));
            return;
        }
        say(format!("  ⬇ rangement de {} fichier(s)…", paths.len()));
        let me = self.me.clone();
        thread::spawn(move || import_paths(&me, paths, true));
    }

    /// Des morceaux viennent d'être rangés (et analysés) : ils entrent dans la bibliothèque,
    /// la liste d'achats se met à jour, les listes Spotify aussi (si connecté).
    pub(crate) fn imported_add(&mut self, root: &Path, files: &[PathBuf], from: &str) {
        if self.music_root.as_deref() == Some(root) {
            for f in files {
                if !self.library.iter().any(|e| e.path == *f) {
                    self.library.push(crate::library::Entry::new(root, f.clone()));
                }
            }
            self.library.sort_by_key(|e| crate::library::fold(&e.path.to_string_lossy()));
        }
        if self.imported.len() >= 20 {
            self.imported.pop_front();
        }
        self.imported.push_back(format!("{from} → {} morceau(x)", files.len()));
        self.achats_refresh();
        if crate::spotify::connected() {
            self.spotify_sync();
        }
    }

    // ─── Pads et effets rythmiques ──────────────────────────────────────────

    /// Charge les sons de tous les pads (en arrière-plan) et les envoie au moteur.
    pub fn load_pads(&mut self) {
        self.pads = crate::pads::load();
        self.render_pads((0..crate::pads::PADS).collect());
    }

    pub(crate) fn render_pads(&self, which: Vec<usize>) {
        for &n in &which {
            self.note_pad(n);
        }
        let (tx, sr) = (self.tx.clone(), self.sr);
        let list: Vec<(usize, Option<crate::pads::Source>)> = which.into_iter().map(|n| (n, self.pads[n].clone())).collect();
        thread::spawn(move || {
            for (n, src) in list {
                let bars = src.as_ref().map_or(0.0, crate::pads::Source::bars);
                let audio = match src.map(|s| (s.label(), s.render(sr))) {
                    Some((_, Ok(a))) => Some(Arc::new(a)),
                    Some((label, Err(e))) => {
                        say(format!("  ✗ pad {} (« {label} ») : {e}", n + 1));
                        None
                    }
                    None => None,
                };
                let _ = tx.send(Cmd::PadLoad { n, audio, bars });
            }
        });
    }

    /// Déclenche le pad `n` (1 … 8).
    pub fn pad(&self, n: usize) {
        match self.pads.get(n.wrapping_sub(1)) {
            Some(Some(_)) => {
                let _ = self.tx.send(Cmd::Pad(n - 1));
            }
            _ => say(format!("  pad {n} vide : `pad {n} fichier.wav` (ou airhorn, sirene)")),
        }
    }

    /// Met un son sur le pad `n` (None : le vide) et garde l'affectation.
    pub fn set_pad(&mut self, n: usize, src: Option<crate::pads::Source>) {
        let Some(slot) = self.pads.get_mut(n.wrapping_sub(1)) else { return };
        let src = match src {
            Some(crate::pads::Source::File(p)) => match std::fs::canonicalize(&p) {
                Ok(p) if media::is_media(&p) => Some(crate::pads::Source::File(p)),
                _ => {
                    say(format!("  ✗ fichier audio introuvable : {}", p.display()));
                    return;
                }
            },
            Some(crate::pads::Source::Loop { path, bars }) => match std::fs::canonicalize(&path) {
                Ok(path) if media::is_media(&path) => Some(crate::pads::Source::Loop { path, bars }),
                _ => {
                    say(format!("  ✗ fichier audio introuvable : {}", path.display()));
                    return;
                }
            },
            s => s,
        };
        say(match &src {
            Some(s) => format!("  pad {n} : {}", s.label()),
            None => format!("  pad {n} vidé"),
        });
        *slot = src;
        crate::pads::save(&self.pads);
        self.render_pads(vec![n - 1]);
    }

    /// `sample 5 4` : enregistre les 4 prochaines mesures du master dans le pad 5 (boucle calée).
    pub fn sample(&mut self, n: usize, bars: f32, shared: &Shared) {
        if !(1..=crate::pads::PADS).contains(&n) {
            say("  sample N [mesures] : pad 1 à 8");
            return;
        }
        if !shared.running.load(Ordering::Relaxed) {
            say("  sample : rien ne joue — le sampler enregistre ce qui sort, à partir de la prochaine mesure");
            return;
        }
        let bars = bars.clamp(0.25, 16.0);
        // Place réservée ici : le thread audio n'alloue jamais (marge pour un tempo qui ralentit).
        let secs = bars as f64 * 240.0 / (shared.bpm() as f64).max(20.0);
        let buf = Vec::with_capacity(((secs * 1.25 + 0.5) * self.sr as f64) as usize * 2);
        let _ = self.tx.send(Cmd::Capture { pad: n - 1, bars, buf });
        let start = shared.pos_now().floor() as i64 + 2;
        say(format!("  ● pad {n} : j'enregistre {} à partir de la mesure {start}…", bars_label(bars)));
    }

    /// Fin d'une capture : WAV gardé dans le dossier de Platine, pad en boucle, prêt à lancer.
    pub fn captured(&mut self, pad: usize, bars: f32, buf: Vec<f32>, sr: f32) {
        let n = pad + 1;
        if buf.len() < 2 * (sr as usize / 20) {
            say(format!("  ✗ pad {n} : capture trop courte (le master s'est arrêté ?)"));
            return;
        }
        let path = media::data_dir().join("pads").join(format!("sample {n}.wav"));
        let write = || -> Result<(), String> {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(|e| e.to_string())?;
            let spec = hound::WavSpec { channels: 2, sample_rate: sr as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
            let mut w = hound::WavWriter::create(&path, spec).map_err(|e| e.to_string())?;
            for x in &buf {
                w.write_sample(*x).map_err(|e| e.to_string())?;
            }
            w.finalize().map_err(|e| e.to_string())
        };
        // Les boucles d'une mesure ou plus restent des boucles ; moins, un coup unique (un « stab »).
        let loop_bars = (bars >= 1.0).then(|| bars.round() as u32);
        match write() {
            Ok(()) => {
                self.pads[pad] = Some(match loop_bars {
                    Some(b) => crate::pads::Source::Loop { path: path.clone(), bars: b },
                    None => crate::pads::Source::File(path.clone()),
                });
                crate::pads::save(&self.pads);
                self.note_pad(pad);
            }
            Err(e) => say(format!("  ⚠ pad {n} : pas gardé sur le disque ({e}), mais jouable ce soir")),
        }
        let audio = Arc::new(media::Audio { data: buf, sr });
        let _ = self.tx.send(Cmd::PadLoad { n: pad, audio: Some(audio), bars: loop_bars.map_or(0.0, |b| b as f32) });
        let how = if loop_bars.is_some() { "boucle calée sur le tempo : `pad N` (ou Ctrl+F) la lance et l'arrête" } else { "coup unique" };
        say(format!("  ✓ pad {n} : {} enregistrée{} — {how}", bars_label(bars), if bars > 1.0 { "s" } else { "" }));
    }

    pub fn show_pads(&self) {
        let v: Vec<String> = self.pads.iter().enumerate().map(|(i, s)| format!("{}:{}", i + 1, s.as_ref().map_or("—".into(), |s| s.label()))).collect();
        say(format!("  pads (Ctrl+F1…F8, `pad N`) : {}   · volume {:.0}%", v.join("  "), self.pad_vol * 100.0));
    }

    /// Règle un effet du rack du master (None : on garde) et l'annonce si `say_it`.
    pub fn set_mfx(&mut self, slot: usize, on: Option<bool>, amt: Option<f32>, beats: Option<f32>, say_it: bool) {
        let Some(u) = self.mfx.get_mut(slot) else { return };
        u.0 = on.unwrap_or(u.0);
        u.1 = amt.unwrap_or(u.1).clamp(0.0, 1.0);
        u.2 = beats.unwrap_or(u.2).clamp(1.0 / 16.0, 32.0);
        let (on, amt, beats) = *u;
        let _ = self.tx.send(Cmd::MasterFx { slot, on, amt, beats });
        if say_it {
            let name = crate::engine::MFX[slot].0;
            say(if on { format!("  effet {name} : {:.0} %, {}", amt * 100.0, fx_time(beats)) } else { format!("  effet {name} coupé") });
        }
    }

    /// `effet` : l'état du rack.
    pub fn show_mfx(&self) {
        let v: Vec<String> = self.mfx.iter().zip(crate::engine::MFX).map(|((on, amt, beats), (name, _))| if *on { format!("{name} {:.0} % · {}", amt * 100.0, fx_time(*beats)) } else { format!("{name} —") }).collect();
        say(format!("  effets du master : {}   (`effet echo 0.5`, `effet echo time 3/4`, `effet echo off`, `effet off`)", v.join("  ")));
    }

    pub fn set_pad_vol(&mut self, v: f32) {
        self.pad_vol = v.clamp(0.0, 2.0);
        let _ = self.tx.send(Cmd::PadVol(self.pad_vol));
    }

    /// Effet rythmique du deck : 0 aucun, 1 gate, 2 flanger ; `beats` période ; `amt` dosage.
    pub fn set_fx(&mut self, d: usize, kind: u8, beats: Option<f32>, amt: Option<f32>) {
        let (_, b, a) = self.fx[d];
        let beats = beats.unwrap_or(if kind == self.fx[d].0 { b } else if kind == 2 { 8.0 } else { 0.125 });
        self.fx[d] = (kind, beats, amt.unwrap_or(a).clamp(0.0, 1.0));
        let (kind, beats, amt) = self.fx[d];
        self.deck_cmd(d, DeckOp::Fx { kind, beats, amt });
    }

    /// Alt+F : gate → flanger → rien.
    pub fn cycle_fx(&mut self, d: usize) {
        let next = (self.fx[d].0 + 1) % 3;
        self.set_fx(d, next, None, None);
        say(format!("  {} : {}", deck_letter(d), fx_label(self.fx[d])));
    }

    /// Spinback sur N temps (le morceau s'arrête).
    pub fn spinback(&mut self, d: usize, beats: f32, shared: &Shared) {
        if self.track(d).is_some() && shared.deck(d).playing {
            self.deck_cmd(d, DeckOp::Spinback(beats));
            say(format!("  {} : spinback", deck_letter(d)));
        }
    }
}
