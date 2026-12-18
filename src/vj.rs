//! Écran public : visuels VJ calés sur la musique, et le code du set en action.
//!
//! Les visuels suivent les temps du maître (aucune détection : ils tombent juste), les niveaux
//! (basses, médiums, aigus), l'énergie et l'ambiance du morceau (palette), et sa structure : un
//! drop allume un flash, un break calme le jeu. La vue « code » montre le fichier `.dj` qui joue,
//! comme une projection de live coding : chaque piste s'allume quand elle sonne, le pas en cours
//! de son motif est surligné, la mesure défile à droite, les lignes qu'on vient de modifier
//! clignotent, et les commandes tapées s'affichent en bas.

use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2};

use crate::structure::Part;

const TEXT: Color32 = Color32::from_rgb(222, 226, 234);
const DIM: Color32 = Color32::from_rgb(118, 124, 140);
const GREEN: Color32 = Color32::from_rgb(52, 214, 120);
const RED: Color32 = Color32::from_rgb(255, 72, 72);
/// Ce que Platine propose (variation, morphing), ou ce qui est écrit sans jouer encore.
pub const VIOLET: Color32 = Color32::from_rgb(190, 120, 255);

/// Ce qu'on sait de la musique à cet instant.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moment {
    /// Position du maître, en temps.
    pub beats: f64,
    pub running: bool,
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    /// Temps de l'écran (secondes, continu).
    pub t: f32,
    /// Énergie du morceau, 1 … 5.
    pub energy: f32,
    pub part: Option<Part>,
    /// Flash d'un drop, 1 → 0.
    pub flash: f32,
}

impl Moment {
    /// Avancée dans le temps en cours (0 … 1).
    pub fn frac(&self) -> f32 {
        self.beats.rem_euclid(1.0) as f32
    }
    /// Coup sur le temps : 1 au début du temps, retombe vite.
    pub fn pulse(&self) -> f32 {
        if self.running { (1.0 - self.frac()).powi(3) } else { 0.0 }
    }
    /// Plus calme dans un break, plus fort dans un drop.
    pub fn drive(&self) -> f32 {
        match self.part {
            Some(Part::Drop) => 1.35,
            Some(Part::Break) => 0.55,
            Some(Part::Intro | Part::Outro) => 0.8,
            _ => 1.0,
        }
    }
}

/// Palette (principale, seconde, accent) d'après l'ambiance du morceau ; `base` sans ambiance connue.
pub fn palette(mood: Option<&str>, base: Color32) -> [Color32; 3] {
    let c = Color32::from_rgb;
    match mood {
        Some("chill") => [c(64, 200, 190), c(70, 120, 230), c(200, 240, 255)],
        Some("planant") => [c(110, 90, 230), c(170, 110, 240), c(120, 200, 255)],
        Some("groovy") => [c(255, 140, 60), c(230, 70, 160), c(255, 210, 80)],
        Some("hypnotique") => [c(60, 230, 150), c(40, 200, 230), c(200, 255, 120)],
        Some("euphorique") => [c(255, 90, 170), c(255, 220, 70), c(80, 220, 255)],
        Some("sombre") => [c(200, 40, 50), c(110, 110, 130), c(255, 80, 60)],
        Some("intense") => [c(255, 60, 40), c(255, 240, 230), c(255, 150, 40)],
        _ => [base, c(190, 120, 255), c(70, 140, 255)],
    }
}

