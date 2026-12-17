//! Edits de morceaux : rallonger une intro ou une outro pour mixer, couper un break trop long,
//! doubler un drop… à partir de la structure détectée (sections de 4 mesures, sur la grille).
//!
//! Un edit est une suite de morceaux de mesures du morceau d'origine. Le rendu les recolle sur la
//! grille, au temps près : chaque mesure garde sa longueur exacte, donc l'edit a la même grille
//! (même tempo, temps aux mêmes places) et se mixe comme l'original. À chaque raccord, 8 ms de
//! fondu juste avant le temps : pas de clic, et le temps fort qui arrive reste intact.

use crate::media::{Audio, Meta};
use crate::structure::{Part, Section, Structure};

/// Un morceau de l'edit : `bars` mesures à partir de la mesure `bar` (0 = premier temps de la grille).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub bar: u32,
    pub bars: u32,
}

/// Ce qu'on fait d'une section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    /// Jouée k fois (0 : coupée).
    Times(u32),
    /// Ramenée (ou rallongée en boucle) à ce nombre de mesures.
    Bars(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    /// En clair, pour les messages et le nom du fichier (« intro ×2, break coupé »).
    pub what: String,
}

impl Plan {
    pub fn bars(&self) -> u32 {
        self.pieces.iter().map(|p| p.bars).sum()
    }
}

/// Les sections, sans trou, de la mesure 0 à la dernière mesure entière.
pub fn sections(s: &Structure) -> Vec<Section> {
    let mut v: Vec<Section> = s.sections.iter().copied().filter(|x| x.bars > 0).collect();
    v.sort_by_key(|x| x.bar);
    let mut out: Vec<Section> = Vec::new();
    let mut at = 0;
    for x in v {
        if x.bar > at {
            out.push(Section { bar: at, bars: x.bar - at, part: Part::Main });
        }
        let start = x.bar.max(at);
        let end = (x.bar + x.bars).min(s.bars.max(x.bar + x.bars));
        if end > start {
            out.push(Section { bar: start, bars: end - start, part: x.part });
            at = end;
        }
    }
    if s.bars > at {
        match out.last_mut() {
            Some(l) if s.bars - at < 4 => l.bars += s.bars - at,
            _ => out.push(Section { bar: at, bars: s.bars - at, part: Part::Main }),
        }
    }
    out
}

/// La liste des sections, numérotées comme les comprend `edit` : « 1 intro m.1–16 (16) ».
pub fn listing(secs: &[Section]) -> Vec<String> {
    secs.iter().enumerate().map(|(i, s)| format!("{} {} m.{}–{} ({})", i + 1, s.part.label(), s.bar + 1, s.bar + s.bars, s.bars)).collect()
}

fn part_of(word: &str) -> Option<Part> {
    Some(match word {
        "intro" => Part::Intro,
        "corps" | "main" | "body" => Part::Main,
        "break" | "breaks" | "pont" => Part::Break,
        "drop" | "drops" => Part::Drop,
        "outro" => Part::Outro,
        _ => return None,
    })
}

fn amount_of(word: &str) -> Option<Amount> {
    let w = word.trim_start_matches(['x', '×', '*']);
    if w.len() < word.len() {
        return w.parse::<u32>().ok().filter(|k| (1..=8).contains(k)).map(Amount::Times);
    }
    match word {
        "0" | "off" | "coupe" | "coupé" | "coupee" | "cut" | "-" | "sans" => Some(Amount::Times(0)),
        _ => word.trim_end_matches('m').parse::<u32>().ok().filter(|n| (1..=256).contains(n)).map(Amount::Bars),
    }
}

/// Une intro ou un break se raccourcit par le début (on garde la fin, qui amène la suite) ; le
/// reste par la fin.
fn keeps_end(p: Part) -> bool {
    matches!(p, Part::Intro | Part::Break)
}

/// Les morceaux d'une section jouée `a`.
fn pieces_of(s: &Section, a: Amount) -> Vec<Piece> {
    let full = Piece { bar: s.bar, bars: s.bars };
    match a {
        Amount::Times(k) => vec![full; k as usize],
        Amount::Bars(n) => {
            let (whole, rest) = (n / s.bars, n % s.bars);
            let mut v = vec![full; whole as usize];
            if rest > 0 {
                if keeps_end(s.part) {
                    v.insert(0, Piece { bar: s.bar + s.bars - rest, bars: rest });
                } else {
                    v.push(Piece { bar: s.bar, bars: rest });
                }
            }
            v
        }
    }
}

