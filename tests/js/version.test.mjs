// Les numéros de version doivent concorder : VERSION du service worker, ?v= de index.html, des imports et de SHELL.
// Un ?v= oublié mélange deux versions à la mise à jour (node --test web/js/).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (p) => readFileSync(new URL(p, import.meta.url), 'utf8');

test('?v= partout égal à la VERSION du service worker', () => {
  const sw = read('../../web/sw.js');
  const v = sw.match(/VERSION = 'tranche-v(\d+)'/)[1];
  const found = [
    ...read('../../web/index.html').matchAll(/\?v=(\d+)/g),
    ...read('../../web/js/app.js').matchAll(/\.js\?v=(\d+)/g),
    ...read('../../web/js/sync.js').matchAll(/\.js\?v=(\d+)/g),
    ...read('../../web/js/scanner.js').matchAll(/\.js\?v=(\d+)/g),
    ...sw.matchAll(/'\/[^']+\?v=(\d+)'/g),
  ].map((m) => m[1]);
  assert.ok(found.length >= 10, `${found.length} références`);
  assert.deepEqual([...new Set(found)], [v]);
  for (const f of ['/style.css', '/js/app.js', '/js/catalog.js', '/js/store.js', '/js/sync.js', '/js/scanner.js', '/js/ean.js', '/js/helpers.js']) assert.ok(sw.includes(`'${f}?v=${v}'`), `${f} dans SHELL`);
});
