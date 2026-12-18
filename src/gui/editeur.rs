//! Éditeur de code d'un set : recherche, coloration, aperçu des mesures à venir.

use super::*;

/// Éditeur du code d'un set .dj, dans la fenêtre.
pub(super) struct Editor {
    pub(super) deck: usize,
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) text: String,
    /// Le fichier tel qu'on l'a lu ou enregistré : pour voir s'il change ailleurs (VS Code…).
    pub(super) disk: String,
    /// Vérification du texte : pistes et remarques, ou (ligne, erreur).
    pub(super) check: Result<(usize, Vec<String>), (usize, String)>,
    pub(super) checked: String,
    /// Le fichier a changé sur le disque pendant qu'on modifiait ici.
    pub(super) conflict: Option<String>,
    pub(super) polled: Instant,
    /// Rechercher (Ctrl+F) : le texte cherché, le remplacement, l'occurrence courante.
    pub(super) find: Option<String>,
    pub(super) replace: String,
    pub(super) hit: usize,
    pub(super) find_focus: bool,
    /// Aller à une ligne (erreur, occurrence) : ligne, sélection en caractères, donner le focus au code.
    pub(super) goto: Option<Goto>,
    /// Fermeture demandée avec des modifications non enregistrées.
    pub(super) closing: bool,
    /// Les pistes du texte tel qu'il est écrit (ligne, motif compilé) : ce qu'il jouera.
    pub(super) preview: Vec<(usize, Arc<crate::lang::Track>)>,
}

/// Aller à une ligne de l'éditeur : (ligne, sélection en caractères, donner le focus au code).
pub(super) type Goto = (usize, Option<(usize, usize)>, bool);

/// Mesures à venir dessinées à côté de chaque piste dans l'éditeur, et la largeur d'une mesure.
pub(super) const ED_BARS: usize = 4;
pub(super) const ED_BAR_W: f32 = 34.0;

/// La marge de l'éditeur : un trait violet devant les lignes qui ne jouent pas encore et, pour chaque
/// piste du texte, ses coups sur les mesures à venir (à partir de `next_bar`).
#[allow(clippy::too_many_arguments)]
pub(super) fn editor_margin(p: &egui::Painter, rect: Rect, row_h: f32, clip: Rect, pending: &[usize], preview: &[(usize, Arc<crate::lang::Track>)], next_bar: i64, color: Color32) {
    let visible = |li: usize| {
        let y = rect.top() + li as f32 * row_h;
        y + row_h >= clip.top() && y <= clip.bottom()
    };
    for li in pending.iter().copied().filter(|li| visible(*li)) {
        let y = rect.top() + li as f32 * row_h;
        p.rect_filled(Rect::from_min_size(egui::pos2(rect.left() + 1.0, y + 1.0), Vec2::new(3.0, row_h - 2.0)), CornerRadius::same(1), VIOLET);
    }
    let mut evs = Vec::new();
    for (li, track) in preview.iter().filter(|(li, _)| visible(*li)) {
        let y = rect.top() + *li as f32 * row_h;
        let lane = Rect::from_min_size(egui::pos2(rect.left() + 6.0, y + row_h * 0.22), Vec2::new(ED_BARS as f32 * ED_BAR_W, row_h * 0.56));
        let col = if pending.contains(li) { VIOLET } else { color.gamma_multiply(0.8) };
        p.rect_filled(lane, CornerRadius::same(2), Color32::from_white_alpha(10));
        for k in 0..ED_BARS {
            let x0 = lane.left() + k as f32 * ED_BAR_W;
            if k > 0 {
                p.vline(x0, lane.y_range(), Stroke::new(1.0, Color32::from_white_alpha(40)));
            }
            evs.clear();
            track.query(next_bar + k as i64, &mut evs);
            for e in &evs {
                let x = x0 + e.t as f32 * ED_BAR_W;
                let w = (e.dur as f32 * ED_BAR_W - 1.0).clamp(1.5, ED_BAR_W * 0.5);
                p.rect_filled(Rect::from_min_size(egui::pos2(x, lane.top()), Vec2::new(w, lane.height())), CornerRadius::same(1), col);
            }
        }
    }
}

