//! La timeline du mix : le script `.mix` (voir `mixcode`) vu comme des courbes — volume, EQ et
//! filtre de chaque deck, crossfader — avec un point par geste. On déplace un point (son instant
//! ou sa valeur), on le supprime, et le script est réécrit ligne à ligne : les lignes qu'on n'a
//! pas touchées restent exactement comme elles étaient (commentaires, sources de sets `|`…).
//!
//! Les gestes datés au temps du maître (`à 64 b vol 0.5`, posés par les transitions) sont placés
//! à leur instant d'après le tempo et la position notés dans le script (`tempo`, `position`).

use crate::mixcode::time_text;

/// Une courbe de la timeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    Vol(usize),
    Eq(usize, usize),
    Filter(usize),
    Xf,
}

impl Lane {
    /// Bornes de la valeur (pour dessiner et pour borner un déplacement).
    pub fn range(&self) -> (f32, f32) {
        match self {
            Lane::Vol(_) | Lane::Xf => (0.0, 1.0),
            Lane::Eq(..) => (0.0, 1.5),
            Lane::Filter(_) => (-1.0, 1.0),
        }
    }

    pub fn label(&self) -> String {
        let l = |d: usize| ['A', 'B', 'C', 'D'][d.min(3)];
        match *self {
            Lane::Vol(d) => format!("{} vol", l(d)),
            Lane::Eq(d, k) => format!("{} {}", l(d), ["graves", "médiums", "aigus"][k.min(2)]),
            Lane::Filter(d) => format!("{} filtre", l(d)),
            Lane::Xf => "crossfader".into(),
        }
    }

    /// Toutes les courbes, dans l'ordre d'affichage.
    pub fn all() -> Vec<Lane> {
        let mut v = Vec::new();
        for d in 0..4 {
            v.push(Lane::Vol(d));
            for k in 0..3 {
                v.push(Lane::Eq(d, k));
            }
            v.push(Lane::Filter(d));
        }
        v.push(Lane::Xf);
        v
    }
}

/// Une ligne du script : son texte d'origine, et pour une ligne datée son instant et son geste.
#[derive(Clone, Debug)]
struct Row {
    raw: String,
    timed: Option<(f64, String)>,
    dirty: bool,
}

/// Un point d'une courbe : la ligne qui le porte, son instant (secondes), sa valeur, et pour un
/// geste daté au temps du maître, ce temps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub row: usize,
    pub lane: Lane,
    pub t: f64,
    pub v: f32,
    /// Fondu (crossfader) : durée en mesures.
    pub ramp: f32,
    pub beat: Option<f64>,
}

/// Un repère : un morceau chargé, la fin du mix.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub t: f64,
    pub text: String,
}

/// Le script en cours d'édition.
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    rows: Vec<Row>,
}

