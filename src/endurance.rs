//! `platine endurance [heures]` : une soirée entière simulée, sans carte son.
//!
//! Le moteur calcule tout le son d'une soirée (6 h par défaut), bloc par bloc, aussi vite que la
//! machine le permet. Un scénario se répète toutes les 32 mesures, comme le ferait quelqu'un qui
//! joue : un morceau entre sur l'autre deck, transition datée, l'ancien sort, le code du set est
//! remplacé, écho, reverse, roll, beat repeat, freeze, note au clavier, capture d'un pad, filtre, boucle.
//!
//! Ce qu'on vérifie, et qu'un test court ne peut pas voir :
//! - le son reste sain (aucun échantillon infini ou « NaN », jamais au-delà du plein niveau) ;
//! - le tempo ne dérive pas (la position après des heures est celle du calcul exact, à moins d'un
//!   millionième près : cent fois mieux que l'horloge d'une carte son) ;
//! - le niveau sonore de la dernière tranche est celui de la première (rien ne s'éteint ni ne gonfle) ;
//! - la mémoire ne grossit pas ;
//! - le calcul d'un bloc ne ralentit pas, et sa pointe (le pire bloc qui revient à chaque cycle)
//!   reste sous la moitié de la durée d'un bloc ;
//! - le fil audio n'alloue ni ne libère de mémoire (compté par `alloc`) ;
//! - aucune action datée, aucun coup, aucun objet n'est perdu en route.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use crate::alloc;
use crate::bench::{SET_DENSE, set, son};
use crate::engine::{Cmd, DIAGS, DeckOp, Diag, Engine, Garbage, Notice, Shared, Timed};
use crate::lang::{MAX_TRACKS, Value};
use crate::media::Audio;
use crate::player::Player;

const SR: f32 = 48000.0;
const BLOCK: usize = 512;
const BPM: f64 = 126.0;
/// Pas du scénario par cycle (un pas = une mesure dans la vraie simulation).
const STEPS: i64 = 32;

/// Un bloc « lent » : cinq fois le coût ordinaire du scénario, encore loin de la durée du bloc (10 667 µs).
const LENT_US: f64 = 2500.0;
/// Pointe du moteur au-delà de laquelle la soirée est déclarée en échec : la moitié de la durée d'un bloc.
const POINTE_MAX_US: f64 = BLOCK as f64 / SR as f64 * 1e6 / 2.0;

/// Le deuxième code du set : le scénario alterne avec `SET_DENSE`, comme une sauvegarde en live.
/// Il passe par les variations de piste (`every`, `sometimes`, `ply`, `off`, vitesse à virgule),
/// pour que le compte des allocations les couvre aussi.
const SET_BIS: &str = "bpm 126
kick \"bd*4\" gain 1.1
hats \"hh*8\" gain 0.5 hpf 7000 sometimes 0.3 ply 2 sometimes rev
clap \"~ cp ~ [cp cp]\" verb 0.3 off 1/16 every 4 last fast 2
perc \"rim(3,8)*1.5\" delay 0.3 every 2+1 ply 3
bass saw \"c2 c2 eb2 g1\" lpf sin 300 2500 4 res 0.5 env 0.5 duck kick 0.8
lead pluck \"<g4 bb4 c5 eb5>*4\" delay 0.4 verb 0.3
pad supersaw \"<ab2'maj7 c3'min7>\" att 0.2 rel 1.5 verb 0.5 chorus 0.5
";

/// La taille de la simulation.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// Nombre de cycles du scénario.
    pub cycles: i64,
    /// Mesures par pas du scénario : 1 en vrai (cycle de 32 mesures) ; moins pour un test rapide.
    pub pas: f64,
    /// Cycles par tranche du rapport.
    pub par_tranche: i64,
}

