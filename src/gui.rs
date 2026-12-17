//! Interface graphique (egui) : deux decks visibles (A/C à gauche, B/D à droite) avec platine,
//! transport et pads ; table de mixage ; formes d'onde ; bibliothèque ; journal et ligne de commande.
//!
//! La fenêtre ne garde aucune logique de mixage : à chaque image elle copie l'état de la console
//! (un verrou très court), dessine, puis rejoue les actions de l'utilisateur sur la console,
//! exactement comme le clavier, le contrôleur MIDI ou une commande tapée.

use crate::engine::{CueTarget, DECKS, DeckOp, DeckView, Shared};
use crate::key::Key;
use crate::lang::MAX_TRACKS;
use crate::library::Sort;
use crate::live::{Control, Strip, clock, deck_letter, exec, say};
use crate::media::{Meta, Wave};
use crate::structure::{Part, Structure};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
    Ui, Vec2,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ─── Couleurs ───────────────────────────────────────────────────────────────

const BG: Color32 = Color32::from_rgb(12, 13, 17);
const PANEL: Color32 = Color32::from_rgb(21, 23, 29);
const PANEL2: Color32 = Color32::from_rgb(30, 33, 41);
const PAD_OFF: Color32 = Color32::from_rgb(38, 41, 51);
const TEXT: Color32 = Color32::from_rgb(222, 226, 234);
const DIM: Color32 = Color32::from_rgb(118, 124, 140);
const GREEN: Color32 = Color32::from_rgb(52, 214, 120);
const ORANGE: Color32 = Color32::from_rgb(255, 150, 40);
const RED: Color32 = Color32::from_rgb(255, 72, 72);
const TEAL: Color32 = Color32::from_rgb(40, 190, 196);
const BLUE: Color32 = Color32::from_rgb(70, 140, 255);
const VIOLET: Color32 = Color32::from_rgb(190, 120, 255);
/// Couleur de chaque deck (A, B, C, D).
const DECK: [Color32; 4] = [
    Color32::from_rgb(64, 182, 255),
    Color32::from_rgb(255, 132, 58),
    Color32::from_rgb(92, 222, 142),
    Color32::from_rgb(222, 112, 255),
];

pub fn run(
    ctl: &Arc<Mutex<Control>>,
    tx: &Sender<crate::engine::Cmd>,
    shared: &Arc<Shared>,
    log_rx: Receiver<String>,
) -> Result<(), String> {
    let info = ctl.lock().map(|c| c.info.clone()).unwrap_or_default();
    let mut app = Gui::new(ctl.clone(), tx.clone(), shared.clone(), log_rx);
    app.log.extend(info);
    app.log.push_back("Bienvenue : glisse un morceau de la bibliothèque sur un deck, ou tape une commande en bas (`help`).".into());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Platine")
            .with_inner_size([1480.0, 940.0])
            .with_min_inner_size([1180.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Platine",
        opts,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            symbol_font(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| {
        format!("fenêtre graphique : {e} (relance avec --tui pour l'interface du terminal)")
    })
}

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(9, 10, 13);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = PANEL2;
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 48, 60);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(56, 61, 76);
    v.selection.bg_fill = Color32::from_rgb(40, 70, 120);
    v.override_text_color = Some(TEXT);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(6.0, 6.0);
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
    });
}

/// Les messages du journal utilisent ✓ ✗ ● ⚠ ⇄… que les polices intégrées n'ont pas toutes :
/// on ajoute en dernier recours la police de symboles du système, si on la trouve.
fn symbol_font(ctx: &egui::Context) {
    let windows = std::env::var("SystemRoot")
        .map(|r| format!("{r}\\Fonts\\seguisym.ttf"))
        .unwrap_or_default();
    let candidates = [
        windows.as_str(),
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/System/Library/Fonts/Apple Symbols.ttf",
    ];
    let Some(bytes) = candidates
        .iter()
        .filter(|p| !p.is_empty())
        .find_map(|p| std::fs::read(p).ok())
    else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "symboles".into(),
        Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("symboles".into());
    }
    ctx.set_fonts(fonts);
}

fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(10))
}

// ─── Copie de l'état, image par image ───────────────────────────────────────

#[derive(Clone)]
struct TrackSnap {
    name: String,
    path: PathBuf,
    meta: Meta,
    secs: f64,
    loading: bool,
    wave: Option<Arc<Wave>>,
    parts: Option<Arc<Structure>>,
}

#[derive(Clone)]
enum Content {
    Empty,
    /// Set .dj : nom, versions (nombre, en cours), pistes (nom qualifié, coupée).
    Set {
        name: String,
        versions: usize,
        cursor: usize,
        tracks: Vec<(String, bool)>,
    },
    Track(Box<TrackSnap>),
    Input {
        follow: bool,
    },
}

#[derive(Clone)]
struct DeckSnap {
    content: Content,
    view: DeckView,
    key: Option<Key>,
    /// La tonalité se mixe-t-elle avec ce qui joue ailleurs ? (None : rien à comparer)
    key_ok: Option<bool>,
    semis: i32,
    auto: [Option<(f64, Part)>; 8],
    strip: Strip,
    trim: f32,
    fx: (u8, f32, f32),
    echo: f32,
    slip: bool,
    cue_on: bool,
}

struct Snap {
    decks: Vec<DeckSnap>,
    xf: f32,
    filter: f32,
    bpm: f32,
    has_cue: bool,
    rec: bool,
    crowd: bool,
    live_url: Option<String>,
    link: Option<usize>,
    crates: Vec<String>,
    lib_len: usize,
    scanning: bool,
    mixing: bool,
    loop_size: f32,
}

/// Une ligne de la bibliothèque.
#[derive(Clone)]
struct Row {
    path: PathBuf,
    name: String,
    folder: String,
    bpm: Option<f64>,
    key: Option<String>,
    secs: Option<f64>,
    played: bool,
    loaded: bool,
    score: Option<f32>,
}

/// Une action à rejouer sur la console.
type Op = Box<dyn FnOnce(&mut Control, &Shared)>;
/// Aperçu d'un morceau : chemin, nombre de colonnes, (niveau, couleur) par colonne.
type Overview = Option<(PathBuf, usize, Vec<(f32, Color32)>)>;

/// Ce que l'utilisateur a fait pendant l'image : rejoué ensuite sur la console.
#[derive(Default)]
struct Acts {
    ops: Vec<Op>,
    lines: Vec<String>,
}

