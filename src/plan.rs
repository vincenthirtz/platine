//! Planificateur de soirée : une durée, une courbe d'énergie, et la suite de morceaux qui la suit
//! en restant mixable (tempo, tonalité) d'un morceau à l'autre.

use crate::library::{Entry, Target, score};
use std::path::{Path, PathBuf};

/// Forme de la soirée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    /// Monte du début à la fin.
    Montee,
    /// Échauffement, long plateau, final.
    Plateau,
    /// Deux vagues : on monte, on respire, on remonte plus haut.
    Vague,
}

pub const CURVES: [Curve; 3] = [Curve::Montee, Curve::Plateau, Curve::Vague];

impl Curve {
    pub fn key(self) -> &'static str {
        match self {
            Curve::Montee => "montee",
            Curve::Plateau => "plateau",
            Curve::Vague => "vague",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Curve::Montee => "montée",
            Curve::Plateau => "plateau",
            Curve::Vague => "vagues",
        }
    }
    pub fn from_key(s: &str) -> Option<Curve> {
        match crate::library::fold(s).as_str() {
            "montee" | "monte" | "up" => Some(Curve::Montee),
            "plateau" => Some(Curve::Plateau),
            "vague" | "vagues" | "wave" => Some(Curve::Vague),
            _ => None,
        }
    }

    /// Énergie voulue (1 calme … 5 explosif) à la fraction `x` (0 … 1) de la soirée.
    pub fn at(self, x: f64) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let e = match self {
            Curve::Montee => 1.6 + 3.2 * x,
            Curve::Plateau => {
                if x < 0.25 {
                    2.0 + 2.0 * x / 0.25
                } else if x < 0.85 {
                    4.0 + 0.3 * ((x - 0.25) / 0.6 * std::f64::consts::TAU * 2.0).sin()
                } else {
                    4.0 + (x - 0.85) / 0.15
                }
            }
            Curve::Vague => {
                let wave = 0.5 - 0.5 * (x * std::f64::consts::TAU * 2.0).cos();
                1.8 + wave * (2.0 + 1.0 * x) + 0.4 * x
            }
        };
        e.clamp(1.0, 5.0) as f32
    }
}

/// Un morceau du plan : quand il doit commencer, combien de temps on le joue, l'énergie visée et la sienne.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub at: f64,
    pub len: f64,
    pub want: f32,
    pub energy: f32,
}

/// Temps joué d'un morceau dans un mix (on entre après l'intro, on sort pendant l'outro).
pub fn play_len(secs: Option<f64>) -> f64 {
    secs.map_or(240.0, |s| (s * 0.75).clamp(150.0, 330.0))
}

/// Énergie d'un morceau : sa note, sinon celle estimée d'après le son, sinon d'après son tempo dans la plage des candidats.
pub fn energy_of(e: &Entry, bpm_range: (f64, f64)) -> f32 {
    if let Some(en) = e.energy() {
        return en;
    }
    let bpm = e.bpm().unwrap_or(bpm_range.0);
    let (lo, hi) = bpm_range;
    if hi - lo < 1.0 {
        return 3.0;
    }
    (1.5 + 3.0 * ((bpm - lo) / (hi - lo))).clamp(1.0, 5.0) as f32
}

/// Construit le plan : `total` secondes, à partir de `start` (ce qui joue), parmi `pool` (sans ce qui est `skip`).
pub fn build(pool: &[&Entry], start: Option<Target>, total: f64, curve: Curve, skip: &dyn Fn(&Path) -> bool) -> Vec<Item> {
    let mut left: Vec<&Entry> = pool.iter().copied().filter(|e| e.bpm().is_some() && !skip(&e.path)).collect();
    let bpms: Vec<f64> = left.iter().filter_map(|e| e.bpm()).collect();
    let range = (bpms.iter().copied().fold(f64::MAX, f64::min), bpms.iter().copied().fold(0.0, f64::max));
    let mut cur = start;
    let mut t = 0.0;
    let mut out = Vec::new();
    while t < total - 60.0 && !left.is_empty() {
        // L'énergie visée au milieu du créneau du morceau.
        let want = curve.at((t + 120.0) / total);
        let rank = |e: &Entry| -> f32 {
            let fit = 1.0 - (energy_of(e, range) - want).abs() / 4.0;
            let mix = cur.as_ref().map_or(0.6, |c| score(e, c).unwrap_or(0.0));
            // Mieux noté à égalité : un léger bonus pour les étoiles.
            0.5 * fit + 0.45 * mix + 0.01 * e.note.stars as f32
        };
        let best = (0..left.len()).max_by(|&a, &b| rank(left[a]).total_cmp(&rank(left[b])).then(b.cmp(&a))).unwrap_or(0);
        let e = left.remove(best);
        let len = play_len(e.meta.as_ref().and_then(|m| m.secs));
        out.push(Item { path: e.path.clone(), at: t, len, want, energy: energy_of(e, range) });
        cur = e.meta.as_ref().map(|m| Target { bpm: m.bpm, key: m.tonality() });
        t += len;
    }
    out
}

