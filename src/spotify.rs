//! Spotify : connexion (OAuth avec PKCE, sans secret dans Platine), import d'une playlist en
//! liste Platine (associée à tes fichiers) et export de la tracklist de la soirée en playlist.
//!
//! Seuls des titres circulent : le son de Spotify n'est pas accessible aux logiciels tiers
//! (chiffré, et ses conditions interdisent de le mixer).

use crate::library::{Crate, Entry, fold};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const API: &str = "https://api.spotify.com/v1";
const ACCOUNTS: &str = "https://accounts.spotify.com";
/// Port de retour à déclarer dans l'appli Spotify : http://127.0.0.1:8888/callback.
pub const PORT: u16 = 8888;
const SCOPES: &str = "playlist-read-private playlist-read-collaborative playlist-modify-private playlist-modify-public user-library-read";
/// En dessous, deux titres ne sont pas le même morceau.
const MIN_SCORE: f32 = 0.7;

/// Un morceau côté Spotify.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub artists: Vec<String>,
    pub ms: u64,
    pub uri: String,
    /// Petite pochette (adresse https), vide si inconnue.
    pub image: String,
}

impl Track {
    pub fn label(&self) -> String {
        if self.artists.is_empty() { self.title.clone() } else { format!("{} — {}", self.artists.join(", "), self.title) }
    }

    fn from_json(v: &Value) -> Option<Track> {
        if v.get("type").and_then(Value::as_str).is_some_and(|t| t != "track") {
            return None; // épisode de podcast
        }
        let title = v.get("name")?.as_str()?.to_string();
        let artists = v
            .get("artists")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.get("name")?.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let ms = v.get("duration_ms").and_then(Value::as_u64).unwrap_or(0);
        let uri = v.get("uri").and_then(Value::as_str).unwrap_or("").to_string();
        // Pochettes de la plus grande à la plus petite : la plus petite qui fait au moins 60 px.
        let images: Vec<&Value> = v["album"]["images"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let image = images.iter().rev().find(|i| i["width"].as_u64().is_none_or(|w| w >= 60)).or(images.first()).and_then(|i| i["url"].as_str()).filter(|u| u.starts_with("https://")).unwrap_or("").to_string();
        Some(Track { title, artists, ms, uri, image })
    }
}

#[derive(Clone, Debug)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub count: u64,
    /// Empreinte de la version (change à chaque modification de la playlist).
    pub snapshot: String,
}

// ─── Correspondance avec tes fichiers ─────────────────────────────────────

/// Mots qui ne disent rien du morceau : mentions de version, d'invité, liaisons.
const NOISE: &[&str] = &[
    "feat", "ft", "featuring", "original", "mix", "edit", "radio", "extended", "club", "remaster", "remastered", "version", "the", "and", "with", "vs", "prod", "explicit", "clean", "mono", "stereo",
];

/// Mots qui font une autre version du morceau : présents d'un seul côté, ce n'est pas le même.
const VERSION: &[&str] = &["remix", "rmx", "bootleg", "rework", "vip", "dub", "flip", "live", "acoustic", "acoustique", "instrumental", "acapella", "cover", "reprise", "sped", "slowed"];

pub(crate) fn words(s: &str) -> Vec<String> {
    fold(s).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && !NOISE.contains(w)).map(str::to_string).collect()
}

/// Mots du titre, sans « (feat. X) » ni l'année d'un remaster (« - 2011 Remaster »).
fn title_words(title: &str) -> Vec<String> {
    let mut t = String::new();
    let mut depth = 0;
    let mut cut = false;
    for (i, c) in title.char_indices() {
        match c {
            '(' | '[' => {
                depth += 1;
                let rest = fold(title[i + 1..].trim_start());
                cut = ["feat", "ft.", "ft ", "with "].iter().any(|p| rest.starts_with(p));
                if !cut {
                    t.push(' ');
                }
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                cut = false;
                t.push(' ');
            }
            _ if cut => {}
            _ => t.push(c),
        }
    }
    let (main, suffix) = match t.split_once(" - ") {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (t, String::new()),
    };
    let remaster = fold(&suffix).contains("remaster");
    let mut w = words(&main);
    w.extend(words(&suffix).into_iter().filter(|x| !(remaster && x.len() == 4 && x.chars().all(|c| c.is_ascii_digit()))));
    w
}

/// Le morceau Spotify `t` est-il le fichier `name` (nom sans extension, dans le dossier `folder`) ?
/// 1 = sûr ; l'artiste peut être dans le nom ou le dossier ; un mot en trop (« Remix ») fait baisser.
pub fn score(t: &Track, name: &str, folder: &str) -> f32 {
    let tw = title_words(&t.title);
    if tw.is_empty() {
        return 0.0;
    }
    let nw = words(name);
    let fw = words(folder);
    let cov = tw.iter().filter(|w| nw.contains(w)).count() as f32 / tw.len() as f32;
    let aw: Vec<Vec<String>> = t.artists.iter().map(|a| words(a)).filter(|v| !v.is_empty()).collect();
    let artist = aw.iter().any(|a| a.iter().all(|w| nw.contains(w) || fw.contains(w)));
    let known = |w: &String| tw.contains(w) || aw.iter().flatten().any(|x| x == w) || w.chars().all(|c| c.is_ascii_digit());
    let extra = nw.iter().filter(|w| !known(w)).count() as f32 / nw.len().max(1) as f32;
    let versions = |v: &[String]| VERSION.iter().filter(|x| v.iter().any(|w| w == *x)).count();
    let other = versions(&tw) != versions(&nw);
    ((cov * if artist { 1.0 } else { 0.75 } - 0.4 * extra) * if other { 0.5 } else { 1.0 }).max(0.0)
}

