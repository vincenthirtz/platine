//! Pilote automatique : les décisions d'un DJ, sans effet de bord (testables).
//!
//! - quel morceau passer ensuite (tempo, tonalité, énergie voulue, variété, étoiles, demandes) ;
//! - quelle transition, sur combien de mesures, à quelle mesure du morceau qui sort (calée sur les phrases),
//!   à quelle mesure du morceau qui entre, avec quelle transposition.

use crate::key::Key;
use crate::library::{Entry, Target, score};
use crate::structure::{Part, Structure};

/// Caractère du pilote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Style {
    /// Longs fondus, morceaux joués jusqu'à l'outro, énergie stable.
    Doux,
    /// Fondus de 16 mesures, énergie qui monte doucement.
    Equilibre,
    /// Transitions courtes, on sort après le deuxième drop, énergie qui pousse.
    Energique,
}

pub const STYLES: [Style; 3] = [Style::Doux, Style::Equilibre, Style::Energique];

impl Style {
    pub fn key(self) -> &'static str {
        match self {
            Style::Doux => "doux",
            Style::Equilibre => "equilibre",
            Style::Energique => "energique",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Style::Doux => "doux",
            Style::Equilibre => "équilibré",
            Style::Energique => "énergique",
        }
    }
    pub fn from_key(s: &str) -> Option<Style> {
        match crate::library::fold(s).as_str() {
            "doux" | "calme" | "soft" => Some(Style::Doux),
            "equilibre" | "normal" | "moyen" => Some(Style::Equilibre),
            "energique" | "fort" | "hard" => Some(Style::Energique),
            _ => None,
        }
    }
    /// Longueur d'un fondu, en mesures.
    fn fade_bars(self) -> f32 {
        match self {
            Style::Doux => 32.0,
            Style::Equilibre => 16.0,
            Style::Energique => 8.0,
        }
    }
    /// Énergie voulue pour le suivant, d'après celle du morceau en cours (sans plan de soirée).
    pub fn next_energy(self, cur: f32) -> f32 {
        match self {
            Style::Doux => cur.min(3.5),
            Style::Equilibre => (cur + 0.3).min(4.2),
            Style::Energique => (cur + 0.5).min(5.0),
        }
    }
}

/// L'artiste d'après le nom du fichier (« Artiste - Titre »).
pub fn artist_of(name: &str) -> Option<String> {
    let (a, _) = name.split_once(" - ")?;
    let a = crate::library::fold(a.trim());
    (!a.is_empty()).then_some(a)
}

/// Un morceau candidat et ce qu'on sait de lui pour le choisir.
pub struct Cand<'a> {
    pub entry: &'a Entry,
    pub energy: f32,
    /// Votes du public s'il est demandé (0 : pas demandé).
    pub votes: Option<u32>,
    /// Bonus des règles (`pilote prefere …`).
    pub bonus: f32,
}

/// Les règles que tu donnes au pilote : ce qu'il ne doit jamais faire, ce qu'il doit préférer,
/// ce qu'il ne doit pas toucher. Vides par défaut : le pilote fait comme avant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    /// Transitions interdites (`pilote interdit echo frein`).
    pub banned: Vec<String>,
    /// Si non vide : seules ces transitions (`pilote seulement fondu basses`).
    pub only: Vec<String>,
    /// Tempo des morceaux choisis (le double et la moitié comptent : 64 bpm = 128).
    pub bpm: Option<(f64, f64)>,
    /// Mots (artiste, titre, dossier) à éviter / à préférer.
    pub avoid: Vec<String>,
    pub prefer: Vec<String>,
    /// Verrous : decks que le pilote ne charge pas, tempo qu'il ne fait pas glisser, ton qu'il ne transpose pas.
    pub decks: [bool; 4],
    pub tempo: bool,
    pub key: bool,
}

/// Transitions de repli, dans l'ordre, quand celle prévue est interdite.
const FALLBACK: [&str; 14] = ["fondu", "basses", "filtre", "boucle", "echo", "reverb", "coupure", "drop", "roll", "hachage", "jet", "frein", "spinback", "pont"];

/// Fichier des règles du pilote, relues au lancement suivant.
pub fn rules_file() -> std::path::PathBuf {
    crate::media::data_dir().join("pilote-regles.txt")
}

impl Rules {
    /// Ce qu'on garde d'une soirée à l'autre : tout, sauf les verrous de deck, qui tiennent à ce
    /// qui est posé sur le deck ce soir-là.
    pub fn kept(&self) -> Rules {
        Rules { decks: [false; 4], ..self.clone() }
    }