/// Les occurrences de `needle` dans `text` (octets, sans chevauchement, majuscules ignorées).
pub(super) fn find_all(text: &str, needle: &str) -> Vec<std::ops::Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let (hay, pin) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(&pin) {
        let a = from + i;
        out.push(a..a + pin.len());
        from = a + pin.len();
    }
    out
}

/// Numéro de ligne (à partir de 1) de l'octet `at`.
pub(super) fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|&&b| b == b'\n').count() + 1
}

/// Début (en octets) de la ligne `line` (à partir de 1).
pub(super) fn line_start(text: &str, line: usize) -> usize {
    if line <= 1 {
        return 0;
    }
    text.match_indices('\n').nth(line - 2).map_or(text.len(), |(i, _)| i + 1)
}

/// Surligne les occurrences dans le texte coloré (`cur` : l'occurrence courante, plus vive).
pub(super) fn highlight(job: &mut egui::text::LayoutJob, hits: &[std::ops::Range<usize>], cur: usize) {
    use egui::text::{ByteIndex as B, LayoutSection};
    if hits.is_empty() {
        return;
    }
    let mut out: Vec<LayoutSection> = Vec::with_capacity(job.sections.len() + hits.len() * 2);
    let mut j = 0;
    for sec in job.sections.drain(..) {
        let (first, end) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut start = first;
        while j < hits.len() && hits[j].end <= start {
            j += 1;
        }
        let mut k = j;
        while k < hits.len() && hits[k].start < end {
            let (a, b) = (hits[k].start.max(start), hits[k].end.min(end));
            if a > start {
                out.push(LayoutSection { leading_space: 0.0, byte_range: B(start)..B(a), format: sec.format.clone(), ..sec.clone() });
            }
            let mut f = sec.format.clone();
            if k == cur {
                f.background = GOLD;
                f.color = Color32::BLACK;
            } else {
                f.background = Color32::from_rgba_unmultiplied(230, 190, 90, 60);
            }
            out.push(LayoutSection { leading_space: 0.0, byte_range: B(a)..B(b), format: f, ..sec.clone() });
            start = b;
            if hits[k].end > end {
                break;
            }
            k += 1;
        }
        if start < end {
            out.push(LayoutSection { leading_space: if start == first { sec.leading_space } else { 0.0 }, byte_range: B(start)..B(end), ..sec });
        }
    }
    job.sections = out;
}

