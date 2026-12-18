//! Interface plein écran du mode live (ratatui) : position, tempo, vumètres
//! par piste, filtre DJ, journal et ligne de commande.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use crate::structure::{Part, Structure};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use crate::engine::{Cmd, Shared};
use crate::engine::{CueTarget, DECKS, SIDE_A, SIDE_B, SLOTS, THRU};
use crate::lang::name_hash;
use crate::lang::MAX_TRACKS;
use crate::library;
use crate::live::deck_letter;
use crate::live::{Control, HELP, exec, say};

const ACCENT: Color = Color::Rgb(255, 176, 0);
const DIM: Color = Color::Rgb(110, 110, 120);
const FLOOR_DB: f32 = -48.0;

struct Ui {
    input: String,
    history: Vec<String>,
    hist: Option<usize>,
    log: VecDeque<String>,
    meters: [f32; SLOTS],
    master: (f32, f32),
    hits: [u32; SLOTS],
    flash: [Option<Instant>; SLOTS],
    cpu: f32,
    limiter: f32,
    /// Bibliothèque ouverte (Tab) : la saisie devient une recherche.
    browser: bool,
    query: String,
    sel: usize,
    sort: library::Sort,
    /// Deck actif pour les raccourcis Alt+… (Alt+←/→ pour changer).
    focus: usize,
    /// Roll tenu au clavier (Alt+R) : deck, et dernier appui (répétition automatique).
    roll: Option<(usize, Instant)>,
}

pub fn run(ctl: &Arc<Mutex<Control>>, tx: &Sender<Cmd>, shared: &Arc<Shared>, log_rx: Receiver<String>) -> io::Result<()> {
    let mut term = ratatui::init(); // installe aussi un hook qui restaure le terminal en cas de panique
    let res = ui_loop(&mut term, ctl, tx, shared, log_rx);
    ratatui::restore();
    res
}

fn ui_loop(term: &mut DefaultTerminal, ctl: &Arc<Mutex<Control>>, tx: &Sender<Cmd>, shared: &Arc<Shared>, log_rx: Receiver<String>) -> io::Result<()> {
    let mut ui = Ui {
        input: String::new(),
        history: Vec::new(),
        hist: None,
        log: VecDeque::new(),
        meters: [0.0; SLOTS],
        master: (0.0, 0.0),
        hits: [0; SLOTS],
        flash: [None; SLOTS],
        cpu: 0.0,
        limiter: 0.0,
        browser: false,
        query: String::new(),
        sel: 0,
        sort: library::Sort::Name,
        focus: 1,
        roll: None,
    };
    say("Modifie le fichier et sauvegarde : le changement tombe sur la mesure suivante. F1 = aide.");
    loop {
        while let Ok(m) = log_rx.try_recv() {
            for l in m.lines() {
                ui.log.push_back(l.to_string());
            }
        }
        while ui.log.len() > 500 {
            ui.log.pop_front();
        }
        // Vumètres : crête depuis la dernière image, retombée progressive.
        for i in 0..SLOTS {
            ui.meters[i] = shared.take_track_peak(i).max(ui.meters[i] * 0.8);
            let h = shared.track_hits[i].load(Ordering::Relaxed);
            if h != ui.hits[i] {
                ui.hits[i] = h;
                ui.flash[i] = Some(Instant::now());
            }
        }
        let (l, r) = shared.take_peaks();
        ui.master = (l.max(ui.master.0 * 0.8), r.max(ui.master.1 * 0.8));
        // Charge et limiteur : crête tenue puis retombée douce, lisible à l'œil.
        ui.cpu = shared.take_cpu().max(ui.cpu * 0.95);
        ui.limiter = shared.take_limiter_db().max(ui.limiter * 0.9);

        term.draw(|f| draw(f, &ui, &ctl.lock().unwrap(), shared))?;

        if event::poll(Duration::from_millis(33))?
            && let Event::Key(k) = event::read()?
        {
            if k.kind == KeyEventKind::Release {
                // Roll : s'arrête quand on lâche R.
                if matches!(k.code, KeyCode::Char('r' | 'R')) {
                    release_roll(&mut ui, ctl, shared);
                }
            } else if on_key(k, &mut ui, ctl, tx, shared) {
                return Ok(());
            }
        }
        // Sans évènement de relâchement (certains terminaux) : plus de répétition = touche lâchée.
        if ui.roll.is_some_and(|(_, t)| t.elapsed() > Duration::from_millis(600)) {
            release_roll(&mut ui, ctl, shared);
        }
    }
}

/// Renvoie `true` pour quitter.
fn on_key(k: KeyEvent, ui: &mut Ui, ctl: &Mutex<Control>, tx: &Sender<Cmd>, shared: &Shared) -> bool {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    if k.code == KeyCode::Tab {
        ui.browser = !ui.browser;
        return false;
    }
    if ui.browser && browser_key(k, ui, ctl, shared) {
        return false;
    }
    if deck_key(k, ui, ctl, shared) {
        return false;
    }
    match k.code {
        KeyCode::Char('c' | 'q') if ctrl => return true,
        KeyCode::Char(ch) if alt && track_digit(ch).is_some() => {
            let mut c = ctl.lock().unwrap();
            let i = track_digit(ch).unwrap_or(1) - 1;
            if let Some(name) = c.tracks.get(i).map(|t| t.name.clone()) {
                let on = !c.mutes.contains(&name);
                c.set_mute(&name, on);
            }
        }
        KeyCode::Char(ch) if !ctrl && !alt => {
            ui.input.push(ch);
            ui.hist = None;
        }
        KeyCode::Backspace => {
            ui.input.pop();
        }
        KeyCode::Enter => {
            let line = std::mem::take(&mut ui.input);
            ui.hist = None;
            if !line.trim().is_empty() {
                say(format!("> {line}"));
                if ui.history.last() != Some(&line) {
                    ui.history.push(line.clone());
                }
                if exec(&line, ctl, tx, shared) {
                    return true;
                }
            }
        }
        KeyCode::Esc => {
            if ui.input.is_empty() {
                ctl.lock().unwrap().set_filter(0.0);
            } else {
                ui.input.clear();
            }
        }
        KeyCode::PageUp | KeyCode::PageDown => {
            let mut c = ctl.lock().unwrap();
            let x = ((c.xf + if k.code == KeyCode::PageUp { -0.1 } else { 0.1 }) * 10.0).round() / 10.0;
            c.set_xf(x, 0.0);
        }
        KeyCode::Home => ctl.lock().unwrap().set_xf(0.0, 0.0),
        KeyCode::End => ctl.lock().unwrap().set_xf(1.0, 0.0),
        KeyCode::Left | KeyCode::Right if !ctrl => {
            let mut c = ctl.lock().unwrap();
            let step = if k.code == KeyCode::Left { -0.05 } else { 0.05 };
            let f = ((c.filter + step) * 20.0).round() / 20.0;
            c.set_filter(f);
        }
        KeyCode::Up | KeyCode::Down if !ui.history.is_empty() => {
            let n = ui.history.len();
            let i = match (ui.hist, k.code) {
                (None, KeyCode::Up) => Some(n - 1),
                (Some(i), KeyCode::Up) => Some(i.saturating_sub(1)),
                (Some(i), KeyCode::Down) if i + 1 < n => Some(i + 1),
                _ => None,
            };
            ui.hist = i;
            ui.input = i.map(|i| ui.history[i].clone()).unwrap_or_default();
        }
        KeyCode::F(1) => say(format!("{HELP}\n{KEYS}")),
        KeyCode::F(2) => {
            // Par la commande : le geste passe par le contrôle (et le script du mix le note).
            exec(if shared.playing.load(Ordering::Relaxed) { "stop" } else { "play" }, ctl, tx, shared);
        }
        KeyCode::F(3) => ctl.lock().unwrap().tap(shared),
        KeyCode::F(9) => ctl.lock().unwrap().nudge(-5.0, shared),
        KeyCode::F(10) => ctl.lock().unwrap().nudge(5.0, shared),
        KeyCode::F(n @ 6..=8) => ctl.lock().unwrap().toggle_kill(n as usize - 6),
        KeyCode::F(5) => {
            exec("reload", ctl, tx, shared);
        }
        _ => {}
    }
    false
}

