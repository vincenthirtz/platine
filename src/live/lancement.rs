//! Lancement du mode live et ses fils (LED, Link, session, follow).

use super::*;

pub fn run(path: &Path, path_b: Option<&Path>, opts: LiveOpts) -> Result<(), String> {
    let path = std::fs::canonicalize(path).map_err(|_| format!("fichier introuvable : {} (crée-le avec `platine new {}`)", path.display(), path.display()))?;
    let shown = path.display().to_string().trim_start_matches(r"\\?\").to_string();
    // Fenêtre graphique par défaut ; --tui : interface du terminal ; --plain : console texte.
    let term = std::io::stdout().is_terminal() && std::io::stdin().is_terminal();
    let gui = !opts.plain && !opts.tui;
    let tui = gui || (!opts.plain && term);
    let (log_tx, log_rx) = mpsc::channel::<String>();
    if tui {
        let _ = LOG.set(log_tx);
    }

    // Sortie principale : `--device`, sinon celle choisie à la dernière soirée (`sortie`), sinon celle par défaut.
    let saved = SavedOutputs::load();
    let mut notes: Vec<String> = Vec::new();
    let mut main_spec = opts.device.map(|i| i.to_string()).or_else(|| saved.main.clone());
    let (device, dev_name) = match output_device(main_spec.as_deref()) {
        Ok(x) => x,
        Err(e) if opts.device.is_none() => {
            notes.push(format!("sortie retenue indisponible ({e}) : sortie par défaut — `sortie N` pour en choisir une"));
            main_spec = None;
            output_device(None)?
        }
        Err(e) => return Err(e),
    };
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config: StreamConfig = supported.into();
    let sr = config.sample_rate as f32;

    let shared = Arc::new(Shared::new());
    // Les commandes passent par un relais : le fil audio les lit dans un anneau préalloué.
    let (cmd_tx, cmd_in) = mpsc::channel::<Cmd>();
    let (cmd_ring, cmd_rx) = rtrb::RingBuffer::<Cmd>::new(CMD_RING);
    thread::spawn(move || relay(cmd_in, cmd_ring));
    let (trash_tx, trash_rx) = mpsc::sync_channel::<Garbage>(16);
    let (note_tx, note_rx) = mpsc::sync_channel::<Notice>(64);
    // Les anciens sets sont libérés ici, hors du thread audio.
    thread::spawn(move || drain(trash_rx, drop));
    // Les notices ont besoin de la console (créée plus bas) pour les captures du sampler.
    let console: Arc<std::sync::OnceLock<Weak<Mutex<Control>>>> = Arc::default();
    let console2 = console.clone();
    thread::spawn(move || {
        drain(note_rx, |n| match n {
            Notice::Captured { pad, bars, buf, sr } => match console2.get().and_then(Weak::upgrade) {
                Some(c) => c.lock().unwrap().captured(pad, bars, buf, sr),
                None => say("  ✗ sampler : console indisponible"),
            },
            Notice::Applied { deck, bar } => {
                let tag = if deck > 0 { format!(" (deck {})", deck_letter(deck)) } else { String::new() };
                say(format!("  ▶ mesure {} : nouveau code en lecture{tag}", bar + 1))
            }
        })
    });

    let mut engine = Engine::new(sr, shared.clone(), Some(trash_tx), Some(note_tx));

    // Casque : deuxième sortie audio, alimentée par le moteur via un tampon sans verrou.
    // Celui de la ligne de commande doit s'ouvrir ; celui retenu d'une soirée précédente, si possible.
    let mut cue_stream = None;
    let mut cue_health = None;
    let mut cue_name = None;
    let cue_spec = opts.cue.clone().or_else(|| saved.cue.clone());
    if let Some(spec) = &cue_spec {
        match open_cue(spec, config.sample_rate) {
            Ok((st, name, prod, h)) => {
                engine.set_cue_output(prod);
                cue_stream = Some(st);
                cue_health = Some(h);
                cue_name = Some(name);
            }
            Err(e) if opts.cue.is_some() => return Err(e),
            Err(e) => notes.push(format!("casque retenu « {spec} » indisponible ({e}) : `casque N` pour en choisir un")),
        }
    }

    // Entrée audio : un deck de plus (platine vinyle, autre table, ou ce que joue le PC).
    let mut input_stream = None;
    let mut input_health = None;
    let mut input_name = None;
    let mut tap_cons = None;
    if let Some(spec) = &opts.input {
        let (st, name, cons, h) = open_input(spec, config.sample_rate, &dev_name)?;
        input_health = Some(h);
        let (tap_p, tap_c) = rtrb::RingBuffer::<f32>::new(sr as usize / TAP_DECIM as usize * 12);
        engine.set_input(cons, Some(tap_p));
        input_stream = Some(st);
        input_name = Some(name);
        tap_cons = Some(tap_c);
    }

    // Enregistrement : pendant `rec on` (ou --rec), le thread audio pousse dans un tampon
    // circulaire sans verrou ; un autre thread écrit le fichier.
    let stop = Arc::new(AtomicBool::new(false));
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize * 2 * 4);
    let (rec_tx, rec_rx) = mpsc::channel::<RecMsg>();
    let rec_thread = {
        let stop = stop.clone();
        Some(thread::spawn(move || recorder(cons, rec_rx, stop)))
    };

    let core = Arc::new(Mutex::new(AudioCore { engine, rx: cmd_rx, rec: Some(prod), buf: vec![0f32; 1024] }));

    let mut info = vec![format!("sortie : {dev_name} · {} Hz", sr as u32)];
    info.append(&mut notes);
    if let Some(n) = &cue_name {
        info.push(format!("casque : {n}"));
    }
    // MIDI : connecté avant le premier chargement pour ne rater aucun Start.
    let _clock_out = match &opts.midi_out {
        Some(spec) => {
            let c = midi::clock_out(spec, shared.clone(), opts.midi_offset)?;
            info.push(format!("horloge MIDI → {}", c.name));
            Some(c)
        }
        None => None,
    };
    // Entrées MIDI : horloge et/ou contrôleur. Même port pour les deux → une seule connexion.
    let mut inputs = Vec::new();
    let same_port = opts.midi_in.is_some() && opts.midi_in == opts.midi_ctl;
    let ctl_cell: Arc<OnceLock<Arc<Mutex<Control>>>> = Arc::new(OnceLock::new());
    let ctl_handler = |cell: Arc<OnceLock<Arc<Mutex<Control>>>>, shared: Arc<Shared>| -> midi::Handler {
        Box::new(move |msg: &[u8]| {
            if let Some(c) = cell.get() {
                c.lock().unwrap().on_midi(msg, &shared);
            }
        })
    };
    if let Some(spec) = &opts.midi_in {
        let other = same_port.then(|| ctl_handler(ctl_cell.clone(), shared.clone()));
        let (conn, name) = midi::open_input(spec, midi::InputUse { clock: Some(cmd_tx.clone()), other }, say)?;
        info.push(format!("horloge MIDI ← {name} (attend Start){}", if same_port { " + contrôleur" } else { "" }));
        inputs.push(conn);
    }
    if let Some(spec) = opts.midi_ctl.as_ref().filter(|_| !same_port) {
        let other = Some(ctl_handler(ctl_cell.clone(), shared.clone()));
        let (conn, name) = midi::open_input(spec, midi::InputUse { clock: None, other }, say)?;
        info.push(format!("contrôleur MIDI ← {name}"));
        inputs.push(conn);
    }
    if let Some(r) = &opts.rec {
        info.push(format!("● enregistrement : {}", r.display()));
    }
    // L'entrée tourne dès maintenant (le moteur jette ce qui déborde tant qu'il ne la lit pas).
    if let Some(s) = &input_stream {
        s.play().map_err(|e| e.to_string())?;
    }
    // La sortie principale, tenue par son gardien (qui la rouvre si la carte son décroche),
    // avec le casque et l'entrée.
    let (out_tx, out_rx) = mpsc::channel::<OutReq>();
    let keeper_stop = Arc::new(AtomicBool::new(false));
    let keeper = {
        let (ready_tx, ready_rx) = mpsc::channel();
        let keeper = Keeper {
            spec: main_spec.clone(),
            name: dev_name.clone(),
            want_sr: config.sample_rate,
            core: core.clone(),
            shared: shared.clone(),
            stop: keeper_stop.clone(),
            cue: cue_stream.take(),
            cue_name: cue_name.clone(),
            cue_watch: cue_health.map(Watch::new),
            cue_down: None,
            input: input_stream.take(),
            input_spec: opts.input.clone(),
            input_watch: input_health.map(Watch::new),
            input_down: None,
            switch: out_rx,
            console: console.clone(),
        };
        let h = thread::spawn(move || keeper.run(ready_tx));
        ready_rx.recv().map_err(|_| "sortie audio : échec à l'ouverture".to_string())??;
        h
    };

    let ctl = Arc::new(Mutex::new(Control::new(cmd_tx.clone(), opts.midi_in.is_some(), info.clone())));
    {
        let mut c = ctl.lock().unwrap();
        c.cue_name = cue_name.clone();
        c.me = Arc::downgrade(&ctl);
        c.shared_arc = Some(shared.clone());
        c.out_tx = Some(out_tx);
        c.out_name = dev_name.clone();
        let _ = console.set(Arc::downgrade(&ctl));
        c.rec_tx = Some(rec_tx.clone());
        if let Some(r) = &opts.rec {
            c.rec_start(Some(r.clone()), &shared)?;
        }
        c.has_input = input_name.is_some();
        if let Some(n) = &input_name {
            c.info.push(format!("entrée : {n}"));
        }
    }
    // LED du contrôleur : sa sortie MIDI (souvent du même nom que son entrée).
    let mut led_thread = None;
    if let Some(spec) = opts.midi_led.as_ref().or(opts.midi_ctl.as_ref()) {
        match midi::open_output(spec) {
            Ok((conn, name)) => {
                ctl.lock().unwrap().info.push(format!("LED du contrôleur → {name}"));
                let (ctl, shared, stop) = (ctl.clone(), shared.clone(), stop.clone());
                led_thread = Some(thread::spawn(move || led_loop(&ctl, &shared, conn, &stop)));
            }
            Err(e) if opts.midi_led.is_some() => return Err(format!("LED du contrôleur : {e}")),
            Err(_) => ctl.lock().unwrap().info.push("LED du contrôleur : pas de sortie MIDI à ce nom (--midi-led <port>)".into()),
        }
    }

    if !tui {
        println!("Platine — {shown}");
        for l in &ctl.lock().unwrap().info {
            println!("{l}");
        }
        println!("Modifie le fichier et sauvegarde : le changement tombe sur la mesure suivante. Tape 'help' pour les commandes.\n");
    }
    let _ = ctl_cell.set(ctl.clone());

    // Surveillance des dossiers (plus fiable que le fichier : certains éditeurs
    // écrivent un fichier temporaire puis le renomment).
    let (fs_tx, fs_rx) = mpsc::channel::<()>();
    let watched = ctl.lock().unwrap().watched.clone();
    let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let w = watched.lock().unwrap();
            let names: Vec<_> = w.iter().filter_map(|p| p.file_name()).collect();
            if ev.paths.iter().any(|p| p.file_name().is_some_and(|f| names.contains(&f))) {
                let _ = fs_tx.send(());
            }
        }
    })
    .map_err(|e| e.to_string())?;
    {
        let mut c = ctl.lock().unwrap();
        c.watcher = Some(watcher);
        c.load(0, &path)?;
        if let Some(b) = path_b {
            c.load(1, b)?;
        }
        // L'entrée prend le premier deck libre.
        if c.has_input
            && let Some(d) = (1..DECKS).find(|&d| !c.occupied(d))
        {
            c.load_input(d);
            c.center_for_input(d);
        }
        // Contrôleur : fichier donné, sinon controleur.map à côté du set, sinon le dernier profil mis en service.
        c.profiles_refresh();
        let map = opts.map.clone().or_else(|| path.parent().map(|p| p.join("controleur.map")).filter(|p| p.exists())).or_else(|| c.profile_remembered());
        if let Some(m) = map {
            match c.load_map_file(&m) {
                Ok(n) => say(format!("  contrôleur : {n} affectation(s) lues dans {}", m.display())),
                Err(e) if opts.map.is_some() => return Err(e),
                Err(e) => say(format!("  ✗ {e}")),
            }
        }
        if opts.link {
            c.enable_link(&shared);
        }
        c.default_music(opts.music.as_deref());
        c.pilot_rules_recall();
        c.achats = crate::achats::Achats::load(&crate::library::Crate::dir());
        c.import_auto();
    c.queue_load();
    c.plan_load();
        c.sr = sr;
        c.load_pads();
        c.reload_crates();
        // Session : la précédente ne s'est pas fermée normalement (plantage, coupure de courant) ?
        let file = media::data_dir().join("session.txt");
        if let Ok(text) = std::fs::read_to_string(&file)
            && text.lines().any(|l| l.starts_with("track ") || l.starts_with("set "))
        {
            c.restorable = Some(text);
            say("  ⟲ la dernière session s'est arrêtée brutalement : `restore` pour retrouver morceaux, positions, console et historique (en pause) — `restore no` pour l'oublier");
        }
        c.session_file = Some(file);
    }
    let ctl_w = ctl.clone();
    thread::spawn(move || {
        while fs_rx.recv().is_ok() {
            // Regroupe les rafales d'évènements d'une même sauvegarde.
            while fs_rx.recv_timeout(Duration::from_millis(60)).is_ok() {}
            ctl_w.lock().unwrap().reload(false);
        }
    });
    {
        let (ctl, shared, tx, stop) = (ctl.clone(), shared.clone(), cmd_tx.clone(), stop.clone());
        thread::spawn(move || link_loop(&ctl, &shared, &tx, &stop));
    }
    if let Some(tap) = tap_cons {
        let (ctl, shared, tx, stop) = (ctl.clone(), shared.clone(), cmd_tx.clone(), stop.clone());
        thread::spawn(move || follow_loop(&ctl, &shared, &tx, tap, sr, &stop));
    }
    {
        let (ctl, shared, stop) = (ctl.clone(), shared.clone(), stop.clone());
        thread::spawn(move || session_loop(&ctl, &shared, &stop));
    }

    if gui {
        crate::gui::run(&ctl, &cmd_tx, &shared, log_rx)?;
    } else if tui {
        crate::tui::run(&ctl, &cmd_tx, &shared, log_rx).map_err(|e| e.to_string())?;
    } else {
        repl(&ctl, &cmd_tx, &shared);
    }

    if let Some(f) = ctl.lock().unwrap().save_bilan() {
        println!("bilan de la soirée : {} (`bilan` pendant la soirée)", f.display());
    }
    // Sortie normale : pas de session à reprendre.
    if let Some(f) = ctl.lock().unwrap().session_file.take() {
        let _ = std::fs::remove_file(f);
    }
    keeper_stop.store(true, Ordering::Relaxed);
    let _ = keeper.join(); // ferme la sortie principale, le casque et l'entrée
    let rec_file = {
        let mut c = ctl.lock().unwrap();
        c.watcher = None;
        c.link = None; // Link dit au revoir aux autres pairs
        c.now = None;
        c.crowd = None;
        c.rec.take().map(|r| {
            let _ = r.write_chapters();
            r.file
        })
    };
    stop.store(true, Ordering::Relaxed);
    if let Some(h) = led_thread {
        let _ = h.join(); // éteint les LED avant de partir
    }
    if let Some(h) = rec_thread {
        let _ = h.join();
        if let Some(r) = &rec_file {
            println!("● enregistrement terminé : {} (chapitres : .cue et .txt à côté)", r.display());
        }
    }
    Ok(())
}

