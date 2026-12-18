//! Les decks : morceau, set .dj, entrée audio, plateau, tempo et grille.

use super::*;

/// Un morceau lâché depuis la bibliothèque sur cette zone : chargé sur le deck.
pub(super) fn drop_track(resp: &egui::Response, d: usize, acts: &mut Acts) {
    if let Some(pick) = resp.dnd_release_payload::<StylePick>() {
        acts.cmd(load_style_line(d, pick.0));
    }
    if resp.dnd_hover_payload::<PathBuf>().is_some() || resp.dnd_hover_payload::<StylePick>().is_some() {
        resp.ctx
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, resp.id))
            .rect_stroke(
                resp.rect,
                CornerRadius::same(8),
                Stroke::new(2.0, DECK[d]),
                StrokeKind::Inside,
            );
    }
    if let Some(path) = resp.dnd_release_payload::<PathBuf>() {
        let path = (*path).clone();
        acts.op(move |c, sh| {
            if let Err(e) = c.load_checked(d, &path, sh, false) {
                say(format!("  ✗ {e}"));
            }
        });
    }
}

/// La ligne de console qui pose un set tout fait sur un deck.
pub(super) fn load_style_line(d: usize, name: &str) -> String {
    format!("load {} {name}", deck_letter(d).to_ascii_lowercase())
}

/// Charge un fichier (set du dossier, morceau) sur un deck.
pub(super) fn load_file(d: usize, path: PathBuf, acts: &mut Acts) {
    acts.op(move |c, sh| {
        if let Err(e) = c.load_checked(d, &path, sh, false) {
            say(format!("  ✗ {e}"));
        }
    });
}

impl Gui {
    pub(super) fn decks_and_mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        // Trop étroit pour deux decks (éditeur ancré à côté) : le deck actif et la console de mixage.
        if full.width() < 1060.0 {
            let mix_w = 320.0f32.min(full.width() * 0.4);
            let deck = Rect::from_min_size(full.min, Vec2::new(full.width() - mix_w - 8.0, full.height()));
            let mixer = Rect::from_min_size(Pos2::new(deck.right() + 8.0, full.top()), Vec2::new(mix_w, full.height()));
            let d = if self.focus == self.right { self.right } else { self.left };
            ui.scope_builder(egui::UiBuilder::new().max_rect(deck), |ui| self.deck(ui, d, s, acts));
            ui.scope_builder(egui::UiBuilder::new().max_rect(mixer), |ui| self.mixer(ui, s, acts));
            ui.allocate_rect(full, Sense::hover());
            return;
        }
        let mix_w = 330.0f32.min(full.width() * 0.27);
        let deck_w = (full.width() - mix_w - 16.0) / 2.0;
        let left = Rect::from_min_size(full.min, Vec2::new(deck_w, full.height()));
        let mixer = Rect::from_min_size(
            Pos2::new(left.right() + 8.0, full.top()),
            Vec2::new(mix_w, full.height()),
        );
        let right = Rect::from_min_size(
            Pos2::new(mixer.right() + 8.0, full.top()),
            Vec2::new(deck_w, full.height()),
        );
        let (l, r) = (self.left, self.right);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            self.deck(ui, l, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(mixer), |ui| {
            self.mixer(ui, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            self.deck(ui, r, s, acts)
        });
        ui.allocate_rect(full, Sense::hover());
    }

