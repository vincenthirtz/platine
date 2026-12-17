//! Liste d'achats et import automatique des achats.
//!
//! La liste : les morceaux des playlists Spotify importées qui manquent dans ta bibliothèque,
//! avec pour chacun une recherche Bandcamp et Beatport (une page HTML dans ton dossier de musique).
//! L'import : ce que tu télécharges après achat (archives Bandcamp, fichiers Beatport) arrive dans
//! Téléchargements ; Platine le range dans le dossier de musique (« Artiste/Album »), l'analyse et
//! le retire de la liste. Rien n'est jamais effacé de Téléchargements : les morceaux sont copiés.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::library::{fold, Entry};
use crate::spotify::{best_match, enc, safe_name, Track};

/// Un fichier audio plus petit n'est pas un morceau acheté (message vocal, extrait, son de notification).
pub const MIN_AUDIO: u64 = 1_500_000;

/// Un morceau à acheter.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub artists: Vec<String>,
    pub title: String,
    pub ms: u64,
    /// Les playlists où il manque.
    pub sources: Vec<String>,
    /// Retiré à la main : une prochaine synchro ne le remet pas.
    pub ignored: bool,
}

impl Wanted {
    fn of(t: &Track, source: &str) -> Wanted {
        Wanted { artists: t.artists.clone(), title: t.title.clone(), ms: t.ms, sources: vec![source.to_string()], ignored: false }
    }

    pub fn track(&self) -> Track {
        Track { title: self.title.clone(), artists: self.artists.clone(), ms: self.ms, uri: String::new(), image: String::new() }
    }

    pub fn label(&self) -> String {
        self.track().label()
    }

    fn key(&self) -> String {
        fold(&self.label())
    }

    /// Ce qu'on tape dans la recherche d'une boutique : premier artiste et titre principal
    /// (sans « (feat. X) » ni « - 2011 Remaster »), les boutiques trouvant mieux sans.
    pub fn query(&self) -> String {
        let mut t = String::new();
        let mut depth = 0;
        for c in self.title.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' if depth > 0 => depth -= 1,
                _ if depth == 0 => t.push(c),
                _ => {}
            }
        }
        let main = t.split(" - ").next().unwrap_or(&t).split_whitespace().collect::<Vec<_>>().join(" ");
        match self.artists.first() {
            Some(a) => format!("{a} {main}"),
            None => main,
        }
    }

    pub fn bandcamp(&self) -> String {
        format!("https://bandcamp.com/search?q={}&item_type=t", enc(&self.query()))
    }

    pub fn beatport(&self) -> String {
        format!("https://www.beatport.com/search?q={}", enc(&self.query()))
    }
}

fn track_key(t: &Track) -> String {
    fold(&t.label())
}

/// La liste d'achats (fichier « achats.txt » à côté des listes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Achats {
    pub items: Vec<Wanted>,
}

impl Achats {
    pub fn file(dir: &Path) -> PathBuf {
        dir.join("achats.txt")
    }

    pub fn load(dir: &Path) -> Achats {
        Achats::parse(&std::fs::read_to_string(Achats::file(dir)).unwrap_or_default())
    }