/// Le fichier de la bibliothèque qui correspond le mieux (n°, note), à durée proche en cas d'égalité.
pub fn best_match(t: &Track, lib: &[Entry]) -> Option<(usize, f32)> {
    let secs = t.ms as f64 / 1000.0;
    let dur = |e: &Entry| e.meta.as_ref().and_then(|m| m.secs).map_or(1e9, |s| (s - secs).abs());
    let mut best: Option<(usize, f32)> = None;
    for (i, e) in lib.iter().enumerate() {
        let s = score(t, &e.name, &e.folder);
        if s < MIN_SCORE {
            continue;
        }
        best = match best {
            Some((j, b)) if b > s + 0.01 || ((b - s).abs() <= 0.01 && dur(&lib[j]) <= dur(e)) => Some((j, b)),
            _ => Some((i, s)),
        };
    }
    best
}

/// Associe une playlist à la bibliothèque : (morceau, n° du fichier, note) et les manquants.
#[allow(clippy::type_complexity)]
pub fn match_playlist(tracks: &[Track], lib: &[Entry]) -> (Vec<(Track, usize, f32)>, Vec<Track>) {
    let (mut found, mut missing) = (Vec::new(), Vec::new());
    for t in tracks {
        match best_match(t, lib) {
            Some((i, s)) => found.push((t.clone(), i, s)),
            None => missing.push(t.clone()),
        }
    }
    (found, missing)
}

/// La playlist désignée par son n° (1 = la première) ou son nom (sans accents, début ou morceau).
pub fn pick<'a>(pls: &'a [Playlist], which: &str) -> Result<&'a Playlist, String> {
    if let Ok(n) = which.trim().parse::<usize>() {
        return pls.get(n.wrapping_sub(1)).ok_or_else(|| format!("pas de playlist n° {n} ({} en tout)", pls.len()));
    }
    let w = fold(which.trim());
    if let Some(p) = pls.iter().find(|p| fold(&p.name) == w) {
        return Ok(p);
    }
    let hits: Vec<&Playlist> = pls.iter().filter(|p| fold(&p.name).contains(&w)).collect();
    match hits.as_slice() {
        [p] => Ok(p),
        [] => Err(format!("aucune playlist « {which} »")),
        _ => Err(format!("plusieurs playlists « {which} » : {}", hits.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// Nom de fichier sûr pour une liste (Windows refuse `<>:"/\|?*`).
pub fn safe_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_end_matches('.').trim().to_string();
    if s.is_empty() { "Spotify".into() } else { s }
}

/// Recherche Spotify pour un fichier : ses mots utiles (« Artiste - Titre (Extended Mix) » → « artiste titre »).
pub fn query_of(name: &str) -> String {
    words(name).join(" ")
}

// ─── Connexion ────────────────────────────────────────────────────────────

fn auth_file() -> PathBuf {
    crate::media::data_dir().join("spotify.txt")
}

fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
    }
    out
}

/// Défi PKCE : base64url(SHA-256(vérifieur)).
fn challenge(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

fn random(n: usize) -> Result<Vec<u8>, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| format!("hasard indisponible : {e}"))?;
    Ok(b)
}

pub(crate) fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
                continue;
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

pub(crate) fn open_browser(url: &str) {
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    let _ = r;
}

/// Attend le retour du navigateur sur `/callback` et rend le code d'autorisation.
fn wait_code(listener: &TcpListener, state: &str, within: Duration) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + within;
    loop {
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err("pas de réponse du navigateur (3 min) — relance `platine spotify login`".into());
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let Some(query) = target.strip_prefix("/callback") else {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        };
        let params: Vec<(String, String)> = query
            .trim_start_matches('?')
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_string(), dec(v)))
            .collect();
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let res = match (get("state"), get("code"), get("error")) {
            (_, _, Some(e)) => Err(format!("Spotify a refusé la connexion ({e})")),
            (Some(s), Some(c), None) if s == state => Ok(c),
            _ => Err("réponse inattendue du navigateur (state différent) — relance `platine spotify login`".to_string()),
        };
        let msg = if res.is_ok() { "Platine est connecté à Spotify. Tu peux fermer cet onglet." } else { "Échec de la connexion : regarde le terminal de Platine." };
        let body = format!("<!DOCTYPE html><meta charset=utf-8><title>Platine</title><body style=\"font:18px sans-serif;margin:3em\"><p>{msg}</p>");
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        return res;
    }
}