    /// Le fichier des règles : une ligne par règle, écrite comme la commande (`interdit echo frein`,
    /// `bpm 120 130`, `evite daft punk`, `verrou tempo`). Vide quand il n'y a rien à garder.
    pub fn text(&self) -> String {
        let r = self.kept();
        let mut out = String::new();
        let mut line = |l: String| {
            out.push_str(&l);
            out.push('\n');
        };
        if !r.banned.is_empty() {
            line(format!("interdit {}", r.banned.join(" ")));
        }
        if !r.only.is_empty() {
            line(format!("seulement {}", r.only.join(" ")));
        }
        if let Some((lo, hi)) = r.bpm {
            line(format!("bpm {lo} {hi}"));
        }
        for w in &r.avoid {
            line(format!("evite {w}"));
        }
        for w in &r.prefer {
            line(format!("prefere {w}"));
        }
        if r.tempo {
            line("verrou tempo".into());
        }
        if r.key {
            line("verrou ton".into());
        }
        out
    }

    /// Relit le fichier des règles. Une ligne abîmée ou inconnue est ignorée, les autres comptent ;
    /// `known` dit si un nom de transition existe encore.
    pub fn parse(text: &str, known: impl Fn(&str) -> bool) -> Rules {
        let mut r = Rules::default();
        for l in text.lines() {
            let mut w = l.split_whitespace();
            let Some(head) = w.next() else { continue };
            let rest: Vec<String> = w.map(crate::library::fold).filter(|x| !x.is_empty()).collect();
            let kinds = |dst: &mut Vec<String>| {
                for k in rest.iter().filter(|k| known(k)) {
                    if !dst.contains(k) {
                        dst.push(k.clone());
                    }
                }
            };
            match head {
                "interdit" => kinds(&mut r.banned),
                "seulement" => kinds(&mut r.only),
                "bpm" => {
                    if let [lo, hi] = &rest[..]
                        && let (Ok(a), Ok(b)) = (lo.parse::<f64>(), hi.parse::<f64>())
                        && (20.0..=400.0).contains(&a.min(b))
                        && a.max(b) <= 400.0
                    {
                        r.bpm = Some((a.min(b), a.max(b)));
                    }
                }
                "evite" if !rest.is_empty() => r.avoid.push(rest.join(" ")),
                "prefere" if !rest.is_empty() => r.prefer.push(rest.join(" ")),
                "verrou" => match rest.first().map(String::as_str) {
                    Some("tempo") => r.tempo = true,
                    Some("ton") => r.key = true,
                    _ => {}
                },
                _ => {}
            }
        }
        r
    }

    /// Le morceau respecte-t-il les règles (tempo, mots évités) ?
    pub fn allows(&self, e: &Entry) -> Result<(), String> {
        let hay = crate::library::fold(&format!("{} {}", e.folder, e.name));
        if let Some(w) = self.avoid.iter().find(|w| hay.contains(w.as_str())) {
            return Err(format!("évité (« {w} »)"));
        }
        if let Some((lo, hi)) = self.bpm {
            let Some(b) = e.bpm() else { return Err("tempo inconnu (pas encore analysé)".into()) };
            if ![b, b * 2.0, b / 2.0].iter().any(|x| (lo - 0.05..=hi + 0.05).contains(x)) {
                return Err(format!("{b:.1} bpm hors de {lo:.0}–{hi:.0}"));
            }
        }
        Ok(())
    }

    /// Bonus de choix : un mot préféré dans le nom ou le dossier.
    pub fn bonus(&self, e: &Entry) -> f32 {
        let hay = crate::library::fold(&format!("{} {}", e.folder, e.name));
        if self.prefer.iter().any(|w| hay.contains(w.as_str())) { 0.25 } else { 0.0 }
    }

    pub fn transition_ok(&self, kind: &str) -> bool {
        !self.banned.iter().any(|b| b == kind) && (self.only.is_empty() || self.only.iter().any(|o| o == kind)) && !(self.tempo && kind == "pont")
    }

