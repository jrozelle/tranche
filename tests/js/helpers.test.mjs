// Règles de l'interface sans DOM (web/js/helpers.js) : échappement, saisies, panier, état de chargement.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { basketView, catalogState, editionChanges, editionFacts, exclusive, forgetRefused, h, parseAmount, typedFields } from '../../web/js/helpers.js';

test('h échappe le HTML, attributs compris', () => {
  assert.equal(h(`<img src=x onerror="alert('x')">&`), '&lt;img src=x onerror=&quot;alert(&#39;x&#39;)&quot;&gt;&amp;');
  assert.equal(h(null), '');
  assert.equal(h(12), '12');
});

test('Autres éditions : format et dimensions venus des libraires sont échappés', () => {
  const line = editionFacts({ price_cents: 1050, pages: 48, format: '<img src=x onerror=alert(document.domain)>', dimensions: '<b>29 x 22 cm</b>', isbn13: '9782012101333' });
  assert.ok(!line.includes('<'), line);
  assert.ok(line.includes('&lt;img src=x onerror=alert(document.domain)&gt;'), line);
  assert.ok(line.includes('&lt;b&gt;29 x 22 cm&lt;/b&gt;'), line);
  assert.ok(line.includes('48 p.') && line.includes('EAN 9782012101333') && line.includes('10,50'), line);
  // Champs absents ou nuls : rien d'inventé.
  assert.equal(editionFacts({ pages: 2 }), '');
});

test('double clic : une seule action à la fois, puis de nouveau possible', async () => {
  let runs = 0;
  let release;
  const add = exclusive(async (n) => {
    runs++;
    await new Promise((r) => (release = r));
    return n;
  });
  const first = add(1);
  const second = add(2); // le second clic arrive pendant le premier ajout
  await Promise.resolve();
  release();
  assert.equal(await first, 1);
  assert.equal(await second, 1, 'le second appel rejoint le premier');
  assert.equal(runs, 1);
  const third = add(3); // plus tard : un vrai second ajout
  await Promise.resolve();
  release();
  assert.equal(await third, 3);
  assert.equal(runs, 2);
});

test('double clic : un échec libère l\'action', async () => {
  let runs = 0;
  const f = exclusive(async () => {
    runs++;
    throw new Error('hors service');
  });
  await assert.rejects(f(), /hors service/);
  await assert.rejects(f(), /hors service/);
  assert.equal(runs, 2);
});

test('premier chargement : pas de réponse tant que le catalogue n’est pas là', () => {
  const st = (o) => catalogState({ loaded: true, copies: 0, lastSync: null, attempted: false, online: true, needLogin: false, ...o });
  assert.equal(st({ loaded: false }), 'loading', 'copie locale pas encore lue');
  assert.equal(st({}), 'loading', 'appareil neuf, première synchro en cours');
  assert.equal(st({ attempted: true, online: false }), 'failed', 'première synchro impossible');
  assert.equal(st({ needLogin: true }), 'login');
  assert.equal(st({ lastSync: 1 }), 'ready', 'foyer sans livre : prêt (accueil)');
  assert.equal(st({ copies: 250 }), 'ready', 'catalogue déjà sur l’appareil');
  assert.equal(st({ copies: 250, needLogin: true, online: false }), 'ready', 'session expirée : la copie locale répond');
});

test('panier : un changement en route reste affiché, puis le serveur fait foi', () => {
  const pending = { a: true, b: false };
  let view = basketView(new Set(['b', 'c']), pending);
  assert.deepEqual([...view].sort(), ['a', 'c'], 'a coché, b décoché, pas encore confirmés');
  view = basketView(new Set(['a', 'c']), pending);
  assert.deepEqual([...view].sort(), ['a', 'c']);
  assert.deepEqual(pending, {}, 'confirmés par le serveur : plus en attente');
});