fn token(agent: &ureq::Agent, form: &[(&str, &str)]) -> Result<Value, String> {
    let mut r = agent.post(format!("{ACCOUNTS}/api/token")).send_form(form.iter().copied()).map_err(|e| format!("réseau : {e}"))?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status != 200 {
        let why = v["error_description"].as_str().or(v["error"].as_str()).unwrap_or(&text);
        return Err(format!("Spotify refuse la connexion : {why}"));
    }
    Ok(v)
}

/// `platine spotify login <client-id>` : ouvre la page d'autorisation, attend le retour, garde le jeton.
pub fn login(client_id: &str) -> Result<String, String> {
    let client_id = client_id.trim();
    if client_id.len() < 16 || !client_id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("identifiant d'appli invalide : copie le « Client ID » de ton appli (developer.spotify.com → Dashboard → ton appli → Settings)".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", PORT))
        .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
        .map_err(|e| format!("port local indisponible : {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let verifier = b64url(&random(48)?);
    let state = b64url(&random(12)?);
    let url = format!(
        "{ACCOUNTS}/authorize?client_id={client_id}&response_type=code&redirect_uri={}&code_challenge_method=S256&code_challenge={}&state={state}&scope={}",
        enc(&redirect),
        challenge(&verifier),
        enc(SCOPES)
    );
    println!("Autorise Platine dans le navigateur qui s'ouvre (sinon, ouvre ce lien) :\n{url}\n");
    open_browser(&url);
    let code = wait_code(&listener, &state, Duration::from_secs(180))?;
    let agent = agent();
    let v = token(&agent, &[("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &redirect), ("client_id", client_id), ("code_verifier", &verifier)])?;
    let refresh = v["refresh_token"].as_str().ok_or("Spotify n'a pas donné de jeton de renouvellement")?.to_string();
    let mut s = Session {
        client_id: client_id.to_string(),
        refresh,
        access: v["access_token"].as_str().unwrap_or("").to_string(),
        expires: Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60)),
        agent,
    };
    s.save()?;
    let me = s.call("GET", &format!("{API}/me"), None)?;
    Ok(me["display_name"].as_str().or(me["id"].as_str()).unwrap_or("?").to_string())
}

/// `platine spotify logout` : oublie le jeton (l'accès se retire aussi dans ton compte Spotify → Applis).
pub fn logout() -> Result<(), String> {
    match std::fs::remove_file(auth_file()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub const NOT_CONNECTED: &str = "pas connecté à Spotify : `platine spotify login <client-id>` dans un terminal (voir le README, section Spotify)";

/// Une connexion ouverte à l'API.
pub struct Session {
    client_id: String,
    refresh: String,
    access: String,
    expires: Instant,
    agent: ureq::Agent,
}

impl Session {
    /// Reprend la connexion gardée par `login`.
    pub fn open() -> Result<Session, String> {
        let text = std::fs::read_to_string(auth_file()).map_err(|_| NOT_CONNECTED.to_string())?;
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.trim().to_string());
        let (Some(client_id), Some(refresh)) = (get("client_id"), get("refresh_token")) else {
            return Err(NOT_CONNECTED.into());
        };
        let mut s = Session { client_id, refresh, access: String::new(), expires: Instant::now(), agent: agent() };
        s.renew()?;
        Ok(s)
    }

    fn save(&self) -> Result<(), String> {
        let f = auth_file();
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&f, format!("# Platine — connexion Spotify (garde ce fichier pour toi)\nclient_id={}\nrefresh_token={}\n", self.client_id, self.refresh)).map_err(|e| e.to_string())
    }

    fn renew(&mut self) -> Result<(), String> {
        let v = token(&self.agent, &[("grant_type", "refresh_token"), ("refresh_token", &self.refresh), ("client_id", &self.client_id)])
            .map_err(|e| format!("{e} — relance `platine spotify login <client-id>`"))?;
        self.access = v["access_token"].as_str().unwrap_or("").to_string();
        self.expires = Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60));
        // Spotify peut faire tourner le jeton de renouvellement : on garde le nouveau.
        if let Some(r) = v["refresh_token"].as_str()
            && r != self.refresh
        {
            self.refresh = r.to_string();
            self.save()?;
        }
        Ok(())
    }

    /// Appel à l'API : renouvelle le jeton si besoin, attend quand Spotify demande de ralentir.
    fn call(&mut self, method: &str, url: &str, body: Option<&Value>) -> Result<Value, String> {
        for attempt in 0..4 {
            if Instant::now() >= self.expires {
                self.renew()?;
            }
            let auth = format!("Bearer {}", self.access);
            let r = match (method, body) {
                ("GET", _) => self.agent.get(url).header("Authorization", &auth).call(),
                (_, b) => self.agent.post(url).header("Authorization", &auth).header("Content-Type", "application/json").send(b.unwrap_or(&Value::Null).to_string()),
            };
            let mut r = r.map_err(|e| format!("réseau : {e}"))?;
            let status = r.status().as_u16();
            let wait = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(2);
            let text = r.body_mut().read_to_string().unwrap_or_default();
            match status {
                200..=299 => return Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
                401 if attempt == 0 => self.renew()?,
                429 if text.contains("QUOTA_EXCEEDED") => return Err("quota Spotify épuisé (niveau Personal) : réessaie plus tard".into()),
                429 if wait <= 30 => std::thread::sleep(Duration::from_secs(wait)),
                _ => {
                    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                    let msg = v["error"]["message"].as_str().unwrap_or(text.trim());
                    let hint = if msg.to_lowercase().contains("scope") {
                        " — autorisation manquante : relance `platine spotify login <client-id>` une fois (nouvelle autorisation : titres likés)"
                    } else if status == 403 {
                        " (ton compte est-il Premium, et ajouté dans User Management de l'appli ?)"
                    } else {
                        ""
                    };
                    return Err(format!("Spotify {status} : {msg}{hint}"));
                }
            }
        }
        Err("Spotify demande de ralentir : réessaie dans un moment".into())
    }

    /// Tes playlists (les tiennes et celles que tu suis).
    pub fn playlists(&mut self) -> Result<Vec<Playlist>, String> {
        let mut out = Vec::new();
        let mut url = format!("{API}/me/playlists?limit=50");
        loop {
            let v = self.call("GET", &url, None)?;
            for p in v["items"].as_array().into_iter().flatten() {
                let count = p["items"]["total"].as_u64().or(p["tracks"]["total"].as_u64()).unwrap_or(0);
                if let (Some(id), Some(name)) = (p["id"].as_str(), p["name"].as_str()) {
                    out.push(Playlist { id: id.into(), name: name.into(), count, snapshot: p["snapshot_id"].as_str().unwrap_or("").to_string() });
                }
            }
            match v["next"].as_str() {
                Some(n) if out.len() < 2000 => url = n.to_string(),
                _ => return Ok(out),
            }
        }
    }

    pub fn tracks(&mut self, id: &str) -> Result<Vec<Track>, String> {
        let mut out = Vec::new();
        let mut url = format!("{API}/playlists/{}/items?limit=50", enc(id));
        loop {
            let v = self.call("GET", &url, None)?;
            for it in v["items"].as_array().into_iter().flatten() {
                let t = if it["item"].is_object() { &it["item"] } else { &it["track"] };
                out.extend(Track::from_json(t));
            }
            match v["next"].as_str() {
                Some(n) if out.len() < 10_000 => url = n.to_string(),
                _ => return Ok(out),
            }
        }
    }

    pub fn search(&mut self, q: &str) -> Result<Vec<Track>, String> {
        let v = self.call("GET", &format!("{API}/search?type=track&limit=10&q={}", enc(q)), None)?;
        Ok(v["tracks"]["items"].as_array().into_iter().flatten().filter_map(Track::from_json).collect())
    }

    /// Tes titres likés, les plus récents d'abord (5000 au plus).
    pub fn liked(&mut self) -> Result<Vec<Track>, String> {
        let mut out = Vec::new();
        let mut url = format!("{API}/me/tracks?limit=50");
        loop {
            let v = self.call("GET", &url, None)?;
            for it in v["items"].as_array().into_iter().flatten() {
                let t = if it["track"].is_object() { &it["track"] } else { &it["item"] };
                out.extend(Track::from_json(t));
            }
            match v["next"].as_str() {
                Some(n) if out.len() < 5000 => url = n.to_string(),
                _ => return Ok(out),
            }
        }
    }

    /// Crée une playlist vide ; rend (id, lien).
    pub fn new_playlist(&mut self, name: &str, description: &str, public: bool) -> Result<(String, String), String> {
        let v = self.call("POST", &format!("{API}/me/playlists"), Some(&json!({ "name": name, "public": public, "description": description })))?;
        let id = v["id"].as_str().ok_or("Spotify n'a pas créé la playlist")?.to_string();
        Ok((id, v["external_urls"]["spotify"].as_str().unwrap_or("").to_string()))
    }

    /// Ajoute des morceaux à la fin d'une playlist (par paquets de 100).
    pub fn add(&mut self, id: &str, uris: &[String]) -> Result<(), String> {
        for chunk in uris.chunks(100) {
            self.call("POST", &format!("{API}/playlists/{}/items", enc(id)), Some(&json!({ "uris": chunk })))?;
        }
        Ok(())
    }

    /// Crée une playlist privée et y met les morceaux ; rend son lien.
    pub fn create(&mut self, name: &str, description: &str, uris: &[String]) -> Result<String, String> {
        let (id, url) = self.new_playlist(name, description, false)?;
        self.add(&id, uris)?;
        Ok(url)
    }

    /// Le morceau Spotify d'un fichier (nom, dossier), s'il est sûr.
    pub fn find_file(&mut self, name: &str, folder: &str) -> Result<Option<Track>, String> {
        let q = query_of(name);
        if q.is_empty() {
            return Ok(None);
        }
        let hits = self.search(&q)?;
        Ok(hits.into_iter().map(|t| { let s = score(&t, name, folder); (t, s) }).filter(|(_, s)| *s >= MIN_SCORE).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(t, _)| t))
    }
}

// ─── Import et export ─────────────────────────────────────────────────────

pub struct Imported {
    pub name: String,
    pub total: usize,
    /// (morceau, fichier, note) : note < 0,9 = à vérifier.
    pub found: Vec<(Track, PathBuf, f32)>,
    pub missing: Vec<Track>,
    pub missing_file: Option<PathBuf>,
}

/// Nom de liste et identifiant de synchro des titres likés.
pub const LIKES: &str = "Titres likés";
const LIKES_ID: &str = "likes";

/// `spotify import likes` (ou « likés », « liked ») : les titres likés plutôt qu'une playlist.
pub fn is_likes(which: &str) -> bool {
    matches!(fold(which.trim()).as_str(), "likes" | "like" | "liked" | "likes titres" | "titres likes" | "favoris" | "coups de coeur")
}

/// Importe la playlist `which` (n° ou nom, ou `likes`) en liste Platine, associée aux fichiers de `lib`.
/// Les morceaux absents sont écrits dans « NOM — manquants.txt » à côté (à acheter).
/// L'import est retenu pour `spotify sync`.
pub fn import(s: &mut Session, which: &str, lib: &[Entry], dir: &Path) -> Result<Imported, String> {
    let (id, title, snapshot, tracks) = if is_likes(which) {
        (LIKES_ID.to_string(), LIKES.to_string(), String::new(), s.liked()?)
    } else {
        let pls = s.playlists()?;
        let p = pick(&pls, which)?.clone();
        let tracks = s.tracks(&p.id)?;
        (p.id, p.name, p.snapshot, tracks)
    };
    let r = import_tracks(&title, &tracks, lib, dir)?;
    let mut known = Synced::load(dir);
    known.set(Synced { id, snapshot, missing: r.missing.len(), name: title });
    known.save(dir)?;
    Ok(r)
}

/// Une playlist déjà importée (fichier « spotify-sync.txt » à côté des listes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Synced {
    pub id: String,
    pub snapshot: String,
    pub missing: usize,
    pub name: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct SyncList(pub Vec<Synced>);

impl Synced {
    fn load(dir: &Path) -> SyncList {
        let text = std::fs::read_to_string(dir.join("spotify-sync.txt")).unwrap_or_default();
        SyncList(
            text.lines()
                .filter(|l| !l.starts_with('#'))
                .filter_map(|l| {
                    let mut f = l.splitn(4, '\t');
                    Some(Synced { id: f.next()?.into(), snapshot: f.next()?.into(), missing: f.next()?.parse().ok()?, name: f.next()?.into() })
                })
                .collect(),
        )
    }
}

impl SyncList {
    fn set(&mut self, s: Synced) {
        match self.0.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s,
            None => self.0.push(s),
        }
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut out = String::from("# Platine — playlists Spotify importées (pour `spotify sync`) : id, version, manquants, nom\n");
        for s in &self.0 {
            out.push_str(&format!("{}\t{}\t{}\t{}\n", s.id, s.snapshot, s.missing, s.name));
        }
        std::fs::write(dir.join("spotify-sync.txt"), out).map_err(|e| e.to_string())
    }
}

