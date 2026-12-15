//! Lecteur de morceau d'un deck : vitesse (pitch ou sync au tempo maître), calage de
//! phase, départ quantifié, boucles et sauts sans clic. Tourne dans le thread audio :
//! aucune allocation, aucun verrou.

use std::sync::Arc;

use crate::media::Audio;

/// Écart de phase (en temps) ramené entre -0.5 et 0.5 : on vise le temps le plus proche.
fn wrap(x: f64) -> f64 {
    (x + 0.5).rem_euclid(1.0) - 0.5
}

/// Fondu enchaîné entre l'ancienne et la nouvelle position lors d'un saut (≈ 5 ms).
const XFADE: u32 = 256;

pub struct Player {
    pub audio: Arc<Audio>,
    /// Grille du morceau : tempo d'origine et premier temps de mesure (secondes).
    pub bpm: f64,
    pub first_beat: f64,
    /// Position de lecture, en trames du fichier.
    pub pos: f64,
    pub playing: bool,
    /// Calé sur le tempo maître (vitesse et phase).
    pub sync: bool,
    /// Pitch quand la sync est coupée : +0.02 = 2 % plus vite.
    pub pitch: f64,
    /// Décalage de phase voulu par rapport au maître, en temps (corrigé à l'oreille avec le jog).
    pub offset: f64,
    /// Coup de jog : accélère / freine un instant (vitesse relative en plus, retombe seule).
    bend: f64,
    /// Boucle active (trames).
    pub looping: Option<(f64, f64)>,
    /// Départ en attente : position du maître (en temps) à laquelle lancer la lecture.
    pub start_at: Option<f64>,
    /// Gain de démarrage / arrêt (pas de clic).
    env: f32,
    /// Saut en cours : ancienne position, qu'on fond avec la nouvelle.
    old: f64,
    old_left: u32,
    /// Rampe de vitesse en cours (calage de phase).
    corr: f64,
}

impl Player {
    pub fn new(audio: Arc<Audio>, bpm: f64, first_beat: f64, cue_secs: f64) -> Player {
        let sr = audio.sr as f64;
        Player {
            audio,
            bpm,
            first_beat,
            pos: (cue_secs * sr).max(0.0),
            playing: false,
            sync: true,
            pitch: 0.0,
            offset: 0.0,
            bend: 0.0,
            looping: None,
            start_at: None,
            env: 0.0,
            old: 0.0,
            old_left: 0,
            corr: 0.0,
        }
    }

    fn sr(&self) -> f64 {
        self.audio.sr as f64
    }
    pub fn secs(&self) -> f64 {
        self.pos / self.sr()
    }
    /// Battement du morceau à la position de lecture (0 = premier temps de mesure).
    pub fn beat(&self) -> f64 {
        (self.secs() - self.first_beat) * self.bpm / 60.0
    }
    fn frame_of_beat(&self, b: f64) -> f64 {
        (self.first_beat + b * 60.0 / self.bpm) * self.sr()
    }

    /// Tempo auquel le morceau joue réellement.
    pub fn tempo(&self, master_bpm: f64) -> f64 {
        if self.sync { master_bpm } else { self.bpm * (1.0 + self.pitch) }
    }

    /// Saute à une trame en gardant un fondu avec l'ancienne position.
    pub fn jump_to(&mut self, frame: f64) {
        let max = self.audio.frames().saturating_sub(1) as f64;
        if self.playing {
            self.old = self.pos;
            self.old_left = XFADE;
        }
        self.pos = frame.clamp(0.0, max);
    }

    /// Saut de N temps. Avec la sync, la phase dans le temps est gardée : le calage tient.
    pub fn jump_beats(&mut self, beats: f64) {
        self.jump_to(self.pos + beats * 60.0 / self.bpm * self.sr());
    }

    /// Saut vers un instant du morceau ; avec la sync, à la même phase que maintenant.
    pub fn seek_secs(&mut self, secs: f64) {
        let mut f = secs * self.sr();
        if self.sync && self.playing {
            let target = (secs - self.first_beat) * self.bpm / 60.0;
            let shift = wrap(self.beat() - target);
            f = self.frame_of_beat(target + shift);
        }
        self.jump_to(f);
    }

