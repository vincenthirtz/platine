use super::*;

#[test]
fn editeur_rechercher_et_lignes() {
    let t = "bpm 120\nKick \"bd*4\"\nkick2 \"bd ~\"\n";
    let h = find_all(t, "kick");
    assert_eq!(h, vec![8..12, 20..24], "majuscules ignorées");
    assert_eq!(&t[h[0].clone()], "Kick");
    assert!(find_all(t, "").is_empty());
    assert_eq!(find_all("aaaa", "aa").len(), 2, "sans chevauchement");
    assert_eq!(line_of(t, 0), 1);
    assert_eq!(line_of(t, 9), 2);
    assert_eq!(line_of(t, 999), 4, "borné à la fin du texte");
    assert_eq!(line_start(t, 1), 0);
    assert_eq!(line_start(t, 2), 8);
    assert_eq!(line_start(t, 3), 20);
    assert_eq!(line_start(t, 50), t.len());
    // Le texte accentué ne casse rien (octets ≠ caractères).
    let u = "// éé\nkick";
    let h = find_all(u, "kick");
    assert_eq!(line_of(u, h[0].start), 2);
}

#[test]
fn editeur_surlignage_coupe_les_sections() {
    let t = "kick \"bd*4\" // kick\n";
    let mut job = dj_layout(t, None, TEXT);
    let before: String = job.sections.iter().map(|s| &t[s.byte_range.start.0..s.byte_range.end.0]).collect();
    let hits = find_all(t, "ick");
    highlight(&mut job, &hits, 1);
    let after: String = job.sections.iter().map(|s| &t[s.byte_range.start.0..s.byte_range.end.0]).collect();
    assert_eq!(before, after, "le texte reste entier et dans l'ordre");
    let lit: Vec<(&str, Color32)> = job.sections.iter().filter(|s| s.format.background != Color32::TRANSPARENT).map(|s| (&t[s.byte_range.start.0..s.byte_range.end.0], s.format.background)).collect();
    assert_eq!(lit.len(), 2);
    assert!(lit.iter().all(|(w, _)| *w == "ick"));
    assert_eq!(lit[1].1, GOLD, "l'occurrence courante plus vive");
}

#[test]
fn fenetre_retrouvee_trop_petite() {
    assert!(window_too_small(Vec2::ZERO), "fermée réduite : 0 × 0");
    assert!(window_too_small(Vec2::new(64.0, 87.0)));
    assert!(window_too_small(Vec2::new(1480.0, 300.0)), "une seule dimension suffit");
    assert!(!window_too_small(WIN_MIN.into()));
    assert!(!window_too_small(WIN_SIZE.into()));
    assert!(!window_too_small(Vec2::new(2560.0, 1400.0)));
}

#[test]
fn espaces_de_travail() {
    for w in Workspace::ALL {
        assert_eq!(Workspace::from_key(w.key()), w);
        let l = w.layout();
        // Toujours quelque chose au centre, et la console de commandes.
        assert!(l.decks || l.editor == Dock::Center, "{w:?}");
        assert!(l.console >= 100.0);
    }
    assert_eq!(Workspace::from_key("inconnu"), Workspace::Performance);
    assert_eq!(Workspace::Performance.layout(), Layout { waves: true, decks: true, library: LibSize::Normal, editor: Dock::Float, console: 104.0 }, "l'espace par défaut : la fenêtre d'avant");
    assert_eq!(Workspace::Code.layout().library, LibSize::Hidden);
    assert_eq!(Workspace::Hybrid.layout().editor, Dock::Side);
    assert!(!Workspace::Analyse.layout().waves && Workspace::Prep.layout().library == LibSize::Big);
}

#[test]
fn dispositions_gardees() {
    // Aller-retour : les cinq espaces, puis une disposition réglée à la main.
    for w in Workspace::ALL {
        assert_eq!(Layout::parse(&w.layout().to_text()), w.layout(), "{w:?}");
    }
    let mine = Layout { waves: false, decks: true, library: LibSize::Big, editor: Dock::Side, console: 180.0 };
    assert_eq!(mine.to_text(), "ondes:non decks:oui biblio:grande editeur:droite console:180");
    assert_eq!(Layout::parse(&mine.to_text()), mine);
    // Ce qui manque ou ne se comprend pas reste comme dans PERFORMANCE DJ ; la console reste dans ses bornes.
    let base = Workspace::Performance.layout();
    assert_eq!(Layout::parse(""), base);
    assert_eq!(Layout::parse("biblio:énorme editeur:plafond n'importe:quoi console:abc"), base);
    assert_eq!(Layout::parse("console:9999 biblio:Cachée").console, CONSOLE_MAX);
    assert_eq!(Layout::parse("console:9999 biblio:Cachée").library, LibSize::Hidden, "accents et majuscules acceptés");
    assert_eq!(Layout::parse("console:NaN").console, base.console);

    let all = vec![
        Saved { name: "soirée".into(), layout: mine, tab: Tab::Timeline },
        Saved { name: "prépa du dimanche".into(), layout: Workspace::Prep.layout(), tab: Tab::Sets },
    ];
    let text = layouts_text(&all);
    assert!(text.starts_with('#') && text.contains("soirée = ondes:non decks:oui biblio:grande editeur:droite console:180 onglet:timeline\n"), "{text}");
    assert!(parse_layouts(&text) == all, "le fichier écrit se relit tel quel");
    // Fichier retouché à la main : doublon ignoré, ligne sans nom ignorée, onglet inconnu → MORCEAUX.
    let got = parse_layouts("# commentaire\n\nsoirée = biblio:cachee onglet:effets\nsoirée = biblio:grande\n = decks:non\nsans signe égal\nb = onglet:inconnu");
    assert_eq!(got.len(), 2);
    assert!(got[0].name == "soirée" && got[0].layout.library == LibSize::Hidden && got[0].tab == Tab::Fx);
    assert!(got[1].name == "b" && got[1].layout == base && got[1].tab == Tab::Tracks);
    // Pas plus de SAVED_MAX.
    let many: String = (0..SAVED_MAX + 5).map(|i| format!("d{i} = decks:oui\n")).collect();
    assert_eq!(parse_layouts(&many).len(), SAVED_MAX);
}

#[test]
fn onglets_et_modes_de_pads_aller_retour() {
    for t in [Tab::Tracks, Tab::Queue, Tab::Pilot, Tab::Spotify, Tab::Achats, Tab::Requests, Tab::Sampler, Tab::Fx, Tab::Timeline, Tab::Sets] {
        assert!(Tab::from_key(t.key()) == t);
    }
    for m in [PadMode::Hot, PadMode::Loop, PadMode::Roll, PadMode::Repeat, PadMode::Fx, PadMode::Edit, PadMode::Accords] {
        assert!(PadMode::from_key(m.key()) == m);
    }
    assert_eq!([chord_human("a2'min"), chord_human("bb3'maj"), chord_human("b2'dim"), chord_human("f#3'sus4")], ["Am", "Bb", "B°", "F#sus4"]);
    assert!(Tab::from_key("n'importe quoi") == Tab::Tracks);
}

#[test]
fn marche_arret() {
    assert_eq!(on_off(true), "on");
    assert_eq!(on_off(false), "off");
}
