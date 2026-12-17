//! Jouer au clavier MIDI : les notes jouées s'entendent tout de suite et, en enregistrement,
//! s'écrivent dans une piste du set `.dj`, quantifiées à la double-croche, sur une boucle de
//! N mesures (comme un looper, mais ce qui reste est du code).
//!
//! Une prise est une liste de coups (pas, note, longueur en pas). À chaque tour de boucle, Platine
//! réécrit le motif de la piste avec tout ce qui a été joué depuis le début : le tour suivant le
//! rejoue, et on peut rejouer par-dessus.

use crate::remix::note_name;

/// Un coup enregistré : au pas `step` de la boucle (double-croches), la note MIDI `key`, tenue `len` pas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub step: usize,
    pub key: i32,
    pub len: usize,
}

/// Une prise sur une boucle de `bars` mesures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Take {
    pub bars: u32,
    pub hits: Vec<Hit>,
}

/// Le pas (dans la boucle) le plus proche d'une position du maître (en mesures) : une note jouée
/// un peu en avance tombe sur le pas qui suit, même s'il est au tour suivant.
pub fn step_at(pos: f64, start: f64, bars: u32) -> usize {
    let n = bars.max(1) as i64 * 16;
    (((pos - start) * 16.0).round() as i64).rem_euclid(n) as usize
}

/// Longueur (en pas, au moins 1) d'une note tenue de `from` à `to` (positions en mesures).
pub fn len_between(from: f64, to: f64) -> usize {
    (((to - from) * 16.0).round() as i64).max(1) as usize
}

impl Take {
    pub fn new(bars: u32) -> Take {
        Take { bars: bars.clamp(1, 16), hits: Vec::new() }
    }

    fn steps(&self) -> usize {
        self.bars as usize * 16
    }

    /// Ajoute un coup ; rend son pas (pour lui donner sa longueur quand la note est relâchée).
    /// Une même note rejouée sur le même pas remplace l'ancienne.
    pub fn push(&mut self, step: usize, key: i32) -> usize {
        let step = step % self.steps();
        self.hits.retain(|h| !(h.step == step && h.key == key));
        self.hits.push(Hit { step, key, len: 1 });
        step
    }

    /// La longueur du coup `key` joué au pas `step` (bornée à la fin de la boucle).
    pub fn set_len(&mut self, step: usize, key: i32, len: usize) {
        let room = self.steps();
        if let Some(h) = self.hits.iter_mut().find(|h| h.step == step && h.key == key) {
            h.len = len.clamp(1, room - h.step);
        }
    }

    pub fn notes(&self) -> usize {
        self.hits.len()
    }

    /// Le motif de la prise. `drum` : piste de batterie ou de sample, chaque coup joue ce son
    /// (la longueur ne compte pas) ; sinon des notes, tenues avec `_`, et les notes jouées
    /// ensemble en accord `[c4,e4,g4]`.
    pub fn pattern(&self, drum: Option<&str>) -> String {
        let n = self.steps();
        let bars = self.bars as usize;
        let mut starts: Vec<Vec<&Hit>> = vec![Vec::new(); n];
        for h in &self.hits {
            starts[h.step].push(h);
        }
        if let Some(sound) = drum {
            let steps: Vec<Option<String>> = starts.iter().map(|v| (!v.is_empty()).then(|| sound.to_string())).collect();
            return crate::remix::lane(&steps, bars);
        }
        let mut steps: Vec<Option<String>> = vec![None; n];
        let mut held_until = 0usize;
        for i in 0..n {
            let mut here: Vec<&Hit> = starts[i].clone();
            if here.is_empty() {
                // Tenue de la note d'avant, mais jamais par-dessus un début de mesure (un motif
                // de plusieurs mesures s'écrit mesure par mesure).
                if i < held_until && i % 16 != 0 {
                    steps[i] = Some("_".into());
                }
                continue;
            }
            here.sort_by_key(|h| h.key);
            here.dedup_by_key(|h| h.key);
            let names: Vec<String> = here.iter().map(|h| note_name(h.key)).collect();
            steps[i] = Some(if names.len() == 1 { names[0].clone() } else { format!("[{}]", names.join(",")) });
            held_until = i + here.iter().map(|h| h.len).max().unwrap_or(1);
        }
        // Une note tenue à travers une barre de mesure reprend son nom en début de mesure.
        for b in 1..bars {
            let i = b * 16;
            if steps[i].is_none() && i < n {
                let prev = (0..i).rev().find_map(|k| steps[k].as_ref().filter(|s| *s != "_").map(|s| (k, s.clone())));
                if let Some((k, s)) = prev {
                    let len = starts[k].iter().map(|h| h.len).max().unwrap_or(1);
                    if k + len > i {
                        steps[i] = Some(s);
                    }
                }
            }
        }
        crate::remix::lane_with(&steps, bars, crate::remix::held_bar)
    }
}

