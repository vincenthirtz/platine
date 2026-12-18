//! Lecteur de morceau d'un deck : vitesse (pitch ou sync au tempo maître), calage de
//! phase, départ quantifié, boucles et sauts sans clic, keylock (WSOLA). Tourne dans le thread audio :
//! aucune allocation, aucun verrou.

use std::sync::Arc;

use crate::media::{Audio, Stems};

/// Écart de phase (en temps) ramené entre -0.5 et 0.5 : on vise le temps le plus proche.
fn wrap(x: f64) -> f64 {
    (x + 0.5).rem_euclid(1.0) - 0.5
}

/// Fondu enchaîné entre l'ancienne et la nouvelle position lors d'un saut (≈ 5 ms).
const XFADE: u32 = 256;

/// Keylock : longueur d'un grain (secondes) ; deux grains se chevauchent à moitié.
const GRAIN: f64 = 0.03;
/// Keylock : un nouveau grain peut s'écarter de ± 12 ms de sa place pour se raccorder au
/// précédent (plus qu'une demi-période de basse, sinon les grains de basse s'annulent).
const SEEK: f64 = 0.012;
/// Keylock : longueur comparée pour trouver ce raccord.
const MATCH: f64 = 0.015;

/// Freeze : longueur d'un grain (s) et écart aléatoire autour de l'instant figé (s).
const FRZ_GRAIN: f64 = 0.085;
const FRZ_SPREAD: f64 = 0.02;

/// Un grain du keylock : lu à vitesse normale (donc à la bonne hauteur) depuis `s`.
#[derive(Clone, Copy, Default)]
struct Grain {
    s: f64,
    k: u32,
    /// Pas de lecture du grain (trames du fichier par trame de sortie) : 1 × la hauteur voulue.
    st: f64,
}

pub struct Player {
    pub audio: Arc<Audio>,
    /// Stems du morceau (voix, batterie, basse ; la mélodie est le reste), s'ils sont prêts.
    pub stems: Option<Arc<Stems>>,
    /// Niveau voulu de chaque stem : voix, batterie, basse, mélodie (0 … 1), et niveau lissé.
    pub stem_gain: [f32; 4],
    stem_cur: [f32; 4],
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
    /// Keylock : le tempo change sans changer la hauteur.
    pub keylock: bool,
    /// Transposition (key sync) : rapport de hauteur, 2^(demi-tons/12) ; passe par le keylock.
    pub shift: f64,
    /// Grains en cours : [plus ancien (2e moitié), plus récent (1re moitié)].
    grains: [Grain; 2],
    /// Les grains suivent la lecture (sinon, ils repartent de la position actuelle).
    kl_live: bool,
    /// Longueur d'un grain, en échantillons de sortie.
    kl_n: u32,
    /// Pas de lecture à hauteur normale (fréquence du fichier / fréquence de sortie).
    step: f64,
    /// Gain du morceau (linéaire) : gain automatique + réglage du DJ ; suivi en douceur.
    pub gain: f32,
    gain_cur: f32,
    /// Freinage vinyle en cours : vitesse relative (1 → 0) et ce qu'elle perd par échantillon.
    brake_speed: f64,
    brake_step: f64,
    /// Sens et force du freinage : 1 = frein, -3 = spinback (le disque lancé en arrière).
    brake_dir: f64,
    /// Mode slip : pendant une boucle ou un roll, la position où le morceau en serait sans elle.
    pub slip: bool,
    shadow: Option<f64>,
    /// Roll en cours (boucle courte qui revient toujours à la position fantôme en sortant).
    rolling: bool,
    /// Scratch : position visée par la main (trames), et vitesse de la tête qui la suit (trames par échantillon de sortie).
    scratch: Option<f64>,
    svel: f64,
    /// Position fantôme posée par le scratch (slip) : on y revient au lâcher.
    scratch_shadow: bool,
    /// Freeze : l'instant figé (trames), le dosage (lissé) et ses deux grains superposés.
    /// La lecture continue dessous : au relâchement, on entend le morceau là où il en est.
    frz: bool,
    frz_c: f64,
    frz_mix: f32,
    frz_g: [Grain; 2],
    frz_n: u32,
    frz_rng: u32,
    /// Reverse tenu (censor) : la tête recule, la position fantôme avance ; `rev_own` si c'est
    /// le reverse qui a posé la position fantôme (c'est alors lui qui y ramène).
    rev: bool,
    rev_own: bool,
}

impl Player {
    pub fn new(audio: Arc<Audio>, bpm: f64, first_beat: f64, cue_secs: f64) -> Player {
        let sr = audio.sr as f64;
        Player {
            audio,
            stems: None,
            stem_gain: [1.0; 4],
            stem_cur: [1.0; 4],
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
            keylock: true,
            shift: 1.0,
            grains: [Grain::default(); 2],
            kl_live: false,
            kl_n: 0,
            step: 1.0,
            gain: 1.0,
            gain_cur: 1.0,
            brake_speed: 0.0,
            brake_step: 0.0,
            brake_dir: 1.0,
            slip: false,
            shadow: None,
            rolling: false,
            scratch: None,
            svel: 0.0,
            scratch_shadow: false,
            frz: false,
            frz_c: 0.0,
            frz_mix: 0.0,
            frz_g: [Grain::default(); 2],
            frz_n: 0,
            frz_rng: 0x9E37_79B9,
            rev: false,
            rev_own: false,
        }
    }

    /// Un échantillon du morceau à `pos`, stems dosés. Tout ouvert : le fichier tel quel.
    /// Sinon : mélodie × tout + chaque stem × (son niveau − celui de la mélodie), puisque la
    /// mélodie est ce qui reste du morceau une fois voix, batterie et basse retirées.
    #[inline]
    fn src(&self, pos: f64) -> (f32, f32) {
        let (l, r) = read(&self.audio.data, pos);
        let Some(s) = self.stems.as_deref() else { return (l, r) };
        let g = self.stem_cur;
        if g.iter().all(|x| (x - 1.0).abs() < 1e-4) {
            return (l, r);
        }
        let (mut l, mut r) = (l * g[3], r * g[3]);
        for (k, d) in s.data.iter().enumerate() {
            let w = g[k] - g[3];
            if w.abs() > 1e-4 {
                let (a, b) = read(d, pos);
                l += a * w;
                r += b * w;
            }
        }
        (l, r)
    }

