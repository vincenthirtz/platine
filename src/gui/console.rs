//! Console de commandes : journal et saisie.

use super::*;

/// Ce que « copier les erreurs » met dans le presse-papiers : la version, puis les erreurs du journal.
pub(super) fn errors_report(log: &VecDeque<String>) -> String {
    let n = log.iter().filter(|l| crate::alertes::is_error(l)).count();
    format!("Platine {} — {n} erreur{} du journal\n{}", env!("CARGO_PKG_VERSION"), if n > 1 { "s" } else { "" }, crate::alertes::report(log.iter().map(String::as_str)))
}

impl Gui {
    /// Met un texte dans le presse-papiers ; `what` dit quoi, pour le « ✓ copié » affiché un instant.
    pub(super) fn copy(&mut self, ctx: &egui::Context, text: String, what: &str) {
        ctx.copy_text(text);
        self.copied = Some((what.to_string(), Instant::now()));
    }

    pub(super) fn just_copied(&self, what: &str) -> bool {
        self.copied.as_ref().is_some_and(|(w, at)| w == what && at.elapsed() < Duration::from_millis(1500))
    }

    pub(super) fn console(&mut self, ui: &mut Ui, acts: &mut Acts) {
        let input_h = 28.0;
        let errors = self.log.iter().filter(|l| crate::alertes::is_error(l)).count();
        // (texte, ce que c'est) à copier : décidé pendant le dessin, fait après.
        let mut copy: Option<(String, &'static str)> = None;
        egui::ScrollArea::vertical()
            .id_salt("journal")
            .stick_to_bottom(true)
            .auto_shrink([false; 2])
            .max_height(ui.available_height() - input_h - 6.0)
            .show(ui, |ui| {
                for l in &self.log {
                    let color = if l.contains('✗') {
                        RED
                    } else if l.contains('✓') || l.contains('♪') {
                        GREEN
                    } else if l.starts_with('>') {
                        DECK[0]
                    } else {
                        Color32::from_rgb(170, 175, 190)
                    };
                    // Le texte se sélectionne à la souris (Ctrl+C) ; clic droit : copier d'un geste.
                    let r = ui.add(egui::Label::new(RichText::new(l).monospace().size(12.0).color(color)).sense(Sense::click()));
                    r.context_menu(|ui| {
                        if ui.button("Copier cette ligne").clicked() {
                            copy = Some((l.trim().to_string(), "ligne"));
                            ui.close();
                        }
                        if errors > 0 && ui.button(format!("Copier les erreurs ({errors})")).clicked() {
                            copy = Some((errors_report(&self.log), "erreurs"));
                            ui.close();
                        }
                        if ui.button("Copier tout le journal").clicked() {
                            copy = Some((self.log.iter().map(|l| format!("{l}\n")).collect(), "journal"));
                            ui.close();
                        }
                    });
                }
            });
        ui.horizontal(|ui| {
            ui.label(RichText::new("›").strong().color(DECK[0]));
            // À droite de la saisie, tant que le journal garde des erreurs : les copier toutes.
            let button_w = if errors > 0 { 112.0 } else { 0.0 };
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("commande (help, load b 3, mix a b 16, demandes on…)")
                    .desired_width((ui.available_width() - button_w).max(120.0))
                    .font(egui::TextStyle::Monospace),
            );
            if errors > 0 {
                let done = self.just_copied("erreurs");
                let label = if done { "✓ copié".to_string() } else { format!("copier ✗ {errors}") };
                let tip = format!("Copie {} du journal, avec la version de Platine, pour {} coller ailleurs. Clic droit sur une ligne du journal : copier cette ligne, ou tout le journal", if errors > 1 { format!("les {errors} erreurs") } else { "l'erreur".into() }, if errors > 1 { "les" } else { "la" });
                if ui.add(pill(&label, done, RED)).on_hover_text(tip).clicked() {
                    copy = Some((errors_report(&self.log), "erreurs"));
                }
            }
            if resp.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                if up && !self.history.is_empty() {
                    let i = self
                        .hist
                        .map_or(self.history.len() - 1, |h| h.saturating_sub(1));
                    self.hist = Some(i);
                    self.input = self.history[i].clone();
                }
                if down && let Some(h) = self.hist {
                    if h + 1 < self.history.len() {
                        self.hist = Some(h + 1);
                        self.input = self.history[h + 1].clone();
                    } else {
                        self.hist = None;
                        self.input.clear();
                    }
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = self.input.trim().to_string();
                if !line.is_empty() {
                    self.log.push_back(format!("> {line}"));
                    self.history.push(line.clone());
                    acts.cmd(line);
                }
                self.input.clear();
                self.hist = None;
                resp.request_focus();
            }
        });
        if let Some((text, what)) = copy {
            self.copy(ui.ctx(), text, what);
        }
    }
}
