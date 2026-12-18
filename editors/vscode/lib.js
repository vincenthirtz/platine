// Logique de l'extension Platine, sans dépendance à VS Code (testable avec node).
'use strict';

const MASTER = {
  bpm: 'Tempo en battements par minute (20–400). Ne s\'impose que si tu le modifies dans le fichier.',
  swing: 'Retarde les doubles-croches faibles (0 à 0.9).',
  quant: 'N\'applique les changements que toutes les N mesures (ex. `quant 4`).',
  delaytime: 'Durée du delay en temps : `0.75` = croche pointée.',
  delayfb: 'Réinjection du delay (0 à 0.95).',
  master: 'Volume général (1 = normal).',
  map: 'Affecte un bouton ou potard MIDI : `map cc 21 filter`, `map note 36 mute kick`, `map note 11 ch 1 play a`, `map bend ch 1 pitch a 8`. La commande `learn` de Platine les écrit pour toi.',
  scene: 'Scène : `scene drop kick hats bass`, puis la commande `scene drop` en live (bascule à la mesure suivante).',
  let: 'Variable : `let groove = "bd ~ [~ bd] ~"` (un motif, un nombre ou des paramètres), puis `$groove` plus bas — comme motif, dans un motif, ou comme valeur.',
  preset: 'Réglage réutilisable : `preset dub = lpf 400 res 0.6`, puis `preset dub` (ou `$dub`) sur une piste.',
};

const PARAMS = {
  gain: 'Volume de la piste (1 = normal).', pan: 'Panoramique de -1 (gauche) à 1 (droite).',
  lpf: 'Filtre passe-bas, en Hz (20000 = ouvert).', res: 'Résonance du filtre (0 à 1).', hpf: 'Filtre passe-haut, en Hz.',
  att: 'Attaque de l\'enveloppe (s).', dec: 'Décroissance (s). Pour la batterie : multiplie la longueur du son.',
  sus: 'Niveau tenu (0 à 1).', rel: 'Relâchement (s).', env: 'Enveloppe de filtre (synthés) : le son « acid ».',
  legato: 'Durée tenue des notes, en fraction du pas.', speed: 'Vitesse des samples (négatif = à l\'envers), accordage de la batterie.',
  fit: 'Cale le sample sur N mesures en changeant sa vitesse (la hauteur suit).',
  stretch: 'Cale le sample sur N mesures en gardant sa hauteur (time-stretch).',
  begin: 'Début de la portion de sample jouée (0 à 1).', end: 'Fin de la portion de sample jouée (0 à 1).',
  cut: 'Groupe de coupure : une note coupe les autres du même groupe (charley fermé / ouvert).',
  crush: 'Réduction en bits (16 = propre, 4 = très sale).', coarse: 'Sous-échantillonnage (2, 4, 8… : lo-fi).',
  chorus: 'Chorus sur toute la piste (0 à 1) : épaissit et élargit.', phaser: 'Phaser sur toute la piste (0 à 1) : balayage tournant.',
  delay: 'Envoi vers le delay (0 à 1).', verb: 'Envoi vers la reverb (0 à 1).',
  oct: 'Transposition en octaves.', trans: 'Transposition en demi-tons.', detune: 'Désaccord du supersaw.',
  ratio: 'Rapport de fréquence du synthé fm.', index: 'Brillance du synthé fm.', dist: 'Saturation.',
};

const KEYS = {
  fast: 'Accélère le motif : `fast 2`.', slow: 'Ralentit le motif : `slow 2` = sur 2 mesures.', rev: 'Joue le motif à l\'envers.',
  every: 'Une mesure sur N : `every 4 fast 2` (rev, fast N, slow N, mute, degrade P, ply N, off T). `every 4 last` vise la dernière mesure du groupe, `every 8+6` la septième. Jusqu\'à 4 variations par piste.',
  sometimes: 'Une mesure au hasard : `sometimes rev` (une sur deux), `sometimes 0.25 ply 2` (une sur quatre). Le tirage est le même à chaque passage.',
  ply: 'Répète chaque coup sur place : `ply 2` double chaque note dans sa durée.',
  off: 'Ajoute une copie décalée du motif : `off 1/8` (un écho d\'une croche), `off 1/16 12` (copie une octave au-dessus).',
  degrade: 'Supprime une part des notes au hasard : `degrade 0.3`.', duck: 'Sidechain : `duck kick 0.8` baisse la piste à chaque kick.',
  scale: 'Les nombres deviennent des degrés de gamme : `scale minor`.', root: 'Note de base de la gamme : `root c3`.',
  sample: 'Joue un sample par numéro de variante ou de tranche : `sample brk slice 8`.', slice: 'Découpe le sample en N tranches.',
  arp: 'Arpégiateur : égrène les accords (`up`, `down`, `updown`, `random`).',
};