impl Plan {
    /// Une soirée de `heures` heures : cycles de 32 mesures, une tranche toutes les 10 minutes environ.
    pub fn soiree(heures: f64) -> Plan {
        let cycle_secs = STEPS as f64 * 240.0 / BPM;
        // Un nombre entier de tranches : elles ont toutes le même contenu, leurs niveaux se comparent.
        let tranches = (heures * 3600.0 / cycle_secs / 10.0).ceil().max(1.0) as i64;
        Plan { cycles: tranches * 10, pas: 1.0, par_tranche: 10 }
    }

    fn cycle_bars(&self) -> f64 {
        STEPS as f64 * self.pas
    }
}

/// Une tranche de la soirée (plusieurs cycles entiers : même contenu d'une tranche à l'autre).
#[derive(Clone, Copy, Debug, Default)]
pub struct Tranche {
    /// Secondes de son calculées depuis le début, à la fin de la tranche.
    pub fin_secs: f64,
    pub blocs: u64,
    /// Temps de calcul d'un bloc : moyenne et pire (µs).
    pub moyenne_us: f64,
    pub pire_us: f64,
    /// Niveau efficace et crête du son.
    pub rms: f64,
    pub crete: f32,
    /// Appels à l'allocateur pendant le calcul des blocs, et pendant la prise des commandes.
    pub allocs_calcul: u64,
    pub allocs_commandes: u64,
    /// Mémoire vivante de la simulation à la fin de la tranche (octets).
    pub memoire: i64,
}

/// Le résultat d'une simulation.
#[derive(Clone, Debug, Default)]
pub struct Bilan {
    pub tranches: Vec<Tranche>,
    pub secs: f64,
    pub blocs: u64,
    /// Échantillons infinis ou NaN, et échantillons au-delà du plein niveau.
    pub malsains: u64,
    pub hors_niveau: u64,
    /// Écart entre la position du moteur et le calcul exact, en mesures, et mesures jouées.
    pub derive: f64,
    pub mesures: f64,
    /// Incidents comptés par le moteur (voir `Diag`).
    pub incidents: [u32; DIAGS],
    /// Objets rendus à la corbeille, captures rendues, commandes envoyées.
    pub corbeille: u64,
    pub captures: u64,
    pub commandes: u64,
    /// Durée réelle de la simulation (s).
    pub duree: f64,
    /// Blocs de plus de `LENT_US` à calculer, rangés par pas du scénario.
    pub lents: [u32; STEPS as usize],
    /// Pour chaque pas du scénario, le pire bloc qui revient à *chaque* cycle (µs) : le plus petit,
    /// d'un cycle à l'autre, du pire bloc de ce pas. Le calcul est le même à chaque cycle, donc un
    /// bloc lent par la faute du moteur revient toujours ; une interruption du système, jamais au
    /// même endroit. C'est le vrai coût de pointe du moteur, débarrassé du bruit de la machine.
    pub pointes: [f64; STEPS as usize],
}

impl Bilan {
    /// Charge moyenne : temps de calcul / durée du son.
    pub fn charge(&self) -> f64 {
        let budget = BLOCK as f64 / SR as f64 * 1e6;
        let n: u64 = self.tranches.iter().map(|t| t.blocs).sum();
        if n == 0 { 0.0 } else { self.tranches.iter().map(|t| t.moyenne_us * t.blocs as f64).sum::<f64>() / n as f64 / budget }
    }

    /// Dérive du tempo en millionièmes (ppm) : l'horloge d'une carte son tient ±20 à ±50 ppm.
    pub fn derive_ppm(&self) -> f64 {
        if self.mesures > 0.0 { self.derive / self.mesures * 1e6 } else { 0.0 }
    }

    /// Les blocs lents : (nombre, nombre de pas du scénario touchés).
    pub fn lents(&self) -> (u32, usize) {
        (self.lents.iter().sum(), self.lents.iter().filter(|n| **n > 0).count())
    }

