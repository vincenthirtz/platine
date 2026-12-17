//! Bilan de soirée : ce qui s'est bien ou mal passé, transition par transition.
//!
//! Alimenté deux fois par seconde par la console (`Night::tick`) avec ce qui s'entend
//! dans la salle. Aucune mesure n'est prise dans le fil audio : le moteur publie seulement
//! un niveau moyen et un maximum du limiteur, que le bilan lit à son rythme.

use crate::key::Key;

/// Au-delà, deux morceaux qui jouent ensemble s'entendent décalés (zone rouge du phasemètre).
pub const PHASE_MS: f32 = 25.0;
/// Écart au tempo d'origine au-delà duquel l'étirement s'entend (flou, voix qui changent).
pub const STRETCH_PCT: f32 = 8.0;
/// Saut de niveau entre deux morceaux qui se remarque sur la piste.
pub const LEVEL_DB: f32 = 4.0;
/// Réduction du limiteur au-delà de laquelle le son est écrasé.
pub const LIMIT_DB: f32 = 3.0;
/// Mélange plus court : un cut, pas une transition à juger.
const MIN_BLEND: f32 = 4.0;
/// Durée de solo minimale pour mesurer le niveau d'un morceau.
const MIN_SOLO: f32 = 10.0;

/// Un deck qui s'entend dans la salle, vu par le bilan.
#[derive(Clone, Debug)]
pub struct Heard {
    pub name: String,
    /// Décalage au maître, en temps (NaN : inconnu).
    pub phase: f32,
    /// Tempo joué et tempo d'origine du morceau.
    pub tempo: f32,
    pub bpm: f64,
    /// Tonalité entendue (après transposition).
    pub key: Option<Key>,
    /// Ses basses dans la salle : volume × crossfader × EQ grave (0 … 1).
    pub bass: f32,
}

/// Une transition finie, avec ce qui ne va pas (rien : propre).
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub at: String,
    pub from: String,
    pub to: String,
    pub secs: f32,
    /// Secondes hors phase et pire décalage (ms).
    pub off_secs: f32,
    pub worst_ms: f32,
    /// Tonalités qui se heurtent (Camelot).
    pub clash: Option<(String, String)>,
    /// Morceau étiré, et de combien (%).
    pub stretch: Option<(String, f32)>,
    /// Coach : note sur 10, conseils, et ce qui était bien.
    pub score: f32,
    pub tips: Vec<String>,
    pub good: Vec<String>,
}

impl Transition {
    /// Une ligne pour la console : « Un → Deux : 7.5/10 — conseil ».
    pub fn coach_line(&self) -> String {
        let mut s = format!("« {} » → « {} » : {:.1}/10", self.from, self.to, self.score);
        if !self.good.is_empty() {
            s.push_str(&format!(" · {}", self.good.join(", ")));
        }
        for t in &self.tips {
            s.push_str(&format!("\n      → {t}"));
        }
        s
    }

    pub fn clean(&self) -> bool {
        self.off_secs < 2.0 && self.clash.is_none() && self.stretch.is_none()
    }

    fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.off_secs >= 2.0 {
            out.push(format!("hors phase pendant {} (jusqu'à {:.0} ms) — sync coupée ou grille fausse ?", dur(self.off_secs), self.worst_ms));
        }
        if let Some((a, b)) = &self.clash {
            out.push(format!("tonalités qui se heurtent ({a} / {b}) — `key D match` aurait pu les accorder"));
        }
        if let Some((name, pct)) = &self.stretch {
            out.push(format!("« {name} » étiré de {pct:+.0} % — l'étirement s'entend"));
        }
        out
    }
}

struct Blend {
    at: String,
    from: String,
    to: String,
    secs: f32,
    off_secs: f32,
    worst_ms: f32,
    clash: Option<(String, String)>,
    stretch: Option<(String, f32)>,
    /// Niveau (lissé) juste avant le mélange, puis le plus bas et le plus haut pendant.
    level0: f32,
    lmin: f32,
    lmax: f32,
    /// Décalage moyen (somme, nombre de mesures).
    ms_sum: f32,
    ms_n: u32,
    /// Secondes où deux basses jouent ensemble ; qui avait les basses au début ; échange vu.
    bass_secs: f32,
    bass_owner: Option<String>,
    swapped: bool,
    bpm: f32,
}

