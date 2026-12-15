// La politique de contenu (CSP, src/headers.rs) interdit tout script en ligne, eval et les cadres. Ces essais
// gardent l'application compatible : rien qu'elle bloquerait dans index.html, les modules, le service worker et le
// lecteur de codes-barres ; et les hôtes des couvertures montrées telles quelles sont bien autorisés.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';

const read = (p) => readFileSync(new URL(p, import.meta.url), 'utf8');
const headers = read('../../src/headers.rs');
const scripts = [
  ...readdirSync(new URL('../../web/js/', import.meta.url)).filter((f) => f.endsWith('.js')).map((f) => `../../web/js/${f}`),
  '../../web/sw.js',
  '../../web/vendor/barcode-detector-ponyfill.js',
];

test('index.html : ni script ni style en ligne, ni gestionnaire on…=', () => {
  const html = read('../../web/index.html');
  for (const tag of html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)) {
    assert.match(tag[0], /\ssrc="\/[^"]+"/, `script sans src : ${tag[0].slice(0, 80)}`);
    assert.equal(tag[1].trim(), '', 'script avec du code en ligne');
  }
  assert.doesNotMatch(html, /<style\b/, 'balise <style>');
  assert.doesNotMatch(html, /\son[a-z]+\s*=/i, 'gestionnaire en ligne');
  assert.doesNotMatch(html, /javascript:/i);
});

test('scripts : ni eval, ni javascript:, ni gestionnaire ou balise interdits dans les gabarits', () => {
  for (const f of scripts) {
    const src = read(f);
    assert.doesNotMatch(src, /\beval\s*\(|new Function\s*\(|setTimeout\(\s*['"`]|setInterval\(\s*['"`]/, `${f} : code construit à la volée`);
    assert.doesNotMatch(src, /javascript:/i, `${f} : adresse javascript:`);
    if (f.includes('vendor')) continue; // code minifié : seulement les règles ci-dessus
    assert.doesNotMatch(src, /<[a-z][^<>`]*\son[a-z]+=["'$]/i, `${f} : gestionnaire on…= dans un gabarit`);
    assert.doesNotMatch(src, /<(script|style|iframe|object|embed)\b/i, `${f} : balise interdite dans un gabarit`);
    assert.doesNotMatch(src, /setAttribute\(\s*['"]on|insertRule|adoptedStyleSheets/, `${f} : style ou gestionnaire ajouté autrement`);
  }
});

test('CSP : scripts du site seulement, WebAssembly du lecteur de codes-barres, aucun cadre', () => {
  const csp = headers.match(/format!\(\s*"(default-src 'self';[^"]+)"/)[1].replace(/\\\s+/g, ' ');
  assert.match(csp, /script-src 'self' 'wasm-unsafe-eval';/);
  assert.doesNotMatch(csp, /'unsafe-eval'|script-src[^;]*'unsafe-inline'|style-src 'self' 'unsafe-inline'/);
  assert.match(csp, /frame-ancestors 'none'/);
  assert.match(csp, /object-src 'none'/);
  assert.match(csp, /base-uri 'none'/);
  // Le lecteur charge sa copie locale du .wasm (pas le CDN que le paquet utilise par défaut).
  const scanner = read('../../web/js/scanner.js');
  assert.match(scanner, /locateFile:[^\n]*'\/vendor\/zxing_reader\.wasm'/);
});

test('CSP : les sources de couvertures du serveur sont des images autorisées', () => {
  const allowed = [...headers.matchAll(/"(https:\/\/[^"]+)"/g)].map((m) => m[1]);
  const resolve = read('../../src/resolve.rs');
  const fn = resolve.slice(resolve.indexOf('pub fn cover_host_allowed'));
  const hosts = fn.slice(0, fn.indexOf('\n}')).match(/Some\(([^)]+)\)\)/)[1].match(/"([^"]+)"/g).map((h) => h.slice(1, -1));
  assert.ok(hosts.length >= 5, hosts.join(' '));
  for (const h of hosts) assert.ok(allowed.includes(`https://${h}`), `img-src sans ${h}`);
  // Open Library redirige ses images vers archive.org.
  assert.ok(allowed.includes('https://archive.org') && allowed.includes('https://*.archive.org'));
});
