//! Platine — DJ live coding en Rust.

mod achats;
mod alertes;
mod alloc;
mod analysis;
mod bench;
mod bilan;
mod catalogue;
mod clavier;
mod demandes;
mod dsp;
mod edit;
mod endurance;
mod engine;
mod gui;
mod key;
mod lang;
mod library;
mod link;
mod live;
mod media;
mod mixcode;
mod midi;
mod montee;
mod now;
mod pattern;
mod pads;
mod plan;
mod profil;
mod publier;
mod raccourcis;
mod pilot;
mod player;
mod session;
mod spotify;
mod steps;
mod remix;
mod stems;
mod structure;
mod samples;
mod timeline;
mod tui;
mod style;
mod varie;
mod vj;
mod voice;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::{Cmd, Engine, Shared};
use samples::SampleBank;

/// L'allocateur compte les appels de chaque fil : le fil audio ne doit pas en faire (voir `alloc`).
#[global_allocator]
static ALLOCATEUR: alloc::Compteur = alloc::Compteur;

/// Tests : ceux qui chargent le CPU prennent ce verrou en lecture, le test en temps réel de
/// l'horloge MIDI en écriture. Sans ça, il mesure les à-coups des autres tests, pas les siens.
#[cfg(test)]
static TEST_CPU: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
fn heavy_test() -> std::sync::RwLockReadGuard<'static, ()> {
    TEST_CPU.read().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
fn realtime_test() -> std::sync::RwLockWriteGuard<'static, ()> {
    TEST_CPU.write().unwrap_or_else(|e| e.into_inner())
}

/// Leçons du tutoriel (`platine tuto`).
const LESSONS: [(&str, &str); 8] = [
    ("01-premier-son.dj", include_str!("../tuto/01-premier-son.dj")),
    ("02-batterie.dj", include_str!("../tuto/02-batterie.dj")),
    ("03-rythmes.dj", include_str!("../tuto/03-rythmes.dj")),
    ("04-basse.dj", include_str!("../tuto/04-basse.dj")),
    ("05-accords.dj", include_str!("../tuto/05-accords.dj")),
    ("06-sons-et-effets.dj", include_str!("../tuto/06-sons-et-effets.dj")),
    ("07-samples.dj", include_str!("../tuto/07-samples.dj")),
    ("08-en-live.dj", include_str!("../tuto/08-en-live.dj")),
];

