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
    pub kind: Kind,
}

/// Ce qu'écrivent les pas d'une piste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Des sons (`bd`, `oh`, un sample).
    Sounds,
    /// Des notes : piste de synthé (`bass saw "…"`).
    Notes,
    /// Des numéros de tranche ou de variante (`amen "0 3" sample brk slice 8`).
    Slices,
}

/// Mots en tête de ligne qui ne sont pas des pistes.
const NOT_TRACKS: [&str; 8] = ["bpm", "swing", "quant", "delaytime", "delayfb", "master", "scene", "map"];

/// Les pistes du set, dans l'ordre du fichier, avec leur premier motif entre guillemets.
pub fn rows(src: &str) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    let mut start = 0;
    let slices = |params: &str| params.split_whitespace().any(|w| w.eq_ignore_ascii_case("sample"));
    // La ligne d'avant est une piste : une ligne en retrait porte la suite de ses paramètres.
    let mut open = false;
    for line in src.split_inclusive('\n') {
        let base = start;
        start += line.len();
        let code = line.split("//").next().unwrap_or("");
        if line.starts_with([' ', '\t']) {
            if let Some(r) = out.last_mut().filter(|r| open && r.kind == Kind::Sounds && slices(code)) {
                r.kind = Kind::Slices;
            }
            continue;
        }
        if !code.trim().is_empty() {
            open = false;
        }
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
        let synth = code[..q0].split_whitespace().nth(1).map(str::to_lowercase).is_some_and(|w| w == "synth" || crate::voice::Wave::from_name(&w).is_some());
        let kind = if synth {
            Kind::Notes
        } else if slices(&code[q0 + 1 + len..]) {
            Kind::Slices
        } else {
            Kind::Sounds
        };
        open = true;
        out.push(Row { name: name.to_string(), pattern: src[at.clone()].to_string(), at, kind });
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

/// Le son à poser quand on allume un pas : le plus fréquent du motif. None si la piste est vide.
pub fn main_sound(steps: &[Option<String>]) -> Option<String> {
    let mut best: Option<(&str, usize)> = None;
    for s in steps.iter().flatten() {
        let n = steps.iter().flatten().filter(|o| *o == s).count();
        if best.is_none_or(|(_, b)| n > b) {
            best = Some((s, n));
        }
    }
    best.map(|(s, _)| s.to_string())
}

/// Ce que joue une piste d'après son nom, quand rien d'autre ne le dit : un début de nom, un son.
const BY_NAME: [(&str, &str); 24] = [
    ("open", "oh"), ("hat", "hh"), ("top", "hh"), ("tamb", "hh"), ("charl", "hh"),
    ("snare", "sn"), ("roll", "sn"), ("roul", "sn"), ("ghost", "sn"), ("fill", "sn"), ("caisse", "sn"),
    ("clap", "cp"), ("kick", "bd"), ("shak", "sh"), ("crash", "cy"), ("ride", "rd"),
    ("tom", "mt"), ("conga", "mt"), ("bongo", "mt"), ("timb", "mt"),
    ("cow", "cb"), ("bell", "cb"), ("clav", "cl"), ("guiro", "cl"),
];

/// Le son d'une piste vide. Le nom de la piste n'en est un que s'il se joue : un sample du set
/// (`sample` le dit) ou un son intégré (`kick`, `rim`) ; sinon le plus proche (`open` : `oh`,
/// `hats` : `hh`), à défaut `rim`. Une piste de synthé reçoit une note, un sample
/// découpé sa première tranche.
pub fn fallback_sound(track: &str, kind: Kind, sample: impl Fn(&str) -> bool) -> String {
    let name = track.to_lowercase();
    match kind {
        Kind::Notes if ["bass", "sub", "rumble"].iter().any(|b| name.contains(b)) => return "c2".into(),
        Kind::Notes => return "c4".into(),
        Kind::Slices => return "0".into(),
        Kind::Sounds => {}
    }
    if sample(&name) || crate::voice::Drum::from_name(&name).is_some() {
        return name;
    }
    BY_NAME.iter().find(|(n, _)| name.starts_with(n)).map_or("rim", |(_, s)| s).into()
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

    /// Une piste vidée puis rallumée : le son posé se lit toujours, quel que soit le nom de la piste.
    #[test]
    fn son_d_une_piste_vide() {
        let son = |t: &str| fallback_sound(t, Kind::Sounds, |s| s == "vox");
        assert_eq!([son("open"), son("hats"), son("toms"), son("snare2")], ["oh", "hh", "mt", "sn"]);
        assert_eq!([son("kick"), son("rim"), son("vox"), son("machin")], ["kick", "rim", "vox", "rim"]);
        assert_eq!([fallback_sound("bass", Kind::Notes, |_| false), fallback_sound("lead", Kind::Notes, |_| false)], ["c2", "c4"]);
        let r = rows("a \"0 1\" sample brk\nb \"0\" gain 1\n\n  // suite\n  sample brk slice 8\nbass saw \"c2\"\nc \"bd\" // sample\n");
        assert_eq!(r.iter().map(|r| r.kind).collect::<Vec<_>>(), [Kind::Slices, Kind::Slices, Kind::Notes, Kind::Sounds]);
        // Toutes les pistes de tous les sets tout faits, vidées puis rallumées sur un pas.
        let bank = std::sync::Arc::new(crate::samples::SampleBank::load(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/sets/samples"))).0);
        let mut n = 0;
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/sets")).unwrap().flatten().map(|e| e.path()) {
            if f.extension().is_none_or(|e| e != "dj") {
                continue;
            }
            let src = std::fs::read_to_string(&f).unwrap();
            for row in rows(&src) {
                let mut s = vec![None; STEPS];
                s[4] = Some(fallback_sound(&row.name, row.kind, |x| bank.names.contains_key(x)));
                let out = replace(&src, &row, &from_steps(&s));
                let r = crate::lang::parse(&out, bank.clone());
                assert!(r.is_ok(), "{} : {} {:?} : {}", f.display(), row.name, s[4], r.err().map(|e| e.msg).unwrap_or_default());
                n += 1;
            }
        }
        assert!(n > 200, "{n}");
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
        assert_eq!(main_sound(&to_steps("hh hh oh hh").unwrap()).as_deref(), Some("hh"));
        assert_eq!(main_sound(&vec![None; STEPS]), None);
    }
}