    /// Boucle de N temps à partir du temps en cours (0 = sortie de boucle).
    pub fn set_loop(&mut self, beats: f64) {
        if beats <= 0.0 {
            self.looping = None;
            return;
        }
        let b = self.beat();
        // Départ sur le temps commencé (un peu de tolérance si on appuie juste avant).
        let start = if b - b.floor() > 0.95 { b.ceil() } else { b.floor() };
        self.looping = Some((self.frame_of_beat(start), self.frame_of_beat(start + beats)));
    }

    pub fn nudge(&mut self, amount: f64) {
        self.bend = (self.bend + amount).clamp(-0.5, 0.5);
    }

    /// Déplacement à l'arrêt (jog en mode recherche), en secondes.
    pub fn scrub(&mut self, secs: f64) {
        let max = self.audio.frames().saturating_sub(1) as f64;
        self.pos = (self.pos + secs * self.sr()).clamp(0.0, max);
    }

    pub fn play(&mut self) {
        self.playing = true;
        self.start_at = None;
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.start_at = None;
    }

    /// Démarrage quantifié : premier temps du maître dont la place dans la mesure
    /// correspond à celle du morceau (un point de cue sur un « 1 » part sur un « 1 »).
    pub fn queue_start(&mut self, master_beat: f64) {
        let b = self.beat();
        let next = master_beat.ceil();
        let on_grid = (b - b.round()).abs() < 0.03;
        self.start_at = Some(if on_grid { next + (b.round() - next).rem_euclid(4.0) } else { next });
    }

    /// Un échantillon stéréo. `master_beat` : position du maître en temps (None s'il est arrêté).
    #[inline]
    pub fn render(&mut self, master_bpm: f64, master_beat: Option<f64>, out_sr: f64) -> (f32, f32) {
        if let (Some(at), Some(mb)) = (self.start_at, master_beat)
            && mb >= at
        {
            self.play();
        }
        let target = if self.playing { 1.0 } else { 0.0 };
        self.env += (target - self.env) * 0.01;
        if self.env < 1e-4 && !self.playing && self.old_left == 0 {
            self.env = 0.0;
            return (0.0, 0.0);
        }
        // Calage de phase : on vise le temps du maître le plus proche (+ décalage),
        // en jouant au plus 3 % plus vite / plus lentement.
        if self.sync
            && self.playing
            && let Some(mb) = master_beat
        {
            let err = wrap(mb + self.offset - self.beat());
            self.corr = (err * 0.6).clamp(-0.03, 0.03);
        } else {
            self.corr = 0.0;
        }
        self.bend *= 0.9995; // ≈ 40 ms
        let tempo = self.tempo(master_bpm) / self.bpm;
        let rate = self.sr() / out_sr * tempo * (1.0 + self.corr + self.bend);
        let (mut l, mut r) = read(&self.audio.data, self.pos);
        if self.old_left > 0 {
            let a = self.old_left as f32 / XFADE as f32;
            let (ol, or) = read(&self.audio.data, self.old);
            l = l * (1.0 - a) + ol * a;
            r = r * (1.0 - a) + or * a;
            self.old += rate.max(0.0);
            self.old_left -= 1;
        }
        if self.playing || self.env > 0.0 {
            self.pos += rate.max(0.0) * self.env.min(1.0) as f64;
        }
        if let Some((a, b)) = self.looping
            && self.pos >= b
        {
            self.old = self.pos;
            self.old_left = XFADE;
            self.pos = a + (self.pos - b);
        }
        let end = self.audio.frames() as f64 - 2.0;
        if self.pos >= end {
            self.pos = end.max(0.0);
            self.playing = false;
        }
        (l * self.env, r * self.env)
    }
}

