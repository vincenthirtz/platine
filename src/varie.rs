//! Un set `.dj` qui bouge tout seul : variations autour d'un set (un coup ajouté, une note
//! déplacée dans la gamme, un charleston ouvert…) et morphing d'un set vers un autre, pas à pas.
//!
//! Tout se fait sur le texte : seuls les motifs que le séquenceur pas à pas sait lire (`bd*4`,
//! `~ cp ~ cp`, `c2 ~ eb2 ~`) et les suites de mesures `<[…] […]>` faites de tels motifs sont
//! touchés ; les motifs avancés restent tels quels. Le reste du fichier ne bouge pas.

use crate::key::Key;
use crate::steps::{self, STEPS};

/// Tirage pseudo-aléatoire (xorshift) : rejouable à partir de sa graine.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Dans [0, 1).
    pub fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Une note écrite (`c2`, `eb3`, `f#1`) en MIDI ; None pour un son de batterie ou un accord.
pub fn note_midi(w: &str) -> Option<i32> {
    let mut c = w.chars();
    let pc = match c.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest = c.as_str();
    let (acc, rest) = match rest.chars().next() {
        Some('#') | Some('s') if rest.len() > 1 => (1, &rest[1..]),
        Some('b') if rest.len() > 1 => (-1, &rest[1..]),
        _ => (0, rest),
    };
    let oct: i32 = rest.parse().ok().filter(|o: &i32| (-1..=9).contains(o))?;
    Some((oct + 1) * 12 + pc + acc)
}

/// Une piste de batterie qui tient le « 1 » (on ne lui enlève pas ses temps).
fn is_kick(name: &str, steps: &[Option<String>]) -> bool {
    let n = name.to_lowercase();
    n.contains("kick") || n.starts_with("bd") || steps.iter().flatten().any(|s| s == "bd" || s == "808")
}

/// Une mesure de 16 pas, un peu changée ; rend la description du changement.
fn mutate_bar(name: &str, s: &mut [Option<String>], rng: &mut Rng, key: Option<Key>) -> Option<String> {
    let notes = s.iter().flatten().any(|t| note_midi(t).is_some());
    let hits: Vec<usize> = (0..STEPS).filter(|&i| s[i].as_deref().is_some_and(|t| t != "_")).collect();
    if notes {
        // Une note : vers un degré voisin de la gamme, à l'octave, ou une note répétée sur un pas vide.
        let at: Vec<usize> = hits.iter().copied().filter(|&i| s[i].as_deref().and_then(note_midi).is_some()).collect();
        if at.is_empty() {
            return None;
        }
        let i = at[rng.below(at.len())];
        let m = note_midi(s[i].as_deref()?)?;
        let scale: Vec<i32> = key.map(|k| k.scale().iter().map(|d| (k.tonic as i32 + d).rem_euclid(12)).collect()).unwrap_or_else(|| (0..12).collect());
        let in_scale = |x: i32| scale.contains(&x.rem_euclid(12));
        match rng.below(3) {
            0 => {
                let up = rng.below(2) == 0;
                let mut n = m;
                for _ in 0..12 {
                    n += if up { 1 } else { -1 };
                    if in_scale(n) {
                        break;
                    }
                }
                let (a, b) = (crate::remix::note_name(m), crate::remix::note_name(n));
                s[i] = Some(b.clone());
                Some(format!("{name} : {a} → {b}"))
            }
            1 => {
                let n = if m >= 48 { m - 12 } else { m + 12 };
                s[i] = Some(crate::remix::note_name(n));
                Some(format!("{name} : {} à l'octave", crate::remix::note_name(m)))
            }
            _ => {
                let free: Vec<usize> = (0..STEPS).filter(|&j| s[j].is_none() && j > i).collect();
                let j = *free.first()?;
                s[j] = Some(crate::remix::note_name(m));
                Some(format!("{name} : {} répété (pas {})", crate::remix::note_name(m), j + 1))
            }
        }
    } else {
        let kick = is_kick(name, s);
        let main = steps::main_sound(s, name);
        let hat = main == "hh";
        let choice = rng.below(if hat { 4 } else { 3 });
        match choice {
            // Un coup de plus, plutôt en contretemps (pas impairs).
            0 => {
                let free: Vec<usize> = (0..STEPS).filter(|&j| s[j].is_none() && (j % 2 == 1 || rng.f() < 0.3)).collect();
                if free.is_empty() {
                    return None;
                }
                let j = free[rng.below(free.len())];
                s[j] = Some(main.clone());
                Some(format!("{name} : +1 {main} (pas {})", j + 1))
            }
            // Un coup de moins (jamais les temps d'un kick, ni le dernier coup).
            1 => {
                let can: Vec<usize> = hits.iter().copied().filter(|&j| !(kick && j % 4 == 0)).collect();
                if can.is_empty() || hits.len() <= 1 {
                    return None;
                }
                let j = can[rng.below(can.len())];
                s[j] = None;
                Some(format!("{name} : -1 coup (pas {})", j + 1))
            }
            // Un coup décalé d'un pas.
            2 => {
                let can: Vec<usize> = hits.iter().copied().filter(|&j| !(kick && j % 4 == 0)).collect();
                if can.is_empty() {
                    return None;
                }
                let j = can[rng.below(can.len())];
                let k = if rng.below(2) == 0 { (j + 1) % STEPS } else { (j + STEPS - 1) % STEPS };
                if s[k].is_some() || (kick && k % 4 == 0) {
                    return None;
                }
                s[k] = s[j].take();
                Some(format!("{name} : coup décalé (pas {} → {})", j + 1, k + 1))
            }
            // Un charleston ouvert.
            _ => {
                let can: Vec<usize> = hits.iter().copied().filter(|&j| s[j].as_deref() == Some("hh")).collect();
                if can.is_empty() {
                    return None;
                }
                let j = can[rng.below(can.len())];
                s[j] = Some("oh".into());
                Some(format!("{name} : charleston ouvert (pas {})", j + 1))
            }
        }
    }
}