    /// La pointe du moteur : (pas du scénario, µs) du pire bloc qui revient à chaque cycle.
    pub fn pointe(&self) -> (usize, f64) {
        self.pointes.iter().cloned().enumerate().fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a })
    }

    /// Ce qui ne va pas (vide : la soirée s'est bien passée).
    pub fn problemes(&self) -> Vec<String> {
        // Un binaire de débogage calcule 10 à 50 fois plus lentement : sa pointe ne dit rien.
        self.problemes_limite(if cfg!(debug_assertions) { f64::INFINITY } else { POINTE_MAX_US })
    }

    /// Comme `problemes`, avec la pointe du moteur tolérée (µs).
    pub fn problemes_limite(&self, pointe_max: f64) -> Vec<String> {
        let mut p = Vec::new();
        if self.malsains > 0 {
            p.push(format!("{} échantillons infinis ou NaN dans le son", self.malsains));
        }
        if self.hors_niveau > 0 {
            p.push(format!("{} échantillons au-delà du plein niveau", self.hors_niveau));
        }
        if self.derive_ppm().abs() > 1.0 {
            p.push(format!("le tempo a dérivé de {:.2} millionième ({:.3e} mesure)", self.derive_ppm(), self.derive));
        }
        for d in [Diag::EventsDropped, Diag::AtFull, Diag::FreedOnAudio, Diag::AudioAlloc] {
            let n = self.incidents[d as usize];
            if n > 0 {
                p.push(format!("{} : {n}", d.label()));
            }
        }
        let (step, us) = self.pointe();
        if us > pointe_max {
            p.push(format!("le moteur est lent au pas {step} du scénario : un bloc de {us:.0} µs y revient à chaque cycle"));
        }
        if self.captures == 0 {
            p.push("aucune capture de pad n'est revenue".into());
        }
        // La première tranche sert de mise en route (tables qui prennent leur taille, premiers objets).
        if let [_, ref_t, .., last] = self.tranches[..] {
            if (last.rms / ref_t.rms.max(1e-12) - 1.0).abs() > 0.02 {
                p.push(format!("le niveau sonore a changé : {:.4} au début, {:.4} à la fin", ref_t.rms, last.rms));
            }
            let grow = last.memoire - ref_t.memoire;
            if grow > 1 << 20 {
                p.push(format!("la mémoire a grossi de {:.1} Mo", grow as f64 / (1 << 20) as f64));
            }
        }
        let allocs: u64 = self.tranches.iter().skip(1).map(|t| t.allocs_calcul).sum();
        if allocs > 0 {
            p.push(format!("le calcul des blocs a appelé l'allocateur {allocs} fois après la mise en route"));
        }
        p
    }
}

