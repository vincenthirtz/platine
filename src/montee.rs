//! La montée codée avant un drop : un set `.dj` de `bars` mesures de montée, plus la mesure du
//! drop (le crash), écrit pour que sa première mesure tombe sur le départ choisi. Caisse claire
//! qui se resserre (noires, croches, doubles), riser qui monte, et un temps de silence juste
//! avant le drop.

/// Une suite `<…>` d'une valeur par mesure, tournée pour que la valeur 0 tombe sur la mesure du
/// maître `start` (les motifs `<…>` suivent les mesures du maître).
fn seq(vals: &[String], start: i64) -> String {
    let n = vals.len() as i64;
    let v: Vec<&str> = (0..n).map(|j| vals[(j - start).rem_euclid(n) as usize].as_str()).collect();
    format!("<{}>", v.join(" "))
}

/// La caisse claire d'une mesure de montée (`k` sur `bars`) : de plus en plus serrée, et la
/// dernière mesure s'arrête un temps avant le drop.
fn snare_bar(k: u32, bars: u32) -> String {
    let last = k + 1 == bars;
    let t = (k + 1) as f32 / bars as f32;
    let per = if t <= 0.25 && bars >= 4 {
        4
    } else if t <= 0.5 {
        8
    } else {
        16
    };
    if last {
        // 12 doubles-croches, puis le silence du dernier temps.
        let mut s: Vec<&str> = vec!["sn"; 12];
        s.extend(["~"; 4]);
        return format!("[{}]", s.join(" "));
    }
    format!("sn*{per}")
}

/// Le set de la montée : `bars` mesures (2 à 16) à partir de la mesure du maître `start`, le
/// drop sur la mesure `start + bars`. `name` : le morceau, pour l'en-tête.
pub fn build_dj(bars: u32, start: i64, bpm: f64, name: &str) -> String {
    let bars = bars.clamp(2, 16);
    let n = bars as usize + 1;
    let snare: Vec<String> = (0..bars).map(|k| snare_bar(k, bars)).chain(["~".to_string()]).collect();
    let sgain: Vec<String> = (0..n).map(|k| if k < bars as usize { format!("{:.2}", 0.3 + 0.6 * k as f32 / (bars - 1) as f32) } else { "0".into() }).collect();
    // Le riser : une note tenue par mesure, une quinte puis une quarte plus haut à chaque fois,
    // filtre qui s'ouvre ; muet sur la mesure du drop.
    const STEPS: [i32; 2] = [7, 5];
    let mut m = 48;
    let mut notes = Vec::new();
    for k in 0..bars {
        notes.push(crate::remix::note_name(m));
        m += STEPS[k as usize % 2];
        if m > 84 {
            m -= 12;
        }
    }
    notes.push("~".into());
    let lpf: Vec<String> = (0..n).map(|k| format!("{}", (600.0 * 2f32.powf(4.0 * k as f32 / bars as f32)).round())).collect();
    let rgain: Vec<String> = (0..n).map(|k| if k < bars as usize { format!("{:.2}", 0.05 + 0.15 * k as f32 / (bars - 1) as f32) } else { "0".into() }).collect();
    // Le crash et un coup de grosse caisse sur le « 1 » du drop.
    let crash: Vec<String> = (0..n).map(|k| if k == bars as usize { "cy".into() } else { "~".into() }).collect();
    let boom: Vec<String> = (0..n).map(|k| if k == bars as usize { "808".into() } else { "~".into() }).collect();
    format!(
        "// Montée codée par Platine : {bars} mesures avant le drop de « {name} », puis le crash du drop.\n\
         // Caisse claire qui se resserre, riser qui monte, un temps de silence avant le drop.\n\
         // Les <…> donnent une valeur par mesure, calées sur la mesure où la montée commence.\n\
         bpm {bpm:.2}\n\n\
         roll   \"{}\"  gain {}  hpf 180 verb 0.15\n\
         riser  supersaw \"{}\"  att 0.6 sus 1 rel 0.05 lpf {} res 0.3 chorus 0.5 verb 0.3 gain {}\n\
         crash  \"{}\"  gain 0.8 verb 0.3\n\
         boom   \"{}\"  gain 0.9\n",
        seq(&snare, start),
        seq(&sgain, start),
        seq(&notes, start),
        seq(&lpf, start),
        seq(&rgain, start),
        seq(&crash, start),
        seq(&boom, start),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La valeur de la suite `<…>` jouée à la mesure du maître `bar`.
    fn at(seq: &str, bar: i64) -> String {
        let inner = seq.trim().trim_start_matches('<').trim_end_matches('>');
        let mut v = Vec::new();
        let (mut depth, mut cur) = (0, String::new());
        for c in inner.chars() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                ' ' if depth == 0 => {
                    v.push(std::mem::take(&mut cur));
                    continue;
                }
                _ => {}
            }
            cur.push(c);
        }
        v.push(cur);
        v[bar.rem_euclid(v.len() as i64) as usize].clone()
    }

    #[test]
    fn montee_calee_sur_le_drop() {
        // Montée de 4 mesures à partir de la mesure 13 du maître : le drop tombe mesure 17.
        let src = build_dj(4, 13, 128.0, "Morceau");
        let set = crate::lang::parse(&src, Default::default());
        assert!(set.is_ok(), "{src}\n{:?}", set.err());
        let rows = crate::steps::rows(&src);
        let roll = &rows.iter().find(|r| r.name == "roll").unwrap().pattern;
        assert_eq!(at(roll, 13), "sn*4", "première mesure : noires");
        assert_eq!(at(roll, 14), "sn*8");
        assert_eq!(at(roll, 15), "sn*16");
        assert_eq!(at(roll, 16), "[sn sn sn sn sn sn sn sn sn sn sn sn ~ ~ ~ ~]", "dernière : silence du dernier temps");
        assert_eq!(at(roll, 17), "~", "le drop : plus de caisse claire");
        let crash = &rows.iter().find(|r| r.name == "crash").unwrap().pattern;
        assert_eq!(at(crash, 17), "cy");
        assert_eq!(at(crash, 16), "~");
        let riser = &rows.iter().find(|r| r.name == "riser").unwrap().pattern;
        assert_eq!((at(riser, 13), at(riser, 14), at(riser, 17)), ("c3".into(), "g3".into(), "~".into()));
        // Le gain de la caisse claire monte mesure après mesure.
        let line = src.lines().find(|l| l.starts_with("roll")).unwrap();
        let g = line.split("gain ").nth(1).unwrap().split("  ").next().unwrap();
        let vals: Vec<f32> = (13..17).map(|b| at(g, b).parse().unwrap()).collect();
        assert!(vals.windows(2).all(|w| w[0] < w[1]), "{vals:?}");
        // Deux mesures seulement : croches, puis la dernière.
        let short = build_dj(2, 0, 124.0, "x");
        let r = crate::steps::rows(&short);
        assert_eq!(at(&r[0].pattern, 0), "sn*8");
    }
}