/// Les mesures d'un motif : une seule (`bd*4`) ou une suite `<[…] […]>` ; None si c'est un motif avancé.
fn bars_of(pattern: &str) -> Option<(Vec<Vec<Option<String>>>, bool)> {
    let p = pattern.trim();
    if let Some(inner) = p.strip_prefix('<').and_then(|x| x.strip_suffix('>')) {
        let mut out = Vec::new();
        let mut depth = 0;
        let mut cur = String::new();
        for ch in inner.chars() {
            match ch {
                '[' => {
                    depth += 1;
                    if depth == 1 {
                        continue;
                    }
                }
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        out.push(steps::to_steps(&cur)?);
                        cur.clear();
                        continue;
                    }
                }
                c if c.is_whitespace() && depth == 0 => {
                    if !cur.trim().is_empty() {
                        out.push(steps::to_steps(cur.trim())?);
                    }
                    cur.clear();
                    continue;
                }
                _ => {}
            }
            if depth < 0 || matches!(ch, '<' | '{' | '(' | '|') {
                return None;
            }
            cur.push(ch);
        }
        if depth != 0 {
            return None;
        }
        if !cur.trim().is_empty() {
            out.push(steps::to_steps(cur.trim())?);
        }
        return (!out.is_empty()).then_some((out, true));
    }
    Some((vec![steps::to_steps(p)?], false))
}

/// Le motif des mesures (une seule, ou `<[…] […]>`).
fn write_bars(bars: &[Vec<Option<String>>], seq: bool) -> String {
    let one = |s: &Vec<Option<String>>| steps::from_steps(s);
    if !seq && bars.len() == 1 {
        return one(&bars[0]);
    }
    let parts: Vec<String> = bars
        .iter()
        .map(|b| {
            let s = one(b);
            if s.contains(' ') { format!("[{s}]") } else { s }
        })
        .collect();
    format!("<{}>", parts.join(" "))
}

/// Une variation du set : `audace` (0 … 1) règle le nombre de changements (1 à 4). Les pistes
/// touchées sont prises au hasard parmi celles qui ont un motif lisible, jamais parmi les pistes
/// verrouillées (`locked`). Rend le texte et ce qui a changé.
pub fn mutate(src: &str, audace: f32, rng: &mut Rng, key: Option<Key>, locked: &[String]) -> (String, Vec<String>) {
    let n = 1 + (audace.clamp(0.0, 1.0) * 3.0).round() as usize;
    let mut out = src.to_string();
    let mut what = Vec::new();
    for _ in 0..n * 3 {
        if what.len() >= n {
            break;
        }
        let rows = steps::rows(&out);
        let ok: Vec<&steps::Row> = rows.iter().filter(|r| !locked.contains(&r.name) && bars_of(&r.pattern).is_some()).collect();
        if ok.is_empty() {
            break;
        }
        let row = ok[rng.below(ok.len())].clone();
        let Some((mut bars, seq)) = bars_of(&row.pattern) else { continue };
        let b = rng.below(bars.len());
        if let Some(w) = mutate_bar(&row.name, &mut bars[b], rng, key) {
            let w = if bars.len() > 1 { format!("{w}, mesure {}", b + 1) } else { w };
            out = steps::replace(&out, &row, &write_bars(&bars, seq));
            what.push(w);
        }
    }
    (out, what)
}