fn time_parse(w: &str) -> Option<f64> {
    let mut secs = 0.0;
    for part in w.split(':') {
        secs = secs * 60.0 + part.parse::<f64>().ok()?;
    }
    (w.contains(':') && secs.is_finite()).then_some(secs)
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

/// La courbe et la valeur d'un geste (`a vol 0.8`, `b eq 0 0`, `xf 1 8`), et la place de la valeur
/// dans les mots (pour la réécrire).
fn gesture(w: &[&str]) -> Option<(Lane, f32, f32, usize)> {
    let n = |i: usize| w.get(i)?.parse::<f32>().ok();
    if w.first() == Some(&"xf") {
        return Some((Lane::Xf, n(1)?, n(2).unwrap_or(0.0), 1));
    }
    let d = deck(w.first()?)?;
    match *w.get(1)? {
        "vol" => Some((Lane::Vol(d), n(2)?, 0.0, 2)),
        "filtre" => Some((Lane::Filter(d), n(2)?, 0.0, 2)),
        "eq" => {
            let k = w.get(2)?.parse::<usize>().ok().filter(|k| *k < 3)?;
            Some((Lane::Eq(d, k), n(3)?, 0.0, 3))
        }
        _ => None,
    }
}

/// Un nombre court pour le script (`0.5`, `0.125`, `1`).
fn short(x: f64) -> String {
    let s = format!("{x:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

impl Timeline {
    pub fn parse(src: &str) -> Timeline {
        let rows = src
            .lines()
            .map(|raw| {
                let line = raw.trim();
                let timed = (!line.starts_with('|') && !line.starts_with("//"))
                    .then(|| line.split_once(char::is_whitespace))
                    .flatten()
                    .and_then(|(t, rest)| Some((time_parse(t)?, rest.trim().to_string())))
                    // Une note datée (`1:02.000  // pilote : …`) n'est pas un geste : elle reste telle quelle.
                    .filter(|(_, body)| !body.starts_with("//"));
                Row { raw: raw.to_string(), timed, dirty: false }
            })
            .collect();
        Timeline { rows }
    }

    /// Le script réécrit : les lignes touchées refaites, les autres telles quelles.
    pub fn text(&self) -> String {
        let mut s = String::new();
        for r in &self.rows {
            match (&r.timed, r.dirty) {
                (Some((t, body)), true) => s.push_str(&format!("{:<10}{body}", time_text(*t))),
                _ => s.push_str(&r.raw),
            }
            s.push('\n');
        }
        s
    }

    /// Repères du tempo : (instant, temps du maître, bpm), dans l'ordre du script.
    fn knots(&self) -> Vec<(f64, f64, f64)> {
        let mut timed: Vec<(f64, &str)> = self.rows.iter().filter_map(|r| r.timed.as_ref().map(|(t, b)| (*t, b.as_str()))).collect();
        timed.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut k: Vec<(f64, f64, f64)> = vec![(0.0, 0.0, 120.0)];
        for (t, body) in timed {
            let w: Vec<&str> = body.split_whitespace().collect();
            let (t0, b0, bpm) = *k.last().unwrap_or(&(0.0, 0.0, 120.0));
            let here = b0 + (t - t0) * bpm / 60.0;
            match w.as_slice() {
                ["tempo", b, ..] => {
                    if let Ok(b) = b.parse::<f64>() {
                        k.push((t, here, b.max(1.0)));
                    }
                }
                ["position", p] => {
                    if let Ok(p) = p.parse::<f64>() {
                        k.push((t, p * 4.0, bpm));
                    }
                }
                _ => {}
            }
        }
        k
    }

    /// L'instant (secondes) d'un temps du maître.
    pub fn secs_of(&self, beat: f64) -> f64 {
        let k = self.knots();
        let (t, b, bpm) = k.iter().rev().find(|x| x.1 <= beat).copied().unwrap_or(k[0]);
        t + (beat - b) * 60.0 / bpm
    }

    /// Le temps du maître à un instant.
    pub fn beat_of(&self, secs: f64) -> f64 {
        let k = self.knots();
        let (t, b, bpm) = k.iter().rev().find(|x| x.0 <= secs).copied().unwrap_or(k[0]);
        b + (secs - t) * bpm / 60.0
    }

    /// Le tempo à un instant (le dernier `tempo` noté avant).
    pub fn bpm_at(&self, secs: f64) -> f64 {
        self.knots().iter().rev().find(|k| k.0 <= secs).map_or(120.0, |k| k.2)
    }

    /// Tous les gestes à leur instant, triés : un geste daté au maître (`à 64 b vol 0.5`) est
    /// placé à son temps et rendu sans le `à 64`.
    pub fn events(&self) -> Vec<(f64, String)> {
        let mut out: Vec<(f64, String)> = Vec::new();
        for r in &self.rows {
            let Some((t, body)) = &r.timed else { continue };
            let w: Vec<&str> = body.split_whitespace().collect();
            if w.first() == Some(&"à") {
                if let Some(beat) = w.get(1).and_then(|b| b.parse::<f64>().ok()) {
                    // `… groupe 1` (action annulable seule) : le geste, sans son groupe.
                    let end = if w.len() >= 5 && w[w.len() - 2] == "groupe" { w.len() - 2 } else { w.len() };
                    out.push((self.secs_of(beat).max(*t), w[2..end].join(" ")));
                }
            } else {
                out.push((*t, body.clone()));
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Les points des courbes, triés par instant.
    pub fn points(&self) -> Vec<Point> {
        let mut out = Vec::new();
        for (row, r) in self.rows.iter().enumerate() {
            let Some((t, body)) = &r.timed else { continue };
            let w: Vec<&str> = body.split_whitespace().collect();
            if w.first() == Some(&"à") {
                let Some(beat) = w.get(1).and_then(|b| b.parse::<f64>().ok()) else { continue };
                if let Some((lane, v, ramp, _)) = gesture(&w[2..]) {
                    out.push(Point { row, lane, t: self.secs_of(beat), v, ramp, beat: Some(beat) });
                }
            } else if let Some((lane, v, ramp, _)) = gesture(&w) {
                out.push(Point { row, lane, t: *t, v, ramp, beat: None });
            }
        }
        out.sort_by(|a, b| a.t.total_cmp(&b.t));
        out
    }

    /// Les repères : morceaux chargés, sets, fin.
    pub fn marks(&self) -> Vec<Mark> {
        let mut out = Vec::new();
        for r in &self.rows {
            let Some((t, body)) = &r.timed else { continue };
            let w: Vec<&str> = body.split_whitespace().collect();
            let name = || {
                let a = body.find('"')?;
                let b = a + 1 + body[a + 1..].find('"')?;
                let p = std::path::Path::new(&body[a + 1..b]);
                Some(p.file_stem()?.to_string_lossy().into_owned())
            };
            match w.first().copied() {
                Some("charge") => out.push(Mark { t: *t, text: format!("{} ▸ {}", w.get(1).unwrap_or(&"?").to_uppercase(), name().unwrap_or_default()) }),
                Some("code") => out.push(Mark { t: *t, text: format!("{} ▸ {} (code)", w.get(1).unwrap_or(&"?").to_uppercase(), name().unwrap_or_default()) }),
                Some("fin") => out.push(Mark { t: *t, text: "fin".into() }),
                _ => {}
            }
        }
        out
    }

    /// La durée du mix (la ligne `fin`, sinon le dernier geste).
    pub fn length(&self) -> f64 {
        let last = self.rows.iter().filter_map(|r| r.timed.as_ref().map(|x| x.0)).fold(0.0, f64::max);
        let pts = self.points().iter().map(|p| p.t).fold(0.0, f64::max);
        last.max(pts)
    }

    /// Change la valeur d'un point (bornée à sa courbe).
    pub fn set_value(&mut self, p: &Point, v: f32) {
        let (lo, hi) = p.lane.range();
        let v = v.clamp(lo, hi);
        let Some(r) = self.rows.get_mut(p.row) else { return };
        let Some((_, body)) = r.timed.as_mut() else { return };
        let mut w: Vec<String> = body.split_whitespace().map(str::to_string).collect();
        let skip = if w.first().map(String::as_str) == Some("à") { 2 } else { 0 };
        let refs: Vec<&str> = w[skip..].iter().map(String::as_str).collect();
        let Some((_, _, _, i)) = gesture(&refs) else { return };
        w[skip + i] = short(v as f64);
        *body = w.join(" ");
        r.dirty = true;
    }

    /// Déplace un point dans le temps (un geste daté au maître garde sa forme : son temps change).
    pub fn set_time(&mut self, p: &Point, secs: f64) {
        let secs = secs.max(0.0);
        let beat = p.beat.map(|_| self.beat_of(secs));
        let Some(r) = self.rows.get_mut(p.row) else { return };
        let Some((t, body)) = r.timed.as_mut() else { return };
        match beat {
            Some(b) => {
                let mut w: Vec<String> = body.split_whitespace().map(str::to_string).collect();
                if w.len() > 1 {
                    w[1] = short((b * 1000.0).round() / 1000.0);
                }
                *body = w.join(" ");
            }
            None => *t = (secs * 1000.0).round() / 1000.0,
        }
        r.dirty = true;
    }

    /// Supprime la ligne d'un point.
    pub fn delete(&mut self, p: &Point) {
        if p.row < self.rows.len() {
            self.rows.remove(p.row);
        }
    }

    /// Ajoute un geste à un instant (à la fin du script : `mixcode::parse` trie par instant).
    pub fn add(&mut self, lane: Lane, secs: f64, v: f32) {
        let l = |d: usize| ['a', 'b', 'c', 'd'][d.min(3)];
        let body = match lane {
            Lane::Vol(d) => format!("{} vol {}", l(d), short(v as f64)),
            Lane::Eq(d, k) => format!("{} eq {k} {}", l(d), short(v as f64)),
            Lane::Filter(d) => format!("{} filtre {}", l(d), short(v as f64)),
            Lane::Xf => format!("xf {} 0", short(v as f64)),
        };
        // Avant la ligne `fin`, s'il y en a une.
        let at = self.rows.iter().rposition(|r| r.timed.as_ref().is_some_and(|x| x.1 == "fin")).unwrap_or(self.rows.len());
        let t = (secs.max(0.0) * 1000.0).round() / 1000.0;
        self.rows.insert(at, Row { raw: String::new(), timed: Some((t, body)), dirty: true });
    }

    /// La valeur d'une courbe à un instant (le dernier point avant ; le fondu du crossfader suivi).
    pub fn value_at(&self, pts: &[Point], lane: Lane, secs: f64, start: f32) -> f32 {
        let mut v = start;
        for p in pts.iter().filter(|p| p.lane == lane && p.t <= secs) {
            if lane == Lane::Xf && p.ramp > 0.0 {
                let bpm = self.knots().iter().rev().find(|k| k.0 <= p.t).map_or(120.0, |k| k.2);
                let len = p.ramp as f64 * 240.0 / bpm;
                let x = ((secs - p.t) / len).clamp(0.0, 1.0) as f32;
                v += (p.v - v) * x;
            } else {
                v = p.v;
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "// Mix de test\n\n\
0:00.000  tempo 120 0\n\
0:00.000  position 2\n\
0:00.000  charge a \"D:\\mix\\Premier.flac\"  gain 1 keylock on\n\
0:00.000  a vol 0.8\n\
0:00.000  b eq 0 1\n\
0:00.000  code c \"x\\set.dj\"\n          | bpm 120\n          | kick \"bd*4\"\n\
0:04.000  xf 1 4\n\
0:05.250  à 16 b vol 0.5\n\
0:06.000  b eq 0 0\n\
0:30.000  fin\n";

    #[test]
    fn courbes_du_script() {
        let tl = Timeline::parse(SCRIPT);
        assert_eq!(tl.text(), SCRIPT, "rien touché : le texte revient tel quel");
        let pts = tl.points();
        let lanes: Vec<Lane> = pts.iter().map(|p| p.lane).collect();
        assert_eq!(lanes, [Lane::Vol(0), Lane::Eq(1, 0), Lane::Xf, Lane::Vol(1), Lane::Eq(1, 0)]);
        // `à 16` : position 2 (temps 8) à 0 s, 120 bpm → 4 s.
        let b = pts.iter().find(|p| p.beat.is_some()).unwrap();
        assert_eq!((b.t, b.v), (4.0, 0.5));
        assert_eq!(tl.beat_of(4.0), 16.0);
        let marks = tl.marks();
        assert_eq!(marks[0].text, "A ▸ Premier");
        assert_eq!(marks[1].text, "C ▸ set (code)");
        assert_eq!(marks.last().unwrap(), &Mark { t: 30.0, text: "fin".into() });
        assert_eq!(tl.length(), 30.0);
        // Le crossfader glisse sur 4 mesures (8 s) à partir de 4 s.
        assert!((tl.value_at(&pts, Lane::Xf, 8.0, 0.0) - 0.5).abs() < 1e-6);
        assert_eq!(tl.value_at(&pts, Lane::Eq(1, 0), 6.5, 1.0), 0.0);
    }

    #[test]
    fn deplacer_et_supprimer() {
        let mut tl = Timeline::parse(SCRIPT);
        let pts = tl.points();
        // La coupure des basses de B, avancée d'une seconde et à moitié.
        let cut = *pts.iter().find(|p| p.lane == Lane::Eq(1, 0) && p.t == 6.0).unwrap();
        tl.set_time(&cut, 5.0);
        tl.set_value(&cut, 0.5);
        // Le geste daté au maître : avancé d'une mesure (2 s), il reste daté au maître.
        let timed = *pts.iter().find(|p| p.beat.is_some()).unwrap();
        tl.set_time(&timed, 2.0);
        tl.set_value(&timed, 2.0);
        let s = tl.text();
        assert!(s.contains("0:05.000  b eq 0 0.5\n"), "{s}");
        assert!(s.contains("0:05.250  à 12 b vol 1\n"), "valeur bornée, temps du maître 12 : {s}");
        assert!(s.contains("          | kick \"bd*4\"\n"), "la source du set est gardée");
        // Supprimer le fondu du crossfader, ajouter un geste avant la fin.
        let xf = *tl.points().iter().find(|p| p.lane == Lane::Xf).unwrap();
        tl.delete(&xf);
        tl.add(Lane::Filter(0), 12.5, -0.4);
        let s = tl.text();
        assert!(!s.contains("xf 1 4"));
        assert!(s.ends_with("0:12.500  a filtre -0.4\n0:30.000  fin\n"), "{s}");
        assert!(crate::mixcode::parse(&s).is_ok(), "le script se relit : {:?}", crate::mixcode::parse(&s).err());
    }
}
