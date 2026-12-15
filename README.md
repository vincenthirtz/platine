# Platine — DJ live coding en Rust

Tu écris ton set dans un fichier texte `.dj` avec ton éditeur, tu sauvegardes, et la musique change **au début de la mesure suivante**, sans jamais décrocher du tempo. Une erreur de frappe ? Elle s'affiche (avec une suggestion : « tu voulais dire « kick » ? ») et l'ancien code continue de jouer.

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

Styles de `new` : `demarrage`, `techno`, `house`, `dnb`, `hiphop`, `ambient`. Chaque set d'exemple est commenté.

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
| `platine live a.dj [b.dj] [options]` | joue en live (interface plein écran) ; un 2e fichier va sur le deck B |
| `platine render set.dj -o x.wav --bars 16` | rendu hors-ligne ; `--stems` une piste par fichier, `--normalize` crête à -1 dBFS |
| `platine check set.dj` | vérifie le code sans jouer (erreurs et remarques) ; `--json --stdin` pour les éditeurs |
| `platine new set.dj --style house` | crée un set de départ, avec les samples de démo `brk` et `stab` |
| `platine tuto [dossier]` | tutoriel en 8 leçons |
| `platine devices` / `platine midi` | liste les sorties audio / les ports MIDI |

Options de `live` : `--rec sortie.wav` (enregistre le set), `--device n`, `--midi-out <port>`, `--midi-in <port>`, `--midi-ctl <port>` (contrôleur), `--cue <sortie>` (casque de pré-écoute), `--midi-offset <ms>`, `--plain` (console texte simple, utile pour les scripts).

### Interface live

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
| `F1` aide · `F2` play/stop · `F5` recharger · `Ctrl+C` quitter | |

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
| `xf 0.3` / `xf b 16` | crossfader : position (0 = A, 1 = B) / fondu automatique vers B en 16 mesures |
| `back` / `fwd` / `history` (`h`) | revient à une version précédente du set (voir plus bas) |
| `scene drop` / `scene all` / `scene` | lance une scène à la mesure suivante / toutes les pistes / liste |
| `cue b` / `cue kick` / `cue off` | pré-écoute au casque (avec `--cue`) ; refaire la même commande coupe |
| `suivant` / `precedent` | charge le fichier `.dj` suivant / précédent du dossier (tutoriel, morceaux numérotés) |
| `midi monitor` | affiche les messages du contrôleur (pour écrire ses `map`) |
| `stop` / `play` | arrêt / reprise depuis la mesure 1 |
| `reload` (`r`) | relit les fichiers et les dossiers `samples/` |
| `status` (`s`) | position, tempo, charge, pistes |

Une commande mal tapée propose la bonne (`stauts` → « tu voulais dire « status » ? »), de même pour les noms de pistes.

### Historique : revenir en arrière

Chaque version valide du fichier est gardée (200 maximum). `back` réécrit le fichier avec la version précédente, qui rejoue à la mesure suivante. `back 3` recule de trois versions, `fwd` avance. `history` liste les dernières versions avec l'heure et le nombre de lignes changées. Ton éditeur recharge le fichier : tu peux reprendre de là. Avec deux decks, ces commandes agissent sur le dernier fichier modifié.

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

### Deux decks et crossfader

```powershell
platine live set.dj suite.dj        # ou, en cours de set : load b suite.dj
```

Les deux fichiers jouent sur la **même horloge**. Le deck B entre sur une frontière de mesure (ou de `quant`), et son `bpm` ne s'impose pas au tempo en cours. Chaque fichier se recharge à chaque sauvegarde, avec ses propres `samples/`.

