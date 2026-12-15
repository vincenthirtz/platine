const assert = require('assert');
const lib = require('./lib');
// Diagnostics
const lines = ['swing 2', 'kick "bd kcik"', 'hats "hh [hh"'];
let d = lib.toDiagnostics({ errors: [{ line: 2, col: null, msg: "piste 'kick' : son inconnu 'kcik' — tu voulais dire « kick » ?" }], warnings: [{ line: 1, msg: 'swing 2 ramené à 0.9' }] }, lines);
assert.deepStrictEqual(d[0], { line: 1, start: 9, end: 13, msg: d[0].msg, severity: 'error' });
assert.deepStrictEqual([d[1].line, d[1].start, d[1].end, d[1].severity], [0, 0, 7, 'warning']);
d = lib.toDiagnostics({ errors: [{ line: 3, col: 13, msg: 'x' }] }, lines);
assert.deepStrictEqual([d[0].line, d[0].start, d[0].end], [2, 12, 13]);
// Complétions
const ctx = { tracks: ['kick', 'bass'], samples: ['brk'] };
const labels = (l, c, p = []) => lib.completions(l, c ?? l.length, p, ctx).map((x) => x.label);
assert.ok(labels('kick "bd ').includes('808') && labels('kick "bd ').includes('brk'), 'sons dans un motif de batterie');
assert.ok(labels(`pad saw "c3'`).includes('min7'), 'accords après une apostrophe');
assert.deepStrictEqual(labels('pad saw "c3 '), [], 'pas de liste de notes');
assert.deepStrictEqual(labels('bass saw "c2" duck '), ['kick', 'bass']);
assert.ok(labels('lead pluck "0 2" scale ').includes('minor'));
assert.ok(labels('lead pluck "0 2" arp ').includes('updown'));
assert.ok(labels('b').includes('bpm'), 'début de ligne : réglages');
assert.ok(labels('bass ').includes('saw'), 'après un nom de piste : formes d\'onde');
assert.ok(labels('bass saw "c2" lpf ').includes('sin'), 'après un paramètre : LFO');
assert.ok(labels('bass saw "c2" ').includes('chorus'));
assert.ok(labels('      ', 6, ['bass saw "c2"']).includes('gain'), 'ligne indentée : paramètres');
assert.deepStrictEqual(labels('map '), ['cc', 'note']);
assert.ok(labels('map cc 21 ').includes('xfade') && !labels('map cc 21 ').includes('tap'));
assert.ok(labels('map note 36 ').includes('scene'));
assert.deepStrictEqual(labels('map note 36 mute '), ['kick', 'bass']);
assert.deepStrictEqual(labels('scene drop '), ['kick', 'bass']);
assert.ok(labels('kick "bd" every 4 ').includes('rev'));
// Survol
assert.ok(lib.hover('chorus').includes('Chorus'));
assert.ok(lib.hover("c3'min7").includes('0 3 7 10'));
assert.ok(lib.hover('808').includes('808'));
assert.strictEqual(lib.hover('zzz'), null);
console.log('lib.js : tous les tests passent');
