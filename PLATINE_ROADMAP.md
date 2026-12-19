# Platine — feuille de route technique

Dernière mise à jour : 2026-12-19 (version 0.32.0).

Ce document part d'un **audit du code réel**, pas du README. Chaque constat renvoie à un fichier ; chaque chantier dit s'il est fait, en cours ou à faire. Un chantier n'est « fait » que s'il est implémenté et couvert par des tests.

---

## 1. Cartographie

### 1.1 Chiffres

Au moment de l'audit (0.24.0) :

- **Taille** : 39 500 lignes de Rust en 40 modules.
- **Tests** : 227. La couverture est très inégale : `live.rs` en a 43 et `engine.rs` 30, mais `gui.rs` (6 100 lignes) n'en a que 2.
- **Concentration** : deux fichiers font 44 % du code. `live.rs` (11 300 lignes) contient le contrôleur, les commandes, les transitions, le pilote, les sorties audio et la session ; `gui.rs` (6 100 lignes) contient toute l'interface.

Aujourd'hui (version 0.32.0) :

- **Taille** : 49 230 lignes de Rust en 84 fichiers, et 36 sets tout faits compilés dans le programme.
- **Tests** : 298 (dont 59 pour le contrôleur, 40 pour le moteur, 30 pour le langage et les motifs, 16 pour le lecteur, 7 pour la bibliothèque, 7 pour la fenêtre, 5 pour les raccourcis).
- **Concentration** : `live.rs` est découpé en 18 fichiers sous `src/live/` ; le plus gros (`mod.rs`) fait 2 340 lignes. `gui.rs` est découpé à son tour en 21 fichiers sous `src/gui/`, un par panneau ; le plus gros (`mod.rs` : l'état, l'instantané, la boucle d'affichage) fait 1 390 lignes.

### 1.2 Fils d'exécution

| Fil | Rôle | Fichiers |
|---|---|---|
| **Callback audio** (cpal) | `Engine::process` par bloc de 512, `mix` par échantillon, `new_cycle` à chaque mesure | `live/audio.rs` (`build`), `engine.rs`, `player.rs`, `voice.rs`, `dsp.rs` |
| **Contrôle** | `Control` sous `Mutex` : commandes, `tick` (transitions, pilote, variations…), rechargement des sets | `live/` |
| **Interface** | egui à environ 60 images/s, un instantané (`Snap`) de `Control` par image, actions différées (`Acts`) | `gui/` |
| **Fils de fond** | décodage et analyse, stems (ONNX), rendus hors ligne, corbeille (`Garbage`), enregistreur, gardien des sorties audio, Link, MIDI, HTTP (demandes, page « en ce moment ») | divers |

### 1.3 Communication avec le moteur

- **Commandes** : un `mpsc` non borné vers le moteur, vidé avec `try_recv` à chaque callback.
- **Données temps réel** : anneaux `rtrb` pour l'entrée audio, le casque, l'enregistreur et l'écoute de l'entrée.
- **Lecture de l'état** : atomiques de `Shared`, et un seqlock pour la position.
- **Libération des objets** : le moteur envoie les objets remplacés (set, morceau, stems, samples) à un fil corbeille, pour ne pas les libérer sur le fil audio.
- **Nombres dénormalisés** : le fil audio les ramène à zéro (FTZ/DAZ) à chaque bloc ; sans cela, les traînes d'effets coûtaient dix fois plus cher à l'arrêt qu'en lecture.

### 1.4 Le langage `.dj`

- **Lexique** (`lang.rs:542`) : trois sortes de jetons, `Word`, `Str` et `Angle`.
- **Analyse** (`lang.rs:572`) : distribution sur le premier mot de chaque ligne (`scene`, `map`, réglages globaux, sinon une piste).
- **Motifs** (`pattern.rs`) : un arbre `Node<T>` évalué par `query`, sans allocation propre.
- **Déjà présent** :
  - probabilité par pas (`bd?0.3`), choix au hasard `|`, polymétrie `{…}%N` ;
  - `every N op`, valeurs par mesure `<…>`, LFO, `rand`.
- **Ajouté depuis l'audit** : variables (`let`) et presets.
- **Absent** : `sometimes`, `ply`, `off`, plusieurs `every` par piste.

---

## 2. Constats de l'audit (vérifiés dans le code)

### 2.1 Temps réel audio — priorité absolue

| # | Constat | Gravité | État |
|---|---|---|---|
| A1 | `*N` sans borne dans les motifs (`pattern.rs`, `Node::Fast`) : `~*1000000000` fige le fil audio à la mesure suivante. `[hh*64]*128` fait grossir `events` et `scratch` (allocation dans le callback) | **critique**, déclenché par le code de l'utilisateur | **fait** (§4) |
| A2 | `run_due` balaie les 256 actions datées **à chaque échantillon** dès qu'une seule est en attente (environ 12 millions de tests par seconde pendant une transition) | coût CPU constant | **fait** (§4) |
| A3 | `dispose` : si la corbeille (16 places) est pleine, l'objet (un set entier, un morceau) est libéré **sur le fil audio** | rare, mais pic de latence | **fait** (§4) |
| A4 | Aucun décrochage n'est compté : un bloc rendu muet quand le verrou est pris, un callback en retard, un débordement de l'enregistreur ou de l'entrée passent tous inaperçus | observabilité nulle | **fait** (§4) |
| A5 | La latence affichée vaut `bloc / fréquence` ; les horodatages de cpal sont ignorés | mesure approximative | **fait** (§4) : latence annoncée par la carte son (WASAPI : tampon en attente + délai du périphérique), lissée ; chaque bloc d'un même rappel a son horodatage. La latence d'entrée (platine vinyle, micro) est mesurée aussi : âge du son à son arrivée (horodatage de capture de cpal) + attente dans la file (remplissage moyen, relevé par le moteur) + sortie ; affichée dans le diagnostic. Reste : la vérifier sur une vraie carte son, et la conversion dans la carte, que personne ne date |
| A6 | Une voix peut tenir la dernière référence d'un sample après un rechargement : le sample est alors libéré sur le fil audio (`voice.rs`) | rare | **fait** (§4) |
| A7 | Le canal `mpsc` libère ses blocs internes côté récepteur (environ une libération toutes les 31 commandes) | mineur | **fait** (§4) : anneau `rtrb` préalloué alimenté par un fil relais ; corbeille et notifications vidées sans s'endormir. Vérifié par le compteur d'allocations : zéro appel sur le chemin audio |
| A8 | Les sorties casque et entrée ne se reconnectent pas après une erreur (seule la sortie principale le fait) | fiabilité | **fait** (§4) — logique testée ; le débranchement réel d'un périphérique reste à essayer à la main |
| A9 | Le limiteur cherche un minimum sur 72 valeurs à chaque échantillon ; le ducking parcourt 128 pistes à chaque échantillon | mineur | mesuré (§2.6) : pas un goulot, rien à faire pour l'instant |
| A10 | Trouvé par le banc d'essai : moteur à l'arrêt plus coûteux qu'un set dense (nombres dénormalisés dans les traînes d'effets) | coût CPU | **fait** (§4) : 8,5 % → 0,9 % |