/// Dépose les samples de démo dans `dir/samples/` (sans écraser ceux qui existent).
fn cmd_tuto(args: &[String]) -> Result<(), String> {
    let dir = args.first().filter(|a| !a.starts_with('-')).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("platine-tuto"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    // Les leçons déjà présentes ne sont pas écrasées : tes essais sont gardés.
    for (name, src) in LESSONS {
        let p = dir.join(name);
        if !p.exists() {
            std::fs::write(&p, src).map_err(|e| format!("{} : {e}", p.display()))?;
        }
    }
    catalogue::demo_samples(&dir)?;
    let first = dir.join(LESSONS[0].0);
    println!("Tutoriel : {} (8 leçons)", dir.display());
    println!("Ouvre {} dans ton éditeur ; dans Platine, tape « suivant » pour passer à la leçon d'après.\n", first.display());
    if args.iter().any(|a| a == "--no-play") {
        return Ok(());
    }
    cmd_live(&[first.to_string_lossy().into_owned()].into_iter().chain(args.iter().skip_while(|a| !a.starts_with('-')).cloned()).collect::<Vec<_>>())
}

/// `platine spotify …` : connexion, playlists, import, export.
fn cmd_spotify(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("login") => {
            let id = args.get(1).ok_or(
                "usage : platine spotify login <client-id>\n  1. crée une appli sur https://developer.spotify.com/dashboard (API : Web API)\n  2. ajoute l'adresse de retour http://127.0.0.1:8888/callback\n  3. copie son « Client ID »",
            )?;
            let who = spotify::login(id)?;
            println!("✓ connecté à Spotify : {who}\n  `platine spotify` liste tes playlists ; en live : `spotify import N`, `spotify import likes`, `spotify live`");
            Ok(())
        }
        Some("logout") => {
            spotify::logout()?;
            println!("✓ connexion oubliée (retire aussi l'accès dans ton compte Spotify → Gérer les applis)");
            Ok(())
        }
        None | Some("playlists" | "list") => {
            let mut s = spotify::Session::open()?;
            let pls = s.playlists()?;
            if pls.is_empty() {
                println!("aucune playlist");
            }
            for (i, p) in pls.iter().enumerate() {
                println!("{:>3}. {}  ({} morceaux)", i + 1, p.name, p.count);
            }
            Ok(())
        }
        Some("import") => {
            let which: Vec<&str> = args[1..].iter().map(String::as_str).take_while(|a| !a.starts_with("--")).collect();
            if which.is_empty() {
                return Err("usage : platine spotify import <n° | nom> [--music <dossier>]".into());
            }
            let root = match opt(args, &["--music"]) {
                Some(m) => PathBuf::from(m),
                None => library::default_root().ok_or("dossier de musique inconnu : --music <dossier>")?,
            };
            let lib = library::scan(&root);
            let mut s = spotify::Session::open()?;
            let r = spotify::import(&mut s, &which.join(" "), &lib, &library::Crate::dir())?;
            print_import(&r);
            Ok(())
        }
        Some("sync") => {
            let root = match opt(args, &["--music"]) {
                Some(m) => PathBuf::from(m),
                None => library::default_root().ok_or("dossier de musique inconnu : --music <dossier>")?,
            };
            let lib = library::scan(&root);
            let mut s = spotify::Session::open()?;
            for l in spotify::sync(&mut s, &lib, &library::Crate::dir())? {
                println!("{l}");
            }
            Ok(())
        }
        Some("export") => {
            let file = match args.get(1) {
                Some(f) => PathBuf::from(f),
                None => {
                    let dir = session::Tracklist::dir();
                    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map_err(|_| "aucun historique de soirée".to_string())?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "txt")).collect();
                    files.sort();
                    files.pop().ok_or("aucun historique de soirée")?
                }
            };
            let tl = session::Tracklist::load(&file).ok_or_else(|| format!("historique illisible : {}", file.display()))?;
            if tl.played.is_empty() {
                return Err(format!("historique vide : {}", file.display()));
            }
            let played: Vec<(String, String)> = tl.played.iter().map(|p| spotify::name_and_folder(&p.path, &p.name)).collect();
            let title = format!("Platine — {}", file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            println!("{} morceau(x) de {} : recherche sur Spotify…", played.len(), file.display());
            let mut s = spotify::Session::open()?;
            let r = spotify::export(&mut s, &played, &title)?;
            println!("✓ playlist « {title} » : {} morceau(x) — {}", r.added, r.url);
            for m in &r.missing {
                println!("  ✗ pas trouvé : {m}");
            }
            Ok(())
        }
        Some(o) => Err(format!("spotify : commande inconnue '{o}' (login, playlists, import, sync, export, logout)")),
    }
}

fn print_import(r: &spotify::Imported) {
    for l in r.report() {
        println!("{l}");
    }
}

/// `platine analyse dossier` : tempo, gain… de tous les morceaux, sur plusieurs cœurs.
fn cmd_stems(args: &[String]) -> Result<(), String> {
    let usage = "usage : platine stems <fichier> [--wav <dossier>]";
    let (mut file, mut wav, mut it) = (None, None, args.iter());
    while let Some(a) = it.next() {
        match a.as_str() {
            "--wav" => wav = Some(PathBuf::from(it.next().ok_or("--wav : il manque le dossier")?)),
            _ if file.is_none() => file = Some(a),
            _ => return Err(usage.into()),
        }
    }
    stems::separate_file(Path::new(file.ok_or(usage)?), wav.as_deref())
}

/// `platine transcris morceau.flac [--mesure 33] [--mesures 4] [--dossier sets]` : la batterie et la
/// basse d'une phrase (par défaut le début du premier drop) écrites en set .dj.
fn cmd_edit(args: &[String]) -> Result<(), String> {
    let usage = "usage : platine edit <fichier> [long|court|intro x2|break 0|3 16|1-16 17-96…] [--dossier <dossier>]  (sans rien : ses sections)";
    let (mut file, mut words, mut dir, mut it) = (None, Vec::new(), None, args.iter());
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dossier" | "--out" => dir = Some(PathBuf::from(it.next().ok_or(usage)?)),
            _ if file.is_none() => file = Some(PathBuf::from(a)),
            _ => words.push(a.as_str()),
        }
    }
    let file = file.ok_or(usage)?;
    let file = std::fs::canonicalize(&file).map_err(|_| format!("fichier introuvable : {}", file.display()))?;
    let (audio, meta, _) = media::open(&file)?;
    let parts = structure::analyse(&media::wave(&audio), &meta, audio.secs());
    let secs = edit::sections(&parts);
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if words.is_empty() {
        println!("« {name} » — {:.1} bpm, {} mesures :", meta.bpm, parts.bars);
        for l in edit::listing(&secs) {
            println!("  {l}");
        }
        println!("\n{usage}");
        return Ok(());
    }
    let plan = edit::plan(&words, &parts)?;
    let what: String = remix::file_safe(&plan.what.replace('×', "x")).chars().take(40).collect();
    let dir = dir.or_else(|| library::default_root().map(|r| r.join("Edits Platine"))).unwrap_or_else(|| PathBuf::from("."));
    let out = dir.join(format!("{} (edit {what}).flac", remix::file_safe(&name)));
    let len = edit::write(&audio, &meta, &plan, parts.bars, &out)?;
    println!("{} : {} mesures au lieu de {} ({:.0} s au lieu de {:.0} s)", plan.what, plan.bars(), parts.bars, len, audio.secs());
    println!("→ {}", out.display());
    Ok(())
}

