//! Barre du haut : espace de travail, tempo, niveaux, boutons des fenêtres.

use super::*;

impl Gui {
    pub(super) fn top_bar(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("PLATINE").size(20.0).strong().color(DECK[0]));
            ui.add_space(8.0);
            // L'espace de travail, ou la disposition gardée en service ; « * » : réglée à la main depuis.
            let custom = self.layout_name.is_none() && self.layout != self.ws.layout();
            let shown = match &self.layout_name {
                Some(n) => n.to_uppercase(),
                None => format!("{}{}", self.ws.label(), if custom { " *" } else { "" }),
            };
            let (mut pick_ws, mut pick_saved) = (None, None);
            egui::ComboBox::from_id_salt("espace")
                .selected_text(RichText::new(shown).small().strong().color(GOLD))
                .width(128.0)
                .show_ui(ui, |ui| {
                    for (i, w) in Workspace::ALL.into_iter().enumerate() {
                        let on = self.layout_name.is_none() && self.ws == w;
                        if ui.selectable_label(on, w.label()).on_hover_text(format!("{}{}", w.hint(), self.key_hint(&Act::Workspace(i + 1)))).clicked() {
                            pick_ws = Some(w);
                        }
                    }
                    if !self.layouts.is_empty() {
                        ui.separator();
                    }
                    for (i, sv) in self.layouts.iter().enumerate() {
                        let on = self.layout_name.as_deref() == Some(sv.name.as_str());
                        if ui.selectable_label(on, sv.name.to_uppercase()).on_hover_text(format!("Ta disposition « {} »{}", sv.name, self.key_hint(&Act::Workspace(Workspace::ALL.len() + i + 1)))).clicked() {
                            pick_saved = Some(i);
                        }
                    }
                    ui.separator();
                    if ui.selectable_label(self.layout_open, "✎ Personnaliser…").on_hover_text("Règle ce que montre la fenêtre, et garde la disposition sous un nom").clicked() {
                        self.layout_open = !self.layout_open;
                    }
                })
                .response
                .on_hover_text("Espace de travail : la même Platine, rangée pour ce qu'on fait — et tes dispositions gardées");
            if let Some(w) = pick_ws {
                self.set_workspace(w, s);
            }
            if let Some(i) = pick_saved {
                self.set_saved(i, s);
            }
            ui.add_space(10.0);
            let locked = s.external.then_some("Le tempo suit l'horloge MIDI externe");
            if let Some(b) = self.bpm_number(ui, DECKS, s.bpm, 24.0, locked) {
                acts.op(move |c, sh| c.set_tempo(None, b, sh));
            }
            ui.label(RichText::new("BPM").color(DIM));
            if ui
                .add(pill("TAP", false, DIM))
                .on_hover_text("4 frappes en rythme : tempo et calage")
                .clicked()
            {
                acts.cmd("tap");
            }
            ui.add_space(12.0);
            // Fenêtre étroite : les vumètres rétrécissent pour que la barre tienne.
            let mw = ((ui.ctx().content_rect().width() - 1200.0) / 2.0).clamp(60.0, 140.0);
            meter_h(ui, self.master.0, mw);
            meter_h(ui, self.master.1, mw);
            let lim = self.limiter;
            ui.label(
                RichText::new(if lim > 0.5 {
                    format!("LIM {lim:.1} dB")
                } else {
                    "LIM".into()
                })
                .small()
                .color(if lim > 3.0 {
                    RED
                } else if lim > 0.5 {
                    ORANGE
                } else {
                    DIM
                }),
            );
            ui.add_space(8.0);
            // Charge audio : part du temps de chaque tampon passée à calculer le son.
            self.cpu_show = (s.diag.cpu.0, s.diag.cpu.1.max(self.cpu_show.1 * 0.97));
            let fresh = s.diag.counts.iter().zip(self.diag_base).any(|(n, b)| *n > b);
            let peak = self.cpu_show.1;
            let col = if fresh || peak > 0.9 {
                RED
            } else if peak > 0.6 {
                ORANGE
            } else {
                DIM
            };
            let cpu_txt = format!("CPU {:.0}%{}", peak * 100.0, if fresh { " ⚠" } else { "" });
            if ui
                .add(egui::Label::new(RichText::new(cpu_txt).small().monospace().color(col)).sense(egui::Sense::click()))
                .on_hover_text("Charge audio (crête récente) — clic : diagnostic audio (tampon, incidents, synchro)")
                .clicked()
            {
                self.diag_open = !self.diag_open;
            }
            ui.add_space(12.0);
            if let Some(n) = s.link {
                ui.label(RichText::new(format!("LINK ⏺ {n}")).color(GREEN));
            }
            // Effets du master en marche : visibles même quand l'onglet est fermé.
            let names: Vec<&str> = crate::engine::MFX.iter().zip(s.mfx).filter(|(_, u)| u.0).map(|((n, _), _)| *n).collect();
            if !names.is_empty() && ui.add(pill(&format!("FX : {}", names.join(" · ")), true, TEAL)).on_hover_text("Effets du master en marche — clic : l'onglet EFFETS").clicked() {
                self.tab = Tab::Fx;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(crate::session::clock_now())
                        .monospace()
                        .color(DIM),
                );
                if ui
                    .add(pill("⏺ REC", s.rec, RED))
                    .on_hover_text("Enregistrer tout ce qui sort (avec chapitres)")
                    .clicked()
                {
                    acts.cmd(if s.rec { "rec off" } else { "rec on" });
                }
                if ui
                    .add(pill("DEMANDES", s.crowd, VIOLET))
                    .on_hover_text(
                        "Page des demandes du public (réseau local, QR code dans le journal)",
                    )
                    .clicked()
                {
                    acts.cmd(if s.crowd {
                        "demandes off"
                    } else {
                        "demandes on"
                    });
                }
                let pilot_label = match s.pilot.as_ref().and_then(|p| p.transition.as_ref()) {
                    Some((kind, _, wait, _)) if *wait > 0.0 => format!("PILOTE · {kind} {}", crate::live::clock(*wait)),
                    _ => "PILOTE".into(),
                };
                if ui
                    .add(pill(&pilot_label, s.pilot.is_some(), GREEN))
                    .on_hover_text("Pilote automatique : Platine choisit, charge, cale et enchaîne seule (onglet PILOTE pour la régler)")
                    .clicked()
                {
                    acts.cmd(if s.pilot.is_some() { "pilote off" } else { "pilote on" });
                    self.tab = Tab::Pilot;
                }
                if ui
                    .add(pill("ÉCRAN", s.screen, TEAL))
                    .on_hover_text("Écran public pour un projecteur ou une TV : visuels, titre en cours, QR des demandes")
                    .clicked()
                {
                    acts.cmd(if s.screen { "ecran off" } else { "ecran on" });
                }
                let live = s.live_url.is_some();
                if ui
                    .add(pill("SPOTIFY LIVE", live, GREEN))
                    .on_hover_text(
                        s.live_url
                            .clone()
                            .unwrap_or_else(|| "Playlist de la soirée remplie en direct".into()),
                    )
                    .clicked()
                {
                    acts.cmd(if live {
                        "spotify live ?"
                    } else {
                        "spotify live"
                    });
                }
                if ui.add(pill("?", self.help, DIM)).on_hover_text(format!("Raccourcis clavier{}", self.key_hint(&Act::Help))).clicked() {
                    self.help = !self.help;
                }
                if ui.add(pill("⚙ RÉGLAGES", self.settings, DIM)).clicked() {
                    self.settings = !self.settings;
                }
                if ui.add(pill("BILAN", false, DIM)).clicked() {
                    acts.cmd("bilan");
                }
            });
        });
    }

    // ─── Formes d'onde ──────────────────────────────────────────────────────
}