impl Acts {
    fn op(&mut self, f: impl FnOnce(&mut Control, &Shared) + 'static) {
        self.ops.push(Box::new(f));
    }
    fn cmd(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PadMode {
    Hot,
    Loop,
    Roll,
    Fx,
}

struct Gui {
    ctl: Arc<Mutex<Control>>,
    tx: Sender<crate::engine::Cmd>,
    shared: Arc<Shared>,
    log_rx: Receiver<String>,
    log: VecDeque<String>,
    input: String,
    history: Vec<String>,
    hist: Option<usize>,
    /// Decks affichés à gauche et à droite (A ou C, B ou D).
    left: usize,
    right: usize,
    pads: [PadMode; DECKS],
    meters: [f32; DECKS],
    master: (f32, f32),
    limiter: f32,
    query: String,
    sort: Sort,
    rows: Vec<Row>,
    rows_key: (String, Sort, usize, usize),
    rows_at: Instant,
    selected: Option<PathBuf>,
    /// Aperçu du morceau entier, calculé une fois par morceau et par largeur.
    overview: [Overview; DECKS],
    /// Roll tenu (deck), relâché quand le bouton l'est.
    rolling: Option<usize>,
    /// Platine attrapée : dernier angle du pointeur.
    jog: [Option<f32>; DECKS],
}

impl Gui {
    fn new(
        ctl: Arc<Mutex<Control>>,
        tx: Sender<crate::engine::Cmd>,
        shared: Arc<Shared>,
        log_rx: Receiver<String>,
    ) -> Gui {
        Gui {
            ctl,
            tx,
            shared,
            log_rx,
            log: VecDeque::new(),
            input: String::new(),
            history: Vec::new(),
            hist: None,
            left: 0,
            right: 1,
            pads: [PadMode::Hot; DECKS],
            meters: [0.0; DECKS],
            master: (0.0, 0.0),
            limiter: 0.0,
            query: String::new(),
            sort: Sort::Name,
            rows: Vec::new(),
            rows_key: (String::from("\u{0}"), Sort::Name, 0, 0),
            rows_at: Instant::now(),
            selected: None,
            overview: Default::default(),
            rolling: None,
            jog: [None; DECKS],
        }
    }

    /// Journal et vumètres.
    fn pump(&mut self) {
        while let Ok(m) = self.log_rx.try_recv() {
            for l in m.lines() {
                self.log.push_back(l.to_string());
            }
        }
        while self.log.len() > 400 {
            self.log.pop_front();
        }
        for d in 0..DECKS {
            let peak = (0..MAX_TRACKS)
                .map(|t| self.shared.take_track_peak(d * MAX_TRACKS + t))
                .fold(0.0, f32::max);
            self.meters[d] = peak.max(self.meters[d] * 0.85);
        }
        let (l, r) = self.shared.take_peaks();
        self.master = (l.max(self.master.0 * 0.85), r.max(self.master.1 * 0.85));
        self.limiter = self.shared.take_limiter_db().max(self.limiter * 0.9);
    }

    fn snapshot(&mut self) -> Snap {
        let shared = self.shared.clone();
        let c = self.ctl.lock().unwrap();
        let playing_keys: Vec<(usize, Key)> = (0..DECKS)
            .filter(|&d| shared.deck(d).playing)
            .filter_map(|d| c.deck_key(d).map(|k| (d, k)))
            .collect();
        let decks = (0..DECKS)
            .map(|d| {
                let content = if c.input_deck == Some(d) {
                    Content::Input { follow: c.follow }
                } else if let Some(m) = &c.media[d] {
                    Content::Track(Box::new(TrackSnap {
                        name: m.name.clone(),
                        path: m.path.clone(),
                        meta: m.meta.clone(),
                        secs: m.secs,
                        loading: m.loading,
                        wave: m.wave.clone(),
                        parts: m.parts.clone(),
                    }))
                } else if let Some(f) = &c.decks[d] {
                    Content::Set {
                        name: f.file_name.clone(),
                        versions: f.history.len(),
                        cursor: f.cursor,
                        tracks: f
                            .tracks
                            .iter()
                            .map(|t| (t.name.clone(), c.mutes.contains(&t.name)))
                            .collect(),
                    }
                } else {
                    Content::Empty
                };
                let key = c.deck_key(d);
                let others: Vec<&Key> = playing_keys
                    .iter()
                    .filter(|(o, _)| *o != d)
                    .map(|(_, k)| k)
                    .collect();
                let key_ok = key.and_then(|k| {
                    (!others.is_empty()).then(|| others.iter().any(|o| o.compatible(&k)))
                });
                DeckSnap {
                    content,
                    view: shared.deck(d),
                    key,
                    key_ok,
                    semis: c.semis[d],
                    auto: c.auto_cues[d],
                    strip: c.strips[d],
                    trim: c.trim[d],
                    fx: c.fx[d],
                    echo: c.echo[d],
                    slip: c.slip[d],
                    cue_on: c.cue == CueTarget::Deck(d),
                }
            })
            .collect();
        let snap = Snap {
            decks,
            xf: shared.xf(),
            filter: c.filter,
            bpm: shared.bpm(),
            has_cue: c.cue_name.is_some(),
            rec: c.rec.is_some(),
            crowd: c.crowd.is_some(),
            live_url: c
                .spotify_live
                .as_ref()
                .map(|l| l.snapshot().url)
                .filter(|u| !u.is_empty()),
            link: c.link.as_ref().map(|_| c.link_peers),
            crates: c.crates.iter().map(|k| k.name.clone()).collect(),
            lib_len: c.library.len(),
            scanning: c.scanning,
            mixing: c.mixing.is_some(),
            loop_size: c.loop_size,
        };
        // Bibliothèque : recalculée quand la recherche change, sinon toutes les 2 s.
        let key = (
            self.query.clone(),
            self.sort,
            c.library.len(),
            c.crates.len(),
        );
        if key != self.rows_key || self.rows_at.elapsed() > Duration::from_secs(2) {
            let hits = c.browse(&self.query, self.sort, &shared);
            let target = (self.sort == Sort::Suggest)
                .then(|| c.mix_target(&shared).map(|(_, t)| t))
                .flatten();
            self.rows = hits
                .iter()
                .map(|&i| {
                    let e = &c.library[i];
                    Row {
                        path: e.path.clone(),
                        name: e.name.clone(),
                        folder: e.folder.clone(),
                        bpm: e.bpm(),
                        key: e.key().map(str::to_string),
                        secs: e.meta.as_ref().and_then(|m| m.secs),
                        played: c.tracklist.contains(&e.path),
                        loaded: c.media.iter().flatten().any(|m| m.path == e.path),
                        score: target.as_ref().and_then(|t| crate::library::score(e, t)),
                    }
                })
                .collect();
            self.rows_key = key;
            self.rows_at = Instant::now();
        }
        snap
    }

    fn apply(&mut self, acts: Acts, ctx: &egui::Context) {
        if !acts.ops.is_empty() {
            let mut c = self.ctl.lock().unwrap();
            for f in acts.ops {
                f(&mut c, &self.shared);
            }
        }
        for line in acts.lines {
            if exec(&line, &self.ctl, &self.tx, &self.shared) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for Gui {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump();
        let snap = self.snapshot();
        let mut acts = Acts::default();
        let bar = egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(12, 6));
        egui::Panel::top("barre")
            .exact_size(46.0)
            .frame(bar)
            .show(ui, |ui| self.top_bar(ui, &snap, &mut acts));
        egui::Panel::bottom("console")
            .exact_size(104.0)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ui, |ui| self.console(ui, &mut acts));
        egui::Panel::bottom("bibliotheque")
            .resizable(true)
            .default_size(190.0)
            .min_size(110.0)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| self.library(ui, &snap, &mut acts));
        egui::Panel::top("ondes")
            .exact_size(168.0)
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| self.waves(ui, &snap, &mut acts));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| self.decks_and_mixer(ui, &snap, &mut acts));
        // Roll relâché (bouton lâché n'importe où).
        if let Some(d) = self.rolling
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.rolling = None;
            acts.op(move |c, sh| c.roll(d, 0.0, sh));
        }
        self.apply(acts, &ctx);
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