/// Un bloc du fichier : une ligne et ses lignes indentées qui suivent ; le nom de piste s'il y en a une.
struct Block {
    text: String,
    track: Option<String>,
}

fn blocks(src: &str) -> Vec<Block> {
    let rows = steps::rows(src);
    let mut out: Vec<Block> = Vec::new();
    let mut start = 0;
    for line in src.split_inclusive('\n') {
        let base = start;
        start += line.len();
        if line.starts_with([' ', '\t'])
            && !line.trim().is_empty()
            && let Some(b) = out.last_mut()
        {
            b.text.push_str(line);
            continue;
        }
        let track = rows.iter().find(|r| r.at.start >= base && r.at.start < start).map(|r| r.name.clone());
        out.push(Block { text: line.to_string(), track });
    }
    out
}

/// Hasard fixe pour un pas : le même pas bascule une seule fois pendant le morphing.
fn coin(seed: u64, name: &str, i: usize) -> f32 {
    let h = crate::lang::name_hash(name) ^ seed ^ (i as u64).wrapping_mul(0x2545_F491_4F6C_DD1D);
    Rng::new(h).f()
}

/// Les nombres d'une ligne de piste (après le motif) rapprochés de ceux de l'autre : `gain 0.8` → `gain 0.5`.
fn lerp_params(line: &str, other: &str, x: f32) -> String {
    let tail = |l: &str| l.rfind('"').map(|i| i + 1).unwrap_or(0);
    let (ta, tb) = (tail(line), tail(other));
    let ow: Vec<&str> = other[tb..].split_whitespace().collect();
    let mut words: Vec<String> = Vec::new();
    let aw: Vec<&str> = line[ta..].split_whitespace().collect();
    for (k, w) in aw.iter().enumerate() {
        let mut w = w.to_string();
        if k > 0
            && let Ok(a) = w.parse::<f32>()
            && let Some(p) = ow.iter().position(|o| *o == aw[k - 1])
            && let Some(b) = ow.get(p + 1).and_then(|v| v.parse::<f32>().ok())
        {
            let v = a + (b - a) * x;
            w = format!("{:.3}", v).trim_end_matches('0').trim_end_matches('.').to_string();
        }
        words.push(w);
    }
    if words.is_empty() {
        return line.to_string();
    }
    let nl = if line.ends_with('\n') { "\n" } else { "" };
    format!("{} {}{nl}", line[..ta].trim_end_matches(' '), words.join(" "))
}

/// Le motif à mi-chemin : chaque pas pris chez l'un ou chez l'autre (une fois basculé, il reste).
fn morph_pattern(name: &str, a: &str, b: &str, x: f32, seed: u64) -> Option<String> {
    let (ba, _) = bars_of(a)?;
    let (bb, _) = bars_of(b)?;
    let n = ba.len().max(bb.len());
    if n > 16 || ba.len().max(bb.len()) % ba.len().min(bb.len()) != 0 {
        return None;
    }
    let bars: Vec<Vec<Option<String>>> = (0..n)
        .map(|k| {
            let (sa, sb) = (&ba[k % ba.len()], &bb[k % bb.len()]);
            (0..STEPS).map(|i| if coin(seed, name, k * STEPS + i) < x { sb[i].clone() } else { sa[i].clone() }).collect()
        })
        .collect();
    let all_same = bars.iter().all(|b| *b == bars[0]);
    Some(if all_same { write_bars(&bars[..1], false) } else { write_bars(&bars, true) })
}

/// Un motif éclairci : chaque coup gardé si son tirage est sous `keep` (une piste qui entre ou qui part).
fn thin_pattern(name: &str, p: &str, keep: f32, seed: u64) -> Option<String> {
    let (bars, seq) = bars_of(p)?;
    let bars: Vec<Vec<Option<String>>> = bars
        .iter()
        .enumerate()
        .map(|(k, b)| b.iter().enumerate().map(|(i, s)| s.clone().filter(|_| coin(seed ^ 0xA5, name, k * STEPS + i) < keep)).collect())
        .collect();
    Some(write_bars(&bars, seq))
}