    pub fn parse(text: &str) -> Achats {
        let items = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let mut f = l.split('\t');
                let ignored = match f.next()? {
                    "+" => false,
                    "-" => true,
                    _ => return None,
                };
                let list = |s: &str| s.split('|').filter(|x| !x.is_empty()).map(str::to_string).collect::<Vec<_>>();
                let artists = list(f.next()?);
                let title = f.next()?.to_string();
                let ms = f.next()?.parse().ok()?;
                let sources = list(f.next().unwrap_or(""));
                Some(Wanted { artists, title, ms, sources, ignored })
            })
            .collect();
        Achats { items }
    }

    pub fn to_text(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\r', '|'], " ");
        let mut out = String::from("# Platine — liste d'achats : état (+ à acheter, - retiré), artistes, titre, durée (ms), playlists\n");
        for w in &self.items {
            let artists: Vec<String> = w.artists.iter().map(|a| clean(a)).collect();
            let sources: Vec<String> = w.sources.iter().map(|s| clean(s)).collect();
            out.push_str(&format!("{}\t{}\t{}\t{}\t{}\n", if w.ignored { "-" } else { "+" }, artists.join("|"), clean(&w.title), w.ms, sources.join("|")));
        }
        out
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::write(Achats::file(dir), self.to_text()).map_err(|e| e.to_string())
    }

    /// Les morceaux encore à acheter (sans ceux retirés à la main).
    pub fn wanted(&self) -> Vec<&Wanted> {
        self.items.iter().filter(|w| !w.ignored).collect()
    }

    /// Une playlist relue (`source`) : ses manquants deviennent à acheter, ce qui est maintenant
    /// dans la bibliothèque sort de la liste, ce qui n'est plus dans la playlist perd cette source.
    pub fn merge(&mut self, source: &str, missing: &[Track], found: &[Track]) {
        let found: HashSet<String> = found.iter().map(track_key).collect();
        let missing_keys: HashSet<String> = missing.iter().map(track_key).collect();
        self.items.retain(|w| !found.contains(&w.key()));
        for w in &mut self.items {
            if !missing_keys.contains(&w.key()) {
                w.sources.retain(|s| s != source);
            }
        }
        self.items.retain(|w| !w.sources.is_empty());
        for t in missing {
            let k = track_key(t);
            match self.items.iter_mut().find(|w| w.key() == k) {
                Some(w) if !w.sources.iter().any(|s| s == source) => w.sources.push(source.to_string()),
                Some(_) => {}
                None => self.items.push(Wanted::of(t, source)),
            }
        }
    }

    /// Retire ce que la bibliothèque contient maintenant ; rend les morceaux retrouvés.
    pub fn settle(&mut self, lib: &[Entry]) -> Vec<String> {
        let mut got = Vec::new();
        self.items.retain(|w| {
            let have = best_match(&w.track(), lib).is_some();
            if have && !w.ignored {
                got.push(w.label());
            }
            !have
        });
        got
    }

    /// Retire le n-ième morceau à acheter (1 = le premier) ; rend son nom.
    pub fn ignore(&mut self, n: usize) -> Option<String> {
        let w = self.items.iter_mut().filter(|w| !w.ignored).nth(n.checked_sub(1)?)?;
        w.ignored = true;
        Some(w.label())
    }

    /// La page à ouvrir dans le navigateur : un lien Bandcamp et un lien Beatport par morceau.
    pub fn html(&self, inbox: Option<&Path>, root: Option<&Path>) -> String {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let wanted = self.wanted();
        let mut rows = String::new();
        for (i, w) in wanted.iter().enumerate() {
            let dur = if w.ms > 0 { format!("{}:{:02}", w.ms / 60_000, w.ms / 1000 % 60) } else { String::new() };
            rows.push_str(&format!(
                "<tr><td class=n>{}</td><td><b>{}</b><br><span>{}</span></td><td class=n>{dur}</td><td class=src>{}</td><td class=go><a href=\"{}\" target=_blank rel=noopener>Bandcamp</a><a href=\"{}\" target=_blank rel=noopener>Beatport</a></td></tr>\n",
                i + 1,
                esc(&w.title),
                esc(&w.artists.join(", ")),
                esc(&w.sources.join(", ")),
                esc(&w.bandcamp()),
                esc(&w.beatport()),
            ));
        }
        let how = match (inbox, root) {
            (Some(i), Some(r)) => format!(
                "Achète, puis télécharge comme d'habitude dans <code>{}</code> : Platine (ouverte) range tout seul les archives Bandcamp et les fichiers Beatport dans <code>{}</code>, les analyse, et les retire de cette liste.",
                esc(&i.display().to_string()),
                esc(&r.display().to_string())
            ),
            _ => "Achète, télécharge, puis range les fichiers dans ton dossier de musique : à la prochaine synchro, ils sortent de cette liste.".into(),
        };
        let body = if wanted.is_empty() {
            "<p class=empty>Rien à acheter : tous les morceaux de tes playlists importées sont dans ta bibliothèque.</p>".to_string()
        } else {
            format!("<table><thead><tr><th>#</th><th>Morceau</th><th>Durée</th><th>Playlist</th><th>Chercher</th></tr></thead><tbody>\n{rows}</tbody></table>")
        };
        format!(
            "<!DOCTYPE html>\n<html lang=fr><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>Platine — liste d'achats</title>\n<style>\n\
body{{margin:0;padding:28px;font:15px/1.45 system-ui,sans-serif;background:#111418;color:#e6e8eb}}\n\
h1{{margin:0 0 4px;font-size:22px}}p{{color:#9aa3ad;max-width:820px}}code{{color:#e6e8eb}}\n\
table{{border-collapse:collapse;width:100%;max-width:1100px;margin-top:18px}}\n\
th{{text-align:left;font-size:12px;letter-spacing:.06em;text-transform:uppercase;color:#7d8791;padding:8px;border-bottom:1px solid #2a3038}}\n\
td{{padding:9px 8px;border-bottom:1px solid #1f242b;vertical-align:middle}}td span{{color:#9aa3ad}}\n\
.n{{color:#7d8791;font-variant-numeric:tabular-nums;white-space:nowrap}}.src{{color:#9aa3ad;font-size:13px}}\n\
.go{{white-space:nowrap}}.go a{{display:inline-block;margin-right:6px;padding:5px 11px;border-radius:6px;background:#1f6f5c;color:#fff;text-decoration:none;font-size:13px}}\n\
.go a+a{{background:#2b4a7a}}.go a:hover{{filter:brightness(1.2)}}.empty{{color:#7fd1a8}}\n\
</style></head><body>\n<h1>Liste d'achats — {} morceau(x)</h1>\n<p>Les morceaux de tes playlists Spotify importées qui ne sont pas dans ta bibliothèque. {how}</p>\n{body}\n</body></html>\n",
            wanted.len()
        )
    }
}