/// Niveau d'un morceau joué seul : moyenne en puissance.
struct Solo {
    name: String,
    at: String,
    power: f64,
    secs: f32,
}

#[derive(Default)]
pub struct Night {
    pub start: Option<String>,
    /// Secondes de musique dans la salle.
    pub secs: f32,
    blend: Option<Blend>,
    pub transitions: Vec<Transition>,
    /// Dernier morceau entendu seul (d'où part la transition suivante).
    last_solo: Option<String>,
    solo: Option<Solo>,
    /// Niveau du dernier morceau mesuré.
    last_level: Option<(String, f32)>,
    /// Sauts de niveau : heure, morceau d'avant, morceau d'après, écart (dB).
    pub jumps: Vec<(String, String, String, f32)>,
    /// Secondes où le limiteur écrase, et sa réduction maximale (dB).
    pub limit_secs: f32,
    pub limit_max: f32,
    /// Niveau de sortie lissé (sur ~2 s).
    ema: Option<f32>,
    /// Transitions finies depuis la dernière lecture (pour le coach en direct).
    pub fresh: Vec<Transition>,
}

impl Night {
    /// Une observation : decks qui s'entendent, réduction du limiteur (dB), niveau de sortie (dB), durée.
    pub fn tick(&mut self, heard: &[Heard], limiter_db: f32, level_db: f32, bpm: f32, now: &str, dt: f32) {
        if heard.is_empty() {
            self.end_blend();
            return;
        }
        if self.start.is_none() {
            self.start = Some(now.to_string());
        }
        self.secs += dt;
        if level_db > -45.0 {
            let a = (dt / 2.0).min(1.0);
            self.ema = Some(self.ema.map_or(level_db, |e| e + a * (level_db - e)));
        }
        if limiter_db > LIMIT_DB {
            self.limit_secs += dt;
        }
        self.limit_max = self.limit_max.max(limiter_db);
        if heard.len() == 1 {
            self.end_blend();
            self.solo_tick(&heard[0].name, level_db, now, dt);
            self.last_solo = Some(heard[0].name.clone());
            return;
        }
        self.end_solo();
        let b = self.blend.get_or_insert_with(|| {
            let from = self.last_solo.clone().filter(|n| heard.iter().any(|h| h.name == *n)).unwrap_or_else(|| heard[0].name.clone());
            let to = heard.iter().find(|h| h.name != from).map(|h| h.name.clone()).unwrap_or_default();
            Blend {
                at: now.to_string(),
                from,
                to,
                secs: 0.0,
                off_secs: 0.0,
                worst_ms: 0.0,
                clash: None,
                stretch: None,
                level0: self.ema.unwrap_or(f32::NAN),
                lmin: f32::INFINITY,
                lmax: f32::NEG_INFINITY,
                ms_sum: 0.0,
                ms_n: 0,
                bass_secs: 0.0,
                bass_owner: None,
                swapped: false,
                bpm,
            }
        });
        b.secs += dt;
        if b.secs > 1.0
            && let Some(e) = self.ema
        {
            b.lmin = b.lmin.min(e);
            b.lmax = b.lmax.max(e);
        }
        // Basses : deux à la fois (elles se marchent dessus), ou passées de l'un à l'autre.
        let full: Vec<&Heard> = heard.iter().filter(|h| h.bass > 0.5).collect();
        if full.len() >= 2 {
            b.bass_secs += dt;
        } else if let [one] = full[..] {
            match &b.bass_owner {
                None => b.bass_owner = Some(one.name.clone()),
                Some(o) if *o != one.name => b.swapped = true,
                _ => {}
            }
        }
        // Phase : écart entre les decks (et non au maître), ramené à ±½ temps.
        let ph: Vec<f32> = heard.iter().map(|h| h.phase).collect();
        if ph.iter().all(|p| p.is_finite()) {
            let mut worst = 0.0f32;
            for i in 0..ph.len() {
                for j in i + 1..ph.len() {
                    worst = worst.max(((ph[i] - ph[j] + 0.5).rem_euclid(1.0) - 0.5).abs());
                }
            }
            let ms = worst * 60_000.0 / bpm.max(1.0);
            if ms > PHASE_MS {
                b.off_secs += dt;
            }
            b.worst_ms = b.worst_ms.max(ms);
            b.ms_sum += ms;
            b.ms_n += 1;
        }
        if b.clash.is_none() {
            let keys: Vec<&Key> = heard.iter().filter_map(|h| h.key.as_ref()).collect();
            if let [a, k, ..] = keys[..]
                && a.mix_score(k).min(k.mix_score(a)) < 0.5
            {
                b.clash = Some((a.camelot(), k.camelot()));
            }
        }
        for h in heard {
            let pct = stretch_pct(h.tempo, h.bpm);
            if pct.abs() > STRETCH_PCT && b.stretch.as_ref().is_none_or(|(_, p)| pct.abs() > p.abs()) {
                b.stretch = Some((h.name.clone(), pct));
            }
        }
    }