/// Touches de la bibliothèque. Renvoie vrai si la touche a été prise.
/// Les touches de mixage (crossfader, filtre, F-touches) restent actives.
fn browser_key(k: KeyEvent, ui: &mut Ui, ctl: &Mutex<Control>, shared: &Shared) -> bool {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    match k.code {
        KeyCode::Char(ch) if !ctrl && !alt => {
            ui.query.push(ch);
            ui.sel = 0;
        }
        KeyCode::Backspace => {
            ui.query.pop();
            ui.sel = 0;
        }
        KeyCode::Up | KeyCode::Down => {
            let c = ctl.lock().unwrap();
            let n = c.browse(&ui.query, ui.sort, shared).len();
            let step = if ctrl { 10 } else { 1 };
            let cur = ui.sel.min(n.saturating_sub(1));
            ui.sel = if k.code == KeyCode::Up { cur.saturating_sub(step) } else { (cur + step).min(n.saturating_sub(1)) };
        }
        KeyCode::Esc if !ui.query.is_empty() => {
            ui.query.clear();
            ui.sel = 0;
        }
        KeyCode::Esc => ui.browser = false,
        KeyCode::F(4) => ui.sort = ui.sort.next(),
        // Inser : ajoute à la liste en cours ; Suppr : retire de la liste affichée (`@nom`).
        KeyCode::Insert | KeyCode::Delete => {
            let mut c = ctl.lock().unwrap();
            let hits = c.browse(&ui.query, ui.sort, shared);
            let Some(&i) = hits.get(ui.sel.min(hits.len().saturating_sub(1))) else { return true };
            let path = c.library[i].path.clone();
            let viewed = ui.query.strip_prefix('@').map(|q| q.split(' ').next().unwrap_or(q).to_string());
            match (k.code, viewed) {
                (KeyCode::Insert, Some(l)) if !l.is_empty() => c.crate_add(&l, &path),
                (KeyCode::Insert, _) => {
                    let l = c.crate_cur.clone();
                    c.crate_add(&l, &path);
                }
                (_, Some(l)) => c.crate_remove(&l, &path),
                _ => say("  Suppr retire d'une liste : affiche-la d'abord (@nom)"),
            }
        }
        KeyCode::Enter | KeyCode::Left | KeyCode::Right if k.code == KeyCode::Enter || ctrl => {
            let mut c = ctl.lock().unwrap();
            let hits = c.browse(&ui.query, ui.sort, shared);
            let Some(&i) = hits.get(ui.sel.min(hits.len().saturating_sub(1))) else { return true };
            let path = c.library[i].path.clone();
            let deck = match k.code {
                KeyCode::Left => Some(0),
                KeyCode::Right => Some(1),
                _ => c.free_deck(shared),
            };
            match deck {
                Some(d) => {
                    if let Err(e) = c.load_checked(d, &path, shared, false) {
                        say(format!("  ✗ {e}"));
                    }
                }
                None => say("  aucun deck libre : mets un morceau en pause, ou Ctrl+← / Ctrl+→ vers A / B"),
            }
        }
        _ => return false,
    }
    true
}

fn release_roll(ui: &mut Ui, ctl: &Mutex<Control>, shared: &Shared) {
    if let Some((d, _)) = ui.roll.take() {
        ctl.lock().unwrap().roll(d, 0.0, shared);
    }
}

/// Alt+1…9 : chiffre de la rangée du haut, en QWERTY comme en AZERTY (& é " ' ( - è _ ç).
fn track_digit(ch: char) -> Option<usize> {
    match ch {
        '1'..='9' => Some(ch as usize - '0' as usize),
        _ => "&é\"'(-è_ç".chars().position(|c| c == ch).map(|i| i + 1),
    }
}

/// Raccourcis du deck actif (Alt+lettre, Maj+F1…F8), actifs même pendant la saisie.
/// Renvoie vrai si la touche a été prise.
fn deck_key(k: KeyEvent, ui: &mut Ui, ctl: &Mutex<Control>, shared: &Shared) -> bool {
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let shift = k.modifiers.contains(KeyModifiers::SHIFT);
    let mut c = ctl.lock().unwrap();
    let d = ui.focus;
    match k.code {
        // Deck actif : on passe d'un deck occupé à l'autre.
        KeyCode::Left | KeyCode::Right if alt => {
            let step = if k.code == KeyCode::Left { DECKS - 1 } else { 1 };
            let mut n = ui.focus;
            for _ in 0..DECKS {
                n = (n + step) % DECKS;
                if c.occupied(n) {
                    break;
                }
            }
            ui.focus = n;
            say(format!("  deck actif : {} (Alt+P lecture, Alt+C cue, Alt+S sync, Alt+L boucle, Maj+F1…F8 hot cues)", deck_letter(n)));
        }
        KeyCode::Up | KeyCode::Down if alt => {
            let size = c.jump_size;
            c.jump(d, if k.code == KeyCode::Up { size } else { -size }, shared);
        }
        KeyCode::Char(ch) if alt && track_digit(ch).is_none() => match ch.to_ascii_lowercase() {
            'p' => c.play_deck(d, shared),
            'c' => c.cue_point(d, shared),
            's' => c.toggle_sync(d, None, shared),
            'k' => c.set_keylock(d, None),
            'l' => {
                let beats = c.loop_size;
                c.toggle_loop(d, beats, shared);
            }
            'e' => c.toggle_echo(d),
            'o' => c.echo_out(d, shared),
            'b' => c.brake(d, 2.0, shared),
            'g' => c.set_slip(d, None),
            'f' => c.cycle_fx(d),
            'w' => c.spinback(d, 1.0, shared),
            't' => c.key_match(d, shared),
            'm' => match c.mix_target(shared).map(|(f, _)| f).filter(|f| *f != d) {
                Some(from) => {
                    let bars = c.mix_bars;
                    c.mix(from, d, bars, shared);
                }
                None => say("  Alt+M : transition vers le deck actif depuis celui qui joue — choisis le deck qui entre (Alt+←/→)"),
            },
            'r' => match ui.roll {
                // Répétition automatique de la touche tenue : le roll continue.
                Some((rd, _)) => ui.roll = Some((rd, Instant::now())),
                None => {
                    let b = c.roll_size;
                    c.roll(d, b, shared);
                    ui.roll = Some((d, Instant::now()));
                }
            },
            '<' | ',' => c.scale_loop(d, 0.5, shared),
            '>' | '.' => c.scale_loop(d, 2.0, shared),
            'h' => {
                let letter = deck_letter(d).to_ascii_lowercase().to_string();
                c.cue(&letter);
            }
            _ => return false,
        },
        KeyCode::F(n @ 1..=8) if shift && k.modifiers.contains(KeyModifiers::CONTROL) => c.sample(n as usize, 4.0, shared),
        KeyCode::F(n @ 1..=8) if shift => c.hot(d, n as usize, shared),
        KeyCode::F(n @ 1..=8) if k.modifiers.contains(KeyModifiers::CONTROL) => c.pad(n as usize),
        _ => return false,
    }
    true
}

