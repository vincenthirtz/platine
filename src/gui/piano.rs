//! Clavier MIDI virtuel.

use super::*;

/// Clavier de l'ordinateur → note du clavier virtuel (demi-tons au-dessus du do de base), par la
/// position des touches (comme sur un clavier QWERTY ; en AZERTY : Q S D F G H J K L M pour les
/// blanches, Z E T Y U O P pour les noires).
pub(super) fn piano_key(k: egui::Key) -> Option<i32> {
    use egui::Key as K;
    Some(match k {
        K::A => 0,
        K::W => 1,
        K::S => 2,
        K::E => 3,
        K::D => 4,
        K::F => 5,
        K::T => 6,
        K::G => 7,
        K::Y => 8,
        K::H => 9,
        K::U => 10,
        K::J => 11,
        K::K => 12,
        K::O => 13,
        K::L => 14,
        K::P => 15,
        K::Semicolon => 16,
        _ => return None,
    })
}

/// Touches blanches d'une octave (demi-tons), et celles suivies d'une noire.
pub(super) const WHITE: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
/// Lettres AZERTY des touches, par demi-ton au-dessus du do de base (affichées sur le clavier).
pub(super) const PIANO_LABELS: [&str; 17] = ["Q", "Z", "S", "E", "D", "F", "T", "G", "Y", "H", "U", "J", "K", "O", "L", "P", "M"];

impl Gui {
    /// Coupe toutes les notes tenues par le clavier virtuel (fenêtre fermée, octave changée…).
    pub(super) fn piano_release(&mut self, acts: &mut Acts) {
        let mut notes: Vec<u8> = self.piano_keys.drain().map(|(_, n)| n).collect();
        notes.extend(self.piano_mouse.take());
        for n in notes {
            acts.op(move |c, sh| c.key_note(n, 0.0, false, sh));
        }
    }

    /// Touches du clavier de l'ordinateur jouées sur le clavier virtuel (rend vrai si l'évènement est pris).
    pub(super) fn piano_event(&mut self, key: egui::Key, pressed: bool, repeat: bool, acts: &mut Acts) -> bool {
        use egui::Key as K;
        if pressed && !repeat {
            match key {
                K::Z | K::X => {
                    self.piano_release(acts);
                    self.piano_oct = (self.piano_oct + if key == K::Z { -1 } else { 1 }).clamp(0, 8);
                    return true;
                }
                K::C | K::V => {
                    self.piano_vel = (self.piano_vel + if key == K::C { -0.1 } else { 0.1 }).clamp(0.1, 1.0);
                    return true;
                }
                _ => {}
            }
        }
        let Some(semi) = piano_key(key) else { return false };
        if repeat {
            return true;
        }
        if pressed {
            let note = (12 * (self.piano_oct + 1) + semi).clamp(0, 127) as u8;
            if self.piano_keys.insert(key, note).is_none() {
                let vel = self.piano_vel;
                acts.op(move |c, sh| c.key_note(note, vel, true, sh));
            }
        } else if let Some(note) = self.piano_keys.remove(&key) {
            acts.op(move |c, sh| c.key_note(note, 0.0, false, sh));
        }
        true
    }

