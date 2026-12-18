//! Petits contrôles dessinés : pastilles, potards, faders, vumètres, énergie, étoiles.

use super::*;

pub(super) fn section(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title.to_uppercase()).small().strong().color(DECK[0]));
    ui.separator();
}

pub(super) fn on_off(v: bool) -> &'static str {
    if v { "on" } else { "off" }
}

/// Case de tableau de largeur fixe, texte calé à gauche (ou à droite pour les nombres), coupé s'il déborde.
/// Couleur d'un niveau d'énergie (1 calme … 5 explosif).
pub(super) fn energy_color(n: u8) -> Color32 {
    match n {
        1 => BLUE,
        2 => TEAL,
        3 => GREEN,
        4 => ORANGE,
        _ => RED,
    }
}

/// Cinq barres de hauteur croissante ; `n` allumées. Rend la zone (pour la rendre cliquable).
pub(super) fn energy_bars(ui: &mut Ui, size: Vec2, n: u8, sense: Sense) -> (egui::Response, Option<u8>) {
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let w = rect.width() / 5.0;
    let hover = resp.hover_pos().filter(|_| sense.senses_click()).map(|p| (((p.x - rect.left()) / w).floor() as u8 + 1).min(5));
    for i in 0..5u8 {
        let h = rect.height() * (0.35 + 0.13 * i as f32);
        let x = rect.left() + w * i as f32;
        let bar = egui::Rect::from_min_max(egui::pos2(x + 1.0, rect.bottom() - h), egui::pos2(x + w - 1.0, rect.bottom()));
        let lit = i < hover.unwrap_or(n);
        let color = if lit { energy_color(hover.unwrap_or(n)) } else { Color32::from_gray(48) };
        ui.painter().rect_filled(bar, CornerRadius::same(1), color);
    }
    let picked = resp.clicked().then_some(hover).flatten().map(|h| if h == n { 0 } else { h });
    (resp, picked)
}

/// Énergie à cliquer (même valeur : efface).
pub(super) fn energy_picker(ui: &mut Ui, n: u8) -> Option<u8> {
    let (resp, picked) = energy_bars(ui, Vec2::new(60.0, 16.0), n, Sense::click());
    resp.on_hover_text("Énergie du morceau, de 1 (calme) à 5 (explosif) ; reclique pour effacer");
    picked
}

/// Étoiles à cliquer (même valeur : efface).
pub(super) fn star_picker(ui: &mut Ui, n: u8) -> Option<u8> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for i in 1..=5u8 {
            let r = ui.add(egui::Label::new(RichText::new(if i <= n { "★" } else { "☆" }).size(17.0).color(if i <= n { GOLD } else { DIM })).sense(Sense::click()));
            if r.on_hover_text(format!("{i} étoile{} (reclique pour effacer)", if i > 1 { "s" } else { "" })).clicked() {
                picked = Some(if i == n { 0 } else { i });
            }
        }
    });
    picked
}

