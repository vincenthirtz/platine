# Journal des changements

Les versions de Platine, de la plus récente à la plus ancienne. Chaque entrée dit ce qui change pour la personne qui joue ; le détail technique est dans l'historique git.

## 0.25.0 — 2026-12-18

Audit du dépôt et feuille de route : [PLATINE_ROADMAP.md](PLATINE_ROADMAP.md). Premier incrément :

**Stabilité audio**
- Un motif trop dense (`bd*1000000`, `*N` imbriqués) est refusé à l'analyse, avec un message, au lieu de geler le fil audio : au plus 2048 coups ou pas par mesure.
- Les actions datées (scripts, pilote, transitions) ne balaient plus leur table à chaque échantillon : seulement quand la prochaine échéance arrive.
- Ce que le moteur remplace (sets, morceaux, tampons) n'est plus libéré sur le fil audio quand le fil de libération est en retard : une réserve préallouée de 64 places attend.
- Une mesure trop chargée ne fait plus grandir de tableau sur le fil audio : les coups en trop sont comptés.

**Diagnostic audio** (CPU % en haut de la fenêtre, clic ; `diag` en console)
- Sortie, casque, entrée, fréquence, tampon (échantillons et ms), synchro, transport, charge (crête et actuelle), voix, limiteur.
- Huit compteurs d'incidents, depuis le lancement et depuis la remise à zéro : rappels en retard, blocs trop longs, blocs muets, pertes de l'enregistreur et de l'entrée, coups non joués, actions datées perdues, libérations sur le fil audio. Un conseil quand l'un d'eux monte.

**Éditeur de code de la fenêtre**
- Numéros de ligne ; clic sur l'erreur pour y aller.
- Ctrl+F : rechercher (toutes les occurrences surlignées, Entrée / Maj+Entrée), remplacer une ou toutes.
- Fermer avec des modifications demande d'abord ; si le set quitte le deck, l'éditeur reste ouvert pour enregistrer.

**Langage `.dj`**
- `let nom = …` et `preset nom = …` ; `$nom` comme motif, dans un motif (un seul pas), ou comme valeur ; `preset nom` sur une piste. Les sets existants ne changent pas. VS Code : coloration et complétion.

**Pilote**
- Règles : `pilote interdit|autorise|seulement`, `pilote bpm 120 130`, `pilote evite|prefere`, `pilote verrou a|b|c|d|tempo|ton`, `pilote regles [off]`.
- `pilote simule N` : ses N prochains choix avec ces règles, sans rien charger. Onglet PILOTE : les règles, EFFACER, SIMULER.

Deuxième incrément :