// ─── Barre du haut ──────────────────────────────────────────────────────────

impl Gui {
    fn top_bar(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal_centered(|ui| {
            ui.label(RichText::new("PLATINE").size(20.0).strong().color(DECK[0]));
            ui.add_space(18.0);
            ui.label(
                RichText::new(format!("{:.1}", s.bpm))
                    .size(24.0)
                    .strong()
                    .monospace(),
            );
            ui.label(RichText::new("BPM").color(DIM));
            if ui
                .add(pill("TAP", false, DIM))
                .on_hover_text("4 frappes en rythme : tempo et calage")
                .clicked()
            {
                acts.cmd("tap");
            }
            ui.add_space(12.0);
            meter_h(ui, self.master.0, 140.0);
            meter_h(ui, self.master.1, 140.0);
            let lim = self.limiter;
            ui.label(
                RichText::new(if lim > 0.5 {
                    format!("LIM {lim:.1} dB")
                } else {
                    "LIM".into()
                })
                .small()
                .color(if lim > 3.0 {
                    RED
                } else if lim > 0.5 {
                    ORANGE
                } else {
                    DIM
                }),
            );
            ui.add_space(12.0);
            if let Some(n) = s.link {
                ui.label(RichText::new(format!("LINK ⏺ {n}")).color(GREEN));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(crate::session::clock_now())
                        .monospace()
                        .color(DIM),
                );
                if ui
                    .add(pill("⏺ REC", s.rec, RED))
                    .on_hover_text("Enregistrer tout ce qui sort (avec chapitres)")
                    .clicked()
                {
                    acts.cmd(if s.rec { "rec off" } else { "rec on" });
                }
                if ui
                    .add(pill("DEMANDES", s.crowd, VIOLET))
                    .on_hover_text(
                        "Page des demandes du public (réseau local, QR code dans le journal)",
                    )
                    .clicked()
                {
                    acts.cmd(if s.crowd {
                        "demandes off"
                    } else {
                        "demandes on"
                    });
                }
                let live = s.live_url.is_some();
                if ui
                    .add(pill("SPOTIFY LIVE", live, GREEN))
                    .on_hover_text(
                        s.live_url
                            .clone()
                            .unwrap_or_else(|| "Playlist de la soirée remplie en direct".into()),
                    )
                    .clicked()
                {
                    acts.cmd(if live {
                        "spotify live ?"
                    } else {
                        "spotify live"
                    });
                }
                if ui.add(pill("BILAN", false, DIM)).clicked() {
                    acts.cmd("bilan");
                }
            });
        });
    }

    // ─── Formes d'onde ──────────────────────────────────────────────────────

    fn waves(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        let h = (full.height() - 6.0) / 2.0;
        for (row, d) in [self.left, self.right].into_iter().enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(full.left(), full.top() + row as f32 * (h + 6.0)),
                Vec2::new(full.width(), h),
            );
            self.wave_row(ui, r, d, &s.decks[d], acts);
        }
        ui.allocate_rect(full, Sense::hover());
    }

    fn wave_row(&mut self, ui: &mut Ui, r: Rect, d: usize, ds: &DeckSnap, acts: &mut Acts) {
        let p = ui.painter_at(r);
        p.rect_filled(r, CornerRadius::same(8), PANEL);
        let tag = Rect::from_min_size(r.min, Vec2::new(28.0, r.height()));
        p.rect_filled(
            tag,
            CornerRadius {
                nw: 8,
                sw: 8,
                ne: 0,
                se: 0,
            },
            DECK[d].gamma_multiply(0.35),
        );
        p.text(
            tag.center(),
            Align2::CENTER_CENTER,
            deck_letter(d),
            FontId::proportional(18.0),
            DECK[d],
        );
        let inner = Rect::from_min_max(
            Pos2::new(tag.right() + 6.0, r.top() + 4.0),
            Pos2::new(r.right() - 6.0, r.bottom() - 4.0),
        );
        let Content::Track(t) = &ds.content else {
            let msg = match &ds.content {
                Content::Set { name, .. } => format!("set {name} — codé en direct"),
                Content::Input { .. } => "entrée audio en direct".to_string(),
                _ => "glisse un morceau ici depuis la bibliothèque".to_string(),
            };
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(14.0),
                DIM,
            );
            let resp = ui.interact(r, ui.scope_id().with(("onde", d)), Sense::hover());
            drop_track(&resp, d, acts);
            return;
        };
        let Some(w) = t.wave.as_ref() else {
            p.text(
                inner.center(),
                Align2::CENTER_CENTER,
                if t.loading {
                    "analyse du morceau…"
                } else {
                    ""
                },
                FontId::proportional(14.0),
                DIM,
            );
            return;
        };
        let over = Rect::from_min_size(inner.min, Vec2::new(inner.width(), 18.0));
        let zoom = Rect::from_min_max(Pos2::new(inner.left(), over.bottom() + 4.0), inner.max);
        self.draw_overview(&p, over, d, t, w, ds.view.secs);
        draw_zoom(&p, zoom, t, w, ds);
        // Clic sur l'aperçu : on y va.
        let resp = ui.interact(over, ui.scope_id().with(("apercu", d)), Sense::click());
        if let Some(pos) = resp.interact_pointer_pos()
            && resp.clicked()
            && t.secs > 0.0
        {
            let secs = ((pos.x - over.left()) / over.width()).clamp(0.0, 1.0) as f64 * t.secs;
            acts.op(move |c, _| c.deck_cmd(d, DeckOp::Seek(secs)));
        }
        let zr = ui.interact(zoom, ui.scope_id().with(("zoom", d)), Sense::hover());
        drop_track(&zr, d, acts);
    }

    fn draw_overview(
        &mut self,
        p: &egui::Painter,
        r: Rect,
        d: usize,
        t: &TrackSnap,
        w: &Wave,
        secs: f64,
    ) {
        let cols = (r.width() / 2.0).max(1.0) as usize;
        let stale =
            !matches!(&self.overview[d], Some((path, n, _)) if *path == t.path && *n == cols);
        if stale && t.secs > 0.0 {
            let v = (0..cols)
                .map(|c| {
                    let (t0, t1) = (
                        t.secs * c as f64 / cols as f64,
                        t.secs * (c + 1) as f64 / cols as f64,
                    );
                    w.span(t0, t1)
                        .map(|(lv, mix)| (lv, band(lv, mix)))
                        .unwrap_or((0.0, DIM))
                })
                .collect();
            self.overview[d] = Some((t.path.clone(), cols, v));
        }
        let Some((_, _, v)) = &self.overview[d] else {
            return;
        };
        // Fond des sections : breaks en bleu, intro et outro en gris.
        if let Some(parts) = &t.parts {
            for sct in &parts.sections {
                let color = match sct.part {
                    Part::Break => Some(Color32::from_rgb(18, 40, 78)),
                    Part::Intro | Part::Outro => Some(Color32::from_rgb(34, 36, 46)),
                    _ => None,
                };
                if let Some(color) = color {
                    let x0 = r.left()
                        + (t.meta.secs_at(sct.bar as f64 * 4.0) / t.secs) as f32 * r.width();
                    let x1 = r.left()
                        + (t.meta.secs_at((sct.bar + sct.bars) as f64 * 4.0) / t.secs) as f32
                            * r.width();
                    p.rect_filled(
                        Rect::from_x_y_ranges(x0..=x1, r.y_range()),
                        CornerRadius::ZERO,
                        color,
                    );
                }
            }
        }
        let head = (secs / t.secs.max(1e-9)) as f32;
        for (c, (lv, col)) in v.iter().enumerate() {
            let x = r.left() + c as f32 * 2.0;
            let hh = (lv * r.height()).max(1.0);
            let col = if (c as f32 / v.len() as f32) < head {
                col.gamma_multiply(0.4)
            } else {
                *col
            };
            p.rect_filled(
                Rect::from_min_size(Pos2::new(x, r.bottom() - hh), Vec2::new(1.5, hh)),
                CornerRadius::ZERO,
                col,
            );
        }
        let x = r.left() + head.clamp(0.0, 1.0) * r.width();
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(2.0, Color32::WHITE),
        );
        let cue = r.left() + (t.meta.cue / t.secs) as f32 * r.width();
        p.line_segment(
            [Pos2::new(cue, r.top()), Pos2::new(cue, r.bottom())],
            Stroke::new(1.5, ORANGE),
        );
    }
}

