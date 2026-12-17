//! Structure d'un morceau : intro, corps, breaks, drops, outro.
//!
//! Mesure par mesure (sur la grille du morceau), on regarde l'énergie des basses (le kick)
//! et l'énergie totale, puis on classe chaque bloc de 4 mesures : sans kick (break), kick
//! clairsemé (intro / outro « DJ »), ou plein. L'intro court jusqu'au premier bloc plein,
//! l'outro suit le dernier ; entre les deux, un passage sans kick est un break, et le plein
//! qui le suit, un drop.

use crate::media::{Meta, Wave};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Intro,
    Main,
    Break,
    Drop,
    Outro,
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Part::Intro => "intro",
            Part::Main => "corps",
            Part::Break => "break",
            Part::Drop => "drop",
            Part::Outro => "outro",
        }
    }
}

/// Une section : première mesure (0 = celle du premier temps de la grille) et longueur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    pub bar: u32,
    pub bars: u32,
    pub part: Part,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Structure {
    pub sections: Vec<Section>,
    pub bars: u32,
}

/// Granularité de l'analyse (en mesures) : les sections durent un multiple de 4 mesures.
const BLOCK: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Level {
    Low,
    Mid,
    Full,
}

/// Mesure (fractionnaire) du morceau à l'instant `secs`.
pub fn bar_at(meta: &Meta, secs: f64) -> f64 {
    meta.beat_at(secs) / 4.0
}

pub fn analyse(w: &Wave, meta: &Meta, secs: f64) -> Structure {
    let bar_s = 4.0 * 60.0 / meta.bpm.max(1.0);
    let bars = ((secs - meta.first_beat.max(0.0)) / bar_s).floor().max(0.0) as u32;
    if bars < 4 * BLOCK || w.rate <= 0.0 {
        return Structure { sections: Vec::new(), bars };
    }
    // Par mesure : pulsation des basses (les coups de kick ressortent du fond ; une basse tenue
    // ou une nappe, non) et énergie moyenne de tout.
    let (mut low, mut tot) = (Vec::with_capacity(bars as usize), Vec::with_capacity(bars as usize));
    let mut lows: Vec<u8> = Vec::new();
    for b in 0..bars {
        let t0 = meta.first_beat + b as f64 * bar_s;
        let (i0, i1) = ((t0 * w.rate).max(0.0) as usize, (((t0 + bar_s) * w.rate) as usize).min(w.bins.len()));
        let mut e = 0f32;
        lows.clear();
        for x in w.bins.get(i0..i1).unwrap_or(&[]) {
            let v = x.map(|v| v as f32 / 255.0);
            e += v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
            lows.push(x[0]);
        }
        let n = lows.len().max(1) as f32;
        lows.sort_unstable();
        let q = |p: f32| lows.get(((lows.len().max(1) - 1) as f32 * p) as usize).map_or(0.0, |v| *v as f32 / 255.0);
        low.push(q(0.9) - q(0.3));
        tot.push(e / n);
    }
    let pct = |v: &[f32], q: f32| {
        let mut s = v.to_vec();
        s.sort_by(f32::total_cmp);
        s[((s.len() - 1) as f32 * q) as usize]
    };
    let (lref, eref) = (pct(&low, 0.8).max(1e-6), pct(&tot, 0.8).max(1e-6));
    let level = |b: usize| {
        if low[b] < 0.3 * lref || low[b] < 0.05 {
            0.0
        } else if tot[b] < 0.6 * eref {
            1.0
        } else {
            2.0
        }
    };
    let nb = (bars / BLOCK) as usize;
    let blocks: Vec<Level> = (0..nb)
        .map(|k| {
            let m = (0..BLOCK as usize).map(|i| level(k * BLOCK as usize + i)).sum::<f32>() / BLOCK as f32;
            if m < 0.75 {
                Level::Low
            } else if m >= 1.5 {
                Level::Full
            } else {
                Level::Mid
            }
        })
        .collect();
    let (Some(first), Some(last)) = (blocks.iter().position(|l| *l == Level::Full), blocks.iter().rposition(|l| *l == Level::Full)) else {
        return Structure { sections: Vec::new(), bars }; // pas de passage plein (ambient, interlude…)
    };
    let mut runs: Vec<(usize, usize, Part)> = Vec::new();
    let mut push = |k0: usize, k1: usize, part: Part| match runs.last_mut() {
        Some(r) if r.2 == part && r.1 == k0 => r.1 = k1,
        _ => runs.push((k0, k1, part)),
    };
    if first > 0 {
        push(0, first, Part::Intro);
    }
    for (k, l) in blocks.iter().enumerate().take(last + 1).skip(first) {
        push(k, k + 1, if *l == Level::Low { Part::Break } else { Part::Main });
    }
    if last + 1 < nb {
        push(last + 1, nb, Part::Outro);
    }
    let mut sections: Vec<Section> = Vec::new();
    for (k0, k1, part) in runs {
        let part = match (part, sections.last()) {
            (Part::Main, Some(s)) if s.part == Part::Break => Part::Drop,
            _ => part,
        };
        sections.push(Section { bar: k0 as u32 * BLOCK, bars: (k1 - k0) as u32 * BLOCK, part });
    }
    // Les mesures après le dernier bloc complet vont à la dernière section.
    if let Some(s) = sections.last_mut() {
        s.bars = bars - s.bar;
    }
    Structure { sections, bars }
}