/// Allume les LED du contrôleur selon l'état de Platine (play, cue, sync, hot cues…).
/// N'envoie que les changements, et tout l'état toutes les 2 s (contrôleur rebranché).
pub(crate) fn led_loop(ctl: &Mutex<Control>, shared: &Shared, mut out: midir::MidiOutputConnection, stop: &AtomicBool) {
    let mut sent: Vec<([u8; 2], bool)> = Vec::new();
    let mut refresh = Instant::now();
    let t0 = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        // Clignotement : sur les temps quand le maître joue, sinon 2 fois par seconde.
        let blink = if shared.running.load(Ordering::Relaxed) {
            (shared.pos_now() * 4.0).fract() < 0.5
        } else {
            (t0.elapsed().as_millis() / 250).is_multiple_of(2)
        };
        let now = ctl.lock().unwrap().led_states(shared, blink);
        if refresh.elapsed() > Duration::from_secs(2) {
            sent.clear();
            refresh = Instant::now();
        }
        // Boutons qui ne sont plus affectés : on les éteint.
        for (k, _) in sent.iter().filter(|(k, on)| *on && !now.iter().any(|(n, _)| n == k)) {
            let _ = out.send(&[k[0], k[1], 0]);
        }
        sent.retain(|(k, _)| now.iter().any(|(n, _)| n == k));
        for &(k, on) in &now {
            if !sent.iter().any(|&(s, v)| s == k && v == on) {
                let _ = out.send(&[k[0], k[1], if on { 127 } else { 0 }]);
                sent.retain(|(s, _)| *s != k);
                sent.push((k, on));
            }
        }
        thread::sleep(Duration::from_millis(30));
    }
    for (k, _) in sent {
        let _ = out.send(&[k[0], k[1], 0]);
    }
}