/// Calage des temps sur le maître : un point sur ±1/4 de temps (au centre = calé), et l'écart en ms.
fn phase_meter(phase: f32, bpm: f32) -> Vec<Span<'static>> {
    const W: i32 = 11;
    let pos = ((phase / 0.25).clamp(-1.0, 1.0) * (W / 2) as f32).round() as i32 + W / 2;
    let ms = phase * 60_000.0 / bpm.max(1.0);
    let color = if ms.abs() < 8.0 { Color::LightGreen } else if ms.abs() < 25.0 { Color::Yellow } else { Color::LightRed };
    let rail: String = (0..W).map(|i| if i == pos { '●' } else if i == W / 2 { '┃' } else { '·' }).collect();
    vec![Span::styled(rail, Style::new().fg(color)), Span::styled(format!(" {ms:+4.0}ms "), Style::new().fg(color))]
}

/// Phase du clignotement (deux fois par seconde).
fn blink_on() -> bool {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(true, |d| d.as_millis() % 1000 < 500)
}

/// Couleur d'une tonalité, comparée à celles des morceaux qui jouent (sauf le deck `except`) :
/// vert = se mixe bien (roue de Camelot), rouge = risque de fausse note, violet = rien à comparer.
fn key_color(c: &Control, shared: &Shared, key: Option<crate::key::Key>, except: Option<usize>) -> Color {
    let playing: Vec<crate::key::Key> =
        (0..DECKS).filter(|&d| Some(d) != except && shared.deck(d).playing).filter_map(|d| c.deck_key(d)).collect();
    match key {
        None => DIM,
        Some(_) if playing.is_empty() => Color::LightMagenta,
        Some(k) if playing.iter().any(|p| p.compatible(&k)) => Color::LightGreen,
        Some(_) => Color::LightRed,
    }
}

/// Panneau de la bibliothèque (à la place du journal).
fn draw_browser(f: &mut Frame, area: Rect, ui: &Ui, c: &Control, shared: &Shared) {
    let hits = c.browse(&ui.query, ui.sort, shared);
    let title = format!(
        " bibliothèque{} · {}/{} · tri : {} (F4) · Entrée : deck libre · Ctrl+←/→ : A/B · Inser : → « {} » · @liste · Tab : fermer ",
        ui.query.strip_prefix('@').and_then(|q| c.find_crate(q.split(' ').next().unwrap_or(q))).map(|l| format!(" · liste « {} »", l.name)).unwrap_or_default(),
        hits.len(),
        c.library.len(),
        ui.sort.label(),
        c.crate_cur
    );
    let block = panel(&title);
    let inner = block.inner(area);
    let h = inner.height as usize;
    let mut lines = Vec::new();
    if c.library.is_empty() {
        lines.push(Line::styled(
            if c.scanning { "  lecture du dossier de musique…" } else { "  aucun morceau : `music <dossier>` (Tab pour revenir à la console), ou --music au lancement" },
            Style::new().fg(DIM),
        ));
    }
    let sel = ui.sel.min(hits.len().saturating_sub(1));
    let top = sel.saturating_sub(h / 2).min(hits.len().saturating_sub(h));
    let master = shared.bpm() as f64;
    let target = (ui.sort == library::Sort::Suggest).then(|| c.mix_target(shared).map(|(_, t)| t)).flatten();
    let name_w = (inner.width as usize).saturating_sub(34).clamp(10, 60);
    for (row, &i) in hits.iter().enumerate().skip(top).take(h) {
        let e = &c.library[i];
        let selected = row == sel;
        let base = if selected { Style::new().bg(Color::Rgb(45, 45, 70)) } else { Style::new() };
        let loaded = c.media.iter().flatten().any(|m| m.path == e.path);
        let played = c.tracklist.contains(&e.path);
        let bpm = match e.bpm() {
            // Calable sans trop pitcher : en blanc (à ±6 % du maître, ou du double / de la moitié).
            Some(b) => {
                let near = [b, b * 2.0, b / 2.0].iter().any(|x| (x / master - 1.0).abs() <= 0.06);
                Span::styled(format!("{b:6.1} "), base.fg(if near { Color::White } else { DIM }))
            }
            None => Span::styled("     ? ", base.fg(DIM)),
        };
        let key = Span::styled(format!("{:>3} ", e.key().unwrap_or("")), base.fg(key_color(c, shared, e.meta.as_ref().and_then(|m| m.tonality()), None)));
        let dur = Span::styled(format!("{:>5} ", e.meta.as_ref().and_then(|m| m.secs).map(crate::live::clock).unwrap_or_default()), base.fg(DIM));
        let name = format!("{:<w$.w$}", e.name, w = name_w);
        let name_style = if loaded {
            base.fg(ACCENT)
        } else if played {
            base.fg(DIM)
        } else if selected { base.fg(Color::White).add_modifier(Modifier::BOLD) } else { base.fg(Color::Gray) };
        lines.push(Line::from(vec![
            Span::styled(if selected { "▶ " } else if played { "✓ " } else { "  " }, base.fg(if played && !selected { DIM } else { ACCENT })),
            match target.as_ref().and_then(|t| library::score(e, t)) {
                Some(s) => {
                    let n = ((s * 3.0).round() as usize).min(3);
                    let color = if s >= 0.8 { Color::LightGreen } else if s >= 0.55 { Color::Yellow } else { DIM };
                    Span::styled(format!("{}{} ", "●".repeat(n), "○".repeat(3 - n)), base.fg(color))
                }
                None if target.is_some() => Span::styled("    ", base),
                None => Span::raw(""),
            },
            bpm,
            key,
            dur,
            Span::styled(name, name_style),
            Span::styled(format!(" {}", e.folder), base.fg(DIM)),
        ]));
    }
    f.render_widget(Paragraph::new(lines).block(block), area);
}

const KEYS: &str = "\
Raccourcis : Alt+1…9 mute/démute la piste N · ←/→ filtre DJ · Échap filtre à 0 (ou efface la saisie)
             PgPréc/PgSuiv crossfader ∓0.1 · Début/Fin tout A / tout B
             F3 tap tempo · F9/F10 nudge -/+5 ms · F6/F7/F8 kill basses/médiums/aigus · ↑/↓ historique · F2 play/stop · F5 recharger · Ctrl+C quitter
Deck actif (lettre surlignée, Alt+←/→ pour changer) : Alt+P lecture · Alt+C cue · Alt+S sync · Alt+K keylock · Alt+L boucle · Alt+H casque · Alt+E écho · Alt+O echo out · Alt+B frein · Alt+R roll (tenu) · Alt+G slip · Alt+F gate/flanger · Alt+W spinback · Ctrl+F1…F8 pads · Ctrl+Maj+F1…F8 sampler (4 mesures) · Alt+M transition vers le deck actif · Alt+T key sync
             Alt+↑/↓ saut avant / arrière (en boucle : déplace la boucle) · Alt+< / Alt+> boucle ÷2 / ×2 · Maj+F1…F8 hot cues
Bibliothèque : Tab ouvre / ferme · tape pour chercher (@nom : une liste) · ↑/↓ choisir · Entrée charge sur un deck libre · Ctrl+←/→ sur A / B
             F4 tri (nom, tempo, tonalité, suggestions) · Inser ajoute à la liste en cours · Suppr retire de la liste affichée";