/// Que faire d'une playlist déjà importée : `None` = à jour.
fn needs_sync(known: &Synced, now: Option<&Playlist>) -> Option<&'static str> {
    match now {
        _ if known.id == LIKES_ID => Some("titres likés relus"),
        None => None,
        Some(p) if p.snapshot != known.snapshot => Some("modifiée sur Spotify"),
        Some(_) if known.missing > 0 => Some("manquants recherchés dans ta bibliothèque"),
        Some(_) => None,
    }
}

/// `spotify sync` : réimporte les playlists modifiées depuis leur import, et celles qui avaient
/// des manquants (tes nouveaux fichiers peuvent les combler). Rend les lignes du compte rendu.
pub fn sync(s: &mut Session, lib: &[Entry], dir: &Path) -> Result<Vec<String>, String> {
    let mut known = Synced::load(dir);
    if known.0.is_empty() {
        return Ok(vec!["rien à synchroniser : importe d'abord une playlist (`spotify import N`, ou `spotify import likes`)".into()]);
    }
    let pls = s.playlists()?;
    let mut out = Vec::new();
    for k in known.0.clone() {
        let now = pls.iter().find(|p| p.id == k.id);
        if k.id != LIKES_ID && now.is_none() {
            out.push(format!("· « {} » : n'est plus dans ton compte Spotify (liste gardée telle quelle)", k.name));
            continue;
        }
        let Some(why) = needs_sync(&k, now) else {
            out.push(format!("· « {} » : à jour", k.name));
            continue;
        };
        let (tracks, snapshot, name) = match now {
            Some(p) => (s.tracks(&p.id)?, p.snapshot.clone(), p.name.clone()),
            None => (s.liked()?, String::new(), LIKES.to_string()),
        };
        let r = import_tracks(&name, &tracks, lib, dir)?;
        let gained = k.missing.saturating_sub(r.missing.len());
        let more = if gained > 0 { format!(", {gained} manquant(s) retrouvé(s)") } else { String::new() };
        out.push(format!("✓ « {name} » ({why}) : {} / {} dans ta bibliothèque{more}", r.found.len(), r.total));
        known.set(Synced { id: k.id.clone(), snapshot, missing: r.missing.len(), name });
    }
    known.save(dir)?;
    Ok(out)
}