pub(super) fn cell(ui: &mut Ui, w: f32, h: f32, right: bool, text: RichText) {
    let layout = if right {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    ui.allocate_ui_with_layout(Vec2::new(w, h), layout, |ui| {
        ui.set_min_size(Vec2::new(w, h));
        ui.add(egui::Label::new(text).truncate());
    });
}

pub(super) fn beats_txt(b: f32) -> String {
    if b >= 1.0 {
        format!("{b}")
    } else {
        format!("1/{}", (1.0 / b).round())
    }
}

/// Bouton arrondi, allumé ou non.
pub(super) fn pill(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    pill_sized(text, on, color, 12.0)
}

/// Pastille plus petite (rangées serrées : transitions).
pub(super) fn pill_sized(text: &str, on: bool, color: Color32, size: f32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(size)
        .color(if on { Color32::BLACK } else { color });
    egui::Button::new(txt)
        .fill(if on { color } else { PANEL2 })
        .stroke(Stroke::new(
            1.0,
            color.gamma_multiply(if on { 1.0 } else { 0.4 }),
        ))
        .corner_radius(CornerRadius::same(6))
}

/// Gros bouton de transport.
pub(super) fn big(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(18.0)
        .color(if on { Color32::BLACK } else { color });
    egui::Button::new(txt)
        .fill(if on { color } else { PANEL2 })
        .stroke(Stroke::new(2.0, color))
        .corner_radius(CornerRadius::same(8))
}

/// Un accord `.dj` (`a2'min`) écrit comme un musicien le lit : « Am ».
pub(super) fn chord_human(name: &str) -> String {
    let (note, kind) = name.split_once('\'').unwrap_or((name, ""));
    let letters: String = note.chars().take_while(|c| !c.is_ascii_digit()).collect();
    let mut cs = letters.chars();
    let head = cs.next().map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_default();
    let acc = cs.as_str();
    let kind = match kind {
        "maj" => "",
        "min" => "m",
        "dim" => "°",
        k => k,
    };
    format!("{head}{acc}{kind}")
}

pub(super) fn pad_button(ui: &mut Ui, size: Vec2, label: &str, color: Color32, lit: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let fill = if lit {
        color.gamma_multiply(if resp.is_pointer_button_down_on() {
            1.0
        } else {
            0.75
        })
    } else if resp.hovered() {
        Color32::from_rgb(48, 52, 64)
    } else {
        PAD_OFF
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, color.gamma_multiply(0.6)),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.0),
        if lit { Color32::BLACK } else { TEXT },
    );
    resp
}

pub(super) fn arc(p: &egui::Painter, c: Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = (((a1 - a0).abs() / 0.08) as usize).max(2);
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            c + Vec2::new(a.cos(), a.sin()) * r
        })
        .collect();
    p.add(egui::Shape::line(pts, stroke));
}

/// Potard : glisser vers le haut / le bas, double-clic pour revenir au neutre.
#[allow(clippy::too_many_arguments)]
pub(super) fn knob(
    ui: &mut Ui,
    id: egui::Id,
    value: f32,
    min: f32,
    max: f32,
    neutral: f32,
    color: Color32,
    size: f32,
) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let resp = ui.interact(rect, id, Sense::click_and_drag()).union(resp);
    let frac = ((value - min) / (max - min)).clamp(0.0, 1.0);
    let p = ui.painter_at(rect.expand(2.0));
    let c = rect.center();
    let r = size / 2.0 - 2.0;
    let (a0, a1) = (std::f32::consts::PI * 0.75, std::f32::consts::PI * 2.25);
    p.circle_filled(c, r, PANEL2);
    arc(
        &p,
        c,
        r,
        a0,
        a1,
        Stroke::new(3.0, Color32::from_rgb(50, 54, 66)),
    );
    let an = a0 + (a1 - a0) * ((neutral - min) / (max - min));
    let av = a0 + (a1 - a0) * frac;
    arc(&p, c, r, an.min(av), an.max(av), Stroke::new(3.0, color));
    p.line_segment(
        [c, c + Vec2::new(av.cos(), av.sin()) * (r - 2.0)],
        Stroke::new(2.0, TEXT),
    );
    let mut out = None;
    if resp.double_clicked() {
        out = Some(neutral);
    } else if resp.dragged() {
        let dv = -resp.drag_delta().y / 150.0 * (max - min);
        out = Some((value + dv).clamp(min, max));
    }
    resp.on_hover_text(format!("{value:.2} (double-clic : neutre)"));
    out
}