fn draw(f: &mut Frame, ui: &Ui, c: &Control, shared: &Shared) {
    let n = track_rows(c);
    let [head, tracks, log, input, foot] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(n + 4),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_header(f, head, ui, c, shared);
    draw_tracks(f, tracks, ui, c, shared);

    // Bibliothèque ouverte : elle prend la place du journal, qui garde sa dernière ligne.
    let log = if ui.browser {
        let [lib, last] = Layout::vertical([Constraint::Min(3), Constraint::Length(3)]).areas(log);
        draw_browser(f, lib, ui, c, shared);
        last
    } else {
        log
    };
    let block = panel(" journal ");
    let inner = block.inner(log);
    let visible = inner.height as usize;
    let lines: Vec<Line> = ui
        .log
        .iter()
        .skip(ui.log.len().saturating_sub(visible))
        .map(|l| {
            let color = if l.contains('✗') {
                Color::LightRed
            } else if l.contains('✓') || l.contains('▶') {
                Color::LightGreen
            } else if l.starts_with('>') {
                ACCENT
            } else {
                Color::Gray
            };
            Line::styled(l.clone(), Style::new().fg(color))
        })
        .collect();
    f.render_widget(Paragraph::new(lines).block(block), log);

    let (mark, text, title) = if ui.browser { ("⌕ ", ui.query.as_str(), " recherche (Échap : effacer) ") } else { ("> ", ui.input.as_str(), " commande ") };
    let prompt = Line::from(vec![Span::styled(mark, Style::new().fg(ACCENT)), Span::raw(text), Span::styled("█", Style::new().fg(DIM))]);
    f.render_widget(Paragraph::new(prompt).block(panel(title)), input);
    f.render_widget(
        Paragraph::new(Line::styled(
            " Entrée · Alt+1-9 mute · ←/→ filtre · F3 tap · F9/F10 nudge · F6-F8 kill B/M/A · F1 aide · F2 play/stop · F5 recharger · Ctrl+C quitter",
            Style::new().fg(DIM),
        )),
        foot,
    );
}

fn panel(title: &str) -> Block<'_> {
    Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(DIM)).title(Span::styled(title, Style::new().fg(Color::White)))
}

fn draw_header(f: &mut Frame, area: Rect, ui: &Ui, c: &Control, shared: &Shared) {
    let playing = shared.playing.load(Ordering::Relaxed);
    let running = shared.running.load(Ordering::Relaxed);
    let pos = shared.pos_now();
    let (bar, beat) = (pos.floor() as i64 + 1, (pos.fract() * 4.0).floor() as usize);
    let mut l1 = vec![
        Span::styled(if playing { " ▶ " } else { " ■ " }, Style::new().fg(if playing { Color::LightGreen } else { Color::LightRed }).add_modifier(Modifier::BOLD)),
        Span::styled(format!("mesure {bar:>4}  "), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)),
    ];
    for b in 0..4 {
        let on = running && b == beat;
        l1.push(Span::styled(if on { "■ " } else { "□ " }, Style::new().fg(if on { ACCENT } else { DIM })));
    }
    l1.push(Span::styled(format!("   {:6.1} bpm", shared.bpm()), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)));
    if c.external {
        l1.push(Span::styled(" (MIDI)", Style::new().fg(DIM)));
    }
    if c.link.is_some() {
        let (txt, color) = if c.link_peers > 0 { (format!(" Link ● {}", c.link_peers), Color::LightGreen) } else { (" Link ○".to_string(), DIM) };
        l1.push(Span::styled(txt, Style::new().fg(color).add_modifier(Modifier::BOLD)));
    }
    l1.push(Span::styled("    filtre ", Style::new().fg(DIM)));
    l1.extend(filter_knob(c.filter));
    l1.push(Span::styled("    EQ ", Style::new().fg(DIM)));
    for (b, label) in ["B", "M", "A"].iter().enumerate() {
        let g = c.eq[b];
        let (txt, color) = if g < 0.01 {
            (format!("{label}✕ "), Color::LightRed)
        } else if (g - 1.0).abs() < 0.01 {
            (format!("{label}  "), DIM)
        } else {
            (format!("{label}{:.0}% ", g * 100.0), ACCENT)
        };
        l1.push(Span::styled(txt, Style::new().fg(color).add_modifier(Modifier::BOLD)));
    }
    let version = match c.current() {
        Some(d) if !d.history.is_empty() => format!("v{}/{}  ·  ", d.cursor + 1, d.history.len()),
        _ => String::new(),
    };
    let mut l2 = Vec::new();
    if c.dual() {
        // Crossfader : position réelle (suit les fondus automatiques).
        let xf = shared.xf();
        const W: usize = 17;
        let knob = (xf * (W - 1) as f32).round() as usize;
        let rail: String = (0..W).map(|i| if i == knob { '●' } else if i == W / 2 { '┼' } else { '─' }).collect();
        l2.push(Span::styled(" A ", Style::new().fg(if xf < 0.5 { ACCENT } else { DIM }).add_modifier(Modifier::BOLD)));
        l2.push(Span::styled(rail, Style::new().fg(Color::White)));
        l2.push(Span::styled(" B ", Style::new().fg(if xf > 0.5 { ACCENT } else { DIM }).add_modifier(Modifier::BOLD)));
        l2.push(Span::styled(" · ", Style::new().fg(DIM)));
    }
    // Santé du moteur : charge audio (rouge = risque de craquements), voix, limiteur.
    let cpu_color = if ui.cpu > 0.7 { Color::LightRed } else if ui.cpu > 0.4 { Color::Yellow } else { DIM };
    l2.push(Span::styled(format!(" CPU {:>3.0}%", ui.cpu * 100.0), Style::new().fg(cpu_color)));
    l2.push(Span::styled(format!(" · {} voix", shared.voices.load(Ordering::Relaxed)), Style::new().fg(DIM)));
    if ui.limiter > 0.1 {
        let lim_color = if ui.limiter > 6.0 { Color::LightRed } else { Color::Yellow };
        l2.push(Span::styled(format!(" · limiteur -{:.1} dB", ui.limiter), Style::new().fg(lim_color)));
    }
    if let Some((from, to, b0, end)) = c.mixing {
        let now = shared.pos_now() * 4.0;
        let (bar, bars) = (((now - b0) / 4.0).floor().max(0.0) as i64 + 1, ((end - b0) / 4.0) as i64);
        let txt = if now < b0 { format!(" · ⇄ {}→{} dans {:.0} temps", deck_letter(from), deck_letter(to), (b0 - now).ceil()) } else { format!(" · ⇄ {}→{} {}/{bars}", deck_letter(from), deck_letter(to), bar.min(bars)) };
        l2.push(Span::styled(txt, Style::new().fg(Color::LightMagenta).add_modifier(Modifier::BOLD)));
    }
    if c.automix.is_some() {
        l2.push(Span::styled(" · AUTO", Style::new().fg(Color::Black).bg(Color::LightMagenta).add_modifier(Modifier::BOLD)));
    }
    if let Some(r) = &c.rec {
        let style = Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD);
        l2.push(Span::styled(format!(" · {} REC {}", if blink_on() { "●" } else { "○" }, crate::live::clock(r.started.elapsed().as_secs_f64())), style));
    }
    if c.now.is_some() {
        l2.push(Span::styled(" · ◉ EN CE MOMENT", Style::new().fg(Color::LightGreen)));
    }
    let pads = shared.pads_on.load(Ordering::Relaxed);
    if pads != 0 {
        let on: Vec<String> = (0..8).filter(|n| pads & (1 << n) != 0).map(|n| (n + 1).to_string()).collect();
        l2.push(Span::styled(format!(" · PAD {}", on.join(" ")), Style::new().fg(Color::Black).bg(ACCENT).add_modifier(Modifier::BOLD)));
    }
    if let Some(sc) = &c.scene {
        l2.push(Span::styled(format!(" · scène {sc}"), Style::new().fg(ACCENT)));
    }
    match c.cue {
        CueTarget::Off => {}
        CueTarget::Deck(d) => l2.push(Span::styled(format!(" · casque {}", deck_letter(d)), Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD))),
        CueTarget::Track(h) => {
            let n = c.tracks.iter().find(|t| name_hash(&t.name) == h).map(|t| t.name.as_str()).unwrap_or("?");
            l2.push(Span::styled(format!(" · casque {n}"), Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD)));
        }
    }
    if c.cue_name.is_some() && (c.cue_split || c.cue_mix > 0.01 || (c.cue_vol - 1.0).abs() > 0.01) {
        let mix = if c.cue_split { "split".to_string() } else { format!("mix {:.0}%", c.cue_mix * 100.0) };
        l2.push(Span::styled(format!(" ({mix}, vol {:.0}%)", c.cue_vol * 100.0), Style::new().fg(Color::LightCyan)));
    }
    l2.push(Span::styled(format!("  ·  {version}{}", c.info.join("  ·  ")), Style::new().fg(DIM)));
    let l2 = Line::from(l2);
    let files: Vec<String> = (0..DECKS)
        .filter_map(|i| {
            let what = if let Some(d) = &c.decks[i] {
                d.file_name.clone()
            } else if let Some(m) = &c.media[i] {
                m.name.clone()
            } else if c.input_deck == Some(i) {
                "entrée".to_string()
            } else {
                return None;
            };
            Some(if c.dual() { format!("{} {what}", deck_letter(i)) } else { what })
        })
        .collect();
    let title = format!(" PLATINE — {} ", files.join(" · "));
    let block = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(ACCENT)).title(Span::styled(title, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
    f.render_widget(Paragraph::new(vec![Line::from(l1), l2]).block(block), area);
}

fn filter_knob(x: f32) -> Vec<Span<'static>> {
    const W: i32 = 21;
    let knob = ((x + 1.0) / 2.0 * (W - 1) as f32).round() as i32;
    let mut s = String::new();
    for i in 0..W {
        s.push(if i == knob { '●' } else if i == W / 2 { '┼' } else { '─' });
    }
    let label = if x.abs() < 0.01 {
        " neutre".to_string()
    } else if x < 0.0 {
        format!(" passe-bas {:.2}", x)
    } else {
        format!(" passe-haut +{:.2}", x)
    };
    let color = if x.abs() < 0.01 { DIM } else { ACCENT };
    vec![Span::styled(s, Style::new().fg(color)), Span::styled(label, Style::new().fg(color))]
}