fn cmd_script(args: &[String]) -> Result<(), String> {
    let usage = "usage : platine script <fichier.mix> [-o sortie.wav] [--sr 48000]";
    let (mut file, mut out, mut sr, mut it) = (None, None, 48_000u32, args.iter());
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--out" => out = Some(PathBuf::from(it.next().ok_or(usage)?)),
            "--sr" => sr = it.next().and_then(|x| x.parse().ok()).filter(|x| (8000..=192_000).contains(x)).ok_or(usage)?,
            _ if file.is_none() => file = Some(PathBuf::from(a)),
            _ => return Err(usage.into()),
        }
    }
    let file = file.ok_or(usage)?;
    let src = std::fs::read_to_string(&file).map_err(|e| format!("{} : {e}", file.display()))?;
    let out = out.unwrap_or_else(|| file.with_extension("rendu.wav"));
    eprintln!("rendu de {} ({sr} Hz, WAV 24 bits)…", file.display());
    let r = mixcode::render(&src, &out, sr, |p| eprint!("\r  {:3.0} %", p * 100.0))?;
    eprintln!("\r  100 %");
    for m in &r.missing {
        eprintln!("  ⚠ {m}");
    }
    println!("{} geste(s), {:.0} s, crête {:.1} dB", r.steps, r.secs, r.peak_db);
    println!("→ {}", out.display());
    Ok(())
}

fn cmd_transcribe(args: &[String]) -> Result<(), String> {
    let usage = "usage : platine transcris <fichier> [--mesure N] [--mesures 4] [--dossier <dossier>]";
    let (mut file, mut bar, mut bars, mut dir, mut it) = (None, None, 4u32, None, args.iter());
    while let Some(a) = it.next() {
        let mut val = || it.next().ok_or(usage);
        match a.as_str() {
            "--mesure" | "--bar" => bar = Some(val()?.parse::<u32>().map_err(|_| usage)?.max(1)),
            "--mesures" | "--bars" => bars = val()?.parse::<u32>().map_err(|_| usage)?.clamp(1, 16),
            "--dossier" | "--out" => dir = Some(PathBuf::from(val()?)),
            _ if file.is_none() => file = Some(PathBuf::from(a)),
            _ => return Err(usage.into()),
        }
    }
    let file = file.ok_or(usage)?;
    let file = std::fs::canonicalize(&file).map_err(|_| format!("fichier introuvable : {}", file.display()))?;
    let (audio, meta, _) = media::open(&file)?;
    if !stems::cached(&file) {
        eprintln!("stems pas encore calculés : séparation d'abord");
        stems::separate_file(&file, None)?;
    }
    let st = stems::load(&file, audio.frames()).ok_or("stems illisibles")?;
    // Sans --mesure : le premier drop (sinon le premier quart du morceau), sur une phrase.
    let start = match bar {
        Some(b) => (b - 1) as f64 * 4.0,
        None => {
            let parts = structure::analyse(&media::wave(&audio), &meta, audio.secs());
            let drop = parts.sections.iter().find(|s| s.part == structure::Part::Drop).map(|s| s.bar);
            let b = drop.unwrap_or((meta.beat_at(audio.secs() * 0.25) / 4.0).max(0.0) as u32);
            (b / bars * bars) as f64 * 4.0
        }
    };
    let t = remix::transcribe(&meta, &audio, &st, start, bars, meta.tonality());
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let first_bar = (start / 4.0).round() as i64 + 1;
    let src = remix::to_dj(&t, &remix::DjInfo { name: &name, deck: 'A', first_bar, bpm: meta.bpm, rot: 0 });
    let dir = dir.unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let out = dir.join(format!("{} (transcrit).dj", remix::file_safe(&name)));
    std::fs::write(&out, &src).map_err(|e| format!("{} : {e}", out.display()))?;
    println!("{src}");
    println!("→ {} (mesures {first_bar} à {})", out.display(), first_bar + bars as i64 - 1);
    Ok(())
}

