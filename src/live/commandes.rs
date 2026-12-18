//! Les commandes : aide, analyse d'une ligne, exécution.

use super::*;

/// Range des téléchargements dans le dossier de musique, les analyse (tempo, tonalité) sans
/// tenir la console, puis les fait entrer dans la bibliothèque. `manual` : dire aussi les refus.
pub(crate) fn import_paths(me: &Weak<Mutex<Control>>, paths: Vec<PathBuf>, manual: bool) {
    let Some(root) = me.upgrade().and_then(|c| c.lock().unwrap().music_root.clone()) else { return };
    let shown = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    for p in paths {
        let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        match crate::achats::import(&p, &root) {
            Ok(files) if files.is_empty() => {
                if manual {
                    say(format!("  · {name} : rien de nouveau (déjà rangé, pas un morceau, ou moins de 1,5 Mo)"));
                }
            }
            Ok(files) => {
                let dir = files[0].parent().map(shown).unwrap_or_default();
                say(format!("  ⬇ « {name} » : {} morceau(x) rangé(s) dans {dir} — analyse du tempo et de la tonalité…", files.len()));
                for f in &files {
                    if let Err(e) = media::prepare(f, false) {
                        say(format!("  ✗ {} : {e}", shown(f)));
                    }
                }
                let Some(c) = me.upgrade() else { return };
                c.lock().unwrap().imported_add(&root, &files, &name);
                say(format!("  ✓ « {name} » : prêt à mixer ({} morceau(x))", files.len()));
            }
            Err(e) => say(format!("  ✗ {name} : {e}")),
        }
    }
}

pub const HELP: &str = "\
Commandes (le fichier reste la source de vérité : ce sont des « boutons » de live)
  bpm 130 | bpm 130 8      tempo immédiat | rampe sur 8 mesures
  filter -0.5 (f)          filtre DJ du master : <0 passe-bas, >0 passe-haut, 0 neutre
  tap                      tap tempo (4 frappes en rythme : tempo + calage des temps)
  nudge 10 | nudge -10     pousse / retient la lecture de N ms (sans changer le tempo)
  kill low|mid|high        coupe / rétablit une bande de l'isolateur du master
  eq low 0.5 | eq reset    gain d'une bande du master (0 … 1.5) | tout au neutre
  mute kick hats b.kick    unmute kick | unmute all   (b. c. d. = pistes des decks B, C, D)
  fader bass 0.6           volume de live d'une piste (0..1)
  load b suite.dj          charge un set, un morceau (mp3, flac, wav…) ou « input » sur un deck | eject b
  sets | load b jungle     les sets tout faits, par famille | en pose un sur un deck (fichier créé à côté des tiens, jamais écrasé)
  xf 0.5 | xf b 16         crossfader : position 0 (A) … 1 (B) | fondu vers B en 16 mesures
  scene drop | scene all   lance une scène du set à la prochaine mesure | toutes les pistes
  cue b | cue kick | cue off  pré-écoute au casque (avec --cue <sortie>)
  cuemix 0.3 | cuemix split dosage casque : 0 = pré-écoute seule, 1 = master | split : pré-écoute à gauche, master à droite
  cuevol 0.8               volume du casque (0 … 1.5)
  sortie | sortie 2 | sortie défaut   sorties audio | change la sortie principale en direct (numéro ou nom, retenue)
  casque 3 | casque off    sortie du casque en direct (retenue pour la prochaine fois)
Console (D = deck a, b, c ou d)
  vol D 0.8                volume de la tranche
  eq D low 0 | eq D reset  EQ de la tranche | kill D low : coupe / rétablit
  filter D -0.4            filtre de la tranche
  assign D a|b|thru        côté du crossfader (par défaut : A → a, B → b, C et D hors crossfader)
