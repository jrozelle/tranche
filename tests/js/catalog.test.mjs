// Tests du moteur de réponse et de l'état des séries : node --test web/js/
// Jeu figé extrait de la copie locale (Largo Winch, Astérix, Moréa, Thorgal, Descender, Ascender, Cupcake girls, XIII).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { Catalog, normalize } from '../../web/js/catalog.js';

const data = JSON.parse(readFileSync(new URL('./fixtures/catalog-fixture.json', import.meta.url)));
const cat = new Catalog(data, data.year);
const sid = (name) => [...cat.series.values()].find((s) => s.name === name).id;
const exactNum = (q) => {
  const a = cat.answer(q);
  return a.exact ? `${a.seriesHit.name} ${a.exact.entry.number}` : null;
};

test('série + numéro : la tuile exacte', () => {
  assert.equal(exactNum('largo winch 23'), 'Largo Winch 23');
  assert.equal(exactNum('asterix 38'), 'Astérix 38');
  assert.equal(exactNum('morea 3'), 'Moréa 3');
  assert.equal(exactNum('moréa tome 3'), 'Moréa 3');
  assert.equal(exactNum('Astérix T.14'), 'Astérix 14');
});

test('un numéro est un filtre strict', () => {
  const r = cat.search('asterix 3', 100);
  assert.ok(r.length > 0);
  assert.ok(r.every((d) => d.numbers.includes('3')), 'asterix 3 ne doit jamais donner le 38');
  assert.ok(!r.some((d) => d.numbers.includes('38')));
});

test("ISBN d'une autre édition : vous l'avez dans une autre édition", () => {
  const a = cat.answer('9782877648905');
  assert.equal(a.kind, 'isbn');
  assert.equal(a.verdict.kind, 'owned_other');
  assert.ok(a.mine.length >= 1, 'le livre possédé est aussi listé');
});

test('ISBN-10 accepté', () => {
  const a = cat.answer('2012101461');
  assert.equal(a.kind, 'isbn');
  assert.notEqual(a.verdict.kind, 'invalid');
});

test('auteur en nom complet', () => {
  const a = cat.answer('Christophe Arleston');
  assert.ok(a.mine.length > 0, 'des livres possédés');
});

test('faute de frappe dans le nom de série', () => {
  assert.equal(cat.searchSeries('asterxi')[0]?.name, 'Astérix');
  assert.ok(cat.answer('asterxi').mine.length > 0);
});

test('Thorgal : intégrale non rangée, pas de « manque le 9 »', () => {
  const st = cat.seriesState(sid('Thorgal'));
  assert.equal(st.integralesToPlace, 1);
  assert.match(st.label, /1 intégrale : tomes à préciser/);
});

test('Thorgal : le Cycle de Qâ rangé sur 10-13 couvre ces tomes', () => {
  const copy = data.copy.find((c) => cat.editions.get(c.edition_id)?.title === 'Le Cycle de Qâ');
  const th = sid('Thorgal');
  const d2 = structuredClone(data);
  const entries = d2.series_entry.filter((e) => e.series_id === th && ['10', '11', '12', '13'].includes(e.number));
  for (const e of entries) d2.series_entry_edition.push({ entry_id: e.id, edition_id: copy.edition_id, deleted_at: null });
  d2.series_entry_edition = d2.series_entry_edition.filter((l) => !(l.edition_id === copy.edition_id && d2.series_entry.find((e) => e.id === l.entry_id)?.number === 'Intégrale'));
  const c2 = new Catalog(d2, d2.year);
  const st = c2.seriesState(th);
  assert.equal(st.integralesToPlace, 0);
  assert.deepEqual([...st.inIntegrale].sort((a, b) => a - b), [10, 11, 12, 13]);
  assert.ok(!st.missingTiles.some((t) => ['10', '11', '12', '13'].includes(t.entry.number)));
});

