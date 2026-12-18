//! Onglets SPOTIFY, ACHATS et DEMANDES.

use super::*;

impl Gui {
    pub(super) fn spotify_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let (busy, fetched) = {
            let p = self.spot.lock().unwrap();
            (p.busy, p.lists.is_some())
        };
        // Premier passage sur l'onglet : on lit les playlists.
        if s.spotify && !busy && !fetched {
            self.fetch_playlists();
        }
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if s.spotify {
                if ui.add_enabled(!busy, egui::Button::new(if busy { "lecture…" } else { "↻ Mes playlists" })).clicked() {
                    self.fetch_playlists();
                }
                if ui.button("♥ Titres likés → liste").on_hover_text("Tes titres likés deviennent la liste « Titres likés », associée à tes fichiers").clicked() {
                    acts.cmd("spotify import likes");
                }
                if ui.button("⟲ Synchroniser").on_hover_text("Réimporte les playlists modifiées sur Spotify, et cherche à nouveau les manquants").clicked() {
                    acts.cmd("spotify sync");
                }
                if ui.button("Exporter la soirée").on_hover_text("Les morceaux joués ce soir → une playlist Spotify privée").clicked() {
                    acts.cmd("spotify export");
                }
            }
        });
        if !s.spotify {
            self.spotify_login(ui);
            return;
        }
        // Jamais plus que la place restante : sinon le panneau grandit à chaque image.
        let h = ui.available_height().max(0.0);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 300.0).max(300.0);
            ui.allocate_ui_with_layout(Vec2::new(w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                let lists = self.spot.lock().unwrap().lists.clone();
                match lists {
                    None => {
                        ui.label(RichText::new("lecture de tes playlists…").color(DIM));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(format!("✗ {e}")).color(RED));
                    }
                    Some(Ok(pls)) => {
                        egui::ScrollArea::vertical().id_salt("playlists").auto_shrink([false; 2]).show(ui, |ui| {
                            for (i, (name, count)) in pls.iter().enumerate() {
                                let crate_name = crate::spotify::safe_name(name);
                                let imported = s.crates.contains(&crate_name);
                                ui.horizontal(|ui| {
                                    cell(ui, 34.0, 20.0, true, RichText::new(format!("{}.", i + 1)).monospace().color(DIM));
                                    cell(ui, (w - 290.0).max(120.0), 20.0, false, RichText::new(name).color(if imported { GREEN } else { TEXT }));
                                    cell(ui, 90.0, 20.0, true, RichText::new(format!("{count} morceaux")).small().color(DIM));
                                    let label = if imported { "Réimporter" } else { "Importer" };
                                    if ui.small_button(label).on_hover_text("En faire une liste Platine, associée à tes fichiers (les manquants sont notés à côté)").clicked() {
                                        acts.cmd(format!("spotify import {}", i + 1));
                                    }
                                    if imported && ui.small_button("Voir").clicked() {
                                        self.query = format!("@{crate_name}");
                                        self.tab = Tab::Tracks;
                                    }
                                });
                            }
                        });
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("PLAYLIST DE LA SOIRÉE").small().strong().color(GREEN));
                match &s.live {
                    Some(l) if l.error.is_none() => {
                        if l.url.is_empty() {
                            ui.label("création en cours…");
                        } else {
                            ui.label(format!("{} · {} morceau(x) ajouté(s)", if l.public { "publique" } else { "privée" }, l.added));
                            ui.hyperlink_to("ouvrir sur Spotify", &l.url);
                            if !l.missing.is_empty() {
                                ui.label(RichText::new(format!("introuvables : {}", l.missing.len())).small().color(ORANGE)).on_hover_text(l.missing.join("\n"));
                            }
                            if l.public {
                                qr_code(ui, &l.url, (h - 90.0).clamp(60.0, 150.0));
                            }
                        }
                        if ui.small_button("Arrêter").clicked() {
                            acts.cmd("spotify live off");
                        }
                    }
                    other => {
                        if let Some(Some(e)) = other.as_ref().map(|l| l.error.as_ref()) {
                            ui.label(RichText::new(format!("✗ {e}")).color(RED));
                        }
                        ui.label(RichText::new("Remplie à chaque morceau joué (après 30 s dans la salle).").small().color(DIM));
                        if ui.button("Lancer (publique, QR code)").on_hover_text("Visible sur ton profil : le public peut la suivre").clicked() {
                            acts.cmd("spotify live");
                        }
                        if ui.button("Lancer (privée)").clicked() {
                            acts.cmd("spotify live prive");
                        }
                    }
                }
            });
        });
    }

    /// Liste d'achats : les morceaux de tes playlists Spotify absents de ta bibliothèque, à chercher
    /// sur Bandcamp ou Beatport ; à droite, l'import automatique de ce que tu télécharges.
    pub(super) fn achats_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            if ui.button("Ouvrir la page").on_hover_text("liste-achats.html dans ton dossier de musique : tous les liens, dans le navigateur").clicked() {
                acts.cmd("achats page");
            }
            if ui.button("⟲ Mettre à jour").on_hover_text("Sort de la liste ce qui est arrivé dans ta bibliothèque (et relit tes playlists Spotify)").clicked() {
                acts.cmd("achats maj");
            }
        });
        let h = ui.available_height().max(0.0);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - 300.0).max(300.0);
            ui.allocate_ui_with_layout(Vec2::new(w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                if s.achats.is_empty() {
                    ui.add_space(6.0);
                    ui.label("Rien à acheter pour l'instant.");
                    ui.label(
                        RichText::new("Importe une playlist dans l'onglet SPOTIFY : les morceaux qui ne sont pas dans ta bibliothèque arrivent ici, avec un lien Bandcamp et un lien Beatport.")
                            .small()
                            .color(DIM),
                    );
                    return;
                }
                egui::ScrollArea::vertical().id_salt("achats").auto_shrink([false; 2]).show(ui, |ui| {
                    for (i, it) in s.achats.iter().enumerate() {
                        ui.horizontal(|ui| {
                            cell(ui, 34.0, 20.0, true, RichText::new(format!("{}.", i + 1)).monospace().color(DIM));
                            let who = format!("{}  ·  {}", it.artists.join(", "), it.sources.join(", "));
                            let text = (w - 330.0).max(140.0);
                            cell(ui, text * 0.62, 20.0, false, RichText::new(&it.title).color(TEXT));
                            cell(ui, text * 0.38, 20.0, false, RichText::new(who).small().color(DIM));
                            ui.hyperlink_to(RichText::new("Bandcamp").small().color(GREEN), it.bandcamp()).on_hover_text(format!("Chercher « {} » sur Bandcamp", it.query()));
                            ui.hyperlink_to(RichText::new("Beatport").small().color(DECK[1]), it.beatport()).on_hover_text(format!("Chercher « {} » sur Beatport", it.query()));
                            if ui.small_button("✕").on_hover_text("Ne plus le proposer (il ne reviendra pas aux prochaines synchros)").clicked() {
                                acts.cmd(format!("achats retire {}", i + 1));
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.label(RichText::new("IMPORT AUTOMATIQUE").small().strong().color(GOLD));
                match &s.inbox {
                    Some(d) => {
                        ui.label(format!("● surveille {}", d.display()));
                        ui.label(RichText::new("Archives Bandcamp (.zip) et morceaux Beatport : copiés dans ta musique (Artiste/Album), analysés, puis sortis de la liste. L'original reste dans Téléchargements.").small().color(DIM));
                        if ui.small_button("Couper").clicked() {
                            acts.cmd("achats import off");
                        }
                    }
                    None => {
                        ui.label(RichText::new("coupé").color(DIM));
                        if ui.button("Activer").on_hover_text("Surveille Téléchargements tant que Platine est ouverte").clicked() {
                            acts.cmd("achats import on");
                        }
                    }
                }
                if !s.imported.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("RANGÉS CETTE SESSION").small().strong().color(DIM));
                    for l in s.imported.iter().take(8) {
                        ui.label(RichText::new(l).small());
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Déjà téléchargés ? En console : achats import CHEMIN (un fichier ou un dossier).").small().color(DIM));
            });
        });
    }

    pub(super) fn fetch_playlists(&mut self) {
        let spot = self.spot.clone();
        spot.lock().unwrap().busy = true;
        std::thread::spawn(move || {
            let r = crate::spotify::Session::open()
                .and_then(|mut s| s.playlists())
                .map(|v| v.into_iter().map(|p| (p.name, p.count)).collect());
            let mut p = spot.lock().unwrap();
            p.busy = false;
            p.lists = Some(r);
        });
    }

    /// Pas encore connecté : la marche à suivre, et la connexion depuis la fenêtre.
    pub(super) fn spotify_login(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        ui.label("Spotify n'est pas connecté. Platine lit tes playlists et tes titres likés (pas le son) pour en faire des listes de tes fichiers.");
        ui.horizontal(|ui| {
            ui.label("1. Crée une appli (Web API) sur");
            ui.hyperlink_to("developer.spotify.com/dashboard", "https://developer.spotify.com/dashboard");
            ui.label("avec l'adresse de retour");
            ui.label(RichText::new("http://127.0.0.1:8888/callback").monospace());
        });
        ui.horizontal(|ui| {
            ui.label("2. Colle son Client ID :");
            ui.add(egui::TextEdit::singleline(&mut self.client_id).desired_width(300.0).font(egui::TextStyle::Monospace));
            let busy = self.spot.lock().unwrap().busy;
            if ui.add_enabled(!busy && self.client_id.trim().len() >= 16, egui::Button::new(if busy { "dans le navigateur…" } else { "Se connecter" })).clicked() {
                let (id, spot) = (self.client_id.trim().to_string(), self.spot.clone());
                spot.lock().unwrap().busy = true;
                std::thread::spawn(move || {
                    match crate::spotify::login(&id) {
                        Ok(who) => say(format!("  ✓ connecté à Spotify : {who}")),
                        Err(e) => say(format!("  ✗ Spotify : {e}")),
                    }
                    let mut p = spot.lock().unwrap();
                    p.busy = false;
                    p.lists = None;
                });
            }
        });
        ui.label(RichText::new("Le navigateur s'ouvre pour autoriser l'accès ; seul un jeton est gardé sur ce PC (jamais de mot de passe ni de secret).").small().color(DIM));
    }

    pub(super) fn requests_tab(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            self.tabs(ui, s, acts);
            match &s.requests {
                Some((url, reqs)) => {
                    ui.hyperlink_to(url, url);
                    if ui.button("Fermer la page").clicked() {
                        acts.cmd("demandes off");
                    }
                    if !reqs.is_empty() && ui.button("Tout effacer").clicked() {
                        acts.cmd("demandes clear");
                    }
                }
                None => {
                    if ui.button("Ouvrir la page des demandes").on_hover_text("Les invités du même Wi-Fi scannent un QR code, proposent un morceau et votent").clicked() {
                        acts.cmd("demandes on");
                    }
                }
            }
        });
        let Some((url, reqs)) = &s.requests else {
            ui.add_space(6.0);
            ui.label(RichText::new("Page sur le réseau local seulement. À la première ouverture, le pare-feu de Windows peut demander d'autoriser Platine.").color(DIM));
            return;
        };
        let h = ui.available_height();
        let (left, right) = (self.left, self.right);
        ui.horizontal_top(|ui| {
            let w = (ui.available_width() - h - 20.0).max(300.0);
            ui.allocate_ui(Vec2::new(w, h), |ui| {
                if reqs.is_empty() {
                    ui.label(RichText::new("Aucune demande pour l'instant.").color(DIM));
                    return;
                }
                egui::ScrollArea::vertical().id_salt("demandes").auto_shrink([false; 2]).show(ui, |ui| {
                    for r in reqs {
                        ui.horizontal(|ui| {
                            cell(ui, 40.0, 20.0, false, RichText::new(format!("#{}", r.id)).monospace().color(DIM));
                            cell(ui, 46.0, 20.0, false, RichText::new(format!("♥ {}", r.votes)).color(VIOLET));
                            cell(ui, 44.0, 20.0, false, RichText::new(&r.at).small().color(DIM));
                            let text = RichText::new(&r.text).color(if r.played { DIM } else { TEXT });
                            cell(ui, (w - 470.0).max(120.0), 20.0, false, if r.played { text.strikethrough() } else { text });
                            let found = match (&r.found, r.played) {
                                (_, true) => RichText::new("✓ jouée").color(GREEN),
                                (Some(f), _) => RichText::new(format!("→ {f}")).color(DECK[0]),
                                (None, _) => RichText::new("pas dans ta bibliothèque").color(DIM),
                            };
                            cell(ui, 160.0, 20.0, false, found.small());
                            let can = r.found.is_some() && !r.played;
                            for d in [left, right] {
                                if ui.add_enabled(can, egui::Button::new(RichText::new(format!("→ {}", deck_letter(d))).color(DECK[d])).small()).on_hover_text(format!("Charger sur le deck {}", deck_letter(d))).clicked() {
                                    acts.cmd(format!("demandes load {} {}", deck_letter(d).to_ascii_lowercase(), r.id));
                                }
                            }
                            if !r.played && ui.small_button("✓").on_hover_text("Marquer jouée").clicked() {
                                acts.cmd(format!("demandes ok {}", r.id));
                            }
                            if ui.small_button("×").on_hover_text("Retirer de la page").clicked() {
                                acts.cmd(format!("demandes del {}", r.id));
                            }
                        });
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                qr_code(ui, url, (h - 30.0).clamp(60.0, 170.0));
                ui.label(RichText::new("à montrer au public").small().color(DIM));
            });
        });
    }
}

/// QR code dessiné (carré blanc, modules noirs), pour la page des demandes ou la playlist de la soirée.
pub(super) fn qr_code(ui: &mut Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(text.as_bytes()) else { return };
    let n = code.width();
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(4), Color32::WHITE);
    let quiet = 2.0;
    let m = size / (n as f32 + quiet * 2.0);
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % n) as f32 + quiet, (i / n) as f32 + quiet);
            p.rect_filled(Rect::from_min_size(rect.min + Vec2::new(x * m, y * m), Vec2::splat(m + 0.3)), CornerRadius::ZERO, Color32::BLACK);
        }
    }
}