fn cmd_analyse(args: &[String]) -> Result<(), String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = args.iter().find(|a| !a.starts_with("--")).ok_or("usage : platine analyse <dossier> [--force]")?;
    let force = args.iter().any(|a| a == "--force");
    let root = std::fs::canonicalize(dir).map_err(|_| format!("dossier introuvable : {dir}"))?;
    let shown = root.display().to_string().trim_start_matches(r"\\?\").to_string();
    let all = library::scan(&root);
    let todo: Vec<PathBuf> = all.iter().filter(|e| force || !e.meta.as_ref().is_some_and(media::Meta::is_complete)).map(|e| e.path.clone()).collect();
    println!("{} morceau(x) dans {shown}, {} à analyser", all.len(), todo.len());
    if todo.is_empty() {
        return Ok(());
    }
    let t0 = std::time::Instant::now();
    // Chaque cœur décode un morceau entier en mémoire : 4 au plus.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
    let (next, errors) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(p) = todo.get(i) else { break };
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    match media::prepare(p, force) {
                        Ok((m, _)) => println!(
                            "  [{:>4}/{}] {:6.2} bpm {:>3} {:+5.1} dB  énergie {:.1} · {} · {}  {name}",
                            i + 1,
                            todo.len(),
                            m.bpm,
                            m.key.as_deref().unwrap_or(""),
                            m.gain_db.unwrap_or(0.0),
                            m.energy.unwrap_or(0.0),
                            m.mood.as_deref().unwrap_or("?"),
                            m.style.as_deref().unwrap_or("?")
                        ),
                        Err(e) => {
                            errors.fetch_add(1, Ordering::Relaxed);
                            println!("  [{:>4}/{}] ✗ {name} : {e}", i + 1, todo.len());
                        }
                    }
                }
            });
        }
    });
    let e = errors.load(Ordering::Relaxed);
    println!(
        "Terminé en {:.0} s : {} analysé(s){}. La bibliothèque de Platine les affiche avec leur tempo.",
        t0.elapsed().as_secs_f32(),
        todo.len() - e,
        if e > 0 { format!(", {e} illisible(s) ou sans tempo (samples ?)") } else { String::new() }
    );
    Ok(())
}