**Stabilité audio, suite**
- Les samples d'un set remplacé ne sont plus libérés sur le fil audio : une voix qui tenait la dernière référence la rend au fil de libération.
- Le casque et l'entrée audio se reconnectent seuls après une coupure, comme la sortie principale (nouvel essai toutes les secondes). La logique est testée ; le débranchement d'un vrai périphérique reste à essayer.
- Le moteur à l'arrêt coûtait dix fois plus cher qu'en lecture (nombres dénormalisés dans les traînes d'effets) : corrigé, de 8,5 % à 0,9 % d'un bloc.

**Banc d'essai** : `platine bench [secondes] [filtre]`
- Cinq scénarios (repos, set dense, 64 voix, 4 decks avec keylock, soirée chargée) : temps moyen, 99 %, pire bloc, charge. Sur la machine de développement, la soirée chargée prend 6,4 % d'un bloc ; les chiffres sont dans la feuille de route.

**Gestes de deck** (pads REPEAT, console, MIDI)
- `repeat a 1/2` : beat repeat — les derniers temps déjà joués, répétés tant qu'on tient ; `repeat a off` rend le morceau là où il en serait.
- `freeze a` : le son se fige sur l'instant (nuage de grains) ; la lecture continue dessous.
- `stutter a [4]` : rolls de plus en plus serrés (½ → ¼ → ⅛ → 1/16) sur N temps, calés sur le prochain temps.
- Contrôleur : `map note N repeat a 1/2`, `map note N freeze a` (tenus).

**Instantanés de console et macros** (onglet EFFETS, console, MIDI)
- `instant 1` garde les volumes, EQ, filtres, côtés, crossfader, échos et effets (decks et master) ; `rappel 1` y revient d'un coup, `rappel 1 8` en 8 mesures à partir de la prochaine mesure. Huit emplacements, gardés d'une fois sur l'autre.
- `macro montee filtre a 0..0.8, echo a 0..0.5, effet reverb 0..0.6` : un geste, plusieurs réglages. `macro montee 0.7`, un curseur dans l'onglet EFFETS, ou `map cc N macro montee`.
- Limite connue : pendant un rappel en fondu, les curseurs affichés montrent déjà l'arrivée.

**Bibliothèque**
- Recherche à critères, dans `find` et dans la barre de recherche : `bpm:120-128`, `ton:8A+` (les tonalités qui se mixent avec), `energie:4+`, `etoiles:3+`, `dur:5-8`, `#tag`, `-mot`, `est:doublon`, `est:douteux`, `est:nouveau`.
- Tags : `tag 3 peak vocal`, `tag a -vocal`, `tags` ; champ « tags » sous la liste dans la fenêtre.
- Listes intelligentes : `list smart warmup bpm:118-124 energie:1-3` garde une recherche, recalculée à chaque fois (`@warmup`, ✦ dans le panneau des listes).
- `doublons` (même titre, même durée à 3 s près), `douteux` (tempo sans doute doublé ou divisé, tonalité introuvable), `biblio` (résumé). Platine ne supprime aucun fichier.

**Espaces de travail** (liste en haut à gauche, Alt+1 … 5)
- PERFORMANCE DJ (la fenêtre d'avant), LIVE CODING (l'éditeur à la place des decks, journal agrandi), HYBRIDE (decks et éditeur ancré à droite), PRÉPARATION (bibliothèque en grand), ANALYSE (timeline en grand, diagnostic ouvert). L'espace choisi est retenu.

**Code**
- `live.rs` (11 300 lignes) est découpé en 18 fichiers sous `src/live/`, sans changement de comportement.
- Les tests ne dépendent plus de la vitesse de la machine (horloge imposée) : `capture_mashup_et_transcription` n'échoue plus sous charge.

Tests : 256 (Rust) + extension VS Code.

## 0.24.0 — 2026-12-18

- **Montée codée avant un drop** (▲ MONTÉE, `montee a 4`) : caisse claire qui se resserre, riser, silence du dernier temps, calés sur le prochain drop du morceau.
- **Variations génératives** (✱ VARIE, `varie c`) : le set varie tout seul autour de son code, sans toucher au fichier (`varie c garde` pour écrire la variation).
- **Morphing** pas à pas entre deux sets (`morph c d 8`).
- **Le pilote apprend ton style** dans tes scripts `.mix` (`style apprends`) : le pilote et AUTO choisissent les transitions dans tes proportions.
- **Séquenceur** : modifier le set qui joue, ou une copie chargée sur un deck libre (NOUVEAU SET).
- **Clavier virtuel** (⌨ VIRTUEL) : deux octaves à la souris ou au clavier de l'ordinateur.

## 0.23.0 — 2026-12-17

- Harmonie en direct : clavier en gamme, en accords ou libre sur la tonalité du morceau ; pads ACCORDS ; `accords a`.
- Pont codé (`pontcode a b 16`) : un set `.dj` écrit pour l'occasion fait la transition, avec un accord pivot si les tonalités se heurtent.
- Répétition d'une transition au casque (`essai`, 🎧 ESSAI), rendue hors ligne depuis l'état de la console.
- Timeline du mix : le script `.mix` en courbes modifiables.
- Correctif : les gestes datés d'un script n'étaient plus décalés au rendu.

## 0.22.0 — 2026-12-17

- Le mix devient du code : `script on` note chaque geste dans un `.mix` rejouable hors ligne en WAV 24 bits.
- Clavier MIDI sur une piste du set, prises quantifiées écrites dans le code.
- Edits de morceaux (intro longue, break coupé, version courte) en FLAC.
- Transcription des accords, de la mélodie et du chant.

## 0.21.0 — 2026-12-17

- Capture de boucles depuis le fichier (une couche seule possible), mashup automatique, transcription d'une phrase en set `.dj`.

## 0.20.0 — 2026-12-17

- Vue ◉ DIRECT : le set se joue à la souris (pas, pistes, molette sur les nombres, ligne réécrite sur place).

## 0.19.0 — 2026-12-17

- Stems (voix, batterie, basse, mélodie) par HT-Demucs ; transition couche par couche ; visuels VJ ; le code en action sur l'écran public.

## 0.18.0 — 2026-12-17

- 15 transitions en un geste et AUTO ; énergie et ambiance estimées d'après le son ; coach de mix ; mix prêt à publier (FLAC, -11 LUFS) ; tempo réglable sur le chiffre.
- Correctif : le moteur garde 256 actions datées (au lieu de 64).

## 0.17.0 — 2026-12-17

- Liste d'achats (morceaux Spotify absents de la bibliothèque, liens Bandcamp et Beatport) et import automatique des achats téléchargés.

## 0.16.0 — 2026-12-17

- Pilote automatique : Platine choisit, charge, cale et enchaîne les morceaux, et explique ses décisions.

## 0.15.0 — 2026-12-17

- Séquenceur 16 pas, planificateur de soirée, écran public.

## 0.14.0 — 2026-12-17

- Transitions en un geste, file d'attente de la soirée, scènes et éditeur de code dans la fenêtre.

## 0.13.0 — 2026-12-17

- Sets d'exemple enrichis et cinq nouveaux styles (garage, trance, afro, lofi, minimal).

## 0.12.1 — 2026-12-17

- Correctif : l'onglet Spotify connecté ne fait plus grandir la bibliothèque ; la bibliothèque a une hauteur fixe.

## 0.12.0 — 2026-12-17

- Vrai scratch (mode VINYL), rack d'effets du master, sorties audio changées en direct, fenêtre GRILLE, étoiles et énergie.

## 0.11.0 — 2026-12-17

- Raccourcis clavier dans la fenêtre, formes d'onde 3 bandes, onglets Spotify, Demandes et Sampler, fenêtre Réglages.

## 0.10.0 — 2026-12-17

- Fenêtre graphique de mixage (egui) ; `--tui` et `--plain` gardent le terminal et la console.

## 0.9.0 — 2026-12-17

- Playlist Spotify de la soirée en direct, recherche Spotify pour le public, titres likés, synchro.

## 0.8.0 — 2026-12-17

- Key sync, cues automatiques, bilan de soirée, demandes du public.

## 0.7.0 — 2026-12-17

- Spotify (titres), structure des morceaux, sampler, enregistrement avec chapitres, page « en ce moment ».

## 0.6.0 — 2026-12-17

- Suggestions du morceau suivant, listes `.m3u8`, slip et roll, gate et flanger, pads, transitions automatiques (`mix a b 16`), automix.

## 0.5.0 — 2026-12-17

- Bibliothèque, tonalité Camelot, gain automatique EBU R128, `platine analyse`, raccourcis, écho et frein, casque, tracklist, reprise après plantage.

## Avant 0.5.0 — 2026-12-15 à 2026-12-17

- Keylock (WSOLA), forme d'onde, LED du contrôleur.
- 0.4.0 : morceaux audio, 4 decks, contrôleur DJ (`learn`), entrée audio, Ableton Link.
- Première version : sets `.dj` rechargés à chaud à la mesure suivante, mini-notation, batterie et synthés, samples, crossfader, scènes, casque, MIDI, terminal, extension VS Code, tutoriel.
