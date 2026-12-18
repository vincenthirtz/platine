//! `platine bench` : le coût du moteur audio, mesuré sans carte son.
//!
//! Chaque scénario charge le moteur comme en soirée, puis calcule des blocs de 512 images à 48 kHz
//! (10,7 ms de son). Pour chaque bloc on mesure le temps de calcul : la moyenne, le 99e centile et
//! le pire, rapportés au temps du bloc (100 % = décrochage). Rien n'est écrit sur le disque.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::engine::{Cmd, DeckOp, Engine, MFX, Shared};
use crate::media::Audio;
use crate::player::Player;
use crate::samples::SampleBank;

const SR: f32 = 48000.0;
const BLOCK: usize = 512;

/// Un résultat : temps de calcul d'un bloc (µs) et part du temps réel.
pub struct Mesure {
    pub nom: &'static str,
    pub moyenne_us: f64,
    pub p99_us: f64,
    pub pire_us: f64,
    pub budget_us: f64,
}

impl Mesure {
    pub fn charge(&self) -> f64 {
        self.moyenne_us / self.budget_us
    }
}

/// Un morceau synthétique (bruit filtré et clics sur les temps), à 44,1 kHz pour exercer le rééchantillonnage.
fn morceau(bpm: f64, secs: f64, seed: u32) -> Box<Player> {
    Box::new(Player::new(son(bpm, secs, seed), bpm, 0.0, 0.0))
}

/// Le son d'un morceau synthétique (voir `morceau`).
pub(crate) fn son(bpm: f64, secs: f64, seed: u32) -> Arc<Audio> {
    let sr = 44100.0;
    let n = (secs * sr) as usize;
    let mut data = vec![0f32; n * 2];
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    let mut lp = 0.0f32;
    let beat = (60.0 / bpm * sr) as usize;
    for i in 0..n {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let w = (x as f32 / u32::MAX as f32) * 2.0 - 1.0;
        lp += 0.05 * (w - lp);
        let k = i % beat;
        let click = if k < 600 { (k as f32 * 0.02).sin() * (1.0 - k as f32 / 600.0) } else { 0.0 };
        let v = 0.3 * lp + 0.6 * click;
        data[i * 2] = v;
        data[i * 2 + 1] = v * 0.9;
    }
    Arc::new(Audio { data, sr: sr as f32 })
}

pub(crate) fn set(src: &str) -> Box<crate::lang::Set> {
    Box::new(crate::lang::parse(src, Arc::new(SampleBank::default())).expect("set du banc d'essai"))
}

pub(crate) const SET_DENSE: &str = "bpm 126
kick \"bd*4\" gain 1.1
hats \"[~ hh]*4\" gain 0.6 hpf 6000
oh \"~ oh ~ oh\" cut 1
clap \"~ cp ~ cp\" verb 0.3
perc \"rim(5,16)\" delay 0.3
bass saw \"c2 ~ eb2 [g1 c2]\" lpf sin 300 3000 8 res 0.6 env 0.5 duck kick 0.8
lead pluck \"<c4 eb4 g4 bb4>*8\" delay 0.4 verb 0.3
pad supersaw \"<c3'min7 ab2'maj7>\" att 0.2 rel 1.5 verb 0.5 chorus 0.5
";

const SET_VOIX: &str = "bpm 126
pad supersaw \"c3'min9*16\" att 0.01 rel 3 verb 0.4 chorus 0.6 phaser 0.4
bells fm \"[c5 eb5 g5 bb5]*8\" rel 2 delay 0.4
";

/// La préparation du moteur pour un scénario.
type Prep = Box<dyn Fn(&mut Engine)>;

/// Les scénarios : (nom, préparation du moteur).
fn scenarios() -> Vec<(&'static str, Prep)> {
    vec![
        ("moteur au repos", Box::new(|_e: &mut Engine| {})),
        ("set dense (8 pistes, sidechain, LFO)", Box::new(|e: &mut Engine| e.handle(Cmd::Load { deck: 0, set: set(SET_DENSE) }))),
        ("64 voix (supersaw, fm, longues queues)", Box::new(|e: &mut Engine| e.handle(Cmd::Load { deck: 0, set: set(SET_VOIX) }))),
        (
            "4 decks audio, sync + keylock",
            Box::new(|e: &mut Engine| {
                for (d, bpm) in [(0, 124.0), (1, 126.0), (2, 122.0), (3, 128.0)] {
                    e.handle(Cmd::LoadPlayer { deck: d, player: morceau(bpm, 90.0, d as u32 + 1) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Sync(true) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Keylock(true) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Toggle });
                }
            }),
        ),
        (
            "soirée chargée : 2 decks keylock + set dense + 5 effets master",
            Box::new(|e: &mut Engine| {
                for (d, bpm) in [(0, 124.0), (1, 127.0)] {
                    e.handle(Cmd::LoadPlayer { deck: d, player: morceau(bpm, 90.0, d as u32 + 7) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Sync(true) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Keylock(true) });
                    e.handle(Cmd::Deck { deck: d, op: DeckOp::Toggle });
                }
                e.handle(Cmd::Load { deck: 2, set: set(SET_DENSE) });
                for (slot, (_, beats)) in MFX.iter().enumerate() {
                    e.handle(Cmd::MasterFx { slot, on: true, amt: 0.5, beats: *beats });
                }
            }),
        ),
    ]
}

