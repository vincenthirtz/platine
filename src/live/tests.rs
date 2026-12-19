use super::*;

#[test]
fn regles_du_pilote_en_commandes() {
    let sh = Shared::new();
    let mut c = test_control(&[]);
    c.pilot_rules_cmd(&["interdit", "echo", "Frein"], &sh);
    assert_eq!(c.pilot_rules.banned, vec!["echo", "frein"]);
    c.pilot_rules_cmd(&["interdit", "ecoh"], &sh);
    assert_eq!(c.pilot_rules.banned.len(), 2, "transition inconnue refusée");
    c.pilot_rules_cmd(&["autorise", "echo"], &sh);
    assert_eq!(c.pilot_rules.banned, vec!["frein"]);
    c.pilot_rules_cmd(&["bpm", "130", "120"], &sh);
    assert_eq!(c.pilot_rules.bpm, Some((120.0, 130.0)));
    c.pilot_rules_cmd(&["bpm", "x", "120"], &sh);
    assert_eq!(c.pilot_rules.bpm, Some((120.0, 130.0)));
    c.pilot_rules_cmd(&["évite", "Daft", "Punk"], &sh);
    assert_eq!(c.pilot_rules.avoid, vec!["daft punk"]);
    c.pilot_rules_cmd(&["verrou", "B"], &sh);
    c.pilot_rules_cmd(&["verrou", "ton"], &sh);
    assert!(c.pilot_rules.decks[1] && c.pilot_rules.key && !c.pilot_rules.tempo);
    c.pilot_rules_cmd(&["verrou", "b"], &sh);
    assert!(!c.pilot_rules.decks[1], "le verrou se bascule");
    c.pilot_rules_cmd(&["seulement", "fondu", "basses"], &sh);
    assert_eq!(c.pilot_rules.only, vec!["fondu", "basses"]);
    c.pilot_rules_cmd(&["règles", "off"], &sh);
    assert_eq!(c.pilot_rules, crate::pilot::Rules::default());
    // Gardées pour la prochaine soirée : chaque changement réécrit le fichier, relu au lancement.
    let dir = std::env::temp_dir().join(format!("platine-regles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("données").join("pilote-regles.txt");
    c.pilot_rules_file = file.clone();
    c.pilot_rules_cmd(&["regles"], &sh);
    assert!(!file.exists(), "regarder les règles n'écrit rien");
    c.pilot_rules_cmd(&["interdit", "echo"], &sh);
    c.pilot_rules_cmd(&["bpm", "120", "130"], &sh);
    c.pilot_rules_cmd(&["evite", "Daft", "Punk"], &sh);
    c.pilot_rules_cmd(&["verrou", "tempo"], &sh);
    c.pilot_rules_cmd(&["verrou", "c"], &sh);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "interdit echo\nbpm 120 130\nevite daft punk\nverrou tempo\n");
    c.pilot_rules_cmd(&["interdit", "ecoh"], &sh);
    assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 4, "une commande refusée ne change rien");
    let back = Control::pilot_rules_read(&file);
    assert_eq!(back, c.pilot_rules.kept());
    assert!(c.pilot_rules.decks[2] && !back.decks[2], "le verrou de deck ne vaut que pour la soirée");
    // Une transition qui n'existe plus est oubliée à la lecture ; pas de fichier : pas de règle.
    std::fs::write(&file, "interdit echo auto disparue\nseulement fondu\n").unwrap();
    let old = Control::pilot_rules_read(&file);
    assert_eq!((old.banned, old.only), (vec!["echo".to_string()], vec!["fondu".to_string()]));
    assert_eq!(Control::pilot_rules_read(&dir.join("absent.txt")), crate::pilot::Rules::default());
    // Tout effacé : le fichier disparaît. Un verrou de deck seul n'en recrée pas.
    c.pilot_rules_cmd(&["regles", "off"], &sh);
    assert!(!file.exists());
    c.pilot_rules_cmd(&["verrou", "c"], &sh);
    assert!(!file.exists() && c.pilot_rules.decks[2]);
    c.pilot_rules_cmd(&["verrou", "off"], &sh);
    c.pilot_rules_recall();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(c.pilot_rules, crate::pilot::Rules::default());
    // Simulation sans bibliothèque : ne plante pas, ne charge rien.
    c.pilot_rules_cmd(&["simule", "3"], &sh);
    assert!(c.media.iter().all(Option::is_none));
}

#[test]
fn flux_secondaire_perdu() {
    let h = Arc::new(Health::default());
    let mut w = Watch::new(h.clone());
    // Des rappels réguliers : tout va bien.
    for _ in 0..20 {
        h.calls.fetch_add(3, Ordering::Relaxed);
        assert!(!w.lost());
    }
    // Plus aucun rappel pendant 2 s (8 tours de 250 ms) : perdu.
    for _ in 0..7 {
        assert!(!w.lost());
    }
    assert!(w.lost());
    // Une erreur du pilote : perdu tout de suite, même avec des rappels.
    let mut w = Watch::new(h.clone());
    h.calls.fetch_add(1, Ordering::Relaxed);
    h.err.store(true, Ordering::Relaxed);
    assert!(w.lost());
    assert!(!h.err.load(Ordering::Relaxed), "l'erreur est consommée");
}

#[test]
fn rappel_en_retard() {
    // Tampon de 10,7 ms (512 à 48 kHz) : un écart normal n'est pas compté.
    let blk = 512.0 / 48000.0;
    assert!(!late_callback(blk, blk));
    assert!(!late_callback(blk * 1.8, blk), "gigue ordinaire");
    assert!(late_callback(blk * 3.0 + 0.004, blk), "un tampon sauté");
    // Les 2 premières secondes d'un flux ne comptent pas.
    let mut w = LateWatch::new();
    let t = Instant::now();
    let at = |s: f32| t + Duration::from_secs_f32(s);
    assert!(!w.tick(at(0.0), blk));
    assert!(!w.tick(at(0.5), blk), "gros trou au démarrage : ignoré");
    let mut now = 0.5;
    while w.played < LateWatch::WARMUP {
        now += blk;
        assert!(!w.tick(at(now), blk));
    }
    assert!(!w.tick(at(now + blk), blk));
    assert!(w.tick(at(now + blk + 0.1), blk), "après la mise en route : compté");
}

#[test]
fn latence_lissee() {
    let mut m = LatencyMeter::new();
    assert_eq!(m.tick(None), None, "la carte ne donne rien : pas de mesure");
    assert_eq!(m.tick(Some(0.0)), None, "zéro n'est pas une mesure");
    assert_eq!(m.tick(Some(0.020)), Some(0.020), "la première mesure est prise telle quelle");
    // Une valeur isolée ne fait pas sauter la latence ; une valeur durable finit par s'imposer.
    let l = m.tick(Some(0.030)).unwrap();
    assert!(l > 0.020 && l < 0.0206, "{l}");
    for _ in 0..200 {
        m.tick(Some(0.030));
    }
    assert!((m.tick(Some(0.030)).unwrap() - 0.030).abs() < 1e-5);
    // Les mesures absurdes sont ignorées, la dernière bonne valeur est gardée.
    let keep = m.tick(None).unwrap();
    assert_eq!(m.tick(Some(f64::NAN)), Some(keep));
    assert_eq!(m.tick(Some(3.0)), Some(keep));
    assert_eq!(m.tick(Some(-0.01)), Some(keep));
    // Dans le diagnostic.
    let mut v = DiagView { sr: 48000, block: 480, ..Default::default() };
    assert!(v.latency_text().contains("estimée") && v.latency_text().contains("10.0 ms"), "{}", v.latency_text());
    v.latency_ms = Some(23.4);
    assert!(v.latency_text().contains("23.4 ms (mesurée"), "{}", v.latency_text());
    // L'entrée audio : rien sans entrée ; sinon capture + file + sortie.
    assert_eq!(v.input_text(), None);
    v.input_ms = Some((Some(11.0), 5.3));
    let t = v.input_text().unwrap();
    assert!(t.contains("≈ 39.7 ms") && t.contains("capture 11.0 + file 5.3 + sortie 23.4"), "{t}");
    v.input_ms = Some((None, 5.3));
    let t = v.input_text().unwrap();
    assert!(t.contains("≈ 28.7 ms") && t.contains("ne date pas"), "{t}");
}

#[test]
fn relais_des_commandes() {
    // Plusieurs émetteurs, un anneau minuscule et un lecteur lent : tout arrive, dans l'ordre de
    // chaque émetteur, et rien n'est perdu quand l'anneau est plein.
    let (tx, rx) = mpsc::channel::<(u8, u32)>();
    let (ring, mut out) = rtrb::RingBuffer::new(4);
    let relais = thread::spawn(move || relay(rx, ring));
    let senders: Vec<_> = (0..3u8)
        .map(|who| {
            let tx = tx.clone();
            thread::spawn(move || {
                for n in 0..500u32 {
                    tx.send((who, n)).unwrap();
                }
            })
        })
        .collect();
    drop(tx);
    let mut next = [0u32; 3];
    let mut got = 0;
    let t = Instant::now();
    while got < 1500 {
        assert!(t.elapsed() < Duration::from_secs(20), "le relais n'avance plus ({got} reçus)");
        match out.pop() {
            Ok((who, n)) => {
                assert_eq!(n, next[who as usize], "ordre de l'émetteur {who}");
                next[who as usize] += 1;
                got += 1;
            }
            Err(_) => thread::yield_now(),
        }
    }
    for s in senders {
        s.join().unwrap();
    }
    relais.join().unwrap(); // tous les émetteurs partis : le relais s'arrête
    assert!(out.pop().is_err());

    // Plus personne ne lit l'anneau (carte son fermée pour de bon) : le relais s'arrête aussi.
    let (tx, rx) = mpsc::channel::<u32>();
    let (ring, out) = rtrb::RingBuffer::new(2);
    let relais = thread::spawn(move || relay(rx, ring));
    drop(out);
    for n in 0..10 {
        let _ = tx.send(n);
    }
    relais.join().unwrap();
}

#[test]
fn canal_vide_sans_s_endormir() {
    let (tx, rx) = mpsc::sync_channel::<u32>(4);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let t = thread::spawn(move || drain(rx, |x| seen2.lock().unwrap().push(x)));
    for n in 0..20 {
        // Comme le fil audio : jamais d'attente, on réessaie plus tard si c'est plein.
        while tx.try_send(n).is_err() {
            thread::sleep(Duration::from_millis(1));
        }
    }
    drop(tx);
    t.join().unwrap(); // l'émetteur parti : le fil s'arrête
    assert_eq!(*seen.lock().unwrap(), (0..20).collect::<Vec<_>>());
}

#[test]
fn diagnostic_conseils() {
    use crate::engine::Diag;
    let mut v = DiagView { sr: 48000, block: 480, ..Default::default() };
    assert!((v.buffer_ms() - 10.0).abs() < 1e-4);
    assert_eq!(v.advice(&[0; crate::engine::DIAGS]), None);
    v.counts[Diag::LateCallback as usize] = 2;
    assert!(v.advice(&[0; crate::engine::DIAGS]).unwrap().contains("en retard"));
    // Déjà vus avant la remise à zéro : plus de conseil.
    assert_eq!(v.advice(&v.counts.clone()), None);
    v.counts[Diag::Overload as usize] = 1;
    assert!(v.advice(&[0; crate::engine::DIAGS]).unwrap().contains("dépassé"), "la surcharge passe avant");
    assert_eq!(DiagView::default().buffer_ms(), 0.0);
}