/// Couleur d'une colonne : basses en rouge, médiums en ambre, aigus en bleu.
fn band(level: f32, mix: [f32; 3]) -> Color32 {
    const RGB: [[f32; 3]; 3] = [
        [255.0, 60.0, 40.0],
        [255.0, 190.0, 50.0],
        [90.0, 190.0, 255.0],
    ];
    let k = 0.45 + 0.55 * level;
    let ch = |i: usize| {
        ((mix[0] * RGB[0][i] + mix[1] * RGB[1][i] + mix[2] * RGB[2][i]) * k).min(255.0) as u8
    };
    Color32::from_rgb(ch(0), ch(1), ch(2))
}

/// Forme d'onde défilante : 8 temps autour de la tête de lecture, grille, cues et sections.
fn draw_zoom(p: &egui::Painter, r: Rect, t: &TrackSnap, w: &Wave, ds: &DeckSnap) {
    let spb = 60.0 / t.meta.bpm.max(1.0);
    let win = 8.0 * spb;
    let from = ds.view.secs - win / 2.0;
    let x_of = |secs: f64| r.left() + ((secs - from) / win) as f32 * r.width();
    // Grille : temps en gris, premier temps de chaque mesure plus clair, débuts de section en couleur.
    let b0 = ((from - t.meta.first_beat) / spb).ceil() as i64;
    for b in b0..b0 + 10 {
        let secs = t.meta.first_beat + b as f64 * spb;
        let x = x_of(secs);
        if x < r.left() || x > r.right() {
            continue;
        }
        let bar_start = b.rem_euclid(4) == 0;
        let section = if bar_start {
            t.parts.as_ref().and_then(|s| s.starts((b / 4) as u32))
        } else {
            None
        };
        let color = match section {
            Some(Part::Break) => BLUE,
            Some(Part::Drop | Part::Main) => VIOLET,
            Some(Part::Intro | Part::Outro) => Color32::from_rgb(200, 190, 60),
            None if bar_start => Color32::from_rgb(90, 94, 110),
            None => Color32::from_rgb(44, 47, 58),
        };
        p.line_segment(
            [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
            Stroke::new(if section.is_some() { 2.0 } else { 1.0 }, color),
        );
        if let Some(part) = section {
            p.text(
                Pos2::new(x + 3.0, r.top() + 2.0),
                Align2::LEFT_TOP,
                part.label().to_uppercase(),
                FontId::proportional(10.0),
                color,
            );
        }
    }
    let cols = (r.width() / 2.0) as usize;
    let mid = r.center().y;
    for c in 0..cols {
        let t0 = from + win * c as f64 / cols as f64;
        let t1 = from + win * (c + 1) as f64 / cols as f64;
        if let Some((lv, mix)) = w.span(t0, t1) {
            let hh = (lv * r.height() * 0.46).max(0.5);
            let col = band(lv, mix);
            let col = if t1 < ds.view.secs {
                col.gamma_multiply(0.55)
            } else {
                col
            };
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(r.left() + c as f32 * 2.0, mid - hh),
                    Pos2::new(r.left() + c as f32 * 2.0 + 1.6, mid + hh),
                ),
                CornerRadius::ZERO,
                col,
            );
        }
    }
    // Cues : point de cue (orange), hot cues (vert), cues automatiques (turquoise).
    let mark = |secs: f64, label: String, color: Color32| {
        let x = x_of(secs);
        if x >= r.left() && x <= r.right() {
            p.line_segment(
                [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
                Stroke::new(1.5, color),
            );
            let tag = Rect::from_min_size(Pos2::new(x, r.bottom() - 14.0), Vec2::new(14.0, 14.0));
            p.rect_filled(tag, CornerRadius::same(3), color);
            p.text(
                tag.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.0),
                Color32::BLACK,
            );
        }
    };
    mark(t.meta.cue, "C".into(), ORANGE);
    for i in 0..8 {
        match (t.meta.hot[i], ds.auto[i]) {
            (Some(secs), _) => mark(secs, (i + 1).to_string(), GREEN),
            (None, Some((secs, _))) => mark(secs, (i + 1).to_string(), TEAL),
            _ => {}
        }
    }
    let x = r.center().x;
    p.line_segment(
        [Pos2::new(x, r.top()), Pos2::new(x, r.bottom())],
        Stroke::new(2.0, Color32::WHITE),
    );
}

