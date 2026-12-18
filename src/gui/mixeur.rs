//! Console de mixage : tranches, crossfader, transitions.

use super::*;

/// MIX / Alt+M : transition vers `d` depuis le deck qui joue.
pub(super) fn mix_into(c: &mut Control, d: usize, sh: &Shared) {
    match c.mix_target(sh).map(|(f, _)| f).filter(|f| *f != d) {
        Some(from) => {
            let bars = c.mix_bars;
            c.mix(from, d, bars, sh);
        }
        None => say("  MIX : lance d'abord un morceau sur un autre deck"),
    }
}

// ─── Barre du haut ──────────────────────────────────────────────────────────

impl Gui {
    pub(super) fn mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        panel_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| ui.label(RichText::new("MIXER").small().strong().color(DIM)));
            // Fenêtre minuscule (réduite, ou pas encore affichée) : jamais de taille négative.
            let strips_h = (ui.available_height() - 126.0).max(0.0);
            ui.horizontal(|ui| {
                let w = ((ui.available_width() - 40.0) / 2.0).max(0.0);
                let (l, r) = (self.left, self.right);
                ui.allocate_ui(Vec2::new(w, strips_h), |ui| {
                    self.strip(ui, l, &s.decks[l], s, acts)
                });
                // Master : filtre et vumètres.
                ui.allocate_ui(Vec2::new(28.0, strips_h), |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("MST").small().color(DIM));
                        meter_v(
                            ui,
                            self.master.0.max(self.master.1),
                            Vec2::new(10.0, (strips_h - 40.0).max(60.0)),
                        );
                    });
                });
                ui.allocate_ui(Vec2::new(w, strips_h), |ui| {
                    self.strip(ui, r, &s.decks[r], s, acts)
                });
            });
            // Crossfader.
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(deck_letter(self.left)).color(DECK[self.left]));
                let w = ui.available_width() - 22.0;
                if let Some(nv) = hfader(ui, ui.scope_id().with("xf"), s.xf, Vec2::new(w, 30.0)) {
                    acts.op(move |c, _| c.set_xf(nv, 0.0));
                }
                ui.label(RichText::new(deck_letter(self.right)).color(DECK[self.right]));
            });
            // Transitions en un geste, du morceau qui joue vers l'autre deck prêt.
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
                ui.spacing_mut().button_padding = Vec2::new(3.0, 1.0);
                let bars = self.tr_bars;
                let essai = self.rehearse_mode;
                let (rendering, heard) = s.rehearse;
                let label = match (rendering, heard) {
                    (true, _) => "🎧 ESSAI …".to_string(),
                    (_, Some(p)) => format!("🎧 ESSAI {} %", p / 10),
                    _ => "🎧 ESSAI".to_string(),
                };
                let r = ui.add(pill_sized(&label, essai || heard.is_some(), TEAL, 10.5)).on_hover_text(if heard.is_some() {
                    "Répétition dans le casque — clic : l'arrêter"
                } else if essai {
                    "Mode essai : un bouton de transition la rend depuis l'état d'ici et la joue dans le casque, la salle n'entend rien — clic : retour au mode normal"
                } else {
                    "Mode essai : répéter une transition dans le casque avant de la lancer pour de vrai (rendue en quelques secondes ; sans casque, écrite en WAV)"
                });
                if r.clicked() {
                    if heard.is_some() {
                        acts.op(|c, _| c.rehearse_stop());
                    } else {
                        self.rehearse_mode = !essai;
                    }
                }
                let tips = [
                    ("AUTO", "auto", "Platine choisit la transition qui va le mieux aux deux morceaux (tempo, tonalité, énergie, structure)"),
                    ("FONDU", "fondu", "Fondu au crossfader, basses échangées à mi-chemin"),
                    ("BASSES", "basses", "Le suivant entre plein sans basses, les basses passent d'un coup sur le « 1 » de la mi-temps"),
                    ("FILTRE", "filtre", "Le sortant monte en passe-haut pendant le fondu"),
                    ("ÉCHO", "echo", "Écho sur le dernier temps, le suivant tombe sur le « 1 »"),
                    ("BOUCLE", "boucle", "Le sortant se fige en boucle qui raccourcit (1 → ½ → ¼ mesure) et s'efface"),
                    ("ROLL", "roll", "Roll qui s'accélère sur une mesure, puis le suivant claque sur le « 1 »"),
                    ("DROP", "drop", "Une mesure de montée, puis le suivant entre directement dans son drop"),
                    ("HACHE", "hachage", "Gate en croches de plus en plus marqué sur le sortant pendant que le suivant monte"),
                    ("JET", "jet", "Le flanger du master balaie le sortant, puis le suivant"),
                    ("REVERB", "reverb", "La reverb du master monte, le suivant entre quand elle se coupe"),
                    ("PONT", "pont", "Tempos différents : le tempo glisse vers celui du suivant pendant le fondu (keylock)"),
                    ("STEMS", "stems", "Couche par couche : le suivant entre par sa batterie, puis prend la basse, la mélodie et la voix (il faut ses stems)"),
                    ("FREIN", "frein", "Une mesure de freinage de platine, puis le suivant"),
                    ("SPIN", "spinback", "Spinback, puis le suivant sur la mesure d'après"),
                    ("COUPE", "coupure", "Coupure nette sur la prochaine mesure"),
                ];
                for (label, kind, tip) in tips {
                    let long = matches!(kind, "fondu" | "basses" | "filtre" | "boucle" | "hachage" | "jet" | "reverb" | "pont" | "stems");
                    let tip = if long { format!("{tip} — sur {bars} mesures") } else { tip.to_string() };
                    let tip = if essai { format!("Essai dans le casque — {tip}") } else { tip };
                    if ui.add(pill_sized(label, false, if essai { TEAL } else if kind == "auto" { GREEN } else if long { ORANGE } else { VIOLET }, 10.5)).on_hover_text(tip).clicked() {
                        acts.op(move |c, sh| {
                            if essai {
                                c.rehearse(kind, (None, None), long.then_some(bars), sh);
                            } else {
                                c.transition(kind, (None, None), long.then_some(bars), sh);
                            }
                        });
                    }
                }
                let r = ui
                    .add(pill_sized(&format!("{bars} m"), false, DIM, 10.5))
                    .on_hover_text("Longueur des transitions longues (orange) — clic : suivante, clic droit : précédente");
                const LENS: [f32; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
                let i = LENS.iter().position(|l| *l == bars).unwrap_or(2);
                if r.clicked() {
                    self.tr_bars = LENS[(i + 1) % LENS.len()];
                } else if r.secondary_clicked() {
                    self.tr_bars = LENS[(i + LENS.len() - 1) % LENS.len()];
                }
                let on = s.mashup.is_some();
                let r = ui.add(pill_sized("◆ MASHUP", on, GOLD, 10.5)).on_hover_text(if on {
                    "Mashup en cours — clic : chaque morceau retrouve toutes ses couches".to_string()
                } else {
                    "La voix d'un morceau sur l'instru de l'autre : tempo, tonalité et phrase calés (stems calculés au besoin) — clic droit : idées dans la bibliothèque".to_string()
                });
                if r.clicked() {
                    acts.op(move |c, sh| if on { c.mashup_off() } else { c.mashup(None, None, sh) });
                } else if r.secondary_clicked() {
                    acts.op(|c, sh| c.mashup_ideas(None, sh));
                }
                let pb = (bars as u32).clamp(4, 32);
                if ui
                    .add(pill_sized("⌬ PONT CODÉ", false, TEAL, 10.5))
                    .on_hover_text(format!(
                        "Un set .dj écrit pour l'occasion fait le pont sur {pb} mesures : il rejoue la batterie, la basse et les accords du morceau qui part, puis ceux du suivant qui entre dessous (accord pivot si les tonalités se heurtent ; stems calculés au besoin)"
                    ))
                    .clicked()
                {
                    acts.op(move |c, sh| c.bridge(None, None, pb, sh));
                }
                let mb = (bars as u32).clamp(2, 8);
                let r = ui.add(pill_sized("▲ MONTÉE", s.montee, RED, 10.5)).on_hover_text(if s.montee {
                    "Montée en cours — clic : l'annuler".to_string()
                } else {
                    format!("Une montée codée de {mb} mesures (caisse claire qui se resserre, riser, un temps de silence) qui finit pile sur le prochain drop du morceau qui s'entend ; le morceau monte au passe-haut et revient au drop")
                });
                if r.clicked() {
                    let on = s.montee;
                    acts.op(move |c, sh| {
                        if on {
                            c.montee_stop(sh);
                        } else {
                            c.montee(None, mb, sh);
                        }
                    });
                }
                if s.mixing && ui.add(pill("✕ ANNULER", true, RED)).on_hover_text("Arrête la transition en cours").clicked() {
                    acts.op(|c, _| c.mix_cancel());
                }
            });
            if let Some((text, score)) = &s.coach {
                let col = if *score >= 8.0 { GREEN } else if *score >= 5.0 { GOLD } else { RED };
                let first = text.lines().next().unwrap_or("");
                let tips: Vec<&str> = text.lines().skip(1).map(|l| l.trim_start().trim_start_matches("→ ")).collect();
                let r = ui.label(RichText::new(format!("◆ {first}")).small().color(col));
                if !tips.is_empty() {
                    r.on_hover_text(tips.join("\n"));
                    ui.label(RichText::new(format!("→ {}", tips[0])).small().color(DIM));
                }
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("filtre master").small().color(DIM));
                if let Some(nv) = knob(
                    ui,
                    ui.scope_id().with("mfilter"),
                    s.filter,
                    -1.0,
                    1.0,
                    0.0,
                    TEAL,
                    26.0,
                ) {
                    acts.op(move |c, _| c.set_filter(nv));
                }
            });
        });
    }

    pub(super) fn strip(&mut self, ui: &mut Ui, d: usize, ds: &DeckSnap, s: &Snap, acts: &mut Acts) {
        // Colonne de boutons (gain, EQ, filtre) et, à côté, le fader de volume sur toute la hauteur.
        let full_h = ui.available_height();
        ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(deck_letter(d)).size(16.0).strong().color(DECK[d]));
            if s.has_cue {
                let letter = deck_letter(d).to_ascii_lowercase().to_string();
                if ui.add(pill("🎧", ds.cue_on, ORANGE)).on_hover_text("Pré-écoute au casque").clicked() {
                    acts.op(move |c, _| c.cue(&letter));
                }
            }
        });
        let k = ((full_h - 30.0) / 5.0 - 8.0).clamp(20.0, 32.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let row = |ui: &mut Ui, name: &str, red: bool, hover: &str| {
                    ui.add(egui::Label::new(RichText::new(name).small().color(if red { RED } else { DIM })).sense(Sense::click())).on_hover_text(hover)
                };
                ui.horizontal(|ui| {
                    if let Some(nv) = knob(ui, ui.scope_id().with(("gain", d)), ds.trim, -12.0, 12.0, 0.0, TEXT, k) {
                        acts.op(move |c, _| c.set_trim(d, nv));
                    }
                    row(ui, "GAIN", false, "Niveau d'entrée (±12 dB) · double-clic : 0");
                });
                for (band, name) in [(2usize, "HIGH"), (1, "MID"), (0, "LOW")] {
                    let g = ds.strip.eq[band];
                    let killed = g < 0.01;
                    ui.horizontal(|ui| {
                        if let Some(nv) = knob(ui, ui.scope_id().with(("eq", d, band)), g, 0.0, 1.5, 1.0, if killed { RED } else { DECK[d] }, k) {
                            acts.op(move |c, _| c.set_deck_eq(d, band, nv));
                        }
                        if row(ui, name, killed, "Clic : coupe / rétablit la bande (kill) · double-clic sur le bouton : neutre").clicked() {
                            acts.op(move |c, _| c.toggle_deck_kill(d, band));
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if let Some(nv) = knob(ui, ui.scope_id().with(("filtre", d)), ds.strip.filter, -1.0, 1.0, 0.0, TEAL, k) {
                        acts.op(move |c, _| c.set_deck_filter(d, nv));
                    }
                    row(ui, "FILTRE", false, "À gauche passe-bas, à droite passe-haut · double-clic : neutre");
                });
            });
            let h = (full_h - 30.0).max(60.0);
            meter_v(ui, self.meters[d], Vec2::new(8.0, h));
            if let Some(nv) = vfader(ui, ui.scope_id().with(("vol", d)), ds.strip.vol, Vec2::new(26.0, h), DECK[d], false) {
                acts.op(move |c, _| c.set_vol(d, nv));
            }
        });
        });
    }

    // ─── Bibliothèque ───────────────────────────────────────────────────────
}