/// Fader vertical (0 en bas, 1 en haut) ; `center` : repère au milieu (pitch).
pub(super) fn vfader(
    ui: &mut Ui,
    id: egui::Id,
    value: f32,
    size: Vec2,
    color: Color32,
    center: bool,
) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let p = ui.painter_at(rect.expand(2.0));
    let track = Rect::from_center_size(rect.center(), Vec2::new(4.0, rect.height() - 16.0));
    p.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    if center {
        p.line_segment(
            [
                Pos2::new(rect.left(), rect.center().y),
                Pos2::new(rect.right(), rect.center().y),
            ],
            Stroke::new(1.0, DIM),
        );
    }
    let y = track.bottom() - value.clamp(0.0, 1.0) * track.height();
    let cap = Rect::from_center_size(Pos2::new(rect.center().x, y), Vec2::new(size.x, 14.0));
    p.rect_filled(cap, CornerRadius::same(3), Color32::from_rgb(70, 74, 88));
    p.line_segment(
        [
            Pos2::new(cap.left() + 3.0, y),
            Pos2::new(cap.right() - 3.0, y),
        ],
        Stroke::new(2.0, color),
    );
    if resp.double_clicked() && center {
        return Some(0.5);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((track.bottom() - pos.y) / track.height()).clamp(0.0, 1.0));
    }
    None
}

/// Crossfader.
pub(super) fn hfader(ui: &mut Ui, id: egui::Id, value: f32, size: Vec2) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let p = ui.painter_at(rect.expand(2.0));
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 20.0, 4.0));
    p.rect_filled(track, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    p.line_segment(
        [
            Pos2::new(rect.center().x, rect.top() + 4.0),
            Pos2::new(rect.center().x, rect.bottom() - 4.0),
        ],
        Stroke::new(1.0, DIM),
    );
    let x = track.left() + value.clamp(0.0, 1.0) * track.width();
    let cap = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(16.0, size.y));
    p.rect_filled(cap, CornerRadius::same(3), Color32::from_rgb(80, 84, 98));
    p.line_segment(
        [
            Pos2::new(x, cap.top() + 3.0),
            Pos2::new(x, cap.bottom() - 3.0),
        ],
        Stroke::new(2.0, TEXT),
    );
    if resp.double_clicked() {
        return Some(0.5);
    }
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(((pos.x - track.left()) / track.width()).clamp(0.0, 1.0));
    }
    None
}

pub(super) fn level_color(v: f32) -> Color32 {
    if v > 0.95 {
        RED
    } else if v > 0.7 {
        ORANGE
    } else {
        GREEN
    }
}

pub(super) fn meter_v(ui: &mut Ui, v: f32, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    let h = v.clamp(0.0, 1.0) * rect.height();
    p.rect_filled(
        Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - h), rect.max),
        CornerRadius::same(2),
        level_color(v),
    );
}

pub(super) fn meter_h(ui: &mut Ui, v: f32, w: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(8, 9, 12));
    p.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(v.clamp(0.0, 1.0) * w, rect.height())),
        CornerRadius::same(2),
        level_color(v),
    );
}

/// Calage sur le maître : un point sur ±¼ de temps (au centre = calé) et l'écart en ms.
pub(super) fn phase_meter(ui: &mut Ui, phase: f32, bpm: f32) {
    let (full, _) = ui.allocate_exact_size(Vec2::new(160.0, 22.0), Sense::hover());
    let rect = Rect::from_min_size(full.min, Vec2::new(104.0, 22.0));
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(8, 9, 12));
    p.line_segment(
        [
            Pos2::new(rect.center().x, rect.top()),
            Pos2::new(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0, DIM),
    );
    if phase.is_finite() {
        let ms = phase * 60_000.0 / bpm.max(1.0);
        let color = if ms.abs() < 8.0 {
            GREEN
        } else if ms.abs() < 25.0 {
            ORANGE
        } else {
            RED
        };
        let x = rect.center().x + (phase / 0.25).clamp(-1.0, 1.0) * (rect.width() / 2.0 - 5.0);
        p.circle_filled(Pos2::new(x, rect.center().y), 5.0, color);
        p.text(
            Pos2::new(rect.right() + 4.0, rect.center().y),
            Align2::LEFT_CENTER,
            format!("{ms:+.0} ms"),
            FontId::monospace(11.0),
            color,
        );
    }
}
