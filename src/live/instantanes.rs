//! Instantanés de la console (`instant 1`, `rappel 1 [mesures]`) et macros : un seul geste
//! (une commande, un potard MIDI, un curseur) qui pilote plusieurs réglages à la fois.
//! Gardés dans `%LOCALAPPDATA%\platine\console.txt`.

use super::*;

/// Emplacements d'instantanés.
pub const SNAPS: usize = 8;
/// Actions datées qu'un rappel en fondu peut poser (le moteur en garde 256 en tout).
const MORPH_BUDGET: usize = 160;
/// Groupe des actions datées d'un fondu d'instantané : `rappel stop` les annule seules, sans
/// toucher aux autres (transition, stutter).
pub(crate) const SNAP_GROUP: u8 = 1;

/// Fondu d'instantané en cours (`rappel 2 8`) : d'où il part, où il va, et où il en est.
pub struct SnapFade {
    pub n: usize,
    from: Snapshot,
    to: Snapshot,
    /// Temps du maître du début, et durée en temps.
    start: f64,
    beats: f64,
    /// Avancement (0 … 1) au dernier passage de `tick`.
    pub t: f64,
}

/// L'état de la console à un instant : tranches, crossfader, isolateur et filtre du master,
/// échos et effets des decks, rack du master.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub strips: [Strip; DECKS],
    pub xf: f32,
    pub eq: [f32; 3],
    pub filter: f32,
    pub echo: [f32; DECKS],
    pub fx: [(u8, f32, f32); DECKS],
    pub mfx: [(bool, f32, f32); 5],
}

impl Snapshot {
    /// Les nombres, dans l'ordre du fichier.
    fn values(&self) -> Vec<f32> {
        let mut v = vec![self.xf, self.eq[0], self.eq[1], self.eq[2], self.filter];
        for d in 0..DECKS {
            let s = self.strips[d];
            v.extend([s.vol, s.eq[0], s.eq[1], s.eq[2], s.filter, s.assign as f32, self.echo[d], self.fx[d].0 as f32, self.fx[d].1, self.fx[d].2]);
        }
        for (on, amt, beats) in self.mfx {
            v.extend([if on { 1.0 } else { 0.0 }, amt, beats]);
        }
        v
    }

    fn from_values(v: &[f32]) -> Option<Snapshot> {
        if v.len() != 5 + DECKS * 10 + 15 || v.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let deck = |d: usize| &v[5 + d * 10..15 + d * 10];
        let m = &v[5 + DECKS * 10..];
        Some(Snapshot {
            xf: v[0].clamp(0.0, 1.0),
            eq: [v[1], v[2], v[3]].map(|g| g.clamp(0.0, 1.5)),
            filter: v[4].clamp(-1.0, 1.0),
            strips: std::array::from_fn(|d| {
                let k = deck(d);
                Strip { vol: k[0].clamp(0.0, 1.0), eq: [k[1], k[2], k[3]].map(|g| g.clamp(0.0, 1.5)), filter: k[4].clamp(-1.0, 1.0), assign: if [SIDE_A, SIDE_B, THRU].contains(&(k[5] as u8)) { k[5] as u8 } else { THRU } }
            }),
            echo: std::array::from_fn(|d| deck(d)[6].clamp(0.0, 1.0)),
            fx: std::array::from_fn(|d| ((deck(d)[7] as u8).min(2), deck(d)[8].clamp(1.0 / 32.0, 32.0), deck(d)[9].clamp(0.0, 1.0))),
            mfx: std::array::from_fn(|i| (m[i * 3] > 0.5, m[i * 3 + 1].clamp(0.0, 1.0), m[i * 3 + 2].clamp(1.0 / 16.0, 32.0))),
        })
    }