fn describe(p: Part, n: Option<usize>, a: Amount) -> String {
    let who = match n {
        Some(n) => format!("{} {n}", p.label()),
        None => p.label().to_string(),
    };
    match a {
        Amount::Times(0) => format!("{who} coupé"),
        Amount::Times(k) => format!("{who} ×{k}"),
        Amount::Bars(b) => format!("{who} {b} mesures"),
    }
}

/// L'edit décrit par des mots : `long` (intro et outro doublées), `court` (intro, breaks et outro
/// ramenés à 8 mesures), `intro x2`, `break 0`, `3 16` (la section 3 sur 16 mesures), ou des
/// mesures explicites `1-16 1-16 17-96`.
pub fn plan(words: &[&str], s: &Structure) -> Result<Plan, String> {
    let secs = sections(s);
    if secs.is_empty() {
        return Err("structure inconnue (morceau trop court, ou pas encore analysé)".into());
    }
    let words: Vec<String> = words.iter().map(|w| crate::library::fold(w)).collect();
    // Mesures explicites.
    if words.iter().any(|w| w.contains('-') && w.len() > 1) {
        let mut pieces = Vec::new();
        for w in &words {
            let (a, b) = w.split_once('-').ok_or(format!("« {w} » : des mesures, comme 17-32"))?;
            let (a, b) = (a.parse::<u32>().map_err(|_| format!("« {w} » ?"))?, b.parse::<u32>().map_err(|_| format!("« {w} » ?"))?);
            if a < 1 || b < a || b > s.bars {
                return Err(format!("« {w} » : le morceau a {} mesures", s.bars));
            }
            pieces.push(Piece { bar: a - 1, bars: b - a + 1 });
        }
        let what = words.join(" ");
        return Ok(Plan { pieces: merge(pieces), what });
    }
    let mut amount: Vec<Amount> = vec![Amount::Times(1); secs.len()];
    let mut said: Vec<String> = Vec::new();
    let nth = |p: Part, i: usize| secs.iter().take(i + 1).filter(|x| x.part == p).count();
    let count = |p: Part| secs.iter().filter(|x| x.part == p).count();
    let mut it = words.iter().peekable();
    while let Some(w) = it.next() {
        match w.as_str() {
            "long" | "extended" | "etendu" | "rallonge" => {
                for (i, x) in secs.iter().enumerate() {
                    if matches!(x.part, Part::Intro | Part::Outro) {
                        amount[i] = Amount::Times(2);
                    }
                }
                said.push("intro et outro ×2".into());
            }
            "court" | "short" | "radio" => {
                for (i, x) in secs.iter().enumerate() {
                    if matches!(x.part, Part::Intro | Part::Outro | Part::Break) && x.bars > 8 {
                        amount[i] = Amount::Bars(8);
                    }
                }
                said.push("intro, breaks et outro sur 8 mesures".into());
            }
            _ => {
                // Une section : un numéro, un nom (toutes celles-là) ou un nom numéroté (`break2`).
                let digits = w.trim_start_matches(|c: char| c.is_alphabetic());
                let name = &w[..w.len() - digits.len()];
                let chosen: Vec<usize> = if name.is_empty() {
                    match w.parse::<usize>() {
                        Ok(n) if (1..=secs.len()).contains(&n) => vec![n - 1],
                        _ => return Err(format!("« {w} » : il y a {} sections (`edit a` les montre)", secs.len())),
                    }
                } else {
                    let p = part_of(name).ok_or(format!("« {w} » ? — intro, corps, break, drop, outro, un numéro de section, long ou court"))?;
                    let all: Vec<usize> = (0..secs.len()).filter(|&i| secs[i].part == p).collect();
                    let k = if digits.is_empty() { None } else { digits.parse::<usize>().ok() };
                    let v: Vec<usize> = match k {
                        Some(k) => all.get(k.wrapping_sub(1)).copied().into_iter().collect(),
                        None => all,
                    };
                    if v.is_empty() {
                        return Err(format!("pas de « {w} » dans ce morceau (`edit a` montre ses sections)"));
                    }
                    v
                };
                let q = it.next().ok_or(format!("« {w} » : et alors ? — x2, 0 (coupé) ou un nombre de mesures"))?;
                let a = amount_of(q).ok_or(format!("« {q} » ? — x2, 0 (coupé) ou un nombre de mesures"))?;
                for &i in &chosen {
                    amount[i] = a;
                }
                let p = secs[chosen[0]].part;
                let n = (chosen.len() == 1 && count(p) > 1).then(|| nth(p, chosen[0]));
                said.push(describe(p, n, a));
            }
        }
    }
    if said.is_empty() {
        return Err("quel edit ? — long, court, intro x2, break 0, 3 16…".into());
    }
    let pieces: Vec<Piece> = secs.iter().zip(&amount).flat_map(|(x, a)| pieces_of(x, *a)).collect();
    if pieces.is_empty() {
        return Err("tout est coupé".into());
    }
    Ok(Plan { pieces: merge(pieces), what: said.join(", ") })
}