/// Mélange de deux couleurs (0 : a, 1 : b).
fn mix(a: Color32, b: Color32, x: f32) -> Color32 {
    let x = x.clamp(0.0, 1.0);
    let m = |p: u8, q: u8| (p as f32 + (q as f32 - p as f32) * x) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Flash blanc d'un drop.
pub fn flash(p: &Painter, rect: Rect, m: &Moment) {
    if m.flash > 0.01 {
        p.rect_filled(rect, CornerRadius::ZERO, Color32::WHITE.gamma_multiply(m.flash * m.flash * 0.45));
    }
}

/// Tunnel : des polygones qui viennent vers nous, un anneau par temps ; ils tournent plus vite
/// dans un drop, les basses épaississent le trait.
pub fn tunnel(p: &Painter, rect: Rect, m: &Moment, pal: [Color32; 3]) {
    let c = rect.center();
    let h = rect.width().max(rect.height()) * 0.6;
    let frac = m.frac();
    let beat = m.beats.floor() as i64;
    let sides = if m.energy >= 4.0 { 6 } else if m.energy >= 2.5 { 5 } else { 4 };
    let spin = m.t * 0.25 * m.drive();
    for k in (0..16).rev() {
        let depth = k as f32 + 1.0 - frac;
        let r = h / (0.35 + depth * 0.55);
        let a = ((1.0 - depth / 16.0) * (0.35 + 0.65 * m.drive().min(1.0))).clamp(0.0, 1.0);
        let col = if (beat - k as i64).rem_euclid(2) == 0 { pal[0] } else { pal[1] };
        let col = if k == 0 { mix(col, Color32::WHITE, m.pulse() * 0.6) } else { col };
        let rot = spin + depth * 0.12 * (1.0 + m.high);
        let pts: Vec<Pos2> = (0..sides).map(|i| c + Vec2::angled(rot + i as f32 * std::f32::consts::TAU / sides as f32) * r).collect();
        let w = (1.0 + 10.0 * m.bass * m.drive() / depth.max(0.6)).min(14.0);
        p.add(Shape::closed_line(pts, Stroke::new(w, col.gamma_multiply(a))));
    }
    p.circle_filled(c, h * 0.05 * (0.6 + m.pulse()), pal[2].gamma_multiply(0.3 + 0.7 * m.mid));
}

/// Champ d'étoiles : la vitesse suit l'énergie et les basses ; un drop les étire en traits.
pub struct Stars {
    pts: Vec<[f32; 3]>,
    seed: u32,
}

impl Default for Stars {
    fn default() -> Self {
        let mut s = Stars { pts: Vec::new(), seed: 0x9e37_79b9 };
        for _ in 0..420 {
            let z = s.rand();
            let p = s.spawn(z);
            s.pts.push(p);
        }
        s
    }
}

impl Stars {
    fn rand(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed % 10_000) as f32 / 10_000.0
    }

    fn spawn(&mut self, z: f32) -> [f32; 3] {
        [self.rand() * 2.0 - 1.0, self.rand() * 2.0 - 1.0, z.max(0.05)]
    }

    pub fn draw(&mut self, p: &Painter, rect: Rect, m: &Moment, dt: f32, pal: [Color32; 3]) {
        let c = rect.center();
        let h = rect.width().max(rect.height()) * 0.5;
        let speed = (0.08 + 0.09 * m.energy + 0.9 * m.bass + 0.6 * m.pulse()) * m.drive() + 2.5 * m.flash;
        let trail = 0.02 + 0.12 * m.flash + 0.03 * m.bass;
        for i in 0..self.pts.len() {
            let [x, y, z] = self.pts[i];
            let nz = z - speed * dt * 0.5;
            if nz <= 0.03 {
                let fresh = self.spawn(1.0);
                self.pts[i] = fresh;
                continue;
            }
            self.pts[i][2] = nz;
            let at = |z: f32| c + Vec2::new(x / z, y / z) * h * 0.25;
            let (a, b) = (at(nz), at(nz + trail));
            if !rect.expand(20.0).contains(a) {
                let fresh = self.spawn(1.0);
                self.pts[i] = fresh;
                continue;
            }
            let near = (1.0 - nz).clamp(0.0, 1.0);
            let col = mix(pal[i % 3], Color32::WHITE, near * 0.5).gamma_multiply(0.25 + 0.75 * near);
            p.line_segment([b, a], Stroke::new(0.6 + 3.0 * near * near, col));
        }
    }
}

// ─── Code en action ─────────────────────────────────────────────────────────

/// Une piste du set, telle qu'on la voit dans le fichier.
#[derive(Clone)]
pub struct CodeTrack {
    /// Nom qualifié (`b.kick`).
    pub name: String,
    /// Ligne du fichier (0 = première).
    pub line: usize,
    /// Motif entre guillemets : position dans la ligne (octets).
    pub pat: Range<usize>,
    /// Case du moteur (vumètre).
    pub slot: usize,
    pub muted: bool,
    pub track: Option<Arc<crate::lang::Track>>,
}