    /// La transition prévue si elle est permise, sinon la première permise des replis (None : aucune).
    pub fn transition(&self, kind: &'static str) -> Option<&'static str> {
        if self.transition_ok(kind) {
            return Some(kind);
        }
        FALLBACK.into_iter().find(|k| self.transition_ok(k))
    }

    /// Une ligne par règle (pour `pilote regles`).
    pub fn describe(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.banned.is_empty() {
            out.push(format!("transitions interdites : {}", self.banned.join(", ")));
        }
        if !self.only.is_empty() {
            out.push(format!("seulement : {}", self.only.join(", ")));
        }
        if let Some((lo, hi)) = self.bpm {
            out.push(format!("tempo des morceaux : {lo:.0}–{hi:.0} bpm (double et moitié compris)"));
        }
        if !self.avoid.is_empty() {
            out.push(format!("évite : {}", self.avoid.join(", ")));
        }
        if !self.prefer.is_empty() {
            out.push(format!("préfère : {}", self.prefer.join(", ")));
        }
        let decks: Vec<String> = (0..4).filter(|&d| self.decks[d]).map(|d| ["A", "B", "C", "D"][d].to_string()).collect();
        let mut locks = decks.iter().map(|d| format!("deck {d}")).collect::<Vec<_>>();
        if self.tempo {
            locks.push("tempo".into());
        }
        if self.key {
            locks.push("ton".into());
        }
        if !locks.is_empty() {
            out.push(format!("verrous : {}", locks.join(", ")));
        }
        out
    }
}

/// `pilote simule N` : les N prochains choix du pilote à partir du morceau en cours, sans rien charger
/// (index dans `lib`, raison). Chaque choix devient le point de départ du suivant.
pub fn simulate(lib: &[&Entry], energy: &dyn Fn(&Entry) -> f32, start: Option<Target>, start_energy: f32, style: Style, rules: &Rules, n: usize) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut cur = start;
    let mut cur_energy = start_energy;
    let mut recent = Recent::default();
    for _ in 0..n {
        let want = if cur.is_none() { 2.0 } else { style.next_energy(cur_energy) };
        let idx: Vec<usize> = (0..lib.len()).filter(|i| !out.iter().any(|(j, _)| j == i) && rules.allows(lib[*i]).is_ok()).collect();
        let cands: Vec<Cand> = idx.iter().map(|&i| Cand { entry: lib[i], energy: energy(lib[i]), votes: None, bonus: rules.bonus(lib[i]) }).collect();
        let Some((k, why)) = pick(&cands, cur.as_ref(), want, &recent) else { break };
        let e = lib[idx[k]];
        cur = Some(Target { bpm: e.bpm().unwrap_or(cur.as_ref().map_or(120.0, |t| t.bpm)), key: e.key().and_then(Key::parse) });
        cur_energy = cands[k].energy;
        recent.artists.extend(artist_of(&e.name));
        recent.folders.push(e.folder.clone());
        out.push((idx[k], why));
    }
    out
}

/// Ce qui vient de passer : artistes et dossiers récents (le plus récent en dernier).
#[derive(Default)]
pub struct Recent {
    pub artists: Vec<String>,
    pub folders: Vec<String>,
}

/// Note d'un candidat (plus haut = mieux) et sa raison principale.
pub fn rank(c: &Cand, cur: Option<&Target>, want: f32, recent: &Recent) -> (f32, String) {
    let mix = cur.map_or(0.6, |t| score(c.entry, t).unwrap_or(0.0));
    let fit = 1.0 - (c.energy - want).abs() / 4.0;
    let mut s = 0.45 * mix + 0.35 * fit + 0.01 * c.entry.note.stars as f32 + c.bonus;
    // Pas encore analysé : tempo et tonalité inconnus, en dernier recours.
    if c.entry.meta.is_none() {
        s -= 0.15;
    }
    let mut why = Vec::new();
    if mix >= 0.8 {
        why.push("se mixe très bien".to_string());
    }
    if fit >= 0.85 {
        why.push(format!("énergie {:.0} comme voulu", c.energy));
    }
    if let Some(v) = c.votes {
        s += 0.2 + 0.03 * v.min(10) as f32;
        why.insert(0, format!("demandé par le public ({v} vote{})", if v > 1 { "s" } else { "" }));
    }
    if let Some(a) = artist_of(&c.entry.name)
        && recent.artists.iter().rev().take(4).any(|r| *r == a)
    {
        s -= 0.3;
    }
    let same_folder = recent.folders.iter().rev().take(2).filter(|f| **f == c.entry.folder && !f.is_empty()).count();
    s -= 0.04 * same_folder as f32;
    if c.bonus > 0.0 {
        why.push("dans tes préférences".into());
    }
    if why.is_empty() {
        why.push("le meilleur compromis".into());
    }
    (s, why.join(", "))
}

