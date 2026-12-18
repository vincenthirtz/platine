//! Le pilote apprend ton style : Platine relit tes soirées écrites en scripts `.mix` (voir
//! `mixcode`), y retrouve chaque transition — qui entre, quand le sortant s'arrête, ce que tu as
//! fait entre les deux (basses coupées, filtre, écho, boucle…) — et en tire un profil : quelles
//! transitions tu fais, combien de fois, sur combien de mesures. Le pilote automatique et AUTO
//! s'en servent quand ils ont le choix (même tempo, tonalités qui vont ensemble).

use std::path::{Path, PathBuf};

use crate::timeline::Timeline;

/// Une transition retrouvée dans un script.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: &'static str,
    pub bars: f32,
    /// Instant (secondes) où le morceau suivant entre.
    pub at: f64,
}

/// Longueurs « rondes » de transition.
const LENS: [f32; 6] = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

fn round_bars(b: f64) -> f32 {
    let b = b.max(0.5) as f32;
    LENS.iter().copied().min_by(|x, y| (x.log2() - b.log2()).abs().total_cmp(&(y.log2() - b.log2()).abs())).unwrap_or(8.0)
}

fn deck(w: &str) -> Option<usize> {
    match w {
        "a" => Some(0),
        "b" => Some(1),
        "c" => Some(2),
        "d" => Some(3),
        _ => None,
    }
}

/// Le genre d'une transition d'après ce qui s'est passé pendant (gestes sur le sortant `out`
/// et l'entrant `inn`) et sa durée en mesures.
fn classify(ev: &[(f64, String)], out: usize, inn: usize, bars: f64) -> &'static str {
    let on = |d: usize, w: &[&str]| w.first().and_then(|x| deck(x)) == Some(d);
    let seen = |test: &dyn Fn(&[&str]) -> bool| ev.iter().any(|(_, b)| test(&b.split_whitespace().collect::<Vec<_>>()));
    let num = |w: &[&str], i: usize| w.get(i).and_then(|x| x.parse::<f32>().ok());
    if seen(&|w| on(out, w) && w.get(1) == Some(&"echo") && num(w, 2).is_some_and(|s| s >= 0.3)) {
        return "echo";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"brake")) {
        return "frein";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"spinback")) {
        return "spinback";
    }
    if seen(&|w| (on(out, w) || on(inn, w)) && w.get(1) == Some(&"stem") && num(w, 3).is_some_and(|g| g < 0.5)) {
        return "stems";
    }
    if seen(&|w| (w.first() == Some(&"tempo") && num(w, 2).is_some_and(|b| b > 0.0)) || w.first() == Some(&"rampe")) {
        return "pont";
    }
    // Rack du master : 1 = reverb, 3 = flanger (ordre de `engine::MFX`).
    if seen(&|w| w.first() == Some(&"mfx") && w.get(1) == Some(&"1") && w.get(2) == Some(&"on") && num(w, 3).is_some_and(|a| a >= 0.3)) {
        return "reverb";
    }
    if seen(&|w| w.first() == Some(&"mfx") && w.get(1) == Some(&"3") && w.get(2) == Some(&"on")) {
        return "jet";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"loop") && num(w, 2).is_some_and(|b| b > 0.0)) {
        return "boucle";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"roll") && num(w, 2).is_some_and(|b| b > 0.0)) {
        return "roll";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"fx") && w.get(2) == Some(&"1") && num(w, 4).is_some_and(|a| a > 0.2)) {
        return "hachage";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"filtre") && num(w, 2).is_some_and(|x| x.abs() >= 0.3)) {
        return "filtre";
    }
    if seen(&|w| on(out, w) && w.get(1) == Some(&"eq") && w.get(2) == Some(&"0") && num(w, 3).is_some_and(|g| g < 0.25)) {
        return "basses";
    }
    if bars < 1.5 {
        return "coupure";
    }
    "fondu"
}