Morceaux
  play D | pause D         lecture / pause (synchronisé : part sur le bon temps du maître)
  cp D                     bouton CUE : à l'arrêt pose le point de cue, en lecture y revient
  hot D 1 | hot D 1 del    hot cue : le pose s'il est libre, sinon y saute | l'efface
  loop D 4 | loop D off    boucle de 4 temps | sortie de boucle (loop D : taille réglée, 4 au départ)
  loop D /2 | loop D x2    boucle active divisée / doublée (sans boucle : règle la taille)
  loop D move 4            décale la boucle de 4 temps (-4 : en arrière)
  jump D 16 | jump D -16   saut de 16 temps en avant / en arrière (jump D | jump D - : taille réglée)
  jump D drop|break|outro  saute à la prochaine section, à la même place dans la mesure (reste en phase)
  struct D                 structure du morceau : intro, breaks, drops, outro (mesures)
  cues D | cues D auto|clear cues : les tiens (★) et les automatiques (un par section, sur les emplacements libres)
  autocue on|off           poser les cues automatiques au chargement (actif au départ)
  loopsize 8 | jumpsize 32 tailles par défaut de la boucle et du saut (Alt+L, Alt+↑/↓)
  echo D [on|off|0.5]      écho calé sur le tempo, après le fader (la traîne continue quand on coupe)
  echo D time 3/4          retard de l'écho en temps (1/4, 1/2, 3/4, 1…)
  echo D out               echo out : écho à fond, le morceau s'arrête sur le temps suivant
  brake D [2]              freinage vinyle sur 2 temps (le morceau s'arrête)
  fx D gate 1/8 | fx D off effet rythmique calé sur le tempo : gate (coupe le son en rythme) ou flanger 8 (balayage sur 8 temps)
  fx D 0.6                 dosage de l'effet (Alt+F : gate → flanger → rien)
  spinback D [1]           le disque lancé en arrière jusqu'à l'arrêt (Alt+W)
  effet echo|reverb|phaser|flanger|filtre [on|off|0.5] [3/4]  rack d'effets du master, calés sur le tempo (Ctrl+1…5) | effet : état | effet off
  effet echo time 1/2      retard de l'écho, période du phaser, du flanger ou du filtre (en temps)
  pad 1 | pads | padvol 0.8  déclenche un pad (Ctrl+F1…F8) | liste | volume
  pad 3 jingle.wav         met un son sur le pad 3 (airhorn, sirene : sons fournis) | pad 3 off
  sample 5 [4]             sampler : enregistre les 4 prochaines mesures du master dans le pad 5, rejouées en boucle calée (Ctrl+Maj+F5)
  pad 3 loop 4 boucle.wav  met une boucle de 4 mesures sur le pad 3, jouée calée sur le tempo
  mix a b [16] | mix b     transition de A vers B sur 16 mesures : B part calé, crossfader en fondu, basses échangées à mi-chemin, A s'arrête
  mix cancel | mixbars 8   arrête la transition | longueur par défaut
  tr KIND [D] [D] [N]      transition en un geste (N mesures) : fondu basses filtre echo boucle roll drop hachage jet reverb pont frein spinback coupure
  tr stems [D] [N]         passage couche par couche : batterie, puis basse, mélodie et voix du suivant (stems des deux decks)
  tr auto [D]              Platine choisit selon les deux morceaux (tempo, tonalités, énergie, intro / outro) et dit pourquoi
  automix [on|off|liste]   enchaîne seul (la file d'attente, sinon les suggestions, ou une liste) pendant que tu fais une pause
  file | file add [D|N]    file d'attente de la soirée | ajoute le morceau du deck D (ou le n° N de find / suggest)
  file ordre | suivant [D] ordonne (tempo, tonalité, énergie qui monte) | charge le suivant
  file auto on|off         le deck d'en face reçoit le suivant dès qu'il est libre | file del N | move N M | clear
  pilote [on|off|?]        PILOTE AUTOMATIQUE : Platine choisit, charge, cale et enchaîne seule (style doux|equilibre|energique, fx 0..3)
  pilote maintenant|prolonger|autre   enchaîner tout de suite | 8 mesures de plus | un autre morceau
  pilote essai             la transition qu'il a prévue, jouée d'avance dans le casque (la salle n'entend rien) | essai stop
  pilote interdit|autorise echo frein…   transitions que le pilote ne fait jamais (remplacées par fondu, basses…) | pilote seulement fondu basses | seulement off
  pilote bpm 120 130 | off  tempo des morceaux qu'il choisit (double et moitié compris) · pilote evite MOTS | prefere MOTS (artiste, titre, dossier) | off
  pilote verrou a|b|c|d|tempo|ton | off   decks où il ne charge rien, pas de glissement de tempo, pas de transposition
  pilote regles [off] | pilote simule [N]   voir / effacer les règles · les N prochains choix, sans rien charger
  plan 120 [courbe] [@L]   plan de soirée : 120 min qui suivent la courbe (montee, plateau, vague), dans la file | plan | plan off
  ecran                    écran public (projecteur, TV) : visuels qui suivent la musique, titre, QR des demandes
  slip D [on|off]          mode slip : après une boucle ou un roll, le morceau reprend où il en serait
  roll D 1/4 | roll D off  roll : boucle courte tenue, puis retour en place (Alt+R, ou un pad : map note N roll a 1/4)
  repeat D 1/2 | repeat D off   beat repeat : les derniers temps déjà joués, répétés ; au relâchement, retour en place
  freeze D [on|off]        fige le son (nuage de grains) ; la lecture continue dessous, on retombe là où en serait le morceau
  reverse D [on|off]       reverse tenu (censor) : le morceau à l'envers, puis retour là où il en serait (Alt+V tenu, ou map note N reverse a)
  stutter D [4]            rolls de plus en plus serrés (½ → ¼ → ⅛ → 1/16) sur N temps, calés sur le prochain temps
  instant N | rappel N [M] instantané de la console (volumes, EQ, filtres, crossfader, effets) : `instant 1` garde, `rappel 1` y revient, `rappel 1 8` en 8 mesures
  rappel stop | annule     un rappel en fondu s'arrête où il en est (les curseurs y restent) | revient d'un coup à la console d'avant
  find bpm:120-128 ton:8A+ energie:4+ #peak -#vocal   recherche à critères (aussi etoiles:3+ dur:5-8 est:doublon est:douteux est:nouveau, -mot exclut)
  tag N|D mot… | tags      tags d'un morceau (n° de `find` ou deck ; `-mot` retire) ; `tags` les compte
  list smart NOM recherche…   liste intelligente : une recherche gardée, recalculée à chaque fois (`@NOM`, `list NOM`)
  biblio | doublons | douteux   état de la bibliothèque, titres en double, analyses à vérifier
  tempo N x2 | tempo N /2 | tempo N 127.5   corrige le tempo d'un morceau de la liste sans le charger (N : n° de `find`)
  macro NOM filtre a 0..0.8, echo a 0..0.5   un geste, plusieurs réglages : `macro NOM 0.7` la règle (ou `map cc N macro NOM`) ; `macro` les liste, `macro NOM off`
  quantize on|off          cues et hot cues posés sur le temps le plus proche (actif)
  sync D [on|off]          calé sur le tempo et la phase du maître (ou joue au pitch)
  pitch D 2.5              pitch en % (sync coupée)
  key D [on|off]           keylock : le tempo change sans changer la hauteur (actif par défaut)
  key D +1 | key D match   key sync : transpose de ±N demi-tons sans changer le tempo | match : s'accorde au morceau qui joue (Alt+T) | key D 0
  gain D +2 | gain D 0      gain du morceau en dB, en plus du gain automatique
  autogain on|off          gain automatique : tous les morceaux au même niveau sonore (actif)
  tracklist                morceaux passés ce soir (notés après 30 s dans la salle, fichier dans l'historique)
  bilan                    bilan de la soirée : transitions hors phase, tonalités qui se heurtent, sauts de niveau, limiteur
  coach [on|off]           note sur 10 chaque transition (calage, basses superposées, creux ou bosse de niveau, tonalités) + conseil
  demandes on|off|qr       demandes du public : page sur le réseau local (QR code), les invités proposent et votent
  demandes [load D N|ok N|del N|clear]  la liste (plus demandées d'abord) | charge la #N | jouée | retirée | tout effacer
  suggest                  ce qui se mixe le mieux après le morceau qui joue (tempo, tonalité, pas encore joué)
  list | list NOM          listes de morceaux | contenu d'une liste (numéroté pour `load b 3`)
  list add NOM [D|N]       ajoute le morceau du deck D (ou le n° N de find / suggest) | list del NOM N
  list new NOM             crée une liste vide (dans la fenêtre : glisse des morceaux dessus)
  spotify | spotify import N  tes playlists Spotify | en faire une liste Platine (connexion : `platine spotify login`)
  spotify import likes     tes titres likés → liste « Titres likés » (si Spotify refuse : refais `platine spotify login` une fois)
  spotify sync             réimporte les playlists modifiées sur Spotify, et celles qui avaient des manquants
  spotify export           la tracklist de ce soir → playlist Spotify privée
  spotify live [prive|off] playlist de la soirée remplie en direct à chaque morceau noté (publique par défaut, QR code) | `spotify live ?`
  achats                   liste d'achats : les morceaux de tes playlists Spotify absents de ta bibliothèque | `achats page` : la page Bandcamp / Beatport
  achats retire N | maj     ne plus proposer le n° N | relire la bibliothèque (et Spotify) pour sortir ce qui est arrivé
  achats import [on|off|?]  import automatique : archives Bandcamp et fichiers Beatport téléchargés → rangés dans ta musique et analysés
  achats import CHEMIN      range tout de suite un fichier ou un dossier déjà téléchargé
  stems a | stems file       sépare le morceau de A en voix, batterie, basse, mélodie (en fond, gardé en cache) | prépare la file d'attente
  stem a acapella|instru|tout  voix seule | sans la voix | tout le morceau
  stem a voix off|on|solo|0.5  un stem coupé, rétabli, seul ou dosé (batterie, basse, melodie aussi) | `stems` : état, `stems stop`, `stems vider`
  capture a [4] [voix] [pad 5|set]  la phrase en cours de A (ou un seul stem), prise dans le fichier : boucle calée sur un pad, ou sample + piste du set .dj
  mashup [a b] | mashup ? | off la voix de A sur l'instru de B (tempo, tonalité, phrase calés) | idées dans la bibliothèque | retour
  transcris a [4]          batterie, basse, accords, mélodie et chant de la phrase en cours, en set .dj calé sur le morceau, chargé sur un deck libre
  essai [fondu] [a b] [16]  répète la transition dans le casque (rendue depuis l'état d'ici, la salle n'entend rien) | essai stop
  pontcode a b [16]        pont codé : un set .dj rejoue la batterie, la basse et les accords de A puis de B pendant que A part et que B entre (accord pivot si les tonalités se heurtent)
  montee [a] [4] | off       montée codée (caisse claire qui se resserre, riser, un temps de silence) qui finit pile sur le prochain drop de A
  varie c [0.3] [toutes 8]  le set de C varie tout seul autour de son code (coups ajoutés, enlevés, déplacés, notes qui bougent) | varie c off | varie c garde
  varie c verrou kick bass  ces pistes ne bougent plus, ni par les variations ni par le morphing | varie c verrou (la liste) | varie c libre [kick]
  morph c d [8] | morph off  le set de C se transforme pas à pas en celui de D (ou en un fichier .dj) : motifs, réglages et tempo glissent
  diag                     diagnostic audio : sortie, fréquence, tampon, charge, limiteur, synchro, incidents (retards, surcharges, pertes) depuis le lancement
  style | style apprends [dossier] | on | off  Platine relit tes scripts de soirée (.mix) et apprend tes transitions : le pilote et AUTO choisissent comme toi
  edit a [long|court|intro x2|break 0|3 16]  edit DJ du morceau (sections : `edit a`), en FLAC dans « Edits Platine », même grille, chargé sur A s'il ne joue pas
  clavier a lead [saw]     ton clavier MIDI joue la piste `lead` du set de A (créée au besoin) ; les touches libres du contrôleur aussi
  clavier rec [4] | rec off | efface  boucle de 4 mesures : ce que tu joues est quantifié et écrit dans le set à chaque tour | fin | prise effacée
  clavier gamme [Am] | accords | libre  le clavier joue juste : notes ramenées dans la gamme du morceau, ou un accord par touche | accords a : ceux du morceau de A
  rec on [fichier.wav] | rec off  enregistre ce qui sort (Musique\\Platine par défaut), chapitres .cue et .txt à côté | rec : état
  script on [f.mix] | off  le mix devient du code : chaque geste noté à la ms (démarre aussi avec `rec on`) | script : état
  script rendu [f.mix]     rejoue le script corrigé hors-ligne en WAV 24 bits (`platine script f.mix` en ligne de commande)
  publier [FICHIER] [lufs N]  mix prêt à publier : silences coupés, fondus, sonie -11 LUFS, crêtes -1 dB, FLAC (+ MP3 si ffmpeg)
  publier auto on|off      publie seul à chaque `rec off` (activé par défaut)
  analyse [tout|stop]      estime énergie, ambiance et style des morceaux de la bibliothèque (en fond ; `find hypnotique`)
  now on | now lan | now off  page « en ce moment » pour OBS ou un écran (lan : visible du réseau local), et en-cours.txt
  restore | restore no      après un plantage : reprend morceaux (à leur place, en pause), console et effets | oublie
  seek D 1:30              va à 1 min 30
  grid D bpm 127.5         corrige la grille | grid D here (1er temps ici) | grid D +10 (ms) | x2 | /2
  note D 4 / energie D 3    note le morceau du deck D (étoiles, énergie de 0 à 5 ; tri « note » / « énergie » dans la bibliothèque)
  master D | master off    le tempo de Platine suit ce morceau joué au pitch
  decks                    état des quatre decks
Synchro
  follow | follow off      le tempo de Platine suit l'entrée audio (platine vinyle…)
  link | link off          Ableton Link : Rekordbox, Traktor, Serato, Ableton… sur le même réseau
Contrôleur
  learn | skip | learn stop   apprend ton contrôleur bouton par bouton (écrit controleur.map)
  controleur               le fichier d'affectations en service et les profils gardés
  controleur garde nom     garde les affectations en vigueur comme profil (repris aux prochains lancements)
  controleur nom           met un profil en service
  controleur exporte nom [dossier] | controleur importe fichier [nom]   donner un profil, en recevoir un
  midi monitor             affiche les messages MIDI reçus (pour écrire ses « map »)
Divers
  solo bass | unsolo       n'écouter qu'une piste
  stop | play              arrêt | reprise depuis la mesure 1
  back [n] | fwd [n]       revient à la version précédente / suivante du dernier fichier modifié
  history (h)              les dernières versions jouées (dernier fichier modifié)
  suivant | precedent      charge le fichier .dj suivant / précédent du dossier (tutoriel)
  reload (r)               relit le fichier et samples/
  status (s)               position, tempo, pistes
  quit (q)                 quitter";

/// Tempo à partir des instants de frappe (secondes), robuste à une frappe ratée. Il faut au moins 4 frappes.
pub fn bpm_from_taps(t: &[f64]) -> Option<f32> {
    if t.len() < 4 {
        return None;
    }
    let iv: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.15 && *d < 2.0).collect();
    if iv.len() < 3 {
        return None;
    }
    let mut sorted = iv.clone();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let med = if n.is_multiple_of(2) { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 } else { sorted[n / 2] };
    // La médiane écarte les frappes ratées ; la moyenne des autres est plus précise.
    let good: Vec<f64> = iv.into_iter().filter(|d| (d - med).abs() < med * 0.2).collect();
    let period = good.iter().sum::<f64>() / good.len().max(1) as f64;
    Some(((60.0 / period) as f32).clamp(20.0, 400.0))
}

/// Nom d'un effet du rack → emplacement.
pub(crate) fn mfx_slot(s: &str) -> Option<usize> {
    match s {
        "echo" | "écho" | "delay" => Some(0),
        "reverb" | "réverb" | "rev" => Some(1),
        "phaser" => Some(2),
        "flanger" => Some(3),
        "filtre" | "filter" | "sweep" => Some(4),
        _ => None,
    }
}

pub(crate) fn deck_index(s: &str) -> Option<usize> {
    deck_of(s)
}

/// « b.drop » → (deck B, « drop ») ; sans préfixe : deck A.
pub(crate) fn split_deck(name: &str) -> (usize, &str) {
    if let Some((p, rest)) = name.split_once('.')
        && let Some(d) = deck_of(p).filter(|d| *d > 0)
    {
        return (d, rest);
    }
    (0, name)
}

/// « 1:30 » ou « 90 » → secondes.
pub(crate) fn parse_time(s: &str) -> Option<f64> {
    match s.split_once(':') {
        Some((m, sec)) => Some(m.parse::<f64>().ok()? * 60.0 + sec.replace(',', ".").parse::<f64>().ok()?),
        None => s.replace(',', ".").parse().ok(),
    }
}

/// Commandes de deck (console et morceaux). Renvoie false si la ligne n'en est pas une.
pub(crate) fn exec_deck(parts: &[&str], c: &mut Control, shared: &Shared) -> bool {
    let num = |s: &str| s.replace(',', ".").parse::<f32>().ok();
    let Some(d) = parts.get(1).and_then(|w| deck_of(w)) else { return false };
    let usage = |u: &str| say(format!("  usage : {u}"));
    match parts {
        ["stem", _] => match shared.deck(d).stems {
            Some(g) => say(format!("  {} : {}", deck_letter(d), stems_line(g))),
            None => say(format!("  pas de stems sur {} : `stems {}` les calcule", deck_letter(d), deck_letter(d).to_ascii_lowercase())),
        },
        ["stem", _, "acapella" | "acap" | "vocal"] => c.set_stems(d, [Some(1.0), Some(0.0), Some(0.0), Some(0.0)], shared),
        ["stem", _, "instru" | "instrumental" | "sansvoix"] => c.set_stems(d, [Some(0.0), Some(1.0), Some(1.0), Some(1.0)], shared),
        ["stem", _, "tout" | "reset" | "all" | "on"] => c.set_stems(d, [Some(1.0); 4], shared),
        ["stem", _, name] => match crate::stems::stem_of(name) {
            Some(k) => c.toggle_stem(d, k, shared),
            None => usage("stem D acapella|instru|tout | stem D voix|batterie|basse|melodie [on|off|solo|0..1]"),
        },
        ["stem", _, name, v] => match (crate::stems::stem_of(name), *v) {
            (Some(k), "solo") => c.set_stems(d, std::array::from_fn(|i| Some(if i == k { 1.0 } else { 0.0 })), shared),
            (Some(k), v) => match (v, num(v.trim_end_matches('%'))) {
                ("on", _) => c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(1.0)), shared),
                ("off", _) => c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(0.0)), shared),
                (_, Some(x)) => {
                    let x = if v.ends_with('%') || x > 1.0 { x / 100.0 } else { x };
                    c.set_stems(d, std::array::from_fn(|i| (i == k).then_some(x)), shared)
                }
                _ => usage("stem D voix|batterie|basse|melodie on|off|solo|0..1"),
            },
            _ => usage("stem D voix|batterie|basse|melodie on|off|solo|0..1"),
        },
        ["eq", _, "reset"] => {
            for b in 0..3 {
                c.set_deck_eq(d, b, 1.0);
            }
        }
        ["eq", _, band, v] => match (band_index(band), num(v)) {
            (Some(b), Some(g)) => c.set_deck_eq(d, b, g),
            _ => usage("eq D low|mid|high 0..1.5"),
        },
        ["kill", _, band] => match band_index(band) {
            Some(b) => c.toggle_deck_kill(d, b),
            None => usage("kill D low|mid|high"),
        },
        ["filter" | "f", _, "off"] => c.set_deck_filter(d, 0.0),
        ["filter" | "f", _, v] => match num(v) {
            Some(x) => c.set_deck_filter(d, x),
            None => usage("filter D -1..1"),
        },
        ["vol" | "volume", _, v] => match num(v) {
            Some(x) => c.set_vol(d, x),
            None => usage("vol D 0..1"),
        },
        ["assign", _, side] => match *side {
            "a" | "A" => c.set_assign(d, SIDE_A),
            "b" | "B" => c.set_assign(d, SIDE_B),
            "thru" | "off" | "-" => c.set_assign(d, THRU),
            _ => usage("assign D a|b|thru"),
        },
        ["play", _] => c.play_deck(d, shared),
        ["pause", _] => {
            if c.track(d).is_some() {
                c.deck_cmd(d, DeckOp::Pause);
            }
        }
        ["cp" | "cuepoint", _] => c.cue_point(d, shared),
        ["hot", _, n] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.hot(d, n, shared),
            _ => usage("hot D 1..8"),
        },
        ["hot", _, n, "del" | "x" | "efface"] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.hot_delete(d, n),
            _ => usage("hot D 1..8 del"),
        },
        ["loop", _, "off"] => {
            if c.track(d).is_some() {
                c.deck_cmd(d, DeckOp::Loop(0.0));
            }
        }
        ["loop", _] => {
            let b = c.loop_size;
            c.toggle_loop(d, b, shared);
        }
        ["loop", _, "/2" | "half"] => c.scale_loop(d, 0.5, shared),
        ["loop", _, "x2" | "*2" | "double"] => c.scale_loop(d, 2.0, shared),
        ["loop", _, "move", n] => match num(n) {
            Some(b) => c.move_loop(d, b, shared),
            None => usage("loop D move 4 | loop D move -4"),
        },
        ["loop", _, n] => match num(n) {
            Some(b) if b > 0.0 => {
                if c.track(d).is_some() {
                    c.deck_cmd(d, DeckOp::Loop(b as f64));
                }
            }
            _ => usage("loop D [4] | loop D /2 | loop D x2 | loop D move 4 | loop D off"),
        },
        ["jump", _] => {
            let b = c.jump_size;
            c.jump(d, b, shared);
        }
        ["jump", _, "-" | "back"] => {
            let b = c.jump_size;
            c.jump(d, -b, shared);
        }
        ["jump", _, w @ ("drop" | "break" | "outro" | "corps" | "main")] => c.jump_to(d, w, shared),
        ["jump", _, n] => match num(n) {
            Some(b) => c.jump(d, b, shared),
            None => usage("jump D [16] | jump D - | jump D -16"),
        },
        ["echo", _] => c.toggle_echo(d),
        ["echo", _, "on"] => c.set_echo(d, 0.6),
        ["echo", _, "off"] => c.set_echo(d, 0.0),
        ["echo", _, "out"] => c.echo_out(d, shared),
        ["echoout", _] => c.echo_out(d, shared),
        ["echo", _, "time", n] => match beats_arg(n) {
            Some(b) => c.set_echo_time(d, b),
            None => usage("echo D time 3/4 (en temps : 1/4 … 2)"),
        },
        ["echo", _, v] => match num(v) {
            Some(x) => c.set_echo(d, x),
            None => usage("echo D [on|off|0.5|out] | echo D time 3/4"),
        },
        ["fx", _, "off"] => {
            c.set_fx(d, 0, None, None);
            say(format!("  {} : effet coupé", deck_letter(d)));
        }
        ["fx", _, kind @ ("gate" | "flanger"), rest @ ..] => {
            let k = if *kind == "gate" { 1 } else { 2 };
            match rest {
                [] => c.set_fx(d, k, None, None),
                [b] => match beats_arg(b) {
                    Some(b) => c.set_fx(d, k, Some(b), None),
                    None => return { usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"); true },
                },
                _ => return { usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"); true },
            }
            say(format!("  {} : {}", deck_letter(d), fx_label(c.fx[d])));
        }
        ["fx", _, v] => match num(v) {
            Some(a) => {
                let k = c.fx[d].0;
                c.set_fx(d, k, None, Some(a));
                say(format!("  {} : {}", deck_letter(d), fx_label(c.fx[d])));
            }
            None => usage("fx D gate 1/8 | fx D flanger 8 | fx D 0.6 | fx D off"),
        },
        ["struct" | "structure", _] => c.show_structure(d, shared),
        ["cues", _] => say(format!("  {} : {}", deck_letter(d), c.cues_line(d))),
        ["cues", _, "auto"] => {
            let n = c.place_auto_cues(d);
            say(format!("  {} : {n} cue(s) automatique(s) — {}", deck_letter(d), c.cues_line(d)));
        }
        ["cues", _, "clear" | "off"] => {
            c.auto_cues[d] = [None; 8];
            say(format!("  {} : cues automatiques retirés — {}", deck_letter(d), c.cues_line(d)));
        }
        ["spinback" | "spin", _] => c.spinback(d, 1.0, shared),
        ["spinback" | "spin", _, n] => match beats_arg(n) {
            Some(b) => c.spinback(d, b, shared),
            None => usage("spinback D [1] (en temps)"),
        },
        ["slip", _] => c.set_slip(d, None),
        ["slip", _, "on"] => c.set_slip(d, Some(true)),
        ["slip", _, "off"] => c.set_slip(d, Some(false)),
        ["roll", _, "off"] => c.roll(d, 0.0, shared),
        ["roll", _, n] => match beats_arg(n).filter(|b| *b <= 4.0) {
            Some(b) => {
                c.roll_size = b;
                c.roll(d, b, shared);
            }
            None => usage("roll D 1/4 | roll D off (de 1/32 à 4 temps ; Alt+R au clavier, tant qu'on tient)"),
        },
        ["repeat" | "repete", _, "off"] => c.repeat(d, 0.0, shared),
        ["repeat" | "repete", _, n] => match beats_arg(n).filter(|b| *b <= 8.0) {
            Some(b) => c.repeat(d, b, shared),
            None => usage("repeat D 1/2 | repeat D off (de 1/32 à 8 temps : les derniers temps joués, répétés)"),
        },
        ["freeze" | "fige", _] => c.freeze(d, None, shared),
        ["freeze" | "fige", _, "on"] => c.freeze(d, Some(true), shared),
        ["freeze" | "fige", _, "off"] => c.freeze(d, Some(false), shared),
        ["reverse" | "censor" | "envers", _] => c.reverse(d, None, shared),
        ["reverse" | "censor" | "envers", _, "on"] => c.reverse(d, Some(true), shared),
        ["reverse" | "censor" | "envers", _, "off"] => c.reverse(d, Some(false), shared),
        ["stutter", _] => c.stutter(d, 4.0, shared),
        ["stutter", _, n] => match beats_arg(n).filter(|b| (1.0..=32.0).contains(b)) {
            Some(b) => c.stutter(d, b as f64, shared),
            None => usage("stutter D [4] (de 1 à 32 temps)"),
        },
        ["brake" | "frein", _] => c.brake(d, 2.0, shared),
        ["brake" | "frein", _, n] => match beats_arg(n) {
            Some(b) => c.brake(d, b, shared),
            None => usage("brake D [2] (en temps)"),
        },
        ["sync", _] => c.toggle_sync(d, None, shared),
        ["sync", _, "on"] => c.toggle_sync(d, Some(true), shared),
        ["sync", _, "off"] => c.toggle_sync(d, Some(false), shared),
        ["gain", _, v] => match v.replace(',', ".").trim_end_matches("db").parse::<f32>() {
            Ok(db) => c.set_trim(d, db),
            Err(_) => usage("gain D +2 (dB, -12 … 12 ; 0 = neutre)"),
        },
        ["key" | "keylock", _] => c.set_keylock(d, None),
        ["key" | "keylock", _, "on"] => c.set_keylock(d, Some(true)),
        ["key" | "keylock", _, "off"] => c.set_keylock(d, Some(false)),
        ["key", _, "match" | "sync" | "auto"] => c.key_match(d, shared),
        ["key", _, n] => match n.trim_start_matches('+').parse::<i32>() {
            Ok(s) if (-6..=6).contains(&s) => c.transpose(d, s),
            _ => usage("key D on|off (keylock) | key D +1 | key D -2 | key D 0 | key D match"),
        },
        ["pitch", _, v] => match num(v) {
            Some(p) if p.abs() <= 50.0 => {
                if c.track(d).is_some() {
                    if shared.deck(d).sync {
                        say(format!("  ({} est synchronisé : le pitch agira avec `sync {} off`)", deck_letter(d), deck_letter(d).to_ascii_lowercase()));
                    }
                    c.deck_cmd(d, DeckOp::Pitch(p as f64 / 100.0));
                }
            }
            _ => usage("pitch D -50..50 (%)"),
        },
        ["seek", _, t] => match parse_time(t) {
            Some(s) => {
                if c.track(d).is_some() {
                    c.deck_cmd(d, DeckOp::Seek(s));
                }
            }
            None => usage("seek D 1:30"),
        },
        ["grid", _, rest @ ..] => c.grid(d, rest, shared),
        ["note" | "etoiles" | "étoiles", _, n] => match (n.parse::<u8>().ok().filter(|v| *v <= 5), c.media[d].as_ref().map(|m| m.path.clone())) {
            (Some(v), Some(p)) => c.set_note(&p, Some(v), None),
            (None, _) => usage("note D 0..5 (étoiles ; 0 efface)"),
            _ => say(format!("  pas de morceau sur le deck {}", deck_letter(d))),
        },
        ["energie" | "énergie" | "energy", _, n] => match (n.parse::<u8>().ok().filter(|v| *v <= 5), c.media[d].as_ref().map(|m| m.path.clone())) {
            (Some(v), Some(p)) => c.set_note(&p, None, Some(v)),
            (None, _) => usage("energie D 0..5 (0 efface)"),
            _ => say(format!("  pas de morceau sur le deck {}", deck_letter(d))),
        },
        ["master", _] => c.set_leader(Some(d)),
        _ => return false,
    }
    true
}

impl Control {
    /// Ableton Link : rejoint (ou fonde) une session sur le réseau local.
    pub fn enable_link(&mut self, shared: &Shared) {
        if self.link.is_some() {
            say("  Link déjà actif");
            return;
        }
        let epoch = shared.epoch();
        let now = Arc::new(move || epoch.elapsed().as_micros() as i64);
        match crate::link::Link::start(now, shared.bpm() as f64, shared.pos_audible() * 4.0) {
            Ok(l) => {
                self.link = Some(Arc::new(l));
                say("  Link actif : Platine rejoint les applis Link du réseau (Rekordbox, Traktor, Serato, Ableton…)");
            }
            Err(e) => say(format!("  ✗ Link : {e}")),
        }
    }

    pub fn disable_link(&mut self) {
        if self.link.take().is_some() {
            self.link_peers = 0;
            let _ = self.tx.send(Cmd::LinkActive(false));
            say("  Link coupé");
        }
    }

    /// État des quatre decks.
    pub(crate) fn list_decks(&self, shared: &Shared) {
        for d in 0..DECKS {
            let s = &self.strips[d];
            let side = match s.assign {
                SIDE_A => "côté A",
                SIDE_B => "côté B",
                _ => "hors crossfader",
            };
            let what = if let Some(f) = &self.decks[d] {
                format!("set {}", f.file_name)
            } else if let Some(m) = &self.media[d] {
                if m.loading {
                    format!("« {} » (chargement…)", m.name)
                } else {
                    let v = shared.deck(d);
                    format!(
                        "« {} » {} {} / {} · {:.2} → {:.2} bpm{}{}{}{}",
                        m.name,
                        if v.playing { "▶" } else if v.waiting { "…" } else { "■" },
                        clock(v.secs),
                        clock(m.secs),
                        m.meta.bpm,
                        v.bpm,
                        if v.sync { " · sync" } else { " · pitch" },
                        if v.looping { " · boucle" } else { "" },
                        if v.keylock { " · keylock" } else { "" },
                        self.deck_key(d).map(|k| format!(" · {} ({}){}", k.camelot(), k.name(), semis_label(self.semis[d]))).unwrap_or_default()
                    )
                }
            } else if self.input_deck == Some(d) {
                "entrée audio".into()
            } else {
                "vide".into()
            };
            say(format!("  {} : {what} · vol {:.2} · {side}", deck_letter(d), s.vol));
        }
    }
}

pub(crate) fn band_index(s: &str) -> Option<usize> {
    match s {
        "low" | "bass" | "b" | "l" => Some(0),
        "mid" | "m" => Some(1),
        "high" | "hi" | "h" | "treble" => Some(2),
        _ => None,
    }
}

/// Exécute une commande. Renvoie `true` pour quitter.
pub fn exec(line: &str, ctl: &Mutex<Control>, _tx: &Sender<Cmd>, shared: &Shared) -> bool {
    let parts: Vec<&str> = line.split_whitespace().collect();
    // Par la porte du contrôle : le journal du mix note aussi ces gestes.
    let jtx = ctl.lock().unwrap().tx.clone();
    let send = |c: Cmd| {
        let _ = jtx.send(c);
    };
    let num = |s: &str| s.replace(',', ".").parse::<f32>().ok();
    let mut c = ctl.lock().unwrap();
    match parts.as_slice() {
        [] => {}
        ["q" | "quit" | "exit"] => return true,
        ["help" | "aide" | "?"] => say(HELP),
        _ if exec_deck(&parts, &mut c, shared) => {}
        ["skip" | "passer"] if c.learn.is_some() => c.learn_skip(),
        ["learn"] => c.learn_start(),
        ["learn", "stop"] => c.learn_finish(),
        ["controleur" | "contrôleur" | "controleurs" | "contrôleurs" | "profil" | "profils"] => c.profiles_show(),
        ["controleur" | "contrôleur" | "profil", "garde" | "garder" | "sauve" | "save", name @ ..] if !name.is_empty() => {
            if let Err(e) = c.profile_save(&name.join(" ")) {
                say(format!("  ✗ {e}"));
            }
        }
        ["controleur" | "contrôleur" | "profil", "exporte" | "exporter" | "export", name, to @ ..] => {
            let to = (!to.is_empty()).then(|| PathBuf::from(to.join(" ").trim_matches('"')));
            if let Err(e) = c.profile_export(name, to.as_deref()) {
                say(format!("  ✗ {e}"));
            }
        }
        ["controleur" | "contrôleur" | "profil", "importe" | "importer" | "import", rest @ ..] if !rest.is_empty() => {
            // Le chemin peut contenir des espaces : entre guillemets, le nom du profil vient après.
            let line = rest.join(" ");
            let (file, name) = match line.strip_prefix('"').and_then(|l| l.split_once('"')) {
                Some((f, n)) => (f.to_string(), n.trim().to_string()),
                None if Path::new(&line).exists() => (line.clone(), String::new()),
                None => match line.rsplit_once(' ') {
                    Some((f, n)) => (f.to_string(), n.to_string()),
                    None => (line.clone(), String::new()),
                },
            };
            if let Err(e) = c.profile_import(Path::new(&file), (!name.is_empty()).then_some(name.as_str())) {
                say(format!("  ✗ {e}"));
            }
        }
        ["controleur" | "contrôleur" | "profil", "charge" | "charger" | "load", name] | ["controleur" | "contrôleur" | "profil", name]
            if !matches!(*name, "garde" | "garder" | "sauve" | "save" | "exporte" | "exporter" | "export" | "importe" | "importer" | "import" | "charge" | "charger" | "load") =>
        {
            if let Err(e) = c.profile_load(name) {
                say(format!("  ✗ {e}"));
            }
        }
        ["controleur" | "contrôleur" | "profil", ..] => say("  usage : controleur (liste) | controleur nom | controleur garde nom | controleur exporte nom [dossier] | controleur importe fichier [nom]"),
        ["music" | "musique"] => match &c.music_root {
            Some(r) => say(format!("  bibliothèque : {} morceau(x) dans {}{}", c.library.len(), r.display().to_string().trim_start_matches(r"\\?\"), if c.scanning { " (lecture en cours…)" } else { "" })),
            None => say("  pas de dossier de musique : `music <dossier>`"),
        },
        ["music" | "musique", dir @ ..] => c.set_music(Path::new(dir.join(" ").trim_matches('"')), true),
        ["find" | "cherche", q @ ..] if !q.is_empty() => c.find(&q.join(" "), shared),
        ["loopsize", n] => match beats_arg(n) {
            Some(b) => {
                c.loop_size = b;
                say(format!("  taille de boucle : {}", beats_label(b)));
            }
            None => say("  usage : loopsize 4 (temps, de 1/32 à 64 ; 1/4 accepté)"),
        },
        ["jumpsize", n] => match beats_arg(n) {
            Some(b) => {
                c.jump_size = b;
                say(format!("  taille de saut : {}", beats_label(b)));
            }
            None => say("  usage : jumpsize 16 (temps, de 1/32 à 64)"),
        },
        ["cuemix" | "cuemixe"] => c.set_cue_mix(None, false, false),
        ["cuemix" | "cuemixe", "split"] => c.set_cue_mix(None, true, false),
        ["cuemix" | "cuemixe", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => c.set_cue_mix(Some(x), false, false),
            Err(_) => say("  usage : cuemix 0.3 (0 = pré-écoute seule, 1 = master seul) | cuemix split"),
        },
        ["cuevol", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => c.set_cue_vol(x, false),
            Err(_) => say("  usage : cuevol 0.8 (0 … 1.5)"),
        },
        ["tracklist" | "setlist" | "joues"] => c.show_tracklist(),
        ["bilan" | "rapport" | "debrief"] => c.show_bilan(),
        ["demandes" | "requests"] => c.crowd_list(),
        ["demandes" | "requests", "on"] => c.crowd_start(crate::demandes::PORT),
        ["demandes" | "requests", "on", p] => match p.parse::<u16>() {
            Ok(p) if p >= 1024 => c.crowd_start(p),
            _ => say("  usage : demandes on [port] (1024 à 65535)"),
        },
        ["demandes" | "requests", "off"] => {
            c.crowd = None;
            say("  page des demandes fermée");
        }
        ["demandes" | "requests", "qr"] => match &c.crowd {
            Some(s) => {
                let url = s.url();
                let q = crate::demandes::qr(&url).unwrap_or_default();
                say(format!("  {url}{}", q.lines().map(|l| format!("\n  {l}")).collect::<String>()));
            }
            None => say("  demandes fermées : `demandes on`"),
        },
        ["demandes" | "requests", "clear"] => {
            if let Some(s) = &c.crowd
                && let Ok(mut b) = s.board.lock()
            {
                b.clear();
            }
            say("  demandes effacées");
        }
        ["demandes" | "requests", "load", deck, id] => match deck_index(deck) {
            Some(d) => c.crowd_do(id, "load", Some(d), shared),
            None => say("  usage : demandes load a|b|c|d N"),
        },
        ["demandes" | "requests", what @ ("ok" | "joue" | "del" | "x"), id] => c.crowd_do(id, if matches!(*what, "ok" | "joue") { "ok" } else { "del" }, None, shared),
        ["mix", "cancel" | "stop" | "annule"] => c.mix_cancel(),
        ["mix", a, rest @ ..] if deck_of(a).is_some() => {
            let a = deck_of(a).unwrap_or(0);
            // `mix b [16]` : depuis le morceau qu'on entend ; `mix a b [16]`.
            let (from, to, rest) = match rest.first().and_then(|w| deck_of(w)) {
                Some(b) => (Some(a), b, &rest[1..]),
                None => (c.mix_target(shared).map(|(d, _)| d).filter(|d| *d != a), a, rest),
            };
            let bars = match rest {
                [] => Some(c.mix_bars),
                [n] => n.parse::<f32>().ok().filter(|b| (1.0..=64.0).contains(b)),
                _ => None,
            };
            match (from, bars) {
                (Some(from), Some(bars)) => {
                    c.mix(from, to, bars, shared);
                }
                (None, _) => say("  mix : depuis quel deck ? `mix a b 16`"),
                (_, None) => say("  usage : mix a b 16 | mix b (depuis ce qui joue) | mix cancel"),
            }
        }
        ["transition" | "tr"] => say(format!(
            "  transitions : {} — `tr echo b` (vers B depuis ce qui joue), `tr filtre a b 8` (8 mesures), `tr auto` (Platine choisit), `mix cancel` pour annuler",
            TRANSITIONS.join(" ")
        )),
        ["transition" | "tr", kind, rest @ ..] => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<f32> = rest.iter().filter_map(|w| w.parse::<f32>().ok()).collect();
            if decks.len() > 2 || nums.len() > 1 || decks.len() + nums.len() != rest.len() {
                say(format!("  usage : transition {} [D] [D] [mesures]", TRANSITIONS.join("|")));
            } else {
                let pair = match decks[..] {
                    [] => (None, None),
                    [to] => (None, Some(to)),
                    [from, to] => (Some(from), Some(to)),
                    _ => unreachable!(),
                };
                c.transition(kind, pair, nums.first().copied(), shared);
            }
        }
        ["essai" | "repete" | "répète" | "rehearse", "stop" | "off" | "fin"] => c.rehearse_stop(),
        ["essai" | "repete" | "répète" | "rehearse", rest @ ..] => {
            let kind = rest.first().filter(|w| deck_of(w).is_none() && w.parse::<f32>().is_err()).copied();
            let rest = if kind.is_some() { &rest[1..] } else { rest };
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<f32> = rest.iter().filter_map(|w| w.parse::<f32>().ok()).collect();
            if decks.len() > 2 || nums.len() > 1 || decks.len() + nums.len() != rest.len() {
                say(format!("  usage : essai [{}] [D] [D] [mesures] | essai stop — la transition rendue dans le casque, la salle n'entend rien", TRANSITIONS.join("|")));
            } else {
                let pair = match decks[..] {
                    [] => (None, None),
                    [to] => (None, Some(to)),
                    [from, to] => (Some(from), Some(to)),
                    _ => unreachable!(),
                };
                c.rehearse(kind.unwrap_or("auto"), pair, nums.first().copied(), shared);
            }
        }
        ["ecran" | "écran" | "screen", rest @ ..] => {
            c.screen = match rest {
                ["on"] => true,
                ["off"] => false,
                _ => !c.screen,
            };
            say(if c.screen {
                "  écran public ouvert (dans la fenêtre graphique) : glisse-le sur le projecteur, double-clic ou F11 pour le plein écran"
            } else {
                "  écran public fermé"
            });
        }
        ["pilote" | "pilot"] => {
            let on = c.pilot.is_none();
            c.pilot_set(on, shared);
        }
        ["pilote" | "pilot", "on"] => c.pilot_set(true, shared),
        ["pilote" | "pilot", "off"] => c.pilot_set(false, shared),
        ["pilote" | "pilot", "?" | "status" | "etat" | "état"] => c.pilot_show(shared),
        ["pilote" | "pilot", "style", s] => match (crate::pilot::Style::from_key(s), c.pilot.as_mut()) {
            (Some(st), Some(p)) => {
                p.style = st;
                p.next.iter_mut().for_each(|n| n.plan = None);
                p.note(format!("style {} (la prochaine transition est recalculée)", st.label()));
            }
            (Some(_), None) => say("  pilote coupé (`pilote on`)"),
            (None, _) => say("  styles : doux, equilibre, energique"),
        },
        ["pilote" | "pilot", "fx", n] => match (n.parse::<u8>().ok().filter(|n| *n <= 3), c.pilot.as_mut()) {
            (Some(n), Some(p)) => {
                p.fx = n;
                p.note(format!("animations {n}/3"));
            }
            (Some(_), None) => say("  pilote coupé (`pilote on`)"),
            (None, _) => say("  usage : pilote fx 0..3"),
        },
        ["pilote" | "pilot", "essai" | "essaie" | "repete" | "répète" | "rehearse"] => c.pilot_rehearse(shared),
        ["pilote" | "pilot", w @ ("maintenant" | "now" | "prolonger" | "plus" | "autre" | "skip")] => {
            let what = match *w {
                "now" => "maintenant",
                "plus" => "prolonger",
                "skip" => "autre",
                w => w,
            };
            c.pilot_cmd(what, shared);
        }
        ["pilote" | "pilot", rest @ ..]
            if rest.first().is_some_and(|w| {
                matches!(
                    crate::library::fold(w).as_str(),
                    "interdit" | "interdire" | "autorise" | "autoriser" | "seulement" | "bpm" | "evite" | "eviter" | "prefere" | "preferer" | "verrou" | "verrouille" | "verrous" | "lock" | "regles" | "simule" | "simuler"
                )
            }) =>
        {
            c.pilot_rules_cmd(rest, shared)
        }
        ["pilote" | "pilot", ..] => say("  usage : pilote [on|off|?] | pilote style doux|equilibre|energique | pilote fx 0..3 | pilote maintenant|prolonger|autre | pilote essai (sa prochaine transition, au casque) | pilote regles (interdit, seulement, bpm, evite, prefere, verrou, simule)"),
        ["plan"] => c.show_plan(shared),
        ["plan", "off" | "fin" | "stop"] => c.plan_off(),
        ["plan", n, rest @ ..] if n.parse::<f64>().is_ok() => {
            let minutes = n.parse::<f64>().unwrap_or(120.0);
            let mut curve = crate::plan::Curve::Montee;
            let mut list = None;
            let mut ok = true;
            for w in rest {
                if let Some(l) = w.strip_prefix('@') {
                    list = Some(l.to_string());
                } else if let Some(cv) = crate::plan::Curve::from_key(w) {
                    curve = cv;
                } else {
                    ok = false;
                }
            }
            if ok {
                c.plan_build(minutes, curve, list.as_deref(), shared);
            } else {
                say("  usage : plan 120 [montee|plateau|vague] [@liste]");
            }
        }
        ["plan", ..] => say("  usage : plan | plan 120 [montee|plateau|vague] [@liste] | plan off"),
        ["file" | "queue"] => c.show_queue(),
        ["file" | "queue", "add" | "ajoute", what @ ..] => match list_target(&c, what, shared) {
            Some(p) => c.queue_add(&p),
            None => say("  usage : file add [D | N] (morceau du deck D, ou n° de `find` / `suggest` ; par défaut celui qui joue)"),
        },
        ["file" | "queue", "del" | "retire", n] => match n.parse::<usize>() {
            Ok(n) if (1..=c.queue.len()).contains(&n) => c.queue_remove(n - 1),
            _ => say("  usage : file del N (n° affiché par `file`)"),
        },
        ["file" | "queue", "move" | "bouge", a, b] => match (a.parse::<usize>(), b.parse::<usize>()) {
            (Ok(a), Ok(b)) if (1..=c.queue.len()).contains(&a) && (1..=c.queue.len()).contains(&b) => {
                c.queue_move(a - 1, b - 1);
                c.show_queue();
            }
            _ => say("  usage : file move N M"),
        },
        ["file" | "queue", "clear" | "vide"] => c.queue_clear(),
        ["file" | "queue", "ordre" | "order" | "ordonne"] => c.queue_order(shared),
        ["file" | "queue", "suivant" | "next", what @ ..] => match what {
            [] => {
                c.queue_next(None, shared);
            }
            [d] if deck_of(d).is_some() => {
                c.queue_next(deck_of(d), shared);
            }
            _ => say("  usage : file suivant [D]"),
        },
        ["file" | "queue", "auto", on @ ("on" | "off")] => {
            c.queue_auto = *on == "on";
            say(if c.queue_auto {
                "  file : le deck d'en face reçoit le suivant dès qu'il est libre"
            } else {
                "  file : chargement automatique coupé"
            });
        }
        ["file" | "queue", ..] => say("  usage : file | file add [D|N] | file del N | file move N M | file ordre | file suivant [D] | file auto on|off | file clear"),
        ["automix" | "auto"] => {
            let on = if c.automix.is_some() { None } else { Some(None) };
            c.set_automix(on, shared);
        }
        ["automix" | "auto", "off"] => c.set_automix(None, shared),
        ["automix" | "auto", "on"] => c.set_automix(Some(None), shared),
        ["automix" | "auto", name] => c.set_automix(Some(Some(name.trim_start_matches('@').to_string())), shared),
        ["mixbars", n] => match n.parse::<f32>() {
            Ok(b) if (1.0..=64.0).contains(&b) => {
                c.mix_bars = b;
                say(format!("  transitions sur {b} mesures"));
            }
            _ => say("  usage : mixbars 16 (de 1 à 64)"),
        },
        ["pads"] => c.show_pads(),
        ["sample" | "sampler", n, rest @ ..] if rest.len() <= 1 => match (n.parse::<usize>(), rest.first().map_or(Some(4.0), |b| beats_arg(b))) {
            (Ok(n), Some(bars)) => c.sample(n, bars, shared),
            _ => say("  usage : sample N [4] (pad 1 à 8, mesures : 1, 2, 4, 8, 1/2…)"),
        },
        ["pad", n] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.pad(n),
            _ => say("  usage : pad 1 … 8"),
        },
        ["pad", n, "off" | "del"] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.set_pad(n, None),
            _ => say("  usage : pad N off"),
        },
        ["pad", n, src @ ..] => match n.parse::<usize>() {
            Ok(n @ 1..=8) => c.set_pad(n, Some(crate::pads::Source::parse(&src.join(" ")))),
            _ => say("  usage : pad N fichier.wav | airhorn | sirene"),
        },
        ["sortie" | "sorties" | "output" | "outputs" | "casque"] => c.list_outputs(),
        ["sortie" | "output", "défaut" | "defaut" | "default"] => c.switch_output(false, None),
        ["casque", "off" | "non" | "aucun"] => c.switch_output(true, None),
        [w @ ("sortie" | "output" | "casque"), rest @ ..] => c.switch_output(*w == "casque", Some(rest.join(" ").trim_matches('"').to_string())),
        ["instant" | "instantane" | "instantané" | "instantanes" | "instantanés"] => c.show_snaps(),
        ["instant" | "instantane" | "instantané", n] => match n.parse::<usize>() {
            Ok(n) => c.snap_save(n),
            Err(_) => say("  usage : instant N (1 … 8) garde la console · instant N off · rappel N [mesures]"),
        },
        ["instant" | "instantane" | "instantané", n, "off"] => match n.parse::<usize>() {
            Ok(n) => c.snap_clear(n),
            Err(_) => say("  usage : instant N off"),
        },
        ["rappel" | "rappelle", "stop" | "off" | "arrete" | "arrête"] => {
            c.snap_fade_end(false, false);
        }
        ["rappel" | "rappelle", "annule" | "annuler" | "retour" | "undo"] => {
            c.snap_fade_end(true, false);
        }
        ["rappel" | "rappelle", n] => match n.parse::<usize>() {
            Ok(n) => {
                c.snap_recall(n, 0.0, shared);
            }
            Err(_) => say("  usage : rappel N [mesures] | rappel stop (le fondu s'arrête où il en est) | rappel annule (retour au départ)"),
        },
        ["rappel" | "rappelle", n, bars] => match (n.parse::<usize>(), bars.replace(',', ".").parse::<f32>()) {
            (Ok(n), Ok(b)) if b >= 0.0 => {
                c.snap_recall(n, b, shared);
            }
            _ => say("  usage : rappel N [mesures] (ex. `rappel 2 8` : en 8 mesures)"),
        },
        ["macro" | "macros"] => c.show_macros(),
        ["macro", name, "off"] => c.macro_remove(name),
        ["macro", name, x] if x.replace(',', ".").parse::<f32>().is_ok() => {
            let x = x.replace(',', ".").parse::<f32>().unwrap_or(0.0);
            // 0 … 1, ou un pourcentage au-delà de 1.
            c.macro_set(name, if x > 1.0 { x / 100.0 } else { x });
        }
        ["macro", name, rest @ ..] if !rest.is_empty() => {
            c.macro_define(name, &rest.join(" "));
        }
        ["effet" | "effets" | "mfx"] => c.show_mfx(),
        ["effet" | "effets" | "mfx", "off"] => {
            for s in 0..c.mfx.len() {
                c.set_mfx(s, Some(false), None, None, false);
            }
            say("  effets du master coupés");
        }
        ["effet" | "effets" | "mfx", name, rest @ ..] => match (mfx_slot(name), rest) {
            (Some(s), []) => {
                let on = !c.mfx[s].0;
                c.set_mfx(s, Some(on), None, None, true);
            }
            (Some(s), [v @ ("on" | "off")]) => c.set_mfx(s, Some(*v == "on"), None, None, true),
            (Some(s), ["time" | "temps", b]) => match beats_arg(b) {
                Some(b) => c.set_mfx(s, None, None, Some(b), true),
                None => say("  usage : effet echo time 3/4 (temps : 1/16 … 32)"),
            },
            (Some(s), [v, b @ ..]) if b.len() <= 1 => match (v.replace(',', ".").parse::<f32>(), b.first().map(|b| beats_arg(b))) {
                (Ok(x), None) => c.set_mfx(s, Some(x > 0.0), Some(x), None, true),
                (Ok(x), Some(Some(b))) => c.set_mfx(s, Some(x > 0.0), Some(x), Some(b), true),
                _ => say("  usage : effet echo 0.5 [3/4] (dosage 0 … 1, temps)"),
            },
            _ => say("  usage : effet echo|reverb|phaser|flanger|filtre [on|off|0.5] [3/4] | effet echo time 1/2 | effet off"),
        },
        ["padvol", v] => match v.replace(',', ".").parse::<f32>() {
            Ok(x) => {
                c.set_pad_vol(x);
                say(format!("  volume des pads : {:.0}%", c.pad_vol * 100.0));
            }
            Err(_) => say("  usage : padvol 0.8"),
        },
        ["autocue"] => say(format!("  cues automatiques au chargement : {} (`autocue on|off`)", if c.autocue { "oui" } else { "non" })),
        ["autocue", v @ ("on" | "off")] => {
            c.autocue = *v == "on";
            say(format!("  cues automatiques au chargement : {}", if c.autocue { "oui" } else { "non" }));
        }
        ["quantize" | "quantise"] => say(format!("  quantize {} (`quantize on|off`)", if c.quantize { "actif : cues posés sur le temps" } else { "coupé" })),
        ["quantize" | "quantise", v @ ("on" | "off")] => {
            c.quantize = *v == "on";
            say(if c.quantize { "  quantize actif : cues et hot cues posés sur le temps le plus proche" } else { "  quantize coupé : cues posés à l'endroit exact" });
        }
        ["suggest" | "propose"] => c.suggest(shared),
        ["rec"] => c.rec_status(),
        ["rec", "on" | "start", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ")));
            if let Err(e) = c.rec_start(file, shared) {
                say(format!("  ✗ {e}"));
            }
        }
        ["rec", "off" | "stop"] => c.rec_stop(shared),
        ["script" | "mixcode"] => c.script_show(),
        ["script" | "mixcode", "on" | "start", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ").trim_matches('"')));
            match c.script_start(file, shared) {
                Ok(f) => say(format!("  ● mix en code : {} — chaque geste y est noté ; `script off` pour fermer, `script rendu` pour rejouer", f.display())),
                Err(e) => say(format!("  ✗ {e}")),
            }
        }
        ["script" | "mixcode", "off" | "stop" | "fin"] => {
            if c.script_stop().is_none() {
                say("  pas de mix en code en cours (`script on`)");
            }
        }
        ["script" | "mixcode", "rendu" | "render", file @ ..] => {
            let file = (!file.is_empty()).then(|| PathBuf::from(file.join(" ").trim_matches('"')));
            c.script_render(file);
        }
        ["script" | "mixcode", ..] => say("  usage : script on [fichier.mix] | script off | script rendu [fichier.mix] | script (état)"),
        ["now"] | ["now", "on"] => c.now_start(false, crate::now::PORT),
        ["now", "lan"] => c.now_start(true, crate::now::PORT),
        ["now", "on", p] => match p.parse::<u16>() {
            Ok(p) if p >= 1024 => c.now_start(false, p),
            _ => say("  usage : now on [port ≥ 1024]"),
        },
        ["now", "off"] => {
            c.now = None;
            say("  page « en ce moment » fermée");
        }
        ["spotify"] => c.spotify_playlists(),
        ["spotify", "import", which @ ..] if !which.is_empty() => c.spotify_import(&which.join(" ")),
        ["spotify", "export"] => c.spotify_export(),
        ["spotify", "live"] | ["spotify", "live", "on" | "public" | "publique"] => c.spotify_live_start(true),
        ["spotify", "live", "prive" | "privé" | "private"] => c.spotify_live_start(false),
        ["spotify", "live", "off"] => {
            if let Some(l) = c.spotify_live.take() {
                let st = l.snapshot();
                say(format!("  ♪ playlist de la soirée arrêtée ({} morceau(x)) — elle reste dans ton compte : {}", st.added, st.url));
            } else {
                say("  playlist de la soirée : pas lancée");
            }
        }
        ["spotify", "live", "?" | "status"] => c.spotify_live_status(),
        ["spotify", "sync"] => c.spotify_sync(),
        ["publier" | "publish"] => c.publish_cmd(None, crate::publier::TARGET_LUFS),
        ["publier" | "publish", "auto", on @ ("on" | "off")] => {
            c.publish_auto = *on == "on";
            say(if c.publish_auto { "  à chaque `rec off`, le mix à publier se prépare tout seul" } else { "  préparation automatique coupée (`publier` quand tu veux)" });
        }
        ["publier" | "publish", rest @ ..] => {
            let mut target = crate::publier::TARGET_LUFS;
            let mut words: Vec<&str> = rest.to_vec();
            if let Some(i) = words.iter().position(|w| *w == "lufs") {
                match words.get(i + 1).and_then(|v| v.replace(',', ".").parse::<f32>().ok()).filter(|v| (-30.0..=-5.0).contains(v)) {
                    Some(v) => target = v,
                    None => {
                        say("  usage : publier [FICHIER.wav] [lufs -14] (entre -30 et -5)");
                        return false;
                    }
                }
                words.drain(i..(i + 2).min(words.len()));
            }
            let file = (!words.is_empty()).then(|| PathBuf::from(words.join(" ").trim_matches('"')));
            c.publish_cmd(file, target);
        }
        ["coach"] => c.coach_show(),
        ["coach", "on"] => {
            c.coach = true;
            say("  coach : chaque transition est notée dans la console");
        }
        ["coach", "off"] => {
            c.coach = false;
            say("  coach discret : les notes restent dans le bilan (`bilan`) et sous le crossfader");
        }
        ["analyse" | "analyze"] => c.analyse_library(false),
        ["analyse" | "analyze", "tout" | "all" | "force"] => c.analyse_library(true),
        ["analyse" | "analyze", "stop" | "off"] => {
            c.analysing.store(false, Ordering::Relaxed);
            say("  analyse : arrêt demandé (le morceau en cours se termine)");
        }
        ["capture", w, rest @ ..] if deck_of(w).is_some() => {
            let d = deck_of(w).unwrap_or(0);
            let (mut bars, mut stem, mut to, mut bad) = (4u32, None, CaptureTo::Pad(None), false);
            let mut it = rest.iter();
            while let Some(x) = it.next() {
                match *x {
                    "pad" => match it.next().and_then(|n| n.parse::<usize>().ok()) {
                        Some(n @ 1..=8) => to = CaptureTo::Pad(Some(n - 1)),
                        _ => bad = true,
                    },
                    "set" | "dj" | "code" => to = CaptureTo::Set,
                    n if n.parse::<u32>().is_ok_and(|b| (1..=16).contains(&b)) => bars = n.parse().unwrap_or(4),
                    w => stem = Some(w),
                }
            }
            if bad {
                say("  usage : capture a [4] [voix|batterie|basse|melodie|acapella|instru] [pad 1..8|set]");
            } else {
                c.capture(d, bars, stem, to, shared);
            }
        }
        ["capture", ..] => say("  usage : capture a [4] [voix|batterie|basse|melodie|acapella|instru] [pad 1..8|set]"),
        ["mashup"] => c.mashup(None, None, shared),
        ["mashup", "off" | "stop" | "fin"] => c.mashup_off(),
        ["mashup", "?" | "idees" | "idées" | "ideas" | "suggest", rest @ ..] if rest.len() <= 1 => c.mashup_ideas(rest.first().and_then(|w| deck_of(w)), shared),
        ["mashup", a] => match deck_of(a) {
            Some(a) => c.mashup(Some(a), None, shared),
            None => say("  usage : mashup [a b] (la voix de A sur l'instru de B) | mashup ? | mashup off"),
        },
        ["mashup", a, b] => match (deck_of(a), deck_of(b)) {
            (Some(a), Some(b)) if a != b => c.mashup(Some(a), Some(b), shared),
            _ => say("  usage : mashup a b — la voix de A sur l'instru de B"),
        },
        ["clavier" | "keys" | "keyboard"] => c.keys_show(),
        ["clavier" | "keys" | "keyboard", "off"] => c.keys_off(),
        ["clavier" | "keys" | "keyboard", "port", p] => c.keys_open(Some(p)),
        ["clavier" | "keys" | "keyboard", "rec"] => c.keys_rec(4, shared),
        ["clavier" | "keys" | "keyboard", "rec", "off" | "stop" | "fin"] => c.keys_rec_off(),
        ["clavier" | "keys" | "keyboard", "rec", n] if n.parse::<u32>().is_ok_and(|n| (1..=16).contains(&n)) => c.keys_rec(n.parse().unwrap_or(4), shared),
        ["clavier" | "keys" | "keyboard", "efface" | "clear" | "annule"] => c.keys_clear(),
        ["clavier" | "keys" | "keyboard", "libre" | "free"] => c.keys_harm(crate::clavier::Harm::Libre, None, shared),
        ["clavier" | "keys" | "keyboard", "gamme" | "scale", k @ ..] if k.len() <= 1 => c.keys_harm(crate::clavier::Harm::Gamme, k.first().copied(), shared),
        ["clavier" | "keys" | "keyboard", "accords" | "chords", k @ ..] if k.len() <= 1 => c.keys_harm(crate::clavier::Harm::Accords, k.first().copied(), shared),
        ["clavier" | "keys" | "keyboard", w, track, rest @ ..] if deck_of(w).is_some() && rest.len() <= 1 => c.keys_arm(deck_of(w).unwrap_or(0), track, rest.first().copied()),
        ["clavier" | "keys" | "keyboard", ..] => say("  usage : clavier a lead [saw] | clavier rec [4] | clavier rec off | clavier efface | clavier port N | clavier off | clavier gamme [Am] | clavier accords | clavier libre"),
        ["accords" | "chords", w] if deck_of(w).is_some() => c.chords_show(deck_of(w).unwrap_or(0), shared),
        ["accords" | "chords", ..] => say("  usage : accords a (les accords justes sur le morceau de A)"),
        ["edit", w, rest @ ..] if deck_of(w).is_some() => c.edit_track(deck_of(w).unwrap_or(0), rest, shared),
        ["edit", ..] => say("  usage : edit a (ses sections) | edit a long | edit a court | edit a intro x2 | edit a break 0 | edit a 3 16 | edit a 1-16 1-16 17-96"),
        ["pontcode" | "pont-code" | "passerelle" | "bridge", rest @ ..] if rest.len() <= 3 => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<u32> = rest.iter().filter_map(|w| w.parse::<u32>().ok()).collect();
            if decks.len() + nums.len() != rest.len() || decks.len() > 2 || nums.len() > 1 {
                say("  usage : pontcode [a b] [16] — un set .dj écrit pour passer de A à B (batterie, basse, accords des deux)");
            } else {
                c.bridge(decks.first().copied(), decks.get(1).copied(), nums.first().copied().unwrap_or(16), shared);
            }
        }
        ["montee" | "montée" | "build" | "buildup", "off" | "stop"] => c.montee_stop(shared),
        ["montee" | "montée" | "build" | "buildup", rest @ ..] if rest.len() <= 2 => {
            let decks: Vec<usize> = rest.iter().filter_map(|w| deck_of(w)).collect();
            let nums: Vec<u32> = rest.iter().filter_map(|w| w.parse::<u32>().ok()).collect();
            if decks.len() + nums.len() != rest.len() || decks.len() > 1 || nums.len() > 1 {
                say("  usage : montee [a] [4] — une montée codée qui finit pile sur le prochain drop (montee off pour l'annuler)");
            } else {
                c.montee(decks.first().copied(), nums.first().copied().unwrap_or(4), shared);
            }
        }
        ["varie" | "variations" | "vary" | "morph" | "morphing", w, "verrou" | "verrouille" | "verrous" | "lock", names @ ..] if deck_of(w).is_some() => {
            c.track_lock(deck_of(w).unwrap_or(0), names, true);
        }
        ["varie" | "variations" | "vary" | "morph" | "morphing", w, "libre" | "libere" | "libère" | "unlock", names @ ..] if deck_of(w).is_some() => {
            c.track_lock(deck_of(w).unwrap_or(0), names, false);
        }
        ["varie" | "variations" | "vary", w, "off" | "stop" | "origine" | "origin"] if deck_of(w).is_some() => c.varie_stop(deck_of(w).unwrap_or(0), false),
        ["varie" | "variations" | "vary", w, "garde" | "keep"] if deck_of(w).is_some() => c.varie_stop(deck_of(w).unwrap_or(0), true),
        ["varie" | "variations" | "vary", w, rest @ ..] if deck_of(w).is_some() && rest.len() <= 3 => {
            let mut audace = 0.3f32;
            let mut every = 8u32;
            let mut ok = true;
            let mut i = 0;
            while i < rest.len() {
                match (rest[i], rest.get(i + 1).and_then(|n| n.parse::<u32>().ok())) {
                    ("toutes" | "every" | "chaque", Some(n)) => {
                        every = n;
                        i += 2;
                    }
                    (x, _) => {
                        match x.trim_end_matches('%').parse::<f32>() {
                            Ok(a) => audace = if a > 1.0 { a / 100.0 } else { a },
                            Err(_) => ok = false,
                        }
                        i += 1;
                    }
                }
            }
            if ok {
                c.varie(deck_of(w).unwrap_or(0), audace, every, shared);
            } else {
                say("  usage : varie c [0.3] [toutes 8] | varie c off | varie c garde");
            }
        }
        ["varie" | "variations" | "vary", ..] => say("  usage : varie c [0.3] [toutes 8] — le set varie tout seul autour de son code | varie c off (retour au code) | varie c garde (écrit la variation) | varie c verrou kick bass | varie c libre"),
        ["morph" | "morphing", "off" | "stop"] => c.morph_stop(),
        ["morph" | "morphing", w, to @ .., n] if deck_of(w).is_some() && !to.is_empty() && n.parse::<u32>().is_ok() => c.morph_start(deck_of(w).unwrap_or(0), &to.join(" "), n.parse().unwrap_or(8), shared),
        ["morph" | "morphing", w, to @ ..] if deck_of(w).is_some() && !to.is_empty() => c.morph_start(deck_of(w).unwrap_or(0), &to.join(" "), 8, shared),
        ["morph" | "morphing", ..] => say("  usage : morph c d [8] | morph c \"autre set.dj\" [8] — le set de C se transforme pas à pas | morph off"),
        ["diag" | "diagnostic"] => c.diag_say(shared),
        ["style"] => c.style_show(),
        ["style", "apprends" | "apprendre" | "learn", dir @ ..] => c.style_learn((!dir.is_empty()).then(|| dir.join(" ")).as_deref().map(|d| d.trim_matches('"'))),
        ["style", "on"] => c.style_set(true),
        ["style", "off"] => c.style_set(false),
        ["style", ..] => say("  usage : style (ce que Platine a appris) | style apprends [dossier des scripts .mix] | style on | style off"),
        ["transcris" | "transcrire" | "transcribe", w, rest @ ..] if rest.len() <= 1 => match (deck_of(w), rest.first().map_or(Some(4), |n| n.parse::<u32>().ok())) {
            (Some(d), Some(b)) => c.transcribe(d, b, shared),
            _ => say("  usage : transcris a [4] — batterie, basse, accords, mélodie et chant de la phrase en cours écrits en set .dj"),
        },
        ["stems"] => c.stems_show(shared),
        ["stems", "file" | "queue" | "prepare" | "prepa"] => c.stems_prepare_queue(),
        ["stems", "stop"] => c.stems_stop(),
        ["stems", "vider" | "clear"] => {
            if crate::stems::progress().is_some() {
                say("  stems : une séparation est en cours (`stems stop`, puis réessaie)");
            } else {
                match crate::stems::clear_cache() {
                    Ok(()) => say("  stems : cache vidé (les morceaux seront séparés à nouveau à la demande)"),
                    Err(e) => say(format!("  stems : {e}")),
                }
            }
        }
        ["stems", w] => match deck_of(w) {
            Some(d) => c.stems_deck(d, shared),
            None => say("  usage : stems [a|b|c|d|file|stop|vider]"),
        },
        ["achats"] => c.achats_show(),
        ["achats", "page" | "ouvrir" | "html"] => c.achats_page(),
        ["achats", "retire" | "ignore", n] if n.parse::<usize>().is_ok() => c.achats_ignore(n.parse().unwrap_or(0)),
        ["achats", "maj" | "sync"] => {
            c.achats_refresh();
            if crate::spotify::connected() {
                c.spotify_sync();
            }
            c.achats_show();
        }
        ["achats", "import"] | ["achats", "import", "?" | "status"] => c.import_status(),
        ["achats", "import", "on"] => c.import_on(true),
        ["achats", "import", "off"] => c.import_off(),
        ["achats", "import", path @ ..] if !path.is_empty() => c.import_now(Path::new(&path.join(" ").trim_matches('"'))),
        ["achats", ..] => say("  usage : achats | achats page | achats retire N | achats maj | achats import [on|off|?|CHEMIN]"),
        ["spotify", ..] => say("  usage : spotify | spotify import N|likes | spotify sync | spotify export | spotify live [prive|off] (connexion : `platine spotify login <client-id>` dans un terminal)"),
        ["list" | "liste"] => c.show_crates(None, shared),
        ["list" | "liste", "add" | "ajoute", name, what @ ..] => match list_target(&c, what, shared) {
            Some(p) => c.crate_add(name, &p),
            None => say("  usage : list add NOM [D | N] (morceau du deck D, ou n° de `find` / `suggest` ; par défaut celui qui joue)"),
        },
        ["list" | "liste", "new" | "nouvelle" | "cree" | "crée", name @ ..] if !name.is_empty() => c.crate_new(&name.join(" ")),
        ["list" | "liste", "del" | "retire", name, n] => match n.parse::<usize>().ok().and_then(|n| c.found.get(n.wrapping_sub(1)).cloned()) {
            Some(p) => c.crate_remove(name, &p),
            None => say("  usage : list del NOM N (n° affiché par `list NOM`)"),
        },
        ["list" | "liste", "smart" | "intelligente", name, "off"] => c.smart_remove(name),
        ["list" | "liste", "smart" | "intelligente", name, q @ ..] => {
            c.smart_new(name, &q.join(" "), shared);
        }
        ["list" | "liste", "smart" | "intelligente"] => say("  usage : list smart NOM recherche…   ex. `list smart warmup bpm:118-124 energie:1-3` · `list smart NOM off`"),
        ["list" | "liste", name] => c.show_crates(Some(name), shared),
        ["tags"] => c.show_tags(),
        ["tag", what, words @ ..] => match list_target(&c, &[what], shared) {
            Some(p) => c.tag_cmd(&p, words),
            None => say("  usage : tag N mot… | tag D mot…  (N : n° de `find` ; D : deck ; `-mot` retire) — ex. `tag 3 peak vocal`"),
        },
        ["tempo", what, how] => match list_target(&c, &[what], shared) {
            Some(p) => {
                c.fix_tempo(&p, how);
            }
            None => say("  usage : tempo N x2 | tempo N /2 | tempo N 127.5  (N : n° de `find` ; ou la lettre d'un deck)"),
        },
        ["tempo", ..] => say("  usage : tempo N x2 | tempo N /2 | tempo N 127.5  (N : n° de `find` ; ou la lettre d'un deck)"),
        ["doublons" | "doublon"] => c.show_duplicates(),
        ["douteux"] => c.show_doubts(),
        ["biblio" | "bibliotheque" | "bibliothèque"] => c.show_library(),
        ["restore" | "reprendre"] => match c.restorable.take() {
            Some(t) => c.restore_session(&t),
            None => say("  pas de session interrompue à reprendre"),
        },
        ["restore" | "reprendre", "no" | "non"] => {
            c.restorable = None;
            say("  session précédente oubliée");
        }
        ["autogain", "on"] => c.set_autogain(true),
        ["autogain", "off"] => c.set_autogain(false),
        ["decks" | "d"] => c.list_decks(shared),
        ["master", "off"] => c.set_leader(None),
        ["follow"] => {
            if c.has_input {
                c.follow = true;
                say("  le tempo et la phase de Platine suivent l'entrée audio (nouvelle mesure toutes les 2 s) — `follow off`");
            } else {
                say("  pas d'entrée audio : relance avec --input <entrée> (voir `platine devices`)");
            }
        }
        ["follow", "off"] => {
            c.follow = false;
            say("  follow coupé : le tempo reste où il est");
        }
        ["link"] => c.enable_link(shared),
        ["link", "off"] => c.disable_link(),
        ["bpm", ..] if c.external => say("  le tempo suit l'horloge MIDI externe"),
        ["bpm", v] | ["bpm", v, _] => match (num(v), parts.get(2).map(|b| num(b))) {
            (Some(b), None) => send(Cmd::Bpm { bpm: b, bars: 0.0 }),
            (Some(b), Some(Some(bars))) => {
                send(Cmd::Bpm { bpm: b, bars });
                say(format!("  rampe vers {b} bpm sur {bars} mesure(s)"));
            }
            _ => say("  usage : bpm 128 [mesures]"),
        },
        ["filter" | "f", "off"] => c.set_filter(0.0),
        ["filter" | "f", v] => match num(v) {
            Some(x) => c.set_filter(x),
            None => say("  usage : filter -1..1"),
        },
        ["back" | "undo" | "b"] => c.travel(-1),
        ["fwd" | "redo"] => c.travel(1),
        ["back" | "undo" | "b", n] | ["fwd" | "redo", n] => match n.parse::<i64>() {
            Ok(k) if k > 0 => c.travel(if matches!(parts[0], "fwd" | "redo") { k } else { -k }),
            _ => say("  usage : back 2"),
        },
        ["history" | "h"] => c.list_history(),
        ["xf" | "crossfader" | "x", v] | ["xf" | "crossfader" | "x", v, _] => {
            let bars = match parts.get(2) {
                None => Some(0.0),
                Some(b) => num(b).filter(|b| *b >= 0.0),
            };
            let to = match *v {
                "a" | "A" => Some(0.0),
                "b" | "B" => Some(1.0),
                "mid" | "centre" | "center" => Some(0.5),
                v => num(v).filter(|x| (0.0..=1.0).contains(x)),
            };
            match (to, bars) {
                (Some(to), Some(bars)) => {
                    if !c.dual() {
                        say("  (un seul deck chargé : il joue toujours à fond — `load b fichier.dj`)");
                    }
                    c.set_xf(to, bars);
                    if bars > 0.0 {
                        say(format!("  fondu vers {to:.2} sur {bars} mesure(s)"));
                    }
                }
                _ => say("  usage : xf 0..1 | xf a|b [mesures]"),
            }
        }
        [verb @ ("load" | "load!"), deck, file @ ..] if !file.is_empty() => match deck_index(deck) {
            Some(d) if file == ["input"] || file == ["entree"] => c.load_input(d),
            Some(d) => {
                let file = file.join(" ");
                let mut p = PathBuf::from(file.trim_matches('"'));
                // Numéro d'un résultat de `find`.
                if let Ok(n) = file.parse::<usize>()
                    && (1..=c.found.len()).contains(&n)
                {
                    p = c.found[n - 1].clone();
                }
                // Chemin relatif : d'abord à côté du fichier du deck A, sinon le dossier courant.
                if p.is_relative()
                    && let Some(dir) = c.decks[0].as_ref().and_then(|d| d.path.parent())
                    && dir.join(&p).exists()
                {
                    p = dir.join(&p);
                }
                // Ni fichier ni numéro : le nom d'un set tout fait (`load b jungle`), même mal tapé
                // (`jungel` : l'erreur propose alors le bon nom).
                let bare = !p.exists() && p.extension().is_none();
                let style = bare && (crate::catalogue::find(&file).is_some() || !crate::lang::did_you_mean(&file, crate::catalogue::names()).is_empty());
                let res = if style { c.load_style(d, &file, shared, *verb == "load!").map(|_| ()) } else { c.load_checked(d, &p, shared, *verb == "load!") };
                if let Err(e) = res {
                    let hint = if bare && !style { " — `sets` liste les sets tout faits" } else { "" };
                    say(format!("  ✗ {e}{hint}"));
                }
            }
            None => say("  usage : load a|b|c|d fichier.dj | morceau.mp3 | jungle (set tout fait : `sets`) | N (résultat de find) | input"),
        },
        ["sets" | "styles"] => {
            say(format!("  sets tout faits — `load b NOM` en pose un sur un deck (écrit dans {}) :", crate::catalogue::shown(&c.sets_dir())));
            for l in crate::catalogue::listing().lines() {
                say(format!("  {l}"));
            }
        }
        ["scene"] => {
            let names = c.scene_names();
            if names.is_empty() {
                say("  aucune scène : écris par ex. « scene drop kick hats bass » dans le set");
            } else {
                say(format!("  scènes : {}   (scene NOM, scene all)", names.join(" ")));
            }
        }
        ["scene", name] => c.scene(name),
        ["cue", what] => c.cue(what),
        ["suivant" | "next"] => c.step_file(1),
        ["precedent" | "précédent" | "prev"] => c.step_file(-1),
        ["eject", deck] => match deck_index(deck) {
            Some(d) => c.eject(d),
            None => say("  usage : eject a|b|c|d"),
        },
        ["tap" | "t"] => c.tap(shared),
        ["nudge" | "n", v] => match num(v) {
            Some(ms) if ms.abs() <= 500.0 => c.nudge(ms, shared),
            _ => say("  usage : nudge -500..500 (ms)"),
        },
        ["eq", "reset"] => {
            for b in 0..3 {
                c.set_eq(b, 1.0);
            }
        }
        ["eq", band, v] => match (band_index(band), num(v)) {
            (Some(b), Some(g)) => c.set_eq(b, g),
            _ => say("  usage : eq low|mid|high 0..1.5"),
        },
        ["kill", band] => match band_index(band) {
            Some(b) => c.toggle_kill(b),
            None => say("  usage : kill low|mid|high"),
        },
        ["unmute", "all"] => {
            for n in c.mutes.clone() {
                c.set_mute(&n, false);
            }
        }
        ["mute", names @ ..] | ["unmute", names @ ..] if !names.is_empty() => {
            let on = parts[0] == "mute";
            for n in names {
                if c.known(n) {
                    c.set_mute(n, on);
                }
            }
        }
        ["fader", name, v] => match num(v) {
            Some(g) if c.known(name) => c.set_fader(name, g),
            Some(_) => {}
            None => say("  usage : fader PISTE 0..1"),
        },
        ["midi", "monitor"] => {
            c.monitor = !c.monitor;
            say(if c.monitor { "  moniteur MIDI activé" } else { "  moniteur MIDI coupé" });
        }
        ["solo", name] => {
            if c.known(name) {
                c.solo = Some(name.to_string());
                send(Cmd::Solo(Some(name_hash(name))));
            }
        }
        ["unsolo"] => {
            c.solo = None;
            send(Cmd::Solo(None));
        }
        ["stop"] => send(Cmd::Play(false)),
        ["play" | "start"] => send(Cmd::Play(true)),
        ["reload" | "r"] => {
            c.rescan();
            c.reload(true);
        }
        ["status" | "s"] => {
            let pos = shared.pos_now();
            let state = if shared.playing.load(Ordering::Relaxed) { "▶" } else { "■" };
            say(format!(
                "  {state} mesure {} temps {} · {:.1} bpm · filtre {:+.2}{}",
                pos.floor() as i64 + 1,
                (pos.fract() * 4.0).floor() as i64 + 1,
                shared.bpm(),
                c.filter,
                if c.dual() { format!(" · crossfader {:.2}", shared.xf()) } else { String::new() }
            ));
            let lim = shared.take_limiter_db();
            say(format!(
                "  charge audio {:.0} % · {} voix · limiteur {}",
                shared.take_cpu() * 100.0,
                shared.voices.load(Ordering::Relaxed),
                if lim < 0.05 { "au repos".to_string() } else { format!("-{lim:.1} dB") }
            ));
            let list: Vec<String> = c
                .tracks
                .iter()
                .map(|t| {
                    if c.mutes.contains(&t.name) {
                        format!("({})", t.name)
                    } else if c.solo.as_ref() == Some(&t.name) {
                        format!("[{}]", t.name)
                    } else {
                        t.name.clone()
                    }
                })
                .collect();
            say(format!("  pistes : {}   ((x) = mute, [x] = solo)", list.join(" ")));
        }
        [cmd, ..] => {
            const CMDS: [&str; 132] = [
                "quit", "help", "bpm", "filter", "back", "undo", "fwd", "redo", "history", "tap", "nudge", "eq", "kill", "mute", "unmute", "fader",
                "midi", "solo", "unsolo", "stop", "play", "reload", "status", "xf", "load", "eject", "crossfader", "scene", "cue", "suivant", "precedent",
                "vol", "assign", "pause", "cp", "hot", "loop", "jump", "sync", "pitch", "seek", "grid", "master", "decks", "follow", "link", "learn", "skip", "cuepoint", "key", "keylock", "gain", "autogain", "music", "find", "load!", "loopsize", "jumpsize", "echo", "echoout", "brake", "cuemix", "cuevol", "tracklist", "restore", "suggest", "list", "slip", "roll", "repeat", "freeze", "reverse", "stutter", "quantize", "fx", "spinback", "pad", "pads", "padvol", "mix", "automix", "mixbars", "spotify", "struct", "sample", "rec", "now", "cues", "autocue", "bilan", "demandes", "effet", "sortie", "casque", "note", "energie", "transition", "tr", "file", "plan", "ecran", "pilote", "achats", "analyse", "coach", "publier", "stems", "stem", "capture", "mashup", "transcris", "edit", "clavier", "script", "accords", "pontcode", "essai", "montee", "varie", "morph", "style", "diag", "instant", "rappel", "macro", "tag", "tags", "doublons", "douteux", "biblio", "controleur", "tempo",
            ];
            match lang::suggest(cmd, CMDS) {
                Some(c) => say(format!("  commande inconnue '{cmd}' — tu voulais dire « {c} » ? (ou mauvais arguments : 'help')")),
                _ => say("  commande inconnue ou mauvais arguments — tape 'help'"),
            }
        }
    }
    false
}
