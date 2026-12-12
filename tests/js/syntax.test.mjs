// Chaque fichier de l'application doit s'analyser comme un module ES : `node --check fichier.js` le lit comme
// un script et laisse passer des erreurs qui empêchent le navigateur de charger l'application.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

const files = [...readdirSync('web/js').filter((f) => f.endsWith('.js')).map((f) => `web/js/${f}`), 'web/sw.js'];
for (const f of files) {
  test(`syntaxe de ${f}`, () => {
    const r = spawnSync(process.execPath, ['--input-type=module', '--check'], { input: readFileSync(f) });
    assert.equal(r.status, 0, r.stderr.toString());
  });
}