    fn end_blend(&mut self) {
        if let Some(b) = self.blend.take()
            && b.secs >= MIN_BLEND
        {
            let (score, tips, good) = judge(&b);
            let t = Transition { at: b.at, from: b.from, to: b.to, secs: b.secs, off_secs: b.off_secs, worst_ms: b.worst_ms, clash: b.clash, stretch: b.stretch, score, tips, good };
            self.fresh.push(t.clone());
            self.transitions.push(t);
        }
    }

    fn solo_tick(&mut self, name: &str, level_db: f32, now: &str, dt: f32) {
        if self.solo.as_ref().is_some_and(|s| s.name != name) {
            self.end_solo();
        }
        let s = self.solo.get_or_insert_with(|| Solo { name: name.to_string(), at: now.to_string(), power: 0.0, secs: 0.0 });
        // Les silences (fin de morceau, pause) ne comptent pas.
        if level_db > -45.0 {
            s.power += 10f64.powf(level_db as f64 / 10.0) * dt as f64;
            s.secs += dt;
        }
    }

    fn end_solo(&mut self) {
        let Some(s) = self.solo.take() else { return };
        if s.secs < MIN_SOLO {
            return;
        }
        let db = (10.0 * (s.power / s.secs as f64).log10()) as f32;
        if let Some((prev, was)) = &self.last_level
            && *prev != s.name
            && (db - was).abs() > LEVEL_DB
        {
            self.jumps.push((s.at.clone(), prev.clone(), s.name.clone(), db - was));
        }
        self.last_level = Some((s.name, db));
    }

    /// Le rapport, en lignes.
    pub fn report(&self, tracks: usize) -> String {
        let mut out = String::new();
        let Some(start) = &self.start else {
            return "rien encore : le bilan suit les morceaux (mp3, wav…) qui passent dans la salle".into();
        };
        let bad: Vec<&Transition> = self.transitions.iter().filter(|t| !t.clean()).collect();
        let avg = self.transitions.iter().map(|t| t.score).sum::<f32>() / self.transitions.len().max(1) as f32;
        out.push_str(&format!(
            "bilan de la soirée (depuis {start}, {} de musique, {tracks} morceau(x) noté(s))\n",
            dur(self.secs)
        ));
        out.push_str(&format!("transitions : {} — {} propre(s), {} à revoir", self.transitions.len(), self.transitions.len() - bad.len(), bad.len()));
        if !self.transitions.is_empty() {
            out.push_str(&format!(" — coach : {avg:.1}/10 en moyenne"));
        }
        out.push('\n');
        for t in self.transitions.iter().filter(|t| !t.clean() || t.score < 8.0) {
            out.push_str(&format!("  {}  « {} » → « {} » ({}) : {:.1}/10\n", t.at, t.from, t.to, dur(t.secs), t.score));
            for p in t.problems() {
                out.push_str(&format!("      {p}\n"));
            }
            for tip in t.tips.iter().filter(|x| x.starts_with("deux basses") || x.starts_with("creux") || x.starts_with("pic")) {
                out.push_str(&format!("      {tip}\n"));
            }
        }
        if self.jumps.is_empty() {
            out.push_str("niveau : régulier d'un morceau à l'autre\n");
        } else {
            for (at, a, b, d) in &self.jumps {
                out.push_str(&format!("niveau : {d:+.1} dB à {at}, de « {a} » à « {b} » — `gain D` ou le fader\n"));
            }
        }
        if self.limit_secs >= 1.0 {
            out.push_str(&format!(
                "limiteur : {} à plus de {LIMIT_DB:.0} dB (jusqu'à {:.1} dB) — le son a été écrasé : baisse les gains ou le master\n",
                dur(self.limit_secs),
                self.limit_max
            ));
        } else {
            out.push_str(&format!("limiteur : tranquille (au plus {:.1} dB)\n", self.limit_max));
        }
        out.pop();
        out
    }
}

