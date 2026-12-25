// Contrastes du texte (WCAG 1.4.3, AA : 4,5:1 pour le texte courant), calculés sur les couleurs de web/style.css et
// des pages partagées (src/share.rs) : pastilles des membres, coche « Lu », boutons du verdict « manquant », numéros
// des tomes possédés, « Nous l'avons » des pages partagées (thème clair et sombre).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (p) => readFileSync(new URL(p, import.meta.url), 'utf8');
const css = read('../../web/style.css');
const share = read('../../src/share.rs');

const rgb = (hex) => {
  const h = hex.replace('#', '');
  const full = h.length === 3 ? [...h].map((c) => c + c).join('') : h;
  return [0, 2, 4].map((i) => parseInt(full.slice(i, i + 2), 16));
};
const luminance = (hex) => {
  const [r, g, b] = rgb(hex).map((c) => c / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a, b) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
};
/** Couleur `fg` d'opacité `alpha` posée sur `bg`. */
const over = (fg, alpha, bg) => `#${rgb(fg).map((c, i) => Math.round(c * alpha + rgb(bg)[i] * (1 - alpha)).toString(16).padStart(2, '0')).join('')}`;
const decl = (src, re, what) => {
  const m = src.match(re);
  assert.ok(m, `introuvable : ${what}`);
  return m[1];
};

test('pastilles des membres : la lettre se lit sur chaque couleur de la palette', () => {
  const letter = decl(css, /\.owner \{[^}]*?\bcolor:\s*(#[0-9a-f]{3,6})/i, '.owner color');
  const palette = [...css.matchAll(/--o([0-6c]):\s*(#[0-9a-f]{6})/gi)].map((m) => [m[1], m[2]]);
  assert.equal(palette.length, 8, 'palette --o0 à --o6 et --oc');
  for (const [k, bg] of palette) assert.ok(contrast(letter, bg) >= 4.5, `--o${k} ${bg} : ${contrast(letter, bg).toFixed(2)}:1`);
});

test('coche « Lu » des cartes et numéros des tomes possédés', () => {
  const ok = decl(css, /--ok:\s*(#[0-9a-f]{6})/i, '--ok');
  const check = decl(css, /\.pill\.read \{[^}]*?\bcolor:\s*(#[0-9a-f]{3,6})/i, '.pill.read color');
  assert.ok(contrast(check, ok) >= 4.5, `coche : ${contrast(check, ok).toFixed(2)}:1`);
  const owned = decl(css, /--st-possede:\s*(#[0-9a-f]{6})/i, '--st-possede');
  assert.ok(contrast('#ffffff', owned) >= 4.5, `tome possédé : ${contrast('#ffffff', owned).toFixed(2)}:1`);
});

test('verdict « manquant » : texte blanc des boutons translucides', () => {
  const bg = decl(css, /\.verdict\.missing \{ background:\s*(#[0-9a-f]{6})/i, '.verdict.missing');
  const alpha = Number(decl(css, /\.v-actions \.btn \{[^}]*?background:\s*rgb\(255 255 255 \/ ([.\d]+)\)/, '.v-actions .btn'));
  const button = over('#ffffff', alpha, bg);
  assert.ok(contrast('#ffffff', button) >= 4.5, `« Retour au scanner » : ${contrast('#ffffff', button).toFixed(2)}:1`);
});

test('pages partagées : « Nous l’avons », « Manque » et les liens, en clair comme en sombre', () => {
  const light = decl(share, /:root\{color-scheme:light dark;([^}]+)\}/, 'thème clair');
  const dark = decl(share, /prefers-color-scheme:dark\)\{:root\{([^}]+)\}/, 'thème sombre');
  const vars = (block, base = {}) => ({ ...base, ...Object.fromEntries([...block.matchAll(/--([a-z]+):(#[0-9a-f]{3,6})/gi)].map((m) => [m[1], m[2]])) });
  const l = vars(light);
  const d = vars(dark, l);
  for (const [name, v] of [['clair', l], ['sombre', d]]) {
    for (const fg of ['ok', 'miss']) {
      for (const bg of ['card', 'bg']) assert.ok(contrast(v[fg], v[bg]) >= 4.5, `${name} : --${fg} sur --${bg} ${contrast(v[fg], v[bg]).toFixed(2)}:1`);
    }
  }
});
