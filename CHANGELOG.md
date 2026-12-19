# Journal des changements

Les versions de Platine, de la plus récente à la plus ancienne. Chaque entrée dit ce qui change pour la personne qui joue ; le détail technique est dans l'historique git.

## 0.32.0 — 2026-12-19

**Séquenceur**
- Corrigé : sur une piste vidée (bouton ×), le coup posé ensuite écrivait le nom de la piste au lieu d'un son (`open "~ ~ ~ open"`), et le set ne se lisait plus : « son inconnu 'open' ». Le coup reprend maintenant le son que la piste avait. À défaut (fenêtre rouverte après un redémarrage), Platine choisit d'après le nom de la piste : `oh` pour `open`, `hh` pour `hats`, une note pour un synthé, la première tranche pour un sample découpé.
- Un clic ne peut plus casser un set : si le motif ne se lisait plus, rien n'est écrit et le journal dit pourquoi. Un set déjà en erreur reste modifiable.
- Corrigé : le clavier MIDI armé sur une piste de batterie au motif avancé (`hats "[~ hh]*4"`) enregistrait lui aussi le nom de la piste.

Tests : 298 (Rust) + extension VS Code. L'un d'eux vide puis rallume chaque piste des 36 sets tout faits.

Pas vérifié : les clics dans la fenêtre du séquenceur.

## 0.31.0 — 2026-12-18

**Copier les erreurs**
- Corrigé : rien de ce qu'on copiait dans la fenêtre n'arrivait dans le presse-papiers de Windows, et rien n'en venait. Platine était compilée sans lui. Ctrl+C, Ctrl+X et Ctrl+V passent maintenant par le presse-papiers de Windows, dans l'éditeur de code comme dans la ligne de commande.
- Bandeau d'erreur : un bouton **copier** sur chaque bandeau.
- Journal : la pastille **copier ✗ N**, à droite de la saisie, copie toutes les erreurs du journal avec la version de Platine ; clic droit sur une ligne pour copier cette ligne, les erreurs ou tout le journal.
- L'erreur d'un deck `.dj` et celle de l'éditeur de code : clic droit › « Copier l'erreur ».

Tests : 296 (Rust) + extension VS Code.

Vérifié sur une instance isolée : les boutons à l'écran, et le texte arrivé dans le presse-papiers de Windows après une copie déclenchée par le programme. Pas vérifié : les clics eux-mêmes (boutons, menus du clic droit), ni un collage depuis un autre logiciel vers l'éditeur.

## 0.30.0 — 2026-12-18

La fenêtre se plie à tes habitudes : touches à ta main, dispositions gardées, tags de tes fichiers. Le code qui joue se distingue de celui qui est écrit, et l'éditeur montre les mesures à venir.