/// Le plan sur disque : `courbe durée début` puis une ligne par morceau.
pub fn to_text(curve: Curve, total: f64, started: Option<u64>, items: &[Item]) -> String {
    let mut s = format!("{} {total} {}\n", curve.key(), started.unwrap_or(0));
    for i in items {
        s.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", i.at, i.len, i.want, i.energy, i.path.display()));
    }
    s
}

pub fn parse(text: &str) -> Option<(Curve, f64, Option<u64>, Vec<Item>)> {
    let mut lines = text.lines();
    let mut head = lines.next()?.split_whitespace();
    let curve = Curve::from_key(head.next()?)?;
    let total = head.next()?.parse().ok()?;
    let started = head.next()?.parse::<u64>().ok().filter(|s| *s > 0);
    let items = lines
        .filter_map(|l| {
            let mut f = l.splitn(5, '\t');
            Some(Item {
                at: f.next()?.parse().ok()?,
                len: f.next()?.parse().ok()?,
                want: f.next()?.parse().ok()?,
                energy: f.next()?.parse().ok()?,
                path: PathBuf::from(f.next()?),
            })
        })
        .collect();
    Some((curve, total, started, items))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Meta;

    fn entry(name: &str, bpm: f64, key: &str, energy: u8) -> Entry {
        let root = Path::new("C:/m");
        let mut e = Entry::new(root, root.join(format!("{name}.mp3")));
        e.meta = Some(Meta { bpm, key: Some(key.into()), secs: Some(300.0), ..Default::default() });
        e.note.energy = energy;
        e
    }

    #[test]
    fn courbes() {
        for c in CURVES {
            for i in 0..=20 {
                let e = c.at(i as f64 / 20.0);
                assert!((1.0..=5.0).contains(&e), "{c:?} {e}");
            }
            assert_eq!(Curve::from_key(c.key()), Some(c));
        }
        assert!(Curve::Montee.at(0.0) < 2.0 && Curve::Montee.at(1.0) > 4.5);
        assert!(Curve::Plateau.at(0.5) > 3.6 && Curve::Plateau.at(1.0) > 4.9);
        assert!(Curve::Vague.at(0.25) > Curve::Vague.at(0.5), "on respire au milieu");
    }

    #[test]
    fn plan_qui_suit_la_courbe() {
        let lib = [
            entry("calme", 118.0, "8A", 1),
            entry("calme2", 119.0, "8A", 1),
            entry("doux", 120.0, "8A", 2),
            entry("doux2", 121.0, "9A", 2),
            entry("moyen", 122.0, "9A", 3),
            entry("moyen2", 122.0, "9A", 3),
            entry("fort", 124.0, "9A", 4),
            entry("fort2", 125.0, "10A", 4),
            entry("explosif", 126.0, "10A", 5),
            entry("explosif2", 127.0, "10A", 5),
            entry("joue", 124.0, "8A", 3),
        ];
        let pool: Vec<&Entry> = lib.iter().collect();
        // 5 morceaux de 225 s : une soirée de 19 min, qui monte.
        let plan = build(&pool, None, 5.0 * 225.0, Curve::Montee, &|p| p.ends_with("joue.mp3"));
        assert_eq!(plan.len(), 5);
        let energies: Vec<f32> = plan.iter().map(|i| i.energy).collect();
        assert!(energies.windows(2).all(|w| w[0] <= w[1]), "l'énergie monte : {energies:?}");
        assert!(energies[0] <= 2.0 && energies[4] >= 4.0, "{energies:?}");
        assert!(!plan.iter().any(|i| i.path.ends_with("joue.mp3")), "déjà joué : écarté");
        assert_eq!(plan[1].at, 225.0);
        assert!(plan.windows(2).all(|w| w[0].want <= w[1].want));
        // Gardé et relu.
        let text = to_text(Curve::Montee, 1125.0, Some(42), &plan);
        let (c, total, started, items) = parse(&text).unwrap();
        assert_eq!((c, total, started), (Curve::Montee, 1125.0, Some(42)));
        assert_eq!(items, plan);
        // Sans notes : l'énergie suit le tempo.
        let mut e = entry("x", 130.0, "8A", 0);
        assert_eq!(energy_of(&e, (120.0, 130.0)), 4.5);
        e.meta = None;
        assert_eq!(energy_of(&e, (120.0, 130.0)), 1.5);
    }
}
