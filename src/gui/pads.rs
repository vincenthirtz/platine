//! Pads d'un deck : hot cues, boucles, rolls, repeat, effets, edits, accords.

use super::*;

impl Gui {
    pub(super) fn pads(&mut self, ui: &mut Ui, d: usize, t: &TrackSnap, ds: &DeckSnap, acts: &mut Acts) {
        let secs = t.parts.as_deref().map(crate::edit::sections).unwrap_or_default();
        if self.edits[d].0 != t.path || self.edits[d].1.len() != secs.len() {
            self.edits[d] = (t.path.clone(), vec![1; secs.len()]);
        }
        ui.horizontal(|ui| {
            for (m, label) in [
                (PadMode::Hot, "HOT CUE"),
                (PadMode::Loop, "LOOP"),
                (PadMode::Roll, "ROLL"),
                (PadMode::Repeat, "REPEAT"),
                (PadMode::Fx, "FX"),
                (PadMode::Edit, "EDIT"),
                (PadMode::Accords, "ACCORDS"),
            ] {
                if ui.add(pill(label, self.pads[d] == m, DECK[d])).clicked() {
                    self.pads[d] = m;
                }
            }
            ui.with_layout(
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| match self.pads[d] {
                    PadMode::Loop => {
                        if ui.add(pill("×2", false, DIM)).clicked() {
                            acts.op(move |c, sh| c.scale_loop(d, 2.0, sh));
                        }
                        if ui.add(pill("½", false, DIM)).clicked() {
                            acts.op(move |c, sh| c.scale_loop(d, 0.5, sh));
                        }
                        let state = if ds.view.looping {
                            format!("boucle {}", beats_txt(ds.view.loop_beats))
                        } else {
                            "pas de boucle".into()
                        };
                        ui.label(RichText::new(state).small().color(if ds.view.looping {
                            GREEN
                        } else {
                            DIM
                        }));
                    }
                    PadMode::Edit => {
                        let amounts = self.edits[d].1.clone();
                        let words: Vec<String> = amounts
                            .iter()
                            .enumerate()
                            .filter(|(_, k)| **k != 1)
                            .flat_map(|(i, k)| [format!("{}", i + 1), if *k == 0 { "0".to_string() } else { format!("x{k}") }])
                            .collect();
                        let changed = !words.is_empty();
                        if ui
                            .add_enabled(changed, pill("CRÉER", changed, GREEN))
                            .on_hover_text("Rend l'edit (en fond) en FLAC dans « Edits Platine », avec la même grille ; chargé sur ce deck s'il ne joue pas, sinon sur un deck libre")
                            .clicked()
                        {
                            acts.op(move |c, sh| c.edit_track(d, &words.iter().map(String::as_str).collect::<Vec<_>>(), sh));
                            self.edits[d].1.fill(1);
                        }
                        if ui.add(pill("COURT", false, DIM)).on_hover_text("Edit court : intro, breaks et outro ramenés à 8 mesures").clicked() {
                            acts.op(move |c, sh| c.edit_track(d, &["court"], sh));
                        }
                        if ui.add(pill("LONG", false, DIM)).on_hover_text("Edit long (extended) : intro et outro doublées, pour mixer plus longtemps").clicked() {
                            acts.op(move |c, sh| c.edit_track(d, &["long"], sh));
                        }
                        let total: u32 = secs.iter().map(|s| s.bars).sum();
                        let bars: u32 = secs.iter().zip(&amounts).map(|(s, k)| s.bars * *k as u32).sum();
                        let txt = if changed { format!("{total} → {bars} mes.") } else { format!("{total} mes.") };
                        ui.label(RichText::new(txt).small().color(if changed { GREEN } else { DIM }));
                    }
                    PadMode::Accords => {
                        use crate::clavier::Harm;
                        let cur = self.keys_harm;
                        for (h, label, tip) in [
                            (Harm::Accords, "ACCORDS", "Chaque touche du clavier MIDI joue l'accord de son degré dans la tonalité du morceau"),
                            (Harm::Gamme, "GAMME", "Une touche hors de la gamme du morceau joue la note voisine : plus de fausse note"),
                            (Harm::Libre, "LIBRE", "Chaque touche joue sa note"),
                        ] {
                            if ui.add(pill(label, cur == Some(h), VIOLET)).on_hover_text(tip).clicked() {
                                acts.op(move |c, sh| c.keys_harm(h, None, sh));
                            }
                        }
                        let txt = match ds.key {
                            Some(k) => format!("{} ({}) · clavier :", k.name(), k.camelot()),
                            None => "clavier :".into(),
                        };
                        ui.label(RichText::new(txt).small().color(DIM));
                    }
                    PadMode::Fx => {
                        let mut amt = ds.fx.2;
                        if ds.fx.0 != 0
                            && ui
                                .add(egui::Slider::new(&mut amt, 0.0..=1.0).show_value(false))
                                .changed()
                        {
                            let kind = ds.fx.0;
                            acts.op(move |c, _| c.set_fx(d, kind, None, Some(amt)));
                        }
                    }
                    _ => {}
                },
            );
        });
        let avail = ui.available_width();
        let gap = 6.0;
        let pad_w = ((avail - gap * 3.0) / 4.0).max(40.0);
        let pad_h = ((ui.available_height() - gap) / 2.0).clamp(34.0, 64.0);
        let pad = Vec2::new(pad_w, pad_h);
        for row in 0..2 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..4 {
                    let i = row * 4 + col;
                    match self.pads[d] {
                        PadMode::Hot => {
                            let (label, color, set) = match (t.meta.hot[i], ds.auto[i]) {
                                (Some(secs), _) => {
                                    (format!("{}\n{}", i + 1, clock(secs)), GREEN, true)
                                }
                                (None, Some((secs, part))) => (
                                    format!("{}  {}\n{}", i + 1, part.label(), clock(secs)),
                                    TEAL,
                                    true,
                                ),
                                _ => (format!("{}", i + 1), PAD_OFF, false),
                            };
                            let r = pad_button(ui, pad, &label, color, set);
                            if r.clicked() {
                                acts.op(move |c, sh| c.hot(d, i + 1, sh));
                            }
                            if r.secondary_clicked() {
                                acts.op(move |c, _| c.hot_delete(d, i + 1));
                            }
                            r.on_hover_text(if set {
                                "Clic : saute au cue · clic droit : l'efface"
                            } else {
                                "Clic : pose un hot cue ici"
                            });
                        }
                        PadMode::Loop => {
                            const SIZES: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
                            let b = SIZES[i];
                            let on = ds.view.looping && (ds.view.loop_beats - b).abs() < 1e-3;
                            if pad_button(
                                ui,
                                pad,
                                &beats_txt(b),
                                if on { GREEN } else { PAD_OFF },
                                on,
                            )
                            .clicked()
                            {
                                acts.op(move |c, sh| {
                                    if sh.deck(d).looping && !on {
                                        c.toggle_loop(d, b, sh); // sortie de l'ancienne boucle
                                    }
                                    c.toggle_loop(d, b, sh);
                                });
                            }
                        }
                        PadMode::Roll => {
                            const SIZES: [f32; 8] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
                            let b = SIZES[i];
                            let on = ds.view.rolling && (ds.view.loop_beats - b).abs() < 1e-3;
                            let r = pad_button(
                                ui,
                                pad,
                                &beats_txt(b),
                                if on { ORANGE } else { PAD_OFF },
                                on,
                            );
                            if r.is_pointer_button_down_on() && self.rolling.is_none() {
                                self.rolling = Some(d);
                                acts.op(move |c, sh| c.roll(d, b, sh));
                            }
                        }
                        // Repeat : 5 tailles de beat repeat (tenues), le freeze et le reverse (tenus), le stutter.
                        PadMode::Repeat => match i {
                            0..=4 => {
                                let b = [0.25f32, 0.5, 1.0, 2.0, 4.0][i];
                                let on = ds.view.rolling && (ds.view.loop_beats - b).abs() < 1e-3;
                                let r = pad_button(ui, pad, &format!("⟲ {}", beats_txt(b)), if on { VIOLET } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.rolling.is_none() {
                                    self.rolling = Some(d);
                                    acts.op(move |c, sh| c.repeat(d, b, sh));
                                }
                            }
                            5 => {
                                let on = ds.view.frozen;
                                let r = pad_button(ui, pad, "❄ FREEZE", if on { TEAL } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.freezing.is_none() {
                                    self.freezing = Some(d);
                                    acts.op(move |c, sh| c.freeze(d, Some(true), sh));
                                }
                            }
                            6 => {
                                let on = ds.view.reversed;
                                let r = pad_button(ui, pad, "◀◀ REVERSE", if on { RED } else { PAD_OFF }, on);
                                if r.is_pointer_button_down_on() && self.reversing.is_none() {
                                    self.reversing = Some(d);
                                    acts.op(move |c, sh| c.reverse(d, Some(true), sh));
                                }
                                r.on_hover_text(format!("Maintiens : le morceau est lu à l'envers ; lâche, il reprend là où il en serait (`reverse a`){}", self.key_hint(&Act::Reverse)));
                            }
                            _ => {
                                let r = pad_button(ui, pad, "STUTTER", ORANGE, false);
                                if r.clicked() || r.secondary_clicked() {
                                    let n = if r.clicked() { 4.0 } else { 8.0 };
                                    acts.op(move |c, sh| c.stutter(d, n, sh));
                                }
                                r.on_hover_text("Clic : stutter sur 4 temps · clic droit : sur 8 temps");
                            }
                        },
                        PadMode::Edit => match secs.get(i) {
                            Some(s) => {
                                use crate::structure::Part;
                                let k = self.edits[d].1[i];
                                let color = match s.part {
                                    Part::Intro | Part::Outro => TEAL,
                                    Part::Main => BLUE,
                                    Part::Break => VIOLET,
                                    Part::Drop => ORANGE,
                                };
                                let what = match k {
                                    0 => "✕ coupé".to_string(),
                                    k => format!("×{k}"),
                                };
                                let label = format!("{}  {} · {what}\nm.{}–{} ({})", i + 1, s.part.label(), s.bar + 1, s.bar + s.bars, s.bars);
                                let r = pad_button(ui, pad, &label, if k == 0 { RED } else { color }, k == 2);
                                if r.clicked() {
                                    self.edits[d].1[i] = match k {
                                        1 => 2,
                                        2 => 0,
                                        _ => 1,
                                    };
                                } else if r.secondary_clicked() {
                                    self.edits[d].1[i] = 1;
                                }
                                r.on_hover_text("Clic : ×1 → ×2 → coupée · clic droit : ×1 · puis CRÉER");
                            }
                            None => {
                                let more = if i == 7 && secs.len() > 8 { format!("+{} (`edit {}`)", secs.len() - 7, deck_letter(d).to_ascii_lowercase()) } else { String::new() };
                                pad_button(ui, pad, &more, PAD_OFF, false);
                            }
                        },
                        PadMode::Accords => match ds.key.map(|k| crate::clavier::pad_chords(&k)) {
                            Some(list) => {
                                let (roman, name, _) = &list[i];
                                let held = self.chording == Some((d, i));
                                let color = match i {
                                    0 | 7 => GREEN,
                                    3 | 4 => BLUE,
                                    _ => VIOLET,
                                };
                                let r = pad_button(ui, pad, &format!("{roman}\n{}", chord_human(name)), if held { GOLD } else { color }, held);
                                if r.is_pointer_button_down_on() && self.chording.is_none() {
                                    self.chording = Some((d, i));
                                    acts.op(move |c, sh| c.keys_chord(d, i, true, sh));
                                }
                                r.on_hover_text("Maintiens le pad : l'accord joue sur la piste du clavier (une piste `accords` est créée dans le set .dj au besoin) ; avec `clavier rec 4`, il s'écrit dans le code");
                            }
                            None => {
                                pad_button(ui, pad, if i == 0 { "tonalité\ninconnue" } else { "" }, PAD_OFF, false);
                            }
                        },
                        PadMode::Fx => {
                            let fx = ds.fx.0;
                            let (label, on, color) = match i {
                                0 => ("GATE", fx == 1, VIOLET),
                                1 => ("FLANGER", fx == 2, VIOLET),
                                2 => ("ÉCHO", ds.echo > 0.0, BLUE),
                                3 => ("ÉCHO OUT", false, BLUE),
                                4 => ("BRAKE", false, RED),
                                5 => ("SPINBACK", false, RED),
                                6 => ("FILTRE ×", ds.strip.filter != 0.0, TEAL),
                                _ => ("KILL BASSES", ds.strip.eq[0] < 0.01, RED),
                            };
                            if pad_button(ui, pad, label, if on { color } else { PAD_OFF }, on)
                                .clicked()
                            {
                                match i {
                                    0 => acts.op(move |c, _| {
                                        c.set_fx(d, if fx == 1 { 0 } else { 1 }, None, None)
                                    }),
                                    1 => acts.op(move |c, _| {
                                        c.set_fx(d, if fx == 2 { 0 } else { 2 }, None, None)
                                    }),
                                    2 => acts.op(move |c, _| c.toggle_echo(d)),
                                    3 => acts.op(move |c, sh| c.echo_out(d, sh)),
                                    4 => acts.op(move |c, sh| c.brake(d, 2.0, sh)),
                                    5 => acts.op(move |c, sh| c.spinback(d, 1.0, sh)),
                                    6 => acts.op(move |c, _| c.set_deck_filter(d, 0.0)),
                                    _ => acts.op(move |c, _| c.toggle_deck_kill(d, 0)),
                                }
                            }
                        }
                    }
                }
            });
        }
    }
}