    pub(super) fn deck(&mut self, ui: &mut Ui, d: usize, s: &Snap, acts: &mut Acts) {
        let ds = &s.decks[d];
        // Deck actif (clavier) : cadre lumineux.
        let stroke = if d == self.focus { Stroke::new(2.0, DECK[d].gamma_multiply(0.9)) } else { Stroke::new(1.0, DECK[d].gamma_multiply(0.3)) };
        let frame = panel_frame().stroke(stroke);
        let resp = frame
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                // En-tête : lettre, titre, choix du deck (A/C ou B/D).
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(deck_letter(d))
                            .size(22.0)
                            .strong()
                            .color(DECK[d]),
                    );
                    let (title, artist) = match &ds.content {
                        Content::Track(t) => {
                            let (a, ti) = crate::now::split_artist(&t.name);
                            (ti.to_string(), a.unwrap_or("").to_string())
                        }
                        Content::Set { name, .. } => (name.clone(), "set .dj".into()),
                        Content::Input { .. } => ("Entrée audio".into(), "en direct".into()),
                        Content::Empty => ("Deck vide".into(), "glisse un morceau ici".into()),
                    };
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(16.0).strong());
                        ui.label(RichText::new(artist).color(DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let other = if d.is_multiple_of(2) { [0, 2] } else { [1, 3] };
                        for o in other.into_iter().rev() {
                            if ui
                                .add(pill(deck_letter(o).to_string().as_str(), o == d, DECK[o]))
                                .on_hover_text("Deck affiché de ce côté")
                                .clicked()
                            {
                                self.set_focus(o);
                            }
                        }
                        ui.add_space(8.0);
                        let sets = ui.add(pill("SETS", false, DECK[d])).on_hover_text("Poser un set sur ce deck : un set tout fait (36 styles, par famille) ou un de tes sets .dj");
                        egui::Popup::menu(&sets).show(|ui| self.sets_menu(ui, d, acts));
                        if matches!(ds.content, Content::Track(_)) {
                            ui.add_space(8.0);
                            if ui.add(pill("VINYL", self.vinyl, TEAL)).on_hover_text("Mode vinyle (tous les decks) : le disque et la forme d'onde scratchent. Coupé : ils poussent ou retiennent le morceau (pour caler à l'oreille)").clicked() {
                                self.vinyl = !self.vinyl;
                            }
                            if ui.add(pill("GRILLE", self.grid_open[d], ORANGE)).on_hover_text("Corriger le tempo et le premier temps du morceau (gardé pour la suite)").clicked() {
                                self.grid_open[d] = !self.grid_open[d];
                                self.grid_bpm[d].clear();
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                match &ds.content {
                    Content::Track(t) => self.track_deck(ui, d, t, ds, s, acts),
                    Content::Set { name, versions, cursor, tracks, path, scenes, error } => {
                        let editing = self.editor.as_ref().is_some_and(|e| e.deck == d);
                        match set_deck(ui, d, (*versions, *cursor), tracks, (scenes, s.scene.as_deref()), error.as_deref(), (editing, self.steps_open[d], self.code_live[d], s.varies[d], self.piano_open), s.keys.as_ref().filter(|k| k.0 == d).map(|k| (k.1.as_str(), k.2)), &s.locks[d], acts) {
                            Some(SetOpen::Code) if editing => self.editor = None,
                            Some(SetOpen::Code) => self.open_editor(d, path, name),
                            Some(SetOpen::Steps) => self.steps_open[d] = !self.steps_open[d],
                            Some(SetOpen::Live) => self.code_live[d] = !self.code_live[d],
                            Some(SetOpen::Piano) => {
                                self.piano_open = !self.piano_open;
                                if !self.piano_open {
                                    self.piano_release(acts);
                                } else if s.keys.is_none() {
                                    // Rien d'armé : le clavier virtuel joue la piste `lead` de ce set.
                                    acts.cmd(format!("clavier {} lead", deck_letter(d).to_ascii_lowercase()));
                                }
                            }
                            None => {}
                        }
                        if self.steps_open[d] {
                            // En « nouveau set », la fenêtre montre et modifie la copie (une fois faite).
                            let fork = s.forks[d].clone().filter(|_| self.steps_new[d]);
                            let shown = fork.as_ref().and_then(|(k, _)| match &s.decks.get(*k)?.content {
                                Content::Set { tracks, .. } => Some(tracks.clone()),
                                _ => None,
                            });
                            self.steps_window(ui.ctx(), d, path, name, shown.as_deref().unwrap_or(tracks), fork, acts);
                        }
                        if self.code_live[d] {
                            self.code_view(ui, d, s, acts);
                        }
                    }
                    Content::Input { follow } => input_deck(ui, *follow, self.meters[d], acts),
                    Content::Empty => {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("⬇").size(40.0).color(DIM));
                            ui.label(
                                RichText::new(
                                    "Glisse un morceau de la bibliothèque, ou double-clique dessus",
                                )
                                .color(DIM),
                            );
                            ui.add_space(14.0);
                            let sets = ui.add(big("POSER UN SET TOUT FAIT", false, DECK[d])).on_hover_text("36 sets prêts à jouer, par famille, et tes sets .dj : le set choisi entre sur la prochaine mesure");
                            egui::Popup::menu(&sets).show(|ui| self.sets_menu(ui, d, acts));
                            ui.add_space(4.0);
                            ui.label(RichText::new(format!("ou dans la console : load {} jungle   ·   sets en donne la liste", deck_letter(d).to_ascii_lowercase())).small().color(DIM));
                        });
                    }
                }
            })
            .response;
        if self.grid_open[d]
            && let Content::Track(t) = &ds.content
        {
            self.grid_window(ui.ctx(), d, t, resp.rect, acts);
        }
        let zone = ui.interact(resp.rect, ui.scope_id().with(("deck", d)), Sense::hover());
        drop_track(&zone, d, acts);
        if ui.input(|i| i.pointer.primary_pressed() && i.pointer.interact_pos().is_some_and(|p| resp.rect.contains(p))) {
            self.focus = d;
        }
    }

    pub(super) fn grid_window(&mut self, ctx: &egui::Context, d: usize, t: &TrackSnap, at: egui::Rect, acts: &mut Acts) {
        let l = deck_letter(d).to_ascii_lowercase();
        let mut open = true;
        egui::Window::new(RichText::new(format!("Grille du deck {}", deck_letter(d))).color(DECK[d]))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(at.left_top() + Vec2::new(24.0, at.height() * 0.55))
            .show(ctx, |ui| {
                let m = &t.meta;
                let how = if m.manual { "corrigée à la main" } else { "analyse automatique" };
                ui.label(RichText::new(format!("{:.2} bpm · 1er temps à {:.3} s · {how}", m.bpm, m.first_beat)).monospace());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Tempo :");
                    let r = ui.add(egui::TextEdit::singleline(&mut self.grid_bpm[d]).hint_text(format!("{:.2}", m.bpm)).desired_width(70.0));
                    let typed = self.grid_bpm[d].trim().replace(',', ".").parse::<f64>().ok().filter(|b| (40.0..=300.0).contains(b));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if let Some(b) = typed
                        && (ui.button("Appliquer").clicked() || enter)
                    {
                        acts.cmd(format!("grid {l} bpm {b}"));
                        self.grid_bpm[d].clear();
                    }
                    if ui.button("×2").on_hover_text("Tempo doublé (analyse à la moitié)").clicked() {
                        acts.cmd(format!("grid {l} x2"));
                    }
                    if ui.button("÷2").on_hover_text("Tempo divisé par deux (analyse au double)").clicked() {
                        acts.cmd(format!("grid {l} /2"));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Premier temps :");
                    for (label, ms) in [("◀ 10 ms", -10), ("◀ 1", -1), ("1 ▶", 1), ("10 ms ▶", 10)] {
                        if ui.button(label).on_hover_text("Décale la grille (millisecondes)").clicked() {
                            acts.cmd(format!("grid {l} {ms:+}"));
                        }
                    }
                    if ui.add(pill("ICI", false, ORANGE)).on_hover_text("La position actuelle devient un premier temps de mesure").clicked() {
                        acts.cmd(format!("grid {l} here"));
                    }
                });
                ui.label(RichText::new("Arrête le morceau sur le coup de grosse caisse qui ouvre une mesure, puis ICI. La forme d'onde zoomée montre la grille ; c'est gardé pour les prochaines fois.").small().color(DIM));
            });
        if !open {
            self.grid_open[d] = false;
        }
    }

    /// La bibliothèque sera relue à la prochaine image (après une note ou un ajout à une liste).
    /// Le chiffre du tempo, réglable sur place : glisser vers le haut ou le bas (Maj : au centième),
    /// molette (Ctrl : au bpm entier), double-clic pour taper la valeur, clic droit pour l'arrondir.
    /// `who` : `DECKS` pour le maître, sinon le deck. Rend le tempo voulu.
    pub(super) fn bpm_number(&mut self, ui: &mut Ui, who: usize, bpm: f32, size: f32, locked: Option<&str>) -> Option<f32> {
        if let Some((w, text)) = &mut self.bpm_edit
            && *w == who
        {
            let r = ui.add(egui::TextEdit::singleline(text).font(FontId::monospace(size * 0.75)).desired_width(size * 3.0).hint_text(format!("{bpm:.1}")));
            if self.bpm_focus {
                r.request_focus();
                self.bpm_focus = false;
            }
            if r.lost_focus() {
                let typed = text.trim().replace(',', ".").parse::<f32>().ok().filter(|b| b.is_finite() && *b > 0.0);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                self.bpm_edit = None;
                return if enter { typed } else { None };
            }
            return None;
        }
        let r = ui.add(egui::Label::new(RichText::new(format!("{bpm:.1}")).size(size).strong().monospace()).sense(Sense::click_and_drag()));
        if let Some(why) = locked {
            r.on_hover_text(why);
            return None;
        }
        let r = r.on_hover_cursor(egui::CursorIcon::ResizeVertical).on_hover_text(
            "Tempo : glisse vers le haut ou le bas (Maj : plus fin) · molette ±0,1 (Ctrl : ±1) · double-clic : taper la valeur · clic droit : arrondir",
        );
        let round = |b: f32| (b * 100.0).round() / 100.0;
        if r.double_clicked() {
            self.bpm_edit = Some((who, format!("{bpm:.2}")));
            self.bpm_focus = true;
            return None;
        }
        if r.secondary_clicked() {
            return Some(bpm.round());
        }
        if r.drag_started() {
            self.bpm_drag = bpm;
        }
        if r.dragged() {
            let dy = r.drag_delta().y;
            if dy != 0.0 {
                let rate = if ui.input(|i| i.modifiers.shift) { 0.01 } else { 0.05 };
                self.bpm_drag -= dy * rate;
                return Some(round(self.bpm_drag));
            }
            return None;
        }
        if r.hovered() {
            let (notches, coarse) = ui.input(|i| {
                let mut n = 0.0;
                for e in &i.events {
                    match e {
                        egui::Event::MouseWheel { unit, delta, .. } => {
                            let v = delta.y + delta.x;
                            n += if *unit == egui::MouseWheelUnit::Point { v / 50.0 } else { v };
                        }
                        egui::Event::Zoom(f) if *f != 1.0 => n += if *f > 1.0 { 1.0 } else { -1.0 },
                        _ => {}
                    }
                }
                (n, i.modifiers.ctrl || i.events.iter().any(|e| matches!(e, egui::Event::Zoom(_))))
            });
            self.bpm_wheel += notches;
            let whole = self.bpm_wheel.trunc();
            if whole != 0.0 {
                self.bpm_wheel -= whole;
                return Some(round(bpm + whole * if coarse { 1.0 } else { 0.1 }));
            }
        } else {
            self.bpm_wheel = 0.0;
        }
        None
    }

    pub(super) fn track_deck(
        &mut self,
        ui: &mut Ui,
        d: usize,
        t: &TrackSnap,
        ds: &DeckSnap,
        s: &Snap,
        acts: &mut Acts,
    ) {
        let v = ds.view;
        // Infos : tempo, tonalité, temps, phase.
        ui.horizontal(|ui| {
            let locked = (s.external && v.sync).then_some("Synchronisé sur l'horloge MIDI externe : coupe la sync pour régler son pitch");
            if let Some(b) = self.bpm_number(ui, d, v.bpm, 26.0, locked) {
                acts.op(move |c, sh| c.set_tempo(Some(d), b, sh));
            }
            let pct = if t.meta.bpm > 0.0 { (v.bpm as f64 / t.meta.bpm - 1.0) * 100.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{:+.1} %", pct)).small().color(DIM));
                ui.label(RichText::new(format!("{:.1} orig.", t.meta.bpm)).small().color(DIM));
            });
            ui.add_space(8.0);
            if let Some(k) = ds.key {
                let color = match ds.key_ok {
                    Some(true) => GREEN,
                    Some(false) => RED,
                    None => VIOLET,
                };
                let semis = if ds.semis != 0 { format!(" {:+}", ds.semis) } else { String::new() };
                egui::Frame::new().fill(color.gamma_multiply(0.2)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                    ui.label(RichText::new(format!("{}{semis}", k.camelot())).strong().color(color)).on_hover_text("Tonalité entendue (vert : se mixe avec ce qui joue, rouge : risque de fausse note)");
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let left = (t.secs - v.secs).max(0.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                    ui.label(RichText::new(format!("-{}", clock(left))).size(18.0).monospace().color(if left < 30.0 && v.playing { RED } else { TEXT }));
                    ui.label(RichText::new(clock(v.secs)).small().monospace().color(DIM));
                });
                phase_meter(ui, v.phase, v.bpm);
            });
        });
        ui.add_space(6.0);
        // Platine, transport et pitch.
        ui.horizontal(|ui| {
            let size = (ui.available_height() - 180.0).clamp(110.0, 190.0);
            self.platter(ui, d, size, v, t, acts);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                let btn = Vec2::new(70.0, 34.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_sized(btn, big("CUE", v.waiting, ORANGE))
                        .on_hover_text("À l'arrêt : pose le point de cue. En lecture : y revient")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.cue_point(d, sh));
                    }
                    let play = if v.playing { "⏸" } else { "▶" };
                    if ui.add_sized(btn, big(play, v.playing, GREEN)).clicked() {
                        acts.op(move |c, sh| c.play_deck(d, sh));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("SYNC", v.sync, BLUE))
                        .on_hover_text("Tempo et phase calés sur le maître")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.toggle_sync(d, None, sh));
                    }
                    if ui
                        .add_sized(small, pill("KEYLOCK", v.keylock, BLUE))
                        .on_hover_text("Le tempo change sans changer la hauteur")
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_keylock(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("KEY SYNC", ds.semis != 0, VIOLET))
                        .on_hover_text("Transpose pour s'accorder avec le morceau qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.key_match(d, sh));
                    }
                    if ui
                        .add_sized(small, pill("SLIP", ds.slip, BLUE))
                        .on_hover_text(
                            "En sortant d'une boucle, le morceau reprend où il en serait",
                        )
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_slip(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(46.0, 24.0);
                    let jump = s.loop_size.max(4.0) * 4.0;
                    if ui
                        .add_sized(small, pill("◀◀", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en arrière"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, -jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("▶▶", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en avant"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("MIX", s.mixing, ORANGE))
                        .on_hover_text("Transition automatique vers ce deck depuis celui qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| mix_into(c, d, sh));
                    }
                });
                // Stems : voix, batterie, basse, mélodie (clic : coupe / rétablit ; clic droit : seul).
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    match v.stems {
                        Some(g) => {
                            const LABELS: [&str; 4] = ["VOIX", "BATT", "BASSE", "MÉLO"];
                            const COLORS: [Color32; 4] = [VIOLET, ORANGE, RED, BLUE];
                            let solo = |k: usize| (0..4).all(|i| (g[i] > 0.5) == (i == k));
                            for k in 0..4 {
                                let name = crate::stems::NAMES[k];
                                let r = ui
                                    .add_sized(Vec2::new(35.0, 24.0), pill(LABELS[k], g[k] > 0.5, COLORS[k]))
                                    .on_hover_text(format!("{name} : clic pour couper ou rétablir, clic droit pour l'écouter seule (re-clic droit : tout)"));
                                if r.clicked() {
                                    acts.op(move |c, sh| c.toggle_stem(d, k, sh));
                                } else if r.secondary_clicked() {
                                    let want: [Option<f32>; 4] = if solo(k) { [Some(1.0); 4] } else { std::array::from_fn(|i| Some(if i == k { 1.0 } else { 0.0 })) };
                                    acts.op(move |c, sh| c.set_stems(d, want, sh));
                                }
                            }
                        }
                        None => {
                            let job = s.stems_job.as_ref().filter(|p| p.path == t.path);
                            let (label, tip) = match job {
                                Some(p) => (
                                    p.frac.map_or_else(|| "STEMS …".to_string(), |f| format!("STEMS {:.0} %", f * 100.0)),
                                    format!("{} en cours, en fond : la musique continue", p.stage),
                                ),
                                None if s.stems_waiting.contains(&t.path) => ("STEMS (en attente)".into(), "Dans la file de séparation".into()),
                                None => (
                                    "STEMS".into(),
                                    "Sépare le morceau en voix, batterie, basse et mélodie (en fond, gardé en cache). La première fois, Platine télécharge le séparateur (290 Mo)".into(),
                                ),
                            };
                            if ui.add_sized(Vec2::new(148.0, 24.0), pill(&label, job.is_some(), VIOLET)).on_hover_text(tip).clicked() && job.is_none() {
                                acts.op(move |c, sh| c.stems_deck(d, sh));
                            }
                        }
                    }
                });
                // Capture de la phrase en cours (pad ou set .dj) et transcription en code.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let bars = self.capture_bars;
                    let r = ui.add_sized(Vec2::new(84.0, 22.0), pill(&format!("⤓ CAPT {bars}m"), false, TEAL)).on_hover_text(format!(
                        "Capture la phrase de {bars} mesure(s) en cours, prise dans le fichier (avec les stems tels que tu les entends) :\nclic : boucle calée sur le premier pad libre · clic droit : sample et piste du set .dj chargé\nmolette : longueur (1 à 16 mesures) · en console : `capture {} {bars} voix`",
                        deck_letter(d).to_ascii_lowercase()
                    ));
                    if r.hovered() {
                        let wheel: f32 = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y) } else { None }).sum());
                        const LENS: [u32; 5] = [1, 2, 4, 8, 16];
                        let i = LENS.iter().position(|l| *l == bars).unwrap_or(2);
                        if wheel > 0.0 {
                            self.capture_bars = LENS[(i + 1).min(LENS.len() - 1)];
                        } else if wheel < 0.0 {
                            self.capture_bars = LENS[i.saturating_sub(1)];
                        }
                    }
                    if r.clicked() {
                        acts.op(move |c, sh| c.capture(d, bars, None, crate::live::CaptureTo::Pad(None), sh));
                    } else if r.secondary_clicked() {
                        acts.op(move |c, sh| c.capture(d, bars, None, crate::live::CaptureTo::Set, sh));
                    }
                    if ui
                        .add_sized(Vec2::new(61.0, 22.0), pill("→ CODE", false, GOLD))
                        .on_hover_text(format!("Du morceau au code : la batterie et la basse de la phrase en cours ({bars} mesures) écrites en set .dj, calé sur ce morceau et chargé sur un deck libre (stems calculés au besoin)"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.transcribe(d, bars, sh));
                    }
                });
            });
            // Pitch.
            let pct = if t.meta.bpm > 0.0 {
                ((v.bpm as f64 / t.meta.bpm - 1.0) * 100.0) as f32
            } else {
                0.0
            };
            if let Some(nv) = vfader(
                ui,
                ui.scope_id().with(("pitch", d)),
                (pct + 8.0) / 16.0,
                Vec2::new(30.0, (ui.available_height() - 180.0).clamp(110.0, 190.0)),
                DECK[d],
                true,
            ) {
                let p = nv * 16.0 - 8.0;
                let sync = v.sync;
                acts.op(move |c, sh| {
                    if sync {
                        c.toggle_sync(d, Some(false), sh);
                    }
                    c.deck_cmd(d, DeckOp::Pitch(p as f64 / 100.0));
                });
            }
        });
        ui.add_space(6.0);
        self.pads(ui, d, t, ds, acts);
    }

    /// Platine : disque qui tourne avec la lecture ; on l'attrape pour pousser, retenir ou se déplacer.
    pub(super) fn platter(
        &mut self,
        ui: &mut Ui,
        d: usize,
        size: f32,
        v: DeckView,
        t: &TrackSnap,
        acts: &mut Acts,
    ) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::drag());
        let p = ui.painter_at(rect);
        let c = rect.center();
        let r = size / 2.0 - 2.0;
        p.circle_filled(c, r, Color32::from_rgb(16, 17, 21));
        for k in 1..7 {
            p.circle_stroke(
                c,
                r * (0.42 + k as f32 * 0.08),
                Stroke::new(1.0, Color32::from_rgb(28, 30, 36)),
            );
        }
        // Anneau de progression.
        if t.secs > 0.0 {
            let frac = (v.secs / t.secs).clamp(0.0, 1.0) as f32;
            arc(
                &p,
                c,
                r,
                -std::f32::consts::FRAC_PI_2,
                -std::f32::consts::FRAC_PI_2 + frac * std::f32::consts::TAU,
                Stroke::new(4.0, DECK[d]),
            );
        }
        p.circle_filled(c, r * 0.32, DECK[d].gamma_multiply(0.85));
        p.circle_filled(c, 3.0, BG);
        // 33 ⅓ tours par minute.
        let angle =
            (v.secs * 33.333 / 60.0 * std::f64::consts::TAU) as f32 - std::f32::consts::FRAC_PI_2;
        let dir = Vec2::new(angle.cos(), angle.sin());
        p.line_segment(
            [c + dir * r * 0.34, c + dir * r * 0.95],
            Stroke::new(3.0, Color32::WHITE),
        );
        let vinyl = self.vinyl;
        if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let a = (pos.y - c.y).atan2(pos.x - c.x);
            match self.jog[d] {
                Some(prev) => {
                    let mut delta = a - prev;
                    if delta > std::f32::consts::PI {
                        delta -= std::f32::consts::TAU;
                    } else if delta < -std::f32::consts::PI {
                        delta += std::f32::consts::TAU;
                    }
                    if vinyl {
                        // Un tour de disque = 1,8 s de musique (33 ⅓ tours par minute).
                        let at = (self.scratch_at[d].unwrap_or(v.secs) + delta as f64 / std::f64::consts::TAU * 1.8).clamp(0.0, t.secs);
                        self.scratch_at[d] = Some(at);
                        self.jog[d] = Some(a);
                        acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                    } else {
                        let steps = (delta.to_degrees() / 3.0).round() as i32;
                        if steps != 0 {
                            acts.op(move |c, sh| c.jog(d, steps, sh));
                            self.jog[d] = Some(a);
                        }
                    }
                }
                None => {
                    self.jog[d] = Some(a);
                    if vinyl {
                        // La main se pose : le disque s'arrête sous elle.
                        let at = v.secs;
                        self.scratch_at[d] = Some(at);
                        acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                    }
                }
            }
        } else if self.jog[d].take().is_some() && self.scratch_at[d].take().is_some() {
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(None)));
        }
        resp.on_hover_text(if vinyl {
            "VINYL : attrape le disque pour scratcher (le son suit ta main) ; lâche-le, il repart (en SLIP : là où il en serait)"
        } else {
            "Attrape le disque : en lecture, pousse ou retient ; à l'arrêt, avance ou recule"
        });
    }
}

