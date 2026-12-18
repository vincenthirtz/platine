//! Onglet TIMELINE : le mix en courbes.

use super::*;

impl Gui {
    pub(super) fn timeline_open(&mut self, file: &Path) {
        match std::fs::read_to_string(file) {
            Ok(src) => {
                self.timeline = Some(TlView { file: file.to_path_buf(), tl: crate::timeline::Timeline::parse(&src), changed: false, drag: None, zoom: 6.0 });
            }
            Err(e) => say(format!("  ✗ timeline : {} : {e}", file.display())),
        }
    }

    /// Enregistre la timeline ; un script encore en train de s'écrire n'est pas écrasé (copie « édité »).
    pub(super) fn timeline_save(&mut self, live: bool) -> Option<PathBuf> {
        let v = self.timeline.as_mut()?;
        let file = if live {
            let stem = v.file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            v.file.with_file_name(format!("{stem} (édité).mix"))
        } else {
            v.file.clone()
        };
        match std::fs::write(&file, v.tl.text()) {
            Ok(()) => {
                v.file = file.clone();
                v.changed = false;
                say(format!("  ✓ timeline enregistrée : {}", file.display()));
                Some(file)
            }
            Err(e) => {
                say(format!("  ✗ timeline : {} : {e}", file.display()));
                None
            }
        }
    }