/// Les morceaux qui se suivent dans l'original n'en font qu'un (pas de raccord inutile).
fn merge(v: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for p in v {
        match out.last_mut() {
            Some(l) if l.bar + l.bars == p.bar => l.bars += p.bars,
            _ => out.push(p),
        }
    }
    out
}

/// Longueur du fondu aux raccords (secondes).
const FADE: f64 = 0.008;

/// L'edit rendu (stéréo entrelacé) et le premier temps de sa grille (secondes). Avant la mesure 0
/// (l'avant-premier temps) et après la dernière mesure entière (la fin qui s'éteint), le son de
/// l'original est gardé quand l'edit commence ou finit comme lui.
pub fn render(audio: &Audio, meta: &Meta, plan: &Plan, total_bars: u32) -> (Vec<f32>, f64) {
    let sr = audio.sr as f64;
    let frames = audio.frames();
    let bar_s = 240.0 / meta.bpm.max(1.0);
    // Frame d'une mesure de l'original.
    let at = |bar: f64| (((meta.first_beat + bar * bar_s) * sr).round().max(0.0) as usize).min(frames);
    let fade = ((FADE * sr) as usize).max(1);
    let (mut out, mut first_beat, mut pos) = (Vec::<f32>::new(), 0.0, 0.0f64);
    let n = plan.pieces.len();
    for (k, p) in plan.pieces.iter().enumerate() {
        let a = if k == 0 && p.bar == 0 { 0 } else { at(p.bar as f64) };
        let b = if k + 1 == n && p.bar + p.bars >= total_bars { frames } else { at((p.bar + p.bars) as f64) };
        if k == 0 {
            first_beat = (at(p.bar as f64) - a) as f64 / sr;
        } else {
            // Raccord : la fin du morceau précédent s'efface sous ce qui précède celui-ci dans
            // l'original, juste avant le temps ; le temps fort qui arrive reste intact.
            let len = out.len() / 2;
            let m = fade.min(a).min(len);
            for i in 0..m {
                let x = (i as f32 + 0.5) / m as f32 * std::f32::consts::FRAC_PI_2;
                let (gi, go) = (x.sin(), x.cos());
                let (o, s) = (2 * (len - m + i), 2 * (a - m + i));
                out[o] = out[o] * go + audio.data[s] * gi;
                out[o + 1] = out[o + 1] * go + audio.data[s + 1] * gi;
            }
        }
        out.extend_from_slice(&audio.data[2 * a..2 * b.max(a)]);
        pos += p.bars as f64;
        // Le morceau suivant commence là où la grille de l'edit le veut : l'arrondi (une frame au
        // plus) est corrigé en retirant ou en répétant la dernière frame.
        if k + 1 < n {
            let want = ((first_beat + pos * bar_s) * sr).round() as usize;
            while out.len() / 2 > want {
                out.truncate(out.len() - 2);
            }
            while out.len() / 2 < want && out.len() >= 2 {
                let (l, r) = (out[out.len() - 2], out[out.len() - 1]);
                out.extend([l, r]);
            }
        }
    }
    (out, first_beat)
}

