// Lecture de secours des EAN-13 (web/js/ean.js) : code imprimé sur une illustration, sans marge claire.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { decodeEan13 } from '../../web/js/ean.js';

const L = ['0001101', '0011001', '0010011', '0111101', '0100011', '0110001', '0101111', '0111011', '0110111', '0001011'];
const G = L.map((c) => [...c].map((b) => (b === '0' ? '1' : '0')).reverse().join(''));
const R = L.map((c) => [...c].map((b) => (b === '0' ? '1' : '0')).join(''));
const P = ['LLLLLL', 'LLGLGG', 'LLGGLG', 'LLGGGL', 'LGLLGG', 'LGGLLG', 'LGGGLL', 'LGLGLG', 'LGLGGL', 'LGGLGL'];

function bits(code) {
  let b = '101';
  for (let i = 1; i <= 6; i++) b += (P[+code[0]][i - 1] === 'L' ? L : G)[+code[i]];
  b += '01010';
  for (let i = 7; i <= 12; i++) b += R[+code[i]];
  return b + '101';
}

// Pseudo-aléatoire reproductible.
let seed = 7;
const rnd = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);

/** Image en niveaux de gris : fond sombre texturé, code de `m` px par module avec seulement `quiet` modules de marge claire. */
function image(code, { m = 4, quiet = 2, reverse = false } = {}) {
  let b = bits(code);
  if (reverse) b = [...b].reverse().join('');
  const w = 640, h = 120;
  const g = new Uint8Array(w * h);
  const x0 = Math.round((w - b.length * m) / 2);
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const i = Math.floor((x - x0) / m);
      let v = 70 + rnd() * 40; // illustration sombre autour
      if (y > 20 && y < 100 && i >= -quiet && i < b.length + quiet) v = i >= 0 && i < b.length && b[i] === '1' ? 15 + rnd() * 20 : 150 + rnd() * 60;
      g[y * w + x] = v;
    }
  return [g, w, h];
}

test('code sans marge claire, sur une illustration', () => {
  assert.equal(decodeEan13(...image('9782803676767')), '9782803676767');
  assert.equal(decodeEan13(...image('9782412076620', { m: 3, quiet: 1 })), '9782412076620');
});

test('code tenu à l’envers', () => {
  assert.equal(decodeEan13(...image('9782803676767', { reverse: true })), '9782803676767');
});

test('rien sur du bruit ni sur un code qui n’est pas un livre', () => {
  const w = 640, h = 120, g = new Uint8Array(w * h);
  for (let i = 0; i < g.length; i++) g[i] = rnd() * 255;
  assert.equal(decodeEan13(g, w, h), null);
  assert.equal(decodeEan13(...image('3017620422003')), null, 'préfixe hors livres');
});