**Raccourcis**
- Toutes les touches de la fenêtre viennent d'une seule table, qui écrit aussi l'aide (**F1**) : l'aide ne peut plus oublier un raccourci ni en annoncer un qui ne marche pas.
- `raccourcis.txt` (bouton « ✏ raccourcis.txt » de l'aide) change les touches : `lecture = Espace, Ctrl+P`, `tap = aucun`, une famille entière (`hot* = *, Maj+F*`) ou un seul membre (`hot3 = Q`), et une commande de la console sur une touche (`> mix {deck} 16 = Ctrl+J`). **F5** relit le fichier ; une ligne mal écrite est signalée, le reste s'applique.
- `platine raccourcis` affiche les touches en vigueur.
- Corrigé : `Alt+1` … `Alt+5` (espaces de travail) ne faisaient rien depuis la 0.25.0, une autre règle prenait la touche avant.

**Dispositions**
- « ✎ Personnaliser… », dans la liste des espaces de travail : choisis ce que montre la fenêtre (ondes, decks, taille de la bibliothèque, place de l'éditeur, hauteur de la console), donne un nom, **GARDER**. La disposition s'ajoute à la liste avec l'onglet du bas ouvert à ce moment-là ; `Alt+6` … `Alt+9` appellent les quatre premières. Douze au plus, dans `dispositions.txt`.

**Code qui joue, code écrit**
- Pendant une variation ou un morphing, la vue ◉ DIRECT dit que ce qui joue n'est pas dans le fichier (« ✱ variation 5 — pas dans le fichier »), teinte en violet les lignes qui diffèrent, et laisse choisir entre **✱ CE QUI JOUE** et **FICHIER**. Les gestes à la souris ne touchent que les lignes identiques au fichier.
- Dans l'éditeur, la marge montre les coups de chaque piste sur les 4 prochaines mesures, d'après le texte en cours de frappe (pastille **APERÇU**). Les lignes pas encore jouées sont marquées et comptées.

**Contrôleur**
- Profils : `controleur garde ddj400`, `controleur ddj400`, `controleur exporte ddj400 [dossier]`, `controleur importe fichier.map [nom]`, et une pastille par profil dans ⚙ Réglages. Le profil en service revient au lancement suivant quand ni `--map` ni `controleur.map` ne décident. Les affectations liées aux pistes ou aux scènes d'un set restent dans le set.
- Corrigé : une affectation écrite à la fois dans le set et dans le fichier du contrôleur se déclenchait deux fois.

**Bibliothèque**
- Tags lus dans les fichiers (ID3, Vorbis) en arrière-plan : la liste affiche « Artiste — Titre », la recherche trouve l'artiste, l'album et le genre, et un tempo analysé au double ou à la moitié de celui du fichier passe dans les analyses douteuses. `platine tags fichier…` affiche ce qui est lu. Tes fichiers ne sont jamais modifiés.
- Tempo ×2 / ÷2 sans charger le morceau : clic droit sur la ligne, ou `tempo 3 x2`, `tempo 3 /2`, `tempo 3 127.5`. La correction résiste à une nouvelle analyse.
- Corrigé : une nouvelle analyse d'un morceau faisait perdre à sa ligne les tags que tu lui avais donnés (`tag 3 peak`).

**Sous le capot**
- `gui.rs` (7 860 lignes) est découpé en 21 fichiers sous `src/gui/`, un par panneau ; le plus gros fait 1 390 lignes. Même comportement, mêmes tests.
- Les tests n'écrivent plus d'analyses dans le vrai dossier de cache.
- Le fil audio n'est pas touché par cette version (moteur, lecteur, voix et effets inchangés) : les mesures de `platine bench` et de la soirée simulée restent celles de la 0.29.0, elles n'ont pas été refaites.

Tests : 295 (Rust) + extension VS Code. Clippy sans avertissement.

Vu à l'écran, sur une instance muette et isolée : l'aide générée avec un fichier de raccourcis modifié, une variation en cours dans la vue ◉ DIRECT, l'éditeur avec ses 4 mesures d'aperçu, une disposition gardée mise en service avec sa fenêtre de réglage, la bibliothèque qui affiche « Artiste — Titre » après lecture des tags de trois fichiers d'essai, et la fenêtre après le découpage.

Pas vérifié : aucune touche n'a été pressée à la main (les raccourcis, `Alt+1` … `Alt+9`, F5, le relâchement du roll et du reverse sont couverts par les tests de la table, pas par un essai au clavier) ; le bouton « ✏ raccourcis.txt », les pastilles FICHIER et APERÇU, le menu « Tempo ×2 / ÷2 » et les pastilles de profil de ⚙ Réglages n'ont pas été cliqués ; aucun contrôleur MIDI n'a été branché pour les profils ; les tags ont été lus sur des MP3, des FLAC et des WAV, pas sur des M4A ni des OGG, et pas sur une bibliothèque de plusieurs milliers de morceaux. Toujours à essayer de ton côté : débrancher un vrai périphérique audio, et la latence d'entrée sur une vraie carte son.

## 0.29.0 — 2026-12-18

Quatre gestes pour la scène : le reverse tenu, des pistes à l'abri des variations, un rappel d'instantané qu'on voit avancer et qu'on arrête, et la transition du pilote écoutée d'avance.

**Reverse (censor)**
- `reverse a` (ou `censor a`) : tant que tu tiens, le morceau est lu à l'envers, au même tempo ; quand tu lâches, il reprend là où il en serait sans le geste. Dans la fenêtre : Alt+V maintenu, ou le pad **REVERSE** du mode REPEAT. Au contrôleur : `map note 43 reverse a`.
- Pendant le reverse, ni keylock ni transposition : la hauteur suit la vitesse, comme pendant un frein.
- Pour lui faire une place, les pads STUTTER 4 et STUTTER 8 n'en font plus qu'un : clic pour 4 temps, clic droit pour 8.

**Pistes verrouillées**
- `varie c verrou kick bass` : ces pistes ne bougent plus, ni par les variations (`varie`) ni par le morphing (`morph`). `varie c libre` les rend, `varie c verrou` les liste. Dans la fenêtre : clic droit sur une piste du set (🔒).
- Pendant un morphing, une piste verrouillée reste celle du deck jusqu'au bout : « C joue le set de D, sauf kick ».
- Un nom mal tapé propose le bon. Le verrou tient jusqu'à l'éjection du deck.

**Instantanés**
- Pendant un rappel en fondu (`rappel 2 8`), les curseurs, les potards et le crossfader affichés suivent le fondu au lieu de sauter à l'arrivée. L'onglet EFFETS montre où il en est.
- `rappel stop` (bouton STOP) l'arrête où il en est ; `rappel annule` (ANNULER) revient à la console d'avant. Un stutter ou une transition programmés continuent : seul le fondu s'arrête.
- Un nouveau rappel pendant un fondu part de là où la console en est.

**Pilote**
- `pilote essai` (bouton 🎧 ESSAI) : la transition qu'il a prévue, jouée d'avance dans le casque. Le morceau qui sort est pris à la mesure où elle partira, celui qui entre à sa mesure d'entrée. La salle n'entend rien, rien ne bouge sur la console.

**Script du mix**
- Les pas d'un rappel en fondu s'écrivent avec un groupe (`à 64 a vol 0.5 groupe 1`), et `rappel stop` écrit `à-annule 1` : le rendu du script s'arrête au même endroit que toi. Les anciens scripts se relisent sans changement.

Tests : 284 (Rust) + extension VS Code. La soirée simulée passe maintenant par le reverse.

Pas vérifié : personne n'a écouté le reverse ni l'essai du pilote au casque (le script de l'essai est vérifié, pas le son) ; le bouton 🎧 ESSAI n'a pas été vu à l'écran (il n'apparaît que pilote en marche, ce qui chargerait et jouerait des morceaux) ; Alt+V et le clic droit sur une piste n'ont pas été essayés à la main. Le pad REVERSE, le cadenas des pistes et l'avancement du fondu ont été vus sur une instance muette.

## 0.28.0 — 2026-12-18

Le langage `.dj` gagne des variations de piste, le pilote explique ses choix dans le script du mix, et le diagnostic mesure l'entrée audio.

**Langage**
- Plusieurs variations par piste, quatre au plus : `kick "bd*4" every 4 last ply 2 every 8+6 mute`. Quand deux tombent sur la même mesure, elles s'appliquent toutes les deux, dans l'ordre de la ligne.
- `every` vise la mesure de ton choix : `every 4 last` pour la dernière de chaque groupe de 4 (la fin de phrase), `every 8+6` pour la septième sur huit. `every 4` seul reste la première.
- `sometimes` : une mesure au hasard. `sometimes rev` (une sur deux), `sometimes 0.25 ply 2` (une sur quatre). Le tirage est le même à chaque passage.
- `ply 2` répète chaque coup sur place. `off 1/8` ajoute une copie décalée du motif (`off 1/16 12` : une octave au-dessus ; `off -1/8` : avant). Les deux servent aussi après `every` et `sometimes`.
- Vitesses à virgule : `"[bd sn hh]*1.5"`, `"…/1.5"`, `fast 1.5`, `slow 2.5`. Le motif se décale d'une mesure à l'autre.
- La limite de densité (2048 coups ou pas par mesure) compte ces variations : `"bd*512" ply 16` est refusé avec un message.
- VS Code et l'éditeur de la fenêtre : coloration, complétion après `every` et `sometimes`, aide au survol.

**Pilote**
- Ses décisions sont notées dans le script du mix (`script on`, ou `rec on`), à leur instant et avec leur raison : `2:10.004  // pilote : « Un » → « Deux » : fondu sur 16 mesures — même tonalité`. Ce sont des notes : `script rendu` et la timeline les ignorent.

**Diagnostic**
- Avec une entrée audio (platine vinyle, micro), la fenêtre DIAGNOSTIC et `diag` donnent sa latence jusqu'à la sortie : l'âge du son à son arrivée (daté par la carte son), son attente dans la file, et la latence de sortie. La conversion dans la carte elle-même n'est pas comptée.

Tests : 281 (Rust) + extension VS Code. La soirée simulée passe par les nouvelles variations : toujours aucun appel à l'allocateur sur le fil audio.

Pas vérifié : la latence d'entrée sur une vraie carte son (aucune entrée n'a été ouverte pendant le développement) ; personne n'a écouté les nouvelles variations.

## 0.27.0 — 2026-12-18

**Bandeau d'erreur**
- Une erreur ne reste plus seulement dans le journal : elle s'affiche en rouge sous la barre du haut, le temps de la lire (5 à 12 secondes selon sa longueur). La souris dessus la retient, × la ferme.
- La même erreur qui revient ne fait qu'un bandeau, avec son compte (×2). Trois bandeaux au plus ; au-delà, « + N autres erreurs dans le journal ».
- Seules les erreurs (« ✗ ») y passent : les remarques (« ⚠ »), ce que tu tapes et les lignes de détail restent dans le journal. L'écran du public ne le montre pas.

**Pilote**
- Ses règles sont gardées d'une soirée à l'autre : transitions interdites ou seules permises, plage de tempo, mots à éviter ou à préférer, verrous de tempo et de ton. Au lancement, Platine rappelle celles qu'il a reprises. `pilote regles off` (ou EFFACER) les retire pour de bon.
- Les verrous de deck (`pilote verrou b`) ne valent que pour la soirée : ils tiennent à ce qui est posé sur le deck ce soir-là.

**Sets tout faits**
- Un nom mal tapé propose le bon : `load b jungel` répond « tu voulais dire « jungle » ? ».

Tests : 274 (Rust) + extension VS Code.

## 0.26.0 — 2026-12-18

25 nouveaux sets tout faits, qu'on pose sur un deck en un geste, et les trois derniers chantiers « temps réel » de la feuille de route.

**Sets tout faits**
- 25 nouveaux sets, soit 36 en tout, rangés par famille : house et disco (`deephouse`, `techhouse`, `acidhouse`, `disco`, `funk`, `progressive`, `amapiano`, `latin`), techno et trance (`acidtechno`, `industriel`, `dubtechno`, `electro`, `psytrance`, `eurodance`, `hardcore`), breaks et basses (`jungle`, `breakbeat`, `dubstep`, `footwork`), hip-hop et tempos lents (`trap`, `reggaeton`, `triphop`, `dub`), ambiances (`synthwave`, `idm`). Chacun est commenté et se joue en scènes.
- Bouton **SETS** en tête de chaque deck, et **POSER UN SET TOUT FAIT** sur un deck vide : un menu par famille, puis « Tes sets », les fichiers `.dj` de ton dossier.
- Onglet **SETS** dans la bibliothèque : chaque set se glisse sur un deck, se pose par double-clic sur le deck actif, ou par clic droit sur le deck de ton choix. En grand panneau, chaque set a sa présentation et ses boutons A B C D.
- Console : `load b jungle` pose le set sur le deck B, `sets` donne la liste. Le fichier est écrit à côté de tes sets, avec les samples de démo. Rien n'est écrasé : un `jungle.dj` déjà là est repris avec tes retouches, et le même set sur un deuxième deck donne `jungle 2.dj`.
- `platine styles` liste les sets avec leur tempo ; `platine new` propose le bon nom quand il est mal tapé.
- `platine render set.dj --scene drop` rend une seule scène.
- Corrigé dans `trance` : les accords hachés et l'arpège faisaient défiler les quatre accords dans chaque mesure au lieu de suivre la basse. Ils tiennent maintenant l'accord de la mesure.
- Le README a une liste « À savoir » sur les motifs (`<a b>*4` fait défiler l'alternance dans la mesure, `<a b>!4` répète l'élément de la mesure, entre autres), et dit ce que contiennent les samples de démo.
- **À savoir** : ces sets ont été vérifiés par le programme (aucune erreur, aucune remarque, niveaux mesurés scène par scène), pas à l'oreille.

**Latence réelle**
- La latence de sortie n'est plus estimée à un tampon : Platine lit celle que la carte son annonce à chaque rappel (ce qui attend dans son tampon, plus son délai propre) et la lisse. L'horloge MIDI, Ableton Link, le tap tempo et la position audible s'en servent. Sur la machine de développement : 43 ms annoncés pour un tampon de 10 ms.
- Le diagnostic (`diag`, fenêtre DIAGNOSTIC) affiche cette latence, et dit « estimée » quand la carte ne la donne pas.
- Quand la carte son demande plusieurs blocs d'un coup, chacun porte son propre horodatage : la position lue par l'interface et l'horloge MIDI ne saute plus en avant.
- **À savoir** : si tu avais réglé `--midi-offset` à l'oreille, il compensait en partie l'ancienne estimation. Il est sans doute à réduire.

**Fil audio**
- Les commandes arrivent au fil audio par un anneau préalloué, alimenté par un fil relais : il n'y libère plus les blocs internes du canal. Rien ne change pour le reste du programme, et aucune commande n'est perdue si la carte son s'arrête (le relais patiente).
- Les fils de la corbeille et des notifications ne s'endorment plus sur leur canal : le fil audio n'a plus personne à réveiller (un réveil prend un verrou et un appel au système).
- L'allocateur compte les appels de chaque fil. Le diagnostic a un nouvel incident : « rappels où le fil audio a alloué de la mémoire ».

**Soirée simulée**
- `platine endurance [heures]` : toute une soirée calculée sans carte son (6 h par défaut, en 20 minutes environ), avec un scénario de DJ qui se répète, et les vérifications qu'un test court ne peut pas faire : son sain, tempo sans dérive, niveau et mémoire stables, rien de perdu, aucun appel à l'allocateur sur le chemin audio.
- Résultat sur la machine de développement : 6 h 05 de son en 18 min 44, niveau sonore et mémoire (72 Mo) identiques du début à la fin, tempo dérivé de 0,02 millionième (une demi-milliseconde en 6 h), aucun appel à l'allocateur sur le chemin audio, rien de perdu, pointe du moteur à 1,2 ms (11 % d'un bloc).
- Nouveau test : la mesure 10 808 (6 h à 120 bpm) sonne comme la mesure 8. Mesuré au passage : un coup tombe à un échantillon près (21 µs) selon l'arrondi de la position, et cet écart ne grandit pas avec la durée.

**Fenêtre**
- Corrigé : fermée pendant qu'elle était réduite, Platine se rouvrait dans une fenêtre de 80 × 103 pixels dans le coin de l'écran (la taille enregistrée valait 0 × 0). Au lancement, une taille plus petite que le minimum est remplacée par la taille de départ.
- La table de mixage ne calcule plus de taille négative quand la fenêtre est minuscule.

Tests : 272 (Rust) + extension VS Code.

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