/// Un deck qui joue un set `.dj`.
#[derive(Clone)]
pub struct CodeDeck {
    pub deck: usize,
    pub file: String,
    pub lines: Vec<String>,
    pub tracks: Vec<CodeTrack>,
    /// Lignes changées par la dernière version, et depuis combien de secondes.
    pub changed: Vec<usize>,
    pub since: f32,
    pub error: Option<String>,
    /// Un code de passage joue à la place de celui du fichier (variation, morphing).
    pub passing: Option<Passing>,
}

/// Ce qui distingue le code qui joue de celui du fichier, quand ils diffèrent.
#[derive(Clone)]
pub struct Passing {
    /// « variation 3 », « morphing vers b · 50 % ».
    pub label: String,
    /// Lignes affichées qui ne sont pas dans l'autre code.
    pub lines: Vec<usize>,
    /// Vrai : la vue montre le code qui joue ; faux : celui du fichier, qui ne joue pas tel quel.
    pub playing: bool,
}

/// Lignes de `src` (0 : la première) qu'on ne retrouve pas dans `other`, espaces de bord ignorés.
pub fn absent_lines(src: &str, other: &str) -> Vec<usize> {
    let there: std::collections::HashSet<&str> = other.lines().map(str::trim).collect();
    src.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !there.contains(l.trim())).map(|(i, _)| i).collect()
}

/// Prépare l'affichage d'un set : `tracks` = (nom qualifié, case, coupée, motif compilé).
pub fn code_deck(deck: usize, file: &str, src: &str, prev: Option<&str>, since: f32, tracks: &[(String, usize, bool, Option<Arc<crate::lang::Track>>)], error: Option<String>) -> CodeDeck {
    let starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let lines: Vec<String> = src.lines().map(|l| l.replace('\t', "  ")).collect();
    let mut out = Vec::new();
    for row in crate::steps::rows(src) {
        let line = starts.partition_point(|s| *s <= row.at.start).saturating_sub(1);
        let base = starts[line];
        let found = tracks.iter().find(|(n, ..)| n.rsplit('.').next() == Some(row.name.as_str()));
        if let Some((name, slot, muted, track)) = found {
            out.push(CodeTrack { name: name.clone(), line, pat: row.at.start - base..row.at.end - base, slot: *slot, muted: *muted, track: track.clone() });
        }
    }
    let changed = prev.map(|old| absent_lines(src, old)).unwrap_or_default();
    CodeDeck { deck, file: file.into(), lines, tracks: out, changed, since, error, passing: None }
}

