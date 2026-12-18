//! Sets tout faits : menu SETS d'un deck et onglet SETS.

use super::*;

/// Une couleur par famille de sets tout faits.
pub(super) const SET_COLORS: [Color32; crate::catalogue::FAMILIES.len()] = [GOLD, DECK[0], VIOLET, ORANGE, GREEN, TEAL];

/// Étiquette d'un set dans l'onglet SETS : elle se glisse sur un deck ; rend ses clics.
pub(super) fn set_chip<P: std::any::Any + Send + Sync>(ui: &mut Ui, id: egui::Id, payload: P, name: &str, bpm: Option<f32>, color: Color32) -> egui::Response {
    let resp = ui
        .dnd_drag_source(id, payload, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(24, 27, 36))
                .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(7, 1))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.add(egui::Label::new(RichText::new(name).color(TEXT)).selectable(false));
                        if let Some(b) = bpm {
                            ui.add(egui::Label::new(RichText::new(format!("{b:.0}")).small().color(color)).selectable(false));
                        }
                    });
                });
        })
        .response;
    ui.interact(resp.rect, id.with("clic"), Sense::click())
}

/// Menu du clic droit d'un set : le deck où le poser.
pub(super) fn deck_choice(ui: &mut Ui) -> Option<usize> {
    let mut pick = None;
    for (d, color) in DECK.iter().enumerate().take(DECKS) {
        if ui.button(RichText::new(format!("Poser sur le deck {}", deck_letter(d))).color(*color)).clicked() {
            pick = Some(d);
            ui.close();
        }
    }
    pick
}