/// Un morceau lâché depuis la bibliothèque sur cette zone : chargé sur le deck.
fn drop_track(resp: &egui::Response, d: usize, acts: &mut Acts) {
    if resp.dnd_hover_payload::<PathBuf>().is_some() {
        resp.ctx
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, resp.id))
            .rect_stroke(
                resp.rect,
                CornerRadius::same(8),
                Stroke::new(2.0, DECK[d]),
                StrokeKind::Inside,
            );
    }
    if let Some(path) = resp.dnd_release_payload::<PathBuf>() {
        let path = (*path).clone();
        acts.op(move |c, sh| {
            if let Err(e) = c.load_checked(d, &path, sh, false) {
                say(format!("  ✗ {e}"));
            }
        });
    }
}

// ─── Decks et table de mixage ──────────────────────────────────────────────

impl Gui {
    fn decks_and_mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        let full = ui.available_rect_before_wrap();
        let mix_w = 330.0f32.min(full.width() * 0.27);
        let deck_w = (full.width() - mix_w - 16.0) / 2.0;
        let left = Rect::from_min_size(full.min, Vec2::new(deck_w, full.height()));
        let mixer = Rect::from_min_size(
            Pos2::new(left.right() + 8.0, full.top()),
            Vec2::new(mix_w, full.height()),
        );
        let right = Rect::from_min_size(
            Pos2::new(mixer.right() + 8.0, full.top()),
            Vec2::new(deck_w, full.height()),
        );
        let (l, r) = (self.left, self.right);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            self.deck(ui, l, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(mixer), |ui| {
            self.mixer(ui, s, acts)
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            self.deck(ui, r, s, acts)
        });
        ui.allocate_rect(full, Sense::hover());
    }

    fn deck(&mut self, ui: &mut Ui, d: usize, s: &Snap, acts: &mut Acts) {
        let ds = &s.decks[d];
        let frame = panel_frame().stroke(Stroke::new(1.0, DECK[d].gamma_multiply(0.35)));
        let resp = frame
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                // En-tête : lettre, titre, choix du deck (A/C ou B/D).
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(deck_letter(d))
                            .size(22.0)
                            .strong()
                            .color(DECK[d]),
                    );
                    let (title, artist) = match &ds.content {
                        Content::Track(t) => {
                            let (a, ti) = crate::now::split_artist(&t.name);
                            (ti.to_string(), a.unwrap_or("").to_string())
                        }
                        Content::Set { name, .. } => (name.clone(), "set .dj".into()),
                        Content::Input { .. } => ("Entrée audio".into(), "en direct".into()),
                        Content::Empty => ("Deck vide".into(), "glisse un morceau ici".into()),
                    };
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(16.0).strong());
                        ui.label(RichText::new(artist).color(DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let other = if d.is_multiple_of(2) { [0, 2] } else { [1, 3] };
                        for o in other.into_iter().rev() {
                            if ui
                                .add(pill(deck_letter(o).to_string().as_str(), o == d, DECK[o]))
                                .on_hover_text("Deck affiché de ce côté")
                                .clicked()
                            {
                                if d.is_multiple_of(2) {
                                    self.left = o;
                                } else {
                                    self.right = o;
                                }
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                match &ds.content {
                    Content::Track(t) => self.track_deck(ui, d, t, ds, s, acts),
                    Content::Set {
                        versions,
                        cursor,
                        tracks,
                        ..
                    } => set_deck(ui, d, *versions, *cursor, tracks, acts),
                    Content::Input { follow } => input_deck(ui, *follow, self.meters[d], acts),
                    Content::Empty => {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("⬇").size(40.0).color(DIM));
                            ui.label(
                                RichText::new(
                                    "Glisse un morceau de la bibliothèque, ou double-clique dessus",
                                )
                                .color(DIM),
                            );
                        });
                    }
                }
            })
            .response;
        let zone = ui.interact(resp.rect, ui.scope_id().with(("deck", d)), Sense::hover());
        drop_track(&zone, d, acts);
    }

    fn track_deck(
        &mut self,
        ui: &mut Ui,
        d: usize,
        t: &TrackSnap,
        ds: &DeckSnap,
        s: &Snap,
        acts: &mut Acts,
    ) {
        let v = ds.view;
        // Infos : tempo, tonalité, temps, phase.
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.1}", v.bpm)).size(26.0).strong().monospace());
            let pct = if t.meta.bpm > 0.0 { (v.bpm as f64 / t.meta.bpm - 1.0) * 100.0 } else { 0.0 };
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{:+.1} %", pct)).small().color(DIM));
                ui.label(RichText::new(format!("{:.1} orig.", t.meta.bpm)).small().color(DIM));
            });
            ui.add_space(8.0);
            if let Some(k) = ds.key {
                let color = match ds.key_ok {
                    Some(true) => GREEN,
                    Some(false) => RED,
                    None => VIOLET,
                };
                let semis = if ds.semis != 0 { format!(" {:+}", ds.semis) } else { String::new() };
                egui::Frame::new().fill(color.gamma_multiply(0.2)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                    ui.label(RichText::new(format!("{}{semis}", k.camelot())).strong().color(color)).on_hover_text("Tonalité entendue (vert : se mixe avec ce qui joue, rouge : risque de fausse note)");
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let left = (t.secs - v.secs).max(0.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                    ui.label(RichText::new(format!("-{}", clock(left))).size(18.0).monospace().color(if left < 30.0 && v.playing { RED } else { TEXT }));
                    ui.label(RichText::new(clock(v.secs)).small().monospace().color(DIM));
                });
                phase_meter(ui, v.phase, v.bpm);
            });
        });
        ui.add_space(6.0);
        // Platine, transport et pitch.
        ui.horizontal(|ui| {
            let size = (ui.available_height() - 180.0).clamp(110.0, 190.0);
            self.platter(ui, d, size, v, t, acts);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                let btn = Vec2::new(70.0, 34.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_sized(btn, big("CUE", v.waiting, ORANGE))
                        .on_hover_text("À l'arrêt : pose le point de cue. En lecture : y revient")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.cue_point(d, sh));
                    }
                    let play = if v.playing { "⏸" } else { "▶" };
                    if ui.add_sized(btn, big(play, v.playing, GREEN)).clicked() {
                        acts.op(move |c, sh| c.play_deck(d, sh));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("SYNC", v.sync, BLUE))
                        .on_hover_text("Tempo et phase calés sur le maître")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.toggle_sync(d, None, sh));
                    }
                    if ui
                        .add_sized(small, pill("KEYLOCK", v.keylock, BLUE))
                        .on_hover_text("Le tempo change sans changer la hauteur")
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_keylock(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(70.0, 26.0);
                    if ui
                        .add_sized(small, pill("KEY SYNC", ds.semis != 0, VIOLET))
                        .on_hover_text("Transpose pour s'accorder avec le morceau qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| c.key_match(d, sh));
                    }
                    if ui
                        .add_sized(small, pill("SLIP", ds.slip, BLUE))
                        .on_hover_text(
                            "En sortant d'une boucle, le morceau reprend où il en serait",
                        )
                        .clicked()
                    {
                        acts.op(move |c, _| c.set_slip(d, None));
                    }
                });
                ui.horizontal(|ui| {
                    let small = Vec2::new(46.0, 24.0);
                    let jump = s.loop_size.max(4.0) * 4.0;
                    if ui
                        .add_sized(small, pill("◀◀", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en arrière"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, -jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("▶▶", false, DIM))
                        .on_hover_text(format!("Saut de {jump} temps en avant"))
                        .clicked()
                    {
                        acts.op(move |c, sh| c.jump(d, jump, sh));
                    }
                    if ui
                        .add_sized(small, pill("MIX", s.mixing, ORANGE))
                        .on_hover_text("Transition automatique vers ce deck depuis celui qui joue")
                        .clicked()
                    {
                        acts.op(move |c, sh| {
                            match c.mix_target(sh).map(|(f, _)| f).filter(|f| *f != d) {
                                Some(from) => {
                                    let bars = c.mix_bars;
                                    c.mix(from, d, bars, sh);
                                }
                                None => say("  MIX : lance d'abord un morceau sur un autre deck"),
                            }
                        });
                    }
                });
            });
            // Pitch.
            let pct = if t.meta.bpm > 0.0 {
                ((v.bpm as f64 / t.meta.bpm - 1.0) * 100.0) as f32
            } else {
                0.0
            };
            if let Some(nv) = vfader(
                ui,
                ui.scope_id().with(("pitch", d)),
                (pct + 8.0) / 16.0,
                Vec2::new(30.0, (ui.available_height() - 180.0).clamp(110.0, 190.0)),
                DECK[d],
                true,
            ) {
                let p = nv * 16.0 - 8.0;
                let sync = v.sync;
                acts.op(move |c, sh| {
                    if sync {
                        c.toggle_sync(d, Some(false), sh);
                    }
                    c.deck_cmd(d, DeckOp::Pitch(p as f64 / 100.0));
                });
            }
        });
        ui.add_space(6.0);
        self.pads(ui, d, t, ds, acts);
    }

    /// Platine : disque qui tourne avec la lecture ; on l'attrape pour pousser, retenir ou se déplacer.
    fn platter(
        &mut self,
        ui: &mut Ui,
        d: usize,
        size: f32,
        v: DeckView,
        t: &TrackSnap,
        acts: &mut Acts,
    ) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::drag());
        let p = ui.painter_at(rect);
        let c = rect.center();
        let r = size / 2.0 - 2.0;
        p.circle_filled(c, r, Color32::from_rgb(16, 17, 21));
        for k in 1..7 {
            p.circle_stroke(
                c,
                r * (0.42 + k as f32 * 0.08),
                Stroke::new(1.0, Color32::from_rgb(28, 30, 36)),
            );
        }
        // Anneau de progression.
        if t.secs > 0.0 {
            let frac = (v.secs / t.secs).clamp(0.0, 1.0) as f32;
            arc(
                &p,
                c,
                r,
                -std::f32::consts::FRAC_PI_2,
                -std::f32::consts::FRAC_PI_2 + frac * std::f32::consts::TAU,
                Stroke::new(4.0, DECK[d]),
            );
        }
        p.circle_filled(c, r * 0.32, DECK[d].gamma_multiply(0.85));
        p.circle_filled(c, 3.0, BG);
        // 33 ⅓ tours par minute.
        let angle =
            (v.secs * 33.333 / 60.0 * std::f64::consts::TAU) as f32 - std::f32::consts::FRAC_PI_2;
        let dir = Vec2::new(angle.cos(), angle.sin());
        p.line_segment(
            [c + dir * r * 0.34, c + dir * r * 0.95],
            Stroke::new(3.0, Color32::WHITE),
        );
        if resp.dragged()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let a = (pos.y - c.y).atan2(pos.x - c.x);
            if let Some(prev) = self.jog[d] {
                let mut delta = a - prev;
                if delta > std::f32::consts::PI {
                    delta -= std::f32::consts::TAU;
                } else if delta < -std::f32::consts::PI {
                    delta += std::f32::consts::TAU;
                }
                let steps = (delta.to_degrees() / 3.0).round() as i32;
                if steps != 0 {
                    acts.op(move |c, sh| c.jog(d, steps, sh));
                    self.jog[d] = Some(a);
                }
            } else {
                self.jog[d] = Some(a);
            }
        } else {
            self.jog[d] = None;
        }
        resp.on_hover_text(
            "Attrape le disque : en lecture, pousse ou retient ; à l'arrêt, avance ou recule",
        );
    }

    fn pads(&mut self, ui: &mut Ui, d: usize, t: &TrackSnap, ds: &DeckSnap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            for (m, label) in [
                (PadMode::Hot, "HOT CUE"),
                (PadMode::Loop, "LOOP"),
                (PadMode::Roll, "ROLL"),
                (PadMode::Fx, "FX"),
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

    fn mixer(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        panel_frame().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.vertical_centered(|ui| ui.label(RichText::new("MIXER").small().strong().color(DIM)));
            let strips_h = ui.available_height() - 70.0;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 40.0) / 2.0;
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

    fn strip(&mut self, ui: &mut Ui, d: usize, ds: &DeckSnap, s: &Snap, acts: &mut Acts) {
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

    fn library(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("BIBLIOTHÈQUE").strong().color(DIM));
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("🔍 titre, artiste, dossier…  (@liste)")
                    .desired_width(320.0),
            );
            if !self.query.is_empty() && ui.small_button("×").clicked() {
                self.query.clear();
            }
            egui::ComboBox::from_id_salt("tri")
                .selected_text(format!("tri : {}", self.sort.label()))
                .show_ui(ui, |ui| {
                    for so in [Sort::Name, Sort::Bpm, Sort::Key, Sort::Suggest] {
                        ui.selectable_value(&mut self.sort, so, so.label());
                    }
                });
            let n = self.rows.len();
            ui.label(
                RichText::new(if s.scanning {
                    "lecture du dossier…".to_string()
                } else {
                    format!("{n} / {}", s.lib_len)
                })
                .color(DIM),
            );
        });
        ui.horizontal_top(|ui| {
            // Listes à gauche.
            ui.allocate_ui(Vec2::new(170.0, ui.available_height()), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("listes")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        if ui
                            .selectable_label(
                                self.query.is_empty() && self.sort != Sort::Suggest,
                                "♪ Tous les morceaux",
                            )
                            .clicked()
                        {
                            self.query.clear();
                            self.sort = Sort::Name;
                        }
                        if ui
                            .selectable_label(self.sort == Sort::Suggest, "★ Suggestions")
                            .on_hover_text("Ce qui se mixe le mieux après le morceau qui joue")
                            .clicked()
                        {
                            self.sort = Sort::Suggest;
                        }
                        ui.separator();
                        for name in &s.crates {
                            let q = format!("@{name}");
                            if ui
                                .selectable_label(self.query.trim() == q, format!("☰ {name}"))
                                .clicked()
                            {
                                self.query = q;
                            }
                        }
                    });
            });
            ui.separator();
            ui.vertical(|ui| self.track_table(ui, s, acts));
        });
    }

    fn track_table(&mut self, ui: &mut Ui, s: &Snap, acts: &mut Acts) {
        const ROW: f32 = 22.0;
        if s.lib_len == 0 && !s.scanning {
            ui.add_space(12.0);
            ui.label(RichText::new("Aucun morceau : choisis ton dossier de musique avec `music D:\\mix` dans la ligne de commande.").color(DIM));
            return;
        }
        let w = ui.available_width();
        let name_w = (w - 380.0).max(160.0);
        ui.horizontal(|ui| {
            for (label, width) in [
                ("", 24.0),
                ("BPM", 54.0),
                ("TON", 40.0),
                ("DURÉE", 52.0),
                ("TITRE", name_w),
                ("DOSSIER", 120.0),
            ] {
                cell(
                    ui,
                    width,
                    16.0,
                    label == "BPM",
                    RichText::new(label).small().color(DIM),
                );
            }
        });
        let master = s.bpm as f64;
        let (left, right) = (self.left, self.right);
        egui::ScrollArea::vertical()
            .id_salt("morceaux")
            .auto_shrink([false; 2])
            .show_rows(ui, ROW, self.rows.len(), |ui, range| {
                for i in range {
                    let row = self.rows[i].clone();
                    let selected = self.selected.as_ref() == Some(&row.path);
                    let id = ui.scope_id().with(("morceau", i));
                    let resp = ui
                        .dnd_drag_source(id, row.path.clone(), |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(ROW - 4.0);
                                let mark = match row.score {
                                    Some(sc) if sc >= 0.8 => RichText::new("★★★").color(GREEN),
                                    Some(sc) if sc >= 0.55 => RichText::new("★★☆").color(ORANGE),
                                    Some(_) => RichText::new("★☆☆").color(DIM),
                                    None if row.played => RichText::new("✓").color(DIM),
                                    None => RichText::new(""),
                                };
                                cell(ui, 24.0, ROW - 4.0, false, mark.small());
                                let bpm = row
                                    .bpm
                                    .map(|b| format!("{b:.1}"))
                                    .unwrap_or_else(|| "?".into());
                                let near = row.bpm.is_some_and(|b| {
                                    [b, b * 2.0, b / 2.0]
                                        .iter()
                                        .any(|x| (x / master - 1.0).abs() <= 0.06)
                                });
                                cell(
                                    ui,
                                    54.0,
                                    ROW - 4.0,
                                    true,
                                    RichText::new(bpm).monospace().color(if near {
                                        TEXT
                                    } else {
                                        DIM
                                    }),
                                );
                                cell(
                                    ui,
                                    40.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.key.clone().unwrap_or_default())
                                        .color(VIOLET),
                                );
                                cell(
                                    ui,
                                    52.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(row.secs.map(clock).unwrap_or_default())
                                        .monospace()
                                        .color(DIM),
                                );
                                let color = if row.loaded {
                                    DECK[0]
                                } else if row.played {
                                    DIM
                                } else {
                                    TEXT
                                };
                                cell(
                                    ui,
                                    name_w,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(&row.name).color(color),
                                );
                                cell(
                                    ui,
                                    120.0,
                                    ROW - 4.0,
                                    false,
                                    RichText::new(&row.folder).small().color(DIM),
                                );
                            })
                        })
                        .response;
                    if selected {
                        ui.painter().rect_filled(
                            resp.rect,
                            CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(70, 120, 220, 40),
                        );
                    }
                    let click = ui.interact(resp.rect, id.with("clic"), Sense::click());
                    if click.clicked() {
                        self.selected = Some(row.path.clone());
                    }
                    let load = |d: usize, acts: &mut Acts| {
                        let path = row.path.clone();
                        acts.op(move |c, sh| {
                            if let Err(e) = c.load_checked(d, &path, sh, false) {
                                say(format!("  ✗ {e}"));
                            }
                        });
                    };
                    if click.double_clicked() {
                        let path = row.path.clone();
                        acts.op(move |c, sh| match c.free_deck(sh) {
                            Some(d) => {
                                if let Err(e) = c.load_checked(d, &path, sh, false) {
                                    say(format!("  ✗ {e}"));
                                }
                            }
                            None => {
                                say("  aucun deck libre : glisse le morceau sur un deck à l'arrêt")
                            }
                        });
                    }
                    click.context_menu(|ui| {
                        if ui
                            .button(format!("Charger sur {}", deck_letter(left)))
                            .clicked()
                        {
                            load(left, acts);
                            ui.close();
                        }
                        if ui
                            .button(format!("Charger sur {}", deck_letter(right)))
                            .clicked()
                        {
                            load(right, acts);
                            ui.close();
                        }
                    });
                }
            });
    }

    // ─── Journal et ligne de commande ───────────────────────────────────────

    fn console(&mut self, ui: &mut Ui, acts: &mut Acts) {
        let input_h = 28.0;
        egui::ScrollArea::vertical()
            .id_salt("journal")
            .stick_to_bottom(true)
            .auto_shrink([false; 2])
            .max_height(ui.available_height() - input_h - 6.0)
            .show(ui, |ui| {
                for l in &self.log {
                    let color = if l.contains('✗') {
                        RED
                    } else if l.contains('✓') || l.contains('♪') {
                        GREEN
                    } else if l.starts_with('>') {
                        DECK[0]
                    } else {
                        Color32::from_rgb(170, 175, 190)
                    };
                    ui.label(RichText::new(l).monospace().size(12.0).color(color));
                }
            });
        ui.horizontal(|ui| {
            ui.label(RichText::new("›").strong().color(DECK[0]));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .hint_text("commande (help, load b 3, mix a b 16, demandes on…)")
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            if resp.has_focus() {
                let (up, down) = ui.input(|i| {
                    (
                        i.key_pressed(egui::Key::ArrowUp),
                        i.key_pressed(egui::Key::ArrowDown),
                    )
                });
                if up && !self.history.is_empty() {
                    let i = self
                        .hist
                        .map_or(self.history.len() - 1, |h| h.saturating_sub(1));
                    self.hist = Some(i);
                    self.input = self.history[i].clone();
                }
                if down && let Some(h) = self.hist {
                    if h + 1 < self.history.len() {
                        self.hist = Some(h + 1);
                        self.input = self.history[h + 1].clone();
                    } else {
                        self.hist = None;
                        self.input.clear();
                    }
                }
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let line = self.input.trim().to_string();
                if !line.is_empty() {
                    self.log.push_back(format!("> {line}"));
                    self.history.push(line.clone());
                    acts.cmd(line);
                }
                self.input.clear();
                self.hist = None;
                resp.request_focus();
            }
        });
    }
}

