//! Les sets tout faits : livrés dans le programme, copiés par `platine new --style …` ou posés
//! sur un deck en pleine soirée (`load b jungle`, bouton SETS, onglet SETS).

use std::path::{Path, PathBuf};

/// Un set tout fait : son nom (à taper tel quel), sa famille, son texte.
pub struct Style {
    pub name: &'static str,
    /// Indice dans `FAMILIES`.
    pub family: usize,
    pub src: &'static str,
}

/// Familles, dans l'ordre où on les montre.
pub const FAMILIES: [&str; 6] = ["Pour commencer", "House et disco", "Techno et trance", "Breaks et basses", "Hip-hop et tempos lents", "Ambiances"];

macro_rules! style {
    ($name:literal, $family:literal) => {
        Style { name: $name, family: $family, src: include_str!(concat!("../sets/", $name, ".dj")) }
    };
}

/// Tous les sets tout faits, rangés par famille (le premier est celui de `platine new` sans style).
pub static STYLES: [Style; 36] = [
    style!("demarrage", 0),
    style!("house", 1),
    style!("deephouse", 1),
    style!("techhouse", 1),
    style!("acidhouse", 1),
    style!("disco", 1),
    style!("funk", 1),
    style!("progressive", 1),
    style!("afro", 1),
    style!("amapiano", 1),
    style!("latin", 1),
    style!("techno", 2),
    style!("minimal", 2),
    style!("acidtechno", 2),
    style!("industriel", 2),
    style!("dubtechno", 2),
    style!("electro", 2),
    style!("trance", 2),
    style!("psytrance", 2),
    style!("eurodance", 2),
    style!("hardcore", 2),
    style!("dnb", 3),
    style!("jungle", 3),
    style!("breakbeat", 3),
    style!("garage", 3),
    style!("dubstep", 3),
    style!("footwork", 3),
    style!("hiphop", 4),
    style!("trap", 4),
    style!("reggaeton", 4),
    style!("triphop", 4),
    style!("dub", 4),
    style!("lofi", 4),
    style!("ambient", 5),
    style!("synthwave", 5),
    style!("idm", 5),
];

/// Samples de démo (fabriqués avec Platine, libres de droits), déposés à côté des sets.
const DEMO_SAMPLES: [(&str, &[u8]); 2] = [("brk.wav", include_bytes!("../sets/samples/brk.wav")), ("stab.wav", include_bytes!("../sets/samples/stab.wav"))];

impl Style {
    /// La première ligne de commentaire du set : son style, son tempo, son caractère.
    pub fn blurb(&self) -> &'static str {
        blurb(self.src)
    }

    /// Le tempo écrit dans le set.
    pub fn bpm(&self) -> Option<f32> {
        self.src.lines().find_map(|l| l.trim().strip_prefix("bpm ")?.split_whitespace().next()?.parse().ok())
    }

    /// Nom, tempo et présentation sur une ligne.
    pub fn line(&self) -> String {
        match self.bpm() {
            Some(b) => format!("{:<12} {b:>3.0} bpm   {}", self.name, self.blurb()),
            None => format!("{:<12}           {}", self.name, self.blurb()),
        }
    }
}

pub fn blurb(src: &str) -> &str {
    src.lines().next().unwrap_or("").trim_matches(|c: char| c == '/' || c == '─' || c.is_whitespace())
}

/// Le set tout fait de ce nom (majuscules et `.dj` final tolérés).
pub fn find(name: &str) -> Option<&'static Style> {
    let n = name.trim().to_lowercase();
    let n = n.strip_suffix(".dj").unwrap_or(&n);
    STYLES.iter().find(|s| s.name == n)
}

pub fn names() -> Vec<&'static str> {
    STYLES.iter().map(|s| s.name).collect()
}

/// Les sets d'une famille.
pub fn family(f: usize) -> impl Iterator<Item = &'static Style> {
    STYLES.iter().filter(move |s| s.family == f)
}

/// La liste complète, par famille, pour le terminal et la console.
pub fn listing() -> String {
    let mut out = String::new();
    for (f, title) in FAMILIES.iter().enumerate() {
        out.push_str(&format!("  {title}\n"));
        for s in family(f) {
            out.push_str(&format!("    {}\n", s.line()));
        }
    }
    out
}