const USAGE: &str = "\
Platine — DJ live coding

  platine tuto [dossier]                tutoriel en 8 leçons (crée les fichiers et lance la 1re)
  platine new <set.dj> [--style S]      crée un set tout fait dans le style S (voir `platine styles` ; par défaut : demarrage)
  platine styles                        liste les styles de sets tout faits, avec leur tempo et leur caractère
  platine live <set.dj> [b.dj|morceau.mp3] [options] joue le set (et un 2e fichier ou un morceau sur le deck B)
      --rec <sortie.wav>                enregistre tout ce qui sort
      --device <n>                      choisit la sortie audio (voir `devices`)
      --midi-out <port>                 envoie l'horloge MIDI (Platine maître)
      --midi-in <port>                  suit une horloge MIDI externe (Platine esclave)
      --midi-offset <ms>                décale l'horloge sortante (+ = plus tard)
      --midi-ctl <port>                 contrôleur MIDI (affectations « map » du set)
      --midi-led <port>                 sortie MIDI des LED du contrôleur (par défaut : celle de --midi-ctl)
      --music <dossier>                 dossier de musique pour la bibliothèque (gardé pour les fois suivantes)
      --cue <sortie>                    casque de pré-écoute (commande `cue`, voir `devices`)
      --input <entrée>                  entrée audio sur un deck (platine vinyle… ; pc:<sortie> = ce que joue le PC)
      --link                            Ableton Link (Rekordbox, Traktor, Serato, Ableton…)
      --map <fichier>                   affectations du contrôleur (écrites par `learn`)
      --tui                             interface dans le terminal au lieu de la fenêtre
      --plain                           console texte au lieu de l'interface
  platine render <set.dj> [-o x.wav] [--bars 16]   rendu hors-ligne en WAV
      --stems                           + une piste par fichier (dossier <nom>-pistes/)
      --scene <nom>                     seulement les pistes de cette scène
      --normalize                       crête à -1 dBFS (même gain pour toutes les pistes)
  platine check <set.dj> [--json] [--stdin]   vérifie le code sans jouer (--json : pour l'éditeur)
  platine analyse <dossier> [--force]  pré-analyse tes morceaux (tempo, tonalité, gain) : rien à attendre en soirée
  platine stems <fichier> [--wav <dossier>]  sépare un morceau en voix, batterie, basse, mélodie (gardé pour le live) ; --wav les écrit en WAV
  platine transcris <fichier> [--mesure N] [--mesures 4] [--dossier D]  batterie, basse, accords, mélodie et chant d'une phrase (le premier drop par défaut) écrits en set .dj
  platine edit <fichier> [long|court|intro x2|break 0…] [--dossier D]  edit DJ en FLAC, même grille (sans rien : ses sections)
  platine script <f.mix> [-o out.wav] [--sr 48000]  rejoue un mix écrit en code (`script on`, `rec on`) en WAV 24 bits
  platine devices                       liste les sorties et les entrées audio
  platine midi                          liste les ports MIDI (numéro ou morceau de nom)
  platine spotify login <client-id>     connecte Platine à ton compte Spotify (titres seulement, jamais le son)
  platine spotify [playlists]           tes playlists, numérotées
  platine spotify import <n|nom>        playlist → liste Platine (associée à tes fichiers, + les manquants)
  platine spotify import likes          tes titres likés → liste « Titres likés »
  platine spotify sync                  réimporte les playlists modifiées (et celles qui avaient des manquants)
  platine spotify export [historique]   tracklist de la dernière soirée → playlist privée
  platine spotify logout                oublie la connexion

  platine tags <fichier…>               les tags lus dans des fichiers (artiste, titre, album, genre, tempo, tonalité)
  platine raccourcis                    les raccourcis clavier de la fenêtre en vigueur (d'origine, ou changés par raccourcis.txt)
  platine bench [secondes]              mesure le coût du moteur audio (set dense, 64 voix, 4 decks keylock, effets) — en --release
  platine endurance [heures]            simule une soirée entière sans carte son (6 h par défaut) et vérifie que rien ne dérive — en --release

Raccourci : `platine set.dj` = `platine live set.dj`";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        None | Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("new") => cmd_new(&args[1..]),
        Some("styles") => {
            println!("Sets tout faits — `platine new monset.dj --style NOM`, ou en direct : `load b NOM`, bouton SETS d'un deck\n");
            print!("{}", catalogue::listing());
            Ok(())
        }
        Some("live") => cmd_live(&args[1..]),
        Some("render") => cmd_render(&args[1..]),
        Some("check") => cmd_check(&args[1..]),
        Some("tuto" | "tutoriel") => cmd_tuto(&args[1..]),
        Some("devices") => live::list_devices(),
        Some("bench") => bench::run(&args[1..]),
        Some("raccourcis") => raccourcis::run(),
        Some("tags") if args.len() > 1 => {
            for f in &args[1..] {
                let t = media::read_tags(Path::new(f));
                println!("{f}\n  {}", if t.is_empty() { "aucun tag lu".to_string() } else { t.describe() });
            }
            Ok(())
        }
        Some("endurance") => endurance::run(&args[1..]),
        Some("midi") => midi::list(),
        Some("analyse" | "analyze") => cmd_analyse(&args[1..]),
        Some("spotify") => cmd_spotify(&args[1..]),
        Some("stems") => cmd_stems(&args[1..]),
        Some("transcris" | "transcribe") => cmd_transcribe(&args[1..]),
        Some("edit") => cmd_edit(&args[1..]),
        Some("script") => cmd_script(&args[1..]),
        Some(p) if p.ends_with(".dj") || media::is_media(Path::new(p)) => cmd_live(&args),
        Some(o) => Err(format!("commande inconnue '{o}'\n\n{USAGE}")),
    };
    if let Err(e) = res {
        eprintln!("erreur : {e}");
        std::process::exit(1);
    }
}

fn file_arg(args: &[String]) -> Result<PathBuf, String> {
    args.first().filter(|a| !a.starts_with('-')).map(PathBuf::from).ok_or_else(|| "fichier .dj attendu".to_string())
}

fn opt(args: &[String], names: &[&str]) -> Option<String> {
    args.iter().position(|a| names.contains(&a.as_str())).and_then(|i| args.get(i + 1)).cloned()
}

