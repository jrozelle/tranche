// Petites règles de l'interface, sans DOM ni réseau : échappement, saisies, panier, état de chargement.
// Elles vivent ici pour être testées (node --test tests/js) ; app.js les importe.

/** Échappe un texte pour l'insérer dans du HTML (contenu ou attribut entre guillemets). */
export const h = (s) =>
  String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

export function euros(cents) {
  return cents == null ? '' : (cents / 100).toLocaleString('fr-FR', { style: 'currency', currency: 'EUR' });
}

/**
 * Ligne technique d'une édition (« Autres éditions de ce tome ») : prix, pages, format, dimensions, EAN.
 * Format et dimensions viennent des fiches des libraires : tout est échappé.
 */
export function editionFacts(e) {
  return [e.price_cents != null && euros(e.price_cents), e.pages > 4 && `${e.pages} p.`, e.format, e.dimensions, e.isbn13 && `EAN ${e.isbn13}`]
    .filter(Boolean)
    .map(h)
    .join('\u00a0· ');
}

/**
 * Une action asynchrone à la fois : un second appel pendant le premier (double clic) le rejoint au lieu de
 * recommencer. Une fois l'action finie, même en échec, l'appel suivant repart normalement.
 */
export function exclusive(fn) {
  let running = null;
  return (...args) =>
    (running ??= (async () => {
      try {
        return await fn(...args);
      } finally {
        running = null;
      }
    })());
}

/**
 * État du catalogue sur cet appareil : `login` (rien ici et pas de session), `failed` (premier téléchargement
 * impossible), `loading` (premier téléchargement en cours), `ready`. Tant qu'il n'est pas prêt, aucune réponse
 * n'est juste : une recherche ou un scan ne doivent pas dire « aucun livre ».
 */
export function catalogState({ loaded, copies, lastSync, attempted, online, needLogin }) {
  if (!copies && needLogin) return 'login';
  if (loaded && !copies && !lastSync && attempted && !online) return 'failed';
  if (!loaded || (!copies && !lastSync)) return 'loading';
  return 'ready';
}

/**
 * Panier vu par cet appareil : celui du serveur, plus les changements pas encore confirmés (`pending`, clé → coché).
 * Un changement que le serveur reflète est retiré de `pending`. En lecture seule (lecteur), aucun changement n'est
 * gardé : le serveur les refuse tous.
 */
export function basketView(server, pending, { readOnly = false } = {}) {
  for (const [k, on] of Object.entries(pending)) if (readOnly || server.has(k) === on) delete pending[k];
  const view = new Set(server);
  for (const [k, on] of Object.entries(pending)) on ? view.add(k) : view.delete(k);
  return view;
}

/** Changements du panier refusés par le serveur : oubliés, sauf s'ils ont été changés de nouveau depuis. */
export function forgetRefused(pending, refusedOps) {
  for (const op of refusedOps) if (op.kind === 'basket' && pending[op.key] === op.on) delete pending[op.key];
  return pending;
}

/** Bornes d'une fiche corrigée à la main : les mêmes que le serveur (src/api.rs, checked_field, checked_cents). */
export const EDIT_LIMITS = { text: 300, pages: 5000, priceCents: 500_000 };

/**
 * Montant saisi en euros (« 14,95 », « 1 499,00 », « 15 € ») : { cents } (null pour un champ vide), ou { error }.
 * Le seul analyseur des formulaires (prix éditeur, prix d'achat, prix payé, cote) : ni signe, ni exposant, ni point
 * de milliers ambigu, et les bornes du serveur (0 à 5 000 €). `parseFloat` lisait « -5 » (-5 €), « 1e6 » (1 M€) et
 * « 1 499,00 » (1 €).
 */
export function parseAmount(raw, label = 'Montant') {
  const t = String(raw ?? '').replace(/[\s€]/g, '');
  if (t === '') return { cents: null };
  const m = t.match(/^(\d{1,7})(?:[.,](\d{1,2}))?$/);
  const cents = m ? Number(m[1]) * 100 + Number((m[2] ?? '0').padEnd(2, '0')) : NaN;
  if (cents >= 0 && cents <= EDIT_LIMITS.priceCents) return { cents };
  return { error: `${label} : un montant entre 0 et ${(EDIT_LIMITS.priceCents / 100).toLocaleString('fr-FR')} € (par exemple 14,95).` };
}

/** Champs que la personne a changés dans un formulaire : ceux dont la valeur n'est plus celle de l'ouverture. */
export const typedFields = (start, now) => Object.fromEntries(Object.entries(now).filter(([k, v]) => v !== start[k]));

/**
 * « Corriger la fiche » : les champs modifiés, nettoyés ({ changed }), ou la première erreur ({ error, field }).
 * Une valeur inchangée n'est pas revérifiée : une date venue d'une source peut avoir une autre forme.
 * `form` : valeurs du formulaire (title, subtitle, publisher, published, pages, price, book_type).
 */
export function editionChanges(form, ed, { provisional = false } = {}) {
  const changed = {};
  const fail = (field, error) => ({ error, field });
  const title = String(form.title ?? '').trim();
  if (!title) return fail('title', 'Le titre ne peut pas être vide.');
  const before = { title: provisional ? '' : ed.title, subtitle: ed.subtitle, publisher: ed.publisher, published: ed.published };
  for (const k of ['title', 'subtitle', 'publisher', 'published']) {
    const v = String(form[k] ?? '').trim();
    if (v === (before[k] ?? '')) continue;
    if (v.length > EDIT_LIMITS.text) return fail(k, `Texte trop long : ${EDIT_LIMITS.text} caractères au plus.`);
    if (k === 'published' && v && !/^\d{4}(-\d{2}(-\d{2})?)?$/.test(v)) return fail(k, 'Parution : une année (2004), ou une date (2004-03-15).');
    changed[k] = v || null;
  }
  if (form.book_type && form.book_type !== ed.book_type) changed.book_type = form.book_type;

  const pagesRaw = String(form.pages ?? '').trim();
  if (pagesRaw !== String(ed.pages ?? '')) {
    const pages = pagesRaw === '' ? null : /^\d+$/.test(pagesRaw) ? Number(pagesRaw) : NaN;
    if (pages !== null && !(pages >= 1 && pages <= EDIT_LIMITS.pages)) return fail('pages', `Pages : un nombre entier entre 1 et ${EDIT_LIMITS.pages.toLocaleString('fr-FR')}.`);
    if (pages !== (ed.pages ?? null)) changed.pages = pages;
  }

  const priceRaw = String(form.price ?? '').replace(/[\s €]/g, '');
  const shown = ed.price_cents != null ? (ed.price_cents / 100).toFixed(2).replace('.', ',') : '';
  if (priceRaw !== shown) {
    const p = parseAmount(priceRaw, 'Prix éditeur');
    if (p.error) return fail('price', p.error);
    if (p.cents !== (ed.price_cents ?? null)) changed.price_cents = p.cents;
  }
  return { changed };
}
