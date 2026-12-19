//! Code en direct d'un deck .dj et fenêtre des pas.

use super::*;

impl Gui {
    /// Petite fenêtre de correction de la grille d'un deck (tempo, premier temps).
    /// Écrit le nombre réglé à la molette dans la vue code, une fois qu'on a fini de tourner
    /// (une seule version du fichier, pas une par cran).
    pub(super) fn flush_code(&mut self, acts: &mut Acts, now: bool) {
        if self.code_nudge.as_ref().is_some_and(|n| now || n.at.elapsed() > Duration::from_millis(350))
            && let Some(n) = self.code_nudge.take()
        {
            acts.op(move |c, _| {
                if let Err(e) = c.edit_set_line(n.deck, n.line, &n.seen, &n.text) {
                    say(format!("  ✗ {e}"));
                }
            });
        }
    }

    /// Une ligne du set réécrite depuis la vue code.
    pub(super) fn code_write(&mut self, d: usize, line: usize, seen: String, text: String, acts: &mut Acts) {
        self.flush_code(acts, true);
        acts.op(move |c, _| {
            if let Err(e) = c.edit_set_line(d, line, &seen, &text) {
                say(format!("  ✗ {e}"));
            }
        });
    }

    /// Le code du set en action, comme sur l'écran public, mais qu'on touche : un pas cliqué
    /// devient un silence (et revient), le nom coupe la piste (clic droit : solo), la molette règle
    /// un nombre, un double-clic ouvre la ligne. Chaque changement réécrit le fichier, qui se recharge.
    pub(super) fn code_view(&mut self, ui: &mut Ui, d: usize, s: &Snap, acts: &mut Acts) {
        // Un code de passage joue (variation, morphing) : on le montre, ou le fichier si on préfère.
        let file = s.code_file.iter().find(|c| c.deck == d);
        let Some(base) = file.filter(|_| self.code_file[d]).or_else(|| s.code.iter().find(|c| c.deck == d)) else { return };
        let mut deck = base.clone();
        // Dans le code qui joue, on ne touche que les lignes qui sont aussi celles du fichier.
        let in_file = |li: usize| match (&base.passing, file) {
            (Some(ps), Some(f)) if ps.playing => f.lines.get(li) == base.lines.get(li),
            _ => true,
        };
        // Un nombre en cours de réglage s'affiche déjà, avant d'être écrit.
        if let Some(n) = self.code_nudge.as_ref().filter(|n| n.deck == d)
            && deck.lines.get(n.line) == Some(&n.seen)
        {
            let delta = n.text.len() as isize - n.seen.len() as isize;
            if let Some(t) = deck.tracks.iter_mut().find(|t| t.line == n.line)
                && n.pos < t.pat.start
            {
                t.pat = t.pat.start.saturating_add_signed(delta)..t.pat.end.saturating_add_signed(delta);
            }
            deck.lines[n.line] = n.text.clone();
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(ps) = &base.passing {
                let tip = format!("✱ {} joue sans être dans le fichier : ses lignes sont en violet.\nCE QUI JOUE : le code qu'on entend (ses lignes violettes ne se modifient pas).\nFICHIER : le code du fichier, à modifier comme d'habitude (en contour violet : ce qui ne joue pas tel quel).", ps.label);
                if ui.add(pill("✱ CE QUI JOUE", ps.playing, VIOLET)).on_hover_text(&tip).clicked() {
                    self.code_file[d] = false;
                }
                if ui.add(pill("FICHIER", !ps.playing, DECK[d])).on_hover_text(&tip).clicked() {
                    self.code_file[d] = true;
                }
            }
            ui.label(
                RichText::new("Code en direct — clic sur un pas : coup ⇄ silence · sur le nom : coupe (clic droit : solo) · molette sur un nombre (Maj : plus fin) · double-clic : modifier la ligne")
                    .small()
                    .color(DIM),
            );
        });
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail.x, avail.y.max(140.0)), Sense::click());
        let p = ui.painter_at(rect);
        let running = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let m = crate::vj::Moment { beats: self.shared.pos_now() * 4.0, running, t: ui.input(|i| i.time) as f32, energy: 3.0, ..Default::default() };
        let lv = &self.track_lv;
        let lay = crate::vj::code(&p, rect, std::slice::from_ref(&deck), &[], &[], &m, &|slot| lv.get(slot).copied().unwrap_or(0.0), &|k| DECK[k.min(DECKS - 1)], GOLD, Some(15.0), self.code_first[d]);
        enum Spot {
            Name,
            Step(usize, std::ops::Range<usize>),
            Num(std::ops::Range<usize>),
        }
        let pos = resp.hover_pos();
        let hit = pos.and_then(|q| lay.hits.iter().find(|h| h.row.contains(q)));
        let spot = hit.zip(pos).and_then(|(h, q)| {
            if h.name.contains(q) {
                return Some((Spot::Name, h.name));
            }
            if !in_file(h.line) {
                return None;
            }
            if let Some((i, (r, range))) = h.steps.iter().enumerate().find(|(_, (r, _))| r.contains(q)) {
                return Some((Spot::Step(i, range.clone()), *r));
            }
            h.nums.iter().find(|(r, _)| r.contains(q)).map(|(r, range)| (Spot::Num(range.clone()), *r))
        });
        if let Some((kind, r)) = &spot {
            let (col, icon) = match kind {
                Spot::Name => (DECK[d], egui::CursorIcon::PointingHand),
                Spot::Step(..) => (GOLD, egui::CursorIcon::PointingHand),
                Spot::Num(_) => (TEAL, egui::CursorIcon::ResizeVertical),
            };
            p.rect_stroke(*r, CornerRadius::same(3), Stroke::new(1.5, col), StrokeKind::Outside);
            ui.ctx().set_cursor_icon(icon);
        } else if hit.is_some_and(|h| !in_file(h.line)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            resp.clone().on_hover_text("Ligne proposée par Platine : elle joue, mais n'est pas dans le fichier. FICHIER (au-dessus) montre le code à modifier.");
        } else if hit.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        // Molette : sur un nombre, il monte ou descend ; ailleurs, les lignes défilent.
        if resp.hovered() {
            let (notches, fine) = ui.input(|i| {
                let mut n = 0.0;
                for e in &i.events {
                    if let egui::Event::MouseWheel { unit, delta, .. } = e {
                        let v = delta.y + delta.x;
                        n += if *unit == egui::MouseWheelUnit::Point { v / 50.0 } else { v };
                    }
                }
                (n, i.modifiers.shift)
            });
            self.code_wheel += notches;
            let whole = self.code_wheel.trunc();
            self.code_wheel -= whole;
            if whole != 0.0 {
                match (&spot, hit) {
                    (Some((Spot::Num(r), _)), Some(h)) => {
                        let line = deck.lines[h.line].clone();
                        let num = crate::vj::nudge(&line[r.clone()], whole as i32, fine);
                        let text = format!("{}{num}{}", &line[..r.start], &line[r.end..]);
                        let same = self.code_nudge.as_ref().is_some_and(|n| n.deck == d && n.line == h.line);
                        if !same {
                            self.flush_code(acts, true);
                        }
                        let seen = self.code_nudge.take().filter(|_| same).map_or(line, |n| n.seen);
                        self.code_nudge = Some(CodeNudge { deck: d, line: h.line, pos: r.start, seen, text, at: Instant::now() });
                    }
                    _ => {
                        let start = lay.hits.first().map_or(0, |h| h.line);
                        self.code_first[d] = Some(start.saturating_add_signed(-(whole as isize) * 3));
                    }
                }
            }
        }
        // Clics.
        if let (Some(h), Some((kind, _))) = (hit, &spot) {
            let line = deck.lines[h.line].clone();
            let track = h.track.map(|i| deck.tracks[i].clone());
            match kind {
                Spot::Name if resp.secondary_clicked() => {
                    if let Some(t) = track {
                        let on = self.code_solo.as_deref() == Some(t.name.as_str());
                        acts.cmd(if on { "unsolo".to_string() } else { format!("solo {}", t.name) });
                        self.code_solo = (!on).then_some(t.name);
                    }
                }
                Spot::Name if resp.clicked() => {
                    if let Some(t) = track {
                        acts.cmd(format!("{} {}", if t.muted { "unmute" } else { "mute" }, t.name));
                    }
                }
                Spot::Step(i, r) if resp.clicked() => {
                    let key = (d, h.line, *i);
                    let tok = &line[r.clone()];
                    let new = if tok == "~" {
                        let pat = track.as_ref().map_or("", |t| &line[t.pat.clone()]);
                        let short = track.as_ref().map_or("x", |t| t.name.rsplit('.').next().unwrap_or("x"));
                        self.code_rest.remove(&key).or_else(|| crate::vj::common_word(pat)).unwrap_or_else(|| short.to_string())
                    } else {
                        self.code_rest.insert(key, tok.to_string());
                        "~".to_string()
                    };
                    let text = format!("{}{new}{}", &line[..r.start], &line[r.end..]);
                    self.code_write(d, h.line, line, text, acts);
                }
                _ => {}
            }
        }
        if resp.double_clicked()
            && let Some(h) = hit
            && in_file(h.line)
            && !matches!(spot, Some((Spot::Step(..) | Spot::Name, _)))
        {
            self.flush_code(acts, true);
            let line = deck.lines[h.line].clone();
            self.code_edit = Some(CodeEdit { deck: d, line: h.line, text: line.clone(), seen: line, focused: false });
        }
        // La ligne ouverte : Entrée l'écrit, Échap l'abandonne.
        if let Some(mut e) = self.code_edit.take() {
            let row = lay.hits.iter().find(|h| h.line == e.line).map(|h| h.row);
            match row {
                Some(row) if e.deck == d => {
                    let te = egui::TextEdit::singleline(&mut e.text).font(FontId::monospace(lay.size)).desired_width(row.width()).text_color(TEXT);
                    let r = ui.put(row.expand2(Vec2::new(0.0, 2.0)), te);
                    if !e.focused {
                        r.request_focus();
                        e.focused = true;
                    }
                    if r.lost_focus() {
                        if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && e.text != e.seen {
                            self.code_write(d, e.line, e.seen, e.text, acts);
                        }
                    } else {
                        self.code_edit = Some(e);
                    }
                }
                _ if e.deck != d => self.code_edit = Some(e),
                _ => {}
            }
        }
    }

    /// Séquenceur 16 pas du set du deck `d` : les motifs simples deviennent des grilles à cliquer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn steps_window(&mut self, ctx: &egui::Context, d: usize, path: &Path, name: &str, tracks: &[(String, bool)], fork: Option<(usize, PathBuf)>, acts: &mut Acts) {
        use crate::steps::{STEPS, fallback_sound, from_steps, main_sound, replace, rows, to_steps};
        let new_set = self.steps_new[d];
        // Le deck dont on montre le code : celui du set, ou celui de sa copie de travail.
        let (sd, path) = match &fork {
            Some((k, p)) => (*k, p.as_path()),
            None => (d, path),
        };
        // Le fichier est relu souvent : l'éditeur, VS Code ou une sauvegarde le changent.
        let fresh = self.steps_src[d].as_ref().is_some_and(|(p, _, at)| p == path && at.elapsed() < Duration::from_millis(400));
        if !fresh {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            self.steps_src[d] = Some((path.to_path_buf(), text, Instant::now()));
        }
        let src = self.steps_src[d].as_ref().map(|(_, t, _)| t.clone()).unwrap_or_default();
        let on = self.shared.running.load(std::sync::atomic::Ordering::Relaxed);
        let head = on.then(|| ((self.shared.pos_now().rem_euclid(1.0)) * STEPS as f64) as usize);
        let screen = ctx.content_rect();
        let x = if self.left == d { screen.center().x + 8.0 } else { screen.left() + 16.0 };
        // Une copie de travail garde les sons de son original.
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let set_key = stem.split(" (copie").next().unwrap_or(&stem).to_string();
        let mut open = true;
        let mut write: Option<(String, Vec<Option<String>>)> = None;
        egui::Window::new(RichText::new(format!("Séquenceur — {name} (deck {})", deck_letter(d))).color(GOLD))
            .open(&mut open)
            .default_pos(egui::pos2(x, screen.top() + 120.0))
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Modifier").small().color(DIM));
                    if ui.add(pill("SUR LE SET", !new_set, GOLD)).on_hover_text("Les coups posés changent le set qui joue, à la prochaine mesure").clicked() {
                        self.steps_new[d] = false;
                    }
                    let other = fork.as_ref().map(|(k, _)| format!("NOUVEAU SET → {}", deck_letter(*k))).unwrap_or_else(|| "NOUVEAU SET".into());
                    if ui
                        .add(pill(&other, new_set, TEAL))
                        .on_hover_text("Le premier coup posé copie le set (« … (copie).dj ») sur un deck libre, en face sur le crossfader (ou muet) : tu le prépares à côté, puis tu l'amènes")
                        .clicked()
                    {
                        self.steps_new[d] = true;
                    }
                });
                ui.label(
                    RichText::new(if new_set && fork.is_none() {
                        "Clic : pose ou enlève un coup · le premier coup crée la copie sur un deck libre, le set qui joue ne change pas"
                    } else if new_set {
                        "Clic : pose ou enlève un coup dans la copie · amène-la au crossfader (ou à son fader) quand elle est prête"
                    } else {
                        "Clic : pose ou enlève un coup · le motif est réécrit dans le fichier et joue à la prochaine mesure"
                    })
                    .small()
                    .color(DIM),
                );
                ui.add_space(4.0);
                let all = rows(&src);
                if all.is_empty() {
                    ui.label(RichText::new("Aucune piste dans ce set.").color(DIM));
                }
                const CELL: f32 = 22.0;
                for row in &all {
                    let full = if sd == 0 { row.name.clone() } else { format!("{}.{}", deck_letter(sd).to_ascii_lowercase(), row.name) };
                    let muted = tracks.iter().any(|(n, m)| *n == full && *m);
                    ui.horizontal(|ui| {
                        let label = RichText::new(&row.name).monospace().color(if muted { DIM } else { DECK[d] });
                        let r = ui.add_sized(Vec2::new(70.0, CELL), egui::Button::new(label).frame(false)).on_hover_text("Clic : coupe / rétablit la piste");
                        if r.clicked() {
                            acts.cmd(format!("{} {full}", if muted { "unmute" } else { "mute" }));
                        }
                        let Some(steps) = to_steps(&row.pattern) else {
                            let text = if row.pattern.chars().count() > 46 { format!("{}…", row.pattern.chars().take(46).collect::<String>()) } else { row.pattern.clone() };
                            ui.label(RichText::new(format!("\"{text}\"")).monospace().color(DIM))
                                .on_hover_text("Motif avancé (crochets, alternances, euclidiens…) : modifie-le dans ✎ CODE");
                            return;
                        };
                        // Piste vide : le son qu'elle avait, sinon d'après son nom (jamais un nom qui ne se joue pas).
                        let key = (set_key.clone(), row.name.clone());
                        let sound = match main_sound(&steps) {
                            Some(s) => {
                                if self.steps_sound.get(&key) != Some(&s) {
                                    self.steps_sound.insert(key, s.clone());
                                }
                                s
                            }
                            None => self.steps_sound.get(&key).cloned().unwrap_or_else(|| {
                                let c = self.ctl.lock().unwrap();
                                fallback_sound(&row.name, row.kind, |s| c.has_sample(sd, s))
                            }),
                        };
                        for (i, st) in steps.iter().enumerate() {
                            if i > 0 && i % 4 == 0 {
                                ui.add_space(5.0);
                            }
                            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
                            let p = ui.painter();
                            let base = if i % 4 == 0 { Color32::from_gray(52) } else { Color32::from_gray(38) };
                            let fill = match st {
                                Some(t) if *t == sound => DECK[d],
                                Some(_) => DECK[d].gamma_multiply(0.6),
                                None => base,
                            };
                            let fill = if muted && st.is_some() { fill.gamma_multiply(0.4) } else { fill };
                            p.rect_filled(rect.shrink(1.0), CornerRadius::same(3), fill);
                            if head == Some(i) {
                                p.rect_stroke(rect.shrink(0.5), CornerRadius::same(3), Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
                            } else if resp.hovered() {
                                p.rect_stroke(rect.shrink(0.5), CornerRadius::same(3), Stroke::new(1.0, TEXT), StrokeKind::Inside);
                            }
                            let resp = resp.on_hover_text(match st {
                                Some(t) => format!("pas {} : {t}", i + 1),
                                None => format!("pas {} : silence (clic : {sound})", i + 1),
                            });
                            if resp.clicked() {
                                let mut new = steps.clone();
                                new[i] = if st.is_some() { None } else { Some(sound.clone()) };
                                write = Some((row.name.clone(), new));
                            }
                        }
                        ui.add_space(6.0);
                        if ui.add(pill("×", false, DIM)).on_hover_text("Vider la piste (silence)").clicked() {
                            write = Some((row.name.clone(), vec![None; STEPS]));
                        }
                        ui.label(RichText::new(format!("\"{}\"", row.pattern)).small().monospace().color(DIM));
                    });
                }
            });
        if let Some((track, steps)) = write {
            // Affiché aussitôt, écrit ensuite (et relu dans 400 ms).
            if let Some(row) = rows(&src).into_iter().find(|r| r.name == track) {
                let text = replace(&src, &row, &from_steps(&steps));
                self.steps_src[d] = Some((path.to_path_buf(), text, Instant::now()));
            }
            acts.op(move |c, _| {
                if let Err(e) = c.steps_edit(d, new_set, &track, &steps) {
                    say(format!("  ✗ {e}"));
                }
            });
        }
        if !open {
            self.steps_open[d] = false;
        }
    }
}
