//! Raccourcis clavier de la fenêtre : une seule table (action, touches d'origine, description),
//! d'où sortent à la fois ce que font les touches et l'aide F1.
//!
//! `%LOCALAPPDATA%\platine\raccourcis.txt` change les touches, action par action, et peut poser
//! une commande de la console sur une touche :
//!
//! ```text
//! lecture = Espace, Alt+P     # deux touches pour la même action
//! mix = Ctrl+M                # la touche est reprise à l'action qui l'avait
//! tap = aucun                 # plus de raccourci
//! hot* = *, Maj+F*            # une famille : * vaut 1 … 8
//! hot3 = Q                    # un seul membre de la famille
//! > mix {deck} 16 = Ctrl+J    # une commande ; {deck} : le deck actif
//! ```

use egui::Key;

use crate::library::fold;

/// Ce qu'une touche déclenche.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Play,
    Cue,
    Sync,
    Keylock,
    KeySync,
    Hot(usize),
    DeckPrev,
    DeckNext,
    Pfl,
    Mix,
    Loop,
    LoopHalf,
    LoopDouble,
    /// Tenu : retour en place au lâcher.
    Roll,
    /// Tenu : retour en place au lâcher.
    Reverse,
    JumpFwd,
    JumpBack,
    Slip,
    Echo,
    EchoOut,
    Brake,
    Spinback,
    Fx,
    /// Effet du rack du master, 1 … 5.
    MasterFx(usize),
    FilterDown,
    FilterUp,
    FilterReset,
    XfLeft,
    XfRight,
    XfA,
    XfB,
    Tap,
    /// 0 : basses, 1 : médiums, 2 : aigus.
    Kill(usize),
    NudgeDown,
    NudgeUp,
    Pad(usize),
    PadRecord(usize),
    /// Espace de travail, 1 … 5 ; 6 … 9 : les dispositions gardées par l'utilisateur.
    Workspace(usize),
    Help,
    Reload,
    /// Une commande de la console (`{deck}` : le deck actif).
    Cmd(String),
}

/// Une ligne de la table : une action, ou une famille de `n` actions numérotées.
struct Row {
    section: &'static str,
    id: &'static str,
    /// 0 : une action ; sinon une famille (`*` dans les touches vaut 1 … n).
    n: usize,
    keys: &'static str,
    what: &'static str,
    act: fn(usize) -> Act,
    /// La touche maintenue répète le geste.
    repeat: bool,
}

const fn row(section: &'static str, id: &'static str, keys: &'static str, what: &'static str, act: fn(usize) -> Act) -> Row {
    Row { section, id, n: 0, keys, what, act, repeat: false }
}

const DECK: &str = "Deck actif";
const LOOPS: &str = "Boucles et sauts";
const FX: &str = "Effets du deck";
const MASTER: &str = "Master";
const SAMPLER: &str = "Sampler";
const WINDOW: &str = "Fenêtre";
const COMMANDS: &str = "Commandes";