/// Le meilleur candidat (index et raison).
pub fn pick(cands: &[Cand], cur: Option<&Target>, want: f32, recent: &Recent) -> Option<(usize, String)> {
    cands
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let (s, why) = rank(c, cur, want, recent);
            (i, s, why)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(i, _, why)| (i, why))
}

/// Un morceau d'une transition, vu par le pilote.
pub struct Side<'a> {
    pub bpm: f64,
    pub key: Option<Key>,
    pub energy: f32,
    /// Longueur, en temps depuis le premier temps de la grille.
    pub beats: f64,
    pub parts: Option<&'a Structure>,
}

/// Ce que le pilote a décidé pour la transition.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    /// fondu, filtre, echo, frein, spinback, coupure, reverb (voir `live::TRANSITIONS`).
    pub kind: &'static str,
    pub bars: f32,
    /// Mesure du morceau qui sort où la transition commence (calée sur une phrase).
    pub out_bar: u32,
    /// Mesure du morceau qui entre où il commence.
    pub in_bar: u32,
    /// Transposition du morceau qui entre (demi-tons).
    pub semis: i32,
    /// Écart de tempo trop grand pour un fondu : le tempo saute au morceau qui entre.
    pub tempo_jump: bool,
    pub why: String,
}

/// Écart de tempo relatif (0.05 = 5 %).
pub fn tempo_gap(a: f64, b: f64) -> f64 {
    if a <= 0.0 || b <= 0.0 { 0.0 } else { (b / a - 1.0).abs() }
}

/// Décide la transition de `out` (en ce moment à la mesure `now_bar`) vers `inn`.
pub fn plan(out: &Side, inn: &Side, style: Style, now_bar: f64) -> Transition {
    let total = (out.beats / 4.0).floor().max(1.0) as u32;
    let gap = tempo_gap(out.bpm, inn.bpm);
    let mut why = Vec::new();
    // Tonalité : une transposition de ±2 demi-tons au plus, si elle accorde vraiment.
    let (mut semis, mut clash) = (0, false);
    if let (Some(o), Some(i)) = (out.key, inn.key) {
        let (s, sc) = i.best_shift(&o);
        if sc < 0.6 {
            clash = true;
        } else if s != 0 && sc >= 0.85 && i.mix_score(&o) < 0.85 {
            semis = s;
            why.push(format!("transposé de {s:+} pour s'accorder ({} → {})", i.camelot(), i.transpose(s).camelot()));
        }
    }
    let drop = out.energy - inn.energy;
    let intro = inn.parts.map_or(0, |p| p.intro_bars());
    let outro = out.parts.and_then(|p| p.outro()).filter(|o| o.bars >= 8);
    let (kind, mut bars, tempo_jump) = if gap > 0.08 {
        why.push(format!("tempos trop éloignés ({:.0} → {:.0} bpm) : sortie franche", out.bpm, inn.bpm));
        (if style == Style::Energique { "spinback" } else { "echo" }, 1.0, true)
    } else if clash {
        why.push("tonalités qui jurent : le filtre les sépare".into());
        ("filtre", if style == Style::Doux { 8.0 } else { 4.0 }, false)
    } else if drop >= 1.5 {
        why.push("l'énergie redescend : la reverb laisse respirer".into());
        ("reverb", 2.0, false)
    } else {
        let mut b = style.fade_bars();
        if intro >= 8 && (intro as f32) < b {
            b = intro as f32;
            why.push(format!("fondu calé sur l'intro de {intro} mesures"));
        }
        if let Some(o) = outro
            && (o.bars as f32) < b
            && o.bars >= 8
        {
            b = o.bars as f32;
        }
        ("fondu", b.max(4.0), false)
    };
    // Où sortir : l'outro, ou après le deuxième drop en style énergique, sinon assez tôt pour finir avant la fin.
    let extra = if matches!(kind, "frein" | "spinback") { 1 } else { 0 };
    let room = |start: u32, bars: f32| start + bars.ceil() as u32 + extra <= total;
    let second_drop_end = out.parts.and_then(|p| p.sections.iter().filter(|s| s.part == Part::Drop).nth(1).map(|s| s.bar + s.bars));
    let wanted = match (style, second_drop_end, outro) {
        (Style::Energique, Some(e), _) => e,
        (_, _, Some(o)) => o.bar,
        _ => total.saturating_sub(bars.ceil() as u32 + 8 + extra),
    };
    let mut start = wanted;
    // Sur une phrase de 8 mesures (sinon 4), et la place de finir.
    let align = |b: u32, step: u32| b / step * step;
    let mut s8 = align(start, 8);
    if !room(s8, bars) {
        s8 = align(total.saturating_sub(bars.ceil() as u32 + extra), 4);
    }
    start = s8;
    // Trop tard : la prochaine mesure de 4 qui laisse 2 mesures pour se préparer.
    let earliest = ((now_bar + 2.0) / 4.0).ceil() as u32 * 4;
    if start < earliest {
        start = earliest;
        let left = total.saturating_sub(start + extra) as f32;
        if left < bars {
            bars = left.max(1.0).floor();
        }
    }
    // Où entrer : au début de la grille pour un fondu (plus tard si l'intro dépasse le fondu),
    // à la fin de l'intro pour une sortie franche (sauf en style doux).
    let in_bar = match kind {
        "fondu" | "filtre" if intro as f32 > bars => (intro - bars as u32) / 4 * 4,
        "fondu" | "filtre" => 0,
        _ if style != Style::Doux && (8..=32).contains(&intro) => intro,
        _ => 0,
    };
    if in_bar > 0 && kind != "fondu" {
        why.push(format!("entre directement à la mesure {} (après l'intro)", in_bar + 1));
    }
    if why.is_empty() {
        why.push("même tonalité, tempos proches".into());
    }
    Transition { kind, bars, out_bar: start, in_bar, semis, tempo_jump, why: why.join(" ; ") }
}