// ─── Import des achats ────────────────────────────────────────────────────

/// Le dossier Téléchargements de l'utilisateur.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from)?;
    ["Downloads", "Téléchargements"].iter().map(|d| home.join(d)).find(|p| p.is_dir())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrival {
    /// Archive (album Bandcamp).
    Zip,
    /// Un morceau (Beatport, ou un titre seul de Bandcamp).
    Audio,
    /// Téléchargement en cours ou autre chose.
    Skip,
}

pub fn classify(p: &Path) -> Arrival {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "zip" {
        Arrival::Zip
    } else if crate::media::is_media(p) {
        Arrival::Audio
    } else {
        Arrival::Skip
    }
}

/// Où ranger : « Artiste - Album » → racine/Artiste/Album pour une archive, racine/Artiste pour
/// un morceau seul ; sans artiste lisible dans le nom → racine/Achats.
pub fn dest_for(root: &Path, stem: &str, album: bool) -> PathBuf {
    match stem.split_once(" - ") {
        Some((a, rest)) if !a.trim().is_empty() && !rest.trim().is_empty() => {
            let artist = root.join(safe_name(a));
            if album { artist.join(safe_name(rest)) } else { artist }
        }
        _ if album => root.join("Achats").join(safe_name(stem)),
        _ => root.join("Achats"),
    }
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Décompresse les morceaux d'une archive (« Artiste - Album.zip ») ; rend les fichiers écrits.
/// Seuls les fichiers audio sortent, à plat dans le dossier de l'album (jamais ailleurs).
pub fn unzip(zip: &Path, root: &Path) -> Result<Vec<PathBuf>, String> {
    let f = std::fs::File::open(zip).map_err(|e| format!("{} : {e}", zip.display()))?;
    let mut ar = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("archive illisible : {e}"))?;
    let dest = dest_for(root, &stem(zip), true);
    let mut out = Vec::new();
    for i in 0..ar.len() {
        let mut e = ar.by_index(i).map_err(|e| format!("archive abîmée : {e}"))?;
        if e.is_dir() {
            continue;
        }
        let Some(name) = e.enclosed_name().and_then(|p| p.file_name().map(PathBuf::from)) else { continue };
        let target = dest.join(&name);
        if !crate::media::is_media(&target) {
            continue;
        }
        if std::fs::metadata(&target).is_ok_and(|m| m.len() == e.size()) {
            continue; // déjà rangé
        }
        std::fs::create_dir_all(&dest).map_err(|e| format!("{} : {e}", dest.display()))?;
        let mut w = std::fs::File::create(&target).map_err(|e| format!("{} : {e}", target.display()))?;
        std::io::copy(&mut e, &mut w).map_err(|e| format!("{} : {e}", target.display()))?;
        out.push(target);
    }
    Ok(out)
}