/// Ableton Link ↔ moteur : tempo dans les deux sens, phase dictée par la session.
pub(crate) fn link_loop(ctl: &Mutex<Control>, shared: &Shared, tx: &Sender<Cmd>, stop: &AtomicBool) {
    let mut known: Option<f64> = None;
    let mut remote_seen = 0u64;
    let mut peers_prev = 0usize;
    let mut last_phase = Instant::now();
    // Après un tempo venu du réseau, le moteur met un bloc à l'appliquer : ne pas le prendre pour un changement local.
    let mut quiet_until = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(20));
        let Some(link) = ctl.lock().unwrap().link.clone() else {
            known = None;
            peers_prev = 0;
            continue;
        };
        let now = Instant::now();
        let host = |t: Instant| (shared.ns_of(t) / 1000) as i64;
        let peers = link.peers();
        if peers != peers_prev {
            let _ = tx.send(Cmd::LinkActive(peers > 0));
            ctl.lock().unwrap().link_peers = peers;
            say(match peers {
                0 => "  Link : plus aucun pair — le tempo redevient libre".to_string(),
                n => format!("  Link : {n} pair(s) dans la session — tempo {:.2} bpm, Platine se cale sur la mesure", link.tempo()),
            });
            peers_prev = peers;
        }
        let ours = shared.bpm() as f64;
        let theirs = link.tempo();
        let k = *known.get_or_insert(theirs);
        let rc = link.remote_changes();
        if rc != remote_seen || (theirs - k).abs() > 0.001 {
            remote_seen = rc;
            known = Some(theirs);
            if (theirs - ours).abs() > 0.001 {
                let _ = tx.send(Cmd::Bpm { bpm: theirs as f32, bars: 0.0 });
                quiet_until = now + Duration::from_millis(200);
            }
        } else if now > quiet_until && (ours - k).abs() > 0.001 {
            link.set_tempo(ours, host(now));
            known = Some(ours);
        }
        if peers > 0 && last_phase.elapsed() > Duration::from_millis(250) {
            last_phase = now;
            let _ = tx.send(Cmd::LinkPhase { beat: link.beat_at(host(now)), at: now });
        }
    }
}