/// `tr auto` : la transition qui va le mieux de `out` vers `inn`, tout de suite (genre, mesures, pourquoi).
/// Tempos très éloignés : sortie franche ; proches mais différents : pont de tempo ; tonalités qui
/// frottent : fondu court au filtre ; énergie qui monte avec un drop repéré : droit dans le drop ;
/// énergie qui chute : reverb ; sinon échange des basses (long si les deux morceaux ont la place).
pub fn choose(out: &Side, inn: &Side) -> (&'static str, f32, String) {
    let gap = tempo_gap(out.bpm, inn.bpm);
    if gap > 0.08 {
        return ("echo", 1.0, format!("tempos trop éloignés ({:.0} → {:.0} bpm) : sortie franche en écho, le suivant à son tempo", out.bpm, inn.bpm));
    }
    if gap > 0.025 {
        return ("pont", 16.0, format!("tempos différents ({:.0} → {:.0} bpm) : le tempo glisse sur 16 mesures pendant le fondu", out.bpm, inn.bpm));
    }
    if let (Some(o), Some(i)) = (out.key, inn.key)
        && i.mix_score(&o).min(o.mix_score(&i)) < 0.5
    {
        return ("filtre", 4.0, format!("tonalités qui frottent ({} → {}) : fondu court, le sortant filtré", o.camelot(), i.camelot()));
    }
    let rise = inn.energy - out.energy;
    let has_drop = inn.parts.is_some_and(|p| p.sections.iter().any(|s| s.part == Part::Drop));
    if rise >= 1.5 && has_drop {
        return ("drop", 1.0, format!("l'énergie monte ({:.0} → {:.0}) : une mesure de montée, puis droit dans le drop", out.energy, inn.energy));
    }
    if rise <= -1.5 {
        return ("reverb", 2.0, format!("l'énergie redescend ({:.0} → {:.0}) : le sortant s'efface dans la reverb", out.energy, inn.energy));
    }
    let room = |s: &Side, intro: bool| s.parts.map_or(0, |p| if intro { p.intro_bars() } else { p.outro().map_or(0, |o| o.bars) });
    if room(out, false) >= 16 && room(inn, true) >= 16 {
        return ("basses", 16.0, "outro et intro longues : long mélange, basses échangées sur la phrase".into());
    }
    ("basses", 8.0, "même tempo, tonalités compatibles : mélange de 8 mesures, basses échangées sur le « 1 »".into())
}