#[test]
fn historique_et_retour_arriere() {
    let dir = std::env::temp_dir().join(format!("platine-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("set.dj");
    let mut c = test_control(&[]);
    c.decks[0].as_mut().unwrap().path = path.clone();
    let v1 = "bpm 120\nkick \"bd*4\"\n";
    let v2 = "bpm 120\nkick \"bd*4\"\nhats \"hh*8\"\n";
    std::fs::write(&path, v1).unwrap();
    c.reload(false);
    std::fs::write(&path, v2).unwrap();
    c.reload(false);
    let hc = |c: &Control| (c.decks[0].as_ref().unwrap().history.len(), c.decks[0].as_ref().unwrap().cursor);
    assert_eq!(hc(&c), (2, 1));
    assert_eq!(line_diff(v1, v2), (1, 0));

    c.travel(-1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), v1, "le fichier contient la v1");
    c.reload(false); // ce que ferait le surveillant de fichier
    assert_eq!(hc(&c), (2, 0), "pas de nouvelle entrée");
    assert_eq!(c.tracks.len(), 1);

    c.travel(1);
    c.reload(false);
    assert_eq!(hc(&c), (2, 1));
    c.travel(1); // rien après la dernière
    assert_eq!(std::fs::read_to_string(&path).unwrap(), v2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn controleur_midi() {
    let mut c = test_control(&[("kick", "perc"), ("bass", "saw")]);
    let set = lang::parse("kick \"bd\"\nbass saw \"c2\"\nmap cc 21 filter\nmap cc 22 fader bass\nmap cc 23 eq low\nmap note 36 mute kick", Arc::new(SampleBank::default())).unwrap();
    c.maps = set.maps;
    let sh = Shared::new();
    c.on_midi(&[0xB0, 21, 0], &sh);
    assert_eq!(c.filter, -1.0);
    c.on_midi(&[0xB3, 21, 64], &sh); // autre canal, centre : neutre
    assert_eq!(c.filter, 0.0);
    c.on_midi(&[0xB0, 22, 127], &sh);
    assert_eq!(c.faders["bass"], 1.0);
    c.on_midi(&[0xB0, 23, 0], &sh);
    assert_eq!(c.eq[0], 0.0, "potard à gauche = kill");
    c.on_midi(&[0xB0, 23, 64], &sh);
    assert_eq!(c.eq[0], 1.0, "au centre = neutre");
    c.on_midi(&[0x90, 36, 100], &sh);
    assert!(c.mutes.contains("kick"));
    c.on_midi(&[0x90, 36, 0], &sh); // note-on vélocité 0 = relâchement : ignoré
    assert!(c.mutes.contains("kick"));
    c.on_midi(&[0x90, 36, 90], &sh);
    assert!(!c.mutes.contains("kick"));
}

#[test]
fn deux_decks_noms_qualifies() {
    let dir = std::env::temp_dir().join(format!("platine-decks-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.dj"), dir.join("b.dj"));
    std::fs::write(&a, "kick \"bd*4\"\nbass saw \"c2\"\n").unwrap();
    std::fs::write(&b, "kick \"bd*2\"\nmap cc 7 fader kick\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(0, &a).unwrap();
    c.load(1, &b).unwrap();
    let names: Vec<_> = c.tracks.iter().map(|t| (t.name.as_str(), t.slot)).collect();
    assert_eq!(names, [("kick", 0), ("bass", 1), ("b.kick", MAX_TRACKS)]);
    assert!(c.load(1, &a).is_err(), "même fichier sur les deux decks");
    // Le set du deck B porte des noms qualifiés : `mute b.kick` ne touche pas A.
    let sets: Vec<_> = rx.try_iter().filter_map(|m| if let Cmd::Load { deck, set } = m { Some((deck, set)) } else { None }).collect();
    assert_eq!(sets[1].0, 1);
    assert_eq!(sets[1].1.tracks[0].hash, name_hash("b.kick"));
    assert_eq!(sets[0].1.tracks[0].hash, name_hash("kick"));
    // L'affectation MIDI du deck B vise sa propre piste.
    c.on_midi(&[0xB0, 7, 0], &Shared::new());
    assert_eq!(c.faders.get("b.kick"), Some(&0.0));
    assert!(!c.faders.contains_key("kick"));
    c.mutes.insert("b.kick".into());
    c.eject(1);
    assert!(c.mutes.is_empty() && c.tracks.len() == 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scenes_et_casque() {
    let dir = std::env::temp_dir().join(format!("platine-scenes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.dj");
    std::fs::write(&a, "kick \"bd*4\"\nhats \"hh*8\"\nbass saw \"c2\"\nscene intro kick hats\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(0, &a).unwrap();
    let _ = rx.try_iter().count();
    c.scene("intro");
    assert!(c.mutes.contains("bass") && !c.mutes.contains("kick"));
    let queued: Vec<(u64, bool)> = rx.try_iter().filter_map(|m| if let Cmd::QueueMute { hash, on } = m { Some((hash, on)) } else { None }).collect();
    assert_eq!(queued.len(), 3);
    assert!(queued.contains(&(name_hash("bass"), true)) && queued.contains(&(name_hash("kick"), false)));
    c.scene("all");
    assert!(c.mutes.is_empty());
    c.scene("intor"); // faute de frappe : rien ne change
    assert!(c.mutes.is_empty());
    // Sans sortie casque, cue ne fait rien ; avec, deux appuis = on / off.
    c.cue("b");
    assert_eq!(c.cue, CueTarget::Off);
    c.cue_name = Some("casque".into());
    c.cue("kick");
    assert_eq!(c.cue, CueTarget::Track(name_hash("kick")));
    c.cue("kick");
    assert_eq!(c.cue, CueTarget::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tap_tempo() {
    assert_eq!(bpm_from_taps(&[0.0, 0.5, 1.0]), None, "il faut 4 frappes");
    let b = bpm_from_taps(&[0.0, 0.5, 1.01, 1.49, 2.0]).unwrap();
    assert!((b - 120.0).abs() < 1.5, "{b}");
    // Une frappe ratée (trop tôt) ne fausse pas le résultat.
    let b = bpm_from_taps(&[0.0, 0.484, 0.968, 1.2, 1.452, 1.936]).unwrap();
    assert!((b - 124.0).abs() < 1.0, "{b}");
}

#[test]
fn morceau_charge_et_analyse() {
    let dir = std::env::temp_dir().join(format!("platine-morceau-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("piste.wav");
    // 20 s de kick à 125 bpm, premier temps à 0.2 s.
    let spec = hound::WavSpec { channels: 2, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    let period = 60.0 / 125.0;
    for i in 0..44100 * 20 {
        let t = i as f64 / 44100.0 - 0.2;
        let ph = if t >= 0.0 { t % period } else { 1.0 };
        let x = if ph < 0.15 { (ph * 55.0 * std::f64::consts::TAU).sin() * (1.0 - ph / 0.15) } else { 0.0 };
        let s = (x * 20000.0) as i16;
        w.write_sample(s).unwrap();
        w.write_sample(s).unwrap();
    }
    w.finalize().unwrap();
    let (tx, rx) = mpsc::channel();
    let ctl = Arc::new(Mutex::new(Control::new(tx, false, Vec::new())));
    ctl.lock().unwrap().me = Arc::downgrade(&ctl);
    ctl.lock().unwrap().load(2, &wav).unwrap();
    assert!(ctl.lock().unwrap().media[2].as_ref().unwrap().loading);
    let player = rx.recv_timeout(Duration::from_secs(20)).ok().and_then(|m| if let Cmd::LoadPlayer { deck, player } = m { Some((deck, player)) } else { None });
    let (deck, player) = player.expect("le morceau arrive au moteur");
    assert_eq!(deck, 2);
    assert!((player.bpm - 125.0).abs() < 0.05, "tempo détecté : {}", player.bpm);
    assert!(((player.first_beat - 0.2) / period).fract().abs() < 0.03 || ((player.first_beat - 0.2) / period).fract() > 0.97, "grille : {}", player.first_beat);
    // Laisse le thread finir de mettre à jour le deck.
    for _ in 0..50 {
        if !ctl.lock().unwrap().media[2].as_ref().unwrap().loading {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let c = ctl.lock().unwrap();
    let m = c.media[2].as_ref().unwrap();
    assert!(!m.loading && (m.secs - 20.0).abs() < 0.01);
    // L'analyse est gardée : la prochaine fois, pas de nouvelle analyse.
    let canon = std::fs::canonicalize(&wav).unwrap();
    assert!(media::load_meta(&canon).is_some_and(|x| (x.bpm - m.meta.bpm).abs() < 1e-3));
    drop(c);
    media::forget_meta(&canon);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chargement_protege_et_deck_libre() {
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    let sh = Shared::new();
    let track = |name: &str| Some(TrackDeck { path: name.into(), name: name.into(), meta: media::Meta::default(), secs: 100.0, loading: false, wave: None, parts: None });
    assert_eq!(c.free_deck(&sh), Some(0), "A vide");
    c.media[0] = track("a.mp3");
    sh.test_playing(0, true);
    assert_eq!(c.free_deck(&sh), Some(1), "A joue : B");
    c.media[1] = track("b.mp3");
    sh.test_playing(1, true);
    assert_eq!(c.free_deck(&sh), Some(2), "A et B jouent : C");
    sh.test_playing(1, false);
    assert_eq!(c.free_deck(&sh), Some(1), "B est arrêté : on le remplace");
    // Un morceau qui joue n'est pas remplacé par erreur.
    let err = c.load_checked(0, Path::new("ailleurs.mp3"), &sh, false).unwrap_err();
    assert!(err.contains("pause a") && err.contains("load!"), "{err}");
    assert!(c.media[0].as_ref().is_some_and(|m| m.name == "a.mp3"));
}

#[test]
fn gain_automatique_et_reglage() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let meta = media::Meta { bpm: 128.0, gain_db: Some(-3.0), ..Default::default() };
    assert!((c.gain_for(&meta, 1) - 10f32.powf(-3.0 / 20.0)).abs() < 1e-6, "gain automatique");
    c.media[1] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta: meta.clone(), secs: 100.0, loading: false, wave: None, parts: None });
    c.set_trim(1, 1.0);
    assert!((c.gain_for(&meta, 1) - 10f32.powf(-2.0 / 20.0)).abs() < 1e-6, "automatique + réglage");
    assert!(rx.try_iter().any(|cmd| matches!(cmd, Cmd::Deck { deck: 1, op: DeckOp::Gain(g) } if (g - 10f32.powf(-0.1)).abs() < 1e-6)));
    c.set_autogain(false);
    assert!((c.gain_for(&meta, 1) - 10f32.powf(1.0 / 20.0)).abs() < 1e-6, "réglage seul");
    c.set_trim(1, 40.0);
    assert_eq!(c.trim[1], 12.0, "borné");
}

#[test]
fn sorties_retenues_et_changees_en_direct() {
    let s = SavedOutputs::parse("sortie=Haut-parleurs (Realtek)\ncasque=\n");
    assert_eq!(s.main.as_deref(), Some("Haut-parleurs (Realtek)"));
    assert_eq!(s.cue, None, "vide : pas de casque");
    let back = SavedOutputs::parse(&SavedOutputs { main: None, cue: Some("Casque USB".into()) }.text());
    assert_eq!((back.main, back.cue.as_deref()), (None, Some("Casque USB")));

    let (tx, _rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let (otx, orx) = mpsc::channel();
    ctl.lock().unwrap().out_tx = Some(otx);
    exec("casque a", &ctl, &tx, &sh);
    assert!(orx.try_recv().is_err(), "« casque a » : sûrement `cue a`, on ne touche pas aux sorties");
    exec("sortie 2", &ctl, &tx, &sh);
    exec("casque Casque USB", &ctl, &tx, &sh);
    exec("casque off", &ctl, &tx, &sh);
    exec("sortie défaut", &ctl, &tx, &sh);
    let got: Vec<OutReq> = orx.try_iter().collect();
    assert!(matches!(&got[..], [OutReq::Main(Some(a)), OutReq::Cue(Some(b)), OutReq::Cue(None), OutReq::Main(None)] if a == "2" && b == "Casque USB"));
}

#[test]
fn preparation_notes_tri_et_grille() {
    use crate::library::{Note, Sort};
    let notes = crate::library::parse_notes("4 2\tC:/m/a.mp3\n0 0\tC:/m/vide.mp3\nfaux\n9 3\tC:/m/b.mp3\n");
    assert_eq!(notes.len(), 2, "les notes vides et les lignes abîmées sont ignorées");
    assert_eq!(notes[Path::new("C:/m/b.mp3")], Note { stars: 5, energy: 3 }, "plafonné à 5");
    assert_eq!(crate::library::parse_notes(&crate::library::notes_text(&notes)), notes);

    let dir = std::env::temp_dir().join(format!("platine-notes-{}", std::process::id()));
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    c.notes_file = dir.join("notes.txt");
    let sh = Shared::new();
    let root = Path::new("C:/m");
    c.library = ["Calme.mp3", "Banger.mp3", "Moyen.mp3", "Rien.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
    c.apply_notes();
    let p = |i: usize, c: &Control| c.library[i].path.clone();
    c.set_note(&p(0, &c), Some(3), Some(1));
    c.set_note(&p(1, &c), Some(5), Some(5));
    c.set_note(&p(2, &c), Some(3), Some(3));
    c.set_note(&p(1, &c), None, Some(4));
    assert_eq!(c.library[1].note, Note { stars: 5, energy: 4 }, "l'énergie seule ne touche pas aux étoiles");
    let names = |v: Vec<usize>, c: &Control| v.iter().map(|&i| c.library[i].name.clone()).collect::<Vec<_>>();
    assert_eq!(names(c.browse("", Sort::Stars, &sh), &c), ["Banger", "Moyen", "Calme", "Rien"]);
    assert_eq!(names(c.browse("", Sort::Energy, &sh), &c), ["Banger", "Moyen", "Calme", "Rien"]);
    // Gardé dans le fichier, relu au prochain parcours de la bibliothèque.
    let mut again = Control::new(mpsc::channel().0, false, Vec::new());
    again.notes_file = c.notes_file.clone();
    again.library = c.library.iter().map(|e| crate::library::Entry::new(root, e.path.clone())).collect();
    again.apply_notes();
    assert_eq!(again.library[2].note, Note { stars: 3, energy: 3 });
    // Reclique sur la même valeur dans la fenêtre : 0 efface ; tout effacé, la ligne disparaît.
    c.set_note(&p(0, &c), Some(0), Some(0));
    assert!(!std::fs::read_to_string(&c.notes_file).unwrap().contains("Calme"));
    let _ = std::fs::remove_dir_all(&dir);

    // Grille corrigée sur un deck : la bibliothèque affiche aussitôt le nouveau tempo.
    let track = root.join("Test grille platine.mp3");
    c.library.push(crate::library::Entry::new(root, track.clone()));
    c.media[0] = Some(TrackDeck { path: track.clone(), name: "t".into(), meta: media::Meta { bpm: 64.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    c.grid(0, &["x2"], &sh);
    media::forget_meta(&track);
    assert_eq!(c.library.last().unwrap().bpm(), Some(128.0));
}

#[test]
fn rack_d_effets_en_console() {
    assert_eq!(fx_time(0.75), "3/4 temps");
    assert_eq!(fx_time(0.5), "1/2 temps");
    assert_eq!(fx_time(0.125), "1/8 temps");
    assert_eq!(fx_time(8.0), "8 temps");
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    exec("effet echo 0.6 1/2", &ctl, &tx, &sh);
    exec("effet reverb", &ctl, &tx, &sh);
    exec("effet phaser time 16", &ctl, &tx, &sh);
    exec("effet filtre on", &ctl, &tx, &sh);
    {
        let c = ctl.lock().unwrap();
        assert_eq!(c.mfx[0], (true, 0.6, 0.5));
        assert!(c.mfx[1].0, "reverb basculée");
        assert_eq!(c.mfx[2], (false, 0.5, 16.0), "la période ne met pas en marche");
        assert!(c.mfx[4].0);
    }
    exec("effet off", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().mfx.iter().all(|u| !u.0));
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(sent.iter().any(|m| matches!(m, Cmd::MasterFx { slot: 0, on: true, beats, .. } if *beats == 0.5)));
    assert!(matches!(sent.last(), Some(Cmd::MasterFx { on: false, .. })));
}

#[test]
fn boucles_et_sauts_reglables() {
    assert_eq!(beats_arg("1/4"), Some(0.25));
    assert_eq!(beats_arg("8"), Some(8.0));
    assert_eq!(beats_arg("0,5"), Some(0.5));
    assert_eq!(beats_arg("128"), None);
    assert_eq!(beats_arg("1/0"), None);
    assert_eq!(beats_label(0.25), "1/4");
    assert_eq!(beats_label(1.0), "1 temps");
    assert_eq!(beats_label(16.0), "16 temps");
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    exec("loopsize 1/2", &ctl, &tx, &sh);
    exec("jumpsize 32", &ctl, &tx, &sh);
    {
        let mut c = ctl.lock().unwrap();
        assert_eq!((c.loop_size, c.jump_size), (0.5, 32.0));
        c.media[0] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta: media::Meta { bpm: 128.0, ..Default::default() }, secs: 100.0, loading: false, wave: None, parts: None });
        // Sans boucle : ÷2 règle la taille de la prochaine.
        c.scale_loop(0, 0.5, &sh);
        assert_eq!(c.loop_size, 0.25);
    }
    rx.try_iter().count();
    exec("loop a", &ctl, &tx, &sh);
    exec("jump a -", &ctl, &tx, &sh);
    exec("loop a x2", &ctl, &tx, &sh);
    exec("loop a move -4", &ctl, &tx, &sh);
    let ops: Vec<DeckOp> = rx.try_iter().filter_map(|c| if let Cmd::Deck { deck: 0, op } = c { Some(op) } else { None }).collect();
    // Le moteur ne tourne pas : le deck ne boucle pas, donc x2 règle la taille et move ne fait rien.
    assert!(matches!(ops.as_slice(), [DeckOp::Loop(l), DeckOp::Jump(j)] if *l == 0.25 && *j == -32.0), "{ops:?}");
    assert_eq!(ctl.lock().unwrap().loop_size, 0.5);
}

#[test]
fn session_sauvee_et_reprise() {
    let dir = std::env::temp_dir().join(format!("platine-session-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wav = dir.join("Mon morceau.wav");
    let spec = hound::WavSpec { channels: 2, sample_rate: 44100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(&wav, spec).unwrap();
    for _ in 0..4410 {
        w.write_sample(0i16).unwrap();
        w.write_sample(0i16).unwrap();
    }
    w.finalize().unwrap();
    let wav = std::fs::canonicalize(&wav).unwrap();
    let sh = Shared::new();
    let mut a = Control::new(mpsc::channel().0, false, Vec::new());
    a.session_file = Some(dir.join("session.txt"));
    a.media[1] = Some(TrackDeck { path: wav.clone(), name: "Mon morceau".into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 0.1, loading: true, wave: None, parts: None });
    a.pending_seek[1] = Some(83.25);
    a.set_xf(0.3, 0.0);
    a.set_vol(1, 0.7);
    a.set_deck_eq(1, 0, 0.0);
    a.set_deck_filter(1, -0.25);
    a.keylock[1] = false;
    a.trim[1] = -2.5;
    a.echo[0] = 0.6;
    a.echo_beats[0] = 0.5;
    a.loop_size = 8.0;
    a.save_session(&sh);
    let text = std::fs::read_to_string(dir.join("session.txt")).unwrap();
    assert!(text.contains(&format!("track b 83.250 {}", wav.display())), "{text}");

    let mut b = Control::new(mpsc::channel().0, false, Vec::new());
    b.restore_session(&text);
    assert_eq!(b.xf, 0.3);
    assert_eq!((b.strips[1].vol, b.strips[1].eq[0], b.strips[1].filter), (0.7, 0.0, -0.25));
    assert!(!b.keylock[1] && b.keylock[0]);
    assert_eq!((b.trim[1], b.echo[0], b.echo_beats[0], b.loop_size), (-2.5, 0.6, 0.5, 8.0));
    // Le morceau se recharge, et retrouvera sa position une fois décodé.
    assert!(b.media[1].as_ref().is_some_and(|m| m.loading && m.path == wav));
    assert_eq!(b.pending_seek[1], Some(83.25));
    // Même état → rien de neuf à écrire.
    b.session_file = Some(dir.join("session.txt"));
    b.session_saved = b.session_text(&sh);
    assert_eq!(b.session_saved, text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn historique_de_la_soiree() {
    let dir = std::env::temp_dir().join(format!("platine-soiree-{}", std::process::id()));
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    c.tracklist.file = Some(dir.join("soiree.txt"));
    let sh = Shared::new();
    let meta = media::Meta { bpm: 126.0, key: Some("8A".into()), ..Default::default() };
    c.media[0] = Some(TrackDeck { path: "C:/m/Acid Rain.mp3".into(), name: "Acid Rain".into(), meta: meta.clone(), secs: 300.0, loading: false, wave: None, parts: None });
    c.media[1] = Some(TrackDeck { path: "C:/m/Deep.mp3".into(), name: "Deep".into(), meta, secs: 300.0, loading: false, wave: None, parts: None });
    sh.test_playing(0, true);
    sh.test_playing(1, true);
    // B joue mais au volume 0 (pré-écoute) : il ne compte pas.
    c.strips[1].vol = 0.0;
    for _ in 0..50 {
        c.tick(&sh, 0.5);
    }
    assert!(c.tracklist.played.is_empty(), "pas encore 30 s");
    for _ in 0..20 {
        c.tick(&sh, 0.5);
    }
    assert_eq!(c.tracklist.played.len(), 1, "noté une seule fois");
    assert_eq!(c.tracklist.played[0].name, "Acid Rain");
    assert!(c.tracklist.contains(Path::new("C:/m/Acid Rain.mp3")));
    assert!(std::fs::read_to_string(dir.join("soiree.txt")).unwrap().contains("Acid Rain  (126.0 bpm · 8A)"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transition_programmee() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let track = || Some(TrackDeck { path: "b.mp3".into(), name: "b".into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    assert!(!c.mix(0, 1, 8.0, &sh), "pas de morceau sur B");
    c.media[1] = track();
    assert!(!c.mix(0, 1, 8.0, &sh), "rien ne joue");
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    // Mesure 3, à moins d'un temps de la suivante : on part à la mesure 5 (temps 16).
    sh.test_pos(2.9);
    assert!(c.mix(0, 1, 8.0, &sh));
    assert!(!c.mix(0, 1, 8.0, &sh), "une seule à la fois");
    let cmds: Vec<Cmd> = rx.try_iter().collect();
    let at: Vec<(f64, Timed)> = cmds.iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((*beat, *what)) } else { None }).collect();
    assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Sync(true) })));
    assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Toggle })));
    assert!(cmds.iter().any(|c| matches!(c, Cmd::Deck { deck: 1, op: DeckOp::Eq(0, g) } if *g == 0.0)), "B entre sans basses");
    // A à gauche, B à droite : le crossfader fait le fondu.
    assert_eq!(
        at,
        [
            (16.0, Timed::Xfade { to: 1.0, bars: 8.0 }),
            (32.0, Timed::Deck(0, DeckOp::Eq(0, 0.0))),
            (32.0, Timed::Deck(1, DeckOp::Eq(0, 1.0))),
            (48.0, Timed::Deck(0, DeckOp::Pause)),
            (49.0, Timed::Deck(0, DeckOp::Eq(0, 1.0))),
        ]
    );
    assert_eq!(c.strips[1].eq[0], 0.0);
    // La console affichée suit le moteur.
    sh.test_pos(8.01);
    c.mix_tick(&sh);
    assert_eq!((c.strips[0].eq[0], c.strips[1].eq[0]), (0.0, 1.0), "basses échangées à mi-chemin");
    assert!(c.mixing.is_some());
    sh.test_pos(12.3);
    c.mix_tick(&sh);
    assert!(c.mixing.is_none(), "finie");
    assert_eq!((c.xf, c.strips[0].eq[0]), (1.0, 1.0));

    // Deux decks du même côté : fondu aux volumes, un pas par temps ; et `mix cancel`.
    c.strips[0].assign = SIDE_B;
    c.media[0] = track();
    sh.test_pos(20.0);
    assert!(c.mix(1, 0, 2.0, &sh));
    let at: Vec<(f64, Timed)> = rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect();
    let vols = at.iter().filter(|(_, w)| matches!(w, Timed::Deck(_, DeckOp::Vol(_)))).count();
    assert_eq!(vols, 2 * 8 + 1, "8 pas pour chacun, puis le volume de B revient");
    assert_eq!(at.iter().find(|(_, w)| matches!(w, Timed::Deck(1, DeckOp::Pause))).unwrap().0, 84.0 + 8.0);
    c.mix_cancel();
    assert!(c.mixing.is_none() && c.planned.is_empty());
    assert!(rx.try_iter().any(|c| matches!(c, Cmd::AtClear)));
    assert_eq!((c.strips[0].eq[0], c.strips[1].eq[0]), (1.0, 1.0));
}

/// Répéter une transition : elle est rejouée à blanc (rien n'est envoyé au moteur, la console
/// ne bouge pas), puis écrite en script `.mix` depuis l'état d'ici, prêt à rendre.
#[test]
fn repeter_la_transition() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    let mut c = ctl.lock().unwrap();
    c.media[0] = track("a");
    c.media[1] = track("b");
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    sh.test_pos(2.9);
    c.set_vol(0, 0.7);
    c.set_vol(1, 0.6);
    let _ = rx.try_iter().count();
    let strips = c.strips;
    let (src, secs) = c.rehearse_script("filtre", (Some(0), Some(1)), Some(4.0), &sh).expect("la transition est possible");
    assert_eq!(rx.try_iter().count(), 0, "rien n'est parti au moteur");
    assert!(c.mixing.is_none() && c.planned.is_empty(), "aucune transition en cours");
    assert!(c.strips.iter().zip(&strips).all(|(a, b)| a.vol == b.vol && a.eq == b.eq && a.filter == b.filter && a.assign == b.assign), "la console n'a pas bougé");
    assert!(src.contains("charge a \"a.mp3\"") && src.contains("charge b \"b.mp3\""), "{src}");
    assert!(src.find("play on").unwrap() < src.find("position 2.9").unwrap(), "repart d'ici, après le départ (qui remet l'horloge à zéro) : {src}");
    assert!(src.contains("à 16 "), "la transition part à la mesure 5 (temps 16) : {src}");
    assert!(src.trim_end().ends_with("fin"), "{src}");
    // Mesure 3 presque finie → départ temps 16, 4 mesures (fin temps 32), +2 mesures : 32 + 8 - 11,6 temps à 120 bpm.
    assert!((secs - (40.0 - 11.6) * 0.5).abs() < 0.2, "{secs}");
    assert!(crate::mixcode::parse(&src).is_ok(), "le script se relit");
    // Une transition impossible (pas de deck B prêt) : rien.
    c.media[1] = None;
    assert!(c.rehearse_script("fondu", (Some(0), Some(1)), None, &sh).is_none());
    assert!(c.mixing.is_none());
    // La vraie transition marche toujours ensuite.
    c.media[1] = track("b");
    assert!(c.transition("filtre", (Some(0), Some(1)), Some(4.0), &sh));
    assert!(c.mixing.is_some());
}

/// `pilote essai` : la transition prévue par le pilote, répétée depuis l'endroit où elle partira.
#[test]
fn pilote_essaie_sa_transition() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx.clone(), false, Vec::new());
    let sh = Shared::new();
    let track = |n: &str, bpm: f64| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm, ..Default::default() }, secs: 400.0, loading: false, wave: None, parts: None });
    c.media[0] = track("a", 124.0);
    c.media[1] = track("b", 128.0);
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    sh.test_secs(0, 30.0);
    sh.test_pos(2.9);
    // Pas de pilote, puis un pilote qui n'a encore rien décidé : rien à essayer.
    assert!(c.pilot_rehearse_script(&sh).is_none());
    c.pilot = Some(Pilot::new(crate::pilot::Style::Equilibre, c.tx.clone()));
    assert!(c.pilot_rehearse_script(&sh).is_none());
    let plan = |kind: &'static str, tempo_jump: bool| crate::pilot::Transition { kind, bars: 4.0, out_bar: 64, in_bar: 8, semis: 0, tempo_jump, why: "essai".into() };
    let next = |t| Some(NextUp { deck: 1, path: "b.mp3".into(), name: "b".into(), why: String::new(), request: None, plan: Some(t), start: Some(400.0) });
    c.pilot.as_mut().unwrap().next = next(plan("filtre", false));
    let _ = rx.try_iter().count();
    let (strips, xf) = (c.strips, c.xf);
    let (src, secs, what) = c.pilot_rehearse_script(&sh).expect("la transition prévue se répète");
    assert_eq!(rx.try_iter().count(), 0, "rien n'est parti au moteur");
    assert!(c.mixing.is_none() && c.strips == strips && c.xf == xf, "la console n'a pas bougé");
    assert!(c.pilot.as_ref().unwrap().next.as_ref().is_some_and(|n| n.start == Some(400.0)), "le plan du pilote non plus");
    assert!(what.contains("« a » → « b »") && what.contains("filtre sur 4 mesures") && what.contains("mesure 65") && what.contains("mesure 9"), "{what}");
    // Le morceau qui sort est placé pour atteindre sa mesure 65 (temps 256) au départ de la
    // transition (temps 16 du maître, dans 4,4 temps) ; celui qui entre attend sur sa mesure 9.
    let cue = |l: &str| -> (f64, String) {
        let line = src.lines().rev().find(|x| x.split_whitespace().skip(1).collect::<Vec<_>>().starts_with(&[l, "cue"])).unwrap_or_else(|| panic!("pas de cue {l} :\n{src}"));
        let w: Vec<&str> = line.split_whitespace().collect();
        (w[3].parse().unwrap(), w[4].to_string())
    };
    let (out_secs, out_play) = cue("a");
    assert!((out_secs - (256.0 - 4.4) * 60.0 / 124.0).abs() < 0.01 && out_play == "play", "{out_secs} {out_play}");
    let (in_secs, in_play) = cue("b");
    assert!((in_secs - 32.0 * 60.0 / 128.0).abs() < 0.01 && in_play == "stop", "{in_secs} {in_play}");
    assert!(src.contains("à 16 "), "la transition part à la prochaine mesure du maître : {src}");
    assert!((secs - (40.0 - 11.6) * 0.5).abs() < 0.2, "{secs}");
    assert!(crate::mixcode::parse(&src).is_ok(), "le script se relit");
    // Avec un saut de tempo prévu : le tempo du morceau qui entre est dans le script.
    c.pilot.as_mut().unwrap().next = next(plan("coupure", true));
    let (src, _, _) = c.pilot_rehearse_script(&sh).unwrap();
    assert!(src.lines().any(|l| l.contains("128") && (l.contains("tempo") || l.contains("rampe"))), "{src}");
    assert!(c.mixing.is_none());
    // Par la commande : sans rien de prévu, elle le dit et ne lance aucun rendu.
    c.pilot.as_mut().unwrap().next = None;
    let ctl = Mutex::new(c);
    exec("pilote essai", &ctl, &tx, &sh);
    assert!(!ctl.lock().unwrap().rehearse_busy.load(Ordering::SeqCst));
}

#[test]
fn transitions_en_un_geste() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
    {
        let mut c = ctl.lock().unwrap();
        c.media[0] = track("a");
        c.media[1] = track("b");
    }
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    sh.test_pos(2.9);
    exec("tr reverb", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().mixing.is_some(), "A joue, B est prêt : la reverb part de la console");
    let _ = at(&rx);
    // Mesure 3, presque finie : on part à la mesure 5 (temps 16). Écho : le dernier temps de A, puis B tombe sur le « 1 ».
    let mut c = ctl.lock().unwrap();
    c.mix_cancel();
    let _ = at(&rx);
    assert!(c.transition("echo", (None, None), None, &sh));
    let v = at(&rx);
    assert_eq!(v[0], (15.0, Timed::Deck(0, DeckOp::EchoOut)));
    assert!(v.contains(&(15.5, Timed::Deck(1, DeckOp::Toggle))), "B lancé un demi-temps avant, pour partir pile sur le temps 16");
    assert!(v.contains(&(16.0, Timed::Xfade { to: 1.0, bars: 0.0 })), "coupure nette au crossfader");
    assert!(!c.transition("frein", (None, None), None, &sh), "une seule à la fois");
    c.mix_cancel();
    let _ = rx.try_iter().count();

    // Frein : une mesure de freinage, puis B sur la mesure suivante.
    assert!(c.transition("brake", (Some(0), Some(1)), None, &sh));
    let v = at(&rx);
    assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Brake(4.0)))));
    assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))));
    assert_eq!(c.mixing, Some((0, 1, 16.0, 20.0)));
    c.mix_cancel();
    let _ = rx.try_iter().count();

    // Filtre sur 2 mesures : A monte en passe-haut, basses échangées à mi-chemin ; la console suit.
    assert!(c.transition("filtre", (None, Some(1)), Some(2.0), &sh));
    let v = at(&rx);
    assert!(v.contains(&(16.0, Timed::Xfade { to: 1.0, bars: 2.0 })));
    assert!(v.contains(&(24.0, Timed::Deck(0, DeckOp::Filter(0.85)))));
    assert!(v.contains(&(20.0, Timed::Deck(0, DeckOp::Eq(0, 0.0)))) && v.contains(&(20.0, Timed::Deck(1, DeckOp::Eq(0, 1.0)))));
    assert!(v.contains(&(24.0, Timed::Deck(0, DeckOp::Pause))) && v.contains(&(25.0, Timed::Deck(0, DeckOp::Filter(0.0)))));
    sh.test_pos(5.6);
    c.mix_tick(&sh);
    assert!(c.strips[0].filter > 0.5 && c.strips[1].eq[0] == 1.0);
    // Annulée en route : le filtre de A revient.
    c.mix_cancel();
    assert_eq!(c.strips[0].filter, 0.0);
    let _ = rx.try_iter().count();

    // Reverb : la reverb du master monte sur 1 mesure, puis s'arrête quand B entre.
    sh.test_pos(6.0);
    assert!(c.transition("reverb", (None, None), Some(1.0), &sh));
    let v = at(&rx);
    let rev: Vec<_> = v.iter().filter(|(_, w)| matches!(w, Timed::Mfx { slot: 1, .. })).collect();
    assert_eq!(rev.len(), 5, "4 temps qui montent, puis l'arrêt");
    assert!(matches!(rev[3], (b, Timed::Mfx { on: true, amt, .. }) if *b == 31.0 && *amt == 1.0));
    assert!(matches!(rev[4], (b, Timed::Mfx { on: false, .. }) if *b == 32.0));
    sh.test_pos(8.3);
    c.mix_tick(&sh);
    assert!(c.mixing.is_none() && !c.mfx[1].0 && c.strips[0].filter == 0.0, "finie, tout est rangé");
    drop(c);
    exec("tr nimporte", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().mixing.is_none());
}

