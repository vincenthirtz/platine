//! Formes d'onde défilantes et vue d'ensemble des morceaux.

use super::*;

impl Gui {
    pub(super) fn waves(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        let h = (full.height() - 6.0) / 2.0;
        for (row, d) in [self.left, self.right].into_iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(full.left(), full.top() + row as f32 * (h + 6.0)),
                Vec2::new(full.width(), h),
            );
            self.wave_row(ui, r, d, &s.decks[d], acts);
        }
        ui.allocate_rect(full, Sense::hover());
    }

    pub(super) fn wave_row(&mut self, ui: &mut Ui, r: Rect, d: usize, ds: &DeckSnap, acts: &mut Acts) {
        let p = ui.painter_at(r);
        p.rect_filled(r, CornerRadius::same(8), PANEL);
        let tag = Rect::from_min_size(r.min, Vec2::new(28.0, r.height()));
        p.rect_filled(
            tag,
            CornerRadius {
                nw: 8,
                sw: 8,
                ne: 0,
                se: 0,
            },
            DECK[d].gamma_multiply(0.35),
        );
        p.text(
            tag.center(),
            Align2::CENTER_CENTER,
            deck_letter(d),
            FontId::proportional(18.0),
            DECK[d],
        );
        let inner = Rect::from_min_max(
            Pos2::new(tag.right() + 6.0, r.top() + 4.0),
            Pos2::new(r.right() - 6.0, r.bottom() - 4.0),
        );
        let Content::Track(t) = &ds.content else {
            let msg = match &ds.content {
                Content::Set { name, .. } => format!("set {name} — codé en direct"),
                Content::Input { .. } => "entrée audio en direct".to_string(),
                _ => "glisse un morceau ici depuis la bibliothèque".to_string(),
            };
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(14.0),
                DIM,
            );
            let resp = ui.interact(r, ui.scope_id().with(("onde", d)), Sense::hover());
            drop_track(&resp, d, acts);
            return;
        };
        let Some(w) = t.wave.as_ref() else {
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                if t.loading {
                    "analyse du morceau…"
                } else {
                    ""
                },
                FontId::proportional(14.0),
                DIM,
            );
            return;
        };
        let over = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 18.0));
        let zoom = Rect::from_min_max(Pos2::new(inner.left(), over.bottom() + 4.0), inner.max);
        self.draw_overview(&p, over, d, t, w, ds.view.secs);
        draw_zoom(&p, zoom, t, w, ds, self.zoom, self.bands3);
        p.text(zoom.right_top() + Vec2::new(-6.0, 3.0), Align2::RIGHT_TOP, format!("{} temps", self.zoom), FontId::proportional(10.0), DIM);
        // Clic sur l'aperçu : on y va.
        let resp = ui.interact(over, ui.scope_id().with(("apercu", d)), Sense::click());
        if let Some(pos) = resp.interact_pointer_pos()
            && resp.clicked()
            && t.secs > 0.0
        {
            let secs = ((pos.x - over.left()) / over.width()).clamp(0.0, 1.0) as f64 * t.secs;
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Seek(secs)));
        }
        let zr = ui.interact(zoom, ui.scope_id().with(("zoom", d)), Sense::click_and_drag());
        drop_track(&zr, d, acts);
        // Molette : zoom commun aux deux decks.
        if zr.hovered() {
            let wheel: f32 = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y) } else { None }).sum());
            if wheel != 0.0 {
                let i = ZOOMS.iter().position(|z| *z == self.zoom).unwrap_or(2);
                let i = if wheel > 0.0 { i.saturating_sub(1) } else { (i + 1).min(ZOOMS.len() - 1) };
                self.zoom = ZOOMS[i];
            }
        }
        // Glisser la forme d'onde : à l'arrêt, on se déplace au temps près ; en lecture, on pousse ou retient.
        // En mode vinyle : la forme d'onde se scratche comme le disque (la main la tient, le son suit).
        if zr.drag_started() {
            self.scrub[d] = 0.0;
            self.focus = d;
            if self.vinyl {
                let at = ds.view.secs;
                self.scratch_at[d] = Some(at);
                acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
            }
        }
        if zr.drag_stopped() && self.scratch_at[d].take().is_some() {
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(None)));
        }
        if zr.dragged() && t.secs > 0.0 {
            let dx = zr.drag_delta().x;
            let spp = self.zoom as f64 * 60.0 / t.meta.bpm.max(1.0) / zoom.width() as f64;
            if let Some(at) = self.scratch_at[d] {
                if dx != 0.0 {
                    let at = (at - dx as f64 * spp).clamp(0.0, t.secs);
                    self.scratch_at[d] = Some(at);
                    acts.op(move |c, _| c.deck_cmd(d, DeckOp::Scratch(Some(at))));
                }
            } else if ds.view.playing {
                self.scrub[d] -= dx;
                let steps = (self.scrub[d] / 4.0).trunc();
                if steps != 0.0 {
                    self.scrub[d] -= steps * 4.0;
                    let steps = steps as i32;
                    acts.op(move |c, sh| c.jog(d, steps, sh));
                }
            } else if dx != 0.0 {
                let to = (ds.view.secs - dx as f64 * spp).clamp(0.0, t.secs);
                acts.op(move |c, _| c.deck_cmd(d, DeckOp::Seek(to)));
            }
        }
        zr.on_hover_text(if self.vinyl {
            "VINYL : glisse pour scratcher (le son suit ta main) · molette : zoom"
        } else {
            "Glisse : à l'arrêt, déplace la lecture ; en lecture, pousse ou retient · molette : zoom"
        });
    }

    pub(super) fn draw_overview(
        &mut self,
        p: &egui::Painter,
        r: Rect,
        d: usize,
        t: &TrackSnap,
        w: &Wave,
        secs: f64,
    ) {
        let cols = (r.width() / 2.0).max(1.0) as usize;
        let stale =
            !matches!(&self.overview[d], Some((path, n, _)) if *path == t.path && *n == cols);
        if stale && t.secs > 0.0 {
            let v = (0..cols)
                .map(|c| {
                    let (t0, t1) = (
                        t.secs * c as f64 / cols as f64,
                        t.secs * (c + 1) as f64 / cols as f64,
                    );
                    w.span(t0, t1)
                        .map(|(lv, mix)| (lv, band(lv, mix)))
                        .unwrap_or((0.0, DIM))
                })
                .collect();
            self.overview[d] = Some((t.path.clone(), cols, v));
        }
        let Some((_, _, v)) = &self.overview[d] else {
            return;
        };
        // Fond des sections : breaks en bleu, intro et outro en gris.
        if let Some(parts) = &t.parts {
            for sct in &parts.sections {
                let color = match sct.part {
                    Part::Break => Some(Color32::from_rgb(18, 40, 78)),
                    Part::Intro | Part::Outro => Some(Color32::from_rgb(34, 36, 46)),
                    _ => None,
                };
                if let Some(color) = color {
                    let x0 = r.left()
                        + (t.meta.secs_at(sct.bar as f64 * 4.0) / t.secs) as f32 * r.width();
                    let x1 = r.left()
                        + (t.meta.secs_at((sct.bar + sct.bars) as f64 * 4.0) / t.secs) as f32
                            * r.width();
                    p.rect_filled(
                        Rect::from_x_y_ranges(x0..=x1, r.y_range()),
                        CornerRadius::ZERO,
                        color,
                    );
                }
            }
        }
        let head = (secs / t.secs.max(1e-9)) as f32;
        for (c, (lv, col)) in v.iter().enumerate() {
            let x = r.left() + c as f32 * 2.0;
            let hh = (lv * r.height()).max(1.0);
            let col = if (c as f32 / v.len() as f32) < head {
                col.gamma_multiply(0.4)
            } else {
                *col
            };
            p.rect_filled(
                Rect::from_min_size(Pos2::new(x, r.bottom() - hh), Vec2::new(1.5, hh)),
                CornerRadius::ZERO,
                col,
            );
        }
        let x = r.left() + head.clamp(0.0, 1.0) * r.width();
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(2.0, Color32::WHITE),
        );
        let cue = r.left() + (t.meta.cue / t.secs) as f32 * r.width();
        p.line_segment(
            [Pos2::new(cue, r.top()), Pos2::new(cue, r.bottom())],
            Stroke::new(1.5, ORANGE),
        );
    }
}