/// Écrit la liste `title` (m3u8) avec les fichiers trouvés, et les manquants à côté.
pub fn import_tracks(title: &str, tracks: &[Track], lib: &[Entry], dir: &Path) -> Result<Imported, String> {
    let (found, missing) = match_playlist(tracks, lib);
    let p = Playlist { id: String::new(), name: title.to_string(), count: 0, snapshot: String::new() };
    let name = safe_name(&p.name);
    let mut c = Crate { file: dir.join(format!("{name}.m3u8")), ..Crate::new(&name) };
    for (_, i, _) in &found {
        if !c.paths.contains(&lib[*i].path) {
            c.paths.push(lib[*i].path.clone());
        }
    }
    c.save()?;
    let missing_file = dir.join(format!("{name} — manquants.txt"));
    let missing_file = if missing.is_empty() {
        let _ = std::fs::remove_file(&missing_file);
        None
    } else {
        let mut out = format!("Playlist Spotify « {} » : {} morceau(x) absent(s) de ta bibliothèque\n\n", p.name, missing.len());
        for t in &missing {
            out.push_str(&t.label());
            out.push('\n');
        }
        std::fs::write(&missing_file, out).map_err(|e| e.to_string())?;
        Some(missing_file)
    };
    // La liste d'achats suit : manquants à acheter, ce qui est arrivé en sort.
    let mut achats = crate::achats::Achats::load(dir);
    achats.merge(&p.name, &missing, &found.iter().map(|(t, _, _)| t.clone()).collect::<Vec<_>>());
    achats.save(dir)?;
    let found = found.into_iter().map(|(t, i, sc)| (t, lib[i].path.clone(), sc)).collect();
    Ok(Imported { name, total: tracks.len(), found, missing, missing_file })
}