/// Dépose les samples de démo dans `dir/samples` (sans écraser) ; rend ceux qu'il a ajoutés.
pub fn demo_samples(dir: &Path) -> Result<Vec<&'static str>, String> {
    let sdir = dir.join("samples");
    std::fs::create_dir_all(&sdir).map_err(|e| format!("{} : {e}", sdir.display()))?;
    let mut added = Vec::new();
    for (name, bytes) in DEMO_SAMPLES {
        let p = sdir.join(name);
        if !p.exists() {
            std::fs::write(&p, bytes).map_err(|e| format!("{} : {e}", p.display()))?;
            added.push(name.trim_end_matches(".wav"));
        }
    }
    Ok(added)
}

/// Pose un set tout fait dans `dir`, avec ses samples : `jungle.dj`, repris tel quel s'il y est
/// déjà (on n'écrase jamais un set retouché), ou `jungle 2.dj`… si `taken` dit que le fichier
/// est pris (déjà sur un autre deck). Rend le fichier, et s'il vient d'être créé.
pub fn install(dir: &Path, style: &Style, taken: impl Fn(&Path) -> bool) -> Result<(PathBuf, bool), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    demo_samples(dir)?;
    for n in 1..100 {
        let file = dir.join(if n == 1 { format!("{}.dj", style.name) } else { format!("{} {n}.dj", style.name) });
        if file.exists() {
            if taken(&file) {
                continue;
            }
            return Ok((file, false));
        }
        std::fs::write(&file, style.src).map_err(|e| format!("{} : {e}", file.display()))?;
        return Ok((file, true));
    }
    Err(format!("trop de copies de {}.dj dans {}", style.name, dir.display()))
}

/// Un chemin tel qu'on le montre (sans le préfixe `\\?\` des chemins complets de Windows).
pub fn shown(p: &Path) -> String {
    p.display().to_string().trim_start_matches(r"\\?\").to_string()
}

/// Les fichiers .dj d'un dossier, par ordre alphabétique : « tes sets ».
pub fn folder(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dj")))
        .collect();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_d_un_style() {
        assert_eq!(blurb("// ─── Platine : set de départ ───\nbpm 120"), "Platine : set de départ");
        assert_eq!(blurb("// Techno, 132 bpm : sombre.\n"), "Techno, 132 bpm : sombre.");
        let s = find("Jungle.dj").expect("jungle");
        assert_eq!(s.name, "jungle");
        assert!(s.bpm().is_some_and(|b| (150.0..=180.0).contains(&b)));
        assert!(find("polka").is_none());
    }

    #[test]
    fn styles_sans_doublon_et_ranges() {
        assert_eq!(STYLES[0].name, "demarrage", "le style par défaut reste le premier");
        let mut n = names();
        n.sort_unstable();
        n.dedup();
        assert_eq!(n.len(), STYLES.len());
        assert!(n.iter().all(|n| n.chars().all(|c| c.is_ascii_lowercase())), "noms simples, à taper tels quels");
        // Rangés par famille, chaque famille servie, chaque style avec son tempo.
        assert!(STYLES.windows(2).all(|w| w[0].family <= w[1].family));
        assert!((0..FAMILIES.len()).all(|f| family(f).count() > 0));
        assert!(STYLES.iter().all(|s| s.family < FAMILIES.len() && s.bpm().is_some()));
        assert_eq!(listing().lines().count(), STYLES.len() + FAMILIES.len());
    }

    #[test]
    fn pose_un_set_sans_rien_ecraser() {
        let dir = std::env::temp_dir().join(format!("platine-styles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = find("techno").unwrap();
        let (f, created) = install(&dir, s, |_| false).unwrap();
        assert!(created && f.ends_with("techno.dj") && dir.join("samples/brk.wav").exists() && dir.join("samples/stab.wav").exists());
        // Retouché puis redemandé : repris tel quel.
        std::fs::write(&f, "bpm 99\n").unwrap();
        let (again, created) = install(&dir, s, |_| false).unwrap();
        assert!(!created && again == f);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "bpm 99\n");
        // Déjà sur un autre deck : une copie neuve à côté, puis celle-ci reprise.
        let (copy, created) = install(&dir, s, |p| p == f).unwrap();
        assert!(created && copy.ends_with("techno 2.dj"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), s.src);
        assert_eq!(folder(&dir), vec![copy, f]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