fn cmd_new(args: &[String]) -> Result<(), String> {
    let path = file_arg(args)?;
    let style = opt(args, &["--style", "-s"]).unwrap_or_else(|| catalogue::STYLES[0].name.to_string());
    let Some(template) = catalogue::find(&style).map(|s| s.src) else {
        let names = catalogue::names();
        return Err(format!("style inconnu '{style}'{} — `platine styles` les liste : {}", lang::did_you_mean(&style, names.iter().copied()), names.join(", ")));
    };
    if path.exists() {
        return Err(format!("{} existe déjà", path.display()));
    }
    std::fs::write(&path, template).map_err(|e| e.to_string())?;
    let added = catalogue::demo_samples(path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    println!("Créé : {} (style {style})", path.display());
    if !added.is_empty() {
        println!("Samples de démo dans samples/ : {}", added.join(", "));
    }
    println!("Lance-le avec : platine live {}", path.display());
    Ok(())
}

fn cmd_live(args: &[String]) -> Result<(), String> {
    let path = file_arg(args)?;
    let device = match opt(args, &["--device"]) {
        Some(d) => Some(d.parse::<usize>().map_err(|_| "--device attend un numéro".to_string())?),
        None => None,
    };
    let midi_offset = match opt(args, &["--midi-offset"]) {
        Some(d) => d.parse::<f64>().map_err(|_| "--midi-offset attend des millisecondes".to_string())?,
        None => 0.0,
    };
    // Deuxième fichier .dj facultatif : chargé sur le deck B.
    let path_b = args.get(1).filter(|a| !a.starts_with('-') && (a.ends_with(".dj") || media::is_media(Path::new(a)))).map(PathBuf::from);
    live::run(
        &path,
        path_b.as_deref(),
        live::LiveOpts {
            rec: opt(args, &["--rec"]).map(PathBuf::from),
            device,
            midi_in: opt(args, &["--midi-in"]),
            midi_out: opt(args, &["--midi-out"]),
            midi_ctl: opt(args, &["--midi-ctl"]),
            midi_led: opt(args, &["--midi-led"]),
            music: opt(args, &["--music"]).map(PathBuf::from),
            cue: opt(args, &["--cue"]),
            midi_offset,
            plain: args.iter().any(|a| a == "--plain"),
            tui: args.iter().any(|a| a == "--tui"),
            input: opt(args, &["--input"]),
            link: args.iter().any(|a| a == "--link"),
            map: opt(args, &["--map"]).map(PathBuf::from),
        },
    )
}

fn load_set(path: &Path) -> Result<lang::Set, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{} : {e}", path.display()))?;
    let dir = path.parent().unwrap_or(Path::new(".")).join("samples");
    let (bank, warns) = SampleBank::load(&dir);
    for w in warns {
        eprintln!("  ! sample ignoré : {w}");
    }
    let set = lang::parse(&src, Arc::new(bank)).map_err(|e| e.to_string())?;
    for w in &set.warnings {
        eprintln!("  ⚠ {w}");
    }
    Ok(set)
}

