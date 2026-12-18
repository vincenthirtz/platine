//! Onglet PILOTE et plan de soirée.

use super::*;

impl Gui {
    /// Onglet PILOTE : marche, style, animations, ce qui est prévu, et pourquoi.
    pub(super) fn pilot_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            let on = s.pilot.is_some();
            if ui
                .add(pill(if on { "● AUX COMMANDES" } else { "PRENDRE LES COMMANDES" }, on, GREEN))
                .on_hover_text("Platine choisit, charge, cale et enchaîne les morceaux toute seule")
                .clicked()
            {
                acts.cmd(if on { "pilote off" } else { "pilote on" });
            }
            let Some(p) = &s.pilot else { return };
            ui.separator();
            for st in crate::pilot::STYLES {
                if ui.add(pill(st.label(), p.style == st, VIOLET)).clicked() {
                    acts.cmd(format!("pilote style {}", st.key()));
                }
            }
            ui.separator();
            ui.label(RichText::new("animations").small().color(DIM));
            for n in 0..=3u8 {
                if ui
                    .add(pill(&n.to_string(), p.fx == n, ORANGE))
                    .on_hover_text(match n {
                        0 => "Aucune",
                        1 => "Écho sur la fin du morceau qui sort",
                        2 => "+ le suivant entre filtré et s'ouvre",
                        _ => "+ un éclat de reverb quand les basses changent",
                    })
                    .clicked()
                {
                    acts.cmd(format!("pilote fx {n}"));
                }
            }
            ui.separator();
            if ui.add(pill("MAINTENANT", false, RED)).on_hover_text("Enchaîner à la prochaine mesure").clicked() {
                acts.cmd("pilote maintenant");
            }
            if ui.add(pill("+8 MESURES", false, TEAL)).on_hover_text("Rester un peu plus sur ce morceau").clicked() {
                acts.cmd("pilote prolonger");
            }
            if ui.add(pill("AUTRE", false, GOLD)).on_hover_text("Choisir un autre morceau suivant").clicked() {
                acts.cmd("pilote autre");
            }
            if ui.add(pill("🎧 ESSAI", false, VIOLET)).on_hover_text("Écouter d'avance, au casque, la transition qu'il a prévue (la salle n'entend rien) — `essai stop` l'arrête").clicked() {
                acts.cmd("pilote essai");
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("TON STYLE").small().color(VIOLET));
            match &s.style {
                Some((text, on)) => {
                    if ui.add(pill(if *on { "● EN MARCHE" } else { "COUPÉ" }, *on, VIOLET)).on_hover_text("Le pilote et AUTO choisissent les transitions comme toi quand rien n'en impose une").clicked() {
                        acts.cmd(if *on { "style off" } else { "style on" });
                    }
                    ui.label(RichText::new(text).small().color(if *on { TEXT } else { DIM }));
                }
                None => {
                    ui.label(RichText::new("rien d'appris : Platine relit tes scripts de soirée (.mix) et retient tes transitions").small().color(DIM));
                }
            }
            if ui.add(pill("APPRENDRE", false, VIOLET)).on_hover_text("Relire les scripts de soirée (Musique\\Platine, `script on` pendant un mix pour en écrire)").clicked() {
                acts.cmd("style apprends");
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("RÈGLES").small().color(GOLD)).on_hover_text(
                "Dans la console :\n\
                 pilote interdit echo frein — transitions jamais faites\n\
                 pilote seulement fondu basses — rien d'autre\n\
                 pilote bpm 120 130 — tempo des morceaux choisis\n\
                 pilote evite MOTS / prefere MOTS — artiste, titre, dossier\n\
                 pilote verrou a|b|c|d|tempo|ton — ce qu'il ne touche pas\n\
                 pilote regles off — tout effacer\n\n\
                 Elles sont gardées d'une soirée à l'autre, sauf les verrous de deck.",
            );
            if s.pilot_rules.is_empty() {
                ui.label(RichText::new("aucune — le pilote choisit librement (survole RÈGLES pour les commandes)").small().color(DIM));
            } else {
                ui.label(RichText::new(s.pilot_rules.join(" · ")).small().color(TEXT));
                if ui.add(pill("EFFACER", false, DIM)).on_hover_text("Retirer toutes les règles (elles ne reviendront pas au prochain lancement)").clicked() {
                    acts.cmd("pilote regles off");
                }
            }
            if ui.add(pill("SIMULER", false, GOLD)).on_hover_text("Les 8 prochains choix du pilote avec ces règles, dans le journal — rien n'est chargé").clicked() {
                acts.cmd("pilote simule 8");
            }
        });
        ui.add_space(4.0);
        let Some(p) = &s.pilot else {
            ui.label(
                RichText::new(
                    "Le pilote choisit le suivant (ta file d'abord, sinon le meilleur de la bibliothèque : tempo, tonalité, énergie, variété, demandes du public), \
                     décide la transition d'après la structure des deux morceaux, la cale sur les phrases, accorde les tonalités, fait glisser le tempo, \
                     et ne laisse jamais de silence. Pose toi-même un morceau sur l'autre deck : il le prend.",
                )
                .color(DIM),
            );
            return;
        };
        egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            match &p.next {
                Some((name, d, why)) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("ENSUITE").small().color(DIM));
                        ui.label(RichText::new(name).strong().color(DECK[*d]));
                        ui.label(RichText::new(format!("sur {} — {why}", deck_letter(*d))).color(DIM));
                    });
                    match &p.transition {
                        Some((kind, bars, wait, why)) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("TRANSITION").small().color(DIM));
                                ui.label(RichText::new(format!("{kind} · {bars} mesure{}", if *bars > 1.0 { "s" } else { "" })).strong().color(GREEN));
                                ui.label(RichText::new(if *wait > 0.0 { format!("dans {}", crate::live::clock(*wait)) } else { "maintenant".into() }).monospace().color(TEXT));
                                ui.label(RichText::new(why).color(DIM));
                            });
                        }
                        None => {
                            ui.label(RichText::new("chargement et analyse du suivant…").color(DIM));
                        }
                    }
                }
                None => {
                    ui.label(RichText::new(if s.mixing { "transition en cours…" } else { "je choisis le suivant…" }).color(DIM));
                }
            }
        });
        ui.add_space(2.0);
        egui::ScrollArea::vertical().id_salt("pilote-journal").auto_shrink([false; 2]).stick_to_bottom(true).show(ui, |ui| {
            for l in &p.log {
                ui.label(RichText::new(l).small().monospace().color(DIM));
            }
        });
    }

    /// Fenêtre du planificateur : durée, courbe, source, puis la file d'attente est remplie.
    pub(super) fn plan_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let mut open = self.plan_open;
        let mut build = false;
        egui::Window::new(RichText::new("Planifier la soirée").color(GOLD))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Durée :");
                    ui.add(egui::Slider::new(&mut self.plan_minutes, 30.0..=360.0).step_by(15.0).custom_formatter(|m, _| crate::live::fmt_minutes(m * 60.0)));
                });
                ui.add_space(4.0);
                ui.label("Courbe d'énergie :");
                ui.horizontal(|ui| {
                    for c in crate::plan::CURVES {
                        let sel = self.plan_curve == c;
                        let (rect, r) = ui.allocate_exact_size(Vec2::new(120.0, 62.0), Sense::click());
                        let p = ui.painter();
                        p.rect_filled(rect, CornerRadius::same(6), if sel { Color32::from_rgb(48, 40, 16) } else { PANEL });
                        if sel || r.hovered() {
                            p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.5, if sel { GOLD } else { DIM }), StrokeKind::Inside);
                        }
                        let chart = Rect::from_min_max(rect.min + Vec2::new(8.0, 6.0), rect.max - Vec2::new(8.0, 20.0));
                        curve_line(p, chart, c, if sel { GOLD } else { DIM });
                        p.text(egui::pos2(rect.center().x, rect.bottom() - 10.0), Align2::CENTER_CENTER, c.label(), FontId::proportional(12.0), if sel { TEXT } else { DIM });
                        if r.clicked() {
                            self.plan_curve = c;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Morceaux :");
                    let label = self.plan_list.clone().map_or("toute la bibliothèque".into(), |l| format!("liste « {l} »"));
                    egui::ComboBox::from_id_salt("plan-source").selected_text(label).show_ui(ui, |ui| {
                        if ui.selectable_label(self.plan_list.is_none(), "toute la bibliothèque").clicked() {
                            self.plan_list = None;
                        }
                        for name in &s.crates {
                            if ui.selectable_label(self.plan_list.as_ref() == Some(name), name).clicked() {
                                self.plan_list = Some(name.clone());
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Chaque morceau suit le précédent en tempo et en tonalité, au plus près de l'énergie voulue (notée à la main, sinon estimée d'après le tempo). Ce qui est déjà passé est écarté.")
                        .small()
                        .color(DIM),
                );
                ui.add_space(6.0);
                let warn = if s.queue_len > 0 { format!(" (remplace les {} morceaux de la file)", s.queue_len) } else { String::new() };
                if ui.add(pill(&format!("CRÉER LE PLAN{warn}"), true, GOLD)).clicked() {
                    build = true;
                }
            });
        if build {
            let (m, c, l) = (self.plan_minutes, self.plan_curve, self.plan_list.clone());
            acts.op(move |ctl, sh| {
                ctl.plan_build(m, c, l.as_deref(), sh);
            });
            self.tab = Tab::Queue;
            open = false;
        }
        self.plan_open = open;
    }

    /// Bandeau du plan dans l'onglet FILE : la courbe, les morceaux, où on en est.
    pub(super) fn plan_strip(&mut self, ui: &mut Ui, p: &PlanSnap, acts: &mut Acts) {
        let st = &p.status;
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(300.0, 34.0), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(4), PANEL);
            let span = st.planned.max(st.total).max(1.0);
            let x = |t: f64| rect.left() + (t / span) as f32 * rect.width();
            let y = |e: f32| rect.bottom() - 3.0 - (e - 1.0) / 4.0 * (rect.height() - 6.0);
            for (i, (at, len, _, energy)) in p.items.iter().enumerate() {
                let col = if st.index == Some(i) { GOLD } else if st.index.is_some_and(|c| i < c) { DIM } else { DECK[0] };
                painter.line_segment([egui::pos2(x(*at) + 1.0, y(*energy)), egui::pos2(x(at + len) - 1.0, y(*energy))], Stroke::new(3.0, col));
            }
            let chart = Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 3.0), egui::pos2(x(st.total), rect.bottom() - 3.0));
            curve_line(&painter, chart, p.curve, GOLD.gamma_multiply(0.6));
            if st.elapsed > 0.0 {
                let nx = x(st.elapsed.min(span));
                painter.line_segment([egui::pos2(nx, rect.top()), egui::pos2(nx, rect.bottom())], Stroke::new(1.5, RED));
            }
            let mut text = format!("plan {} · {} prévues · {} passées", p.curve.label(), crate::live::fmt_minutes(st.planned), crate::live::fmt_minutes(st.elapsed));
            if st.elapsed > 0.0 {
                text.push_str(&format!(" · énergie visée {:.1}/5", st.want));
            }
            let color = match st.delta {
                Some(dl) if dl.abs() >= 60.0 => {
                    text.push_str(&format!(" · {}", crate::live::delta_text(dl)));
                    if dl.abs() >= 300.0 { RED } else { ORANGE }
                }
                Some(_) => {
                    text.push_str(" · dans les temps");
                    GREEN
                }
                None if st.elapsed == 0.0 => {
                    text.push_str(" · démarre avec le premier morceau");
                    DIM
                }
                None => {
                    text.push_str(" · le morceau qui joue n'est pas du plan");
                    DIM
                }
            };
            ui.label(RichText::new(text).color(color));
            if ui.add(pill("✕", false, DIM)).on_hover_text("Terminer le plan (la file reste)").clicked() {
                acts.op(|c, _| c.plan_off());
            }
        });
    }
}

/// La courbe d'énergie d'une soirée, dans un rectangle (1 en bas, 5 en haut).
pub(super) fn curve_line(p: &egui::Painter, rect: Rect, curve: crate::plan::Curve, color: Color32) {
    let pts: Vec<Pos2> = (0..=48)
        .map(|i| {
            let x = i as f64 / 48.0;
            let e = curve.at(x);
            egui::pos2(rect.left() + x as f32 * rect.width(), rect.bottom() - (e - 1.0) / 4.0 * rect.height())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
}