    /// Les niveaux des stems rejoignent la consigne en ≈ 10 ms (pas de clic).
    #[inline]
    fn smooth_stems(&mut self) {
        if self.stems.is_some() {
            for k in 0..4 {
                self.stem_cur[k] += (self.stem_gain[k] - self.stem_cur[k]) * 0.002;
            }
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
            self.begin_xfade();
        }
        self.pos = frame.clamp(0.0, max);
    }

    /// Démarre un fondu depuis la position entendue (avec le keylock : celle du grain le plus récent).
    fn begin_xfade(&mut self) {
        self.old = if self.stretching() && self.kl_live {
            let g = self.grains[1];
            g.s + g.k as f64 * g.st
        } else {
            self.pos
        };
        self.old_left = XFADE;
        self.kl_live = false;
    }

    /// Le son passe par les grains : keylock, ou transposition.
    fn stretching(&self) -> bool {
        self.keylock || self.shift != 1.0
    }

    /// Transpose de `semis` demi-tons (−6 … +6) sans changer le tempo.
    pub fn set_transpose(&mut self, semis: i32) {
        let shift = 2f64.powf(semis.clamp(-6, 6) as f64 / 12.0);
        if (shift - self.shift).abs() > 1e-9 {
            // Entrée dans les grains (ou sortie) : fondu depuis ce qu'on entend.
            if self.playing && self.stretching() != (self.keylock || shift != 1.0) {
                self.begin_xfade();
            }
            self.shift = shift;
        }
    }