    pub(super) fn timeline_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let live = |f: &Path| s.script.as_ref().is_some_and(|(g, l)| *l && g == f);
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            let tip = match &s.script {
                Some((f, true)) => format!("Le mix en train de s'écrire : {} (son état d'ici ; enregistré à part, en « (édité) »)", f.display()),
                Some((f, false)) => format!("Le dernier script : {}", f.display()),
                None => "Aucun script : `script on` (ou `rec on`) écrit le mix en code ; `essai` écrit une répétition de transition".into(),
            };
            if ui.add(pill("OUVRIR", false, TEAL)).on_hover_text(tip).clicked() {
                match s.script.clone() {
                    Some((f, _)) => self.timeline_open(&f),
                    None => say("  timeline : aucun script — `script on` écrit le mix en code, `essai fondu` une répétition"),
                }
            }
            let Some(v) = self.timeline.as_mut() else { return };
            let name = v.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(if v.changed { format!("{name} ●") } else { name }).color(if v.changed { GOLD } else { DIM }));
            ui.add(egui::Slider::new(&mut v.zoom, 0.5..=40.0).logarithmic(true).show_value(false)).on_hover_text("Zoom (pixels par seconde)");
            let changed = v.changed;
            let file = v.file.clone();
            if ui.add_enabled(changed, pill("ENREGISTRER", changed, GOLD)).clicked() {
                self.timeline_save(live(&file));
            }
            if ui.add(pill("RENDU", false, GREEN)).on_hover_text("Rejoue le script hors-ligne en WAV 24 bits, à côté (enregistré d'abord s'il a changé)").clicked() {
                let f = if changed { self.timeline_save(live(&file)) } else { Some(file) };
                if let Some(f) = f {
                    acts.op(move |c, _| c.script_render(Some(f)));
                }
            }
        });
        let Some(v) = self.timeline.as_mut() else {
            ui.add_space(12.0);
            ui.label(RichText::new("Le mix en courbes : volume, EQ et filtre de chaque deck, crossfader — un point par geste du script `.mix`.").color(DIM));
            ui.label(RichText::new("OUVRIR prend le script en cours (`script on`, `rec on`) ou le dernier (une répétition `essai` aussi). Glisse un point pour changer son instant ou sa valeur, clic droit le supprime, double-clic en ajoute un ; RENDU refait le mix.").color(DIM));
            return;
        };
        use crate::timeline::Lane;
        let pts = v.tl.points();
        let marks = v.tl.marks();
        let lanes: Vec<Lane> = Lane::all().into_iter().filter(|l| *l == Lane::Xf || pts.iter().any(|p| p.lane == *l)).collect();
        let (label_w, lane_h, gap, top) = (96.0f32, 30.0f32, 4.0f32, 18.0f32);
        let zoom = v.zoom;
        let len = v.tl.length().max(10.0) + 8.0;
        let color = |l: Lane| match l {
            Lane::Vol(d) | Lane::Eq(d, _) | Lane::Filter(d) => DECK[d],
            Lane::Xf => GOLD,
        };
        let default = |l: Lane| match l {
            Lane::Filter(_) => 0.0,
            Lane::Xf => 0.5,
            _ => 1.0,
        };
        egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
            let size = Vec2::new((label_w + len as f32 * zoom).max(ui.available_width()), top + lanes.len() as f32 * (lane_h + gap));
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            let x_of = |t: f64| rect.left() + label_w + t as f32 * zoom;
            let t_of = |x: f32| f64::from((x - rect.left() - label_w) / zoom).max(0.0);
            let lane_rect = |i: usize| Rect::from_min_size(Pos2::new(rect.left() + label_w, rect.top() + top + i as f32 * (lane_h + gap)), Vec2::new(rect.width() - label_w, lane_h));
            let y_of = |i: usize, l: Lane, x: f32| {
                let (lo, hi) = l.range();
                let r = lane_rect(i);
                r.bottom() - (x - lo) / (hi - lo) * r.height()
            };
            let v_of = |i: usize, l: Lane, y: f32| {
                let (lo, hi) = l.range();
                let r = lane_rect(i);
                lo + (r.bottom() - y) / r.height() * (hi - lo)
            };
            // Graduation : un trait toutes les N secondes (au moins ~70 px entre deux).
            let step = [1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0].into_iter().find(|s| *s as f32 * zoom >= 70.0).unwrap_or(600.0);
            let mut t = 0.0;
            while t <= len {
                let x = x_of(t);
                painter.line_segment([Pos2::new(x, rect.top() + top - 4.0), Pos2::new(x, rect.bottom())], Stroke::new(1.0, PANEL2));
                painter.text(Pos2::new(x + 2.0, rect.top() + top - 4.0), Align2::LEFT_BOTTOM, clock(t), FontId::proportional(10.0), DIM);
                t += step;
            }
            for m in &marks {
                let x = x_of(m.t);
                painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, if m.text == "fin" { RED } else { VIOLET }));
                painter.text(Pos2::new(x + 3.0, rect.top()), Align2::LEFT_TOP, &m.text, FontId::proportional(10.5), if m.text == "fin" { RED } else { VIOLET });
            }
            for (i, &l) in lanes.iter().enumerate() {
                let r = lane_rect(i);
                painter.rect_filled(r, CornerRadius::same(3), PANEL);
                painter.text(Pos2::new(rect.left() + 4.0, r.center().y), Align2::LEFT_CENTER, l.label(), FontId::proportional(11.0), color(l));
                let first = pts.iter().find(|p| p.lane == l).map(|p| p.t);
                if let Some(t0) = first {
                    let mut line = Vec::new();
                    let mut x = x_of(t0);
                    while x <= rect.right() {
                        let val = v.tl.value_at(&pts, l, t_of(x), default(l));
                        line.push(Pos2::new(x, y_of(i, l, val)));
                        x += 2.0;
                    }
                    painter.add(egui::Shape::line(line, Stroke::new(1.5, color(l).gamma_multiply(0.8))));
                }
                for p in pts.iter().filter(|p| p.lane == l) {
                    let c = Pos2::new(x_of(p.t), y_of(i, l, p.v));
                    if p.beat.is_some() {
                        painter.circle_stroke(c, 4.0, Stroke::new(1.5, color(l)));
                    } else {
                        painter.circle_filled(c, 4.0, color(l));
                    }
                }
            }
            // Le point le plus proche du pointeur (à moins de 8 px), et sa courbe.
            let near = |pos: Pos2| -> Option<(usize, crate::timeline::Point)> {
                pts.iter()
                    .filter_map(|p| {
                        let i = lanes.iter().position(|l| *l == p.lane)?;
                        let d = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v)).distance(pos);
                        (d < 8.0).then_some((d, i, *p))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, i, p)| (i, p))
            };
            let lane_at = |pos: Pos2| (0..lanes.len()).find(|&i| lane_rect(i).expand2(Vec2::new(0.0, gap / 2.0)).contains(pos));
            if let Some(pos) = resp.hover_pos()
                && let Some((i, p)) = near(pos)
            {
                let c = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v));
                painter.circle_stroke(c, 7.0, Stroke::new(1.0, TEXT));
                let what = format!("{}  {:.2}{}", clock(p.t), p.v, p.beat.map(|b| format!("  (temps {b:.1} du maître)")).unwrap_or_default());
                painter.text(c + Vec2::new(9.0, -9.0), Align2::LEFT_BOTTOM, what, FontId::proportional(10.5), TEXT);
            }
            if resp.drag_started()
                && let Some(pos) = resp.interact_pointer_pos()
            {
                v.drag = near(pos).map(|(_, p)| p);
            }
            if resp.dragged()
                && let (Some(p), Some(pos)) = (v.drag, resp.interact_pointer_pos())
                && let Some(i) = lanes.iter().position(|l| *l == p.lane)
            {
                // Un geste presque horizontal ne change que l'instant, presque vertical que la valeur.
                let origin = Pos2::new(x_of(p.t), y_of(i, p.lane, p.v));
                let d = pos - origin;
                if d.x.abs() > 3.0 {
                    v.tl.set_time(&p, t_of(pos.x));
                }
                if d.y.abs() > 3.0 {
                    v.tl.set_value(&p, v_of(i, p.lane, pos.y));
                }
                v.changed = true;
            }
            if resp.drag_stopped() {
                v.drag = None;
            }
            if resp.secondary_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
                && let Some((_, p)) = near(pos)
            {
                v.tl.delete(&p);
                v.changed = true;
            } else if resp.double_clicked()
                && let Some(pos) = resp.interact_pointer_pos()
                && near(pos).is_none()
                && let Some(i) = lane_at(pos)
            {
                let l = lanes[i];
                v.tl.add(l, t_of(pos.x), v_of(i, l, pos.y));
                v.changed = true;
            }
        });
    }

    // ─── Écran public ───────────────────────────────────────────────────────
}