fn meter(level: f32, width: usize) -> Vec<Span<'static>> {
    let db = if level > 0.0 { 20.0 * level.log10() } else { FLOOR_DB };
    let frac = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
    let cells = (frac * width as f32).round() as usize;
    let mut spans = Vec::with_capacity(4);
    let seg = |from: usize, to: usize, color: Color| -> Option<Span<'static>> {
        let a = from.min(cells);
        let b = to.min(cells);
        (b > a).then(|| Span::styled("█".repeat(b - a), Style::new().fg(color)))
    };
    let (g, y) = (width * 7 / 10, width * 9 / 10);
    spans.extend(seg(0, g, Color::Green));
    spans.extend(seg(g, y, Color::Yellow));
    spans.extend(seg(y, width, Color::Red));
    spans.push(Span::styled("·".repeat(width - cells.min(width)), Style::new().fg(Color::Rgb(50, 50, 58))));
    spans.push(Span::styled(if db > FLOOR_DB { format!(" {db:5.1} dB") } else { "     -∞".to_string() }, Style::new().fg(DIM)));
    spans
}

/// Grille de la mesure en cours : 16 cases (doubles-croches), groupées par temps.
/// `■` = une note commence dans la case ; la tête de lecture est surlignée.
fn grid(track: &crate::lang::Track, pos: f64, silent: bool) -> Vec<Span<'static>> {
    let mut evs = Vec::new();
    track.query(pos.floor() as i64, &mut evs);
    let mut cells = [false; 16];
    for e in &evs {
        if (0.0..1.0).contains(&e.t) {
            cells[((e.t * 16.0 + 1e-6) as usize).min(15)] = true;
        }
    }
    let head = ((pos.fract() * 16.0) as usize).min(15);
    let mut out = Vec::with_capacity(20);
    for (i, on) in cells.iter().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(Span::raw(" "));
        }
        let color = if silent { DIM } else if *on { Color::White } else { Color::Rgb(70, 70, 80) };
        let mut st = Style::new().fg(color);
        if i == head {
            st = st.bg(Color::Rgb(60, 50, 20)).fg(if *on && !silent { ACCENT } else { color });
        }
        out.push(Span::styled(if *on { "■" } else { "·" }, st));
    }
    out.push(Span::raw("  "));
    out
}

const GRID_W: usize = 21;

/// Réglages non neutres d'une tranche de console (« vol 80% · B✕ · filtre -0.30 »).
fn strip_tag(c: &Control, d: usize) -> String {
    let s = &c.strips[d];
    let mut v = Vec::new();
    if c.trim[d].abs() > 0.05 {
        v.push(format!("gain {:+.1} dB", c.trim[d]));
    }
    if c.fx[d].0 != 0 {
        v.push(crate::live::fx_label(c.fx[d]));
    }
    if c.echo[d] > 0.0 {
        v.push(format!("écho {}", crate::live::beats_label(c.echo_beats[d]).trim_end_matches(" temps")));
    }
    if s.vol < 0.995 {
        v.push(format!("vol {:.0}%", s.vol * 100.0));
    }
    for (b, label) in ["B", "M", "A"].iter().enumerate() {
        if s.eq[b] < 0.01 {
            v.push(format!("{label}✕"));
        } else if (s.eq[b] - 1.0).abs() > 0.01 {
            v.push(format!("{label}{:.0}%", s.eq[b] * 100.0));
        }
    }
    if s.filter.abs() > 0.01 {
        v.push(format!("filtre {:+.2}", s.filter));
    }
    // Seulement si ce n'est pas l'affectation par défaut (A → côté A, B → côté B, C et D hors crossfader).
    if s.assign != [SIDE_A, SIDE_B, THRU, THRU][d] {
        v.push(match s.assign {
            SIDE_A => "xf A".into(),
            SIDE_B => "xf B".into(),
            _ => "hors xf".into(),
        });
    }
    v.join(" · ")
}

/// Decks sans set (morceau, entrée) : une ligne chacun.
fn media_decks(c: &Control) -> Vec<usize> {
    (0..DECKS).filter(|&d| c.media[d].is_some() || c.input_deck == Some(d)).collect()
}

/// Lignes du panneau des pistes (pour la mise en page).
fn track_rows(c: &Control) -> u16 {
    let set_decks = (0..DECKS).filter(|&d| c.decks[d].is_some()).count();
    let sep = if c.dual() { set_decks } else { 0 };
    (c.tracks.len() + sep + media_decks(c).len() + 2 * wave_decks(c)).max(1) as u16
}

/// Morceaux prêts, avec leur forme d'onde : deux lignes de plus chacun.
fn wave_decks(c: &Control) -> usize {
    c.media.iter().flatten().filter(|m| !m.loading && m.wave.is_some()).count()
}

/// Barre de progression d'un morceau.
fn progress(frac: f64, w: usize) -> String {
    let k = (frac.clamp(0.0, 1.0) * (w - 1) as f64).round() as usize;
    (0..w).map(|i| if i < k { '━' } else if i == k { '●' } else { '─' }).collect()
}

const EIGHTHS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Couleur d'une colonne de forme d'onde : basses rouges, médiums ambrés, aigus bleus.
fn band_color(level: f32, mix: [f32; 3], dim: bool) -> Color {
    const RGB: [[f32; 3]; 3] = [[255.0, 60.0, 40.0], [255.0, 190.0, 50.0], [90.0, 190.0, 255.0]];
    let k = (0.45 + 0.55 * level) * if dim { 0.45 } else { 1.0 };
    let ch = |i: usize| ((mix[0] * RGB[0][i] + mix[1] * RGB[1][i] + mix[2] * RGB[2][i]) * k).min(255.0) as u8;
    Color::Rgb(ch(0), ch(1), ch(2))
}