/// Les transitions d'un script : un morceau qui part pendant qu'un autre joue, jusqu'à ce que
/// l'autre s'arrête (au plus 5 minutes) ; ou qui part dans les 2 secondes après l'arrêt de l'autre.
pub fn transitions(script: &str) -> Vec<Found> {
    let tl = Timeline::parse(script);
    let ev = tl.events();
    let mut playing = [false; 4];
    // Départ de chaque deck (instant), arrêt récent (deck, instant).
    let mut since = [0.0f64; 4];
    let mut stopped: Option<(usize, f64)> = None;
    let mut open: Vec<(usize, usize, f64, usize)> = Vec::new();
    let mut out = Vec::new();
    for (i, (t, body)) in ev.iter().enumerate() {
        let w: Vec<&str> = body.split_whitespace().collect();
        let (start, stop): (Vec<usize>, Vec<usize>) = match w.as_slice() {
            ["play", "off"] => (vec![], (0..4).filter(|&d| playing[d]).collect()),
            ["charge", d, ..] | ["ejecte", d] => (vec![], deck(d).into_iter().filter(|&d| playing[d]).collect()),
            [d, "cue", _, "play"] => (deck(d).into_iter().filter(|&d| !playing[d]).collect(), vec![]),
            [d, "cue", _, _] | [d, "pause"] => (vec![], deck(d).into_iter().filter(|&d| playing[d]).collect()),
            [d, "toggle"] => match deck(d) {
                Some(k) if playing[k] => (vec![], vec![k]),
                Some(k) => (vec![k], vec![]),
                None => (vec![], vec![]),
            },
            _ => (vec![], vec![]),
        };
        for k in start {
            // Le sortant : celui qui joue depuis le plus longtemps.
            let from = (0..4).filter(|&d| playing[d] && d != k).min_by(|a, b| since[*a].total_cmp(&since[*b]));
            match (from, stopped) {
                (Some(f), _) => open.push((f, k, *t, i)),
                (None, Some((f, ts))) if t - ts <= 2.0 && f != k => {
                    let i0 = ev.iter().position(|e| e.0 >= ts - 240.0 / tl.bpm_at(ts)).unwrap_or(0);
                    out.push(Found { kind: classify(&ev[i0..=i], f, k, 0.0), bars: 1.0, at: *t });
                }
                _ => {}
            }
            playing[k] = true;
            since[k] = *t;
        }
        for k in stop {
            playing[k] = false;
            stopped = Some((k, *t));
            if let Some(p) = open.iter().position(|o| o.0 == k) {
                let (f, inn, t0, i0) = open.remove(p);
                let bars = (t - t0) * tl.bpm_at(t0) / 240.0;
                if t - t0 <= 300.0 {
                    out.push(Found { kind: classify(&ev[i0..=i], f, inn, bars), bars: round_bars(bars), at: t0 });
                }
            }
            open.retain(|o| o.1 != k);
        }
    }
    out
}

/// Ton style : pour chaque genre de transition, combien de fois et sur combien de mesures (médiane).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    /// (genre, nombre, mesures), du plus fréquent au moins fréquent.
    pub kinds: Vec<(String, u32, f32)>,
    pub scripts: u32,
    /// Le pilote et AUTO s'en servent.
    pub on: bool,
}

impl Profile {
    pub fn total(&self) -> u32 {
        self.kinds.iter().map(|k| k.1).sum()
    }

    /// Le profil de toutes ces soirées.
    pub fn learn(scripts: &[String]) -> Profile {
        let mut all: Vec<Found> = Vec::new();
        for s in scripts {
            all.extend(transitions(s));
        }
        let mut kinds: Vec<(String, u32, f32)> = Vec::new();
        for k in crate::live::TRANSITIONS {
            let mut bars: Vec<f32> = all.iter().filter(|f| f.kind == k).map(|f| f.bars).collect();
            if bars.is_empty() {
                continue;
            }
            bars.sort_by(f32::total_cmp);
            kinds.push((k.to_string(), bars.len() as u32, bars[bars.len() / 2]));
        }
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        Profile { kinds, scripts: scripts.len() as u32, on: true }
    }

    /// La transition à faire la `n`-ième fois, parmi celles que `ok` permet : tirage régulier
    /// selon tes proportions (une transition que tu fais 3 fois sur 4 revient 3 fois sur 4).
    pub fn pick(&self, n: u32, ok: impl Fn(&str) -> bool) -> Option<(&str, f32, u32)> {
        let v: Vec<&(String, u32, f32)> = self.kinds.iter().filter(|k| ok(&k.0)).collect();
        let total: u32 = v.iter().map(|k| k.1).sum();
        if total == 0 {
            return None;
        }
        // Suite à faible écart : la part de chaque genre est respectée sur peu de transitions.
        let x = ((n as f64 * 0.618_033_988_75).fract() * total as f64) as u32;
        let mut acc = 0;
        for k in &v {
            acc += k.1;
            if x < acc {
                return Some((k.0.as_str(), k.2, k.1 * 100 / total));
            }
        }
        v.last().map(|k| (k.0.as_str(), k.2, k.1 * 100 / total))
    }

