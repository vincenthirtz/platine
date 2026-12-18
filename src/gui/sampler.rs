//! Onglets SAMPLER et EFFETS.

use super::*;

impl Gui {
    pub(super) fn sampler_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            ui.label(RichText::new("volume").color(DIM));
            let mut vol = s.pad_vol;
            if ui.add(egui::Slider::new(&mut vol, 0.0..=2.0).show_value(false)).changed() {
                acts.op(move |c, _| c.set_pad_vol(vol));
            }
            ui.add_space(12.0);
            ui.label(RichText::new("enregistrer").color(DIM));
            for bars in [1.0, 2.0, 4.0, 8.0] {
                if ui.add(pill(&format!("{bars} mes."), self.sample_bars == bars, RED)).on_hover_text("Longueur enregistrée par « ● Enregistrer » (clic droit sur un pad)").clicked() {
                    self.sample_bars = bars;
                }
            }
        });
        let gap = 8.0;
        let h = (ui.available_height() - 24.0).max(40.0);
        let w = ((ui.available_width() - gap * 7.0) / 8.0).max(60.0);
        let selected = self.selected.clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for i in 0..crate::pads::PADS {
                let n = i + 1;
                let on = s.pads_on & (1 << i) != 0;
                let recording = self.sampling.is_some_and(|(p, _)| p == i);
                let (label, color) = match (&s.pads[i], recording) {
                    (_, true) => (format!("{n}\n● REC"), RED),
                    (Some((name, looped)), _) => (format!("{n}{}\n{name}", if *looped { "  ⟲" } else { "" }), if *looped { TEAL } else { ORANGE }),
                    (None, _) => (format!("{n}\nvide"), PAD_OFF),
                };
                let r = pad_button(ui, Vec2::new(w, h), &label, if on || recording { color } else { color.gamma_multiply(0.45) }, on || recording);
                if r.clicked() {
                    acts.op(move |c, _| c.pad(n));
                }
                // Un morceau lâché sur un pad : le son du pad.
                if let Some(path) = r.dnd_release_payload::<PathBuf>() {
                    let path = (*path).clone();
                    acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::File(path))));
                }
                let bars = self.sample_bars;
                let bpm = s.bpm;
                let mut sample = false;
                r.context_menu(|ui| {
                    if ui.button(format!("● Enregistrer {bars} mesure(s) du master ici")).clicked() {
                        sample = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Corne de brume").clicked() {
                        acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Airhorn)));
                        ui.close();
                    }
                    if ui.button("Sirène").clicked() {
                        acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Siren)));
                        ui.close();
                    }
                    if let Some(path) = &selected {
                        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        let p = path.clone();
                        if ui.button(format!("« {name} » (coup unique)")).clicked() {
                            acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::File(p))));
                            ui.close();
                        }
                        let p = path.clone();
                        if ui.button(format!("« {name} » en boucle de 4 mesures")).clicked() {
                            acts.op(move |c, _| c.set_pad(n, Some(crate::pads::Source::Loop { path: p, bars: 4 })));
                            ui.close();
                        }
                    }
                    if s.pads[i].is_some() && ui.button("Vider").clicked() {
                        acts.op(move |c, _| c.set_pad(n, None));
                        ui.close();
                    }
                });
                if sample {
                    self.start_sample(n, bars, bpm, acts);
                }
                r.on_hover_text("Clic : joue (une boucle : lance / arrête) · clic droit : choisir le son ou enregistrer · glisse un morceau dessus");
            }
        });
        ui.label(RichText::new("Les boucles (⟲) jouent calées sur le tempo ; « Enregistrer » capte ce qui sort, à partir de la mesure suivante. Ctrl+F1…F8 : jouer · Ctrl+Maj+F1…F8 : enregistrer 4 mesures.").small().color(DIM));
    }

    /// Rack d'effets du master : un bloc par effet (marche, dosage, temps), calés sur le tempo.
    pub(super) fn fx_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui.add_enabled(s.mfx.iter().any(|u| u.0), egui::Button::new("Tout couper")).clicked() {
                acts.cmd("effet off");
            }
            ui.label(RichText::new("sur le master, après le filtre · Ctrl+1…5 · double-clic sur un bouton : 50 %").small().color(DIM));
        });
        // Temps proposés : retards pour l'écho, périodes de balayage pour les autres.
        const TIMES: [&[f32]; 5] = [&[0.25, 0.5, 0.75, 1.0, 2.0], &[], &[2.0, 4.0, 8.0, 16.0, 32.0], &[2.0, 4.0, 8.0, 16.0, 32.0], &[1.0, 2.0, 4.0, 8.0, 16.0]];
        const HINT: [&str; 5] = [
            "répétitions calées sur le tempo ; la traîne continue quand on coupe",
            "salle : la traîne continue quand on coupe",
            "balayage de phase sur la période",
            "le « jet » qui balaie sur la période",
            "passe-bas qui s'ouvre et se ferme sur la période",
        ];
        // Instantanés de la console et macros.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("INSTANTANÉS").small().strong().color(DIM));
            let shift = ui.input(|i| i.modifiers.shift);
            for (i, st) in s.snaps.iter().enumerate() {
                let (n, st) = (i + 1, *st);
                let r = ui
                    .add(pill(&format!(" {n} "), st == 2, if st == 0 { DIM } else { GOLD }))
                    .on_hover_text(if st == 0 { "Vide — clic : garde la console actuelle ici (volumes, EQ, filtres, crossfader, effets)" } else { "Clic : rappelle · Maj+clic : en 4 mesures · clic droit : garde la console actuelle ici" });
                if r.clicked() && st != 0 {
                    acts.op(move |c, sh| {
                        c.snap_recall(n, if shift { 4.0 } else { 0.0 }, sh);
                    });
                } else if r.clicked() || r.secondary_clicked() {
                    acts.op(move |c, _| c.snap_save(n));
                }
            }
            // Rappel en fondu : où il en est, et de quoi l'arrêter seul (les curseurs le suivent).
            if let Some((n, t)) = s.snap_fade {
                ui.label(RichText::new(format!("▸ {n} · {:.0} %", t * 100.0)).small().strong().color(GOLD));
                if ui.add(pill("STOP", false, RED)).on_hover_text("Le fondu s'arrête où il en est : la console y reste (`rappel stop`)").clicked() {
                    acts.cmd("rappel stop");
                }
                if ui.add(pill("ANNULER", false, DIM)).on_hover_text("Retour d'un coup à la console d'avant le rappel (`rappel annule`)").clicked() {
                    acts.cmd("rappel annule");
                }
            }
            ui.separator();
            ui.label(RichText::new("MACROS").small().strong().color(DIM));
            if s.macros.is_empty() {
                ui.label(RichText::new("un geste, plusieurs réglages — dans la console : macro montee filtre a 0..0.8, echo a 0..0.5").small().color(DIM));
            }
            for (name, value, text) in &s.macros {
                let mut v = *value;
                ui.label(RichText::new(name).small().strong().color(TEAL));
                if ui.add(egui::Slider::new(&mut v, 0.0..=1.0).show_value(false)).on_hover_text(text).changed() {
                    let name = name.clone();
                    acts.op(move |c, _| {
                        c.macro_set(&name, v);
                    });
                }
            }
        });
        let gap = 8.0;
        let w = ((ui.available_width() - gap * 4.0) / 5.0).max(120.0);
        let h = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (slot, (name, _)) in crate::engine::MFX.iter().enumerate() {
                let (on, amt, beats) = s.mfx[slot];
                let frame = egui::Frame::new()
                    .fill(if on { TEAL.gamma_multiply(0.12) } else { PANEL })
                    .stroke(Stroke::new(1.0, if on { TEAL } else { PANEL2 }))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(8));
                ui.allocate_ui(Vec2::new(w, h), |ui| {
                    frame.show(ui, |ui| {
                        ui.set_width(w - 18.0);
                        ui.horizontal(|ui| {
                            if ui.add(pill(&format!("{} {}", slot + 1, name.to_uppercase()), on, TEAL)).on_hover_text(HINT[slot]).clicked() {
                                acts.op(move |c, _| c.set_mfx(slot, Some(!on), None, None, true));
                            }
                            if let Some(v) = knob(ui, ui.scope_id().with(("mfx", slot)), amt, 0.0, 1.0, 0.5, TEAL, 30.0) {
                                acts.op(move |c, _| c.set_mfx(slot, None, Some(v), None, false));
                            }
                            ui.label(RichText::new(format!("{:.0} %", amt * 100.0)).small().color(DIM));
                        });
                        ui.horizontal_wrapped(|ui| {
                            for &b in TIMES[slot] {
                                let label = crate::live::fx_time(b).replace(" temps", "");
                                if ui.add(pill(&label, (beats - b).abs() < 1e-3, TEAL)).on_hover_text(crate::live::fx_time(b)).clicked() {
                                    acts.op(move |c, _| c.set_mfx(slot, None, None, Some(b), true));
                                }
                            }
                        });
                    });
                });
            }
        });
    }

    /// Sampler : enregistre `bars` mesures du master dans le pad `n` (1 … 8) ; le pad clignote jusqu'à la fin.
    pub(super) fn start_sample(&mut self, n: usize, bars: f32, bpm: f32, acts: &mut Acts) {
        let bar = 240.0 / bpm.max(20.0) as f64;
        self.sampling = Some((n - 1, Instant::now() + Duration::from_secs_f64(bar * (bars as f64 + 1.0) + 0.5)));
        acts.op(move |c, sh| c.sample(n, bars, sh));
    }
}