/// Coloration du code .dj : commentaires, motifs entre guillemets, nombres, noms de pistes, mots du langage.
pub(super) fn dj_layout(text: &str, err_line: Option<usize>, track: Color32) -> egui::text::LayoutJob {
    use egui::text::{LayoutJob, TextFormat};
    let font = egui::FontId::monospace(13.0);
    let mut job = LayoutJob::default();
    let keyword = |w: &str| crate::lang::PARAM_NAMES.split(' ').chain(crate::lang::TRACK_KEYS.split(' ')).any(|k| k == w);
    const SOUNDS: [&str; 14] = ["sine", "saw", "square", "tri", "supersaw", "noise", "pluck", "fm", "sin", "sqr", "rand", "up", "down", "updown"];
    for (n, line) in text.split_inclusive('\n').enumerate() {
        let bg = if err_line == Some(n + 1) { Color32::from_rgba_unmultiplied(255, 72, 72, 46) } else { Color32::TRANSPARENT };
        let mut put = |s: &str, color: Color32| {
            job.append(s, 0.0, TextFormat { font_id: font.clone(), color, background: bg, ..Default::default() });
        };
        let indented = line.starts_with([' ', '\t']);
        let mut first = true;
        let mut rest = line;
        while !rest.is_empty() {
            let c = rest.chars().next().unwrap_or(' ');
            let take = |rest: &str, keep: &dyn Fn(char) -> bool| rest.char_indices().find(|(_, ch)| !keep(*ch)).map_or(rest.len(), |(i, _)| i);
            if rest.starts_with("//") {
                let end = rest.find('\n').unwrap_or(rest.len());
                put(&rest[..end], DIM);
                rest = &rest[end..];
            } else if c == '"' {
                let end = rest[1..].find(['"', '\n']).map_or(rest.len(), |i| i + 2).min(rest.len());
                put(&rest[..end], GOLD);
                rest = &rest[end..];
                first = false;
            } else if c.is_ascii_digit() || (matches!(c, '-' | '.') && rest[1..].starts_with(|d: char| d.is_ascii_digit())) {
                let end = 1 + take(&rest[1..], &|ch| ch.is_ascii_digit() || ch == '.');
                put(&rest[..end], TEAL);
                rest = &rest[end..];
                first = false;
            } else if c == '$' {
                // `$nom` : une variable définie par let / preset.
                let end = 1 + take(&rest[1..], &|ch| ch.is_alphanumeric() || ch == '_');
                put(&rest[..end], GOLD);
                rest = &rest[end..];
                first = false;
            } else if c.is_alphabetic() || c == '_' {
                let end = take(rest, &|ch| ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '.'));
                let w = &rest[..end];
                let color = if first && !indented {
                    if crate::lang::MASTER_KEYS.contains(&w) || matches!(w, "scene" | "map" | "let" | "preset") { BLUE } else { track }
                } else if keyword(w) || matches!(w, "preset" | "last") {
                    VIOLET
                } else if SOUNDS.contains(&w) {
                    ORANGE
                } else {
                    TEXT
                };
                put(w, color);
                rest = &rest[end..];
                first = false;
            } else {
                let end = c.len_utf8();
                put(&rest[..end], if c.is_whitespace() { TEXT } else { DIM });
                rest = &rest[end..];
            }
        }
    }
    job
}

