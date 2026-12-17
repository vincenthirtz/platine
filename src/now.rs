//! « En ce moment » : une petite page web locale (source navigateur d'OBS, écran dans la salle)
//! et un fichier texte (source texte d'OBS) avec le morceau qui joue.
//!
//! Le serveur ne fait que lire : il sert la page et l'état en JSON, rien d'autre.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 8090;

/// « Artiste - Titre (Extended Mix) » → (Some(« Artiste »), « Titre (Extended Mix) »).
pub fn split_artist(name: &str) -> (Option<&str>, &str) {
    match name.split_once(" - ").or_else(|| name.split_once(" – ")) {
        Some((a, t)) if !a.trim().is_empty() && !t.trim().is_empty() => (Some(a.trim()), t.trim()),
        _ => (None, name.trim()),
    }
}

/// Ce que la page affiche.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub name: String,
    pub bpm: f32,
    pub key: Option<String>,
    /// Morceaux précédents (le plus récent d'abord).
    pub history: Vec<String>,
    /// Playlist publique de la soirée (`spotify live`), vide sinon.
    pub playlist: String,
}

impl State {
    pub fn to_json(&self) -> Value {
        let (artist, title) = split_artist(&self.name);
        json!({
            "artist": artist.unwrap_or(""),
            "title": title,
            "bpm": (self.bpm * 10.0).round() / 10.0,
            "key": self.key.clone().unwrap_or_default(),
            "history": self.history,
            "playlist": self.playlist,
            "playlist_qr": if self.playlist.is_empty() { String::new() } else { crate::demandes::qr_svg(&self.playlist).unwrap_or_default() },
        })
    }

    /// Une ligne pour la source texte d'OBS.
    pub fn line(&self) -> String {
        if self.name.is_empty() { String::new() } else { format!("♪ {}", self.name) }
    }
}

pub struct Server {
    pub addr: SocketAddr,
    pub lan: bool,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<String>>,
}

impl Server {
    /// Écoute sur 127.0.0.1 (ou sur le réseau local si `lan`), au port donné ou au suivant libre.
    pub fn start(lan: bool, port: u16) -> Result<Server, String> {
        let ip = std::net::Ipv4Addr::from(if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] });
        let listener = (port..port.saturating_add(10))
            .find_map(|p| TcpListener::bind((ip, p)).ok())
            .ok_or_else(|| format!("ports {port} à {} occupés", port.saturating_add(9)))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(State::default().to_json().to_string()));
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => serve(s, &st),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });
        Ok(Server { addr, lan, stop, state })
    }

    pub fn set(&self, s: &State) {
        if let Ok(mut j) = self.state.lock() {
            *j = s.to_json().to_string();
        }
    }

    /// Adresse à ouvrir : sur ce PC, ou depuis un autre appareil du réseau local.
    pub fn url(&self) -> String {
        let host = if self.lan { lan_ip().unwrap_or_else(|| "IP-DE-CE-PC".into()) } else { "127.0.0.1".into() };
        format!("http://{host}:{}/", self.addr.port())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// L'adresse de ce PC sur le réseau local (aucun paquet n'est envoyé : la route suffit).
pub(crate) fn lan_ip() -> Option<String> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.168.0.1:9").ok()?;
    Some(s.local_addr().ok()?.ip().to_string())
}