    /// La console à la fraction `t` (0 … 1) du fondu de `from` vers `to` : ce que le moteur joue
    /// à cet instant (mêmes courbes que `morph_snapshot`). Sert à faire suivre les curseurs
    /// affichés, et à s'arrêter en route.
    fn between(from: &Snapshot, to: &Snapshot, t: f64) -> Snapshot {
        if t <= 0.0 {
            return from.clone();
        }
        if t >= 1.0 {
            return to.clone();
        }
        let e = (0.5 - 0.5 * (std::f64::consts::PI * t).cos()) as f32;
        let mix = |a: f32, b: f32| a + (b - a) * e;
        // Ce qui bascule au début (côtés) est déjà à l'arrivée.
        let mut s = to.clone();
        for d in 0..DECKS {
            let (a, b) = (from.strips[d], to.strips[d]);
            s.strips[d].vol = mix(a.vol, b.vol);
            s.strips[d].eq = std::array::from_fn(|k| mix(a.eq[k], b.eq[k]));
            s.strips[d].filter = mix(a.filter, b.filter);
            s.echo[d] = mix(from.echo[d], to.echo[d]);
            let ((k0, b0, a0), (k1, b1, a1)) = (from.fx[d], to.fx[d]);
            s.fx[d] = match (k0, k1) {
                _ if from.fx[d] == to.fx[d] => to.fx[d],
                (0, 0) => from.fx[d],
                // L'effet descend, et ne sort qu'à la fin.
                (_, 0) => (k0, b0, mix(a0, 0.0)),
                _ => (k1, b1, mix(if k0 == k1 { a0 } else { 0.0 }, a1)),
            };
        }
        // Le crossfader glisse en ligne droite dans le moteur.
        s.xf = from.xf + (to.xf - from.xf) * t as f32;
        s.eq = std::array::from_fn(|k| mix(from.eq[k], to.eq[k]));
        s.filter = mix(from.filter, to.filter);
        for i in 0..to.mfx.len() {
            let ((on0, a0, b0), (on1, a1, b1)) = (from.mfx[i], to.mfx[i]);
            s.mfx[i] = match (on0, on1) {
                _ if from.mfx[i] == to.mfx[i] => to.mfx[i],
                (false, false) => to.mfx[i],
                (true, false) => (true, mix(a0, 0.0), b0),
                (_, true) => (true, mix(if on0 { a0 } else { 0.0 }, a1), b1),
            };
        }
        s
    }

    /// Ce qui change entre deux instantanés, en clair (pour l'annonce).
    fn diff(&self, to: &Snapshot) -> Vec<String> {
        let mut out = Vec::new();
        let ne = |a: f32, b: f32| (a - b).abs() > 0.005;
        if ne(self.xf, to.xf) {
            out.push(format!("crossfader {:.0} %", to.xf * 100.0));
        }
        for d in 0..DECKS {
            let (a, b) = (self.strips[d], to.strips[d]);
            let mut w = Vec::new();
            if ne(a.vol, b.vol) {
                w.push(format!("vol {:.0} %", b.vol * 100.0));
            }
            if (0..3).any(|k| ne(a.eq[k], b.eq[k])) {
                w.push("EQ".into());
            }
            if ne(a.filter, b.filter) {
                w.push(format!("filtre {:+.2}", b.filter));
            }
            if a.assign != b.assign {
                w.push("côté".into());
            }
            if ne(self.echo[d], to.echo[d]) {
                w.push(format!("écho {:.0} %", to.echo[d] * 100.0));
            }
            if self.fx[d].0 != to.fx[d].0 || (to.fx[d].0 != 0 && ne(self.fx[d].2, to.fx[d].2)) {
                w.push(fx_label(to.fx[d]));
            }
            if !w.is_empty() {
                out.push(format!("{} {}", deck_letter(d), w.join(", ")));
            }
        }
        if (0..3).any(|k| ne(self.eq[k], to.eq[k])) || ne(self.filter, to.filter) {
            out.push("master".into());
        }
        for (i, (name, _)) in crate::engine::MFX.iter().enumerate() {
            let (a, b) = (self.mfx[i], to.mfx[i]);
            if a.0 != b.0 || (b.0 && ne(a.1, b.1)) {
                out.push(if b.0 { format!("{name} {:.0} %", b.1 * 100.0) } else { format!("{name} coupé") });
            }
        }
        out
    }
}