fn set_deck(
    ui: &mut Ui,
    d: usize,
    versions: usize,
    cursor: usize,
    tracks: &[(String, bool)],
    acts: &mut Acts,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("version {} / {}", cursor + 1, versions.max(1))).color(DIM));
        if ui
            .add(pill("◀ back", false, DIM))
            .on_hover_text("Version précédente du fichier")
            .clicked()
        {
            acts.cmd("back");
        }
        if ui.add(pill("fwd ▶", false, DIM)).clicked() {
            acts.cmd("fwd");
        }
        if ui.add(pill("▶ play", false, GREEN)).clicked() {
            acts.cmd("play");
        }
        if ui.add(pill("■ stop", false, RED)).clicked() {
            acts.cmd("stop");
        }
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new("Pistes (clic : coupe / rétablit)")
            .small()
            .color(DIM),
    );
    ui.horizontal_wrapped(|ui| {
        for (name, muted) in tracks {
            let short = name.split_once('.').map_or(name.as_str(), |(_, n)| n);
            if ui.add(pill(short, !*muted, DECK[d])).clicked() {
                acts.cmd(format!("{} {name}", if *muted { "unmute" } else { "mute" }));
            }
        }
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "Modifie le fichier .dj et sauvegarde : le changement tombe sur la mesure suivante.",
        )
        .small()
        .color(DIM),
    );
}