fn serve(mut s: TcpStream, state: &Mutex<String>) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    let _ = BufReader::new(&s).read_line(&mut line);
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or("/");
    let (status, ctype, body) = match path {
        "/" | "/index.html" => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        "/now.json" => ("200 OK", "application/json; charset=utf-8", state.lock().map(|j| j.clone()).unwrap_or_default()),
        _ => ("404 Not Found", "text/plain; charset=utf-8", "introuvable".to_string()),
    };
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// La page : fond transparent (OBS) ; `?ecran` : fond noir, en grand, pour un écran dans la salle.
const PAGE: &str = r#"<!DOCTYPE html>
<html lang="fr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Platine — en ce moment</title>
<style>
  html, body { margin: 0; background: transparent; color: #fff; font-family: "Segoe UI", system-ui, sans-serif; }
  body.ecran { background: #000; display: flex; align-items: center; justify-content: center; min-height: 100vh; }
  #card { display: inline-block; padding: 18px 26px; border-radius: 14px; background: rgba(0, 0, 0, .55); transition: opacity .6s; }
  body.ecran #card { background: none; text-align: center; }
  #artist { font-size: 22px; opacity: .8; letter-spacing: .02em; }
  #title { font-size: 38px; font-weight: 700; line-height: 1.15; }
  #meta { font-size: 16px; opacity: .6; margin-top: 6px; }
  #history { font-size: 15px; opacity: .45; margin-top: 14px; }
  body.ecran #artist { font-size: 4vw; } body.ecran #title { font-size: 7vw; } body.ecran #meta { font-size: 2.4vw; }
  body.ecran #history { font-size: 2vw; }
  .vide { opacity: 0 !important; }
  #pl { display: none; position: fixed; right: 3vw; bottom: 3vw; text-align: center; font-size: 1.6vw; opacity: .85; }
  #pl svg { width: 12vw; height: 12vw; display: block; margin-bottom: .6vw; border-radius: .6vw; }
  body.ecran #pl.on { display: block; }
</style></head>
<body><div id="card" class="vide"><div id="artist"></div><div id="title"></div><div id="meta"></div><div id="history"></div></div>
<div id="pl"><div id="qr"></div>la playlist de ce soir</div>
<script>
  const q = new URLSearchParams(location.search);
  if (q.has('ecran')) document.body.classList.add('ecran');
  const histo = q.has('historique') || q.has('ecran');
  let last = '';
  let lastQr = '';
  async function tick() {
    try {
      const s = await (await fetch('now.json', { cache: 'no-store' })).json();
      const key = s.artist + '|' + s.title;
      const card = document.getElementById('card');
      if (key !== last) {
        card.classList.add('vide');
        await new Promise(r => setTimeout(r, last ? 600 : 0));
        last = key;
        document.getElementById('artist').textContent = s.artist;
        document.getElementById('title').textContent = s.title;
        if (s.title) card.classList.remove('vide');
      }
      document.getElementById('meta').textContent = s.title ? [s.bpm ? s.bpm + ' bpm' : '', s.key].filter(Boolean).join(' · ') : '';
      document.getElementById('history').textContent = histo && s.history.length ? 'avant : ' + s.history.slice(0, 3).join(' · ') : '';
      // QR code de la playlist (SVG fabriqué par Platine, jamais du texte venu d'ailleurs).
      const pl = document.getElementById('pl');
      if (s.playlist_qr !== lastQr) { document.getElementById('qr').innerHTML = s.playlist_qr; lastQr = s.playlist_qr; }
      pl.classList.toggle('on', !!s.playlist_qr);
    } catch (e) { /* Platine fermé : on réessaie */ }
  }
  tick(); setInterval(tick, 1000);
</script></body></html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn artiste_et_titre() {
        assert_eq!(split_artist("Daft Punk - One More Time"), (Some("Daft Punk"), "One More Time"));
        assert_eq!(split_artist("Strobe"), (None, "Strobe"));
        assert_eq!(split_artist(" - Titre"), (None, "- Titre"));
    }

    #[test]
    fn page_et_etat() {
        let srv = Server::start(false, 18_090).unwrap();
        srv.set(&State { name: "Daft Punk - One More Time".into(), bpm: 122.04, key: Some("8A".into()), history: vec!["Avant".into()], playlist: "https://open.spotify.com/playlist/abc".into() });
        let get = |path: &str| {
            let mut s = TcpStream::connect(srv.addr).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let j = get("/now.json");
        assert!(j.starts_with("HTTP/1.1 200"));
        let body: Value = serde_json::from_str(j.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body["artist"], "Daft Punk");
        assert_eq!(body["title"], "One More Time");
        assert_eq!(body["bpm"], 122.0);
        assert_eq!(body["history"][0], "Avant");
        assert!(body["playlist_qr"].as_str().unwrap().starts_with("<svg"));
        assert!(get("/?ecran").contains("en ce moment"));
        assert!(get("/secret").starts_with("HTTP/1.1 404"));
        assert!(srv.url().starts_with("http://127.0.0.1:"));
    }
}
