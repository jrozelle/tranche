// Copie locale (web/js/store.js), sur l'imitation en mémoire d'IndexedDB que l'application utilise sans stockage.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import * as store from '../../web/js/store.js';

const ids = (rows) => rows.map((r) => r.id).sort();

test('« Annuler » un ajout hors ligne ne touche à rien d’autre en attente', async () => {
  await store.applyServerRows({
    full: true, now: 1,
    edition: [{ id: 'connue', title: 'Avant' }],
    copy: [{ id: 'importe', edition_id: 'connue', edition_verified: 0 }],
  });
  await store.putPending('edition', { id: 'connue', title: 'Corrigé hors ligne' });
  for (const n of ['1', '2']) {
    await store.putPending('edition', { id: `local-${n}`, title: `ISBN ${n}` });
    await store.putPending('copy', { id: `ajout-${n}`, edition_id: `local-${n}` });
  }
  // Second exemplaire du livre 1 (pour quelqu'un d'autre) : il partage la fiche provisoire.
  await store.putPending('copy', { id: 'ajout-1b', edition_id: 'local-1' });

  await store.dropPendingCopies(['ajout-2']);
  let d = await store.loadAll();
  assert.deepEqual(ids(d.copy), ['ajout-1', 'ajout-1b', 'importe']);
  assert.deepEqual(ids(d.edition), ['connue', 'local-1']);
  assert.equal(d.edition.find((e) => e.id === 'connue').title, 'Corrigé hors ligne');

  await store.dropPendingCopies(['ajout-1b']);
  assert.deepEqual(ids((await store.loadAll()).edition), ['connue', 'local-1'], 'fiche encore utilisée');
  await store.dropPendingCopies(['ajout-1']);
  d = await store.loadAll();
  assert.deepEqual([ids(d.copy), ids(d.edition)], [['importe'], ['connue']]);
});

test('« Annuler » une confirmation remet l’exemplaire tel qu’il était', async () => {
  const avant = { id: 'importe', edition_id: 'connue', edition_verified: 0 };
  await store.applyServerRows({ full: true, now: 1, copy: [avant] });
  await store.putPending('copy', { ...avant, edition_id: 'scannee', edition_verified: 1 });
  await store.restoreRow('copy', avant);
  assert.deepEqual((await store.loadAll()).copy, [avant]);
});