/// La table : tout ce qu'une touche peut faire, avec ses touches d'origine.
const TABLE: [Row; 42] = [
    row(DECK, "lecture", "Espace, Alt+P", "lecture / pause", |_| Act::Play),
    row(DECK, "cue", "Alt+C", "CUE", |_| Act::Cue),
    row(DECK, "sync", "Alt+S", "SYNC", |_| Act::Sync),
    row(DECK, "keylock", "Alt+K", "KEYLOCK", |_| Act::Keylock),
    row(DECK, "key-sync", "Alt+T", "KEY SYNC : s'accorde au morceau qui joue", |_| Act::KeySync),
    Row { n: 8, ..row(DECK, "hot", "*, Maj+F*", "hot cues (touches du haut du clavier, AZERTY ou QWERTY)", Act::Hot) },
    Row { repeat: true, ..row(DECK, "deck-precedent", "Alt+←", "deck actif précédent (cadre lumineux) ; un clic sur un deck aussi", |_| Act::DeckPrev) },
    Row { repeat: true, ..row(DECK, "deck-suivant", "Alt+→", "deck actif suivant", |_| Act::DeckNext) },
    row(DECK, "casque", "Alt+H", "pré-écoute au casque", |_| Act::Pfl),
    row(DECK, "mix", "Alt+M", "MIX : transition vers le deck actif", |_| Act::Mix),
    row(LOOPS, "boucle", "Alt+L", "boucle (taille réglée)", |_| Act::Loop),
    row(LOOPS, "boucle-moitie", "Alt+,", "boucle ÷2", |_| Act::LoopHalf),
    row(LOOPS, "boucle-double", "Alt+.", "boucle ×2", |_| Act::LoopDouble),
    row(LOOPS, "roll", "Alt+R", "roll (tenu), retour en place au lâcher", |_| Act::Roll),
    row(LOOPS, "reverse", "Alt+V", "reverse / censor (tenu) : le morceau à l'envers, retour en place au lâcher", |_| Act::Reverse),
    Row { repeat: true, ..row(LOOPS, "saut-avant", "Alt+↑", "saut en avant (jumpsize)", |_| Act::JumpFwd) },
    Row { repeat: true, ..row(LOOPS, "saut-arriere", "Alt+↓", "saut en arrière", |_| Act::JumpBack) },
    row(LOOPS, "slip", "Alt+G", "SLIP", |_| Act::Slip),
    row(FX, "echo", "Alt+E", "écho", |_| Act::Echo),
    row(FX, "echo-out", "Alt+O", "echo out", |_| Act::EchoOut),
    row(FX, "brake", "Alt+B", "brake", |_| Act::Brake),
    row(FX, "spinback", "Alt+W", "spinback", |_| Act::Spinback),
    row(FX, "effet", "Alt+F", "effet : gate → flanger → rien", |_| Act::Fx),
    Row { n: 5, ..row(MASTER, "fx-master", "Ctrl+*", "effets du master : écho, reverb, phaser, flanger, filtre", Act::MasterFx) },
    row(MASTER, "filtre-moins", "←", "filtre master vers les basses", |_| Act::FilterDown),
    row(MASTER, "filtre-plus", "→", "filtre master vers les aigus", |_| Act::FilterUp),
    row(MASTER, "filtre-neutre", "Échap", "filtre master au neutre", |_| Act::FilterReset),
    Row { repeat: true, ..row(MASTER, "crossfader-gauche", "PgPréc", "crossfader vers A", |_| Act::XfLeft) },
    Row { repeat: true, ..row(MASTER, "crossfader-droite", "PgSuiv", "crossfader vers B", |_| Act::XfRight) },
    row(MASTER, "tout-a", "Début", "crossfader tout A", |_| Act::XfA),
    row(MASTER, "tout-b", "Fin", "crossfader tout B", |_| Act::XfB),
    row(MASTER, "tap", "F3", "tap tempo", |_| Act::Tap),
    row(MASTER, "kill-basses", "F6", "kill des basses du master", |_| Act::Kill(0)),
    row(MASTER, "kill-mediums", "F7", "kill des médiums du master", |_| Act::Kill(1)),
    row(MASTER, "kill-aigus", "F8", "kill des aigus du master", |_| Act::Kill(2)),
    Row { repeat: true, ..row(MASTER, "nudge-moins", "F9", "nudge -5 ms", |_| Act::NudgeDown) },
    Row { repeat: true, ..row(MASTER, "nudge-plus", "F10", "nudge +5 ms", |_| Act::NudgeUp) },
    Row { n: 8, ..row(SAMPLER, "pad", "Ctrl+F*", "pads du sampler", Act::Pad) },
    Row { n: 8, ..row(SAMPLER, "pad-enregistre", "Ctrl+Maj+F*", "sampler : enregistre 4 mesures dans le pad", Act::PadRecord) },
    Row { n: 9, ..row(WINDOW, "espace", "Alt+*", "espace de travail : performance DJ, live coding, hybride, préparation, analyse ; 6 … 9 : tes dispositions gardées", Act::Workspace) },
    row(WINDOW, "aide", "F1", "cette aide", |_| Act::Help),
    row(WINDOW, "relire", "F5", "relire le set .dj et raccourcis.txt", |_| Act::Reload),
];

/// Une touche et ses modificateurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

/// Chiffre du haut du clavier : reconnu par sa place (AZERTY sans Maj compris).
fn is_digit(k: Key) -> bool {
    use Key::*;
    matches!(k, Num0 | Num1 | Num2 | Num3 | Num4 | Num5 | Num6 | Num7 | Num8 | Num9)
}

fn is_fkey(k: Key) -> bool {
    k.name().starts_with('F') && k.name().len() > 1 && k.name()[1..].chars().all(|c| c.is_ascii_digit())
}

/// Signe de ponctuation : selon le clavier il faut Maj pour le taper, donc Maj ne compte pas.
fn is_punct(k: Key) -> bool {
    use Key::*;
    matches!(
        k,
        Colon | Comma | Minus | Period | Plus | Equals | Semicolon | Backslash | Slash | Pipe | Questionmark | Exclamationmark | OpenBracket | CloseBracket | OpenCurlyBracket | CloseCurlyBracket | Backtick | Quote
    )
}

/// Nom d'une touche, comme on l'écrit dans `raccourcis.txt`.
fn key_label(k: Key) -> &'static str {
    match k {
        Key::Space => "Espace",
        Key::Escape => "Échap",
        Key::Enter => "Entrée",
        Key::Backspace => "Retour",
        Key::Insert => "Inser",
        Key::Delete => "Suppr",
        Key::Home => "Début",
        Key::End => "Fin",
        Key::PageUp => "PgPréc",
        Key::PageDown => "PgSuiv",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::Minus => "-",
        k => k.symbol_or_name(),
    }
}