/// Rend l'edit et l'écrit en FLAC 16 bits ; sa grille (tempo, premier temps) et ce qu'on savait de
/// l'original (tonalité, gain, énergie…) sont gardés : il se charge sans nouvelle analyse.
/// Rend la durée (secondes).
pub fn write(audio: &Audio, meta: &Meta, plan: &Plan, total_bars: u32, file: &std::path::Path) -> Result<f64, String> {
    let (out, first_beat) = render(audio, meta, plan, total_bars);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    }
    let mut w = crate::publier::FlacOut::create(file, audio.sr as u32)?;
    let q = |x: f32| (x.clamp(-1.0, 1.0) * 32767.0).round() as i32;
    for f in out.as_chunks::<2>().0 {
        w.push(q(f[0]), q(f[1]))?;
    }
    w.finish()?;
    let secs = out.len() as f64 / 2.0 / audio.sr as f64;
    let m = Meta {
        bpm: meta.bpm,
        first_beat,
        cue: first_beat,
        manual: true,
        key: meta.key.clone(),
        gain_db: meta.gain_db,
        secs: Some(secs),
        energy: meta.energy,
        mood: meta.mood.clone(),
        style: meta.style.clone(),
        ..Meta::default()
    };
    // La grille est gardée par chemin : sous celui donné (la bibliothèque) et sous le chemin
    // canonique (un chargement sur un deck).
    crate::media::save_meta(file, &m);
    if let Ok(c) = std::fs::canonicalize(file)
        && c != file
    {
        crate::media::save_meta(&c, &m);
    }
    Ok(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure() -> Structure {
        let s = |bar, bars, part| Section { bar, bars, part };
        Structure { sections: vec![s(0, 16, Part::Intro), s(16, 32, Part::Main), s(48, 16, Part::Break), s(64, 32, Part::Drop), s(96, 16, Part::Outro)], bars: 114 }
    }

    #[test]
    fn plans_d_edits() {
        let st = structure();
        let secs = sections(&st);
        assert_eq!(secs.len(), 5);
        assert_eq!(secs[4].bars, 18, "les 2 mesures restantes vont à l'outro");
        assert_eq!(listing(&secs)[2], "3 break m.49–64 (16)");
        let p = plan(&["long"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 0, bars: 16 }, Piece { bar: 0, bars: 114 }, Piece { bar: 96, bars: 18 }]);
        assert_eq!(p.bars(), 16 + 114 + 18);
        let p = plan(&["break", "0"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 0, bars: 48 }, Piece { bar: 64, bars: 50 }]);
        assert_eq!(p.what, "break coupé");
        // Intro sur 8 mesures : les 8 dernières (celles qui amènent la suite).
        let p = plan(&["intro", "8"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 8, bars: 106 }]);
        // Drop sur 48 mesures : en entier, puis ses 16 premières mesures, puis l'outro.
        let p = plan(&["4", "48"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 0, bars: 96 }, Piece { bar: 64, bars: 16 }, Piece { bar: 96, bars: 18 }]);
        let p = plan(&["court"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 8, bars: 40 }, Piece { bar: 56, bars: 48 }]);
        let p = plan(&["1-16", "1-16", "17-114"], &st).unwrap();
        assert_eq!(p.pieces, vec![Piece { bar: 0, bars: 16 }, Piece { bar: 0, bars: 114 }]);
        assert!(plan(&["intro"], &st).is_err());
        assert!(plan(&["break3", "0"], &st).is_err());
        assert!(plan(&["9", "x2"], &st).is_err());
        assert!(plan(&["1-200"], &st).is_err());
    }

    /// Rendu : un clic à chaque mesure (et un avant-premier temps) ; l'intro doublée garde tous les
    /// clics exactement sur la grille de l'edit.
    #[test]
    fn rendu_sur_la_grille() {
        let sr = 1000.0f32;
        let meta = Meta { bpm: 120.0, first_beat: 0.25, ..Meta::default() };
        let bars = 8u32;
        let n = ((0.25 + bars as f64 * 2.0 + 0.5) * sr as f64) as usize;
        let mut data = vec![0.0f32; n * 2];
        for b in 0..bars {
            let f = ((0.25 + b as f64 * 2.0) * sr as f64) as usize;
            data[2 * f] = 1.0 + b as f32;
            data[2 * f + 1] = 1.0 + b as f32;
        }
        let audio = Audio { data, sr };
        let st = Structure { sections: vec![Section { bar: 0, bars: 4, part: Part::Intro }, Section { bar: 4, bars: 4, part: Part::Outro }], bars };
        let p = plan(&["intro", "x2"], &st).unwrap();
        let (out, fb) = render(&audio, &meta, &p, bars);
        assert_eq!(fb, 0.25);
        assert_eq!(out.len() / 2, n + 4 * 2000, "4 mesures de plus, la fin gardée");
        let clicks: Vec<(usize, f32)> = (0..out.len() / 2).filter(|&f| out[2 * f] > 0.5).map(|f| (f, out[2 * f])).collect();
        let want: Vec<(usize, f32)> = [1, 2, 3, 4, 1, 2, 3, 4, 5, 6, 7, 8].iter().enumerate().map(|(k, v)| (250 + 2000 * k, *v as f32)).collect();
        assert_eq!(clicks.len(), want.len(), "{clicks:?}");
        for (c, w) in clicks.iter().zip(&want) {
            assert_eq!(c.0, w.0);
            assert!((c.1 - w.1).abs() < 0.2, "{c:?} {w:?}");
        }
    }
}