/// Couleur d'une colonne : basses en rouge, médiums en ambre, aigus en bleu.
pub(super) fn band(level: f32, mix: [f32; 3]) -> Color32 {
    const RGB: [[f32; 3]; 3] = [
        [255.0, 60.0, 40.0],
        [255.0, 190.0, 50.0],
        [90.0, 190.0, 255.0],
    ];
    let k = 0.45 + 0.55 * level;
    let ch = |i: usize| {
        ((mix[0] * RGB[0][i] + mix[1] * RGB[1][i] + mix[2] * RGB[2][i]) * k).min(255.0) as u8
    };
    Color32::from_rgb(ch(0), ch(1), ch(2))
}

/// Forme d'onde défilante : 8 temps autour de la tête de lecture, grille, cues et sections.
/// `beats` : largeur en temps du morceau (les deux decks à la même échelle : calés, leurs grilles coïncident).
/// `bands3` : basses, médiums et aigus en trois couches superposées.
pub(super) fn draw_zoom(p: &egui::Painter, r: Rect, t: &TrackSnap, w: &Wave, ds: &DeckSnap, beats: f32, bands3: bool) {
    let spb = 60.0 / t.meta.bpm.max(1.0);
    let win = beats as f64 * spb;
    let from = ds.view.secs - win / 2.0;
    let x_of = |secs: f64| r.left() + ((secs - from) / win) as f32 * r.width();
    // Grille : temps en gris, premier temps de chaque mesure plus clair, débuts de section en couleur.
    let b0 = ((from - t.meta.first_beat) / spb).ceil() as i64;
    for b in b0..b0 + beats as i64 + 2 {
        let secs = t.meta.first_beat + b as f64 * spb;
        let x = x_of(secs);
        if x < r.left() || x > r.right() {
            continue;
        }
        let bar_start = b.rem_euclid(4) == 0;
        // De loin, seulement les mesures.
        if beats >= 32.0 && !bar_start {
            continue;
        }
        let section = if bar_start {
            t.parts.as_ref().and_then(|s| s.starts((b / 4) as u32))
        } else {
            None
        };
        let color = match section {
            Some(Part::Break) => BLUE,
            Some(Part::Drop | Part::Main) => VIOLET,
            Some(Part::Intro | Part::Outro) => Color32::from_rgb(200, 190, 60),
            None if bar_start => Color32::from_rgb(90, 94, 110),
            None => Color32::from_rgb(44, 47, 58),
        };
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(if section.is_some() { 2.0 } else { 1.0 }, color),
        );
        if let Some(part) = section {
            p.text(
                Pos2::new(x + 3.0, r.top() + 2.0),
                Align2::LEFT_TOP,
                part.label().to_uppercase(),
                FontId::proportional(10.0),
                color,
            );
        }
    }
    let cols = (r.width() / 2.0) as usize;
    let mid = r.center().y;
    for c in 0..cols {
        let t0 = from + win * c as f64 / cols as f64;
        let t1 = from + win * (c + 1) as f64 / cols as f64;
        let x0 = r.left() + c as f32 * 2.0;
        let played = t1 < ds.view.secs;
        if bands3 {
            if let Some([lo, mi, hi]) = w.bands(t0, t1) {
                // Basses en dessous (larges), médiums puis aigus par-dessus, plus fins.
                for (v, scale, rgb) in [(lo, 0.46, [235, 64, 52]), (mi, 0.36, [255, 176, 48]), (hi, 0.26, [130, 205, 255])] {
                    let hh = (v * r.height() * scale).max(0.4);
                    let col = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let col = if played { col.gamma_multiply(0.5) } else { col };
                    p.rect_filled(Rect::from_min_max(Pos2::new(x0, mid - hh), Pos2::new(x0 + 1.6, mid + hh)), CornerRadius::ZERO, col);
                }
            }
            continue;
        }
        if let Some((lv, mix)) = w.span(t0, t1) {
            let hh = (lv * r.height() * 0.46).max(0.5);
            let col = band(lv, mix);
            let col = if t1 < ds.view.secs {
                col.gamma_multiply(0.55)
            } else {
                col
            };
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(r.left() + c as f32 * 2.0, mid - hh),
                    Pos2::new(r.left() + c as f32 * 2.0 + 1.6, mid + hh),
                ),
                CornerRadius::ZERO,
                col,
            );
        }
    }
    // Cues : point de cue (orange), hot cues (vert), cues automatiques (turquoise).
    let mark = |secs: f64, label: String, color: Color32| {
        let x = x_of(secs);
        if x >= r.left() && x <= r.right() {
            p.line_segment(
                [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
                Stroke::new(1.5, color),
            );
            let tag = Rect::from_min_size(Pos2::new(x, r.bottom() - 14.0), Vec2::new(14.0, 14.0));
            p.rect_filled(tag, CornerRadius::same(3), color);
            p.text(
                tag.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.0),
                Color32::BLACK,
            );
        }
    };
    mark(t.meta.cue, "C".into(), ORANGE);
    for i in 0..8 {
        match (t.meta.hot[i], ds.auto[i]) {
            (Some(secs), _) => mark(secs, (i + 1).to_string(), GREEN),
            (None, Some((secs, _))) => mark(secs, (i + 1).to_string(), TEAL),
            _ => {}
        }
    }
    let x = r.center().x;
    p.line_segment(
        [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
        Stroke::new(2.0, Color32::WHITE),
    );
}