/// Un réglage qu'une macro pilote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MacroTarget {
    Vol(usize),
    Filter(usize),
    Eq(usize, usize),
    Echo(usize),
    FxAmt(usize),
    Xf,
    /// Dosage d'un effet du rack du master (il s'allume au-dessus de 1 %).
    Mfx(usize),
    MasterFilter,
    MasterEq(usize),
}

const BANDS: [&str; 3] = ["low", "mid", "high"];
const MFX_KEYS: [&str; 5] = ["echo", "reverb", "phaser", "flanger", "filtre"];

impl MacroTarget {
    fn text(&self) -> String {
        let l = |d: &usize| deck_letter(*d).to_ascii_lowercase();
        match self {
            MacroTarget::Vol(d) => format!("vol {}", l(d)),
            MacroTarget::Filter(d) => format!("filtre {}", l(d)),
            MacroTarget::Eq(d, b) => format!("eq {} {}", l(d), BANDS[*b]),
            MacroTarget::Echo(d) => format!("echo {}", l(d)),
            MacroTarget::FxAmt(d) => format!("fxamt {}", l(d)),
            MacroTarget::Xf => "xf".into(),
            MacroTarget::Mfx(s) => format!("effet {}", MFX_KEYS[*s]),
            MacroTarget::MasterFilter => "master filtre".into(),
            MacroTarget::MasterEq(b) => format!("master eq {}", BANDS[*b]),
        }
    }

    fn parse(w: &[&str]) -> Option<MacroTarget> {
        Some(match w {
            ["vol", d] => MacroTarget::Vol(deck_of(d)?),
            ["filtre" | "filter", d] => MacroTarget::Filter(deck_of(d)?),
            ["eq", d, b] => MacroTarget::Eq(deck_of(d)?, band_index(b)?),
            ["echo", d] => MacroTarget::Echo(deck_of(d)?),
            ["fxamt", d] => MacroTarget::FxAmt(deck_of(d)?),
            ["xf" | "crossfader"] => MacroTarget::Xf,
            ["effet", name] => MacroTarget::Mfx(mfx_slot(name)?),
            ["master", "filtre" | "filter"] => MacroTarget::MasterFilter,
            ["master", "eq", b] => MacroTarget::MasterEq(band_index(b)?),
            _ => return None,
        })
    }

    /// Bornes permises pour ce réglage.
    fn range(&self) -> (f32, f32) {
        match self {
            MacroTarget::Filter(_) | MacroTarget::MasterFilter => (-1.0, 1.0),
            MacroTarget::Eq(..) | MacroTarget::MasterEq(_) => (0.0, 1.5),
            _ => (0.0, 1.0),
        }
    }
}

/// Une macro : un nom, des réglages chacun avec sa course (valeur à 0 → valeur à 1), sa position.
#[derive(Clone, Debug, PartialEq)]
pub struct Macro {
    pub name: String,
    pub targets: Vec<(MacroTarget, f32, f32)>,
    pub value: f32,
}