/// Coach : note sur 10 d'un mélange, ce qui l'a fait baisser (avec quoi faire) et ce qui était bien.
fn judge(b: &Blend) -> (f32, Vec<String>, Vec<String>) {
    let (mut s, mut tips, mut good) = (10.0f32, Vec::new(), Vec::new());
    let avg = if b.ms_n > 0 { b.ms_sum / b.ms_n as f32 } else { f32::NAN };
    if b.off_secs >= 2.0 || avg > PHASE_MS {
        s -= 3.0;
        tips.push(format!("temps décalés (en moyenne {avg:.0} ms) : laisse la sync active, ou recale au jog (`nudge`) avant de monter le volume"));
    } else if avg > 12.0 {
        s -= 1.0;
        tips.push(format!("calage un peu lâche ({avg:.0} ms) : vérifie la grille du morceau (`grid`)"));
    } else if avg.is_finite() {
        good.push(format!("calage au poil ({avg:.0} ms)"));
    }
    let bars = b.bass_secs * b.bpm / 240.0;
    if bars >= 2.0 {
        s -= if bars >= 8.0 { 2.5 } else { 1.5 };
        tips.push(format!(
            "deux basses ensemble pendant {bars:.0} mesure(s) : coupe le LOW du morceau qui entre, puis échange les basses d'un coup sur un « 1 » (`tr basses`)"
        ));
    } else if b.swapped {
        good.push("basses échangées proprement".into());
    }
    if b.level0.is_finite() && b.lmin.is_finite() {
        let (dip, bump) = (b.level0 - b.lmin, b.lmax - b.level0);
        if dip > LEVEL_DB {
            s -= 2.0;
            tips.push(format!("creux de {dip:.0} dB pendant le mélange : monte le nouveau morceau avant de baisser l'ancien"));
        }
        if bump > 3.0 {
            s -= 1.5;
            tips.push(format!("pic de {bump:+.0} dB : les deux morceaux s'additionnent, baisse un peu les volumes (ou les basses) pendant le mélange"));
        }
        if dip <= 2.0 && bump <= 2.0 {
            good.push("niveau stable".into());
        }
    }
    if let Some((a, k)) = &b.clash {
        s -= 2.0;
        tips.push(format!("tonalités qui frottent ({a} / {k}) : transition plus courte (`tr filtre`, `tr echo`) ou `key D match`"));
    }
    if let Some((n, p)) = &b.stretch {
        s -= 1.0;
        tips.push(format!("« {n} » étiré de {p:+.0} % : `tr pont` amène le tempo en douceur"));
    }
    ((s.clamp(0.0, 10.0) * 2.0).round() / 2.0, tips, good)
}

/// Écart au tempo d'origine (%), en tenant compte du double / demi-tempo.
pub fn stretch_pct(tempo: f32, bpm: f64) -> f32 {
    if bpm <= 0.0 || tempo <= 0.0 {
        return 0.0;
    }
    let mut r = tempo as f64 / bpm;
    while r > 1.5 {
        r /= 2.0;
    }
    while r < 0.75 {
        r *= 2.0;
    }
    ((r - 1.0) * 100.0) as f32
}