fn input_deck(ui: &mut Ui, follow: bool, level: f32, acts: &mut Acts) {
    ui.label(
        RichText::new("Le son de l'entrée passe par la tranche : volume, EQ, filtre, crossfader.")
            .color(DIM),
    );
    ui.add_space(6.0);
    meter_h(ui, level, ui.available_width().min(320.0));
    ui.add_space(6.0);
    if ui
        .add(pill("FOLLOW", follow, BLUE))
        .on_hover_text("Le set suit le tempo de l'entrée (réanalysé toutes les 2 s)")
        .clicked()
    {
        acts.cmd(if follow { "follow off" } else { "follow" });
    }
}

// ─── Petits éléments dessinés ───────────────────────────────────────────────

/// Case de tableau de largeur fixe, texte calé à gauche (ou à droite pour les nombres), coupé s'il déborde.
fn cell(ui: &mut Ui, w: f32, h: f32, right: bool, text: RichText) {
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

fn beats_txt(b: f32) -> String {
    if b >= 1.0 {
        format!("{b}")
    } else {
        format!("1/{}", (1.0 / b).round())
    }
}

/// Bouton arrondi, allumé ou non.
fn pill(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(12.0)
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
fn big(text: &str, on: bool, color: Color32) -> egui::Button<'static> {
    let txt = RichText::new(text.to_string())
        .strong()
        .size(18.0)
        .color(if on { Color32::BLACK } else { color });
    egui::Button::new(txt)
        .fill(if on { color } else { PANEL2 })
        .stroke(Stroke::new(2.0, color))
        .corner_radius(CornerRadius::same(8))
}

fn pad_button(ui: &mut Ui, size: Vec2, label: &str, color: Color32, lit: bool) -> egui::Response {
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

fn arc(p: &egui::Painter, c: Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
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
fn knob(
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
fn vfader(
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
fn hfader(ui: &mut Ui, id: egui::Id, value: f32, size: Vec2) -> Option<f32> {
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

fn level_color(v: f32) -> Color32 {
    if v > 0.95 {
        RED
    } else if v > 0.7 {
        ORANGE
    } else {
        GREEN
    }
}

fn meter_v(ui: &mut Ui, v: f32, size: Vec2) {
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

fn meter_h(ui: &mut Ui, v: f32, w: f32) {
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
fn phase_meter(ui: &mut Ui, phase: f32, bpm: f32) {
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

