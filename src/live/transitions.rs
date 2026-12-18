//! Transitions automatiques, répétition au casque, automix.

use super::*;

impl Control {
    // ─── Transitions automatiques ───────────────────────────────────────────

    pub(crate) fn timed(&self, beat: f64, what: Timed) {
        let _ = self.tx.send(Cmd::At { beat, what });
    }

    /// Filtre d'un deck programmé, suivi par la console affichée.
    pub(crate) fn timed_filter(&mut self, beat: f64, d: usize, x: f32) {
        self.timed(beat, Timed::Deck(d, DeckOp::Filter(x)));
        self.planned.push((beat, Planned::Filter(d, x)));
    }

    /// `mix a b 16` : transition de `from` vers `to` sur `bars` mesures, à partir de la
    /// prochaine mesure. `to` part synchronisé, basses coupées ; crossfader (ou volumes) en
    /// fondu ; à mi-chemin les basses passent de l'un à l'autre ; à la fin, `from` s'arrête.
    pub fn mix(&mut self, from: usize, to: usize, bars: f32, shared: &Shared) -> bool {
        let (fl, tl) = (deck_letter(from), deck_letter(to));
        if from == to {
            say("  mix : deux decks différents (`mix a b 16`)");
            return false;
        }
        if self.track(to).is_none() {
            say(format!("  mix : pas de morceau prêt sur {tl}"));
            return false;
        }
        if !shared.running.load(Ordering::Relaxed) {
            say("  mix : rien ne joue — lance d'abord un morceau");
            return false;
        }
        if self.mixing.is_some() {
            say("  mix : une transition est déjà en cours (`mix cancel` pour l'arrêter)");
            return false;
        }
        let bars = bars.clamp(1.0, 64.0) as f64;
        let mb = shared.pos_now() * 4.0;
        let mut b0 = (mb / 4.0).ceil() * 4.0;
        if b0 - mb < 1.0 {
            b0 += 4.0;
        }
        let len = bars * 4.0;
        let end = b0 + len;
        // Celui qui entre : synchronisé, sans basses, lancé (il part sur son « un »).
        if !shared.deck(to).sync {
            self.deck_cmd(to, DeckOp::Sync(true));
        }
        self.set_deck_eq(to, 0, 0.0);
        if !shared.deck(to).playing && !shared.deck(to).waiting {
            self.deck_cmd(to, DeckOp::Toggle);
        }
        // Le fondu : au crossfader si les deux decks sont de part et d'autre, sinon aux volumes.
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let target = if sb == SIDE_B { 1.0 } else { 0.0 };
            self.timed(b0, Timed::Xfade { to: target, bars: bars as f32 });
            self.planned.push((end, Planned::Xf(target)));
        } else {
            let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
            self.set_vol(to, 0.0);
            let steps = (bars * 4.0) as usize;
            for k in 1..=steps {
                let t = k as f32 / steps as f32;
                let at = b0 + len * t as f64;
                self.timed(at, Timed::Deck(to, DeckOp::Vol(vt * t)));
                self.timed(at, Timed::Deck(from, DeckOp::Vol(vf * (1.0 - t))));
            }
            self.planned.push((end, Planned::Vol(to, vt)));
            self.planned.push((end, Planned::Vol(from, 0.0)));
            // Le volume de `from` revient une fois arrêté (pour le prochain morceau).
            self.timed(end + 1.0, Timed::Deck(from, DeckOp::Vol(vf)));
            self.planned.push((end + 1.0, Planned::Vol(from, vf)));
        }
        // Échange des basses, sur une mesure, à mi-chemin.
        let mid = b0 + ((len / 2.0) / 4.0).round() * 4.0;
        self.timed(mid, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
        self.timed(mid, Timed::Deck(to, DeckOp::Eq(0, 1.0)));
        self.planned.push((mid, Planned::Eq(from, 0, 0.0)));
        self.planned.push((mid, Planned::Eq(to, 0, 1.0)));
        // Fin : `from` s'arrête, puis ses basses reviennent (prêt pour le morceau suivant).
        self.timed(end, Timed::Deck(from, DeckOp::Pause));
        self.timed(end + 1.0, Timed::Deck(from, DeckOp::Eq(0, 1.0)));
        self.planned.push((end + 1.0, Planned::Eq(from, 0, 1.0)));
        self.mixing = Some((from, to, b0, end));
        say(format!("  ⇄ mix {fl} → {tl} sur {bars} mesures : départ à la mesure {}, basses échangées à mi-chemin", (b0 / 4.0) as i64 + 1));
        true
    }

    /// L'autre deck d'une transition : un morceau prêt, de préférence à l'arrêt et de l'autre côté du crossfader.
    pub fn other_deck(&self, from: usize, shared: &Shared) -> Option<usize> {
        let ready = |d: usize| d != from && self.media[d].as_ref().is_some_and(|m| !m.loading);
        let side = self.strips[from].assign;
        let opposite = |d: usize| matches!((side, self.strips[d].assign), (SIDE_A, SIDE_B) | (SIDE_B, SIDE_A));
        let mut v: Vec<usize> = (0..DECKS).filter(|&d| ready(d)).collect();
        v.sort_by_key(|&d| (shared.deck(d).playing, !opposite(d), d));
        v.first().copied()
    }