impl Imported {
    /// Compte rendu (terminal et console live).
    pub fn report(&self) -> Vec<String> {
        let mut out = vec![format!(
            "✓ liste « {} » : {} / {} morceau(x) trouvé(s) dans ta bibliothèque — `@{}` dans la bibliothèque, `automix {}`",
            self.name,
            self.found.len(),
            self.total,
            self.name,
            self.name
        )];
        for (t, p, _) in self.found.iter().filter(|(_, _, s)| *s < 0.9) {
            out.push(format!("  ? à vérifier : {} → {}", t.label(), p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        }
        if let Some(f) = &self.missing_file {
            out.push(format!("  ✗ {} manquant(s), listés dans {}", self.missing.len(), f.display()));
            for t in self.missing.iter().take(5) {
                out.push(format!("    {}", t.label()));
            }
            if self.missing.len() > 5 {
                out.push(format!("    … et {} autre(s)", self.missing.len() - 5));
            }
        }
        out
    }
}

pub struct Exported {
    pub url: String,
    pub added: usize,
    pub missing: Vec<String>,
}

/// Crée la playlist `title` avec les morceaux joués (nom de fichier, dossier) retrouvés sur Spotify.
pub fn export(s: &mut Session, played: &[(String, String)], title: &str) -> Result<Exported, String> {
    let (mut uris, mut missing) = (Vec::<String>::new(), Vec::new());
    for (name, folder) in played {
        match s.find_file(name, folder)? {
            Some(t) if !uris.contains(&t.uri) => uris.push(t.uri),
            Some(_) => {}
            None => missing.push(name.clone()),
        }
    }
    if uris.is_empty() {
        return Err(format!("aucun des {} morceaux trouvé sur Spotify", played.len()));
    }
    let url = s.create(title, "Tracklist jouée avec Platine", &uris)?;
    Ok(Exported { url, added: uris.len(), missing })
}

// ─── Pendant la soirée ────────────────────────────────────────────────────

/// Connecté (un jeton est gardé) : les fonctions Spotify de la soirée peuvent s'activer.
pub fn connected() -> bool {
    auth_file().exists()
}

/// État de la playlist de la soirée, lu par la console et les pages.
#[derive(Clone, Debug, Default)]
pub struct LiveState {
    pub id: String,
    pub url: String,
    pub public: bool,
    pub added: usize,
    pub missing: Vec<String>,
    pub error: Option<String>,
}

/// `spotify live` : la playlist de la soirée, tenue à jour en arrière-plan à chaque morceau noté.
pub struct LiveList {
    tx: std::sync::mpsc::Sender<(String, String)>,
    pub state: std::sync::Arc<std::sync::Mutex<LiveState>>,
}

impl LiveList {
    /// Crée la playlist (ou reprend `existing` : id et lien), y met `catch_up`, puis chaque `push`.
    pub fn start(title: String, public: bool, existing: Option<(String, String)>, catch_up: Vec<(String, String)>) -> LiveList {
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        let state = std::sync::Arc::new(std::sync::Mutex::new(LiveState { public, ..Default::default() }));
        let st = state.clone();
        std::thread::spawn(move || {
            let set = |f: &dyn Fn(&mut LiveState)| {
                if let Ok(mut s) = st.lock() {
                    f(&mut s);
                }
            };
            let fail = |e: String| {
                crate::live::say(format!("  ✗ Spotify : {e}"));
                set(&|s| s.error = Some(e.clone()));
            };
            let mut s = match Session::open() {
                Ok(s) => s,
                Err(e) => return fail(e),
            };
            let (id, url, mut have) = match existing {
                Some((id, url)) => {
                    let have: std::collections::HashSet<String> = s.tracks(&id).map(|t| t.into_iter().map(|t| t.uri).collect()).unwrap_or_default();
                    crate::live::say(format!("  ♪ Spotify : playlist de la soirée reprise ({} morceau(x)) — {url}", have.len()));
                    (id, url, have)
                }
                None => match s.new_playlist(&title, "Tracklist en direct, jouée avec Platine", public) {
                    Ok((id, url)) => {
                        let vis = if public { "publique" } else { "privée" };
                        crate::live::say(format!("  ♪ Spotify : playlist {vis} « {title} » — {url}"));
                        (id, url, Default::default())
                    }
                    Err(e) => return fail(e),
                },
            };
            set(&|x| {
                x.id = id.clone();
                x.url = url.clone();
            });
            for (name, folder) in catch_up.into_iter().chain(rx) {
                match s.find_file(&name, &folder) {
                    Ok(Some(t)) if have.contains(&t.uri) => {}
                    Ok(Some(t)) => match s.add(&id, std::slice::from_ref(&t.uri)) {
                        Ok(()) => {
                            have.insert(t.uri.clone());
                            set(&|x| x.added += 1);
                            crate::live::say(format!("  ♪ Spotify : + {}", t.label()));
                        }
                        Err(e) => fail(e),
                    },
                    Ok(None) => {
                        set(&|x| x.missing.push(name.clone()));
                        crate::live::say(format!("  ♪ Spotify : « {name} » introuvable dans le catalogue (pas ajouté)"));
                    }
                    Err(e) => fail(e),
                }
            }
        });
        LiveList { tx, state }
    }

    /// Un morceau noté dans l'historique (nom de fichier, dossier).
    pub fn push(&self, name: String, folder: String) {
        let _ = self.tx.send((name, folder));
    }

    pub fn snapshot(&self) -> LiveState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Recherche dans le catalogue pour la page des demandes : une connexion partagée, ouverte au premier besoin.
pub fn searcher() -> impl Fn(&str) -> Result<Vec<Track>, String> + Send + Sync + 'static {
    let session: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);
    move |q| {
        let mut g = session.lock().map_err(|_| "recherche indisponible".to_string())?;
        if g.is_none() {
            *g = Some(Session::open()?);
        }
        g.as_mut().map_or(Ok(Vec::new()), |s| s.search(q))
    }
}

/// Nom de fichier et dernier dossier d'un morceau (pour l'export).
pub fn name_and_folder(path: &Path, name: &str) -> (String, String) {
    let folder = path.parent().and_then(Path::file_name).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    (name.to_string(), folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(title: &str, artists: &[&str]) -> Track {
        Track { title: title.into(), artists: artists.iter().map(|a| a.to_string()).collect(), ms: 0, uri: format!("spotify:track:{title}"), image: String::new() }
    }

    #[test]
    fn pkce_comme_la_rfc() {
        // RFC 7636, annexe B.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(enc("a b/é"), "a%20b%2F%C3%A9");
        assert_eq!(dec("a%20b%2F%C3%A9+c"), "a b/é c");
        assert_eq!(dec("100%"), "100%");
    }

    #[test]
    fn meme_morceau_sous_d_autres_noms() {
        let strobe = t("Strobe", &["deadmau5"]);
        assert!(score(&strobe, "deadmau5 - Strobe (Original Mix)", "") > 0.95);
        assert!(score(&strobe, "Strobe", "Electro/deadmau5") > 0.95, "artiste dans le dossier");
        assert!(score(&strobe, "Strobe", "") >= MIN_SCORE, "sans artiste : accepté, mais moins sûr");
        assert!(score(&strobe, "Strobe", "") < 0.9);
        assert!(score(&strobe, "deadmau5 - Strobe (Michael Woods Remix)", "") < MIN_SCORE, "un remix n'est pas l'original");
        assert!(score(&t("Strobe - Michael Woods Remix", &["deadmau5"]), "deadmau5 - Strobe", "") < MIN_SCORE);
        assert!(score(&t("Strobe - Michael Woods Remix", &["deadmau5", "Michael Woods"]), "Deadmau5 - Strobe (Michael Woods Remix)", "") > 0.95);
        // Accents, invités, remaster.
        assert!(score(&t("Café Del Mar - Energy 52 Remix", &["Energy 52"]), "Energy 52 - Cafe del Mar (Energy 52 Remix)", "") > 0.95);
        assert!(score(&t("One More Time (feat. Romanthony)", &["Daft Punk"]), "Daft Punk - One More Time", "") > 0.95);
        assert!(score(&t("Blue Monday - 2016 Remaster", &["New Order"]), "New Order - Blue Monday", "") > 0.95);
        assert!(score(&t("Blue Monday '88", &["New Order"]), "New Order - Blue Monday", "") < 0.95);
        assert!(score(&strobe, "Daft Punk - Around the World", "") < 0.1);
    }

    #[test]
    fn playlist_associee_a_la_bibliotheque() {
        let root = Path::new("C:/musique");
        let lib: Vec<Entry> = ["House/Daft Punk - One More Time.mp3", "Electro/deadmau5 - Strobe (Michael Woods Remix).mp3", "Electro/deadmau5 - Strobe (Original Mix).flac"]
            .iter()
            .map(|f| Entry::new(root, root.join(f)))
            .collect();
        let pl = [t("Strobe", &["deadmau5"]), t("One More Time", &["Daft Punk"]), t("Inconnu", &["Personne"])];
        let (found, missing) = match_playlist(&pl, &lib);
        assert_eq!(found.iter().map(|(_, i, _)| *i).collect::<Vec<_>>(), [2, 0], "l'original, pas le remix");
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].label(), "Personne — Inconnu");

        let dir = std::env::temp_dir().join(format!("platine-spotify-{}", std::process::id()));
        let mut c = Crate { file: dir.join("Ma soirée.m3u8"), ..Crate::new("Ma soirée") };
        c.paths = found.iter().map(|(_, i, _)| lib[*i].path.clone()).collect();
        c.save().unwrap();
        assert_eq!(Crate::read(&c.file, false).unwrap().paths.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choix_de_la_playlist_et_noms() {
        let pls: Vec<Playlist> = ["Warm-up", "Soirée techno", "Techno peak"].iter().enumerate().map(|(i, n)| Playlist { id: i.to_string(), name: n.to_string(), count: 0, snapshot: String::new() }).collect();
        assert_eq!(pick(&pls, "2").unwrap().name, "Soirée techno");
        assert_eq!(pick(&pls, "warm").unwrap().name, "Warm-up");
        assert_eq!(pick(&pls, "soiree").unwrap().name, "Soirée techno");
        assert!(pick(&pls, "techno").unwrap_err().contains("plusieurs"));
        assert!(pick(&pls, "9").is_err());
        assert_eq!(safe_name("AC/DC: best of?"), "AC DC best of");
        assert_eq!(safe_name("..."), "Spotify");
        assert_eq!(query_of("Daft Punk - One More Time (Extended Mix)"), "daft punk one more time");
    }

    #[test]
    fn synchro_et_titres_likes() {
        assert!(is_likes("likes") && is_likes("Titres likés") && is_likes("liked") && !is_likes("Techno"));
        let k = |id: &str, snap: &str, missing| Synced { id: id.into(), snapshot: snap.into(), missing, name: "x".into() };
        let p = |snap: &str| Playlist { id: "p".into(), name: "x".into(), count: 0, snapshot: snap.into() };
        assert_eq!(needs_sync(&k("p", "v1", 0), Some(&p("v1"))), None, "à jour");
        assert!(needs_sync(&k("p", "v1", 0), Some(&p("v2"))).is_some(), "modifiée");
        assert!(needs_sync(&k("p", "v1", 3), Some(&p("v1"))).is_some(), "des manquants à rechercher");
        assert!(needs_sync(&k(LIKES_ID, "", 0), None).is_some(), "les likés sont toujours relus");
        // Le fichier de suivi : relu tel quel, mis à jour sans doublon.
        let dir = std::env::temp_dir().join(format!("platine-sync-{}", std::process::id()));
        let mut l = SyncList::default();
        l.set(k("p", "v1", 2));
        l.set(k(LIKES_ID, "", 0));
        l.set(k("p", "v2", 0));
        l.save(&dir).unwrap();
        assert_eq!(Synced::load(&dir), SyncList(vec![k("p", "v2", 0), k(LIKES_ID, "", 0)]));
        let _ = std::fs::remove_dir_all(&dir);
        // Pochette : la plus petite d'au moins 60 px.
        let v = json!({ "type": "track", "name": "Strobe", "artists": [{ "name": "deadmau5" }], "duration_ms": 1, "uri": "spotify:track:1",
            "album": { "images": [{ "url": "https://i.scdn.co/640", "width": 640 }, { "url": "https://i.scdn.co/300", "width": 300 }, { "url": "https://i.scdn.co/64", "width": 64 }] } });
        assert_eq!(Track::from_json(&v).unwrap().image, "https://i.scdn.co/64");
    }

    #[test]
    fn retour_du_navigateur() {
        let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            for req in ["GET /favicon.ico HTTP/1.1\r\n\r\n", "GET /callback?code=abc%2Dd&state=xyz HTTP/1.1\r\n\r\n"] {
                let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                s.write_all(req.as_bytes()).unwrap();
                let mut resp = String::new();
                let _ = std::io::Read::read_to_string(&mut s, &mut resp);
            }
        });
        assert_eq!(wait_code(&l, "xyz", Duration::from_secs(5)).unwrap(), "abc-d");
        h.join().unwrap();
        // Mauvais state : refusé.
        let h = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /callback?code=abc&state=autre HTTP/1.1\r\n\r\n").unwrap();
            let mut resp = String::new();
            let _ = std::io::Read::read_to_string(&mut s, &mut resp);
            assert!(resp.contains("chec"));
        });
        assert!(wait_code(&l, "xyz", Duration::from_secs(5)).is_err());
        h.join().unwrap();
    }
}