/// Un message MIDI de note : (note, vélocité 0..1, enfoncée). Un Note On à vélocité 0 est un relâché.
pub fn note_msg(msg: &[u8]) -> Option<(u8, f32, bool)> {
    match msg {
        [s, k, v, ..] if s & 0xF0 == 0x90 => Some((*k, *v as f32 / 127.0, *v > 0)),
        [s, k, _, ..] if s & 0xF0 == 0x80 => Some((*k, 0.0, false)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantification_et_longueurs() {
        // Boucle de 2 mesures qui commence à la mesure 10 du maître.
        assert_eq!(step_at(10.0, 10.0, 2), 0);
        assert_eq!(step_at(10.0 + 4.0 / 16.0 + 0.01, 10.0, 2), 4, "un peu en retard : le pas d'avant");
        assert_eq!(step_at(10.0 + 3.6 / 16.0, 10.0, 2), 4, "un peu en avance : le pas qui suit");
        assert_eq!(step_at(11.999, 10.0, 2), 0, "juste avant la fin : le début du tour suivant");
        assert_eq!(step_at(13.25, 10.0, 2), 20, "deuxième tour, mesure 2, 2e temps");
        assert_eq!(len_between(1.0, 1.0 + 3.8 / 16.0), 4);
        assert_eq!(len_between(1.0, 1.001), 1);
    }

    #[test]
    fn prises_en_motifs() {
        let mut t = Take::new(1);
        for (s, k, l) in [(0, 60, 2), (4, 63, 2), (8, 67, 6)] {
            let i = t.push(s, k);
            t.set_len(i, k, l);
        }
        assert_eq!(t.pattern(None), "c4 ~ eb4 ~ g4 _ _ ~", "en croches : la division la plus simple");
        // Notes de 4 pas : la division se simplifie.
        let mut t = Take::new(1);
        for (s, k) in [(0, 60), (4, 62), (8, 64), (12, 65)] {
            let i = t.push(s, k);
            t.set_len(i, k, 4);
        }
        assert_eq!(t.pattern(None), "c4 d4 e4 f4");
        // Accord tenu une mesure entière.
        let mut t = Take::new(1);
        for k in [67, 60, 64] {
            let i = t.push(0, k);
            t.set_len(i, k, 16);
        }
        assert_eq!(t.pattern(None), "[c4,e4,g4]");
        // Deux mesures : la note tenue au-delà de la barre reprend son nom.
        let mut t = Take::new(2);
        let i = t.push(12, 57);
        t.set_len(i, 57, 8);
        assert_eq!(t.pattern(None), "<[~ ~ ~ a3] [a3 ~ ~ ~]>");
        // Batterie : les coups seulement.
        let mut t = Take::new(1);
        for s in [0, 4, 8, 12] {
            t.push(s, 36);
        }
        assert_eq!(t.pattern(Some("bd")), "bd*4");
        // Rejouée au même pas : pas de doublon ; une longueur ne dépasse pas la boucle.
        let mut t = Take::new(1);
        t.push(15, 60);
        let i = t.push(15, 60);
        t.set_len(i, 60, 9);
        assert_eq!(t.hits, vec![Hit { step: 15, key: 60, len: 1 }]);
        assert_eq!(note_msg(&[0x90, 60, 100]), Some((60, 100.0 / 127.0, true)));
        assert_eq!(note_msg(&[0x91, 60, 0]), Some((60, 0.0, false)));
        assert_eq!(note_msg(&[0x80, 61, 40]), Some((61, 0.0, false)));
        assert_eq!(note_msg(&[0xB0, 7, 100]), None);
    }
}