/// Le set à la fraction `x` (0 = `a`, 1 = `b`) du morphing de `a` vers `b` : les pistes des deux
/// sets se transforment pas à pas (et leurs réglages chiffrés glissent), celles de `a` seul
/// s'éclaircissent jusqu'à disparaître, celles de `b` seul apparaissent coup par coup. Le tempo
/// glisse ; un motif avancé, un son ou un synthé changent à mi-chemin.
///
/// Une piste verrouillée (`locked`) reste telle qu'elle est dans `a` du début à la fin, arrivée
/// comprise ; si `a` ne l'a pas, elle n'entre pas.
pub fn morph(a: &str, b: &str, x: f32, seed: u64, locked: &[String]) -> String {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return a.to_string();
    }
    if x >= 1.0 && locked.is_empty() {
        return b.to_string();
    }
    let (ba, bb) = (blocks(a), blocks(b));
    let is_locked = |name: &str| locked.iter().any(|l| l == name);
    // Un bloc entier, sur sa propre ligne même s'il fermait son fichier sans retour à la ligne.
    let push = |out: &mut String, text: &str| {
        if !out.ends_with('\n') && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(text);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    };
    if x >= 1.0 {
        // L'arrivée : le set de `b`, avec les pistes verrouillées de `a` à leur place.
        let mut out = String::new();
        for k in bb.iter() {
            match k.track.as_deref().filter(|n| is_locked(n)) {
                Some(name) => {
                    if let Some(j) = ba.iter().position(|q| q.track.as_deref() == Some(name)) {
                        push(&mut out, &ba[j].text);
                    }
                }
                None => out.push_str(&k.text),
            }
        }
        for k in ba.iter() {
            if let Some(name) = k.track.as_deref()
                && is_locked(name)
                && !bb.iter().any(|q| q.track.as_deref() == Some(name))
            {
                push(&mut out, &k.text);
            }
        }
        return out;
    }
    let (main, other) = if x < 0.5 { (&ba, &bb) } else { (&bb, &ba) };
    let find = |v: &[Block], name: &str| v.iter().position(|k| k.track.as_deref() == Some(name));
    let bpm = |v: &[Block]| v.iter().find_map(|k| k.text.trim().strip_prefix("bpm ").and_then(|r| r.split_whitespace().next()?.parse::<f32>().ok()));
    let mut out = String::new();
    for k in main.iter() {
        let line = &k.text;
        if line.trim_start().starts_with("bpm ")
            && !line.starts_with([' ', '\t'])
            && let (Some(p), Some(q)) = (bpm(&ba), bpm(&bb))
        {
            out.push_str(&format!("bpm {}\n", format!("{:.2}", p + (q - p) * x).trim_end_matches('0').trim_end_matches('.')));
            continue;
        }
        let Some(name) = &k.track else {
            out.push_str(line);
            continue;
        };
        if is_locked(name) {
            if let Some(j) = find(&ba, name) {
                push(&mut out, &ba[j].text);
            }
            continue;
        }
        let rows = steps::rows(line);
        let Some(row) = rows.first() else {
            out.push_str(line);
            continue;
        };
        match find(other, name) {
            Some(j) => {
                // Dans les deux : le motif se transforme, les réglages glissent.
                let orow = steps::rows(&other[j].text).into_iter().next();
                let (pa, pb) = if x < 0.5 { (row.pattern.clone(), orow.as_ref().map(|r| r.pattern.clone())) } else { (orow.as_ref().map(|r| r.pattern.clone()).unwrap_or_default(), Some(row.pattern.clone())) };
                let mut text = line.clone();
                if let Some(pb) = pb
                    && let Some(p) = morph_pattern(name, &pa, &pb, x, seed)
                {
                    text = steps::replace(&text, row, &p);
                }
                let first_end = text.find('\n').map(|i| i + 1).unwrap_or(text.len());
                let (first, rest) = text.split_at(first_end);
                let ofirst = other[j].text.lines().next().unwrap_or("");
                let t = if x < 0.5 { x } else { 1.0 - x };
                out.push_str(&lerp_params(first, ofirst, t));
                out.push_str(rest);
            }
            None => {
                // D'un seul côté : il part (côté `a`) ou il arrive (côté `b`), coup par coup.
                let keep = if x < 0.5 { 1.0 - x } else { x };
                match thin_pattern(name, &row.pattern, keep, seed) {
                    Some(p) => out.push_str(&steps::replace(line, row, &p)),
                    None => out.push_str(line),
                }
            }
        }
    }
    // Les pistes de l'autre côté qui n'y sont pas encore (ou plus) : éclaircies.
    for k in other.iter() {
        let Some(name) = &k.track else { continue };
        if find(main, name).is_some() {
            continue;
        }
        if is_locked(name) {
            // Verrouillée et seulement dans `a` : elle reste entière ; seulement dans `b` : elle n'entre pas.
            if x >= 0.5 {
                push(&mut out, &k.text);
            }
            continue;
        }
        let keep = if x < 0.5 { x } else { 1.0 - x };
        let Some(row) = steps::rows(&k.text).into_iter().next() else { continue };
        if let Some(p) = thin_pattern(name, &row.pattern, keep, seed) {
            if !out.ends_with('\n') && !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&steps::replace(&k.text, &row, &p));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: &str = "bpm 124\n// mon set\nkick \"bd*4\" gain 0.9\nhats \"hh*8\" gain 0.4 hpf 7000\nbass saw \"<[c2 ~ c2 ~] [eb2 ~ ~ g2]>\" lpf 600\nfx \"bd(3,8)\"\n";

    #[test]
    fn notes_lues() {
        assert_eq!(note_midi("c4"), Some(60));
        assert_eq!(note_midi("eb2"), Some(39));
        assert_eq!(note_midi("f#1"), Some(30));
        assert_eq!(note_midi("bd"), None);
        assert_eq!(note_midi("a3'min"), None);
        assert_eq!(note_midi("b"), None);
    }

    #[test]
    fn variations_autour_du_set() {
        let key = Key::from_camelot("5A"); // do mineur
        let mut seen_change = 0;
        for seed in 0..40 {
            let mut rng = Rng::new(seed);
            let (out, what) = mutate(SET, 0.6, &mut rng, key, &[]);
            assert!(crate::lang::parse(&out, Default::default()).is_ok(), "{out}");
            assert!(out.contains("fx \"bd(3,8)\""), "un motif avancé n'est pas touché");
            assert!(out.starts_with("bpm 124\n// mon set\n"));
            let rows = steps::rows(&out);
            let kick = steps::to_steps(&rows[0].pattern).unwrap();
            assert!([0, 4, 8, 12].iter().all(|&i| kick[i].is_some()), "le kick garde ses temps : {}", rows[0].pattern);
            // Les notes restent dans la gamme de do mineur.
            for t in rows[2].pattern.split(|c: char| c.is_whitespace() || "[]<>".contains(c)) {
                if let Some(m) = note_midi(t) {
                    assert!(key.unwrap().scale().iter().any(|d| (m - d).rem_euclid(12) == 0), "{t} hors gamme");
                }
            }
            if out != SET {
                seen_change += 1;
                assert!(!what.is_empty() && what.len() <= 3, "{what:?}");
            }
        }
        assert!(seen_change >= 35, "presque toujours un changement : {seen_change}");
        // Rejouable : même graine, même variation.
        assert_eq!(mutate(SET, 0.6, &mut Rng::new(7), key, &[]).0, mutate(SET, 0.6, &mut Rng::new(7), key, &[]).0);
        // Pistes verrouillées : jamais touchées, les autres continuent de varier.
        let locked = ["kick".to_string(), "bass".to_string()];
        let mut touched = 0;
        for seed in 0..40 {
            let (out, what) = mutate(SET, 1.0, &mut Rng::new(seed), key, &locked);
            assert!(out.contains("kick \"bd*4\" gain 0.9\n") && out.contains("bass saw \"<[c2 ~ c2 ~] [eb2 ~ ~ g2]>\" lpf 600\n"), "{out}");
            assert!(what.iter().all(|w| !w.contains("kick") && !w.contains("bass")), "{what:?}");
            touched += (out != SET) as usize;
        }
        assert!(touched >= 35, "les charlestons varient toujours : {touched}");
        // Tout ce qui peut varier est verrouillé : rien ne change.
        let all = ["kick".to_string(), "bass".to_string(), "hats".to_string()];
        assert_eq!(mutate(SET, 1.0, &mut Rng::new(3), key, &all), (SET.to_string(), Vec::new()));
    }

    #[test]
    fn morphing_pas_a_pas() {
        let a = "bpm 120\nkick \"bd*4\" gain 1\nhats \"hh*8\" gain 0.4\n";
        let b = "bpm 130\nkick \"bd ~ ~ bd ~ ~ bd ~\" gain 0.6\nclap \"~ cp ~ cp\" gain 0.5\n";
        assert_eq!(morph(a, b, 0.0, 1, &[]), a);
        assert_eq!(morph(a, b, 1.0, 1, &[]), b);
        let mid = morph(a, b, 0.5, 1, &[]);
        assert!(mid.starts_with("bpm 125\n"), "{mid}");
        assert!(crate::lang::parse(&mid, Default::default()).is_ok(), "{mid}");
        assert!(mid.contains("gain 0.8"), "gain du kick à mi-chemin : {mid}");
        // Un pas qui a basculé ne revient pas : le nombre de pas pris à B ne fait que monter.
        let from_b = |x: f32| {
            let m = morph(a, b, x, 3, &[]);
            let r = steps::rows(&m);
            let k = steps::to_steps(&r.iter().find(|r| r.name == "kick").unwrap().pattern).unwrap();
            let kb = steps::to_steps("bd ~ ~ bd ~ ~ bd ~").unwrap();
            let ka = steps::to_steps("bd*4").unwrap();
            (0..16).filter(|&i| k[i] == kb[i] && k[i] != ka[i]).count()
        };
        let counts: Vec<usize> = [0.1, 0.3, 0.6, 0.9].iter().map(|x| from_b(*x)).collect();
        assert!(counts.windows(2).all(|w| w[0] <= w[1]), "{counts:?}");
        // Les charlestons (A seul) s'éclaircissent, le clap (B seul) arrive.
        let hits = |src: &str, name: &str| steps::rows(src).iter().find(|r| r.name == name).and_then(|r| steps::to_steps(&r.pattern)).map_or(0, |s| s.iter().flatten().count());
        assert!(hits(&morph(a, b, 0.2, 5, &[]), "hats") >= hits(&morph(a, b, 0.8, 5, &[]), "hats"));
        assert!(hits(&morph(a, b, 0.2, 5, &[]), "clap") <= hits(&morph(a, b, 0.8, 5, &[]), "clap"));
    }

    #[test]
    fn morphing_avec_pistes_verrouillees() {
        // Le dernier bloc de `a` n'a pas de retour à la ligne : il ne doit pas se coller au suivant.
        let a = "bpm 120
kick \"bd*4\" gain 1
hats \"hh*8\" gain 0.4
  hpf 7000";
        let b = "bpm 130
kick \"bd ~ ~ bd ~ ~ bd ~\" gain 0.6
clap \"~ cp ~ cp\" gain 0.5
bass saw \"c2*4\"
";
        let lock = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Le kick (dans les deux) et les charlestons (dans A seul) verrouillés : intacts à chaque pas.
        let l = lock(&["kick", "hats"]);
        for x in [0.1, 0.3, 0.5, 0.7, 0.9, 1.0] {
            let m = morph(a, b, x, 3, &l);
            assert!(crate::lang::parse(&m, Default::default()).is_ok(), "x = {x} :\n{m}");
            assert!(m.contains("kick \"bd*4\" gain 1\n"), "x = {x} : le kick ne bouge pas\n{m}");
            assert!(m.contains("hats \"hh*8\" gain 0.4\n  hpf 7000\n"), "x = {x} : les charlestons restent entiers, avec leur suite\n{m}");
            assert_eq!(m.matches("kick ").count(), 1, "x = {x} : une seule piste kick\n{m}");
            assert_eq!(m.matches("hats ").count(), 1, "x = {x}\n{m}");
        }
        // À l'arrivée : le set de B, sauf les pistes verrouillées.
        let end = morph(a, b, 1.0, 3, &l);
        assert!(end.starts_with("bpm 130\n") && end.contains("clap \"~ cp ~ cp\" gain 0.5\n") && end.contains("bass saw \"c2*4\"\n"), "{end}");
        assert!(!end.contains("gain 0.6"), "{end}");
        // Une piste verrouillée que A n'a pas n'entre pas ; les autres arrivent comme d'habitude.
        let l = lock(&["clap"]);
        for x in [0.2, 0.6, 1.0] {
            let m = morph(a, b, x, 3, &l);
            assert!(!m.contains("clap"), "x = {x}\n{m}");
        }
        assert!(morph(a, b, 1.0, 3, &l).contains("bass saw") && !morph(a, b, 1.0, 3, &l).contains("hats"));
        // Sans verrou, rien ne change par rapport à avant.
        assert_eq!(morph(a, b, 1.0, 3, &[]), b);
    }
}
