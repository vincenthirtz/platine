//! Espaces de travail et dispositions de la fenêtre gardées par l'utilisateur.

use super::*;

/// Où se tient l'éditeur de code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dock {
    /// Fenêtre flottante.
    Float,
    /// Panneau à droite des decks.
    Side,
    /// À la place des decks.
    Center,
}

/// Place de la bibliothèque (et de ses onglets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LibSize {
    Hidden,
    Normal,
    /// Toute la hauteur, sauf ce que gardent les decks.
    Big,
}

/// Ce que montre la fenêtre dans un espace de travail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) waves: bool,
    pub(super) decks: bool,
    pub(super) library: LibSize,
    pub(super) editor: Dock,
    /// Hauteur de la console de commandes (journal + saisie).
    pub(super) console: f32,
}

/// Espace de travail : la même Platine, rangée pour ce qu'on est en train de faire.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Workspace {
    /// Mixer : ondes, decks, console de mixage, bibliothèque.
    #[default]
    Performance,
    /// Coder : l'éditeur prend la place des decks, le journal s'agrandit.
    Code,
    /// Les deux : decks et mixage, l'éditeur ancré à droite.
    Hybrid,
    /// Préparer : la bibliothèque en grand (notes, tags, listes), les decks pour caler.
    Prep,
    /// Relire : la timeline du mix en grand, le diagnostic audio ouvert.
    Analyse,
}

impl Workspace {
    pub(super) const ALL: [Workspace; 5] = [Workspace::Performance, Workspace::Code, Workspace::Hybrid, Workspace::Prep, Workspace::Analyse];

    pub(super) fn key(self) -> &'static str {
        match self {
            Workspace::Performance => "performance",
            Workspace::Code => "code",
            Workspace::Hybrid => "hybride",
            Workspace::Prep => "preparation",
            Workspace::Analyse => "analyse",
        }
    }
    pub(super) fn from_key(s: &str) -> Workspace {
        Workspace::ALL.into_iter().find(|w| w.key() == s).unwrap_or_default()
    }
    pub(super) fn label(self) -> &'static str {
        match self {
            Workspace::Performance => "PERFORMANCE DJ",
            Workspace::Code => "LIVE CODING",
            Workspace::Hybrid => "HYBRIDE",
            Workspace::Prep => "PRÉPARATION",
            Workspace::Analyse => "ANALYSE",
        }
    }
    pub(super) fn hint(self) -> &'static str {
        match self {
            Workspace::Performance => "Mixer : ondes, decks, console de mixage, bibliothèque",
            Workspace::Code => "Coder : l'éditeur à la place des decks, le journal en grand",
            Workspace::Hybrid => "Mixer et coder : les decks, et l'éditeur ancré à droite",
            Workspace::Prep => "Préparer : la bibliothèque en grand (notes, tags, listes), les decks pour caler",
            Workspace::Analyse => "Relire : la timeline du mix en grand, le diagnostic audio ouvert",
        }
    }
    pub(super) fn layout(self) -> Layout {
        let base = Layout { waves: true, decks: true, library: LibSize::Normal, editor: Dock::Float, console: 104.0 };
        match self {
            Workspace::Performance => base,
            Workspace::Code => Layout { waves: false, decks: false, library: LibSize::Hidden, editor: Dock::Center, console: 190.0 },
            Workspace::Hybrid => Layout { editor: Dock::Side, ..base },
            Workspace::Prep => Layout { library: LibSize::Big, ..base },
            Workspace::Analyse => Layout { waves: false, library: LibSize::Big, ..base },
        }
    }
}

impl Layout {
    /// `ondes:oui decks:oui biblio:normale editeur:flottant console:104`
    pub(super) fn to_text(self) -> String {
        let yes = |b: bool| if b { "oui" } else { "non" };
        let lib = match self.library {
            LibSize::Hidden => "cachee",
            LibSize::Normal => "normale",
            LibSize::Big => "grande",
        };
        let ed = match self.editor {
            Dock::Float => "flottant",
            Dock::Side => "droite",
            Dock::Center => "centre",
        };
        format!("ondes:{} decks:{} biblio:{lib} editeur:{ed} console:{:.0}", yes(self.waves), yes(self.decks), self.console)
    }