/// Varie les mélanges du pilote : là où `plan` a choisi un fondu (même tempo, tonalités qui
/// vont ensemble), le genre tourne d'une transition à l'autre selon le style. Les sorties
/// franches (tempos éloignés), le filtre (tonalités qui jurent) et la reverb restent tels quels.
/// La première transition reste un fondu.
pub fn vary(kind: &'static str, style: Style, n: u32, out: &Side, inn: &Side) -> &'static str {
    if kind != "fondu" {
        return kind;
    }
    let rising = inn.energy - out.energy >= 1.0 && inn.parts.is_some_and(|p| p.sections.iter().any(|s| s.part == Part::Drop));
    let turn: &[&'static str] = match style {
        Style::Doux => &["fondu", "basses", "fondu", "filtre"],
        Style::Equilibre => &["fondu", "basses", "boucle", "fondu", "filtre", "hachage"],
        Style::Energique => &["fondu", "basses", "roll", "hachage", "jet", "boucle"],
    };
    let k = turn[n as usize % turn.len()];
    if rising && style != Style::Doux && n > 0 { "drop" } else { k }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Meta;
    use crate::structure::Section;
    use std::path::Path;

    fn st(parts: &[(Part, u32)]) -> Structure {
        let mut bar = 0;
        let sections = parts
            .iter()
            .map(|&(part, bars)| {
                let s = Section { bar, bars, part };
                bar += bars;
                s
            })
            .collect();
        Structure { sections, bars: bar }
    }

    fn side<'a>(bpm: f64, key: &str, energy: f32, parts: &'a Structure) -> Side<'a> {
        Side { bpm, key: Key::from_camelot(key), energy, beats: parts.bars as f64 * 4.0, parts: Some(parts) }
    }

    #[test]
    fn transitions_choisies() {
        // Outro de 16 mesures à la mesure 96 (sur 112), intro de 16 : fondu de 16 au début de l'outro.
        let out = st(&[(Part::Intro, 16), (Part::Main, 32), (Part::Drop, 16), (Part::Break, 16), (Part::Drop, 16), (Part::Outro, 16)]);
        let inn = st(&[(Part::Intro, 16), (Part::Main, 64), (Part::Outro, 16)]);
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(125.0, "8A", 3.0, &inn), Style::Equilibre, 20.0);
        assert_eq!((t.kind, t.bars, t.out_bar, t.in_bar, t.semis, t.tempo_jump), ("fondu", 16.0, 96, 0, 0, false));
        // Doux : un fondu de 32 mesures, mais l'intro du suivant n'en a que 16.
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(125.0, "8A", 3.0, &inn), Style::Doux, 20.0);
        assert_eq!((t.bars, t.out_bar), (16.0, 96));
        // Énergique : on sort après le deuxième drop, sur 8 mesures.
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(125.0, "8A", 3.0, &inn), Style::Energique, 20.0);
        assert_eq!((t.kind, t.bars, t.out_bar), ("fondu", 8.0, 96));
        // Tempos éloignés : écho, saut de tempo, entrée après l'intro.
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(174.0, "8A", 3.0, &inn), Style::Equilibre, 20.0);
        assert_eq!((t.kind, t.tempo_jump, t.in_bar), ("echo", true, 16));
        // Tonalités qui jurent : filtre ; un ton à côté : transposé.
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(124.0, "2B", 3.0, &inn), Style::Equilibre, 20.0);
        assert_eq!(t.kind, "filtre");
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(124.0, "10A", 3.0, &inn), Style::Equilibre, 20.0);
        assert_eq!(t.kind, "fondu");
        assert!(t.semis != 0, "{t:?}");
        // L'énergie chute : reverb.
        let t = plan(&side(124.0, "8A", 4.5, &out), &side(124.0, "8A", 2.0, &inn), Style::Equilibre, 20.0);
        assert_eq!(t.kind, "reverb");
        // En retard (déjà dans l'outro) : la prochaine mesure de 4 possible, fondu raccourci.
        let t = plan(&side(124.0, "8A", 3.0, &out), &side(125.0, "8A", 3.0, &inn), Style::Equilibre, 101.0);
        assert_eq!(t.out_bar, 104);
        assert!(t.bars <= 8.0 && t.out_bar + t.bars as u32 <= 112, "{t:?}");
        // Sans structure : assez tôt pour finir, sur une phrase.
        let none = Side { bpm: 124.0, key: None, energy: 3.0, beats: 100.0 * 4.0, parts: None };
        let t = plan(&none, &none, Style::Equilibre, 10.0);
        assert_eq!(t.out_bar % 4, 0);
        assert!(t.out_bar + t.bars as u32 <= 100, "{t:?}");
    }

    #[test]
    fn suivant_choisi() {
        let root = Path::new("C:/m");
        let entry = |name: &str, bpm: f64, key: &str| {
            let mut e = Entry::new(root, root.join(format!("{name}.mp3")));
            e.meta = Some(Meta { bpm, key: Some(key.into()), ..Default::default() });
            e
        };
        let lib = [entry("DJ X - Un", 124.0, "8A"), entry("Autre - Deux", 124.5, "8A"), entry("Loin - Trois", 140.0, "3B")];
        let cur = Target { bpm: 124.0, key: Key::from_camelot("8A") };
        let cands: Vec<Cand> = lib.iter().map(|e| Cand { entry: e, energy: 3.0, votes: None, bonus: 0.0 }).collect();
        assert_eq!(pick(&cands, Some(&cur), 3.0, &Recent::default()).unwrap().0, 0);
        // Le même artiste vient de passer : on varie.
        let recent = Recent { artists: vec!["dj x".into()], folders: vec![] };
        assert_eq!(pick(&cands, Some(&cur), 3.0, &recent).unwrap().0, 1);
        // Demandé par le public : passe devant, même un peu moins mixable.
        let mut cands = cands;
        cands[2].votes = Some(3);
        cands[2].energy = 3.0;
        let (i, why) = pick(&cands, Some(&Target { bpm: 136.0, key: Key::from_camelot("3B") }), 3.0, &Recent::default()).unwrap();
        assert_eq!(i, 2);
        assert!(why.starts_with("demandé par le public (3 votes)"));
        assert_eq!(artist_of("Daft Punk - Da Funk"), Some("daft punk".into()));
        assert_eq!(artist_of("Sans tiret"), None);
        assert_eq!(Style::from_key("énergique"), Some(Style::Energique));
    }
    #[test]
    fn regles_du_pilote() {
        let root = Path::new("C:/m");
        let entry = |name: &str, folder: &str, bpm: Option<f64>| {
            let mut e = Entry::new(root, root.join(folder).join(format!("{name}.mp3")));
            e.meta = bpm.map(|bpm| Meta { bpm, key: Some("8A".into()), ..Default::default() });
            e
        };
        let mut r = Rules::default();
        assert!(r.allows(&entry("X - Y", "", None)).is_ok(), "sans règle : tout passe");
        r.bpm = Some((120.0, 130.0));
        assert!(r.allows(&entry("X - Y", "", Some(124.0))).is_ok());
        assert!(r.allows(&entry("X - Y", "", Some(64.0))).is_ok(), "la moitié compte");
        assert!(r.allows(&entry("X - Y", "", Some(140.0))).is_err());
        assert!(r.allows(&entry("X - Y", "", None)).is_err(), "tempo inconnu : attend l'analyse");
        r.avoid = vec!["daft punk".into()];
        assert!(r.allows(&entry("Daft Punk - Da Funk", "", Some(124.0))).unwrap_err().contains("daft punk"));
        r.prefer = vec!["disco".into()];
        assert_eq!(r.bonus(&entry("A - B", "Disco", Some(124.0))), 0.25, "le dossier compte");
        // Transitions : interdites, seulement, et le verrou de tempo qui exclut le pont.
        r.banned = vec!["echo".into(), "fondu".into()];
        assert_eq!(r.transition("basses"), Some("basses"));
        assert_eq!(r.transition("echo"), Some("basses"), "repli");
        r.only = vec!["jet".into()];
        assert_eq!(r.transition("fondu"), Some("jet"));
        r.only.clear();
        r.tempo = true;
        assert!(!r.transition_ok("pont"));
        assert!(r.describe().iter().any(|l| l.contains("tempo")));
        // Gardées d'une soirée à l'autre : tout revient, sauf les verrous de deck.
        r.only = vec!["jet".into(), "basses".into()];
        r.key = true;
        r.decks[1] = true;
        let text = r.text();
        assert_eq!(text, "interdit echo fondu\nseulement jet basses\nbpm 120 130\nevite daft punk\nprefere disco\nverrou tempo\nverrou ton\n");
        let back = Rules::parse(&text, |_| true);
        assert_eq!(back, r.kept());
        assert!(!back.decks[1] && r.decks[1]);
        assert_eq!(Rules::default().text(), "", "rien à garder : fichier vide");
        assert_eq!(Rules { decks: [true; 4], ..Default::default() }.text(), "");
        // Fichier abîmé ou d'une autre version : ce qui se lit compte, le reste est ignoré.
        let odd = Rules::parse("interdit echo vieuxnom echo\nbpm x 130\nbpm 500 600\nevite\nverrou b\nn'importe quoi\n\nbpm 128,5 122\nEvite Daft\n", |k| k != "vieuxnom");
        assert_eq!(odd, Rules { banned: vec!["echo".into()], ..Default::default() });
        assert_eq!(Rules::parse("bpm 128.5 122\nevite  Daft   PUNK\n", |_| true), Rules { bpm: Some((122.0, 128.5)), avoid: vec!["daft punk".into()], ..Default::default() });
    }

    #[test]
    fn simulation_du_pilote() {
        let root = Path::new("C:/m");
        let entry = |name: &str, bpm: f64, key: &str| {
            let mut e = Entry::new(root, root.join(format!("{name}.mp3")));
            e.meta = Some(Meta { bpm, key: Some(key.into()), ..Default::default() });
            e
        };
        let lib = [entry("A - Un", 124.0, "8A"), entry("B - Deux", 124.0, "9A"), entry("C - Trois", 150.0, "3B"), entry("D - Quatre", 125.0, "8A")];
        let refs: Vec<&Entry> = lib.iter().collect();
        let start = Some(Target { bpm: 124.0, key: Key::from_camelot("8A") });
        let picks = simulate(&refs, &|_| 3.0, start, 3.0, Style::Equilibre, &Rules::default(), 10);
        assert_eq!(picks.len(), 4, "jamais deux fois le même");
        let mut idx: Vec<usize> = picks.iter().map(|p| p.0).collect();
        assert_eq!(idx.last(), Some(&2), "le moins mixable en dernier");
        idx.sort();
        idx.dedup();
        assert_eq!(idx.len(), 4);
        let rules = Rules { bpm: Some((120.0, 130.0)), ..Default::default() };
        let picks = simulate(&refs, &|_| 3.0, start, 3.0, Style::Equilibre, &rules, 10);
        assert!(picks.iter().all(|p| p.0 != 2), "hors tempo : écarté");
        let rules = Rules { prefer: vec!["quatre".into()], ..Default::default() };
        assert_eq!(simulate(&refs, &|_| 3.0, start, 3.0, Style::Equilibre, &rules, 1)[0].0, 3, "préféré d'abord");
    }

    #[test]
    fn transition_auto() {
        let club = st(&[(Part::Intro, 16), (Part::Main, 32), (Part::Drop, 16), (Part::Outro, 16)]);
        let short = st(&[(Part::Intro, 4), (Part::Main, 32), (Part::Drop, 16), (Part::Outro, 4)]);
        let pick = |a: Side, b: Side| choose(&a, &b).0;
        assert_eq!(pick(side(124.0, "8A", 3.0, &club), side(174.0, "8A", 3.0, &club)), "echo");
        assert_eq!(choose(&side(124.0, "8A", 3.0, &club), &side(128.0, "8A", 3.0, &club)).1, 16.0);
        assert_eq!(pick(side(124.0, "8A", 3.0, &club), side(128.0, "8A", 3.0, &club)), "pont");
        assert_eq!(pick(side(124.0, "8A", 3.0, &club), side(124.0, "2B", 3.0, &club)), "filtre");
        assert_eq!(pick(side(124.0, "8A", 2.0, &club), side(124.0, "8A", 4.0, &club)), "drop");
        assert_eq!(pick(side(124.0, "8A", 4.5, &club), side(124.0, "8A", 2.5, &club)), "reverb");
        assert_eq!(choose(&side(124.0, "8A", 3.0, &club), &side(124.0, "9A", 3.0, &club)).1, 16.0);
        assert_eq!(choose(&side(124.0, "8A", 3.0, &short), &side(124.0, "8A", 3.0, &short)), ("basses", 8.0, choose(&side(124.0, "8A", 3.0, &short), &side(124.0, "8A", 3.0, &short)).2));
    }

    #[test]
    fn pilote_varie_ses_melanges() {
        let s = st(&[(Part::Intro, 16), (Part::Main, 32), (Part::Outro, 16)]);
        let (a, b) = (side(124.0, "8A", 3.0, &s), side(124.0, "8A", 3.0, &s));
        let kinds: Vec<_> = (0..6).map(|n| vary("fondu", Style::Energique, n, &a, &b)).collect();
        assert_eq!(kinds, ["fondu", "basses", "roll", "hachage", "jet", "boucle"]);
        // Ce qui n'est pas un fondu (écho, filtre…) ne change pas.
        assert_eq!(vary("echo", Style::Energique, 3, &a, &b), "echo");
        // L'énergie qui monte vers un drop : droit dedans, sauf en style doux et pour la première.
        let d = st(&[(Part::Intro, 16), (Part::Drop, 16), (Part::Outro, 16)]);
        let up = side(124.0, "8A", 4.5, &d);
        assert_eq!(vary("fondu", Style::Equilibre, 2, &a, &up), "drop");
        assert_eq!(vary("fondu", Style::Equilibre, 0, &a, &up), "fondu");
        assert_eq!(vary("fondu", Style::Doux, 3, &a, &up), "filtre");
    }
}