test('Thorgal T29 : édition de référence courante, pas le tirage à 150 €', () => {
  const th = sid('Thorgal');
  const t29 = cat.grid(th).find((t) => t.entry.number === '29');
  const m = cat.medians(th);
  assert.ok(t29.edition.pages <= 1.3 * m.pages);
  assert.ok(t29.edition.price_cents < 5000);
});

test('Astérix : tomes inconnus du catalogue', () => {
  const st = cat.seriesState(sid('Astérix'));
  assert.deepEqual(st.unknown, [25, 31, 34, 35, 36]);
  assert.ok(!st.catalogueIncomplete);
});

test('Cupcake girls : tomes parus inconnus, jamais « à jour »', () => {
  const st = cat.seriesState(sid('Cupcake girls'));
  assert.ok(st.catalogueIncomplete);
  assert.equal(st.label, 'T.19 · tomes parus inconnus');
  assert.notEqual(st.tone, 'ok');
});

test('Descender : intégrales 1-3 et 4-6', () => {
  const tiles = cat.grid(sid('Descender'));
  assert.ok(tiles.filter((t) => t.regular).every((t) => t.inIntegrale));
  assert.match(cat.seriesState(sid('Descender')).label, /À jour · 6\/6/);
});

test('Ascender : un livre sans numéro, pas « manque le 1 »', () => {
  const st = cat.seriesState(sid('Ascender'));
  assert.ok(!/manque/.test(st.label), st.label);
  assert.match(st.label, /sans numéro/);
});

test('thorgal 10 : sans doute dans le Cycle de Qâ, jamais un « il vous manque » franc', () => {
  const a = cat.answer('thorgal 10');
  assert.equal(a.verdict.kind, 'missing');
  assert.ok(a.verdict.doubt?.probable, 'le T.10 est pré-coché par le titre de l’intégrale');
  assert.equal(a.verdict.doubt.ed.title, 'Le Cycle de Qâ');
  const st = cat.seriesState(sid('Thorgal'));
  assert.deepEqual([...st.suspects.keys()], ['10', '11', '12', '13']);
});

test('descender 4 : vous l’avez, dans l’intégrale 4-6', () => {
  const a = cat.answer('descender 4');
  assert.equal(a.kind, 'tome');
  assert.equal(a.seriesHit.name, 'Descender');
  assert.equal(a.verdict.kind, 'owned');
  assert.ok(a.verdict.viaIntegrale);
});

test('Astérix : le dénominateur est le plus grand numéro paru, les inconnus comptés à part', () => {
  const st = cat.seriesState(sid('Astérix'));
  assert.equal(st.published, 41);
  assert.deepEqual(st.unknownPub, [25, 31, 34, 35, 36]);
  assert.match(st.label, /\/41 · .*5 à identifier/);
});

test('integrale : aucune fiche fantôme « manque »', () => {
  const a = cat.answer('integrale');
  assert.ok(a.missing.every((d) => cat.kindOf(d.entry, null) !== 'integrale'), a.missing.map((d) => d.entry.title).join(' | '));
});

test('un titre exact répond aussi (carte verdict)', () => {
  const t = cat.grid(sid('Astérix')).find((x) => x.entry.number === '5');
  const a = cat.answer(t.entry.title);
  assert.ok(a.verdict, 'un verdict pour un titre exact');
  assert.equal(a.verdict.entry.id, t.entry.id);
});

test('éditeurs : une seule graphie, jamais une ville', async () => {
  const { publisherName } = await import('../../web/js/catalog.js');
  assert.equal(publisherName('Éd. du Lombard'), 'Le Lombard');
  assert.equal(publisherName('le Lombard'), 'Le Lombard');
  assert.equal(publisherName('les Éditions du Lombard'), 'Le Lombard');
  assert.equal(publisherName('les éd. Blake et Mortimer'), 'Éditions Blake et Mortimer');
  assert.equal(publisherName('Hachette livre'), 'Hachette');
  assert.equal(publisherName('Paris'), null);
});