const WAVES = { sine: 'Sinusoïde pure.', tri: 'Triangle, doux.', saw: 'Dent de scie, riche (basses, leads).', square: 'Carré, creux.', supersaw: 'Sept dents de scie désaccordées (nappes trance).', pluck: 'Corde pincée (Karplus-Strong).', fm: 'Synthèse FM (cloches, basses métalliques).' };
const DRUMS = { bd: 'Grosse caisse.', sn: 'Caisse claire.', cp: 'Clap.', hh: 'Charley fermé.', oh: 'Charley ouvert.', cy: 'Cymbale crash.', sh: 'Shaker.', rim: 'Rimshot.', lt: 'Tom grave.', mt: 'Tom médium.', ht: 'Tom aigu.', cb: 'Cloche (cowbell).', 808: 'Grosse caisse 808 longue, accordable avec `speed`.', rd: 'Cymbale ride.', cl: 'Claves.' };
const SCALES = ['major', 'minor', 'dorian', 'phrygian', 'lydian', 'mixolydian', 'harmonic', 'pentamin', 'pentamaj', 'blues', 'chromatic'];
const CHORDS = { maj: '0 4 7', min: '0 3 7', dim: '0 3 6', aug: '0 4 8', sus2: '0 2 7', sus4: '0 5 7', five: '0 7', six: '0 4 7 9', m6: '0 3 7 9', 7: '0 4 7 10', maj7: '0 4 7 11', min7: '0 3 7 10', dim7: '0 3 6 9', m7b5: '0 3 6 10', 9: '0 4 7 10 14', maj9: '0 4 7 11 14', min9: '0 3 7 10 14', add9: '0 4 7 14', min11: '0 3 7 10 14 17' };
const ARP = { up: 'Du grave à l\'aigu.', down: 'De l\'aigu au grave.', updown: 'Monte, puis descend au pas suivant.', random: 'Ordre au hasard (reproductible).' };
const EVERY_OPS = ['rev', 'fast', 'slow', 'mute', 'degrade', 'ply', 'off'];
const MAP_CC = ['filter', 'fader', 'eq', 'bpm', 'xfade', 'cuemix', 'cuevol', 'fxamt', 'macro', 'vol', 'pitch', 'jog'];
const MAP_NOTE = ['mute', 'solo', 'kill', 'tap', 'back', 'play', 'nudge', 'scene', 'cue', 'cuepoint', 'sync', 'keylock', 'hot', 'loop', 'jump', 'echo', 'echoout', 'brake', 'roll', 'repeat', 'freeze', 'reverse', 'slip', 'keysync', 'pad', 'sample', 'spinback', 'fx'];
const DECKS = ['a', 'b', 'c', 'd'];
// Actions dont le premier argument est un deck (facultatif pour filter, eq et play).
const MAP_DECK = ['vol', 'pitch', 'jog', 'cuepoint', 'sync', 'keylock', 'hot', 'loop', 'jump', 'echo', 'echoout', 'brake', 'roll', 'repeat', 'freeze', 'reverse', 'slip', 'keysync', 'spinback', 'fx', 'fxamt', 'filter', 'eq', 'play'];
const LFO = { sin: 'LFO sinus : `lpf sin 300 3000 16` (min, max, mesures).', tri: 'LFO triangle.', saw: 'LFO dent de scie (monte puis retombe).', sqr: 'LFO carré.', rand: 'Valeur au hasard à chaque note : `gain rand 0.3 0.8`.' };

