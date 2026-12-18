//! Bandeau d'erreur, fenêtres DIAGNOSTIC et RÉGLAGES.

use super::*;

impl Gui {
    /// Bandeau d'erreurs : les lignes « ✗ » du journal, quelques secondes sous la barre du haut.
    /// Un clic sur × le ferme ; la souris dessus le retient ; « copier » met son texte dans le presse-papiers.
    pub(super) fn alerts_banner(&mut self, ctx: &egui::Context) {
        if self.alerts.is_empty() {
            return;
        }
        let now = Instant::now();
        let (mut close, mut hold, mut copy) = (None, None, None);
        egui::Area::new(egui::Id::unique("bandeau d'erreurs")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_TOP, [0.0, 76.0]).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                for (i, a) in self.alerts.iter().enumerate() {
                    let r = ui
                        .scope(|ui| {
                            ui.set_opacity(a.opacity(now));
                            egui::Frame::new()
                                .fill(Color32::from_rgb(64, 20, 24))
                                .stroke(Stroke::new(1.5, RED))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(14, 8))
                                .show(ui, |ui| {
                                    ui.set_max_width(760.0);
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("✗").size(16.0).strong().color(RED));
                                        ui.add(egui::Label::new(RichText::new(&a.text).size(14.0).color(TEXT)).wrap());
                                        if a.count > 1 {
                                            ui.label(RichText::new(format!("×{}", a.count)).small().color(ORANGE)).on_hover_text("La même erreur, revenue plusieurs fois");
                                        }
                                        let done = self.just_copied(&a.text);
                                        if ui.small_button(if done { "✓ copié" } else { "copier" }).on_hover_text("Copie le texte de l'erreur, pour le coller ailleurs").clicked() {
                                            copy = Some(a.text.clone());
                                        }
                                        if ui.small_button("×").on_hover_text("Fermer (l'erreur reste dans le journal)").clicked() {
                                            close = Some(i);
                                        }
                                    });
                                });
                        })
                        .response;
                    if r.contains_pointer() {
                        hold = Some(i);
                    }
                }
                if self.alerts.more() > 0 {
                    ui.label(RichText::new(format!("+ {} autre(s) erreur(s) dans le journal", self.alerts.more())).small().color(RED));
                }
            });
        });
        if let Some(i) = hold {
            self.alerts.hold(i, now);
        }
        if let Some(text) = copy {
            self.copy(ctx, text.clone(), &text);
        }
        if let Some(i) = close {
            self.alerts.close(i);
        }
    }

    pub(super) fn diag_window(&mut self, ctx: &egui::Context, s: &Snap) {
        let v = &s.diag;
        let mut open = self.diag_open;
        egui::Window::new("Diagnostic audio")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(240.0, 220.0))
            .show(ctx, |ui| {
                section(ui, "Chaîne audio");
                egui::Grid::new("diag_chaine").spacing([18.0, 3.0]).show(ui, |ui| {
                    let row = |ui: &mut Ui, k: &str, val: String| {
                        ui.label(RichText::new(k).color(DIM));
                        ui.label(RichText::new(val).monospace());
                        ui.end_row();
                    };
                    row(ui, "Sortie", if v.out.is_empty() { "?".into() } else { v.out.clone() });
                    row(ui, "Casque", v.cue.clone().unwrap_or_else(|| "aucun".into()));
                    row(ui, "Entrée", v.input_deck.map_or("aucune".into(), |d| format!("sur le deck {}", deck_letter(d))));
                    row(ui, "Fréquence", format!("{} Hz", v.sr));
                    row(ui, "Tampon", format!("{} échantillons · {:.1} ms", v.block, v.buffer_ms()));
                    row(ui, "Latence", v.latency_text());
                    if let Some(t) = v.input_text() {
                        row(ui, "Latence d'entrée", t);
                    }
                    row(
                        ui,
                        "Synchro",
                        match (v.link, v.external) {
                            (_, true) => "horloge MIDI externe".into(),
                            (Some(n), _) => format!("Ableton Link · {n} autre(s)"),
                            _ => "interne".into(),
                        },
                    );
                    row(ui, "Transport", if v.running { "en marche".into() } else { "arrêté".into() });
                });
                ui.label(RichText::new("La latence est celle que la carte son annonce (tampon en attente + délai du périphérique) ; ce qui vient après elle reste invisible.").small().color(DIM));
                section(ui, "Charge");
                let (last, peak) = self.cpu_show;
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(peak.min(1.0)).desired_width(220.0).text(format!("{:.0} % (crête), {:.0} % maintenant", peak * 100.0, last * 100.0)));
                });
                ui.label(format!("{} voix · limiteur {}", v.voices, if self.limiter > 0.5 { format!("-{:.1} dB", self.limiter) } else { "au repos".into() }));
                section(ui, "Incidents");
                egui::Grid::new("diag_incidents").striped(true).spacing([18.0, 3.0]).show(ui, |ui| {
                    ui.label(RichText::new("").small());
                    ui.label(RichText::new("depuis le lancement").small().color(DIM));
                    ui.label(RichText::new("depuis la remise à zéro").small().color(DIM));
                    ui.end_row();
                    for (d, n) in crate::engine::Diag::ALL.iter().zip(v.counts) {
                        let new = n.saturating_sub(self.diag_base[*d as usize]);
                        ui.label(d.label());
                        ui.label(RichText::new(n.to_string()).monospace().color(if n > 0 { ORANGE } else { DIM }));
                        ui.label(RichText::new(new.to_string()).monospace().color(if new > 0 { RED } else { DIM }));
                        ui.end_row();
                    }
                });
                if let Some(a) = v.advice(&self.diag_base) {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("→ {a}")).color(ORANGE));
                } else if v.counts.iter().zip(self.diag_base).all(|(n, b)| *n <= b) {
                    ui.add_space(4.0);
                    ui.label(RichText::new("Aucun incident depuis la remise à zéro ✓").color(GREEN));
                }
                ui.add_space(4.0);
                if ui.button("Remettre à zéro").on_hover_text("Compter les incidents à partir de maintenant (les totaux restent)").clicked() {
                    self.diag_base = v.counts;
                    self.cpu_show.1 = 0.0;
                }
            });
        self.diag_open = open;
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let set = &s.set;
        let mut open = self.settings;
        egui::Window::new("Réglages")
            .open(&mut open)
            .collapsible(false)
            .default_width(520.0)
            .default_pos(ctx.content_rect().center() - Vec2::new(260.0, 300.0))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(ctx.content_rect().height() - 160.0).show(ui, |ui| {
                    section(ui, "Musique");
                    let shown = set.music.as_ref().map(|p| p.display().to_string().trim_start_matches(r"\\?\").to_string());
                    ui.label(RichText::new(shown.unwrap_or_else(|| "aucun dossier choisi".into())).monospace());
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.music_edit).hint_text("D:\\mix").desired_width(300.0));
                        if ui.add_enabled(!self.music_edit.trim().is_empty(), egui::Button::new("Changer de dossier")).clicked() {
                            acts.cmd(format!("music {}", self.music_edit.trim()));
                            self.music_edit.clear();
                        }
                    });
                    ui.label(RichText::new("Gardé pour les prochaines fois ; la bibliothèque est relue aussitôt.").small().color(DIM));

                    section(ui, "Sortie audio");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("salle : {}", set.out_name)).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("⟳ actualiser").on_hover_text("Relire la liste (après avoir branché une carte son)").clicked() {
                                self.devices = None;
                            }
                        });
                    });
                    ui.label(format!("casque : {}", set.cue_name.as_deref().unwrap_or("aucun")));
                    let devices = self.devices.get_or_insert_with(crate::live::output_names);
                    egui::Grid::new("sorties").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
                        for (name, default) in devices.iter() {
                            let main = *name == set.out_name;
                            let cue = set.cue_name.as_deref() == Some(name.as_str());
                            let shown = if *default { format!("{name}  (par défaut)") } else { name.clone() };
                            ui.label(RichText::new(shown).monospace());
                            if ui.add(pill("salle", main, ORANGE)).on_hover_text("Envoyer le master ici").clicked() && !main {
                                acts.cmd(format!("sortie {name}"));
                            }
                            if ui.add(pill("casque", cue, TEAL)).on_hover_text("Pré-écoute ici").clicked() && !cue {
                                acts.cmd(format!("casque {name}"));
                            }
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(set.cue_name.is_some(), egui::Button::new("Pas de casque")).clicked() {
                            acts.cmd("casque off");
                        }
                        if ui.button("Sortie par défaut de Windows").clicked() {
                            acts.cmd("sortie défaut");
                        }
                    });
                    ui.label(RichText::new("Change à chaud (la musique continue) et c'est retenu pour les prochains lancements.").small().color(DIM));

                    section(ui, "Casque (pré-écoute)");
                    match &set.cue_name {
                        Some(name) => {
                            ui.label(format!("sortie casque : {name}"));
                            let mut mix = set.cue_mix;
                            if ui.add(egui::Slider::new(&mut mix, 0.0..=1.0).text("dosage (0 : pré-écoute, 1 : master)")).changed() {
                                acts.op(move |c, _| c.set_cue_mix(Some(mix), false, true));
                            }
                            let mut vol = set.cue_vol;
                            if ui.add(egui::Slider::new(&mut vol, 0.0..=1.5).text("volume du casque")).changed() {
                                acts.op(move |c, _| c.set_cue_vol(vol, true));
                            }
                            let mut split = set.cue_split;
                            if ui.checkbox(&mut split, "split : pré-écoute à gauche, master à droite").changed() {
                                acts.op(move |c, _| c.set_cue_mix(None, split, true));
                            }
                        }
                        None => {
                            ui.label(RichText::new("Pas de casque : choisis-en un ci-dessus (bouton « casque »).").color(DIM));
                        }
                    }

                    section(ui, "Mix");
                    let mut v = set.autogain;
                    if ui.checkbox(&mut v, "gain automatique : tous les morceaux au même niveau").changed() {
                        acts.cmd(format!("autogain {}", on_off(v)));
                    }
                    let mut v = set.autocue;
                    if ui.checkbox(&mut v, "cues automatiques au chargement (un par section)").changed() {
                        acts.cmd(format!("autocue {}", on_off(v)));
                    }
                    let mut v = set.quantize;
                    if ui.checkbox(&mut v, "quantize : cues posés sur le temps le plus proche").changed() {
                        acts.cmd(format!("quantize {}", on_off(v)));
                    }
                    let mut v = set.automix;
                    if ui.checkbox(&mut v, "automix : enchaîne seul (suggestions) pendant une pause").changed() {
                        acts.cmd(format!("automix {}", on_off(v)));
                    }
                    ui.horizontal(|ui| {
                        ui.label("transition MIX :");
                        for bars in [4.0, 8.0, 16.0, 32.0] {
                            if ui.add(pill(&format!("{bars} mes."), set.mix_bars == bars, ORANGE)).clicked() {
                                acts.cmd(format!("mixbars {bars}"));
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("saut (◀◀ ▶▶) :").on_hover_text(format!("Saut en arrière{} · en avant{}", self.key_hint(&Act::JumpBack), self.key_hint(&Act::JumpFwd)));
                        for beats in [4.0, 8.0, 16.0, 32.0, 64.0] {
                            if ui.add(pill(&format!("{beats} t"), set.jump_size == beats, BLUE)).clicked() {
                                acts.cmd(format!("jumpsize {beats}"));
                            }
                        }
                    });

                    section(ui, "Bibliothèque");
                    ui.checkbox(&mut self.lib_tags, "afficher « artiste — titre » d'après les tags des fichiers (sinon le nom du fichier)");
                    ui.label(RichText::new("Les tags (ID3, Vorbis, MP4) sont lus une fois, en arrière-plan ; la recherche trouve aussi l'artiste, l'album et le genre.").small().color(DIM));

                    section(ui, "Formes d'onde");
                    ui.checkbox(&mut self.bands3, "trois couches : basses (rouge), médiums (ambre), aigus (bleu)");
                    ui.label(RichText::new("Molette sur une forme d'onde : zoom (les deux decks gardent la même échelle, les grilles s'alignent).").small().color(DIM));

                    section(ui, "Contrôleur et partage");
                    ui.label(match (&set.map, &set.profile) {
                        (_, Some(n)) => format!("affectations : profil « {n} »"),
                        (Some(p), None) => format!("affectations : {}", p.display()),
                        (None, None) => "pas de fichier d'affectations (controleur.map)".into(),
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("profils :").color(DIM));
                        for n in &set.profiles {
                            if ui.add(pill(n, set.profile.as_ref() == Some(n), TEAL)).on_hover_text(format!("Met ce profil en service (`controleur {n}`) ; `controleur exporte {n} dossier` le sort en fichier à donner")).clicked() {
                                acts.cmd(format!("controleur {n}"));
                            }
                        }
                        if set.profiles.is_empty() {
                            ui.label(RichText::new("aucun — `controleur garde nom` dans la console garde les affectations en vigueur").small().color(DIM));
                        } else {
                            ui.label(RichText::new("· `controleur garde nom` en ajoute un, `controleur importe fichier` en reçoit un").small().color(DIM));
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apprendre mon contrôleur").on_hover_text("Bouton par bouton, suivi dans le journal (learn)").clicked() {
                            acts.cmd("learn");
                        }
                        if ui.button("Moniteur MIDI").clicked() {
                            acts.cmd("midi monitor");
                        }
                    });
                    let mut v = s.link.is_some();
                    if ui.checkbox(&mut v, "Ableton Link (Rekordbox, Traktor, Serato, Ableton… sur le même réseau)").changed() {
                        acts.cmd(if v { "link" } else { "link off" });
                    }
                    let mut v = set.now;
                    if ui.checkbox(&mut v, "page « en ce moment » pour OBS ou un écran (sur ce PC)").changed() {
                        acts.cmd(if v { "now on" } else { "now off" });
                    }
                });
            });
        self.settings = open;
    }
}