    /// Relit `to_text` ; ce qui manque ou ne se comprend pas reste comme dans l'espace PERFORMANCE DJ.
    pub(super) fn parse(text: &str) -> Layout {
        let mut l = Workspace::Performance.layout();
        for w in text.split_whitespace() {
            let Some((k, v)) = w.split_once(':') else { continue };
            let v = crate::library::fold(v);
            match (k, v.as_str()) {
                ("ondes", _) => l.waves = v != "non",
                ("decks", _) => l.decks = v != "non",
                ("biblio", "cachee") => l.library = LibSize::Hidden,
                ("biblio", "normale") => l.library = LibSize::Normal,
                ("biblio", "grande") => l.library = LibSize::Big,
                ("editeur", "flottant") => l.editor = Dock::Float,
                ("editeur", "droite") => l.editor = Dock::Side,
                ("editeur", "centre") => l.editor = Dock::Center,
                ("console", n) => l.console = n.parse().ok().filter(|h: &f32| h.is_finite()).map_or(l.console, |h| h.clamp(CONSOLE_MIN, CONSOLE_MAX)),
                _ => {}
            }
        }
        l
    }
}

/// Hauteurs possibles de la console de commandes dans une disposition.
pub(super) const CONSOLE_MIN: f32 = 60.0;
pub(super) const CONSOLE_MAX: f32 = 320.0;
/// Dispositions gardées au plus (les quatre premières ont un raccourci).
pub(super) const SAVED_MAX: usize = 12;

/// Une disposition gardée par l'utilisateur : son nom, ce que montre la fenêtre, l'onglet du bas.
#[derive(Clone, PartialEq)]
pub(super) struct Saved {
    pub(super) name: String,
    pub(super) layout: Layout,
    pub(super) tab: Tab,
}

/// Fichier des dispositions gardées.
pub(super) fn layouts_file() -> PathBuf {
    crate::media::data_dir().join("dispositions.txt")
}

/// `nom = ondes:oui decks:oui biblio:grande editeur:droite console:140 onglet:timeline`, une par ligne.
pub(super) fn parse_layouts(text: &str) -> Vec<Saved> {
    let mut out: Vec<Saved> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Some((name, rest)) = line.split_once('=') else { continue };
        let name = name.trim();
        if name.is_empty() || out.iter().any(|s| s.name == name) || out.len() >= SAVED_MAX {
            continue;
        }
        let tab = rest.split_whitespace().find_map(|w| w.strip_prefix("onglet:")).map(Tab::from_key).unwrap_or(Tab::Tracks);
        out.push(Saved { name: name.to_string(), layout: Layout::parse(rest), tab });
    }
    out
}

pub(super) fn layouts_text(all: &[Saved]) -> String {
    let mut t = String::from("# Dispositions de la fenêtre Platine, gardées depuis le menu des espaces de travail (« Personnaliser »).\n# nom = ondes:oui|non decks:oui|non biblio:cachee|normale|grande editeur:flottant|droite|centre console:60…320 onglet:nom\n");
    for s in all {
        t.push_str(&format!("{} = {} onglet:{}\n", s.name, s.layout.to_text(), s.tab.key()));
    }
    t
}

impl Gui {
    /// Ouvre l'éditeur sur le set du deck `d`.
    /// Change d'espace de travail, et prépare ce qu'il montre.
    pub(super) fn set_workspace(&mut self, ws: Workspace, s: &Snap) {
        self.ws = ws;
        self.layout = ws.layout();
        self.layout_name = None;
        match ws {
            Workspace::Prep => self.tab = Tab::Tracks,
            Workspace::Analyse => {
                self.tab = Tab::Timeline;
                self.diag_open = true;
            }
            Workspace::Code | Workspace::Hybrid => self.ensure_editor(s),
            _ => {}
        }
    }

    /// Un éditeur ancré demande un set : il s'ouvre sur celui du deck actif (sinon le premier set chargé).
    pub(super) fn ensure_editor(&mut self, s: &Snap) {
        if self.editor.is_some() {
            return;
        }
        let set = |d: usize| match &s.decks[d].content {
            Content::Set { path, name, .. } => Some((d, path.clone(), name.clone())),
            _ => None,
        };
        if let Some((d, path, name)) = set(self.focus).or_else(|| (0..DECKS).find_map(set)) {
            self.open_editor(d, &path, &name);
        }
    }

    /// Met en service une disposition gardée (la n-ième, 0 : la première).
    pub(super) fn set_saved(&mut self, i: usize, s: &Snap) {
        let Some(sv) = self.layouts.get(i).cloned() else { return };
        self.layout = sv.layout;
        self.tab = sv.tab;
        self.layout_name = Some(sv.name);
        if sv.layout.editor != Dock::Float {
            self.ensure_editor(s);
        }
    }

    /// Garde la disposition en service sous `name` (un nom déjà pris est remplacé) et l'écrit.
    pub(super) fn keep_layout(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.contains('=') || name.starts_with('#') {
            return Err("donne un nom à la disposition (sans « = »)".into());
        }
        let saved = Saved { name: name.to_string(), layout: self.layout, tab: self.tab };
        match self.layouts.iter().position(|s| s.name == name) {
            Some(i) => self.layouts[i] = saved,
            None if self.layouts.len() >= SAVED_MAX => return Err(format!("{SAVED_MAX} dispositions au plus : supprimes-en une")),
            None => self.layouts.push(saved),
        }
        self.layout_name = Some(name.to_string());
        self.write_layouts()
    }