/// Aperçu du morceau entier sur une ligne ; la partie déjà jouée est assombrie.
/// « BREAK 6 » : la section en cours et les mesures qu'il lui reste.
fn section_tag(part: Part, left: f64) -> Span<'static> {
    let color = match part {
        Part::Break => Color::LightBlue,
        Part::Drop => Color::LightMagenta,
        Part::Main => Color::White,
        Part::Intro | Part::Outro => Color::Yellow,
    };
    Span::styled(format!("{} {} ", part.label().to_uppercase(), left.ceil()), Style::new().fg(color))
}

fn overview(w: &crate::media::Wave, parts: Option<(&Structure, &crate::media::Meta)>, total: f64, secs: f64, cols: usize) -> Vec<Span<'static>> {
    let head = ((secs / total.max(1e-9)).clamp(0.0, 1.0) * (cols - 1) as f64).round() as usize;
    (0..cols)
        .map(|c| {
            if c == head {
                return Span::styled("┃", Style::new().fg(Color::White));
            }
            let (t0, t1) = (total * c as f64 / cols as f64, total * (c + 1) as f64 / cols as f64);
            match w.span(t0, t1) {
                Some((lv, mix)) => {
                    let g = EIGHTHS[(lv * 8.0).round().clamp(1.0, 8.0) as usize];
                    let style = Style::new().fg(band_color(lv, mix, c < head));
                    // Fond : la section (breaks en bleu, intro et outro en gris).
                    let part = parts.and_then(|(s, m)| s.at(crate::structure::bar_at(m, (t0 + t1) / 2.0))).map(|(x, _)| x.part);
                    let style = match part {
                        Some(Part::Break) => style.bg(Color::Rgb(20, 55, 105)),
                        Some(Part::Intro | Part::Outro) => style.bg(Color::Rgb(48, 48, 58)),
                        _ => style,
                    };
                    Span::styled(g.to_string(), style)
                }
                None => Span::raw(" "),
            }
        })
        .collect()
}

/// Forme d'onde défilante, 8 temps autour de la tête de lecture, sur deux lignes.
/// En fond : temps (gris), premiers temps de mesure (plus clair), point de cue (orange), hot cues (vert).
fn zoom(w: &crate::media::Wave, meta: &crate::media::Meta, parts: Option<&Structure>, secs: f64, cols: usize) -> [Line<'static>; 2] {
    let spb = 60.0 / meta.bpm.max(1.0);
    let dt = 8.0 * spb / cols as f64;
    let mid = cols / 2;
    let from = secs - mid as f64 * dt;
    let (mut top, mut bot) = (vec![Span::raw("  ")], vec![Span::raw("  ")]);
    for c in 0..cols {
        if c == mid {
            let s = Style::new().fg(Color::White).add_modifier(Modifier::BOLD);
            top.push(Span::styled("┃", s));
            bot.push(Span::styled("┃", s));
            continue;
        }
        let (t0, t1) = (from + c as f64 * dt, from + (c + 1) as f64 * dt);
        let hit = |t: f64| t >= t0 && t < t1;
        let beat = ((t0 - meta.first_beat) / spb).ceil();
        let bg = if hit(meta.cue) {
            Some(Color::Rgb(200, 110, 0))
        } else if meta.hot.iter().flatten().any(|&h| hit(h)) {
            Some(Color::Rgb(0, 150, 80))
        } else if let Some(p) = parts.filter(|_| hit(meta.first_beat + beat * spb) && (beat as i64).rem_euclid(4) == 0).and_then(|s| s.starts((beat / 4.0) as u32)) {
            // Début de section : drop en magenta, break en bleu, outro en jaune.
            Some(match p {
                Part::Break => Color::Rgb(40, 110, 200),
                Part::Outro | Part::Intro => Color::Rgb(160, 150, 40),
                Part::Drop | Part::Main => Color::Rgb(180, 40, 160),
            })
        } else if hit(meta.first_beat + beat * spb) {
            Some(if (beat as i64).rem_euclid(4) == 0 { Color::Rgb(80, 80, 96) } else { Color::Rgb(38, 38, 48) })
        } else {
            None
        };
        let (glyphs, fg) = match w.span(t0, t1) {
            Some((lv, mix)) => {
                let v = (lv * 16.0).round() as usize;
                let low = if v >= 8 { '█' } else { EIGHTHS[v] };
                let high = if v > 8 { EIGHTHS[v - 8] } else { ' ' };
                ([high, low], band_color(lv, mix, c < mid))
            }
            None => ([' ', ' '], DIM),
        };
        let mut style = Style::new().fg(fg);
        if let Some(b) = bg {
            style = style.bg(b);
        }
        top.push(Span::styled(glyphs[0].to_string(), style));
        bot.push(Span::styled(glyphs[1].to_string(), style));
    }
    [Line::from(top), Line::from(bot)]
}