/// Simule la soirée. `suivi` reçoit chaque tranche dès qu'elle est finie.
pub fn simuler(plan: Plan, mut suivi: impl FnMut(&Tranche)) -> Bilan {
    let shared = Arc::new(Shared::new());
    let (trash_tx, trash_rx) = mpsc::sync_channel::<Garbage>(16);
    let (note_tx, note_rx) = mpsc::sync_channel::<Notice>(64);
    let mut e = Engine::new(SR, shared.clone(), Some(trash_tx), Some(note_tx));
    // Deux morceaux d'un tempo différent du maître : sync et keylock travaillent toute la soirée.
    // Un deck joue 40 pas (de son entrée à sa sortie au cycle suivant), un peu plus vite que son tempo.
    let secs = 40.0 * plan.pas * 240.0 / BPM * 1.05 + 12.0;
    let sons = [son(124.0, secs, 11), son(128.0, secs, 12)];
    let sets = [SET_DENSE, SET_BIS];
    let step_bars = plan.pas;
    let bars_per_block = BLOCK as f64 / SR as f64 * BPM / 240.0;
    let total_steps = plan.cycles * STEPS;
    let cap = ((plan.pas.max(0.25) * 240.0 / BPM * 1.25 + 0.5) * SR as f64) as usize * 2;

    let mut buf = vec![0f32; BLOCK * 2];
    let mut cmds: Vec<Cmd> = Vec::with_capacity(32);
    let mut bilan = Bilan { tranches: Vec::with_capacity((plan.cycles / plan.par_tranche + 2) as usize), ..Default::default() };
    let mut tr = Tranche::default();
    let (mut sum_us, mut sumsq, mut samples) = (0.0f64, 0.0f64, 0u64);
    let mut step = 0i64; // prochain pas du scénario à jouer
    let mut n = 0u64; // blocs calculés
    let (mut p_ref, mut n_ref) = (None, 0u64);
    // Pire bloc de chaque pas dans le cycle en cours, et le plus petit de ces pires d'un cycle à l'autre.
    let mut cycle_max = [0.0f64; STEPS as usize];
    let mut pointes = [f64::MAX; STEPS as usize];
    let mut cycle = 0i64;
    let t_start = Instant::now();

    cmds.push(Cmd::Bpm { bpm: BPM as f32, bars: 0.0 });
    cmds.push(Cmd::Load { deck: 2, set: set(SET_DENSE) });

    let total_bars = plan.cycles as f64 * plan.cycle_bars();
    while (n as f64 * bars_per_block) < total_bars || !cmds.is_empty() {
        // Le scénario : les commandes des pas atteints (hors du temps mesuré, comme le fait le contrôle).
        let pos = n as f64 * bars_per_block;
        while step < total_steps && pos >= step as f64 * step_bars {
            let (k, s) = (step / STEPS, step % STEPS);
            let bar = step as f64 * step_bars;
            let (inn, out) = ((k % 2) as usize, ((k + 1) % 2) as usize);
            let deck = |op: DeckOp| Cmd::Deck { deck: inn, op };
            let at = |steps: f64, what: Timed| Cmd::At { beat: (bar + steps * step_bars) * 4.0, what };
            match s {
                0 => {
                    cmds.push(Cmd::LoadPlayer { deck: inn, player: Box::new(Player::new(sons[inn].clone(), if inn == 0 { 124.0 } else { 128.0 }, 0.0, 0.0)) });
                    for op in [DeckOp::Sync(true), DeckOp::Keylock(true), DeckOp::Vol(1.0), DeckOp::Eq(0, 1.0), DeckOp::Toggle] {
                        cmds.push(deck(op));
                    }
                    // La transition, datée comme le fait `mix` : crossfader, basses échangées, écho du master.
                    cmds.push(at(1.0, Timed::Xfade { to: inn as f32, bars: (6.0 * step_bars) as f32 }));
                    cmds.push(at(4.0, Timed::Deck(out, DeckOp::Eq(0, 0.0))));
                    cmds.push(at(4.0, Timed::Deck(inn, DeckOp::Eq(0, 1.0))));
                    cmds.push(at(9.0, Timed::Mfx { slot: 0, on: true, amt: 0.4, beats: 0.75 }));
                    cmds.push(at(11.0, Timed::Mfx { slot: 0, on: false, amt: 0.4, beats: 0.75 }));
                }
                8 if k > 0 => cmds.push(Cmd::Eject(out)),
                10 => cmds.push(Cmd::Load { deck: 2, set: set(sets[((k + 1) % 2) as usize]) }),
                12 => cmds.push(deck(DeckOp::Echo { send: 0.4, fb: 0.5, beats: 0.75 })),
                13 => cmds.push(deck(DeckOp::Reverse(true))),
                14 => cmds.push(deck(DeckOp::Echo { send: 0.0, fb: 0.5, beats: 0.75 })),
                15 => cmds.push(deck(DeckOp::Reverse(false))),
                16 => cmds.push(deck(DeckOp::Roll(0.5))),
                17 => cmds.push(deck(DeckOp::Roll(0.0))),
                18 => cmds.push(deck(DeckOp::Repeat(1.0))),
                19 => cmds.push(deck(DeckOp::Repeat(0.0))),
                20 => cmds.push(deck(DeckOp::Freeze(true))),
                21 => cmds.push(deck(DeckOp::Freeze(false))),
                22 => cmds.push(Cmd::Live { slot: 2 * MAX_TRACKS + 6, key: 60, value: Some(Value::Note(67.0)), vel: 0.8 }),
                23 => cmds.push(Cmd::Live { slot: 2 * MAX_TRACKS + 6, key: 60, value: None, vel: 0.0 }),
                24 => cmds.push(Cmd::Capture { pad: 0, bars: step_bars.max(0.25) as f32, buf: Vec::with_capacity(cap) }),
                26 => {
                    cmds.push(Cmd::Filter(-0.5));
                    cmds.push(Cmd::Eq { band: 2, gain: 0.5 });
                }
                27 => {
                    cmds.push(Cmd::Filter(0.0));
                    cmds.push(Cmd::Eq { band: 2, gain: 1.0 });
                }
                28 => {
                    cmds.push(Cmd::Pad(0));
                    cmds.push(deck(DeckOp::Fx { kind: 1, beats: 0.5, amt: 0.7 }));
                }
                29 => cmds.push(deck(DeckOp::Fx { kind: 0, beats: 0.5, amt: 0.0 })),
                30 => {
                    cmds.push(Cmd::PadLoad { n: 0, audio: None, bars: 0.0 });
                    cmds.push(deck(DeckOp::Loop(4.0 * step_bars)));
                }
                31 => cmds.push(deck(DeckOp::Loop(0.0))),
                _ => {}
            }
            step += 1;
        }
        // Ce que le moteur a rendu : la corbeille est vidée ici (en vrai, par un autre fil), une
        // capture finie devient le son d'un pad, lancé en boucle.
        for g in trash_rx.try_iter() {
            bilan.corbeille += 1;
            drop(g);
        }
        for note in note_rx.try_iter() {
            if let Notice::Captured { pad, bars, buf, sr } = note {
                bilan.captures += 1;
                cmds.push(Cmd::PadLoad { n: pad, audio: Some(Arc::new(Audio { data: buf, sr })), bars });
                cmds.push(Cmd::Pad(pad));
            }
        }

        // Le travail du fil audio : prendre les commandes, calculer le bloc.
        bilan.commandes += cmds.len() as u64;
        let a0 = alloc::compte();
        for c in cmds.drain(..) {
            e.handle(c);
        }
        let a1 = alloc::compte();
        let t0 = Instant::now();
        e.process(&mut buf);
        let us = t0.elapsed().as_secs_f64() * 1e6;
        let a2 = alloc::compte();
        tr.allocs_commandes += a1.calls_since(&a0);
        tr.allocs_calcul += a2.calls_since(&a1);
        tr.blocs += 1;
        sum_us += us;
        tr.pire_us = tr.pire_us.max(us);
        let at = (pos / step_bars) as i64;
        if at / STEPS != cycle {
            // Cycle fini. Le premier ne compte pas : le moteur s'y met en route, et rien n'en sort encore.
            if cycle > 0 {
                for (p, m) in pointes.iter_mut().zip(&cycle_max) {
                    *p = p.min(*m);
                }
            }
            (cycle, cycle_max) = (at / STEPS, [0.0; STEPS as usize]);
        }
        let s = at.rem_euclid(STEPS) as usize;
        cycle_max[s] = cycle_max[s].max(us);
        if us > LENT_US {
            bilan.lents[s] += 1;
        }
        for &x in &buf {
            if !x.is_finite() {
                bilan.malsains += 1;
            } else {
                if x.abs() > 1.0 {
                    bilan.hors_niveau += 1;
                }
                tr.crete = tr.crete.max(x.abs());
                sumsq += x as f64 * x as f64;
            }
        }
        samples += buf.len() as u64;
        // Dérive : la position publiée au début de ce bloc, contre le calcul exact depuis un repère
        // pris une fois le tempo en place.
        if n == 64 {
            (p_ref, n_ref) = (Some(shared.pos_snapshot().0), n);
        }
        if let Some(p0) = p_ref {
            bilan.mesures = (n - n_ref) as f64 * bars_per_block;
            bilan.derive = (shared.pos_snapshot().0 - p0) - bilan.mesures;
        }
        n += 1;

        // Fin d'une tranche (des cycles entiers), ou de la soirée.
        let done = n as f64 * bars_per_block >= total_bars && cmds.is_empty();
        let edge = n as f64 * bars_per_block >= (bilan.tranches.len() as i64 + 1) as f64 * plan.par_tranche as f64 * plan.cycle_bars();
        if (edge || done) && tr.blocs > 0 {
            tr.fin_secs = n as f64 * BLOCK as f64 / SR as f64;
            tr.moyenne_us = sum_us / tr.blocs as f64;
            tr.rms = (sumsq / samples.max(1) as f64).sqrt();
            tr.memoire = alloc::compte().live;
            suivi(&tr);
            bilan.tranches.push(tr);
            tr = Tranche::default();
            (sum_us, sumsq, samples) = (0.0, 0.0, 0);
        }
    }
    bilan.blocs = n;
    bilan.pointes = pointes.map(|p| if p == f64::MAX { 0.0 } else { p });
    bilan.secs = n as f64 * BLOCK as f64 / SR as f64;
    bilan.incidents = shared.diag_counts();
    bilan.duree = t_start.elapsed().as_secs_f64();
    bilan
}