test('auteurs : scénario avant dessin, rôle déduit de la série', () => {
  const t = cat.grid(sid('Astérix')).find((x) => x.state === 'possede' && x.regular);
  const c = cat.credits(t.copies[0].edition_id);
  assert.ok(c.length >= 2, JSON.stringify(c));
  assert.equal(c[0].role, 'scenario', JSON.stringify(c));
  assert.ok(c.some((x) => x.role === 'dessin'));
});

test('formes de libraire : « thorgal T12 », « T.12 », « n°12 »', () => {
  for (const q of ['thorgal T12', 'thorgal t12', 'Thorgal T.12', 'thorgal n°12']) {
    const a = cat.answer(q);
    assert.equal(a.kind, 'tome', q);
    assert.equal(a.number, 12, q);
    assert.equal(a.seriesHit.name, 'Thorgal', q);
  }
});

test('mots élidés tapés collés : « serpe dor »', () => {
  assert.ok(cat.search('serpe dor').some((d) => /serpe d.or/i.test(d.edition.title)));
});

// Petit catalogue construit : trois séries qui commencent par le même mot, des hors-séries.
const mini = (() => {
  const d = { edition: [], contributor: [], edition_contributor: [], series: [], series_entry: [], series_entry_edition: [], copy: [] };
  const add = (sname, number, title, owned) => {
    let s = d.series.find((x) => x.name === sname);
    if (!s) d.series.push((s = { id: `s-${d.series.length}`, name: sname, followed: 1 }));
    const id = `${s.id}-${number}`;
    d.edition.push({ id: `e-${id}`, title, book_type: 'bd' });
    d.series_entry.push({ id: `n-${id}`, series_id: s.id, number, title, sort_key: parseInt(number, 10) || 999, out_of_numbering: /^\d/.test(number) ? 0 : 1 });
    d.series_entry_edition.push({ entry_id: `n-${id}`, edition_id: `e-${id}` });
    if (owned) d.copy.push({ id: `c-${id}`, edition_id: `e-${id}`, owner: 'a', status: 'possede', edition_verified: 1 });
  };
  add('Lanfeust de Troy', '1', "L'ivoire du Magohamoth", true);
  add('Lanfeust de Troy', '2', 'Thanos l’incongru', true);
  add('Lanfeust des Étoiles', '1', 'Un, deux… Troy', true);
  add('Lanfeust Odyssey', '1', "L'énigme Or-Azur", false);
  add('Lanfeust Odyssey', '2', 'Le Banni', true);
  add('Lanfeust de Troy', 'HS', 'Le Bestiaire', true);
  return new Catalog(d, 2026);
})();

test('« lanfeust 1 » : plusieurs séries ont un T.1, on ne tranche pas', () => {
  const a = mini.answer('lanfeust 1');
  assert.equal(a.kind, 'tome-ambigu');
  assert.equal(a.verdict, null);
  assert.equal(a.choices.length, 3);
  assert.equal(a.choices[0].series.name, 'Lanfeust de Troy', 'la série la plus possédée d’abord');
});

test('« lanfeust de troy 1 » : nom exact, verdict plein', () => {
  const a = mini.answer('lanfeust de troy 1');
  assert.equal(a.kind, 'tome');
  assert.equal(a.verdict.kind, 'owned');
});

test('« hors serie » et « hs » trouvent les hors-séries', () => {
  for (const q of ['hors serie', 'lanfeust hs']) assert.ok(mini.search(q).some((d) => d.edition.title === 'Le Bestiaire'), q);
});