#[test]
fn transitions_riches_et_annulees() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let track = |n: &str, bpm: f64| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
    let mut c = ctl.lock().unwrap();
    c.media[0] = track("a", 124.0);
    c.media[1] = track("b", 124.0);
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    sh.test_pos(2.9);
    let _ = rx.try_iter().count();
    // Départ à la mesure 5 (temps 16) pour toutes.
    let run = |c: &mut Control, kind: &str, bars: Option<f32>| -> Vec<(f64, Timed)> {
        assert!(c.transition(kind, (None, None), bars, &sh), "{kind}");
        let v = at(&rx);
        assert!(v.len() <= 256, "{kind} : {} actions, plus que le moteur n'en garde", v.len());
        c.mix_cancel();
        let rest: Vec<_> = rx.try_iter().collect();
        assert!(rest.iter().any(|x| matches!(x, Cmd::AtClear)), "{kind} : annulée, les actions datées partent");
        assert!(c.mixing.is_none());
        v
    };

    // Basses (8 mesures) : mi-volume, échange franc sur le « 1 » de la mesure 4 de la transition.
    let v = run(&mut c, "basses", None);
    assert!(v.contains(&(32.0, Timed::Deck(0, DeckOp::Eq(0, 0.0)))) && v.contains(&(32.0, Timed::Deck(1, DeckOp::Eq(0, 1.0)))));
    assert!(v.contains(&(48.0, Timed::Deck(0, DeckOp::Pause))));
    // Boucle (4 mesures) : 4 temps figés, puis 2.
    let v = run(&mut c, "boucle", None);
    assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Loop(4.0)))) && v.contains(&(24.0, Timed::Deck(0, DeckOp::LoopScale(0.5)))));
    assert!(v.contains(&(33.0, Timed::Deck(0, DeckOp::Loop(0.0)))), "la boucle est rendue après");
    // Roll : 1, ½, ¼, ⅛ de temps sur une mesure, puis le suivant sur le « 1 ».
    let v = run(&mut c, "roll", None);
    let rolls: Vec<_> = v.iter().filter_map(|(b, w)| if let Timed::Deck(0, DeckOp::Roll(r)) = w { Some((*b, *r)) } else { None }).collect();
    assert_eq!(&rolls[..5], &[(16.0, 1.0), (17.0, 0.5), (18.0, 0.25), (19.0, 0.125), (20.0, 0.0)]);
    assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))));
    // Hachage : gate en croches qui se renforce ; annulé en route, le gate est coupé.
    let v = run(&mut c, "hachage", None);
    assert!(v.contains(&(16.0, Timed::Deck(0, DeckOp::Fx { kind: 1, beats: 0.5, amt: 0.75 }))));
    assert!(v.contains(&(20.0, Timed::Deck(0, DeckOp::Fx { kind: 1, beats: 0.5, amt: 1.0 }))));
    // Jet : le flanger du master (emplacement 3) monte, puis revient comme avant à l'annulation.
    let before = c.mfx[3];
    let v = run(&mut c, "jet", None);
    assert!(v.iter().any(|(_, w)| matches!(w, Timed::Mfx { slot: 3, on: true, .. })));
    assert_eq!(c.mfx[3], before);
    // Pont sur 32 mesures, vers un morceau à 128 : keylock, le tempo glisse, sans dépasser le moteur.
    c.media[1] = track("b", 128.0);
    let v = run(&mut c, "pont", Some(32.0));
    assert!(v.contains(&(16.0, Timed::BpmRamp { bpm: 128.0, bars: 32.0 })));
    // Drop sans structure connue : il entre où il est, après une mesure de montée.
    let v = run(&mut c, "drop", None);
    assert!(v.contains(&(19.5, Timed::Deck(1, DeckOp::Toggle))) && v.contains(&(20.0, Timed::Deck(0, DeckOp::Pause))));
    // Auto : 124 → 128, c'est un pont.
    assert!(c.transition("auto", (None, None), None, &sh));
    assert!(at(&rx).iter().any(|(_, w)| matches!(w, Timed::BpmRamp { .. })));
    c.mix_cancel();
    assert!(transition_kind("hache").is_some() && transition_kind("bass").is_some(), "alias");
}

#[test]
fn tempo_regle_depuis_le_chiffre() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx.clone(), false, Vec::new());
    let sh = Shared::new();
    let track = |n: &str, bpm: f64| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    c.media[0] = track("a", 120.0);
    c.media[1] = track("b", 60.0);
    let _ = rx.try_iter().count();
    // Le chiffre du haut : le tempo de la soirée (120 au départ).
    c.set_tempo(None, 126.5, &sh);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Bpm { bpm, bars }) if bpm == 126.5 && bars == 0.0));
    // Deck libre : son pitch (+5 % sur un morceau à 120).
    sh.test_deck(0, 120.0, false, false);
    c.set_tempo(Some(0), 126.0, &sh);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Deck { deck: 0, op: DeckOp::Pitch(p) }) if (p - 0.05).abs() < 1e-6));
    // Deck synchronisé qui joue à moitié (60 sur 120) : 61 → la soirée passe à 122.
    sh.test_deck(1, 60.0, true, false);
    c.set_tempo(Some(1), 61.0, &sh);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Bpm { bpm, .. }) if (bpm - 122.0).abs() < 1e-3));
    // Un deck meneur au pitch entraîne la soirée : le chiffre du haut règle son pitch.
    sh.test_deck(0, 120.0, false, true);
    c.set_tempo(None, 108.0, &sh);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Deck { deck: 0, op: DeckOp::Pitch(p) }) if (p + 0.1).abs() < 1e-6));
    // Horloge MIDI externe : le tempo n'est pas à nous.
    sh.test_deck(0, 120.0, true, false);
    c.external = true;
    c.set_tempo(None, 130.0, &sh);
    assert!(rx.try_recv().is_err());
}

#[test]
fn ligne_remplacee_si_inchangee() {
    let src = "bpm 124\r\nkick \"bd*4\"\n\thats \"~ hh\"";
    assert_eq!(replace_line(src, 1, "kick \"bd*4\"", "kick \"bd ~ bd ~\"").as_deref(), Some("bpm 124\r\nkick \"bd ~ bd ~\"\n\thats \"~ hh\""));
    assert_eq!(replace_line(src, 0, "bpm 124", "bpm 126").as_deref(), Some("bpm 126\r\nkick \"bd*4\"\n\thats \"~ hh\""));
    // Vue code : tabulation = deux espaces ; la ligne vue n'est plus là → rien.
    assert!(replace_line(src, 2, "  hats \"~ hh\"", "  hats \"hh*8\"").is_some());
    assert!(replace_line(src, 1, "kick \"bd*2\"", "x").is_none());
    assert!(replace_line(src, 9, "", "x").is_none());
}