    /// Le clavier virtuel : deux octaves à la souris (plus bas sur la touche = plus fort, on glisse
    /// d'une touche à l'autre), et le clavier de l'ordinateur. Il joue la piste armée (`♫ CLAVIER`),
    /// avec la gamme ou les accords choisis, et s'enregistre comme un vrai clavier MIDI.
    pub(super) fn piano_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let mut open = true;
        let base = 12 * (self.piano_oct + 1);
        let held: Vec<u8> = self.piano_keys.values().copied().chain(self.piano_mouse).collect();
        let screen = ctx.content_rect();
        egui::Window::new(RichText::new("⌨ Clavier virtuel").color(BLUE))
            .open(&mut open)
            .default_pos(egui::pos2(screen.center().x - 200.0, screen.bottom() - 260.0))
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    match &s.keys {
                        Some(k) => {
                            let harm = match k.3 {
                                crate::clavier::Harm::Libre => "libre",
                                crate::clavier::Harm::Gamme => "dans la gamme",
                                crate::clavier::Harm::Accords => "en accords",
                            };
                            ui.label(RichText::new(format!("joue {} · {} — {harm}", deck_letter(k.0), k.1)).color(TEXT));
                            for (label, cmd, tip) in [("LIBRE", "clavier libre", "Chaque touche joue sa note"), ("GAMME", "clavier gamme", "Les notes hors de la gamme du morceau sont ramenées dedans"), ("ACCORDS", "clavier accords", "Chaque touche joue l'accord de la gamme")] {
                                let on = harm == match cmd {
                                    "clavier libre" => "libre",
                                    "clavier gamme" => "dans la gamme",
                                    _ => "en accords",
                                };
                                if ui.add(pill(label, on, VIOLET)).on_hover_text(tip).clicked() {
                                    acts.cmd(cmd);
                                }
                            }
                            let rec = k.2.is_some();
                            if ui.add(pill(if rec { "● REC" } else { "REC 4" }, rec, RED)).on_hover_text("Enregistre une boucle de 4 mesures, écrite dans le set à chaque tour").clicked() {
                                acts.cmd(if rec { "clavier rec off" } else { "clavier rec 4" });
                            }
                        }
                        None => {
                            ui.label(RichText::new("Aucune piste armée — jouer sur :").color(DIM));
                            for (d, ds) in s.decks.iter().enumerate() {
                                if matches!(ds.content, Content::Set { .. }) && ui.add(pill(&format!("{} · lead", deck_letter(d)), false, BLUE)).on_hover_text("Arme la piste `lead` du set (créée au besoin)").clicked() {
                                    acts.cmd(format!("clavier {} lead", deck_letter(d).to_ascii_lowercase()));
                                }
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ui.add(pill("◀ oct", false, DIM)).on_hover_text("Octave plus bas (touche W)").clicked() {
                        self.piano_release(acts);
                        self.piano_oct = (self.piano_oct - 1).max(0);
                    }
                    ui.label(RichText::new(format!("do{}", self.piano_oct)).monospace().color(TEXT));
                    if ui.add(pill("oct ▶", false, DIM)).on_hover_text("Octave plus haut (touche X)").clicked() {
                        self.piano_release(acts);
                        self.piano_oct = (self.piano_oct + 1).min(8);
                    }
                    ui.separator();
                    ui.label(RichText::new("vélocité").small().color(DIM));
                    ui.add(egui::Slider::new(&mut self.piano_vel, 0.1..=1.0).show_value(false)).on_hover_text("Force des notes jouées au clavier de l'ordinateur (touches C / V)");
                    ui.separator();
                    if ui
                        .add(pill("⌨ CLAVIER", self.piano_kbd, TEAL))
                        .on_hover_text("Le clavier de l'ordinateur joue aussi (sauf pendant qu'on tape dans un champ) : Q S D F G H J K L M blanches, Z E T Y U O P noires, W / X octave, C / V vélocité")
                        .clicked()
                    {
                        self.piano_kbd = !self.piano_kbd;
                        if !self.piano_kbd {
                            self.piano_release(acts);
                        }
                    }
                });
                ui.add_space(4.0);
                const WW: f32 = 28.0;
                const WH: f32 = 120.0;
                let whites = 15;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(WW * whites as f32, WH), Sense::click_and_drag());
                let white_rect = |i: usize| egui::Rect::from_min_size(egui::pos2(rect.left() + i as f32 * WW, rect.top()), Vec2::new(WW, WH));
                let white_note = |i: usize| base + 12 * (i / 7) as i32 + WHITE[i % 7];
                // Les noires : après do, ré, fa, sol, la de chaque octave.
                let blacks: Vec<(egui::Rect, i32)> = (0..whites - 1)
                    .filter(|i| matches!(i % 7, 0 | 1 | 3 | 4 | 5))
                    .map(|i| {
                        let x = rect.left() + (i + 1) as f32 * WW;
                        (egui::Rect::from_min_max(egui::pos2(x - WW * 0.3, rect.top()), egui::pos2(x + WW * 0.3, rect.top() + WH * 0.62)), white_note(i) + 1)
                    })
                    .collect();
                let hit = |p: egui::Pos2| -> Option<(i32, f32)> {
                    if let Some((r, n)) = blacks.iter().find(|(r, _)| r.contains(p)) {
                        return Some((*n, ((p.y - r.top()) / r.height()).clamp(0.0, 1.0)));
                    }
                    (0..whites).find(|&i| white_rect(i).contains(p)).map(|i| (white_note(i), ((p.y - rect.top()) / WH).clamp(0.0, 1.0)))
                };
                let now = if resp.is_pointer_button_down_on() { resp.interact_pointer_pos().and_then(hit) } else { None };
                let note = now.map(|(n, _)| n.clamp(0, 127) as u8);
                if note != self.piano_mouse {
                    if let Some(old) = self.piano_mouse.take() {
                        acts.op(move |c, sh| c.key_note(old, 0.0, false, sh));
                    }
                    if let (Some(n), Some((_, y))) = (note, now) {
                        let vel = 0.35 + 0.65 * y;
                        acts.op(move |c, sh| c.key_note(n, vel, true, sh));
                    }
                    self.piano_mouse = note;
                }
                let p = ui.painter_at(rect);
                let is_held = |n: i32| held.contains(&(n.clamp(0, 127) as u8)) || note == Some(n.clamp(0, 127) as u8);
                for i in 0..whites {
                    let r = white_rect(i).shrink2(Vec2::new(1.0, 0.0));
                    let n = white_note(i);
                    p.rect_filled(r, CornerRadius::same(3), if is_held(n) { BLUE } else { Color32::from_gray(225) });
                    if let Some(l) = PIANO_LABELS.get((n - base) as usize).filter(|_| self.piano_kbd) {
                        p.text(egui::pos2(r.center().x, r.bottom() - 22.0), egui::Align2::CENTER_CENTER, *l, egui::FontId::monospace(10.0), Color32::from_gray(110));
                    }
                    if n % 12 == 0 {
                        p.text(egui::pos2(r.center().x, r.bottom() - 8.0), egui::Align2::CENTER_CENTER, format!("do{}", n / 12 - 1), egui::FontId::proportional(9.0), Color32::from_gray(70));
                    }
                }
                for (r, n) in &blacks {
                    p.rect_filled(*r, CornerRadius::same(2), if is_held(*n) { BLUE.gamma_multiply(0.8) } else { Color32::from_gray(28) });
                    if let Some(l) = PIANO_LABELS.get((n - base) as usize).filter(|_| self.piano_kbd) {
                        p.text(egui::pos2(r.center().x, r.bottom() - 10.0), egui::Align2::CENTER_CENTER, *l, egui::FontId::monospace(9.0), Color32::from_gray(160));
                    }
                }
                if s.keys.is_none() {
                    ui.label(RichText::new("Arme d'abord une piste (♫ CLAVIER sur un set, ou `clavier a lead`) : le clavier virtuel la joue.").small().color(DIM));
                }
            });
        if !open {
            self.piano_open = false;
            self.piano_release(acts);
        }
    }
}