impl Structure {
    /// La section à la mesure `bar`, et ce qu'il en reste (en mesures).
    pub fn at(&self, bar: f64) -> Option<(Section, f64)> {
        self.sections.iter().find(|s| bar >= s.bar as f64 && bar < (s.bar + s.bars) as f64).map(|s| (*s, (s.bar + s.bars) as f64 - bar))
    }

    pub fn intro_bars(&self) -> u32 {
        self.sections.first().filter(|s| s.part == Part::Intro).map_or(0, |s| s.bars)
    }

    pub fn outro(&self) -> Option<Section> {
        self.sections.last().filter(|s| s.part == Part::Outro).copied()
    }

    /// Une section commence-t-elle à cette mesure ? (pour les repères de la forme d'onde)
    pub fn starts(&self, bar: u32) -> Option<Part> {
        self.sections.iter().find(|s| s.bar == bar && bar > 0).map(|s| s.part)
    }

    /// Cues automatiques : le début de chaque section (secondes, partie), 8 au plus.
    pub fn cues(&self, meta: &Meta) -> Vec<(f64, Part)> {
        self.sections.iter().take(8).map(|s| (meta.secs_at(s.bar as f64 * 4.0).max(0.0), s.part)).collect()
    }

    /// « intro 16 · corps 17 (32) · break 49 (16) · drop 65 (32) · outro 97 (16) » (mesures à partir de 1).
    pub fn summary(&self) -> String {
        if self.sections.is_empty() {
            return "pas de structure nette (pas de passage plein, ou morceau trop court)".into();
        }
        self.sections
            .iter()
            .map(|s| match s.part {
                Part::Intro => format!("intro {} mes.", s.bars),
                p => format!("{} {} ({})", p.label(), s.bar + 1, s.bars),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Morceau synthétique à 120 bpm (une mesure = 2 s), 100 colonnes par seconde.
    fn fake(parts: &[(u32, [u8; 3])]) -> (Wave, Meta, f64) {
        let mut bins = Vec::new();
        for (bars, lv) in parts {
            for i in 0..bars * 200 {
                // Le kick : fort sur les temps, faible entre.
                let on = (i % 50) < 12;
                let low = if on { lv[0] } else { lv[0] / 4 };
                bins.push([low, lv[1], lv[2]]);
            }
        }
        let secs = bins.len() as f64 / 100.0;
        (Wave { rate: 100.0, bins }, Meta { bpm: 120.0, first_beat: 0.0, ..Default::default() }, secs)
    }

    #[test]
    fn intro_break_drop_outro() {
        let (intro, full, brk) = ([220, 30, 20], [220, 170, 140], [15, 150, 120]);
        let (w, m, secs) = fake(&[(16, intro), (32, full), (16, brk), (32, full), (18, intro)]);
        let s = analyse(&w, &m, secs);
        let got: Vec<(u32, u32, Part)> = s.sections.iter().map(|x| (x.bar, x.bars, x.part)).collect();
        assert_eq!(got, [(0, 16, Part::Intro), (16, 32, Part::Main), (48, 16, Part::Break), (64, 32, Part::Drop), (96, 18, Part::Outro)]);
        assert_eq!(s.intro_bars(), 16);
        assert_eq!(s.outro().unwrap().bar, 96);
        let (sec, left) = s.at(56.5).unwrap();
        assert_eq!((sec.part, left), (Part::Break, 7.5));
        assert_eq!(s.starts(64), Some(Part::Drop));
        assert_eq!(s.starts(0), None);
        assert!(s.summary().starts_with("intro 16 mes. · corps 17 (32) · break 49 (16) · drop 65 (32)"), "{}", s.summary());
        assert!((bar_at(&m, 33.0) - 16.5).abs() < 1e-9);
        let cues = s.cues(&m);
        assert_eq!(cues.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>(), [(0.0, Part::Intro), (32.0, Part::Main), (96.0, Part::Break), (128.0, Part::Drop), (192.0, Part::Outro)]);
    }

    #[test]
    fn sans_intro_ni_outro_et_morceau_plat() {
        let full = [220, 170, 140];
        let (w, m, secs) = fake(&[(64, full)]);
        let s = analyse(&w, &m, secs);
        assert_eq!(s.sections, [Section { bar: 0, bars: 64, part: Part::Main }]);
        assert_eq!((s.intro_bars(), s.outro()), (0, None));
        // Nappe sans kick : rien de plein, pas de structure.
        let (w, m, secs) = fake(&[(32, [10, 120, 90])]);
        assert!(analyse(&w, &m, secs).sections.is_empty());
        // Trop court.
        let (w, m, secs) = fake(&[(8, full)]);
        assert!(analyse(&w, &m, secs).sections.is_empty());
    }
}