/// La soirée, deux fois par seconde : historique des morceaux joués ; toutes les 5 s, la session.
pub(crate) fn session_loop(ctl: &Mutex<Control>, shared: &Shared, stop: &AtomicBool) {
    let mut last = Instant::now();
    let mut n = 0u32;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(500));
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();
        let mut c = ctl.lock().unwrap();
        c.tick(shared, dt);
        n += 1;
        if n.is_multiple_of(10) {
            c.save_session(shared);
        }
    }
}

/// `follow` : mesure le tempo et la phase de l'entrée audio sur les 10 dernières secondes,
/// toutes les 2 s, et y cale le maître.
pub(crate) fn follow_loop(ctl: &Mutex<Control>, shared: &Shared, tx: &Sender<Cmd>, mut tap: rtrb::Consumer<f32>, sr: f32, stop: &AtomicBool) {
    let rate = sr / TAP_DECIM as f32;
    let cap = (rate * 10.0) as usize;
    let mut win: std::collections::VecDeque<f32> = std::collections::VecDeque::with_capacity(cap + 4096);
    let mut popped = 0u64;
    let mut last = Instant::now();
    let mut lost = false;
    while !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
        let (count, pos) = shared.tap_state();
        while popped < count {
            match tap.pop() {
                Ok(x) => {
                    win.push_back(x);
                    popped += 1;
                }
                Err(_) => break,
            }
        }
        while win.len() > cap {
            win.pop_front();
        }
        if !ctl.lock().unwrap().follow || last.elapsed() < Duration::from_secs(2) || win.len() < cap / 2 {
            continue;
        }
        last = Instant::now();
        let buf: Vec<f32> = win.iter().copied().collect();
        let grid = crate::analysis::analyze(&buf, rate).filter(|g| g.confidence > 0.2);
        let Some(g) = grid else {
            if !lost {
                say("  follow : pas de tempo net dans l'entrée (break, silence ?) — le tempo reste où il est");
                lost = true;
            }
            continue;
        };
        lost = false;
        let bpm = shared.bpm() as f64;
        if (g.bpm - bpm).abs() > 0.05 {
            let _ = tx.send(Cmd::Bpm { bpm: g.bpm as f32, bars: 0.0 });
        }
        // Dernier temps entendu dans la fenêtre → position du maître à cet instant.
        let period = 60.0 / g.bpm;
        let len = buf.len() as f64 / rate as f64;
        let t_last = g.first_beat + ((len - g.first_beat) / period).floor() * period;
        let pos_at = pos - (len - t_last) * bpm / 240.0;
        let err = (pos_at * 4.0 + 0.5).rem_euclid(1.0) - 0.5; // en temps ; > 0 : Platine en avance
        if err.abs() > 0.02 {
            let _ = tx.send(Cmd::Nudge(-err / 4.0));
        }
    }
}

pub(crate) fn repl(ctl: &Mutex<Control>, tx: &Sender<Cmd>, shared: &Shared) {
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if exec(&line, ctl, tx, shared) {
            break;
        }
        let _ = std::io::stdout().flush();
    }
}