/// Nom d'un set du dossier, sans son extension.
pub(super) fn set_name(p: &Path) -> String {
    p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ─── Decks et table de mixage ──────────────────────────────────────────────

impl Gui {
    /// Menu « SETS » d'un deck : les sets tout faits par famille, puis les .dj du dossier.
    pub(super) fn sets_menu(&mut self, ui: &mut Ui, d: usize, acts: &mut Acts) {
        self.sets_wanted = true;
        ui.set_min_width(210.0);
        ui.label(RichText::new(format!("Poser sur le deck {}", deck_letter(d))).small().color(DECK[d]));
        for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
            ui.menu_button(*title, |ui| {
                for st in crate::catalogue::family(f) {
                    let bpm = st.bpm().map(|b| format!("   {b:.0} bpm")).unwrap_or_default();
                    if ui.button(format!("{}{bpm}", st.name)).on_hover_text(st.blurb()).clicked() {
                        acts.cmd(load_style_line(d, st.name));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        let (dir, mine) = (self.my_sets.0.clone(), self.my_sets.1.clone());
        ui.menu_button(format!("Tes sets ({})", mine.len()), |ui| {
            if mine.is_empty() {
                ui.label(RichText::new("Aucun fichier .dj dans le dossier des sets pour l'instant.").small().color(DIM));
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for p in &mine {
                    if ui.button(set_name(p)).on_hover_text(crate::catalogue::shown(p)).clicked() {
                        load_file(d, p.clone(), acts);
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text(format!("Les fichiers .dj de {}", crate::catalogue::shown(&dir)));
    }

    /// Onglet SETS : tout le catalogue, avec sa présentation, et les sets du dossier. Chaque
    /// ligne se glisse sur un deck, se pose par double-clic sur le deck actif, ou par A B C D.
    pub(super) fn sets_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        self.sets_wanted = true;
        let focus = self.focus;
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.label(
                RichText::new(format!("Glisse un set sur un deck · double-clic : deck actif ({}) · clic droit : choisir le deck. Il entre sur la prochaine mesure.", deck_letter(focus)))
                    .small()
                    .color(DIM),
            );
        });
        const H: f32 = 22.0;
        let w = ui.available_width();
        let text_w = (w - 150.0 - 60.0 - 4.0 * 34.0 - 40.0).max(160.0);
        // Les quatre boutons de deck d'une ligne ; rend le deck choisi.
        let deck_buttons = |ui: &mut Ui| -> Option<usize> {
            let mut pick = None;
            for (d, color) in DECK.iter().enumerate().take(DECKS) {
                if ui.add(pill(&deck_letter(d).to_string(), false, *color)).on_hover_text(format!("Poser sur le deck {}", deck_letter(d))).clicked() {
                    pick = Some(d);
                }
            }
            pick
        };
        let (dir, mine) = (self.my_sets.0.clone(), self.my_sets.1.clone());
        // Panneau bas (le cas en soirée) : tout le catalogue en étiquettes, sur quelques lignes.
        if ui.available_height() < 260.0 {
            egui::ScrollArea::vertical().id_salt("sets serrés").auto_shrink([false; 2]).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
                    ui.set_row_height(21.0);
                    // Une étiquette est une petite zone à elle : egui ne la renvoie pas à la ligne
                    // tout seul, on passe donc à la ligne quand elle ne tiendrait plus.
                    let chip_w = |name: &str| name.chars().count() as f32 * 8.0 + 46.0;
                    let fit = |ui: &mut Ui, w: f32| {
                        if ui.available_size_before_wrap().x < w {
                            ui.end_row();
                        }
                    };
                    let title_w = |t: &str| t.chars().count() as f32 * 6.0 + 12.0;
                    for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
                        // Le titre d'une famille ne reste pas seul en bout de ligne.
                        fit(ui, title_w(title) + crate::catalogue::family(f).next().map_or(0.0, |st| chip_w(st.name)));
                        ui.label(RichText::new(title.to_uppercase()).small().strong().color(SET_COLORS[f]));
                        for st in crate::catalogue::family(f) {
                            fit(ui, chip_w(st.name));
                            let id = ui.scope_id().with(("étiquette", st.name));
                            let r = set_chip(ui, id, StylePick(st.name), st.name, st.bpm(), SET_COLORS[f]).on_hover_text(st.blurb());
                            if r.double_clicked() {
                                acts.cmd(load_style_line(focus, st.name));
                            }
                            r.context_menu(|ui| {
                                if let Some(d) = deck_choice(ui) {
                                    acts.cmd(load_style_line(d, st.name));
                                }
                            });
                        }
                        ui.add_space(8.0);
                    }
                    fit(ui, title_w("TES SETS") + mine.first().map_or(0.0, |p| chip_w(&set_name(p))));
                    ui.label(RichText::new("TES SETS").small().strong().color(TEXT)).on_hover_text(format!("Les fichiers .dj de {}", crate::catalogue::shown(&dir)));
                    for p in &mine {
                        fit(ui, chip_w(&set_name(p)));
                        let id = ui.scope_id().with(("mon étiquette", p));
                        let r = set_chip(ui, id, p.clone(), &set_name(p), None, DIM).on_hover_text(crate::catalogue::shown(p));
                        if r.double_clicked() {
                            load_file(focus, p.clone(), acts);
                        }
                        r.context_menu(|ui| {
                            if let Some(d) = deck_choice(ui) {
                                load_file(d, p.clone(), acts);
                            }
                        });
                    }
                });
            });
            return;
        }
        egui::ScrollArea::vertical().id_salt("sets").auto_shrink([false; 2]).show(ui, |ui| {
            for (f, title) in crate::catalogue::FAMILIES.iter().enumerate() {
                ui.add_space(4.0);
                ui.label(RichText::new(title.to_uppercase()).small().strong().color(SET_COLORS[f]));
                for st in crate::catalogue::family(f) {
                    ui.horizontal(|ui| {
                        let id = ui.scope_id().with(("set tout fait", st.name));
                        let resp = ui
                            .dnd_drag_source(id, StylePick(st.name), |ui| {
                                ui.horizontal(|ui| {
                                    cell(ui, 150.0, H, false, RichText::new(st.name).strong().color(TEXT));
                                    cell(ui, 60.0, H, true, RichText::new(st.bpm().map(|b| format!("{b:.0}")).unwrap_or_default()).monospace().color(DIM));
                                    ui.add_space(10.0);
                                    cell(ui, text_w, H, false, RichText::new(st.blurb()).color(DIM));
                                });
                            })
                            .response;
                        if ui.interact(resp.rect, id.with("clic"), Sense::click()).double_clicked() {
                            acts.cmd(load_style_line(focus, st.name));
                        }
                        if let Some(d) = deck_buttons(ui) {
                            acts.cmd(load_style_line(d, st.name));
                        }
                    });
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new(format!("TES SETS  ·  {}", crate::catalogue::shown(&dir))).small().strong().color(TEXT));
            if mine.is_empty() {
                ui.label(RichText::new("Aucun fichier .dj ici pour l'instant : un set tout fait posé sur un deck y est écrit, et tu peux le retoucher.").small().color(DIM));
            }
            for p in &mine {
                ui.horizontal(|ui| {
                    let id = ui.scope_id().with(("mon set", p));
                    let on = s.decks.iter().position(|ds| matches!(&ds.content, Content::Set { path, .. } if path == p));
                    let resp = ui
                        .dnd_drag_source(id, p.clone(), |ui| {
                            ui.horizontal(|ui| {
                                cell(ui, 150.0 + 60.0, H, false, RichText::new(set_name(p)).strong().color(TEXT));
                                ui.add_space(10.0);
                                let note = match on {
                                    Some(d) => RichText::new(format!("sur le deck {}", deck_letter(d))).color(DECK[d]),
                                    None => RichText::new("").color(DIM),
                                };
                                cell(ui, text_w, H, false, note);
                            });
                        })
                        .response;
                    if ui.interact(resp.rect, id.with("clic"), Sense::click()).double_clicked() {
                        load_file(focus, p.clone(), acts);
                    }
                    if let Some(d) = deck_buttons(ui) {
                        load_file(d, p.clone(), acts);
                    }
                });
            }
        });
    }
}