    /// Active / coupe le keylock sans clic.
    pub fn set_keylock(&mut self, on: bool) {
        if on != self.keylock {
            if self.playing {
                self.begin_xfade();
            }
            self.keylock = on;
            self.kl_live = false;
        }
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
            self.rolling = false;
            // Slip : on repart là où le morceau en serait sans la boucle. Pendant un reverse tenu,
            // la position fantôme est la sienne : c'est son relâchement qui y ramènera.
            if !(self.rev && self.rev_own)
                && let Some(s) = self.shadow.take()
            {
                self.jump_to(s);
            }
            return;
        }
        let b = self.beat();
        // Départ sur le temps commencé (un peu de tolérance si on appuie juste avant).
        let start = if b - b.floor() > 0.95 { b.ceil() } else { b.floor() };
        self.looping = Some((self.frame_of_beat(start), self.frame_of_beat(start + beats)));
        if self.slip && self.shadow.is_none() {
            self.shadow = Some(self.pos);
        }
    }

    /// Roll : boucle de `beats` (1/16 … 1 temps) sur la subdivision en cours, tant qu'on la
    /// tient ; au relâchement (0), retour là où le morceau en serait (toujours en slip).
    pub fn roll(&mut self, beats: f64) {
        if beats <= 0.0 {
            if self.rolling {
                self.set_loop(0.0);
            }
            return;
        }
        if self.shadow.is_none() {
            self.shadow = Some(self.pos);
        }
        let start = (self.beat() / beats).floor() * beats;
        self.looping = Some((self.frame_of_beat(start), self.frame_of_beat(start + beats)));
        self.rolling = true;
    }

    pub fn rolling(&self) -> bool {
        self.rolling
    }

    /// Beat repeat : répète les `beats` derniers temps déjà joués (le roll, lui, part du temps
    /// en cours), tant qu'on tient ; au relâchement (0), retour là où le morceau en serait.
    pub fn beat_repeat(&mut self, beats: f64) {
        if beats <= 0.0 {
            self.roll(0.0);
            return;
        }
        if self.shadow.is_none() {
            self.shadow = Some(self.pos);
        }
        let end = (self.beat() / beats).floor() * beats;
        let start = (end - beats).max(-self.first_beat * self.bpm / 60.0);
        let (a, b) = (self.frame_of_beat(start).max(0.0), self.frame_of_beat(end));
        if b - a < 64.0 {
            return;
        }
        self.looping = Some((a, b));
        // Le premier passage repart du début de la fenêtre, en fondu.
        self.jump_to(a + (self.pos - b).max(0.0));
        self.rolling = true;
    }

    /// Freeze : le son se fige sur l'instant présent (nuage de grains), la lecture continue dessous.
    pub fn freeze(&mut self, on: bool) {
        if on {
            self.frz = true;
            self.frz_c = self.pos;
            self.frz_n = 0;
        } else {
            self.frz = false;
        }
    }

    pub fn frozen(&self) -> bool {
        self.frz
    }

    /// Reverse instantané (censor) : tant qu'on tient, le morceau est lu à l'envers depuis
    /// l'instant présent, au même tempo ; au relâchement, on retombe là où il en serait sans le
    /// geste (comme un roll : toujours en slip). Pendant le reverse, lecture directe : pas de
    /// keylock ni de transposition, la hauteur suit la vitesse.
    pub fn reverse(&mut self, on: bool) {
        if on == self.rev {
            return;
        }
        if on {
            if self.scratch.is_some() || self.brake_speed > 0.0 {
                return;
            }
            if self.playing {
                self.begin_xfade();
            }
            self.rev_own = self.shadow.is_none();
            if self.rev_own {
                self.shadow = Some(self.pos);
            }
            self.rev = true;
        } else {
            self.rev = false;
            self.kl_live = false;
            if std::mem::take(&mut self.rev_own)
                && let Some(s) = self.shadow.take()
            {
                self.jump_to(s);
            } else if self.playing {
                self.begin_xfade();
            }
        }
    }

    pub fn reversed(&self) -> bool {
        self.rev
    }

    /// Un échantillon du nuage figé : deux grains de Hann à moitié superposés, chacun pris un peu
    /// avant ou après l'instant figé (au hasard), pour un son tenu sans bourdonnement.
    fn frozen_sample(&mut self, out_sr: f64) -> (f32, f32) {
        let c = self.frz_c;
        if self.frz_n == 0 {
            self.frz_n = ((out_sr * FRZ_GRAIN) as u32).max(64) & !1;
            let h = self.frz_n / 2;
            self.frz_g = [Grain { s: c, k: h, st: self.step }, Grain { s: c, k: 0, st: self.step }];
        }
        let (n, h) = (self.frz_n, self.frz_n / 2);
        if self.frz_g[1].k >= h {
            self.frz_rng ^= self.frz_rng << 13;
            self.frz_rng ^= self.frz_rng >> 17;
            self.frz_rng ^= self.frz_rng << 5;
            let jitter = (self.frz_rng as f64 / u32::MAX as f64 * 2.0 - 1.0) * FRZ_SPREAD * self.sr();
            let s = (c + jitter - h as f64 * self.step).max(0.0);
            self.frz_g = [self.frz_g[1], Grain { s, k: 0, st: self.step }];
        }
        let (mut l, mut r) = (0.0, 0.0);
        for i in 0..2 {
            let g = self.frz_g[i];
            if g.k < n {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * g.k as f32 / n as f32).cos();
                let (a, b) = self.src(g.s + g.k as f64 * g.st);
                l += a * w;
                r += b * w;
            }
            self.frz_g[i].k += 1;
        }
        (l, r)
    }

    /// Mode slip : coupé pendant une boucle, la boucle continue mais n'y revient plus en sortant.
    pub fn set_slip(&mut self, on: bool) {
        self.slip = on;
        if !on && !self.rolling && !self.rev {
            self.shadow = None;
        }
    }

    /// Trames par temps du morceau (au tempo d'origine).
    fn beat_frames(&self) -> f64 {
        60.0 / self.bpm * self.sr()
    }

    /// Longueur de la boucle en temps (0 = pas de boucle).
    pub fn loop_beats(&self) -> f64 {
        self.looping.map_or(0.0, |(a, b)| (b - a) / self.beat_frames())
    }

    /// Boucle ÷2 (k = 0.5) ou ×2 (k = 2) : le départ reste ; si la tête sort de la
    /// boucle raccourcie, elle y revient à la même place dans la boucle (on reste en rythme).
    pub fn scale_loop(&mut self, k: f64) {
        let Some((a, b)) = self.looping else { return };
        let bf = self.beat_frames();
        let len = ((b - a) * k).clamp(bf / 32.0, bf * 64.0);
        let end = a + len;
        if end > self.audio.frames().saturating_sub(2) as f64 {
            return;
        }
        self.looping = Some((a, end));
        if self.pos >= end {
            self.jump_to(a + (self.pos - a) % len);
        }
    }

    /// Décale la boucle (et la tête) de N temps : même groove, un peu plus loin.
    pub fn move_loop(&mut self, beats: f64) {
        let Some((a, b)) = self.looping else { return };
        let d = beats * self.beat_frames();
        if a + d < 0.0 || b + d > self.audio.frames().saturating_sub(2) as f64 {
            return;
        }
        self.looping = Some((a + d, b + d));
        self.jump_to(self.pos + d);
    }

    /// Freinage vinyle : la vitesse (et la hauteur) descend jusqu'à l'arrêt en `samples`
    /// échantillons de sortie, puis le morceau se met en pause.
    pub fn brake(&mut self, samples: f64) {
        if !self.playing || self.brake_speed > 0.0 {
            return;
        }
        if self.keylock {
            self.begin_xfade(); // on quitte le keylock : fondu depuis la position entendue
        }
        self.brake_speed = 1.0;
        self.brake_step = 1.0 / samples.max(1.0);
        self.brake_dir = 1.0;
    }

    /// Spinback : le disque part en arrière, vite, et ralentit jusqu'à l'arrêt en `samples`.
    pub fn spinback(&mut self, samples: f64) {
        let was = self.brake_speed > 0.0;
        self.brake(samples);
        if !was && self.brake_speed > 0.0 {
            self.brake_dir = -3.0;
        }
    }

    pub fn nudge(&mut self, amount: f64) {
        self.bend = (self.bend + amount).clamp(-0.5, 0.5);
    }

    /// Déplacement à l'arrêt (jog en mode recherche), en secondes.
    pub fn scrub(&mut self, secs: f64) {
        let max = self.audio.frames().saturating_sub(1) as f64;
        self.pos = (self.pos + secs * self.sr()).clamp(0.0, max);
    }

    /// Scratch (mode vinyle) : la main tient le disque et l'amène à `secs` ; le son suit le geste, en avant
    /// comme en arrière, à la hauteur de la vitesse. `None` : la main lâche, le morceau reprend
    /// (en slip : là où il en serait). À l'arrêt, le scratch fait entendre le son pour trouver un départ.
    pub fn scratch(&mut self, secs: Option<f64>) {
        match secs {
            Some(s) => {
                let max = self.audio.frames().saturating_sub(2) as f64;
                let target = (s * self.sr()).clamp(0.0, max);
                if self.scratch.is_none() {
                    // La main attrape le disque : fondu depuis ce qu'on entend (keylock, grains…), plus de frein.
                    if self.env > 0.0 {
                        self.begin_xfade();
                    }
                    self.svel = 0.0;
                    self.brake_speed = 0.0;
                    self.start_at = None;
                    self.scratch_shadow = self.slip && self.playing && self.shadow.is_none();
                    if self.scratch_shadow {
                        self.shadow = Some(self.pos);
                    }
                }
                self.scratch = Some(target);
            }
            None => {
                if self.scratch.take().is_some() {
                    self.svel = 0.0;
                    self.kl_live = false;
                    if self.scratch_shadow {
                        self.scratch_shadow = false;
                        if let Some(s) = self.shadow.take() {
                            self.jump_to(s);
                        }
                    }
                }
            }
        }
    }

    #[cfg(test)]
    pub fn scratching(&self) -> bool {
        self.scratch.is_some()
    }

    pub fn play(&mut self) {
        self.playing = true;
        self.start_at = None;
        self.brake_speed = 0.0;
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.start_at = None;
        self.brake_speed = 0.0;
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
        self.smooth_stems();
        if let (Some(at), Some(mb)) = (self.start_at, master_beat)
            && mb >= at
        {
            self.play();
        }
        if let Some(t) = self.scratch {
            return self.render_scratch(t, master_bpm, out_sr);
        }
        let target = if self.playing { 1.0 } else { 0.0 };
        self.env += (target - self.env) * 0.01;
        if self.env < 1e-4 && !self.playing && self.old_left == 0 {
            self.env = 0.0;
            self.kl_live = false;
            return (0.0, 0.0);
        }
        // Calage de phase : on vise le temps du maître le plus proche (+ décalage),
        // en jouant au plus 3 % plus vite / plus lentement.
        if self.sync
            && self.playing
            && self.brake_speed == 0.0
            && let Some(mb) = master_beat
        {
            // Pendant le reverse, c'est la position fantôme qu'on cale : elle seule avance.
            let at = if self.rev { self.shadow.unwrap_or(self.pos) } else { self.pos };
            let beat = (at / self.sr() - self.first_beat) * self.bpm / 60.0;
            let err = wrap(mb + self.offset - beat);
            self.corr = (err * 0.6).clamp(-0.03, 0.03);
        } else {
            self.corr = 0.0;
        }
        self.bend *= 0.9995; // ≈ 40 ms
        let tempo = self.tempo(master_bpm) / self.bpm;
        self.step = self.sr() / out_sr;
        let braking = self.brake_speed > 0.0;
        let mut speed = 1.0;
        if braking {
            self.brake_speed -= self.brake_step;
            if self.brake_speed <= 0.0 {
                // Arrêté : le volume a suivi la vitesse jusqu'à zéro, on coupe sans clic.
                self.pause();
                self.env = 0.0;
                self.old_left = 0;
                self.kl_live = false;
                return (0.0, 0.0);
            }
            speed = self.brake_speed * self.brake_dir;
        }
        let rate = self.step * tempo * (1.0 + self.corr + self.bend) * speed;
        // Pendant le freinage, pas de keylock : la hauteur descend avec la vitesse, comme un disque.
        let (mut l, mut r) = if self.stretching() && !braking && !self.rev { self.stretch(out_sr) } else { self.src(self.pos) };
        if self.old_left > 0 {
            let a = self.old_left as f32 / XFADE as f32;
            let (ol, or) = self.src(self.old);
            l = l * (1.0 - a) + ol * a;
            r = r * (1.0 - a) + or * a;
            self.old += rate.max(0.0);
            self.old_left -= 1;
        }
        if braking {
            // Frein ou spinback : la tête peut reculer (pas avant le début).
            self.pos = (self.pos + rate * self.env.min(1.0) as f64).max(0.0);
        } else if self.rev {
            // Reverse tenu : la tête recule (pas avant le début), le fantôme avance — et tourne
            // dans la boucle s'il y en a une, pour qu'on y retombe au relâchement.
            let adv = rate.max(0.0) * self.env.min(1.0) as f64;
            self.pos = (self.pos - adv).max(0.0);
            if let Some(s) = self.shadow.as_mut() {
                *s += adv;
                if self.rev_own
                    && let Some((a, b)) = self.looping
                    && *s >= b
                    && b > a
                {
                    *s = a + (*s - b) % (b - a);
                }
            }
        } else if self.playing || self.env > 0.0 {
            self.pos += rate.max(0.0) * self.env.min(1.0) as f64;
            if let Some(s) = self.shadow.as_mut() {
                *s += rate.max(0.0) * self.env.min(1.0) as f64;
            }
        }
        if let Some((a, b)) = self.looping
            && self.pos >= b
            && !self.rev
        {
            self.begin_xfade();
            self.pos = a + (self.pos - b);
        }
        let end = self.audio.frames() as f64 - 2.0;
        if self.pos >= end {
            self.pos = end.max(0.0);
            self.playing = false;
        }
        // Freeze : fondu de 5 ms vers le nuage figé (et retour), la lecture a continué dessous.
        let want = if self.frz { 1.0 } else { 0.0 };
        self.frz_mix += (want - self.frz_mix) * 0.005;
        if self.frz_mix > 1e-4 {
            let (fl, fr) = self.frozen_sample(out_sr);
            let m = self.frz_mix;
            l = l * (1.0 - m) + fl * m;
            r = r * (1.0 - m) + fr * m;
        } else if !self.frz {
            self.frz_mix = 0.0;
            self.frz_n = 0;
        }
        self.gain_cur += (self.gain - self.gain_cur) * 0.001; // ≈ 20 ms : pas de saut
        // Freinage : le niveau baisse avec la vitesse (comme la sortie d'une cellule de platine).
        let g = self.env * self.gain_cur * if braking { self.brake_speed.sqrt() as f32 } else { 1.0 };
        (l * g, r * g)
    }

    /// Un échantillon pendant le scratch : la tête rejoint la position de la main en ≈ 25 ms, vitesse lissée
    /// (le geste arrive par à-coups, 60 fois par seconde), lecture directe : la hauteur suit la vitesse.
    fn render_scratch(&mut self, target: f64, master_bpm: f64, out_sr: f64) -> (f32, f32) {
        self.step = self.sr() / out_sr;
        let want = ((target - self.pos) / (0.025 * out_sr)).clamp(-12.0 * self.step, 12.0 * self.step);
        self.svel += (want - self.svel) * 0.004;
        let max = self.audio.frames().saturating_sub(2) as f64;
        self.pos = (self.pos + self.svel).clamp(0.0, max);
        // Slip : le morceau continue en fantôme pendant qu'on scratche.
        let normal = self.step * self.tempo(master_bpm) / self.bpm;
        if self.scratch_shadow
            && let Some(s) = self.shadow.as_mut()
        {
            *s = (*s + normal).min(max);
        }
        self.env += (1.0 - self.env) * 0.01;
        let (mut l, mut r) = self.src(self.pos);
        if self.old_left > 0 {
            let a = self.old_left as f32 / XFADE as f32;
            let (ol, or) = self.src(self.old);
            l = l * (1.0 - a) + ol * a;
            r = r * (1.0 - a) + or * a;
            self.old_left -= 1;
        }
        self.gain_cur += (self.gain - self.gain_cur) * 0.001;
        // Disque immobile sous la main : silence (comme une cellule de platine), sans clic ni niveau continu.
        let moving = ((self.svel.abs() / self.step) / 0.05).min(1.0) as f32;
        let g = self.env * self.gain_cur * moving;
        (l * g, r * g)
    }

    /// Gain de départ (au chargement) : appliqué tout de suite, sans fondu.
    pub fn with_gain(mut self, g: f32) -> Player {
        self.gain = g;
        self.gain_cur = g;
        self
    }

    /// Keylock (WSOLA) : des grains lus à vitesse normale, fenêtrés et superposés à moitié.
    /// Chaque grain part de la position de lecture, décalé de quelques ms pour se raccorder
    /// au précédent sans à-coup : la hauteur reste celle du fichier, le tempo suit `pos`.
    fn stretch(&mut self, out_sr: f64) -> (f32, f32) {
        if !self.kl_live {
            self.kl_n = ((out_sr * GRAIN) as u32).max(64) & !1;
            // Un grain à mi-course qui lit `pos` maintenant : on entre à plein volume, sans fondu.
            let h = self.kl_n / 2;
            let st = self.step * self.shift;
            self.grains = [Grain { s: 0.0, k: self.kl_n, st }, Grain { s: self.pos - h as f64 * st, k: h, st }];
            self.kl_live = true;
        }
        let (n, h) = (self.kl_n, self.kl_n / 2);
        if self.grains[1].k >= h {
            let g = self.grains[1];
            let s = self.splice(self.pos, g.s + h as f64 * g.st);
            // Le nouveau grain prend la transposition du moment (le précédent finit à la sienne : pas de clic).
            self.grains = [g, Grain { s, k: 0, st: self.step * self.shift }];
        }
        let (mut l, mut r) = (0.0, 0.0);
        for i in 0..2 {
            let g = self.grains[i];
            if g.k < n {
                // Hann périodique : deux fenêtres décalées d'une demi-longueur somment à 1.
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * g.k as f32 / n as f32).cos();
                let (a, b) = self.src(g.s + g.k as f64 * g.st);
                l += a * w;
                r += b * w;
            }
            self.grains[i].k += 1;
        }
        (l, r)
    }

    /// Début du nouveau grain : près de `target`, là où le son ressemble le plus à la suite
    /// naturelle du grain précédent (`natural`). Corrélation normalisée, sur le signal mono.
    fn splice(&self, target: f64, natural: f64) -> f64 {
        let d = &self.audio.data;
        let frames = (d.len() / 2) as isize;
        let x = |i: isize| if i >= 0 && i < frames { d[i as usize * 2] + d[i as usize * 2 + 1] } else { 0.0 };
        let sr = self.sr();
        let (tol, len) = ((sr * SEEK) as isize, (sr * MATCH) as isize);
        let (n0, t0) = (natural.round() as isize, target.round() as isize);
        let mut ref_e = 0.0f32;
        for j in (0..len).step_by(4) {
            ref_e += x(n0 + j) * x(n0 + j);
        }
        if ref_e < 1e-6 {
            return target; // silence : rien à raccorder
        }
        let score = |o: isize, stride: usize| {
            let (mut c, mut e) = (0.0f32, 0.0f32);
            for j in (0..len).step_by(stride) {
                let b = x(t0 + o + j);
                c += x(n0 + j) * b;
                e += b * b;
            }
            c / (e + 1e-9).sqrt()
        };
        // Recherche grossière (décalages et échantillons de 4 en 4), puis affinée au pas de 1
        // autour du meilleur ; à score égal, on reste à la place exacte.
        let (mut coarse, mut best_s) = (0isize, score(0, 4));
        for o in (-tol..=tol).step_by(4) {
            let s = score(o, 4);
            if s > best_s {
                (coarse, best_s) = (o, s);
            }
        }
        let (mut best, mut best_s) = (coarse, score(coarse, 2));
        for o in (coarse - 3)..=(coarse + 3) {
            let s = score(o, 2);
            if s > best_s || (s == best_s && o == 0) {
                (best, best_s) = (o, s);
            }
        }
        target + best as f64
    }
}