fn key_parse(name: &str) -> Option<Key> {
    let k = match fold(name).as_str() {
        "espace" | "space" | "barre" => Key::Space,
        "echap" | "esc" | "escape" => Key::Escape,
        "entree" | "enter" | "return" => Key::Enter,
        "tab" => Key::Tab,
        "retour" | "backspace" | "effacer" => Key::Backspace,
        "inser" | "insert" => Key::Insert,
        "suppr" | "delete" | "del" => Key::Delete,
        "debut" | "home" => Key::Home,
        "fin" | "end" => Key::End,
        "pgprec" | "pageup" | "pgup" | "pagehaut" => Key::PageUp,
        "pgsuiv" | "pagedown" | "pgdn" | "pagebas" => Key::PageDown,
        "←" | "gauche" | "left" => Key::ArrowLeft,
        "→" | "droite" | "right" => Key::ArrowRight,
        "↑" | "haut" | "up" => Key::ArrowUp,
        "↓" | "bas" | "down" => Key::ArrowDown,
        "virgule" => Key::Comma,
        "point" => Key::Period,
        "pointvirgule" | "point-virgule" => Key::Semicolon,
        "plus" => Key::Plus,
        "moins" => Key::Minus,
        "egal" => Key::Equals,
        _ => return Key::from_name(name).or_else(|| Key::from_name(&name.to_uppercase())),
    };
    Some(k)
}

impl Chord {
    /// `Ctrl+Maj+F3`, `Alt+,`, `Espace`.
    pub fn parse(s: &str) -> Result<Chord, String> {
        let s = s.trim();
        // La touche « + » elle-même : `+` ou `Alt++`.
        let (mods, key) = if s == "+" {
            ("", "+")
        } else if let Some(m) = s.strip_suffix("++") {
            (m, "+")
        } else {
            s.rsplit_once('+').unwrap_or(("", s))
        };
        let mut c = Chord { ctrl: false, alt: false, shift: false, key: key_parse(key.trim()).ok_or_else(|| format!("touche inconnue « {} »", key.trim()))? };
        for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
            match fold(m).as_str() {
                "ctrl" | "control" => c.ctrl = true,
                "alt" => c.alt = true,
                "maj" | "shift" => c.shift = true,
                _ => return Err(format!("modificateur inconnu « {m} » (Ctrl, Alt, Maj)")),
            }
        }
        if c.ctrl && c.alt {
            return Err("Ctrl+Alt, c'est AltGr : il sert à taper des caractères, pas à un raccourci".into());
        }
        Ok(c)
    }

    pub fn label(&self) -> String {
        format!("{}{}{}{}", if self.ctrl { "Ctrl+" } else { "" }, if self.alt { "Alt+" } else { "" }, if self.shift { "Maj+" } else { "" }, key_label(self.key))
    }

    /// Marche même pendant qu'on tape une commande ou une recherche : Alt, les touches F,
    /// Ctrl+chiffre, PgPréc / PgSuiv. Le reste appartient au champ de texte.
    pub fn while_typing(&self) -> bool {
        self.alt || is_fkey(self.key) || (self.ctrl && is_digit(self.key)) || matches!(self.key, Key::PageUp | Key::PageDown)
    }

    fn hits(&self, key: Key, physical: Option<Key>) -> bool {
        if is_digit(self.key) { physical.unwrap_or(key) == self.key } else { key == self.key }
    }
}

/// Une touche affectée.
#[derive(Clone, Debug)]
pub struct Bind {
    pub chord: Chord,
    pub act: Act,
    pub repeat: bool,
}

/// Une ligne de l'aide.
#[derive(Clone, Debug, PartialEq)]
pub struct HelpRow {
    pub section: &'static str,
    /// Les touches (« — » : aucune).
    pub keys: String,
    pub what: String,
    /// Le nom à écrire dans `raccourcis.txt`.
    pub id: String,
}

/// Les touches d'une action (ou d'un membre d'une famille), d'origine ou venues du fichier.
struct Slot {
    row: usize,
    /// 0 pour une action seule, 1 … n dans une famille.
    i: usize,
    chords: Vec<Chord>,
    /// Ligne du fichier qui les a posées (0 : d'origine).
    line: usize,
}

/// Les raccourcis en vigueur.
pub struct Keys {
    binds: Vec<Bind>,
    help: Vec<HelpRow>,
    /// Ce qui n'a pas été compris dans le fichier, et les touches prises deux fois.
    pub notes: Vec<String>,
    /// Lignes du fichier prises en compte.
    pub custom: usize,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys::parse("")
    }
}