fn cmd_check(args: &[String]) -> Result<(), String> {
    let path = file_arg(args)?;
    if !args.iter().any(|a| a == "--json") {
        let set = load_set(&path)?;
        let names: Vec<&str> = set.tracks.iter().map(|t| t.name.as_str()).collect();
        println!("✓ OK — {} bpm, {} piste(s) : {}", set.bpm, names.len(), names.join(" "));
        return Ok(());
    }
    // Mode éditeur : le texte peut venir de l'entrée standard (fichier pas encore sauvegardé) ;
    // les samples sont cherchés à côté du chemin donné. Réponse en JSON, toujours sur stdout.
    let src = if args.iter().any(|a| a == "--stdin") {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map_err(|e| e.to_string())?;
        s
    } else {
        std::fs::read_to_string(&path).map_err(|e| format!("{} : {e}", path.display()))?
    };
    let (bank, _) = SampleBank::load(&path.parent().unwrap_or(Path::new(".")).join("samples"));
    let samples: Vec<String> = {
        let mut v: Vec<String> = bank.names.keys().cloned().collect();
        v.sort();
        v
    };
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut tracks = Vec::new();
    match lang::parse(&src, Arc::new(bank)) {
        Ok(set) => {
            for w in &set.warnings {
                let (line, msg) = split_line(w);
                warnings.push(format!("{{\"line\":{line},\"msg\":{}}}", json_str(msg)));
            }
            tracks = set.tracks.iter().map(|t| json_str(&t.name)).collect();
        }
        Err(e) => {
            let col = e.msg.split("colonne ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse::<usize>().ok());
            let col = col.map_or("null".to_string(), |c| c.to_string());
            errors.push(format!("{{\"line\":{},\"col\":{col},\"msg\":{}}}", e.line, json_str(&e.msg)));
        }
    }
    let samples: Vec<String> = samples.iter().map(|s| json_str(s)).collect();
    println!(
        "{{\"errors\":[{}],\"warnings\":[{}],\"tracks\":[{}],\"samples\":[{}]}}",
        errors.join(","),
        warnings.join(","),
        tracks.join(","),
        samples.join(",")
    );
    Ok(())
}

/// « ligne 4 : msg » → (4, « msg »).
fn split_line(w: &str) -> (usize, &str) {
    w.strip_prefix("ligne ")
        .and_then(|r| r.split_once(" : "))
        .and_then(|(n, m)| n.parse().ok().map(|n| (n, m)))
        .unwrap_or((1, w))
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn cmd_render(args: &[String]) -> Result<(), String> {
    let path = file_arg(args)?;
    let out = opt(args, &["-o", "--out"]).map(PathBuf::from).unwrap_or_else(|| path.with_extension("wav"));
    let bars: f32 = opt(args, &["--bars"]).map(|b| b.parse().map_err(|_| "--bars attend un nombre")).transpose()?.unwrap_or(16.0);
    let normalize = args.iter().any(|a| a == "--normalize");
    let stems = args.iter().any(|a| a == "--stems");
    let scene = opt(args, &["--scene"]);
    let mut set = load_set(&path)?;
    if let Some(sc) = &scene {
        keep_scene(&mut set, sc)?;
    }
    let sr = 48000u32;
    let bpm = set.bpm;
    let names: Vec<String> = set.tracks.iter().map(|t| t.name.clone()).collect();
    let src = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let bank = set.bank.clone();

    let mix = render_set(set, bars, sr);
    // Pistes séparées : même set, les autres pistes au fader 0. Le sidechain (duck)
    // reste actif, comme dans le mix ; chaque piste garde sa part de delay et de reverb.
    let mut stem_bufs = Vec::new();
    if stems {
        for (i, _) in names.iter().enumerate() {
            let mut set = lang::parse(&src, bank.clone()).map_err(|e| e.to_string())?;
            if let Some(sc) = &scene {
                keep_scene(&mut set, sc)?;
            }
            for (j, t) in set.tracks.iter_mut().enumerate() {
                if j != i {
                    t.fader = 0.0;
                }
            }
            stem_bufs.push(render_set(set, bars, sr));
        }
    }
    // Normalisation : crête à -1 dBFS. Un seul gain pour le mix et les pistes : l'équilibre est gardé.
    let peak_of = |b: &[f32]| b.iter().fold(0f32, |m, x| m.max(x.abs()));
    let gain = if normalize {
        let p = stem_bufs.iter().map(|b| peak_of(b)).fold(peak_of(&mix), f32::max);
        if p > 1e-6 { 0.891 / p } else { 1.0 }
    } else {
        1.0
    };
    let secs = mix.len() as f32 / 2.0 / sr as f32;
    let stats = write_wav(&out, &mix, sr, gain)?;
    let which = scene.as_ref().map(|s| format!(" · scène {s}")).unwrap_or_default();
    println!("✓ {} — {bars} mesures à {bpm} bpm ({secs:.1} s){which} · {stats}", out.display());
    if normalize {
        println!("  normalisé : {:+.1} dB", 20.0 * gain.log10());
    }
    if stems {
        let stem_name = out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "rendu".into());
        let dir = out.with_file_name(format!("{stem_name}-pistes"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{} : {e}", dir.display()))?;
        for (i, (name, buf)) in names.iter().zip(&stem_bufs).enumerate() {
            let f = dir.join(format!("{:02}-{name}.wav", i + 1));
            let stats = write_wav(&f, buf, sr, gain)?;
            println!("  · {} — {stats}", f.display());
        }
    }
    Ok(())
}

/// `render --scene NOM` : ne garde que les pistes de cette scène, comme `scene NOM` en live.
fn keep_scene(set: &mut lang::Set, name: &str) -> Result<(), String> {
    let Some((_, keep)) = set.scenes.iter().find(|(n, _)| n == name).cloned() else {
        let names: Vec<&str> = set.scenes.iter().map(|(n, _)| n.as_str()).collect();
        return Err(if names.is_empty() { format!("ce set n'a pas de scène (« {name} » demandée)") } else { format!("scène inconnue '{name}'{} — scènes du set : {}", lang::did_you_mean(name, names.iter().copied()), names.join(", ")) });
    };
    for t in &mut set.tracks {
        if !keep.contains(&t.name) {
            t.muted = true;
        }
    }
    Ok(())
}

/// Joue le set hors-ligne : `bars` mesures puis 2 s pour laisser s'éteindre reverb et delay.
fn render_set(set: lang::Set, bars: f32, sr: u32) -> Vec<f32> {
    let bpm = set.bpm;
    let mut engine = Engine::new(sr as f32, Arc::new(Shared::new()), None, None);
    engine.handle(Cmd::Load { deck: 0, set: Box::new(set) });
    let play_frames = (bars as f64 * 240.0 / bpm as f64 * sr as f64) as usize;
    let total = play_frames + sr as usize * 2;
    let mut out = vec![0f32; total * 2];
    let mut done = 0;
    while done < total {
        if done >= play_frames && done < play_frames + 512 {
            engine.handle(Cmd::Play(false));
        }
        let frames = 512.min(total - done);
        engine.process(&mut out[done * 2..(done + frames) * 2]);
        done += frames;
    }
    out
}

/// Écrit un WAV 16 bits stéréo et renvoie un résumé (crête, RMS, saturations).
fn write_wav(path: &Path, buf: &[f32], sr: u32, gain: f32) -> Result<String, String> {
    let spec = hound::WavSpec { channels: 2, sample_rate: sr, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{} : {e}", path.display()))?;
    let (mut peak, mut sum2, mut clipped) = (0f32, 0f64, 0usize);
    for &x in buf {
        let x = x * gain;
        peak = peak.max(x.abs());
        sum2 += (x * x) as f64;
        if x.abs() >= 0.999 {
            clipped += 1;
        }
        w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())?;
    let rms = (sum2 / buf.len().max(1) as f64).sqrt() as f32;
    Ok(format!(
        "crête {:.1} dBFS · RMS {:.1} dBFS{}",
        20.0 * peak.max(1e-9).log10(),
        20.0 * rms.max(1e-9).log10(),
        if clipped > 0 { format!(" · {clipped} échantillons saturés") } else { String::new() }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendu_d_une_scene() {
        let _cpu = heavy_test();
        let src = "bpm 120\nkick \"bd*4\"\nhats \"hh*8\" gain 0.3\nbass sine \"c2*2\"\nscene intro hats\nscene drop kick hats bass\n";
        let parse = || lang::parse(src, Arc::new(SampleBank::default())).unwrap();
        let mut set = parse();
        keep_scene(&mut set, "intro").unwrap();
        assert_eq!(set.tracks.iter().map(|t| t.muted).collect::<Vec<_>>(), [true, false, true]);
        let err = keep_scene(&mut parse(), "dorp").unwrap_err();
        assert!(err.contains("drop") && err.contains("intro"), "{err}");
        // La scène sonne, et moins fort que le set entier.
        let rms = |b: &[f32]| (b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / b.len() as f64).sqrt();
        let (all, intro) = (rms(&render_set(parse(), 2.0, 48000)), rms(&render_set(set, 2.0, 48000)));
        assert!(intro > 1e-4 && intro < all * 0.5, "intro {intro}, tout {all}");
    }

    #[test]
    fn sets_d_exemple_sans_erreur_ni_remarque() {
        let (bank, _) = SampleBank::load(Path::new("sets/samples"));
        let bank = Arc::new(bank);
        for (name, src) in catalogue::STYLES.iter().map(|s| (s.name, s.src)) {
            let set = lang::parse(src, bank.clone()).unwrap_or_else(|e| panic!("{name} : {e:?}"));
            assert!(set.warnings.is_empty(), "{name} : {:?}", set.warnings);
            assert!(set.tracks.len() >= 3, "{name} : trop peu de pistes");
            // Hors set de départ, chaque style se joue en scènes.
            assert!(name == "demarrage" || set.scenes.len() >= 3, "{name} : scènes attendues");
            // Chaque scène ne nomme que des pistes du set, et chaque piste sert dans une scène au moins.
            for (scene, tracks) in &set.scenes {
                assert!(!tracks.is_empty(), "{name} : scène {scene} vide");
                for t in tracks {
                    assert!(set.tracks.iter().any(|x| &x.name == t), "{name} : la scène {scene} nomme « {t} », qui n'existe pas");
                }
            }
            if name != "demarrage" {
                for t in &set.tracks {
                    assert!(set.scenes.iter().any(|(_, ts)| ts.contains(&t.name)), "{name} : la piste {} n'est dans aucune scène", t.name);
                }
            }
            // La liste `platine styles` montre la première ligne : le style, le tempo, le caractère.
            assert!(catalogue::blurb(src).chars().count() >= 20 && !catalogue::blurb(src).starts_with("bpm"), "{name} : première ligne de présentation attendue");
            assert!(set.master <= 0.9 + 1e-6, "{name} : master à 0.9 au plus");
        }
    }
}
