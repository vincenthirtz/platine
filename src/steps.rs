//! Séquenceur pas à pas : lit les motifs simples d'un set `.dj` sur 16 pas et les réécrit.
//!
//! Un motif est « simple » s'il n'est fait que de sons (ou de notes) et de silences `~`,
//! éventuellement répétés (`bd*4`), et que son nombre de pas divise 16 ou vaut 16.
//! Les motifs avancés (`[ ]`, `< >`, `{ }`, euclidiens, `|`…) restent à modifier dans le code.

/// Nombre de pas d'une mesure dans la grille.
pub const STEPS: usize = 16;

/// Une piste du set et son motif, tel qu'il est écrit dans le fichier.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Nom de la piste (non qualifié).
    pub name: String,
    /// Position du motif dans le texte (sans les guillemets).
    pub at: std::ops::Range<usize>,
    pub pattern: String,
}

/// Mots en tête de ligne qui ne sont pas des pistes.
const NOT_TRACKS: [&str; 8] = ["bpm", "swing", "quant", "delaytime", "delayfb", "master", "scene", "map"];

/// Les pistes du set, dans l'ordre du fichier, avec leur premier motif entre guillemets.
pub fn rows(src: &str) -> Vec<Row> {
    let mut out = Vec::new();
    let mut start = 0;
    for line in src.split_inclusive('\n') {
        let base = start;
        start += line.len();
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let code = line.split("//").next().unwrap_or("");
        let Some(name) = code.split_whitespace().next() else { continue };
        if NOT_TRACKS.contains(&name) || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        // `let nom = "…"` / `preset nom = …` : une définition, pas une piste.
        if matches!(name, "let" | "preset") && code.split_whitespace().nth(2) == Some("=") {
            continue;
        }
        let Some(q0) = code.find('"') else { continue };
        let Some(len) = code[q0 + 1..].find('"') else { continue };
        let at = base + q0 + 1..base + q0 + 1 + len;
        out.push(Row { name: name.to_string(), pattern: src[at.clone()].to_string(), at });
    }
    out
}

/// Le motif sur 16 pas (None : silence), ou None s'il n'est pas simple.
pub fn to_steps(pattern: &str) -> Option<Vec<Option<String>>> {
    let mut toks: Vec<Option<String>> = Vec::new();
    for t in pattern.split_whitespace() {
        let (word, n) = match t.split_once('*') {
            Some((w, n)) => (w, n.parse::<usize>().ok().filter(|n| (1..=STEPS).contains(n))?),
            None => (t, 1),
        };
        let sound = match word {
            "~" | "." => None,
            w if !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '\'' | '#' | '-')) => Some(w.to_string()),
            _ => return None,
        };
        toks.extend(std::iter::repeat_n(sound, n));
    }
    let n = toks.len();
    if n == 0 || n > STEPS || !STEPS.is_multiple_of(n) {
        return None;
    }
    let k = STEPS / n;
    let mut steps = vec![None; STEPS];
    for (i, t) in toks.into_iter().enumerate() {
        steps[i * k] = t;
    }
    Some(steps)
}

/// Le motif le plus court qui joue ces 16 pas (`bd*4`, `~ cp ~ cp`, …).
pub fn from_steps(steps: &[Option<String>]) -> String {
    // La plus petite division (1, 2, 4, 8, 16) où rien ne tombe entre deux pas.
    let n = [1, 2, 4, 8, STEPS]
        .into_iter()
        .find(|&n| steps.iter().enumerate().all(|(i, s)| s.is_none() || i % (STEPS / n) == 0))
        .unwrap_or(STEPS);
    let toks: Vec<&str> = (0..n).map(|i| steps[i * (STEPS / n)].as_deref().unwrap_or("~")).collect();
    if toks.iter().all(|t| *t == "~") {
        return "~".into();
    }
    if n > 1 && toks.iter().all(|t| *t == toks[0]) {
        return format!("{}*{n}", toks[0]);
    }
    toks.join(" ")
}

/// Le son à poser quand on allume un pas : le plus fréquent du motif, sinon le nom de la piste.
pub fn main_sound(steps: &[Option<String>], track: &str) -> String {
    let mut best: Option<(&str, usize)> = None;
    for s in steps.iter().flatten() {
        let n = steps.iter().flatten().filter(|o| *o == s).count();
        if best.is_none_or(|(_, b)| n > b) {
            best = Some((s, n));
        }
    }
    best.map_or_else(|| track.to_string(), |(s, _)| s.to_string())
}

/// Le texte du set avec le motif d'une piste remplacé.
pub fn replace(src: &str, row: &Row, pattern: &str) -> String {
    format!("{}{pattern}{}", &src[..row.at.start], &src[row.at.end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_pas_des_pistes() {
        let src = "let groove = \"bd ~ bd ~\"\npreset dub = lpf 400\nkick \"bd*4\"\nlet \"hh*8\"\n";
        let names: Vec<String> = rows(src).into_iter().map(|r| r.name).collect();
        assert_eq!(names, vec!["kick", "let"], "une piste nommée let reste une piste");
    }

    #[test]
    fn motifs_simples_sur_16_pas() {
        let s = to_steps("bd*4").unwrap();
        assert_eq!(s.iter().filter(|x| x.is_some()).count(), 4);
        assert_eq!(s[4].as_deref(), Some("bd"));
        assert_eq!(from_steps(&s), "bd*4");
        let s = to_steps("~ cp ~ cp").unwrap();
        assert_eq!((s[4].as_deref(), s[0].as_deref()), (Some("cp"), None));
        assert_eq!(from_steps(&s), "~ cp ~ cp");
        let mut s = to_steps("hh*8").unwrap();
        s[3] = Some("oh".into());
        assert_eq!(from_steps(&s), "hh ~ hh oh hh ~ hh ~ hh ~ hh ~ hh ~ hh ~");
        assert_eq!(to_steps("c2 ~ eb2 ~").unwrap()[8].as_deref(), Some("eb2"));
        assert_eq!(from_steps(&vec![None; STEPS]), "~");
        // Avancés : laissés au code.
        for p in ["[~ hh]*4", "<a1 d2>", "bd(3,8)", "{rim ~ cb}%16", "bd bd bd", "a | b", "bd*3"] {
            assert!(to_steps(p).is_none(), "{p}");
        }
    }

    #[test]
    fn pistes_du_fichier() {
        let src = "bpm 128\n// kick \"x\"\nkick \"bd*4\" gain 1\n  hpf 300 \"y\"\nbass saw \"c2 ~ ~ c2\" // basse\nscene a kick\nhats   \"[~ hh]*4\"\n";
        let r = rows(src);
        let names: Vec<&str> = r.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["kick", "bass", "hats"]);
        assert_eq!(r[1].pattern, "c2 ~ ~ c2");
        let out = replace(src, &r[0], "bd ~ bd ~");
        assert!(out.contains("kick \"bd ~ bd ~\" gain 1\n"));
        assert_eq!(rows(&out)[1].pattern, "c2 ~ ~ c2", "les autres pistes ne bougent pas");
        assert_eq!(main_sound(&to_steps("hh hh oh hh").unwrap(), "hats"), "hh");
        assert_eq!(main_sound(&vec![None; STEPS], "kick"), "kick");
    }
}