/// Échantillon d'un tampon : flottant (le morceau) ou 16 bits (les stems).
pub trait Sample: Copy {
    fn f(self) -> f32;
}
impl Sample for f32 {
    #[inline]
    fn f(self) -> f32 {
        self
    }
}
impl Sample for i16 {
    #[inline]
    fn f(self) -> f32 {
        self as f32 * (1.0 / 32768.0)
    }
}

/// Lecture interpolée (Hermite à 4 points) dans un tampon stéréo entrelacé.
#[inline]
pub(crate) fn read<T: Sample>(d: &[T], pos: f64) -> (f32, f32) {
    let n = d.len() / 2;
    if n < 4 {
        return (0.0, 0.0);
    }
    let i = pos.floor() as isize;
    let t = (pos - pos.floor()) as f32;
    let at = |k: isize, c: usize| -> f32 {
        let k = k.clamp(0, n as isize - 1) as usize;
        d[k * 2 + c].f()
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
    fn boucle_divisee_doublee_deplacee() {
        let _cpu = crate::heavy_test();
        let mut p = Player::new(clicks(120.0, 0.0, 20.0, 48000.0), 120.0, 0.0, 2.0);
        p.sync = false;
        p.play();
        p.set_loop(4.0); // temps 4 à 8 = 2 s à 4 s
        assert!((p.loop_beats() - 4.0).abs() < 1e-9);
        for _ in 0..(48000 * 3 / 2) {
            p.render(120.0, None, 48000.0);
        }
        // Tête à 3.5 s (temps 7) : la boucle ÷2 (temps 4 à 6) la ramène au temps 5.
        p.scale_loop(0.5);
        assert!((p.loop_beats() - 2.0).abs() < 1e-9);
        assert!((p.secs() - 2.5).abs() < 0.01, "ramenée dans la boucle, en rythme : {}", p.secs());
        p.scale_loop(0.5);
        p.scale_loop(0.5);
        assert!((p.loop_beats() - 0.5).abs() < 1e-9);
        p.scale_loop(8.0);
        assert!((p.loop_beats() - 4.0).abs() < 1e-9);
        // Déplacement : même longueur, 4 temps plus loin, et la tête suit.
        let before = p.secs();
        p.move_loop(4.0);
        assert!((p.secs() - before - 2.0).abs() < 0.01);
        assert_eq!(p.looping.map(|(a, _)| (a / 48000.0 * 100.0).round()), Some(400.0));
        // Pas au-delà du début du morceau.
        p.move_loop(-64.0);
        assert_eq!(p.looping.map(|(a, _)| (a / 48000.0 * 100.0).round()), Some(400.0));
        // Sans boucle : rien ne se passe.
        p.set_loop(0.0);
        p.scale_loop(2.0);
        assert_eq!(p.looping, None);
    }

    #[test]
    fn slip_et_roll() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let run = |p: &mut Player, secs: f64| {
            for _ in 0..(secs * sr) as usize {
                p.render(120.0, None, sr);
            }
        };
        // Sans slip : en sortant de la boucle, on est encore dedans.
        let mut p = Player::new(clicks(120.0, 0.0, 30.0, 48000.0), 120.0, 0.0, 2.0);
        p.sync = false;
        p.play();
        run(&mut p, 0.1);
        p.set_loop(1.0); // temps 4 à 5 = 2 s à 2,5 s
        run(&mut p, 2.0);
        p.set_loop(0.0);
        assert!((2.0..2.5).contains(&p.secs()), "{}", p.secs());
        // Avec slip : on repart là où le morceau en serait (≈ 2,1 + 2 s).
        let mut p = Player::new(clicks(120.0, 0.0, 30.0, 48000.0), 120.0, 0.0, 2.0);
        p.sync = false;
        p.set_slip(true);
        p.play();
        run(&mut p, 0.1);
        let t0 = p.secs();
        p.set_loop(1.0);
        run(&mut p, 2.0);
        assert!((2.0..2.5).contains(&p.secs()), "boucle tenue");
        p.set_loop(0.0);
        assert!((p.secs() - (t0 + 2.0)).abs() < 0.01, "slip : {} au lieu de {}", p.secs(), t0 + 2.0);
        // Roll (toujours en slip, même sans le mode) : 1/4 de temps répété, puis retour en place.
        let mut p = Player::new(clicks(120.0, 0.0, 30.0, 48000.0), 120.0, 0.0, 4.0);
        p.sync = false;
        p.play();
        run(&mut p, 0.2);
        let t0 = p.secs();
        p.roll(0.25);
        assert!(p.rolling());
        let start = p.looping.unwrap().0 / sr;
        assert!((start * 8.0 - (start * 8.0).round()).abs() < 1e-6 && start <= t0, "sur la subdivision : {start}");
        run(&mut p, 1.0);
        assert!(p.secs() >= start && p.secs() < start + 0.125 + 1e-3, "reste dans le 1/4 de temps");
        p.roll(0.0);
        assert!(!p.rolling() && p.looping.is_none());
        assert!((p.secs() - (t0 + 1.0)).abs() < 0.01, "retour en place : {}", p.secs());
    }

    #[test]
    fn beat_repeat_rejoue_le_passe() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let run = |p: &mut Player, secs: f64| {
            for _ in 0..(secs * sr) as usize {
                p.render(120.0, None, sr);
            }
        };
        let mut p = Player::new(clicks(120.0, 0.0, 30.0, 48000.0), 120.0, 0.0, 0.0);
        p.sync = false;
        p.play();
        run(&mut p, 2.2); // temps 4,4
        let t0 = p.secs();
        p.beat_repeat(1.0); // fenêtre : temps 3 à 4 (1,5 s à 2 s), déjà entendue
        let (a, b) = p.looping.unwrap();
        assert!((a / sr - 1.5).abs() < 1e-6 && (b / sr - 2.0).abs() < 1e-6, "{a} {b}");
        assert!((p.secs() - (t0 - 0.5)).abs() < 1e-6, "même phase dans la mesure : {}", p.secs());
        run(&mut p, 1.0);
        assert!((1.5..2.0).contains(&p.secs()), "reste dans la fenêtre : {}", p.secs());
        p.beat_repeat(0.0);
        assert!(p.looping.is_none() && !p.rolling());
        assert!((p.secs() - (t0 + 1.0)).abs() < 0.01, "retour en place : {}", p.secs());
        // Trop tôt (rien d'entendu avant) : pas de répétition.
        let mut p = Player::new(clicks(120.0, 0.0, 30.0, 48000.0), 120.0, 0.0, 0.0);
        p.play();
        p.beat_repeat(1.0);
        assert!(p.looping.is_none());
    }

    #[test]
    fn freeze_tient_le_son_et_rend_la_place() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let mut p = Player::new(sine(440.0, 10.0, sr as f32), 120.0, 0.0, 5.0);
        p.sync = false;
        p.play();
        for _ in 0..4800 {
            p.render(120.0, None, sr);
        }
        let t0 = p.secs();
        p.freeze(true);
        assert!(p.frozen());
        // Le son reste présent (énergie stable, pas de trou) et sans claquement.
        let (mut e, mut jump, mut last) = (0.0f64, 0.0f32, 0.0f32);
        for _ in 0..48000 {
            let (l, _) = p.render(120.0, None, sr);
            e += (l * l) as f64;
            jump = jump.max((l - last).abs());
            last = l;
        }
        let rms = (e / 48000.0).sqrt();
        assert!(rms > 0.2, "nuage audible : {rms}");
        assert!(jump < 0.2, "pas de claquement : {jump}");
        // La lecture a continué dessous.
        assert!((p.secs() - (t0 + 1.0)).abs() < 0.01, "{}", p.secs());
        p.freeze(false);
        for _ in 0..4800 {
            p.render(120.0, None, sr);
        }
        assert!(!p.frozen() && p.frz_mix < 1e-3);
    }

    /// Une rampe : la valeur d'un échantillon dit où on est dans le fichier.
    fn ramp(secs: f64, sr: f32) -> Arc<Audio> {
        let n = (secs * sr as f64) as usize;
        Arc::new(Audio { data: (0..n).flat_map(|i| [i as f32 / n as f32; 2]).collect(), sr })
    }

    #[test]
    fn reverse_tenu_puis_retour_en_place() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let run = |p: &mut Player, secs: f64| -> Vec<f32> { (0..(secs * sr) as usize).map(|_| p.render(120.0, None, sr).0).collect() };
        for keylock in [false, true] {
            let mut p = Player::new(ramp(20.0, 48000.0), 120.0, 0.0, 8.0);
            p.sync = false;
            p.keylock = keylock;
            p.play();
            run(&mut p, 0.5);
            let t0 = p.secs();
            p.reverse(true);
            assert!(p.reversed());
            let out = run(&mut p, 1.0);
            // La tête a reculé d'une seconde, et le son descend la rampe (passé le fondu d'entrée).
            assert!((p.secs() - (t0 - 1.0)).abs() < 0.01, "keylock {keylock} : tête à {} au lieu de {}", p.secs(), t0 - 1.0);
            assert!(out[4800..].windows(2).all(|w| w[1] < w[0]), "keylock {keylock} : le son doit reculer");
            let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
            assert!(jump < 0.01, "keylock {keylock} : pas de claquement à l'entrée ({jump})");
            // Relâché : on retombe là où le morceau en serait, et il avance de nouveau.
            p.reverse(false);
            assert!(!p.reversed());
            assert!((p.secs() - (t0 + 1.0)).abs() < 0.01, "keylock {keylock} : retour à {} au lieu de {}", p.secs(), t0 + 1.0);
            let out = run(&mut p, 0.5);
            assert!(out[4800..].windows(2).filter(|w| w[1] > w[0]).count() > out.len() * 8 / 10 - 4800, "keylock {keylock} : le son repart en avant");
            assert!((p.secs() - (t0 + 1.5)).abs() < 0.01, "{}", p.secs());
        }
        // Dans une boucle tenue sans slip : au relâchement, on retombe dans la boucle.
        let mut p = Player::new(ramp(20.0, 48000.0), 120.0, 0.0, 2.0);
        p.sync = false;
        p.keylock = false;
        p.play();
        run(&mut p, 0.1);
        p.set_loop(1.0); // 2 s à 2,5 s
        p.reverse(true);
        run(&mut p, 1.3);
        assert!(p.secs() < 2.0, "la tête sort de la boucle par le bas : {}", p.secs());
        p.reverse(false);
        assert!((2.0..2.5).contains(&p.secs()), "retour dans la boucle : {}", p.secs());
        run(&mut p, 1.0);
        assert!((2.0..2.5).contains(&p.secs()) && p.looping.is_some(), "la boucle tient : {}", p.secs());
        // La boucle quittée, ou le slip coupé, pendant le reverse : le relâchement ramène quand même en place.
        let mut p = Player::new(ramp(20.0, 48000.0), 120.0, 0.0, 6.0);
        p.sync = false;
        p.keylock = false;
        p.set_slip(true);
        p.play();
        run(&mut p, 0.1);
        let t0 = p.secs();
        p.reverse(true);
        run(&mut p, 0.5);
        p.set_loop(0.0);
        p.set_slip(false);
        assert!(p.reversed() && p.secs() < t0, "toujours à l'envers : {}", p.secs());
        run(&mut p, 0.5);
        p.reverse(false);
        assert!((p.secs() - (t0 + 1.0)).abs() < 0.01, "retour en place : {} au lieu de {}", p.secs(), t0 + 1.0);
        // Au début du morceau : la tête s'arrête à zéro, sans rien casser.
        let mut p = Player::new(ramp(20.0, 48000.0), 120.0, 0.0, 0.2);
        p.sync = false;
        p.play();
        run(&mut p, 0.1);
        p.reverse(true);
        let out = run(&mut p, 1.0);
        assert!(p.secs() == 0.0 && out.iter().all(|v| v.is_finite()));
        p.reverse(false);
        assert!((p.secs() - 1.3).abs() < 0.01, "{}", p.secs());
        // Deux appuis de suite, ou un relâchement sans appui : sans effet.
        p.reverse(false);
        assert!((p.secs() - 1.3).abs() < 0.01);
    }

    #[test]
    fn spinback_en_arriere() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let mut p = Player::new(sine(440.0, 10.0, sr as f32), 120.0, 0.0, 5.0);
        p.sync = false;
        p.play();
        for _ in 0..4800 {
            p.render(120.0, None, sr);
        }
        let start = p.secs();
        p.spinback(sr * 0.5);
        let mut back = f64::MAX;
        for _ in 0..(sr as usize) {
            p.render(120.0, None, sr);
            back = back.min(p.secs());
        }
        assert!(!p.playing, "arrêté");
        // Vitesse -3 → 0 sur 0,5 s : 0,75 s de musique en arrière.
        assert!((start - back - 0.75).abs() < 0.02, "{}", start - back);
    }

    #[test]
    fn freinage_vinyle() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        let mut p = Player::new(sine(440.0, 10.0, sr as f32), 120.0, 0.0, 0.0);
        p.sync = false;
        p.play();
        for _ in 0..4800 {
            p.render(120.0, None, sr);
        }
        let start = p.secs();
        p.brake(sr * 0.5); // arrêt en 0,5 s
        let mut out = Vec::new();
        for _ in 0..(sr as usize) {
            out.push(p.render(120.0, None, sr).0);
        }
        assert!(!p.playing, "arrêté");
        // Vitesse qui descend linéairement : on a lu la moitié de 0,5 s.
        assert!((p.secs() - start - 0.25).abs() < 0.01, "{}", p.secs() - start);
        // La hauteur descend (keylock contourné) : moins de passages à zéro en fin de freinage.
        let early = freq(&out[0..2400], sr);
        let late = freq(&out[16800..19200], sr);
        assert!(early > 400.0 && late < early * 0.5, "{early} → {late}");
        // Et ça finit en silence, sans clic.
        assert!(out[23990..].iter().all(|v| v.abs() < 0.02));
        // Reprise normale ensuite.
        p.play();
        for _ in 0..4800 {
            p.render(120.0, None, sr);
        }
        assert!(p.secs() > start + 0.3);
    }

    fn sine(hz: f64, secs: f64, sr: f32) -> Arc<Audio> {
        let n = (secs * sr as f64) as usize;
        let data = (0..n).flat_map(|i| {
            let v = (std::f64::consts::TAU * hz * i as f64 / sr as f64).sin() as f32 * 0.5;
            [v, v]
        });
        Arc::new(Audio { data: data.collect(), sr })
    }

    /// Fréquence d'un signal par ses passages à zéro (montants).
    fn freq(x: &[f32], sr: f64) -> f64 {
        let ups: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).collect();
        (ups.len() - 1) as f64 * sr / (ups[ups.len() - 1] - ups[0]) as f64
    }

    #[test]
    fn keylock_garde_la_hauteur() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        for (keylock, want) in [(true, 440.0), (false, 484.0)] {
            let mut p = Player::new(sine(440.0, 10.0, 44100.0), 120.0, 0.0, 1.0);
            p.sync = false;
            p.pitch = 0.1; // 10 % plus vite
            p.set_keylock(keylock);
            p.play();
            let out: Vec<f32> = (0..sr as usize * 2).map(|_| p.render(120.0, None, sr).0).collect();
            let f = freq(&out[4800..], sr);
            assert!((f - want).abs() < 3.0, "keylock {keylock} : {f:.1} Hz au lieu de {want}");
            // Le tempo, lui, change dans les deux cas : 2 s à +10 % = 2,2 s de morceau.
            assert!((p.secs() - 3.2).abs() < 0.01, "position {:.3}", p.secs());
        }
    }

    #[test]
    fn transposition_sans_changer_le_tempo() {
        let _cpu = crate::heavy_test();
        let sr = 48000.0;
        // +1 demi-ton (466 Hz), -2 (392 Hz), +1 à 10 % plus vite : la hauteur suit la transposition seule.
        for (semis, pitch, want) in [(1, 0.0, 466.16), (-2, 0.0, 392.0), (1, 0.1, 466.16)] {
            let mut p = Player::new(sine(440.0, 10.0, 44100.0), 120.0, 0.0, 1.0);
            p.sync = false;
            p.pitch = pitch;
            p.set_keylock(false); // la transposition passe quand même par les grains
            p.set_transpose(semis);
            p.play();
            let out: Vec<f32> = (0..sr as usize * 2).map(|_| p.render(120.0, None, sr).0).collect();
            let f = freq(&out[4800..], sr);
            assert!((f - want).abs() < 3.0, "{semis:+} demi-ton(s) : {f:.1} Hz au lieu de {want}");
            let secs = 1.0 + 2.0 * (1.0 + pitch);
            assert!((p.secs() - secs).abs() < 0.01, "le tempo ne bouge pas : position {:.3}", p.secs());
        }
    }

    #[test]
    fn keylock_transparent_sans_changement_de_tempo() {
        let _cpu = crate::heavy_test();
        let audio = clicks(120.0, 0.0, 5.0, 48000.0);
        let mut noisy = audio.data.clone();
        for (i, v) in noisy.iter_mut().enumerate() {
            *v += ((i as f32 * 0.37).sin() * 0.3).fract(); // du contenu partout
        }
        let audio = Arc::new(Audio { data: noisy, sr: 48000.0 });
        let mut p = Player::new(audio.clone(), 120.0, 0.0, 1.0);
        p.sync = false;
        p.env = 1.0; // sans la rampe de départ, qui décale la position de 2 ms
        p.play();
        let mut worst = 0f32;
        for i in 0..48000 {
            let pos = p.pos;
            let (l, _) = p.render(120.0, None, 48000.0);
            if i > 2000 {
                worst = worst.max((l - audio.data[pos as usize * 2]).abs());
            }
        }
        assert!(worst < 1e-3, "le keylock à vitesse 1 rend le son tel quel (écart {worst})");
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

    #[test]
    fn scratch_suit_la_main_puis_reprend() {
        let _cpu = crate::heavy_test();
        let sr = 44100.0;
        // Signal partout non nul : on entend si la tête bouge.
        let data: Vec<f32> = (0..(20.0 * sr) as usize).flat_map(|i| {
            let x = ((i as f32) * 0.03).sin() * 0.5;
            [x, x]
        }).collect();
        let mut p = Player::new(Arc::new(Audio { data, sr: sr as f32 }), 120.0, 0.0, 5.0);
        p.keylock = false;
        p.sync = false;
        p.play();
        p.slip = true;
        for _ in 0..4410 {
            p.render(120.0, None, sr);
        }
        let at = p.secs();
        // La main ramène le disque 1 s en arrière : la tête recule, en jouant le son à l'envers.
        p.scratch(Some(at - 1.0));
        let mut heard = 0.0f32;
        for _ in 0..(0.3 * sr) as usize {
            heard = heard.max(p.render(120.0, None, sr).0.abs());
        }
        assert!((p.secs() - (at - 1.0)).abs() < 0.02, "la tête a rejoint la main : {} au lieu de {}", p.secs(), at - 1.0);
        assert!(heard > 0.1, "on entend le geste");
        // La main tient le disque immobile : silence.
        let mut quiet = 0.0f32;
        for _ in 0..(0.1 * sr) as usize {
            quiet = quiet.max(p.render(120.0, None, sr).0.abs());
        }
        assert!(quiet < 1e-3, "disque immobile muet : {quiet}");
        // Lâché en slip : le morceau reprend là où il en serait (0,4 s plus loin), toujours en lecture.
        p.scratch(None);
        assert!(p.playing);
        assert!((p.secs() - (at + 0.4)).abs() < 0.01, "reprise en slip : {} au lieu de {}", p.secs(), at + 0.4);
        assert!(!p.scratching());
    }
    #[test]
    fn stems_doses_et_fichier_intact() {
        // Quatre « instruments » : le morceau est leur somme ; les stems gardent voix, batterie, basse.
        let (sr, n) = (44100.0f32, 4410);
        let wave = |f: f32, a: f32| (0..n).map(move |i| a * (std::f32::consts::TAU * f * i as f32 / sr).sin());
        let src: [Vec<f32>; 4] = [wave(440.0, 0.2).collect(), wave(97.0, 0.25).collect(), wave(55.0, 0.3).collect(), wave(1250.0, 0.1).collect()];
        let q = |x: f32| (x * 32768.0).round() as i16;
        let mut data = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s: f32 = src.iter().map(|v| v[i]).sum();
            data.extend([s, s]);
        }
        let mut p = Player::new(Arc::new(Audio { data, sr }), 120.0, 0.0, 0.0);
        let stems: [Vec<i16>; 3] = std::array::from_fn(|k| src[k].iter().flat_map(|x| [q(*x), q(*x)]).collect());
        p.stems = Some(Arc::new(Stems { data: stems }));
        let at = 1234.25;
        // Tout ouvert : exactement le fichier.
        assert_eq!(p.src(at), read(&p.audio.data, at));
        let near = |a: (f32, f32), b: f32| (a.0 - b).abs() < 2e-3 && (a.1 - b).abs() < 2e-3;
        let only = |ks: &[usize]| ks.iter().map(|k| read(&src[*k].iter().flat_map(|x| [*x, *x]).collect::<Vec<_>>(), at).0).sum::<f32>();
        // A cappella : la voix seule.
        p.stem_cur = [1.0, 0.0, 0.0, 0.0];
        assert!(near(p.src(at), only(&[0])), "{:?} / {}", p.src(at), only(&[0]));
        // Instrumental : tout sauf la voix (la mélodie vient du reste du morceau).
        p.stem_cur = [0.0, 1.0, 1.0, 1.0];
        assert!(near(p.src(at), only(&[1, 2, 3])));
        // Mélodie seule, basse à moitié.
        p.stem_cur = [0.0, 0.0, 0.5, 1.0];
        assert!(near(p.src(at), only(&[3]) + 0.5 * only(&[2])));
        // La consigne est suivie en douceur, sans saut.
        p.stem_cur = [1.0; 4];
        p.stem_gain = [0.0, 1.0, 1.0, 1.0];
        p.smooth_stems();
        assert!(p.stem_cur[0] > 0.99 && p.stem_cur[0] < 1.0);
    }
}