/// Ce qu'on ouvre depuis un deck .dj.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum SetOpen {
    Code,
    Steps,
    Live,
    Piano,
}

/// Deck qui joue un set .dj : versions, scènes, pistes, erreur. Rend la fenêtre à ouvrir ou fermer.
#[allow(clippy::too_many_arguments)]
pub(super) fn set_deck(
    ui: &mut Ui,
    d: usize,
    (versions, cursor): (usize, usize),
    tracks: &[(String, bool)],
    (scenes, current): (&[String], Option<&str>),
    error: Option<&str>,
    (editing, stepping, live, varying, piano): (bool, bool, bool, bool, bool),
    keys: Option<(&str, Option<(u32, usize)>)>,
    locks: &[String],
    acts: &mut Acts,
) -> Option<SetOpen> {
    let mut open = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("version {} / {}", cursor + 1, versions.max(1))).color(DIM));
        if ui
            .add(pill("◀ back", false, DIM))
            .on_hover_text("Version précédente du fichier")
            .clicked()
        {
            acts.cmd("back");
        }
        if ui.add(pill("fwd ▶", false, DIM)).clicked() {
            acts.cmd("fwd");
        }
        if ui.add(pill("▶ play", false, GREEN)).clicked() {
            acts.cmd("play");
        }
        if ui.add(pill("■ stop", false, RED)).clicked() {
            acts.cmd("stop");
        }
        if ui
            .add(pill("✎ CODE", editing, VIOLET))
            .on_hover_text("Modifier le code du set ici, vérifié pendant qu'on tape")
            .clicked()
        {
            open = Some(SetOpen::Code);
        }
        if ui
            .add(pill("▦ PAS", stepping, GOLD))
            .on_hover_text("Séquenceur 16 pas : clique pour poser ou enlever un coup")
            .clicked()
        {
            open = Some(SetOpen::Steps);
        }
        if ui
            .add(pill("◉ DIRECT", live, TEAL))
            .on_hover_text("Le code en action, comme sur l'écran public, et qu'on touche : pas, pistes, nombres, lignes")
            .clicked()
        {
            open = Some(SetOpen::Live);
        }
        let l = deck_letter(d).to_ascii_lowercase();
        let r = ui.add(pill("✱ VARIE", varying, ORANGE)).on_hover_text(if varying {
            "Le set varie tout seul toutes les 8 mesures — clic : retour au code du fichier · clic droit : garder la variation qui joue (écrite dans le fichier)"
        } else {
            "Variations génératives : toutes les 8 mesures, quelques coups ajoutés, enlevés ou déplacés, une note qui bouge — le fichier ne change pas (`varie c 0.6 toutes 4` pour régler)"
        });
        if r.clicked() {
            acts.cmd(if varying { format!("varie {l} off") } else { format!("varie {l}") });
        } else if r.secondary_clicked() && varying {
            acts.cmd(format!("varie {l} garde"));
        }
        // Clavier MIDI : arme la piste `lead` (créée au besoin), puis enregistre une boucle.
        let (label, color) = match keys {
            Some((_, Some((b, n)))) => (format!("● REC {b}m · {n}"), RED),
            Some((t, None)) => (format!("♫ {t}"), BLUE),
            None => ("♫ CLAVIER".to_string(), BLUE),
        };
        let r = ui.add(pill(&label, keys.is_some(), color)).on_hover_text(match keys {
            None => "Ton clavier MIDI joue ce set : clic pour armer la piste `lead` (créée au besoin, `clavier a basse saw` pour une autre)",
            Some((_, None)) => "Clic : enregistre une boucle de 4 mesures (écrite dans le set à chaque tour) · clic droit : clavier off",
            Some(_) => "Clic : fin de l'enregistrement · `clavier efface` : oublie la prise · clic droit : clavier off",
        });
        if r.clicked() {
            acts.cmd(match keys {
                None => format!("clavier {l} lead"),
                Some((_, None)) => "clavier rec 4".to_string(),
                Some(_) => "clavier rec off".to_string(),
            });
        } else if r.secondary_clicked() {
            acts.cmd("clavier off");
        }
        if ui
            .add(pill("⌨ VIRTUEL", piano, BLUE))
            .on_hover_text("Clavier virtuel : joue à la souris ou au clavier de l'ordinateur (Q S D F… / Z E T…), comme un clavier MIDI branché")
            .clicked()
        {
            open = Some(SetOpen::Piano);
        }
    });
    if let Some(e) = error {
        let r = ui.add(egui::Label::new(RichText::new(format!("✗ {e} — l'ancienne version joue toujours")).small().color(RED)).sense(Sense::click())).on_hover_text("Clic droit : copier l'erreur");
        r.context_menu(|ui| {
            if ui.button("Copier l'erreur").clicked() {
                ui.ctx().copy_text(format!("[{}] {e}", deck_letter(d)));
                ui.close();
            }
        });
    }
    if !scenes.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new("Scènes (à la prochaine mesure)").small().color(DIM));
        ui.horizontal_wrapped(|ui| {
            for name in scenes {
                let full = if d == 0 { name.clone() } else { format!("{}.{name}", deck_letter(d).to_ascii_lowercase()) };
                if ui.add(pill(name, current == Some(full.as_str()), GOLD)).clicked() {
                    acts.cmd(format!("scene {full}"));
                }
            }
            if ui.add(pill("tout", false, DIM)).on_hover_text("Toutes les pistes de ce deck").clicked() {
                acts.op(move |c, _| c.scene_all_deck(d));
            }
        });
    }
    ui.add_space(4.0);
    ui.label(
        RichText::new("Pistes (clic : coupe / rétablit · clic droit : verrouille contre les variations et le morphing)")
            .small()
            .color(DIM),
    );
    ui.horizontal_wrapped(|ui| {
        let l = deck_letter(d).to_ascii_lowercase();
        for (name, muted) in tracks {
            let short = name.split_once('.').map_or(name.as_str(), |(_, n)| n);
            let locked = locks.iter().any(|k| k == short);
            let label = if locked { format!("🔒 {short}") } else { short.to_string() };
            let r = ui.add(pill(&label, !*muted, DECK[d]));
            if r.clicked() {
                acts.cmd(format!("{} {name}", if *muted { "unmute" } else { "mute" }));
            } else if r.secondary_clicked() {
                acts.cmd(format!("varie {l} {} {short}", if locked { "libre" } else { "verrou" }));
            }
            if locked {
                r.on_hover_text("Verrouillée : ni les variations ni le morphing n'y touchent — clic droit pour la rendre");
            }
        }
    });
    open
}

pub(super) fn input_deck(ui: &mut Ui, follow: bool, level: f32, acts: &mut Acts) {
    ui.label(
        RichText::new("Le son de l'entrée passe par la tranche : volume, EQ, filtre, crossfader.")
            .color(DIM),
    );
    ui.add_space(6.0);
    meter_h(ui, level, ui.available_width().min(320.0));
    ui.add_space(6.0);
    if ui
        .add(pill("FOLLOW", follow, BLUE))
        .on_hover_text("Le set suit le tempo de l'entrée (réanalysé toutes les 2 s)")
        .clicked()
    {
        acts.cmd(if follow { "follow off" } else { "follow" });
    }
}

// ─── Petits éléments dessinés ───────────────────────────────────────────────