/// Mots d'un motif au premier niveau (hors crochets), avec leur position : chacun prend une part
/// égale de la mesure (mini-notation), on surligne celui qui joue.
fn tokens(pat: &str) -> Vec<Range<usize>> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, None);
    for (i, ch) in pat.char_indices() {
        match ch {
            '[' | '<' | '{' | '(' => {
                depth += 1;
                start.get_or_insert(i);
            }
            ']' | '>' | '}' | ')' => {
                depth -= 1;
            }
            c if c.is_whitespace() && depth <= 0 => {
                if let Some(s) = start.take() {
                    out.push(s..i);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(s..pat.len());
    }
    out
}

/// Couleur d'un morceau de ligne : commentaire, nom de piste, motif, le reste.
fn line_job(line: &str, tr: Option<&CodeTrack>, font: &FontId, color: Color32, bright: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };
    let (code, comment) = match line.find("//") {
        Some(i) => (&line[..i], &line[i..]),
        None => (line, ""),
    };
    match tr {
        Some(t) if t.pat.end <= code.len() => {
            let name_end = code.find(char::is_whitespace).unwrap_or(code.len()).min(t.pat.start);
            let muted = t.muted;
            let name_col = if muted { DIM } else { mix(color, Color32::WHITE, bright * 0.5) };
            job.append(&code[..name_end], 0.0, fmt(name_col));
            job.append(&code[name_end..t.pat.start], 0.0, fmt(DIM));
            job.append(&code[t.pat.clone()], 0.0, fmt(if muted { DIM } else { TEXT }));
            job.append(&code[t.pat.end..], 0.0, fmt(DIM));
        }
        _ => {
            let first = code.trim_start();
            let col = if first.starts_with("scene") || first.starts_with("bpm") { TEXT.gamma_multiply(0.8) } else { DIM };
            job.append(code, 0.0, fmt(col));
        }
    }
    job.append(comment, 0.0, fmt(DIM.gamma_multiply(0.7)));
    job
}

/// Une ligne affichée de la vue code, et ce qu'on peut y toucher (fenêtre principale).
pub struct Hit {
    pub line: usize,
    pub row: Rect,
    /// Indice de la piste dans `CodeDeck::tracks`.
    pub track: Option<usize>,
    /// Le nom de la piste et la marge (couper / rétablir).
    pub name: Rect,
    /// Les pas du motif (position dans la ligne).
    pub steps: Vec<(Rect, Range<usize>)>,
    /// Les nombres réglables à la molette.
    pub nums: Vec<(Rect, Range<usize>)>,
}

/// Ce que la vue a dessiné : les lignes touchables et la taille du texte.
pub struct Layout {
    pub hits: Vec<Hit>,
    pub size: f32,
}

/// La vue « code » : le(s) set(s) qui jouent, sinon l'état de la console écrit comme du code ;
/// en bas, les dernières commandes tapées. `level(case)` : niveau récent d'une piste (0 … 1).
/// `fixed` : taille de texte au plus (la vue défile, ligne `first` en haut) ; sinon tout tient.
#[allow(clippy::too_many_arguments)]
pub fn code(p: &Painter, rect: Rect, decks: &[CodeDeck], state: &[String], cmds: &[String], m: &Moment, level: &dyn Fn(usize) -> f32, colors: &dyn Fn(usize) -> Color32, accent: Color32, fixed: Option<f32>, first: Option<usize>) -> Layout {
    let mut hits = Vec::new();
    p.rect_filled(rect, CornerRadius::same(10), Color32::from_black_alpha(185));
    let pad = (rect.height() * 0.025).clamp(8.0, 24.0);
    let inner = rect.shrink(pad);
    let foot_rows = cmds.len().min(3);
    let total_rows = decks.iter().map(|d| d.lines.len() + 2).max().unwrap_or(state.len() + 1).max(8) + foot_rows;
    let cols = decks.len().max(1);
    let col_w = (inner.width() - pad * (cols - 1) as f32) / cols as f32;
    let widest = decks.iter().flat_map(|d| d.lines.iter().map(|l| l.chars().count())).chain(state.iter().map(|l| l.chars().count())).max().unwrap_or(40).max(30);
    // Taille du texte : tout doit tenir en hauteur, et la ligne la plus longue + la mesure en largeur.
    let by_h = inner.height() / (total_rows as f32 * 1.25);
    let by_w = col_w / ((widest as f32 + 22.0) * 0.62);
    let size = match fixed {
        Some(max) => by_w.clamp(10.0, max.max(10.0)),
        None => by_h.min(by_w).clamp(9.0, 30.0),
    };
    let font = FontId::monospace(size);
    let cw = p.layout_no_wrap("M".repeat(20), font.clone(), TEXT).size().x / 20.0;
    let lh = size * 1.25;
    let bar = m.beats.div_euclid(4.0) as i64;
    let in_bar = (m.beats.rem_euclid(4.0) / 4.0) as f32;
    let body_bottom = inner.bottom() - foot_rows as f32 * lh - if foot_rows > 0 { lh * 0.4 } else { 0.0 };
    if decks.is_empty() {
        p.text(inner.left_top(), Align2::LEFT_TOP, format!("// platine — mesure {} · {:.0} %", bar + 1, in_bar * 100.0), font.clone(), accent);
        for (i, l) in state.iter().enumerate() {
            let y = inner.top() + (i + 1) as f32 * lh;
            if y + lh > body_bottom {
                break;
            }
            let job = line_job(l, None, &font, accent, 0.0);
            let mut job = job;
            if let Some(s) = job.sections.first_mut() {
                s.format.color = TEXT.gamma_multiply(0.9);
            }
            p.galley(pos2(inner.left(), y), p.layout_job(job), TEXT);
        }
    }
    let span = |x0: f32, y: f32, line: &str, r: &Range<usize>| {
        let col0 = line[..r.start].chars().count();
        let n = line[r.clone()].chars().count();
        Rect::from_min_size(pos2(x0 + col0 as f32 * cw - 2.0, y - 1.0), Vec2::new(n as f32 * cw + 4.0, lh - 2.0))
    };
    let mut evs = Vec::new();
    for (ci, d) in decks.iter().enumerate() {
        let x0 = inner.left() + ci as f32 * (col_w + pad);
        let color = colors(d.deck);
        let head = format!("▶ {} · {} · mesure {} · temps {}", ["A", "B", "C", "D"][d.deck.min(3)], d.file, bar + 1, (m.beats.rem_euclid(4.0) as usize) + 1);
        // Un code de passage : dit en tête, dans la couleur de ce qui est proposé.
        if let Some(ps) = &d.passing {
            let note = if ps.playing { format!(" · ✱ {} — pas dans le fichier", ps.label) } else { format!(" · le fichier — ✱ {} joue", ps.label) };
            p.text(pos2(x0 + head.chars().count() as f32 * cw, inner.top()), Align2::LEFT_TOP, note, font.clone(), VIOLET);
        }
        p.text(pos2(x0, inner.top()), Align2::LEFT_TOP, head, font.clone(), color);
        // Fenêtre de lignes : celles des pistes, avec un peu de contexte (ou à partir de `first`).
        let rows = (((body_bottom - inner.top()) / lh) as usize).saturating_sub(1).max(1);
        let first_track = d.tracks.iter().map(|t| t.line).min().unwrap_or(0);
        let mut start = first.unwrap_or(first_track.saturating_sub(2));
        if d.lines.len().saturating_sub(start) < rows {
            start = d.lines.len().saturating_sub(rows);
        }
        let lane_x = x0 + (widest as f32 + 2.0) * cw;
        let lane_w = (x0 + col_w - lane_x).max(0.0);
        for (row, li) in (start..d.lines.len()).take(rows).enumerate() {
            let y = inner.top() + (row + 1) as f32 * lh + lh * 0.25;
            let line = &d.lines[li];
            let ti = d.tracks.iter().position(|t| t.line == li);
            let tr = ti.map(|i| &d.tracks[i]);
            let lv = tr.filter(|t| !t.muted).map_or(0.0, |t| level(t.slot).min(1.0));
            let row_rect = Rect::from_min_size(pos2(x0 - 4.0, y - 2.0), Vec2::new(col_w + 4.0, lh));
            // Ligne qu'on vient de modifier : elle clignote en vert quelques secondes.
            if d.changed.contains(&li) && d.since < 4.0 {
                let a = (1.0 - d.since / 4.0) * (0.5 + 0.5 * (d.since * 8.0).cos().abs());
                p.rect_filled(row_rect, CornerRadius::same(3), GREEN.gamma_multiply(0.28 * a));
            }
            // Ligne qui diffère entre le code qui joue et le fichier : pleine si c'est elle qui joue
            // (proposée par Platine), en contour si c'est celle du fichier (elle ne joue pas telle quelle).
            let passing = d.passing.as_ref().filter(|ps| ps.lines.contains(&li));
            if let Some(ps) = passing {
                let text_rect = Rect::from_min_size(pos2(x0 - 4.0, y - 2.0), Vec2::new((widest as f32 + 1.0) * cw, lh));
                if ps.playing {
                    p.rect_filled(text_rect, CornerRadius::same(3), VIOLET.gamma_multiply(0.16));
                } else {
                    p.rect_stroke(text_rect.shrink(1.0), CornerRadius::same(3), Stroke::new(1.0, VIOLET.gamma_multiply(0.55)), egui::StrokeKind::Inside);
                }
                p.rect_filled(Rect::from_min_size(pos2(x0 - 16.0, y - 1.0), Vec2::new(3.0, lh - 2.0)), CornerRadius::same(1), VIOLET);
            }
            let stale = passing.is_some_and(|ps| !ps.playing);
            let code_end = line.find("//").unwrap_or(line.len());
            let mut hit = Hit { line: li, row: row_rect, track: ti, name: Rect::NOTHING, steps: Vec::new(), nums: Vec::new() };
            hit.nums = numbers(&line[..code_end]).into_iter().filter(|r| tr.is_none_or(|t| r.end <= t.pat.start || r.start >= t.pat.end)).map(|r| (span(x0, y, line, &r), r)).collect();
            if let Some(t) = tr {
                let name_end = line.find(char::is_whitespace).unwrap_or(line.len()).min(t.pat.start);
                hit.name = Rect::from_min_max(pos2(x0 - 12.0, y - 2.0), pos2(x0 + line[..name_end].chars().count() as f32 * cw + 2.0, y + lh - 2.0));
                // La piste sonne : la ligne s'éclaire, le vumètre de marge aussi.
                if lv > 0.02 {
                    p.rect_filled(Rect::from_min_size(pos2(x0 - 4.0, y - 2.0), Vec2::new((widest as f32 + 1.0) * cw, lh)), CornerRadius::same(3), color.gamma_multiply(0.22 * lv));
                }
                p.rect_filled(Rect::from_min_size(pos2(x0 - 10.0, y + lh * (1.0 - lv) - 2.0), Vec2::new(4.0, lh * lv)), CornerRadius::same(1), color);
                if t.pat.end <= line.len() {
                    let toks: Vec<Range<usize>> = tokens(&line[t.pat.clone()]).into_iter().map(|r| r.start + t.pat.start..r.end + t.pat.start).collect();
                    // Le pas du motif qui joue.
                    if !t.muted && m.running && !toks.is_empty() && !stale {
                        let k = ((in_bar * toks.len() as f32) as usize).min(toks.len() - 1);
                        p.rect_filled(span(x0, y, line, &toks[k]), CornerRadius::same(3), accent.gamma_multiply(0.25 + 0.45 * lv.max(m.pulse() * 0.5)));
                    }
                    hit.steps = toks.into_iter().map(|r| (span(x0, y, line, &r), r)).collect();
                }
                // La mesure de la piste : ses coups, et la tête de lecture.
                if let (Some(trk), true) = (&t.track, lane_w > cw * 8.0) {
                    evs.clear();
                    trk.query(bar, &mut evs);
                    let lane = Rect::from_min_size(pos2(lane_x, y + lh * 0.15), Vec2::new(lane_w, lh * 0.6));
                    p.rect_filled(lane, CornerRadius::same(2), Color32::from_white_alpha(10));
                    for e in &evs {
                        let x = lane.left() + e.t as f32 * lane.width();
                        let w = (e.dur as f32 * lane.width()).clamp(2.0, lane.width() * 0.25);
                        let hit = in_bar >= e.t as f32 && in_bar < (e.t + e.dur) as f32;
                        let col = if t.muted { DIM.gamma_multiply(0.4) } else if hit { Color32::WHITE } else { color.gamma_multiply(0.75) };
                        p.rect_filled(Rect::from_min_size(pos2(x, lane.top()), Vec2::new(w - 1.0, lane.height())), CornerRadius::same(1), col);
                    }
                    let hx = lane.left() + in_bar * lane.width();
                    p.line_segment([pos2(hx, lane.top() - 2.0), pos2(hx, lane.bottom() + 2.0)], Stroke::new(2.0, accent));
                }
            }
            p.galley(pos2(x0, y), p.layout_job(line_job(line, tr, &font, color, lv)), TEXT);
            hits.push(hit);
        }
        if let Some(e) = &d.error {
            p.text(pos2(x0, body_bottom), Align2::LEFT_BOTTOM, format!("! {e}"), FontId::monospace(size * 0.85), RED);
        }
    }
    // Les commandes tapées, les plus récentes en bas.
    for (i, cmd) in cmds.iter().rev().take(3).rev().enumerate() {
        let y = inner.bottom() - (foot_rows - i) as f32 * lh;
        let fade = 0.45 + 0.55 * (i + 1) as f32 / foot_rows as f32;
        p.text(pos2(inner.left(), y), Align2::LEFT_TOP, format!("> {cmd}"), font.clone(), accent.gamma_multiply(fade));
    }
    Layout { hits, size }
}

/// Les nombres d'un bout de ligne (hors guillemets) : `gain 0.9`, `cutoff 800`, `pan -0.5`.
/// Un nombre collé à des lettres (`kick2`, `c4`, `4n`) n'en est pas un.
pub fn numbers(code: &str) -> Vec<Range<usize>> {
    let b = code.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.';
    let (mut out, mut i, mut quoted) = (Vec::new(), 0, false);
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            quoted = !quoted;
            i += 1;
            continue;
        }
        let starts = c.is_ascii_digit() || (c == b'-' && b.get(i + 1).is_some_and(u8::is_ascii_digit));
        if quoted || !starts || (i > 0 && word(b[i - 1])) {
            i += 1;
            continue;
        }
        let s = i;
        i += 1;
        let mut dot = false;
        while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b'.' && !dot && b.get(i + 1).is_some_and(u8::is_ascii_digit))) {
            dot |= b[i] == b'.';
            i += 1;
        }
        if i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == b'_') {
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            continue;
        }
        out.push(s..i);
    }
    out
}