/// `script on` : l'état de départ puis chaque geste, dans un script qui se relit.
#[test]
fn le_mix_s_ecrit_en_code() {
    let dir = std::env::temp_dir().join(format!("platine-script-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let set = dir.join("jam.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(0, &set).unwrap();
    c.strips[1].vol = 0.7;
    let file = dir.join("soir.mix");
    let _ = rx.try_iter().count();
    assert_eq!(c.script_start(Some(file.clone()), &sh).unwrap(), file);
    assert!(c.script_start(None, &sh).is_err(), "un seul script à la fois");
    c.deck_cmd(0, DeckOp::Eq(0, 0.0));
    let _ = c.tx.send(Cmd::Xfade { to: 1.0, bars: 8.0 });
    assert_eq!(rx.try_iter().count(), 2, "le moteur reçoit les gestes");
    assert_eq!(c.script_stop(), Some(file.clone()));
    assert_eq!(c.script_stop(), None);
    let txt = std::fs::read_to_string(&file).unwrap();
    for want in ["tempo ", "position ", "code a \"", "          | kick \"bd*4\"", "b vol 0.7", "a eq 0 0", "xf 1 8", "play off", "fin"] {
        assert!(txt.contains(want), "« {want} » manque :\n{txt}");
    }
    let steps = crate::mixcode::parse(&txt).unwrap();
    assert!(steps.iter().any(|(_, s)| matches!(s, crate::mixcode::Step::Code { deck: 0, src, .. } if src.contains("bpm 120"))));
    assert!(matches!(steps.last(), Some((_, crate::mixcode::Step::End))));
    assert_eq!(c.last_script.as_deref(), Some(file.as_path()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Harmonie au clavier : une touche hors gamme joue la voisine, une touche en mode accords
/// joue son accord (et le relâchement arrête ces trois notes), un pad d'accord crée sa piste.
#[test]
fn clavier_joue_juste() {
    let dir = std::env::temp_dir().join(format!("platine-harm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let set = dir.join("jam.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(0, &set).unwrap();
    // Pad d'accord sans tonalité connue : la piste est créée, rien ne joue.
    c.keys_chord(0, 0, true, &sh);
    assert!(std::fs::read_to_string(&set).unwrap().contains("accords supersaw \"~\""));
    let _ = rx.try_iter().count();
    let live = |rx: &mpsc::Receiver<Cmd>| rx.try_iter().filter_map(|m| if let Cmd::Live { key, value, .. } = m { Some((key, value.is_some())) } else { None }).collect::<Vec<_>>();
    c.keys_harm(crate::clavier::Harm::Gamme, Some("Am"), &sh);
    c.key_note(61, 0.9, true, &sh);
    c.key_note(61, 0.0, false, &sh);
    assert_eq!(live(&rx), [(62, true), (62, false)], "do# → ré en la mineur");
    c.keys_harm(crate::clavier::Harm::Accords, Some("Am"), &sh);
    c.key_note(60, 0.9, true, &sh);
    c.key_note(60, 0.0, false, &sh);
    assert_eq!(live(&rx), [(60, true), (64, true), (67, true), (60, false), (64, false), (67, false)], "do majeur");
    c.keys_chord(0, 0, true, &sh);
    c.keys_chord(0, 0, false, &sh);
    assert_eq!(live(&rx), [(45, true), (48, true), (52, true), (45, false), (48, false), (52, false)], "la mineur, pad i");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Clavier : armer une piste (créée), enregistrer une boucle de 2 mesures, jouer des notes à
/// des positions connues ; à la fin du tour la prise est écrite dans le set. Sans clavier MIDI
/// (les notes arrivent par `key_note`), dans un dossier temporaire.
#[test]
fn clavier_enregistre_dans_le_set() {
    let dir = std::env::temp_dir().join(format!("platine-clavier-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let set = dir.join("jam.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(0, &set).unwrap();
    let lead = |set: &Path| crate::steps::rows(&std::fs::read_to_string(set).unwrap()).into_iter().find(|r| r.name == "lead").map(|r| r.pattern);
    c.keys_arm(0, "lead", Some("saw"));
    assert!(std::fs::read_to_string(&set).unwrap().contains("lead   saw \"~\""));
    assert_eq!(c.keys.as_ref().map(|k| k.slot), Some(1), "deuxième piste du deck A");
    c.keys_rec(2, &sh);
    assert!(c.keys.as_ref().unwrap().rec.is_none(), "pas d'enregistrement à l'arrêt");
    sh.running.store(true, Ordering::SeqCst);
    sh.test_pos(4.5);
    c.keys_rec(2, &sh);
    assert_eq!(c.keys.as_ref().unwrap().rec.as_ref().unwrap().start, 5.0, "à partir de la prochaine mesure");
    let _ = rx.try_iter().count();
    // Avant le départ : entendue, pas écrite.
    sh.test_pos(4.8);
    c.key_note(50, 0.8, true, &sh);
    c.key_note(50, 0.0, false, &sh);
    for (pos, key, on) in [(5.0, 60, true), (5.125, 60, false), (5.25, 64, true), (5.5, 64, false), (6.0, 67, true), (6.0, 71, true), (7.0, 67, false), (7.0, 71, false)] {
        sh.test_pos(pos);
        c.key_note(key, 0.9, on, &sh);
    }
    let live: Vec<(u8, bool)> = rx.try_iter().filter_map(|m| if let Cmd::Live { key, value, slot: 1, .. } = m { Some((key, value.is_some())) } else { None }).collect();
    assert_eq!(live.len(), 10, "chaque touche s'entend : {live:?}");
    assert_eq!(c.keys.as_ref().unwrap().rec.as_ref().unwrap().take.notes(), 4);
    // Pas encore la fin du tour : rien d'écrit.
    sh.test_pos(6.5);
    c.keys_tick(&sh);
    assert_eq!(lead(&set).as_deref(), Some("~"));
    sh.test_pos(6.85);
    c.keys_tick(&sh);
    let p = lead(&set).unwrap();
    assert_eq!(p, "<[c4 ~ e4 _ ~ ~ ~ ~] [g4,b4]>");
    // Effacer : la piste reprend son motif d'avant.
    c.keys_clear();
    assert_eq!(lead(&set).as_deref(), Some("~"));
    // Batterie : la touche joue le son de la piste.
    c.keys_rec_off();
    c.keys_arm(0, "kick", None);
    let _ = rx.try_iter().count();
    c.key_note(36, 1.0, true, &sh);
    assert!(matches!(rx.try_iter().next(), Some(Cmd::Live { slot: 0, value: Some(lang::Value::Drum(crate::voice::Drum::Bd)), .. })));
    c.keys_off();
    assert!(c.keys.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Un clic du séquenceur n'écrit pas un motif qui casserait le set ; un set déjà cassé se répare ;
/// et le clavier armé sur un motif avancé enregistre un vrai son, pas le nom de la piste.
#[test]
fn sequenceur_ne_casse_pas_le_set() {
    let dir = std::env::temp_dir().join(format!("platine-seq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let set = dir.join("monset.dj");
    let v1 = "bpm 120\nopen \"~ ~ oh ~\"\nhats \"[~ hh]*4\"\n";
    std::fs::write(&set, v1).unwrap();
    let (tx, _rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(0, &set).unwrap();
    let pas = |s: &str| (0..16).map(|i| (i == 6).then(|| s.to_string())).collect::<Vec<_>>();
    let e = c.steps_edit(0, false, "open", &pas("open")).unwrap_err();
    assert!(e.contains("rien n'est écrit") && e.contains("son inconnu 'open'"), "{e}");
    assert_eq!(std::fs::read_to_string(&set).unwrap(), v1);
    c.steps_edit(0, false, "open", &pas("oh")).unwrap();
    // Cassé à la main : le séquenceur peut le remettre d'aplomb.
    std::fs::write(&set, v1.replace("oh", "open")).unwrap();
    c.steps_edit(0, false, "open", &pas("oh")).unwrap();
    assert!(lang::parse(&std::fs::read_to_string(&set).unwrap(), Default::default()).is_ok());
    c.keys_arm(0, "hats", None);
    assert_eq!(c.keys.as_ref().unwrap().drum.as_ref().unwrap().1, "hh");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Séquenceur : sur le set qui joue, ou sur une copie chargée sur un deck libre (en face sur le
/// crossfader), réutilisée ensuite ; une nouvelle copie si la première a été éjectée.
#[test]
fn sequenceur_sur_le_set_ou_nouveau_set() {
    let dir = std::env::temp_dir().join(format!("platine-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let set = dir.join("monset.dj");
    let v1 = "bpm 120\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\n";
    std::fs::write(&set, v1).unwrap();
    let (tx, _rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(0, &set).unwrap();
    c.set_assign(0, SIDE_A);
    let mut steps: Vec<Option<String>> = (0..16).map(|i| (i % 4 == 0).then(|| "bd".to_string())).collect();
    steps[2] = Some("bd".into());
    let k = c.steps_edit(0, true, "kick", &steps).unwrap();
    assert_eq!(k, 1, "la copie sur le premier deck libre");
    assert_eq!(std::fs::read_to_string(&set).unwrap(), v1, "le set qui joue n'a pas changé");
    let copy = dir.join("monset (copie).dj");
    let cs = std::fs::read_to_string(&copy).unwrap();
    assert!(cs.contains("bd ~ bd ~ bd"), "{cs}");
    assert_eq!(c.decks[1].as_ref().unwrap().path, std::fs::canonicalize(&copy).unwrap());
    assert_eq!((c.strips[1].assign, c.strips[1].vol), (SIDE_B, 1.0), "en face sur le crossfader");
    // Deuxième coup : la même copie.
    steps[6] = Some("bd".into());
    assert_eq!(c.steps_edit(0, true, "kick", &steps).unwrap(), 1);
    assert!(!dir.join("monset (copie 2).dj").exists());
    let kick = |p: &Path| crate::steps::rows(&std::fs::read_to_string(p).unwrap()).into_iter().find(|r| r.name == "kick").and_then(|r| crate::steps::to_steps(&r.pattern));
    assert_eq!(kick(&copy), Some(steps.clone()), "la copie a les deux coups");
    // Sur le set : c'est l'original qui change.
    assert_eq!(c.steps_edit(0, false, "kick", &steps).unwrap(), 0);
    assert_ne!(std::fs::read_to_string(&set).unwrap(), v1);
    // Copie éjectée : une nouvelle, numérotée.
    c.eject(1);
    assert_eq!(c.steps_edit(0, true, "kick", &steps).unwrap(), 1);
    assert!(dir.join("monset (copie 2).dj").exists());
    // Sans deck libre : refusé, rien n'est écrit.
    for d in 2..DECKS {
        let f = dir.join(format!("autre{d}.dj"));
        std::fs::write(&f, v1).unwrap();
        c.load(d, &f).unwrap();
    }
    c.eject(1);
    c.load(1, &dir.join("autre2.dj")).unwrap_err();
    let f1 = dir.join("autre1.dj");
    std::fs::write(&f1, v1).unwrap();
    c.load(1, &f1).unwrap();
    assert!(c.steps_edit(0, true, "kick", &steps).unwrap_err().contains("aucun deck libre"));
    assert!(!dir.join("monset (copie 3).dj").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Variations : en mémoire, juste avant la mesure, sans toucher au fichier ni à l'historique ;
/// retour au code, ou variation gardée. Morphing : un pas par mesure jusqu'au set d'arrivée.
#[test]
fn variations_et_morphing_en_direct() {
    let dir = std::env::temp_dir().join(format!("platine-varie-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.dj"), dir.join("b.dj"));
    let va = "bpm 120\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\nhats \"~ hh ~ hh ~ hh ~ hh ~ hh ~ hh ~ hh ~ hh\"\n";
    std::fs::write(&a, va).unwrap();
    std::fs::write(&b, "bpm 124\nkick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\npad saw \"c3 ~ ~ ~ ~ ~ ~ ~ eb3 ~ ~ ~ ~ ~ ~ ~\"\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(0, &a).unwrap();
    c.load(1, &b).unwrap();
    let sh = Shared::new();
    sh.running.store(true, Ordering::SeqCst);
    let loads = |rx: &Receiver<Cmd>| rx.try_iter().filter_map(|m| if let Cmd::Load { deck: 0, set } = m { Some(set) } else { None }).collect::<Vec<_>>();
    let _ = loads(&rx);
    sh.test_pos(2.1);
    c.varie(0, 0.5, 4, &sh);
    c.tick(&sh, 0.0);
    assert!(loads(&rx).is_empty(), "rien avant la fin de la mesure");
    sh.test_pos(2.9);
    c.tick(&sh, 0.0);
    assert_eq!(loads(&rx).len(), 1, "la variation part juste avant la mesure");
    let v = c.varies[0].as_ref().unwrap();
    assert_ne!(v.playing, va);
    assert!(!v.last.is_empty());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), va, "le fichier ne change pas");
    assert_eq!(c.decks[0].as_ref().unwrap().history.len(), 1, "ni l'historique");
    // Le code de passage est connu du deck : la vue code montre ce qui joue, et le dit.
    let passing = |c: &Control| c.decks[0].as_ref().unwrap().passing.as_ref().map(|p| (p.src.clone(), p.label.clone()));
    assert_eq!(passing(&c), Some((v.playing.clone(), "variation 1".to_string())));
    c.tick(&sh, 0.0);
    assert!(loads(&rx).is_empty(), "une seule par période");
    c.varie_stop(0, false);
    assert_eq!(loads(&rx).len(), 1, "retour au code");
    assert!(c.varies[0].is_none());
    assert_eq!(passing(&c), None, "le code du fichier joue : plus de code de passage");
    // Ce qu'un texte pas encore enregistré jouera : ses pistes, à leur ligne.
    let lines: Vec<(usize, String)> = c.preview_set_src(0, &format!("// essai\n{va}clap \"~ cp\"\n")).into_iter().map(|(l, t)| (l, t.name.clone())).collect();
    assert_eq!(lines, [(2, "kick".to_string()), (3, "hats".to_string()), (4, "clap".to_string())]);
    assert!(c.preview_set_src(0, "kick \"bd").is_empty(), "un code qui ne se lit pas : rien");
    c.varie(0, 0.5, 4, &sh);
    sh.test_pos(3.9);
    c.tick(&sh, 0.0);
    let kept = c.varies[0].as_ref().unwrap().playing.clone();
    c.varie_stop(0, true);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), kept, "variation gardée dans le fichier");
    assert_eq!(c.decks[0].as_ref().unwrap().history.len(), 2);
    assert_eq!(passing(&c), None, "gardée : c'est maintenant le code du fichier");
    std::fs::write(&a, va).unwrap();
    c.reload(false);
    let _ = loads(&rx);
    // Morphing de A vers le set de B en 2 mesures.
    sh.test_pos(5.2);
    c.morph_start(0, "b", 2, &sh);
    c.tick(&sh, 0.0);
    assert!(loads(&rx).is_empty());
    sh.test_pos(5.92);
    c.tick(&sh, 0.0);
    let half = loads(&rx);
    assert_eq!(half.len(), 1, "premier pas");
    assert_eq!(passing(&c).map(|p| p.1), Some("morphing vers le set de B · 50 %".to_string()));
    sh.test_pos(6.92);
    c.tick(&sh, 0.0);
    let end = loads(&rx);
    assert_eq!(end.len(), 1, "dernier pas");
    assert!(c.morph.is_none(), "fini");
    assert!(end[0].tracks.iter().any(|t| t.name == "pad"), "A joue le set de B");
    assert!(!end[0].tracks.iter().any(|t| t.name == "hats"));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), va);
    assert_eq!(passing(&c).map(|p| p.1), Some("le set de B (morphing fini)".to_string()));
    c.reload(true);
    assert_eq!(passing(&c), None, "`reload` : le code du fichier revient");
    // Pistes verrouillées : un nom inconnu est refusé, avec les pistes du deck.
    c.reload(false);
    let _ = loads(&rx);
    assert!(!c.track_lock(0, &["kik"], true));
    assert!(c.track_locks[0].is_empty());
    assert!(c.track_lock(0, &["kick", "hats"], true));
    assert!(c.track_lock(0, &["kick"], true), "deux fois : sans doublon");
    assert_eq!(c.track_locks[0], ["kick", "hats"]);
    // Tout ce qui varie est verrouillé : les variations ne partent pas.
    c.varie(0, 0.5, 1, &sh);
    assert!(c.varies[0].is_none());
    // Les charlestons libérés : eux seuls varient, le kick reste celui du fichier.
    assert!(c.track_lock(0, &["hats"], false));
    assert!(!c.track_lock(0, &["hats"], false), "déjà libre");
    c.varie(0, 1.0, 1, &sh);
    for bar in 8..14 {
        sh.test_pos(bar as f64 + 0.95);
        c.tick(&sh, 0.0);
        let v = c.varies[0].as_ref().unwrap();
        assert!(v.playing.contains("kick \"bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~ bd ~ ~ ~\"\n"), "mesure {bar} : {}", v.playing);
        assert_ne!(v.playing, va, "mesure {bar} : les charlestons varient");
    }
    // Verrouillés en route : plus rien à varier, le code du fichier revient.
    assert!(c.track_lock(0, &["hats"], true));
    let _ = loads(&rx);
    sh.test_pos(14.95);
    c.tick(&sh, 0.0);
    assert_eq!(c.varies[0].as_ref().unwrap().playing, va);
    assert_eq!(loads(&rx).len(), 1, "le code du fichier est renvoyé une fois");
    sh.test_pos(15.95);
    c.tick(&sh, 0.0);
    assert!(loads(&rx).is_empty());
    c.varie_stop(0, false);
    let _ = loads(&rx);
    // Morphing avec le kick et les charlestons verrouillés : ils restent ceux de A jusqu'au bout.
    sh.test_pos(20.2);
    c.morph_start(0, "b", 2, &sh);
    sh.test_pos(20.92);
    c.tick(&sh, 0.0);
    sh.test_pos(21.92);
    c.tick(&sh, 0.0);
    let steps = loads(&rx);
    assert_eq!(steps.len(), 2);
    assert!(c.morph.is_none());
    for s in &steps {
        assert!(s.tracks.iter().any(|t| t.name == "hats"), "les charlestons verrouillés ne partent pas");
    }
    assert!(steps[1].tracks.iter().any(|t| t.name == "pad"), "le reste du set de B est arrivé");
    assert!((steps[1].bpm - 124.0).abs() < 1e-3);
    // Par les commandes, et le verrou tombe avec l'éjection.
    let ctl = Mutex::new(c);
    let tx = mpsc::channel().0;
    exec("varie a libre", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().track_locks[0].is_empty());
    exec("morph a verrou kick", &ctl, &tx, &sh);
    exec("varie a verrou hats", &ctl, &tx, &sh);
    exec("varie a libre kick", &ctl, &tx, &sh);
    let mut c = ctl.into_inner().unwrap();
    assert_eq!(c.track_locks[0], ["hats"]);
    assert!(c.morph.is_none() && c.varies[0].is_none(), "« verrou » n'est pris ni pour un set d'arrivée ni pour un réglage");
    c.eject(0);
    assert!(c.track_locks[0].is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Montée : calée pour finir sur le prochain drop du morceau, code sur un deck libre muet
/// jusqu'au départ, passe-haut qui monte sur le morceau, silence du dernier temps, tout revient
/// au drop ; le deck du code s'éjecte à la fin de la mesure du drop.
#[test]
fn montee_jusqu_au_drop() {
    use crate::structure::{Part, Section, Structure};
    let dir = std::env::temp_dir().join(format!("platine-montee-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    // Un set ailleurs (D) : les sets écrits vont dans son dossier, jamais chez l'utilisateur.
    let other = dir.join("autre.dj");
    std::fs::write(&other, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(3, &other).unwrap();
    let parts = Structure { bars: 32, sections: vec![Section { bar: 0, bars: 16, part: Part::Main }, Section { bar: 16, bars: 16, part: Part::Drop }] };
    let meta = media::Meta { bpm: 120.0, ..Default::default() };
    c.media[0] = Some(TrackDeck { path: dir.join("a.wav"), name: "a".into(), meta, secs: 64.0, loading: false, wave: None, parts: Some(Arc::new(parts)) });
    let sh = Shared::new();
    sh.running.store(true, Ordering::SeqCst);
    sh.test_deck(0, 120.0, true, true);
    sh.test_secs(0, 16.0);
    sh.test_pos(10.0);
    c.set_vol(0, 0.9);
    let _ = rx.try_iter().count();
    assert!(c.montee(Some(0), 4, &sh));
    let m = c.montee.as_ref().unwrap();
    assert_eq!((m.deck, m.drop), (1, 72.0), "le drop du morceau (mesure 16) tombe au temps 72 du maître");
    let file = dir.join("montée — a.dj");
    let src = std::fs::read_to_string(&file).unwrap();
    assert!(c.decks[1].as_ref().is_some_and(|f| f.error.is_none()), "{src}");
    assert_eq!(c.strips[1].assign, THRU);
    let all: Vec<Cmd> = rx.try_iter().collect();
    let at = |d: usize, f: &dyn Fn(&DeckOp) -> bool| all.iter().filter_map(|m| if let Cmd::At { beat, what: Timed::Deck(k, op) } = m { (*k == d && f(op)).then_some(*beat) } else { None }).collect::<Vec<_>>();
    assert_eq!(at(1, &|o| matches!(o, DeckOp::Vol(v) if *v > 0.5)), [56.0], "le code s'entend à partir du départ");
    let filt = at(0, &|o| matches!(o, DeckOp::Filter(x) if *x > 0.0));
    assert_eq!((filt.first(), filt.len()), (Some(&56.0), 16), "le passe-haut monte sur les 16 temps");
    assert_eq!(at(0, &|o| matches!(o, DeckOp::Vol(v) if *v == 0.0)), [71.0], "silence du dernier temps");
    assert_eq!(at(0, &|o| matches!(o, DeckOp::Vol(v) if (*v - 0.9).abs() < 1e-6)), [72.0], "tout revient au drop");
    assert!(!c.montee(Some(0), 4, &sh), "une seule à la fois");
    sh.test_pos(18.0);
    c.tick(&sh, 0.0);
    assert!(c.montee.is_some());
    sh.test_pos(18.995);
    c.tick(&sh, 0.0);
    assert!(c.montee.is_none() && c.decks[1].is_none(), "le code s'éjecte après le drop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Le style choisit parmi tes transitions celles qui sont possibles (pas de stems sans stems).
#[test]
fn style_choisit_comme_toi() {
    let mut c = test_control(&[]);
    let sh = Shared::new();
    assert!(c.style_pick(&sh, 0, 1).is_none(), "rien d'appris : rien d'imposé");
    c.style = Some(crate::style::Profile { kinds: vec![("stems".into(), 9, 8.0), ("filtre".into(), 1, 4.0)], scripts: 1, on: true });
    for _ in 0..5 {
        assert_eq!(c.style_pick(&sh, 0, 1), Some(("filtre", 4.0, 100)), "sans stems, seulement le filtre");
    }
    sh.test_stems(0, [1.0; 4]);
    sh.test_stems(1, [1.0; 4]);
    let picks: Vec<&str> = (0..10).filter_map(|_| c.style_pick(&sh, 0, 1)).map(|p| p.0).collect();
    assert_eq!(picks.iter().filter(|k| **k == "stems").count(), 9, "{picks:?}");
    c.style.as_mut().unwrap().on = false;
    assert!(c.style_pick(&sh, 0, 1).is_none());
}

/// Pont codé : de A (qui joue) vers B (en pause), écrit à côté du set chargé, joué sur le deck
/// libre, muet au départ et hors crossfader ; accord pivot quand les tonalités se heurtent ;
/// annulation. Tout dans un dossier temporaire (rien de l'utilisateur).
#[test]
fn pont_code_entre_deux_morceaux() {
    let dir = std::env::temp_dir().join(format!("platine-pont-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let mut c = ctl.lock().unwrap();
    // 32 mesures à 120 bpm, 8 kHz, un kick à chaque temps ; A en 8A (la mineur), B en 3A (si bémol mineur).
    let (sr, frames) = (8000.0f32, 64 * 8000usize);
    let kick: Vec<i16> = (0..frames).flat_map(|f| {
        let k = f % 4000;
        let x = if k < 1600 { 0.8 * (-(k as f32) / 400.0).exp() * (std::f32::consts::TAU * 55.0 * k as f32 / sr).sin() } else { 0.0 };
        [(x * 32767.0) as i16; 2]
    }).collect();
    for (d, name, key) in [(0usize, "a", "8A"), (1, "b", "3A")] {
        let path = dir.join(format!("{name}.wav"));
        let meta = media::Meta { bpm: 120.0, key: Some(key.into()), ..Default::default() };
        c.media[d] = Some(TrackDeck { path: path.clone(), name: name.into(), meta, secs: 64.0, loading: false, wave: None, parts: None });
        let stems = media::Stems { data: [vec![0; frames * 2], kick.clone(), vec![0; frames * 2]] };
        c.sound[d] = Some(Sound { path, audio: Arc::new(media::Audio { data: vec![0.0; frames * 2], sr }), stems: Some(Arc::new(stems)) });
    }
    let set = dir.join("set.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(2, &set).unwrap();
    // Rien à faire sans deck libre pour le code, ni quand B joue déjà.
    sh.running.store(true, Ordering::SeqCst);
    sh.test_deck(0, 120.0, true, true);
    sh.test_stems(0, [1.0; 4]);
    sh.test_stems(1, [1.0; 4]);
    sh.test_secs(0, 9.0);
    sh.test_pos(4.5);
    c.set_vol(0, 0.9);
    let _ = rx.try_iter().count();
    c.bridge(Some(0), Some(1), 8, &sh);
    assert!(c.mixing.is_some(), "le pont part");
    let file = dir.join("a → b (pont codé).dj");
    let src = std::fs::read_to_string(&file).unwrap();
    assert!(src.starts_with("// Pont codé par Platine : « a » (deck A) → « b » (deck B), 8 mesures."), "{src}");
    assert!(src.contains("accord pivot f3'7"), "8A et 3A se heurtent : dominante de si bémol (fa 7) — {src}");
    assert!(src.contains("bpm 120.00"));
    assert!(src.contains("kick ") && src.contains("bd"), "{src}");
    assert!(src.contains("bass   saw \"") && src.contains("f2"), "la basse sur la fondamentale du pivot : {src}");
    assert!(src.contains("f3'7"), "l'accord pivot dans la piste d'accords : {src}");
    let f = c.decks[3].as_ref().expect("le pont sur le deck libre (D)");
    assert_eq!(f.path, std::fs::canonicalize(&file).unwrap());
    assert!(f.error.is_none(), "{:?}", f.error);
    assert_eq!(c.strips[3].assign, THRU, "le code ne dépend pas du crossfader");
    // Départ : A est au temps 18, le premier « 1 » de phrase à au moins une mesure est le temps 32.
    let (a, b, p, end) = c.mixing.unwrap();
    assert_eq!((a, b, p, end), (0, 1, 32.0, 64.0));
    let all: Vec<Cmd> = rx.try_iter().collect();
    let vols = |d: usize| all.iter().filter_map(|m| if let Cmd::At { beat, what: Timed::Deck(k, DeckOp::Vol(v)) } = m { (*k == d).then_some((*beat, *v)) } else { None }).collect::<Vec<_>>();
    assert!(vols(3).contains(&(32.0, 0.0)) && vols(3).contains(&(40.0, 0.8)), "le code monte sur deux mesures : {:?}", vols(3));
    assert!(vols(3).contains(&(64.0, 0.0)), "puis s'efface à la fin : {:?}", vols(3));
    assert!(vols(0).contains(&(48.0, 0.0)), "A s'efface jusqu'à la moitié : {:?}", vols(0));
    assert!(vols(1).contains(&(48.0, 0.0)) && vols(1).iter().any(|(t, v)| *t == 56.0 && *v > 0.4), "B entre à la moitié : {:?}", vols(1));
    assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(1, DeckOp::Toggle) } if *beat == 47.5)), "B lancé pile à la moitié");
    assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(0, DeckOp::Pause) } if *beat == 48.0)), "A s'arrête à la moitié");
    assert!(all.iter().filter(|m| matches!(m, Cmd::At { .. })).count() <= crate::engine::AT_MAX);
    // Un deuxième pont pendant le premier : refusé.
    c.bridge(Some(0), Some(1), 8, &sh);
    assert_eq!(c.mixing.map(|m| m.2), Some(32.0));
    // Annulé : A et B retrouvent leur volume, le code continue (on le dit).
    let _ = rx.try_iter().count();
    c.mix_cancel();
    assert!(c.bridge.is_none() && c.mixing.is_none());
    let back: Vec<Cmd> = rx.try_iter().collect();
    assert!(back.iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Vol(v) } if (*v - 0.9).abs() < 1e-6)));
    assert!(back.iter().any(|m| matches!(m, Cmd::Deck { deck: 1, op: DeckOp::Vol(v) } if *v >= 0.5)));
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Capture vers un set, mashup, transcription, et action qui attend des stems — sur deux
/// morceaux fabriqués (aucun fichier de l'utilisateur touché : tout va dans un dossier temporaire).
#[test]
fn capture_mashup_et_transcription() {
    let dir = std::env::temp_dir().join(format!("platine-remix-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let mut c = ctl.lock().unwrap();
    // 16 mesures à 120 bpm (32 s), 8 kHz : A chante (voix 0,25) sur un kick à chaque temps, B n'a pas de voix.
    let (sr, frames) = (8000.0f32, 32 * 8000usize);
    let kick: Vec<i16> = (0..frames).flat_map(|f| {
        let k = f % 4000;
        let x = if k < 1600 { 0.8 * (-(k as f32) / 400.0).exp() * (std::f32::consts::TAU * 55.0 * k as f32 / sr).sin() } else { 0.0 };
        [(x * 32767.0) as i16; 2]
    }).collect();
    for (d, name, key, voice) in [(0usize, "a", "8A", 8192i16), (1, "b", "3A", 0)] {
        let path = dir.join(format!("{name}.wav"));
        let meta = media::Meta { bpm: 120.0, key: Some(key.into()), ..Default::default() };
        c.media[d] = Some(TrackDeck { path: path.clone(), name: name.into(), meta, secs: 32.0, loading: false, wave: None, parts: None });
        let stems = media::Stems { data: [vec![voice; frames * 2], kick.clone(), vec![0; frames * 2]] };
        c.sound[d] = Some(Sound { path, audio: Arc::new(media::Audio { data: vec![0.5; frames * 2], sr }), stems: Some(Arc::new(stems)) });
        sh.test_stems(d, [1.0; 4]);
    }
    let set = dir.join("set.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\n").unwrap();
    c.load(2, &set).unwrap();
    // Horloge figée : le test ne dépend plus de la vitesse de la machine.
    sh.test_freeze_clock();
    sh.running.store(true, Ordering::SeqCst);
    sh.test_deck(0, 120.0, true, true);
    sh.test_stems(0, [1.0; 4]);
    sh.test_secs(0, 9.0);
    sh.test_pos(4.5);
    let _ = rx.try_iter().count();

    // Capture de la voix de A vers le set : sample + piste ajoutée, le set se recompile.
    c.capture(0, 4, Some("voix"), CaptureTo::Set, &sh);
    let src = std::fs::read_to_string(&set).unwrap();
    assert!(src.contains("voixa  \"voixa\" slow 4 stretch 4"), "{src}");
    let wav = hound::WavReader::open(dir.join("samples").join("voixa.wav")).unwrap();
    assert_eq!(wav.duration(), 8 * 8000, "4 mesures à 120 bpm = 8 s");
    let first: f32 = hound::WavReader::open(dir.join("samples").join("voixa.wav")).unwrap().samples::<f32>().next().unwrap().unwrap();
    assert!((first - 0.25).abs() < 1e-3, "la voix seule : {first}");
    let f = c.decks[2].as_ref().unwrap();
    assert!(f.error.is_none(), "{:?}", f.error);
    assert!(f.tracks.iter().any(|t| t.name == "c.voixa"));
    // Une deuxième capture ne réutilise pas le nom.
    c.capture(0, 4, Some("voix"), CaptureTo::Set, &sh);
    assert!(std::fs::read_to_string(&set).unwrap().contains("voixa2 \"voixa2\""));

    // Mashup automatique : A chante, donc la voix vient de A ; B part sur la prochaine phrase de A.
    let _ = rx.try_iter().count();
    c.mashup(None, None, &sh);
    assert_eq!(c.mashup, Some((0, 1)));
    let all: Vec<Cmd> = rx.try_iter().collect();
    let stems = |d: usize| all.iter().filter_map(|m| if let Cmd::Deck { deck, op: DeckOp::Stem(k, g) } = m { (*deck == d).then_some((*k, *g)) } else { None }).collect::<Vec<_>>();
    assert_eq!(stems(0), [(0, 1.0), (1, 0.0), (2, 0.0), (3, 0.0)], "A : la voix seule");
    assert_eq!(stems(1), [(0, 0.0), (1, 1.0), (2, 1.0), (3, 1.0)], "B : l'instru");
    assert!(all.iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Transpose(1) })), "8A monté d'un demi-ton sur 3A");
    assert!(c.keylock[0], "la voix garde sa hauteur");
    // A est au temps 18 de sa grille : prochaine phrase au temps 32, soit 14 temps plus loin (maître : 18 → 32,
    // lancé un demi-temps avant).
    assert!(all.iter().any(|m| matches!(m, Cmd::At { beat, what: Timed::Deck(1, DeckOp::Toggle) } if (31.45..31.55).contains(beat))), "{:?}", all.iter().filter_map(|m| if let Cmd::At { beat, .. } = m { Some(*beat) } else { None }).collect::<Vec<_>>());
    c.mashup_off();
    assert_eq!(rx.try_iter().filter(|m| matches!(m, Cmd::Deck { op: DeckOp::Stem(_, g), .. } if *g == 1.0)).count(), 8);
    assert!(c.mashup.is_none());

    // Transcription : le kick de A, écrite à côté du set, chargée sur le deck libre (D).
    // (Horloge du maître arrêtée : dans le test, la position du morceau ne la suit pas.)
    sh.running.store(false, Ordering::SeqCst);
    c.transcribe(0, 4, &sh);
    let file = dir.join("a (transcrit).dj");
    let src = std::fs::read_to_string(&file).unwrap();
    assert!(src.contains("kick   \"bd*4\""), "{src}");
    assert_eq!(c.decks[3].as_ref().map(|f| f.path.clone()), Some(std::fs::canonicalize(&file).unwrap()));
    assert!(c.decks[3].as_ref().unwrap().error.is_none());

    // Sans stems : l'action attend, puis part dès qu'ils sont là ; abandonnée si le morceau change.
    let sh2 = Shared::new();
    c.after_stems.push(AfterStems { need: vec![(0, dir.join("a.wav"))], then: Then::Capture(Capture { deck: 0, start: 16.0, bars: 4, gains: Some(([1.0, 0.0, 0.0, 0.0], "voix")), to: CaptureTo::Set }) });
    c.after_stems_tick(&sh2);
    assert_eq!(c.after_stems.len(), 1, "pas encore de stems sur le moteur : on attend");
    sh2.test_stems(0, [1.0; 4]);
    c.after_stems_tick(&sh2);
    assert!(c.after_stems.is_empty());
    assert!(std::fs::read_to_string(&set).unwrap().contains("voixa3"));
    c.after_stems.push(AfterStems { need: vec![(0, dir.join("autre.wav"))], then: Then::Transcribe { deck: 0, start: 0.0, bars: 4 } });
    c.after_stems_tick(&sh2);
    assert!(c.after_stems.is_empty(), "morceau changé : abandonnée");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transition_par_stems() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let track = |n: &str| Some(TrackDeck { path: format!("{n}.mp3").into(), name: n.into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect() };
    let mut c = ctl.lock().unwrap();
    c.media[0] = track("a");
    c.media[1] = track("b");
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    sh.test_pos(2.9);
    let _ = rx.try_iter().count();
    // Sans stems sur le deck qui entre : refusé, rien n'est programmé.
    assert!(!c.transition("stems", (None, None), None, &sh));
    assert!(c.mixing.is_none());
    sh.test_stems(0, [1.0; 4]);
    sh.test_stems(1, [1.0; 4]);
    let _ = rx.try_iter().count();
    // 8 mesures depuis le temps 16 : basse du suivant au temps 24, mélodie à 32, voix à 40, fin à 48.
    assert!(c.transition("stems", (None, None), None, &sh));
    let all: Vec<Cmd> = rx.try_iter().collect();
    let now: Vec<_> = all.iter().filter_map(|m| if let Cmd::Deck { deck: 1, op: DeckOp::Stem(k, g) } = m { Some((*k, *g)) } else { None }).collect();
    assert_eq!(now, [(0, 0.0), (1, 1.0), (2, 0.0), (3, 0.0)], "il entre par sa batterie seule");
    let v: Vec<(f64, Timed)> = all.into_iter().filter_map(|c| if let Cmd::At { beat, what } = c { Some((beat, what)) } else { None }).collect();
    for want in [(24.0, Timed::Deck(1, DeckOp::Stem(2, 1.0))), (24.0, Timed::Deck(0, DeckOp::Eq(0, 0.0))), (32.0, Timed::Deck(1, DeckOp::Stem(3, 1.0))), (32.0, Timed::Deck(0, DeckOp::Stem(1, 0.0))), (40.0, Timed::Deck(1, DeckOp::Stem(0, 1.0))), (40.0, Timed::Deck(0, DeckOp::Stem(0, 0.0))), (48.0, Timed::Deck(0, DeckOp::Pause)), (49.0, Timed::Deck(0, DeckOp::Stem(1, 1.0)))] {
        assert!(v.contains(&want), "{want:?} manque");
    }
    // Annulée : les stems des deux decks reviennent.
    c.mix_cancel();
    let back: Vec<_> = rx.try_iter().filter_map(|m| if let Cmd::Deck { deck, op: DeckOp::Stem(k, g) } = m { Some((deck, k, g)) } else { None }).collect();
    assert_eq!(back.len(), 8);
    assert!(back.iter().all(|(_, _, g)| *g == 1.0));
    // Auto entre deux morceaux séparés, même tempo et même tonalité : couche par couche.
    assert!(c.transition("auto", (None, None), None, &sh));
    assert!(at(&rx).iter().any(|(_, w)| matches!(w, Timed::Deck(1, DeckOp::Stem(0, 1.0)))));
    c.mix_cancel();
}

#[test]
fn file_d_attente_ordonnee_et_gardee() {
    let dir = std::env::temp_dir().join(format!("platine-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mk = |n: &str| {
        let p = dir.join(format!("{n}.mp3"));
        std::fs::write(&p, b"x").unwrap();
        // Comme la bibliothèque et les listes : chemins canoniques.
        std::fs::canonicalize(&p).unwrap()
    };
    let (p1, p2, p3) = (mk("Lent 8A"), mk("Proche 9A"), mk("Loin 3B"));
    let (tx, _rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.queue_file = dir.join("file-attente.m3u8");
    let sh = Shared::new();
    let entry = |p: &Path, bpm: f64, key: &str| {
        let mut e = crate::library::Entry::new(&dir, p.to_path_buf());
        e.meta = Some(media::Meta { bpm, key: Some(key.into()), ..Default::default() });
        e
    };
    c.library = vec![entry(&p1, 100.0, "8A"), entry(&p2, 125.0, "9A"), entry(&p3, 140.0, "3B")];
    c.queue_add(&p3);
    c.queue_add(&p1);
    c.queue_add(&p2);
    c.queue_add(&p2);
    assert_eq!(c.queue.len(), 3, "pas de doublon");
    c.queue_move(2, 0);
    assert_eq!(c.queue, [p2.clone(), p3.clone(), p1.clone()]);
    // Ce qui joue : 124 bpm en 8A → le plus proche d'abord, et la suite enchaîne de proche en proche.
    c.media[0] = Some(TrackDeck { path: dir.join("joue.mp3"), name: "joue".into(), meta: media::Meta { bpm: 124.0, key: Some("8A".into()), ..Default::default() }, secs: 300.0, loading: false, wave: None, parts: None });
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    c.queue_order(&sh);
    assert_eq!(c.queue[0], p2, "même tempo, tonalité voisine");
    // Gardée sur disque, relue au démarrage.
    let mut again = Control::new(mpsc::channel().0, false, Vec::new());
    again.queue_file = c.queue_file.clone();
    again.queue_load();
    assert_eq!(again.queue, c.queue);
    // Un fichier disparu est sauté ; le suivant va sur le deck demandé.
    std::fs::remove_file(&p2).unwrap();
    c.queue_remove(5);
    assert_eq!(c.queue.len(), 3);
    let before = c.queue.clone();
    let ok = c.queue_next(Some(1), &sh);
    assert!(!c.queue.contains(&p2), "introuvable : retiré");
    if ok {
        assert_eq!(c.queue.len(), 1, "le suivant chargé sort de la file");
        assert_eq!(c.media[1].as_ref().map(|m| m.path.clone()), Some(before[1].clone()));
    }
    c.queue_clear();
    assert!(c.queue.is_empty() && !c.queue_next(None, &sh));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn code_du_set_dans_la_fenetre() {
    let dir = std::env::temp_dir().join(format!("platine-code-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("b.dj");
    std::fs::write(&a, "kick \"bd*4\"\nhats \"hh*8\"\nscene intro kick\n").unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.load(1, &a).unwrap();
    // Vérifié sans être joué : pistes et remarques, ou la ligne fautive.
    assert_eq!(c.check_set_src(1, "kick \"bd*4\"\nbass saw \"c2\"\n").unwrap().0, 2);
    assert_eq!(c.check_set_src(1, "kick \"bd*4\"\nkick zzz\n").unwrap_err().line, 2);
    assert_eq!(c.decks[1].as_ref().unwrap().history.len(), 1, "vérifier ne change rien");
    // Enregistré : le fichier est écrit et la nouvelle version entre.
    c.save_set_src(1, "kick \"bd*4\"\nhats \"hh*8\"\nclap \"~ cp\"\nscene intro kick\nscene full kick hats clap\n").unwrap();
    let f = c.decks[1].as_ref().unwrap();
    assert_eq!((f.history.len(), f.tracks.len(), f.scenes.len()), (2, 3, 2));
    assert!(std::fs::read_to_string(&a).unwrap().contains("clap"));
    // Une erreur est gardée pour la fenêtre, l'ancienne version reste.
    c.save_set_src(1, "kick \"bd*4\"\nkick zzz\n").unwrap();
    let f = c.decks[1].as_ref().unwrap();
    assert!(f.error.as_deref().is_some_and(|e| e.starts_with("ligne 2")));
    assert_eq!(f.tracks.len(), 3);
    c.save_set_src(1, "kick \"bd*4\"\nhats \"hh*8\"\nscene intro kick\n").unwrap();
    assert!(c.decks[1].as_ref().unwrap().error.is_none(), "corrigée : l'erreur disparaît");
    // Scène du deck B, puis « tout » sur ce deck seulement.
    c.scene("b.intro");
    assert!(c.mutes.contains("b.hats"));
    let _ = rx.try_iter().count();
    c.scene_all_deck(1);
    assert!(c.mutes.is_empty() && c.scene.is_none());
    assert_eq!(rx.try_iter().filter(|m| matches!(m, Cmd::QueueMute { on: false, .. })).count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plan_de_soiree_et_sequenceur() {
    let dir = std::env::temp_dir().join(format!("platine-plan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, _rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.queue_file = dir.join("file.m3u8");
    c.plan_file = dir.join("plan.txt");
    let sh = Shared::new();
    let root = Path::new("C:/m");
    c.library = (0..30)
        .map(|i| {
            let mut e = crate::library::Entry::new(root, root.join(format!("t{i}.mp3")));
            e.meta = Some(media::Meta { bpm: 118.0 + i as f64 * 0.4, key: Some("8A".into()), secs: Some(320.0), ..Default::default() });
            e.note.energy = (1 + i % 5) as u8;
            e
        })
        .collect();
    assert!(!c.plan_build(60.0, crate::plan::Curve::Montee, Some("nulle"), &sh), "liste inconnue");
    assert!(c.plan_build(60.0, crate::plan::Curve::Plateau, None, &sh));
    let p = c.plan.as_ref().unwrap();
    assert_eq!(p.items.len(), 15, "60 min de morceaux joués 4 min chacun");
    assert!(p.started.is_none(), "rien ne joue : il démarrera avec le premier morceau");
    assert_eq!(c.queue.len(), 15, "la file suit le plan");
    let st = c.plan_status(&sh).unwrap();
    assert_eq!((st.elapsed, st.delta), (0.0, None));
    let mut again = Control::new(mpsc::channel().0, false, Vec::new());
    again.plan_file = c.plan_file.clone();
    again.plan_load();
    assert_eq!(again.plan.as_ref().unwrap().items, c.plan.as_ref().unwrap().items);
    // Le premier morceau joue : le plan démarre, dans les temps.
    let first = c.plan.as_ref().unwrap().items[0].path.clone();
    c.media[0] = Some(TrackDeck { path: first, name: "t".into(), meta: media::Meta { bpm: 120.0, ..Default::default() }, secs: 320.0, loading: false, wave: None, parts: None });
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    c.plan_tick(&sh);
    let st = c.plan_status(&sh).unwrap();
    assert_eq!(st.index, Some(0));
    assert!(st.delta.is_some_and(|d| d.abs() < 5.0));
    assert_eq!(delta_text(-400.0), "en avance de 7 min → laisse respirer les morceaux");
    assert_eq!(fmt_minutes(3900.0), "1 h 05");
    c.plan_off();
    assert!(c.plan.is_none() && !c.plan_file.exists());

    // Séquenceur : un pas allumé réécrit le motif dans le fichier.
    let set = dir.join("s.dj");
    std::fs::write(&set, "kick \"bd*4\" gain 1\nhats \"[~ hh]*4\"\n").unwrap();
    c.load(1, &set).unwrap();
    let mut st = crate::steps::to_steps("bd*4").unwrap();
    st[14] = Some("bd".into());
    c.write_steps(1, "kick", &st).unwrap();
    assert!(std::fs::read_to_string(&set).unwrap().starts_with("kick \"bd ~ bd ~ bd ~ bd bd\" gain 1\n"));
    assert_eq!(c.decks[1].as_ref().unwrap().history.len(), 2, "nouvelle version jouée");
    assert!(c.write_steps(1, "hats", &st).is_err(), "motif avancé : laissé au code");
    assert!(c.write_steps(1, "clap", &st).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pilote_automatique() {
    use crate::structure::{Part, Section, Structure};
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let parts = Arc::new(Structure {
        sections: vec![
            Section { bar: 0, bars: 16, part: Part::Intro },
            Section { bar: 16, bars: 64, part: Part::Main },
            Section { bar: 80, bars: 16, part: Part::Outro },
        ],
        bars: 96,
    });
    let track = |name: &str, bpm: f64| {
        let secs = 96.0 * 4.0 * 60.0 / bpm;
        Some(TrackDeck {
            path: format!("{name}.mp3").into(),
            name: name.into(),
            meta: media::Meta { bpm, key: Some("8A".into()), ..Default::default() },
            secs,
            loading: false,
            wave: None,
            parts: Some(parts.clone()),
        })
    };
    c.media[0] = track("A", 124.0);
    c.media[1] = track("B", 126.0);
    sh.running.store(true, Ordering::SeqCst);
    sh.test_playing(0, true);
    // Le mix s'écrit en script (en mémoire : rien sur le disque) : les décisions du pilote y sont notées.
    *c.tx.journal.lock().unwrap() = Some(crate::mixcode::Journal::new("pilote.mix".into()));
    c.pilot_set(true, &sh);
    let at = |rx: &mpsc::Receiver<Cmd>| -> Vec<(f64, Timed)> { rx.try_iter().filter_map(|m| if let Cmd::At { beat, what } = m { Some((beat, what)) } else { None }).collect() };
    // Il garde le morceau posé sur B et décide : fondu de 16 mesures au début de l'outro (mesure 81, temps 320).
    {
        let n = c.pilot.as_ref().unwrap().next.as_ref().unwrap();
        assert_eq!(n.why, "posé par toi");
        let t = n.plan.as_ref().unwrap();
        assert_eq!((t.kind, t.bars, t.out_bar), ("fondu", 16.0, 80));
        assert_eq!(n.start, Some(320.0));
    }
    let _ = rx.try_iter().count();
    // Trop tôt : rien. Une mesure avant : la transition part pile au temps 320, avec l'écho sur la fin.
    sh.test_pos(70.0);
    c.pilot_tick(&sh, 0.1);
    assert!(c.mixing.is_none());
    sh.test_pos(79.2);
    c.pilot_tick(&sh, 0.1);
    assert_eq!(c.mixing, Some((0, 1, 320.0, 384.0)));
    let v = at(&rx);
    assert!(v.contains(&(320.0, Timed::Xfade { to: 1.0, bars: 16.0 })));
    assert!(v.contains(&(380.0, Timed::Deck(0, DeckOp::Echo { send: 0.35, fb: 0.45, beats: 0.75 }))), "animation : écho sur la sortie");
    assert!(c.pilot.as_ref().unwrap().next.is_none());
    // Finie : le tempo glisse vers celui de B.
    sh.test_pos(96.5);
    c.mix_tick(&sh);
    assert!(c.mixing.is_none());
    let _ = rx.try_iter().count();
    sh.test_playing(0, false);
    sh.test_playing(1, true);
    c.media[0] = None;
    c.pilot_tick(&sh, 0.1);
    let glide: Vec<(f32, f32)> = rx.try_iter().filter_map(|m| if let Cmd::Bpm { bpm, bars } = m { Some((bpm, bars)) } else { None }).collect();
    assert_eq!(glide.len(), 1);
    assert_eq!(glide[0].0, 126.0);
    assert!(glide[0].1 >= 4.0);

    // Un morceau à 174 bpm posé sur A : écho, et le tempo saute quand il entre.
    c.media[0] = track("C", 174.0);
    sh.test_pos(97.0);
    c.pilot_tick(&sh, 0.1);
    {
        let t = c.pilot.as_ref().unwrap().next.as_ref().unwrap().plan.clone().unwrap();
        assert_eq!((t.kind, t.tempo_jump, t.in_bar), ("echo", true, 16));
    }
    let start = c.pilot.as_ref().unwrap().next.as_ref().unwrap().start.unwrap();
    let _ = rx.try_iter().count();
    sh.test_pos((start - 3.0) / 4.0);
    c.pilot_tick(&sh, 0.1);
    let v = at(&rx);
    assert!(v.contains(&(start, Timed::Bpm(174.0))), "{v:?}");
    assert!(v.contains(&(start - 1.0, Timed::Deck(1, DeckOp::EchoOut))));
    // `pilote ?` et off.
    c.pilot_show(&sh);
    c.pilot_set(false, &sh);
    assert!(c.pilot.is_none());
    // Le script : chaque décision à son instant, avec sa raison, et il se relit sans elles.
    let script = c.tx.journal.lock().unwrap().take().unwrap().text("", true);
    let notes: Vec<&str> = script.lines().filter(|l| l.contains("// pilote : ")).collect();
    assert!(notes[0].contains("aux commandes"), "{script}");
    assert!(notes.iter().any(|l| l.contains("« A » → « B » : fondu sur 16 mesures")), "la transition et sa raison : {script}");
    assert!(notes.iter().any(|l| l.contains("le tempo glisse")), "{script}");
    assert!(notes.last().unwrap().contains("coupé"), "{script}");
    let fondu = script.lines().position(|l| l.contains("fondu sur 16 mesures")).unwrap();
    assert!(script.lines().skip(fondu).any(|l| l.contains("à 320 xf 1 16")), "la décision est notée avant les gestes qu'elle annonce : {script}");
    let steps = crate::mixcode::parse(&script).expect("le script se relit");
    assert_eq!(steps.len(), script.lines().count() - notes.len(), "les notes ne sont pas rejouées");
    assert!(crate::timeline::Timeline::parse(&script).events().iter().all(|(_, e)| !e.starts_with("//")), "la timeline ne les prend pas pour des gestes");
}

#[test]
fn key_sync_sur_le_morceau_qui_joue() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let track = |key: &str| Some(TrackDeck {
        path: format!("{key}.mp3").into(),
        name: key.into(),
        meta: media::Meta { bpm: 124.0, key: Some(key.into()), ..Default::default() },
        secs: 300.0,
        loading: false,
        wave: None,
        parts: None,
    });
    c.media[0] = track("8A");
    c.media[1] = track("3A");
    c.key_match(1, &sh);
    assert_eq!(c.semis[1], 0, "rien ne joue : rien à quoi s'accorder");
    sh.test_playing(0, true);
    c.key_match(1, &sh);
    assert_eq!(c.semis[1], -1, "3A (Bbm) un demi-ton plus bas = 8A (Am)");
    assert_eq!(c.deck_key(1).unwrap().camelot(), "8A");
    assert!(rx.try_iter().any(|m| matches!(m, Cmd::Deck { deck: 1, op: DeckOp::Transpose(-1) })));
    // Les suggestions comparent à la tonalité entendue.
    assert_eq!(c.mix_target(&sh).unwrap().1.key.unwrap().camelot(), "8A");
    // Encore : retour à l'origine.
    c.key_match(1, &sh);
    assert_eq!(c.semis[1], 0);
    // Déjà compatible : on ne touche à rien.
    c.media[1] = track("9A");
    c.key_match(1, &sh);
    assert_eq!(c.semis[1], 0);
    c.transpose(1, 9);
    assert_eq!(c.semis[1], 6, "limité à ±6");
}

#[test]
fn cues_automatiques_sur_les_emplacements_libres() {
    use crate::structure::{Part, Section, Structure};
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let sec = |bar, bars, part| Section { bar, bars, part };
    // 120 bpm : une mesure = 2 s.
    let parts = Structure { bars: 64, sections: vec![sec(0, 8, Part::Intro), sec(8, 24, Part::Main), sec(32, 8, Part::Break), sec(40, 24, Part::Drop)] };
    let mut meta = media::Meta { bpm: 120.0, ..Default::default() };
    meta.hot[0] = Some(5.0); // le tien, sur l'emplacement 1
    c.media[0] = Some(TrackDeck { path: "a.mp3".into(), name: "a".into(), meta, secs: 128.0, loading: false, wave: None, parts: Some(Arc::new(parts)) });
    assert_eq!(c.place_auto_cues(0), 4);
    assert_eq!(c.auto_cues[0][0], None, "l'emplacement 1 reste le tien");
    assert_eq!(c.auto_cues[0][1], Some((0.0, Part::Intro)));
    assert_eq!(c.auto_cues[0][4], Some((80.0, Part::Drop)));
    let l = |p: Part| p.label();
    assert_eq!(c.cues_line(0), format!("1 ★ {} · 2 {} {} · 3 {} {} · 4 {} {} · 5 {} {}", clock(5.0), l(Part::Intro), clock(0.0), l(Part::Main), clock(16.0), l(Part::Break), clock(64.0), l(Part::Drop), clock(80.0)));
    // `hot A 5` saute au drop, sans rien écrire.
    c.hot(0, 5, &sh);
    assert!(rx.try_iter().any(|m| matches!(m, Cmd::Deck { deck: 0, op: DeckOp::Cue { secs, play: true } } if secs == 80.0)));
    assert_eq!(c.media[0].as_ref().unwrap().meta.hot[4], None, "jamais dans le cache du morceau");
    // Au chargement d'un autre morceau, ils disparaissent avec lui.
    c.auto_cues[0] = [None; 8];
    assert_eq!(c.cues_line(0), format!("1 ★ {}", clock(5.0)));
}

#[test]
fn crossfader_centre_pour_l_entree() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.strips[1].assign = SIDE_B;
    assert!(c.center_for_input(1), "crossfader sur A : l'entrée (côté B) serait muette");
    assert_eq!(c.xf, 0.5);
    assert!(rx.try_iter().any(|m| matches!(m, Cmd::Xfade { to, bars } if to == 0.5 && bars == 0.0)));
    assert!(!c.center_for_input(1), "déjà audible : on ne touche à rien");
    c.set_xf(1.0, 0.0);
    assert!(!c.center_for_input(1), "crossfader sur B : l'entrée s'entend déjà");
    c.strips[2].assign = THRU;
    c.set_xf(0.0, 0.0);
    assert!(!c.center_for_input(2), "hors crossfader : toujours audible");
}

#[test]
fn demandes_du_public_dans_la_console() {
    let (tx, _rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    let sh = Shared::new();
    let root = Path::new("/m");
    c.library = vec![crate::library::Entry::new(root, root.join("Deadmau5 - Strobe.mp3"))];
    // Sur ce PC seulement (pas de pare-feu à ouvrir pendant les tests).
    c.crowd = Some(crate::demandes::Server::start(false, 18_191).unwrap());
    let board = c.crowd.as_ref().unwrap().board.clone();
    let ip = std::net::IpAddr::from([192, 168, 1, 7]);
    board.lock().unwrap().ask(ip, "strobe deadmau5", None, std::time::Instant::now(), "23:00:00");
    c.crowd_tick(&sh);
    let found = board.lock().unwrap().get(1).unwrap().found.clone();
    assert_eq!(found.as_deref(), Some(root.join("Deadmau5 - Strobe.mp3").as_path()));
    assert!(board.lock().unwrap().news.is_empty(), "annoncée une fois");
    // Passée 30 s dans la salle : cochée sur la page.
    c.tracklist.played.push(crate::session::Played { at: "23:10:00".into(), deck: 0, path: root.join("Deadmau5 - Strobe.mp3"), name: "Deadmau5 - Strobe".into(), bpm: 128.0, key: None });
    c.crowd_tick(&sh);
    assert!(board.lock().unwrap().get(1).unwrap().played);
    c.crowd_do("#1", "del", None, &sh);
    assert!(board.lock().unwrap().reqs.is_empty());
}

#[test]
fn automix_sur_l_outro() {
    use crate::structure::{Part, Section, Structure};
    let sec = |bar, bars, part| Section { bar, bars, part };
    // 120 bpm : une mesure = 2 s ; outro de 24 mesures à partir de la mesure 96 (192 s), fin à 240 s.
    let parts = Structure { bars: 120, sections: vec![sec(0, 16, Part::Intro), sec(16, 80, Part::Main), sec(96, 24, Part::Outro)] };
    let track = |parts: Option<Structure>| TrackDeck {
        path: "a.mp3".into(),
        name: "a".into(),
        meta: media::Meta { bpm: 120.0, ..Default::default() },
        secs: 240.0,
        loading: false,
        wave: None,
        parts: parts.map(Arc::new),
    };
    let m = track(Some(parts));
    assert!(automix_plan(&m, 180.0, 16.0, None).is_none(), "trop tôt");
    let (bars, why) = automix_plan(&m, 191.5, 16.0, None).unwrap();
    assert_eq!(bars, 16.0);
    assert!(why.contains("outro"), "{why}");
    // Le suivant a une intro de 8 mesures : la transition dure 8 mesures.
    let next = Structure { bars: 100, sections: vec![sec(0, 8, Part::Intro), sec(8, 92, Part::Main)] };
    assert_eq!(automix_plan(&m, 191.5, 16.0, Some(&next)).unwrap().0, 8.0);
    // Sans structure : on attend la fin (16 mesures + 12 temps avant).
    let plain = track(None);
    assert!(automix_plan(&plain, 191.5, 16.0, None).is_none());
    let (bars, why) = automix_plan(&plain, 202.0, 16.0, None).unwrap();
    assert_eq!(bars, 16.0);
    assert!(why.contains("fin"));
    // Très près de la fin : transition raccourcie.
    assert_eq!(automix_plan(&plain, 230.0, 16.0, None).unwrap().0, 2.0);
}

#[test]
fn listes_dans_la_bibliotheque() {
    let dir = std::env::temp_dir().join(format!("platine-crates-{}", std::process::id()));
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    let sh = Shared::new();
    let root = Path::new("C:/musique");
    c.library = ["Techno/Acid Rain.mp3", "House/Acid House.mp3", "House/Deep.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
    let soiree = crate::library::Crate { file: dir.join("Soirée.m3u8"), ..crate::library::Crate::new("Soirée") };
    c.crates.push(soiree);
    let (deep, rain) = (c.library[2].path.clone(), c.library[0].path.clone());
    c.crate_add("soiree", &deep);
    c.crate_add("soi", &rain);
    c.crate_add("soiree", &rain);
    assert_eq!(c.crates[0].paths, [deep.clone(), rain.clone()], "sans doublon, nom sans accent ou début");
    assert_eq!(c.crate_cur, "Soirée");
    // @liste : seulement ses morceaux, dans l'ordre de la liste ; et la recherche dedans.
    let names = |v: Vec<usize>, c: &Control| v.into_iter().map(|i| c.library[i].name.clone()).collect::<Vec<_>>();
    assert_eq!(names(c.browse("@soiree", crate::library::Sort::Name, &sh), &c), ["Deep", "Acid Rain"]);
    assert_eq!(names(c.browse("@soiree acid", crate::library::Sort::Name, &sh), &c), ["Acid Rain"]);
    assert!(c.browse("@inconnue", crate::library::Sort::Name, &sh).is_empty());
    assert_eq!(c.browse("acid", crate::library::Sort::Name, &sh).len(), 2);
    c.crate_remove("Soirée", &deep);
    assert_eq!(c.crates[0].paths, [rain]);
    assert!(std::fs::read_to_string(dir.join("Soirée.m3u8")).unwrap().contains("Acid Rain.mp3"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recherche_numerotee() {
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    let root = Path::new("C:/musique");
    c.library = ["Techno/Acid Rain.mp3", "House/Acid House.mp3", "House/Deep.mp3"].iter().map(|f| crate::library::Entry::new(root, root.join(f))).collect();
    c.find("acid", &Shared::new());
    assert_eq!(c.found.len(), 2);
    assert!(c.found[0].ends_with("Acid Rain.mp3"));
}

#[test]
fn tags_des_fichiers_et_tempo_depuis_la_liste() {
    use crate::library::{Entry, FileTags};
    let dir = std::env::temp_dir().join(format!("platine-fichiers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("01 - piste.mp3"), dir.join("autre.mp3"));
    std::fs::write(&a, [0u8; 100]).unwrap();
    std::fs::write(&b, [0u8; 50]).unwrap();
    let fresh = || vec![Entry::new(&dir, a.clone()), Entry::new(&dir, b.clone())];
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    assert!(c.file_tags_file.as_os_str().is_empty(), "pendant les tests, jamais le vrai fichier");
    c.library = fresh();
    // Rien de lu encore : tout est à lire, avec la taille de chaque fichier.
    assert_eq!(c.apply_file_tags(), [(a.clone(), 100), (b.clone(), 50)]);
    c.file_tags_file = dir.join("fichiers.txt");
    let mills = FileTags { artist: Some("Jeff Mills".into()), title: Some("The Bells".into()), genre: Some("Techno".into()), ..Default::default() };
    c.store_file_tags(vec![(a.clone(), 100, mills.clone()), (b.clone(), 50, FileTags::default())], true);
    assert_eq!(c.library[0].label(), "Jeff Mills — The Bells");
    assert_eq!(c.library[1].label(), "autre");
    assert!(std::fs::read_to_string(&c.file_tags_file).unwrap().contains("Jeff Mills"));
    let sh = Shared::new();
    c.find("mills", &sh);
    assert_eq!(c.found, std::slice::from_ref(&a), "l'artiste se cherche");
    // Une autre soirée : repris du fichier, plus rien à lire ; un fichier qui a changé de taille est relu.
    let mut c2 = Control::new(mpsc::channel().0, false, Vec::new());
    c2.file_tags_file = c.file_tags_file.clone();
    c2.library = fresh();
    assert!(c2.apply_file_tags().is_empty());
    assert_eq!(c2.library[0].file, Some(mills.clone()));
    assert_eq!(c2.library[1].file, None, "lu, sans tag : pas relu pour autant");
    std::fs::write(&b, [0u8; 60]).unwrap();
    c2.library = fresh();
    assert_eq!(c2.apply_file_tags(), [(b.clone(), 60)]);

    // Tempo corrigé depuis la liste, sans charger le morceau.
    assert!(!c.fix_tempo(&a, "x2"), "pas encore analysé : rien à corriger");
    media::save_meta(&a, &media::Meta { bpm: 70.0, first_beat: 0.5, key: Some("8A".into()), ..Default::default() });
    c.library = fresh();
    assert_eq!(c.library[0].bpm(), Some(70.0));
    assert!(c.fix_tempo(&a, "x2"));
    assert_eq!(c.library[0].bpm(), Some(140.0));
    let m = media::load_meta(&a).unwrap();
    assert_eq!((m.bpm, m.first_beat, m.manual, m.key.as_deref()), (140.0, 0.5, true, Some("8A")), "seul le tempo change ; la grille est tenue pour corrigée à la main");
    assert!(c.fix_tempo(&a, "/2"));
    assert_eq!(c.library[0].bpm(), Some(70.0));
    assert!(c.fix_tempo(&a, "127,5"));
    assert_eq!(media::load_meta(&a).unwrap().bpm, 127.5);
    assert!(!c.fix_tempo(&a, "vite"));
    assert!(c.fix_tempo(&a, "x2") && !c.fix_tempo(&a, "x2"), "510 bpm : refusé");
    assert_eq!(c.library[0].bpm(), Some(255.0));
    // Par la commande, sur le n° de la recherche ; et sur un deck, par la grille.
    let ctl = Mutex::new(c);
    let tx = mpsc::channel().0;
    exec("find piste", &ctl, &tx, &sh);
    exec("tempo 1 /2", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().library[0].bpm(), Some(127.5));
    exec("tempo 9 x2", &ctl, &tx, &sh);
    exec("tempo 1", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().library[0].bpm(), Some(127.5));
    let mut c = ctl.into_inner().unwrap();
    c.media[1] = Some(TrackDeck { path: a.clone(), name: "t".into(), meta: media::load_meta(&a).unwrap(), secs: 200.0, loading: false, wave: None, parts: None });
    assert!(c.fix_tempo(&a, "x2"));
    assert_eq!(c.media[1].as_ref().unwrap().meta.bpm, 255.0);
    assert_eq!(c.library[0].bpm(), Some(255.0));
    media::forget_meta(&a);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn profils_de_controleur() {
    let dir = std::env::temp_dir().join(format!("platine-profils-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("à donner")).unwrap();
    let set = dir.join("a.dj");
    std::fs::write(&set, "bpm 120\nkick \"bd*4\"\nmap cc 7 fader kick\nmap note 36 play\nmap cc 9 vol b\n").unwrap();
    let map = dir.join("controleur.map");
    std::fs::write(&map, "map cc 1 filter\nmap note 43 reverse a\nmap note 36 play\n").unwrap();
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    assert!(c.profiles_dir.starts_with(std::env::temp_dir()), "pendant les tests, jamais le vrai dossier");
    c.profiles_dir = dir.join("profils");
    assert!(c.profile_save("club").unwrap_err().contains("aucune affectation"));
    assert_eq!(c.profile_remembered(), None);
    c.load(0, &set).unwrap();
    c.load_map_file(&map).unwrap();
    assert!(c.profile_save("../ailleurs").is_err(), "pas de chemin dans un nom de profil");
    assert!(c.profile_save(" ").is_err());
    // Gardé : le fichier de contrôleur et les `map` du set, chaque affectation une fois ; celle qui
    // vise une piste du set (`fader kick`) reste dans le set, un profil se charge sans lui.
    let p = c.profile_save("club ddj").unwrap();
    assert_eq!(p, dir.join("profils").join("club-ddj.map"));
    let text = std::fs::read_to_string(&p).unwrap();
    for l in ["map cc 1 filter", "map note 43 reverse a", "map cc 9 vol b"] {
        assert!(text.lines().any(|x| x == l), "{l} absent de {text}");
    }
    assert_eq!(text.lines().filter(|l| *l == "map note 36 play").count(), 1);
    assert_eq!(text.lines().filter(|l| l.starts_with("map ")).count(), 4);
    assert!(!text.contains("fader kick"));
    // Le set est toujours chargé : son `map note 36 play` et celui du profil ne font qu'un.
    assert_eq!(c.maps.iter().filter(|m| lang::map_line(m) == "map note 36 play").count(), 1);
    assert_eq!(c.maps.len(), 5);
    assert_eq!(c.profile_active().as_deref(), Some("club-ddj"));
    assert_eq!(c.profiles, ["club-ddj"]);
    assert_eq!(c.profile_remembered(), Some(p.clone()), "repris au prochain lancement");
    assert_eq!(std::fs::read_to_string(&map).unwrap().lines().count(), 3, "le fichier d'origine n'est pas touché");
    // Exporté : dans un dossier donné, ou à côté du set.
    let out = c.profile_export("club-ddj", Some(&dir.join("à donner"))).unwrap();
    assert_eq!(out, dir.join("à donner").join("club-ddj.map"));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
    assert!(c.profile_export("club-ddj", None).unwrap().ends_with("club-ddj.map"));
    assert_eq!(std::fs::read_to_string(dir.join("club-ddj.map")).unwrap(), text, "sans dossier donné : à côté du set");
    assert!(c.profile_export("inconnu", None).unwrap_err().contains("pas de profil"));
    assert!(c.profile_export("club-ddj", Some(&p)).is_err(), "pas sur lui-même");
    // Importé sur une autre machine : vérifié, rangé, mis en service.
    let mut c2 = Control::new(mpsc::channel().0, false, Vec::new());
    c2.profiles_dir = dir.join("profils2");
    assert_eq!(c2.profile_import(&out, Some("maison")).unwrap(), 4);
    assert_eq!(c2.profile_active().as_deref(), Some("maison"));
    assert_eq!(c2.profiles, ["maison"]);
    assert_eq!(c2.profile_import(&out, None).unwrap(), 4, "sans nom : celui du fichier");
    assert_eq!(c2.profiles, ["club-ddj", "maison"]);
    assert!(c2.profile_import(&set.with_file_name("absent.map"), None).is_err());
    let empty = dir.join("vide.map");
    std::fs::write(&empty, "bpm 120\n").unwrap();
    assert!(c2.profile_import(&empty, None).unwrap_err().contains("aucune ligne `map`"));
    std::fs::write(&empty, "map cc 300 filter\n").unwrap();
    assert!(c2.profile_import(&empty, None).is_err(), "un fichier qui ne se lit pas n'est pas rangé");
    assert_eq!(c2.profiles, ["club-ddj", "maison"]);
    let e = c2.profile_load("maisno").unwrap_err();
    assert!(e.contains("tu voulais dire « maison »") && e.contains("club-ddj · maison"), "{e}");
    // Par les commandes.
    let ctl = Mutex::new(c2);
    let (tx, sh) = (mpsc::channel().0, Shared::new());
    exec("controleur club-ddj", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().profile_active().as_deref(), Some("club-ddj"));
    exec("controleur garde soir", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().profiles, ["club-ddj", "maison", "soir"]);
    exec("controleur maison", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().profile_active().as_deref(), Some("maison"));
    exec(&format!("controleur exporte soir \"{}\"", dir.join("à donner").display()), &ctl, &tx, &sh);
    assert!(dir.join("à donner").join("soir.map").exists());
    exec(&format!("controleur importe \"{}\" reçu", dir.join("à donner").join("soir.map").display()), &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().profile_active().as_deref(), Some("reçu"));
    exec("controleur garde", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().profiles.len(), 4, "`controleur garde` sans nom ne crée rien");
    exec("controleur", &ctl, &tx, &sh);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn led_du_controleur() {
    let dir = std::env::temp_dir().join(format!("platine-led-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let map = dir.join("controleur.map");
    std::fs::write(&map, "map note 11 ch 1 play a\nmap note 12 ch 1 cuepoint a\nmap note 13 ch 2 sync b\nmap note 14 ch 1 hot a 1\nmap note 15 keylock a\nmap note 16 kill low\nmap cc 19 vol a\n").unwrap();
    let mut c = Control::new(mpsc::channel().0, false, Vec::new());
    c.load_map_file(&map).unwrap();
    let sh = Shared::new();
    let led = |s: &[([u8; 2], bool)], status: u8, note: u8| s.iter().find(|(k, _)| *k == [status, note]).map(|x| x.1);
    let s = c.led_states(&sh, true);
    assert_eq!(s.len(), 6, "les potards n'ont pas de LED");
    assert_eq!(led(&s, 0x90, 15), Some(true), "keylock actif par défaut");
    assert_eq!(led(&s, 0x90, 11), Some(false), "pas de morceau : play éteint");
    assert_eq!(led(&s, 0x91, 13), Some(false), "canal 2");
    // Un morceau chargé, à l'arrêt sur son point de cue, avec un hot cue.
    let mut meta = media::Meta { bpm: 120.0, ..Default::default() };
    meta.hot[0] = Some(32.0);
    c.media[0] = Some(TrackDeck { path: "x.mp3".into(), name: "x".into(), meta, secs: 200.0, loading: false, wave: None, parts: None });
    c.toggle_kill(0);
    c.set_keylock(0, Some(false));
    let on = c.led_states(&sh, true);
    let off = c.led_states(&sh, false);
    assert_eq!((led(&on, 0x90, 11), led(&off, 0x90, 11)), (Some(true), Some(false)), "play clignote à l'arrêt");
    assert_eq!(led(&off, 0x90, 12), Some(true), "cue fixe sur son point");
    assert_eq!(led(&off, 0x90, 14), Some(true), "hot cue posé");
    assert_eq!(led(&off, 0x90, 16), Some(true), "kill");
    assert_eq!(led(&off, 0x90, 15), Some(false), "keylock coupé");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apprentissage_du_controleur() {
    let dir = std::env::temp_dir().join(format!("platine-learn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx, false, Vec::new());
    c.map_path = Some(dir.join("controleur.map"));
    let sh = Shared::new();
    c.learn_start();
    c.on_midi(&[0xB0, 7, 10], &sh); // un potard alors qu'on attend un bouton : refusé
    c.on_midi(&[0x90, 11, 127], &sh); // play A
    c.on_midi(&[0x90, 12, 127], &sh); // cuepoint A
    for _ in 0..8 {
        c.learn_skip(); // sync, keylock, casque, 4 hot cues, boucle
    }
    c.on_midi(&[0xB0, 19, 100], &sh); // vol A
    c.on_midi(&[0xB0, 19, 101], &sh); // même potard en rafale : ignoré
    c.learn_finish();
    let text = std::fs::read_to_string(dir.join("controleur.map")).unwrap();
    assert!(text.contains("map note 11 ch 1 play a") && text.contains("map note 12 ch 1 cuepoint a") && text.contains("map cc 19 ch 1 vol a"), "{text}");
    let _ = rx.try_iter().count();
    // Après l'apprentissage, le potard pilote la tranche, sur son canal seulement.
    c.on_midi(&[0xB0, 19, 0], &sh);
    assert_eq!(c.strips[0].vol, 0.0);
    c.on_midi(&[0xB1, 19, 127], &sh); // canal 2 : rien
    assert_eq!(c.strips[0].vol, 0.0);
    // Le fichier se relit.
    let mut c2 = Control::new(mpsc::channel().0, false, Vec::new());
    assert_eq!(c2.load_map_file(&dir.join("controleur.map")).unwrap(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repeat_freeze_et_stutter() {
    let (tx, rx) = mpsc::channel();
    let mut c = Control::new(tx.clone(), false, Vec::new());
    let sh = Shared::new();
    c.media[0] = Some(TrackDeck { path: "a.mp3".into(), name: "a".into(), meta: media::Meta { bpm: 124.0, ..Default::default() }, secs: 200.0, loading: false, wave: None, parts: None });
    sh.running.store(true, Ordering::SeqCst);
    sh.test_freeze_clock();
    sh.test_playing(0, true);
    sh.test_pos(2.9); // temps 11,6
    let _ = rx.try_iter().count();
    let deck_ops = |rx: &mpsc::Receiver<Cmd>| -> Vec<DeckOp> { rx.try_iter().filter_map(|x| if let Cmd::Deck { deck: 0, op } = x { Some(op) } else { None }).collect() };
    assert!(exec_deck(&["repeat", "a", "1/2"], &mut c, &sh));
    assert!(exec_deck(&["repeat", "a", "off"], &mut c, &sh));
    assert_eq!(deck_ops(&rx), [DeckOp::Repeat(0.5), DeckOp::Repeat(0.0)]);
    assert!(exec_deck(&["freeze", "a"], &mut c, &sh));
    assert!(exec_deck(&["freeze", "a", "off"], &mut c, &sh));
    assert_eq!(deck_ops(&rx), [DeckOp::Freeze(true), DeckOp::Freeze(false)]);
    // Reverse tenu : l'appui part si le morceau joue, le relâchement part toujours.
    assert!(exec_deck(&["reverse", "a", "on"], &mut c, &sh));
    assert!(exec_deck(&["censor", "a", "off"], &mut c, &sh));
    assert_eq!(deck_ops(&rx), [DeckOp::Reverse(true), DeckOp::Reverse(false)]);
    sh.test_playing(0, false);
    assert!(exec_deck(&["reverse", "a", "on"], &mut c, &sh));
    assert!(deck_ops(&rx).is_empty(), "à l'arrêt : rien à retourner");
    c.reverse(0, Some(false), &sh);
    assert_eq!(deck_ops(&rx), [DeckOp::Reverse(false)]);
    sh.test_playing(0, true);
    // Au contrôleur : le pad tenu retourne le morceau, le pad lâché le rend.
    c.maps = lang::parse("map note 43 reverse a", Default::default()).unwrap().maps;
    c.on_midi(&[0x90, 43, 100], &sh);
    c.on_midi(&[0x80, 43, 0], &sh);
    assert_eq!(deck_ops(&rx), [DeckOp::Reverse(true), DeckOp::Reverse(false)]);
    c.maps.clear();
    // Stutter sur 8 temps : ½, ¼, ⅛, 1/16 toutes les 2 temps à partir du temps 12, rendu au temps 20.
    assert!(exec_deck(&["stutter", "a", "8"], &mut c, &sh));
    let v: Vec<(f64, Timed)> = rx.try_iter().filter_map(|x| if let Cmd::At { beat, what } = x { Some((beat, what)) } else { None }).collect();
    let want = [(12.0, 0.5), (14.0, 0.25), (16.0, 0.125), (18.0, 0.0625), (20.0, 0.0)].map(|(b, r)| (b, Timed::Deck(0, DeckOp::Roll(r))));
    assert_eq!(v, want);
    // Sur un deck vide : rien n'est envoyé.
    assert!(exec_deck(&["stutter", "b"], &mut c, &sh));
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn instantanes_de_console() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    sh.running.store(true, Ordering::SeqCst);
    sh.test_freeze_clock();
    sh.test_pos(2.9);
    // Instantané 1 : la console de départ. Puis on la bouge et on garde l'instantané 2.
    exec("instant 1", &ctl, &tx, &sh);
    {
        let mut c = ctl.lock().unwrap();
        c.set_vol(0, 0.4);
        c.set_deck_eq(0, 0, 0.0);
        c.set_deck_filter(1, 0.6);
        c.set_xf(1.0, 0.0);
        c.set_eq(2, 0.5);
        c.set_filter(-0.3);
        c.set_mfx(1, Some(true), Some(0.7), None, false);
        c.set_fx(1, 1, Some(0.5), Some(0.9));
        c.echo[0] = 0.5;
    }
    exec("instant 2", &ctl, &tx, &sh);
    // Le fichier : aller-retour sans perte.
    {
        let mut c = ctl.lock().unwrap();
        assert!(c.macro_define("montee", "filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6, master eq low 1..0"));
        let text = file_text(&c.snaps, &c.macros);
        let (snaps, macros) = parse_file(&text);
        assert_eq!(snaps, c.snaps);
        assert_eq!(macros, c.macros);
        assert!(snaps[0].is_some() && snaps[1].is_some() && snaps[2].is_none());
        // Une ligne abîmée est ignorée, pas le reste.
        let (snaps, macros) = parse_file(&format!("instant 3 1 2 3\nmacro x vol z 0..1\n{text}"));
        assert!(snaps[2].is_none() && snaps[1].is_some() && macros.len() == 1);
    }
    let _ = rx.try_iter().count();
    // Rappel immédiat de l'instantané 1 : seuls les réglages qui diffèrent partent, d'un coup.
    exec("rappel 1", &ctl, &tx, &sh);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 0, op: DeckOp::Vol(v) } if *v == 1.0)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 1, op: DeckOp::Filter(v) } if *v == 0.0)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Xfade { to, bars } if *to == 0.0 && *bars == 0.0)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::MasterFx { slot: 1, on: false, .. })));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 1, op: DeckOp::Fx { kind: 0, .. } })));
    assert!(!sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 2 | 3, .. } | Cmd::At { .. })), "rien pour ce qui ne change pas");
    {
        let c = ctl.lock().unwrap();
        assert_eq!(Some(c.snapshot()), c.snaps[0]);
    }
    // Déjà en place : rien ne part.
    exec("rappel 1", &ctl, &tx, &sh);
    assert!(rx.try_iter().next().is_none());
    // Rappel de l'instantané 2 en 4 mesures : tout est daté, de la mesure 4 (temps 12) au temps 28.
    exec("rappel 2 4", &ctl, &tx, &sh);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    let grouped = |v: &[Cmd]| -> Vec<(f64, Timed)> { v.iter().filter_map(|x| if let Cmd::AtGroup { beat, what, group: SNAP_GROUP } = x { Some((*beat, *what)) } else { None }).collect() };
    let at = grouped(&sent);
    assert_eq!(at.len(), sent.len(), "rien d'immédiat, et tout dans le groupe du fondu");
    assert!(at.len() <= 200, "{} actions : le moteur en garde 256", at.len());
    assert!(at.iter().all(|(b, _)| (12.0..=28.0).contains(b)));
    let vols: Vec<(f64, f32)> = at.iter().filter_map(|(b, w)| if let Timed::Deck(0, DeckOp::Vol(v)) = w { Some((*b, *v)) } else { None }).collect();
    assert!(vols.len() >= 3 && vols[0] == (12.0, 1.0) && vols.last() == Some(&(28.0, 0.4)), "{vols:?}");
    assert!(vols.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 <= w[0].1), "le volume descend sans à-coup : {vols:?}");
    assert!(at.contains(&(12.0, Timed::Xfade { to: 1.0, bars: 4.0 })));
    // La reverb entre à zéro et monte ; l'isolateur et le filtre du master suivent.
    let rev: Vec<f32> = at.iter().filter_map(|(_, w)| if let Timed::Mfx { slot: 1, on: true, amt, .. } = w { Some(*amt) } else { None }).collect();
    assert!(rev[0] == 0.0 && (rev.last().unwrap() - 0.7).abs() < 1e-6);
    assert!(at.contains(&(28.0, Timed::Eq { band: 2, gain: 0.5 })) && at.contains(&(28.0, Timed::Filter(-0.3))));
    // La console affichée suit le fondu : au départ tant que la mesure n'est pas là…
    {
        let mut c = ctl.lock().unwrap();
        c.snap_tick(&sh);
        assert_eq!(Some(c.snapshot()), c.snaps[0], "avant la mesure : rien n'a bougé");
        assert_eq!(c.snap_fade.as_ref().map(|f| f.n), Some(2));
        // … à mi-chemin au milieu (temps 20) : volume entre 1 et 0,4, crossfader au centre, reverb allumée à moitié…
        sh.test_pos(5.0);
        c.snap_tick(&sh);
        assert!((c.strips[0].vol - 0.7).abs() < 1e-4 && (c.xf - 0.5).abs() < 1e-4, "vol {} xf {}", c.strips[0].vol, c.xf);
        assert!(c.mfx[1].0 && (c.mfx[1].1 - 0.35).abs() < 1e-4, "{:?}", c.mfx[1]);
        assert!((c.strips[1].filter - 0.3).abs() < 1e-4 && (c.filter + 0.15).abs() < 1e-4);
        assert_eq!(c.strips[2], c.snaps[0].as_ref().unwrap().strips[2], "ce que le fondu ne pilote pas ne bouge pas");
        // Un réglage que le fondu ne pilote pas reste à la main pendant qu'il tourne.
        c.set_vol(2, 0.25);
        c.snap_tick(&sh);
        assert_eq!(c.strips[2].vol, 0.25);
        c.set_vol(2, 1.0);
    }
    let _ = rx.try_iter().count();
    // `rappel stop` : seules les actions du fondu sont oubliées ; la console reste où elle en est,
    // et le moteur reçoit ces valeurs (son crossfader glissait encore).
    exec("rappel stop", &ctl, &tx, &sh);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(matches!(sent[0], Cmd::AtCancel(SNAP_GROUP)), "l'annulation du groupe part en premier");
    assert!(!sent.iter().any(|x| matches!(x, Cmd::AtClear)), "les autres actions datées restent");
    assert!(sent.iter().any(|x| matches!(x, Cmd::Xfade { to, bars } if (*to - 0.5).abs() < 1e-4 && *bars == 0.0)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 0, op: DeckOp::Vol(v) } if (*v - 0.7).abs() < 1e-4)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::MasterFx { slot: 1, on: true, amt, .. } if (*amt - 0.35).abs() < 1e-4)));
    {
        let mut c = ctl.lock().unwrap();
        assert!(c.snap_fade.is_none());
        sh.test_pos(6.0);
        c.snap_tick(&sh);
        assert!((c.strips[0].vol - 0.7).abs() < 1e-4, "arrêté : plus rien ne bouge");
        assert!(!c.snap_fade_end(false, true), "rien à arrêter");
    }
    // Un nouveau rappel part de là où la console s'est arrêtée, et arrive pile sur l'instantané.
    sh.test_pos(2.9);
    exec("rappel 2 4", &ctl, &tx, &sh);
    let at = grouped(&rx.try_iter().collect::<Vec<_>>());
    let vols: Vec<f32> = at.iter().filter_map(|(_, w)| if let Timed::Deck(0, DeckOp::Vol(v)) = w { Some(*v) } else { None }).collect();
    assert!((vols[0] - 0.7).abs() < 1e-4 && vols.last() == Some(&0.4), "{vols:?}");
    {
        let mut c = ctl.lock().unwrap();
        sh.test_pos(7.0);
        c.snap_tick(&sh);
        assert_eq!(Some(c.snapshot()), c.snaps[1], "à la fin : l'instantané exact");
        assert!(c.snap_fade.is_none());
    }
    // Retour en fondu : la reverb descend, puis se coupe à la fin.
    sh.test_pos(2.9);
    exec("rappel 1 2", &ctl, &tx, &sh);
    let at = grouped(&rx.try_iter().collect::<Vec<_>>());
    assert!(at.iter().any(|(b, w)| *b == 20.0 && matches!(w, Timed::Mfx { slot: 1, on: false, .. })));
    assert!(at.iter().any(|(b, w)| *b == 20.0 && matches!(w, Timed::Deck(1, DeckOp::Fx { kind: 0, .. }))));
    // En route, la reverb est encore allumée (elle ne sort qu'à la fin) ; `rappel annule` revient au départ.
    {
        let mut c = ctl.lock().unwrap();
        sh.test_pos(4.0); // temps 16 : la moitié
        c.snap_tick(&sh);
        assert!(c.mfx[1].0 && (c.mfx[1].1 - 0.35).abs() < 1e-4, "{:?}", c.mfx[1]);
        assert!(c.fx[1].0 == 1 && (c.fx[1].2 - 0.45).abs() < 1e-4, "{:?}", c.fx[1]);
    }
    let _ = rx.try_iter().count();
    exec("rappel annule", &ctl, &tx, &sh);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(matches!(sent[0], Cmd::AtCancel(SNAP_GROUP)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 0, op: DeckOp::Vol(v) } if *v == 0.4)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::MasterFx { slot: 1, on: true, amt, .. } if (*amt - 0.7).abs() < 1e-6)));
    {
        let c = ctl.lock().unwrap();
        assert_eq!(Some(c.snapshot()), c.snaps[1], "revenue à la console d'avant le rappel");
        assert!(c.snap_fade.is_none());
    }
    // `mix stop` oublie toutes les actions datées : le fondu s'arrête où il en est, sans rester affiché.
    exec("rappel 1 2", &ctl, &tx, &sh);
    {
        let mut c = ctl.lock().unwrap();
        sh.test_pos(6.0); // parti au temps 20 pour 8 temps : la moitié
        c.snap_tick(&sh);
        c.mix_cancel();
        assert!(c.snap_fade.is_none());
        assert!((c.strips[0].vol - 0.7).abs() < 1e-4, "{}", c.strips[0].vol);
    }
    exec("rappel 2", &ctl, &tx, &sh);
    let _ = rx.try_iter().count();
    // Emplacement vide, effacement.
    assert!(!ctl.lock().unwrap().snap_recall(5, 0.0, &sh));
    exec("instant 2 off", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().snaps[1].is_none());
}

#[test]
fn macros_de_console() {
    let (tx, rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    exec("macro montee filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6, master eq low 1..0", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().macros.len(), 1);
    let _ = rx.try_iter().count();
    exec("macro montee 0.5", &ctl, &tx, &sh);
    let sent: Vec<Cmd> = rx.try_iter().collect();
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 0, op: DeckOp::Filter(v) } if (*v - 0.4).abs() < 1e-6)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Deck { deck: 0, op: DeckOp::Echo { send, .. } } if (*send - 0.25).abs() < 1e-6)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::MasterFx { slot: 1, on: true, amt, .. } if (*amt - 0.3).abs() < 1e-6)));
    assert!(sent.iter().any(|x| matches!(x, Cmd::Eq { band: 0, gain } if (*gain - 0.5).abs() < 1e-6)));
    // À zéro : la reverb se coupe.
    exec("macro montee 0", &ctl, &tx, &sh);
    assert!(rx.try_iter().any(|x| matches!(x, Cmd::MasterFx { slot: 1, on: false, .. })));
    // En pourcentage, et par un potard MIDI.
    exec("macro montee 100", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().macros[0].value, 1.0);
    // Définitions refusées : réglage inconnu, course hors bornes, pas de course.
    for bad in ["macro x volume a 0..1", "macro x vol a 0..2", "macro x vol a", "macro 3 vol a 0..1"] {
        exec(bad, &ctl, &tx, &sh);
    }
    assert_eq!(ctl.lock().unwrap().macros.len(), 1);
    exec("macro montee off", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().macros.is_empty());
}

#[test]
fn bibliotheque_tags_listes_intelligentes_et_sante() {
    use crate::library::Sort;
    let dir = std::env::temp_dir().join(format!("platine-biblio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (tx, _rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    let root = Path::new("C:/m");
    {
        let mut c = ctl.lock().unwrap();
        c.notes_file = dir.join("notes.txt");
        c.tags_file = dir.join("tags.txt");
        c.smart_file = dir.join("listes-intelligentes.txt");
        let meta = |bpm: f64, key: &str, secs: f64| Some(media::Meta { bpm, key: Some(key.into()), secs: Some(secs), ..Default::default() });
        c.library = [("Artiste - Doux", meta(120.0, "8A", 300.0)), ("Artiste - Fort", meta(128.0, "9A", 320.0)), ("01 - Artiste - Fort (Original Mix)", meta(128.0, "9A", 321.0)), ("Artiste - Lent", meta(64.0, "3B", 200.0)), ("Artiste - Neuf", None)]
            .into_iter()
            .map(|(n, m)| {
                let mut e = crate::library::Entry::new(root, root.join(format!("{n}.mp3")));
                e.meta = m;
                e
            })
            .collect();
        c.apply_notes();
    }
    let names = |q: &str| {
        let c = ctl.lock().unwrap();
        c.browse(q, Sort::Name, &sh).into_iter().map(|i| c.library[i].name.clone()).collect::<Vec<_>>()
    };
    // `find` numérote, `tag N` pose les tags ; `-mot` en retire.
    exec("find artiste", &ctl, &tx, &sh);
    exec("tag 1 Warmup deep", &ctl, &tx, &sh);
    exec("tag 2 peak vocal", &ctl, &tx, &sh);
    exec("tag 2 -vocal", &ctl, &tx, &sh);
    exec("tags", &ctl, &tx, &sh);
    assert_eq!(names("#warmup"), ["Artiste - Doux"]);
    assert_eq!(names("#peak"), ["Artiste - Fort"]);
    assert!(names("#vocal").is_empty());
    assert_eq!(std::fs::read_to_string(dir.join("tags.txt")).unwrap().lines().count(), 2);
    // Depuis l'interface : le champ remplace tous les tags.
    {
        let mut c = ctl.lock().unwrap();
        let p = c.library[0].path.clone();
        c.tags_replace(&p, "deep, after");
        assert_eq!(c.library[0].tags, ["after", "deep"]);
    }
    // Relus au prochain parcours de la bibliothèque.
    {
        let mut again = Control::new(mpsc::channel().0, false, Vec::new());
        again.notes_file = dir.join("notes.txt");
        again.tags_file = dir.join("tags.txt");
        again.library = ctl.lock().unwrap().library.iter().map(|e| crate::library::Entry::new(root, e.path.clone())).collect();
        again.apply_notes();
        assert_eq!(again.library[1].tags, ["peak"]);
    }
    // Liste intelligente : une recherche gardée, recalculée ; `@nom mots` l'affine.
    exec("list smart rapide bpm:125+ pas:doublon", &ctl, &tx, &sh);
    assert!(names("@rapide").is_empty(), "les deux « Fort » sont des doublons");
    exec("list smart rapide bpm:125+", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().smart.len(), 1, "même nom : remplacée");
    assert_eq!(names("@rapide").len(), 2);
    assert_eq!(names("@rapide original"), ["01 - Artiste - Fort (Original Mix)"]);
    assert!(names("@inconnue").is_empty());
    assert_eq!(std::fs::read_to_string(dir.join("listes-intelligentes.txt")).unwrap(), "rapide\tbpm:125+\n");
    exec("list rapide", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().found.len(), 2, "numérotée pour `load b 1`");
    // Refusée : pas de recherche, ou une liste dans la liste.
    exec("list smart vide", &ctl, &tx, &sh);
    exec("list smart x @rapide", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().smart.len(), 1);
    // Santé : doublons, analyses douteuses, résumé.
    exec("doublons", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().found.len(), 2, "les deux copies, numérotées pour les écouter");
    exec("douteux", &ctl, &tx, &sh);
    assert_eq!(ctl.lock().unwrap().found.len(), 1);
    exec("biblio", &ctl, &tx, &sh);
    let h = super::biblio::library_health(&ctl.lock().unwrap().library);
    assert_eq!((h.total, h.new, h.tagged, h.doubt, h.dup_groups), (5, 1, 2, 1, 1));
    exec("list smart rapide off", &ctl, &tx, &sh);
    assert!(ctl.lock().unwrap().smart.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `load b jungle` : un set tout fait posé sur un deck, écrit à côté des sets déjà chargés, sans
/// jamais écraser un fichier retouché ; le même style sur deux decks donne deux fichiers.
#[test]
fn set_tout_fait_sur_un_deck() {
    let dir = std::env::temp_dir().join(format!("platine-toutfait-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mine = dir.join("monset.dj");
    std::fs::write(&mine, "bpm 120\nkick \"bd*4\"\n").unwrap();
    let (tx, _rx) = mpsc::channel();
    let ctl = Mutex::new(Control::new(tx.clone(), false, Vec::new()));
    let sh = Shared::new();
    ctl.lock().unwrap().load(0, &mine).unwrap();
    let on = |d: usize| ctl.lock().unwrap().decks[d].as_ref().map(|f| f.path.clone());
    let real = |p: &Path| std::fs::canonicalize(p).unwrap();
    let jungle = crate::catalogue::find("jungle").unwrap();

    exec("load b jungle", &ctl, &tx, &sh);
    let file = dir.join("jungle.dj");
    assert_eq!(on(1), Some(real(&file)), "créé à côté du set du deck A, chargé sur B");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), jungle.src);
    assert!(dir.join("samples/brk.wav").exists() && dir.join("samples/stab.wav").exists(), "avec ses samples");
    {
        let c = ctl.lock().unwrap();
        let f = c.decks[1].as_ref().unwrap();
        assert!(f.error.is_none(), "{:?}", f.error);
        assert!(f.bank.names.contains_key("brk"), "le set trouve ses samples");
    }
    // Le même style sur un autre deck : une copie neuve, le premier fichier reste où il est.
    exec("load c Jungle", &ctl, &tx, &sh);
    assert_eq!(on(2), Some(real(&dir.join("jungle 2.dj"))));
    assert_eq!(on(1), Some(real(&file)));
    // Retouché, éjecté, redemandé : repris tel quel.
    exec("eject b", &ctl, &tx, &sh);
    let edited = "bpm 150\nkick \"bd*4\"\n";
    std::fs::write(&file, edited).unwrap();
    exec("load b jungle", &ctl, &tx, &sh);
    assert_eq!(on(1), Some(real(&file)));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), edited, "rien n'est écrasé");
    assert!(!dir.join("jungle 3.dj").exists());
    // Nom inconnu : rien n'est écrit, le deck garde son set.
    exec("load b jungel", &ctl, &tx, &sh);
    assert_eq!(on(1), Some(real(&file)));
    assert!(ctl.lock().unwrap().load_style(3, "jungel", &sh, false).unwrap_err().contains("jungle"), "suggestion");
    assert_eq!(crate::catalogue::folder(&dir).len(), 3, "monset, jungle, jungle 2");
    // Un fichier du même nom passe avant le catalogue.
    std::fs::write(dir.join("techno"), "bpm 99\nkick \"bd*4\"\n").unwrap();
    exec("load d techno", &ctl, &tx, &sh);
    assert_eq!(on(3), Some(real(&dir.join("techno"))));
    assert!(!dir.join("techno.dj").exists());
    exec("sets", &ctl, &tx, &sh);
    let _ = std::fs::remove_dir_all(&dir);
}