    pub(super) fn write_layouts(&self) -> Result<(), String> {
        let file = layouts_file();
        file.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&file, layouts_text(&self.layouts))).map_err(|e| format!("{} : {e}", file.display()))
    }

    /// « Personnaliser » : règle ce que montre la fenêtre et garde la disposition sous un nom.
    pub(super) fn layout_window(&mut self, ctx: &egui::Context, s: &Snap) {
        let mut open = self.layout_open;
        let before = self.layout;
        let (mut keep, mut drop, mut pick, mut reset) = (false, None, None, false);
        egui::Window::new("Disposition de la fenêtre").open(&mut open).collapsible(false).resizable(false).default_pos(ctx.content_rect().left_top() + Vec2::new(120.0, 70.0)).show(ctx, |ui| {
            let l = &mut self.layout;
            ui.checkbox(&mut l.waves, "formes d'onde en haut");
            ui.checkbox(&mut l.decks, "decks et console de mixage");
            ui.horizontal(|ui| {
                ui.label("bibliothèque :");
                for (v, t) in [(LibSize::Hidden, "cachée"), (LibSize::Normal, "normale"), (LibSize::Big, "en grand")] {
                    ui.selectable_value(&mut l.library, v, t);
                }
            });
            ui.horizontal(|ui| {
                ui.label("éditeur de code :");
                for (v, t) in [(Dock::Float, "fenêtre flottante"), (Dock::Side, "ancré à droite"), (Dock::Center, "à la place des decks")] {
                    ui.selectable_value(&mut l.editor, v, t);
                }
            });
            ui.horizontal(|ui| {
                ui.label("console de commandes :");
                ui.add(egui::Slider::new(&mut l.console, CONSOLE_MIN..=CONSOLE_MAX).step_by(2.0).suffix(" px"));
            });
            ui.label(RichText::new("L'onglet du bas ouvert en ce moment est gardé avec la disposition.").small().color(DIM));
            ui.separator();
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut self.layout_new).hint_text("nom de la disposition").desired_width(170.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.add(pill("GARDER", false, GREEN)).on_hover_text("Garde la disposition sous ce nom (un nom déjà pris est remplacé) ; elle s'ajoute au menu des espaces de travail").clicked() || enter {
                    keep = true;
                }
                if ui.add(pill("REVENIR", false, DIM)).on_hover_text(format!("Revient à l'espace {}", self.ws.label())).clicked() {
                    reset = true;
                }
            });
            for (i, sv) in self.layouts.iter().enumerate() {
                ui.horizontal(|ui| {
                    let on = self.layout_name.as_deref() == Some(sv.name.as_str());
                    if ui.add(pill(&sv.name, on, GOLD)).on_hover_text(format!("{}{}", sv.layout.to_text(), self.key_hint(&Act::Workspace(Workspace::ALL.len() + i + 1)))).clicked() {
                        pick = Some(i);
                    }
                    if ui.small_button("✕").on_hover_text("Supprime cette disposition gardée").clicked() {
                        drop = Some(i);
                    }
                });
            }
            if self.layouts.is_empty() {
                ui.label(RichText::new("Aucune disposition gardée pour l'instant.").small().color(DIM));
            }
        });
        self.layout_open = open;
        // Réglée à la main : ce n'est plus la disposition gardée telle quelle.
        if self.layout != before {
            if self.layout.editor != Dock::Float {
                self.ensure_editor(s);
            }
            if self.layout_name.as_ref().is_some_and(|n| self.layouts.iter().any(|sv| &sv.name == n && sv.layout != self.layout)) {
                self.layout_name = None;
            }
        }
        if reset {
            self.set_workspace(self.ws, s);
        }
        if let Some(i) = pick {
            self.set_saved(i, s);
        }
        if keep {
            let name = std::mem::take(&mut self.layout_new);
            match self.keep_layout(&name) {
                Ok(()) => say(format!("  ✓ disposition « {} » gardée", name.trim())),
                Err(e) => {
                    self.layout_new = name;
                    say(format!("  ✗ {e}"));
                }
            }
        }
        if let Some(i) = drop {
            let gone = self.layouts.remove(i);
            if self.layout_name.as_deref() == Some(gone.name.as_str()) {
                self.layout_name = None;
            }
            match self.write_layouts() {
                Ok(()) => say(format!("  disposition « {} » supprimée", gone.name)),
                Err(e) => say(format!("  ✗ {e}")),
            }
        }
    }
}