/// Un nombre monté ou baissé d'un cran : le cran suit ses décimales (`0.9` → 0.1, `800` → 1) ;
/// `fine` ajoute une décimale. `steps` peut être négatif.
pub fn nudge(num: &str, steps: i32, fine: bool) -> String {
    let Ok(v) = num.parse::<f64>() else { return num.to_string() };
    let mut dec = num.split_once('.').map_or(0, |(_, d)| d.len());
    if fine {
        dec += 1;
    }
    let step = 10f64.powi(-(dec as i32));
    let out = format!("{:.*}", dec, v + step * steps as f64);
    if out.trim_start_matches('-').chars().all(|c| c == '0' || c == '.') { out.trim_start_matches('-').to_string() } else { out }
}

/// Le mot qui revient le plus dans un motif (le son à remettre sur un silence).
pub fn common_word(pat: &str) -> Option<String> {
    let words: Vec<&str> = tokens(pat).into_iter().map(|r| &pat[r]).filter(|w| *w != "~" && w.chars().all(|c| c.is_alphanumeric() || c == ':' || c == '_')).collect();
    words.iter().max_by_key(|w| words.iter().filter(|x| x == w).count()).map(|w| w.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mots_du_motif() {
        let p = "bd ~ [sn sn] <cp hh>";
        let t: Vec<&str> = tokens(p).into_iter().map(|r| &p[r]).collect();
        assert_eq!(t, ["bd", "~", "[sn sn]", "<cp hh>"]);
        assert_eq!(tokens("bd*4").len(), 1);
        assert!(tokens("   ").is_empty());
    }

    #[test]
    fn nombres_reglables_a_la_molette() {
        let l = "kick2 \"bd*4 c4\" gain 0.9 pan -0.5 cutoff 800 lfo 4n x_1 1.";
        let n: Vec<&str> = numbers(l).into_iter().map(|r| &l[r]).collect();
        assert_eq!(n, ["0.9", "-0.5", "800", "1"]);
        assert_eq!(nudge("0.9", 1, false), "1.0");
        assert_eq!(nudge("0.9", -2, false), "0.7");
        assert_eq!(nudge("800", 5, false), "805");
        assert_eq!(nudge("1", -1, true), "0.9");
        assert_eq!(nudge("0.1", -1, false), "0.0");
        assert_eq!(nudge("-0.5", 5, false), "0.0");
        assert_eq!(common_word("bd ~ bd [sn sn] hh"), Some("bd".into()));
        assert_eq!(common_word("~ ~"), None);
    }

    #[test]
    fn lignes_qui_different() {
        let file = "bpm 120\nkick \"bd*4\"\n\nhats \"hh*8\"  gain 0.4\n";
        let playing = "bpm 120\n  kick \"bd*4\"\nhats \"hh*8 hh\"  gain 0.4\nclap \"~ cp\"\n";
        // Ce qui joue et n'est pas dans le fichier ; ce que le fichier a et qui ne joue pas tel quel.
        assert_eq!(absent_lines(playing, file), [2, 3]);
        assert_eq!(absent_lines(file, playing), [3]);
        assert!(absent_lines(file, file).is_empty());
        let d = code_deck(0, "a.dj", file, Some("bpm 120\nkick \"bd*2\"\n"), 0.0, &[], None);
        assert_eq!(d.changed, [1, 3]);
        assert!(d.passing.is_none());
    }

    #[test]
    fn pistes_retrouvees_dans_le_fichier() {
        let src = "bpm 124\n// batterie\nkick \"bd*4\" gain 0.9\nhats \"~ hh ~ hh\"\n";
        let tracks = vec![("kick".to_string(), 0, false, None), ("b.hats".to_string(), 1, true, None)];
        let d = code_deck(0, "x.dj", src, Some("bpm 124\nkick \"bd*4\"\n"), 1.0, &tracks, None);
        assert_eq!(d.tracks.len(), 2);
        assert_eq!((d.tracks[0].line, &d.lines[2][d.tracks[0].pat.clone()]), (2, "bd*4"));
        assert_eq!((d.tracks[1].line, d.tracks[1].muted), (3, true));
        // « gain 0.9 » ajouté sur la ligne du kick, la ligne des hats est nouvelle.
        assert_eq!(d.changed, vec![1, 2, 3]);
    }
}