### 2.2 Interface

| # | Constat | État |
|---|---|---|
| U1 | Aucune information de diagnostic audio dans la fenêtre (fréquence, bloc, latence, CPU, décrochages, périphériques) : le CPU n'apparaît que dans le terminal et la commande `status` | **fait** (§4) |
| U2 | Éditeur de code : pas de numéros de ligne, pas de recherche, pas de saut à l'erreur ; les modifications non enregistrées sont perdues sans prévenir à la fermeture | numéros, saut à l'erreur, recherche et confirmation **faits** (§4) |
| U3 | Raccourcis codés en dur, non personnalisables ; l'aide F1 en oublie certains | **fait** : une table (`raccourcis.rs`) lit le clavier et écrit l'aide ; `raccourcis.txt` change les touches, pose une commande sur une touche, se relit par F5. En passant : `Alt+1` … `Alt+5` ne marchaient pas depuis la 0.25.0. Vérifié par les tests de la table et l'aide vue à l'écran ; aucune touche pressée à la main |
| U4 | Erreurs affichées seulement dans le journal (pas de bandeau ni de notification) | **fait** : bandeau temporaire (`alertes.rs`), erreurs regroupées et bornées ; vérifié à l'écran. Les erreurs se copient (bandeau, journal, deck, éditeur) ; le presse-papiers du système, absent jusqu'à la 0.30.0, est branché |
| U5 | `Gui` a environ 100 champs ; dix fonctions dépassent 130 lignes (`pads` 262, `snapshot` 251, `track_deck` 225…) ; tailles en dur (46, 104, 168, 220…) | en partie : `gui.rs` est découpé en un fichier par panneau (`src/gui/`), et la disposition de la fenêtre se règle et se garde. Restent le nombre de champs de `Gui` et les fonctions longues (`pads`, `snapshot`, `track_deck`), déplacées telles quelles |
| U6 | Pas d'espaces de travail : une seule disposition fixe | **fait** (§4) : cinq espaces, éditeur ancrable |

