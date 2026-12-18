//! Écran pour le public.

use super::*;

impl Gui {
    /// Seconde fenêtre, pour un projecteur ou une TV : visuels calés sur la musique, titre, QR des demandes.
    pub(super) fn screen_viewport(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let builder = egui::ViewportBuilder::default()
            .with_title("Platine — écran public")
            .with_inner_size([960.0, 540.0])
            .with_min_inner_size([320.0, 180.0]);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("platine-ecran"), builder, |ui, _| self.screen_ui(ui, s, acts));
    }

    /// Niveaux (basses, médiums, aigus) de ce qu'on entend : d'après la forme d'onde des morceaux qui jouent,
    /// sinon le niveau du master (sets .dj, entrée audio).
    pub(super) fn screen_levels(&mut self, s: &Snap) -> [f32; 3] {
        let mut lv = [0.0f32; 3];
        let mut from_wave = false;
        for (d, ds) in s.decks.iter().enumerate() {
            let Content::Track(t) = &ds.content else { continue };
            let (Some(w), true) = (&t.wave, ds.view.playing) else { continue };
            let side = match ds.strip.assign {
                crate::engine::SIDE_A => 1.0 - s.xf,
                crate::engine::SIDE_B => s.xf,
                _ => 1.0,
            };
            let gain = ds.strip.vol * side.clamp(0.0, 1.0).sqrt() * (self.meters[d] * 1.5).clamp(0.25, 1.0);
            if let Some((level, parts)) = w.span(ds.view.secs - 0.04, ds.view.secs + 0.04) {
                from_wave = true;
                for b in 0..3 {
                    lv[b] = lv[b].max(level * parts[b] * 2.2 * gain);
                }
            }
        }
        if !from_wave {
            let m = self.master.0.max(self.master.1).min(1.2);
            lv = [m, m * 0.75, m * 0.55];
        }
        for (cur, new) in self.screen_lv.iter_mut().zip(lv) {
            let k = if new > *cur { 0.55 } else { 0.12 };
            *cur += (new.min(1.0) - *cur) * k;
        }
        self.screen_lv
    }

    pub(super) fn screen_ui(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            acts.cmd("ecran off");
        }
        let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let rect = ui.max_rect();
        let resp = ui.allocate_rect(rect, Sense::click());
        let (f11, esc, keys) = ctx.input(|i| {
            let k = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6].map(|k| i.key_pressed(k));
            (i.key_pressed(egui::Key::F11), i.key_pressed(egui::Key::Escape), (k, i.key_pressed(egui::Key::T), i.key_pressed(egui::Key::A)))
        });
        if f11 || resp.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        } else if esc && full {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        for (i, on) in keys.0.iter().enumerate() {
            if *on {
                self.screen_style = i as u8;
            }
        }
        if keys.2 {
            self.vj_auto = !self.vj_auto;
        }
        if keys.1 || resp.secondary_clicked() {
            self.screen_text = !self.screen_text;
        }
        if resp.clicked() {
            self.screen_style = (self.screen_style + 1) % 6;
        }
        let [bass, mid, high] = self.screen_levels(s);
        let running = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let beats = self.shared.pos_now() * 4.0;
        let frac = beats.rem_euclid(1.0) as f32;
        let pulse = if running { (1.0 - frac).powi(3) } else { 0.0 };
        let color = s.now_playing.as_ref().map_or(DECK[0], |(d, _)| DECK[*d]);
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::ZERO, Color32::BLACK);
        let c = rect.center();
        let h = rect.height().min(rect.width());
        let t = ctx.input(|i| i.time) as f32;
        // Ce qu'on entend : énergie, ambiance et section du morceau qui passe dans la salle.
        let heard = s.now_playing.as_ref().and_then(|(d, _)| match &s.decks[*d].content {
            Content::Track(tr) => Some((tr, s.decks[*d].view.secs)),
            _ => None,
        });
        let (energy, mood, part) = heard.map_or((3.0, None, None), |(tr, secs)| {
            let bar = (tr.meta.beat_at(secs) / 4.0).floor().max(0.0) as u32;
            let part = tr.parts.as_ref().and_then(|p| p.sections.iter().find(|x| bar >= x.bar && bar < x.bar + x.bars)).map(|x| x.part);
            (tr.meta.energy.unwrap_or(3.0), tr.meta.mood.clone(), part)
        });
        let now = ctx.input(|i| i.time);
        let dt = (now - self.vj_clock).clamp(0.0, 0.1) as f32;
        self.vj_clock = now;
        // VJ automatique : un autre visuel toutes les 16 mesures et à chaque changement de section.
        let order: &[u8] = if s.code.is_empty() { &[0, 3, 1, 4] } else { &[0, 3, 5, 1, 4, 5] };
        let next = order.iter().position(|x| *x == self.screen_style).map_or(order[0], |i| order[(i + 1) % order.len()]);
        let bar = beats.div_euclid(4.0) as i64;
        if part != self.vj_part {
            if part == Some(Part::Drop) && running {
                self.vj_flash = 1.0;
            }
            if self.vj_auto && self.vj_part.is_some() {
                self.screen_style = next;
            }
            self.vj_part = part;
        } else if self.vj_auto && running && bar != self.vj_bar && bar.rem_euclid(16) == 0 {
            self.screen_style = next;
        }
        self.vj_bar = bar;
        self.vj_flash = (self.vj_flash - dt * 1.6).max(0.0);
        let m = crate::vj::Moment { beats, running, bass, mid, high, t, energy, part, flash: self.vj_flash };
        let pal = crate::vj::palette(mood.as_deref(), color);
        match self.screen_style {
            // Pulsations : un cœur qui bat sur les temps, des anneaux qui s'éloignent, des rayons pour les aigus.
            0 => {
                for k in 0..6 {
                    let age = (frac + k as f32) / 6.0;
                    let r = h * (0.14 + age * 0.75);
                    let a = ((1.0 - age) * (0.25 + bass) * 0.9).clamp(0.0, 1.0);
                    p.circle_stroke(c, r, Stroke::new(2.0 + 6.0 * bass * (1.0 - age), color.gamma_multiply(a)));
                }
                let n = 64;
                for i in 0..n {
                    let ang = i as f32 / n as f32 * std::f32::consts::TAU + t * 0.15;
                    let wob = 0.5 + 0.5 * (i as f32 * 7.3 + t * 3.1).sin();
                    let r0 = h * 0.16;
                    let len = h * (0.04 + 0.35 * high * wob);
                    let dir = Vec2::angled(ang);
                    p.line_segment([c + dir * r0, c + dir * (r0 + len)], Stroke::new(2.0, VIOLET.gamma_multiply(0.25 + 0.6 * high)));
                }
                let r = h * (0.08 + 0.05 * bass + 0.04 * pulse);
                p.circle_filled(c, r, color.gamma_multiply(0.35 + 0.65 * pulse.max(bass)));
                p.circle_filled(c, r * 0.45, Color32::WHITE.gamma_multiply(0.15 + 0.5 * mid));
            }
            // Onde : l'histoire des dernières secondes, en miroir, basses en bas de chaque barre.
            1 => {
                let hist = &self.screen_hist;
                let n = hist.len().max(1);
                let w = rect.width() / n as f32;
                for (i, lv) in hist.iter().enumerate() {
                    let x = rect.left() + i as f32 * w;
                    let tot = (lv[0] + lv[1] + lv[2]).max(0.001);
                    let height = rect.height() * 0.42 * tot.min(1.6) / 1.6;
                    let mut y = 0.0;
                    for (b, col) in [(0usize, RED), (1, ORANGE), (2, BLUE)] {
                        let part = height * lv[b] / tot;
                        let fade = 0.3 + 0.7 * (i as f32 / n as f32);
                        for sign in [-1.0f32, 1.0] {
                            let r = Rect::from_x_y_ranges(x..=x + w.max(1.0), if sign < 0.0 { c.y - y - part..=c.y - y } else { c.y + y..=c.y + y + part });
                            p.rect_filled(r, CornerRadius::ZERO, col.gamma_multiply(fade));
                        }
                        y += part;
                    }
                }
                p.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], Stroke::new(1.0 + 3.0 * pulse, color.gamma_multiply(0.4 + 0.6 * pulse)));
            }
            // Tunnel et étoiles, aux couleurs de l'ambiance du morceau.
            3 => crate::vj::tunnel(&p, rect, &m, pal),
            4 => self.vj_stars.draw(&p, rect, &m, dt, pal),
            // Le code en action : le set qui joue (ou l'état de la console), sur fond d'étoiles.
            5 => {
                self.vj_stars.draw(&p, rect, &m, dt, pal);
                let top = if self.screen_text { h * 0.16 } else { h * 0.04 };
                let bottom = if self.screen_text && s.now_playing.is_some() { h * 0.2 } else { h * 0.04 };
                let area = Rect::from_min_max(egui::pos2(rect.left() + h * 0.04, rect.top() + top), egui::pos2(rect.right() - h * 0.04, rect.bottom() - bottom));
                let state = screen_state(s);
                let cmds: Vec<String> = self.history.iter().rev().take(3).rev().cloned().collect();
                let lv = &self.track_lv;
                crate::vj::code(&p, area, &s.code, &state, &cmds, &m, &|slot| lv.get(slot).copied().unwrap_or(0.0), &|d| DECK[d.min(DECKS - 1)], pal[2], None, None);
            }
            // Sobre : quatre temps qui s'allument.
            _ => {
                let beat = beats.rem_euclid(4.0) as usize;
                let size = h * 0.09;
                for i in 0..4 {
                    let x = c.x + (i as f32 - 1.5) * size * 1.5;
                    let r = Rect::from_center_size(egui::pos2(x, c.y - h * 0.12), Vec2::splat(size));
                    let lit = running && i == beat;
                    let col = if lit { if i == 0 { color } else { TEXT } } else { Color32::from_gray(30) };
                    p.rect_filled(r, CornerRadius::same(6), if lit { col.gamma_multiply(0.4 + 0.6 * pulse) } else { col });
                }
            }
        }
        crate::vj::flash(&p, rect, &m);
        if self.screen_text {
            let big = (h * 0.075).clamp(18.0, 72.0);
            let margin = h * 0.05;
            if let Some((_, name)) = &s.now_playing {
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin - big * 1.1), Align2::LEFT_BOTTOM, "EN CE MOMENT", FontId::proportional(big * 0.3), DIM);
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin - big * 0.15), Align2::LEFT_BOTTOM, name, FontId::proportional(big), TEXT);
            }
            if let Some(next) = &s.next_up {
                p.text(egui::pos2(rect.left() + margin, rect.bottom() - margin * 0.6), Align2::LEFT_BOTTOM, format!("ensuite : {next}"), FontId::proportional(big * 0.32), DIM);
            }
            if running {
                p.text(egui::pos2(rect.right() - margin, rect.top() + margin), Align2::RIGHT_TOP, format!("{:.0}", s.bpm), FontId::monospace(big * 0.9), color);
                p.text(egui::pos2(rect.right() - margin, rect.top() + margin + big), Align2::RIGHT_TOP, "BPM", FontId::proportional(big * 0.28), DIM);
            }
            if let Some((url, _)) = &s.requests {
                let size = (h * 0.24).clamp(90.0, 260.0);
                let at = Rect::from_min_size(egui::pos2(rect.right() - margin - size, rect.bottom() - margin - size), Vec2::splat(size));
                p.text(egui::pos2(at.center().x, at.top() - 8.0), Align2::CENTER_BOTTOM, "Demande ta chanson", FontId::proportional((size * 0.11).max(12.0)), TEXT);
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
                qr_code(&mut child, url, size);
            }
        }
        if !full && ctx.input(|i| i.pointer.time_since_last_movement() < 3.0) {
            p.text(
                egui::pos2(c.x, rect.top() + 14.0),
                Align2::CENTER_TOP,
                if self.vj_auto { "double-clic ou F11 : plein écran · clic ou 1 … 6 : visuels (6 : le code) · A : VJ AUTO (actif) · clic droit ou T : textes" } else { "double-clic ou F11 : plein écran · clic ou 1 … 6 : visuels (6 : le code) · A : VJ automatique · clic droit ou T : textes" },
                FontId::proportional(13.0),
                DIM,
            );
        }
        // Historique des niveaux (visuel « onde ») : 6 s environ.
        self.screen_hist.push_back([bass, mid, high]);
        while self.screen_hist.len() > 360 {
            self.screen_hist.pop_front();
        }
    }
}

/// L'état de la console écrit comme du code, pour la vue « code » de l'écran quand aucun set ne joue.
pub(super) fn screen_state(s: &Snap) -> Vec<String> {
    let mut out = Vec::new();
    for (d, ds) in s.decks.iter().enumerate() {
        if let Content::Track(t) = &ds.content {
            let l = deck_letter(d).to_ascii_lowercase();
            let key = ds.key.map(|k| k.camelot()).unwrap_or_else(|| "?".into());
            let play = if ds.view.playing { "  // ▶" } else { "" };
            out.push(format!("deck {l} \"{}\"  bpm {:.1}  key {key}  vol {:.2}{play}", t.name, ds.view.bpm, ds.strip.vol));
            if let Some(g) = ds.view.stems
                && g.iter().any(|x| *x < 0.99)
            {
                out.push(format!("  stem {l}  {}", crate::live::stems_line(g)));
            }
        }
    }
    out.push(format!("xf {:.2}", s.xf));
    if s.mixing {
        out.push("tr …  // transition en cours".into());
    }
    out
}