impl Gui {
    /// Espace LIVE CODING sans éditeur ouvert : les sets chargés, à ouvrir d'un clic.
    pub(super) fn code_home(&mut self, ui: &mut Ui, s: &Snap) {
        let sets: Vec<(usize, PathBuf, String)> = (0..DECKS)
            .filter_map(|d| match &s.decks[d].content {
                Content::Set { path, name, .. } => Some((d, path.clone(), name.clone())),
                _ => None,
            })
            .collect();
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("LIVE CODING").size(22.0).strong().color(GOLD));
            ui.add_space(8.0);
            if sets.is_empty() {
                ui.label(RichText::new("Aucun set .dj sur les decks : `load a mon-set.dj` dans la console, ou glisse un .dj sur un deck (espace PERFORMANCE DJ).").color(DIM));
            } else {
                ui.label(RichText::new("Quel set coder ?").color(DIM));
            }
            for (d, path, name) in sets {
                if ui.add(pill(&format!("✎ {} — {name}", deck_letter(d)), false, DECK[d])).clicked() {
                    self.open_editor(d, &path, &name);
                }
            }
        });
    }

    pub(super) fn open_editor(&mut self, d: usize, path: &Path, name: &str) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                crate::live::say(format!("  ✗ {} : {e}", path.display()));
                return;
            }
        };
        let mut ed = Editor {
            deck: d,
            path: path.to_path_buf(),
            name: name.to_string(),
            disk: text.clone(),
            text,
            check: Ok((0, Vec::new())),
            checked: String::from("\u{0}"),
            conflict: None,
            polled: Instant::now(),
            find: None,
            replace: String::new(),
            hit: 0,
            find_focus: false,
            goto: None,
            closing: false,
            preview: Vec::new(),
        };
        self.recheck(&mut ed);
        self.editor = Some(ed);
    }

    pub(super) fn recheck(&self, ed: &mut Editor) {
        if ed.checked == ed.text {
            return;
        }
        let ctl = self.ctl.lock().unwrap();
        let r = ctl.check_set_src(ed.deck, &ed.text);
        ed.preview = if r.is_ok() { ctl.preview_set_src(ed.deck, &ed.text) } else { Vec::new() };
        ed.check = r.map_err(|e| (e.line, e.msg));
        ed.checked = ed.text.clone();
    }

    /// L'éditeur de code : fenêtre flottante, ou ancré (sur le côté, ou à la place des decks) selon
    /// l'espace de travail. Rend vrai s'il s'est affiché.
    pub(super) fn editor_window(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts, dock: Dock) -> bool {
        let ctx = &ui.ctx().clone();
        let Some(mut ed) = self.editor.take() else { return false };
        // Le set a quitté le deck : l'éditeur se ferme, sauf s'il reste des modifications à enregistrer.
        let still = matches!(&s.decks[ed.deck].content, Content::Set { path, .. } if *path == ed.path);
        if !still && ed.text == ed.disk {
            return false;
        }
        // Le fichier modifié ailleurs : repris tel quel si on n'a rien changé ici, sinon on demande.
        if ed.polled.elapsed() > Duration::from_millis(800) {
            ed.polled = Instant::now();
            if let Ok(now) = std::fs::read_to_string(&ed.path)
                && now != ed.disk
            {
                if ed.text == ed.disk {
                    ed.text = now.clone();
                    ed.disk = now;
                } else if ed.conflict.as_ref() != Some(&now) && now != ed.text {
                    ed.conflict = Some(now);
                }
            }
        }
        self.recheck(&mut ed);
        let d = ed.deck;
        let dirty = ed.text != ed.disk;
        let mut open = true;
        let mut shut = false;
        let mut save = ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S)));
        if ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::F))) {
            // Le texte sélectionné devient la recherche.
            let id = egui::Id::unique(("code_edit", d));
            let sel = egui::text_edit::TextEditState::load(ctx, id).and_then(|st| st.cursor.char_range()).and_then(|r| {
                let (a, b) = (r.primary.index.0.min(r.secondary.index.0), r.primary.index.0.max(r.secondary.index.0));
                let t: String = ed.text.chars().skip(a).take(b - a).collect();
                (!t.is_empty() && !t.contains('\n')).then_some(t)
            });
            ed.find = Some(sel.or(ed.find.take()).unwrap_or_default());
            ed.find_focus = true;
        }
        let hits = ed.find.as_deref().map(|f| find_all(&ed.text, f)).unwrap_or_default();
        if ed.hit >= hits.len() {
            ed.hit = 0;
        }
        // Ouvert du côté de l'autre deck : celui qu'on code reste visible (scènes, pistes).
        let screen = ctx.content_rect();
        let x = if self.left == d { screen.center().x + 8.0 } else { screen.left() + 16.0 };
        let title = RichText::new(format!("Code — {} (deck {})", ed.name, deck_letter(d))).color(DECK[d]);
        // Lignes écrites ici qui ne sont pas dans le code qui joue (0 : la première).
        let pending: Vec<usize> = s.ed_playing.as_deref().map(|p| crate::vj::absent_lines(&ed.text, p)).unwrap_or_default();
        let lanes = self.ed_lanes;
        let mut toggle_lanes = false;
        let next_bar = (self.shared.pos_now().floor() as i64) + 1;
        let mut body = |ui: &mut Ui| {
                ui.horizontal(|ui| {
                    if !pending.is_empty() {
                        ui.label(RichText::new(format!("▮ {} ligne{} pas encore jouée{}", pending.len(), if pending.len() > 1 { "s" } else { "" }, if pending.len() > 1 { "s" } else { "" })).color(VIOLET))
                            .on_hover_text("En violet dans la marge : ce qui est écrit ici et ne joue pas (pas encore enregistré, ou une variation joue à la place)");
                    }
                    match &ed.check {
                        Ok((n, w)) if w.is_empty() => {
                            ui.label(RichText::new(format!("✓ {n} piste{}", if *n > 1 { "s" } else { "" })).color(GREEN));
                        }
                        Ok((n, w)) => {
                            ui.label(RichText::new(format!("✓ {n} piste{}", if *n > 1 { "s" } else { "" })).color(GREEN));
                            ui.label(RichText::new(format!("⚠ {}", w.join(" · "))).color(ORANGE));
                        }
                        Err((line, msg)) => {
                            let r = ui.add(egui::Label::new(RichText::new(format!("✗ ligne {line} : {msg}")).color(RED)).sense(egui::Sense::click()));
                            let r = r.on_hover_text("Clic : aller à la ligne · clic droit : copier l'erreur");
                            if r.clicked() {
                                let at = ed.text[..line_start(&ed.text, *line)].chars().count();
                                ed.goto = Some((*line, Some((at, at)), true));
                            }
                            r.context_menu(|ui| {
                                if ui.button("Copier l'erreur").clicked() {
                                    ui.ctx().copy_text(format!("{} — ligne {line} : {msg}", ed.name));
                                    ui.close();
                                }
                            });
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if dirty { "ENREGISTRER (Ctrl+S)" } else { "ENREGISTRÉ" };
                        let tip = if ed.check.is_err() {
                            "Il reste une erreur : le fichier sera écrit, mais l'ancienne version continuera de jouer"
                        } else {
                            "Écrit le fichier : le nouveau code entre à la prochaine mesure"
                        };
                        if ui.add_enabled(dirty, pill(label, dirty, GREEN)).on_hover_text(tip).clicked() {
                            save = true;
                        }
                        if dirty && ui.add(pill("ANNULER LES MODIFS", false, DIM)).clicked() {
                            ed.text = ed.disk.clone();
                        }
                        if ui.add(pill("APERÇU", lanes, TEAL)).on_hover_text("À côté de chaque piste : les coups des 4 mesures à venir, d'après ce qui est écrit ici (même pas encore enregistré)").clicked() {
                            toggle_lanes = true;
                        }
                        if ui.add(pill("🔍", ed.find.is_some(), GOLD)).on_hover_text("Rechercher et remplacer (Ctrl+F)").clicked() {
                            if ed.find.is_some() {
                                ed.find = None;
                            } else {
                                ed.find = Some(String::new());
                                ed.find_focus = true;
                            }
                        }
                    });
                });
                if !still {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.label(RichText::new("Ce set n'est plus sur le deck : enregistre tes modifications ou ferme sans les garder.").color(ORANGE));
                    });
                }
                if ed.closing {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Modifications non enregistrées.").color(ORANGE));
                            if ui.button("Enregistrer et fermer").clicked() {
                                save = true;
                                shut = true;
                            }
                            if ui.button("Fermer sans enregistrer").clicked() {
                                ed.text = ed.disk.clone();
                                shut = true;
                            }
                            if ui.button("Continuer").clicked() {
                                ed.closing = false;
                            }
                        });
                    });
                }
                if let Some(needle) = ed.find.as_mut() {
                    // Recalculées ici : le texte a pu changer plus haut dans cette image.
                    let hits = find_all(&ed.text, needle);
                    // 0 : l'occurrence courante, 1 : la suivante, -1 : la précédente.
                    let mut step: Option<i32> = None;
                    let mut replace_one = false;
                    let mut replace_all = false;
                    let mut close = false;
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::TextEdit::singleline(needle).hint_text("rechercher").desired_width(180.0).font(egui::TextStyle::Monospace));
                        if ed.find_focus {
                            r.request_focus();
                            ed.find_focus = false;
                        }
                        if r.changed() {
                            ed.hit = 0;
                            step = Some(0);
                        }
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            step = Some(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 });
                            r.request_focus();
                        }
                        if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            close = true;
                        }
                        let n = hits.len();
                        ui.label(RichText::new(if needle.is_empty() { String::new() } else if n == 0 { "aucune".into() } else { format!("{}/{n}", ed.hit + 1) }).small().color(if n == 0 && !needle.is_empty() { RED } else { DIM }));
                        if ui.small_button("▲").on_hover_text("Précédente (Maj+Entrée)").clicked() {
                            step = Some(-1);
                        }
                        if ui.small_button("▼").on_hover_text("Suivante (Entrée)").clicked() {
                            step = Some(1);
                        }
                        ui.add(egui::TextEdit::singleline(&mut ed.replace).hint_text("remplacer par").desired_width(140.0).font(egui::TextStyle::Monospace));
                        if ui.add_enabled(n > 0, egui::Button::new("Remplacer").small()).clicked() {
                            replace_one = true;
                        }
                        if ui.add_enabled(n > 0, egui::Button::new("Tout").small()).on_hover_text("Remplacer toutes les occurrences (Ctrl+Z pour revenir)").clicked() {
                            replace_all = true;
                        }
                        if ui.small_button("✖").clicked() {
                            close = true;
                        }
                    });
                    if replace_all {
                        let mut out = String::with_capacity(ed.text.len());
                        let mut last = 0;
                        for h in &hits {
                            out.push_str(&ed.text[last..h.start]);
                            out.push_str(&ed.replace);
                            last = h.end;
                        }
                        out.push_str(&ed.text[last..]);
                        ed.text = out;
                    } else if replace_one && let Some(h) = hits.get(ed.hit) {
                        ed.text.replace_range(h.clone(), &ed.replace);
                    } else if let Some(dir) = step
                        && !hits.is_empty()
                    {
                        let n = hits.len() as i32;
                        ed.hit = ((ed.hit as i32 + dir).rem_euclid(n)) as usize;
                        let h = &hits[ed.hit];
                        let (a, b) = (ed.text[..h.start].chars().count(), ed.text[..h.end].chars().count());
                        ed.goto = Some((line_of(&ed.text, h.start), Some((a, b)), false));
                    }
                    if close {
                        ed.find = None;
                    }
                }
                if let Some(other) = ed.conflict.clone() {
                    egui::Frame::new().fill(Color32::from_rgb(60, 40, 10)).corner_radius(CornerRadius::same(4)).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Le fichier a changé ailleurs pendant que tu modifiais ici.").color(ORANGE));
                            if ui.button("Prendre la version du disque").clicked() {
                                ed.text = other.clone();
                                ed.disk = other.clone();
                                ed.conflict = None;
                            }
                            if ui.button("Garder la mienne").clicked() {
                                ed.disk = other.clone();
                                ed.conflict = None;
                            }
                        });
                    });
                }
                let err_line = ed.check.as_ref().err().map(|(l, _)| *l);
                let color = DECK[d];
                // Pas de retour à la ligne : les colonnes des sets restent alignées (défilement horizontal).
                let needle = ed.find.clone().filter(|f| !f.is_empty());
                let cur = ed.hit;
                let cur_line = needle.as_deref().and_then(|f| find_all(&ed.text, f).get(cur).map(|h| line_of(&ed.text, h.start)));
                let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
                    let mut job = dj_layout(buf.as_str(), err_line, color);
                    if let Some(f) = &needle {
                        highlight(&mut job, &find_all(buf.as_str(), f), cur);
                    }
                    job.wrap.max_width = f32::INFINITY;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                let edit_id = egui::Id::unique(("code_edit", d));
                if let Some((_, Some((a, b)), focus)) = ed.goto {
                    let mut st = egui::text_edit::TextEditState::load(ui.ctx(), edit_id).unwrap_or_default();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(a), egui::text::CCursor::new(b))));
                    st.store(ui.ctx(), edit_id);
                    if focus {
                        ui.memory_mut(|m| m.request_focus(edit_id));
                    }
                }
                let font = egui::FontId::monospace(13.0);
                let row_h = ui.fonts_mut(|f| f.row_height(&font));
                egui::ScrollArea::both().id_salt(("code", d)).auto_shrink([false; 2]).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        // Numéros de ligne, alignés sur le code (même police, même marge).
                        let lines = ed.text.split('\n').count().max(1);
                        let digits = lines.to_string().len().max(2);
                        let mut job = egui::text::LayoutJob::default();
                        for n in 1..=lines {
                            let col = if err_line == Some(n) {
                                RED
                            } else if cur_line == Some(n) {
                                GOLD
                            } else {
                                Color32::from_gray(90)
                            };
                            job.append(&format!("{n:>digits$}{}", if n < lines { "\n" } else { "" }), 0.0, egui::text::TextFormat { font_id: font.clone(), color: col, ..Default::default() });
                        }
                        let g = ui.vertical(|ui| {
                            ui.add_space(2.0);
                            ui.add(egui::Label::new(job).selectable(false));
                        });
                        if let Some((line, _, _)) = ed.goto.take() {
                            let top = g.response.rect.top() + 2.0 + (line.max(1) - 1) as f32 * row_h;
                            ui.scroll_to_rect(Rect::from_min_size(egui::pos2(g.response.rect.left(), top), Vec2::new(1.0, row_h)), Some(egui::Align::Center));
                        }
                        // Marge : en violet ce qui ne joue pas encore ; à côté, les 4 mesures à venir de chaque piste.
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            let w = if lanes && !ed.preview.is_empty() { 6.0 + ED_BARS as f32 * ED_BAR_W + 4.0 } else { 6.0 };
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, lines as f32 * row_h), Sense::hover());
                            editor_margin(&ui.painter_at(rect), rect, row_h, ui.clip_rect(), &pending, if lanes { &ed.preview } else { &[] }, next_bar, color);
                            if lanes && !ed.preview.is_empty() {
                                resp.on_hover_text(format!("Mesures {} à {} : ce que ce texte jouera. En violet : pas encore ce qui joue.", next_bar + 1, next_bar + ED_BARS as i64));
                            }
                        });
                        ui.add(
                            egui::TextEdit::multiline(&mut ed.text)
                                .id(edit_id)
                                .code_editor()
                                .margin(egui::Margin::symmetric(4, 2))
                                .desired_width(f32::INFINITY)
                                .desired_rows(18)
                                .lock_focus(true)
                                .layouter(&mut layouter),
                        );
                    });
                });
            };
        match dock {
            Dock::Float => {
                egui::Window::new(title)
                    .open(&mut open)
                    .default_pos(egui::pos2(x, screen.top() + 90.0))
                    .default_size(Vec2::new(640.0, 460.0))
                    .min_size(Vec2::new(360.0, 200.0))
                    .collapsible(true)
                    .show(ctx, body);
            }
            Dock::Side | Dock::Center => {
                let frame = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::same(8));
                let inner = |ui: &mut Ui| {
                    ui.horizontal(|ui| {
                        ui.label(title.strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(pill("✕", false, DIM)).on_hover_text("Fermer l'éditeur").clicked() {
                                open = false;
                            }
                        });
                    });
                    body(ui);
                };
                if dock == Dock::Side {
                    // Les decks gardent 1100 px si la fenêtre le permet ; on peut élargir l'éditeur à la main
                    // (en dessous de 1060 px, un seul deck reste affiché à côté de la console de mixage).
                    let room = screen.width() - 1100.0;
                    egui::Panel::right("code-ancre").resizable(true).default_size(room.clamp(360.0, screen.width() * 0.42)).min_size(360.0).max_size((screen.width() - 620.0).max(360.0)).frame(frame).show(ui, inner);
                } else {
                    egui::CentralPanel::default().frame(frame).show(ui, inner);
                }
            }
        }
        if toggle_lanes {
            self.ed_lanes = !self.ed_lanes;
        }
        if save && ed.text != ed.disk {
            let src = ed.text.clone();
            ed.disk = src.clone();
            ed.conflict = None;
            if still {
                acts.op(move |c, _| {
                    if let Err(e) = c.save_set_src(d, &src) {
                        crate::live::say(format!("  ✗ {e}"));
                    }
                });
            } else if let Err(e) = std::fs::write(&ed.path, &src) {
                // Le set n'est plus sur le deck : on écrit seulement le fichier.
                crate::live::say(format!("  ✗ {} : {e}", ed.path.display()));
            }
        }
        if shut {
            return true;
        }
        // Fermer avec des modifications : on demande d'abord.
        if !open && ed.text != ed.disk {
            ed.closing = true;
            open = true;
        }
        if open {
            self.editor = Some(ed);
        }
        true
    }
}