    pub fn text(&self) -> String {
        let mut s = format!("// Ton style, appris par Platine sur {} soirée(s)\non {}\n", self.scripts, if self.on { "oui" } else { "non" });
        for (k, n, b) in &self.kinds {
            s.push_str(&format!("{k} {n} {b}\n"));
        }
        s
    }

    pub fn parse(src: &str) -> Profile {
        let mut p = Profile { on: true, ..Default::default() };
        for l in src.lines() {
            if let Some(r) = l.strip_prefix("// Ton style, appris par Platine sur ") {
                p.scripts = r.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
                continue;
            }
            let w: Vec<&str> = l.split_whitespace().collect();
            match w.as_slice() {
                ["on", x] => p.on = *x == "oui",
                [k, n, b] => {
                    if let (Ok(n), Ok(b)) = (n.parse(), b.parse()) {
                        p.kinds.push((k.to_string(), n, b));
                    }
                }
                _ => {}
            }
        }
        p
    }

    pub fn file() -> PathBuf {
        crate::media::data_dir().join("style.txt")
    }

    pub fn load(path: &Path) -> Option<Profile> {
        std::fs::read_to_string(path).ok().map(|s| Profile::parse(&s)).filter(|p| !p.kinds.is_empty())
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, self.text()).map_err(|e| format!("{} : {e}", path.display()))
    }
}

/// Les scripts de soirée d'un dossier (pas les répétitions, ni les rendus).
pub fn scripts_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "mix")).filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("essai"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une soirée : A joue ; B entre et les basses de A sont coupées (8 mesures à 120 bpm = 16 s) ;
    /// puis A recharge et entre sur un filtre de B (4 mesures) ; puis C coupe net B.
    const NIGHT: &str = "0:00.000  tempo 120 0\n\
0:00.000  charge a \"x.flac\"  gain 1 keylock on\n\
0:00.000  a cue 0 play\n\
0:00.000  play on\n\
0:00.000  position 0\n\
1:00.000  b cue 12 play\n\
1:04.000  a eq 0 0.1\n\
1:16.000  a pause\n\
2:00.000  charge a \"y.flac\"  gain 1 keylock on\n\
2:01.000  a cue 0 play\n\
2:02.000  b filtre 0.5\n\
2:09.000  b pause\n\
3:00.000  c toggle\n\
3:00.400  a pause\n\
3:30.000  à 441 c echo 0.45 0.45 0.75\n\
3:40.000  d cue 0 play\n\
3:41.000  c pause\n\
4:00.000  fin\n";

    #[test]
    fn transitions_d_une_soiree() {
        let f = transitions(NIGHT);
        let got: Vec<(&str, f32)> = f.iter().map(|x| (x.kind, x.bars)).collect();
        assert_eq!(got, [("basses", 8.0), ("filtre", 4.0), ("coupure", 1.0), ("echo", 1.0)], "{f:?}");
        assert_eq!(f[0].at, 60.0);
    }

    #[test]
    fn profil_et_choix() {
        let p = Profile::learn(&[NIGHT.to_string(), NIGHT.to_string()]);
        assert_eq!(p.scripts, 2);
        assert_eq!(p.total(), 8);
        assert!(p.kinds.iter().any(|k| k == &("basses".to_string(), 2, 8.0)));
        let back = Profile::parse(&p.text());
        assert_eq!(back, p, "le profil se relit");
        // Tirage : chaque genre revient selon sa part, en respectant ce qui est permis.
        let picks: Vec<&str> = (0..40).map(|n| p.pick(n, |k| k != "coupure").unwrap().0).collect();
        for k in ["basses", "filtre", "echo"] {
            let c = picks.iter().filter(|x| **x == k).count();
            assert!((10..=17).contains(&c), "{k} : {c} sur 40");
        }
        assert!(!picks.contains(&"coupure"));
        assert!(p.pick(0, |_| false).is_none());
    }
}