/** Erreurs et remarques de `platine check --json` → positions dans le texte (lignes à partir de 0). */
function toDiagnostics(json, lines) {
  const out = [];
  const lineAt = (n) => Math.min(Math.max(n - 1, 0), Math.max(lines.length - 1, 0));
  const whole = (l) => {
    const t = lines[l] || '';
    const s = t.length - t.trimStart().length;
    return [s, Math.max(t.trimEnd().length, s + 1)];
  };
  for (const e of json.errors || []) {
    const l = lineAt(e.line);
    let range;
    if (e.col) {
      range = [e.col - 1, e.col];
    } else {
      // Le mot fautif est le dernier entre apostrophes avant la suggestion (« — tu voulais dire »).
      const head = e.msg.split(' — ')[0];
      const quoted = [...head.matchAll(/'([^'\s]+)'/g)].map((m) => m[1]);
      const word = quoted[quoted.length - 1];
      const i = word ? (lines[l] || '').indexOf(word) : -1;
      range = i >= 0 ? [i, i + word.length] : whole(l);
    }
    out.push({ line: l, start: range[0], end: range[1], msg: e.msg, severity: 'error' });
  }
  for (const w of json.warnings || []) {
    const l = lineAt(w.line);
    const [s, e] = whole(l);
    out.push({ line: l, start: s, end: e, msg: w.msg, severity: 'warning' });
  }
  return out;
}

const item = (label, kind, doc) => ({ label: String(label), kind, doc: doc || '' });
const fromMap = (m, kind) => Object.entries(m).map(([k, d]) => item(k, kind, d));

/** Propositions de complétion pour la position `col` de la ligne `line`.
 *  `prevLines` : lignes précédentes (pour savoir de quelle piste continue une ligne indentée).
 *  ctx : { tracks: [...], samples: [...] } (d'après le dernier `check`). */