/// Mesure un scénario pendant `secs` secondes de son (après 2 s de mise en route).
fn mesurer(nom: &'static str, prep: &dyn Fn(&mut Engine), secs: f64) -> Mesure {
    let shared = Arc::new(Shared::new());
    let mut e = Engine::new(SR, shared, None, None);
    prep(&mut e);
    let mut buf = vec![0f32; BLOCK * 2];
    let blocs = (secs * SR as f64 / BLOCK as f64).ceil() as usize;
    for _ in 0..(2.0 * SR as f64 / BLOCK as f64) as usize {
        e.process(&mut buf);
    }
    let mut t: Vec<Duration> = Vec::with_capacity(blocs);
    for _ in 0..blocs {
        let t0 = Instant::now();
        e.process(&mut buf);
        t.push(t0.elapsed());
        std::hint::black_box(&buf);
    }
    t.sort_unstable();
    let us = |d: Duration| d.as_secs_f64() * 1e6;
    Mesure {
        nom,
        moyenne_us: t.iter().map(|d| us(*d)).sum::<f64>() / t.len().max(1) as f64,
        p99_us: us(t[(t.len() * 99 / 100).min(t.len() - 1)]),
        pire_us: us(*t.last().unwrap_or(&Duration::ZERO)),
        budget_us: BLOCK as f64 / SR as f64 * 1e6,
    }
}

/// Les scénarios dont le nom contient `filtre` (tous si vide).
pub fn mesures(secs: f64, filtre: &str) -> Vec<Mesure> {
    scenarios().iter().filter(|(nom, _)| nom.contains(filtre)).map(|(nom, prep)| mesurer(nom, prep.as_ref(), secs)).collect()
}

/// `platine bench [secondes] [filtre]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let secs = args.iter().find_map(|s| s.parse::<f64>().ok()).unwrap_or(20.0).clamp(1.0, 600.0);
    let filtre = args.iter().find(|s| s.parse::<f64>().is_err()).map_or("", String::as_str);
    if cfg!(debug_assertions) {
        println!("⚠ binaire de débogage : les chiffres seront 10 à 50 fois trop hauts (cargo run --release -- bench)\n");
    }
    println!("Banc d'essai du moteur : blocs de {BLOCK} images à {} Hz ({:.1} ms de son), {secs} s par scénario\n", SR, BLOCK as f64 / SR as f64 * 1e3);
    println!("{:<62} {:>9} {:>9} {:>9} {:>8}", "scénario", "moyenne", "99 %", "pire", "charge");
    for m in mesures(secs, filtre) {
        println!(
            "{:<62} {:>7.0}µs {:>7.0}µs {:>7.0}µs {:>7.1}%{}",
            m.nom,
            m.moyenne_us,
            m.p99_us,
            m.pire_us,
            m.charge() * 100.0,
            if m.pire_us > m.budget_us { "  ⚠ un bloc a dépassé son temps" } else { "" }
        );
    }
    println!("\ncharge = temps moyen de calcul / durée du bloc. Au-delà de ~50 %, le système n'a plus de marge.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banc_d_essai_tourne() {
        let _cpu = crate::heavy_test();
        // Une demi-seconde par scénario : vérifie qu'ils tournent et produisent du son, pas la vitesse.
        let ms = mesures(0.5, "");
        assert_eq!(ms.len(), 5);
        assert!(ms.iter().all(|m| m.moyenne_us > 0.0 && m.p99_us <= m.pire_us));
        // Chaque scénario chargé fait vraiment du son.
        for (nom, prep) in scenarios().iter().skip(1) {
            let mut e = Engine::new(SR, Arc::new(Shared::new()), None, None);
            prep(&mut e);
            let mut buf = vec![0f32; BLOCK * 2];
            let mut energy = 0.0f32;
            for _ in 0..200 {
                e.process(&mut buf);
                energy += buf.iter().map(|x| x * x).sum::<f32>();
            }
            assert!(energy > 0.1, "{nom} : silence");
        }
    }
}