impl Macro {
    /// `filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6`
    pub fn parse(name: &str, text: &str) -> Result<Macro, String> {
        let mut targets = Vec::new();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let w: Vec<&str> = part.split_whitespace().collect();
            let Some((range, what)) = w.split_last() else { continue };
            let t = MacroTarget::parse(what).ok_or_else(|| format!("réglage inconnu « {} » (vol D, filtre D, eq D low|mid|high, echo D, fxamt D, xf, effet NOM, master filtre, master eq low|mid|high)", what.join(" ")))?;
            let num = |s: &str| s.replace(',', ".").parse::<f32>().ok().filter(|x| x.is_finite());
            let (a, b) = range.split_once("..").and_then(|(a, b)| Some((num(a)?, num(b)?))).ok_or_else(|| format!("« {part} » : il manque la course, ex. `{} 0..0.8`", t.text()))?;
            let (lo, hi) = t.range();
            if !(lo..=hi).contains(&a) || !(lo..=hi).contains(&b) {
                return Err(format!("« {} » va de {lo} à {hi}", t.text()));
            }
            targets.push((t, a, b));
        }
        if targets.is_empty() {
            return Err("une macro pilote au moins un réglage, ex. `macro montee filtre a 0..0.8, echo a 0..0.5`".into());
        }
        if targets.len() > 16 {
            return Err("16 réglages au plus par macro".into());
        }
        Ok(Macro { name: name.to_string(), targets, value: 0.0 })
    }

    pub fn text(&self) -> String {
        self.targets.iter().map(|(t, a, b)| format!("{} {a}..{b}", t.text())).collect::<Vec<_>>().join(", ")
    }
}

/// Le fichier : une ligne `instant N …` par instantané, une ligne `macro NOM …` par macro.
pub(crate) fn file_text(snaps: &[Option<Snapshot>; SNAPS], macros: &[Macro]) -> String {
    let mut out = String::new();
    for (i, s) in snaps.iter().enumerate() {
        if let Some(s) = s {
            let v: Vec<String> = s.values().iter().map(|x| x.to_string()).collect();
            out.push_str(&format!("instant {} {}\n", i + 1, v.join(" ")));
        }
    }
    for m in macros {
        out.push_str(&format!("macro {} {}\n", m.name, m.text()));
    }
    out
}

pub(crate) fn parse_file(text: &str) -> ([Option<Snapshot>; SNAPS], Vec<Macro>) {
    let mut snaps: [Option<Snapshot>; SNAPS] = Default::default();
    let mut macros = Vec::new();
    for line in text.lines() {
        let mut w = line.split_whitespace();
        match (w.next(), w.next()) {
            (Some("instant"), Some(n)) => {
                let v: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                if let (Ok(n @ 1..=SNAPS), Some(s)) = (n.parse::<usize>(), Snapshot::from_values(&v)) {
                    snaps[n - 1] = Some(s);
                }
            }
            (Some("macro"), Some(name)) => {
                let rest = line.trim_start().splitn(3, char::is_whitespace).nth(2).unwrap_or("");
                if let Ok(m) = Macro::parse(name, rest) {
                    macros.push(m);
                }
            }
            _ => {}
        }
    }
    (snaps, macros)
}

fn file() -> PathBuf {
    media::data_dir().join("console.txt")
}

/// Instantanés et macros gardés (rien pendant les tests : ils ne touchent pas au vrai dossier).
pub(crate) fn load_console() -> ([Option<Snapshot>; SNAPS], Vec<Macro>) {
    if cfg!(test) {
        return Default::default();
    }
    std::fs::read_to_string(file()).map(|t| parse_file(&t)).unwrap_or_default()
}

impl Control {
    fn save_console(&self) {
        if cfg!(test) {
            return;
        }
        let _ = std::fs::create_dir_all(media::data_dir());
        if let Err(e) = std::fs::write(file(), file_text(&self.snaps, &self.macros)) {
            say(format!("  ! console : {} : {e}", file().display()));
        }
    }

