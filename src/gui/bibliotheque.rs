//! Bibliothèque : onglets du bas, morceaux, préparation, file d'attente.

use super::*;

impl Gui {
    pub(super) fn refresh_rows(&mut self) {
        self.rows_key.0 = "\u{0}".into();
    }

    pub(super) fn library(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        // Le panneau prend exactement la hauteur choisie, quel que soit l'onglet : le contenu
        // est dessiné dans une zone fixe, rognée. S'il débordait, egui agrandirait le panneau
        // à chaque image (jusqu'à cacher les decks).
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, Sense::hover());
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        inner.shrink_clip_rect(rect);
        let ui = &mut inner;
        match self.tab {
            Tab::Tracks => self.tracks_tab(ui, s, acts),
            Tab::Queue => self.queue_tab(ui, s, acts),
            Tab::Pilot => self.pilot_tab(ui, s, acts),
            Tab::Spotify => self.spotify_tab(ui, s, acts),
            Tab::Achats => self.achats_tab(ui, s, acts),
            Tab::Requests => self.requests_tab(ui, s, acts),
            Tab::Sampler => self.sampler_tab(ui, s, acts),
            Tab::Fx => self.fx_tab(ui, s, acts),
            Tab::Timeline => self.timeline_tab(ui, s, acts),
            Tab::Sets => self.sets_tab(ui, s, acts),
        }
    }

    /// Onglets, en tête de chaque panneau.
    pub(super) fn tabs(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let waiting = s.requests.as_ref().map_or(0, |(_, r)| r.iter().filter(|r| !r.played).count());
        let req = if waiting > 0 { format!("DEMANDES ({waiting})") } else { "DEMANDES".into() };
        let sampler = if self.sampling.is_some() { "SAMPLER ●".to_string() } else { "SAMPLER".into() };
        let on = s.mfx.iter().filter(|u| u.0).count();
        let fx = if on > 0 { format!("EFFETS ({on})") } else { "EFFETS".into() };
        let queue = if s.queue_len > 0 { format!("FILE ({})", s.queue_len) } else { "FILE".into() };
        let achats = if s.achats.is_empty() { "ACHATS".to_string() } else { format!("ACHATS ({})", s.achats.len()) };
        for (tab, label, color) in [(Tab::Tracks, "MORCEAUX".to_string(), DECK[0]), (Tab::Queue, queue, GOLD), (Tab::Pilot, if s.pilot.is_some() { "PILOTE ●".into() } else { "PILOTE".into() }, GREEN), (Tab::Spotify, "SPOTIFY".into(), GREEN), (Tab::Achats, achats, GOLD), (Tab::Requests, req, VIOLET), (Tab::Sampler, sampler, ORANGE), (Tab::Fx, fx, TEAL), (Tab::Timeline, "TIMELINE".into(), VIOLET), (Tab::Sets, "SETS".into(), DECK[2])] {
            let r = ui.add(pill(&label, self.tab == tab, color));
            if r.clicked() {
                self.tab = tab;
            }
            // Un morceau lâché sur l'onglet FILE rejoint la file.
            if tab == Tab::Queue {
                if r.dnd_hover_payload::<PathBuf>().is_some() {
                    ui.painter().rect_stroke(r.rect, CornerRadius::same(6), egui::Stroke::new(2.0, GOLD), egui::StrokeKind::Outside);
                }
                if let Some(p) = r.dnd_release_payload::<PathBuf>() {
                    let p = (*p).clone();
                    acts.op(move |c, _| c.queue_add(&p));
                }
                r.on_hover_text("File d'attente de la soirée : glisse un morceau ici pour l'ajouter");
            }
        }
        ui.add_space(8.0);
    }

    // ─── Timeline du mix ────────────────────────────────────────────────────

    /// File d'attente de la soirée : glisser pour réordonner, charger, ordonner automatiquement.
    pub(super) fn queue_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui
                .add(pill("ORDONNER", false, GOLD))
                .on_hover_text("Range la file pour enchaîner en douceur : tempo et tonalité compatibles avec ce qui joue, énergie qui monte")
                .clicked()
            {
                acts.op(|c, sh| c.queue_order(sh));
            }
            if ui
                .add(pill("CHARGER LE SUIVANT", false, GREEN))
                .on_hover_text("Le premier de la file part sur un deck libre")
                .clicked()
            {
                acts.op(|c, sh| {
                    c.queue_next(None, sh);
                });
            }
            let mut auto = s.queue_auto;
            if ui
                .checkbox(&mut auto, "chargement auto")
                .on_hover_text("Le deck d'en face reçoit le suivant dès qu'il est libre (l'automix suit aussi la file)")
                .changed()
            {
                acts.cmd(format!("file auto {}", on_off(auto)));
            }
            if ui
                .add(pill("PLANIFIER…", self.plan_open, GOLD))
                .on_hover_text("Une durée et une courbe d'énergie : Platine remplit la file pour la soirée")
                .clicked()
            {
                self.plan_open = !self.plan_open;
            }
            if !s.queue.is_empty() && ui.add(pill("VIDER", false, RED)).clicked() {
                acts.op(|c, _| c.queue_clear());
            }
        });
        if let Some(p) = &s.plan {
            self.plan_strip(ui, p, acts);
        }
        ui.add_space(2.0);
        if s.queue.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                let r = ui.label(
                    RichText::new("File vide : glisse des morceaux ici (ou sur l'onglet FILE), ou clic droit → « Ajouter à la file d'attente »")
                        .color(DIM),
                );
                drop_into_queue(ui, &r, 0, acts);
            });
            return;
        }
        let (left, right) = (self.left, self.right);
        const ROW: f32 = 24.0;
        egui::ScrollArea::vertical()
            .id_salt("file")
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, s.queue.len(), |ui, range| {
                for i in range {
                    let q = &s.queue[i];
                    let id = ui.scope_id().with(("file", i));
                    let resp = ui
                        .dnd_drag_source(id, q.path.clone(), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(ROW - 4.0);
                                cell(ui, 18.0, ROW - 4.0, false, RichText::new("≡").color(DIM));
                                cell(ui, 26.0, ROW - 4.0, true, RichText::new(format!("{}", i + 1)).color(if i == 0 { GOLD } else { DIM }));
                                let name = RichText::new(&q.name).color(if q.missing { RED } else if i == 0 { TEXT } else { TEXT.gamma_multiply(0.85) });
                                let w = (ui.available_width() - 340.0).max(120.0);
                                cell(ui, w, ROW - 4.0, false, if i == 0 { name.strong() } else { name });
                                cell(ui, 54.0, ROW - 4.0, true, RichText::new(q.bpm.map(|b| format!("{b:.1}")).unwrap_or_else(|| "?".into())).monospace());
                                cell(ui, 40.0, ROW - 4.0, true, RichText::new(q.key.clone().unwrap_or_default()).color(TEAL));
                                ui.add_space(6.0);
                                energy_bars(ui, Vec2::new(40.0, 13.0), q.energy, Sense::hover());
                            })
                            .response
                        })
                        .response;
                    drop_into_queue(ui, &resp, i, acts);
                    // Boutons à droite de la ligne (hors de la zone qu'on attrape).
                    let r = resp.rect;
                    let mut x = ui.max_rect().right() - 4.0;
                    let buttons = [
                        ("×".to_string(), RED, None),
                        (format!("→{}", deck_letter(right)), DECK[right], Some(right)),
                        (format!("→{}", deck_letter(left)), DECK[left], Some(left)),
                    ];
                    for (text, color, deck) in buttons {
                        let w = if deck.is_none() { 26.0 } else { 44.0 };
                        let b = egui::Rect::from_min_size(egui::pos2(x - w, r.top() + 1.0), Vec2::new(w, r.height() - 2.0));
                        x -= w + 4.0;
                        let hover = match deck {
                            None => "Retirer de la file".to_string(),
                            Some(d) => format!("Charger sur le deck {}", deck_letter(d)),
                        };
                        if ui.place(b, pill(&text, false, color)).on_hover_text(hover).clicked() {
                            let p = q.path.clone();
                            match deck {
                                None => acts.op(move |c, _| {
                                    if let Some(n) = c.queue.iter().position(|x| *x == p) {
                                        c.queue_remove(n);
                                    }
                                }),
                                Some(d) => acts.op(move |c, sh| {
                                    if let Err(e) = c.load_checked(d, &p, sh, false) {
                                        crate::live::say(format!("  ✗ {e}"));
                                    }
                                }),
                            }
                        }
                    }
                }
            });

    }

    pub(super) fn tracks_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("🔍 titre, dossier, #tag, bpm:120-128…  (@liste)")
                    .desired_width(320.0),
            )
            .on_hover_text("Des mots, et des critères :\n  bpm:120-128 · ton:8A (ton:8A+ : celles qui se mixent avec) · energie:4+ · etoiles:3+ · dur:5-8 (minutes)\n  #peak · -mot et -#tag excluent\n  est:doublon · est:douteux (analyse à vérifier) · est:nouveau (pas analysé) · pas:noté\n  @liste mots : dans une liste seulement");
            if !self.query.is_empty() && ui.small_button("×").clicked() {
                self.query.clear();
            }
            egui::ComboBox::from_id_salt("tri")
                .selected_text(format!("tri : {}", self.sort.label()))
                .show_ui(ui, |ui| {
                    for so in [Sort::Name, Sort::Bpm, Sort::Key, Sort::Stars, Sort::Energy, Sort::Suggest] {
                        ui.selectable_value(&mut self.sort, so, so.label());
                    }
                });
            let n = self.rows.len();
            ui.label(
                RichText::new(if s.scanning {
                    "lecture du dossier…".to_string()
                } else {
                    format!("{n} / {}", s.lib_len)
                })
                .color(DIM),
            );
        });
        ui.horizontal_top(|ui| {
            // Listes à gauche.
            ui.allocate_ui_with_layout(Vec2::new(170.0, ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("listes")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.query.is_empty() && self.sort != Sort::Suggest,
                                "♪ Tous les morceaux",
                            )
                            .clicked()
                        {
                            self.query.clear();
                            self.sort = Sort::Name;
                        }
                        if ui
                            .selectable_label(self.sort == Sort::Suggest, "★ Suggestions")
                            .on_hover_text("Ce qui se mixe le mieux après le morceau qui joue")
                            .clicked()
                        {
                            self.sort = Sort::Suggest;
                        }
                        ui.separator();
                        let mut dirty = false;
                        for name in &s.crates {
                            let q = format!("@{name}");
                            let r = ui
                                .selectable_label(self.query.trim() == q, format!("☰ {name}"))
                                .on_hover_text("Glisse un morceau ici pour l'ajouter à la liste");
                            if r.dnd_hover_payload::<PathBuf>().is_some() {
                                ui.painter().rect_stroke(r.rect, CornerRadius::same(4), Stroke::new(1.5, DECK[0]), egui::StrokeKind::Inside);
                            }
                            if let Some(p) = r.dnd_release_payload::<PathBuf>() {
                                let (n, p) = (name.clone(), (*p).clone());
                                acts.op(move |c, _| c.crate_add(&n, &p));
                                dirty = true;
                            }
                            if r.clicked() {
                                self.query = q;
                            }
                        }
                        // Listes intelligentes : une recherche gardée, recalculée à chaque fois.
                        for (name, query) in &s.smart {
                            let q = format!("@{name}");
                            let r = ui.selectable_label(self.query.trim() == q, format!("✦ {name}")).on_hover_text(format!("Liste intelligente : {query}\nClic droit : la retirer"));
                            if r.clicked() {
                                self.query = q;
                            } else if r.secondary_clicked() {
                                let n = name.clone();
                                acts.op(move |c, _| c.smart_remove(&n));
                            }
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(&mut self.new_list).hint_text("nouvelle liste…").desired_width(118.0));
                            let name = self.new_list.trim().to_string();
                            // La recherche en cours, gardée sous ce nom.
                            let keep = self.query.trim().to_string();
                            if !name.is_empty() && !keep.is_empty() && !keep.starts_with('@') && !name.contains(' ') && ui.button("✦").on_hover_text(format!("Garder la recherche « {keep} » comme liste intelligente « {name} »")).clicked() {
                                let n = name.clone();
                                acts.op(move |c, sh| {
                                    c.smart_new(&n, &keep, sh);
                                });
                                self.query = format!("@{name}");
                                self.new_list.clear();
                                return;
                            }
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if !name.is_empty() && (ui.button("+").on_hover_text("Créer la liste").clicked() || enter) {
                                acts.op(move |c, _| c.crate_new(&name));
                                self.new_list.clear();
                            } else if let Some(p) = r.dnd_release_payload::<PathBuf>()
                                && !name.is_empty()
                            {
                                // Un morceau lâché sur le nom tapé : la liste est créée avec lui.
                                let p = (*p).clone();
                                acts.op(move |c, _| c.crate_add(&name, &p));
                                self.new_list.clear();
                            }
                        });
                        if dirty {
                            self.refresh_rows();
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| {
                self.prep_bar(ui, s, acts);
                self.track_table(ui, s, acts);
            });
        });
    }

    /// Préparation du morceau choisi dans la liste : étoiles, énergie, listes.
    pub(super) fn prep_bar(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let row = self.selected.as_ref().and_then(|p| self.rows.iter().find(|r| r.path == *p)).cloned();
        let Some(row) = row else {
            ui.label(RichText::new("Clique un morceau pour le noter (étoiles, énergie) ou le ranger ; glisse-le sur une liste à gauche.").small().color(DIM));
            return;
        };
        let viewed = self.query.trim().strip_prefix('@').map(|q| q.split(' ').next().unwrap_or(q).to_string());
        let mut dirty = false;
        egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
            ui.horizontal(|ui| {
                cell(ui, 220.0, 18.0, false, RichText::new(&row.name).strong());
                ui.separator();
                if let Some(n) = star_picker(ui, row.note.stars) {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.set_note(&p, Some(n), None));
                    dirty = true;
                }
                ui.separator();
                ui.label(RichText::new("énergie").small().color(DIM));
                if let Some(n) = energy_picker(ui, row.note.energy) {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.set_note(&p, None, Some(n)));
                    dirty = true;
                }
                ui.separator();
                // Tags : le champ suit le morceau choisi ; Entrée les enregistre.
                if self.tag_edit.0 != row.path {
                    self.tag_edit = (row.path.clone(), row.tags.join(" "));
                }
                let r = ui.add(egui::TextEdit::singleline(&mut self.tag_edit.1).hint_text("tags : peak vocal…").desired_width(130.0)).on_hover_text("Tags du morceau, séparés par des espaces — Entrée pour les garder ; ensuite `#peak` dans la recherche");
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let (p, t) = (row.path.clone(), self.tag_edit.1.clone());
                    acts.op(move |c, _| c.tags_replace(&p, &t));
                    self.tag_edit.0 = PathBuf::new();
                    dirty = true;
                }
                ui.separator();
                if ui.add(pill("+ FILE", false, GOLD)).on_hover_text("Ajoute ce morceau à la file d'attente de la soirée").clicked() {
                    let p = row.path.clone();
                    acts.op(move |c, _| c.queue_add(&p));
                }
                egui::ComboBox::from_id_salt("dans-liste").selected_text("+ liste").width(110.0).show_ui(ui, |ui| {
                    if s.crates.is_empty() {
                        ui.label(RichText::new("crée d'abord une liste (à gauche)").color(DIM));
                    }
                    for name in &s.crates {
                        if ui.button(name).clicked() {
                            let (n, p) = (name.clone(), row.path.clone());
                            acts.op(move |c, _| c.crate_add(&n, &p));
                            dirty = true;
                        }
                    }
                });
                if let Some(l) = &viewed
                    && ui.button(format!("Retirer de « {l} »")).clicked()
                {
                    let (n, p) = (l.clone(), row.path.clone());
                    acts.op(move |c, _| c.crate_remove(&n, &p));
                    dirty = true;
                }
            });
        });
        if dirty {
            self.refresh_rows();
        }
    }

    pub(super) fn track_table(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        const ROW: f32 = 22.0;
        if s.lib_len == 0 && !s.scanning {
            ui.add_space(12.0);
            ui.label(RichText::new("Aucun morceau : choisis ton dossier de musique avec `music D:\\mix` dans la ligne de commande.").color(DIM));
            return;
        }
        let w = ui.available_width();
        let name_w = (w - 500.0).max(160.0);
        ui.horizontal(|ui| {
            for (label, width) in [
                ("", 24.0),
                ("BPM", 54.0),
                ("TON", 40.0),
                ("DURÉE", 52.0),
                ("NOTE", 70.0),
                ("ÉNERGIE", 50.0),
                ("TITRE", name_w),
                ("DOSSIER", 120.0),
            ] {
                cell(
                    ui,
                    width,
                    16.0,
                    label == "BPM",
                    RichText::new(label).small().color(DIM),
                );
            }
        });
        let master = s.bpm as f64;
        let (left, right) = (self.left, self.right);
        let mut dirty = false;
        egui::ScrollArea::vertical()
            .id_salt("morceaux")
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, self.rows.len(), |ui, range| {
                for i in range {
                    let row = self.rows[i].clone();
                    let selected = self.selected.as_ref() == Some(&row.path);
                    let id = ui.scope_id().with(("morceau", i));
                    let resp = ui
                        .dnd_drag_source(id, row.path.clone(), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(ROW - 4.0);
                                let mark = match row.score {
                                    Some(sc) if sc >= 0.8 => RichText::new("★★★").color(GREEN),
                                    Some(sc) if sc >= 0.55 => RichText::new("★★☆").color(ORANGE),
                                    Some(_) => RichText::new("★☆☆").color(DIM),
                                    None if row.played => RichText::new("✓").color(DIM),
                                    None => RichText::new(""),
                                };
                                cell(ui, 24.0, ROW - 4.0, false, mark.small());
                                let bpm = row
                                    .bpm
                                    .map(|b| format!("{b:.1}"))
                                    .unwrap_or_else(|| "?".into());
                                let near = row.bpm.is_some_and(|b| {
                                    [b, b * 2.0, b / 2.0]
                                        .iter()
                                        .any(|x| (x / master - 1.0).abs() <= 0.06)
                                });
                                cell(
                                    ui,
                                    54.0,
                                    ROW - 4.0,
                                    true,
                                    RichText::new(bpm).monospace().color(if near {
                                        TEXT
                                    } else {
                                        DIM
                                    }),
                                );
                                cell(
                                    ui,
                                    40.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.key.clone().unwrap_or_default())
                                        .color(VIOLET),
                                );
                                cell(
                                    ui,
                                    52.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.secs.map(clock).unwrap_or_default())
                                        .monospace()
                                        .color(DIM),
                                );
                                let stars = if row.note.stars > 0 { crate::live::stars_text(row.note.stars) } else { String::new() };
                                cell(ui, 70.0, ROW - 4.0, false, RichText::new(stars).color(GOLD));
                                ui.allocate_ui(Vec2::new(50.0, ROW - 4.0), |ui| {
                                    ui.set_min_size(Vec2::new(50.0, ROW - 4.0));
                                    if row.note.energy > 0 {
                                        let (r, _) = energy_bars(ui, Vec2::new(40.0, ROW - 9.0), row.note.energy, Sense::hover());
                                        if !row.vibe.is_empty() {
                                            r.on_hover_text(format!("énergie notée à la main : {}/5 — estimée d'après le son : {}", row.note.energy, row.vibe));
                                        }
                                    } else if row.auto > 0 {
                                        let (r, _) = energy_bars(ui, Vec2::new(40.0, ROW - 9.0), row.auto, Sense::hover());
                                        r.on_hover_text(format!("estimée d'après le son : énergie {} (note-la à la main pour la remplacer)", row.vibe));
                                    }
                                });
                                let color = if row.loaded {
                                    DECK[0]
                                } else if row.played {
                                    DIM
                                } else {
                                    TEXT
                                };
                                cell(
                                    ui,
                                    name_w,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.label.as_ref().filter(|_| self.lib_tags).unwrap_or(&row.name)).color(color),
                                );
                                cell(
                                    ui,
                                    120.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(&row.folder).small().color(DIM),
                                );
                            })
                        })
                        .response;
                    if selected {
                        ui.painter().rect_filled(
                            resp.rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(70, 120, 220, 40),
                        );
                    }
                    let mut click = ui.interact(resp.rect, id.with("clic"), Sense::click());
                    if !row.file.is_empty() {
                        click = click.on_hover_text(format!("fichier : {}\ntags du fichier : {}", row.name, row.file));
                    }
                    if click.clicked() {
                        self.selected = Some(row.path.clone());
                    }
                    let load = |d: usize, acts: &mut Acts| {
                        let path = row.path.clone();
                        acts.op(move |c, sh| {
                            if let Err(e) = c.load_checked(d, &path, sh, false) {
                                say(format!("  ✗ {e}"));
                            }
                        });
                    };
                    if click.double_clicked() {
                        let path = row.path.clone();
                        acts.op(move |c, sh| match c.free_deck(sh) {
                            Some(d) => {
                                if let Err(e) = c.load_checked(d, &path, sh, false) {
                                    say(format!("  ✗ {e}"));
                                }
                            }
                            None => {
                                say("  aucun deck libre : glisse le morceau sur un deck à l'arrêt")
                            }
                        });
                    }
                    click.context_menu(|ui| {
                        if ui
                            .button(format!("Charger sur {}", deck_letter(left)))
                            .clicked()
                        {
                            load(left, acts);
                            ui.close();
                        }
                        if ui
                            .button(format!("Charger sur {}", deck_letter(right)))
                            .clicked()
                        {
                            load(right, acts);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button("Ajouter à la file d'attente").clicked() {
                            let p = row.path.clone();
                            acts.op(move |c, _| c.queue_add(&p));
                            ui.close();
                        }
                        if !s.crates.is_empty() {
                            ui.separator();
                            ui.menu_button("Ajouter à une liste", |ui| {
                                for name in &s.crates {
                                    if ui.button(name).clicked() {
                                        let (n, p) = (name.clone(), row.path.clone());
                                        acts.op(move |c, _| c.crate_add(&n, &p));
                                        dirty = true;
                                        ui.close();
                                    }
                                }
                            });
                        }
                        ui.menu_button("Étoiles", |ui| {
                            for n in (0..=5u8).rev() {
                                let label = if n == 0 { "effacer".to_string() } else { crate::live::stars_text(n) };
                                if ui.button(label).clicked() {
                                    let p = row.path.clone();
                                    acts.op(move |c, _| c.set_note(&p, Some(n), None));
                                    dirty = true;
                                    ui.close();
                                }
                            }
                        });
                        // Analyse au double ou à la moitié : corrigée ici, sans charger le morceau.
                        if let Some(bpm) = row.bpm {
                            ui.separator();
                            for (label, how, new) in [("Tempo ×2", "x2", bpm * 2.0), ("Tempo ÷2", "/2", bpm / 2.0)] {
                                if ui.add_enabled(new > 20.0 && new < 400.0, egui::Button::new(format!("{label}  ({bpm:.1} → {new:.1})"))).on_hover_text("Corrige une analyse au double ou à la moitié ; la grille est alors tenue pour corrigée à la main").clicked() {
                                    let p = row.path.clone();
                                    acts.op(move |c, _| {
                                        c.fix_tempo(&p, how);
                                    });
                                    dirty = true;
                                    ui.close();
                                }
                            }
                        }
                    });
                }
            });
        if dirty {
            self.refresh_rows();
        }
    }

    // ─── Journal et ligne de commande ───────────────────────────────────────
}

/// Une ligne de la file (ou la file vide) reçoit un morceau glissé : il prend cette place.
pub(super) fn drop_into_queue(ui: &Ui, r: &egui::Response, at: usize, acts: &mut Acts) {
    if r.dnd_hover_payload::<PathBuf>().is_some() {
        let y = r.rect.top();
        ui.painter().hline(r.rect.x_range(), y, egui::Stroke::new(2.0, GOLD));
    }
    if let Some(p) = r.dnd_release_payload::<PathBuf>() {
        let p = (*p).clone();
        acts.op(move |c, _| c.queue_insert(&p, at));
    }
}