Le crossfader est à puissance constante : pas de creux de volume au milieu. Un deck seul joue toujours à fond. Les pistes du deck B sont préfixées `b.` dans les commandes (`mute b.kick`, `fader b.bass 0.5`). Une transition typique : `load b suite.dj`, `xf b 16`, puis `eject a` une fois arrivé.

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
| `a?` `a?0.3` | aléatoire (50 % / 30 % d'absence) | `"hh*16?"` |
| `a(3,8)` `a(3,8,2)` | euclidien : k coups sur n, rotation | `"bd(5,8)"` |
| `a!3` `a !` | duplique | `"bd!3 sn"` |
| `a@3` | pas plus long | `"c2@3 eb2"` |

Le hasard est reproductible : la même mesure donne le même tirage à chaque passage.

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

### Transformations et outils DJ

| | |
|---|---|
| `fast 2` / `slow 2` | double / divise la vitesse du motif |
| `rev` | motif à l'envers |
| `every 4 fast 2` | une mesure sur 4 : `rev`, `fast N`, `slow N`, `mute`, `degrade P` |
| `degrade 0.3` | supprime 30 % des notes au hasard |
| `duck kick 0.8` | **sidechain** : la piste baisse à chaque coup de `kick` (pompage house/techno) |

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
```

Si le même port sert d'horloge (`--midi-in`) et de contrôleur (`--midi-ctl`), une seule connexion fait les deux.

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

La chaîne de sortie limite la crête à -1 dBFS : un set trop fort est compressé au lieu de saturer. Viennent avant elle :
- un **limiteur** à anticipation de 1,5 ms ;
- un filtre anti-continu ;
- une protection contre les nombres dénormalisés (qui font grimper le CPU dans les queues de reverb).

Quand les 64 voix sont prises, la plus ancienne s'éteint en 4 ms, ce qui évite les clics.

`render --stems` écrit `x-pistes/01-kick.wav`, `02-hats.wav`… Chaque fichier est la piste seule avec sa part de delay, de reverb et de sidechain, et leur somme redonne le mix. Avec `--normalize`, un même gain s'applique à toutes les pistes, ce qui garde l'équilibre.

## Synchro MIDI

- **Platine maître** : `--midi-out "nom"` envoie Start/Stop/Continue et l'horloge (24 impulsions par noire) à une boîte à rythmes, un séquenceur ou un logiciel. L'horloge est calée sur le son **réellement audible** (la latence de sortie est compensée). Si l'autre machine joue un poil en avance ou en retard, règle `--midi-offset 5` (en ms).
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
code --install-extension platine-dj-0.3.0.vsix --force
node test-lib.js     # tests de la logique de l'extension
```

## Architecture

```
src/
  main.rs     ligne de commande, rendu hors-ligne (pistes séparées, normalisation)
  live.rs     sortie audio (cpal), decks et fichiers surveillés (notify), historique, commandes, contrôleur
  tui.rs      interface plein écran (ratatui)
  midi.rs     horloge MIDI entrante/sortante, entrées de contrôleur (midir)
  engine.rs   séquenceur précis à l'échantillon, 2 decks, crossfader, scènes, casque, bus d'effets, isolateur, limiteur, PLL
  voice.rs    batterie synthétisée, synthés (PolyBLEP, Karplus-Strong, FM), samples (tranches, fit, stretch), crush
  lang.rs     analyse des fichiers .dj, suggestions, remarques, affectations MIDI
  pattern.rs  mini-notation des motifs (+ tests)
  dsp.rs      filtres SVF, isolateur Linkwitz-Riley, limiteur, chorus, phaser, delay, reverb Freeverb
sets/         sets d'exemple, aussi utilisés par `platine new --style` ; sets/samples : samples de démo
tuto/         les 8 leçons de `platine tuto`
editors/vscode/  extension VS Code pour les .dj
```

Règles temps réel : le thread audio ne prend **aucun verrou** et **n'alloue pas**. Le code compilé lui arrive par un canal, et l'ancien set repart vers un autre thread pour y être libéré. L'enregistrement passe par un tampon circulaire sans verrou (`rtrb`). La position est publiée par un *seqlock*, ce qui permet à l'horloge MIDI et à l'interface de la lire et de l'extrapoler sans jamais bloquer l'audio.

```powershell
cargo test      # langage, motifs, moteur, decks, horloge MIDI (dont un test en temps réel), interface
```