test('lettres sans décomposition (ø, ð, þ, ß, ł, đ) : translittérées, jamais supprimées', () => {
  assert.equal(normalize('Jo Nesbø'), 'jo nesbo');
  assert.equal(normalize('Arnaldur Indriðason'), 'arnaldur indridason');
  assert.equal(normalize('Yrsa Sigurðardóttir'), 'yrsa sigurdardottir');
  assert.equal(normalize('Straße'), 'strasse');
  assert.equal(normalize('STRAẞE'), 'strasse');
  assert.equal(normalize('Łódź'), 'lodz');
  assert.equal(normalize('Þór'), 'thor');
  assert.equal(normalize('ØYSTEIN'), 'oystein');
  assert.equal(normalize('Đorđe'), 'dorde');
  const d = structuredClone(data);
  d.edition.push({ id: 'nb1', isbn13: null, title: 'Le Léopard', publisher: 'Test', book_type: 'roman', deleted_at: null });
  d.contributor.push({ id: 'nesbo', name: 'Jo Nesbø', deleted_at: null });
  d.edition_contributor.push({ id: 'nb1-c', edition_id: 'nb1', contributor_id: 'nesbo', role: 'auteur', position: 0, deleted_at: null });
  d.copy.push({ id: 'nb-k', edition_id: 'nb1', owner: 'alice', status: 'possede', edition_verified: 1, created_at: 0, deleted_at: null });
  const c = new Catalog(d, d.year);
  for (const q of ['nesbo', 'nesbø', 'NESBØ', 'jo nesbo']) assert.ok(c.search(q).some((r) => r.edition.id === 'nb1'), q);
});

test('« lile » trouve « L’île… » : élision collée', () => {
  assert.ok(mini.search('ivoire').length, 'contrôle');
  assert.ok(mini.search('livoire').some((d) => d.edition.title === "L'ivoire du Magohamoth"));
});

test('ligatures en majuscule : Œ et Æ comme œ et æ', () => {
  assert.equal(normalize('Œuvre au noir'), 'oeuvre au noir');
  assert.equal(normalize('ŒDIPE'), 'oedipe');
  assert.equal(normalize('Cœur'), 'coeur');
  assert.equal(normalize('Ægypte'), 'aegypte');
  assert.equal(normalize('Astérix'), 'asterix');
  const d = structuredClone(data);
  d.edition.push({ id: 'oe1', isbn13: null, title: 'Œdipe roi', publisher: 'Test', book_type: 'roman', deleted_at: null });
  d.copy.push({ id: 'oe-k', edition_id: 'oe1', owner: 'alice', status: 'possede', edition_verified: 1, created_at: 0, deleted_at: null });
  const c = new Catalog(d, d.year);
  for (const q of ['oedipe', 'œdipe', 'Œdipe', 'OEDIPE']) assert.ok(c.search(q).some((r) => r.edition.id === 'oe1'), q);
});

test("envie d'un livre hors série : comblée par une autre édition arrivée depuis", () => {
  const base = Object.fromEntries(['edition', 'contributor', 'edition_contributor', 'series', 'series_entry', 'series_entry_edition', 'copy'].map((t) => [t, []]));
  const w = { id: 'w', user: 'alice', edition_id: 'a', created_at: 10 };
  const filled = (copy, extra = {}) => new Catalog({
    ...base,
    edition: [{ id: 'a', title: 'Guerre une', subtitle: "l'intégrale" }, { id: 'b', title: 'Guerre Une - Intégrale' }, { id: 'd', title: 'Guerre deux', subtitle: "l'intégrale" }],
    contributor: [{ id: 'p', name: 'Anne Auteur' }],
    edition_contributor: ['a', 'b', 'd'].map((e) => ({ id: e, edition_id: e, contributor_id: 'p', role: 'auteur', position: 0 })),
    copy: [{ id: 'k', owner: 'alice', ...copy }], wish: [w], ...extra,
  }, 2026).wishFilled(w);
  assert.equal(filled({ edition_id: 'b', created_at: 20 }), true);
  assert.equal(filled({ edition_id: 'b', created_at: 5 }), false, 'exemplaire plus ancien que l’envie');
  assert.equal(filled({ edition_id: 'd', created_at: 20 }), false, 'autre titre du même auteur');
  assert.equal(filled({ edition_id: 'b', created_at: 20 }, { edition_contributor: [] }), false, 'sans auteur commun');
});