### 2.3 Langage et live coding

| # | Constat | État |
|---|---|---|
| L1 | Pas de variables ni de presets : un motif ou un jeu de paramètres répété doit être recopié | **fait** (§4) |
| L2 | `every` : un seul par piste, sans décalage | **fait** : jusqu'à 4 variations par piste (`every`, `sometimes`), `every 4 last`, `every 8+6` ; les combinaisons sont préparées à la lecture du fichier, le fil audio ne fait que choisir |
| L3 | Manquent `sometimes`, `ply`, `off`, multiplication fractionnaire (`*1.5`) | **fait** : `sometimes [P]`, `ply N`, `off T [demi-tons]`, `*1.5` / `/1.5` / `fast 1.5` ; tous comptés dans la limite de densité |
| L4 | Pas de test sur `every`, `degrade`, `fast`/`slow`/`rev` en clé de piste, `Param::Seq`/`Rand` | **fait** : 7 tests (`cles_de_piste_fast_slow_rev_degrade`, `every_plusieurs_et_decales`, `sometimes_tire_par_mesure`, `ply_et_off`, `parametres_en_suite_et_au_hasard`, `vitesse_fractionnaire`, `repetition_et_decalage`) |

### 2.4 Pilote, automix, bibliothèque

| # | Constat | État |
|---|---|---|
| P1 | Aucune règle utilisateur : pas de transitions interdites ou imposées, pas de plage de tempo, pas de liste « à éviter » | **fait** en partie (§4) |
| P2 | Le pilote touche la console sans demander (gain automatique, keylock, transposition, volume, crossfader) ; aucune notion de verrou | **fait** en partie (§4) |
| P3 | Les décisions du pilote ne sont pas notées dans le script `.mix` (seulement dans son journal) | **fait** : lignes datées `// pilote : …`, ignorées par le rendu et la timeline (test `pilote_automatique`) |
| P4 | Pas de simulation de la transition que le pilote a prévue (`essai` existe pour les transitions manuelles) | **fait** : `pilote essai` rend la transition prévue et la joue au casque, le morceau qui sort pris à sa mesure de sortie, celui qui entre à sa mesure d'entrée (test `pilote_essaie_sa_transition`). Le script est vérifié ; l'écoute au casque elle-même n'a pas été essayée |
| B1 | Recherche par parcours linéaire à chaque frappe (le terminal la refait à chaque image) | en partie : le texte cherché (tags des fichiers compris) est préparé une fois par morceau et la fenêtre met le résultat en cache 2 s ; pas d'index inversé (inutile en dessous de quelques dizaines de milliers de morceaux) |
| B2 | Ni doublons, ni morceaux mal analysés, ni étiquettes, ni listes dynamiques | **fait** (§4) |

### 2.5 Architecture et tests

- **Concentration** : `live.rs` concentrait tout. **Fait** : il est découpé en `src/live/` (un `impl Control` par fichier, même comportement, mêmes tests) : `mod`, `console`, `transitions`, `pilote`, `file`, `diffusion`, `remix`, `jeu`, `pads`, `reglages`, `commandes`, `generatif`, `diag`, `instantanes`, `biblio`, `lancement`, `audio`, `tests`.
- **Tests difficiles à fiabiliser** : `capture_mashup_et_transcription` dépendait de l'horloge réelle et échouait quand la machine était chargée. **Fait** : `Shared` accepte une horloge imposée pour les tests ; la suite complète passe sur tous les cœurs, trois fois de suite.
- **Benchmarks** : **fait** (`platine bench`, §2.6).
- **Longue durée** : **fait**. `platine endurance [heures]` simule une soirée entière (§2.7) ; un test en fait une miniature à chaque `cargo test` ; un autre compare la mesure 10 808 à la mesure 8.
- **Allocations** : **fait**. L'allocateur compte les appels de chaque fil (`alloc.rs`) : la règle « le fil audio n'alloue pas » est mesurée par les tests, par la soirée simulée et, en vrai, par le diagnostic.