    /// L'état actuel de la console.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot { strips: self.strips, xf: self.xf, eq: self.eq, filter: self.filter, echo: self.echo, fx: self.fx, mfx: self.mfx }
    }

    /// `instant N` : garde la console telle qu'elle est dans l'emplacement N (1 … 8).
    pub fn snap_save(&mut self, n: usize) {
        if !(1..=SNAPS).contains(&n) {
            say(format!("  instantanés : de 1 à {SNAPS}"));
            return;
        }
        self.snaps[n - 1] = Some(self.snapshot());
        self.save_console();
        say(format!("  ✓ instantané {n} gardé — `rappel {n}` y revient d'un coup, `rappel {n} 8` en 8 mesures"));
    }

    /// `instant N off` : libère l'emplacement.
    pub fn snap_clear(&mut self, n: usize) {
        if (1..=SNAPS).contains(&n) && self.snaps[n - 1].take().is_some() {
            self.save_console();
            say(format!("  instantané {n} effacé"));
        }
    }

    /// `instant` : ce qui est gardé.
    pub fn show_snaps(&self) {
        let now = self.snapshot();
        let v: Vec<String> = self
            .snaps
            .iter()
            .enumerate()
            .map(|(i, s)| match s {
                Some(s) if *s == now => format!("{}:●", i + 1),
                Some(_) => format!("{}:○", i + 1),
                None => format!("{}:—", i + 1),
            })
            .collect();
        say(format!("  instantanés : {}   (● = la console en ce moment · `instant N` garde, `rappel N [mesures]` rappelle)", v.join("  ")));
    }

    /// `rappel N [mesures]` : remet la console comme dans l'instantané N — tout de suite, ou en
    /// fondu sur `bars` mesures à partir de la prochaine mesure (les effets qui s'allument entrent
    /// au début, ceux qui s'éteignent sortent à la fin).
    pub fn snap_recall(&mut self, n: usize, bars: f32, shared: &Shared) -> bool {
        let Some(to) = (1..=SNAPS).contains(&n).then(|| self.snaps[n - 1].clone()).flatten() else {
            say(format!("  pas d'instantané {n} (`instant {n}` garde la console actuelle)"));
            return false;
        };
        if self.mixing.is_some() {
            say("  une transition est en cours : `mix stop` d'abord, ou attends sa fin");
            return false;
        }
        // Un fondu déjà en route s'arrête où il en est : le nouveau rappel part de là.
        if self.snap_fade.is_some() {
            self.snap_fade_end(false, true);
        }
        let from = self.snapshot();
        let what = from.diff(&to);
        if what.is_empty() {
            say(format!("  instantané {n} : la console y est déjà"));
            return true;
        }
        if bars <= 0.0 {
            self.apply_snapshot(&to);
            say(format!("  ▸ instantané {n} : {}", what.join(" · ")));
            return true;
        }
        let bars = bars.clamp(0.25, 64.0);
        let start = (shared.pos_now().floor() + 1.0) * 4.0;
        self.morph_snapshot(&from, &to, start, bars as f64 * 4.0);
        self.snap_fade = Some(SnapFade { n, from, to, start, beats: bars as f64 * 4.0, t: 0.0 });
        say(format!("  ▸ instantané {n} en {} à partir de la prochaine mesure : {} — `rappel stop` l'arrête où il en est, `rappel annule` revient au départ", bars_label(bars), what.join(" · ")));
        true
    }

    /// Les curseurs affichés suivent le fondu en cours (le moteur, lui, joue ses actions datées).
    pub(crate) fn snap_tick(&mut self, shared: &Shared) {
        let Some(mut f) = self.snap_fade.take() else { return };
        f.t = ((shared.pos_now() * 4.0 - f.start) / f.beats).clamp(0.0, 1.0);
        let here = Snapshot::between(&f.from, &f.to, f.t);
        self.apply_where(&f.from, &f.to, &here, false);
        if f.t < 1.0 {
            self.snap_fade = Some(f);
        }
    }

    /// `rappel stop` : le fondu s'arrête où il en est, la console y reste. `rappel annule`
    /// (`back`) : elle revient d'un coup où elle était avant le rappel. Seules les actions datées
    /// du fondu sont oubliées : une transition ou un stutter en cours continuent.
    pub fn snap_fade_end(&mut self, back: bool, quiet: bool) -> bool {
        let Some(f) = self.snap_fade.take() else {
            if !quiet {
                say("  rappel : aucun fondu d'instantané en cours");
            }
            return false;
        };
        let _ = self.tx.send(Cmd::AtCancel(SNAP_GROUP));
        let here = if back { f.from.clone() } else { Snapshot::between(&f.from, &f.to, f.t) };
        // Renvoyé au moteur : il s'est arrêté entre deux pas, et son crossfader glissait encore.
        self.apply_where(&f.from, &f.to, &here, true);
        if !quiet {
            if back {
                say(format!("  ▸ rappel de l'instantané {} annulé : la console revient où elle était", f.n));
            } else {
                say(format!("  ▸ rappel de l'instantané {} arrêté à {:.0} % : la console reste où elle en est", f.n, f.t * 100.0));
            }
        }
        true
    }

    /// Pose tout l'instantané d'un coup.
    fn apply_snapshot(&mut self, to: &Snapshot) {
        let from = self.snapshot();
        self.apply_where(&from, to, to, true);
    }

    /// Pose les réglages de `target` partout où `a` et `b` diffèrent : envoyés au moteur
    /// (`send`), ou seulement affichés (le moteur les joue déjà par ses actions datées).
    fn apply_where(&mut self, a: &Snapshot, b: &Snapshot, target: &Snapshot, send: bool) {
        let ne = |a: f32, b: f32| (a - b).abs() > 1e-4;
        for d in 0..DECKS {
            let (p, q, t) = (a.strips[d], b.strips[d], target.strips[d]);
            if ne(p.vol, q.vol) {
                if send { self.set_vol(d, t.vol) } else { self.strips[d].vol = t.vol }
            }
            for k in 0..3 {
                if ne(p.eq[k], q.eq[k]) {
                    if send { self.set_deck_eq(d, k, t.eq[k]) } else { self.strips[d].eq[k] = t.eq[k] }
                }
            }
            if ne(p.filter, q.filter) {
                if send { self.set_deck_filter(d, t.filter) } else { self.strips[d].filter = t.filter }
            }
            if p.assign != q.assign {
                if send { self.set_assign(d, t.assign) } else { self.strips[d].assign = t.assign }
            }
            if ne(a.echo[d], b.echo[d]) {
                self.echo[d] = target.echo[d];
                if send {
                    self.send_echo(d);
                }
            }
            if a.fx[d] != b.fx[d] {
                let (kind, beats, amt) = target.fx[d];
                if send { self.set_fx(d, kind, Some(beats), Some(amt)) } else { self.fx[d] = target.fx[d] }
            }
        }
        if ne(a.xf, b.xf) {
            if send { self.set_xf(target.xf, 0.0) } else { self.xf = target.xf }
        }
        for k in 0..3 {
            if ne(a.eq[k], b.eq[k]) {
                if send { self.set_eq(k, target.eq[k]) } else { self.eq[k] = target.eq[k] }
            }
        }
        if ne(a.filter, b.filter) {
            if send { self.set_filter(target.filter) } else { self.filter = target.filter }
        }
        for i in 0..target.mfx.len() {
            if a.mfx[i] != b.mfx[i] {
                let (on, amt, beats) = target.mfx[i];
                if send { self.set_mfx(i, Some(on), Some(amt), Some(beats), false) } else { self.mfx[i] = target.mfx[i] }
            }
        }
    }

    /// Fondu vers l'instantané : chaque réglage qui change avance par petits pas datés dans le
    /// moteur (calés sur le tempo, annulables seuls : groupe `SNAP_GROUP`). La console affichée
    /// suit pas à pas (`snap_tick`).
    fn morph_snapshot(&mut self, from: &Snapshot, to: &Snapshot, start: f64, beats: f64) {
        let ne = |a: f32, b: f32| (a - b).abs() > 1e-4;
        // Les rampes : (de, à, ce qu'on envoie pour une valeur).
        type Send = Box<dyn Fn(f32) -> Timed>;
        let mut ramps: Vec<(f32, f32, Send)> = Vec::new();
        let (end, mut at_start, mut at_end): (f64, Vec<Timed>, Vec<Timed>) = (start + beats, Vec::new(), Vec::new());
        for d in 0..DECKS {
            let (a, b) = (from.strips[d], to.strips[d]);
            if ne(a.vol, b.vol) {
                ramps.push((a.vol, b.vol, Box::new(move |x| Timed::Deck(d, DeckOp::Vol(x)))));
            }
            for k in 0..3 {
                if ne(a.eq[k], b.eq[k]) {
                    ramps.push((a.eq[k], b.eq[k], Box::new(move |x| Timed::Deck(d, DeckOp::Eq(k, x)))));
                }
            }
            if ne(a.filter, b.filter) {
                ramps.push((a.filter, b.filter, Box::new(move |x| Timed::Deck(d, DeckOp::Filter(x)))));
            }
            if a.assign != b.assign {
                at_start.push(Timed::Deck(d, DeckOp::Assign(b.assign)));
            }
            if ne(from.echo[d], to.echo[d]) {
                let eb = self.echo_beats[d];
                ramps.push((from.echo[d], to.echo[d], Box::new(move |x| Timed::Deck(d, DeckOp::Echo { send: x, fb: 0.45, beats: eb }))));
            }
            // Effet rythmique : il entre à zéro et monte, ou descend puis sort.
            let ((k0, _, a0), (k1, b1, a1)) = (from.fx[d], to.fx[d]);
            if from.fx[d] != to.fx[d] {
                match (k0, k1) {
                    (_, 0) if k0 != 0 => {
                        let b0 = from.fx[d].1;
                        ramps.push((a0, 0.0, Box::new(move |x| Timed::Deck(d, DeckOp::Fx { kind: k0, beats: b0, amt: x }))));
                        at_end.push(Timed::Deck(d, DeckOp::Fx { kind: 0, beats: b1, amt: a1 }));
                    }
                    (_, 0) => {}
                    _ => {
                        let a0 = if k0 == k1 { a0 } else { 0.0 };
                        ramps.push((a0, a1, Box::new(move |x| Timed::Deck(d, DeckOp::Fx { kind: k1, beats: b1, amt: x }))));
                    }
                }
            }
        }
        if ne(from.xf, to.xf) {
            at_start.push(Timed::Xfade { to: to.xf, bars: (beats / 4.0) as f32 });
        }
        for k in 0..3 {
            if ne(from.eq[k], to.eq[k]) {
                ramps.push((from.eq[k], to.eq[k], Box::new(move |x| Timed::Eq { band: k, gain: x })));
            }
        }
        if ne(from.filter, to.filter) {
            ramps.push((from.filter, to.filter, Box::new(Timed::Filter)));
        }
        for slot in 0..to.mfx.len() {
            let ((on0, a0, _), (on1, a1, b1)) = (from.mfx[slot], to.mfx[slot]);
            if from.mfx[slot] == to.mfx[slot] {
                continue;
            }
            match (on0, on1) {
                (false, false) => at_start.push(Timed::Mfx { slot, on: false, amt: a1, beats: b1 }),
                (true, false) => {
                    let b0 = from.mfx[slot].2;
                    ramps.push((a0, 0.0, Box::new(move |x| Timed::Mfx { slot, on: true, amt: x, beats: b0 })));
                    at_end.push(Timed::Mfx { slot, on: false, amt: a1, beats: b1 });
                }
                (_, true) => {
                    let a0 = if on0 { a0 } else { 0.0 };
                    ramps.push((a0, a1, Box::new(move |x| Timed::Mfx { slot, on: true, amt: x, beats: b1 })));
                }
            }
        }
        let timed = |beat: f64, what: Timed| {
            let _ = self.tx.send(Cmd::AtGroup { beat, what, group: SNAP_GROUP });
        };
        for t in at_start {
            timed(start, t);
        }
        // Autant de pas que le moteur peut en garder : 4 par temps au mieux, 2 au moins par rampe.
        let steps = if ramps.is_empty() { 0 } else { (MORPH_BUDGET / ramps.len()).clamp(2, ((beats * 4.0) as usize).max(2)) };
        for (a, b, send) in &ramps {
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                // Courbe douce (sinus) : pas d'à-coup au départ ni à l'arrivée.
                let e = (0.5 - 0.5 * (std::f64::consts::PI * t).cos()) as f32;
                // Le dernier pas pose la valeur exacte de l'instantané.
                timed(start + beats * t, send(if k == steps { *b } else { a + (b - a) * e }));
            }
        }
        for t in at_end {
            timed(end, t);
        }
    }

    // ─── Macros ────────────────────────────────────────────────────────────

    /// `macro NOM filtre a 0..0.8, echo a 0..0.5` : définit (ou remplace) la macro.
    pub fn macro_define(&mut self, name: &str, text: &str) -> bool {
        if name.parse::<f32>().is_ok() || matches!(name, "off" | "list") {
            say("  macro : un nom, pas un nombre (ex. `macro montee filtre a 0..0.8`)");
            return false;
        }
        match Macro::parse(name, text) {
            Ok(m) => {
                let text = m.text();
                match self.macros.iter().position(|x| x.name == name) {
                    Some(i) => self.macros[i] = m,
                    None if self.macros.len() >= 16 => {
                        say("  16 macros au plus : `macro NOM off` en retire une");
                        return false;
                    }
                    None => self.macros.push(m),
                }
                self.save_console();
                say(format!("  ✓ macro {name} : {text} — `macro {name} 0.5` la règle, `map cc N macro {name}` la met sur un potard"));
                true
            }
            Err(e) => {
                say(format!("  ✗ macro {name} : {e}"));
                false
            }
        }
    }

    /// `macro NOM off`
    pub fn macro_remove(&mut self, name: &str) {
        let n = self.macros.len();
        self.macros.retain(|m| m.name != name);
        if self.macros.len() < n {
            self.save_console();
            say(format!("  macro {name} retirée"));
        } else {
            say(format!("  pas de macro « {name} »"));
        }
    }

    /// `macro` : la liste.
    pub fn show_macros(&self) {
        if self.macros.is_empty() {
            say("  pas de macro — ex. `macro montee filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6`, puis `macro montee 0.7`");
            return;
        }
        for m in &self.macros {
            say(format!("  macro {} = {:.0} % : {}", m.name, m.value * 100.0, m.text()));
        }
    }

    /// Règle la macro (0 … 1) : chaque réglage prend sa place dans sa course.
    pub fn macro_set(&mut self, name: &str, x: f32) -> bool {
        let x = x.clamp(0.0, 1.0);
        let Some(m) = self.macros.iter_mut().find(|m| m.name == name) else {
            say(format!("  pas de macro « {name} » (`macro` les liste)"));
            return false;
        };
        m.value = x;
        for (t, a, b) in m.targets.clone() {
            let v = a + (b - a) * x;
            match t {
                MacroTarget::Vol(d) => self.set_vol(d, v),
                MacroTarget::Filter(d) => self.set_deck_filter(d, v),
                MacroTarget::Eq(d, k) => self.set_deck_eq(d, k, v),
                MacroTarget::Echo(d) => {
                    self.echo[d] = v.clamp(0.0, 1.0);
                    self.send_echo(d);
                }
                MacroTarget::FxAmt(d) => {
                    let k = self.fx[d].0;
                    self.set_fx(d, k, None, Some(v));
                }
                MacroTarget::Xf => self.set_xf(v, 0.0),
                MacroTarget::Mfx(s) => self.set_mfx(s, Some(v > 0.01), Some(v), None, false),
                MacroTarget::MasterFilter => self.set_filter(v),
                MacroTarget::MasterEq(k) => self.set_eq(k, v),
            }
        }
        true
    }
}
