//! Console de commandes : journal et saisie.

use super::*;

impl Gui {
    pub(super) fn console(&mut self, ui: &mut Ui, acts: &mut Acts) {
        let input_h = 28.0;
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
                    ui.label(RichText::new(l).monospace().size(12.0).color(color));
                }
            });
        ui.horizontal(|ui| {
            ui.label(RichText::new("›").strong().color(DECK[0]));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("commande (help, load b 3, mix a b 16, demandes on…)")
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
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
    }
}