### 2.6 Mesures (`platine bench`)

Blocs de 512 images à 48 kHz (10,7 ms de son par bloc), version optimisée, sur la machine de développement. La charge est le temps moyen de calcul divisé par la durée du bloc.

| Scénario | Moyenne | 99 % | Pire | Charge |
|---|---|---|---|---|
| moteur au repos | 96 µs | 123 µs | 184 µs | 0,9 % |
| set dense (8 pistes, sidechain, LFO) | 388 µs | 749 µs | 884 µs | 3,6 % |
| 64 voix (supersaw, fm, longues queues) | 1 039 µs | 1 446 µs | 2 513 µs | 9,7 % |
| 4 decks audio, sync + keylock | 538 µs | 875 µs | 1 282 µs | 5,0 % |
| soirée chargée : 2 decks keylock + set dense + 5 effets master | 712 µs | 1 100 µs | 1 180 µs | 6,7 % |

Lecture : même le pire bloc mesuré (2,5 ms ici, 1,4 à 2,5 ms selon l'exécution) reste quatre fois sous la durée du bloc. Après le reverse tenu et les actions datées de groupe, trois passes donnent 366 à 388 µs pour le set dense, 538 à 542 µs pour les 4 decks et 701 à 717 µs pour la soirée chargée : inchangé. D'une exécution à l'autre, les moyennes bougent d'environ 5 % : trois passes après les variations de piste (`every` multiples, `sometimes`, `ply`, `off`) donnent 379 à 387 µs pour le set dense et 711 à 739 µs pour la soirée chargée, contre 375 et 687 µs à la version 0.26.0. Les motifs de ces scénarios n'utilisent pas les nouvelles variations : l'écart, s'il y en a un, est dans le bruit de la mesure. Avant la correction des nombres dénormalisés, le moteur au repos coûtait 909 µs (8,5 %).

### 2.7 Soirée simulée (`platine endurance`)

Une soirée entière calculée sans carte son, version optimisée, sur la machine de développement. Scénario de 32 mesures répété 360 fois à 126 bpm : entrée d'un morceau (sync, keylock), transition datée, sortie de l'ancien, code du set remplacé (le deuxième code passe par `every 4 last`, `every 2+1`, `sometimes`, `ply`, `off` et `*1.5`), écho, reverse tenu, roll, beat repeat, freeze, note au clavier, capture d'un pad, filtre, boucle.

| Mesure | Résultat |
|---|---|
| Son calculé | 6 h 05 min 43 s, en 18 min 10 s (charge moyenne 4,9 %) |
| Échantillons infinis, NaN ou au-delà du plein niveau | 0 (crête 0,909 au plus sur les 36 tranches) |
| Niveau efficace par tranche de 10 minutes | de 0,2683 à 0,2694 sur les 36 tranches (0,2688 pour la dernière) |
| Mémoire vivante | 72,0 Mo à chacune des 36 tranches |
| Appels à l'allocateur sur le chemin audio | 0 pendant le calcul des blocs, 0 pendant la prise des commandes |
| Dérive du tempo | 0,02 millionième : 2,5 dix-millièmes de mesure, soit 0,5 ms en 6 h |
| Commandes, objets passés par la corbeille, captures | 13 681 (le reverse tenu en ajoute deux par cycle), 1 079, 360 ; aucune action datée, aucun coup, aucun objet perdu |
| Pointe du moteur (pire bloc qui revient à chaque cycle) | 700 µs, soit 7 % d'un bloc, au pas 5 du scénario (750 µs à la version 0.28.0, 1 157 µs à la 0.26.0) |

Lecture de la pointe : au chronomètre, quelques blocs sur deux millions (51 cette fois, le pire à 8,9 ms ; 15 à 25 ms lors d'exécutions plus chargées) dépassent 2,5 ms. Ils ne tombent jamais au même endroit d'une exécution à l'autre alors que le calcul est identique : c'est le système qui interrompt un fil ordinaire lancé à pleine vitesse (le vrai fil audio, lui, est prioritaire et ne calcule que 5 % du temps). La simulation les écarte en ne gardant, pour chaque pas du scénario, que le pire bloc qui revient à chaque cycle.

Ce que la simulation ne couvre pas : la carte son elle-même (retards de rappel, débranchement), l'interface, les stems, l'entrée audio, Link et l'horloge MIDI. Elle dit que le moteur tient la durée, pas que la machine la tient.

Mesuré au passage : la position avance par additions en double précision. L'arrondi fait tomber un coup à un échantillon près (21 µs à 48 kHz) selon l'endroit de la soirée ; l'écart ne s'accumule pas (la mesure 10 808 sonne comme la mesure 8, test `meme_son_apres_six_heures`).

---

## 3. Feuille de route

Les priorités suivent la règle du projet : **jamais de fonctionnalité au prix de la stabilité audio**.

### Phase 2 — Fondations (en cours)

- [x] Motifs bornés à l'analyse ; plus d'allocation à la mesure (A1)
- [x] Actions datées : on ne balaie la table que quand la prochaine échéance arrive (A2)
- [x] Corbeille de secours préallouée dans le moteur (A3)
- [x] Compteurs de décrochages et de pertes (A4), sans fausse alerte pendant les 2 premières secondes d'un flux
- [x] Samples libérés hors du fil audio (A6)
- [x] Reconnexion du casque et de l'entrée (A8) — à essayer à la main en débranchant un vrai périphérique
- [x] Benchmarks : `platine bench [secondes] [filtre]`, cinq scénarios (A9) ; nombres dénormalisés neutralisés (A10)
- [x] Horloge imposée pour fiabiliser les tests temps réel
- [x] Découpage de `live.rs` (même comportement, mêmes tests)
- [x] Horodatage cpal pour la latence réelle (A5)
- [x] Canal de commandes sans allocation (A7)
- [x] Test de longue durée : `platine endurance`, soirée miniature dans les tests, compteur d'allocations
- [x] Latence d'entrée mesurée (horodatage de capture) — à vérifier sur une vraie carte son
- [ ] Débranchement réel d'un périphérique, à essayer à la main (A8)

### Phase 3 — Expérience utilisateur

- [x] Fenêtre **Diagnostic audio** et CPU dans la barre du haut (U1)
- [x] Éditeur : numéros de ligne, saut à l'erreur, recherche, confirmation avant de perdre des modifications (U2)
- [x] Raccourcis personnalisables (`raccourcis.txt`) et aide générée depuis la même table (U3) ; `platine raccourcis` les affiche. L'interface du terminal garde ses touches fixes
- [x] Notifications d'erreur visibles : bandeau temporaire sous la barre du haut (U4). Dans la fenêtre seulement ; l'interface du terminal garde son journal. Erreurs copiables d'un clic, presse-papiers du système branché
- [x] Espaces de travail : PERFORMANCE DJ · LIVE CODING · HYBRIDE · PRÉPARATION · ANALYSE (Alt+1 … 5). Mêmes `Control` et `Snap`, dispositions différentes ; l'éditeur de code peut être flottant, ancré à droite ou au centre (U6)
- [x] Sets tout faits posés sur un deck en un geste : bouton SETS de chaque deck, onglet SETS (glisser, double-clic, clic droit), `load b jungle`. Le catalogue (36 sets, par famille) est dans `catalogue.rs` ; un set posé est écrit à côté de ceux de l'utilisateur, sans jamais rien écraser (test `set_tout_fait_sur_un_deck`). Vérifié à l'écran sur une instance muette ; le glisser-déposer lui-même n'a pas pu être simulé
- [x] `gui.rs` découpé en un fichier par panneau (U5) : 21 fichiers sous `src/gui/`, même comportement, mêmes tests
- [x] Dispositions enregistrables : « Personnaliser » dans la liste des espaces, `dispositions.txt`, `Alt+6` … `Alt+9` (test `dispositions_gardees`) ; vu à l'écran
- [ ] Réduire l'état de `Gui` et les fonctions de plus de 130 lignes (U5, suite)

### Phase 4 — Live coding

- [x] Variables de motif (`let groove = "…"`, puis `$groove`) et presets de paramètres (`preset dub = lpf 400 res 0.6`) (L1), coloration dans la fenêtre et dans VS Code, complétion de `$nom`
- [x] 25 sets tout faits de plus (36 en tout), chacun vérifié par `check` (aucune remarque) et par un rendu de chaque scène ; le test `sets_d_exemple_sans_erreur_ni_remarque` vérifie aussi que chaque scène ne nomme que des pistes qui existent et que chaque piste sert. Aucun n'a été écouté
- [x] Plusieurs `every` par piste, avec décalage (`every 4 last`, `every 8+6`) ; `sometimes`, `ply`, `off`, vitesses à virgule (L2, L3, L4). Vérifié par `check` et un rendu de 16 mesures d'un set d'essai ; pas écouté
- [x] Pistes verrouillées pendant `varie` et `morph` : `varie c verrou kick bass`, `varie c libre`, clic droit sur une piste dans la fenêtre. Une piste verrouillée reste celle du deck pendant tout le morphing, arrivée comprise
- [x] Différence visuelle entre le code qui joue et le code du fichier (variations, morphing) : en-tête, lignes teintées, vues CE QUI JOUE / FICHIER, gestes limités aux lignes du fichier (tests `variations_et_morphing_en_direct`, `lignes_qui_different`) ; vu à l'écran pour une variation, pas pour un morphing
- [x] Aperçu des évènements à venir dans l'éditeur : les coups de chaque piste sur les 4 prochaines mesures, depuis le texte en cours de frappe ; lignes pas encore jouées marquées. Calculé par le fil de l'interface, rien ne passe par le fil audio

### Phase 5 — Performance

- [x] Instantanés de console (`instant 1` / `rappel 1`, ou `rappel 1 8` en 8 mesures) : volumes, EQ, filtres, côtés, crossfader, échos, effets des decks et du master
- [x] Macros de performance : une commande, un curseur ou un potard MIDI pilote jusqu'à 16 réglages
- [x] Gestes de deck : beat repeat, freeze, stutter (console, pads REPEAT, MIDI)
- [x] Reverse instantané (censor) : `reverse a`, Alt+V tenu, pad REVERSE, `map note N reverse a`. Tenu, le morceau est lu à l'envers ; relâché, il reprend là où il en serait. Vérifié par un rendu de script (la lecture recule une seconde, puis retombe à 7 s) ; pas écouté
- [x] Fondu d'instantané suivi par les curseurs affichés, et annulable seul : `rappel stop` (il s'arrête où il en est), `rappel annule` (retour au départ). Le moteur a des actions datées « de groupe » qu'on oublie sans toucher aux autres
- [x] Profils de contrôleur : gardés, mis en service, exportés, importés (`controleur …`), retenus d'un lancement à l'autre (test `profils_de_controleur`). Aucun contrôleur n'a été branché pour l'essayer
- [ ] Banques et pages de contrôleur

### Phase 6 — DJing et automatisation

- [x] Règles du pilote : transitions interdites ou seules permises, plage de tempo, mots à éviter ou à préférer, verrous de deck, de tempo et de ton (P1, P2)
- [x] Simulation des prochains choix du pilote avec ses règles, sans rien charger (`pilote simule N`) (P4, en partie)
- [x] Règles du pilote retenues d'une session à l'autre (`pilote-regles.txt`, relu au lancement), sauf les verrous de deck, qui ne valent que pour la soirée
- [x] Décisions du pilote notées dans le script, à leur instant et avec leur raison (P3)
- [x] Essai au casque de la transition prévue par le pilote : `pilote essai`, bouton 🎧 ESSAI de l'onglet PILOTE (P4)
- [x] Bibliothèque : recherche à critères (`bpm:`, `ton:`, `energie:`, `etoiles:`, `dur:`, `#tag`, `est:`), tags, listes intelligentes, doublons, analyses douteuses, résumé `biblio` (B2)
- [x] Bibliothèque : tags lus dans les fichiers (ID3, Vorbis) en arrière-plan, affichés, cherchés, comparés au tempo analysé ; correction ×2 / ÷2 depuis la liste (`tempo N x2`, clic droit). Tests `tags_lus_dans_les_fichiers`, `tags_des_fichiers`, `tags_des_fichiers_et_tempo_depuis_la_liste` ; lu sur de vrais MP3, pas sur des M4A ni des OGG
- [ ] Index inversé si la bibliothèque dépasse quelques dizaines de milliers de morceaux (B1)

### Phase 7 — Validation (à chaque incrément)

`cargo build`, `cargo test`, `cargo clippy --all-targets`, vérification de la fenêtre sur une instance isolée, `CHANGELOG.md` et README à jour.

---

## 4. Journal des incréments

Le détail de ce qui a été fait, testé et ce qui reste, incrément par incrément, est dans [CHANGELOG.md](CHANGELOG.md), versions 0.25.0 à 0.32.0.
