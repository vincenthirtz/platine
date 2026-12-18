//! Bandeau d'erreurs de la fenêtre : les lignes « ✗ » du journal, montrées quelques secondes en
//! haut de l'écran, pour qu'une erreur ne passe pas inaperçue pendant qu'on regarde les decks.
//! Ici, seulement ce qu'on retient et pour combien de temps ; le dessin est dans `gui.rs`.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Bandeaux montrés en même temps ; au-delà, les plus anciens cèdent la place.
pub const MAX: usize = 3;
/// Fondu de sortie.
const FADE: Duration = Duration::from_millis(600);

pub struct Alert {
    pub text: String,
    /// La même erreur revenue pendant qu'elle était affichée.
    pub count: u32,
    since: Instant,
    life: Duration,
}

impl Alert {
    /// 1 tant qu'il reste du temps, puis un fondu vers 0.
    pub fn opacity(&self, now: Instant) -> f32 {
        let left = self.life.saturating_sub(now.saturating_duration_since(self.since));
        (left.as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0)
    }
}

#[derive(Default)]
pub struct Alerts {
    list: VecDeque<Alert>,
    /// Erreurs sorties du bandeau faute de place, depuis qu'il est affiché.
    more: u32,
}

/// Le texte à montrer pour une ligne du journal, si c'est une erreur : la ligne sans sa marge ni
/// son « ✗ », l'étiquette du deck (`[B]`) gardée devant. Ne comptent pas : ce que tu as tapé
/// (`> …`) et les lignes de détail, plus en retrait, que résume la ligne d'erreur qui les suit.
pub fn error_text(line: &str) -> Option<String> {
    let indent = line.chars().take_while(|c| *c == ' ').count();
    let body = line.trim();
    if indent >= 4 || body.starts_with('>') {
        return None;
    }
    let (before, after) = body.split_once('✗')?;
    let text = format!("{} {}", before.trim(), after.trim());
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Une ligne du journal qui dit une erreur, lignes de détail comprises ; pas ce que tu as tapé.
pub fn is_error(line: &str) -> bool {
    line.contains('✗') && !line.trim_start().starts_with('>')
}

/// Les erreurs d'un journal, prêtes à coller ailleurs : dans l'ordre, une par ligne, sans la marge
/// du journal (les lignes de détail gardent leur retrait).
pub fn report<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines.into_iter().filter(|l| is_error(l)) {
        out.push_str(line.strip_prefix("  ").unwrap_or(line).trim_end());
        out.push('\n');
    }
    out
}

/// Le temps de lire : 5 s, plus 50 ms par caractère, 12 s au plus.
fn life(text: &str) -> Duration {
    Duration::from_millis((5000 + 50 * text.chars().count() as u64).min(12_000))
}

impl Alerts {
    /// Une ligne du journal vient d'arriver. Vrai si elle a donné (ou relancé) un bandeau.
    pub fn push_line(&mut self, line: &str, now: Instant) -> bool {
        let Some(text) = error_text(line) else { return false };
        if let Some(a) = self.list.iter_mut().find(|a| a.text == text) {
            a.count += 1;
            a.since = now;
            return true;
        }
        self.list.push_back(Alert { life: life(&text), text, count: 1, since: now });
        while self.list.len() > MAX {
            self.list.pop_front();
            self.more += 1;
        }
        true
    }

    /// Retire les bandeaux arrivés au bout de leur temps.
    pub fn expire(&mut self, now: Instant) {
        self.list.retain(|a| now.saturating_duration_since(a.since) < a.life);
        if self.list.is_empty() {
            self.more = 0;
        }
    }

    /// La souris est dessus : il reste, et repart ensuite pour sa durée entière.
    pub fn hold(&mut self, i: usize, now: Instant) {
        if let Some(a) = self.list.get_mut(i) {
            a.since = now;
        }
    }