/// Découpe `Alt+,, Espace` : une virgule juste après un `+` (ou seule) est la touche virgule.
fn split_chords(s: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    for ch in s.chars() {
        if ch == ',' && !(cur.trim().is_empty() || cur.trim_end().ends_with('+')) {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn none_word(s: &str) -> bool {
    matches!(fold(s.trim()).as_str(), "" | "aucun" | "aucune" | "rien" | "none" | "-" | "—")
}

/// Fichier des raccourcis de l'utilisateur.
pub fn file() -> std::path::PathBuf {
    crate::media::data_dir().join("raccourcis.txt")
}

impl Keys {
    /// Les raccourcis d'origine, changés par `raccourcis.txt` s'il existe.
    pub fn load() -> Keys {
        Keys::parse(&std::fs::read_to_string(file()).unwrap_or_default())
    }

    /// Les raccourcis d'origine, changés par le texte d'un `raccourcis.txt`.
    pub fn parse(text: &str) -> Keys {
        let mut slots: Vec<Slot> = Vec::new();
        for (r, row) in TABLE.iter().enumerate() {
            for i in if row.n == 0 { 0..=0 } else { 1..=row.n } {
                let chords = split_chords(row.keys).iter().filter_map(|c| Chord::parse(&c.replace('*', &i.to_string())).ok()).collect();
                slots.push(Slot { row: r, i, chords, line: 0 });
            }
        }
        // Commandes posées par le fichier : (texte, touches, ligne).
        let mut cmds: Vec<(String, Vec<Chord>, usize)> = Vec::new();
        let (mut notes, mut custom) = (Vec::new(), 0);
        for (n, raw) in text.lines().enumerate() {
            let n = n + 1;
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let is_cmd = line.starts_with('>');
            // Une commande peut contenir « # » et « = » : on coupe au dernier « = » entouré d'espaces.
            let cut = if is_cmd { line.rfind(" = ").map(|p| (p, p + 3)).or_else(|| line.rfind('=').map(|p| (p, p + 1))) } else { line.find('=').map(|p| (p, p + 1)) };
            let Some((a, b)) = cut else {
                notes.push(format!("✗ raccourcis.txt, ligne {n} : il manque « = » (nom = touche)"));
                continue;
            };
            let (name, mut keys) = (line[..a].trim(), &line[b..]);
            if !is_cmd && let Some(p) = keys.find('#') {
                keys = &keys[..p];
            }
            // Qui reçoit les touches : des places de la table, ou une commande.
            let targets: Vec<usize> = if is_cmd {
                let cmd = name[1..].trim();
                if cmd.is_empty() {
                    notes.push(format!("✗ raccourcis.txt, ligne {n} : commande vide après « > »"));
                    continue;
                }
                cmds.push((cmd.to_string(), Vec::new(), n));
                vec![]
            } else {
                let id = fold(name);
                let found: Vec<usize> = slots
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| {
                        let row = &TABLE[s.row];
                        if row.n == 0 { id == row.id } else { id == format!("{}*", row.id) || id == format!("{}{}", row.id, s.i) }
                    })
                    .map(|(k, _)| k)
                    .collect();
                if found.is_empty() {
                    notes.push(format!("✗ raccourcis.txt, ligne {n} : action inconnue « {name} » (les noms sont dans l'aide, F1)"));
                    continue;
                }
                found
            };
            let family = targets.len() > 1;
            let texts = if none_word(keys) { Vec::new() } else { split_chords(keys) };
            if family && let Some(t) = texts.iter().find(|t| !t.contains('*')) {
                notes.push(format!("✗ raccourcis.txt, ligne {n} : « {name} » est une famille, il faut « * » dans la touche (« {t} »)"));
                continue;
            }
            // Les touches de chaque cible ; une touche mal écrite annule la ligne.
            let mut sets: Vec<Vec<Chord>> = Vec::new();
            let mut bad = None;
            for k in 0..targets.len().max(1) {
                let i = targets.get(k).map(|t| slots[*t].i).unwrap_or(0);
                let mut set = Vec::new();
                for t in &texts {
                    match Chord::parse(&t.replace('*', &i.to_string())) {
                        Ok(c) if !set.contains(&c) => set.push(c),
                        Ok(_) => {}
                        Err(e) => bad = Some(e),
                    }
                }
                sets.push(set);
            }
            if let Some(e) = bad {
                notes.push(format!("✗ raccourcis.txt, ligne {n} : {e}"));
                if is_cmd {
                    cmds.pop();
                }
                continue;
            }
            custom += 1;
            // Une touche n'a qu'un maître : elle est reprise à qui l'avait.
            for set in &sets {
                for c in set {
                    for s in slots.iter_mut().filter(|s| s.chords.contains(c)) {
                        if s.line > 0 && s.line != n {
                            notes.push(format!("⚠ raccourcis.txt, ligne {n} : {} était déjà pris par « {} » (ligne {}) — la dernière ligne l'emporte", c.label(), slot_id(s), s.line));
                        }
                        s.chords.retain(|x| x != c);
                    }
                    for (cmd, chords, l) in cmds.iter_mut().filter(|(_, ch, l)| *l != n && ch.contains(c)) {
                        notes.push(format!("⚠ raccourcis.txt, ligne {n} : {} était déjà pris par « > {cmd} » (ligne {l}) — la dernière ligne l'emporte", c.label()));
                        chords.retain(|x| x != c);
                    }
                }
            }
            if is_cmd {
                if let Some(last) = cmds.last_mut() {
                    last.1 = sets.remove(0);
                }
            } else {
                for (t, set) in targets.iter().zip(sets) {
                    slots[*t].chords = set;
                    slots[*t].line = n;
                }
            }
        }
        cmds.retain(|(_, chords, _)| !chords.is_empty());

        let mut binds = Vec::new();
        for s in &slots {
            let row = &TABLE[s.row];
            for c in &s.chords {
                binds.push(Bind { chord: *c, act: (row.act)(s.i), repeat: row.repeat });
            }
        }
        for (cmd, chords, _) in &cmds {
            for c in chords {
                binds.push(Bind { chord: *c, act: Act::Cmd(cmd.clone()), repeat: false });
            }
        }
        let help = help_rows(&slots, &cmds);
        Keys { binds, help, notes, custom }
    }

    /// L'action d'une touche. Maj ne compte pas pour un chiffre ou un signe de ponctuation
    /// quand rien n'est posé sur la touche avec Maj (selon le clavier, il faut Maj pour les taper).
    pub fn find(&self, key: Key, physical: Option<Key>, m: egui::Modifiers) -> Option<&Bind> {
        // AltGr (Ctrl+Alt) sert à taper des caractères : jamais un raccourci.
        if m.ctrl && m.alt {
            return None;
        }
        let hit = |shift: bool, loose: bool| self.binds.iter().find(|b| b.chord.ctrl == m.ctrl && b.chord.alt == m.alt && b.chord.shift == shift && b.chord.hits(key, physical) && (!loose || is_digit(b.chord.key) || is_punct(b.chord.key)));
        hit(m.shift, false).or_else(|| if m.shift { hit(false, true) } else { None })
    }

    /// L'aide : une ligne par action (une famille tient sur une ligne tant qu'elle suit son modèle).
    pub fn help(&self) -> &[HelpRow] {
        &self.help
    }

    /// Les touches d'une action, pour une bulle d'aide (« Alt+P · Espace »), vide s'il n'y en a pas.
    pub fn keys_of(&self, act: &Act) -> String {
        self.binds.iter().filter(|b| b.act == *act).map(|b| b.chord.label()).collect::<Vec<_>>().join(" · ")
    }
}

fn slot_id(s: &Slot) -> String {
    let row = &TABLE[s.row];
    if row.n == 0 { row.id.to_string() } else { format!("{}{}", row.id, s.i) }
}

fn chords_text(chords: &[Chord]) -> String {
    if chords.is_empty() { "—".into() } else { chords.iter().map(Chord::label).collect::<Vec<_>>().join(" · ") }
}

/// Les touches d'une famille en une ligne (« Maj+F1 … F8 »), si chaque membre suit le même modèle.
fn family_text(members: &[&Slot]) -> Option<String> {
    let first = members.first()?;
    let n = members.len();
    if first.chords.is_empty() {
        return members.iter().all(|m| m.chords.is_empty()).then(|| "—".to_string());
    }
    let mut parts = Vec::new();
    for (j, c) in first.chords.iter().enumerate() {
        // Le modèle : mêmes modificateurs, et la touche porte le numéro du membre.
        let label = c.label();
        let pattern = label.strip_suffix('1')?;
        for m in members {
            if m.chords.len() != first.chords.len() || m.chords[j].label() != format!("{pattern}{}", m.i) {
                return None;
            }
        }
        let tail = if pattern.ends_with('F') { "F" } else { "" };
        parts.push(format!("{label} … {tail}{n}"));
    }
    Some(parts.join(" · "))
}

fn help_rows(slots: &[Slot], cmds: &[(String, Vec<Chord>, usize)]) -> Vec<HelpRow> {
    let mut out = Vec::new();
    for (r, row) in TABLE.iter().enumerate() {
        let members: Vec<&Slot> = slots.iter().filter(|s| s.row == r).collect();
        if row.n == 0 {
            out.push(HelpRow { section: row.section, keys: chords_text(&members[0].chords), what: row.what.to_string(), id: row.id.to_string() });
        } else if let Some(keys) = family_text(&members) {
            out.push(HelpRow { section: row.section, keys, what: row.what.to_string(), id: format!("{}*", row.id) });
        } else {
            for m in members {
                out.push(HelpRow { section: row.section, keys: chords_text(&m.chords), what: format!("{} — n° {}", row.what.split(" (").next().unwrap_or(row.what), m.i), id: slot_id(m) });
            }
        }
    }
    for (cmd, chords, _) in cmds {
        out.push(HelpRow { section: COMMANDS, keys: chords_text(chords), what: format!("> {cmd}"), id: String::new() });
    }
    out
}

/// Sections de l'aide, dans l'ordre.
pub const SECTIONS: [&str; 7] = [DECK, LOOPS, FX, MASTER, SAMPLER, WINDOW, COMMANDS];

/// Un `raccourcis.txt` de départ : toutes les actions, avec leurs touches d'origine, en commentaire.
pub fn template() -> String {
    let mut t = String::from(
        "# Raccourcis de la fenêtre Platine — une ligne par action : nom = touche, touche\n\
         # Enlève le « # » du début d'une ligne et change la touche. « aucun » retire le raccourci.\n\
         # Une touche reprise par une ligne est retirée à l'action qui l'avait.\n\
         # Touches : lettres, chiffres, F1 … F12, Espace, Échap, Entrée, Tab, Retour, Suppr, Inser,\n\
         #           ← → ↑ ↓ (ou Gauche Droite Haut Bas), PgPréc, PgSuiv, Début, Fin, signes ( , . ; - + = / )\n\
         #           avec Ctrl, Alt, Maj devant : Ctrl+Maj+F3. Pas Ctrl+Alt (c'est AltGr).\n\
         # Famille : « * » vaut le numéro (hot* = *, Maj+F*) ; un seul membre : hot3 = Q\n\
         # Une commande de la console sur une touche, {deck} étant le deck actif :\n\
         #   > mix {deck} 16 = Ctrl+J\n\
         # Pendant qu'on tape dans un champ, seuls marchent Alt+touche, F1 … F12, Ctrl+chiffre, PgPréc, PgSuiv.\n\
         # Relire ce fichier sans relancer : F5, ou « Relire » dans l'aide (F1).\n",
    );
    let defaults = Keys::default();
    let mut section = "";
    for h in defaults.help() {
        if h.section != section {
            section = h.section;
            t.push_str(&format!("\n# — {section} —\n"));
        }
        // Une famille : son modèle d'origine, tel qu'on l'écrit.
        let keys = TABLE.iter().find(|r| r.n > 0 && format!("{}*", r.id) == h.id).map(|r| r.keys.to_string()).unwrap_or_else(|| h.keys.replace(" · ", ", ").replace('—', "aucun"));
        t.push_str(&format!("# {:<28} # {}\n", format!("{} = {}", h.id, keys), h.what));
    }
    t
}

/// `platine raccourcis` : les raccourcis en vigueur, et ce qui cloche dans le fichier.
pub fn run() -> Result<(), String> {
    let keys = Keys::load();
    let f = file();
    println!("Raccourcis de la fenêtre — {} ({})", f.display(), if f.exists() { format!("{} ligne(s) prise(s) en compte", keys.custom) } else { "absent : touches d'origine".to_string() });
    for section in SECTIONS {
        let rows: Vec<&HelpRow> = keys.help().iter().filter(|h| h.section == section).collect();
        if rows.is_empty() {
            continue;
        }
        println!("\n{section}");
        for h in rows {
            println!("  {:<26} {:<18} {}", h.keys, h.id, h.what);
        }
    }
    for n in &keys.notes {
        println!("\n{n}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    const NONE: Modifiers = Modifiers::NONE;
    const ALT: Modifiers = Modifiers::ALT;
    const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    const SHIFT: Modifiers = Modifiers::SHIFT;

    fn act(k: &Keys, key: Key, physical: Option<Key>, m: Modifiers) -> Option<Act> {
        k.find(key, physical, m).map(|b| b.act.clone())
    }

    #[test]
    fn touches_d_origine() {
        let k = Keys::default();
        assert!(k.notes.is_empty());
        // Chaque touche d'origine de la table se lit, et aucune n'est posée deux fois.
        for row in &TABLE {
            for c in split_chords(row.keys) {
                assert!(Chord::parse(&c.replace('*', "1")).is_ok(), "{} : {c}", row.id);
            }
        }
        for (i, a) in k.binds.iter().enumerate() {
            assert!(!k.binds[..i].iter().any(|b| b.chord == a.chord), "{} posée deux fois", a.chord.label());
        }
        // Les noms sont uniques.
        for (i, h) in k.help().iter().enumerate() {
            assert!(!k.help()[..i].iter().any(|o| o.id == h.id), "{}", h.id);
        }
        assert_eq!(act(&k, Key::P, Some(Key::P), ALT), Some(Act::Play));
        assert_eq!(act(&k, Key::Space, Some(Key::Space), NONE), Some(Act::Play));
        assert_eq!(act(&k, Key::V, None, ALT), Some(Act::Reverse));
        // Chiffres du haut du clavier : par leur place (en AZERTY la touche logique est autre chose).
        assert_eq!(act(&k, Key::Quote, Some(Key::Num3), NONE), Some(Act::Hot(3)));
        assert_eq!(act(&k, Key::Num3, None, NONE), Some(Act::Hot(3)));
        assert_eq!(act(&k, Key::Num3, Some(Key::Num3), SHIFT), Some(Act::Hot(3)), "Maj+chiffre : comme le chiffre, rien d'autre n'y est posé");
        assert_eq!(act(&k, Key::F3, None, SHIFT), Some(Act::Hot(3)));
        assert_eq!(act(&k, Key::F3, None, NONE), Some(Act::Tap));
        assert_eq!(act(&k, Key::F2, None, CTRL), Some(Act::Pad(2)));
        assert_eq!(act(&k, Key::F2, None, CTRL | SHIFT), Some(Act::PadRecord(2)));
        assert_eq!(act(&k, Key::Num2, Some(Key::Num2), CTRL), Some(Act::MasterFx(2)));
        // Alt+1 … 5 : les espaces de travail (jamais atteints avant la table : pris par « Alt+lettre »).
        assert_eq!(act(&k, Key::Num3, Some(Key::Num3), ALT), Some(Act::Workspace(3)));
        assert_eq!(act(&k, Key::Num6, Some(Key::Num6), ALT), Some(Act::Workspace(6)), "6 … 9 : les dispositions gardées");
        assert_eq!(act(&k, Key::Num0, Some(Key::Num0), ALT), None);
        // Ponctuation : Maj ne compte pas (Alt+. demande Maj en AZERTY).
        assert_eq!(act(&k, Key::Period, None, ALT | SHIFT), Some(Act::LoopDouble));
        assert_eq!(act(&k, Key::Comma, None, ALT), Some(Act::LoopHalf));
        // Une lettre avec Maj en plus n'est pas le même raccourci ; AltGr n'en est jamais un.
        assert_eq!(act(&k, Key::P, None, ALT | SHIFT), None);
        assert_eq!(act(&k, Key::P, None, ALT | CTRL), None);
        assert_eq!(act(&k, Key::P, None, NONE), None);
        // Ce qui marche pendant la saisie d'une commande.
        let typing = |s: &str| Chord::parse(s).unwrap().while_typing();
        assert!(typing("Alt+P") && typing("F3") && typing("Ctrl+F2") && typing("Ctrl+2") && typing("PgPréc"));
        assert!(!typing("Espace") && !typing("3") && !typing("←") && !typing("Ctrl+M") && !typing("Échap"));
        // Répétition : seulement là où tenir la touche a un sens.
        let rep = |key, m| k.find(key, None, m).unwrap().repeat;
        assert!(rep(Key::F9, NONE) && rep(Key::PageUp, NONE) && rep(Key::ArrowUp, ALT));
        assert!(!rep(Key::F1, NONE) && !rep(Key::P, ALT) && !rep(Key::F3, NONE));
    }

    #[test]
    fn touches_ecrites_et_relues() {
        for s in ["Ctrl+Maj+F3", "Alt+,", "Alt+.", "Espace", "Échap", "PgPréc", "PgSuiv", "Début", "Fin", "←", "Alt+↑", "Ctrl+5", "Q", "Alt++", "+", "Alt+-", "Suppr", "Entrée"] {
            let c = Chord::parse(s).unwrap_or_else(|e| panic!("{s} : {e}"));
            assert_eq!(c.label(), s);
            assert_eq!(Chord::parse(&c.label()).unwrap(), c);
        }
        // Autres écritures acceptées.
        assert_eq!(Chord::parse("alt + virgule").unwrap().label(), "Alt+,");
        assert_eq!(Chord::parse("shift+f3").unwrap().label(), "Maj+F3");
        assert_eq!(Chord::parse("ctrl+gauche").unwrap().label(), "Ctrl+←");
        assert_eq!(Chord::parse("space").unwrap().label(), "Espace");
        assert_eq!(Chord::parse("a").unwrap().label(), "A");
        assert!(Chord::parse("Alt+Truc").unwrap_err().contains("touche inconnue"));
        assert!(Chord::parse("Super+P").unwrap_err().contains("modificateur inconnu"));
        assert!(Chord::parse("Ctrl+Alt+P").unwrap_err().contains("AltGr"));
        assert_eq!(split_chords("Alt+,, Espace , ,"), vec!["Alt+,", "Espace", ","]);
    }

    #[test]
    fn fichier_de_l_utilisateur() {
        let k = Keys::parse(
            "# mes touches\n\
             lecture = Entrée, Alt+P   # deux touches\n\
             mix = Ctrl+M\n\
             tap = aucun\n\
             hot3 = Q\n\
             pad* = Maj+*\n\
             > mix {deck} 16 = Ctrl+J\n\
             > pads a c#3 = x = Alt+=\n\
             Boucle-Moitié = Alt+;\n",
        );
        assert!(k.notes.is_empty(), "{:?}", k.notes);
        assert_eq!(k.custom, 8);
        assert_eq!(act(&k, Key::Enter, None, NONE), Some(Act::Play));
        assert_eq!(act(&k, Key::P, None, ALT), Some(Act::Play));
        assert_eq!(act(&k, Key::Space, None, NONE), None, "une ligne remplace les touches de l'action");
        assert_eq!(act(&k, Key::M, None, CTRL), Some(Act::Mix));
        assert_eq!(act(&k, Key::M, None, ALT), None);
        assert_eq!(act(&k, Key::F3, None, NONE), None);
        assert_eq!(act(&k, Key::Q, None, NONE), Some(Act::Hot(3)));
        assert_eq!(act(&k, Key::Num3, Some(Key::Num3), NONE), None);
        assert_eq!(act(&k, Key::Num4, Some(Key::Num4), NONE), Some(Act::Hot(4)));
        // Maj+chiffre porte maintenant les pads : il ne retombe plus sur le chiffre seul.
        assert_eq!(act(&k, Key::Num4, Some(Key::Num4), SHIFT), Some(Act::Pad(4)));
        assert_eq!(act(&k, Key::F4, None, CTRL), None);
        assert_eq!(act(&k, Key::J, None, CTRL), Some(Act::Cmd("mix {deck} 16".into())));
        assert_eq!(act(&k, Key::Equals, None, ALT), Some(Act::Cmd("pads a c#3 = x".into())));
        assert_eq!(act(&k, Key::Semicolon, None, ALT), Some(Act::LoopHalf));
        assert_eq!(k.keys_of(&Act::Play), "Entrée · Alt+P");
        assert_eq!(k.keys_of(&Act::Tap), "");

        // L'aide suit : la famille entamée est détaillée, celle qui a changé de modèle reste sur une ligne.
        let row = |id: &str| k.help().iter().find(|h| h.id == id).unwrap_or_else(|| panic!("{id} absent de l'aide")).clone();
        assert_eq!(row("lecture").keys, "Entrée · Alt+P");
        assert_eq!(row("tap").keys, "—");
        assert_eq!(row("hot3").keys, "Q");
        assert_eq!(row("hot4").keys, "4 · Maj+F4");
        assert!(row("hot4").what.ends_with("n° 4"));
        assert_eq!(row("pad*").keys, "Maj+1 … 8");
        assert_eq!(row("pad-enregistre*").keys, "Ctrl+Maj+F1 … F8");
        assert_eq!(row("espace*").keys, "Alt+1 … 9");
        assert!(k.help().iter().any(|h| h.section == COMMANDS && h.keys == "Ctrl+J" && h.what == "> mix {deck} 16"));
        let d = Keys::default();
        assert_eq!(d.help().iter().find(|h| h.id == "hot*").unwrap().keys, "1 … 8 · Maj+F1 … F8");
        assert!(d.help().iter().all(|h| h.section != COMMANDS));
        assert_eq!(d.help().len(), TABLE.len());
    }

    #[test]
    fn fichier_avec_des_erreurs() {
        let k = Keys::parse(
            "lecture Alt+P\n\
             danse = Alt+D\n\
             cue = Alt+Truc\n\
             pad* = Q\n\
             sync = Ctrl+Alt+S\n\
             > = Ctrl+J\n\
             echo = Alt+X\n\
             brake = Alt+X\n\
             > panic = Alt+X\n\
             slip = Alt+X, Alt+X\n",
        );
        let has = |n: usize, what: &str| k.notes.iter().any(|x| x.contains(&format!("ligne {n} ")) && x.contains(what));
        assert!(has(1, "il manque « = »"), "{:?}", k.notes);
        assert!(has(2, "action inconnue « danse »"));
        assert!(has(3, "touche inconnue « Truc »"));
        assert!(has(4, "famille"));
        assert!(has(5, "AltGr"));
        assert!(has(6, "commande vide"));
        // Une touche prise deux fois dans le fichier : la dernière ligne l'emporte, et c'est dit.
        assert!(has(8, "déjà pris par « echo » (ligne 7)"));
        assert!(has(9, "déjà pris par « brake » (ligne 8)"));
        assert!(has(10, "déjà pris par « > panic » (ligne 9)"));
        assert_eq!(k.notes.len(), 9);
        assert!(k.notes[..6].iter().all(|n| n.starts_with('✗')) && k.notes[6..].iter().all(|n| n.starts_with('⚠')));
        assert_eq!(act(&k, Key::X, None, ALT), Some(Act::Slip));
        assert_eq!(k.keys_of(&Act::Echo), "");
        assert!(k.help().iter().all(|h| h.section != COMMANDS), "une commande sans touche n'est pas gardée");
        // Les lignes fausses ne changent rien : les touches d'origine restent.
        assert_eq!(act(&k, Key::P, None, ALT), Some(Act::Play));
        assert_eq!(act(&k, Key::C, None, ALT), Some(Act::Cue));
        assert_eq!(act(&k, Key::F2, None, CTRL), Some(Act::Pad(2)));
        assert_eq!(act(&k, Key::S, None, ALT), Some(Act::Sync));
        assert_eq!(k.custom, 4);
    }

    #[test]
    fn modele_de_fichier() {
        let t = template();
        // Tel quel, tout est en commentaire : rien ne change.
        let k = Keys::parse(&t);
        assert_eq!((k.custom, k.notes.len()), (0, 0));
        // Chaque ligne décommentée se relit et redonne les touches d'origine.
        let body = t.split_once("\n# — ").map(|(_, b)| b).unwrap();
        let lines: Vec<&str> = body.lines().filter(|l| l.contains(" = ")).map(|l| l.trim_start_matches("# ")).collect();
        assert_eq!(lines.len(), TABLE.len());
        let k = Keys::parse(&lines.join("\n"));
        assert!(k.notes.is_empty(), "{:?}", k.notes);
        assert_eq!(k.custom, TABLE.len());
        let d = Keys::default();
        assert_eq!(k.help(), d.help());
        assert_eq!(k.binds.len(), d.binds.len());
        for b in &d.binds {
            assert!(k.binds.iter().any(|x| x.chord == b.chord && x.act == b.act), "{}", b.chord.label());
        }
    }
}