test('panier : refusé par le serveur (lecteur), le panier local reprend l’état du serveur', () => {
  // « Tout au panier » d'un lecteur : 3 tomes en attente, 3 opérations refusées.
  const pending = { t1: true, t2: true, t3: true, t4: false };
  const refused = ['t1', 't2', 't3'].map((key) => ({ kind: 'basket', key, on: true, op_id: key }));
  forgetRefused(pending, [...refused, { kind: 'add_copy', key: 't4' }]);
  assert.deepEqual(pending, { t4: false }, 'seuls les changements refusés sont oubliés');
  assert.deepEqual([...basketView(new Set(), pending)], []);
  // Changé de nouveau entre-temps : le nouveau choix reste.
  const p2 = { t1: false };
  forgetRefused(p2, [{ kind: 'basket', key: 't1', on: true }]);
  assert.deepEqual(p2, { t1: false });
});

test('panier : en lecture seule, un reste local (après rechargement) disparaît', () => {
  const pending = { t1: true, t2: true };
  const view = basketView(new Set(['t9']), pending, { readOnly: true });
  assert.deepEqual([...view], ['t9']);
  assert.deepEqual(pending, {});
});

test('Corriger la fiche : titre fait d’espaces, pages et prix impossibles refusés', () => {
  const ed = { title: 'Le Petit Prince', subtitle: null, publisher: 'Gallimard', published: 'February 26, 2003', book_type: 'roman', pages: 96, price_cents: 1450 };
  const form = { title: 'Le Petit Prince', subtitle: '', publisher: 'Gallimard', published: 'February 26, 2003', book_type: 'roman', pages: '96', price: '14,50' };
  assert.deepEqual(editionChanges(form, ed), { changed: {} }, 'rien de changé : la date d’origine n’est pas revérifiée');
  const err = (o) => editionChanges({ ...form, ...o }, ed);
  assert.equal(err({ title: '   ' }).field, 'title');
  assert.equal(err({ title: 'x'.repeat(301) }).field, 'title');
  assert.equal(err({ pages: '-12' }).field, 'pages');
  assert.equal(err({ pages: '0' }).field, 'pages');
  assert.equal(err({ pages: '12000' }).field, 'pages');
  assert.equal(err({ price: '1e6' }).field, 'price');
  assert.equal(err({ price: '1000000' }).field, 'price');
  assert.equal(err({ price: '-3' }).field, 'price');
  assert.equal(err({ published: 'deux mille' }).field, 'published');
  assert.deepEqual(err({ title: '  Le Petit Prince ', pages: '', price: '9,9', published: '1946', subtitle: ' Récit ' }), {
    changed: { subtitle: 'Récit', published: '1946', pages: null, price_cents: 990 },
  });
  assert.deepEqual(err({ price: '15 €', publisher: '' }), { changed: { publisher: null, price_cents: 1500 } });
  // Fiche provisoire : le titre est à saisir.
  assert.deepEqual(editionChanges({ ...form, title: 'Astérix' }, { ...ed, title: 'ISBN 978… (à compléter)' }, { provisional: true }).changed, { title: 'Astérix' });
});

test('parseAmount : un seul analyseur de montant, mêmes bornes que le serveur', () => {
  assert.deepEqual(parseAmount(''), { cents: null });
  assert.deepEqual(parseAmount('  '), { cents: null });
  assert.deepEqual(parseAmount('14,95'), { cents: 1495 });
  assert.deepEqual(parseAmount('14.9'), { cents: 1490 });
  assert.deepEqual(parseAmount('15 €'), { cents: 1500 });
  assert.deepEqual(parseAmount('1 499,00'), { cents: 149900 }, 'espace de milliers (et espace insécable)');
  assert.deepEqual(parseAmount('1 499,00'), { cents: 149900 });
  assert.deepEqual(parseAmount('5000'), { cents: 500000 });
  for (const bad of ['-5', '1e6', '5000,01', '1.499,00', 'abc', '12,345', '+3']) assert.ok(parseAmount(bad, 'Prix payé').error?.startsWith('Prix payé : un montant entre 0 et'), bad);
});

test('« Chercher les infos » : seuls les champs changés par la personne sont gardés, vidés compris', () => {
  const ouverture = { title: '', subtitle: '', pages: '48', published: '2004' };
  assert.deepEqual(typedFields(ouverture, { title: 'Tapé', subtitle: '', pages: '', published: '2004' }), { title: 'Tapé', pages: '' });
  assert.deepEqual(typedFields(ouverture, { ...ouverture }), {});
});