/// Copie un morceau téléchargé à sa place ; `None` s'il y est déjà.
pub fn place(file: &Path, root: &Path) -> Result<Option<PathBuf>, String> {
    let Some(name) = file.file_name() else { return Ok(None) };
    let dir = dest_for(root, &stem(file), false);
    let target = dir.join(name);
    if target.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    std::fs::copy(file, &target).map_err(|e| format!("{} : {e}", target.display()))?;
    Ok(Some(target))
}

/// Range un téléchargement dans `root` ; rend les morceaux ajoutés (vide : rien à prendre).
pub fn import(path: &Path, root: &Path) -> Result<Vec<PathBuf>, String> {
    if path.starts_with(root) {
        return Ok(Vec::new()); // déjà dans la bibliothèque
    }
    match classify(path) {
        Arrival::Zip => unzip(path, root),
        Arrival::Audio if std::fs::metadata(path).is_ok_and(|m| m.len() >= MIN_AUDIO) => Ok(place(path, root)?.into_iter().collect()),
        _ => Ok(Vec::new()),
    }
}

/// Surveille `dir` : chaque nouveau fichier (archive ou morceau), une fois fini d'écrire
/// (taille stable 2 s et lisible), est passé à `ready`. Arrêt quand le watcher rendu est lâché.
pub fn watch(dir: &Path, ready: impl Fn(PathBuf) + Send + 'static) -> Result<notify::RecommendedWatcher, String> {
    use notify::Watcher;
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && matches!(ev.kind, notify::EventKind::Create(_) | notify::EventKind::Modify(_))
        {
            for p in ev.paths {
                let _ = tx.send(p);
            }
        }
    })
    .map_err(|e| e.to_string())?;
    w.watch(dir, notify::RecursiveMode::NonRecursive).map_err(|e| format!("{} : {e}", dir.display()))?;
    std::thread::spawn(move || {
        // Fichier → (dernière taille vue, nombre de contrôles où elle n'a pas bougé).
        let mut pending: HashMap<PathBuf, (u64, u8)> = HashMap::new();
        let mut done: HashSet<PathBuf> = HashSet::new();
        let mut last = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(p) => {
                    if classify(&p) != Arrival::Skip && !done.contains(&p) {
                        pending.entry(p).or_insert((u64::MAX, 0));
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if last.elapsed() < Duration::from_secs(1) {
                continue;
            }
            last = Instant::now();
            let mut out = Vec::new();
            pending.retain(|p, (size, calm)| {
                let Ok(m) = std::fs::metadata(p) else { return false };
                if m.len() == *size && m.len() > 0 {
                    *calm += 1;
                } else {
                    (*size, *calm) = (m.len(), 0);
                }
                if *calm >= 2 && std::fs::File::open(p).is_ok() {
                    out.push(p.clone());
                    return false;
                }
                true
            });
            for p in out {
                done.insert(p.clone());
                ready(p);
            }
        }
    });
    Ok(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(artist: &str, title: &str) -> Track {
        Track { title: title.into(), artists: vec![artist.into()], ms: 200_000, uri: String::new(), image: String::new() }
    }

    #[test]
    fn liste_d_achats_suit_les_playlists() {
        let mut a = Achats::default();
        a.merge("Dancefloor", &[t("Bicep", "Glue"), t("Fred again..", "Delilah (pull me out of this)")], &[]);
        a.merge("Warmup", &[t("Bicep", "Glue")], &[]);
        assert_eq!(a.items.len(), 2);
        assert_eq!(a.items[0].sources, vec!["Dancefloor".to_string(), "Warmup".to_string()]);
        // Glue a été acheté (trouvé dans la bibliothèque à la relecture de Dancefloor) : il sort.
        a.merge("Dancefloor", &[t("Fred again..", "Delilah (pull me out of this)")], &[t("Bicep", "Glue")]);
        assert_eq!(a.wanted().len(), 1);
        // Retiré de la playlist Warmup et plus dans Dancefloor : plus de source, plus dans la liste.
        a.merge("Dancefloor", &[], &[]);
        assert!(a.items.is_empty());

        // Retiré à la main : reste noté, ne revient pas comme « à acheter ».
        a.merge("Dancefloor", &[t("Bicep", "Glue"), t("Fred again..", "Jungle")], &[]);
        assert_eq!(a.ignore(1).as_deref(), Some("Bicep — Glue"));
        a.merge("Dancefloor", &[t("Bicep", "Glue"), t("Fred again..", "Jungle")], &[]);
        assert_eq!(a.wanted().iter().map(|w| w.title.as_str()).collect::<Vec<_>>(), vec!["Jungle"]);
        assert_eq!(Achats::parse(&a.to_text()), a);
    }

    #[test]
    fn recherches_en_boutique() {
        let w = Wanted::of(&t("Daft Punk", "One More Time (feat. Romanthony) - 2001 Remaster"), "x");
        assert_eq!(w.query(), "Daft Punk One More Time");
        assert_eq!(w.bandcamp(), "https://bandcamp.com/search?q=Daft%20Punk%20One%20More%20Time&item_type=t");
        assert!(w.beatport().starts_with("https://www.beatport.com/search?q=Daft%20Punk"));
        let mut a = Achats::default();
        a.merge("Mes <favoris>", &[t("A & B", "Titre")], &[]);
        let h = a.html(None, None);
        assert!(h.contains("A &amp; B") && h.contains("Mes &lt;favoris&gt;") && h.contains("bandcamp.com/search"));
    }

    #[test]
    fn rangement_des_telechargements() {
        let root = Path::new("M");
        assert_eq!(dest_for(root, "Bicep - Isles", true), root.join("Bicep").join("Isles"));
        assert_eq!(dest_for(root, "Bicep - Isles - 03 Atlas", false), root.join("Bicep"));
        assert_eq!(dest_for(root, "17865432_Atlas_(Original_Mix)", false), root.join("Achats"));
        assert_eq!(dest_for(root, "Inconnu", true), root.join("Achats").join("Inconnu"));
        assert_eq!(classify(Path::new("x.zip")), Arrival::Zip);
        assert_eq!(classify(Path::new("x.FLAC")), Arrival::Audio);
        assert_eq!(classify(Path::new("x.flac.crdownload")), Arrival::Skip);
    }

    #[test]
    fn archive_bandcamp_rangee() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("platine-achats-{}", std::process::id()));
        let (dl, root) = (base.join("dl"), base.join("mix"));
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let zip_path = dl.join("Bicep - Isles.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("Bicep - Isles - 01 Atlas.flac", o).unwrap();
            z.write_all(b"pas vraiment du flac").unwrap();
            z.start_file("cover.jpg", o).unwrap();
            z.write_all(b"image").unwrap();
            z.start_file("../../evasion.mp3", o).unwrap();
            z.write_all(b"hors du dossier").unwrap();
            z.finish().unwrap();
        }
        let got = import(&zip_path, &root).unwrap();
        let album = root.join("Bicep").join("Isles");
        // Le chemin piégé (« ../../ ») n'écrit jamais hors du dossier de l'album.
        assert_eq!(got[0], album.join("Bicep - Isles - 01 Atlas.flac"));
        assert!(got.iter().all(|p| p.starts_with(&album)));
        assert!(!album.join("cover.jpg").exists());
        assert!(!base.join("evasion.mp3").exists());
        // Deuxième passage : déjà rangé, rien de nouveau.
        assert!(import(&zip_path, &root).unwrap().is_empty());
        // Petit fichier audio (message vocal) : ignoré ; l'original reste toujours dans Téléchargements.
        let small = dl.join("note vocale.mp3");
        std::fs::write(&small, b"court").unwrap();
        assert!(import(&small, &root).unwrap().is_empty());
        assert!(zip_path.exists() && small.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