fn dur(secs: f32) -> String {
    let s = secs.round() as u32;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} min {s:02}"),
        (h, m, _) => format!("{h} h {m:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(name: &str, phase: f32, tempo: f32, bpm: f64, key: &str) -> Heard {
        Heard { name: name.into(), phase, tempo, bpm, key: Key::from_camelot(key), bass: 1.0 }
    }

    #[test]
    fn une_soiree_avec_ses_defauts() {
        let mut n = Night::default();
        let lvl = |n: &mut Night, name: &str, db: f32, secs: u32| {
            for _ in 0..secs * 2 {
                n.tick(&[h(name, 0.0, 124.0, 124.0, "8A")], 0.0, db, 124.0, "22:00:00", 0.5);
            }
        };
        lvl(&mut n, "Un", -14.0, 60);
        // Transition propre : en phase, tonalités voisines.
        for _ in 0..30 {
            n.tick(&[h("Un", 0.0, 124.0, 124.0, "8A"), h("Deux", 0.01, 124.0, 124.0, "9A")], 0.0, -12.0, 124.0, "22:01:00", 0.5);
        }
        lvl(&mut n, "Deux", -9.0, 60); // 5 dB plus fort
        // Transition ratée : 60 ms de décalage, 8A contre 3A, Trois étiré de 124 à 136 bpm.
        for _ in 0..20 {
            n.tick(&[h("Deux", 0.0, 136.0, 124.0, "8A"), h("Trois", 0.136, 136.0, 124.0, "3A")], 5.0, -8.0, 136.0, "22:03:00", 0.5);
        }
        n.tick(&[h("Trois", 0.0, 136.0, 124.0, "3A")], 0.0, -9.0, 136.0, "22:03:10", 0.5);
        // Un cut d'une seconde ne compte pas comme transition.
        n.tick(&[h("Trois", 0.0, 136.0, 124.0, "3A"), h("Quatre", 0.3, 136.0, 124.0, "3A")], 0.0, -9.0, 136.0, "22:04:00", 0.5);
        n.tick(&[], 0.0, -90.0, 136.0, "22:04:01", 0.5);

        assert_eq!(n.transitions.len(), 2);
        assert!(n.transitions[0].clean(), "{:?}", n.transitions[0]);
        assert_eq!((n.transitions[0].from.as_str(), n.transitions[0].to.as_str()), ("Un", "Deux"));
        let t = &n.transitions[1];
        assert_eq!((t.from.as_str(), t.to.as_str()), ("Deux", "Trois"));
        assert!(t.off_secs >= 9.5 && t.worst_ms > 55.0, "{t:?}");
        assert_eq!(t.clash, Some(("8A".into(), "3A".into())));
        assert!(t.stretch.as_ref().is_some_and(|(_, p)| (*p - 9.68).abs() < 0.1), "{t:?}");
        assert_eq!(n.jumps.len(), 1);
        assert!((n.jumps[0].3 - 5.0).abs() < 0.01 && n.jumps[0].1 == "Un" && n.jumps[0].2 == "Deux");
        assert!((n.limit_secs - 10.0).abs() < 0.01);
        let r = n.report(3);
        assert!(r.contains("transitions : 2 — 1 propre(s), 1 à revoir"), "{r}");
        assert!(r.contains("8A / 3A") && r.contains("+5.0 dB") && r.contains("limiteur : 10 s"), "{r}");
    }

    #[test]
    fn etirement_et_double_tempo() {
        assert!((stretch_pct(140.0, 70.0)).abs() < 1e-3, "un morceau à 70 joué à 140 n'est pas étiré");
        assert!((stretch_pct(132.0, 120.0) - 10.0).abs() < 1e-3);
        assert_eq!(Night::default().report(0), "rien encore : le bilan suit les morceaux (mp3, wav…) qui passent dans la salle");
    }
}