fn draw_tracks(f: &mut Frame, area: Rect, ui: &Ui, c: &Control, shared: &Shared) {
    let pos = shared.pos_now();
    let block = panel(" pistes ");
    let inner = block.inner(area);
    // La grille n'apparaît que si la fenêtre est assez large pour garder des vumètres lisibles.
    let show_grid = inner.width as usize >= 42 + GRID_W + 20;
    let width = (inner.width as usize).saturating_sub(42 + if show_grid { GRID_W } else { 0 }).max(8);
    let mut lines = Vec::new();
    let mut last_deck = None;
    for (i, t) in c.tracks.iter().enumerate().take(SLOTS) {
        let d = t.slot / MAX_TRACKS;
        if c.dual() && last_deck != Some(d) {
            let name = c.decks[d].as_ref().map(|x| x.file_name.as_str()).unwrap_or("");
            let tag = strip_tag(c, d);
            let tag = if tag.is_empty() { String::new() } else { format!(" · {tag}") };
            lines.push(Line::styled(format!("  ── deck {} · {name}{tag} ──", deck_letter(d)), Style::new().fg(DIM)));
        }
        last_deck = Some(d);
        let s = t.slot;
        let muted = c.mutes.contains(&t.name);
        let soloed = c.solo.as_ref() == Some(&t.name);
        let silent = muted || (c.solo.is_some() && !soloed);
        let hit = ui.flash[s].is_some_and(|t| t.elapsed() < Duration::from_millis(110));
        let name_style = if silent { Style::new().fg(DIM).add_modifier(Modifier::CROSSED_OUT) } else { Style::new().fg(Color::White).add_modifier(Modifier::BOLD) };
        let key = if i < 9 { format!("{} ", i + 1) } else { "  ".into() };
        let mut spans = vec![
            Span::styled(key, Style::new().fg(DIM)),
            Span::styled(format!("{:<12.12}", t.name), name_style),
            Span::styled(format!("{:<9}", t.kind), Style::new().fg(DIM)),
            Span::styled(if hit { "● " } else { "○ " }, Style::new().fg(if hit && !silent { ACCENT } else { DIM })),
        ];
        if show_grid {
            match &t.track {
                Some(tr) => spans.extend(grid(tr, pos, silent)),
                None => spans.push(Span::raw(" ".repeat(GRID_W))),
            }
        }
        spans.extend(meter(if silent { 0.0 } else { ui.meters[s] }, width));
        if let Some(g) = c.faders.get(&t.name).filter(|g| **g < 0.995) {
            spans.push(Span::styled(format!("  fader {:.0}%", g * 100.0), Style::new().fg(ACCENT)));
        }
        let cued = match c.cue {
            CueTarget::Deck(d) => t.slot / MAX_TRACKS == d,
            CueTarget::Track(h) => name_hash(&t.name) == h,
            CueTarget::Off => false,
        };
        if cued {
            spans.push(Span::styled("  CASQUE", Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD)));
        }
        if muted {
            spans.push(Span::styled("  MUTE", Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD)));
        } else if soloed {
            spans.push(Span::styled("  SOLO", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
        }
        lines.push(Line::from(spans));
    }
    // Morceaux et entrée : une ligne par deck.
    for d in media_decks(c) {
        let v = shared.deck(d);
        // Deck actif (raccourcis Alt+…) : lettre en inverse.
        let letter = if d == ui.focus { Style::new().fg(Color::Black).bg(ACCENT) } else { Style::new().fg(ACCENT) };
        let mut spans = vec![Span::styled(format!("{}", deck_letter(d)), letter.add_modifier(Modifier::BOLD)), Span::raw(" ")];
        if let Some(m) = &c.media[d] {
            let (icon, color) = if m.loading {
                ("⏳", DIM)
            } else if v.playing {
                ("▶", Color::LightGreen)
            } else if v.waiting {
                ("…", Color::Yellow)
            } else {
                ("■", DIM)
            };
            spans.push(Span::styled(format!("{icon} "), Style::new().fg(color)));
            spans.push(Span::styled(format!("{:<20.20}", m.name), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)));
            if m.loading {
                spans.push(Span::styled(" chargement et analyse du tempo…", Style::new().fg(DIM)));
            } else if !v.player {
                spans.push(Span::styled(format!(" {:6.2} bpm", m.meta.bpm), Style::new().fg(Color::White)));
            } else {
                spans.push(Span::raw(" "));
                match &m.wave {
                    Some(w) => spans.extend(overview(w, m.parts.as_deref().map(|s| (s, &m.meta)), m.secs, v.secs, 24)),
                    None => {
                        let frac = if m.secs > 0.0 { v.secs / m.secs } else { 0.0 };
                        spans.push(Span::styled(progress(frac, 16), Style::new().fg(if v.playing { Color::White } else { DIM })));
                    }
                }
                spans.push(Span::raw(" "));
                // Fin de morceau : temps restant en rouge, qui clignote sous 30 s (sauf en boucle).
                let left = m.secs - v.secs;
                if v.playing && !v.looping && m.secs > 0.0 && left < 30.0 {
                    let style = Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD);
                    let style = if blink_on() || left > 15.0 { style } else { style.add_modifier(Modifier::REVERSED) };
                    spans.push(Span::styled(format!("{:>5}/{:<5}", format!("-{}", crate::live::clock(left.ceil())), crate::live::clock(m.secs)), style));
                } else {
                    spans.push(Span::styled(format!("{:>5}/{:<5}", crate::live::clock(v.secs), crate::live::clock(m.secs)), Style::new().fg(DIM)));
                }
                spans.push(Span::styled(format!(" {:6.2} bpm ", v.bpm), Style::new().fg(Color::White)));
                if let Some(s) = &m.parts
                    && let Some((x, left)) = s.at(crate::structure::bar_at(&m.meta, v.secs))
                {
                    spans.push(section_tag(x.part, left));
                }
                if let Some(k) = c.deck_key(d) {
                    let shift = if c.semis[d] == 0 { String::new() } else { format!("{:+}", c.semis[d]) };
                    spans.push(Span::styled(format!("{:>3}{shift} ", k.camelot()), Style::new().fg(key_color(c, shared, Some(k), Some(d))).add_modifier(Modifier::BOLD)));
                }
                if v.sync {
                    spans.push(Span::styled("SYNC ", Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD)));
                } else {
                    let pct = (v.bpm as f64 / m.meta.bpm - 1.0) * 100.0;
                    spans.push(Span::styled(format!("{pct:+.1}% "), Style::new().fg(ACCENT)));
                }
                if v.keylock {
                    spans.push(Span::styled("KEY ", Style::new().fg(Color::LightCyan)));
                }
                if v.frozen {
                    spans.push(Span::styled("FREEZE ", Style::new().fg(Color::LightBlue).add_modifier(Modifier::BOLD)));
                }
                if v.reversed {
                    spans.push(Span::styled("REVERSE ", Style::new().fg(Color::LightRed).add_modifier(Modifier::BOLD)));
                }
                if v.rolling {
                    spans.push(Span::styled("ROLL ", Style::new().fg(Color::LightMagenta).add_modifier(Modifier::BOLD)));
                } else if v.slip {
                    spans.push(Span::styled("SLIP ", Style::new().fg(Color::LightCyan)));
                }
                if v.looping {
                    spans.push(Span::styled(format!("BOUCLE {} ", crate::live::beats_label(v.loop_beats).trim_end_matches(" temps")), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
                }
                if v.playing && !v.leader && !v.phase.is_nan() {
                    spans.extend(phase_meter(v.phase, v.bpm));
                }
                if v.leader {
                    spans.push(Span::styled("MAÎTRE ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)));
                }
            }
        } else {
            spans.push(Span::styled("◉ ", Style::new().fg(Color::LightGreen)));
            spans.push(Span::styled(format!("{:<20.20}", "entrée audio"), Style::new().fg(Color::White).add_modifier(Modifier::BOLD)));
            if c.follow {
                spans.push(Span::styled(" FOLLOW ", Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD)));
            }
        }
        spans.push(Span::raw(" "));
        spans.extend(meter(ui.meters[d * MAX_TRACKS], width.min(24)));
        let tag = strip_tag(c, d);
        if !tag.is_empty() {
            spans.push(Span::styled(format!("  {tag}"), Style::new().fg(ACCENT)));
        }
        if c.cue == CueTarget::Deck(d) {
            spans.push(Span::styled("  CASQUE", Style::new().fg(Color::LightCyan).add_modifier(Modifier::BOLD)));
        }
        lines.push(Line::from(spans));
        // Forme d'onde défilante (réservée dans `track_rows`, même si la fenêtre est étroite).
        if let Some(m) = c.media[d].as_ref().filter(|m| !m.loading)
            && let Some(w) = &m.wave
        {
            let secs = if v.player { v.secs } else { m.meta.cue };
            let cols = (inner.width as usize).saturating_sub(4);
            if cols >= 16 {
                lines.extend(zoom(w, &m.meta, m.parts.as_deref(), secs, cols));
            } else {
                lines.extend([Line::raw(""), Line::raw("")]);
            }
        }
    }
    if c.tracks.is_empty() && media_decks(c).is_empty() {
        lines.push(Line::styled("  (aucune piste : le code contient peut-être une erreur, voir le journal)", Style::new().fg(DIM)));
    }
    lines.push(Line::raw(""));
    let half = (width.saturating_sub(10) / 2).max(4);
    let mut m = vec![Span::styled("  master    L ", Style::new().fg(Color::White).add_modifier(Modifier::BOLD))];
    m.extend(meter(ui.master.0, half));
    m.push(Span::styled("   R ", Style::new().fg(Color::White).add_modifier(Modifier::BOLD)));
    m.extend(meter(ui.master.1, half));
    lines.push(Line::from(m));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn render(w: u16, h: u16) -> String {
        render_with(w, h, false)
    }

    fn render_with(w: u16, h: u16, dual: bool) -> String {
        let mut c = crate::live::test_control(&[("kick", "perc"), ("hats", "perc"), ("bass", "saw")]);
        if dual {
            crate::live::test_add_deck_b(&mut c, &[("kick", "perc"), ("lead", "pluck")]);
            c.cue = CueTarget::Deck(1);
            c.scene = Some("drop".into());
        }
        let shared = Shared::new();
        let mut ui = test_ui();
        ui.meters[0] = 0.9;
        ui.meters[2] = 0.1;
        let mut term = ratatui::Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, &ui, &c, &shared)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect()
    }

    fn test_ui() -> Ui {
        Ui {
            input: "mute ba".into(),
            history: vec![],
            hist: None,
            log: VecDeque::from(vec!["  ✓ 3 piste(s) prêtes".to_string(), "  ✗ ligne 4 : erreur".to_string()]),
            meters: [0.0; SLOTS],
            master: (0.5, 0.25),
            hits: [0; SLOTS],
            flash: [None; SLOTS],
            cpu: 0.42,
            limiter: 2.5,
            browser: false,
            query: String::new(),
            sel: 0,
            sort: library::Sort::Name,
            focus: 1,
            roll: None,
        }
    }

    #[test]
    fn affichage_complet() {
        let s = render(120, 24);
        println!("{s}");
        for needle in ["PLATINE — set.dj", "kick", "MUTE", "passe-bas", "master", "> mute ba", "erreur", "B✕", "CPU  42%", "limiteur -2.5 dB"] {
            assert!(s.contains(needle), "manque « {needle} »");
        }
    }

    #[test]
    fn deux_decks() {
        let s = render_with(120, 28, true);
        println!("{s}");
        for needle in ["A set.dj · B suite.dj", "deck B · suite.dj", "b.kick", "b.lead", " A ", "●", "master", "casque B", "scène drop", "CASQUE"] {
            assert!(s.contains(needle), "manque « {needle} »");
        }
    }

    #[test]
    fn grille_des_motifs() {
        let mut c = crate::live::test_control(&[("kick", "perc"), ("hats", "perc")]);
        let set = crate::lang::parse("kick \"bd*4\"\nhats \"~ hh ~ hh\"", std::sync::Arc::new(crate::samples::SampleBank::default())).unwrap();
        for (t, tr) in c.tracks.iter_mut().zip(set.tracks) {
            t.track = Some(std::sync::Arc::new(tr));
        }
        let ui = test_ui();
        let mut term = ratatui::Terminal::new(TestBackend::new(140, 20)).unwrap();
        term.draw(|f| draw(f, &ui, &c, &Shared::new())).unwrap();
        let buf = term.backend().buffer().clone();
        let s: String = (0..20).map(|y| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect();
        println!("{s}");
        assert!(s.contains("■··· ■··· ■··· ■···"), "kick sur les 4 temps");
        assert!(s.contains("···· ■··· ···· ■···"), "hats sur 2 et 4");
    }

    #[test]
    fn fenetre_etroite_sans_panique() {
        render_with(60, 12, true);
        render(60, 12);
        render(20, 6);
    }

    #[test]
    fn raccourcis_du_deck_actif() {
        let mut c = crate::live::test_control(&[("kick", "perc")]);
        let meta = crate::media::Meta { bpm: 124.0, ..Default::default() };
        c.media[1] = Some(crate::live::TrackDeck { path: "x.mp3".into(), name: "x".into(), meta, secs: 300.0, loading: false, wave: None, parts: None });
        let ctl = Mutex::new(c);
        let (tx, _rx) = std::sync::mpsc::channel();
        let sh = Shared::new();
        let mut ui = test_ui();
        let key = |code, m| KeyEvent::new(code, m);
        assert_eq!(ui.focus, 1, "B par défaut");
        on_key(key(KeyCode::Char('k'), KeyModifiers::ALT), &mut ui, &ctl, &tx, &sh);
        assert!(!ctl.lock().unwrap().keylock[1], "Alt+K : keylock de B coupé");
        on_key(key(KeyCode::F(1), KeyModifiers::SHIFT), &mut ui, &ctl, &tx, &sh);
        assert!(ctl.lock().unwrap().media[1].as_ref().unwrap().meta.hot[0].is_some(), "Maj+F1 : hot cue 1 posé");
        on_key(key(KeyCode::Left, KeyModifiers::ALT), &mut ui, &ctl, &tx, &sh);
        assert_eq!(ui.focus, 0, "Alt+← : deck A (occupé par le set)");
        // Pendant la saisie d'une commande, les raccourcis marchent toujours et n'écrivent rien.
        ui.input = "bpm 1".into();
        on_key(key(KeyCode::Char('k'), KeyModifiers::ALT), &mut ui, &ctl, &tx, &sh);
        assert_eq!(ui.input, "bpm 1");
        assert!(!ctl.lock().unwrap().keylock[0]);
        crate::media::forget_meta(std::path::Path::new("x.mp3"));
    }

    #[test]
    fn bibliotheque() {
        let mut c = crate::live::test_control(&[("kick", "perc")]);
        let root = std::path::Path::new("C:/musique");
        for (f, bpm) in [("Techno/Acid Rain.mp3", Some(132.0)), ("House/Café Groove.mp3", Some(122.0)), ("House/Deep.mp3", None)] {
            let mut e = library::Entry::new(root, root.join(f));
            e.meta = bpm.map(|bpm| crate::media::Meta { bpm, key: Some("8A".into()), secs: Some(372.0), ..Default::default() });
            c.library.push(e);
        }
        let mut ui = test_ui();
        ui.browser = true;
        ui.query = "groove".into();
        let mut term = ratatui::Terminal::new(TestBackend::new(140, 30)).unwrap();
        term.draw(|f| draw(f, &ui, &c, &Shared::new())).unwrap();
        let buf = term.backend().buffer().clone();
        let s: String = (0..30).map(|y| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect();
        println!("{s}");
        for needle in ["bibliothèque · 1/3", "▶  122.0  8A  6:12 Café Groove", "House", "⌕ groove", "journal"] {
            assert!(s.contains(needle), "manque « {needle} »");
        }
        assert!(!s.contains("Acid Rain"), "filtré");
    }

    #[test]
    fn morceau_et_entree() {
        let mut c = crate::live::test_control(&[("kick", "perc")]);
        let meta = crate::media::Meta { bpm: 124.0, first_beat: 0.1, cue: 0.1, ..Default::default() };
        // Forme d'onde : un kick (basses) à chaque temps de 124 bpm.
        let spb = 60.0 / 124.0;
        let bins = (0..37200)
            .map(|i| {
                let t = i as f64 / 100.0 - 0.1;
                let ph = t.rem_euclid(spb) / spb;
                if ph < 0.15 { [255, 40, 10] } else { [20, 60, 30] }
            })
            .collect();
        let wave = std::sync::Arc::new(crate::media::Wave { rate: 100.0, bins });
        c.media[1] = Some(crate::live::TrackDeck { path: "x.mp3".into(), name: "Mon morceau".into(), meta, secs: 372.0, loading: false, wave: Some(wave), parts: None });
        c.input_deck = Some(2);
        c.follow = true;
        c.strips[1].eq[0] = 0.0;
        c.strips[1].assign = SIDE_B;
        c.strips[2].assign = SIDE_B;
        let shared = Shared::new();
        let mut term = ratatui::Terminal::new(TestBackend::new(140, 24)).unwrap();
        term.draw(|f| draw(f, &test_ui(), &c, &shared)).unwrap();
        let buf = term.backend().buffer().clone();
        let s: String = (0..24).map(|y| (0..140).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect();
        println!("{s}");
        for needle in ["A set.dj · B Mon morceau · C entrée", "B ■ Mon morceau", "entrée audio", "FOLLOW", "B✕", "124.00 bpm", "xf B"] {
            assert!(s.contains(needle), "manque « {needle} »");
        }
        // Vue défilante : 8 temps → 8 coups de kick pleine hauteur, tête de lecture au milieu.
        let rows: Vec<&str> = s.lines().filter(|l| l.contains('┃') && !l.contains("Mon morceau")).collect();
        assert_eq!(rows.len(), 2, "deux lignes de forme d'onde\n{s}");
        let kicks = rows[1].split(|ch| ch != '█').filter(|run| run.is_empty()).count();
        assert!(rows[1].matches('█').count() >= 8 && kicks > 0, "{}", rows[1]);
    }
}