    /// Passe la salle de `from` à `to` à partir du temps `at`, en `bars` mesures (0 : coupure nette).
    pub(crate) fn plan_fade(&mut self, from: usize, to: usize, at: f64, bars: f64) {
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        let end = at + bars * 4.0;
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let target = if sb == SIDE_B { 1.0 } else { 0.0 };
            self.timed(at, Timed::Xfade { to: target, bars: bars as f32 });
            self.planned.push((end, Planned::Xf(target)));
            return;
        }
        let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
        self.set_vol(to, 0.0);
        let steps = ((bars * 4.0) as usize).max(1);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let when = if bars == 0.0 { at } else { at + bars * 4.0 * t as f64 };
            self.timed(when, Timed::Deck(to, DeckOp::Vol(vt * t)));
            self.timed(when, Timed::Deck(from, DeckOp::Vol(vf * (1.0 - t))));
        }
        self.planned.push((end, Planned::Vol(to, vt)));
        // Le volume de `from` revient une fois arrêté (pour le prochain morceau).
        self.timed(end + 2.0, Timed::Deck(from, DeckOp::Vol(vf)));
        self.planned.push((end + 2.0, Planned::Vol(from, vf)));
    }

    /// Lance `to` pile sur le temps `at` (son « 1 » sur le « 1 » du set).
    pub(crate) fn plan_start(&mut self, to: usize, at: f64, shared: &Shared) {
        // Le pilote a demandé un saut de tempo : il tombe quand le morceau entre.
        if let Some(b) = self.jump_tempo.take() {
            self.timed(at, Timed::Bpm(b));
        }
        if !shared.deck(to).playing && !shared.deck(to).waiting {
            self.timed(at - 0.5, Timed::Deck(to, DeckOp::Toggle));
        }
    }

    /// Amène la salle de `from` vers `to` : équilibre `t0` → `t1` (0 = tout `from`, 1 = tout `to`)
    /// à partir du temps `at`, en `bars` mesures. Au crossfader si les decks sont de part et d'autre,
    /// sinon aux volumes (les deux pleins au milieu, comme un DJ qui monte l'un avant de baisser l'autre).
    pub(crate) fn plan_blend(&mut self, from: usize, to: usize, at: f64, bars: f64, t0: f32, t1: f32) {
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        let end = at + bars * 4.0;
        if (sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A) {
            let pos = |t: f32| if sb == SIDE_B { t } else { 1.0 - t };
            if (t0 - t1).abs() > 0.0 {
                self.timed(at - 0.01, Timed::Xfade { to: pos(t0), bars: 0.0 });
            }
            self.timed(at, Timed::Xfade { to: pos(t1), bars: bars as f32 });
            self.planned.push((end, Planned::Xf(pos(t1))));
            return;
        }
        let (vf, vt) = (self.strips[from].vol, self.strips[to].vol.max(0.5));
        // Au plus 16 pas : le moteur garde un nombre limité d'actions datées.
        let steps = ((bars * 4.0) as usize).clamp(1, 16);
        for k in 0..=steps {
            let t = t0 + (t1 - t0) * k as f32 / steps as f32;
            let when = at + bars * 4.0 * k as f64 / steps as f64;
            self.timed(when, Timed::Deck(to, DeckOp::Vol(vt * (2.0 * t).min(1.0))));
            self.timed(when, Timed::Deck(from, DeckOp::Vol(vf * (2.0 * (1.0 - t)).min(1.0))));
        }
        self.planned.push((end, Planned::Vol(to, vt * (2.0 * t1).min(1.0))));
        self.planned.push((end, Planned::Vol(from, vf * (2.0 * (1.0 - t1)).min(1.0))));
    }

    /// Fin d'une transition : `from` s'arrête au temps `end`, puis tout ce que la transition a
    /// touché sur lui revient (volume, basses, filtre, effet, boucle), prêt pour le morceau suivant.
    pub(crate) fn plan_release(&mut self, from: usize, to: usize, end: f64, vol: f32) {
        self.timed(end, Timed::Deck(from, DeckOp::Pause));
        let after = end + 1.0;
        self.timed(after, Timed::Deck(from, DeckOp::Loop(0.0)));
        self.timed(after, Timed::Deck(from, DeckOp::Roll(0.0)));
        self.timed(after, Timed::Deck(from, DeckOp::Fx { kind: 0, beats: 0.5, amt: 0.0 }));
        self.timed(after, Timed::Deck(from, DeckOp::Eq(0, 1.0)));
        self.planned.push((after, Planned::Eq(from, 0, 1.0)));
        self.timed_filter(after, from, 0.0);
        for k in 0..4 {
            self.timed(after, Timed::Deck(from, DeckOp::Stem(k, 1.0)));
        }
        let (sa, sb) = (self.strips[from].assign, self.strips[to].assign);
        if !((sa == SIDE_A && sb == SIDE_B) || (sa == SIDE_B && sb == SIDE_A)) {
            let v = vol.max(0.5);
            self.timed(after + 1.0, Timed::Deck(from, DeckOp::Vol(v)));
            self.planned.push((after + 1.0, Planned::Vol(from, v)));
        }
    }

    /// Échange des basses sur le « 1 » du temps `at` (arrondi à la mesure).
    pub(crate) fn plan_bass_swap(&mut self, from: usize, to: usize, at: f64) {
        let at = (at / 4.0).round() * 4.0;
        self.timed(at, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
        self.timed(at, Timed::Deck(to, DeckOp::Eq(0, 1.0)));
        self.planned.push((at, Planned::Eq(from, 0, 0.0)));
        self.planned.push((at, Planned::Eq(to, 0, 1.0)));
    }

    /// Effet du master monté sur `bars` mesures (reverb, flanger…), puis remis comme avant au temps `end`.
    pub(crate) fn plan_master_rise(&mut self, slot: usize, from: usize, b0: f64, bars: f64, filter_to: f32) -> f64 {
        let len = bars * 4.0;
        let beats = crate::engine::MFX[slot].1;
        let steps = (len as usize).clamp(1, 32);
        for k in 0..steps {
            let t = (k + 1) as f32 / steps as f32;
            let at = b0 + len * k as f64 / steps as f64;
            let amt = 0.25 + 0.75 * t;
            self.timed(at, Timed::Mfx { slot, on: true, amt, beats });
            self.planned.push((at, Planned::Mfx(slot, true, amt)));
            if filter_to != 0.0 {
                self.timed_filter(at, from, filter_to * t);
            }
        }
        let end = b0 + len;
        let (was_on, amt, beats) = self.mfx[slot];
        self.timed(end, Timed::Mfx { slot, on: was_on, amt, beats });
        self.planned.push((end, Planned::Mfx(slot, was_on, amt)));
        end
    }

    /// Les deux côtés d'une transition, pour `tr auto` (tempo, tonalité entendue, énergie, structure).
    pub(crate) fn mix_side(&self, d: usize) -> Option<crate::pilot::Side<'_>> {
        let m = self.media[d].as_ref().filter(|m| !m.loading)?;
        let energy = self.library.iter().find(|e| e.path == m.path).and_then(|e| e.energy()).or(m.meta.energy).unwrap_or(3.0);
        Some(crate::pilot::Side { bpm: m.meta.bpm, key: self.deck_key(d), energy, beats: m.meta.beat_at(m.secs), parts: m.parts.as_deref() })
    }

    /// Transitions toutes prêtes, sur la prochaine mesure (voir `TRANSITIONS`), ou `auto` : la mieux
    /// adaptée aux deux morceaux. `decks` : (de, vers) ; sinon du morceau qui mène vers l'autre deck prêt.
    /// `bars` : durée (transitions longues).
    pub fn transition(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) -> bool {
        let Some(kind) = transition_kind(kind) else {
            say(format!("  transition inconnue '{kind}' — {}{}", TRANSITIONS.join(", "), lang::did_you_mean(kind, TRANSITIONS)));
            return false;
        };
        let from = decks.0.or_else(|| self.mix_target(shared).map(|(d, _)| d));
        let Some(from) = from else {
            say("  transition : rien ne joue");
            return false;
        };
        let Some(to) = decks.1.or_else(|| self.other_deck(from, shared)) else {
            say("  transition : charge d'abord le morceau suivant sur un autre deck");
            return false;
        };
        if kind == "auto" {
            let (Some(o), Some(i)) = (self.mix_side(from), self.mix_side(to)) else {
                say("  transition : il faut un morceau sur chacun des deux decks");
                return false;
            };
            let (k, b, why) = crate::pilot::choose(&o, &i);
            // Le choix par défaut (rien de particulier entre les deux morceaux) : ton style d'abord.
            let (k, b, why) = match (k, self.style_pick(shared, from, to)) {
                ("basses", Some((s, sb, pct))) => (s, sb, format!("{why} ; ton style : {s} ({pct} % de tes transitions)")),
                _ => (k, b, why),
            };
            // Deux morceaux séparés : on passe la main couche par couche plutôt que par les seules basses.
            let (k, why) = if k == "basses" && shared.deck(from).stems.is_some() && shared.deck(to).stems.is_some() { ("stems", format!("{why} ; les deux ont leurs stems : couche par couche")) } else { (k, why) };
            say(format!("  auto → {} : {why}", transition_label(k, b as f64)));
            return self.transition(k, (Some(from), Some(to)), Some(bars.unwrap_or(b)), shared);
        }
        if kind == "fondu" {
            return self.mix(from, to, bars.unwrap_or(self.mix_bars), shared);
        }
        let (fl, tl) = (deck_letter(from), deck_letter(to));
        if from == to || self.track(to).is_none() || self.track(from).is_none() {
            say("  transition : il faut un morceau sur chacun des deux decks");
            return false;
        }
        if !shared.deck(from).playing {
            say(format!("  transition : {fl} ne joue pas"));
            return false;
        }
        if kind == "stems" && shared.deck(to).stems.is_none() {
            say(format!("  transition par stems : {tl} n'a pas encore ses stems (`stems {}`, ou `tr basses`)", tl.to_ascii_lowercase()));
            return false;
        }
        if self.mixing.is_some() {
            say("  transition : une autre est déjà en cours (`mix cancel` pour l'arrêter)");
            return false;
        }
        let default = match kind {
            "filtre" | "reverb" | "boucle" => 4.0,
            "basses" | "stems" => 8.0,
            "pont" => 16.0,
            "jet" | "hachage" => 2.0,
            _ => 1.0,
        };
        let bars = bars.unwrap_or(default).clamp(1.0, 64.0) as f64;
        let mb = shared.pos_now() * 4.0;
        let mut b0 = (mb / 4.0).ceil() * 4.0;
        if b0 - mb < 1.5 {
            b0 += 4.0;
        }
        if !shared.deck(to).sync {
            self.deck_cmd(to, DeckOp::Sync(true));
        }
        let slot = match kind {
            "reverb" => Some(1),
            "jet" => Some(3),
            _ => None,
        };
        self.mix_fx = matches!(kind, "filtre" | "reverb" | "jet" | "boucle" | "roll" | "drop" | "hachage").then(|| (from, self.strips[from].filter, slot.unwrap_or(1), self.mfx[slot.unwrap_or(1)]));
        self.set_deck_eq(to, 0, 1.0);
        let vol = self.strips[from].vol;
        let len = bars * 4.0;
        let mut note = String::new();
        let end = match kind {
            // Le morceau entre d'un coup sur le « 1 », l'autre s'arrête.
            "coupure" => {
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, 0.0);
                self.timed(b0, Timed::Deck(from, DeckOp::Pause));
                b0
            }
            // L'écho prend le dernier temps, puis sa traîne passe sur le morceau qui entre.
            "echo" => {
                self.echo[from] = 0.0;
                self.timed(b0 - 1.0, Timed::Deck(from, DeckOp::EchoOut));
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, 0.0);
                b0
            }
            // Une mesure de freinage (ou de spinback), puis le suivant tombe sur le « 1 ».
            "frein" | "spinback" => {
                let op = if kind == "frein" { DeckOp::Brake(4.0) } else { DeckOp::Spinback(2.0) };
                self.timed(b0, Timed::Deck(from, op));
                self.plan_start(to, b0 + 4.0, shared);
                self.plan_fade(from, to, b0 + 4.0, 0.0);
                b0 + 4.0
            }
            // Le sortant monte en passe-haut pendant le fondu ; les basses s'échangent à mi-chemin.
            "filtre" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_fade(from, to, b0, bars);
                let steps = (len as usize).clamp(1, 32);
                for k in 1..=steps {
                    let x = 0.85 * k as f32 / steps as f32;
                    self.timed_filter(b0 + len * k as f64 / steps as f64, from, x);
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // La reverb du master monte sur le sortant, qui s'éclaircit ; le suivant entre sur le « 1 »,
            // la reverb s'arrête avec lui (sa traîne s'éteint seule).
            "reverb" => {
                let end = self.plan_master_rise(1, from, b0, bars, 0.6);
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Jet : le flanger du master balaie le sortant, le suivant tombe sur le « 1 ».
            "jet" => {
                let end = self.plan_master_rise(3, from, b0, bars, 0.0);
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Échange des basses : le suivant entre plein, sans basses, sur une mesure ; les deux jouent
            // ensemble ; sur le « 1 » de la mi-temps, les basses passent d'un coup ; le sortant s'efface.
            "basses" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                let half = (bars / 2.0).max(1.0).round();
                self.plan_blend(from, to, b0, 1.0, 0.0, 0.5);
                self.plan_bass_swap(from, to, b0 + half * 4.0);
                self.plan_blend(from, to, b0 + half * 4.0, (bars - half).max(1.0), 0.5, 1.0);
                let end = b0 + half * 4.0 + (bars - half).max(1.0) * 4.0;
                self.plan_release(from, to, end, vol);
                note = format!(", basses échangées à la mesure {}", ((b0 + half * 4.0) / 4.0) as i64 + 1);
                end
            }
            // Sortie en boucle : le sortant se fige sur une mesure qui raccourcit (1 → ½ → ¼),
            // s'éclaircit et s'efface pendant que le suivant entre.
            "boucle" => {
                self.set_deck_eq(to, 0, 0.0);
                self.timed(b0, Timed::Deck(from, DeckOp::Loop(4.0)));
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                self.timed(b0 + len * 0.5, Timed::Deck(from, DeckOp::LoopScale(0.5)));
                if len >= 8.0 {
                    self.timed(b0 + len * 0.75, Timed::Deck(from, DeckOp::LoopScale(0.5)));
                }
                for k in 1..=4 {
                    self.timed_filter(b0 + len * k as f64 / 4.0 - 0.01, from, 0.2 * k as f32);
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // Roll qui s'accélère sur la dernière mesure (1 → ½ → ¼ → ⅛ de temps), puis le suivant claque sur le « 1 ».
            "roll" => {
                for (k, beats) in [1.0, 0.5, 0.25, 0.125].iter().enumerate() {
                    self.timed(b0 + k as f64, Timed::Deck(from, DeckOp::Roll(*beats)));
                    self.timed_filter(b0 + k as f64, from, 0.15 * (k + 1) as f32);
                }
                let end = b0 + 4.0;
                self.timed(end, Timed::Deck(from, DeckOp::Roll(0.0)));
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Montée d'une mesure (passe-haut et écho qui grimpent), puis le suivant entre directement dans son drop.
            "drop" => {
                let entry = self.media[to].as_ref().and_then(|m| {
                    let p = m.parts.as_deref()?;
                    let s = p.sections.iter().find(|s| s.part == crate::structure::Part::Drop).or_else(|| p.sections.iter().find(|s| s.part == crate::structure::Part::Main))?;
                    Some((m.meta.secs_at(s.bar as f64 * 4.0).max(0.0), s.bar))
                });
                match entry {
                    Some((secs, bar)) if !shared.deck(to).playing => {
                        self.deck_cmd(to, DeckOp::Cue { secs, play: false });
                        note = format!(", il entre à sa mesure {}", bar + 1);
                    }
                    _ => note = " (pas de drop repéré : il entre où il est)".into(),
                }
                for k in 0..4 {
                    self.timed_filter(b0 + k as f64, from, 0.2 * (k + 1) as f32);
                    self.timed(b0 + k as f64, Timed::Deck(from, DeckOp::Echo { send: 0.15 * (k + 1) as f32, fb: 0.5, beats: 0.5 }));
                }
                let end = b0 + 4.0;
                self.timed(end, Timed::Deck(from, DeckOp::Echo { send: self.echo[from], fb: 0.45, beats: self.echo_beats[from] }));
                self.plan_start(to, end, shared);
                self.plan_fade(from, to, end, 0.0);
                self.plan_release(from, to, end, vol);
                end
            }
            // Hachage : un gate en croches de plus en plus marqué sur le sortant pendant que le suivant monte.
            "hachage" => {
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                let steps = (bars as usize).clamp(1, 16);
                for k in 0..steps {
                    let amt = 0.5 + 0.5 * (k + 1) as f32 / steps as f32;
                    self.timed(b0 + 4.0 * k as f64, Timed::Deck(from, DeckOp::Fx { kind: 1, beats: 0.5, amt }));
                }
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                b0 + len
            }
            // Passage par stems : le suivant entre par sa batterie ; au quart, les basses changent de
            // deck ; à la moitié, sa mélodie entre et la batterie du sortant se tait ; aux trois quarts,
            // sa voix prend la place de celle du sortant, qui finit de s'effacer.
            "stems" => {
                let out_stems = shared.deck(from).stems.is_some();
                for (k, g) in [0.0, 1.0, 0.0, 0.0].into_iter().enumerate() {
                    self.deck_cmd(to, DeckOp::Stem(k, g));
                }
                self.plan_start(to, b0, shared);
                let q = (bars / 4.0).max(0.25).round().max(1.0) * 4.0;
                let q = if q * 4.0 > len { (len / 4.0).max(1.0) } else { q };
                self.plan_blend(from, to, b0, 1.0, 0.0, 0.5);
                self.timed(b0 + q, Timed::Deck(to, DeckOp::Stem(2, 1.0)));
                self.timed(b0 + q, Timed::Deck(from, DeckOp::Eq(0, 0.0)));
                self.planned.push((b0 + q, Planned::Eq(from, 0, 0.0)));
                self.timed(b0 + 2.0 * q, Timed::Deck(to, DeckOp::Stem(3, 1.0)));
                if out_stems {
                    self.timed(b0 + 2.0 * q, Timed::Deck(from, DeckOp::Stem(1, 0.0)));
                }
                self.timed(b0 + 3.0 * q, Timed::Deck(to, DeckOp::Stem(0, 1.0)));
                if out_stems {
                    self.timed(b0 + 3.0 * q, Timed::Deck(from, DeckOp::Stem(0, 0.0)));
                    self.timed(b0 + 3.0 * q, Timed::Deck(from, DeckOp::Stem(3, 0.0)));
                }
                let end = b0 + len;
                self.plan_blend(from, to, (end - 4.0).max(b0 + 3.0 * q), 1.0, 0.5, 1.0);
                self.plan_release(from, to, end, vol);
                note = if out_stems { ", couche par couche".into() } else { format!(", couche par couche ({fl} sans stems : ses basses puis son volume)") };
                end
            }
            // Pont de tempo : fondu avec basses échangées, pendant que le tempo glisse vers celui du suivant.
            _ => {
                let target = self.media[to].as_ref().map_or(shared.bpm(), |m| m.meta.bpm as f32);
                for d in [from, to] {
                    if !shared.deck(d).keylock {
                        self.deck_cmd(d, DeckOp::Keylock(true));
                    }
                }
                self.set_deck_eq(to, 0, 0.0);
                self.plan_start(to, b0, shared);
                self.plan_blend(from, to, b0, bars, 0.0, 1.0);
                self.timed(b0, Timed::BpmRamp { bpm: target, bars: bars as f32 });
                self.plan_bass_swap(from, to, b0 + len / 2.0);
                self.plan_release(from, to, b0 + len, vol);
                note = format!(", tempo {:.1} → {target:.1} bpm (keylock)", shared.bpm());
                b0 + len
            }
        };
        self.mixing = Some((from, to, b0, end));
        say(format!("  ⇄ transition {} {fl} → {tl} : à la mesure {}{note}", transition_label(kind, bars), (b0 / 4.0) as i64 + 1));
        true
    }


    /// Tempo réglé depuis le chiffre de la fenêtre. Pour le maître (`None`) ou un deck synchronisé,
    /// c'est le tempo de la soirée qui change (calé sur ce que joue ce deck) ; pour un deck libre,
    /// son pitch. Rien n'est écrit au journal : on glisse, ça suit.
    pub fn set_tempo(&mut self, d: Option<usize>, bpm: f32, shared: &Shared) {
        if !bpm.is_finite() || bpm <= 0.0 {
            return;
        }
        // Un deck meneur joué au pitch entraîne le tempo de la soirée : c'est lui qu'on règle.
        if d.is_none()
            && let Some(l) = (0..DECKS).find(|&k| { let v = shared.deck(k); v.leader && v.playing && !v.sync && v.player })
        {
            return self.set_tempo(Some(l), bpm, shared);
        }
        let master = shared.bpm();
        let target = match d {
            Some(d) if !shared.deck(d).sync => {
                let Some(orig) = self.track(d).map(|t| t.meta.bpm).filter(|b| *b > 0.0) else { return };
                let p = (bpm as f64 / orig - 1.0).clamp(-0.5, 0.5);
                self.deck_cmd(d, DeckOp::Pitch(p));
                return;
            }
            // Un morceau à 70 calé sur 140 joue à la moitié : on garde ce rapport.
            Some(d) => {
                let now = shared.deck(d).bpm;
                if now > 0.0 { master * bpm / now } else { bpm }
            }
            None => bpm,
        };
        if self.external {
            return;
        }
        let _ = self.tx.send(Cmd::Bpm { bpm: target.clamp(20.0, 400.0), bars: 0.0 });
    }


    // ─── Répétition d'une transition ────────────────────────────────────────

    /// Rejoue `f` à blanc : ce qu'elle envoie au moteur est gardé (rien ne joue), ce qu'elle dit
    /// aussi, et la console revient exactement comme avant. Rend son résultat, les commandes, les messages.
    pub(crate) fn dry_run<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> (R, Vec<Cmd>, Vec<String>) {
        let (tx, rx) = mpsc::channel();
        let real = std::mem::replace(&mut self.tx, Tx::new(tx));
        let saved = (self.strips, self.xf, self.eq, self.filter, self.mfx, self.echo, self.echo_beats, self.mixing, self.mix_fx, self.jump_tempo, self.keylock, self.semis, self.bridge);
        let (planned, waiting) = (self.planned.clone(), self.after_stems.len());
        // Un fondu d'instantané en cours est mis de côté : l'essai ne doit ni l'arrêter ni le voir.
        let fade = self.snap_fade.take();
        HEARD.with(|h| *h.borrow_mut() = Some(Vec::new()));
        let r = f(self);
        let heard = HEARD.with(|h| h.borrow_mut().take()).unwrap_or_default();
        self.snap_fade = fade;
        self.tx = real;
        (self.strips, self.xf, self.eq, self.filter, self.mfx, self.echo, self.echo_beats, self.mixing, self.mix_fx, self.jump_tempo, self.keylock, self.semis, self.bridge) = saved;
        self.planned = planned;
        self.after_stems.truncate(waiting);
        (r, rx.try_iter().collect(), heard)
    }

    /// Le script `.mix` d'une répétition : l'état d'ici (decks, console), puis la transition telle
    /// qu'elle partirait maintenant, jusqu'à deux mesures après sa fin. Rend le script et sa durée.
    pub fn rehearse_script(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) -> Option<(String, f64)> {
        self.rehearse_script_from(kind, decks, bars, None, &|_| Vec::new(), shared)
    }

    /// Comme `rehearse_script`, pour une transition qui ne part pas d'ici : `jump` fait sauter le
    /// tempo à celui du morceau qui entre ; `cues` reçoit l'avance (en temps du maître) entre
    /// maintenant et le début de la transition, et rend les lignes qui placent les decks là où
    /// ils seront à ce moment-là (elles passent après l'état d'ici, donc elles l'emportent).
    pub(crate) fn rehearse_script_from(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, jump: Option<f32>, cues: &dyn Fn(f64) -> Vec<String>, shared: &Shared) -> Option<(String, f64)> {
        if self.mixing.is_some() {
            say("  essai : une transition est déjà en cours — l'essai se fait avant");
            return None;
        }
        let mut snap = self.script_snapshot(shared);
        let ((ok, mixing), cmds, heard) = self.dry_run(|c| {
            if jump.is_some() {
                c.jump_tempo = jump;
            }
            let ok = c.transition(kind, decks, bars, shared);
            (ok, c.mixing)
        });
        for h in heard {
            say(format!("  🎧 essai · {}", h.trim_start()));
        }
        if !ok {
            return None;
        }
        let now = shared.pos_now() * 4.0;
        let end = mixing.map_or(now + 16.0, |m| m.3);
        snap.extend(cues((mixing.map_or(now, |m| m.2) - now).max(0.0)));
        let secs = ((end + 8.0 - now) * 60.0 / f64::from(shared.bpm().max(20.0))).clamp(4.0, 120.0);
        let mut j = crate::mixcode::Journal::new(PathBuf::new());
        for l in snap {
            j.push_at_start(l);
        }
        for c in &cmds {
            if let Some(l) = crate::mixcode::cmd_text(c) {
                j.push_at_start(l);
            }
        }
        let head = "// Répétition d'une transition par Platine : l'état de la console au moment de l'essai,\n\
                    // puis la transition. `script rendu` le rejoue ; corrige une ligne pour essayer autre chose.\n\n";
        let mut text = j.text(head, false);
        text.push_str(&format!("{:<10}fin\n", crate::mixcode::time_text(secs)));
        Some((text, secs))
    }

    /// `essai fondu b 16` : la transition, rendue hors-ligne depuis l'état d'ici, jouée dans le
    /// casque (la salle n'entend rien) ; sans casque, écrite en WAV. Rien ne change sur la console.
    pub fn rehearse(&mut self, kind: &str, decks: (Option<usize>, Option<usize>), bars: Option<f32>, shared: &Shared) {
        if self.rehearse_busy.load(Ordering::SeqCst) {
            say("  essai : un rendu est déjà en cours");
            return;
        }
        let Some((src, secs)) = self.rehearse_script(kind, decks, bars, shared) else { return };
        self.rehearse_play(src, secs);
    }

    /// Rend le script d'un essai hors-ligne et le joue dans le casque (sans casque : en WAV).
    pub(crate) fn rehearse_play(&mut self, src: String, secs: f64) {
        let dir = media::data_dir().join("repetitions");
        let (mix, wav) = (dir.join("essai.mix"), dir.join("essai.wav"));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&mix, &src)) {
            say(format!("  ✗ essai : {} : {e}", mix.display()));
            return;
        }
        self.last_script = Some(mix);
        let sr = self.sr.round() as u32;
        let tx = self.tx.inner.clone();
        let headphones = self.cue_name.is_some();
        let busy = self.rehearse_busy.clone();
        busy.store(true, Ordering::SeqCst);
        say(format!("  🎧 essai : rendu de {} de transition…", clock(secs)));
        thread::spawn(move || {
            let r = crate::mixcode::render(&src, &wav, sr, |_| {});
            busy.store(false, Ordering::SeqCst);
            let r = match r {
                Ok(r) => r,
                Err(e) => return say(format!("  ✗ essai : {e}")),
            };
            for m in r.missing {
                say(format!("    ⚠ essai : {m}"));
            }
            if !headphones {
                return say(format!("  🎧 essai rendu (pas de casque branché : `casque <sortie>`) → {}", wav.display()));
            }
            match read_wav(&wav) {
                Ok(a) => {
                    let _ = tx.send(Cmd::Rehearse(Some(Arc::new(a))));
                    say(format!("  🎧 essai dans le casque ({}, la salle n'entend rien) — `essai stop` l'arrête, `script rendu` le refait après correction", clock(r.secs)));
                }
                Err(e) => say(format!("  ✗ essai : {e}")),
            }
        });
    }

    /// Arrête la répétition dans le casque.
    pub fn rehearse_stop(&mut self) {
        let _ = self.tx.send(Cmd::Rehearse(None));
        say("  🎧 essai arrêté : le casque retrouve la pré-écoute");
    }

    pub fn mix_cancel(&mut self) {
        // Tout oublier emporte aussi les pas d'un fondu d'instantané : il s'arrête où il en est.
        self.snap_fade_end(false, true);
        let _ = self.tx.send(Cmd::AtClear);
        self.planned.clear();
        if let Some((d, filter, slot, (on, amt, beats))) = self.mix_fx.take() {
            self.set_deck_filter(d, filter);
            self.mfx[slot] = (on, amt, beats);
            let _ = self.tx.send(Cmd::MasterFx { slot, on, amt, beats });
            // Boucle, roll, gate ou écho (réglage d'avant) laissés par la transition : le sortant repart normalement.
            for op in [DeckOp::Loop(0.0), DeckOp::Roll(0.0), DeckOp::Fx { kind: 0, beats: 0.5, amt: 0.0 }] {
                self.deck_cmd(d, op);
            }
            self.deck_cmd(d, DeckOp::Echo { send: self.echo[d], fb: 0.45, beats: self.echo_beats[d] });
        }
        if let Some(r) = self.bridge.take() {
            self.set_vol(r.a, r.va);
            self.set_vol(r.b, r.vb);
            say(format!("  pont codé annulé : le code continue sur {} (`eject {}` pour l'arrêter)", deck_letter(r.c), deck_letter(r.c).to_ascii_lowercase()));
        }
        if let Some((from, to, ..)) = self.mixing.take() {
            // On laisse les deux decks entendus, basses rétablies.
            self.set_deck_eq(from, 0, 1.0);
            self.set_deck_eq(to, 0, 1.0);
            for (d, k) in [from, to].into_iter().flat_map(|d| (0..4).map(move |k| (d, k))) {
                self.deck_cmd(d, DeckOp::Stem(k, 1.0));
            }
            say(format!("  mix annulé : {} et {} jouent tous les deux (crossfader et volumes à reprendre à la main)", deck_letter(from), deck_letter(to)));
        }
    }

    /// Fait suivre à la console affichée ce que le moteur a fait (et la fin des transitions).
    pub(crate) fn mix_tick(&mut self, shared: &Shared) {
        let now = shared.pos_now() * 4.0;
        let mut due = Vec::new();
        self.planned.retain(|(at, p)| {
            if now >= *at {
                due.push(*p);
                false
            } else {
                true
            }
        });
        for p in due {
            match p {
                Planned::Eq(d, b, g) => self.strips[d].eq[b] = g,
                Planned::Vol(d, v) => self.strips[d].vol = v,
                Planned::Xf(x) => self.xf = x,
                Planned::Filter(d, x) => self.strips[d].filter = x,
                Planned::Mfx(s, on, amt) => {
                    self.mfx[s].0 = on;
                    self.mfx[s].1 = amt;
                }
            }
        }
        if let Some((_, to, _, end)) = self.mixing
            && now >= end + 1.0
        {
            self.mix_fx = None;
            self.mixing = None;
            if let Some(r) = self.bridge.take() {
                // Le pont a fini son travail : son deck se libère et retrouve sa tranche.
                if self.decks[r.c].is_some() {
                    self.eject(r.c);
                }
                self.set_vol(r.c, r.keep.0);
                self.set_assign(r.c, r.keep.1);
            }
            say(format!("  ✓ transition finie : {} joue", deck_letter(to)));
        }
    }

    /// Automix : prépare le morceau suivant sur l'autre deck, et lance la transition à temps.
    pub(crate) fn automix_tick(&mut self, shared: &Shared) {
        if self.pilot.is_some() {
            return;
        }
        let Some(list) = self.automix.clone() else { return };
        if self.mixing.is_some() {
            return;
        }
        let Some((cur, _)) = self.mix_target(shared) else { return };
        let next = if cur == 0 { 1 } else { 0 };
        let ready = match &self.media[next] {
            None => false,
            Some(m) if m.loading => return,
            // Un morceau déjà passé ce soir sur l'autre deck : on le remplace.
            Some(m) => !(self.tracklist.contains(&m.path) && !shared.deck(next).playing),
        };
        if !ready {
            let skip = |p: &Path| self.tracklist.contains(p) || self.media.iter().flatten().any(|m| m.path == p);
            // Sans liste : la file d'attente passe avant les suggestions.
            let queued = if list.is_none() {
                while self.queue.first().is_some_and(|p| !p.is_file() || skip(p)) {
                    self.queue.remove(0);
                }
                self.queue.first().cloned()
            } else {
                None
            };
            let from_queue = queued.is_some();
            let pick = match &list {
                _ if from_queue => queued,
                Some(name) => self.find_crate(name).and_then(|c| c.paths.iter().find(|p| !skip(p) && p.is_file()).cloned()),
                None => self.browse("", crate::library::Sort::Suggest, shared).into_iter().map(|i| self.library[i].path.clone()).find(|p| !skip(p)),
            };
            match pick {
                Some(p) => {
                    if let Err(e) = self.load(next, &p) {
                        say(format!("  ✗ automix : {e}"));
                        self.automix = None;
                    } else if from_queue && self.queue.contains(&p) {
                        self.queue.retain(|q| *q != p);
                        self.queue_save();
                    }
                }
                None => {
                    say("  automix : plus rien à jouer (tout est passé) — automix coupé");
                    self.automix = None;
                }
            }
            return;
        }
        if shared.deck(next).playing {
            return;
        }
        let (Some(m), v) = (self.track(cur), shared.deck(cur)) else { return };
        if v.looping {
            return;
        }
        if let Some((bars, why)) = automix_plan(m, v.secs, self.mix_bars, self.media[next].as_ref().and_then(|n| n.parts.as_deref()))
            && self.mix(cur, next, bars, shared)
        {
            say(format!("  automix : {why}"));
        }
    }

    pub fn set_automix(&mut self, on: Option<Option<String>>, shared: &Shared) {
        if let Some(Some(name)) = &on
            && self.find_crate(name).is_none()
        {
            say(format!("  liste « {name} » introuvable (`list` les montre)"));
            return;
        }
        self.automix = on;
        match &self.automix {
            None => say("  automix coupé"),
            Some(l) => {
                let from = l.as_ref().map(|n| format!("la liste « {n} »")).unwrap_or_else(|| "les suggestions".into());
                say(format!(
                    "  automix : je prépare le suivant ({from}) sur l'autre deck et j'enchaîne sur {} mesures — `automix off` pour reprendre la main",
                    self.mix_bars
                ));
                if self.mix_target(shared).is_none() {
                    say("  (lance un morceau : l'automix part de lui)");
                }
            }
        }
    }
}