/// Lecture interpolée (Hermite à 4 points) dans un tampon stéréo entrelacé.
#[inline]
fn read(d: &[f32], pos: f64) -> (f32, f32) {
    let n = d.len() / 2;
    if n < 4 {
        return (0.0, 0.0);
    }
    let i = pos.floor() as isize;
    let t = (pos - pos.floor()) as f32;
    let at = |k: isize, c: usize| -> f32 {
        let k = k.clamp(0, n as isize - 1) as usize;
        d[k * 2 + c]
    };
    let h = |c: usize| {
        let (y0, y1, y2, y3) = (at(i - 1, c), at(i, c), at(i + 1, c), at(i + 2, c));
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        ((c3 * t + c2) * t + c1) * t + y1
    };
    (h(0), h(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Morceau de test : un clic par temps à `bpm`, premier temps à `first` s.
    fn clicks(bpm: f64, first: f64, secs: f64, sr: f32) -> Arc<Audio> {
        let n = (secs * sr as f64) as usize;
        let mut data = vec![0f32; n * 2];
        let mut t = first;
        while t < secs {
            let i = (t * sr as f64) as usize;
            for k in 0..20.min(n - i) {
                data[(i + k) * 2] = 1.0;
                data[(i + k) * 2 + 1] = 1.0;
            }
            t += 60.0 / bpm;
        }
        Arc::new(Audio { data, sr })
    }

    #[test]
    fn sync_vitesse_et_phase() {
        let _cpu = crate::heavy_test();
        let mut p = Player::new(clicks(125.0, 0.3, 30.0, 44100.0), 125.0, 0.3, 0.3);
        p.offset = 0.0;
        p.play();
        // Maître à 128 bpm, en retard de 0.2 temps sur le morceau : la sync rattrape.
        let (sr, bpm) = (48000.0, 128.0);
        let mut mb = -0.2;
        for _ in 0..(sr as usize * 4) {
            p.render(bpm, Some(mb), sr);
            mb += bpm / 60.0 / sr;
        }
        let err = wrap(mb - p.beat());
        assert!(err.abs() < 0.01, "phase calée : écart {err}");
        assert_eq!(p.tempo(bpm), 128.0);
    }

    #[test]
    fn depart_quantifie_sur_le_un() {
        let _cpu = crate::heavy_test();
        let mut p = Player::new(clicks(120.0, 0.5, 20.0, 48000.0), 120.0, 0.5, 0.5);
        p.queue_start(5.3); // maître au milieu du temps 2 de la mesure 2 (temps 5 → 4 = 1er de mesure)
        assert_eq!(p.start_at, Some(8.0), "attend le prochain « 1 »");
        p.render(120.0, Some(7.99), 48000.0);
        assert!(!p.playing);
        p.render(120.0, Some(8.0), 48000.0);
        assert!(p.playing);
    }

    #[test]
    fn boucle_et_saut() {
        let _cpu = crate::heavy_test();
        let mut p = Player::new(clicks(120.0, 0.0, 20.0, 48000.0), 120.0, 0.0, 2.0);
        p.sync = false;
        p.play();
        p.set_loop(2.0); // temps 4 à 6 = 2 s à 3 s
        for _ in 0..(48000 * 5) {
            p.render(120.0, None, 48000.0);
        }
        let s = p.secs();
        assert!((2.0..3.0).contains(&s), "reste dans la boucle : {s}");
        p.set_loop(0.0);
        p.jump_beats(8.0);
        assert!(p.secs() > 5.9);
        // Sans sync, le pitch change la vitesse.
        p.pitch = 0.1;
        assert!((p.tempo(140.0) - 132.0).abs() < 1e-9);
    }

    #[test]
    fn fin_du_morceau() {
        let _cpu = crate::heavy_test();
        let mut p = Player::new(clicks(120.0, 0.0, 1.0, 48000.0), 120.0, 0.0, 0.9);
        p.sync = false;
        p.play();
        for _ in 0..48000 {
            let (l, r) = p.render(120.0, None, 48000.0);
            assert!(l.is_finite() && r.is_finite());
        }
        assert!(!p.playing, "s'arrête à la fin");
    }
}