function completions(line, col, prevLines, ctx) {
  const before = line.slice(0, col);
  const tracks = ctx.tracks || [];
  const samples = ctx.samples || [];
  // Variables et presets définis plus haut (`let nom = …`, `preset nom = …`).
  const defs = prevLines.map((l) => /^(let|preset)\s+([A-Za-z_]\w*)\s*=\s*(.*)$/.exec(l)).filter(Boolean);
  if (/\$\w*$/.test(before)) return defs.map((m) => item('$' + m[2], 'variable', `${m[1]} ${m[2]} = ${m[3]}`));
  if (/^\S+\s.*\bpreset\s+\w*$/.test(before)) return defs.filter((m) => m[1] === 'preset').map((m) => item(m[2], 'variable', `preset ${m[2]} = ${m[3]}`));
  // Ligne de piste concernée (une ligne indentée continue la précédente non indentée).
  let head = line;
  if (/^\s/.test(line)) {
    for (let i = prevLines.length - 1; i >= 0; i--) {
      if (/^\S/.test(prevLines[i]) && !prevLines[i].startsWith('//')) { head = prevLines[i]; break; }
    }
  }
  const synth = /^\S+\s+(synth\s+)?(sine|sin|tri|saw|square|sqr|pulse|supersaw|pluck|fm)\b/.test(head);
  const inPattern = ((before.match(/"/g) || []).length % 2) === 1;
  if (inPattern) {
    const word = before.split(/[\s\[\]<>{}(),|"]/).pop();
    if (word.includes("'")) return fromMap(CHORDS, 'chord').map((c) => ({ ...c, doc: `Accord ${c.label} : demi-tons ${c.doc}` }));
    if (synth) return [];
    return [...fromMap(DRUMS, 'drum'), ...samples.map((s) => item(s, 'sample', 'Sample du dossier samples/'))];
  }
  const words = before.trim().split(/\s+/).filter(Boolean);
  const startsNew = /\s$/.test(before) || before === '';
  const prev = startsNew ? words[words.length - 1] : words[words.length - 2];
  const first = startsNew ? (words.length === 0 ? null : words[0]) : (words.length <= 1 ? null : words[0]);
  if (first === null && !/^\s/.test(line)) return fromMap(MASTER, 'keyword');
  if (first === 'map') {
    const n = words.length - (startsNew ? 0 : 1);
    if (n === 1) return [item('cc', 'keyword', 'Potentiomètre / fader (control change).'), item('note', 'keyword', 'Bouton / pad (note).'), item('bend', 'keyword', 'Pitch bend 14 bits (fader de pitch).')];
    // map cc N [ch C] action… ; map bend [ch C] pitch D N
    let at = words[1] === 'bend' ? 2 : 3;
    if (words[at] === 'ch' && n > at) at += 2;
    if (n === at) {
      const acts = words[1] === 'bend' ? ['pitch'] : words[1] === 'cc' ? MAP_CC : MAP_NOTE;
      const ch = words[at - 2] === 'ch' ? [] : [item('ch', 'keyword', 'Canal MIDI (1 à 16), si le contrôleur en utilise un par deck.')];
      return [...acts.map((a) => item(a, 'keyword')), ...ch];
    }
    if (n === at + 1 && MAP_DECK.includes(prev)) {
      const decks = DECKS.map((x) => item(x, 'keyword', 'Deck ' + x.toUpperCase()));
      return prev === 'eq' ? [...decks, ...['low', 'mid', 'high'].map((b) => item(b, 'keyword'))] : decks;
    }
    if (words[at] === 'eq' && n === at + 2 && DECKS.includes(prev)) return ['low', 'mid', 'high'].map((b) => item(b, 'keyword'));
    if (['fader', 'mute', 'solo', 'cue'].includes(prev)) return tracks.map((t) => item(t, 'track'));
    if (['eq', 'kill'].includes(prev)) return ['low', 'mid', 'high'].map((b) => item(b, 'keyword'));
    return [];
  }
  if (first === 'scene') return (words.length - (startsNew ? 0 : 1)) >= 2 ? tracks.map((t) => item(t, 'track')) : [];
  switch (prev) {
    case 'duck': return tracks.map((t) => item(t, 'track', 'Piste qui déclenche le sidechain'));
    case 'scale': return SCALES.map((s) => item(s, 'scale', 'Gamme'));
    case 'arp': return fromMap(ARP, 'keyword');
    case 'sample': return samples.map((s) => item(s, 'sample', 'Sample du dossier samples/'));
    case 'synth': return fromMap(WAVES, 'wave');
  }
  // Après `every 4`, `every 4 last`, `sometimes` ou `sometimes 0.3` : l'opération à appliquer.
  const done = startsNew ? words : words.slice(0, -1);
  const [w1, w2, w3] = [done[done.length - 1], done[done.length - 2], done[done.length - 3]];
  const ops = () => EVERY_OPS.map((o) => item(o, 'keyword'));
  if (w2 === 'every') return [...ops(), item('last', 'keyword', 'La dernière mesure du groupe')];
  if ((w3 === 'every' && w1 === 'last') || w1 === 'sometimes' || (w2 === 'sometimes' && /^[0-9.]+$/.test(w1))) return ops();
  if (PARAMS[prev]) return fromMap(LFO, 'function');
  const list = [...fromMap(PARAMS, 'param'), ...fromMap(KEYS, 'keyword')];
  // Juste après le nom d'une nouvelle piste : forme d'onde possible.
  if (!/^\s/.test(line) && words.length - (startsNew ? 0 : 1) === 1) list.unshift(...fromMap(WAVES, 'wave'));
  return list;
}

/** Aide au survol d'un mot (ou d'un accord `c3'min7`). */
function hover(word) {
  if (!word) return null;
  const chord = word.split("'");
  if (chord.length >= 2 && CHORDS[chord[1]]) {
    return `**Accord ${chord[1]}** sur ${chord[0]} — demi-tons ${CHORDS[chord[1]]}${chord[2] ? ` · renversement ${chord[2]}` : ''}`;
  }
  const tables = [[MASTER, 'réglage'], [PARAMS, 'paramètre'], [KEYS, 'transformation'], [WAVES, 'forme d\'onde'], [DRUMS, 'son de batterie'], [ARP, 'mode d\'arpège'], [LFO, 'modulation']];
  for (const [t, what] of tables) if (Object.prototype.hasOwnProperty.call(t, word)) return `**${word}** (${what}) — ${t[word]}`;
  if (SCALES.includes(word)) return `**${word}** (gamme)`;
  return null;
}

module.exports = { toDiagnostics, completions, hover };