fn hms(secs: f64) -> String {
    let s = secs.round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// `platine endurance [heures]`.
pub fn run(args: &[String]) -> Result<(), String> {
    let heures = args.iter().find_map(|s| s.replace(',', ".").parse::<f64>().ok()).unwrap_or(6.0).clamp(0.02, 48.0);
    if cfg!(debug_assertions) {
        println!("⚠ binaire de débogage : la simulation sera 10 à 50 fois plus lente (cargo run --release -- endurance)\n");
    }
    let plan = Plan::soiree(heures);
    println!("Soirée simulée : {} de son ({} cycles de 32 mesures à {BPM} bpm), blocs de {BLOCK} images à {SR} Hz\n", hms(plan.cycles as f64 * plan.cycle_bars() * 240.0 / BPM), plan.cycles);
    println!("{:>9} {:>9} {:>9} {:>8} {:>8} {:>8} {:>10} {:>10}", "fin", "moyenne", "pire", "charge", "niveau", "crête", "mémoire", "allocations");
    let budget = BLOCK as f64 / SR as f64 * 1e6;
    let b = simuler(plan, |t| {
        println!(
            "{:>9} {:>7.0}µs {:>7.0}µs {:>7.1}% {:>8.4} {:>8.3} {:>8.1}Mo {:>6} + {}",
            hms(t.fin_secs),
            t.moyenne_us,
            t.pire_us,
            t.moyenne_us / budget * 100.0,
            t.rms,
            t.crete,
            t.memoire as f64 / (1 << 20) as f64,
            t.allocs_calcul,
            t.allocs_commandes
        );
    });
    println!("\nallocations = appels à l'allocateur pendant le calcul des blocs + pendant la prise des commandes.");
    println!(
        "{} de son calculées en {} (charge moyenne {:.1} %) · {} commandes · {} objets rendus à la corbeille · {} captures · dérive du tempo {:.4} millionième ({:.1e} mesure)",
        hms(b.secs),
        hms(b.duree),
        b.charge() * 100.0,
        b.commandes,
        b.corbeille,
        b.captures,
        b.derive_ppm(),
        b.derive
    );
    let ((lents, pas), (step, us)) = (b.lents(), b.pointe());
    println!(
        "pointe du moteur : {us:.0} µs ({:.0} % d'un bloc), au pas {step} du scénario — le pire bloc qui revient à chaque cycle, donc hors interruptions de la machine",
        us / budget * 100.0
    );
    if lents > 0 {
        println!("{lents} blocs sur {} ont pris plus de {LENT_US} µs au chronomètre, sur {pas} des {STEPS} pas : au-delà de la pointe, c'est le système qui a interrompu le calcul", b.blocs);
    }
    let p = b.problemes();
    if p.is_empty() {
        println!("✓ rien à signaler : son sain, tempo exact, niveau et mémoire stables, aucun objet perdu");
        Ok(())
    } else {
        for l in &p {
            println!("✗ {l}");
        }
        Err(format!("{} problème(s) pendant la soirée simulée", p.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soiree_en_miniature() {
        let _cpu = crate::heavy_test();
        // Le scénario complet, huit fois plus serré (un cycle = 4 mesures), quatre cycles : tout
        // le parcours d'une soirée en une demi-minute de son.
        let mut vues = 0;
        let b = simuler(Plan { cycles: 4, pas: 0.125, par_tranche: 1 }, |_| vues += 1);
        assert_eq!((b.tranches.len(), vues), (4, 4));
        assert!((b.secs - 16.0 * 240.0 / BPM).abs() < 0.1, "{} s", b.secs);
        assert!(b.tranches.iter().all(|t| t.rms > 0.01 && t.crete <= 1.0 && t.blocs > 0), "{:?}", b.tranches);
        // Une capture par cycle ; la dernière, demandée à la dernière mesure, finit après la fin.
        assert_eq!(b.captures, 3, "captures de pad revenues");
        assert!(b.corbeille >= 8, "sets, morceaux et pads remplacés passent par la corbeille : {}", b.corbeille);
        assert!(b.commandes > 100);
        // Le fil audio n'appelle jamais l'allocateur : ni en prenant les commandes, ni en calculant.
        let (calcul, commandes) = b.tranches.iter().fold((0, 0), |a, t| (a.0 + t.allocs_calcul, a.1 + t.allocs_commandes));
        assert_eq!((calcul, commandes), (0, 0), "appels à l'allocateur sur le chemin audio");
        assert_eq!(b.problemes(), Vec::<String>::new());
        // Trois cycles comptent pour la pointe (le premier est la mise en route) : chaque pas en a une.
        assert!(b.pointes.iter().all(|p| *p > 0.0), "{:?}", b.pointes);
    }

    #[test]
    fn bilan_signale_les_problemes() {
        let t = |rms: f64, memoire: i64| Tranche { blocs: 100, rms, memoire, ..Default::default() };
        let sain = Bilan { tranches: vec![t(0.2, 10), t(0.25, 1000), t(0.25, 1200)], captures: 1, mesures: 1000.0, ..Default::default() };
        assert!(sain.problemes().is_empty(), "{:?}", sain.problemes());
        let mut b = sain.clone();
        b.malsains = 3;
        b.hors_niveau = 1;
        b.derive = 0.01; // 10 ppm
        b.incidents[Diag::AtFull as usize] = 2;
        b.captures = 0;
        b.tranches[2] = Tranche { allocs_calcul: 5, ..t(0.20, 1000 + (3 << 20)) };
        let p = b.problemes();
        assert_eq!(p.len(), 8, "{p:?}");
        // Des blocs lents au chronomètre ne disent rien du moteur ; une pointe qui revient à chaque cycle, si.
        let mut l = sain.clone();
        l.lents = [3; STEPS as usize];
        l.pointes[4] = 900.0;
        l.pointes[10] = 1800.0;
        assert_eq!((l.lents(), l.pointe()), ((96, 32), (10, 1800.0)));
        assert!(l.problemes_limite(POINTE_MAX_US).is_empty());
        l.pointes[10] = POINTE_MAX_US + 1.0;
        assert!(l.problemes_limite(POINTE_MAX_US).iter().any(|x| x.contains("pas 10")), "{:?}", l.problemes_limite(POINTE_MAX_US));
        assert!(p.iter().any(|l| l.contains("NaN")) && p.iter().any(|l| l.contains("dérivé")) && p.iter().any(|l| l.contains("mémoire")) && p.iter().any(|l| l.contains("allocateur")));
        // La première tranche est la mise en route : ce qui s'y passe ne compte pas.
        let mut c = sain.clone();
        c.tranches[0].allocs_calcul = 40;
        assert!(c.problemes().is_empty());
        assert_eq!(Plan::soiree(6.0).cycles % 10, 0);
        assert_eq!(hms(3725.4), "1:02:05");
    }
}
