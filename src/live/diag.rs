//! Diagnostic audio.

use super::*;

/// Ce que montre le diagnostic audio (fenêtre DIAGNOSTIC, commande `diag`).
#[derive(Clone, Debug, Default)]
pub struct DiagView {
    pub out: String,
    pub cue: Option<String>,
    pub input_deck: Option<usize>,
    pub sr: u32,
    /// Taille du tampon de sortie (échantillons par canal).
    pub block: u32,
    /// Latence de sortie mesurée par la carte son, en ms (None : elle ne la donne pas).
    pub latency_ms: Option<f32>,
    /// L'entrée audio, en ms : l'âge du son à son arrivée (None : la carte ne date pas ses captures)
    /// et son attente dans la file avant le mixage. None : pas d'entrée audio.
    pub input_ms: Option<(Option<f32>, f32)>,
    /// Charge audio : dernier bloc, crête récente qui retombe d'elle-même (1.0 = tout le temps du bloc).
    pub cpu: (f32, f32),
    pub voices: u32,
    /// Incidents cumulés depuis le lancement, dans l'ordre de `engine::Diag::ALL`.
    pub counts: [u32; crate::engine::DIAGS],
    pub link: Option<usize>,
    pub external: bool,
    pub running: bool,
}

impl DiagView {
    /// Durée du tampon de sortie, en millisecondes.
    pub fn buffer_ms(&self) -> f32 {
        if self.sr == 0 { 0.0 } else { self.block as f32 * 1000.0 / self.sr as f32 }
    }

    /// La latence de sortie en clair : mesurée par la carte son, sinon estimée à un tampon.
    pub fn latency_text(&self) -> String {
        match self.latency_ms {
            Some(ms) => format!("{ms:.1} ms (mesurée par la carte son)"),
            None => format!("≈ {:.1} ms (estimée : un tampon)", self.buffer_ms()),
        }
    }

    /// La latence de l'entrée audio en clair, de la capture jusqu'à la sortie (None : pas d'entrée).
    /// La conversion dans la carte son elle-même (quelques ms) n'est vue par personne : elle n'y est pas.
    pub fn input_text(&self) -> Option<String> {
        let (age, wait) = self.input_ms?;
        let out = self.latency_ms.unwrap_or_else(|| self.buffer_ms());
        Some(match age {
            Some(a) => format!("≈ {:.1} ms jusqu'à la sortie (capture {a:.1} + file {wait:.1} + sortie {out:.1}), hors conversion de la carte", a + wait + out),
            None => format!("≈ {:.1} ms entre la file et la sortie (file {wait:.1} + sortie {out:.1}) ; la carte ne date pas ses captures", wait + out),
        })
    }

    /// Un conseil d'après les incidents survenus depuis `base` (une lecture précédente).
    pub fn advice(&self, base: &[u32; crate::engine::DIAGS]) -> Option<&'static str> {
        use crate::engine::Diag as D;
        let new = |d: D| self.counts[d as usize].saturating_sub(base[d as usize]);
        if new(D::Overload) > 0 {
            "Le calcul a dépassé la durée du tampon : moins de pistes et de voix, keylock coupé sur un deck inutile, ou un tampon plus grand (pilote de la carte son)".into()
        } else if new(D::LateCallback) > 0 {
            "La carte son a rappelé en retard : le système était occupé ailleurs. Ferme les applications lourdes, passe Windows en mode performances, ou utilise un tampon plus grand".into()
        } else if new(D::RecDrop) > 0 {
            "L'enregistreur n'a pas suivi : enregistre sur un disque plus rapide (SSD)".into()
        } else if new(D::EventsDropped) > 0 {
            "Trop de coups sur une mesure, tous decks confondus : allège les motifs les plus denses".into()
        } else {
            None
        }
    }
}

impl Control {
    pub fn diag_view(&self, shared: &Shared) -> DiagView {
        DiagView {
            out: self.out_name.clone(),
            cue: self.cue_name.clone(),
            input_deck: self.input_deck,
            sr: shared.sr.load(Ordering::Relaxed),
            block: shared.block.load(Ordering::Relaxed),
            latency_ms: shared.measured_latency().map(|s| (s * 1000.0) as f32),
            input_ms: shared.input_wait().map(|w| {
                let age = crate::engine::INPUT_LAT_NS.load(Ordering::Relaxed);
                ((age > 0).then_some(age as f32 * 1e-6), (w * 1000.0) as f32)
            }),
            cpu: shared.cpu_diag(),
            voices: shared.voices.load(Ordering::Relaxed),
            counts: shared.diag_counts(),
            link: self.link.as_ref().map(|_| self.link_peers),
            external: self.external,
            running: shared.running.load(Ordering::Relaxed),
        }
    }

    /// `diag` : l'état de la chaîne audio et les incidents depuis le lancement.
    pub fn diag_say(&self, shared: &Shared) {
        let v = self.diag_view(shared);
        say(format!(
            "  sortie « {} » · {} Hz · tampon {} échantillons ({:.1} ms) · latence {} · casque {}",
            if v.out.is_empty() { "?" } else { &v.out },
            v.sr,
            v.block,
            v.buffer_ms(),
            v.latency_text(),
            v.cue.as_deref().unwrap_or("aucun")
        ));
        if let Some(t) = v.input_text() {
            say(format!("  entrée audio{} · latence {t}", v.input_deck.map_or(String::new(), |d| format!(" sur le deck {}", deck_letter(d)))));
        }
        let lim = shared.take_limiter_db();
        say(format!(
            "  charge audio {:.0} % (crête {:.0} %) · {} voix · limiteur {} · synchro {}",
            v.cpu.0 * 100.0,
            v.cpu.1 * 100.0,
            v.voices,
            if lim < 0.05 { "au repos".to_string() } else { format!("-{lim:.1} dB") },
            match (v.link, v.external) {
                (_, true) => "horloge MIDI externe".to_string(),
                (Some(n), _) => format!("Ableton Link ({n} autre(s))"),
                _ => "interne".to_string(),
            }
        ));
        let incidents: Vec<String> = crate::engine::Diag::ALL.iter().zip(v.counts).filter(|(_, n)| *n > 0).map(|(d, n)| format!("{} : {n}", d.label())).collect();
        if incidents.is_empty() {
            say("  aucun incident audio depuis le lancement ✓");
        } else {
            say(format!("  incidents depuis le lancement — {}", incidents.join(" · ")));
            if let Some(a) = v.advice(&[0; crate::engine::DIAGS]) {
                say(format!("  → {a}"));
            }
        }
    }
}
