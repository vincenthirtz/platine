//! Raccourcis clavier (table de `raccourcis.rs`), deck actif et fenêtre d'aide.

use super::*;

impl Gui {
    /// Raccourcis : la table de `raccourcis.rs` (touches d'origine, ou celles de `raccourcis.txt`).
    /// Sans Alt ni touche F, ils se taisent quand un champ de texte a la main.
    pub(super) fn keys(&mut self, ctx: &egui::Context, s: &Snap, acts: &mut Acts) {
        let typing = ctx.egui_wants_keyboard_input();
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            let egui::Event::Key { key, physical_key, pressed, repeat, modifiers: m } = ev else {
                continue;
            };
            // Clavier virtuel ouvert : les lettres jouent des notes (jamais pendant qu'on tape).
            if self.piano_open && self.piano_kbd && !typing && !m.alt && !m.ctrl && !m.command && self.piano_event(physical_key.unwrap_or(key), pressed, repeat, acts) {
                continue;
            }
            if !pressed {
                continue;
            }
            let Some(b) = self.keymap.find(key, physical_key, m) else {
                continue;
            };
            if (repeat && !b.repeat) || (typing && !b.chord.while_typing()) {
                continue;
            }
            let act = b.act.clone();
            self.key_act(act, key, s, acts);
        }
        // Gestes tenus : finis quand la touche n'est plus enfoncée (lâchée, ou la fenêtre a perdu la main).
        if let Some((k, d)) = self.roll_key
            && !ctx.input(|i| i.key_down(k))
        {
            self.roll_key = None;
            acts.op(move |c, sh| c.roll(d, 0.0, sh));
        }
        if let Some((k, d)) = self.rev_key
            && !ctx.input(|i| i.key_down(k))
        {
            self.rev_key = None;
            acts.op(move |c, sh| c.reverse(d, Some(false), sh));
        }
    }

    /// Ce que fait une action de la table des raccourcis, sur le deck actif.
    pub(super) fn key_act(&mut self, act: Act, key: egui::Key, s: &Snap, acts: &mut Acts) {
        let d = self.focus;
        match act {
            Act::Play => acts.op(move |c, sh| c.play_deck(d, sh)),
            Act::Cue => acts.op(move |c, sh| c.cue_point(d, sh)),
            Act::Sync => acts.op(move |c, sh| c.toggle_sync(d, None, sh)),
            Act::Keylock => acts.op(move |c, _| c.set_keylock(d, None)),
            Act::KeySync => acts.op(move |c, sh| c.key_match(d, sh)),
            Act::Hot(n) => acts.op(move |c, sh| c.hot(d, n, sh)),
            Act::DeckPrev => self.set_focus((d + DECKS - 1) % DECKS),
            Act::DeckNext => self.set_focus((d + 1) % DECKS),
            Act::Pfl => {
                let letter = deck_letter(d).to_ascii_lowercase().to_string();
                acts.op(move |c, _| c.cue(&letter));
            }
            Act::Mix => acts.op(move |c, sh| mix_into(c, d, sh)),
            Act::Loop => acts.op(move |c, sh| {
                let beats = c.loop_size;
                c.toggle_loop(d, beats, sh);
            }),
            Act::LoopHalf => acts.op(move |c, sh| c.scale_loop(d, 0.5, sh)),
            Act::LoopDouble => acts.op(move |c, sh| c.scale_loop(d, 2.0, sh)),
            Act::Roll => {
                if self.roll_key.is_none() {
                    self.roll_key = Some((key, d));
                    acts.op(move |c, sh| {
                        let b = c.roll_size;
                        c.roll(d, b, sh);
                    });
                }
            }
            Act::Reverse => {
                if self.rev_key.is_none() {
                    self.rev_key = Some((key, d));
                    acts.op(move |c, sh| c.reverse(d, Some(true), sh));
                }
            }
            Act::JumpFwd => acts.op(move |c, sh| {
                let size = c.jump_size;
                c.jump(d, size, sh);
            }),
            Act::JumpBack => acts.op(move |c, sh| {
                let size = c.jump_size;
                c.jump(d, -size, sh);
            }),
            Act::Slip => acts.op(move |c, _| c.set_slip(d, None)),
            Act::Echo => acts.op(move |c, _| c.toggle_echo(d)),
            Act::EchoOut => acts.op(move |c, sh| c.echo_out(d, sh)),
            Act::Brake => acts.op(move |c, sh| c.brake(d, 2.0, sh)),
            Act::Spinback => acts.op(move |c, sh| c.spinback(d, 1.0, sh)),
            Act::Fx => acts.op(move |c, _| c.cycle_fx(d)),
            Act::MasterFx(n) => {
                let slot = n.clamp(1, s.mfx.len()) - 1;
                let on = !s.mfx[slot].0;
                acts.op(move |c, _| c.set_mfx(slot, Some(on), None, None, true));
            }
            Act::FilterDown | Act::FilterUp => {
                let step = if act == Act::FilterDown { -0.05 } else { 0.05 };
                acts.op(move |c, _| {
                    let f = ((c.filter + step) * 20.0).round() / 20.0;
                    c.set_filter(f.clamp(-1.0, 1.0));
                });
            }
            Act::FilterReset => acts.op(|c, _| c.set_filter(0.0)),
            Act::XfLeft | Act::XfRight => {
                let x = ((s.xf + if act == Act::XfLeft { -0.1 } else { 0.1 }) * 10.0).round() / 10.0;
                acts.op(move |c, _| c.set_xf(x.clamp(0.0, 1.0), 0.0));
            }
            Act::XfA => acts.op(|c, _| c.set_xf(0.0, 0.0)),
            Act::XfB => acts.op(|c, _| c.set_xf(1.0, 0.0)),
            Act::Tap => acts.op(|c, sh| c.tap(sh)),
            Act::Kill(band) => acts.op(move |c, _| c.toggle_kill(band.min(2))),
            Act::NudgeDown => acts.op(|c, sh| c.nudge(-5.0, sh)),
            Act::NudgeUp => acts.op(|c, sh| c.nudge(5.0, sh)),
            Act::Pad(n) => acts.op(move |c, _| c.pad(n)),
            Act::PadRecord(n) => self.start_sample(n, 4.0, s.bpm, acts),
            // 1 … 5 : les espaces de travail ; 6 … 9 : les dispositions gardées.
            Act::Workspace(n) if n > Workspace::ALL.len() => self.set_saved(n - Workspace::ALL.len() - 1, s),
            Act::Workspace(n) => self.set_workspace(Workspace::ALL[n.max(1) - 1], s),
            Act::Help => self.help = !self.help,
            Act::Reload => {
                self.reload_keys();
                acts.cmd("reload");
            }
            Act::Cmd(line) => acts.cmd(line.replace("{deck}", &deck_letter(d).to_ascii_lowercase().to_string())),
        }
    }

    /// Relit `raccourcis.txt` ; ce qui n'y est pas compris part au journal (et au bandeau d'erreurs).
    pub(super) fn reload_keys(&mut self) {
        self.keymap = Keys::load();
        for n in &self.keymap.notes {
            say(n.clone());
        }
        if self.keymap.custom > 0 {
            say(format!("⌨ raccourcis.txt : {} ligne(s) prise(s) en compte", self.keymap.custom));
        }
    }

    /// « (Alt+V) » pour une bulle d'aide, rien si l'action n'a pas de touche.
    pub(super) fn key_hint(&self, act: &Act) -> String {
        let k = self.keymap.keys_of(act);
        if k.is_empty() { String::new() } else { format!(" ({k})") }
    }

    /// Deck actif ; s'il n'est pas affiché, il prend la place de son voisin (A/C à gauche, B/D à droite).
    pub(super) fn set_focus(&mut self, d: usize) {
        self.focus = d;
        if d.is_multiple_of(2) {
            self.left = d;
        } else {
            self.right = d;
        }
    }

    /// L'aide : écrite d'après la table des raccourcis en vigueur, donc toujours à jour.
    pub(super) fn help_window(&mut self, ctx: &egui::Context) {
        let mut open = self.help;
        let (mut edit, mut reload) = (false, false);
        let file = raccourcis::file();
        egui::Window::new("Raccourcis clavier")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.content_rect().center() - Vec2::new(380.0, 330.0))
            .show(ctx, |ui| {
                ui.label(RichText::new(format!("Deck actif : {} — un clic sur un deck le rend actif.", deck_letter(self.focus))).color(DECK[self.focus]));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 230.0).max(200.0)).show(ui, |ui| {
                    egui::Grid::new("raccourcis").striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
                        for section in raccourcis::SECTIONS {
                            let rows: Vec<&raccourcis::HelpRow> = self.keymap.help().iter().filter(|h| h.section == section).collect();
                            if rows.is_empty() {
                                continue;
                            }
                            ui.label(RichText::new(section.to_uppercase()).small().strong().color(GOLD));
                            ui.end_row();
                            for h in rows {
                                ui.label(RichText::new(&h.keys).monospace().strong().color(if h.keys == "—" { DIM } else { TEXT }));
                                ui.label(&h.what);
                                ui.label(RichText::new(&h.id).monospace().small().color(DIM)).on_hover_text("Le nom de l'action, à écrire dans raccourcis.txt");
                                ui.end_row();
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                for n in &self.keymap.notes {
                    ui.label(RichText::new(n).small().color(if n.starts_with('✗') { RED } else { ORANGE }));
                }
                ui.label(RichText::new("Avec Alt, une touche F ou Ctrl+chiffre, les raccourcis marchent même pendant la saisie d'une commande.").small().color(DIM));
                ui.horizontal(|ui| {
                    let state = if !file.exists() {
                        "touches d'origine".to_string()
                    } else {
                        format!("{} ligne(s) de raccourcis.txt prise(s) en compte", self.keymap.custom)
                    };
                    ui.label(RichText::new(state).small().color(DIM));
                    if ui.small_button("✏ raccourcis.txt").on_hover_text(format!("Ouvre {} (créé avec toutes les actions en commentaire s'il n'existe pas)", file.display())).clicked() {
                        edit = true;
                    }
                    if ui.small_button("⟳ Relire").on_hover_text(format!("Relit raccourcis.txt{}", self.key_hint(&Act::Reload))).clicked() {
                        reload = true;
                    }
                });
            });
        self.help = open;
        if edit {
            if !file.exists() {
                let made = file.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&file, raccourcis::template()));
                if let Err(e) = made {
                    say(format!("✗ raccourcis.txt : {e}"));
                }
            }
            if file.exists() {
                crate::spotify::open_browser(&file.to_string_lossy());
            }
        }
        if reload {
            self.reload_keys();
        }
    }
}