    pub fn close(&mut self, i: usize) {
        let _ = self.list.remove(i);
        if self.list.is_empty() {
            self.more = 0;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Alert> {
        self.list.iter()
    }

    /// Erreurs qui n'ont plus leur place dans le bandeau (elles restent dans le journal).
    pub fn more(&self) -> u32 {
        self.more
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seules_les_erreurs_font_un_bandeau() {
        assert_eq!(error_text("  ✗ B joue : `pause b` d'abord").as_deref(), Some("B joue : `pause b` d'abord"));
        assert_eq!(error_text("  [B] ✗ ligne 6 : son inconnu 'bdd'").as_deref(), Some("[B] ligne 6 : son inconnu 'bdd'"));
        assert_eq!(error_text("  ✓ v3 : 9 piste(s)"), None);
        assert_eq!(error_text("  [B] ⚠ ligne 6 : la piste 'bass' ne joue aucune note"), None, "une remarque reste dans le journal");
        assert_eq!(error_text("> load b ✗"), None, "ce qu'on a tapé");
        assert_eq!(error_text("    ✗ pas trouvé : Artiste - Titre"), None, "ligne de détail");
        assert_eq!(error_text("  ✗ "), None);
    }

    #[test]
    fn erreurs_a_copier() {
        let log = ["> load b absent.dj", "  ✗ fichier introuvable : absent.dj", "  ✓ v3 : 9 piste(s)", "    ✗ pas trouvé : Artiste - Titre", "  [B] ✗ ligne 6 : son inconnu 'bdd'  ", "> echo ✗", "  [B] ⚠ une remarque"];
        assert_eq!(log.iter().filter(|l| is_error(l)).count(), 3);
        assert_eq!(report(log), "✗ fichier introuvable : absent.dj\n  ✗ pas trouvé : Artiste - Titre\n[B] ✗ ligne 6 : son inconnu 'bdd'\n");
        assert_eq!(report(["  ✓ tout va bien"]), "");
    }

    #[test]
    fn bandeaux_regroupes_bornes_et_passagers() {
        let t0 = Instant::now();
        let at = |s: f32| t0 + Duration::from_secs_f32(s);
        let mut a = Alerts::default();
        assert!(!a.push_line("  ✓ tout va bien", t0) && a.is_empty());
        assert!(a.push_line("  ✗ fichier introuvable : x.dj", t0));
        // La même erreur pendant qu'elle est affichée : un seul bandeau, compté, qui repart.
        assert!(a.push_line("  ✗ fichier introuvable : x.dj", at(4.0)));
        assert_eq!(a.iter().map(|x| (x.text.as_str(), x.count)).collect::<Vec<_>>(), [("fichier introuvable : x.dj", 2)]);
        a.expire(at(9.0));
        assert_eq!(a.iter().count(), 1, "6,3 s à partir du deuxième passage");
        assert_eq!(a.iter().next().unwrap().opacity(at(4.0)), 1.0);
        let fading = a.iter().next().unwrap().opacity(at(10.0));
        assert!(fading > 0.0 && fading < 1.0, "{fading}");
        // La souris dessus le retient.
        a.hold(0, at(10.0));
        a.expire(at(15.0));
        assert_eq!(a.iter().count(), 1);
        a.expire(at(17.0));
        assert!(a.is_empty());
        // Une rafale : les trois dernières, le reste compté.
        for i in 0..5 {
            a.push_line(&format!("  ✗ erreur {i}"), at(20.0));
        }
        assert_eq!(a.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["erreur 2", "erreur 3", "erreur 4"]);
        assert_eq!(a.more(), 2);
        a.close(1);
        assert_eq!(a.iter().map(|x| x.text.as_str()).collect::<Vec<_>>(), ["erreur 2", "erreur 4"]);
        a.close(7);
        a.close(0);
        assert_eq!(a.more(), 2, "tant qu'il reste un bandeau");
        a.close(0);
        assert!(a.is_empty() && a.more() == 0);
        // Un long message reste plus longtemps, 12 s au plus.
        assert_eq!(life("court"), Duration::from_millis(5250));
        assert_eq!(life(&"x".repeat(500)), Duration::from_secs(12));
    }
}
