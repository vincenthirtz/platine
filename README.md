# Platine — DJ live coding en Rust

Tu écris ton set dans un fichier texte `.dj` avec ton éditeur, tu sauvegardes, et la musique change **au début de la mesure suivante**, sans jamais décrocher du tempo. Une erreur de frappe ? Elle s'affiche (avec une suggestion : « tu voulais dire « kick » ? ») et l'ancien code continue de jouer.

Et pour mixer, Platine sait aussi :
- jouer **tes morceaux** (MP3, FLAC, WAV…) calés au tempo ;
- prendre ta **platine vinyle** par l'entrée audio ;
- se piloter avec **ton contrôleur DJ** ;
- se synchroniser avec **Rekordbox, Traktor, Serato ou Ableton** par Ableton Link.

Voir [Mixer avec Platine](#mixer-avec-platine).

```
kick  "bd*4"                       gain 1.1
hats  "[~ hh]*4"                   gain 0.5 cut 1
bass  saw "c2(3,8) <eb2 g1>(2,8,3)" lpf 280 res 0.75 env 0.6 duck kick 0.8
```

## Démarrer

```powershell
cargo install --path .                    # installe la commande `platine` (dans ~/.cargo/bin)
platine tuto                              # première fois : tutoriel en 8 leçons
platine new monset.dj --style techno      # set de départ (+ samples de démo dans samples/)
platine monset.dj                         # joue + recharge à chaque Ctrl+S
```

### Sets tout faits

Platine est livré avec **36 sets prêts à jouer**. Chacun est commenté et, sauf `demarrage`, se joue en scènes (`scene intro`, `scene drop`…, listées en tête du fichier). `platine styles` (ou `sets` dans la console) les présente un par un, avec leur tempo.

| Famille | Sets |
|---|---|
| Pour commencer | `demarrage` |
| House et disco | `house`, `deephouse`, `techhouse`, `acidhouse`, `disco`, `funk`, `progressive`, `afro`, `amapiano`, `latin` |
| Techno et trance | `techno`, `minimal`, `acidtechno`, `industriel`, `dubtechno`, `electro`, `trance`, `psytrance`, `eurodance`, `hardcore` |
| Breaks et basses | `dnb`, `jungle`, `breakbeat`, `garage` (UK 2-step), `dubstep`, `footwork` |
| Hip-hop et tempos lents | `hiphop`, `trap`, `reggaeton`, `triphop`, `dub`, `lofi` |
| Ambiances | `ambient`, `synthwave`, `idm` |

Pour en poser un sur un deck pendant que ça joue, quatre façons :
- le bouton **SETS** en tête de chaque deck (ou **POSER UN SET TOUT FAIT** sur un deck vide) : un menu par famille, puis « Tes sets », les fichiers `.dj` de ton dossier ;
- l'onglet **SETS** de la bibliothèque : glisse un set sur un deck, double-clique pour le poser sur le deck actif, ou clic droit pour choisir le deck. Quand le panneau est grand, chaque set a sa ligne de présentation et ses boutons A B C D ;
- la console : `load b jungle` ;
- avant de lancer : `platine new monset.dj --style jungle`.

Le set entre sur la prochaine mesure, **au tempo qui joue déjà** : le tempo écrit dans le set est affiché à côté de son nom, et `bpm 165` y va. Si rien d'autre n'est chargé, c'est son tempo qui s'installe. Son fichier est écrit à côté de tes sets (`jungle.dj`, avec les samples de démo dans `samples/`), et c'est ce fichier que tu retouches ensuite. Rien n'est jamais écrasé : si `jungle.dj` existe déjà, il est repris tel quel, avec tes retouches ; s'il joue déjà sur un autre deck, une copie neuve `jungle 2.dj` est créée.

Les samples de démo : `brk` est un break d'une mesure à 120 bpm (2 secondes), `stab` un accord de do mineur 7 (à transposer avec `speed` dans une autre tonalité).

### Tutoriel

`platine tuto` crée un dossier `platine-tuto/` avec 8 leçons et lance la première :
1. premier son ;
2. batterie ;
3. rythmes ;
4. basse ;
5. accords et arpèges ;
6. effets ;
7. samples ;
8. jeu en live.

Chaque leçon joue tout de suite et se termine par des exercices « À toi ». Dans Platine, `suivant` passe à la leçon d'après et `precedent` revient en arrière. Tes modifications sont gardées : relancer `platine tuto` n'écrase rien.

Ouvre `monset.dj` dans VS Code à côté du terminal, et retire les `//` devant une piste pour la faire entrer. Pour désinstaller : `cargo uninstall platine`.

| Commande | Rôle |
|---|---|
| `platine live a.dj [b.mp3] [options]` | joue en live (fenêtre graphique, ou `--tui` dans le terminal) ; le 2e fichier (set ou morceau) va sur le deck B |
| `platine render set.dj -o x.wav --bars 16` | rendu hors-ligne ; `--stems` une piste par fichier, `--scene drop` une seule scène, `--normalize` crête à -1 dBFS |
| `platine check set.dj` | vérifie le code sans jouer (erreurs et remarques) ; `--json --stdin` pour les éditeurs |
| `platine new set.dj --style house` | crée un set à partir d'un [set tout fait](#sets-tout-faits), avec les samples de démo `brk` et `stab` |
| `platine styles` | liste les 36 sets tout faits, par famille, avec leur tempo |
| `platine tuto [dossier]` | tutoriel en 8 leçons |
| `platine devices` / `platine midi` | liste les sorties et entrées audio / les ports MIDI |

Options de `live` : `--rec sortie.wav` (enregistre le set), `--device n`, `--midi-out <port>`, `--midi-in <port>`, `--midi-ctl <port>` (contrôleur), `--midi-led <port>` (LED du contrôleur, si sa sortie a un autre nom), `--cue <sortie>` (casque de pré-écoute), `--midi-offset <ms>`, `--tui` (interface dans le terminal au lieu de la fenêtre), `--plain` (console texte simple, utile pour les scripts), `--input <entrée>` (platine vinyle, micro… ; `pc` = ce que joue le PC), `--link` (Ableton Link), `--map <fichier>` (affectations du contrôleur).

### Fenêtre graphique

`platine live` ouvre une fenêtre de mixage avec de vrais boutons, à la souris :

- **en haut** : l'[espace de travail](#espaces-de-travail), tempo maître et TAP, vumètre et limiteur du master, **charge audio** (CPU %, ⚠ en rouge si un incident vient d'arriver : clic pour le [diagnostic audio](#diagnostic-audio)), Link, puis BILAN, ⚙ RÉGLAGES, ? (raccourcis), SPOTIFY LIVE, [ÉCRAN](#écran-public), [PILOTE](#pilote-automatique--platine-mixe-seule), DEMANDES et ⏺ REC ;
- **formes d'onde** des deux decks affichés : vue entière (clic pour se déplacer, sections intro/drop/break en couleur) et vue défilante avec la grille, les cues et les hot cues, en trois couches (basses en rouge, médiums en ambre, aigus en bleu). La molette règle sa largeur (2 à 64 temps, la même pour les deux decks : calés, leurs grilles coïncident). Glisse-la : en mode **VINYL** (par défaut) tu scratches, le son suit ta main ; mode coupé, à l'arrêt elle déplace la lecture au temps près et en lecture elle pousse ou retient le morceau (pitch bend) ;
- **deux decks** (A ou C à gauche, B ou D à droite) : tempo et écart de pitch, tonalité Camelot (verte si elle se mixe avec ce qui joue, rouge sinon), temps restant, calage de phase sur le maître, disque qui tourne (en VINYL, attrape-le pour **scratcher** : le son suit ta main, et il repart quand tu le lâches ; VINYL coupé, il pousse, retient ou déplace), GRILLE (corriger le tempo et le premier temps), CUE, ▶, SYNC, KEYLOCK, KEY SYNC, SLIP, sauts, MIX (transition automatique), fader de pitch ±8 % ;
- **8 pads** par deck, en plusieurs modes : HOT CUE (clic : saute ou pose, clic droit : efface ; les cues automatiques sont en bleu-vert), LOOP (¼ à 32 temps, ½ et ×2), ROLL (tant que le pad est enfoncé), REPEAT ([beat repeat, freeze, reverse et stutter](#beat-repeat-freeze-et-stutter)), FX (gate, flanger, écho, écho out, brake, spinback, filtre, kill basses) ;
- **table de mixage** : gain, EQ 3 bandes (clic sur le nom : kill), filtre, 🎧 pré-écoute, vumètre et fader de volume par deck, crossfader, [transitions en un geste](#transitions-en-un-geste) et filtre master. Double-clic sur un bouton rotatif : retour au neutre ;
- **bibliothèque** (redimensionnable), en dix onglets :
  - MORCEAUX : recherche, tris (nom, tempo, tonalité, note, énergie, suggestions), Suggestions (★★★ : ce qui se mixe le mieux après le morceau en cours), notes et énergie de chaque morceau, tes listes à gauche. Glisse un morceau sur un deck ou sa forme d'onde, double-clique pour le charger sur un deck libre, clic droit pour choisir le deck, l'ajouter à une liste ou le noter. Le morceau sélectionné a sa barre de **préparation** : étoiles et énergie à cliquer, « + liste », « Retirer de la liste » ;
  - FILE : la [file d'attente de la soirée](#file-dattente-de-la-soirée) : glisser pour réordonner, ORDONNER, CHARGER LE SUIVANT, chargement auto, [PLANIFIER…](#planifier-la-soirée) ;
  - PILOTE : le [pilote automatique](#pilote-automatique--platine-mixe-seule) : marche, style, animations, le suivant et la transition prévus, MAINTENANT, +8 MESURES, AUTRE, et le journal de ses décisions ;
  - SPOTIFY : tes playlists (Importer en fait une liste Platine, Voir l'ouvre), titres likés, synchro, export de la soirée et playlist de la soirée en direct avec son QR code. Pas encore connecté : colle le Client ID de ton appli et clique Se connecter ;
  - DEMANDES : ouvre ou ferme la page du public ; les demandes, les plus votées d'abord, avec → A / → B pour charger celle qui est dans ta bibliothèque, ✓ (jouée), × (retirée) et le QR code à montrer ;
  - SAMPLER : les 8 pads (clic : joue, une boucle se lance et s'arrête) ; clic droit : enregistrer 1 à 8 mesures du master, corne de brume, sirène, le morceau sélectionné (coup unique ou boucle), vider ; un morceau glissé sur un pad devient son son ;
  - SETS : les [sets tout faits](#sets-tout-faits) et tes fichiers `.dj`, à glisser sur un deck ;
  - ACHATS : la [liste d'achats](#liste-dachats-et-import-automatique), avec ses liens Bandcamp et Beatport ;
  - TIMELINE : la [timeline du mix](#timeline-du-mix), à relire et à retoucher ;
  - EFFETS : le rack du master (écho, reverb, phaser, flanger, filtre balayé) : bouton, dosage et durée en temps pour chacun, « Tout couper ». Ctrl+1 … 5 au clavier ; quand un effet tourne, une pastille « FX » le rappelle en haut ;
- **journal et ligne de commande** en bas : toutes les commandes de Platine y marchent (`help`), ↑ / ↓ pour l'historique. Tant que le journal garde des erreurs, la pastille rouge **copier ✗ 3**, à droite de la saisie, les met toutes dans le presse-papiers, précédées de la version de Platine : prêt à coller dans un message. Clic droit sur une ligne : « Copier cette ligne », « Copier les erreurs », « Copier tout le journal ».
- **bandeau d'erreur** : une erreur du journal (ligne « ✗ » : fichier introuvable, deck qui joue, code refusé…) s'affiche aussi en rouge sous la barre du haut, le temps de la lire (5 à 12 secondes selon sa longueur). La souris dessus le retient, × le ferme. La même erreur qui revient ne fait qu'un bandeau, compté (×2) ; il y en a trois au plus, le reste est annoncé (« + 2 autres erreurs dans le journal »). Chaque bandeau a un bouton **copier** pour emporter son texte. Les remarques (« ⚠ ») restent dans le journal, et l'écran du public ne montre jamais le bandeau. L'erreur d'un deck `.dj` et celle de l'éditeur de code se copient par clic droit.

**Le tempo se règle sur le chiffre**, en haut (la soirée) comme sur chaque deck :
- glisse-le vers le haut ou le bas : 0,05 bpm par pixel, Maj pour 0,01 ;
- molette : ±0,1 bpm, Ctrl+molette : ±1 ;
- double-clic : tape la valeur (`128`, `127,5`), Entrée pour valider, Échap pour annuler ;
- clic droit : arrondit au bpm entier.

Sur un deck synchronisé, c'est le tempo de la soirée qui change (un morceau joué à moitié tempo garde son rapport). Sur un deck libre, c'est son pitch (±50 %). Si un deck meneur joue au pitch, le chiffre du haut règle ce deck, puisque la soirée le suit. Sous horloge MIDI externe, le tempo n'est pas réglable.

Les decks d'un set `.dj` montrent ses versions, ses **scènes** (clic : la scène entre à la prochaine mesure ; « tout » rétablit les pistes du deck), ses pistes (clic : coupe / rétablit) et l'erreur s'il y en a une ; **✎ CODE** ouvre son code dans la fenêtre : coloré, numéros de ligne, vérifié pendant que tu tapes (la ligne fautive en rouge ; clic sur l'erreur pour y aller), enregistré avec Ctrl+S, et il entre à la prochaine mesure. **Ctrl+F** (ou 🔍) cherche — Entrée / Maj+Entrée pour la suivante / précédente — et remplace (une ou toutes, Ctrl+Z pour revenir). Fermer avec des modifications non enregistrées demande d'abord (enregistrer, jeter ou continuer) ; si le set quitte le deck pendant que tu modifies, l'éditeur reste ouvert pour que tu puisses enregistrer. **▦ PAS** ouvre le séquenceur : chaque piste au motif simple (`bd*4`, `~ cp ~ cp`, `c2 ~ eb2 ~`…) devient une grille de 16 pas à cliquer, avec le pas qui joue en surbrillance ; le motif est réécrit dans le fichier. Les motifs avancés (crochets, alternances, euclidiens) restent à modifier dans le code. Si le fichier change ailleurs (VS Code…), l'éditeur le reprend, ou te demande quelle version garder si tu l'avais modifié. Une entrée audio a son bouton FOLLOW.

En haut du séquenceur, tu choisis où vont tes modifications :

- **SUR LE SET** : le set qui joue change à la prochaine mesure (le public l'entend tout de suite).
- **NOUVEAU SET** : au premier coup posé, Platine copie le set à côté de l'original (« monset (copie).dj ») et le charge sur un deck libre. Les coups suivants modifient cette copie, et le set qui joue ne bouge pas. Si l'original est d'un côté du crossfader, la copie va de l'autre côté : tu la prépares au casque, puis tu l'amènes au crossfader. Sinon, elle part avec son volume à 0 et tu montes son fader. Il faut un deck libre ; la copie suivante est numérotée (« copie 2 »).

Le bouton **✱ VARIE** fait varier le set tout seul (voir [Variations génératives](#variations-génératives)), et **⌨ VIRTUEL** ouvre le [clavier virtuel](#clavier-virtuel).

Le **deck actif** (cadre lumineux) reçoit le clavier : clique sur un deck, ou Alt+← / Alt+→. Espace : lecture / pause ; 1 … 8 (rangée du haut, aussi en AZERTY sans Maj) : hot cues ; ← / → : filtre master. Les raccourcis du mode terminal marchent aussi (Alt+P, Alt+C, Alt+S, Alt+L, Alt+R tenu pour un roll, Maj+F1…F8, Ctrl+F1…F8 pour les pads, F3, F6-F8, F9/F10, PgPréc/PgSuiv…). **F1** (ou le bouton ?) affiche la liste complète, et chaque touche se change : voir [Raccourcis à ta main](#raccourcis-à-ta-main).

**⚙ Réglages** : dossier de musique, **sorties audio** (salle et casque, changées en direct sans couper la musique, et retenues), casque (dosage, volume, split), gain et cues automatiques, quantize, automix, longueur des transitions MIX et des sauts, formes d'onde, apprentissage du contrôleur, moniteur MIDI, Ableton Link, page « en ce moment ».

La fenêtre retient sa taille, sa position, la hauteur de la bibliothèque, l'onglet ouvert, les decks affichés, le zoom, le mode VINYL et le mode des pads (`%APPDATA%\Platine`).

### Espaces de travail

La liste en haut à gauche (ou `Alt+1` … `Alt+5`) range la même Platine pour ce que tu fais. Rien ne s'arrête quand tu changes d'espace : le son, les decks et la console restent les mêmes.

| | |
|---|---|
| PERFORMANCE DJ (`Alt+1`) | la fenêtre habituelle : formes d'onde, decks, table de mixage, bibliothèque |
| LIVE CODING (`Alt+2`) | l'éditeur de code à la place des ondes, des decks et de la bibliothèque, le journal agrandi ; il s'ouvre sur le set du deck actif |
| HYBRIDE (`Alt+3`) | les decks et la table de mixage, l'éditeur ancré à droite (sa largeur se règle à la souris). Si la fenêtre est étroite, seul le deck actif reste affiché à côté de la table de mixage |
| PRÉPARATION (`Alt+4`) | la bibliothèque en grand (notes, tags, listes), les decks toujours là pour caler |
| ANALYSE (`Alt+5`) | la [timeline du mix](#timeline-du-mix) en grand, le [diagnostic audio](#diagnostic-audio) ouvert |

L'espace choisi est retenu d'une fois sur l'autre. Dans PRÉPARATION et ANALYSE, la hauteur de la bibliothèque se règle à la souris, comme ailleurs.

**Tes dispositions.** « ✎ Personnaliser… », en bas de la même liste, ouvre une petite fenêtre qui règle ce que montre Platine : formes d'onde ou non, decks ou non, bibliothèque cachée, normale ou en grand, éditeur flottant, ancré à droite ou à la place des decks, hauteur de la console de commandes. Donne un nom et clique **GARDER** : la disposition (avec l'onglet du bas ouvert à ce moment-là) s'ajoute à la liste, sous les cinq espaces. `Alt+6` … `Alt+9` appellent les quatre premières. REVENIR retrouve l'espace de travail, ✕ supprime une disposition. Douze au plus ; elles sont dans `%LOCALAPPDATA%\platine\dispositions.txt`, une ligne chacune (`soirée = ondes:oui decks:oui biblio:grande editeur:droite console:160 onglet:timeline`), et la dernière en service revient au lancement. Un espace réglé à la main sans être gardé porte une étoile (`HYBRIDE *`).

### Raccourcis à ta main

Les touches de la fenêtre viennent d'une seule table : c'est elle qui lit le clavier et c'est elle qui écrit l'aide (**F1**), donc l'aide dit toujours ce que les touches font vraiment. Pour en changer, clique « ✏ raccourcis.txt » dans l'aide : Platine crée `%LOCALAPPDATA%\platine\raccourcis.txt`, où chaque action est déjà écrite en commentaire avec sa touche d'origine.

```
lecture = Espace, Ctrl+P        # deux touches pour la même action
tap = aucun                     # plus de raccourci pour TAP
hot* = *, Maj+F*                # une famille : « * » vaut le numéro (1 … 8)
hot3 = Q                        # un seul membre de la famille
> mix {deck} 16 = Ctrl+J        # une commande de la console sur une touche ; {deck} : le deck actif
```

- Une touche prise par une ligne est retirée à l'action qui l'avait : pas de touche qui ferait deux choses.
- Les touches s'écrivent en français (`Espace`, `Échap`, `Entrée`, `PgPréc`, `←`…), avec `Ctrl`, `Alt`, `Maj` devant. `Ctrl+Alt` est refusé : c'est AltGr.
- **F5** (ou « ⟳ Relire » dans l'aide) relit le fichier sans relancer. Une ligne mal écrite est signalée en rouge dans l'aide et dans le journal, et le reste du fichier s'applique.
- Pendant qu'on tape dans un champ, seuls marchent Alt+touche, F1 … F12, Ctrl+chiffre, PgPréc et PgSuiv.
- `platine raccourcis` affiche les touches en vigueur dans le terminal, et ce qui cloche dans le fichier.

L'interface du terminal (`--tui`) garde ses touches fixes.

### Interface du terminal (`--tui`)

```
╭ PLATINE — A set.dj · B suite.dj ─────────────────────────────────────────────────╮
│ ▶ mesure   12  □ □ ■ □     124.0 bpm    filtre ───────●──┼─── passe-bas -0.35   EQ B✕ M  A │
│ A ●───────┼──────── B  ·  CPU   6% · 14 voix · limiteur -1.2 dB  ·  v3/3 · sortie : …    │
╰──────────────────────────────────────────────────────────────────────────────────╯
╭ pistes ──────────────────────────────────────────────────────────────────────────╮
│1 kick        perc     ● ■··· ■··· ■··· ■···  ████████████████·····   -3.1 dB      │
│2 hats        perc     ○ ···· ■··· ···· ■···  ·····················      -∞  MUTE │
│  ── deck B · suite.dj ──                                                         │
│3 b.lead      pluck    ○ ■·■· ··■· ■··· ··■·  ██████████···········  -14.0 dB CASQUE │
│  master    L ██████████████····  R █████████████·····                            │
╰──────────────────────────────────────────────────────────────────────────────────╯
╭ journal ─ (rechargements, erreurs, remarques ⚠) ─╮   ╭ commande ─╮
```

Chaque piste montre la **grille** de la mesure en cours : 16 cases (une par double-croche), avec la tête de lecture surlignée. Elle s'affiche si la fenêtre est assez large.

La deuxième ligne surveille la santé du moteur. **CPU** est la part du temps audio utilisée : au-delà de 70 %, risque de craquements. Viennent ensuite le nombre de voix actives, puis la réduction du limiteur. Si le limiteur travaille beaucoup, baisse `master` ou les `gain`.

| Raccourci | Action |
|---|---|
| `Alt+1` … `Alt+9` | mute / démute la piste N |
| `←` / `→` | filtre DJ (pas de 0.05) ; `Échap` le remet au neutre (ou efface la saisie) |
| `F6` `F7` `F8` | kill basses / médiums / aigus (isolateur) |
| `PgPréc` / `PgSuiv` | crossfader ∓0.1 ; `Début` / `Fin` : tout A / tout B |
| `F3` | tap tempo |
| `F9` / `F10` | nudge -5 / +5 ms |
| `↑` / `↓` | historique des commandes |
| `Tab` | ouvre / ferme la bibliothèque (voir « Ta bibliothèque ») |
| `F1` aide · `F2` play/stop · `F5` recharger · `Ctrl+C` quitter | |

Les raccourcis des morceaux (Alt+P, Alt+C…) sont décrits dans « Mixer au clavier ». `Alt+1` … `Alt+9` marchent aussi en AZERTY, sans Maj (`Alt+&`, `Alt+é`…).

### Commandes (interface ou `--plain`)

| | |
|---|---|
| `bpm 130` / `bpm 130 8` | tempo immédiat / rampe sur 8 mesures |
| `tap` (`t`) | tap tempo : dès 4 frappes, fixe le tempo **et** cale les temps sur tes frappes |
| `nudge 10` / `nudge -10` (`n`) | pousse / retient la lecture de N ms, sans toucher au tempo (caler à l'oreille) |
| `filter -0.5` (`f`) | filtre DJ : négatif = passe-bas, positif = passe-haut, `0` = neutre |
| `kill low` / `eq mid 0.5` / `eq reset` | isolateur 3 bandes (basses < 250 Hz < médiums < 2,5 kHz < aigus), 0 … 1.5 |
| `mute kick b.hats` / `unmute all` | coupe / rétablit des pistes (survit aux rechargements) |
| `fader bass 0.6` | volume de live d'une piste (0 … 1) |
| `solo bass` / `unsolo` | n'écoute qu'une piste |
| `load b suite.dj` / `eject b` | charge / retire un fichier sur un deck |
| `sets` / `load b jungle` | liste les [sets tout faits](#sets-tout-faits) / en pose un sur un deck |
| `xf 0.3` / `xf b 16` | crossfader : position (0 = A, 1 = B) / fondu automatique vers B en 16 mesures |
| `back` / `fwd` / `history` (`h`) | revient à une version précédente du set (voir plus bas) |
| `scene drop` / `scene all` / `scene` | lance une scène à la mesure suivante / toutes les pistes / liste |
| `cue b` / `cue kick` / `cue off` | pré-écoute au casque (avec `--cue`) ; refaire la même commande coupe |
| `sortie` / `sortie 2` / `sortie défaut` | liste les sorties audio / envoie la salle sur la sortie 2 (numéro ou nom), en direct / revient à celle de Windows |
| `casque 3` / `casque off` | casque de pré-écoute sur la sortie 3 / plus de casque ; les deux choix sont retenus pour les prochains lancements |
| `effet echo` / `effet echo 0.6 1/2` / `effet off` | rack du master : bascule un effet / dosage et durée en temps / tout couper (voir « Rack d'effets du master ») |
| `suivant` / `precedent` | charge le fichier `.dj` suivant / précédent du dossier (tutoriel, morceaux numérotés) |
| `midi monitor` | affiche les messages du contrôleur (pour écrire ses `map`) |
| `stop` / `play` | arrêt / reprise depuis la mesure 1 |
| `reload` (`r`) | relit les fichiers et les dossiers `samples/` |
| `status` (`s`) | position, tempo, charge, pistes |

Une commande mal tapée propose la bonne (`stauts` → « tu voulais dire « status » ? »), de même pour les noms de pistes.

### Historique : revenir en arrière

Chaque version valide du fichier est gardée (200 maximum). `back` réécrit le fichier avec la version précédente, qui rejoue à la mesure suivante. `back 3` recule de trois versions, `fwd` avance. `history` liste les dernières versions avec l'heure et le nombre de lignes changées. Ton éditeur recharge le fichier : tu peux reprendre de là. Avec deux decks, ces commandes agissent sur le dernier fichier modifié.

### Code en direct : jouer avec le code à la souris

Sous les pistes d'un deck `.dj`, la vue **◉ DIRECT** (allumée d'office, le bouton l'éteint) montre le set en action, comme l'[écran public](#écran-public) : chaque piste s'éclaire quand elle sonne, le pas joué de son motif est surligné, les notes de la mesure défilent à droite, une ligne modifiée clignote en vert. Mais ici, on la touche :

| | |
|---|---|
| clic sur un **pas** du motif | le coup devient un silence `~` ; reclic : le coup d'origine revient |
| clic sur le **nom** d'une piste | coupe / rétablit la piste (clic droit : solo, reclic droit : fin du solo) |
| **molette sur un nombre** | `gain 0.9`, `lpf 800`, `pan -0.5`… montent ou descendent d'un cran, qui suit leurs décimales (Maj : une décimale de plus) |
| **double-clic** sur une ligne | la ligne s'ouvre sur place : Entrée l'écrit, Échap l'abandonne |
| molette ailleurs | fait défiler les lignes |

Chaque geste réécrit le fichier, qui part comme une nouvelle version à la prochaine mesure (ou au `quant` du set) : `back` le défait, et ton éditeur ou VS Code le recharge. La molette n'écrit qu'une fois qu'on s'arrête de tourner, pour ne pas créer une version par cran. Si le fichier a changé entre-temps (sauvegardé ailleurs), rien n'est écrasé : la vue se met à jour, et il suffit de recommencer.

**Ce qui joue, et ce qui est écrit.** Pendant une [variation](#variations-génératives) ou un [morphing](#morphing-entre-deux-sets), le deck joue un code qui n'est pas celui du fichier. La vue le dit : l'en-tête annonce « ✱ variation 5 — pas dans le fichier » (ou « morphing vers D · 40 % »), et les lignes qui diffèrent du fichier sont teintées en violet. Deux pastilles choisissent ce qu'on regarde : **✱ CE QUI JOUE** ou **FICHIER** (les lignes que la variation remplace y sont cerclées de violet). Les gestes à la souris n'agissent que sur les lignes identiques au fichier, puisque c'est le fichier qu'ils réécrivent ; sur les autres, le curseur le signale. Sur l'[écran public](#écran-public), les mêmes lignes sont teintées.

**Dans l'éditeur (✎ CODE)**, la marge de droite montre ce qui va sonner : pour chaque piste, ses coups sur les **4 prochaines mesures**, calculés depuis le texte que tu es en train de taper (pastille **APERÇU** pour la cacher). Une ligne que le deck ne joue pas encore (tapée mais pas enregistrée, ou différente de la variation en cours) porte un trait violet, son aperçu est violet aussi, et l'en-tête les compte : « ▮ 2 lignes pas encore jouées ». L'aperçu ne s'affiche que si le texte se lit sans erreur.

### Scènes

```
scene intro pad hats
scene drop  kick clap hats bass pad
scene break pad
```

`scene drop` (en console, ou sur un bouton : `map note 40 scene drop`) ne garde que les pistes de la scène, **pile à la mesure suivante**. Les autres passent en mute. `scene all` remet tout, et `scene b.drop` vise une scène du deck B.

### Pré-écoute au casque

```powershell
platine monset.dj suite.dj --cue "PRO X"    # 2e sortie audio : ton casque (voir `platine devices`)
```

`cue b` envoie le deck B dans le casque, et `cue kick` une seule piste. Comme sur une table DJ, la pré-écoute se prend **avant** les faders et le crossfader. Tu entends donc B au casque pendant que la salle n'entend que A.

Une piste **coupée** (mute) mais pré-écoutée joue quand même au casque, sans déclencher le sidechain : c'est fait pour la caler avant de la faire entrer. Les deux sorties doivent tourner à la même fréquence, sinon Platine le dit.

| | |
|---|---|
| `cuemix 0.3` | dosage du casque : `0` = pré-écoute seule, `1` = master seul (fondu à puissance constante) |
| `cuemix split` | pré-écoute dans l'oreille gauche, master dans la droite (chacun en mono) : pratique avec un casque d'appoint |
| `cuevol 0.8` | volume du casque (0 … 1.5) |

Sur un contrôleur : `map cc 20 cuemix` et `map cc 21 cuevol`. L'en-tête rappelle le réglage quand il n'est pas neutre.

**Changer de sortie en direct** : `sortie` liste les sorties audio, `sortie 2` (ou un nom, `sortie Haut-parleurs`) y envoie la salle et `casque 3` le casque, sans relancer Platine ni arrêter la musique (au pire, un bloc de silence le temps d'ouvrir la carte). `casque off` coupe le casque. Ces choix sont retenus dans `%LOCALAPPDATA%\platine\sorties.txt` et repris au lancement suivant ; `--device` et `--cue` restent prioritaires. Dans la fenêtre, c'est dans ⚙ Réglages → Sortie audio.

### Deux decks et crossfader

```powershell
platine live set.dj suite.dj        # ou, en cours de set : load b suite.dj
```

Pas de deuxième set sous la main ? `load b techno` (ou le bouton **SETS** du deck) pose un des [sets tout faits](#sets-tout-faits).

Les deux fichiers jouent sur la **même horloge**. Le deck B entre sur une frontière de mesure (ou de `quant`), et son `bpm` ne s'impose pas au tempo en cours. Chaque fichier se recharge à chaque sauvegarde, avec ses propres `samples/`.

Le crossfader est à puissance constante : pas de creux de volume au milieu. Un deck seul joue toujours à fond. Les pistes du deck B sont préfixées `b.` dans les commandes (`mute b.kick`, `fader b.bass 0.5`). Une transition typique : `load b suite.dj`, `xf b 16`, puis `eject a` une fois arrivé.

Il y a en fait **quatre decks** (A à D). Par défaut, A est à gauche du crossfader, B à droite, et C et D passent hors crossfader (`assign c a` les y met). `decks` affiche leur état.

## Mixer avec Platine

### Tes morceaux

```powershell
platine live set.dj morceau.mp3        # ou en cours de set : load b morceau.mp3
platine live morceau.mp3               # un morceau seul : il mène le tempo
```

Formats lus : MP3, FLAC, WAV, AIFF, OGG Vorbis, AAC et ALAC (M4A). Au chargement, Platine :
1. décode le fichier, en arrière-plan : le son ne décroche pas ;
2. **détecte son tempo et sa grille**, en moins d'une seconde ;
3. garde le résultat en cache, avec tes cues, dans `%LOCALAPPDATA%\platine\pistes\`.

Un morceau est **synchronisé** par défaut :
- il joue au tempo du set, calé sur la phase du maître ;
- `play b` le fait partir sur le bon temps de la mesure (le « un » sur le « un »).

Un morceau chargé seul impose son tempo au set.

| Commande (D = deck a, b, c ou d) | Rôle |
|---|---|
| `play D` / `pause D` | lecture / pause |
| `cp D` | bouton CUE : à l'arrêt, pose le point de cue ; en lecture, y revient |
| `hot D 1` / `hot D 1 del` | hot cue 1 à 8 : le pose s'il est libre, sinon y saute / l'efface |
| `cues D` | les 8 hot cues : les tiens (★) et les cues automatiques, avec le nom de leur section |
| `loop D 4` / `loop D off` | boucle de 4 temps (calée sur la grille) / sortie de boucle ; `loop D` seul : taille réglée |
| `loop D /2` / `loop D x2` | divise / double la boucle en cours, sans perdre le rythme (sans boucle : règle la taille de la suivante) |
| `loop D move 4` | décale la boucle de 4 temps (`-4` : en arrière) |
| `jump D 16` / `jump D -16` | saute de 16 temps en avant / en arrière, sans perdre la phase ; en boucle, c'est la boucle qui se déplace |
| `jump D` / `jump D -` | saut de la taille réglée |
| `loopsize 8` / `jumpsize 32` | tailles par défaut de la boucle et du saut, en temps (`1/4` accepté) |
| `seek D 1:30` | va à 1 min 30 |
| `sync D off` / `pitch D 2.5` | joue au pitch, en %, comme sur une platine |
| `key D` / `key D off` | keylock (actif par défaut) : le tempo change sans changer la hauteur ; coupé, la hauteur suit le tempo comme sur un vinyle |
| `key D match` | **key sync** : transpose le morceau d'un ou deux demi-tons pour qu'il s'accorde avec celui qui joue (encore : retour à sa tonalité) |
| `key D +1` / `key D -2` / `key D 0` | transposition à la main, de -6 à +6 demi-tons, sans changer le tempo |
| `master D` / `master off` | le tempo du set suit ce morceau joué au pitch |
| `grid D bpm 127.5` | corrige le tempo détecté ; aussi `grid D here` (1er temps ici), `grid D +10` (décale de 10 ms), `grid D x2`, `grid D /2` |
| `note D 4` / `energie D 3` | note le morceau du deck D : étoiles et énergie, de 1 à 5 (`0` efface) |
| `gain D +2` / `gain D 0` | gain du morceau en dB (-12 … +12), en plus du gain automatique |
| `autogain on` / `off` | gain automatique (actif) : tous les morceaux au même niveau sonore |
| `load! D …` | charge même si le deck joue (`load` refuse, pour ne pas couper la musique par erreur) |

Dans l'interface, chaque morceau a sa ligne :
- un aperçu du morceau entier, la partie jouée assombrie, et le temps ;
- bpm, tonalité (en couleur, voir plus bas), `SYNC` ou pitch en % ;
- les états `KEY` (keylock), `BOUCLE 4` (avec sa longueur) et `MAÎTRE` ;
- le niveau, et le gain, l'écho ou l'EQ s'ils ne sont pas au neutre.

**Fin de morceau** : sous 30 s, le temps passe en temps restant (`-0:25`) et en rouge. Sous 15 s, il clignote. Rien ne s'affiche en boucle.

**Gain automatique** : au chargement, Platine mesure la sonie du morceau selon la norme EBU R128 et le ramène à -11 LUFS, entre -12 et +9 dB. Un morceau mastérisé très fort et un vieux morceau plus calme sortent ainsi au même niveau, et tu n'as pas à rattraper le volume à chaque transition.

En dessous, une **forme d'onde défilante** montre 8 temps autour de la tête de lecture `┃`, pour voir arriver un break ou un drop. Ses couleurs suivent le contenu : basses en rouge, médiums en ambre, aigus en bleu. En fond, les temps sont marqués en gris et le premier temps de chaque mesure plus clair ; le point de cue apparaît en orange et les hot cues en vert. Il faut un terminal qui affiche les couleurs 24 bits, comme Windows Terminal ou VS Code.

Le keylock étire le son par petits grains de 30 ms recalés les uns sur les autres (WSOLA). Il est transparent quand le tempo ne change pas. Au-delà de ±10 % environ, on peut entendre un léger flou ou un dédoublement des attaques.

**Key sync** : deux morceaux dans des tonalités qui se heurtent (8A et 3A, par exemple) sonnent faux pendant le mélange. `key D match` (ou `Alt+T`) cherche le plus petit décalage, un ou deux demi-tons, qui rend le morceau compatible avec celui qui joue, et le transpose sans toucher au tempo. La ligne du deck affiche la tonalité entendue et le décalage (`8A -1`), et les suggestions de `suggest` en tiennent compte : un morceau à un demi-ton d'écart y est proposé, un peu moins bien classé qu'un morceau déjà compatible. Au-delà de deux demi-tons, la voix et les instruments commencent à sonner artificiels ; Platine ne va donc pas plus loin tout seul.

### Ta bibliothèque

```powershell
platine live set.dj --music "D:\Musique"    # retenu pour les fois suivantes ; sinon ton dossier Musique
```

`Tab` ouvre la bibliothèque à la place du journal. Tape pour chercher : chaque mot doit se trouver dans le nom ou le dossier, sans tenir compte des accents ni des majuscules. Ensuite :
- `↑` / `↓` choisit un morceau (`Ctrl` : par 10) ;
- `Entrée` le charge sur un deck libre ;
- `Ctrl+←` / `Ctrl+→` le charge sur A / B ;
- `F4` trie par nom, tempo, tonalité ou **suggestions** ;
- `Inser` ajoute le morceau à la liste en cours, `Suppr` le retire de la liste affichée ;
- `Échap` efface la recherche, puis ferme.

Chaque ligne montre le tempo, la tonalité, la durée et le nom :
- **tempo** en blanc s'il se cale à ±6 % du tempo en cours (ou de son double, ou de sa moitié) ;
- **tonalité** en notation Camelot (`8A` = la mineur, `8B` = do majeur) : verte si elle se mixe bien avec ce qui joue (même nombre, ±1, ou A ↔ B), rouge sinon, violette s'il n'y a rien à comparer ;
- **nom** en orange s'il est déjà sur un deck ; grisé avec `✓` s'il est déjà passé ce soir.

En console : `find acid` liste les 20 premiers résultats numérotés, puis `load b 3` charge le numéro 3. `music D:\Autre` change de dossier.

**Tags des fichiers.** Platine lit l'artiste, le titre, l'album, le genre, le tempo et la tonalité écrits dans tes fichiers (ID3 des MP3 et des WAV, commentaires Vorbis des FLAC), en arrière-plan après le parcours du dossier ; le résultat est gardé dans `%LOCALAPPDATA%\platine\fichiers.txt` et un fichier n'est relu que si sa taille change. Ce que ça change :
- la liste affiche « Artiste — Titre » au lieu du nom de fichier (le nom et les autres tags au survol ; ⚙ Réglages › Bibliothèque pour revenir aux noms de fichiers) ;
- la recherche et `find` trouvent aussi l'artiste, l'album et le genre ;
- un tempo analysé qui vaut le double ou la moitié de celui écrit dans le fichier range le morceau parmi les analyses douteuses (`douteux`, `est:douteux`) ;
- `platine tags morceau.mp3 autre.flac` affiche les tags lus, sans lancer Platine.

Platine ne modifie jamais tes fichiers : les tags sont lus, pas écrits.

**Tempo ×2 / ÷2 depuis la liste.** Une analyse tombée sur le double ou la moitié se corrige sans charger le morceau : clic droit sur la ligne › « Tempo ×2 » ou « Tempo ÷2 » (le menu montre l'ancien et le nouveau tempo), ou en console `tempo 3 x2`, `tempo 3 /2`, `tempo 3 127.5` (le n° de `find`, ou la lettre d'un deck). La correction est gardée comme une grille réglée à la main : une nouvelle analyse ne la défait pas. Si le morceau est sur un deck, sa grille change tout de suite.

**Recherche à critères** : dans `find` comme dans la barre de recherche de la fenêtre, des critères s'ajoutent aux mots.

| | |
|---|---|
| `bpm:120-128` / `bpm:124` / `bpm:130+` | tempo dans une plage, autour d'une valeur (±0,5), ou au-dessus |
| `ton:8A` / `ton:8A+` / `ton:8A,9A` | tonalité exacte / celles qui se mixent avec (8A, 8B, 7A, 9A) / plusieurs |
| `energie:4+` / `etoiles:3+` / `dur:5-8` | énergie, étoiles, durée en minutes |
| `#peak` / `-#vocal` / `-radio` | avec ce tag / sans ce tag / sans ce mot |
| `est:doublon` / `est:douteux` / `est:nouveau` | titre en double / analyse à vérifier / pas encore analysé (`pas:…` pour l'inverse ; aussi `est:noté`, `est:tagué`) |

Exemple : `find acid bpm:124-130 ton:8A+ energie:4+ -#vocal`.

**Tags** : des mots à toi sur les morceaux (« peak », « warmup », « vocal »…).

| | |
|---|---|
| `tag 3 peak vocal` | pose des tags sur le n° 3 de `find` |
| `tag a warmup` / `tag a -warmup` | sur le morceau du deck A / retire un tag |
| `tag 3` / `tags` | les tags d'un morceau / tous les tags, avec leur nombre de morceaux |

Dans la fenêtre : clique un morceau, tape ses tags dans le champ « tags » de la barre de préparation, puis Entrée. Les tags sont gardés dans `%LOCALAPPDATA%\platine\tags.txt`, à part des analyses.

**Listes intelligentes** : une recherche gardée sous un nom, recalculée à chaque fois.

| | |
|---|---|
| `list smart warmup bpm:118-124 energie:1-3` | crée (ou remplace) la liste intelligente « warmup » |
| `list warmup` / `@warmup` / `@warmup deep` | la voir / l'utiliser dans la recherche / l'affiner avec d'autres mots |
| `list smart warmup off` | la retire |

Dans la fenêtre : tape ta recherche, écris un nom dans « nouvelle liste… », puis clique ✦. Les listes intelligentes apparaissent avec ✦ sous tes listes (clic droit : retirer).

**Santé de la bibliothèque** :

| | |
|---|---|
| `biblio` | combien de morceaux, analysés, notés, tagués, douteux, en double |
| `doublons` | les titres présents plusieurs fois : même titre (sans numéro de piste, « (1) », « copie », « original mix ») et même durée à 3 s près |
| `douteux` | les analyses à vérifier, avec la raison : tempo sous 70 ou au-dessus de 185 (sans doute la moitié ou le double), tonalité introuvable, premier temps improbable |

Platine ne supprime ni ne déplace aucun fichier : `doublons` numérote les copies pour que tu puisses les écouter (`load b 3`) et décider. Une grille corrigée à la main n'est plus mise en doute.

**Quoi jouer ensuite ?** Le tri *suggestions* (ou `suggest` en console) classe la bibliothèque d'après le morceau qui mène :
- le tempo compte pour un peu plus de la moitié : proche à ±6 %, ou au double / à la moitié avec une petite pénalité ;
- la tonalité compte pour le reste : même clé, puis ±1 ou relatif, puis +2 (montée d'énergie) ;
- les morceaux déjà passés ou déjà chargés passent en dernier.

Une jauge `●●○` montre la note de chaque morceau : verte à partir de 0,8, jaune à partir de 0,55.

**Listes (crates)** : prépare tes enchaînements avant la soirée.

| | |
|---|---|
| `list` | les listes, avec leur nombre de morceaux |
| `list NOM` | les morceaux d'une liste, numérotés (puis `load b 3`) |
| `list add NOM` / `list add NOM b` / `list add NOM 3` | ajoute le morceau qui joue / celui du deck B / le n° 3 de `find` ou `suggest` (crée la liste) |
| `list new NOM` | crée une liste vide (dans la fenêtre : champ « nouvelle liste… » sous les listes) |
| `list del NOM 3` | retire le n° 3 de la liste |
| `@NOM mots` | dans la bibliothèque (`Tab`), n'affiche que la liste, dans son ordre |

Les listes sont des fichiers `.m3u8` dans `%LOCALAPPDATA%\platine\listes\`, lisibles par les autres logiciels. Les `.m3u` / `.m3u8` posés à la racine du dossier de musique (exports de Rekordbox, VLC…) apparaissent aussi, en lecture seule.

### Spotify : tes playlists, pas le son

Platine ne peut pas jouer la musique de Spotify. Son flux est chiffré, et depuis 2025 Spotify ne l'ouvre qu'à des logiciels partenaires (rekordbox, Serato, djay). En revanche, Platine échange des **titres** avec ton compte :
- **importer une playlist** ou tes **titres likés** en liste Platine : chaque morceau est retrouvé dans tes fichiers ;
- **synchroniser** les listes importées quand une playlist change sur Spotify ;
- **remplir en direct la playlist de la soirée** pendant que tu joues, pour que le public la retrouve ;
- **laisser le public chercher dans le catalogue** sur la page des demandes ;
- **exporter la tracklist de la soirée** en playlist privée, à partager après le set.

**Une fois** : crée ton accès (il faut un compte **Premium**, exigé par Spotify depuis 2026).
1. Sur [developer.spotify.com/dashboard](https://developer.spotify.com/dashboard), crée une appli et coche *Web API*.
2. Ajoute l'adresse de retour `http://127.0.0.1:8888/callback`.
3. Copie son **Client ID**, puis lance :

```powershell
platine spotify login <client-id>      # ouvre le navigateur : accepte, c'est fini
platine spotify                        # tes playlists, numérotées
platine spotify import 3               # (ou un nom : import "warm up") → liste Platine
platine spotify import likes           # tes titres likés → liste « Titres likés »
platine spotify sync                   # réimporte ce qui a changé
platine spotify export                 # la dernière soirée → playlist privée
platine spotify logout
```

En live, les mêmes opérations tournent en arrière-plan : `spotify`, `spotify import 3`, `spotify import likes`, `spotify sync`, `spotify export`. La connexion, elle, se fait dans un terminal.

**Titres likés** : Platine demande désormais aussi l'autorisation de lire ta bibliothèque. Si Spotify répond « autorisation manquante », relance une fois `platine spotify login <client-id>`. Platine importe jusqu'à 5000 titres likés, les plus récents d'abord.

**Synchro** : chaque import est retenu dans `listes\spotify-sync.txt`. `spotify sync` compare l'empreinte de chaque playlist (Spotify la change à chaque modification) et réimporte celles qui ont changé. Il réimporte aussi celles qui avaient des manquants, au cas où tu aurais ajouté les fichiers depuis, et relit toujours les titres likés. Une playlist supprimée de ton compte garde sa liste telle quelle.

**Playlist de la soirée en direct** (`spotify live`) : Platine crée « Platine — soirée du JJ/MM/AAAA » et y ajoute chaque morceau dès qu'il est noté dans l'historique (30 s dans la salle), en arrière-plan. Les morceaux déjà joués ce soir-là sont rattrapés au lancement.

| | |
|---|---|
| `spotify live` | playlist **publique** : visible sur ton profil, son lien et son QR code s'affichent dans la console, sur la page des demandes et sur l'écran de salle (`now`, `?ecran`) |
| `spotify live prive` | playlist privée, pour toi seul (rien n'est affiché au public) |
| `spotify live ?` | lien, nombre de morceaux ajoutés, morceaux introuvables, QR code |
| `spotify live off` | n'ajoute plus rien ; la playlist reste dans ton compte |

Un morceau introuvable dans le catalogue (edit perso, bootleg, promo) n'est pas ajouté, et la console le signale. Après un plantage, `restore` reprend la même playlist sans doublons.

**Recherche pour le public** : si Spotify est connecté, la page des demandes (`demandes on`) propose des suggestions du catalogue pendant la frappe, avec la pochette. Une demande choisie dans la liste arrive avec son titre exact, et Platine la retrouve dans ta bibliothèque avec la même correspondance que pour les imports. Les recherches passent par ton compte : 20 par minute et par téléphone, 60 par minute en tout, résultats gardés en mémoire. Si Spotify annonce un quota épuisé, la recherche s'arrête 10 minutes et la page revient au texte libre. Seuls les morceaux que la page a proposés sont acceptés comme choix Spotify : un invité ne peut pas en inventer un.

**Correspondance** : un morceau Spotify est rapproché d'un fichier par son titre et son artiste. L'artiste peut être dans le nom du fichier ou dans son dossier. La comparaison ignore les accents et les mentions « Extended Mix », « Radio Edit », « feat. », « 2011 Remaster ». Elle ne confond pas les versions : un remix, un dub ou une version live n'est pas l'original. Les correspondances peu sûres sont signalées `? à vérifier`. Les morceaux introuvables sont listés dans `NOM — manquants.txt`, à côté de la liste, et rejoignent la liste d'achats (voir plus bas). Réimporter une playlist remplace la liste du même nom.

**Ce qui est gardé** : seulement l'identifiant de l'appli et un jeton de renouvellement, dans `%LOCALAPPDATA%\platine\spotify.txt`. Garde ce fichier pour toi. `platine spotify logout` l'efface, et tu peux aussi retirer l'accès dans ton compte Spotify (*Gérer les applis*). Les applis en accès « Personal » sont limitées à 5 utilisateurs et à un quota de requêtes ; si le quota est épuisé, Platine le dit et n'insiste pas.

### Liste d'achats et import automatique

Les morceaux de tes playlists Spotify importées qui manquent dans ta bibliothèque forment ta **liste d'achats**. Elle se met à jour à chaque `spotify import` ou `spotify sync`. Chaque morceau a deux liens de recherche, **Bandcamp** et **Beatport**, avec l'artiste et le titre principal (sans « feat. » ni « Remaster »). Platine ne télécharge rien lui-même : tu achètes sur la boutique avec ton compte.

La liste est dans l'onglet **ACHATS** de la fenêtre. Elle est aussi écrite en page web dans ton dossier de musique, `liste-achats.html` (par exemple `D:\mix\liste-achats.html`), à ouvrir dans n'importe quel navigateur.

**Import automatique** : tant que Platine est ouverte, elle surveille ton dossier **Téléchargements**. Quand un téléchargement est terminé (taille stable), Platine :
- **range une archive Bandcamp** `Artiste - Album.zip` en décompressant ses morceaux dans `D:\mix\Artiste\Album\`. Seuls les fichiers audio sortent de l'archive, et jamais en dehors de ce dossier ;
- **range un morceau seul** (Beatport, ou un titre Bandcamp) en le copiant dans `D:\mix\Artiste\` si son nom commence par « Artiste - », sinon dans `D:\mix\Achats\`. Les fichiers audio de moins de 1,5 Mo (messages vocaux, extraits) sont ignorés ;
- **analyse** le tempo et la tonalité, ajoute le morceau à la bibliothèque et le **sort de la liste d'achats**. Si Spotify est connecté, il resynchronise aussi tes listes.

Rien n'est effacé de Téléchargements : les morceaux sont **copiés**, l'original reste à sa place. Un fichier déjà rangé n'est pas copié une seconde fois.

| | |
|---|---|
| `achats` | la liste, numérotée, et l'état de l'import |
| `achats page` | écrit et ouvre `liste-achats.html` |
| `achats retire 3` | ne plus proposer le n° 3 (il ne revient pas aux synchros suivantes) |
| `achats maj` | sort de la liste ce qui est arrivé dans ta bibliothèque (et relit Spotify si connecté) |
| `achats import on` / `off` / `?` | import automatique (actif par défaut ; le choix est retenu) |
| `achats import D:\Downloads\x.zip` | range tout de suite un fichier, ou toutes les archives et morceaux d'un dossier, déjà téléchargés |

La liste est gardée dans `%LOCALAPPDATA%\platine\listes\achats.txt`.

### Préparer avant la soirée

```powershell
platine analyse "D:\Musique"          # --force pour tout refaire
```

`analyse` passe en revue le dossier sur 4 cœurs. Pour chaque morceau, il garde dans le cache le tempo, la grille, la tonalité, le gain et la durée. En soirée, un morceau analysé se charge sans attendre, et la bibliothèque affiche tout dès l'ouverture. Relancée, la commande ne refait que ce qui manque. Les fichiers sans tempo (samples, intros parlées) sont signalés.

La tonalité est détectée par un profil de chroma (Krumhansl). Elle confond parfois un morceau avec son relatif (`8A` ↔ `8B`). Ça reste compatible sur la roue de Camelot, mais vérifie à l'oreille.

**Préparer tes morceaux dans la fenêtre** :
- **GRILLE** sur un deck ouvre la correction de grille : tempo tapé, ×2, ÷2, premier temps décalé de 1 ou 10 ms, et ICI (la position actuelle devient un premier temps de mesure). La forme d'onde zoomée montre la grille ; la correction est gardée et la bibliothèque affiche aussitôt le nouveau tempo ;
- **étoiles et énergie** (de 1 à 5) dans la barre de préparation du morceau sélectionné, ou au clic droit. Reclique sur la même valeur pour effacer. Les notes sont dans `%LOCALAPPDATA%\platine\notes.txt`, à part de l'analyse : `analyse --force` ne les efface pas. Les tris « note » et « énergie » mettent les meilleurs en tête ;
- **listes** : crée-en une avec le champ « nouvelle liste… », puis glisse des morceaux dessus (lâcher un morceau sur le nom tapé crée la liste avec lui).

**Énergie, ambiance et style estimés** : l'analyse mesure aussi le son de chaque morceau (sonie, attaques, aigus, basses, part du morceau jouée à fond) et en tire :
- une **énergie** de 1 à 5, affichée en barres dans la bibliothèque (survole-les pour le détail ; ta note à la main reste prioritaire) : elle sert au tri « énergie », au pilote et au planificateur ;
- une **ambiance** : chill, planant, groovy, hypnotique, euphorique, sombre ou intense (d'après le mode mineur / majeur et la brillance) ;
- un **style probable** (house, techno, drum & bass…) d'après le tempo et le son.

C'est une estimation, pas une écoute : elle place bien un morceau lo-fi sous un morceau de club, moins bien deux morceaux de club entre eux. La recherche les connaît : `find hypnotique`, `find techno`. Dans la fenêtre, `analyse` repasse la bibliothèque en fond (ce qui manque), `analyse tout` refait tout, `analyse stop` l'arrête ; elle se lance seule après le parcours du dossier. `platine analyse` les affiche aussi.

### Mixer au clavier

Le **deck actif** a sa lettre surlignée. `Alt+←` / `Alt+→` passe d'un deck occupé à l'autre. Ces raccourcis marchent même pendant la saisie d'une commande :

| Raccourci | Action |
|---|---|
| `Alt+P` | lecture / pause |
| `Alt+C` | bouton CUE |
| `Alt+S` / `Alt+K` | sync / keylock |
| `Alt+T` | key sync (encore : retour à la tonalité d'origine) |
| `Alt+L` | boucle de la taille réglée (encore : sortie de boucle) |
| `Alt+<` / `Alt+>` | boucle ÷2 / ×2 (en QWERTY : `Alt+,` / `Alt+.`) |
| `Alt+↑` / `Alt+↓` | saut avant / arrière (en boucle : déplace la boucle) |
| `Maj+F1` … `Maj+F8` | hot cues 1 à 8 |
| `Alt+H` | pré-écoute au casque |
| `Alt+E` / `Alt+O` / `Alt+B` | écho / echo out / frein (voir ci-dessous) |
| `Alt+R` (maintenu) | **roll** : boucle de ¼ de temps tant que la touche est tenue, puis le morceau repart là où il en serait |
| `Alt+V` (maintenu) | **reverse** : le morceau à l'envers tant que la touche est tenue, puis il repart là où il en serait |
| `Alt+G` | mode **slip** |
| `Alt+F` / `Alt+W` | effet rythmique (gate → flanger → rien) / spinback |
| `Ctrl+F1` … `Ctrl+F8` | pads 1 à 8 |
| `Ctrl+Maj+F1` … `F8` | **sampler** : enregistre les 4 prochaines mesures du master dans ce pad |
| `Alt+M` | transition **vers le deck actif** depuis celui qui joue (voir [Transitions automatiques](#transitions-automatiques)) |

**Calage à l'œil** : à côté de chaque morceau qui joue sans mener, un indicateur de phase montre son décalage avec le maître, sur ±¼ de temps, avec l'écart en millisecondes. Il est vert sous 8 ms, jaune sous 25 ms, rouge au-delà. Synchronisé, il reste au centre ; au pitch (`sync D off`), tu le vois dériver et tu le recales au jog ou au `nudge`.

**Quantize** (actif par défaut, `quantize off` pour le couper) : les hot cues et le point de cue se posent sur le temps le plus proche de la grille, même si tu appuies un peu à côté.

**Slip** (`slip D`, `Alt+G`) : pendant une boucle ou un roll, le morceau continue d'avancer en silence. Quand tu relâches, il reprend là où il en serait, toujours calé sur la phrase. `ROLL` et `SLIP` s'affichent sur le deck.

**Roll** (`roll D 1/8`, `roll D off`) : boucle courte calée sur le temps (1/32 à 4 temps), toujours en slip. Au contrôleur, `map note 40 roll a 1/8` boucle tant que le pad est enfoncé. Le clavier ne signale pas toujours qu'une touche est relâchée : le roll d'`Alt+R` s'arrête alors 0,6 s après la dernière répétition.

### Effets de transition

| | |
|---|---|
| `echo D` / `echo D off` | écho calé sur le tempo, **après le fader** : quand tu baisses le volume ou coupes le morceau, la traîne continue |
| `echo D 0.3` | niveau envoyé dans l'écho (0 … 1) |
| `echo D time 3/4` | retard en temps : `1/4`, `1/2`, `3/4` (par défaut), `1`… |
| `echo D out` | **echo out** : écho à fond ; le morceau s'arrête un demi-temps après le temps le plus proche, et seule la traîne continue |
| `brake D` / `brake D 4` | **freinage vinyle** sur 2 (ou 4) temps : vitesse et hauteur descendent jusqu'à l'arrêt |

L'echo out est la sortie classique d'un morceau sans transition mixée : appuie sur un temps fort, la musique s'arrête et l'écho remplit le vide pendant que tu lances le suivant. Pendant le freinage, le keylock est contourné : la hauteur doit descendre, comme sur un vrai disque.

### Rack d'effets du master

Cinq effets sur tout le mix, calés sur le tempo, après la table de mixage (avant le limiteur) :

| | |
|---|---|
| `effet` | état du rack |
| `effet echo` / `effet echo on` / `effet echo off` | bascule / allume / coupe (aussi `reverb`, `phaser`, `flanger`, `filtre`) |
| `effet echo 0.6` / `effet echo 0.6 1/2` | dosage (0 … 1), et durée en temps |
| `effet phaser time 16` | durée seule : retard de l'écho, période du phaser, du flanger ou du balayage du filtre |
| `effet off` | coupe tout |

L'écho et la reverb gardent leur traîne une dizaine de secondes après l'arrêt : coupe l'effet sur un temps fort, la queue finit proprement. Le filtre balayé descend et remonte sur la durée choisie (4 temps par défaut). Dans la fenêtre : onglet EFFETS, ou Ctrl+1 … 5.

### Stems : voix, batterie, basse, mélodie

Platine peut séparer un morceau en quatre couches (*stems*) et te laisser les doser en direct : garder la voix seule (acapella), couper la voix (instru), faire tourner la batterie d'un morceau sous la mélodie d'un autre.

| | |
|---|---|
| **STEMS** sur un deck, ou `stems a` | sépare le morceau du deck A (la barre montre l'avancée : « STEMS 42 % ») |
| VOIX · BATT · BASSE · MÉLO | une fois prêts, quatre boutons remplacent STEMS : clic = coupé / rétabli, clic droit = solo (reclic droit : tout revient) |
| `stem a acapella` / `stem a instru` / `stem a tout` | voix seule, sans la voix, le morceau entier |
| `stem a voix off` · `stem a basse solo` · `stem a batterie 0.5` | un stem coupé, seul, ou dosé (`on`, `off`, `solo`, `0..1` ou `40%`) |
| `stems file` | prépare tous les morceaux de la [file d'attente](#file-dattente-de-la-soirée), un par un, en fond |
| `stems` · `stems stop` · `stems vider` | état (en cours, en attente, taille du cache), arrêt, cache effacé |

```powershell
platine stems "D:\Musique\morceau.flac"              # prépare le cache
platine stems "D:\Musique\morceau.flac" --wav stems  # et exporte « morceau - voix.wav », « - batterie », « - basse », « - mélodie »
```

**Comment ça marche** : la séparation passe par le modèle HT-Demucs (4 stems), exécuté par ONNX Runtime sur le processeur. Au premier usage, Platine télécharge le moteur ONNX Runtime officiel de Microsoft (78 Mo, empreinte SHA-256 vérifiée) puis le modèle (210 Mo), une seule fois. Rien de tout ça n'est lié au programme : sans stems, Platine ne télécharge rien.

- **Durée** : environ 0,6 × la durée du morceau sur la moitié des cœurs (un morceau de 6 min ≈ 4 min). Prépare tes morceaux avant la soirée avec `stems file` ou `platine stems`. La variable `STEMMER_ORT_INTRA_THREADS` change le nombre de cœurs utilisés.
- **Cache** : les stems sont gardés en FLAC dans `%LOCALAPPDATA%\platine\stems`, refaits seulement si le fichier change. Un morceau déjà séparé reçoit ses stems dès son chargement.
- **Mémoire** : environ 200 Mo par morceau de 6 minutes chargé avec ses stems. Seuls la voix, la batterie et la basse sont gardées ; la mélodie est *le reste* (morceau − les trois), donc tous les stems à fond redonnent exactement le fichier d'origine.
- **Qualité** : c'est un modèle, pas les pistes du studio. Une voix isolée garde souvent un peu de réverbération ou de nappe, et un instrument proche de la voix peut se retrouver dans la mauvaise couche. Écoute au casque avant de lancer une acapella.

### Remix : capturer, mashup, du morceau au code

Trois outils qui lisent le fichier du morceau et ses [stems](#stems--voix-batterie-basse-mélodie) pour en faire autre chose : une boucle, un mashup, un set `.dj`. Quand il faut des stems qui ne sont pas encore prêts, Platine les prépare en priorité (« ⏳ … ») puis fait l'action toute seule. Un autre morceau chargé entre-temps annule l'action.

**Capture de boucles** : la phrase en cours (les 4 mesures où se trouve la tête de lecture, prises dans le fichier, pas au micro) devient une boucle calée sur le tempo.

| | |
|---|---|
| **⤓ CAPT 4m** sous les stems d'un deck | clic : vers le premier pad libre · clic droit : dans le set `.dj` chargé · molette : 1, 2, 4, 8 ou 16 mesures |
| `capture a` · `capture a 8` | la phrase de 4 (ou 8) mesures de A, avec le dosage des stems du moment, vers un pad |
| `capture a 4 voix` · `capture a acapella pad 5` | une couche seule (`voix`, `batterie`, `basse`, `melodie`, `acapella`, `instru`), et le pad de ton choix |
| `capture a 4 batterie set` | dans le set `.dj` chargé : `samples/batteriea.wav` et une piste `batteriea "batteriea" slow 4 stretch 4 gain 0.8` ajoutée au code, qui entre à la mesure suivante |

Les pads capturés sont gardés dans `%LOCALAPPDATA%\platine\pads\capture N.wav` et rechargés au démarrage.

**Mashup automatique** : la voix d'un morceau sur l'instrumental d'un autre, en un geste.

| | |
|---|---|
| **◆ MASHUP** dans le mixer, ou `mashup` | les deux morceaux chargés : la voix vient du plus chanté (Platine mesure la part de voix dans ses stems) |
| `mashup a b` | la voix de A sur l'instru de B |
| clic droit sur ◆ MASHUP, ou `mashup ?` | les 12 morceaux de ta bibliothèque qui collent le mieux au deck en cours (tempo et tonalité), avec « ◆ stems prêts » pour ceux déjà séparés |
| reclic, ou `mashup off` | les stems reviennent à fond |

Ce que fait Platine : SYNC sur les deux decks, KEYLOCK sur la voix, transposition de la voix (±2 demi-tons) vers la tonalité de l'instru quand ça sonne mieux, voix seule d'un côté, instru de l'autre. Si un seul deck joue, l'autre démarre sur sa prochaine phrase de 16 temps, et la voix est calée sur l'entrée du chant (première mesure où la voix est vraiment là). Le crossfader passe au centre.

**Du morceau au code** : Platine écoute la batterie, la basse, les accords, la mélodie et le chant d'une phrase et les écrit en set `.dj`, que tu modifies ensuite en direct.

| | |
|---|---|
| **→ CODE** sous les stems d'un deck, ou `transcris a` | la phrase de 4 mesures en cours (`transcris a 8` : 8 mesures) devient « *morceau* (transcrit).dj », chargé sur un deck libre et calé sur le morceau |
| `stem a batterie off` · `basse` · `melodie` · `voix` | le code prend le relais de cette couche du morceau ; les autres continuent |

```powershell
platine transcris "D:\Musique\morceau.flac"                       # le premier drop
platine transcris "D:\Musique\morceau.flac" --mesure 33 --mesures 8 --dossier mes-sets
```

Le fichier contient jusqu'à sept pistes :

| Piste | Ce qu'elle joue |
|---|---|
| `kick`, `clap`, `hats` | la batterie, lue dans le stem batterie |
| `bass` | une basse `saw` avec ses notes, ramenées dans la gamme du morceau |
| `chords` | deux accords par mesure (majeur, mineur, 7, maj7, min7, sus2, sus4, add9), nommés comme dans le langage : `<[a3'min f3'maj] [c3'maj g3'sus4]>`, sur un `supersaw` doux |
| `lead` | la ligne la plus aiguë de la mélodie (stem mélodie), en `square` |
| `chant` | la ligne du chant (stem voix), en `tri`, notes tenues avec `_` |

Un motif qui se répète est écrit une seule fois, sinon les mesures sont alternées avec `<[…] […]>`. Le set démarre aligné sur le morceau : la phrase transcrite tombe en même temps que celle qui joue. Une piste où rien n'est entendu reste en commentaire (`// lead : rien entendu`). Avec la touche KEY SYNC, la transcription suit la transposition du deck.

- **C'est une esquisse, pas une partition** : la grosse caisse et la basse sont en général justes. Les lignes `clap` et `hats` ramassent aussi les autres percussions (congas, shaker, clave). Une note de basse peut tomber un pas trop tôt ou manquer.
- **Accords** : la couleur générale est souvent juste (la fondamentale suit la basse). Un accord suspendu (sus2, sus4) ou add9 n'est reconnu que si la tierce manque vraiment ou si la seconde s'entend nettement ; un accord plus riche (neuvième, onzième) devient l'accord le plus proche, et un pad peut être pris pour une septième.
- **Mélodie et chant** : ils ne sont trouvés que sur une ligne claire (un lead qui se détache, une voix seule). Sur un mix dense, ou si la mélodie est faite d'accords, la piste reste vide plutôt que d'inventer des notes.
- Le code est fait pour être retouché : clic sur un pas dans ◉ DIRECT. La qualité dépend des stems (voir plus haut), et la transcription d'une phrase prend moins d'une seconde une fois les stems prêts.

### Edits de morceaux

Un edit DJ refait la forme d'un morceau sans toucher au son : une intro deux fois plus longue pour mixer tranquille, un break coupé pour garder l'énergie, une version courte. Platine découpe le morceau en sections (celles de [la structure](#structure-des-morceaux)), les recolle sur la grille, et écrit un FLAC qui garde le même tempo, la même grille et la même tonalité (il se recharge sans réanalyse).

| | |
|---|---|
| onglet **EDIT** des pads d'un deck | une case par section (intro, corps, break, drop, outro), avec ses mesures. Clic : ×1 → ×2 → coupée ; clic droit : remise à ×1. **CRÉER** écrit l'edit ; **LONG** et **COURT** en un clic |
| `edit a` | les sections du morceau de A, numérotées |
| `edit a long` | intro et outro doublées (plus de temps pour mixer) |
| `edit a court` | version radio : intro, breaks et outro ramenés à 8 mesures au plus |
| `edit a intro x2` · `edit a break 0` · `edit a break2 x2` | une section répétée (×2 à ×8), coupée (`0`, `coupe`, `sans`), par nom ou par numéro |
| `edit a intro 8` · `edit a 3 16` | une section ramenée à 8 (ou 16) mesures |
| `edit a 1-16 1-16 17-96` | les mesures dans l'ordre de ton choix |

```powershell
platine edit "D:\Musique\morceau.flac"                 # ses sections
platine edit "D:\Musique\morceau.flac" long --dossier D:\Edits
```

L'edit va dans « Edits Platine » de ton dossier de musique (`--dossier` pour un autre), nommé « *morceau* (edit intro x2).flac », et se charge sur le deck qui l'a demandé s'il ne joue pas, sinon sur un deck libre. Les coupes tombent sur les temps, avec un fondu de 8 ms placé juste avant la coupe : le premier temps de la section suivante garde son attaque. Une intro ou un break raccourcis gardent leur fin (la montée vers le drop).

- Les sections viennent de l'analyse de la structure : si elle s'est trompée (un morceau sans vraies ruptures), utilise les mesures (`edit a 1-16 …`).

### Effets rythmiques et pads

| | |
|---|---|
| `fx D gate 1/8` | **gate** : coupe le son en rythme, une demi-case sur deux (de 1/32 à 32 temps) |
| `fx D flanger 8` | **flanger** : balayage sur 8 temps (par défaut) |
| `fx D 0.6` / `fx D off` | dosage (0 … 1) / plus d'effet |
| `spinback D` / `spinback D 2` | **spinback** : le disque repart en arrière en ralentissant (1 ou 2 temps), puis s'arrête |
| `pads` | les 8 pads et ce qu'ils jouent |
| `pad 3` | joue le pad 3 (`Ctrl+F3`) ; à nouveau : repart du début |
| `pad 3 D:\Sons\cri.wav` / `pad 3 airhorn` / `pad 3 off` | affecte un fichier, un son fabriqué (`airhorn` ou `corne`, `siren` ou `sirène`), ou vide le pad |
| `padvol 0.6` | volume des pads |
| `sample 5` / `sample 5 2` | **sampler** : enregistre les 4 (ou 2) prochaines mesures du master dans le pad 5 (`Ctrl+Maj+F5`) |
| `pad 3 loop 4 D:\Boucles\drums.wav` | met une boucle de 4 mesures sur le pad 3 |

Les effets passent après l'EQ de la tranche ; leur nom s'affiche sur la tranche. Les pads sortent directement au master, hors crossfader. Par défaut, le pad 1 est une corne de brume et le pad 2 une sirène, fabriquées par Platine. Les affectations sont gardées dans `%LOCALAPPDATA%\platine\pads.txt`. L'en-tête affiche `PAD n` pendant qu'un pad joue.

**Sampler** : `sample 5` enregistre ce qui sort du master, sans les pads, **à partir de la prochaine mesure** et pendant 4 mesures. Le pad 5 devient alors une boucle :
- `pad 5` la lance, `pad 5` l'arrête, avec un fondu de 10 ms à chaque fois ;
- elle joue **calée sur le maître** : elle tombe juste dès le premier temps, ne dérive jamais et suit les changements de tempo ;
- c'est idéal pour garder la boucle d'un morceau par-dessus le suivant, ou pour faire durer un passage que tu aimes.

Une capture de moins d'une mesure (`sample 6 1/2`) devient un coup unique. Les échantillons sont gardés dans `%LOCALAPPDATA%\platine\pads\` et reviennent aux lancements suivants. Au contrôleur : `map note 40 sample 5 4`.

### Beat repeat, freeze et stutter

Quatre gestes de deck, sur le mode de pads **REPEAT**, en console ou au contrôleur. Ils sont toujours en slip : quand tu relâches, le morceau reprend là où il en serait.

| | |
|---|---|
| `repeat D 1/2` / `repeat D off` | **beat repeat** : répète les derniers temps *déjà joués* (de 1/32 à 8 temps). Le roll, lui, part du temps en cours |
| `freeze D` / `freeze D off` | **freeze** : le son se fige sur l'instant, tenu par un nuage de grains ; la lecture continue dessous |
| `reverse D` / `reverse D off` | **reverse** (censor) : le morceau est lu à l'envers depuis l'instant présent, au même tempo, tant que tu tiens. Aussi `censor D`, et Alt+V maintenu |
| `stutter D` / `stutter D 8` | **stutter** : rolls de plus en plus serrés (½, ¼, ⅛, 1/16 de temps) sur 4 (ou N) temps, à partir du prochain temps, puis retour en place |

Pads REPEAT : cinq tailles de beat repeat, FREEZE et REVERSE se tiennent (enfoncés) ; STUTTER se déclenche d'un clic (4 temps) ou d'un clic droit (8 temps). Au contrôleur : `map note 41 repeat a 1/2`, `map note 42 freeze a`, `map note 43 reverse a`.

- Pendant le reverse, le morceau est lu directement : ni keylock ni transposition, la hauteur suit la vitesse (comme pendant un frein). Si le tempo du deck est loin de celui du morceau, on l'entend le temps du geste.
- Dans une boucle, le reverse en sort par le bas ; au relâchement, on retombe dans la boucle.

### Transitions automatiques

| | |
|---|---|
| `mix a b 16` | transition de A vers B sur 16 mesures (`mix b` : depuis le deck qui joue ; `Alt+M` : vers le deck actif) |
| `mix cancel` | arrête la transition en cours, les deux decks restent ouverts |
| `mixbars 8` | longueur par défaut des transitions (16 mesures) |
| `automix` / `automix soiree` / `automix off` | enchaîne tout seul, d'après les suggestions ou dans l'ordre d'une liste |

Une transition part **sur la prochaine mesure**, calée sur le tempo :
1. B est synchronisé, ses basses sont coupées et il est lancé sur son « un » ;
2. le fondu se fait au crossfader si A et B sont de part et d'autre, sinon aux volumes, un pas par temps ;
3. à mi-chemin, sur une mesure, les basses passent de A à B ;
4. à la fin, A s'arrête, puis ses basses et son volume reviennent, prêts pour le morceau suivant.

L'en-tête montre `⇄ A→B 5/16`. Tu peux toucher à tout pendant ce temps (filtre, écho, EQ des aigus…). `mix cancel` rend la main.

**Automix** : pour une pause, ou en fin de soirée. Platine charge sur l'autre deck le meilleur morceau suggéré, ou le suivant de la liste qui n'est pas encore passé. Le moment de la transition dépend de la [structure](#structure-des-morceaux) du morceau en cours :
- s'il a une outro d'au moins 8 mesures, la transition part au **début de l'outro** ;
- sinon, elle est calée pour finir 8 temps avant la fin, raccourcie si le morceau est court ;
- si le morceau suivant a une intro plus courte que la transition (8 mesures, par exemple), la transition prend sa longueur : son kick et ses basses arrivent au bon moment.

Un morceau qui boucle n'est jamais quitté. L'en-tête affiche `AUTO`, et le journal dit ce qui a décidé (« début de l'outro → transition sur 16 mesures »). Écoute quand même le résultat.

### Pilote automatique : Platine mixe seule

**PILOTE** (en haut, l'onglet PILOTE, ou `pilote on`) donne les commandes à Platine. Elle choisit, charge, cale et enchaîne les morceaux toute la soirée, et explique chaque décision dans l'onglet PILOTE et le journal :

1. **le suivant** : ta file d'attente (ou le [plan de soirée](#planifier-la-soirée)) d'abord ; sinon le meilleur de la bibliothèque selon le tempo, la tonalité, l'énergie voulue (celle du plan, sinon selon le style), la variété (pas deux fois le même artiste en 4 morceaux, des dossiers qui changent), tes étoiles et les **demandes du public** (une demande trouvée dans ta bibliothèque passe devant, puis elle est marquée jouée). Pose toi-même un morceau sur l'autre deck : il le prend ;
2. **la transition** est décidée d'après la structure des deux morceaux :
   - fondu calé sur l'intro du suivant et l'outro du sortant ;
   - filtre si les tonalités jurent ;
   - reverb si l'énergie redescend ;
   - écho (ou spinback) avec **saut de tempo** si les tempos sont trop éloignés (124 → 174) ;
3. **le moment** : sur une phrase de 8 mesures, au début de l'outro (en style énergique, après le deuxième drop), avec la place de finir ; le suivant démarre au bon endroit (après son intro pour une sortie franche) ;
4. **l'harmonie** : une transposition d'un ou deux demi-tons quand elle accorde vraiment les deux morceaux ;
5. **le tempo** glisse ensuite en douceur (0,3 % par mesure) vers celui du nouveau morceau ;
6. **l'outro prolongée** : si le morceau finit avant que le suivant soit prêt, ses 4 dernières mesures bouclent en attendant ;
7. **les animations**, dosées de 0 à 3 :
   - 1 : écho sur la fin du sortant ;
   - 2 : en plus, le suivant entre filtré et s'ouvre ;
   - 3 : en plus, un éclat de reverb quand les basses changent ;
8. **le filet de sécurité** : jamais de silence. Rien ne joue ? Il lance le morceau prêt, ou en charge un. Un deck qui joue sans qu'on l'entende ? Il remonte le crossfader et le volume. Un blanc de plus de 4 s ? Il enchaîne tout de suite. Un morceau qui ne se charge pas ? Il en prend un autre ;
9. il utilise C ou D quand A ou B porte un set `.dj`, et les affiche.

Trois styles : **doux** (fondus de 32 mesures, énergie stable), **équilibré** (16 mesures, énergie qui monte doucement), **énergique** (8 mesures, on sort après le deuxième drop). Tu gardes la main à tout moment :

- **MAINTENANT** : enchaîner à la prochaine mesure ;
- **+8 MESURES** : rester sur ce morceau ;
- **AUTRE** : un autre suivant ;
- **🎧 ESSAI** (`pilote essai`) : écouter d'avance, au casque, la transition qu'il a prévue ;
- **ANNULER** : arrêter la transition ;
- `pilote off` : reprendre les commandes.

Les morceaux pas encore analysés sont possibles en dernier recours (ils le sont au chargement) ; une bibliothèque analysée et notée (énergie) donne de bien meilleurs choix.

En console : `pilote`, `pilote ?` (le suivant prévu, la transition et les dernières décisions), `pilote style doux|equilibre|energique`, `pilote fx 0..3`, `pilote maintenant|prolonger|autre`, `pilote essai`.

**Écouter sa transition avant qu'elle parte.** Dès que le pilote a décidé (« « Un » → « Deux » : filtre sur 8 mesures, mesure 65 »), `pilote essai` la rend et la joue dans le casque, comme [`essai`](#répéter-une-transition-au-casque) le fait pour les tiennes : le morceau qui sort est pris là où il sera quand elle partira (sa mesure de sortie), celui qui entre sur sa mesure d'entrée, avec le saut de tempo s'il y en a un. La salle n'entend rien, la console et le plan du pilote ne bougent pas. Si elle ne te plaît pas : AUTRE, +8 MESURES, ou une règle (`pilote interdit filtre`). `essai stop` arrête l'écoute.

- L'essai part de la console telle qu'elle est maintenant : ce que tu changes d'ici la vraie transition (un filtre, un volume) ne s'y entend pas. Tant que le suivant n'est pas chargé et analysé, il n'y a rien à essayer : Platine le dit.

**Ses règles.** Tu fixes ce qu'il ne doit jamais faire, et il s'y tient (elles restent quand tu coupes le pilote, et **d'une soirée à l'autre** : Platine les rappelle au lancement) :

| | |
|---|---|
| `pilote interdit echo frein` / `pilote autorise echo` | transitions qu'il ne fait jamais : remplacées par la première permise de fondu, basses, filtre, boucle… |
| `pilote seulement fondu basses` / `seulement off` | rien d'autre que celles-là |
| `pilote bpm 120 130` / `bpm off` | tempo des morceaux qu'il choisit (le double et la moitié comptent : 64 bpm passe pour 128) ; les morceaux pas encore analysés attendent |
| `pilote evite daft punk` / `prefere disco` / `off` | mots du nom ou du dossier à écarter, ou à faire passer devant |
| `pilote verrou b` · `verrou tempo` · `verrou ton` / `verrou off` | il ne charge rien sur le deck B · ne fait pas glisser le tempo (ni pont de tempo) · ne transpose pas |
| `pilote regles` / `regles off` | les voir / tout effacer (elles ne reviendront pas au prochain lancement) |
| `pilote simule 8` | ses 8 prochains choix avec ces règles, à partir du morceau en cours, **sans rien charger** |

Ta file d'attente passe toujours avant les règles de choix (c'est toi qui l'as faite). L'onglet PILOTE affiche les règles, avec EFFACER et SIMULER. Seuls les verrous de deck ne sont pas gardés pour la soirée suivante : ils tiennent à ce qui est posé sur le deck ce soir-là.

### Le pilote apprend ton style

`style apprends` relit tes scripts de soirée (`.mix`, dans « Musique\Platine » ; un autre dossier : `style apprends D:\mix\soirées`). Pour chaque transition, Platine retrouve qui entrait, quand l'autre s'est arrêté et ce que tu as fait entre les deux : basses coupées, filtre, écho, boucle, roll, reverb, coupure nette… Il en tire ton profil, par exemple « basses 50 % (8 m) · filtre 28 % (4 m) · écho 14 % (1 m) », gardé pour les soirées suivantes.

Ensuite, quand rien n'impose une transition précise (même tempo, tonalités qui vont ensemble, pas de structure particulière), le pilote et **AUTO** choisissent comme toi : chaque genre revient selon sa part dans tes soirées, sur ta longueur habituelle. Si les tempos sont trop loin ou si la structure demande autre chose, leur choix passe d'abord. La console dit quand c'est ton style qui a choisi (« ton style : filtre (28 % de tes transitions) »).

| | |
|---|---|
| `style` | ce que Platine a appris |
| `style on` · `style off` | s'en servir ou non (ligne **TON STYLE** de l'onglet PILOTE) |

- Il faut des scripts : `script on` (ou `rec on`) pendant que tu mixes. Les répétitions au casque (`essai…`) ne comptent pas.
- Platine reconnaît les gestes, pas l'intention : une transition faite à la main au crossfader, sans autre geste, compte comme un fondu (ou une coupure si elle dure moins de 2 mesures). Le pont codé et les transitions par stems ne sont choisis que s'ils sont possibles.

### Transitions en un geste

Sous le crossfader, seize boutons enchaînent du morceau qui joue vers l'autre deck prêt, **sur la prochaine mesure** (aussi en console : `tr echo`, `tr filtre a b 8`, `tr` seul pour la liste) :

| | |
|---|---|
| **AUTO** (`tr auto`) | Platine regarde les deux morceaux et choisit, en disant pourquoi : tempos trop éloignés → écho ; un peu différents → pont ; tonalités qui frottent → filtre ; énergie qui monte vers un drop → drop ; qui redescend → reverb ; sinon basses (16 mesures si l'outro et l'intro ont la place) |
| FONDU (`tr fondu`) | la transition MIX : fondu au crossfader, basses échangées à mi-chemin |
| BASSES (`tr basses`) | le suivant entre sans basses, puis **échange franc des basses** sur le « 1 » à mi-parcours, et le sortant s'efface (8 mesures) |
| FILTRE (`tr filtre`) | le sortant monte en passe-haut pendant le fondu, les basses s'échangent à mi-chemin |
| ÉCHO (`tr echo`) | echo out sur le dernier temps, le suivant tombe sur le « 1 » pendant la traîne |
| BOUCLE (`tr boucle`) | le sortant boucle 4 temps, la boucle se resserre (2, puis 1 temps) pendant que son filtre monte et que le suivant entre (4 mesures) |
| ROLL (`tr roll`) | sur une mesure, le sortant répète 1 temps, ½, ¼, ⅛ (la montée de caisse claire), puis coupure sur le suivant |
| DROP (`tr drop`) | le suivant est calé sur son premier drop ; une mesure de montée (filtre et écho sur le sortant), puis on tombe droit dedans |
| HACHE (`tr hachage`) | le sortant est haché en doubles croches (gate) de plus en plus fort pendant le fondu (2 mesures) |
| JET (`tr jet`) | un flanger « avion » balaie le master pendant un fondu court (2 mesures) |
| REVERB (`tr reverb`) | la reverb du master monte sur le sortant, qui s'éclaircit ; le suivant entre quand elle se coupe, sa traîne s'éteint seule |
| PONT (`tr pont`) | pour deux tempos différents : keylock sur les deux decks, **le tempo glisse** vers celui du suivant pendant un long mélange (16 mesures) avec échange des basses |
| STEMS (`tr stems`) | **passage couche par couche** quand les deux decks ont leurs stems (8 mesures) : la batterie du suivant entre d'abord, puis sa basse remplace celle du sortant, puis sa mélodie pendant que la batterie du sortant s'arrête, enfin sa voix quand celle du sortant se tait |
| FREIN / SPIN (`tr frein`, `tr spinback`) | une mesure de freinage (ou un spinback), puis le suivant sur la mesure d'après |
| COUPE (`tr coupure`) | coupure nette sur la mesure |

Le bouton « 4 m » règle la longueur des transitions longues, en orange (1 à 32 mesures ; clic droit : plus court). En console, sans nombre, chacune prend sa longueur habituelle (`tr basses` : 8, `tr pont` : 16…). Le suivant est synchronisé et lancé pile sur son temps. ✕ ANNULER (ou `mix cancel`) arrête en route et remet le filtre, la boucle, le roll, le gate et l'effet du master comme avant.

Le pilote automatique varie aussi ses mélanges : là où il aurait fait un fondu (même tempo, tonalités qui vont ensemble), il tourne entre fondu, basses, boucle, filtre et hachage en style équilibré, fondu, basses, roll, hachage, jet et boucle en style énergique, fondu, basses et filtre en style doux, et plonge dans le drop du suivant quand l'énergie monte. Quand les deux morceaux ont leurs stems, AUTO choisit le passage par stems plutôt que l'échange des basses, et le pilote l'utilise une transition sur deux là où il aurait fait un fondu ou des basses.

### Répéter une transition au casque

Avant de lancer une transition pour de vrai, tu peux l'écouter au casque : Platine la rend en quelques secondes, à partir de l'état exact de la console (morceaux, positions, volumes, EQ, crossfader), pendant que la salle continue d'entendre le morceau qui passe.

| | |
|---|---|
| **🎧 ESSAI** (à gauche des transitions) | active le mode essai : les boutons de transition (en bleu-vert) la répètent au lieu de la lancer. Pendant l'écoute, « 🎧 ESSAI 42 % » : clic pour l'arrêter |
| `essai fondu` · `essai filtre a b 8` · `essai` | la transition (`essai` seul : AUTO), dans le casque |
| `essai stop` | arrête l'écoute : le casque revient à la pré-écoute |

La répétition commence là où tu en es et s'arrête deux mesures après la fin de la transition (deux minutes au plus). Rien ne bouge sur la console et aucune transition ne part. Pendant l'écoute, le casque ne joue que la répétition ; en mode split, elle est à gauche et la salle à droite. Sans casque configuré (`casque <sortie>`), elle est seulement écrite en WAV.

L'essai est aussi écrit en script `.mix` (`%LOCALAPPDATA%\platine\repetitions\essai.mix`, et le WAV à côté) : ouvre-le dans la [timeline](#timeline-du-mix), déplace une ligne (l'échange des basses plus tôt, par exemple), et `script rendu` le refait.

- Une transition qui dépend de ce qui se passera d'ici là (une boucle posée entre-temps, un tempo qui bouge) sonnera différemment pour de vrai. La répétition est fidèle à l'état du moment où tu la demandes.
- Sur un morceau long à décoder, le rendu prend quelques secondes de plus : « 🎧 ESSAI … » s'affiche pendant ce temps.

### Pont codé entre deux morceaux

**⌬ PONT CODÉ** (ou `pontcode a b 16`) écrit un set `.dj` sur mesure pour passer d'un morceau à l'autre, puis le joue pendant la transition. Ce set rejoue en code la batterie, la basse et les accords des deux morceaux, lus dans leurs stems.

| Mesures | Ce qu'on entend |
|---|---|
| 1 – 2 | le code monte sous A et joue sa batterie, sa basse et ses accords |
| 3 – 8 | A s'efface, le code tient seul la phrase ; les charlestons de B arrivent deux mesures avant lui, et le kick respire sur le dernier temps |
| 9 | B entre sous le code, qui joue maintenant ses parties à lui |
| 9 – 16 | B monte, puis le code s'efface : à la fin, son deck est libéré |

Le pont part au début d'une phrase de 16 temps de A si elle arrive dans les 4 mesures (sinon sur la mesure suivante, au moins une mesure devant), et dure 4 à 32 mesures (le bouton « 4 m » ; `pontcode` seul : 16). Le code joue sur un deck libre, hors du crossfader, et le fichier est écrit à côté de tes sets (« *A* → *B* (pont codé).dj »). Tu peux le modifier en direct comme n'importe quel set.

Si les tonalités ne vont pas ensemble, la dernière demi-mesure de A devient l'**accord pivot** : la dominante de B (par exemple F7 avant un si bémol mineur), basse sur sa fondamentale. B arrive alors comme une résolution. Il faut deux decks pour les morceaux et un troisième de libre ; les stems manquants sont préparés d'abord (« ⏳ »), puis le pont part. ✕ ANNULER rend leurs volumes à A et B et laisse le code jouer (`eject` pour l'arrêter).

- C'est la transcription de [« Du morceau au code »](#remix--capturer-mashup-du-morceau-au-code) : une esquisse fidèle à la grosse caisse et à la basse, plus approximative sur le reste. Le pont reprend les 4 premières mesures de chaque morceau en boucle.
- B doit être en pause sur son point de départ ; s'il joue déjà, utilise une transition normale.

### Montée codée avant un drop

**▲ MONTÉE** (ou `montee a 4`) écrit un set `.dj` de montée et le cale pour qu'il finisse pile sur le prochain drop du morceau qui s'entend (lu dans sa [structure](#structure-des-morceaux)).

| Moment | Ce qu'on entend |
|---|---|
| la montée (2 à 8 mesures, le bouton « 4 m ») | une caisse claire qui se resserre (noires, croches, doubles croches) et un riser qui monte ; le morceau passe peu à peu au passe-haut |
| le dernier temps | silence : la caisse claire s'arrête et le morceau se tait |
| le drop | crash et 808 du code ; le morceau revient d'un coup, filtre et volume d'avant |

Le code joue sur un deck libre, hors du crossfader, puis ce deck est libéré à la fin de la mesure du drop. Le fichier est écrit à côté de tes sets (« montée — *morceau*.dj »). Sans drop repéré (ou sans morceau), la montée part à la prochaine mesure et le « drop » est celui du code. `montee off` l'annule.

- Le drop est celui que l'analyse a trouvé : sur un morceau sans vrai drop, la montée tombe au début du corps suivant. La montée doit tenir avant le drop : s'il reste moins de mesures que demandé, Platine prend le drop d'après.

### Variations génératives

`varie c` (ou **✱ VARIE** sur un deck `.dj`) fait varier le set tout seul. Toutes les 8 mesures, une nouvelle variation de son code entre : un charleston en plus, une caisse claire déplacée, un coup enlevé, un hat qui s'ouvre, une note qui monte d'un degré dans la gamme du morceau. Ce qui a changé s'écrit dans la console (« ✱ C variation 3 : hats : +1 hh (pas 8) · lead : e4 → f4 »).

| | |
|---|---|
| `varie c 0.6 toutes 4` | audace (0.3 par défaut : 2 changements ; 1 : 4 changements) et période en mesures |
| `varie c off` (ou clic sur ✱ VARIE) | retour au code du fichier, à la prochaine mesure |
| `varie c garde` (ou clic droit) | la variation qui joue est écrite dans le fichier (elle entre dans l'historique) |
| `varie c verrou kick bass` / `varie c libre [kick]` | ces pistes ne bougent plus (ni par les variations, ni par le [morphing](#morphing-entre-deux-sets)) / les rend (sans nom : toutes). `varie c verrou` : la liste |

Les variations partent toujours du code du fichier : elles ne dérivent pas d'une fois sur l'autre. Si tu modifies le fichier pendant ce temps, elles varient autour du nouveau code. Elles ne sont ni écrites ni gardées dans l'historique, mais le [script du mix](#le-mix-devient-du-code) les note, et le rendu les rejoue. Les coups de grosse caisse sur les temps ne bougent jamais : le groove reste posé.

- Seules les pistes à motif simple varient (celles du séquenceur, ou `<[…] […]>` une mesure par élément) ; les motifs avancés restent tels quels.
- **Pistes verrouillées.** Dans la fenêtre, un clic droit sur une piste du set la verrouille (🔒) ou la rend. Le verrou vaut pour les variations et pour le morphing, jusqu'à l'éjection du deck ; il n'est pas gardé pour la soirée suivante. Si tout ce qui peut varier est verrouillé, le code du fichier joue.

### Morphing entre deux sets

`morph c d 8` transforme le set de C en celui de D, un pas par mesure, pendant 8 mesures. On peut aussi viser un fichier : `morph c "breakbeat.dj" 16`. Les pistes présentes des deux côtés changent coup par coup, et leurs réglages chiffrés (gain, filtre, réverb…) glissent ; le tempo aussi. Les pistes de C seul s'éclaircissent jusqu'à disparaître, celles de D seul arrivent coup par coup. À la fin, C joue exactement le code de D. Le fichier de C ne change pas : `reload` y revient, et `morph off` arrête en route.

- Un motif avancé, un autre son ou un autre synthé ne peuvent pas glisser : ils changent à mi-chemin.
- Une piste verrouillée (`varie c verrou kick`, ou `morph c verrou kick`) reste celle de C du début à la fin, arrivée comprise : « C joue le set de D, sauf kick ». Une piste verrouillée que C n'a pas n'entre pas. On peut verrouiller ou rendre une piste pendant le morphing : elle suit à la mesure suivante.

### File d'attente de la soirée

L'onglet **FILE** garde les morceaux à passer, dans l'ordre, même si tu fermes Platine (`%LOCALAPPDATA%\platine\file-attente.m3u8`) :

- ajoute un morceau en le glissant sur l'onglet FILE ou dans la file, par clic droit → « Ajouter à la file d'attente », ou avec « + FILE » dans la barre de préparation ;
- glisse les lignes pour les réordonner, ou sur un deck pour les charger ; → A / → B chargent, × retire ;
- **ORDONNER** range la file pour enchaîner en douceur : à partir de ce qui joue, chaque morceau est suivi de celui dont le tempo et la tonalité se mixent le mieux, en préférant une énergie qui monte doucement ;
- **CHARGER LE SUIVANT** met le premier sur un deck libre ; avec **chargement auto**, le deck d'en face le reçoit dès qu'il est libre (vide, ou avec un morceau déjà passé) ;
- un morceau chargé, d'où qu'il vienne, sort de la file ; l'**automix** suit la file avant les suggestions.

En console : `file`, `file add [D|N]`, `file del N`, `file move N M`, `file ordre`, `file suivant [D]`, `file auto on|off`, `file clear`.

### Planifier la soirée

Dans l'onglet FILE, **PLANIFIER…** prépare toute la soirée : une durée (30 min à 6 h), une courbe d'énergie et les morceaux à prendre (toute la bibliothèque ou une liste). La file d'attente est remplie avec le plan :

- **montée** : du calme au plus fort, d'un bout à l'autre ;
- **plateau** : un échauffement, un long plateau qui ondule, un final ;
- **vagues** : on monte, on respire, on remonte plus haut.

Chaque morceau est choisi pour suivre le précédent en tempo et en tonalité, au plus près de l'énergie voulue à son moment. Cette énergie est celle que tu as notée (préparation) ; sinon elle est estimée d'après le tempo. Ce qui est déjà passé ou chargé est écarté. Un morceau compte pour les trois quarts de sa durée (on entre après l'intro, on sort pendant l'outro).

Le plan démarre avec le premier morceau qui joue. Son bandeau, dans l'onglet FILE, montre la courbe, les morceaux, le moment présent et l'écart : « en retard de 4 min → mixe plus tôt », ou « en avance… → laisse respirer les morceaux ». Il est gardé si tu fermes Platine (`plan-soiree.txt`). En console : `plan 120 plateau @soiree`, `plan` (où en est la soirée), `plan off`.

### Structure des morceaux

Au chargement, Platine repère les grandes parties de chaque morceau, sur sa grille : intro, corps, breaks, drops et outro. Il découpe le morceau en blocs de 4 mesures et les classe d'après les basses :
- un bloc **sans kick** (les basses ne pulsent plus) est un **break** ;
- un bloc **avec kick mais peu chargé** fait partie de l'intro ou de l'outro « DJ » ;
- un bloc **plein** fait partie du corps.

L'intro court jusqu'au premier bloc plein et l'outro suit le dernier. Le retour du plein après un break est un **drop**.

| | |
|---|---|
| `struct a` | « intro 16 mes. · corps 17 (32) · break 49 (16) · drop 65 (32) · outro 97 (16) », et où en est la lecture |
| `jump a drop` / `break` / `outro` | saute à la prochaine section de ce type, à la même place dans la mesure (reste en phase) |
| `cues a` / `cues a auto` / `cues a clear` | liste / recalcule / retire les cues automatiques |
| `autocue off` / `on` | ne plus / de nouveau les poser au chargement |

**Cues automatiques** : au chargement, Platine pose un hot cue au début de chaque section (intro, corps, break, drop, outro), sur les emplacements que tu n'as pas pris, dans l'ordre. `hot a 4` saute donc au break comme à un cue posé à la main, depuis le clavier (`Maj+F4`) ou le contrôleur. Ils ne sont jamais enregistrés : tes propres cues restent les seuls gardés avec le morceau. Pour mettre le tien à la place d'un cue automatique, libère l'emplacement (`hot a 4 del`) puis pose-le (`hot a 4`).

À l'écran :
- la ligne du deck affiche la section en cours et ce qu'il en reste (`BREAK 6`) ;
- dans la vue d'ensemble, les breaks sont sur fond bleu, l'intro et l'outro sur fond gris ;
- sur la forme d'onde défilante, un repère marque le début de chaque section : magenta pour un drop, bleu pour un break, jaune pour l'outro.

La détection suppose que la grille est juste (`grid D` la corrige, et la structure est recalculée). Un morceau sans passage plein (ambient, interlude) n'a pas de structure. Comme pour la tonalité, c'est une aide : vérifie à l'oreille sur tes morceaux.

### Console : une tranche par deck

Comme sur une table de mixage, chaque deck a son volume, son EQ 3 bandes et son filtre, avant le crossfader. Le master garde son propre filtre et son isolateur (`filter`, `eq`, `kill`).

| | |
|---|---|
| `vol D 0.8` | volume de la tranche |
| `eq D low 0` / `kill D low` / `eq D reset` | EQ de la tranche (0 … 1.5) / coupe ou rétablit une bande / tout au neutre |
| `filter D -0.4` | filtre de la tranche (négatif = passe-bas, positif = passe-haut) |
| `assign D a` / `b` / `thru` | côté du crossfader, ou hors crossfader |
| `cue D` | pré-écoute du deck au casque (avec `--cue`), après son EQ |

### Instantanés de console et macros

Un **instantané** garde toute la console : volumes, EQ, filtres et côtés des quatre decks, crossfader, isolateur et filtre du master, échos, effets rythmiques et rack d'effets du master.

| | |
|---|---|
| `instant 1` | garde la console telle qu'elle est dans l'emplacement 1 (de 1 à 8) |
| `rappel 1` | y revient d'un coup |
| `rappel 1 8` | y revient en 8 mesures, à partir de la prochaine mesure : les réglages glissent, un effet qui s'allume entre à zéro, un effet qui s'éteint sort à la fin |
| `rappel stop` | un rappel en fondu s'arrête où il en est : la console y reste |
| `rappel annule` | il s'arrête, et la console revient d'un coup où elle était avant le rappel |
| `instant` / `instant 1 off` | ce qui est gardé (● : la console y est en ce moment) / libère l'emplacement |

Dans la fenêtre, onglet EFFETS : huit boutons. Clic : rappelle ; Maj+clic : en 4 mesures ; clic droit (ou clic sur un bouton vide) : garde. Pendant un rappel en fondu, les curseurs, les potards et le crossfader affichés suivent le fondu pas à pas, et l'onglet montre où il en est (« ▸ 2 · 45 % ») avec **STOP** et **ANNULER**. Une transition en cours (`mix`) doit d'abord se finir.

- Arrêter un rappel ne touche à rien d'autre : un stutter ou une transition programmés continuent. `mix stop`, lui, oublie tout ce qui est programmé : un rappel en fondu s'arrête alors où il en est.
- Un nouveau `rappel` pendant un fondu part de là où la console en est.
- Un réglage que le fondu pilote et que tu bouges à la main pendant ce temps est repris par le fondu au pas suivant : `rappel stop` d'abord. Les autres réglages restent à toi.

Une **macro** pilote plusieurs réglages d'un seul geste. Chaque réglage a sa course : sa valeur quand la macro est à 0, et sa valeur quand elle est à 1.

| | |
|---|---|
| `macro montee filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6` | définit (ou remplace) la macro « montee » |
| `macro montee 0.7` / `macro montee 70` | la règle (0 … 1, ou en pourcentage) |
| `macro` / `macro montee off` | la liste / la retire |
| `map cc 30 macro montee` | sur un potard du contrôleur |

Réglages possibles : `vol D`, `filtre D`, `eq D low|mid|high`, `echo D`, `fxamt D`, `xf`, `effet echo|reverb|phaser|flanger|filtre`, `master filtre`, `master eq low|mid|high`. Une course peut descendre (`master eq low 1..0`). Dans la fenêtre, chaque macro a son curseur dans l'onglet EFFETS. Instantanés et macros sont gardés dans `%LOCALAPPDATA%\platine\console.txt`.

### Platine vinyle, micro, ou ce que joue le PC

```powershell
platine devices                                   # liste aussi les entrées
platine live set.dj --input "Line In"             # la carte son où arrive ta platine
platine live set.dj --input pc                    # capte ce que joue le PC (sortie par défaut)
platine live set.dj --input "pc:CABLE Input" --device "Haut-parleurs"
```

L'entrée arrive sur le premier deck libre à partir de B, avec sa tranche : volume, EQ, filtre, crossfader et casque. Au lancement, si le crossfader coupe son côté, il passe au milieu : tu entends le set et l'entrée ensemble (`xf a` / `xf b` pour n'en garder qu'un). `load c input` en cours de soirée ne touche pas au crossfader. `load c input` la déplace. Le tempo d'un vinyle n'est pas connu d'avance : `follow` fait suivre au set le tempo de l'entrée, qu'il réanalyse toutes les 2 s. `follow off` arrête de le suivre.

`--input pc` capte la musique d'un autre lecteur, mais il faut que ce lecteur joue sur **une autre sortie** que Platine, sinon le son bouclerait (Platine refuse ce cas). Avec un câble virtuel (VB-Cable, Voicemeeter) :
1. le lecteur joue dans le câble ;
2. Platine le capte par `--input "pc:CABLE"` ;
3. Platine sort sur tes enceintes.

> **Spotify, Deezer, Apple Music…** n'offrent pas d'accès direct à leur flux audio, qui est chiffré (DRM), et leurs conditions d'utilisation interdisent de le capter ou de le diffuser. Techniquement, `--input pc` l'entend comme n'importe quel son du PC. C'est utilisable pour t'entraîner chez toi, **pas pour jouer en public**. Pour mixer en soirée, utilise des fichiers que tu as achetés (Bandcamp, Beatport…).

### Ton contrôleur DJ

```powershell
platine midi                                       # trouve le nom de ton contrôleur
platine live set.dj --midi-ctl "DDJ"               # puis, dans Platine :
learn
```

`learn` demande les contrôles un par un, pour les decks A et B puis le crossfader :
- play, CUE, sync, keylock, casque ;
- hot cues 1 à 4, boucle ;
- volume, EQ aigus / médiums / basses, filtre ;
- pitch, jog.

Touche le bouton ou tourne le potard demandé. `skip` passe un contrôle absent. À la fin, Platine écrit `controleur.map` à côté du set et le recharge **automatiquement** aux lancements suivants ; `--map autre.map` en choisit un autre. Le fichier se modifie à la main, avec la même syntaxe que les `map` d'un set :

```
map note 11 ch 1 play a         // ch : canal MIDI (1 à 16), si le contrôleur en utilise un par deck
map note 12 ch 1 cuepoint a
map note 0 ch 8 hot a 1         // hot cues 1 à 8 ; aussi : sync a, keylock a, keysync a, loop a 4, jump a -16
map note 20 ch 1 loop a /2      // boucle ÷2 ; loop a x2 la double
map note 21 ch 1 echo a         // écho ; aussi : echoout a, brake a
map note 22 ch 1 roll a 1/8     // roll tant que le pad est enfoncé ; aussi : slip a, spinback a, repeat a 1/2, freeze a, reverse a
map note 23 ch 1 fx a gate      // effet rythmique (gate ou flanger ; le même bouton le coupe)
map cc 34 ch 1 fxamt a          // dosage de l'effet
map note 24 ch 10 pad 1         // pads 1 à 8 (la LED s'allume pendant le son)
map note 25 ch 10 sample 5 4    // sampler : 4 mesures du master dans le pad 5
map cc 19 ch 1 vol a
map cc 7 ch 1 eq a high         // eq D low|mid|high, filter D
map bend ch 1 pitch a 8         // fader de pitch 14 bits, ±8 % (une plage négative l'inverse)
map cc 33 ch 1 jog a            // jog : pousse / retient en lecture, avance à l'arrêt
```

**Profils de contrôleur.** Un profil, c'est tes affectations sous un nom, indépendantes du set :

| | |
|---|---|
| `controleur` | le fichier d'affectations en service et les profils gardés |
| `controleur garde ddj400` | garde les affectations en vigueur comme profil « ddj400 » |
| `controleur ddj400` | met le profil en service, tout de suite |
| `controleur exporte ddj400 [dossier]` | écrit `ddj400.map` (à côté du set du deck A, ou dans le dossier donné) : un fichier à donner |
| `controleur importe "D:\reçu\xone.map" [nom]` | reçoit un profil ; le fichier est vérifié avant d'être gardé |

Le profil en service est retenu et repris au lancement suivant. L'ordre de choix reste : `--map`, sinon `controleur.map` à côté du set, sinon le profil retenu. Dans la fenêtre : ⚙ Réglages, à côté de l'apprentissage du contrôleur, une pastille par profil. Les affectations liées aux pistes ou aux scènes d'un set (`fader kick`, `mute`, `solo`, `scene drop`) restent dans le set : elles n'auraient pas de sens ailleurs, et le message de `garde` dit combien il en a laissé. Une affectation présente à la fois dans le set et dans le profil ne se déclenche qu'une fois. Les profils sont des fichiers `.map` dans `%LOCALAPPDATA%\platine\controleurs\`.

**LED** : Platine allume les boutons de ton contrôleur selon son état, sur la sortie MIDI du même nom que `--midi-ctl` (sinon, `--midi-led <port>`) :

| Bouton | LED |
|---|---|
| play | allumée en lecture ; clignote en rythme si le morceau est prêt ou attend son départ |
| CUE | allumée à l'arrêt sur le point de cue ; clignote à l'arrêt ailleurs |
| sync, keylock, key sync, boucle, roll, slip, effet, écho, kill, solo, scène, casque | allumée quand c'est actif |
| pad | allumée pendant que le pad joue |
| hot cue | allumée si le hot cue est posé, par toi ou automatiquement |
| mute | allumée quand la piste est coupée |
| tap | flashe sur chaque temps |

Platine envoie un Note On sur la note et le canal du bouton : vélocité 127 pour allumer, 0 pour éteindre. C'est la convention de la plupart des contrôleurs. Certains (pads multicolores, LED sur d'autres notes) en demandent une autre : ils resteront éteints. En quittant, Platine éteint tout.

### Jouer au clavier MIDI

Un clavier MIDI (ou les touches libres de ton contrôleur) joue une piste du set `.dj` en direct, avec le son de la piste. Ce que tu joues peut s'écrire dans le code, quantifié, comme une boucle de looper.

| | |
|---|---|
| `clavier a lead` · `clavier a lead saw` | le clavier joue la piste `lead` du set de A ; elle est créée si elle n'existe pas (`pluck` par défaut, ou le synthé de ton choix). Une piste de batterie (`kick`) joue son son sur toutes les touches |
| `clavier rec` · `clavier rec 8` | boucle de 4 (ou 8) mesures, à partir de la mesure suivante : à chaque tour, ce que tu as joué est écrit dans le motif de la piste, au 16e près |
| `clavier rec off` | fin de l'enregistrement : la dernière prise reste dans le code |
| `clavier efface` | annule la prise : le motif d'avant revient |
| `clavier port 1` | choisit l'entrée MIDI quand plusieurs sont branchées (`clavier` les liste) |
| `clavier off` | désarme le clavier |
| pastille **♫ CLAVIER** d'un deck `.dj` | clic : arme la piste `lead` · reclic : `rec 4` · pendant l'enregistrement « ● REC 4m · N » : clic pour arrêter · clic droit : désarmer |

Les notes tenues s'écrivent avec `_`, les accords avec `[c4,e4,g4]` ; une note qui déborde sur la mesure suivante y est renommée. La vélocité règle le volume de chaque note. Comme toute modification du set, la prise est dans l'historique (`back`).

- Le clavier n'est pas un piano de concert : la latence est celle de la carte son (souvent 10 à 20 ms), et une note jouée juste avant le temps est rangée sur ce temps.

### Harmonie en direct : jouer juste sur le morceau

Le clavier peut suivre la tonalité du morceau qui passe : plus de fausse note, même sans connaître la gamme.

| | |
|---|---|
| `clavier gamme` · `clavier gamme Am` | chaque touche joue la note de la gamme la plus proche (entre deux, celle du dessus) : les touches noires d'un la mineur tombent juste |
| `clavier accords` · `clavier accords 8A` | chaque touche joue l'accord de son degré dans la gamme (une touche, trois notes) |
| `clavier libre` | retour au clavier normal |
| `accords a` | les accords justes sur le morceau de A, degré par degré (`i a2'min · ii° b2'dim · III c3'maj …`) |
| onglet **ACCORDS** des pads d'un deck | 8 pads : les 7 degrés de la gamme du deck et la tonique à l'octave (« i Am », « iv Dm », « VI F »…), couleur par degré ; maintiens un pad pour tenir l'accord. Les pastilles ACCORDS, GAMME et LIBRE règlent le clavier MIDI |

La tonalité vient de ce que tu donnes (`Am`, `F#m`, `Bb`, `8A`), sinon du morceau qu'on entend, transposition KEY SYNC comprise. Les pads d'accords jouent sur une piste `accords` (un `supersaw` doux) créée dans le premier set `.dj` chargé : il en faut un (`platine new monset.dj`, puis `load c monset.dj`). En mode accords, ce que tu enregistres avec `clavier rec` s'écrit en accords `[a3,c4,e4]`.

- La tonalité est celle que l'analyse a trouvée : sur un morceau modal ou qui module, les accords « justes » peuvent sonner à côté. Donne-la alors toi-même (`clavier accords Dm`).
- Les accords sont des triades de la gamme (majeur, mineur, diminué) : pas de septième ni d'accord emprunté.

### Clavier virtuel

Pas de clavier MIDI sous la main ? **⌨ VIRTUEL** sur un deck `.dj` ouvre un clavier de deux octaves. Il joue exactement comme un clavier branché : la piste armée (`lead` par défaut, armée à l'ouverture), le mode GAMME ou ACCORDS, l'enregistrement `clavier rec`.

| | |
|---|---|
| souris | clic sur une touche : la note tient tant que le bouton est enfoncé ; glisse d'une touche à l'autre ; plus bas sur la touche = plus fort |
| clavier de l'ordinateur | Q S D F G H J K L M : les blanches, de do à mi ; Z E T Y U O P : les noires |
| W / X | une octave plus bas / plus haut |
| C / V | vélocité moins / plus (aussi le curseur) |
| **⌨ CLAVIER** | coupe ou rétablit le clavier de l'ordinateur |

Les touches suivent leur place sur le clavier, pas leur lettre : en QWERTY, ce sont A S D F… et W E T Y…. Le clavier de l'ordinateur ne joue pas pendant que tu tapes dans un champ (ligne de commande, éditeur), et Alt+lettre garde ses raccourcis.

- Un clavier d'ordinateur ne laisse pas toujours passer plus de 3 ou 4 touches enfoncées ensemble (selon le modèle).

### Avec Rekordbox, Traktor, Serato, Ableton… (Ableton Link)

```powershell
platine live set.dj --link          # ou en cours de set : link / link off
```

Platine rejoint la session **Ableton Link** du réseau local : même machine, ou un autre PC sur le même Wi-Fi. Le tempo est partagé dans les deux sens et la mesure est alignée. L'en-tête affiche `Link ● 2` (2 autres participants). Activez Link dans l'autre logiciel :
- dans Rekordbox et Traktor, c'est le bouton **LINK** ;
- dans Serato, Ableton Link s'active dans les réglages.

À la première utilisation, le pare-feu Windows peut demander d'autoriser Platine sur le réseau privé.

Pour synchroniser une machine ou un logiciel **sans Link**, utilise l'horloge MIDI (voir [Synchro MIDI](#synchro-midi)).

### Pendant la soirée

**Historique (tracklist)** : un morceau est noté quand il a joué 30 s **dans la salle**, c'est-à-dire volume ouvert et crossfader de son côté. Un morceau écouté seulement au casque ne compte pas. `tracklist` affiche la liste avec les heures. Elle est recopiée au fil de l'eau dans `%LOCALAPPDATA%\platine\historique\AAAA-MM-JJ HHhMM.txt`, prête à publier ou à déclarer.

**Bilan de soirée** : pendant que tu joues, Platine observe ce qui s'entend dans la salle. `bilan` affiche le rapport ; il est aussi écrit en quittant, à côté de l'historique (`… bilan.txt`) :

```
bilan de la soirée (depuis 22:04:12, 2 h 13 de musique, 31 morceau(x) noté(s))
transitions : 29 — 26 propre(s), 3 à revoir
  23:41:05  « Acid Rain » → « Strobe » (48 s)
      hors phase pendant 21 s (jusqu'à 42 ms) — sync coupée ou grille fausse ?
      tonalités qui se heurtent (8A / 3A) — `key D match` aurait pu les accorder
niveau : +5.2 dB à 00:12:40, de « Strobe » à « Opus » — `gain D` ou le fader
limiteur : 1 min 10 à plus de 3 dB (jusqu'à 6.8 dB) — le son a été écrasé : baisse les gains ou le master
```

- une **transition**, c'est quand deux morceaux s'entendent ensemble plus de 4 s ; elle est à revoir si elle a passé plus de 2 s hors phase (plus de 25 ms d'écart, la zone rouge du phasemètre), si les tonalités entendues se heurtent (après key sync), ou si un morceau est étiré de plus de 8 % ;
- le **niveau** de chaque morceau est mesuré quand il joue seul, sur la sortie ; un écart de plus de 4 dB avec le précédent est signalé ;
- le **limiteur** compte le temps où il a réduit le son de plus de 3 dB.

**Coach de mix** : chaque transition est notée sur 10 dès qu'elle finit, dans le journal (`◆ coach — 7.5/10 …`) et sur une carte sous les boutons de transition (verte à partir de 8, dorée à partir de 5, rouge en dessous), avec un conseil :
- **calage** : −3 si les deux morceaux ont été hors phase (plus de 25 ms en moyenne, ou plus de 2 s dans le rouge), −1 au-dessus de 12 ms ;
- **basses** : −1,5 si deux lignes de basse ont joué ensemble plus de 2 mesures, −2,5 au-delà de 8 (« coupe les basses du suivant et échange-les sur le « 1 » ») ;
- **niveau** : −2 pour un creux de plus de 4 dB au milieu du mélange, −1,5 pour une bosse de plus de 3 dB ;
- **tonalités** : −2 si elles se heurtent, −1 si un morceau est étiré de plus de 8 %.

`coach` affiche la moyenne de la soirée, les 8 dernières notes et le conseil qui revient le plus ; `coach off` le fait taire (le bilan garde les notes). Le bilan ajoute la moyenne et le détail des transitions sous 8.

Le bilan repart de zéro au lancement : il n'est pas repris par `restore`.

**Plantage, coupure de courant** : toutes les 5 s, Platine sauvegarde la session. Elle contient les morceaux et leur position, la console, le crossfader, le keylock, le gain, l'écho et l'historique. Si Platine ne s'est pas fermé normalement, il le signale au lancement suivant :
- `restore` recharge tout, chaque morceau à sa place, **en pause** ;
- `restore no` oublie la session.

Une sortie normale (`q`, `Ctrl+C`) efface la session.

**Carte son débranchée** : si la sortie principale décroche (câble USB, pilote), Platine la rouvre dès qu'elle revient et réessaie chaque seconde. Pendant ce temps, le set continue d'avancer dans le moteur : le son revient là où en est la musique, pas là où il s'est coupé. Le casque et l'entrée audio ne sont pas encore reconnectés automatiquement : relance Platine pour eux.

**Fausse manip** : `load` refuse de remplacer un morceau qui joue (`load!` pour forcer). L'echo out et le frein n'agissent que sur un morceau en lecture.

### Enregistrer et diffuser

| | |
|---|---|
| `rec on` / `rec on D:\Sets\samedi.wav` | enregistre ce qui sort (par défaut dans `Musique\Platine\Set AAAA-MM-JJ HHhMM.wav`) |
| `rec off` / `rec` | arrête / montre où en est l'enregistrement |
| `now on` | page « en ce moment » sur ce PC (`http://127.0.0.1:8090/`) |
| `now lan` / `now off` | la même, visible des autres appareils du réseau local / fermée |

`--rec fichier.wav` au lancement fait la même chose que `rec on`. L'en-tête affiche `● REC 12:34` pendant l'enregistrement.

**Chapitres** : à côté du WAV, Platine écrit au fil de l'eau deux fichiers.
- Un `.cue`, le format standard des chapitres, que lisent foobar2000, VLC et les outils de découpe.
- Un `.txt` au format `0:00 Artiste - Titre`. Colle-le dans la description YouTube pour obtenir des chapitres cliquables, ou dans la tracklist d'une mise en ligne Mixcloud.

Un chapitre commence quand le morceau s'entend dans la salle, avec les mêmes règles que l'historique. Le morceau qui joue au moment de `rec on` ouvre le premier chapitre.

**Mix prêt à publier** : à chaque `rec off` (enregistrement de plus de 20 s), Platine prépare en fond une version à mettre en ligne, « Set … (publié).flac » à côté du WAV :
- les silences du début et de la fin sont coupés, avec un fondu d'entrée de 10 ms et de sortie de 3 s ;
- la sonie est amenée à **−11 LUFS** (niveau habituel des mixes en ligne), un limiteur à anticipation garde les crêtes sous −1 dBFS ;
- 16 bits avec dither, en FLAC (sans perte, deux fois plus léger que le WAV) ; une copie MP3 320 kb/s si `ffmpeg` est installé ;
- les chapitres `.txt` et `.cue` suivent, décalés du silence coupé.

`publier` refait le dernier enregistrement, `publier D:Setssamedi.wav` un autre ; `publier lufs -14` vise un autre niveau (−14 pour YouTube et Spotify, qui baissent les mixes plus forts). `publier auto off` ne le fait plus seul. Le WAV d'origine n'est jamais touché.

**Page « en ce moment »** : elle affiche l'artiste, le titre, le tempo et la tonalité du morceau qu'on entend, avec un fondu à chaque changement.
- **OBS** : ajoute une *source navigateur* sur `http://127.0.0.1:8090/`. Le fond est transparent, la carte se pose sur ta vidéo. `?historique` ajoute les morceaux précédents.
- **Écran dans la salle** : ouvre `http://IP-DU-PC:8090/?ecran` après `now lan`, sur une télé ou une tablette, pour un affichage en grand sur fond noir.
- **Source texte d'OBS** : le fichier `%LOCALAPPDATA%\platine\en-cours.txt` contient « ♪ Artiste - Titre ».

La page ne fait que lire : elle ne peut rien commander. Avec `now lan`, n'importe qui sur le même réseau peut la voir ; garde `now on` (ce PC seul) sur un Wi-Fi public.

### Le mix devient du code

Pendant que tu mixes, Platine écrit la soirée dans un script `.mix` lisible : une ligne par geste, à la milliseconde (chargement, play, faders, EQ, filtres, effets, stems, transitions, pilote automatique, modifications des sets `.dj`, notes jouées au clavier). Après la soirée, tu corriges une ligne ratée (une EQ oubliée, une entrée trop tôt), tu en supprimes une, et Platine rejoue le script hors-ligne pour refaire le mix en WAV 24 bits, sans repasser la soirée.

```text
0:00.000  tempo 124 0
0:00.000  charge a "D:\mix\Morceau.flac"  gain 1.12 keylock on
0:00.000  a cue 31.25 play
1:02.437  xf 0.5 8
1:05.020  b eq 0 0
1:30.512  code c "D:\mix\sets\monset.dj"
          | bpm 124
          | kick "bd*4"
2:10.004  // pilote : « Morceau » → « Suivant » : fondu sur 16 mesures, mesure 81 (dans 2:39) — même tonalité, tempos proches
```

Les lignes `// pilote : …` sont les décisions du pilote automatique, notées à leur instant avec leur raison : ce qu'il garde, ce qu'il choisit ensuite, la transition prévue, un tempo qui glisse, un morceau écarté. Ce sont des notes pour relire la soirée : le rendu et la timeline les ignorent.

| | |
|---|---|
| `rec on` | écrit aussi le script, à côté du WAV (« Set … .mix ») ; `rec off` le ferme |
| `script on` · `script on D:\Sets\samedi.mix` | le script seul, sans enregistrer le son |
| `script off` · `script` | ferme le script / montre ses derniers gestes |
| `script rendu` · `script rendu D:\Sets\samedi.mix` | rejoue le dernier script (ou un autre) en « … .rendu.wav », en fond |

```powershell
platine script "D:\Sets\samedi.mix"                       # → samedi.rendu.wav
platine script "D:\Sets\samedi.mix" -o mix.wav --sr 44100
```

Le script commence par l'état de la console au moment où il démarre (morceaux, positions, volumes, EQ, crossfader, pads) : pris en cours de soirée, il se rejoue quand même. Il est écrit toutes les 20 secondes, rien ne se perd si Platine s'arrête.

- **Ce qui ne se rejoue pas** : l'entrée audio (platine vinyle, micro), Ableton Link et une horloge MIDI externe ne sont pas dans le script. Les pads rejouent leur son d'après sa source (fichier, boucle) : un pad capturé puis remplacé rejoue le dernier son.
- Le rendu suit le moteur au bloc près (5 ms) : à l'oreille c'est le même mix, mais pas un fichier identique à l'enregistrement.
- Il faut que les morceaux soient toujours au même endroit sur le disque ; un fichier manquant est signalé (« ⚠ ») et le reste du mix est rendu.

### Timeline du mix

L'onglet **TIMELINE** montre le script `.mix` en courbes : volume, graves, médiums, aigus et filtre de chaque deck, et crossfader. Chaque geste est un point, et les morceaux chargés et la fin du mix sont repérés en haut.

| | |
|---|---|
| OUVRIR | le script en cours d'écriture (`script on`, `rec on`), sinon le dernier fermé ou la dernière répétition (`essai`) |
| glisser un point | change son instant (geste horizontal) ou sa valeur (geste vertical) |
| clic droit sur un point | supprime le geste |
| double-clic sur une courbe | ajoute un geste à cet endroit |
| ENREGISTRER · RENDU | écrit le script (un script encore en train de s'écrire est enregistré à part, en « (édité) ») · le rejoue en WAV 24 bits |

Les points creux sont les gestes datés au temps du maître, posés par les transitions (`à 64 b vol 0.5`) : les déplacer change ce temps, qui reste calé sur la mesure du mix. Les lignes que tu ne touches pas restent telles quelles (commentaires, sources des sets). Un rappel d'instantané en fondu écrit ses pas avec un groupe (`à 64 a vol 0.5 groupe 1`) : la ligne `à-annule 1`, écrite par `rappel stop`, oublie ceux qui restent, et le rendu s'arrête au même endroit que toi.

- Les points des gestes datés au maître sont placés d'après le tempo et la position notés dans le script : une montée de tempo progressive (`rampe`) les décale un peu à l'affichage, pas au rendu.
- Pas de courbe pour les effets, les stems ou les pads : leurs lignes restent dans le script et se corrigent dans un éditeur de texte.

### Demandes du public

`demandes on` ouvre une petite page sur le réseau local et affiche son **QR code** dans la console. Les invités du même Wi-Fi le scannent, écrivent un morceau (« daft punk one more time ») et votent pour les demandes des autres. Tu les vois arriver :

```
✉ demande #3 : « daft punk one more time » → dans ta bibliothèque : One More Time · `demandes load b 3`
♥ 5 votes pour « Strobe » (#1)
✓ demande #3 jouée : « daft punk one more time » (4 vote(s))
```

| | |
|---|---|
| `demandes on` / `demandes on 9000` | ouvre la page (port 8091, ou le suivant libre) |
| `demandes` | la liste, les plus demandées d'abord, avec le fichier trouvé dans ta bibliothèque |
| `demandes load b 3` | charge la demande #3 sur le deck B |
| `demandes ok 3` / `demandes del 3` | marque la #3 jouée / la retire de la page (texte déplacé, doublon) |
| `demandes qr` / `demandes clear` / `demandes off` | réaffiche le QR code / efface tout / ferme la page |

Une demande est cochée « joué » sur la page dès que son morceau entre dans l'historique (30 s dans la salle). La même demande écrite deux fois compte comme un vote.

**Garde-fous** : la page n'est visible que du réseau local ; à la première ouverture, le pare-feu Windows peut demander d'autoriser Platine sur le réseau **privé** (refuse pour le réseau public). Chaque téléphone peut envoyer une demande par minute et voter une fois par demande ; 100 demandes au plus, 80 caractères chacune. La page ne montre jamais tes fichiers, seulement le texte des invités. Ce texte est affiché tel quel, sans filtre : `demandes del N` retire ce qui ne doit pas rester à l'écran.

### Écran public

**ÉCRAN** (en haut, ou `ecran`) ouvre une seconde fenêtre pour un projecteur ou une TV : glisse-la sur l'autre écran, puis double-clic ou F11 pour le plein écran (Échap pour en sortir). Elle montre :

- des visuels calés sur le tempo et sur ce qu'on entend (basses, médiums, aigus lus dans la forme d'onde des morceaux qui jouent, ou le niveau du master pour un set `.dj`). Touches 1 à 6, ou clic pour passer au suivant :
  1. **pulsations** : un cœur qui bat sur les temps, des anneaux, des rayons pour les aigus ;
  2. **onde** : les dernières secondes en miroir, aux couleurs des bandes ;
  3. **sobre** : quatre temps qui s'allument ;
  4. **tunnel** : des anneaux qui foncent vers le public au rythme des temps, plus vite quand l'énergie monte ;
  5. **étoiles** : un champ d'étoiles qui accélère sur les basses ;
  6. **code** : le set `.dj` **en train de jouer** (voir plus bas) ;
- **A** : le VJ automatique change de visuel à chaque nouvelle partie du morceau (intro, break, drop…) ou toutes les 16 mesures, et passe par la vue du code quand un set tourne ;
- les couleurs suivent l'**ambiance** du morceau (chill, sombre, euphorique…), et chaque **drop** déclenche un flash ;
- le morceau en cours, le suivant de la file et le tempo (clic droit ou T pour les cacher) ;
- le QR code des [demandes](#demandes-du-public) quand la page est ouverte : « Demande ta chanson ».

**Le code en action** (visuel 6) : le public voit le live coding comme toi. Pour chaque set `.dj` qui joue, l'écran affiche le fichier avec la mesure et le temps en cours. Chaque ligne de piste s'éclaire quand elle sonne, avec un vumètre dans la marge. Le pas joué du motif est surligné, et à droite défilent les notes de la mesure avec une tête de lecture. Une ligne que tu viens de modifier clignote en vert pendant 4 secondes, une piste coupée est grisée, une erreur s'affiche en rouge. En bas, les dernières commandes tapées (« > mix a b 16 ») ; sans set `.dj`, l'écran montre à la place l'état de la console écrit comme du code (morceaux, tempo, tonalité, volume, stems dosés, crossfader).

## Le langage `.dj`

Une ligne = une piste : `nom [forme d'onde] "motif" paramètres…`. Une ligne **indentée** continue la piste précédente. Commentaires : `//`.

### Réglages globaux

`bpm 124` · `swing 0.1` (0–0.9) · `quant 4` (n'appliquer les changements que toutes les 4 mesures) · `delaytime 0.75` (en temps) · `delayfb 0.45` · `master 1`

Le `bpm` du fichier ne s'impose que si tu le modifies : une rampe lancée en console survit aux sauvegardes.

### Motifs (un motif = une mesure)

| Syntaxe | Sens | Exemple |
|---|---|---|
| `a b c` | pas égaux sur la mesure | `"bd sn bd sn"` |
| `~` | silence | `"~ cp ~ cp"` |
| `_` | prolonge le pas précédent | `"c2 _ _ eb2"` |
| `[a b]` | subdivise un pas | `"bd [hh hh]"` |
| `.` | groupe sans crochets | `"bd bd . hh hh hh"` = `"[bd bd] [hh hh hh]"` |
| `[a, b]` | superpose (accords) | `"[c3,eb3,g3]"` |
| `<a b>` | alterne à chaque mesure | `"<c2 eb2 g1>"` |
| `{a b c}%4` | polymétrie : 4 pas par mesure, le motif déborde | `"{bd sn hh}%4"` |
| `{a b, c d e}` | polymétrie : les couches suivent le pas de la première | `"{bd sn, hh hh oh}"` |
| `a \| b` | un des deux au hasard, à chaque mesure | `"[bd*2 \| bd(3,8)]"` |
| `0..7` | suite de nombres | `"0..7"` = `"0 1 2 3 4 5 6 7"` |
| `a*4` | répète dans le pas | `"hh*8"` |
| `a/2` | s'étale sur 2 mesures | `"[c3 e3]/2"` |
| `a*1.5` `a/1.5` | vitesse à virgule : le motif se décale d'une mesure à l'autre | `"[bd sn hh]*1.5"` |
| `a?` `a?0.3` | aléatoire (50 % / 30 % d'absence) | `"hh*16?"` |
| `a(3,8)` `a(3,8,2)` | euclidien : k coups sur n, rotation | `"bd(5,8)"` |
| `a!3` `a !` | duplique | `"bd!3 sn"` |
| `a@3` | pas plus long | `"c2@3 eb2"` |

Le hasard est reproductible : la même mesure donne le même tirage à chaque passage.

À savoir, pour ne pas chercher longtemps :

- `*N` fait **défiler** une alternance : `"<a b>*2"` joue `a` puis `b` dans la même mesure. Pour répéter sans avancer, c'est `!N` : `"<a b>!2"` joue `a a`, puis `b b` à la mesure suivante. Dans une alternance, `!N` tient une valeur plusieurs mesures : `"<a!2 b>"` donne `a`, `a`, `b`.
- Une alternance dans une alternance avance moins vite : `"<<a b> c>"` ne change de `a` à `b` qu'une fois sur deux. Pour un choix à chaque mesure, `[a | b]`.
- Les nombres d'un rythme euclidien s'écrivent en clair : `"bd(3,8,<1 2>)"` est refusé, `"<bd(3,8,1) bd(3,8,2)>"` passe.
- Un motif tient sur **une ligne** : seuls les paramètres continuent sur la ligne suivante. Un motif trop long se découpe avec `let` (voir [Variables et presets](#variables-et-presets)).
- `arp` répartit les notes de l'accord sur la durée du pas : trois notes font un triolet, quatre des doubles-croches, cinq un quintolet.
- `every N` agit sur la première mesure de chaque groupe de N. Pour une variation en fin de phrase : `every 4 last` (la dernière mesure du groupe), ou `every 8+6` pour viser la septième mesure sur huit.
- `off` est une clé de piste (`off 1/8`) ; pour couper une piste, c'est la commande `mute`.

### Sons

- **Batterie intégrée** (pistes sans forme d'onde) : `bd sn cp hh oh cy sh rim lt mt ht cb 808 rd cl`. `808` est une grosse caisse longue qu'on accorde avec `speed`, `rd` une ride et `cl` des claves.
- **Samples** : place des `.wav` dans `samples/` à côté du set. `samples/vox.wav` devient le son `vox`, et `samples/perc/*.wav` donne `perc:0`, `perc:1`… Un sample porte la priorité sur un son intégré du même nom.
- **Sample découpé** : `sample brk slice 8` coupe `brk` en 8 tranches et le motif joue des **numéros de tranche**. `"0 1 2 3 0 0 6 7"` remonte un break. Sans `slice`, les numéros choisissent la variante (`sample perc` + `"0 2 1"`).
- **Synthés** : `sine tri saw square supersaw pluck fm`, écrits avant le motif (`bass saw "…"` ou `bass synth saw "…"`). Les notes s'écrivent `c4` (= 60), `eb2`, `f#3`, ou en MIDI (`60`). Avec `scale minor root c3`, les nombres deviennent des **degrés de gamme** (`0 2 4 7`).
  Gammes : `major minor dorian phrygian lydian mixolydian harmonic pentamin pentamaj blues chromatic`.
- **Accords nommés** : `c3'min7`, `f3'maj7`, `g2'7`, `d3'sus4`… Ajouter `'1` donne le 1er renversement (`c3'min7'1`). Types : `maj min dim aug sus2 sus4 five six m6 7 maj7 min7 dim7 m7b5 9 maj9 min9 add9 min11`.
- **Arpégiateur** : `arp up` (ou `down`, `updown`, `random`) égrène sur leur pas les notes qui commencent ensemble.

```
chords supersaw "<a2'min7 f2'maj7 c3'maj g2'7>" slow 2 chorus 0.5
arp    pluck    "<a3'min7 f3'maj7>*2" arp updown delay 0.3
```

### Paramètres de piste

| Paramètre | Défaut | Rôle |
|---|---|---|
| `gain` `pan` | 1, 0 | volume, panoramique (-1…1) |
| `lpf` `res` `hpf` | 20000, 0, 0 | filtres (Hz), résonance 0–1 |
| `env` | 0 | enveloppe de filtre (synthés) : la « bassline acid » |
| `att` `dec` `sus` `rel` | 0.005 0.15 0.6 0.15 | enveloppe ADSR (synthés). Pour la batterie, `dec` **multiplie** la longueur du son |
| `legato` | 1 | durée tenue des notes (fraction du pas) |
| `speed` | 1 | vitesse des samples (négatif = à l'envers), accordage de la batterie |
| `begin` `end` | 0, 1 | portion du sample jouée (0.5 = à partir du milieu) |
| `cut` | 0 | **groupe de coupure** : une note coupe les autres notes du même groupe (le charley fermé coupe l'ouvert) |
| `delay` `verb` | 0, 0 | envois vers le delay et la reverb |
| `oct` `trans` | 0, 0 | transposition en octaves / demi-tons |
| `detune` | 0.5 | désaccord du `supersaw` |
| `ratio` `index` | 2, 3 | timbre du synthé `fm` |
| `dist` | 0 | saturation |
| `crush` | 0 | réduction de résolution en bits (16 = propre, 4 = très sale) |
| `coarse` | 0 | sous-échantillonnage (2, 4, 8… : son « lo-fi ») |
| `chorus` | 0 | chorus sur toute la piste (0 à 1) : épaissit et élargit l'image stéréo |
| `phaser` | 0 | phaser sur toute la piste (0 à 1) : balayage tournant |

### Boucles calées au tempo (samples)

| Paramètre | Effet |
|---|---|
| `fit 2` | la boucle dure 2 mesures en changeant sa **vitesse** : la hauteur suit, comme une platine vinyle |
| `stretch 2` | la boucle dure 2 mesures en **gardant sa hauteur** (time-stretch granulaire) ; `speed` devient alors un transpositeur |

```
loop  "brk" slow 2 stretch 2               // une boucle de break, recalée à chaque changement de BPM
vox   "vox:1" stretch 1 speed 1.5          // même durée, une quinte plus haut
cuts  "0 1 [2 2] 3 . 4 5 6 7" sample brk slice 8 fit 1 cut 1   // break redécoupé
```

Le calage se fait au déclenchement de la note : une boucle suit donc une rampe de BPM au fil des répétitions. Avec `slice`, `fit 1` cale le sample **entier** sur une mesure : chaque tranche dure alors 1/8 de mesure.

Chaque valeur peut être **animée** :
- `lpf 800` : fixe ;
- `gain <0.5 1>` : une valeur par mesure ;
- `lpf sin 300 3000 16` : LFO de 300 à 3000 sur 16 mesures (`sin tri saw sqr`) ;
- `gain rand 0.2 0.6` : tirage à chaque note.

Une valeur animée est lue **au départ de chaque note** : une note tenue garde le filtre qu'elle avait en partant. Pour entendre un LFO rapide (la basse « wobble »), il faut rejouer la note plusieurs fois par mesure. La période d'un LFO peut être inférieure à une mesure (`lpf sin 140 2200 0.5`).

### Transformations et outils DJ

| | |
|---|---|
| `fast 2` / `slow 2` | double / divise la vitesse du motif |
| `rev` | motif à l'envers |
| `fast 1.5` | vitesse à virgule : une fois et demie par mesure, le motif retombe sur le temps toutes les 2 mesures (polyrythmie) |
| `ply 2` | répète chaque coup sur place, dans sa durée (`ply 3` : triolets de roulement) |
| `off 1/8` | ajoute une copie du motif décalée d'une croche ; `off 1/16 12` la transpose d'une octave, `off -1/8` la place avant |
| `every 4 fast 2` | une mesure sur 4 : `rev`, `fast N`, `slow N`, `mute`, `degrade P`, `ply N`, `off T` |
| `every 4 last rev` | la **dernière** mesure de chaque groupe de 4 ; `every 8+6 mute` : la septième sur huit |
| `sometimes rev` | une mesure sur deux, au hasard ; `sometimes 0.25 ply 2` : une sur quatre |
| `degrade 0.3` | supprime 30 % des notes au hasard |
| `duck kick 0.8` | **sidechain** : la piste baisse à chaque coup de `kick` (pompage house/techno) |

Un motif est évalué à chaque mesure sur le fil audio : sa densité est bornée à 2048 coups ou pas par mesure (`bd*1000000` est refusé avec un message, l'ancien set continue de jouer).

### Variables et presets

Écris une fois, réutilise partout. Une définition sert aux lignes qui la suivent :

```
let groove = "bd ~ [~ bd] ~"     // un motif
let riff   = "c2 ~ eb2 ~"
let coupe  = 800                 // un nombre
preset dub = lpf 400 res 0.6 verb 0.3   // des paramètres

kick  $groove gain 1.1           // le motif entier
kick2 "$groove hh"               // dans un motif : un seul pas, comme [bd ~ [~ bd] ~]
bass  saw "$riff" lpf $coupe     // comme valeur
pad   supersaw "c3'min7" preset dub    // ou $dub
```

`let` et `preset` sont la même chose (`preset nom` sur une piste est plus lisible que `$nom` pour des paramètres). Une variable inconnue, définie deux fois ou utilisée avant sa définition est une erreur claire. Le `=` est obligatoire : une piste peut toujours s'appeler `let`. Le séquenceur ▦ PAS ignore les définitions ; une piste dont le motif est `$nom` y reste modifiable dans le code.

### Contrôleur MIDI

Les affectations s'écrivent dans le set, donc elles se rechargent avec lui. Lance `platine live set.dj --midi-ctl "nom"`, puis `midi monitor` pour voir les numéros envoyés par ton contrôleur.

```
map cc 21 filter          // potard : filtre DJ (zone neutre au centre)
map cc 22 fader bass      // fader de piste
map cc 23 eq low          // isolateur : centre = neutre, à gauche jusqu'au kill
map cc 24 bpm 118 132     // tempo dans une plage
map cc 25 xfade           // crossfader
map note 36 mute kick     // bouton : bascule
map note 37 kill low      // aussi : solo PISTE, tap, back, play, nudge 10, scene NOM, cue b
map cc 30 macro montee    // potard : une macro de console (plusieurs réglages d'un geste)
```

Si le même port sert d'horloge (`--midi-in`) et de contrôleur (`--midi-ctl`), une seule connexion fait les deux.

Pour un contrôleur DJ (decks, jog, pitch, hot cues), `learn` écrit les affectations pour toi : voir [Ton contrôleur DJ](#ton-contrôleur-dj).

### Remarques non bloquantes

Certaines lignes sont valides mais louches : Platine les joue quand même et l'affiche avec ⚠, en live, dans `check` et dans `render`. Par exemple :
- `swing 2` ramené à 0.9 ;
- `master 0` ;
- une piste qui ne joue aucune note ;
- `fit` sur un synthé ;
- `fit` et `stretch` ensemble ;
- un `duck` sur soi-même ;
- deux `map` sur le même bouton.

## Son

### Diagnostic audio

Le **CPU %** en haut de la fenêtre est la charge audio : la part du temps de chaque tampon passée à calculer le son (100 % = décrochage). Clic dessus, ou `diag` en console :

- **chaîne** : sortie et casque, fréquence, taille du tampon de sortie (échantillons et ms), latence de sortie, entrée audio et sa latence, synchro (interne, Ableton Link, horloge MIDI), transport ;
- **charge** : crête et valeur actuelle, voix, réduction du limiteur ;
- **incidents**, depuis le lancement et depuis ta dernière remise à zéro : rappels en retard de la carte son, blocs trop longs à calculer, blocs muets (moteur occupé), pertes de l'enregistreur et de l'entrée audio, coups non joués (mesure trop chargée), actions datées perdues, libérations sur le fil audio, rappels où le fil audio a alloué de la mémoire ;
- un **conseil** quand un incident arrive (tampon plus grand, applications à fermer, disque plus rapide…).

La **latence de sortie** est celle que la carte son annonce à chaque rappel : le temps entre le calcul d'un bloc et le moment où elle le joue (ce qui attend déjà dans son tampon, plus son propre délai). Elle est souvent bien plus longue que le tampon seul : 40 ms pour un tampon de 10 ms n'a rien d'anormal sous Windows. C'est cette valeur, lissée, qui cale l'horloge MIDI, Ableton Link et le tap tempo sur ce qu'on entend. Si la carte ne l'annonce pas, Platine l'estime à un tampon et le diagnostic le dit (« estimée »). Ce qui se passe après la carte son (une table de mixage numérique, des enceintes sans fil) reste invisible : `--midi-offset` sert à ça.

Avec une entrée audio (platine vinyle, micro, autre table), le diagnostic donne aussi la **latence d'entrée**, de la capture jusqu'à la sortie : l'âge du son quand il arrive dans Platine (la carte son date chaque paquet capturé), son attente dans la file avant le mixage (bornée à 20 ms), et la latence de sortie. La conversion dans la carte elle-même, quelques millisecondes, n'est datée par personne : elle n'est pas comptée. Si la carte ne date pas ses captures, le diagnostic le dit et ne donne que la file et la sortie.

### Banc d'essai

`platine bench` mesure le moteur sans carte son : il calcule des blocs de 512 images à 48 kHz dans cinq scénarios (moteur au repos, set dense, 64 voix, 4 decks avec keylock, soirée chargée) et affiche le temps moyen, le 99ᵉ centile, le pire bloc et la charge (temps de calcul / durée du bloc).

```powershell
platine bench            # 20 s par scénario
platine bench 5 decks    # 5 s, seulement les scénarios dont le nom contient « decks »
```

Utile pour savoir quelle marge ta machine a avant une soirée : au-delà de 50 % de charge environ, il n'en reste plus. À lancer sur le binaire installé (ou `cargo run --release -- bench`) : un binaire de débogage donne des chiffres 10 à 50 fois trop hauts.

### Soirée simulée

`platine endurance` calcule tout le son d'une soirée entière, sans carte son et aussi vite que la machine le permet (6 h de son en 20 minutes environ). Un scénario de 32 mesures se répète : un morceau entre sur l'autre deck avec sync et keylock, transition datée, l'ancien sort, le code du set est remplacé, écho, reverse, roll, beat repeat, freeze, note au clavier, capture d'un pad, filtre, boucle.

```powershell
platine endurance        # 6 h de son
platine endurance 1      # 1 h
```

Toutes les 10 minutes de son, une ligne donne le temps de calcul, le niveau sonore, la mémoire et les appels à l'allocateur. À la fin, Platine vérifie ce qu'un test court ne peut pas voir : aucun échantillon infini ni au-delà du plein niveau, un tempo qui ne dérive pas (moins d'un millionième), un niveau sonore et une mémoire stables du début à la fin, aucune action datée ni aucun objet perdu, une pointe de calcul sous la moitié d'un bloc, et **aucun appel à l'allocateur sur le chemin audio**. La « pointe du moteur » est le pire bloc qui revient à chaque cycle du scénario : les blocs lents isolés que montre la colonne « pire » sont des interruptions du système, qui ne se répètent jamais au même endroit. La commande se termine en erreur si l'un de ces points ne tient pas.

Sur la machine de développement : 6 h 05 de son calculées en 18 min 44 (charge moyenne 5,1 %), 12 961 commandes, 1 079 objets passés par la corbeille, 360 captures de pad. Le niveau sonore est le même du début à la fin (0,267 efficace à chaque tranche), la mémoire reste à 72 Mo, le tempo a dérivé de 0,02 millionième (une demi-milliseconde en 6 h, mille fois moins que l'horloge d'une carte son), le chemin audio n'a pas appelé l'allocateur une seule fois, et la pointe du moteur est de 1,2 ms (11 % d'un bloc).

### Périphériques débranchés

Si la sortie principale, le casque ou l'entrée audio se coupe (câble débranché, carte son qui redémarre), Platine la rouvre toute seule : elle réessaie chaque seconde et l'annonce dans le journal. Le moteur continue de tourner pendant ce temps, donc le mix reprend en place.

### Chaîne de sortie

La chaîne de sortie limite la crête à -1 dBFS : un set trop fort est compressé au lieu de saturer. Viennent avant elle :
- un **limiteur** à anticipation de 1,5 ms ;
- un filtre anti-continu ;
- une protection contre les nombres dénormalisés (qui font grimper le CPU dans les queues de reverb).

Quand les 64 voix sont prises, la plus ancienne s'éteint en 4 ms, ce qui évite les clics.

`render --stems` écrit `x-pistes/01-kick.wav`, `02-hats.wav`… Chaque fichier est la piste seule avec sa part de delay, de reverb et de sidechain, et leur somme redonne le mix. Avec `--normalize`, un même gain s'applique à toutes les pistes, ce qui garde l'équilibre.

## Synchro MIDI

- **Platine maître** : `--midi-out "nom"` envoie Start/Stop/Continue et l'horloge (24 impulsions par noire) à une boîte à rythmes, un séquenceur ou un logiciel. L'horloge est calée sur le son **réellement audible** : la latence de sortie annoncée par la carte son est compensée (voir [Diagnostic audio](#diagnostic-audio)). Si l'autre machine joue un poil en avance ou en retard, règle `--midi-offset 5` (en ms).
- **Platine esclave** : `--midi-in "nom"` suit le tempo, Start/Stop/Continue et la position de morceau d'une machine externe. Platine attend le Start, puis corrige sa phase en douceur à chaque temps. Si l'écart dépasse un quart de temps, il se recale d'un coup. Le `bpm` du fichier, la commande `bpm` et le tap tempo sont alors ignorés.
- Les ports se désignent par numéro ou par un morceau de nom (`--midi-in elektron`) : voir `platine midi`.
- Sous Windows, pour relier Platine à un autre logiciel sur la même machine, crée un port virtuel avec [loopMIDI](https://www.tobias-erichsen.de/software/loopmidi.html).

## Extension VS Code

`editors/vscode/` contient une extension pour les `.dj` :
- **erreurs et remarques soulignées pendant la frappe**, comme pour du code. L'extension appelle `platine check --json` 250 ms après la dernière touche, la commande `platine` doit donc être installée. Sinon, le réglage `platine.path` indique le chemin du programme ;
- **autocomplétion** selon l'endroit : réglages en début de ligne, paramètres, formes d'onde, sons et samples dans un motif, accords après `'`, gammes après `scale`, pistes après `duck`, actions après `map`… ;
- **aide au survol** de chaque mot-clé, son, accord ou paramètre ;
- coloration syntaxique, commentaires avec `Ctrl+/`, fermeture automatique des `" [ ( < {` ;
- snippets : `set`, `perc`, `acid`, `pad`, `lead`, `loop`, `slice`, `map`, `arp`, `scene`.

### Bibliothèque de motifs

Les snippets `m-…` insèrent des rythmes classiques prêts à jouer :

| Préfixe | Rythme |
|---|---|
| `m-four` | four-on-the-floor (house, techno) |
| `m-break` | breakbeat (funk, big beat) |
| `m-2step` | 2-step / UK garage |
| `m-dembow` | dembow (reggaeton) |
| `m-trap` | trap : 808 et charleys en rafales |
| `m-dnb` | drum'n'bass |
| `m-clave` | clave son 3-2 (afro-cubain) |
| `m-bossa` | bossa nova |

```powershell
cd editors/vscode
npx @vscode/vsce package --allow-missing-repository --skip-license
code --install-extension platine-dj-0.18.0.vsix --force
node test-lib.js     # tests de la logique de l'extension
```

## Architecture

```
src/
  main.rs     ligne de commande, rendu hors-ligne (pistes séparées, normalisation)
  bench.rs    banc d'essai du moteur (`platine bench`) : cinq scénarios, temps par bloc
  endurance.rs  soirée simulée (`platine endurance`) : des heures de son calculées d'une traite, et ce qui ne doit pas bouger
  catalogue.rs  les sets tout faits, par famille : listés, copiés par `new`, posés sur un deck en direct
  alertes.rs  bandeau d'erreur de la fenêtre : quelles lignes du journal, combien de temps
  alloc.rs    compteur d'allocations par fil : rend mesurable la règle « le fil audio n'alloue pas »
  live/       le contrôleur, un fichier par sujet :
    mod.rs          l'état (`Control`), chargement des decks, fichiers surveillés (notify), bibliothèque, session
    audio.rs        sorties et entrée audio (cpal), gardien qui les rouvre (sortie, casque, entrée), enregistreur
    lancement.rs    démarrage, boucles de fond (LED, Link, session), console texte
    commandes.rs    toutes les commandes de la console, l'aide
    console.rs      tranches de console, transport, boucles, roll, beat repeat, freeze, reverse, stutter
    instantanes.rs  instantanés de console (rappel immédiat, ou en fondu suivi par les curseurs et annulable seul) et macros
    biblio.rs       tags, listes intelligentes, doublons, analyses douteuses
    transitions.rs  transitions, répétition au casque, automix
    pilote.rs       pilote automatique, règles, plan de soirée
    remix.rs · jeu.rs · pads.rs · reglages.rs · generatif.rs · diffusion.rs · file.rs · diag.rs   remix et stems, clavier et harmonie, pads et effets, réglages et MIDI, variations et montée, enregistrement et diffusion, file d'attente, diagnostic
    tests.rs        les tests du contrôleur
  gui/        la fenêtre graphique (egui), un fichier par panneau :
    mod.rs          l'état (`Gui`), l'instantané de la console pris à chaque image (`Snap`), les actions différées, la boucle d'affichage, les préférences
    barre.rs · ondes.rs · decks.rs · pads.rs · mixeur.rs   barre du haut, formes d'onde, decks (morceau, set, entrée, plateau, tempo), pads, table de mixage
    code.rs · editeur.rs · sets.rs   code en direct et fenêtre des pas, éditeur de code (recherche, coloration, aperçu des mesures à venir), sets tout faits
    bibliotheque.rs · pilote.rs · courbes.rs · services.rs · sampler.rs   morceaux, préparation et file ; pilote et plan ; timeline ; Spotify, achats et demandes ; sampler et effets
    dispositions.rs · touches.rs · fenetres.rs   espaces de travail et dispositions gardées ; clavier et aide ; bandeau d'erreur, diagnostic, réglages
    ecran.rs · console.rs · piano.rs · widgets.rs   écran public, ligne de commande, clavier virtuel, petits contrôles dessinés
    tests.rs        les tests de la fenêtre
  raccourcis.rs  la table des raccourcis de la fenêtre : touches d'origine, `raccourcis.txt`, aide générée (`platine raccourcis`)
  tui.rs      interface du terminal (ratatui, `--tui`), bibliothèque, raccourcis du deck actif
  library.rs  bibliothèque : parcours du dossier de musique, recherche sans accents et à critères, tris, suggestions (tempo + Camelot), listes m3u8 et listes intelligentes, notes (étoiles, énergie), tags, tags lus dans les fichiers (`fichiers.txt`), doublons, analyses douteuses
  spotify.rs  Spotify (OAuth PKCE, API Web) : playlists et titres likés → listes associées à tes fichiers, synchro, playlist de la soirée en direct, recherche pour le public, tracklist → playlist
  structure.rs structure des morceaux (intro, breaks, drops, outro) d'après la pulsation des basses, cues automatiques
  now.rs      page « en ce moment » (petit serveur HTTP local, lecture seule) pour OBS ou un écran
  demandes.rs demandes du public : page sur le réseau local, votes, limites, QR code, correspondance avec la bibliothèque
  key.rs      détection de tonalité (chroma, profils de Krumhansl), roue de Camelot
  session.rs  heure locale, historique de la soirée (tracklist)
  bilan.rs    bilan de soirée : transitions (phase, tonalités, étirement), sauts de niveau, limiteur, coach (note sur 10, conseils)
  profil.rs   énergie, ambiance et style estimés d'après le son
  publier.rs  mix prêt à publier : silences coupés, sonie, limiteur à anticipation, dither, FLAC (flacenc)
  stems.rs    stems : HT-Demucs par ONNX Runtime (moteur téléchargé et vérifié au premier usage, chargé dynamiquement), file de préparation, cache FLAC
  vj.rs       visuels de l'écran public : palettes d'ambiance, tunnel, étoiles, flash de drop, code du set en action (pistes, pas joués, lignes modifiées)
  remix.rs    remix : capture de boucles et mashup (rendu depuis le fichier et ses stems), transcription batterie, basse, accords (chroma), mélodie et chant (YIN) écrite en set .dj, pont codé entre deux morceaux (accord pivot)
  edit.rs     edits DJ : sections, plan (long, court, ×2, coupé, mesures), recollage sur la grille avec fondu avant la coupe, FLAC avec sa grille
  clavier.rs  clavier MIDI : prises quantifiées, notes tenues et accords, motifs .dj ; harmonie (gamme, accords de la tonalité, pads d'accords)
  mixcode.rs  le mix devient du code : gestes ↔ texte, journal de la soirée (.mix), rendu hors-ligne dans le moteur
  timeline.rs timeline du mix : le script .mix en courbes (volume, EQ, filtre, crossfader), édition ligne à ligne qui garde le reste du texte, gestes datés
  varie.rs    variations génératives d'un set (coups, notes dans la gamme) et morphing pas à pas entre deux sets
  montee.rs   montée codée avant un drop (caisse claire, riser, silence), calée sur les mesures du maître
  style.rs    le style du DJ : transitions retrouvées dans les scripts .mix, profil, tirage selon ses proportions
  pads.rs     pads : corne de brume et sirène fabriquées, sons affectés (pads.txt), boucles du sampler
  midi.rs     horloge MIDI entrante/sortante, entrées de contrôleur (midir)
  engine.rs   séquenceur précis à l'échantillon, 4 decks avec tranches de console, crossfader, scènes, casque (dosage, split, répétition d'une transition), écho par tranche, gate et flanger par tranche, pads, actions datées sur les temps (transitions), bus d'effets, rack d'effets du master (écho, reverb, phaser, flanger, filtre balayé), isolateur, limiteur, PLL
  player.rs   lecture d'un morceau : synchro tempo + phase, départ quantifié, cues, boucles (÷2, ×2, déplacement), pitch, keylock et transposition (WSOLA), frein, spinback, slip, roll, beat repeat, freeze (grains), reverse tenu, scratch, Hermite
  media.rs    décodage des fichiers audio (symphonia), lecture des tags (ID3, Vorbis), forme d'onde 3 bandes, sonie EBU R128, cache (grille, cues, tonalité, gain)
  analysis.rs détection du tempo et de la grille (flux d'énergie 3 bandes, autocorrélation, repliement)
  link.rs     protocole Ableton Link (découverte multicast, mesure du temps, session partagée)
  voice.rs    batterie synthétisée, synthés (PolyBLEP, Karplus-Strong, FM), samples (tranches, fit, stretch), crush
  lang.rs     analyse des fichiers .dj, suggestions, remarques, affectations MIDI
  pattern.rs  mini-notation des motifs (+ tests)
  dsp.rs      filtres SVF, isolateur Linkwitz-Riley, limiteur, chorus, phaser, flanger, delay, reverb Freeverb
sets/         les 36 sets tout faits (compilés dans le programme : `platine styles`) ; sets/samples : samples de démo
tuto/         les 8 leçons de `platine tuto`
editors/vscode/  extension VS Code pour les .dj
```

Règles temps réel : le thread audio **n'attend jamais un verrou** et **n'alloue pas**. Ce n'est pas qu'une règle de relecture : l'allocateur compte les appels de chaque fil (`alloc.rs`), la soirée simulée échoue s'il y en a un sur le chemin audio, et le diagnostic le signale si ça arrive en vrai. Son seul verrou, qui garde le moteur pour pouvoir rouvrir la carte son, est pris sans attente (`try_lock`) et n'est jamais disputé : on ne le reprend qu'une fois l'ancien flux fermé. Les commandes de tout le programme passent par un fil relais qui les recopie dans un anneau préalloué (`rtrb`) : le fil audio les y lit sans attendre et sans rien libérer. L'ancien set repart vers un autre thread pour y être libéré ; ce thread, comme celui des notifications, ne s'endort jamais sur son canal, pour que le fil audio n'ait personne à réveiller. Les morceaux décodés arrivent de la même façon, et l'ancien lecteur repart libérer sa mémoire ailleurs. L'enregistrement et l'entrée audio passent par des tampons circulaires sans verrou (`rtrb`). La position est publiée par un *seqlock*, ce qui permet à l'horloge MIDI et à l'interface de la lire et de l'extrapoler sans jamais bloquer l'audio.

```powershell
cargo test      # langage, motifs, moteur, decks, horloge MIDI (dont un test en temps réel), interface
```
