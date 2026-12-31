// Tranche. On arrive sur la bibliothèque ; le scanner est un onglet (au centre sur téléphone, dans la barre latérale ailleurs).
// Les modules sont importés avec la version du service worker : jamais de mélange entre deux versions.

import * as store from './store.js?v=82';
import * as sync from './sync.js?v=82';
import { Catalog, bookCode, isbn13, normalize, surname } from './catalog.js?v=82';
import { Scanner, feedback, unlockAudio } from './scanner.js?v=82';
import { EDIT_LIMITS, basketView, catalogState, editionChanges, editionFacts, euros, exclusive, forgetRefused, h, parseAmount, typedFields } from './helpers.js?v=82';

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const TYPES = {
  bd: 'BD', comics: 'Comics', manga: 'Manga', roman: 'Roman', livre_illustre: 'Livre illustré', jeunesse: 'Jeunesse',
  beau_livre: 'Beau livre', photo: 'Livre photo', guide: 'Guide', autre: 'Autre',
};
const STATUS = { possede: 'Possédé', doublon: 'Doublon', a_vendre: 'À vendre' };
const CONDITIONS = { neuf: 'Neuf', tres_bon: 'Très bon', bon: 'Bon', moyen: 'Moyen', abime: 'Abîmé' };

let cat = new Catalog({ edition: [], contributor: [], edition_contributor: [], series: [], series_entry: [], series_entry_edition: [], copy: [] });
let users = [];
/** Cadeaux réservés par d'autres sur les listes partagées : { recipient, edition_id, giver } (jamais les siens). */
let gifts = [];
let me = null;
let tab = 'library';
let mode = 'verifier';
let scanner;
let loaded = false; // premier chargement du catalogue terminé
let inventory = []; // rafale : { isbn, what: 'ajoute'|'confirme'|'deja'|'attente', copyId, title }
let burstOwner = null; // propriétaire des livres ajoutés en rafale (par défaut : la personne connectée)
// Association de codes-barres aux livres importés : file d'exemplaires à scanner, dans l'ordre que l'on veut.
let assoc = null; // { ids: [copyId], i, done: [{ copyId, isbn }], single }
// Préférences d'affichage propres à cet appareil (pas synchronisées).
const prefs = (() => {
  try {
    return JSON.parse(localStorage.getItem('tranche.prefs')) ?? {};
  } catch {
    return {};
  }
})();
function savePrefs() {
  try {
    localStorage.setItem('tranche.prefs', JSON.stringify(prefs));
  } catch {
    /* navigation privée : tant pis */
  }
}
const ui = {
  search: '', type: '', owner: prefs.owner ?? '', status: '', lu: '', sort: prefs.sort ?? 'serie', vue: prefs.vue ?? 'etageres',
  seriesFilter: 'toutes', task: null, check: null,
  // Une recherche par onglet : le filtre d'À acheter ne suit pas dans la Bibliothèque, et inversement.
  libSearch: '', buySearch: '',
};
const SCAN_ICON = '<svg class="ic" viewBox="0 0 24 24"><path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M8 8v8M11 8v8M14 8v8M17 8v8"/></svg>';
const reducedMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches;
const smooth = () => (reducedMotion() ? 'auto' : 'smooth');
const wide = () => matchMedia('(min-width: 1024px)').matches;
const narrow = () => matchMedia('(max-width: 699px)').matches;
const finePointer = () => matchMedia('(hover: hover) and (pointer: fine)').matches;

// --- Utilitaires d'affichage ---

function hue(s) {
  let x = 0;
  for (const c of s ?? '') x = (x * 31 + c.charCodeAt(0)) % 360;
  return x;
}

/**
 * Vignette sans couverture. Dans une grille, la légende porte déjà le titre : la vignette montre la série
 * et le numéro en grand, teinte variée d'un tome à l'autre. En grand format (page détail), tout y figure.
 */
function placeholder(title, by, num, key, cls = '') {
  const big = /\b(big|hero)\b/.test(cls);
  const l = num ? 22 + (parseInt(num, 10) % 5) * 3 : 24;
  const style = `--h:${hue(key)};--l:${l}%`;
  if (num && !big) {
    return `<div class="cover ph numbered ${cls}" style="${style}" aria-hidden="true">${by ? `<span class="ph-a">${h(by)}</span>` : ''}<span class="ph-big">${h(num)}</span></div>`;
  }
  return `<div class="cover ph ${cls}" style="${style}" aria-hidden="true"><span class="ph-t">${h(title)}</span>${by ? `<span class="ph-a">${h(by)}</span>` : ''}${num ? `<span class="ph-n">${h(num)}</span>` : ''}</div>`;
}

/** Proportions (largeur / hauteur) d'un livre : ses dimensions si connues, sinon selon son type. */
function ratioOf(ed) {
  const m = String(ed?.dimensions ?? '').match(/^([\d,.]+)\s*x\s*([\d,.]+)/);
  if (m) {
    const [hgt, wid] = [parseFloat(m[1].replace(',', '.')), parseFloat(m[2].replace(',', '.'))];
    if (hgt > 0 && wid > 0) return Math.min(1.2, Math.max(0.5, wid / hgt)).toFixed(3);
  }
  return { bd: '0.75', comics: '0.66', manga: '0.66', roman: '0.62', photo: '0.8', beau_livre: '0.8' }[ed?.book_type] ?? '0.68';
}

/** Vignette d'une édition sans image (aussi utilisée quand une image ne se charge pas). */
function edPlaceholder(ed, cls = '', label = null) {
  if (label) return placeholder(label, '', '', label, cls).replace('style="', `style="aspect-ratio:${ratioOf(ed)};`);
  const t = ed?.title ?? '?';
  const entry = ed ? cat.entriesOf(ed.id)[0] : null;
  const s = entry ? cat.series.get(entry.series_id) : null;
  const num = s ? numbersIn(ed.id, s.id) : '';
  const by = s && normalize(s.name) !== normalize(t) ? s.name : ed ? cat.authors(ed.id)[0]?.name ?? '' : '';
  return placeholder(t, s ? s.name : by, num, s ? cat.universeOf(s) : t, cls).replace('style="', `style="aspect-ratio:${ratioOf(ed)};`);
}

/**
 * Proportions des images déjà chargées (largeur / hauteur), par fichier : au rendu suivant, la place réservée est
 * exactement la bonne. Avant le premier chargement, celles du livre (ratioOf).
 */
const coverRatios = new Map();

/**
 * Couverture locale (à ses proportions réelles), ou à défaut une vignette au format du livre. Sa place est réservée
 * avant le chargement de l'image (--r, classe retirée au chargement) : rien ne bouge quand elle arrive (CLS).
 */
function cover(ed, cls = '', label = null) {
  const src = cat.coverOf(ed);
  if (src) {
    // Miniature pour les cartes et les listes ; la couverture entière seulement là où elle s'affiche en grand.
    const dir = /\b(hero|big)\b/.test(cls) ? 'covers' : 'vignettes';
    const r = coverRatios.get(src.cover_path) ?? ratioOf(src);
    return `<img class="cover ${cls} sized" loading="lazy" decoding="async" alt="" style="--r:${r}" data-ed="${h(ed?.id ?? '')}" data-cls="${h(cls)}" data-label="${h(label ?? '')}" src="/${dir}/${encodeURIComponent(src.cover_path)}">`;
  }
  return edPlaceholder(ed, cls, label);
}

/** Couverture d'en-tête d'une série : le premier livre possédé qui a une vraie image, sinon le premier tome illustré. */
function firstCover(tiles) {
  for (const t of tiles) {
    if (t.state !== 'possede') continue;
    const ed = cat.editions.get(t.copies[0].edition_id);
    if (cat.coverOf(ed)) return ed;
  }
  return tiles.find((t) => cat.coverOf(t.edition))?.edition ?? null;
}

/** Carte de grille : couverture, pastilles, titre, ligne grise. */
/** Texte d'un fragment HTML de l'application (balises retirées, entités rendues). */
const plainText = (html) => html.replace(/<[^>]*>/g, '').replace(/&nbsp;/g, ' ').replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');

/**
 * Ce que disent les pastilles d'une carte, en mots : « La suite », « chez Bruno », « Lu », « 2 exemplaires »… Elles
 * sont masquées aux lecteurs d'écran (une lettre « B », une coche « ✓ » ne disent rien), leur sens passe dans le nom.
 */
function pillWords(pills) {
  const words = [];
  for (const [, cls, title, inner] of pills.matchAll(/<span class="(?:pill|state)\b([^"]*)"(?: title="([^"]*)")?>(.*?)<\/span>/g)) {
    const text = plainText(inner).trim();
    if (/\bown\b/.test(cls)) {
      const who = inner.match(/title="([^"]*)"/)?.[1];
      if (who) words.push(`chez ${plainText(who).replace(/ \(vous\)$/, '')}`);
    } else if (/\bnum\b/.test(cls)) words.push(`tome ${text}`);
    else if (/^×\d+$/.test(text)) words.push(`${text.slice(1)} exemplaires`);
    else if (text === 'EO') words.push('édition originale');
    else if (text === 'HS') words.push('hors-série');
    else if (title || text) words.push(plainText(title || text));
  }
  return words;
}

function card({ attrs, cov, pills = '', title, sub = '', cls = '' }) {
  // Nom accessible tiré du texte visible (WCAG 2.5.3) : titre, sous-titre, puis l'état que disent les pastilles, en
  // mots (« La suite », « chez Bruno », « Lu »), lu seulement par les lecteurs d'écran. Les pastilles elles-mêmes sont
  // masquées : leur texte collé donnait « 8ManqueThe blade… », et l'ancien aria-label taisait l'état.
  const said = pillWords(pills);
  const subHtml = sub.replace(/<\/span><span/g, '</span> <span'); // deux lignes : deux mots, pas un
  return `<button class="card ${cls}" ${attrs}><span class="cv"><span class="cvi">${cov}${pills ? `<span class="pills" aria-hidden="true">${pills}</span>` : ''}</span></span><span class="t">${h(title)}</span> ${sub ? `<span class="a">${subHtml}</span>` : ''}${said.length ? `<span class="sr-only">${h(said.join(', '))}</span>` : ''}</button>`;
}

function ownerName(o) {
  if (o === 'commun') return 'Commun';
  const d = users.find((u) => u.name === o)?.display ?? o ?? '';
  return d && d === d.toLowerCase() ? d.charAt(0).toUpperCase() + d.slice(1) : d;
}

/** Rôle de la personne connectée (admin, member, lecteur) ; un lecteur consulte sans modifier le catalogue. */
const myRole = () => sync.state.role ?? users.find((u) => u.name === me)?.role ?? 'member';
const isAdmin = () => myRole() === 'admin';
const canEdit = () => myRole() !== 'lecteur';
/** Le catalogue de cet appareil : ready, ou loading / failed / login pendant le premier téléchargement. */
const catState = () => catalogState({
  loaded, copies: cat.copies.length, lastSync: sync.state.lastSync, attempted: sync.state.attempted, online: sync.state.online, needLogin: sync.state.needLogin,
});

/** « Chez vous » pour ses propres livres, « Chez Alice » pour ceux des autres. */
const chez = (o) => (o === me ? 'Chez vous' : `Chez ${ownerName(o)}`);

/** Le foyer a-t-il des livres à plusieurs noms ? Sinon « Mes livres / Tout le foyer » n'a pas de sens. */
const sharedHousehold = () => new Set(cat.copies.map((c) => c.owner)).size > 1;

/** Initiales des pastilles : une lettre, deux quand deux membres partagent l'initiale (Adèle « Ad », Alix « Al »). */
function badgeLetters(o) {
  const name = ownerName(o);
  const first = name.charAt(0).toUpperCase();
  const clash = users.some((u) => u.name !== o && u.name !== 'commun' && ownerName(u.name).charAt(0).toUpperCase() === first);
  return clash ? first + (name.charAt(1) || '').toLowerCase() : first;
}

function ownerBadge(o) {
  const letter = o === 'commun' ? '◆' : badgeLetters(o);
  // Couleur attribuée à l'arrivée dans le foyer (7 teintes distinctes, daltonisme compris), stable ensuite.
  const u = users.find((x) => x.name === o);
  const rank = o === 'commun' ? 'c' : (u?.color ?? Math.max(0, users.indexOf(u))) % 7;
  const mine = o === me;
  return `<span class="owner o-${rank}${letter.length > 1 ? ' two' : ''}${mine ? ' me' : ''}" title="${h(ownerName(o))}${mine ? ' (vous)' : ''}">${h(letter)}</span>`;
}

function authorsLine(edId) {
  // Les auteurs, pas les traducteurs (« Freida McFadden », pas « Freida McFadden, Karine Forestier »).
  return cat.credits(edId).filter((a) => a.role !== 'traduction').map((a) => a.name).join(', ');
}

const ROLE_LABEL = { scenario: 'Scénario', dessin: 'Dessin', couleurs: 'Couleurs', traduction: 'Traduction', contributeur: 'Avec' };
/**
 * Auteurs regroupés par rôle (Scénario, Dessin, Couleurs, autres, Avec), d'après cat.credits() : rôles déduits
 * de la série quand la fiche n'en a pas, noms complets repris des éditions sœurs.
 */
function authorsByRole(edId, list = cat.credits(edId)) {
  const groups = new Map();
  for (const a of list) {
    const k = ROLE_LABEL[a.role] ?? (a.role === 'auteur' ? '' : 'Autres');
    (groups.get(k) ?? groups.set(k, []).get(k)).push(a.name);
  }
  const parts = [];
  if (groups.get('')?.length) parts.push(h(groups.get('').join(', ')));
  for (const k of ['Scénario', 'Dessin', 'Couleurs', 'Autres', 'Traduction', 'Avec']) if (groups.get(k)?.length) parts.push(`<span class="role">${k}</span> ${h(groups.get(k).join(', '))}`);
  return parts.join(' · ');
}

/** « d’Astérix », « de Thorgal ». */
function de(name) {
  const n = String(name ?? '');
  // Un article suivi d'une espace (« Le Lombard ») ou l’élision (« L’Incal ») ; pas « Lanfeust ».
  const art = n.match(/^(les|le|la)\s+(.*)$/i) ?? n.match(/^(l[’'])\s*(.*)$/i);
  if (art) {
    const a = art[1].toLowerCase();
    return a === 'les' ? `des ${art[2]}` : a === 'le' ? `du ${art[2]}` : a === 'la' ? `de la ${art[2]}` : `de l’${art[2]}`;
  }
  return /^[aeiouyàâäéèêëîïôöûüœh]/i.test(n) ? `d’${n}` : `de ${n}`;
}

const yearOf = (ed) => parseInt(ed?.published ?? '', 10) || 0;
/** Prix récent : connu et de moins de 5 ans. Un prix plus ancien reste affiché et compté, avec son année. */
const isOldPrice = (ed) => !(ed?.current_price_cents > 0) && ed?.price_cents != null && !!yearOf(ed) && cat.year - yearOf(ed) > 5;

/** Prix d'une édition : le prix neuf relevé chez les libraires, sinon « 16,50 € », ou « 9,20 € en 2004 » en gris. */
/** D'où vient le prix éditeur d'une édition (« bnf », « google », « edition_actuelle »…). */
function priceSource(ed) {
  try {
    return JSON.parse(ed?.sources ?? '{}').price_cents ?? null;
  } catch {
    return null;
  }
}

function priceHtml(ed) {
  if (ed?.current_price_cents > 0) return `<span title="Prix neuf actuel chez les libraires">${euros(ed.current_price_cents)}</span>`;
  if (ed?.price_cents == null) return '';
  // Livre épuisé : prix neuf de l'édition qu'on achèterait aujourd'hui pour le remplacer.
  if (priceSource(ed) === 'edition_actuelle') return `<span class="old-price" title="Édition épuisée : prix neuf de l’édition actuelle du même livre">≈ ${euros(ed.price_cents)} (édition actuelle)</span>`;
  return isOldPrice(ed) ? `<span class="old-price" title="Prix de ${yearOf(ed)}, sans doute plus élevé aujourd’hui">${euros(ed.price_cents)} en ${yearOf(ed)}</span>` : euros(ed.price_cents);
}

/** « Le Lombard · 2016 · 12,95 € · EAN 978… » ; un prix ancien porte son année (« 9,20 € en 2004 »). */
function priceLine(ed, { ean = true, publisher = true } = {}) {
  if (!ed) return '';
  const y = yearOf(ed);
  const pub = publisher ? cat.publisherOf(ed) : null;
  return [
    pub && h(pub), !isOldPrice(ed) && y ? y : '', priceHtml(ed),
    ean && ed.isbn13 ? `EAN ${h(ed.isbn13)}` : '',
  ].filter(Boolean).join(' · ');
}

/** Tome dont on ne connaît qu'une vieille édition : le libraire ne la trouvera pas. */
function onlyOldEdition(ed) {
  const entry = ed ? cat.entriesOf(ed.id)[0] : null;
  if (!entry || cat.entriesOf(ed.id).length > 1) return false;
  const eds = (cat.linksByEntry.get(entry.id) ?? []).map((id) => cat.editions.get(id)).filter((e) => !cat.isSpecial(e));
  return eds.length <= 1 && yearOf(ed) && cat.year - yearOf(ed) > 25;
}
const oldEditionNote = (ed) => `Seule édition connue : ${yearOf(ed)}, sans doute épuisée · demandez la réédition actuelle`;

/** Lien « Voir chez un libraire » : par l'EAN, ou par série + titre quand l'édition connue est épuisée. */
function bookshopUrl(ed, entry, s) {
  const q = ed?.isbn13 && !onlyOldEdition(ed) ? ed.isbn13 : [s?.name, entryTitle(entry, s) || ed?.title].filter(Boolean).join(' ');
  return `https://www.leslibraires.fr/recherche/?q=${encodeURIComponent(q)}`;
}

function seriesLabel(entry, ed = null) {
  if (!entry) return '';
  const s = cat.series.get(entry.series_id);
  if (!s) return '';
  // Une édition qui contient plusieurs tomes est une intégrale, pas le premier d'entre eux.
  const span = ed ? numbersIn(ed.id, s.id) : '';
  if (/[-,]/.test(span)) return `${s.name} · Intégrale ${span}`;
  if (entry.out_of_numbering || !/^\d/.test(entry.number ?? '')) {
    const kind = cat.kindOf(entry, ed);
    return `${s.name} · ${kind === 'integrale' ? 'intégrale' : kind === 'hs' ? 'hors-série' : 'sans numéro'}`;
  }
  return `${s.name} · T.${entry.number}`;
}

/**
 * Titre d'un tome sans redite : « (tome 7) » retiré. Quand il ne dit rien (« Descender, tome 1 », le nom de la
 * série) ou qu'il est partagé par plusieurs tomes (« Le Secret de l'Espadon » ×3), le titre propre de ses éditions
 * le complète (« Étoiles de métal », « Le Secret de l'Espadon 1 · La Poursuite fantastique »).
 */
const titleMemo = new WeakMap();
function entryTitle(entry, series = cat.series.get(entry?.series_id)) {
  if (!entry) return '';
  const memo = titleMemo.get(cat) ?? titleMemo.set(cat, new Map()).get(cat);
  if (memo.has(entry.id)) return memo.get(entry.id);
  const clean = (x) => String(x ?? '').replace(/\s*\(tome \d+\)$/i, '').trim();
  let t = clean(entry.title);
  const sn = normalize(series?.name);
  const blank = !t || (series && (normalize(t) === sn || new RegExp(`^${sn} (tome )?\\d+$`).test(normalize(t))));
  const shared = !blank && series && (cat.entriesBySeries.get(series.id) ?? []).filter((e) => e.id !== entry.id && normalize(clean(e.title)) === normalize(t)).length > 0;
  if (blank || shared) {
    // Le titre propre du tome : celui de ses éditions (ou leur sous-titre) qui diffère du titre commun.
    const base = normalize(t);
    const cands = new Map();
    for (const id of cat.linksByEntry.get(entry.id) ?? []) {
      const e = cat.editions.get(id);
      if (!e || cat.isSpecial(e) || cat.entriesOf(id).length > 1) continue;
      for (const x of [e.title, e.subtitle]) {
        const n = normalize(clean(x));
        if (!n || n === base || n === sn || new RegExp(`^${sn} (tome )?\\d+$`).test(n) || /journal|collection/.test(n)) continue;
        const prev = cands.get(n);
        const caps = (y) => (String(y).match(/[A-ZÀ-Ý]/g) ?? []).length;
        if (!prev || caps(x) > caps(prev.text)) cands.set(n, { text: clean(x), n: (prev?.n ?? 0) + 1 });
        else prev.n++;
      }
    }
    const best = [...cands.values()].sort((a, b) => b.n - a.n)[0]?.text;
    if (best) t = blank ? best : `${t} ${entry.number ?? ''} · ${best}`.replace(/\s+·/, ' ·');
    else if (blank) t = '';
  }
  memo.set(entry.id, t);
  return t;
}

/** Titre provisoire d'une fiche importée sans titre (« ISBN 978… (à compléter) »). */
const PROVISIONAL = /^(ISBN|Code-barre) \d{13} \(à compléter\)$/;

/**
 * Titre affichable d'un livre : une intégrale importée « Série, tome 1 » devient « Série · Intégrale 1 » ;
 * une fiche au titre provisoire rangée dans une série, « Série · Intégrale 9 à 13 » (sinon « ISBN 978… »).
 */
function displayTitle(ed) {
  const en = ed ? cat.entriesOf(ed.id).find((e) => !e.out_of_numbering) ?? cat.entriesOf(ed.id)[0] : null;
  const s = en ? cat.series.get(en.series_id) : null;
  if (ed && PROVISIONAL.test(ed.title ?? '')) {
    const ns = s ? numbersIn(ed.id, s.id) : '';
    if (s && (/[-,]/.test(ns) || cat.kindOf(en, ed) === 'integrale')) return `${s.name} · Intégrale${ns ? ` ${ns.replace('-', ' à ')}` : ''}`;
    if (s && ns) return `${s.name} · T.${ns}`;
    return ed.title.replace(/\s*\(à compléter\)$/, '');
  }
  const n = normalize(ed?.title);
  // Titre générique (« Intégrale », « Intégrale 2 ») : le nom de la série et les tomes contenus.
  if (s && /^integrale( (tome |vol |volume )?\d+)?$/.test(n)) {
    const ns = numbersIn(ed.id, s.id);
    const k = n.match(/(\d+)$/)?.[1];
    return `${s.name} · Intégrale${ns && /[-,]/.test(ns) ? ` ${ns.replace('-', ' à ')}` : k ? ` ${k}` : ''}`;
  }
  if (!s || cat.kindOf(en, ed) !== 'integrale') return ed?.title ?? '';
  if (!new RegExp(`^${normalize(s.name)}( tome)? \\d+$`).test(n) && n !== normalize(s.name)) return ed.title;
  const k = n.match(/(\d+)$/)?.[1];
  return `${s.name} · Intégrale${k ? ` ${k}` : ''}`;
}

/** Titre d'une carte en étagère : sans le nom de la série en tête (« Astérix le Gaulois » → « Le Gaulois »). */
function shelfTitle(title, series) {
  const words = String(title ?? '').split(/\s+/);
  const sn = normalize(series?.name);
  for (let k = 1; k < words.length; k++) {
    if (normalize(words.slice(0, k).join(' ')) !== sn) continue;
    const rest = words.slice(k).join(' ').replace(/^[\s,:·–-]+/, '');
    return rest ? rest.charAt(0).toUpperCase() + rest.slice(1) : title;
  }
  return title;
}

/** Sous-titre utile : sans les mentions de catalogage de la BnF (« une histoire du journal Tintin »). */
const usefulSubtitle = (st, title = '') => (st && normalize(st) !== normalize(title) && !/histoire (parue )?(dans|du) (le )?journal|collection/i.test(normalize(st)) ? st : '');

/** Tomes d'une série que contient une édition : « 3 », ou « 1-3 » pour une intégrale. */
function numbersIn(edId, seriesId) {
  const nums = cat.numbersOf(edId, seriesId);
  if (!nums.length) return '';
  return nums.length > 1 && nums[nums.length - 1] - nums[0] === nums.length - 1 ? `${nums[0]}-${nums[nums.length - 1]}` : nums.join(', ');
}

/** Marques d'un exemplaire, rangées en tête des notes faute de colonne : « [EO] [dédicacé] [TT 12/500] [ex-libris] … ». */
function copyTags(notes) {
  const m = String(notes ?? '').match(/^((?:\s*\[(?:EO|dédicacé|TT[^\]]*|ex-libris)\])*)\s*([\s\S]*)$/);
  const head = m?.[1] ?? '';
  const tt = head.match(/\[TT\s*([^\]]*)\]/);
  return { eo: /\[EO\]/.test(head), signed: /\[dédicacé\]/.test(head), tt: !!tt, ttNum: tt?.[1]?.trim() ?? '', exlibris: /\[ex-libris\]/.test(head), text: (m?.[2] ?? '').trim() };
}

function copyNotes({ eo, signed, tt, ttNum, exlibris }, text) {
  return [eo && '[EO]', signed && '[dédicacé]', tt && `[TT${ttNum ? ` ${ttNum.replace(/[\[\]]/g, '')}` : ''}]`, exlibris && '[ex-libris]', text?.trim()].filter(Boolean).join(' ') || null;
}

/** « EO · dédicacé · tirage de tête 12/500 · très bon · payé 5 € en 03/2024 » */
function copyMarks(c) {
  const t = copyTags(c.notes);
  const d = c.purchase_date ? String(c.purchase_date).slice(0, 7).split('-').reverse().join('/') : '';
  return [
    t.eo && 'EO', t.signed && 'dédicacé', t.tt && `tirage de tête${t.ttNum ? ` ${t.ttNum}` : ''}`, t.exlibris && 'ex-libris',
    c.condition && (CONDITIONS[c.condition] ?? c.condition).toLowerCase(),
    c.purchase_price_cents != null ? `payé ${euros(c.purchase_price_cents)}${d ? ` en ${d}` : ''}` : d && `acheté en ${d}`,
    c.estimated_value_cents != null && `cote ${euros(c.estimated_value_cents)}`, t.text,
  ].filter(Boolean).map(h).join(' · ');
}

/**
 * Messages éphémères, un seul emplacement (role="status"), avec des priorités :
 * - un message qui propose une action (« Annuler », « Se reconnecter ») n'est jamais remplacé par un message sans
 *   action : celui-ci attend qu'il se ferme (s'il n'a pas attendu plus de 10 s) ;
 * - une invitation (`low` : installer l'appli, être prévenu) attend un emplacement libre, et revient si un autre
 *   message prend sa place ;
 * - le délai s'arrête tant que le pointeur ou le focus est sur le message (WCAG 2.2.1), et reprend ensuite.
 * La nouvelle version de l'application a son propre bandeau, qui ne disparaît pas (showUpdateBar).
 */
const toasts = { now: null, waiting: [], invites: [], left: 0, since: 0, timer: null, paused: false, hover: false };
function toast(html, action, ms = 5000, { low = false } = {}) {
  const t = { html, action, ms, low, at: Date.now() };
  const cur = toasts.now;
  if (cur && (low || (cur.action && !cur.low && !action))) {
    (low ? toasts.invites : toasts.waiting).push(t);
    return;
  }
  if (cur?.low) toasts.invites.unshift(cur); // l'invitation remplacée reviendra
  showToast(t);
}
function showToast(t) {
  const el = $('#toast');
  toasts.now = t;
  el.innerHTML = `<span>${t.html}</span>${t.action ? `<button class="link">${h(t.action.label)}</button>` : ''}`;
  el.hidden = false;
  if (t.action) $('button', el).onclick = () => { hideToast(); t.action.run(); };
  toasts.paused = toasts.hover || el.contains(document.activeElement);
  armToast(t.ms);
}
function armToast(ms) {
  clearTimeout(toasts.timer);
  toasts.left = ms;
  toasts.since = Date.now();
  if (!toasts.paused) toasts.timer = setTimeout(hideToast, ms);
}
function hideToast() {
  clearTimeout(toasts.timer);
  $('#toast').hidden = true;
  toasts.now = null;
  toasts.paused = false;
  // Le suivant : un message en attente (encore d'actualité), sinon une invitation.
  while (toasts.waiting.length && Date.now() - toasts.waiting[0].at > 10000) toasts.waiting.shift();
  const next = toasts.waiting.shift() ?? toasts.invites.shift();
  if (next) setTimeout(() => !toasts.now && showToast(next), 400);
}
function pauseToast() {
  if (!toasts.now || toasts.paused) return;
  toasts.paused = true;
  clearTimeout(toasts.timer);
  toasts.left -= Date.now() - toasts.since;
}
function resumeToast() {
  if (!toasts.now || !toasts.paused || toasts.hover || $('#toast').contains(document.activeElement)) return;
  toasts.paused = false;
  armToast(Math.max(toasts.left, 2000)); // le temps de relire après avoir quitté le message
}

/** Nouvelle version prête : un bandeau qui reste jusqu'à « Recharger » ou « Plus tard » (jamais effacé par un message). */
function showUpdateBar() {
  const bar = $('#update-bar');
  if (!bar.hidden) return;
  bar.hidden = false;
  $('[data-a="reload"]', bar).onclick = async () => {
    const reg = await navigator.serviceWorker.getRegistration();
    reg?.waiting?.postMessage({ type: 'skipWaiting' });
    setTimeout(() => location.reload(), 300);
  };
  $('[data-a="later"]', bar).onclick = () => (bar.hidden = true);
}

/**
 * « Continuer » : ce qu'on lit (en cours), puis dans chaque série commencée le tome suivant le dernier lu, s'il est
 * dans la bibliothèque et pas encore lu ; enfin ce qu'on a mis « à lire ». Pour soi seulement.
 */
function continueForMe() {
  if (!me) return [];
  const out = [];
  const seen = new Set();
  const add = (ed, why) => {
    if (ed && !seen.has(ed.id) && !cat.readOf(ed.id, me)) {
      seen.add(ed.id);
      out.push({ ed, why });
    }
  };
  for (const [id, m] of cat.readings) if (m.get(me)?.state === 'en_cours') add(cat.editions.get(id), 'En cours');
  for (const s of cat.ownedSeries()) {
    const tiles = cat.grid(s.id).filter((t) => t.regular);
    let last = -1;
    tiles.forEach((t, i) => { if ((cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.readOf(id, me))) last = i; });
    if (last < 0) continue;
    const next = tiles.slice(last + 1).find((t) => (cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.copiesOf(id).length));
    if (!next || next !== tiles[last + 1]) continue; // un trou juste après : rien à continuer chez soi
    add((cat.linksByEntry.get(next.entry.id) ?? []).map((id) => cat.editions.get(id)).find((e) => e && cat.copiesOf(e.id).length), 'La suite');
  }
  for (const [id, m] of cat.readings) if (m.get(me)?.state === 'a_lire') add(cat.editions.get(id), 'À lire');
  return out.slice(0, 16);
}

/** Recharge le catalogue local et ré-affiche, sans faire sauter le défilement (synchro en arrière-plan). */
let renderPending = false;
let startupDone = false;
async function reload() {
  const data = await store.loadAll();
  cat = new Catalog(data);
  rebuildBasket(data.basket ?? []);
  users = (await store.getMeta('users')) ?? [];
  gifts = (await store.getMeta('gifts')) ?? [];
  // Lecteur : consulter seulement ; le panier commun n'est pas à lui (cases masquées, le serveur refuse aussi).
  document.body.classList.toggle('role-lecteur', myRole() === 'lecteur');
  if (!canEdit() && mode !== 'verifier' && mode !== 'associer') setMode('verifier');
  // Une fois par appareil (aussi pour qui avait déjà réglé le filtre avant les profils) : un membre qui a une
  // petite part des livres du foyer voit les siens ; « Tout le foyer » reste à un toucher.
  if (!prefs.profileSet && me && cat.copies.length) {
    const mine = cat.copies.filter((c) => c.owner === me).length;
    if (!prefs.owner) prefs.owner = mine && mine * 2 < cat.copies.length ? me : '';
    prefs.profileSet = 1;
    savePrefs();
    if (!ui.owner) ui.owner = prefs.owner;
  }
  loaded = true;
  if (!startupDone && cat.copies.length) {
    startupDone = true;
    setTimeout(startupNudges, 4000);
  }
  if (!$('#sheet').hidden) {
    // Recherche tapée pendant le premier téléchargement : elle répond dès que le catalogue est là.
    if ($('#manual-results [data-wait]')) $('#manual-form input')?.oninput?.();
    renderPending = true; // re-rendu à la fermeture de la feuille
    return;
  }
  const view = $('.view:not([hidden])');
  const top = view?.scrollTop ?? 0;
  const strips = new Map($$('.strip[data-strip]').map((s) => [s.dataset.strip, s.scrollLeft]));
  render();
  // File de confirmation ouverte par son adresse avant l'arrivée du catalogue (rechargement) : on la reprend.
  if (route.kind === 'scan' && route.query.file && !assoc) {
    assoc = assocFromRoute(route.query);
    if (assoc) renderAssocBar();
  }
  // Inventaire : une fiche arrivée par la synchro met à jour le titre et le compte de la barre.
  if (tab === 'scan' && mode === 'inventaire' && !assoc) updateInventoryBar();
  if (view) view.scrollTop = top;
  for (const s of $$('.strip[data-strip]')) if (strips.has(s.dataset.strip)) s.scrollLeft = strips.get(s.dataset.strip);
  updateStripNav();
}

function render() {
  topCrumbs = [];
  if (tab === 'library') renderLibrary();
  if (tab === 'series') renderSeriesList();
  if (tab === 'buy') renderBuy();
  if (tab === 'collection') renderCollection();
  renderTop(); // après la page : elle fournit le fil d'Ariane
  updateBasketBadge();
}


// --- Scanner ---

async function startScanner() {
  const err = $('#camera-error');
  // Premier lancement sans session : rien à comparer, il faut d'abord se connecter pour recevoir le catalogue.
  if (!cat.copies.length && sync.state.needLogin) {
    err.hidden = false;
    err.innerHTML = `Connectez-vous pour télécharger le catalogue.<br><button class="btn" id="go-login">Se connecter</button>`;
    $('#go-login').onclick = sync.login;
    return;
  }
  try {
    scanner ??= new Scanner($('#camera'), onCode);
    await scanner.start();
    // Retour au scanner : la lecture reprend, sauf sous un verdict ou une fiche encore ouverts. Sans cela, une pause
    // laissée par un verdict refermé autrement (lien, geste retour, autre onglet) gardait la caméra muette.
    scanner.pause(!$('#verdict').hidden || !$('#sheet').hidden);
    err.hidden = true;
    $('#torch').hidden = !scanner.canTorch();
  } catch (e) {
    err.hidden = false;
    const why = { NotFoundError: 'aucune caméra sur cet appareil', OverconstrainedError: 'aucune caméra sur cet appareil', NotAllowedError: 'accès à la caméra refusé', NotReadableError: 'la caméra est utilisée par une autre application', SecurityError: 'accès à la caméra refusé' }[e.name] ?? e.message;
    const ios = /iPhone|iPad/.test(navigator.userAgent);
    err.innerHTML = `Caméra indisponible : ${h(why)}.<br><small>${ios ? 'Sur iPhone, autorisez la caméra pour ce site dans Réglages › Safari.' : 'Vous pouvez taper le titre ou l’ISBN à la place.'}</small>`;
  }
}

function setMode(m) {
  // Lecteur : consulter seulement. Ajouter et Inventaire enregistreraient des livres que le serveur refuse.
  if (!canEdit()) m = 'verifier';
  mode = m;
  for (const b of $$('.segmented button')) {
    b.classList.toggle('on', b.dataset.mode === m);
    b.setAttribute('aria-pressed', String(b.dataset.mode === m));
  }
  $('#inventory-bar').hidden = m !== 'inventaire';
  const owner = burstOwner ?? me;
  const imported = m === 'inventaire' && cat.copies.some((c) => !c.edition_verified && c.owner === owner);
  $('#scan-hint').textContent = {
    verifier: 'Visez le code-barre : est-ce qu’on l’a déjà ?',
    ajouter: 'Visez le code-barre du livre acheté',
    inventaire: imported ? 'Chaque bip enregistre · les livres importés sont confirmés' : 'Chaque bip enregistre le livre : passez au suivant',
  }[m];
  // Bandeau permanent : en Ajouter et en Inventaire, chaque lecture enregistre quelque chose.
  const banner = $('#mode-banner');
  banner.hidden = m === 'verifier';
  banner.className = `mode-banner ${m === 'ajouter' ? 'add' : 'burst'}`;
  banner.textContent = m === 'ajouter' ? 'Mode Ajouter : chaque livre lu sera enregistré' : 'Mode Inventaire : chaque bip enregistre le livre, sans question';
  updateInventoryBar();
}

/** Journal des scans (serveur) : le code lu, ce que l'app en a fait, l'exemplaire touché. */
function logScan(code, verdict, { detail = null, copyId = null, scanMode = mode } = {}) {
  sync.queue({ kind: 'scan', code, verdict, mode: scanMode, scanned_at: Date.now(), isbn: bookCode(code), detail, copy_id: copyId });
}

/** « T.32 · Astérix et la rentrée gauloise » : le livre d'un exemplaire, pour le journal. */
function bookLabel(copy) {
  const ed = cat.editions.get(copy?.edition_id);
  const en = ed && cat.entriesOf(ed.id)[0];
  return `${en && /^\d/.test(en.number ?? '') ? `T.${en.number} · ` : ''}${ed?.title ?? '?'}`;
}

/** « ISBN » ou, pour un code-barre de livre qui n'en est pas un (livre offert, édition de club), « Code-barre ». */
const codeName = (code) => (isbn13(code) ? 'ISBN' : 'Code-barre');

/** Message tant que le catalogue n'est pas sur l'appareil (premier téléchargement), sinon null. */
function catalogWait(scan = false) {
  const st = catState();
  return st === 'ready' ? null
    : st === 'loading' ? `Téléchargement du catalogue… ${scan ? 'Scannez de nouveau dans un instant.' : 'La réponse s’affichera dès qu’il sera là.'}`
    : 'Catalogue pas encore téléchargé sur cet appareil : vérifiez la connexion, puis réessayez.';
}

function onCode(code) {
  // Catalogue pas encore là : ni verdict « inconnu » faux, ni ajout en double en inventaire.
  const wait = catalogWait(true);
  if (wait) return toast(wait);
  if (assoc) return assocScan(code);
  const v = cat.verdict(code);
  if (mode === 'inventaire') return inventoryScan(code, v);
  if (v.kind !== 'invalid') logScan(code, v.kind);
  feedback(v.kind);
  if (v.kind === 'invalid') {
    toast(`Ce code-barre n’est pas celui d’un livre (${h(code)})`);
    return;
  }
  scanner?.pause();
  if (mode === 'ajouter') return openAddForm(v);
  showVerdict(v);
  if (v.kind === 'unknown' && v.noIsbn) {
    // Pas un ISBN : aucun catalogue ne le connaît, la fiche se fait à la main.
    $('#verdict .status').textContent = 'Code-barre sans ISBN (livre offert, édition de club, ancien livre) : ajoutez-le à la main.';
  } else if (v.kind === 'unknown') resolveOnline(v.isbn);
}

async function resolveOnline(isbn) {
  const { id, error } = await sync.lookupDetail(isbn);
  if ($('#verdict').hidden || $('#verdict').dataset.isbn !== isbn) return;
  if (id) {
    await reload();
    const v = cat.verdict(isbn);
    feedback(v.kind);
    showVerdict(v);
  } else {
    $('#verdict .status').textContent = !error
      ? 'Introuvable dans les catalogues. Vous pouvez l’ajouter à la main.'
      : error === 'hors ligne'
        ? 'Hors ligne : le livre sera cherché à la prochaine connexion.'
        : `Recherche en ligne impossible (${error}) : vous pouvez l’ajouter à la main.`;
  }
}

// --- Associer un code-barre aux livres importés ---

/**
 * Lance le scanner sur une file d'exemplaires importés sans code-barre. La file a une adresse
 * (#/scan?file=serie:<id>&c=<exemplaire>) : un rechargement (iOS qui tue la PWA) la reprend au même livre.
 */
function startAssoc(copyIds, key = '') {
  if (!copyIds.length) return;
  assoc = { ids: copyIds, i: 0, done: [], single: copyIds.length === 1, key: key || `copie:${copyIds[0]}` };
  closeSheet();
  goto(assocHash());
}

const assocHash = () => `#/scan?file=${encodeURIComponent(assoc.key)}${assoc.single ? '' : `&c=${encodeURIComponent(assoc.ids[assoc.i] ?? '')}`}`;

/** File reconstruite depuis l'adresse (après un rechargement). */
function assocFromRoute(q) {
  const [kind, id] = String(q.file ?? '').split(/:(.*)/s);
  const todo = unverifiedCopies().filter((c) => !me || c.owner === me);
  const ids = kind === 'serie' ? todo.filter((c) => cat.entriesOf(c.edition_id).some((e) => e.series_id === id)).map((c) => c.id)
    : kind === 'copie' ? todo.filter((c) => c.id === id).map((c) => c.id)
    : kind === 'seuls' ? todo.filter((c) => !cat.entriesOf(c.edition_id).length).map((c) => c.id) : [];
  if (!ids.length) return null;
  return { ids, i: Math.max(0, ids.indexOf(q.c)), done: [], single: kind === 'copie', key: q.file };
}

function assocCurrent() {
  return assoc ? cat.copies.find((c) => c.id === assoc.ids[assoc.i]) ?? null : null;
}

function renderAssocBar() {
  const bar = $('#assoc-bar');
  const c = assocCurrent();
  const on = !!c;
  bar.hidden = !on;
  $('.segmented').hidden = on;
  $('#inventory-bar').hidden = on || mode !== 'inventaire';
  $('#scan-hint').textContent = on ? 'Visez le code-barre au dos de ce livre' : $('#scan-hint').textContent;
  if (!on) return;
  if (location.hash.startsWith('#/scan?file=') && location.hash !== assocHash()) {
    history.replaceState(null, '', assocHash());
    if (visited.length) visited[visited.length - 1] = location.hash;
  }
  const ed = cat.editions.get(c.edition_id);
  const entry = cat.entriesOf(ed.id)[0];
  const left = assoc.ids.filter((id) => !assoc.done.some((d) => d.copyId === id)).length;
  // Ordinateur : une douchette USB (ou la saisie de l'ISBN) plutôt que la webcam, qui ne lit pas les codes-barres.
  // Téléphone : livre sans code-barre (vieille édition, étiquette arrachée) → l'ISBN imprimé dedans, tapé à la main.
  const typed = finePointer()
    ? `<form class="assoc-type"><input name="code" inputmode="numeric" autocomplete="off" placeholder="Code-barre : douchette ou saisie, puis Entrée" aria-label="Code-barre de ce livre"></form>`
    : `<button class="link assoc-type-open" data-a="type">Pas de code-barre ? Taper l’ISBN</button><form class="assoc-type" hidden><input name="code" inputmode="numeric" enterkeyhint="done" autocomplete="off" placeholder="ISBN (13 chiffres)" aria-label="ISBN de ce livre"></form>`;
  bar.innerHTML = `<button class="assoc-pick" data-a="pick" aria-label="Choisir le livre à scanner">${cover(ed, 'small')}</button><div class="grow" data-a="pick"><span class="hint">${assoc.single ? 'Scanner le code-barre de' : `Livre ${assoc.i + 1} sur ${assoc.ids.length}${assoc.done.length ? ` · ${left} restant${left > 1 ? 's' : ''}` : ''}`}</span>
      <b>${entry && !entry.out_of_numbering && /^\d/.test(entry.number ?? '') ? `T.${h(entry.number)} · ` : ''}${h(ed.title)}</b><span class="sub">${h(entry ? (!entry.out_of_numbering && /^\d/.test(entry.number ?? '') ? cat.series.get(entry.series_id)?.name ?? '' : seriesLabel(entry, ed)) : authorsLine(ed.id))}${assoc.single ? '' : ' · <u>changer</u>'}</span></div>
    <div class="assoc-act">${assoc.single ? '' : '<button class="btn" data-a="skip">Passer</button>'}<button class="btn" data-a="stop">${assoc.single ? 'Annuler' : 'Terminer'}</button></div>${typed}`;
  const form = $('.assoc-type', bar);
  if (form) {
    form.onsubmit = (e) => {
      e.preventDefault();
      const v = form.code.value.trim();
      form.code.value = '';
      if (!finePointer()) form.code.blur(); // referme le clavier du téléphone
      if (v) assocScan(v);
    };
    if (!form.hidden) requestAnimationFrame(() => form.code.focus({ preventScroll: true }));
    // Saisie au clavier : la caméra attend, pour ne pas associer un autre livre visé entre-temps.
    form.code.onblur = () => {
      if (!form.hidden && !form.code.value.trim() && $('#sheet').hidden) scanner?.pause(false);
    };
  }
  bar.onclick = (e) => {
    if (e.target.closest('.assoc-type')) return;
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (a === 'type' && form) {
      scanner?.pause();
      form.hidden = false;
      e.target.closest('[data-a]').hidden = true;
      form.code.focus();
    }
    if (a === 'skip') nextAssoc();
    if (a === 'pick' && !assoc.single) pickAssoc();
    if (a === 'stop') endAssoc(true);
  };
}

/** « Quel livre scannez-vous ? » : on prend les livres dans l'ordre de la pile, pas celui de la file. */
function pickAssoc() {
  scanner?.pause();
  const rest = assoc.ids.map((id, i) => ({ c: cat.copies.find((x) => x.id === id), i })).filter(({ c }) => c && !c.edition_verified && !assoc.done.some((d) => d.copyId === c.id));
  openSheet(`<h2>Quel livre scannez-vous ?</h2><ul class="list">${rest
    .map(({ c, i }) => {
      const ed = cat.editions.get(c.edition_id);
      const en = cat.entriesOf(ed.id)[0];
      return `<li data-pick="${i}" class="${i === assoc.i ? 'cur' : ''}">${cover(ed, 'small')}<div><b>${h(ed.title)}</b><div class="sub">${h(en ? seriesLabel(en, ed) : authorsLine(ed.id))}</div></div></li>`;
    })
    .join('')}</ul>`);
  $('#sheet').onclick = (e) => {
    const li = e.target.closest('[data-pick]');
    if (!li) return;
    assoc.i = Number(li.dataset.pick);
    closeSheet();
    renderAssocBar();
    scanner?.pause(false);
  };
}

function nextAssoc() {
  // Le suivant non encore associé, en reprenant au début si l'on a choisi dans le désordre.
  const todo = (k) => {
    const id = assoc.ids[k];
    return !assoc.done.some((d) => d.copyId === id) && !cat.copies.find((c) => c.id === id)?.edition_verified;
  };
  const n = assoc.ids.length;
  let k = 1;
  while (k <= n && !todo((assoc.i + k) % n)) k++;
  if (k > n) return endAssoc(true);
  assoc.i = (assoc.i + k) % n;
  renderAssocBar();
}

/** Réponse à « associer quand même ? » : « yes » réessaie en forçant, toute autre réponse fait rescanner. */
function onForceAnswer(code) {
  $('#sheet').onclick = (e) => {
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (!a) return;
    closeSheet();
    scanner?.pause(false);
    if (a === 'yes') assocScan(code, true);
  };
}

async function assocScan(code, force = false) {
  let c = assocCurrent();
  const isbn = bookCode(code);
  if (!c) return;
  if (!isbn) {
    feedback('invalid');
    return toast(`Ce code-barre n’est pas celui d’un livre (${h(code)})`);
  }
  if (assoc.done.some((d) => d.isbn === isbn)) return feedback('beep');
  let v = cat.verdict(isbn);
  if (!v.edition && !force && !assoc.single) {
    // File de plusieurs livres : un code inconnu n'est pas forcément celui du livre affiché (pile prise dans le
    // désordre, livre sauté). On cherche d'abord sa fiche, pour le donner au bon livre ou demander.
    scanner?.pause();
    toast('Code inconnu : recherche du livre…');
    if (await sync.lookup(isbn)) {
      await reload();
      v = cat.verdict(isbn);
    }
    c = assocCurrent();
    if (!c) return scanner?.pause(false);
    if (!v.edition) {
      // Introuvable (ou hors ligne) : rien ne dit que c'est le livre affiché, on le fait confirmer.
      const ed = cat.editions.get(c.edition_id);
      const en = cat.entriesOf(ed.id)[0];
      feedback('unknown');
      logScan(code, 'question', { scanMode: 'associer', copyId: c.id, detail: `introuvable : est-ce ${bookLabel(c)} ?` });
      openSheet(`<h2>Livre introuvable</h2>
        <p>Ce code-barre n’est dans aucun catalogue${sync.state.online ? '' : ' (hors ligne)'}. Est-ce bien <b>${en && /^\d/.test(en.number ?? '') ? `T.${h(en.number)} · ` : ''}${h(ed.title)}</b> ?</p>
        <div class="actions"><button class="btn primary" data-a="yes">Oui, lui associer ce code</button><button class="btn" data-a="no">Non, rescanner</button></div>`);
      onForceAnswer(code);
      return;
    }
  }
  let tomeTxt = '';
  if (v.edition && !force) {
    // Les livres se prennent dans n'importe quel ordre : le code va au livre de la file qui a ce tome.
    const scanned = new Set(cat.entriesOf(v.edition.id).map((e) => e.id));
    const open = (id) => {
      const x = cat.copies.find((y) => y.id === id);
      return x && !x.edition_verified && !assoc.done.some((d) => d.copyId === id) ? x : null;
    };
    let k = assoc.ids.findIndex((id) => open(id) && cat.entriesOf(open(id).edition_id).some((e) => scanned.has(e.id)));
    // Fiche rangée dans aucune série : son titre (ou son « tome N ») désigne peut-être un livre de la file.
    if (k < 0 && !scanned.size) k = assoc.ids.findIndex((id) => open(id) && sameBook(v.edition, open(id)));
    if (k >= 0 && assoc.ids[k] !== c.id) {
      assoc.i = k;
      c = assocCurrent();
      const en = cat.entriesOf(c.edition_id)[0];
      tomeTxt = en && /^\d/.test(en.number ?? '') ? `T.${en.number}` : `« ${cat.editions.get(c.edition_id).title} »`;
    } else if (k < 0) {
      // Un autre tome de la même série, absent de la file : on demande avant de l'associer au livre affiché.
      const cur = cat.editions.get(c.edition_id);
      const mine = cat.entriesOf(cur.id);
      const sameSeries = cat.entriesOf(v.edition.id).find((e) => mine.some((m) => m.series_id === e.series_id) && !mine.some((m) => m.id === e.id));
      if (sameSeries) {
        scanner?.pause();
        feedback('unknown');
        const curEn = mine[0];
        const lab = (en, e) => (en && /^\d/.test(en.number ?? '') ? `T.${en.number}` : `« ${e.title} »`);
        // Tome marqué manquant mais présent sur l'étagère : le vrai sens de la situation, c'est « je l'ai ».
        const absent = !cat.copiesOfEntry(sameSeries.id).length;
        // Ce tome a déjà reçu un code pendant cette file : l'un des deux scans s'est trompé de livre.
        logScan(code, 'question', { scanMode: 'associer', copyId: c.id, detail: `code du ${lab(sameSeries, v.edition)}, livre affiché : ${bookLabel(c)}` });
        const twice = assoc.done.some((d) => cat.entriesOf(cat.copies.find((x) => x.id === d.copyId)?.edition_id).some((e) => e.id === sameSeries.id));
        openSheet(absent
          ? `<h2>Le ${h(lab(sameSeries, v.edition))} n’est pas dans la bibliothèque</h2>
          <p>Ce code est celui du <b>${h(lab(sameSeries, v.edition))}</b>${entryTitle(sameSeries) ? ` (${h(entryTitle(sameSeries))})` : ''}, marqué manquant. Vous l’avez sur l’étagère ?</p>
          <div class="actions"><button class="btn primary" data-a="add">Je l’ai : l’ajouter</button><button class="btn" data-a="no">Non, rescanner</button></div>
          <p class="hint"><button class="link" data-a="yes">C’est en fait le ${h(lab(curEn, cur))} : lui associer ce code</button></p>`
          : `<h2>Ce n’est pas le même livre ?</h2>
          <p>Ce code est celui du <b>${h(lab(sameSeries, v.edition))}</b>, ${twice ? 'qui a déjà reçu un code tout à l’heure : l’un des deux scans s’est trompé de livre' : 'qui n’est pas dans la liste à confirmer'}. L’associer quand même au <b>${h(lab(curEn, cur))}</b> ?</p>
          <div class="actions"><button class="btn primary" data-a="no">Non, rescanner</button><button class="btn" data-a="yes">Associer quand même</button></div>`);
        $('#sheet').onclick = async (e) => {
          const a = e.target.closest('[data-a]')?.dataset.a;
          if (!a) return;
          closeSheet();
          if (a === 'add') {
            // Fiche connue : ajout direct (édition vérifiée, puisque scannée), la file reste sur le livre affiché.
            await buy(v);
            if (assoc) renderAssocBar();
            return scanner?.pause(false);
          }
          scanner?.pause(false);
          if (a === 'yes') assocScan(code, true);
        };
        return;
      }
    }
  }
  const ed = cat.editions.get(c.edition_id);
  // Garde-fou : le code est connu et désigne un autre livre (autre série) → on demande avant d'associer.
  const mySeries = cat.entriesOf(ed.id).map((e) => e.series_id);
  const itsSeries = v.edition ? cat.entriesOf(v.edition.id).map((e) => e.series_id) : [];
  if (!force && v.edition && mySeries.length && itsSeries.length && !itsSeries.some((x) => mySeries.includes(x))) {
    scanner?.pause();
    feedback('unknown');
    logScan(code, 'question', { scanMode: 'associer', copyId: c.id, detail: `code de « ${v.edition.title} », autre série que ${bookLabel(c)}` });
    openSheet(`<h2>Ce n’est pas le même livre ?</h2>
      <p>Ce code-barre est celui de <b>${h(v.edition.title)}</b>${v.entry ? ` (${h(seriesLabel(v.entry))})` : ''}, pas de <b>${h(ed.title)}</b>.</p>
      <div class="actions"><button class="btn" data-a="no">Non, rescanner</button><button class="btn primary" data-a="yes">Associer quand même</button></div>`);
    onForceAnswer(code);
    return;
  }
  // Fiche connue mais rangée dans aucune série, qui ne ressemble pas au livre affiché : on demande.
  if (!force && !assoc.single && v.edition && !itsSeries.length && !sameBook(v.edition, c)) {
    scanner?.pause();
    feedback('unknown');
    logScan(code, 'question', { scanMode: 'associer', copyId: c.id, detail: `code de « ${v.edition.title} », livre affiché : ${bookLabel(c)}` });
    openSheet(`<h2>Ce n’est pas le même livre ?</h2>
      <p>Ce code-barre est celui de <b>${h(v.edition.title)}</b>. L’associer quand même à <b>${h(ed.title)}</b> ?</p>
      <div class="actions"><button class="btn primary" data-a="no">Non, rescanner</button><button class="btn" data-a="yes">Associer quand même</button></div>`);
    onForceAnswer(code);
    return;
  }
  scanner?.pause();
  await store.putPending('copy', { ...c, edition_verified: 1, updated_at: Date.now() });
  await sync.queue({ kind: 'confirm_copy', copy_id: c.id, isbn });
  assoc.done.push({ copyId: c.id, isbn });
  logScan(code, 'associe', { scanMode: 'associer', copyId: c.id, detail: `${force ? 'associé malgré l’avertissement à ' : 'associé à '}${bookLabel(c)}` });
  feedback('owned');
  toast(tomeTxt ? `${h(tomeTxt)} reconnu : code associé` : `Code-barre associé à « ${h(ed.title)} »`, {
    label: 'Annuler',
    run: async () => {
      if (await sync.unqueue((o) => o.kind === 'confirm_copy' && o.copy_id === c.id)) {
        // L'exemplaire tel qu'il était : l'effacer le ferait disparaître jusqu'à la prochaine synchro complète.
        await store.restoreRow('copy', c);
        await reload();
        toast('Association annulée');
      } else toast('Déjà envoyé : corrigez depuis la fiche du livre');
    },
  });
  if (assoc.single) return endAssoc(true);
  nextAssoc();
  setTimeout(() => scanner?.pause(false), 600);
}

/** La fiche `ed` (rangée dans aucune série) est-elle le livre importé `copy` ? Même titre, ou « tome N » du même numéro. */
function sameBook(ed, copy) {
  const mine = cat.editions.get(copy.edition_id);
  const t = normalize(ed.title);
  if (!t || [mine?.title, ...cat.entriesOf(copy.edition_id).map((e) => e.title)].some((x) => x && normalize(x) === t)) return true;
  const n = /\btome (\d+)$/.exec(t)?.[1];
  return !!n && cat.entriesOf(copy.edition_id).some((e) => String(e.number) === n);
}

async function endAssoc(navigate) {
  const done = assoc?.done ?? [];
  const single = assoc?.single;
  const key = assoc?.key ?? '';
  assoc = null;
  $('#assoc-bar').hidden = true;
  $('.segmented').hidden = false;
  setMode(mode);
  if (!navigate) return;
  if (single && done.length) {
    // Le serveur rattache l'exemplaire à la fiche de l'ISBN (avec sa couverture) : on y va.
    await sync.sync();
    await reload();
    const c = cat.copies.find((x) => x.id === done[0].copyId);
    return openBook(c?.edition_id ?? '');
  }
  if (done.length) toast(`${done.length} livre${done.length > 1 ? 's' : ''} associé${done.length > 1 ? 's' : ''}. Envoi au serveur…`);
  // Retour d'où l'on venait (la série, la fiche, Collection).
  if (visited.length > 1 && visited[visited.length - 1]?.startsWith('#/scan?file=')) return history.back();
  goto(key.startsWith('serie:') ? `#serie/${encodeURIComponent(key.slice(6))}` : '#/collection');
}

/** Exemplaires importés sans code-barre, dans l'ordre des étagères (série puis tome). */
function unverifiedCopies() {
  return cat.copies
    .filter((c) => !c.edition_verified)
    .map((c) => {
      const ed = cat.editions.get(c.edition_id);
      const entry = cat.entriesOf(ed.id)[0];
      const s = entry ? cat.series.get(entry.series_id) : null;
      // Tomes numérotés d'abord, puis intégrales, puis hors-séries.
      const rank = !entry || (!entry.out_of_numbering && /^\d/.test(entry.number ?? '')) ? 0 : cat.kindOf(entry, ed) === 'integrale' ? 1 : 2;
      return { c, k: [normalize(s?.name ?? ed.title), rank, entry?.sort_key ?? 0] };
    })
    .sort((a, b) => (a.k[0] < b.k[0] ? -1 : a.k[0] > b.k[0] ? 1 : a.k[1] - b.k[1] || a.k[2] - b.k[2]))
    .map((x) => x.c);
}

// --- Verdict ---

const VERDICT = {
  owned: { cls: 'ok', icon: '✓', word: 'Vous l’avez' },
  owned_other: { cls: 'ok-other', icon: '✓', word: 'Vous l’avez dans une autre édition' },
  upcoming: { cls: 'unknown', icon: '◌', word: 'À paraître' },
  waiting: { cls: 'ok-other', icon: '◌', word: 'En attente de l’intégrale' },
  missing: { cls: 'missing', icon: '!', word: 'Il vous manque ce tome' },
  unknown: { cls: 'unknown', icon: '?', word: 'Inconnu' },
  unknown_known: { cls: 'unknown', icon: '✗', word: 'Pas dans la bibliothèque' },
};

/** « 1-8, 25 » : les tomes numérotés possédés d'une série, en plages. */
function ownedRanges(seriesId) {
  const nums = cat
    .grid(seriesId)
    .filter((t) => t.regular && t.state === 'possede' && /^\d+$/.test(t.entry.number))
    .map((t) => Number(t.entry.number));
  const out = [];
  for (const n of nums) {
    const last = out[out.length - 1];
    if (last && n === last[1] + 1) last[1] = n;
    else out.push([n, n]);
  }
  return out.map(([a, b]) => (a === b ? `${a}` : b === a + 1 ? `${a}, ${b}` : `${a}-${b}`)).join(', ');
}

/** Tome manquant : trou dans la série, ou suite directe du dernier possédé. */
function missingKind(seriesId, entryId) {
  const tiles = cat.grid(seriesId).filter((t) => t.regular);
  const i = tiles.findIndex((t) => t.entry.id === entryId);
  const lastOwned = tiles.map((t, k) => (t.state === 'possede' ? k : -1)).reduce((x, y) => Math.max(x, y), -1);
  if (lastOwned < 0) return 'plus_loin'; // aucun tome de la série : pas de « prochain tome »
  if (i < lastOwned) return 'trou';
  return tiles.slice(lastOwned + 1, i).every((t) => t.state !== 'manquant') ? 'suite' : 'plus_loin';
}

function showVerdict(v) {
  const el = $('#verdict');
  const meta = { ...VERDICT[v.kind] };
  if (v.kind === 'missing' && v.entry && missingKind(v.series.id, v.entry.id) === 'suite') meta.word = 'C’est le prochain tome';
  if (v.kind === 'missing' && v.doubt) Object.assign(meta, { cls: 'unknown', icon: '?', word: v.doubt.probable ? 'Sans doute déjà dans votre intégrale' : 'Peut-être déjà dans un livre sans numéro' });
  const span = v.edition && v.series ? numbersIn(v.edition.id, v.series.id) : '';
  if (v.kind === 'missing' && v.integrale) meta.word = `Intégrale${span ? ` T.${span.replace('-', ' à ')}` : ''} : pas dans la bibliothèque`;
  const ed = v.edition;
  const mineUnv = v.kind === 'owned_other' && !v.verified ? v.copies.find((c) => !c.edition_verified && c.owner === me) ?? null : null;
  if (v.kind === 'owned' && me && !v.copies.some((c) => c.owner === me)) {
    const who = [...new Set(v.copies.map((c) => ownerName(c.owner)))];
    meta.word = `${who.join(', ')} l’${who.length > 1 ? 'ont' : 'a'}`;
  }
  // Exemplaire importé, édition jamais vérifiée : on ne sait pas si c'est une autre édition, le titre ne l'affirme pas.
  if (v.kind === 'owned_other' && !v.verified) meta.word = 'Vous l’avez (édition à vérifier)';
  el.className = `verdict ${meta.cls}`;
  el.dataset.isbn = v.isbn;
  let detail = '';
  if (v.kind === 'owned') {
    detail = `<p>${v.copies.map((c) => `${ownerBadge(c.owner)} ${h(chez(c.owner))}${c.status !== 'possede' ? ` · ${h(STATUS[c.status])}` : ''}`).join('<br>')}</p>`;
  } else if (v.kind === 'owned_other') {
    const c = mineUnv ?? v.copies[0];
    const otherEd = cat.editions.get(c.edition_id);
    // Seul le propriétaire d'un exemplaire importé peut dire que c'est cette édition-là.
    detail = v.verified
      ? `<p>${ownerBadge(c.owner)} ${h(chez(c.owner))} · ${h([otherEd?.publisher, yearOf(otherEd)].filter(Boolean).join(' · '))}</p>`
      : mineUnv
        ? `<p>${ownerBadge(c.owner)} Chez vous · édition pas encore vérifiée : c’est peut-être celle-ci.</p>`
        : `<p>${ownerBadge(c.owner)} ${h(chez(c.owner))} (édition pas encore vérifiée)</p>`;
  } else if (v.kind === 'missing' && v.doubt) {
    detail = `<p>« ${h(v.doubt.ed?.title ?? '')} » (${h(v.series.name)}) contient ${v.doubt.probable ? 'sans doute' : 'peut-être'} ce tome : indiquez ses tomes avant d’acheter.</p>`;
  } else if (v.kind === 'missing' && v.integrale) {
    const tiles = cat.grid(v.series.id).filter((t) => cat.entriesOf(ed.id).some((e) => e.id === t.entry.id));
    const have = tiles.filter((t) => t.state === 'possede').length;
    detail = `<p>Intégrale ${h(de(v.series.name))} : ${tiles.length} tome${tiles.length > 1 ? 's' : ''}${have ? `, dont ${have} déjà dans la bibliothèque` : ', aucun dans la bibliothèque'}.</p>`;
  } else if (v.kind === 'waiting') {
    const int = v.integrales?.[0];
    detail = `<p>Vous collectionnez ${h(v.series.name)} en intégrales : n’achetez pas cet album${int ? `, il est dans « ${h(displayTitle(int.ed))} »${tomeBudget(int.ed, v.series.id) ? ` (${euros(tomeBudget(int.ed, v.series.id).cents)})` : ''}` : ' (son intégrale n’est pas encore connue)'}.</p>`;
  } else if (v.kind === 'missing') {
    detail = `<p>Ce tome ${h(de(v.series.name))} n’est pas dans la bibliothèque.${v.series.followed ? '' : ' Vous ne complétez pas cette série.'}</p>`;
  } else if (v.kind === 'unknown') {
    detail = `<p class="status">${sync.state.needLogin ? 'Session expirée : le livre sera cherché à la reconnexion.' : 'Recherche en ligne…'}</p>`;
  } else if (v.kind === 'unknown_known') {
    detail = `<p>Ce livre n’est pas dans la bibliothèque.</p>`;
  }
  const next =
    v.next && v.kind !== 'missing'
      ? `<div class="next">Prochain tome manquant : <b>${h(v.next.entry.number)}</b>${v.next.entry.title ? ` · ${h(v.next.entry.title)}` : ''}</div>`
      : v.kind === 'missing' && v.next && v.next.entry.id !== v.entry.id
        ? `<div class="next">Le premier tome sauté de la série est le <b>${h(v.next.entry.number)}</b>.</div>`
        : '';
  // Une intégrale : toutes les cases de ses tomes en surbrillance, pas seulement la première.
  const mini = v.series ? miniGrid(v.series.id, v.integrale && v.edition ? cat.entriesOf(v.edition.id).map((e) => e?.id) : v.entry?.id) : '';
  const actions = [];
  const have = v.kind === 'owned' || v.kind === 'owned_other';
  if (have) {
    // Déjà là : « OK » d'abord, toujours ; confirmer l'édition (son propre exemplaire) et un 2e exemplaire restent discrets.
    actions.push(`<button class="btn primary" data-act="back">OK</button>`);
    // Un seul « Voir la série » : le lien sous la grille quand elle est tronquée, sinon le bouton.
    if (v.series && !mini.includes('mini-more')) actions.push(`<button class="btn" data-act="series">Voir la série</button>`);
    if (mineUnv) actions.push(`<button class="link" data-act="confirm">C’est cette édition-là</button>`);
    if (canEdit()) actions.push(`<button class="link" data-act="buy">${v.kind === 'owned' ? 'Ajouter un 2e exemplaire…' : 'Ajouter mon exemplaire…'}</button>`);
  } else if (v.doubt?.ed) {
    actions.push(`<button class="btn primary" data-act="place">Préciser les tomes de l’intégrale</button>`);
    actions.push(`<button class="btn" data-act="back">Retour au scanner</button>`);
  } else if (v.kind === 'waiting') {
    const int = v.integrales?.[0];
    if (int) actions.push(`<button class="btn primary" data-act="open-int" data-ed="${h(int.ed.id)}">Voir l’intégrale</button>`);
    actions.push(`<button class="btn${int ? '' : ' primary'}" data-act="back">Retour au scanner</button>`);
    if (canEdit()) actions.push(`<button class="link" data-act="buy">Je l’achète quand même</button>`);
  } else if (ed && me && cat.wishByEdition.get(ed.id)?.has(me)) {
    // Déjà dans les envies : on le dit, au lieu de proposer de l'y remettre.
    if (canEdit()) actions.push(`<button class="btn primary" data-act="buy">Je l’achète</button>`);
    actions.push(`<button class="btn is-wished" disabled>♥ Dans mes envies</button>`);
    actions.push(`<button class="btn" data-act="back">Retour au scanner</button>`);
  } else {
    if (canEdit()) actions.push(`<button class="btn primary" data-act="buy">${v.noIsbn ? 'Je l’ajoute' : 'Je l’achète'}</button>`);
    // En magasin : le noter pour plus tard ou pour un cadeau, sans l'acheter.
    if (me && !v.noIsbn) actions.push(`<button class="btn" data-act="wish">♡ Envie</button>`);
    actions.push(`<button class="btn" data-act="back">Retour au scanner</button>`);
    if (me && canEdit() && !v.noIsbn && users.length > 1) actions.push(`<button class="link" data-act="wish-for">Envie pour quelqu’un d’autre…</button>`);
  }

  // Lu sans l'avoir (emprunté, bibliothèque) : dit avant d'acheter ; sinon, on peut le noter d'ici.
  const absent = ['missing', 'unknown_known', 'waiting', 'upcoming'].includes(v.kind) || (v.kind === 'unknown' && !v.noIsbn);
  const readMk = me && ed ? cat.readOf(ed.id, me) : null;
  const readHere = absent && readMk ? `<p class="v-read">✓ ${h(readNote(readMk))}</p>` : '';
  if (absent && me && !readMk && !v.noIsbn) actions.push(`<button class="link" data-act="read-elsewhere">Je l’ai lu (emprunté, bibliothèque…)</button>`);
  el.innerHTML = `<div class="v-card">
    <div class="v-head"><span class="v-icon">${meta.icon}</span><span class="v-word">${h(meta.word)}</span></div>
    <div class="v-body">
      ${ed ? cover(ed, 'big') : placeholder('?', '', '', v.isbn, 'big')}
      <div class="v-info">
        <h2>${h(ed?.title ?? `${codeName(v.isbn)} ${v.isbn}`)}</h2>
        ${v.entry ? `<div class="sub">${h(v.integrale && v.series && numbersIn(v.edition.id, v.series.id) ? `${v.series.name} · Intégrale T.${numbersIn(v.edition.id, v.series.id).replace('-', ' à ')}` : seriesLabel(v.entry))}</div>` : ''}
        ${ed ? `<div class="sub">${h(authorsLine(ed.id))}</div>` : ''}
        ${v.kind === 'missing' ? (() => {
          // En rayon : le prix d'aujourd'hui (le même que la recherche et À acheter), pas le prix éditeur d'origine.
          const b = v.integrale ? intBudget(ed) : tomeBudget(ed, v.series?.id);
          return b ? `<div class="sub">Prix ${b.est ? '≈ ' : ''}<b>${euros(b.cents)}</b>${b.est ? ' (estimé)' : ''}</div>` : '';
        })() : ed?.price_cents != null ? `<div class="sub">Prix éditeur ${priceHtml(ed)}</div>` : ''}
        ${detail}
        ${readHere}
        ${v.kind === 'missing' && !v.integrale && v.series && v.entry ? (() => {
          // Une intégrale contient ce tome et d'autres qui manquent : souvent moins chère que les albums un à un.
          const int = cat.integralesCovering(v.series.id, v.entry.id)[0];
          if (!int) return '';
          const nums = int.entries.map((x) => Number(x.number)).filter(Number.isFinite);
          const b = intBudget(int.ed);
          return `<p class="v-int">Il existe une intégrale${nums.length ? ` (T.${h(numRanges(nums).join(', '))})` : ''} qui contient aussi ${int.missing - 1} autre${int.missing > 2 ? 's' : ''} tome${int.missing > 2 ? 's' : ''} manquant${int.missing > 2 ? 's' : ''}${b ? `, ${b.est ? '≈ ' : ''}${euros(b.cents)}` : ''}. <button class="link" data-act="open-int" data-ed="${h(int.ed.id)}">La voir</button></p>`;
        })() : ''}
        ${!mini && v.series && ownedRanges(v.series.id) ? `<p class="have">Vous avez : <b>${h(ownedRanges(v.series.id))}</b></p>` : ''}
      </div>
    </div>
    ${next}
    ${mini}${mini ? legend(new Set(['possede', 'manque', 'a_paraitre'])) : ''}
    <div class="v-actions">${actions.join('')}</div></div>`;
  el.hidden = false;
  pageInert(true);
  verdictHash = location.hash;
  // Le focus entre dans le verdict (lecteur d'écran, clavier) : sur sa première action, sans faire défiler.
  requestAnimationFrame(() => $('.v-actions button', el)?.focus({ preventScroll: true }));
  el.onclick = (e) => {
    const act = e.target.closest('[data-act]')?.dataset.act;
    if (act === 'back') closeVerdict();
    // Un code-barre sans ISBN : aucune fiche ne viendra, le titre et le propriétaire se saisissent tout de suite.
    if (act === 'open-int') {
      closeVerdict(false);
      return openBook(e.target.closest('[data-ed]').dataset.ed);
    }
    if (act === 'buy') return v.noIsbn ? (closeVerdict(false), openAddForm(v)) : busy(e.target.closest('[data-act]'), () => buy(v));
    if (act === 'read-elsewhere') return openReadElsewhere(ed ? { ed } : { isbn: v.isbn, title: onlineTitle?.(v.isbn) }, () => closeVerdict());
    if (act === 'wish' || act === 'wish-for') {
      (async () => {
        const who = act === 'wish' ? me : await pickPerson('Envie de qui ?');
        if (!who) return;
        await wishByIsbn(v.isbn, who);
        closeVerdict();
      })();
      return;
    }
    if (act === 'confirm') confirmImported(v);
    if (act === 'place') {
      closeVerdict(false);
      return openPlaceSheet(v.doubt.ed, v.series.id);
    }
    if (act === 'series') {
      closeVerdict(false);
      return openSeries(v.series.id, v.entry?.id);
    }
    // Clic sur le fond assombri (fenêtre centrée sur tablette et ordinateur) : fermer.
    if (e.target === el) return closeVerdict();
    const tile = e.target.closest('[data-series]');
    if (tile) {
      openSeries(tile.dataset.series);
    }
  };
}

/**
 * Le verdict couvre tout l'écran : la page, la barre du haut et les onglets dessous deviennent inertes (ni focus, ni
 * toucher, ni lecteur d'écran), au lieu de rester atteignables sous lui (WCAG 2.4.11 et 2.5.8).
 */
function pageInert(on) {
  for (const sel of ['#main', '#apptop', '.skip']) $(sel)?.toggleAttribute('inert', on);
  // À partir de 700 px, les onglets sont à gauche et restent visibles à côté du verdict : ils restent utilisables.
  $('.tabbar').toggleAttribute('inert', on && narrow());
}

function closeVerdict(resume = true) {
  $('#verdict').hidden = true;
  pageInert(false);
  if (resume) scanner?.pause(false);
}

/** Grille réduite de la série : où se place ce tome, où sont les trous. */
function miniGrid(seriesId, current) {
  const cur = new Set([current].flat().filter(Boolean));
  const currentEntryId = [...cur][0];
  const tiles = cat.grid(seriesId).filter((t) => t.regular);
  if (!tiles.length) return '';
  // Au plus 20 tuiles, centrées sur ce tome : le bouton « OK » reste visible sans défiler.
  const max = 20;
  const idx = Math.max(0, tiles.findIndex((t) => t.entry.id === currentEntryId));
  const start = Math.max(0, Math.min(idx - max / 2, tiles.length - max));
  const shown = tiles.slice(start, start + max);
  const more = tiles.length > max ? `<button class="link mini-more" data-act="series">Voir la série (${tiles.length} tomes)</button>` : '';
  return `<div class="mini" data-series="${h(seriesId)}">${shown
    .map((t) => {
      // Lu (soi) : une coche sur le numéro, pour voir où l'on en est dans la série.
      const lu = me && (cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.readOf(id, me));
      return `<span class="t ${t.state}${cur.has(t.entry.id) ? ' cur' : ''}${lu ? ' lu' : ''}"${lu ? ' title="Lu"' : ''}>${h(t.entry.number)}</span>`;
    })
    .join('')}</div>${more}`;
}

// --- Actions ---

/**
 * Ajoute un exemplaire. Un double clic sur « Enregistrer » ou « Je l'achète » n'en crée pas deux : le second appel
 * rejoint le premier, et le même verdict garde le même identifiant d'exemplaire et d'opération (le serveur ignore
 * un exemplaire ou une opération déjà reçus).
 */
const buy = exclusive(async (v, fields = null, owner = me) => {
  const copyId = (v.copyId ??= crypto.randomUUID());
  let editionId = v.edition?.id;
  if (!editionId) {
    editionId = `local-${v.isbn}`;
    await store.putPending('edition', {
      id: editionId, isbn13: v.isbn, title: fields?.title || `${codeName(v.isbn)} ${v.isbn}`, book_type: fields?.book_type ?? 'autre',
      created_at: Date.now(), updated_at: Date.now(),
    });
  }
  const already = cat.copiesOf(editionId).some((c) => c.owner === owner);
  await store.putPending('copy', {
    id: copyId, edition_id: editionId, owner, status: already ? 'doublon' : 'possede', edition_verified: 1,
    created_at: Date.now(), updated_at: Date.now(),
  });
  const op = { op_id: `add-${copyId}`, kind: 'add_copy', copy_id: copyId, isbn: v.isbn, owner };
  if (fields && Object.keys(fields).length) op.edition = fields;
  if (fields?.purchase_price_cents != null) op.purchase_price_cents = fields.purchase_price_cents;
  await sync.queue(op);
  await reload();
  closeVerdict();
  closeSheet();
  feedback('owned');
  toast(`Ajouté à la collection${already ? ' (doublon)' : ''}`, { label: 'Annuler', run: () => undoAdd(copyId) }, 8000);
});

/**
 * Erreur de saisie d'un formulaire : `bad` = [champ, message] l'affiche dans `sel` (role="alert"), marque le champ
 * (aria-invalid) et lui donne le focus ; null efface l'erreur. Renvoie vrai s'il y a une erreur.
 */
function formError(form, sel, bad) {
  const box = $(sel, form);
  for (const el of $$('[aria-invalid]', form)) el.removeAttribute('aria-invalid');
  box.hidden = !bad;
  if (!bad) return false;
  const [field, message] = bad;
  box.textContent = message;
  const input = form.elements[field];
  input?.setAttribute('aria-invalid', 'true');
  input?.focus();
  return true;
}

/** Bouton bloqué le temps de l'action (pas de second envoi), rendu ensuite s'il est encore là. */
async function busy(button, action) {
  if (button) button.disabled = true;
  try {
    return await action();
  } finally {
    if (button) button.disabled = false;
  }
}

async function undoAdd(copyId) {
  const removed = await sync.unqueue((o) => o.kind === 'add_copy' && o.copy_id === copyId);
  if (!removed) await sync.queue({ kind: 'delete_copy', copy_id: copyId });
  await store.dropPendingCopies([copyId]);
  await reload();
  toast('Ajout annulé');
}

async function confirmImported(v) {
  // Jamais l'exemplaire de quelqu'un d'autre.
  const c = v.copies.find((x) => !x.edition_verified && x.owner === me);
  if (!c) return;
  await store.putPending('copy', { ...c, edition_id: v.edition.id, edition_verified: 1, updated_at: Date.now() });
  await sync.queue({ kind: 'confirm_copy', copy_id: c.id, isbn: v.isbn });
  await reload();
  closeVerdict();
  toast('Code-barre enregistré pour ce livre');
}

// --- Fiche d'ajout ---

function openAddForm(v, keep = null) {
  const ed = v.edition;
  const entry = v.entry;
  const series = entry ? cat.series.get(entry.series_id) : null;
  const initial = {
    title: ed?.title ?? '',
    // Fiche pas encore là : le type que cette personne ajoute le plus souvent (un roman pour une lectrice de romans).
    book_type: ed?.book_type ?? usualType(keep?.owner ?? me),
    series: series?.name ?? '',
    number: entry?.number ?? '',
  };
  // Doublon : seulement chez la même personne ; sinon on dit qui l'a déjà (son exemplaire à lui).
  const holders = [...new Set((v.copies ?? []).map((c) => c.owner))];
  // Fiche à chercher en ligne : seulement pour un ISBN (un autre code-barre n'est dans aucun catalogue).
  const searchable = !ed && !v.noIsbn && !!isbn13(v.isbn ?? '');
  const ownedNote =
    v.kind === 'owned' && holders.includes(keep?.owner ?? me) ? `<p class="warn">Vous l’avez déjà : ce sera un doublon.</p>`
    : v.kind === 'owned' ? `<p class="sub">${h(holders.map(ownerName).join(', '))} l’${holders.length > 1 ? 'ont' : 'a'} déjà : ce sera votre exemplaire.</p>`
    : v.kind === 'owned_other' ? `<p class="sub">Ce tome est déjà dans la bibliothèque, dans une autre édition.</p>` : '';
  openSheet(`
    <h2>Ajouter un livre</h2>
    <div class="add-head">${ed ? cover(ed) : placeholder('?', '', '', v.isbn)}
      <div><div class="sub">${codeName(v.isbn)} ${h(v.isbn)}</div><div class="status sub" role="status">${ed ? h(authorsLine(ed.id)) : !v.isbn ? 'Saisissez le titre du livre.' : searchable ? 'Recherche de la fiche…' : 'Code-barre sans ISBN : saisissez le titre.'}</div></div></div>
    ${ownedNote}
    <form id="add-form" class="form">
      <label>Titre<input name="title" value="${h(initial.title || keep?.title || '')}" maxlength="${EDIT_LIMITS.text}" required></label>
      <div class="row">
        <label>Série<input name="series" value="${h(initial.series)}" list="series-names"></label>
        <label class="narrow">Tome<input name="number" value="${h(initial.number)}" inputmode="numeric"></label>
      </div>
      <datalist id="series-names">${[...cat.series.values()].map((s) => `<option value="${h(s.name)}">`).join('')}</datalist>
      <div class="row">
        <label>Propriétaire<select name="owner">${ownerOptions(keep?.owner ?? me)}</select></label>
        <label>Type<select name="book_type">${Object.entries(TYPES).map(([k, l]) => `<option value="${k}" ${k === initial.book_type ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      </div>
      <label>Prix d’achat (€, facultatif)<input name="price" inputmode="decimal" placeholder="0,00" value="${h(keep?.price ?? '')}"></label>
      <p class="warn" id="add-error" role="alert" hidden></p>
      <div class="actions"><button type="button" class="btn" data-act="cancel">Annuler</button><button class="btn primary">Enregistrer</button></div>
    </form>`);
  const form = $('#add-form');
  form.onsubmit = (e) => {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(form));
    // Un titre fait d'espaces n'est pas un titre (l'attribut required les accepte) ; un prix se vérifie comme sur
    // le serveur (ni « -5 », ni « 1e6 »). L'erreur s'affiche sous le formulaire, le champ reçoit le focus.
    f.title = String(f.title ?? '').trim();
    const price = parseAmount(f.price, 'Prix d’achat');
    const bad = !f.title ? ['title', 'Le titre ne peut pas être vide.'] : price.error ? ['price', price.error] : null;
    if (formError(form, '#add-error', bad)) return;
    const fields = {};
    // Seuls les champs modifiés à la main sont envoyés : le serveur les protège des mises à jour automatiques.
    for (const k of ['title', 'book_type', 'series', 'number']) if ((f[k] ?? '') !== (initial[k] ?? '')) fields[k] = f[k];
    if (fields.number && !fields.series) fields.series = f.series;
    if (fields.series && !fields.number) fields.number = f.number;
    if (price.cents != null) fields.purchase_price_cents = price.cents;
    busy(form.querySelector('button.primary'), () => buy(v, fields, f.owner));
  };
  $('[data-act=cancel]', form).onclick = () => {
    closeSheet();
    scanner?.pause(false);
  };
  // Fiche inconnue : on la cherche en ligne et on préremplit si elle arrive avant la saisie ; sinon on dit pourquoi
  // elle ne viendra pas, au lieu de laisser « Recherche de la fiche… » sans fin. Un code-barre qui n'est pas un ISBN
  // n'est cherché nulle part.
  const status = (text) => {
    const el = $('#add-form') === form && $('#sheet .add-head .status');
    if (el) el.textContent = text;
  };
  if (searchable) {
    sync.lookupDetail(v.isbn).then(async ({ id, error }) => {
      if (!id) return status(error ? `Recherche en ligne impossible (${error}) : saisissez le titre.` : 'Fiche introuvable en ligne : saisissez le titre.');
      if ($('#sheet').hidden || !$('#add-form')) return;
      await reload();
      const nv = cat.verdict(v.isbn);
      // La fiche arrive : on préremplit sans perdre ce qui a déjà été choisi (propriétaire, type changé, prix).
      if (!form.title.value || form.title.value === keep?.title) {
        const keep = { owner: form.owner.value, price: form.price.value, type: form.book_type.value !== initial.book_type ? form.book_type.value : null };
        openAddForm(nv, keep);
        if (keep.type) $('#add-form').book_type.value = keep.type;
      }
    });
  }
}

/** Le type le plus fréquent parmi les livres d'une personne (BD par défaut). */
function usualType(owner) {
  const n = new Map();
  for (const c of cat.copies) if (c.owner === owner) {
    const t = cat.editions.get(c.edition_id)?.book_type;
    if (t && t !== 'autre') n.set(t, (n.get(t) ?? 0) + 1);
  }
  return [...n].sort((a, b) => b[1] - a[1])[0]?.[0] ?? 'bd';
}

function ownerOptions(selected) {
  return [...users.map((u) => [u.name, ownerName(u.name)]), ['commun', 'Commun']]
    .map(([v, l]) => `<option value="${h(v)}" ${v === selected ? 'selected' : ''}>${h(l)}</option>`)
    .join('');
}

// --- Inventaire en rafale ---

/**
 * Inventaire : chaque code scanné est enregistré tout de suite, sans validation.
 * Nouveau livre → ajouté au propriétaire choisi ; livre importé ou édition déduite → confirmé ; déjà là → bip, rien.
 */
async function inventoryScan(code, v) {
  if (v.kind === 'invalid') return feedback('invalid');
  if (inventory.some((i) => i.isbn === v.isbn)) return feedback('beep');
  const owner = burstOwner ?? me;
  const mine = (v.copies ?? []).filter((c) => c.owner === owner);
  // Exemplaire importé (sans code-barre) ou à l'édition déduite : ce scan le confirme.
  const pending = mine.find((c) => !c.edition_verified);
  const title = v.edition?.title ?? `${codeName(v.isbn)} ${v.isbn}`;
  let item;
  if (pending && (v.kind === 'owned' || v.kind === 'owned_other')) {
    if (v.edition) await store.putPending('copy', { ...pending, edition_id: v.edition.id, edition_verified: 1, updated_at: Date.now() });
    await sync.queue({ kind: 'confirm_copy', copy_id: pending.id, isbn: v.isbn });
    item = { isbn: v.isbn, what: 'confirme', copyId: pending.id, title, before: pending };
    feedback('owned');
  } else if (v.kind === 'owned' && mine.length) {
    item = { isbn: v.isbn, what: 'deja', title };
    feedback('beep');
  } else {
    const copyId = crypto.randomUUID();
    let editionId = v.edition?.id;
    if (!editionId) {
      editionId = `local-${v.isbn}`;
      await store.putPending('edition', { id: editionId, isbn13: v.isbn, title, book_type: 'autre', created_at: Date.now(), updated_at: Date.now() });
    }
    await store.putPending('copy', { id: copyId, edition_id: editionId, owner, status: 'possede', edition_verified: 1, created_at: Date.now(), updated_at: Date.now() });
    await sync.queue({ kind: 'add_copy', copy_id: copyId, isbn: v.isbn, owner });
    // Fiche inconnue ici : le serveur la cherche, et confirme l'exemplaire importé du même tome s'il y en a un.
    item = { isbn: v.isbn, what: v.kind === 'unknown' ? 'attente' : 'ajoute', copyId, title };
    feedback('owned');
  }
  inventory.push(item);
  logScan(code, v.kind, {
    copyId: item.copyId ?? null,
    detail: { confirme: 'livre importé confirmé', deja: 'déjà dans la bibliothèque', ajoute: 'ajouté', attente: 'ajouté, fiche cherchée en ligne' }[item.what],
  });
  updateInventoryBar();
}

function updateInventoryBar() {
  const bar = $('#inventory-bar');
  const n = (w) => inventory.filter((i) => i.what === w).length;
  const last = inventory[inventory.length - 1];
  // Une fiche reçue entre-temps : l'exemplaire ajouté a pu être fusionné avec un livre importé (confirmé).
  for (const it of inventory) {
    // Le vrai titre dès que la fiche arrive, à la place de « ISBN … ».
    const ed = cat.editions.get(cat.copies.find((x) => x.id === it.copyId)?.edition_id) ?? cat.byIsbn.get(it.isbn);
    if (ed?.title && !PROVISIONAL.test(ed.title)) it.title = ed.title;
    if (it.what !== 'attente') continue;
    const c = cat.copies.find((x) => x.id === it.copyId);
    if (!c && cat.byIsbn.has(it.isbn)) it.what = 'confirme'; // exemplaire fusionné par le serveur
    else if (c && cat.editions.get(c.edition_id)?.fetched_at) it.what = 'ajoute';
  }
  const label = { ajoute: 'ajouté', confirme: 'confirmé', deja: 'déjà là', attente: 'en attente de la fiche' };
  bar.innerHTML = `<div class="burst-top">
      <label class="burst-owner">Pour <select id="burst-owner">${ownerOptions(burstOwner ?? me)}</select></label>
      <span class="burst-count"><b>${n('ajoute')}</b> ajouté${n('ajoute') > 1 ? 's' : ''}${n('confirme') ? ` · <b>${n('confirme')}</b> confirmé${n('confirme') > 1 ? 's' : ''}` : ''}${n('deja') ? ` · ${n('deja')} déjà là` : ''}${n('attente') ? ` · ${n('attente')} en attente` : ''}</span>
    </div>
    ${last ? `<div class="burst-last"><span class="tag ${last.what}">${label[last.what]}</span><span class="t">${h(last.title)}</span>${last.what !== 'deja' ? '<button class="link" id="burst-undo">Annuler</button>' : ''}</div>` : `<div class="burst-last sub">Scannez les livres à la suite : chaque bip les enregistre.${cat.copies.some((c) => !c.edition_verified && c.owner === (burstOwner ?? me)) ? ' Un livre importé est confirmé au passage.' : ''}</div>`}`;
  $('#burst-owner').onchange = (e) => (burstOwner = e.target.value);
  $('#burst-undo')?.addEventListener('click', undoBurst);
}

/** Annule le dernier livre de la rafale (retire l'opération si elle n'est pas partie, sinon la compense). */
async function undoBurst() {
  const last = inventory.pop();
  if (!last) return;
  if (last.what === 'ajoute' || last.what === 'attente') {
    const removed = await sync.unqueue((o) => o.kind === 'add_copy' && o.copy_id === last.copyId);
    if (!removed) await sync.queue({ kind: 'delete_copy', copy_id: last.copyId });
    await store.dropPendingCopies([last.copyId]);
  } else if (last.what === 'confirme') {
    const removed = await sync.unqueue((o) => o.kind === 'confirm_copy' && o.copy_id === last.copyId);
    if (removed && last.before) await store.restoreRow('copy', last.before); // l'exemplaire tel qu'il était
    if (!removed) toast('Déjà envoyé : corrigez depuis la fiche du livre');
  }
  await reload();
  updateInventoryBar();
  toast(`« ${h(last.title)} » retiré de la rafale`);
}

// --- Feuille (bottom sheet ; fenêtre centrée sur ordinateur) ---

let sheetReturn = null;
// Adresse à l'ouverture d'une feuille ou d'un verdict : un changement d'adresse (geste retour) les referme.
let sheetHash = null;
let verdictHash = null;

function openSheet(html) {
  const s = $('#sheet');
  if (s.hidden) sheetReturn = document.activeElement;
  sheetHash = location.hash;
  s.innerHTML = `<div class="sheet-top"><div class="grab"></div><button class="sheet-close" aria-label="Fermer">✕</button></div>${html}`;
  s.hidden = false;
  $('#sheet-backdrop').hidden = false;
  s.scrollTop = 0;
  const title = $('h2', s);
  if (title) title.tabIndex = -1;
  if (title) s.setAttribute('aria-label', title.textContent.trim());
  else s.removeAttribute('aria-label');
  const field = $('input:not([type=hidden]):not([type=checkbox]),select,textarea', s);
  (field && !narrow() ? field : title ?? $('.sheet-close', s))?.focus({ preventScroll: true });
}

function closeSheet() {
  const s = $('#sheet');
  const was = !s.hidden;
  s.hidden = true;
  $('#sheet-backdrop').hidden = true;
  s.onchange = null;
  s.onclick = null;
  s.oninput = null;
  if (!was) return;
  // Le bouton d'origine a pu disparaître (menu « Gérer » refermé) : on revient au menu, sinon au titre de la page.
  let back = sheetReturn?.isConnected && sheetReturn.offsetParent !== null ? sheetReturn : null;
  if (!back && sheetReturn?.isConnected) back = sheetReturn.closest('details.manage')?.querySelector('summary') ?? null;
  if (!back) back = $('#lib-page:not([hidden]) h1') ?? $('#top-h1:not([hidden])');
  if (back) {
    if (back.tagName === 'H1') back.tabIndex = -1;
    back.focus({ preventScroll: true });
  }
  sheetReturn = null;
  if (renderPending) {
    renderPending = false;
    reload();
  }
}

/** Tab reste dans la feuille ouverte ; le champ actif reste visible au-dessus du clavier (iPhone). */
function trapSheet() {
  const s = $('#sheet');
  s.addEventListener('keydown', (e) => {
    if (e.key !== 'Tab') return;
    const f = $$('button:not([disabled]),input:not([disabled]),select,textarea,a[href],summary,[tabindex="0"]', s).filter((x) => x.offsetParent !== null);
    if (!f.length) return;
    if (e.shiftKey && document.activeElement === f[0]) {
      e.preventDefault();
      f[f.length - 1].focus();
    } else if (!e.shiftKey && document.activeElement === f[f.length - 1]) {
      e.preventDefault();
      f[0].focus();
    }
  });
  s.addEventListener('focusin', (e) => {
    if (narrow() && /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName)) setTimeout(() => e.target.scrollIntoView({ block: 'center', behavior: smooth() }), 300);
  });
}

// --- Navigation : tout est dans l'adresse (#/, #/series, #/acheter, #/collection, #/scan, #serie/…, #univers/…, #livre/…) ---

const ROOTS = { library: '#/', series: '#/series', buy: '#/acheter', collection: '#/collection', scan: '#/scan' };
const SECTION_NAMES = { library: 'Bibliothèque', series: 'Séries', buy: 'À acheter', collection: 'Collection', scan: 'Scanner' };
let route = { kind: 'home', query: {} };
let focusEntry = null;
// Section d'où l'on vient : garde l'onglet allumé et la racine du fil d'Ariane.
let section = null;
// Position de défilement de chaque page, et pile des adresses visitées (pour savoir si « Retour » reste dans l'app).
const scrollMem = new Map();
const visited = [];

function parseRoute(hash = location.hash) {
  const m = hash.match(/^#(serie|univers|livre)\/(.+)$/);
  if (m) return { kind: { serie: 'series', univers: 'universe', livre: 'book' }[m[1]], id: decodeURIComponent(m[2]), query: {} };
  const isb = hash.match(/^#isbn\/(.+)$/);
  if (isb) return { kind: 'book', id: decodeURIComponent(isb[1]), query: {} };
  const r = hash.match(/^#\/([a-z]*)(?:\?(.*))?$/);
  const query = Object.fromEntries(new URLSearchParams(r?.[2] ?? ''));
  // Paramètres inconnus (#/?owner=bob) : ignorés en silence.
  for (const k of ['owner', 'type', 'status', 'lu']) if (query[k] && cat.copies.length && !FILTERS[k].opts().some(([v]) => v === query[k])) delete query[k];
  if (query.sort && !SORTS[query.sort]) delete query.sort;
  if (query.vue && !['etageres', 'grille'].includes(query.vue)) delete query.vue;
  const kind = { '': 'home', series: 'serieslist', acheter: 'buy', collection: 'collection', scan: 'scan' }[r?.[1] ?? ''] ?? 'home';
  return { kind, query };
}

const isDetail = (r = route) => r.kind === 'series' || r.kind === 'universe' || r.kind === 'book';
const tabOf = (r) => ({ home: 'library', serieslist: 'series', buy: 'buy', collection: 'collection', scan: 'scan' })[r.kind] ?? 'library';

/** Adresse de l'accueil ou de l'onglet Séries avec la recherche et les filtres en cours. */
function listHash(kind = 'home') {
  const q = new URLSearchParams();
  if (ui.search.trim()) q.set('q', ui.search.trim());
  if (kind === 'home') {
    for (const k of ['owner', 'type', 'status', 'lu']) if (ui[k]) q.set(k, ui[k]);
    if (ui.sort !== (prefs.sort ?? 'serie')) q.set('sort', ui.sort);
    if (ui.vue !== 'etageres') q.set('vue', ui.vue);
  }
  const s = q.toString();
  return `${kind === 'home' ? '#/' : '#/series'}${s ? `?${s}` : ''}`;
}

function goto(hash, { replace = false } = {}) {
  // Mode « Cocher » : on ne perd pas une sélection en quittant la page sans prévenir.
  if (ui.check?.ids.size && route.kind === 'series' && !hash.startsWith(`#serie/${encodeURIComponent(ui.check.series)}`)) {
    if (!confirm(`Abandonner ${ui.check.ids.size} tome${ui.check.ids.size > 1 ? 's' : ''} coché${ui.check.ids.size > 1 ? 's' : ''} ?`)) return;
    ui.check = null;
  }
  if (!$('#sheet').hidden) closeSheet();
  if (!$('#verdict').hidden) closeVerdict(false);
  rememberScroll();
  if (replace) {
    history.replaceState(null, '', hash);
    if (visited.length) visited[visited.length - 1] = hash;
    return onRoute({ replaced: true });
  }
  scrollMem.delete(hash); // une page ouverte en avant commence en haut
  if (location.hash === hash) onRoute({ replaced: true });
  else location.hash = hash;
}

function rememberScroll() {
  const v = $('.view:not([hidden])');
  if (v) scrollMem.set(location.hash || '#/', v.scrollTop);
}

/** Appelé à chaque changement d'adresse (seul écouteur : hashchange). */
function onRoute({ replaced = false } = {}) {
  const hash = location.hash || '#/';
  // Une navigation l'emporte sur une recherche tapée juste avant et pas encore affichée.
  clearTimeout(searchTimer);
  searchTimer = null;
  // Geste retour (ou lien) pendant qu'une feuille, un verdict ou un menu est ouvert : on le referme.
  if (!$('#sheet').hidden && location.hash !== sheetHash) closeSheet();
  if (!$('#verdict').hidden && location.hash !== verdictHash) closeVerdict(false);
  for (const d of $$('details.manage[open]')) d.open = false;
  let back = false;
  if (!replaced) {
    if (visited.length > 1 && visited[visited.length - 2] === hash) {
      visited.pop();
      back = true;
    } else visited.push(hash);
  }
  route = parseRoute(hash);
  // Lien par EAN (#livre/978…, #isbn/978…) : la fiche de cet ISBN si on la connaît.
  if (route.kind === 'book' && !cat.editions.get(route.id) && isbn13(route.id) && cat.byIsbn.get(isbn13(route.id))) {
    const ed = cat.byIsbn.get(isbn13(route.id));
    history.replaceState(null, '', `#livre/${encodeURIComponent(ed.id)}`);
    if (visited.length) visited[visited.length - 1] = location.hash;
    route = { kind: 'book', id: ed.id, query: {} };
  }
  // Recherche et filtres viennent de l'adresse sur l'accueil et l'onglet Séries.
  if (route.kind === 'home' || route.kind === 'serieslist') {
    ui.search = route.query.q ?? '';
    ui.libSearch = ui.search;
    if (!replaced) $('#q').value = ui.search; // adresse ouverte (lien, retour) : le champ suit
    if (route.kind === 'home') {
      for (const k of ['owner', 'type', 'status', 'lu']) ui[k] = route.query[k] ?? (k === 'owner' ? prefs.owner ?? '' : '');
      ui.sort = route.query.sort ?? prefs.sort ?? 'serie';
      ui.vue = route.query.vue ?? prefs.vue ?? 'etageres';
    }
  } else if (route.kind === 'buy') {
    // À acheter : la recherche y filtre la liste (#/acheter?q=<texte>).
    ui.search = route.query.q ?? '';
    ui.buySearch = ui.search;
    if (!replaced || document.activeElement?.id !== 'q') $('#q').value = ui.search;
  } else if (route.kind === 'collection') {
    // Collection ne filtre pas par la recherche : ne pas y laisser une requête périmée dans le champ.
    ui.search = '';
    $('#q').value = '';
  }
  if (!isDetail()) section = tabOf(route);
  else if (!section) section = route.kind === 'book' ? 'library' : 'series'; // lien direct
  if (route.kind !== 'series') ui.check = null;
  // Ordinateur : le Scanner est la recherche (douchette ou saisie) ; la caméra seulement sur demande.
  if (route.kind === 'scan' && !route.query.file && !route.query.cam && wide() && finePointer()) {
    history.replaceState(null, '', listHash('home'));
    if (visited.length) visited[visited.length - 1] = location.hash;
    route = parseRoute();
    requestAnimationFrame(() => $('#q').focus());
  }
  if (route.kind === 'scan' && route.query.file && !assoc) assoc = assocFromRoute(route.query);
  if (route.kind === 'scan' && !route.query.file && assoc) endAssoc(false);
  show(isDetail() ? 'library' : tabOf(route));
  if (route.kind === 'scan' && assoc) renderAssocBar();
  const v = $('.view:not([hidden])');
  if (v && !replaced) {
    const y = back ? scrollMem.get(hash) ?? 0 : 0;
    v.scrollTop = y;
    requestAnimationFrame(() => (v.scrollTop = y));
  }
  // Le focus suit la navigation (lecteurs d'écran), sauf pendant la frappe dans la recherche.
  if (!replaced && document.activeElement?.id !== 'q') {
    const h1 = isDetail() ? $('#lib-page h1') : $('#top-h1');
    if (h1) {
      h1.tabIndex = -1;
      h1.focus({ preventScroll: true });
    }
  }
}

/** À acheter avec son propre filtre. */
function buyHash() {
  const v = ui.buySearch.trim();
  return `#/acheter${v ? `?q=${encodeURIComponent(v)}` : ''}`;
}

/** Onglet touché : la racine de sa section ; déjà sur la racine : en haut, puis la recherche. */
function onTab(name) {
  // Ordinateur : « Scanner » donne la main à la recherche (douchette ou saisie) ; la caméra est proposée dessous.
  if (name === 'scan' && wide() && finePointer()) return $('#q').focus();
  const lit = isDetail() ? section : tabOf(route);
  if (name === lit) {
    if (isDetail()) return goto(name === 'library' ? listHash('home') : name === 'series' ? listHash('serieslist') : name === 'buy' ? buyHash() : ROOTS[name]);
    const v = $('.view:not([hidden])');
    if (v && v.scrollTop > 0) return v.scrollTo({ top: 0, behavior: smooth() });
    if (name === 'library' || name === 'series') {
      ui.search = '';
      $('#q').value = '';
      goto(listHash(name === 'library' ? 'home' : 'serieslist'), { replace: true });
      $('#q').focus();
    }
    return;
  }
  // En quittant À acheter, la Bibliothèque et Séries retrouvent leur propre recherche.
  if (lit === 'buy' && (name === 'library' || name === 'series')) {
    ui.search = ui.libSearch;
    $('#q').value = ui.search;
  }
  goto(name === 'library' ? listHash('home') : name === 'buy' ? buyHash() : ROOTS[name]);
}

function show(name) {
  tab = name;
  const lit = isDetail() ? section : name;
  for (const b of $$('.tabbar button')) {
    b.classList.toggle('on', b.dataset.tab === lit);
    if (b.dataset.tab === lit) b.setAttribute('aria-current', 'page');
    else b.removeAttribute('aria-current');
  }
  for (const v of $$('.view')) v.hidden = v.id !== `view-${name}`;
  document.body.dataset.view = name;
  if (name === 'scan') {
    setMode(assoc ? mode : lastScanMode());
    startScanner();
  } else scanner?.stop();
  if (name !== 'scan' && assoc) endAssoc(false);
  render();
}

/** Mode du scanner à l'entrée : toujours « Vérifier », sauf retour rapide (moins de 10 min en arrière-plan). */
let lastHidden = 0;
let resumeMode = null;
function lastScanMode() {
  const m = resumeMode ?? 'verifier';
  resumeMode = null;
  return m;
}

/** La page précédente est une recherche (« ‹ Résultats ») : { hash, q }, sinon null. */
function fromSearch() {
  const prev = visited[visited.length - 2];
  if (!prev || !isDetail()) return null;
  const r = parseRoute(prev);
  return r.kind === 'home' && r.query.q ? { hash: prev, q: r.query.q } : null;
}

function parentOf() {
  const fs = fromSearch();
  if (fs) return { label: 'Résultats', hash: fs.hash, search: fs };
  if (route.kind === 'book') {
    const ed = cat.editions.get(route.id);
    const en = ed ? cat.entriesOf(ed.id).find((e) => !e.out_of_numbering) ?? cat.entriesOf(ed.id)[0] : null;
    const s = en ? cat.series.get(en.series_id) : null;
    if (s) return { label: s.name, hash: `#serie/${encodeURIComponent(s.id)}` };
  }
  if (route.kind === 'series' && section === 'series') {
    const s = cat.series.get(route.id);
    if (s?.universe && cat.ownedSeries().filter((x) => x.universe === s.universe).length > 1) return { label: s.universe, hash: `#univers/${encodeURIComponent(s.universe)}` };
  }
  const sec = section ?? 'library';
  return { label: SECTION_NAMES[sec], hash: sec === 'library' ? listHash('home') : sec === 'series' ? listHash('serieslist') : ROOTS[sec] };
}

function goBack() {
  if (visited.length > 1) history.back();
  else goto(parentOf().hash, { replace: true });
}

/**
 * Barre du haut commune : titre de la section ; sur une page de détail, le fil d'Ariane (≥ 700 px) ou
 * « ‹ Parent » (téléphone, où la recherche se replie derrière une loupe). La recherche sous 1024 px.
 */
let topCrumbs = [];
function renderTop() {
  const detail = isDetail();
  const top = $('#apptop');
  const back = $('#back');
  const p = detail ? parentOf() : null;
  top.classList.toggle('detail', detail);
  if (!detail) top.classList.remove('finding');
  back.hidden = !detail;
  $('#top-h1').hidden = detail;
  if (detail) $('span', back).textContent = p.label;
  else $('#top-h1').textContent = SECTION_NAMES[tabOf(route)];
  const tc = $('#top-crumbs');
  tc.hidden = !detail;
  if (detail) {
    const sec = section ?? 'library';
    const root = p.search
      ? `<button class="link" data-top="back">‹ Résultats « ${h(p.search.q)} »</button>`
      : `<button class="link" data-top="root">‹ ${SECTION_NAMES[sec]}</button>`;
    tc.innerHTML = root + topCrumbs.map((x) => ` <span class="sep" aria-hidden="true">›</span> ${x}`).join('');
  }
  const chip = $('#results-chip');
  chip.hidden = !(detail && section !== 'buy' && ui.search.trim().length >= 2 && !p.search);
  if (!chip.hidden) chip.innerHTML = `<button class="link" data-a="results">Résultats « ${h(ui.search.trim())} »</button><button class="chip-x" data-a="clear" aria-label="Effacer la recherche">✕</button>`;
  $('#top-find').hidden = !detail;
  $('#top-more').hidden = !(detail && $('.view:not([hidden]) details.manage'));
  const q = $('#q');
  if (q && document.activeElement !== q && q.value !== ui.search) q.value = ui.search;
  syncClear();
  $('#q').placeholder = route.kind === 'serieslist' ? 'Nom de série, ou série + n°' : route.kind === 'buy' ? (wide() ? 'Filtrer la liste' : 'Filtrer la liste') : wide() ? 'Titre, série, ISBN…' : 'Titre, série + n°, auteur ou ISBN';
}

function syncClear() {
  const q = $('#q');
  $('.search-clear').hidden = !q.value;
  $('.search-cancel').hidden = !(narrow() && (q.value || document.activeElement === q));
}

/** Un seul champ de recherche : dans la barre latérale à partir de 1024 px, sinon dans la barre du haut. */
function mountSearch() {
  const box = $('#search-box');
  const target = wide() ? $('.side-search') : $('#top-search');
  if (box.parentElement !== target) target.append(box);
  // Voyant de synchro : dans la barre latérale, sinon dans la barre du haut (jamais sur un onglet).
  const pill = $('#nav-sync');
  const home = wide() ? $('.tabbar') : $('#apptop');
  if (pill.parentElement !== home) home.append(pill);
}

/**
 * Frappe dans la recherche. Une seule lettre ne change pas l'accueil (la recherche commence à deux) : l'adresse suit,
 * sans rien redessiner. Sinon le rendu attend une pause de frappe de 80 ms : chaque touche reste immédiate, et la
 * liste n'est dessinée qu'une fois pour un mot tapé d'un trait (web.dev, INP).
 */
let searchTimer = null;
function onSearchInput() {
  const q = $('#q');
  const wasSearching = ui.search.trim().length >= 2;
  ui.search = q.value;
  syncClear();
  if (route.kind === 'home' && !wasSearching && ui.search.trim().length < 2 && !searchTimer) {
    history.replaceState(null, '', listHash('home'));
    if (visited.length) visited[visited.length - 1] = location.hash;
    return;
  }
  clearTimeout(searchTimer);
  searchTimer = setTimeout(applySearch, 80);
}

/** Rendu en attente de la recherche, tout de suite (Entrée, Échap, ↓ : ils agissent sur les résultats à jour). */
function flushSearch() {
  if (!searchTimer) return;
  clearTimeout(searchTimer);
  applySearch();
}

function applySearch() {
  searchTimer = null;
  if (route.kind === 'serieslist') return goto(listHash('serieslist'), { replace: true });
  if (route.kind === 'home') return goto(listHash('home'), { replace: true });
  // À acheter : la recherche filtre la liste sur place (on reste dans l'onglet, en boutique).
  if (route.kind === 'buy') {
    ui.buySearch = ui.search;
    history.replaceState(null, '', buyHash());
    if (visited.length) visited[visited.length - 1] = location.hash;
    return renderBuy();
  }
  // Ailleurs : les résultats s'ouvrent dans la Bibliothèque (une entrée d'historique, puis on remplace).
  goto(listHash('home'));
}

function clearSearch(focus = true) {
  clearTimeout(searchTimer);
  searchTimer = null;
  ui.search = '';
  $('#q').value = '';
  syncClear();
  if (route.kind === 'home' || route.kind === 'serieslist') goto(listHash(route.kind), { replace: true });
  else if (route.kind === 'buy') onSearchInput();
  else renderTop();
  if (focus) $('#q').focus();
}

function openSeries(seriesId, entryId = null) {
  focusEntry = entryId;
  goto(`#serie/${encodeURIComponent(seriesId)}`);
}

function openUniverse(name) {
  goto(`#univers/${encodeURIComponent(name)}`);
}

function openBook(editionId, task = null) {
  ui.task = task;
  goto(`#livre/${encodeURIComponent(editionId)}`);
}

/** Fil d'Ariane de la page : affiché dans la barre du haut (renderTop), plus dans la page. */
function crumbs(parts) {
  topCrumbs = parts;
  return '';
}

/** Fond flouté de la couverture, signature de caliBlur. */
function backdrop(ed) {
  const src = cat.coverOf(ed);
  return src ? `<div class="backdrop" aria-hidden="true"><img alt="" src="/vignettes/${encodeURIComponent(src.cover_path)}"></div>` : '';
}

// --- Composants partagés ---

const LEGEND = {
  possede: '<i class="lg st-possede"></i>dans la bibliothèque',
  integrale: '<i class="lg st-integrale"></i>en intégrale',
  manque: '<i class="lg st-manque"></i>manque',
  inconnu: '<i class="lg st-inconnu"></i>inconnu du catalogue',
  a_paraitre: '<i class="lg st-a-paraitre"></i>à paraître',
  attente: '<i class="lg st-attente"></i>en attente de l’intégrale',
  doute: '<i class="lg st-doute">?</i>à vérifier (intégrale)',
  coche: '<i class="lg st-coche">+</i>coché, sera ajouté',
};

/** Légende des états d'un tome, seulement ceux présents. */
function legend(states) {
  const keys = Object.keys(LEGEND).filter((k) => states.has(k));
  return keys.length ? `<div class="legend">${keys.map((k) => `<span>${LEGEND[k]}</span>`).join('')}</div>` : '';
}

/** Classe d'état d'une tuile de série. */
function stClass(t) {
  if (t.state === 'possede') return t.inIntegrale && !t.single ? 'st-integrale' : 'st-possede';
  return t.state === 'a_paraitre' ? 'st-a-paraitre' : t.state === 'attente' ? 'st-attente' : 'st-manque';
}
const ST_KEY = { 'st-possede': 'possede', 'st-integrale': 'integrale', 'st-manque': 'manque', 'st-a-paraitre': 'a_paraitre', 'st-attente': 'attente', 'st-inconnu': 'inconnu' };

/** Carte verdict : la réponse à « est-ce qu'on l'a ? », la même partout (recherche, séries, scanner). */
function verdictCard(v, a = null) {
  if (!v) {
    if (a?.kind === 'tome' && a.seriesHit) {
      return `<div class="vcard st-inconnu"><span class="vc-i">?</span><span class="vc-t"><b>Le tome ${h(a.number)} ${h(de(a.seriesHit.name))} n’est pas au catalogue</b><span class="sub">Pas dans la bibliothèque, et inconnu de la liste des tomes parus.</span></span></div>`;
    }
    return '';
  }
  // Filtre de propriétaire : le foyer l'a, mais pas la personne filtrée (jamais un faux « pas dans la bibliothèque »).
  if (v.kind === 'hidden') {
    return `<div class="vcard st-autre"><span class="vc-i" aria-hidden="true">✓</span><span class="vc-t"><b>Pas chez ${h(v.who)} · ${v.n} chez ${h(v.others)}</b><span class="sub">Le filtre « ${h(v.who)} » masque ces livres.</span></span><button class="btn small" data-clear-filters>Voir tout</button></div>`;
  }
  const s = v.series;
  const e = v.entry;
  const span = v.edition && s ? numbersIn(v.edition.id, s.id) : '';
  const tome = e && s ? (/[-,]/.test(span) && !v.viaIntegrale ? `${s.name} · Intégrale ${span}` : `${s.name} T.${e.number ?? ''}`) : v.edition?.title ?? '';
  const owners = [...new Set((v.copies ?? []).map((c) => c.owner))];
  const chez = owners.length ? ` · chez ${owners.map(ownerName).join(', ')}` : '';
  let cls = 'st-inconnu';
  let icon = '?';
  let title = 'Pas dans la bibliothèque';
  let sub = v.edition ? h(displayTitle(v.edition)) : v.isbn ? `${codeName(v.isbn)} ${h(v.isbn)}` : '';
  if (v.kind === 'owned') {
    cls = v.viaIntegrale ? 'st-integrale' : 'st-possede';
    icon = '✓';
    // « Vous l'avez » seulement si c'est le vôtre ; sinon qui l'a (le foyer l'a, pas vous).
    title = !me || owners.includes(me) ? `Vous l’avez · ${tome}${chez}` : `${owners.map(ownerName).join(', ')} l’${owners.length > 1 ? 'ont' : 'a'} · ${tome}`;
    if (v.viaIntegrale) title += ` · dans l’intégrale ${numbersIn(v.edition.id, s.id)}`;
    sub = v.viaIntegrale ? `dans « ${h(displayTitle(v.edition))} »` : /[-,]/.test(span) ? h(displayTitle(v.edition)) : e && s && entryTitle(e) ? h(entryTitle(e)) : e ? '' : h(v.edition?.title ?? '');
  } else if (v.kind === 'owned_other') {
    cls = 'st-autre';
    icon = '✓';
    title = `Vous l’avez dans une autre édition${chez}`;
    sub = h(tome);
  } else if (v.kind === 'missing' && v.doubt) {
    // Une intégrale non rangée le contient peut-être : surtout pas « il vous manque ».
    cls = 'st-doute';
    icon = '?';
    title = v.doubt.probable
      ? `Sans doute dans votre intégrale « ${v.doubt.ed?.title ?? ''} »`
      : `Peut-être dans « ${v.doubt.ed?.title ?? ''} » (livre sans numéro)`;
    sub = `${h(tome)} · vérifiez avant d’acheter : tomes de l’intégrale à préciser`;
  } else if (v.kind === 'missing') {
    cls = 'st-manque';
    icon = '!';
    title = e && s && !e.out_of_numbering ? `Il vous manque le T.${e.number} ${de(s.name)}` : 'Pas dans la bibliothèque';
    // Le titre du tome, puis ce qu'il coûte aujourd'hui (pas le prix éditeur d'une édition de 2004).
    const b = s ? tomeBudget(v.edition, s.id) : null;
    const tt = e && s ? entryTitle(e, s) : '';
    sub = onlyOldEdition(v.edition)
      ? [tt && h(tt), h(oldEditionNote(v.edition))].filter(Boolean).join(' · ')
      : [tt && h(tt), b ? `${b.est ? '≈ ' : ''}${euros(b.cents)}${b.est ? ' (estimé)' : ''}` : priceLine(v.edition, { ean: false })].filter(Boolean).join(' · ');
  } else if (v.kind === 'upcoming') {
    cls = 'st-a-paraitre';
    icon = '◌';
    title = `${tome} : pas encore paru`;
    sub = e?.published ? `Annoncé · ${releaseText(e.published)}` : '';
  } else if (v.kind === 'waiting') {
    cls = 'st-attente';
    icon = '◌';
    title = `${tome} : en attente de l’intégrale`;
    sub = 'Série collectionnée en intégrales';
  } else if (v.kind === 'invalid') return '';
  const target = v.edition?.id;
  return `<button class="vcard ${cls}" ${target ? `data-edition="${h(target)}"` : 'disabled'}>${v.edition ? cover(v.edition, 'small') : ''}<span class="vc-i" aria-hidden="true">${icon}</span><span class="vc-t"><b>${h(title)}</b>${sub ? `<span class="sub">${sub}</span>` : ''}</span>${target ? '<span class="vc-go" aria-hidden="true">›</span>' : ''}</button>`;
}

/** Résumé d'une série (accueil, cartes) : formulé par seriesState() ; court sur les étagères et les cartes. */
function seriesSummary(seriesId, short = false) {
  const st = cat.seriesState(seriesId);
  return `<span class="tone-${st.tone}">${h(short ? st.short : st.label)}</span>`;
}

/** Filtres de la bibliothèque, aussi appliqués aux livres possédés trouvés par la recherche. */
function keep(c, ed) {
  if (ui.owner && c.owner !== ui.owner) return false;
  if (ui.status === 'prete' ? !cat.loans.has(c.id) : ui.status === 'non_verifie' ? c.edition_verified : ui.status && c.status !== ui.status) return false;
  if (ui.type && ed.book_type !== ui.type) return false;
  // « Lus » de la personne filtrée (les lectures de Bob avec le filtre Bob), sinon de soi.
  if (ui.lu && !readFilter(ed)) return false;
  return true;
}
const filtered = () => !!(ui.type || ui.owner || ui.status || ui.lu);

// --- Bibliothèque ---

function libraryItems() {
  const byEdition = new Map();
  for (const c of cat.copies) {
    const ed = cat.editions.get(c.edition_id);
    if (!keep(c, ed)) continue;
    const it = byEdition.get(ed.id) ?? byEdition.set(ed.id, { ed, copies: [], added: 0 }).get(ed.id);
    it.copies.push(c);
    it.added = Math.max(it.added, c.created_at ?? 0);
  }
  const items = [...byEdition.values()].map((x) => ({ ...x, entry: cat.entriesOf(x.ed.id).find((e) => !e.out_of_numbering) ?? cat.entriesOf(x.ed.id)[0] ?? null }));
  const seriesName = (x) => (x.entry ? cat.series.get(x.entry.series_id)?.name : x.ed.title);
  // Tri par titre sans les articles ; les livres sans auteur en dernier (hors de normalize, qui l'effacerait).
  const noArticle = (t) => normalize(t).replace(/^(le|la|les|l|the|un|une) /, '');
  const keys = {
    serie: (x) => [normalize(seriesName(x)), x.entry?.out_of_numbering ? 1 : 0, x.entry?.sort_key ?? 0, normalize(x.ed.title)],
    titre: (x) => [noArticle(x.ed.title)],
    // Par nom de famille du scénariste (le premier de credits()) : un livre confirmé ne change plus de place.
    auteur: (x) => [cat.credits(x.ed.id)[0] ? surname(cat.credits(x.ed.id)[0].name) : '￿', normalize(seriesName(x)), x.entry?.sort_key ?? 0],
    recent: (x) => [-x.added, normalize(seriesName(x)), x.entry?.sort_key ?? 0],
  };
  const key = keys[ui.sort] ?? keys.serie;
  return items
    .map((x) => ({ x, k: key(x) }))
    .sort((a, b) => {
      for (let i = 0; i < a.k.length; i++) if (a.k[i] !== b.k[i]) return a.k[i] < b.k[i] ? -1 : 1;
      return 0;
    })
    .map(({ x }) => x);
}

const SORTS = { serie: 'Par série', titre: 'Par titre', auteur: 'Par auteur', recent: 'Récents' };
const FILTERS = {
  type: { label: 'Type', all: 'Tous les types', opts: () => Object.entries(TYPES).filter(([k]) => cat.copies.some((c) => cat.editions.get(c.edition_id)?.book_type === k)) },
  owner: { label: 'Propriétaire', all: 'Tous les propriétaires', opts: () => [...users.map((u) => [u.name, ownerName(u.name)]), ['commun', 'Commun']] },
  status: { label: 'Statut', all: 'Tous statuts', opts: () => [...Object.entries(STATUS), ['non_verifie', 'Sans code-barre'], ['prete', 'Prêtés']] },
  lu: {
    label: 'Lecture',
    all: 'Lus ou pas',
    // Les années de lecture de la personne affichée : « Lus en 2026 » retrouve « ce que j'ai lu cet été ».
    opts: () => {
      const who = readerShown();
      const years = new Set();
      for (const m of cat.reads.values()) { const r = m.get(who); if (r?.read_at) years.add(new Date(r.read_at).getFullYear()); }
      return [['lu', 'Lus'], ['non_lu', 'Pas lus'], ['ailleurs', 'Lus, pas à nous'], ['en_cours', 'En cours'], ['a_lire', 'À lire'], ...[...years].sort((a, b) => b - a).map((y) => [`an-${y}`, `Lus en ${y}`])];
    },
  },
};
/** La personne dont on regarde les lectures : celle du filtre « Mes livres », sinon soi. */
const readerShown = () => (ui.owner && ui.owner !== 'commun' ? ui.owner : me);
function readFilter(ed) {
  const who = readerShown();
  const r = cat.readOf(ed.id, who);
  if (ui.lu === 'lu') return !!r;
  if (ui.lu === 'non_lu') return !r;
  if (ui.lu === 'en_cours' || ui.lu === 'a_lire') return !r && cat.readingOf(ed.id, who) === ui.lu;
  if (ui.lu.startsWith('an-')) return !!r?.read_at && new Date(r.read_at).getFullYear() === Number(ui.lu.slice(3));
  return true;
}
const filterLabel = (k) => FILTERS[k].opts().find(([v]) => v === ui[k])?.[1] ?? ui[k];

function setFilter(k, v) {
  ui[k] = v;
  if (k === 'owner') {
    prefs.owner = v;
    savePrefs();
  }
  goto(listHash('home'), { replace: true });
}

function renderLibrary() {
  const el = $('#view-library');
  if (!el.firstChild) {
    el.innerHTML = `
      <div id="lib-home">
        <div id="lib-todo"></div>
        <div class="toolbar"><span class="count" id="lib-count"></span>
          <div class="tools">
            <div class="seg who-seg" id="f-who" role="group" aria-label="Livres affichés" hidden><button data-who="me">Mes livres</button><button data-who="">Tout le foyer</button></div>
            <label class="sort-sel"><svg class="ico" aria-hidden="true" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h13M3 12h9M3 18h5M18 9v11M15 17l3 3 3-3"/></svg><select id="f-sort" aria-label="Tri">${Object.entries(SORTS).map(([k, l]) => `<option value="${k}">${l}</option>`).join('')}</select></label>
            ${Object.entries(FILTERS).map(([k, f]) => `<select id="f-${k}" class="wide-only" aria-label="${f.label}"></select>`).join('')}
            <button class="fbtn narrow-only" id="f-open">Filtres</button>
            <div class="seg" id="f-vue" role="group" aria-label="Affichage"><button data-vue="etageres">Étagères</button><button data-vue="grille">Grille</button></div>
          </div></div>
        <div id="lib-chips" class="fchips"></div>
        <div id="lib-results"></div>
      </div>
      <div id="lib-page" hidden></div>`;
    $('#f-sort').onchange = (e) => {
      ui.sort = prefs.sort = e.target.value;
      savePrefs();
      goto(listHash('home'), { replace: true });
    };
    for (const k of Object.keys(FILTERS)) $(`#f-${k}`).onchange = (e) => setFilter(k, e.target.value);
    $('#f-open').onclick = openFilterSheet;
    $('#f-who').onclick = (e) => {
      const b = e.target.closest('[data-who]');
      if (b) setFilter('owner', b.dataset.who === 'me' ? me : '');
    };
    $('#f-vue').onclick = (e) => {
      const b = e.target.closest('[data-vue]');
      if (!b) return;
      ui.vue = prefs.vue = b.dataset.vue;
      savePrefs();
      goto(listHash('home'), { replace: true });
    };
    el.onclick = onLibraryClick;
  }
  const home = route.kind === 'home';
  $('#lib-home').hidden = !home;
  $('#lib-page').hidden = home;
  if (route.kind === 'series') renderSeriesPage(route.id);
  else if (route.kind === 'universe') renderUniversePage(route.id);
  else if (route.kind === 'book') renderBookPage(route.id);
  else renderLibraryResults();
}

function onLibraryClick(e) {
  const nav = e.target.closest('[data-nav]');
  if (nav) return goto(nav.dataset.nav === 'library' ? listHash('home') : nav.dataset.nav === 'series' ? listHash('serieslist') : ROOTS[nav.dataset.nav]);
  const sn = e.target.closest('.strip-nav');
  if (sn) {
    const strip = $('.strip', sn.closest('.shelf'));
    return strip.scrollBy({ left: (sn.classList.contains('prev') ? -1 : 1) * (strip.clientWidth - 128), behavior: smooth() });
  }
  const chipX = e.target.closest('[data-unfilter]');
  if (chipX) return setFilter(chipX.dataset.unfilter, '');
  if (e.target.closest('[data-clear-filters]')) {
    ui.type = ui.owner = ui.status = ui.lu = '';
    prefs.owner = '';
    savePrefs();
    return goto(listHash('home'), { replace: true });
  }
  const todo = e.target.closest('[data-todo]')?.dataset.todo;
  if (todo === 'hide') {
    const t = todoCounts();
    prefs.todoHiddenAt = t.unverified + t.unplaced;
    delete prefs.todoHiddenUntil; // ancienne règle (« jusqu'à demain »)
    savePrefs();
    return renderLibraryResults();
  }
  if (todo === 'go') return todoCounts().unverified ? openConfirmSheet() : openUnplacedSheet(unplacedBooks().filter(({ ed }) => !me || cat.copiesOf(ed.id).some((c) => c.owner === me)));
  const la = e.target.closest('[data-a]')?.dataset.a;
  if (la === 'in-series') return goto(listHash('serieslist'));
  if (la === 'add-code' || la === 'wish-code' || la === 'wish-code-for') {
    const v = cat.verdict(ui.search.trim().replace(/[\s-]/g, ''));
    if (la === 'add-code') return openAddForm(v);
    return (async () => {
      const who = la === 'wish-code' ? me : await pickPerson('Envie de qui ?');
      if (who) await wishByIsbn(v.isbn, who);
    })();
  }
  if (la === 'online') return searchOnlineInto($('#lib-online'), ui.search.trim());
  const ow = e.target.closest('[data-owish]')?.dataset.owish;
  if (ow) return wishByIsbn(ow);
  const owf = e.target.closest('[data-owish-for]')?.dataset.owishFor;
  if (owf) return pickPerson('Envie de qui ?').then((who) => who && wishByIsbn(owf, who));
  const oinfo = !e.target.closest('button') && e.target.closest('[data-oinfo]')?.dataset.oinfo;
  if (oinfo) return openOnlineInfo(oinfo);
  const ord = e.target.closest('[data-oread]')?.dataset.oread;
  if (ord) return openReadElsewhere(cat.byIsbn.get(ord) ? { ed: cat.byIsbn.get(ord) } : { isbn: ord, title: onlineTitle(ord) }, () => renderLibrary());
  const oa = e.target.closest('[data-oadd]')?.dataset.oadd;
  if (oa) return cat.byIsbn.get(oa) && cat.copiesOf(cat.byIsbn.get(oa).id).length ? openBook(cat.byIsbn.get(oa).id) : openAddForm(cat.verdict(oa), { title: onlineTitle(oa) });
  if (la === 'scan') return onTab('scan');
  if (e.target.closest('#lib-login')) return sync.login();
  const uni = e.target.closest('[data-universe]');
  if (uni) return openUniverse(uni.dataset.universe);
  const tile = e.target.closest('[data-tile]');
  if (tile) return openTile(tile.dataset.tile);
  const open = e.target.closest('[data-open]');
  if (open) return openBook(open.dataset.open);
  const card = e.target.closest('[data-edition]');
  if (card) return openBook(card.dataset.edition);
  const ser = e.target.closest('[data-series]');
  if (ser) openSeries(ser.dataset.series, ser.dataset.entry);
}

/** Feuille des filtres (téléphone) : trois groupes de puces. */
function openFilterSheet() {
  const draw = () =>
    `<h2>Filtres</h2>${Object.entries(FILTERS)
      .map(([k, f]) => `<h3 class="cap">${f.label}</h3><div class="chips-pick">${[['', f.all], ...f.opts()].map(([v, l]) => `<button class="pick ${ui[k] === v ? 'on' : ''}" data-fk="${k}" data-fv="${h(v)}" aria-pressed="${ui[k] === v}">${h(l)}</button>`).join('')}</div>`)
      .join('')}<div class="actions"><button class="btn" data-a="clear">Effacer les filtres</button><button class="btn primary" data-a="done">Voir ${libraryItems().length} livres</button></div>`;
  openSheet(draw());
  $('#sheet').onclick = (e) => {
    const p = e.target.closest('[data-fk]');
    if (p) {
      ui[p.dataset.fk] = p.dataset.fv;
      if (p.dataset.fk === 'owner') {
        prefs.owner = ui.owner;
        savePrefs();
      }
      history.replaceState(null, '', listHash('home'));
      $('#sheet').innerHTML = $('#sheet').innerHTML.replace(/<h2[\s\S]*$/, () => draw());
      renderPending = true;
      return;
    }
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (a === 'clear') {
      ui.type = ui.owner = ui.status = ui.lu = '';
      prefs.owner = '';
      savePrefs();
      history.replaceState(null, '', listHash('home'));
      $('#sheet').innerHTML = $('#sheet').innerHTML.replace(/<h2[\s\S]*$/, () => draw());
      renderPending = true;
    }
    if (a === 'done') closeSheet();
  };
}

/** Livres du foyer dont l'édition reste à confirmer (importés) ou qui ne sont pas rangés dans leur série. */
function todoCounts(owner = me) {
  const unverified = cat.copies.filter((c) => !c.edition_verified && (!owner || c.owner === owner)).length;
  const unplaced = unplacedBooks().filter(({ ed }) => cat.copiesOf(ed.id).some((c) => !owner || c.owner === owner)).length;
  return { unverified, unplaced };
}

function renderLibraryResults() {
  const out = $('#lib-results');
  const count = $('#lib-count');
  const searching = ui.search.trim().length >= 2;
  // Barre d'outils : valeurs, filtres actifs, bouton Filtres (n) sous 700 px.
  // Valeur inconnue venue d'une adresse (#/?owner=bob) : ignorée.
  for (const k of Object.keys(FILTERS)) if (ui[k] && cat.copies.length && !FILTERS[k].opts().some(([v]) => v === ui[k])) ui[k] = '';
  if (!SORTS[ui.sort]) ui.sort = 'serie';
  $('#f-sort').value = ui.sort;
  for (const [k, f] of Object.entries(FILTERS)) {
    const sel = $(`#f-${k}`);
    sel.innerHTML = `<option value="">${f.all}</option>${f.opts().map(([v, l]) => `<option value="${h(v)}">${h(l)}</option>`).join('')}`;
    sel.value = ui[k];
    sel.classList.toggle('active', !!ui[k]);
  }
  // « Mes livres / Tout le foyer » : le filtre de propriétaire le plus courant, à un toucher. Quand il le montre
  // déjà (« Mes livres »), ni pastille ni compte de filtres en plus : un seul endroit pour un même réglage.
  const who = $('#f-who');
  // Pendant le premier téléchargement, sa place est gardée (invisible) : un foyer à plusieurs, le cas courant, ne
  // voit pas la barre d'outils grandir d'une ligne à l'arrivée du catalogue (CLS).
  const waiting = catState() === 'loading';
  who.hidden = !waiting && (!me || !sharedHousehold());
  who.classList.toggle('reserved', waiting);
  const ownerInSeg = !who.hidden && ui.owner === me;
  const shownFilters = ['type', 'owner', 'status', 'lu'].filter((k) => ui[k] && !(k === 'owner' && ownerInSeg));
  const nActive = shownFilters.length;
  for (const b of $$('button', who)) {
    const on = b.dataset.who === 'me' ? ui.owner === me : !ui.owner;
    b.classList.toggle('on', on);
    b.setAttribute('aria-pressed', on);
  }
  $('#f-open').textContent = nActive ? `Filtres (${nActive})` : 'Filtres';
  $('#f-open').classList.toggle('active', !!nActive);
  // Pendant une recherche : pas d'outils (un filtre actif est rappelé par une note au-dessus des résultats).
  $('#lib-home .toolbar').hidden = searching;
  $('#lib-chips').hidden = searching;
  $('#f-vue').hidden = ui.sort !== 'serie';
  for (const b of $$('#f-vue button')) b.classList.toggle('on', b.dataset.vue === ui.vue);
  $('#lib-chips').innerHTML = shownFilters
    .map((k) => `<button class="fchip" data-unfilter="${k}" aria-label="Retirer le filtre ${h(filterLabel(k))}">${h(filterLabel(k))} <span aria-hidden="true">✕</span></button>`)
    .join('');
  // Bandeau « À faire » : seulement pour qui a des livres à confirmer ou à ranger.
  const todo = todoCounts();
  // Masqué : il ne revient que si le nombre de tâches augmente (nouveaux imports), pas chaque matin.
  const nTodo = todo.unverified + todo.unplaced;
  // Le seuil suit les tâches faites : après 60 confirmations puis 30 imports, le bandeau revient.
  if (loaded && cat.copies.length && prefs.todoHiddenAt != null && nTodo < prefs.todoHiddenAt) {
    prefs.todoHiddenAt = nTodo;
    savePrefs();
  }
  const showTodo = !searching && nTodo && !(prefs.todoHiddenAt != null && nTodo <= prefs.todoHiddenAt);
  $('#lib-todo').innerHTML = showTodo
    ? `<div class="todo-band"><span>${[todo.unverified && `<b>${todo.unverified}</b> livre${todo.unverified > 1 ? 's' : ''} à confirmer`, todo.unplaced && `<b>${todo.unplaced}</b> sans numéro de tome`].filter(Boolean).join(' · ')}</span><button class="btn small" data-todo="go">${todo.unverified ? 'Confirmer par étagère' : 'Préciser'}</button><button class="icon-x" data-todo="hide" aria-label="Masquer (revient s’il y a du nouveau)" title="Masquer (revient s’il y a du nouveau)">✕</button></div>`
    : '';

  // Premier téléchargement pas fini : la recherche attend le catalogue (sinon « aucun livre », faux).
  const state = catState();
  if (state === 'loading') out.setAttribute('aria-busy', 'true');
  else out.removeAttribute('aria-busy');
  if (searching && state === 'ready') return renderSearchResults(out, count);

  if (state === 'login') {
    // Rien sur cet appareil et pas de session : la page de connexion directement (une fois par ouverture).
    if (!sessionStorage.getItem('tranche.loginTried')) {
      sessionStorage.setItem('tranche.loginTried', '1');
      return sync.login();
    }
    count.textContent = '';
    out.innerHTML = `<p class="empty">Connectez-vous pour télécharger le catalogue.</p><div class="actions" style="justify-content:center"><button class="btn primary" id="lib-login">Se connecter</button></div>`;
    return;
  }
  // Premier lancement : la première synchro a échoué (réseau, VPN) → on le dit, avec un bouton pour réessayer.
  if (state === 'failed') {
    count.textContent = '';
    out.innerHTML = `<div class="empty"><p>Impossible de télécharger le catalogue : le serveur ne répond pas (pas de réseau, ou VPN coupé).</p><p class="sub">Une fois téléchargé, il reste utilisable sans réseau.</p><div class="actions" style="justify-content:center"><button class="btn primary" id="lib-retry">Réessayer</button></div></div>`;
    $('#lib-retry').onclick = () => sync.sync();
    return;
  }
  if (state === 'loading') {
    count.textContent = '';
    out.innerHTML = (searching ? `<p class="empty" role="status">Téléchargement du catalogue… La réponse à «\u00a0${h(ui.search.trim())}\u00a0» s’affichera dès qu’il sera là.</p>` : '') + [1, 2].map(() => `<section class="shelf"><div class="shelf-h"><span class="skeleton sk-title"></span></div><div class="strip">${'<span class="skeleton sk-card"></span>'.repeat(8)}</div></section>`).join('');
    return;
  }
  // Bibliothèque vide (nouvelle installation, foyer qui commence) : comment démarrer, plutôt qu'une page blanche.
  if (!cat.copies.length) {
    count.textContent = '';
    // Rien à trier ni à filtrer encore : pas de barre d'outils au-dessus de l'accueil.
    $('#lib-home .toolbar').hidden = true;
    out.innerHTML = `<section class="welcome panel"><h2>Bienvenue dans Tranche</h2>
      <ol>
        <li><b>Rangez une étagère</b> : Scanner → <b>Inventaire</b>, puis passez les codes-barres au dos des livres, l’un après l’autre. Chaque bip enregistre le livre ; un lecteur USB (douchette) marche aussi sur ordinateur.</li>
        <li>Chaque livre arrive avec sa fiche (titre, auteurs, couverture) et sa série : Tranche sait alors quels tomes vous manquent.</li>
        <li>En librairie : Scanner → <b>Vérifier</b> dit tout de suite si vous l’avez déjà, dans quelle édition, et ce qui manque à la série.</li>
      </ol>
      ${canEdit() ? '<div class="actions"><button class="btn primary" id="welcome-scan">Commencer l’inventaire</button><button class="btn" id="welcome-add">Ajouter un livre sans code-barre</button></div>' : ''}</section>`;
    $('#welcome-scan')?.addEventListener('click', () => { onTab('scan'); setMode('inventaire'); });
    $('#welcome-add')?.addEventListener('click', () => openAddForm({ kind: 'unknown', isbn: '', noIsbn: true }));
    return;
  }
  const items = libraryItems();
  const nSeries = new Set(items.map((x) => x.entry?.series_id).filter(Boolean)).size;
  count.textContent = `${items.length} livre${items.length > 1 ? 's' : ''} · ${nSeries} série${nSeries > 1 ? 's' : ''}`;
  if (!items.length) {
    const what = [ui.status && `« ${filterLabel('status')} »`, ui.type && `de type ${filterLabel('type')}`].filter(Boolean).join(' ');
    out.innerHTML = `<p class="empty">Aucun livre ${what || 'avec ces filtres'}${ui.owner ? ` chez ${h(filterLabel('owner'))}` : ''}.</p>
      <div class="actions" style="justify-content:center">${$('#lib-chips').innerHTML}<button class="btn" data-clear-filters>Effacer les filtres</button></div>`;
    return;
  }
  const first = Math.min(...cat.copies.map((c) => c.created_at ?? Infinity));
  const recent = items.filter((x) => x.added > first + 3600e3).sort((a, b) => b.added - a.added).slice(0, 14);
  $('#f-sort option[value=recent]').hidden = !recent.length;
  const shelfOf = (title, list, attrs = '', more = '') => `<section class="shelf"${attrs}><div class="shelf-h">${title}${more}</div>
      <div class="strip-wrap"><button class="strip-nav prev" aria-label="Précédents" tabindex="-1">‹</button><div class="strip"${attrs.replace('data-sid', 'data-strip')}>${list}</div><button class="strip-nav next" aria-label="Suivants" tabindex="-1">›</button></div></section>`;
  // Le seul filtre « mes livres » garde l'accueil (nouveautés, ajouts récents) ; les autres filtres non.
  const onlyOwner = !(ui.type || ui.status || ui.lu);
  const fresh = onlyOwner ? freshForMe() : [];
  const cont = onlyOwner ? continueForMe() : [];
  const recentShelf = (fresh.length
    ? shelfOf('<h2>Le nouveau tome de votre série est sorti</h2>', fresh.map(({ entry, ed, s, integ, before }) => card({
      attrs: ed ? `data-edition="${h(ed.id)}"` : `data-series="${h(s.id)}" data-entry="${h(entry.id)}"`, cls: 'fresh',
      cov: ed ? cover(ed) : placeholder(entryTitle(entry, s) || `Tome ${entry.number}`, s.name, entry.number, entry.id),
      pills: '<span class="pill new">Nouveau</span>',
      title: integ ? displayTitle(ed) : entryTitle(entry, s) || ed?.title || `Tome ${entry.number}`,
      sub: h(integ ? `${s.name} · Intégrale${numbersIn(ed.id, s.id) ? ` ${numbersIn(ed.id, s.id)}` : ''}` : `${s.name} · T.${entry.number}${before ? ` · il manque aussi ${before} tome${before > 1 ? 's' : ''} avant` : ''}`),
    })).join(''))
    : '') + (cont.length
    ? shelfOf('<h2>Continuer</h2>', cont.map(({ ed, why }) => bookCard({ ed, entry: cat.entriesOf(ed.id).find((e) => !e.out_of_numbering) ?? cat.entriesOf(ed.id)[0] ?? null, copies: cat.copiesOf(ed.id) }, '', why)).join(''))
    : '') + (recent.length >= 4 && onlyOwner && ui.sort !== 'recent'
    ? shelfOf('<h2>Ajoutés récemment</h2>', recent.map((x) => bookCard(x)).join(''))
    : '');
  // Lus mais pas à nous (empruntés, de la bibliothèque) : ils n'ont pas d'exemplaire, la liste vient des lectures.
  if (ui.lu === 'ailleurs') {
    const who = readerShown();
    const list = [...cat.reads].map(([id, m]) => ({ ed: cat.editions.get(id), m: m.get(who) }))
      .filter(({ ed, m }) => ed && m && !cat.copiesOf(ed.id).length)
      .sort((a, b) => (b.m.read_at || 0) - (a.m.read_at || 0));
    count.textContent = `${list.length} livre${list.length > 1 ? 's' : ''}`;
    out.innerHTML = list.length
      ? `<div class="grid">${list.map(({ ed }) => bookCard({ ed, copies: [], entry: cat.entriesOf(ed.id).find((e) => !e.out_of_numbering) ?? cat.entriesOf(ed.id)[0] ?? null }, '', cat.readMark(ed.id, who)?.source || 'Lu ailleurs')).join('')}</div>`
      : '<p class="empty">Aucun livre lu ailleurs pour l’instant. Au scan ou sur la fiche d’un livre qui n’est pas à vous : « Je l’ai lu ».</p>';
    return afterShelves();
  }
  // Filtre de lecture (lus, lus en 2025, en cours, à lire) : les livres eux-mêmes, du plus récemment lu, jamais une
  // carte de série (on cherche « ce que j'ai lu cet été », pas la série).
  if (ui.lu && ui.lu !== 'non_lu') {
    const who = readerShown();
    const when = (x) => cat.readOf(x.ed.id, who)?.read_at ?? cat.readings.get(x.ed.id)?.get(who)?.updated_at ?? 0;
    out.innerHTML = `<div class="grid">${[...items].sort((a, b) => when(b) - when(a)).map((x) => bookCard(x)).join('')}</div>`;
    return afterShelves();
  }
  if (ui.sort !== 'serie') {
    out.innerHTML = `${recentShelf}<div class="grid">${items.map((x) => bookCard(x)).join('')}</div>`;
    return afterShelves();
  }
  // Par série : une étagère par série d'au moins 3 livres (façon Komga) ; le reste en grille.
  const groups = new Map();
  const loose = [];
  for (const it of items) {
    const sid = it.entry?.series_id;
    if (!sid || !cat.series.get(sid)) loose.push(it);
    else (groups.get(sid) ?? groups.set(sid, []).get(sid)).push(it);
  }
  if (ui.vue === 'grille') {
    out.innerHTML = `${recentShelf}<h2 class="sec pad">Séries <span class="sub">${groups.size}</span></h2><div class="grid">${[...groups.keys()].map((sid) => seriesCard(cat.series.get(sid))).join('')}</div>
      ${loose.length ? `<h2 class="sec pad">Livres seuls <span class="sub">${loose.length}</span></h2><div class="grid">${loose.map((x) => bookCard(x)).join('')}</div>` : ''}`;
    return afterShelves();
  }
  // Taille d'une série : ses livres dans toute la bibliothèque, pas ceux qui passent les filtres. Sinon un filtre
  // envoie Astérix parmi les petites séries.
  const size = new Map();
  for (const sid of groups.keys()) size.set(sid, new Set(cat.copies.filter((c) => cat.entriesOf(c.edition_id).some((e) => e.series_id === sid)).map((c) => c.edition_id)).size);
  // Une petite série d'un univers bien fourni (Le Chant et l'Épée près de Drizzt) a son étagère elle aussi.
  const uni = new Map();
  for (const sid of groups.keys()) {
    const u = cat.series.get(sid).universe?.trim();
    if (u) uni.set(u, (uni.get(u) ?? 0) + size.get(sid));
  }
  const shelfed = (sid) => size.get(sid) >= 3 || (uni.get(cat.series.get(sid).universe?.trim()) ?? 0) >= 3;
  const big = [...groups].filter(([sid]) => shelfed(sid));
  const small = [...groups].filter(([sid]) => !shelfed(sid));
  const shelves = big.map(([sid, list]) => {
    const se = cat.series.get(sid);
    return shelfOf(
      `<h2 class="shelf-t"><button class="shelf-title" data-series="${h(sid)}"><span class="shelf-name">${h(se.name)}</span><span class="sub">${seriesSummary(sid, true)}</span></button></h2>`,
      list.map((x) => bookCard(x, 'shelf')).join(''),
      ` data-sid="${h(sid)}"`,
      `<button class="link more" data-series="${h(sid)}" aria-label="Tout voir : la série ${h(se.name)}"><span class="more-t">Tout voir </span>›</button>`,
    );
  });
  const rest = [...small.map(([sid]) => ({ k: normalize(cat.series.get(sid).name), html: seriesCard(cat.series.get(sid)) })), ...loose.map((x) => ({ k: normalize(x.ed.title), html: bookCard(x) }))].sort((a, b) => a.k.localeCompare(b.k));
  out.innerHTML = `${recentShelf}${shelves.join('')}${rest.length ? `<h2 class="sec pad">Autres séries et livres seuls <span class="sub">${rest.length}</span></h2><div class="grid">${rest.map((r) => r.html).join('')}</div>` : ''}`;
  afterShelves();
}

/** Flèches des étagères (souris) : visibles seulement s'il reste des livres de ce côté. */
function updateStripNav(strip) {
  for (const s of strip ? [strip] : $$('.strip')) {
    const wrap = s.parentElement;
    if (!wrap?.classList.contains('strip-wrap')) continue;
    const more = s.scrollLeft + s.clientWidth < s.scrollWidth - 4;
    wrap.classList.toggle('more-right', more);
    wrap.classList.toggle('more-left', s.scrollLeft > 4);
  }
}
function afterShelves() {
  requestAnimationFrame(() => {
    updateStripNav();
    skipFarCards();
  });
}
/** Écrans tactiles : au-delà de deux hauteurs d'écran, les cartes ne sont plus dessinées. Safari parcourt tout le
 * contenu à chaque mouvement, et des centaines de cartes font saccader un iPad. Chacune garde sa hauteur mesurée :
 * rien ne bouge, ni pendant le défilement ni au retour d'une fiche. Leur texte sort alors de l'arbre d'accessibilité
 * (« auto » n'y change rien) : aria-label dit leur nom, le même que celui tiré du texte. La recherche dans la page ne
 * les trouve pas : « auto » le permettrait, pour 8 % de travail en plus au défilement (Chromium, processeur ralenti). */
let farCards = null;
/** Nom accessible d'une carte, tiré de son texte comme le ferait le navigateur (voir card()). */
const cardName = (card) => $$('.t, .a, .sr-only', card).map((x) => x.textContent.trim()).join(' ');
const drawCard = (card) => (card.style.contentVisibility = card.style.containIntrinsicBlockSize = '');
function skipFarCards() {
  farCards?.disconnect();
  const els = $$('#lib-results .grid > .card, #lib-results .strip-wrap');
  // Une étagère est suivie d'un bloc, mais ce sont ses cartes qu'on saute : elles restent des boutons nommés.
  const cardsOf = (el) => (el.matches('.card') ? [el] : $$('.card', el));
  const cards = els.flatMap(cardsOf);
  cards.forEach(drawCard);
  if (!(navigator.maxTouchPoints > 1) || !CSS.supports('content-visibility', 'hidden')) return;
  for (const card of cards) card.setAttribute('aria-label', cardName(card));
  farCards = new IntersectionObserver((entries) => {
    const far = [];
    for (const { target, isIntersecting, boundingClientRect: r } of entries) {
      if (isIntersecting) cardsOf(target).forEach(drawCard);
      else if (r.height) far.push(...cardsOf(target)); // 0 : la Bibliothèque est masquée derrière une fiche, on ne touche à rien.
    }
    // Toutes les mesures avant la première écriture : une seule mise en page.
    const heights = far.map((card) => card.getBoundingClientRect().height);
    far.forEach((card, i) => {
      card.style.containIntrinsicBlockSize = `${heights[i]}px`;
      card.style.contentVisibility = 'hidden';
    });
  }, { root: $('#view-library'), rootMargin: '200% 0px' });
  for (const el of els) farCards.observe(el);
}

/**
 * Carte d'un livre. En étagère de série : le titre sans le nom de la série et « T.3 » ; ailleurs : « Astérix · T.3 » ;
 * tri par auteur : l'auteur. Le titre est celui du tome (entryTitle) quand le livre n'en contient qu'un.
 */
/** Le foyer a-t-il des livres chez au moins deux personnes ? Sinon la pastille du propriétaire n'apprend rien. */
const ownersMemo = new WeakMap();
function multiOwners() {
  if (!ownersMemo.has(cat)) ownersMemo.set(cat, new Set(cat.copies.map((c) => c.owner)).size > 1);
  return ownersMemo.get(cat);
}

function bookCard({ ed, copies, entry }, ctx = '', badge = '') {
  const s = entry ? cat.series.get(entry.series_id) : null;
  const nums = s ? numbersIn(ed.id, s.id) : '';
  const multi = nums.includes('-') || nums.includes(',');
  const tome = nums ? (multi ? `Intégrale ${nums}` : `T.${nums}`) : entry && s ? ({ integrale: 'Intégrale', hs: 'Hors-série' }[cat.kindOf(entry, ed)] ?? '') : '';
  let title = s && !multi && entry && nums ? entryTitle(entry, s) || ed.title : displayTitle(ed);
  if (ctx === 'shelf' && s) title = shelfTitle(title, s);
  // « Intégrale » tout court : on dit lesquels (« Intégrale 1 à 4 »), le sous-titre n'a plus à le répéter.
  if (s && normalize(title) === 'integrale' && /^Intégrale \d/.test(tome)) title = tome.replace('-', ' à ');
  let sub;
  if (ui.sort === 'auteur' && ctx !== 'shelf') sub = h(authorsLine(ed.id));
  else if (!s) sub = h(authorsLine(ed.id));
  else if (ctx === 'shelf') sub = h(/^integrale \d/.test(normalize(title)) ? authorsLine(ed.id) : tome || s.name); // « Intégrale 1 à 4 » : pas deux fois
  else if (title.startsWith(`${s.name} · Intégrale`)) sub = h(authorsLine(ed.id)); // le titre dit déjà série et tomes
  else sub = h([s.name, tome].filter(Boolean).join(' · '));
  const pills = [
    copies.length > 1 ? `<span class="pill">×${copies.length}</span>` : '',
    copies.some((c) => copyTags(c.notes).eo) ? '<span class="pill eo" title="Édition originale">EO</span>' : '',
    me && (multiOwners() || ui.owner) && !copies.some((c) => c.owner === me) && copies[0] ? `<span class="pill own">${ownerBadge(copies[0].owner)}</span>` : '',
    readOf(ed.id) ? '<span class="pill read" title="Lu">✓</span>' : '',
    badge ? `<span class="pill reading">${h(badge)}</span>` : me && !readOf(ed.id) && cat.readingOf(ed.id, me) === 'en_cours' ? '<span class="pill reading">En cours</span>' : '',
    copies.some((c) => cat.loans.has(c.id)) ? `<span class="pill lent" title="Prêté à ${h(copies.map((c) => cat.loans.get(c.id)?.borrower).filter(Boolean).join(', '))}">Prêté</span>` : '',
  ].join('');
  return card({ attrs: `data-edition="${h(ed.id)}"`, cov: cover(ed), pills, title, sub });
}

function renderSearchResults(out, count) {
  count.textContent = '';
  const a = cat.answer(ui.search, { keep: filtered() ? keep : null });
  let v = a.verdict;
  // Le foyer a ces livres, mais le filtre de propriétaire les masque : on le dit (pas de faux « non »).
  if (!v && !a.mine.length && a.hidden?.length && ui.owner) {
    const others = [...new Set(a.hidden.flatMap((d) => cat.copiesOf(d.edition.id).map((c) => c.owner)))].map(ownerName);
    v = { kind: 'hidden', who: filterLabel('owner'), n: a.hidden.length, others: others.join(', ') };
  }
  const vc = a.kind === 'tome-ambigu' ? ambiguousCard(a) : verdictCard(v, a);
  // La carte répond déjà pour ce tome (ou ces tomes, « Laquelle ? ») : on ne le répète pas dans les listes.
  const chosen = new Set((a.kind === 'tome-ambigu' ? a.choices : []).map((c) => c.tile.entry.id));
  const same = (d) => chosen.has(d.entry?.id) || (v && v.kind !== 'hidden' && ((v.entry && d.entry?.id === v.entry.id) || d.edition.id === v.edition?.id));
  const mine = a.mine.filter((d) => !same(d));
  const missing = a.missing.filter((d) => !same(d));
  const seriesHtml = a.series.length && a.kind !== 'tome' && a.kind !== 'tome-ambigu'
    ? `<div class="series-hits">${a.series.map((s) => `<button class="series-hit" data-series="${h(s.id)}">${cover(firstCover(cat.grid(s.id)), 'small', s.name)}<span><b>${h(s.name)}</b><span class="sub">${seriesSummary(s.id, true)}</span></span></button>`).join('')}</div>`
    : '';
  const bySeries = new Map();
  for (const d of mine) {
    const sid = d.entry?.series_id ?? '';
    (bySeries.get(sid) ?? bySeries.set(sid, []).get(sid)).push(d);
  }
  const asItem = (d) => ({ ed: d.edition, copies: cat.copiesOf(d.edition.id), entry: d.entry });
  let mineHtml = '';
  if (mine.length) {
    const head = `<h2 class="sec pad">Dans la bibliothèque <span class="sub">${mine.length}</span></h2>`;
    if (bySeries.size > 1) {
      mineHtml = head + [...bySeries].map(([sid, list]) => {
        const se = cat.series.get(sid);
        return `<section class="shelf"><div class="shelf-h">${se ? `<h2 class="shelf-t"><button class="shelf-title" data-series="${h(sid)}"><span class="shelf-name">${h(se.name)}</span><span class="sub">${seriesSummary(sid, true)}</span></button></h2>` : '<h2>Livres seuls</h2>'}</div>
          <div class="strip-wrap"><button class="strip-nav prev" aria-label="Précédents" tabindex="-1">‹</button><div class="strip">${list.map((d) => bookCard(asItem(d), se ? 'shelf' : '')).join('')}</div><button class="strip-nav next" aria-label="Suivants" tabindex="-1">›</button></div></section>`;
      }).join('');
    } else mineHtml = `${head}<div class="grid">${mine.map((d) => bookCard(asItem(d), 'search')).join('')}</div>`;
  }
  const missRow = (d) => {
    const s = cat.series.get(d.entry.series_id);
    const t = entryTitle(d.entry, s);
    const doubt = s && cat.isPublished(d.entry) ? cat.doubt(s.id, d.entry) : null;
    const waiting = s?.collect === 'integrales' && cat.isPublished(d.entry) && !d.entry.out_of_numbering;
    const tag = !cat.isPublished(d.entry) ? ['st-a-paraitre', 'À paraître'] : waiting ? ['st-attente', 'En attente de l’intégrale'] : doubt ? ['st-doute', 'À vérifier'] : ['st-manque', 'Manque'];
    return `<li data-edition="${h(d.edition.id)}" tabindex="-1">${cover(d.edition, 'small')}<div><b>${d.entry.number && !d.entry.out_of_numbering ? `Tome ${h(d.entry.number)}` : h(d.entry.title ?? d.edition.title)}${t && d.entry.number && !d.entry.out_of_numbering ? ` · ${h(t)}` : ''}</b><div class="sub">${h(s?.name ?? '')}${cat.isPublished(d.entry) ? '' : ' · à paraître'}${doubt ? ' · sans doute dans l’intégrale' : ''}</div></div><span class="state-tag ${tag[0]}">${tag[1]}</span></li>`;
  };
  const missingHtml = missing.length ? `<h2 class="sec pad">Pas encore dans la bibliothèque <span class="sub">${missing.length}</span></h2><ul class="list cols">${missing.map(missRow).join('')}</ul>` : '';
  const nearHtml = a.near.length
    ? `<h2 class="sec pad">Résultats proches <span class="sub">${a.near.length}</span></h2><ul class="list cols near">${a.near.map((d) => `<li data-edition="${h(d.edition.id)}" tabindex="-1">${cover(d.edition, 'small')}<div><b>${h(d.edition.title)}</b><div class="sub">${h(seriesLabel(d.entry, d.edition) || authorsLine(d.edition.id))}</div></div>${stateTag(d)}</li>`).join('')}</ul>`
    : '';
  const note = filtered() ? `<p class="note pad">Filtres appliqués aux livres possédés : ${['type', 'owner', 'status', 'lu'].filter((k) => ui[k]).map((k) => `« ${h(filterLabel(k))} »`).join(', ')}${a.filteredOut ? ` · ${a.filteredOut} masqué${a.filteredOut > 1 ? 's' : ''}` : ''}. <button class="link" data-clear-filters>Effacer les filtres</button></p>` : '';
  // Code inconnu de la bibliothèque : l'ajouter, ou l'avoir en envie (pour plus tard, pour un cadeau).
  const code = a.kind === 'isbn' && v?.kind === 'unknown' ? v : null;
  const codeHtml = code
    ? `<div class="actions pad code-actions">${canEdit() ? '<button class="btn primary" data-a="add-code">Ajouter ce livre</button>' : ''}${me && !code.noIsbn ? `<button class="btn" data-a="wish-code">♡ Envie</button>${users.length > 1 && canEdit() ? '<button class="link" data-a="wish-code-for">Envie pour quelqu’un d’autre…</button>' : ''}` : ''}</div>`
    : '';
  // Treize chiffres (ou dix) qui ne sont ni un ISBN ni un EAN valides : un chiffre est faux, on le dit.
  const raw = ui.search.trim();
  const compact = raw.replace(/[\s-]/g, '');
  const badHtml = /^\d{13}$|^\d{9}[\dxX]$/.test(compact) && a.kind !== 'isbn'
    ? '<div class="vwrap"><div class="vcard unknown"><span class="vc-i">✗</span><span class="vc-t"><b>Ce code n’est pas un ISBN valide</b><span class="sub">Un chiffre est sans doute faux (la clé de contrôle ne correspond pas) : vérifiez-le au dos du livre.</span></span></div></div>'
    : '';
  // Hors de la bibliothèque : chercher en ligne, pour ajouter un livre ou le mettre en envie.
  const onlineHtml = !code && !badHtml && raw.length >= 3 && sync.state.online
    ? `<div id="lib-online" class="pad"></div>`
    : '';
  const nothing = !mine.length && !missing.length && !a.near.length && !a.series.length && !vc && !badHtml;
  const notHere = !vc && !a.mine.length && a.missing.length ? verdictCard({ kind: 'unknown_known' }) : '';
  out.innerHTML = badHtml + (vc || notHere ? `<div class="vwrap">${vc || notHere}</div>` : '') + codeHtml + note + seriesHtml + mineHtml + missingHtml + nearHtml + onlineHtml +
    (code || !v?.edition || cat.copiesOf(v.edition.id).length || !cat.wishByEdition.get(v.edition.id)?.has(me) ? '' : '<p class="pad sub wished-line">♥ Dans vos envies</p>') +
    (nothing ? `<div class="empty"><p>Aucun livre ni tome connu pour « ${h(ui.search.trim())} ».<br>Essayez le nom de la série et le numéro (Largo 23), ou l’ISBN.</p>
      <div class="actions" style="justify-content:center"><button class="btn" data-a="in-series">Chercher dans les séries</button><button class="btn" data-a="scan">${SCAN_ICON} Scanner le code-barre</button></div></div>` : '');
  afterShelves();
  if (onlineHtml) autoOnline($('#lib-online'), raw);
}

/** « T.3 dans 4 séries du même nom » : une ligne par série, sans trancher au hasard. */
function ambiguousCard(a) {
  const rows = a.choices.map(({ series: s, tile: t }) => {
    const st = t.state === 'possede' ? ['st-possede', '✓ Vous l’avez'] : t.state === 'a_paraitre' ? ['st-a-paraitre', 'À paraître'] : cat.doubt(s.id, t.entry) ? ['st-doute', 'À vérifier'] : ['st-manque', 'Manque'];
    const ed = t.state === 'possede' ? cat.editions.get(t.copies[0].edition_id) : t.edition;
    const tt = entryTitle(t.entry, s);
    return `<li ${ed ? `data-edition="${h(ed.id)}"` : `data-series="${h(s.id)}" data-entry="${h(t.entry.id)}"`} tabindex="-1">${cover(ed, 'small')}<div><b>${h(s.name)} · T.${h(t.entry.number)}</b>${tt ? `<div class="sub">${h(tt)}</div>` : ''}</div><span class="state-tag ${st[0]}">${st[1]}</span></li>`;
  });
  const words = a.choices.map((c) => c.series.name.split(/\s+/)[0]);
  const common = words.every((w) => normalize(w) === normalize(words[0])) ? ` ${words[0]}` : '';
  return `<div class="vcard ambig"><span class="vc-t"><b>T.${h(a.number)} dans ${a.choices.length} séries${h(common)}</b><span class="sub">Laquelle ?</span></span></div><ul class="list ambig-list">${rows.join('')}</ul>`;
}

/** Étiquette d'état d'un résultat : « ✓ Chez Alice », « Manque », « À vérifier ». */
function stateTag(d) {
  const copies = cat.copiesOf(d.edition.id);
  if (copies.length) return `<span class="state-tag st-possede">✓ Chez ${h([...new Set(copies.map((c) => ownerName(c.owner)))].join(', '))}</span>`;
  const s = d.entry ? cat.series.get(d.entry.series_id) : null;
  if (!d.entry || !s) return '';
  if (!cat.isPublished(d.entry)) return '<span class="state-tag st-a-paraitre">À paraître</span>';
  return cat.doubt(s.id, d.entry) ? '<span class="state-tag st-doute">À vérifier</span>' : '<span class="state-tag st-manque">Manque</span>';
}

/** Année du premier tome d'une série : range Descender avant Ascender dans leur univers. */
function seriesStart(seriesId) {
  const years = (cat.entriesBySeries.get(seriesId) ?? []).map((e) => parseInt(e.published ?? '', 10)).filter((y) => y > 0);
  return years.length ? Math.min(...years) : 9999;
}

/** Carte de série : une couverture, barre de complétude (si le compte est fiable), état sur deux lignes. */
function seriesCard(s) {
  const st = cat.seriesState(s.id);
  const tiles = cat.grid(s.id);
  const books = new Set(tiles.flatMap((t) => t.copies.map((c) => c.edition_id))).size;
  const reliable = st.published && !st.catalogueIncomplete && !st.holdBuy;
  const pct = reliable ? Math.round((st.owned / st.published) * 100) : 0;
  return card({
    attrs: `data-series="${h(s.id)}"`, cls: 'scard', cov: cover(firstCover(tiles), '', s.name), title: s.name,
    sub: `<span>${books} livre${books > 1 ? 's' : ''}</span><span class="tone-${st.tone}" title="${h(st.label)}">${h(st.short)}</span>`,
    pills: reliable ? `<span class="prog"><span style="width:${pct}%"></span></span>` : '',
  });
}

/** Carte d'univers : couvertures empilées, nombre de séries. */
function universeCard(name, list) {
  const first = list.map(({ s }) => firstCover(cat.grid(s.id))).find(Boolean);
  const n = new Set(list.flatMap(({ s }) => cat.grid(s.id).flatMap((t) => t.copies.map((c) => c.edition_id)))).size;
  return card({
    attrs: `data-universe="${h(name)}"`, cls: 'ucard scard', cov: cover(first, '', name), title: name,
    pills: `<span class="pill acc">${list.length} séries</span>`, sub: `<span>${list.map(({ s }) => h(s.name)).join(', ')}</span><span>${n} livres</span>`,
  });
}

/** Grille des séries : les univers à plusieurs séries regroupés, le reste par ordre alphabétique. */
function seriesGrid(seriesList) {
  const unis = new Map();
  for (const s of seriesList) {
    const name = cat.universeOf(s);
    (unis.get(name) ?? unis.set(name, []).get(name)).push({ s });
  }
  const cards = [...unis].map(([name, list]) => {
    list.sort((a, b) => seriesStart(a.s.id) - seriesStart(b.s.id));
    return { key: name, html: list.length > 1 ? universeCard(name, list) : seriesCard(list[0].s) };
  });
  cards.sort((a, b) => normalize(a.key).localeCompare(normalize(b.key)));
  return `<div class="grid">${cards.map((c) => c.html).join('')}</div>`;
}

// --- Séries ---

function renderSeriesList() {
  const el = $('#view-series');
  const all = cat.ownedSeries();
  const keepS = {
    toutes: () => true,
    // Tout ce qui n'est pas à jour (manquants, à vérifier, en attente d'intégrale) : les deux filtres font le total.
    incompletes: (s) => cat.seriesState(s.id).tone !== 'ok',
    ajour: (s) => cat.seriesState(s.id).tone === 'ok',
  }[ui.seriesFilter] ?? (() => true);
  const searching = ui.search.trim().length >= 2;
  const hits = searching ? new Set(cat.searchSeries(ui.search)) : null;
  const list = all.filter(keepS).filter((s) => !hits || hits.has(s));
  const a = searching ? cat.answer(ui.search) : null;
  const vc = a && a.kind === 'tome' ? verdictCard(a.verdict, a) : '';
  const seg = [['toutes', 'Toutes'], ['incompletes', 'À compléter'], ['ajour', 'À jour']]
    .map(([k, l]) => `<button data-f="${k}" class="${ui.seriesFilter === k ? 'on' : ''}">${l}</button>`).join('');
  el.innerHTML = `<div class="toolbar"><span class="count">${list.length} série${list.length > 1 ? 's' : ''}${searching ? ` pour « ${h(ui.search.trim())} »` : ''}</span><div class="tools"><div class="seg">${seg}</div></div></div>
    ${vc ? `<div class="vwrap">${vc}</div>` : ''}
    ${list.length ? seriesGrid(list) : `<p class="empty">${searching ? `Aucune série « ${h(ui.search.trim())} » chez nous.` : 'Aucune série ici.'}</p>`}`;
  el.onclick = (e) => {
    const f = e.target.closest('[data-f]');
    if (f) {
      ui.seriesFilter = f.dataset.f;
      return renderSeriesList();
    }
    const ed = e.target.closest('[data-edition]');
    if (ed) return openBook(ed.dataset.edition);
    const uni = e.target.closest('[data-universe]');
    if (uni) return openUniverse(uni.dataset.universe);
    const c = e.target.closest('[data-series]');
    if (c) openSeries(c.dataset.series);
  };
}

function renderUniversePage(name) {
  const list = cat.ownedSeries().filter((s) => cat.universeOf(s) === name).sort((a, b) => seriesStart(a.id) - seriesStart(b.id));
  const first = list.map((s) => firstCover(cat.grid(s.id))).find(Boolean);
  const n = new Set(list.flatMap((s) => cat.grid(s.id).flatMap((t) => t.copies.map((c) => c.edition_id)))).size;
  $('#lib-page').innerHTML = `<div class="page">${backdrop(first)}${crumbs([h(name)])}
    <h1>${h(name)}</h1><p class="sub">${list.length} séries · ${n} livres, dans l’ordre de parution</p>
    <div class="grid" style="margin-top:1.4rem">${list.map(seriesCard).join('')}</div></div>`;
}

let pageTiles = [];

/** Tuiles de la carte : tomes connus et numéros absents du catalogue, dans l'ordre. */
function mapTiles(seriesId, st) {
  const regular = cat.grid(seriesId).filter((t) => t.regular);
  const items = regular.map((t) => ({ t, n: parseFloat(String(t.entry.number).replace(/(\d+)\/(\d+)/, (m, a, b) => a / b)), cls: stClass(t) }));
  for (const n of st.unknown) items.push({ n, cls: 'st-inconnu' });
  return items.sort((a, b) => a.n - b.n);
}

/** « Manquent : 6, 7, 9–24, 26 · 5 inconnus » : ce qu'il faut dicter en librairie (la carte dit le reste). */
function mapSummary(items, st) {
  const miss = items.filter((it) => it.cls === 'st-manque' && Number.isInteger(it.n)).map((it) => it.n);
  const txt = numRanges(miss);
  const parts = [];
  if (txt.length) parts.push(`${miss.length > 1 ? 'Manquent' : 'Manque'} : ${txt.length > 14 ? `${txt.slice(0, 14).join(', ')}…` : txt.join(', ')}`);
  if (st.unknownPub.length) parts.push(`${st.unknownPub.length} inconnu${st.unknownPub.length > 1 ? 's' : ''} du catalogue`);
  return parts.join(' · ');
}

/** « Créée par » : l'équipe du T.1 ; une série à équipes tournantes (Elfes) est dite collective. */
function seriesCredits(regular) {
  const first = regular.slice(0, 5).map((t) => (t.state === 'possede' ? cat.editions.get(t.copies[0].edition_id) : t.edition)).filter(Boolean);
  const writers = new Map();
  for (const ed of first) for (const a of cat.credits(ed.id)) if (a.role === 'scenario' || a.role === 'auteur') writers.set(a.key, a.name);
  if (writers.size > 2) {
    const names = [...writers.values()].map((n) => n.split(/\s+/).pop());
    return `<span class="role">Série collective</span> ${h(names.slice(0, 4).join(', '))}${names.length > 4 ? '…' : ''}`;
  }
  const t1 = first.find((ed) => cat.credits(ed.id).length);
  return t1 ? authorsByRole(t1.id) : '';
}

function renderSeriesPage(seriesId) {
  const s = cat.series.get(seriesId);
  const page = $('#lib-page');
  if (!s) {
    page.innerHTML = `<div class="page">${crumbs([])}<p class="empty">Cette série n’est plus dans le catalogue.</p></div>`;
    return;
  }
  const view = $('#view-library');
  const keepY = page.dataset.sid === seriesId ? view.scrollTop : null; // re-rendu de la même page (mode Cocher) : on garde la place
  // Même page redessinée (une bascule des réglages, une synchro) : les réglages restent ouverts, le focus reste sur
  // la bascule touchée (B9 du tour 1).
  const settingsOpen = page.dataset.sid === seriesId && !!$('#series-settings', page)?.open;
  const focusAct = page.dataset.sid === seriesId && page.contains(document.activeElement) ? document.activeElement.dataset?.act : null;
  page.dataset.sid = seriesId;
  const tiles = cat.grid(seriesId);
  pageTiles = tiles;
  const st = cat.seriesState(seriesId);
  const owned = tiles.filter((t) => t.state === 'possede');
  const regular = tiles.filter((t) => t.regular);
  const missing = st.missingTiles;
  const upcoming = regular.filter((t) => t.state === 'a_paraitre');
  const refreshed = s.refreshed_at ? new Date(s.refreshed_at).toLocaleDateString('fr-FR') : 'jamais';
  // La BnF bloque toute l'adresse IP après quelques dizaines d'appels : pas deux mises à jour dans la journée.
  const recent = !!s.refreshed_at && Date.now() - s.refreshed_at < 24 * 3600e3;
  const siblings = s.universe ? cat.ownedSeries().filter((o) => o.id !== s.id && o.universe === s.universe).sort((a, b) => seriesStart(a.id) - seriesStart(b.id)) : [];
  const authors = seriesCredits(regular);
  const hero = firstCover(tiles);
  const pubs = owned.map((t) => cat.publisherOf(cat.editions.get(t.copies[0].edition_id))).filter(Boolean);
  // Tous les éditeurs des livres possédés, du plus fréquent au moins fréquent : une série achetée chez plusieurs
  // éditeurs ne porte pas le nom d'un seul (au-delà de deux, « + N »).
  const pubList = [...new Set(pubs)].sort((a, b) => pubs.filter((x) => x === b).length - pubs.filter((x) => x === a).length);
  if (!pubList.length && cat.publisherOf(hero)) pubList.push(cat.publisherOf(hero));
  // Une intégrale possédée couvre plusieurs tomes : une seule carte pour elle.
  const seen = new Set();
  const cardsOf = (list) => list.filter((t) => {
    const id = t.copies[0]?.edition_id;
    if (!id || seen.has(id)) return false;
    seen.add(id);
    return true;
  });
  // Un tome possédé à l'unité ET dans une intégrale : deux cartes, l'album d'un côté, l'intégrale de l'autre.
  const isMulti = (c) => cat.numbersOf(c.edition_id, seriesId).length > 1;
  const numbered = cardsOf(owned.filter((t) => t.regular && t.single).map((t) => ({ ...t, copies: t.copies.filter((c) => !isMulti(c)) })));
  const integrales = cardsOf(owned.filter((t) => t.inIntegrale).map((t) => ({ ...t, copies: t.copies.filter(isMulti) })));
  const unplacedInt = st.unplaced.filter((u) => u.kind === 'integrale');
  const noNumber = st.unplaced.filter((u) => u.kind === 'autre');
  const hsList = st.unplaced.filter((u) => u.kind === 'hs');
  const tileCard = (t) => {
    const edId = t.copies[0]?.edition_id;
    const ed = edId ? cat.editions.get(edId) : t.edition;
    const nums = edId ? numbersIn(edId, seriesId) : t.entry.number;
    const multi = /[-,]/.test(nums ?? '');
    const num = nums ? `<span class="pill num">${h(nums)}</span>` : '';
    const own = t.copies.length > 1 ? `<span class="pill">×${t.copies.length}</span>` : '';
    const eo = t.copies.some((c) => copyTags(c.notes).eo) ? '<span class="pill eo">EO</span>' : '';
    const lu = me && (edId ? readOf(edId) : (cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.readMark(id, me))) ? '<span class="pill read" title="Lu">✓</span>' : '';
    const title = multi ? `Intégrale ${nums.replace('-', ' à ')}` : entryTitle(t.entry, s) || ed?.title || `Tome ${t.entry.number}`;
    return card({ attrs: `data-tile="${h(t.entry.id)}"`, cls: `tile possede${t.entry.id === focusEntry ? ' focus' : ''}`, cov: cover(ed), pills: num + own + eo + lu, title, sub: multi && !PROVISIONAL.test(ed?.title ?? '') ? h(ed?.title ?? '') : '' });
  };
  const unplacedCard = (u) => card({ attrs: `data-open="${h(u.ed.id)}"`, cls: 'tile possede', cov: cover(u.ed), pills: u.kind === 'hs' ? '<span class="pill">HS</span>' : '', title: displayTitle(u.ed), sub: u.kind === 'hs' ? 'Hors-série' : u.kind === 'integrale' ? '<span class="tone-muted">tomes à préciser</span>' : regular.length ? '<span class="tone-muted">sans numéro</span>' : '' });
  const items = mapTiles(seriesId, st);
  const checking = ui.check?.series === seriesId;
  const mapBtn = (it) => {
    if (!it.t) return `<span class="t st-inconnu" title="Tome ${it.n} absent du catalogue" aria-label="Tome ${it.n} : inconnu du catalogue">${it.n}</span>`;
    const t = it.t;
    const tt = entryTitle(t.entry, s);
    const label = `Tome ${t.entry.number}${tt ? ` · ${tt}` : ''}`;
    const dt = t.state === 'manquant' && cat.doubt(seriesId, t.entry);
    if (checking && t.state === 'manquant') {
      const on = ui.check.ids.has(t.entry.id);
      return `<button class="t ${it.cls} pick${on ? ' on' : ''}" data-check="${h(t.entry.id)}" aria-pressed="${on}" title="${h(label)}">${h(t.entry.number)}</button>`;
    }
    return `<button class="t ${it.cls}${dt ? ' doute' : ''}" data-tile="${h(t.entry.id)}" title="${h(label)}" aria-label="${h(`${label} : ${dt ? 'à vérifier (intégrale)' : LEGEND[ST_KEY[it.cls]].replace(/<[^>]+>/g, '')}`)}">${h(t.entry.number)}</button>`;
  };
  const states = new Set(items.map((i) => ST_KEY[i.cls]));
  if (checking) states.add('coche');
  if (items.some((it) => it.t && it.cls === 'st-manque' && cat.doubt(seriesId, it.t.entry))) states.add('doute');
  // Seuls ses propres livres se confirment (un code-barre ne se scanne pas chez quelqu'un d'autre).
  const unverified = unverifiedCopies().filter((c) => (!me || c.owner === me) && cat.entriesOf(c.edition_id).some((e) => e.series_id === seriesId));
  // Les manquants remontés juste sous la carte, ouverts quand la liste est courte : on voit d'un coup ce qui manque.
  const missOpen = missing.length && (!items.length || (missing.length <= 15 && s.followed));
  // Résumé « Manquent : 6, 7, 9–24 » : inutile quand la phrase d'état le dit déjà ou que la liste est ouverte dessous.
  const sum = missing.length <= 1 || missOpen ? '' : mapSummary(items, st);
  // Légende : seulement pour les états rares (le plein et le vide se lisent sans).
  const rare = new Set([...states].filter((k) => ['integrale', 'a_paraitre', 'attente', 'doute', 'inconnu', 'coche'].includes(k)));
  const map = items.length
    ? `<section class="map-wrap${items.length > 30 ? ' foldable' : ''}${checking ? ' checking' : ''}">
        ${sum ? `<p class="map-sum">${h(sum)}</p>` : ''}
        <div class="map" id="series-map" aria-label="Tomes de la série">${items.map(mapBtn).join('')}</div>
        ${items.length > 30 ? `<button class="link map-more" data-a="unfold">Voir les ${items.length} tomes</button>` : ''}
        ${rare.size ? legend(new Set([...rare, ...['possede', 'manque'].filter((k) => states.has(k))])) : ''}
      </section>`
    : '';
  // Même prix qu'À acheter (prix actuel ou estimé) : l'addition des lignes retombe sur le budget de l'en-tête.
  const missingRow = (t) => {
    const tt = entryTitle(t.entry, s);
    const ed = t.edition;
    const doubt = cat.doubt(seriesId, t.entry);
    const b = t.state === 'a_paraitre' || doubt ? null : tomeBudget(ed, seriesId);
    const price = b ? `${b.est ? '≈ ' : ''}${euros(b.cents)}${b.est ? ' (estimé)' : ''}` : '';
    const sub = t.state === 'a_paraitre' ? `Annoncé${t.entry.published ? ` · ${releaseText(t.entry.published)}` : ''}` : doubt ? 'à vérifier : sans doute dans l’intégrale' : price || priceLine(ed, { ean: false });
    const canBasket = t.state === 'manquant' && !doubt && cat.isPublished(t.entry);
    const inB = canBasket && basket.has(t.entry.id);
    return `<li data-tile="${h(t.entry.id)}"${inB ? ' class="in-basket"' : ''}>${cover(ed, 'small')}<div><b>Tome ${h(t.entry.number)}</b>${tt ? ` · ${h(tt)}` : ''}${inB ? ' <span class="basket-tag">Dans le panier</span>' : ''}${sub ? `<div class="sub">${sub}</div>` : ''}</div><span class="line-acts">${canBasket ? `${basketChk(t.entry.id, inB, `${s.name} tome ${t.entry.number}`)}` : '<span class="basket-chk empty" aria-hidden="true"></span>'}${wishChk(ed && !cat.isBundle(ed) ? ed : null, `${s.name} tome ${t.entry.number}`)}</span></li>`;
  };
  const group = buyGroups().groups.find((g) => g.s.id === seriesId);
  const sure = missing.filter((t) => !cat.doubt(seriesId, t.entry));
  const budgetC = sure.reduce((a, t) => a + (tomeBudget(t.edition, seriesId)?.cents ?? 0), 0);
  const nCopy = group ? group.holes.length + group.after.length : 0;
  const basketable = missing.filter((t) => t.state === 'manquant' && !cat.doubt(seriesId, t.entry) && cat.isPublished(t.entry)).map((t) => t.entry.id);
  const allIn = basketable.length && basketable.every((id) => basket.has(id));
  // Lecteur : pas de panier (le serveur refuse ses changements).
  const allToBasket = canEdit() && basketable.length > 1;
  const missingHtml = missing.length
    ? `<details class="sec-fold miss-fold"${missOpen ? ' open' : ''}><summary><h2 class="sec">Manquants <span class="sub">${missing.length}${s.followed ? '' : ' · série non complétée'}${budgetC ? ` · budget ≈ ${euros(budgetC)}` : ''}</span></h2></summary>
        ${nCopy || allToBasket ? `<p class="miss-tools">${allToBasket ? `<button class="btn small${allIn ? '' : ' primary'}" data-a="basket-all" aria-pressed="${!!allIn}">${allIn ? 'Tout est au panier ✓' : `Tout au panier (${basketable.length})`}</button>` : ''}${nCopy ? `<button class="btn small" data-a="copy-missing">Copier ces ${nCopy} tome${nCopy > 1 ? 's' : ''}</button>` : ''}</p>` : ''}
        <ul class="list cols">${missing.map(missingRow).join('')}</ul></details>`
    : '';
  // Série en intégrales : les tomes qu'on attend, et les intégrales connues qui les contiennent.
  const ints = st.waiting.length ? cat.integralesFor(seriesId) : [];
  const waitingHtml = st.waiting.length
    ? `<h2 class="sec">En attente de l’intégrale <span class="sub">T.${h(numRanges(st.waiting.map((t) => Number(t.entry.number))).join(', '))}</span></h2>
      ${ints.length ? `<ul class="list cols">${ints.map(({ ed, entries }) => `<li data-edition="${h(ed.id)}">${cover(ed, 'small')}<div><b>${h(displayTitle(ed))}</b><div class="sub">${numbersIn(ed.id, seriesId) ? `tomes ${h(numbersIn(ed.id, seriesId))} · ` : ''}${priceLine(ed, { ean: false })}</div></div><span class="state-tag st-manque">Disponible</span></li>`).join('')}</ul>`
        : '<p class="sub pad-l">Aucune intégrale connue pour ces tomes : elle apparaîtra ici, et en tête de la Bibliothèque si vous avez tout lu.</p>'}`
    : '';
  const holder = st.holders[0];
  // Une seule mention de l'intégrale non rangée : la phrase d'état, avec son bouton.
  const stateLine = `<p class="state-big tone-${st.tone}">${h(st.label)}${holder ? ` <button class="btn small" data-place-first>Préciser</button>` : ''}</p>`;
  const nInt = integrales.length + unplacedInt.length;
  const chips = [
    // « 22 tomes sur 25 parus » : la phrase d'état le dit déjà (« 22/25 · … »).
    !st.published && `<span class="chip"><b>${st.owned}</b> tome${st.owned > 1 ? 's' : ''}</span>`,
    nInt ? `<span class="chip"><b>${nInt}</b> intégrale${nInt > 1 ? 's' : ''}</span>` : '',
    hsList.length ? `<span class="chip"><b>${hsList.length}</b> hors-série${hsList.length > 1 ? 's' : ''}</span>` : '',
    st.upcoming ? `<span class="chip"><b>${st.upcoming}</b> à paraître</span>` : '',
    ...pubList.slice(0, 2).map((p) => `<span class="chip">${h(p)}</span>`),
    pubList.length > 2 ? `<span class="chip" title="${h(pubList.slice(2).join(', '))}">+ ${pubList.length - 2} éditeur${pubList.length > 3 ? 's' : ''}</span>` : '',
  ].filter(Boolean).join('');
  const manage = `<details class="manage"><summary class="btn">⋯ Gérer</summary><div class="manage-menu" role="menu">
      ${unverified.length ? `<button role="menuitem" data-a="assoc">Confirmer les codes-barres (${unverified.length})</button>` : ''}
      ${missing.length ? `<button role="menuitem" data-a="check">Cocher des tomes que j’ai</button>` : ''}
      <button role="menuitem" data-a="announce">Ajouter un tome annoncé…</button>
      ${canEdit() ? '<button role="menuitem" data-a="share">Partager la série…</button>' : ''}
      ${holder ? `<button role="menuitem" data-place-first>Préciser les tomes de « ${h(holder.ed.title)} »</button>` : ''}
      <button role="menuitem" data-a="settings">Réglages de la série</button>
      <button role="menuitem" data-a="merge">Fusionner avec une autre série…</button>
      ${items.length ? '' : '<button role="menuitem" data-a="delete" class="danger">Supprimer la série</button>'}
    </div></details>`;
  page.innerHTML = `<div class="page series-page">
    ${backdrop(hero)}
    ${crumbs(s.universe && s.universe !== s.name ? [`<button class="link" data-universe="${h(s.universe)}">${h(s.universe)}</button>`, h(s.name)] : [h(s.name)])}
    <section class="hero series${hero ? '' : ' no-cover'}">
      ${hero ? cover(hero, 'hero') : ''}
      <div class="info">
        <h1>${h(s.name)}</h1>
        ${authors ? `<div class="by">${authors}</div>` : ''}
        ${stateLine}
        <div class="meta">${chips}</div>
        <div class="actions series-actions">${canEdit() ? manage : ''}</div>
      </div>
    </section>
    ${map}
    ${unverified.length ? `<p class="todo-line">${unverified.length} édition${unverified.length > 1 ? 's' : ''} à confirmer <button class="link" data-a="assoc">Scanner</button></p>` : ''}
    ${missingHtml}
    ${waitingHtml}
    ${numbered.length + nInt ? `<h2 class="sec">Dans la bibliothèque <span class="sub">${numbered.length + nInt} livre${numbered.length + nInt > 1 ? 's' : ''}${nInt ? ` (dont ${nInt} intégrale${nInt > 1 ? 's' : ''})` : ''}</span></h2><div class="grid">${numbered.map(tileCard).join('')}${integrales.map(tileCard).join('')}${unplacedInt.map(unplacedCard).join('')}</div>` : ''}
    ${noNumber.length ? `<h2 class="sec">${regular.length ? 'Sans numéro' : 'Dans la bibliothèque'} <span class="sub">${noNumber.length}</span></h2><div class="grid">${noNumber.map(unplacedCard).join('')}</div>` : ''}
    ${hsList.length ? `<h2 class="sec">Hors-séries <span class="sub">${hsList.length}</span></h2><div class="grid">${hsList.map(unplacedCard).join('')}</div>` : ''}
    ${upcoming.length ? `<h2 class="sec">À paraître <span class="sub">${upcoming.length}</span></h2><ul class="list cols">${upcoming.map(missingRow).join('')}</ul>` : ''}
    ${siblings.length ? `<h2 class="sec">Dans le même univers</h2><div class="grid">${siblings.map(seriesCard).join('')}</div>` : ''}
    ${canEdit() ? `<details class="settings" id="series-settings" ${settingsOpen ? 'open' : ''}><summary>Réglages de la série</summary>
      <label class="switch-row"><input type="checkbox" role="switch" data-act="follow" ${s.followed ? 'checked' : ''}><span><b>Compléter cette série</b><span class="hint">Ses tomes manquants apparaissent dans « À acheter » et au scanner.</span></span></label>
      <label class="switch-row"><input type="checkbox" role="switch" data-act="collect" ${s.collect === 'integrales' ? 'checked' : ''}><span><b>Je la collectionne en intégrales</b><span class="hint">Un tome paru en album n’est plus proposé à l’achat : on attend l’intégrale qui le contiendra.</span></span></label>
      <p class="hint">Tomes connus de la BnF, mis à jour le ${h(refreshed)}.
        <button class="link bnf-link" data-act="refresh" ${recent ? 'disabled' : ''}>Mettre à jour depuis la BnF</button><br>
        À utiliser avec parcimonie : la BnF bloque après quelques dizaines d’appels.${recent ? ' Déjà mise à jour il y a moins de 24 h.' : ''}</p>
      <form id="uni-form" class="form uni-form">
        <label>Univers <span class="hint">pour ranger ensemble les séries d’un même monde (Descender et Ascender)</span>
          <input name="u" list="uni-names" value="${h(s.universe ?? '')}" placeholder="Aucun : série seule" autocomplete="off"></label>
        <datalist id="uni-names">${[...new Set([...cat.universeNames(), ...cat.ownedSeries().map((x) => x.name)])].map((n) => `<option value="${h(n)}">`).join('')}</datalist>
        <button class="btn">Ranger</button>
      </form>
    </details>` : ''}
    ${checking ? `<div class="check-bar"><span>${ui.check.ids.size ? `<b>${ui.check.ids.size}</b> tome${ui.check.ids.size > 1 ? 's' : ''} coché${ui.check.ids.size > 1 ? 's' : ''}, à ajouter` : 'Touchez les tomes que vous avez'}</span><button class="btn" data-a="check-cancel">Annuler</button><button class="btn primary" data-a="check-ok" ${ui.check.ids.size ? '' : 'disabled'}>Je les ai (${ui.check.ids.size})</button></div>` : ''}
  </div>`;
  page.classList.toggle('with-bar', checking);
  if (keepY != null) view.scrollTop = keepY;
  if (focusAct) $(`[data-act="${CSS.escape(focusAct)}"]`, page)?.focus({ preventScroll: true });
  page.onchange = (e) => {
    const id = e.target.dataset?.basket;
    if (!id || route.kind !== 'series') return;
    if (e.target.checked) basket.add(id);
    else basket.delete(id);
    saveBasket();
    updateBasketBadge();
    const y = view.scrollTop;
    const mapOpen = $('.map-wrap', page)?.classList.contains('open');
    renderSeriesPage(seriesId);
    $('.miss-fold', page)?.setAttribute('open', '');
    if (mapOpen) $('.map-wrap', page)?.classList.add('open');
    view.scrollTop = y;
  };
  const uniForm = $('#uni-form'); // absent pour un lecteur (réglages masqués)
  if (uniForm) uniForm.onsubmit = async (e) => {
    e.preventDefault();
    const u = e.target.u.value.trim();
    await store.putPending('series', { ...s, universe: u || null, updated_at: Date.now() });
    await sync.queue({ kind: 'update_series', series_id: s.id, universe: u });
    await reload();
    toast(u ? `${h(s.name)} rangée dans « ${h(u)} »` : `${h(s.name)} n’a plus d’univers`);
  };
  page.onclick = async (e) => {
    if (route.kind !== 'series') return;
    // La case panier d'un manquant : elle coche, elle n'ouvre pas le tome.
    if (e.target.closest('.basket-chk')) return e.stopPropagation();
    const wb = e.target.closest('[data-wish-ed]');
    if (wb) {
      e.stopPropagation();
      const ed = cat.editions.get(wb.dataset.wishEd);
      if (!ed) return;
      const y = view.scrollTop;
      await setWish(ed, !cat.wishByEdition.get(ed.id)?.has(me));
      renderSeriesPage(seriesId);
      $('.miss-fold', page)?.setAttribute('open', '');
      view.scrollTop = y;
      return;
    }
    if (manageAsSheet(e, page)) return;
    if (e.target.closest('.manage-menu button')) $('details.manage', page).open = false;
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (a === 'unfold') {
      $('.map-wrap', page).classList.add('open');
      return e.target.remove();
    }
    if (a === 'assoc') return startAssoc(unverified.map((c) => c.id), `serie:${seriesId}`);
    if (a === 'merge') return openMergeSheet(s);
    if (a === 'announce') return openAnnounceSheet(s);
    if (a === 'share') return openShareSheet('serie', s.id, s.name);
    if (a === 'delete') {
      if (!confirm(`Supprimer la série « ${s.name} » ? Aucun livre de la bibliothèque n’y est rangé.`)) return;
      await sync.queue({ kind: 'delete_series', series_id: s.id });
      await sync.sync();
      await reload();
      location.hash = '#/series';
      return toast(`Série « ${h(s.name)} » supprimée`);
    }
    if (a === 'settings') {
      const d = $('#series-settings');
      d.open = true;
      return d.scrollIntoView({ block: 'start', behavior: smooth() });
    }
    const wasOpen = $('.map-wrap', page)?.classList.contains('open');
    const again = () => {
      renderSeriesPage(seriesId);
      if (wasOpen) $('.map-wrap', page)?.classList.add('open');
    };
    if (a === 'check') {
      ui.check = { series: seriesId, ids: new Set() };
      renderSeriesPage(seriesId);
      $('.map-wrap', page)?.classList.add('open');
      return $('#series-map')?.scrollIntoView({ block: 'nearest', behavior: smooth() });
    }
    if (a === 'check-cancel') {
      ui.check = null;
      return again();
    }
    if (a === 'check-ok') return addTiles([...ui.check.ids]);
    const ck = e.target.closest('[data-check]')?.dataset.check;
    if (ck) {
      if (ui.check.ids.has(ck)) ui.check.ids.delete(ck);
      else ui.check.ids.add(ck);
      return again();
    }
    if (e.target.closest('[data-place-first]')) return openPlaceSheet(holder?.ed ?? st.unplaced[0].ed, seriesId);
    if (a === 'basket-all' && canEdit()) {
      // Annuler remet le panier tel qu'il était (pas seulement « tout retirer »).
      const before = new Set(basketable.filter((id) => basket.has(id)));
      for (const id of basketable) allIn ? basket.delete(id) : basket.add(id);
      saveBasket();
      updateBasketBadge();
      toast(allIn ? 'Retirés du panier' : `${basketable.length} tomes au panier`, {
        label: 'Annuler',
        run: () => {
          for (const id of basketable) before.has(id) ? basket.add(id) : basket.delete(id);
          saveBasket();
          updateBasketBadge();
          again();
        },
      }, 8000);
      const y = view.scrollTop;
      again();
      $('.miss-fold', page)?.setAttribute('open', '');
      view.scrollTop = y;
      return;
    }
    if (a === 'copy-missing' && group) return copyText(buyText([group]), 'Liste copiée', 'Copie impossible ici');
    if (e.target.closest('[data-act=collect]')) {
      const collect = s.collect === 'integrales' ? null : 'integrales';
      await store.putPending('series', { ...s, collect, updated_at: Date.now() });
      await sync.queue({ kind: 'update_series', series_id: s.id, collect });
      await reload();
      return toast(collect ? `${h(s.name)} : en intégrales, les albums ne sont plus proposés` : `${h(s.name)} : de nouveau en albums`);
    }
    if (e.target.closest('[data-act=follow]')) {
      const followed = s.followed ? 0 : 1;
      await store.putPending('series', { ...s, followed, updated_at: Date.now() });
      await sync.queue({ kind: 'update_series', series_id: s.id, followed: !!followed });
      await reload();
      return toast(followed ? `${h(s.name)} revient dans « À acheter »` : `${h(s.name)} ne sera plus proposée à l’achat`);
    }
    const rb = e.target.closest('[data-act=refresh]');
    if (rb && !rb.disabled) {
      rb.disabled = true;
      rb.textContent = 'Interrogation de la BnF…';
      try {
        const r = await (await sync.api(`/api/series/${seriesId}/refresh`, { method: 'POST', timeout: 60000 })).json();
        await sync.sync();
        await reload();
        toast(`${r.entries} tomes connus pour ${h(r.series)}`);
      } catch (err) {
        rb.disabled = false;
        rb.textContent = 'Mettre à jour depuis la BnF';
        toast(`Impossible maintenant : ${h(err.message)}`);
      }
    }
  };
  if (focusEntry) {
    const f = focusEntry;
    focusEntry = null;
    requestAnimationFrame(() => $(`.grid [data-tile="${CSS.escape(f)}"], .list [data-tile="${CSS.escape(f)}"]`, page)?.scrollIntoView({ block: 'center' }));
  }
}

/** Fusion d'une série en double (souvent créée par la BnF sous un autre intitulé) dans une série existante. */
function openMergeSheet(s) {
  const words = new Set(normalize(s.name).split(/[^a-z0-9]+/).filter((w) => w.length > 3));
  const others = [...cat.series.values()].filter((x) => x.id !== s.id);
  const score = (x) => normalize(x.name).split(/[^a-z0-9]+/).filter((w) => words.has(w)).length;
  const sugg = others.filter((x) => score(x) > 0).sort((a, b) => score(b) - score(a) || a.name.length - b.name.length).slice(0, 5);
  const n = cat.ownedSeries().some((x) => x.id === s.id);
  openSheet(`<h2>Fusionner « ${h(s.name)} »</h2>
    <p class="hint">Ses tomes${n ? ' et ses livres' : ''} rejoignent la série choisie (même numéro, même tome) ; « ${h(s.name)} » disparaît. Les prochains livres que la BnF range sous ce nom iront directement dans la série choisie.</p>
    ${sugg.length ? `<ul class="list">${sugg.map((x) => `<li data-into="${h(x.id)}" role="button" tabindex="0" class="pick-row"><div><b>${h(x.name)}</b><div class="sub">${h(cat.seriesState(x.id).label ?? '')}</div></div></li>`).join('')}</ul>` : ''}
    <form class="form" id="merge-form"><label>${sugg.length ? 'Ou une autre série' : 'Série'}<input name="into" list="merge-names" autocomplete="off" placeholder="Nom de la série"></label>
      <datalist id="merge-names">${others.map((x) => `<option value="${h(x.name)}">`).join('')}</datalist>
      <div class="actions"><button class="btn primary">Fusionner</button></div></form>`);
  const sheet = $('#sheet');
  const run = async (intoId) => {
    const into = cat.series.get(intoId);
    if (!into) return toast('Choisissez une série de la liste');
    closeSheet();
    await sync.queue({ kind: 'merge_series', series_id: s.id, into_series_id: into.id });
    await sync.sync();
    await reload();
    openSeries(into.id);
    toast(`« ${h(s.name)} » fusionnée dans ${h(into.name)}`);
  };
  sheet.onclick = (e) => {
    const b = e.target.closest('[data-into]');
    if (b) run(b.dataset.into);
  };
  $('#merge-form').onsubmit = (e) => {
    e.preventDefault();
    const v = normalize(e.target.into.value.trim());
    run(others.find((x) => normalize(x.name) === v)?.id);
  };
}

/** « Je les ai » : un exemplaire par tome coché, sur l'édition de référence, à confirmer par un scan plus tard. */
async function addTiles(entryIds, owner = me, editionId = null, onUndo = null) {
  const added = [];
  for (const id of entryIds) {
    // « ed:<id> » : une intégrale du panier, l'édition elle-même.
    const ed = String(id).startsWith('ed:') ? cat.editions.get(id.slice(3)) : editionId ? cat.editions.get(editionId) : cat.displayEdition(id);
    if (!ed) continue;
    const copyId = crypto.randomUUID();
    await store.putPending('copy', { id: copyId, edition_id: ed.id, owner, status: 'possede', edition_verified: 0, created_at: Date.now(), updated_at: Date.now() });
    // Une édition et pas d'ISBN : aucune recherche en ligne côté serveur.
    await sync.queue({ kind: 'add_copy', copy_id: copyId, edition_id: ed.id, owner, edition_verified: false });
    added.push(copyId);
  }
  ui.check = null;
  await sync.sync();
  await reload();
  toast(`${added.length} tome${added.length > 1 ? 's' : ''} ajouté${added.length > 1 ? 's' : ''}`, {
    label: 'Annuler',
    run: async () => {
      for (const id of added) {
        if (!(await sync.unqueue((o) => o.kind === 'add_copy' && o.copy_id === id))) await sync.queue({ kind: 'delete_copy', copy_id: id });
      }
      await store.dropPendingCopies(added);
      onUndo?.();
      await sync.sync();
      await reload();
      toast('Ajout annulé');
    },
  }, 8000);
}

/** Un tome de la page série : le livre s'il est possédé, sinon la fiche de son édition de référence. */
function openTile(entryId) {
  const t = pageTiles.find((x) => x.entry.id === entryId) ?? cat.grid(cat.entries.get(entryId)?.series_id).find((x) => x.entry.id === entryId);
  if (!t) return;
  if (t.state === 'possede' && t.copies[0]) return openBook(t.copies[0].edition_id);
  if (t.edition) return openBook(t.edition.id);
  if (route.kind !== 'series') return openSeries(t.entry.series_id, t.entry.id);
  openMissingTome(t);
}

/**
 * Tome connu seulement par son numéro et son titre (Wikidata, saisie) : aucune fiche à ouvrir. On cherche ses éditions
 * en ligne, avec le nom d'un auteur de la série pour écarter les homonymes ; une édition trouvée s'ouvre en détail
 * (envie, je l'ai lu, ajout), et « ‹ Résultats » ramène ici.
 */
function openMissingTome(t) {
  const s = cat.series.get(t.entry.series_id);
  const tt = entryTitle(t.entry, s);
  const author = cat.grid(s.id).map((x) => x.edition ?? (x.copies[0] && cat.editions.get(x.copies[0].edition_id))).filter(Boolean).map((ed) => cat.authors(ed.id)[0]?.name).find(Boolean);
  const q = (tt ? `${tt} ${author ?? s.name}` : `${s.name} ${t.entry.number}`).trim();
  const year = /^\d{4}/.test(t.entry.published ?? '') ? t.entry.published.slice(0, 4) : '';
  openSheet(`<h2>${h(s.name)} · T.${h(t.entry.number)}${tt ? ` · ${h(tt)}` : ''}</h2>
    <p class="sub">${year ? `Paru en ${h(year)} · ` : ''}aucune édition connue pour l’instant</p>
    <div id="tome-online"></div>`);
  const sheet = $('#sheet');
  sheet.onclick = (e) => {
    const ow = e.target.closest('[data-owish]')?.dataset.owish;
    if (ow) return wishByIsbn(ow).then(() => openMissingTome(t));
    const owf = e.target.closest('[data-owish-for]')?.dataset.owishFor;
    if (owf) return pickPerson('Envie de qui ?').then((who) => who && wishByIsbn(owf, who)).then(() => openMissingTome(t));
    const ord = e.target.closest('[data-oread]')?.dataset.oread;
    if (ord) return openReadElsewhere(cat.byIsbn.get(ord) ? { ed: cat.byIsbn.get(ord) } : { isbn: ord, title: onlineTitle(ord) }, () => openMissingTome(t));
    const oinfo = !e.target.closest('button') && e.target.closest('[data-oinfo]')?.dataset.oinfo;
    if (oinfo) return openOnlineInfo(oinfo, () => openMissingTome(t));
  };
  searchOnlineInto($('#tome-online', sheet), q);
}

/** Intégrale : « Cette intégrale contient… », cases pré-cochées d'après son titre ; autre livre : « c'est le tome n ». */
function openPlaceSheet(ed, seriesId) {
  const s = cat.series.get(seriesId);
  const entry = cat.entriesOf(ed.id).find((e) => e.series_id === seriesId);
  const kind = cat.kindOf(entry, ed);
  const regular = cat.grid(seriesId).filter((t) => t.regular);
  // Pré-détection d'après le titre (« Cycle de Qâ » → 10-13) : la même que celle qui rend ces tomes « à vérifier ».
  const pre = cat.guessIntegrale(ed, seriesId);
  const body = kind === 'integrale' || regular.length
    ? `<p class="sub">Cochez les tomes contenus dans ce livre${pre.size ? ' (pré-cochés d’après son titre : vérifiez)' : ''}. Pour un album simple, cochez un seul tome.</p>
      <ul class="checklist">${regular.map((t) => `<li><label><input type="checkbox" name="n" value="${h(t.entry.number)}" ${pre.has(t.entry.number) ? 'checked' : ''}><b>${h(t.entry.number)}</b> ${h(entryTitle(t.entry, s))}</label></li>`).join('')}</ul>
      <label class="other-n">Autres numéros <input name="extra" placeholder="ex. 44 ou 44-46" inputmode="numeric"></label>`
    : `<label>C’est le tome <input name="extra" placeholder="3" inputmode="numeric"></label>`;
  openSheet(`<h2>${kind === 'integrale' ? 'Cette intégrale contient' : 'Quels tomes contient ce livre ?'}</h2>
    <div class="add-head">${cover(ed, 'small')}<div><b>${h(ed.title)}</b><div class="sub">${h(s.name)}</div></div></div>
    <form id="place-form" class="form">${body}
      <div class="actions sticky-actions"><button type="button" class="btn" data-act="cancel">Annuler</button><button class="btn primary">Enregistrer</button></div></form>`);
  const form = $('#place-form');
  const first = $('input[name=n]:checked', form)?.closest('li');
  if (first) first.parentElement.scrollTop = first.offsetTop - first.parentElement.offsetTop - 8;
  $('[data-act=cancel]', form).onclick = closeSheet;
  form.onsubmit = async (e) => {
    e.preventDefault();
    const nums = [...form.querySelectorAll('input[name=n]:checked')].map((x) => x.value);
    const extra = (form.extra?.value ?? '').trim().replace(/\s*(-|à)\s*/g, '-').replace(/\s+/g, '');
    if (extra && !/^(\d+(\/\d+)?|\d+-\d+)(,(\d+(\/\d+)?|\d+-\d+))*$/.test(extra)) return toast('Des numéros (3), une plage (1-3) ou une liste (2,4-6)');
    const number = [...nums, ...(extra ? [extra] : [])].join(',');
    if (!number) return toast('Cochez au moins un tome');
    await sync.queue({ kind: 'place_edition', edition_id: ed.id, series_id: seriesId, number });
    closeSheet();
    await sync.sync();
    await reload();
    toast(sync.state.pending ? 'Hors ligne : ce sera enregistré à la prochaine synchronisation' : nums.length + (extra ? 1 : 0) > 1 || extra.includes('-') ? `Enregistré : tomes ${h(number)}` : `Enregistré comme tome ${h(number)}`);
  };
}

// --- Fiche livre ---

/** Libellé d'un exemplaire dans le menu Gérer : « exemplaire 1 (scanné) », « exemplaire 2 (doublon) ». */
function copyLabel(c, i, copies) {
  if (copies.length < 2) return 'Modifier l’exemplaire';
  const owners = new Set(copies.map((x) => x.owner)).size > 1;
  const bits = [owners && `chez ${ownerName(c.owner)}`, c.status === 'doublon' ? 'doublon' : c.status !== 'possede' && (STATUS[c.status] ?? c.status).toLowerCase(), c.edition_verified ? 'scanné' : 'à confirmer'].filter(Boolean);
  return `Modifier l’exemplaire ${i + 1} (${bits.join(', ')})`;
}

/** Page d'un livre : « chez qui » d'abord, la gestion dans un menu, la série en bandeau. */
function renderBookPage(editionId) {
  const page = $('#lib-page');
  const ed = cat.editions.get(editionId);
  if (!ed) {
    const isbn = isbn13(editionId.replace(/^local-/, ''));
    if (isbn && cat.byIsbn.get(isbn)) return goto(`#livre/${encodeURIComponent(cat.byIsbn.get(isbn).id)}`, { replace: true });
    page.innerHTML = `<div class="page">${crumbs([])}<p class="empty">Ce livre n’est plus dans le catalogue.</p><div class="actions" style="justify-content:center"><button class="btn" data-nav="library">‹ Bibliothèque</button>${isbn ? `<button class="btn primary" data-find="${isbn}">Chercher ${isbn}</button>` : ''}</div></div>`;
    page.onclick = (e) => {
      const f = e.target.closest('[data-find]')?.dataset.find;
      if (f) {
        ui.search = f;
        goto(listHash('home'));
      }
    };
    return;
  }
  const entries = cat.entriesOf(ed.id);
  const copies = cat.copiesOf(ed.id);
  const entry = entries.find((e) => !e.out_of_numbering) ?? entries[0];
  const s = entry ? cat.series.get(entry.series_id) : null;
  const mine = copies.length > 0;
  // Pas cette édition, mais le tome est là : dans une intégrale ou une autre édition. Surtout pas « il vous manque ».
  const viaOther = !mine && entry && !entry.out_of_numbering ? cat.copiesOfEntry(entry.id) : [];
  const year = ed.published ? String(ed.published).slice(0, 4) : '';
  const special = cat.isSpecial(ed);
  const publisher = cat.publisherOf(ed);
  const nums = s ? numbersIn(ed.id, s.id) : '';
  const multi = /[-,]/.test(nums);
  const kind = entry ? cat.kindOf(entry, ed) : 'autre';
  // Intégrale importée « Descender, tome 1 » : on dit ce que c'est (« Descender · Intégrale 1 ») et ce qu'elle contient.
  let h1 = displayTitle(ed);
  let contains = '';
  if (s && (multi || kind === 'integrale')) {
    const imported = new RegExp(`^${normalize(s.name)}( tome)? \\d+$`).test(normalize(ed.title));
    const n = normalize(ed.title).match(/(\d+)$/)?.[1] ?? normalize(entry.number).match(/integrale (\d+)/)?.[1];
    // Titre provisoire : displayTitle() l'a déjà nommée.
    if (!PROVISIONAL.test(ed.title ?? '') && (imported || normalize(ed.title) === normalize(s.name))) h1 = `${s.name} · Intégrale${n ? ` ${n}` : ''}`;
    if (multi) {
      const inside = cat.grid(s.id).filter((t) => t.regular && cat.numbersOf(ed.id, s.id).includes(Number(t.entry.number)));
      contains = `<p class="contains"><span class="role">Contient</span> ${inside.map((t) => `T.${h(t.entry.number)}${entryTitle(t.entry, s) ? ` ${h(entryTitle(t.entry, s))}` : ''}`).join(' · ')}</p>`;
    }
  }
  // L'exemplaire à confirmer : le sien d'abord (seul son propriétaire peut le confirmer).
  const unverified = copies.find((c) => !c.edition_verified && c.owner === me) ?? copies.find((c) => !c.edition_verified);
  const mineUnverified = unverified && unverified.owner === me ? unverified : null;
  // Éditeur et année sont déjà dits par la ligne d'édition (à confirmer) ou la ligne de prix (tome manquant).
  const pubShown = !mine || !!unverified;
  // Collection : rien de ce qui répète l'éditeur ou la série, ni un code de catalogage tronqué (« LOMBARD BD »).
  const col = normalize(ed.collection);
  const pubN = normalize(publisher ?? ed.publisher);
  const usefulCol = ed.collection && !(pubN && (col.includes(pubN) || pubN.includes(col))) && col !== normalize(s?.name) && col !== 'albums'
    && !(col.split(' ').some((w) => pubN.split(' ').includes(w) && w.length > 3) && /\bbd\b/.test(col))
    && !(ed.collection === ed.collection.toUpperCase() && /[A-Z]/.test(ed.collection) && !/\s$/.test(ed.collection) && ed.collection.length >= 16);
  const type = kind === 'integrale' && (!ed.book_type || ed.book_type === 'autre') ? 'bd' : ed.book_type;
  const tech = [ed.format, ed.pages > 4 && `${ed.pages} p.`, ed.dimensions && ed.dimensions.replace(/\s*x\s*/g, '×').replace(/×[\d,.]+\s*cm$/, ' cm')].filter(Boolean);
  const chips = [
    special && '<span class="chip warnchip">Édition spéciale</span>',
    `<span class="chip tech">${h(TYPES[type] ?? type)}</span>`,
    !pubShown && year && `<span class="chip">${h(year)}</span>`,
    !pubShown && publisher && `<span class="chip">${h(publisher)}</span>`,
    usefulCol && `<span class="chip">${h(ed.collection)}</span>`,
    ed.format && `<span class="chip tech">${h(ed.format)}</span>`,
    ed.pages > 4 && `<span class="chip tech"><b>${h(ed.pages)}</b> pages</span>`,
    ed.dimensions && `<span class="chip tech">${h(ed.dimensions)}</span>`,
    mine && ed.price_cents != null && `<span class="chip">${priceHtml(ed)}</span>`,
    mine && ed.isbn13 && `<button class="chip chip-ean" data-act="copy-ean" title="Copier l’EAN">EAN <b>${h(ed.isbn13)}</b></button>`,
  ].filter(Boolean).join('');
  // Téléphone : type et technique sur une seule ligne grise (« BD · 48 p. »), pas une puce isolée.
  const techline = `<p class="techline">${[TYPES[type] ?? type, ...tech].filter(Boolean).map(h).join(' · ')}</p>`;
  const inSeries = [...new Set(entries.map((e) => e.series_id))].map((sid) => {
    const se = cat.series.get(sid);
    if (!se) return '';
    const ns = numbersIn(ed.id, sid);
    const e = entries.find((x) => x.series_id === sid);
    const link = `<button class="link" data-series="${h(se.id)}" data-entry="${h(e.id)}">${h(se.name)}</button>`;
    const k = cat.kindOf(e, ed);
    // « d’Astérix », « de Thorgal », le nom en lien ; article contracté : « des » + lien « Questions cons ».
    const d = de(se.name);
    const art = se.name.match(/^(?:les|le|la)\s+(.*)$/i);
    const dl = d.endsWith(se.name) ? d.slice(0, -se.name.length) + link
      : art ? `${d.slice(0, d.length - art[1].length)}<button class="link" data-series="${h(se.id)}" data-entry="${h(e.id)}">${h(art[1])}</button>` : `${link}`;
    const label = ns.includes('-') || ns.includes(',')
      ? `Intégrale${/^integrale \d+$/.test(normalize(e.number)) ? ` ${h(e.number.replace(/\D/g, ''))}` : ''} · tomes ${h(ns.replace('-', ' à '))} ${dl}`
      : ns ? `Tome ${h(ns)} ${dl}`
      : k === 'integrale' ? `Intégrale ${dl} · <span class="tone-muted">tomes à préciser</span>`
      : k === 'hs' ? `Hors-série ${dl}`
      : `${link} · <span class="tone-muted">sans numéro</span>`;
    return `<div class="in">${label}</div>`;
  }).join('');
  // Ligne d'état : chez qui (une ligne par personne), ou ce qui manque.
  // Une intégrale (plusieurs tomes) : jamais « en attente de l'intégrale » ; au panier sous sa propre clé.
  const isInt = !!s && (/[-,]/.test(numbersIn(ed.id, s.id)) || cat.kindOf(entry, ed) === 'integrale');
  const basketKey = isInt ? `ed:${ed.id}` : entry?.id;
  let stateLine = '';
  const doubt = !mine && s && entry && !entry.out_of_numbering && cat.isPublished(entry) ? cat.doubt(s.id, entry) : null;
  if (viaOther.length) {
    const holder = cat.editions.get(viaOther[0].edition_id);
    const ns = numbersIn(holder.id, s.id);
    const integ = ns.includes('-') || ns.includes(',');
    const who = [...new Set(viaOther.map((c) => c.owner))].map(ownerName).join(', ');
    stateLine = `<span class="dot st-possede"></span>Vous l’avez ${integ ? `dans l’intégrale ${h(ns)}` : 'dans une autre édition'} : <a class="link" href="#livre/${encodeURIComponent(holder.id)}">${h(displayTitle(holder))}</a> · chez ${h(who)}`;
  } else if (mine) {
    stateLine = [...new Set(copies.map((c) => c.owner))].map((o) => {
      const cs = copies.filter((c) => c.owner === o);
      const other = cs.filter((c) => c.status !== 'possede' && c.status !== 'doublon');
      return `<span class="dot st-possede"></span>${h(chez(o))}${cs.length > 1 ? ` · ${cs.length} exemplaires` : ''}${other.length ? ` · ${h(STATUS[other[0].status] ?? other[0].status)}` : ''}`;
    }).join(' · ');
  } else if (doubt) {
    stateLine = `<span class="dot st-doute"></span>${doubt.probable ? `Sans doute dans votre intégrale « ${h(doubt.ed?.title ?? '')} »` : `Peut-être dans « ${h(doubt.ed?.title ?? '')} »`} <button class="btn small" data-act="place-doubt">Préciser ses tomes</button>`;
  } else if (entry && s && !entry.out_of_numbering && s.collect === 'integrales' && cat.isPublished(entry) && !isInt) {
    stateLine = '<span class="dot st-attente"></span>En attente de l’intégrale (série collectionnée en intégrales)';
  } else if (entry && s && !entry.out_of_numbering) {
    const k = cat.isPublished(entry) ? missingKind(s.id, entry.id) : 'a_paraitre';
    stateLine = k === 'a_paraitre'
      ? `<span class="dot st-a-paraitre"></span>À paraître${entry.published ? ` · ${releaseText(entry.published)}` : ''}`
      : `<span class="dot st-manque"></span>${k === 'suite' ? 'C’est le prochain tome' : 'Il vous manque ce tome'}${s.followed ? '' : ' · série non complétée'}`;
  } else stateLine = '<span class="dot st-inconnu"></span>Pas dans la bibliothèque';
  const verifyTask = ui.task === 'verify';
  const editionLine = unverified
    ? `<p class="edition-line">${h([publisher, year].filter(Boolean).join(' · '))}${publisher || year ? ' · ' : ''}édition à confirmer${mineUnverified ? ` <button class="btn small ${verifyTask ? 'primary' : ''}" data-assoc="${h(mineUnverified.id)}">${SCAN_ICON} Confirmer l’édition</button>` : ''}</p>`
    : '';
  // Une ligne par exemplaire seulement quand elles disent quelque chose de plus (autre propriétaire, marques).
  const marks = copies.map(copyMarks);
  const loansHtml = copies.filter((c) => cat.loans.has(c.id)).map((c) => {
    const l = cat.loans.get(c.id);
    const late = l.due_at && l.due_at < today();
    return `<p class="loan-line${late ? ' late' : ''}">Prêté à <b>${h(l.borrower)}</b> depuis le ${h(frDate(l.lent_at))}${l.due_at ? ` · ${late ? 'à rendre depuis' : 'retour prévu'} le ${h(frDate(l.due_at))}` : ''}${copies.length > 1 ? ` <span class="sub">(${h(ownerName(c.owner))})</span>` : ''}${canEdit() ? ` <button class="btn small" data-return="${h(l.id)}">Rendu</button>` : ''}</p>`;
  }).join('');
  const copiesHtml = mine && marks.some(Boolean)
    ? `<ul class="copies">${copies.map((c, i) => `<li>${ownerBadge(c.owner)}<span>${copies.length > 1 ? `Exemplaire ${i + 1}` : `${h(chez(c.owner))}`}${marks[i] ? `<span class="sub"> · ${marks[i]}</span>` : ''}</span></li>`).join('')}</ul>`
    : '';
  const others = entry ? (cat.linksByEntry.get(entry.id) ?? []).filter((id) => id !== ed.id).length : 0;
  const coverSrc = cat.coverOf(ed);
  const coverNote = coverSrc && coverSrc.id !== ed.id ? `<p class="cover-note" title="Couverture d’une autre édition${yearOf(coverSrc) ? ` (${yearOf(coverSrc)})` : ''}">(couv. ${yearOf(coverSrc) || 'autre éd.'})</p>` : '';
  const needsPlace = mine && entries.length && !numbersIn(ed.id, entries[0].series_id) && cat.kindOf(entries[0], ed) !== 'hs';
  const ean = ed.isbn13;
  const oldOnly = !mine && onlyOldEdition(ed);
  // Tome manquant : le panier d'abord (le geste du rayon), « Je l'ai acheté » ensuite ; l'EAN se copie d'un tap sur sa ligne.
  const inBasket = !!basketKey && basket.has(basketKey);
  const waitInt = !mine && !viaOther.length && entry && s?.collect === 'integrales' && !entry.out_of_numbering && cat.isPublished(entry) && !isInt;
  const buyActions = viaOther.length || waitInt || !canEdit() ? '' : !mine
    ? `${entry && s && cat.isPublished(entry) ? `<button class="btn ${inBasket ? '' : 'primary'}" data-act="basket" aria-pressed="${!!inBasket}">${inBasket ? 'Dans le panier ✓' : 'Au panier'}</button>` : ''}${entry && s ? `<button class="btn" data-act="bought">Je l’ai acheté…</button>` : ''}`
    : needsPlace ? `<button class="btn primary" data-act="place">${cat.kindOf(entries[0], ed) === 'integrale' ? 'Indiquer les tomes contenus' : 'Indiquer son numéro de tome'}</button>` : '';
  // Lu : pour soi. Un album lu dans son intégrale l'est aussi (pas de bouton à cocher en double).
  const rm = readOf(ed.id);
  const ownRead = me && cat.readMark(ed.id, me);
  const alsoRead = users.map((u) => u.name).filter((u) => u !== me && u !== 'commun' && cat.readOf(ed.id, u));
  const readBy = alsoRead.length ? `<span class="read-note">Lu par ${alsoRead.map((u) => h(ownerName(u))).join(', ')}</span>` : '';
  // Envie : pour soi d'un toucher ; pour un autre membre du foyer par « Envie de… ».
  const wishedBy = [...(cat.wishByEdition.get(ed.id)?.keys() ?? [])];
  const wishBtn = !me || mine ? '' : `<button class="link${wishedBy.includes(me) ? ' is-wished' : ''}" data-act="wish" aria-pressed="${wishedBy.includes(me)}">${wishedBy.includes(me) ? '♥ Dans mes envies' : '♡ Envie'}</button>`;
  const wishNote = wishedBy.filter((u) => u !== me).length ? `<span class="read-note">Envie ${h(de(wishedBy.filter((u) => u !== me).map((u) => ownerName(u)).join(', ')))}</span>` : '';
  const readBtn = !me ? '' : rm && !ownRead
    ? `<span class="read-note">✓ Lu dans ${h(displayTitle(cat.editions.get(rm.edition_id)))}</span>`
    : `<button class="btn${rm ? ' is-read' : ''}" data-act="read" aria-pressed="${!!rm}" title="${rm ? (rm.read_at ? 'Lu le ' + readDate(rm) : 'Lu') + ' : toucher pour marquer pas lu' : 'Marquer comme lu'}">${rm ? '✓ Lu' : 'Marquer lu'}</button>`;
  // Pas encore lu : « À lire » ou « En cours » ; lu : la date, modifiable (« lu cet été », pas le jour de la saisie).
  const rstate = me && !rm ? cat.readingOf(ed.id, me) : null;
  const readingBtns = !me || rm ? '' : `<span class="reading-btns">${[['en_cours', '▶ En cours'], ['a_lire', 'À lire']].map(([k, l]) => `<button class="link${rstate === k ? ' on' : ''}" data-act="reading" data-state="${k}" aria-pressed="${rstate === k}">${l}</button>`).join('')}</span>`;
  const readDateBtn = me && ownRead ? `<button class="link read-date" data-act="read-date" title="Changer la date de lecture">${ownRead.read_at ? `lu le ${h(readDate(ownRead))}` : 'lu, date inconnue'}${ownRead.source ? ` · ${h(ownRead.source)}` : ''}</button>` : '';
  const manage = `<details class="manage"><summary class="btn">⋯ Gérer</summary><div class="manage-menu" role="menu">
      ${canEdit() && copies.some((c) => !cat.loans.has(c.id)) ? '<button role="menuitem" data-act="lend">Prêter…</button>' : ''}
      ${me && !isInt && entry && !entry.out_of_numbering && Number(entry.number) > 1 ? `<button role="menuitem" data-act="read-upto">Lu jusqu’ici (T.1 à ${h(entry.number)})</button>` : ''}
      ${me && canEdit() && users.length > 1 ? '<button role="menuitem" data-act="read-by">Lu par…</button>' : ''}
      ${me && canEdit() && !mine && users.length > 1 ? '<button role="menuitem" data-act="wish-for">Envie de…</button>' : ''}
      ${canEdit() ? '<button role="menuitem" data-act="share">Partager la fiche…</button>' : ''}
      <hr role="separator">
      ${canEdit() ? `${copies.map((c, i) => `<button role="menuitem" data-edit-copy="${h(c.id)}">${h(copyLabel(c, i, copies))}</button>`).join('')}
      <button role="menuitem" data-act="edit">Corriger la fiche</button>
      <button role="menuitem" data-act="cover">Changer la couverture</button>` : ''}
      ${entry && others ? `<button role="menuitem" data-act="editions">Autres éditions de ce tome (${others})</button>` : ''}
      ${mineUnverified && ed.isbn13 ? `<button role="menuitem" data-act="confirm-ed" title="À comparer au dos du livre">C’est bien celle-ci : ${h([publisher, year].filter(Boolean).join(' '))}${publisher || year ? ', ' : ''}EAN …${h(ed.isbn13.slice(-4))}</button>` : ''}
      ${mine && canEdit() && entries.length ? `<button role="menuitem" data-act="place">Changer le numéro de tome</button>` : ''}
    </div></details>`;
  // La série en bandeau : tous les tomes, celui-ci entouré ; un tome couvert par une intégrale montre sa propre couverture.
  let strip = '';
  if (s && !entry.out_of_numbering) {
    const tiles = cat.grid(s.id).filter((t) => t.regular);
    strip = `<section class="shelf in-series"><div class="shelf-h"><h2>${h(s.name)}</h2><button class="link more" data-series="${h(s.id)}">La série ›</button></div><div class="strip-wrap"><button class="strip-nav prev" aria-label="Précédents" tabindex="-1">‹</button><div class="strip">${tiles
      .map((t) => {
        const viaInt = t.inIntegrale && !t.single;
        const ed2 = t.state === 'possede' && !viaInt ? cat.editions.get(t.copies[0].edition_id) : t.edition;
        const ns = viaInt ? numbersIn(t.integrale.id, s.id) : '';
        const dt = t.state === 'manquant' && cat.doubt(s.id, t.entry);
        const pills = `<span class="pill num">${h(t.entry.number)}</span>${viaInt ? `<span class="pill int" title="Dans l’intégrale ${h(ns)}">intégrale ${h(ns)}</span>` : ''}${t.state === 'manquant' ? `<span class="state${dt ? ' doute' : ''}">${dt ? 'À vérifier' : 'Manque'}</span>` : t.state === 'a_paraitre' ? '<span class="state">À paraître</span>' : ''}${me && (cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.readOf(id, me)) ? '<span class="pill read" title="Lu">✓</span>' : ''}`;
        return card({ attrs: `data-tile-of="${h(t.entry.id)}"`, cls: `tile ${t.state}${entries.some((e) => e.id === t.entry.id) ? ' focus' : ''}`, cov: cover(ed2), pills, title: entryTitle(t.entry, s) || `Tome ${t.entry.number}` });
      })
      .join('')}</div><button class="strip-nav next" aria-label="Suivants" tabindex="-1">›</button></div></section>`;
  }
  const hasCover = !!coverSrc;
  const subtitle = usefulSubtitle(ed.subtitle, h1);
  // Tomes voisins (←/→ et boutons ‹ ›) : on remplace l'adresse, l'historique reste celui d'où l'on vient.
  const tilesOf = s ? cat.grid(s.id).filter((t) => t.regular) : [];
  let prev = null;
  let next = null;
  if (s && entry && !entry.out_of_numbering) {
    // Une intégrale couvre plusieurs tomes : on part du plus petit (‹) et du plus grand (›) qu'elle contient,
    // et on saute toute cible qui ramènerait sur cette même fiche.
    const own = new Set(entries.map((e) => e.id));
    const idx = tilesOf.map((t, i) => (own.has(t.entry.id) ? i : -1)).filter((i) => i >= 0);
    const target = (t) => ({ id: (t.state === 'possede' ? t.copies[0].edition_id : t.edition?.id) ?? '', n: t.entry.number });
    const walk = (from, step) => {
      for (let i = from; i >= 0 && i < tilesOf.length; i += step) {
        const x = target(tilesOf[i]);
        if (x.id && x.id !== ed.id) return x;
      }
      return null;
    };
    if (idx.length) {
      prev = walk(Math.min(...idx) - 1, -1);
      next = walk(Math.max(...idx) + 1, 1);
    }
  }
  const neighbours = prev?.id || next?.id
    ? `<p class="neighbours">${prev?.id ? `<button class="link" data-nb="${h(prev.id)}" aria-label="Tome précédent : T.${h(prev.n)}">‹ T.${h(prev.n)}</button>` : ''}${prev?.id && next?.id ? '<span aria-hidden="true">·</span>' : ''}${next?.id ? `<button class="link" data-nb="${h(next.id)}" aria-label="Tome suivant : T.${h(next.n)}">T.${h(next.n)} ›</button>` : ''}</p>`
    : '';
  const by = authorsByRole(ed.id);
  page.innerHTML = `<div class="page book-page${mine ? '' : ' missing'}">
    ${backdrop(ed)}
    ${crumbs(s ? [`<button class="link" data-series="${h(s.id)}">${h(s.name)}</button>`, h(h1.startsWith(`${s.name} · `) ? h1.slice(s.name.length + 3) : h1)] : [h(h1)])}
    <section class="hero${hasCover ? '' : ' no-cover'}">
      <div class="hero-cv">${cover(ed, 'hero')}${coverNote}</div>
      <div class="info">
        <h1>${h(h1)}</h1>
        ${subtitle ? `<div class="subtitle">${h(subtitle)}</div>` : ''}
        ${by ? `<div class="by">${by}</div>` : ''}
        ${inSeries}
        ${contains}
        <div class="state-row"><p class="state-line">${stateLine}</p>${neighbours}</div>
        ${editionLine}
        ${copiesHtml}
        ${loansHtml}
        ${!mine ? `<p class="price-line${oldOnly ? ' wrap' : ''}">${oldOnly ? h(oldEditionNote(ed)) : priceLine(ed, { ean: false })}</p>${ean && !oldOnly ? `<p class="ean-line">EAN <button class="ean" data-act="copy-ean" title="Copier l’EAN">${h(ean)}</button></p>` : ''}<p class="shop-line"><a class="link" href="${h(bookshopUrl(ed, entry, s))}" target="_blank" rel="noopener">Voir chez un libraire ↗</a></p>` : ''}
        ${mine
          ? `<div class="actions book-actions">${buyActions}${readBtn}${readDateBtn}${readingBtns}${readBy}${manage}</div>`
          : `<div class="actions book-actions">${buyActions}${manage}</div><p class="sub-actions">${[wishBtn, readBtn.replace('class="btn', 'class="link'), readDateBtn, readBy, wishNote].filter(Boolean).join('<span aria-hidden="true">·</span>')}</p>`}
        ${!mine && others ? `<p class="others-line"><button class="link" data-act="editions">Autres éditions de ce tome (${others})</button></p>` : ''}
        <div class="meta">${chips}</div>
        ${techline}
        ${ed.description ? `<p class="desc clamp">${h(ed.description)}</p><button class="link desc-more" data-act="desc-more" hidden>Lire la suite</button>` : ''}
      </div>
    </section>
    ${strip}
  </div>`;
  page.onchange = null;
  page.onclick = async (e) => {
    if (route.kind !== 'book') return;
    if (manageAsSheet(e, page)) return;
    const item = e.target.closest('.manage-menu button');
    if (item) $('details.manage', page).open = false;
    if (e.target.closest('[data-act=edit]')) return openEditBook(ed.id);
    if (e.target.closest('[data-act=cover]')) return openCoverSheet(ed);
    if (e.target.closest('[data-act=read-by]')) return openReadBySheet(ed);
    if (e.target.closest('[data-act=share]')) return openShareSheet('livre', ed.id, displayTitle(ed));
    if (e.target.closest('[data-act=wish]')) return setWish(ed, !cat.wishByEdition.get(ed.id)?.has(me));
    if (e.target.closest('[data-act=wish-for]')) return openWishForSheet(ed);
    if (e.target.closest('[data-act=lend]')) return openLendSheet(ed, copies.filter((c) => !cat.loans.has(c.id)));
    const ret = e.target.closest('[data-return]')?.dataset.return;
    if (ret) return returnLoan(ret);
    if (e.target.closest('[data-act=bought]')) return openBoughtSheet(ed, entry, s);
    if (e.target.closest('[data-act=place-doubt]')) return openPlaceSheet(doubt.ed, s.id);
    if (e.target.closest('[data-act=place]')) return openPlaceSheet(ed, entries[0].series_id);
    if (e.target.closest('[data-act=editions]')) return openEditionsSheet(entry, copies);
    if (e.target.closest('[data-act=copy-ean]')) return copyEan(ean);
    if (e.target.closest('[data-act=read]')) return !mine && !cat.readMark(ed.id, me) ? openReadElsewhere({ ed }) : setRead(ed, !cat.readMark(ed.id, me));
    const rb = e.target.closest('[data-act=reading]');
    if (rb) return setReading(ed, cat.readingOf(ed.id, me) === rb.dataset.state ? null : rb.dataset.state);
    if (e.target.closest('[data-act=read-date]')) return openReadDateSheet(ed);
    if (e.target.closest('[data-act=read-upto]')) return readUpTo(ed, entry);
    if (e.target.closest('[data-act=basket]')) {
      if (basket.has(basketKey)) basket.delete(basketKey);
      else basket.add(basketKey);
      saveBasket();
      renderBookPage(editionId);
      updateBasketBadge();
      return toast(basket.has(basketKey) ? 'Ajouté au panier (À acheter)' : 'Retiré du panier');
    }
    if (e.target.closest('[data-act=confirm-ed]')) return confirmEdition(mineUnverified, ed);
    if (e.target.closest('[data-act=desc-more]')) {
      $('.desc', page).classList.remove('clamp');
      return e.target.remove();
    }
    const nb = e.target.closest('[data-nb]')?.dataset.nb;
    if (nb) return goto(`#livre/${encodeURIComponent(nb)}`, { replace: true });
    const as = e.target.closest('[data-assoc]')?.dataset.assoc;
    if (as) return startAssoc([as], `copie:${as}`);
    const ec = e.target.closest('[data-edit-copy]')?.dataset.editCopy;
    if (ec) return openCopySheet(ed, copies.find((c) => c.id === ec));
    const sn = e.target.closest('.strip-nav');
    if (sn) {
      const st = $('.strip', sn.closest('.shelf'));
      return st.scrollBy({ left: (sn.classList.contains('prev') ? -1 : 1) * (st.clientWidth - 128), behavior: smooth() });
    }
    const t = e.target.closest('[data-tile-of]')?.dataset.tileOf;
    if (t) {
      const tile = tilesOf.find((x) => x.entry.id === t);
      const target = tile?.state === 'possede' && !(tile.inIntegrale && !tile.single) ? tile.copies[0].edition_id : tile?.edition?.id ?? tile?.copies[0]?.edition_id;
      // Un autre tome de la même série : on remplace l'adresse (le retour ramène d'où l'on venait).
      if (target && target !== ed.id) goto(`#livre/${encodeURIComponent(target)}`, { replace: true });
      else if (!target) openSeries(s.id, t);
    }
  };
  // Le tome courant au milieu du bandeau, sans faire défiler la page.
  const st = $('.in-series .strip', page);
  const f = st && $('.focus', st);
  if (f) requestAnimationFrame(() => {
    st.scrollLeft = f.offsetLeft - st.offsetLeft - (st.clientWidth - f.clientWidth) / 2;
    updateStripNav(st);
  });
  // ←/→ : tome précédent ou suivant.
  page.dataset.prev = prev?.id ?? '';
  page.dataset.next = next?.id ?? '';
  // Description repliée à 4 lignes : « Lire la suite » seulement si elle dépasse.
  const desc = $('.desc.clamp', page);
  if (desc) requestAnimationFrame(() => {
    if (desc.scrollHeight > desc.clientHeight + 4) $('.desc-more', page).hidden = false;
    else desc.classList.remove('clamp');
  });
}

/** « Je confirme cette édition » (menu Gérer) : l'exemplaire importé est cette édition-là, sans scanner. */
async function confirmEdition(c, ed) {
  if (!c || c.owner !== me || !ed.isbn13) return;
  await store.putPending('copy', { ...c, edition_id: ed.id, edition_verified: 1, updated_at: Date.now() });
  await sync.queue({ kind: 'confirm_copy', copy_id: c.id, isbn: ed.isbn13 });
  await reload();
  toast('Édition confirmée', {
    label: 'Annuler',
    run: async () => {
      if (await sync.unqueue((o) => o.kind === 'confirm_copy' && o.copy_id === c.id)) {
        await store.restoreRow('copy', c);
        await reload();
        toast('Confirmation annulée');
      } else toast('Déjà envoyé : corrigez depuis « Autres éditions de ce tome »');
    },
  }, 8000);
}

/** Pastille de l'onglet À acheter : le nombre de tomes dans le panier. */
function updateBasketBadge() {
  const n = basketLive().length;
  for (const b of $$('.tabbar [data-tab=buy]')) {
    let badge = $('.badge', b);
    if (!badge) {
      badge = document.createElement('span');
      badge.className = 'badge';
      $('.i', b)?.append(badge);
    }
    badge.hidden = !n;
    badge.textContent = n;
    b.setAttribute('aria-label', n ? `À acheter, ${n} dans le panier` : 'À acheter');
  }
}

/** Un menu « ⋯ Gérer » s'ouvre en feuille (téléphone : la page ne peut pas recouvrir la barre d'onglets). */
function manageAsSheet(e, page) {
  const sum = e.target.closest('details.manage > summary');
  if (!sum || !narrow()) return false;
  e.preventDefault();
  openManageSheet(sum);
  return true;
}

function openManageSheet(sum) {
  const items = $$('.manage-menu button', sum.parentElement);
  // Les séparateurs du menu (actions courantes, puis corrections) se retrouvent dans la feuille.
  const nodes = $$('.manage-menu > button, .manage-menu > hr', sum.parentElement);
  openSheet(`<h2>Gérer</h2><div class="sheet-menu">${nodes.map((n) => (n.tagName === 'HR' ? '<hr>' : `<button class="btn" data-mi="${items.indexOf(n)}">${n.innerHTML}</button>`)).join('')}</div>`);
  sheetReturn = sum;
  $('#sheet').onclick = (ev) => {
    const mi = ev.target.closest('[data-mi]')?.dataset.mi;
    if (mi == null) return;
    closeSheet();
    items[Number(mi)].click();
  };
}

/** Copie dans le presse-papiers ; s'il est refusé, `fallback` (ou rien). */
async function copyText(text, done, fallback = null) {
  try {
    await navigator.clipboard.writeText(text);
    toast(done);
  } catch {
    if (fallback) toast(fallback);
  }
}

const copyEan = (ean) => copyText(ean, 'EAN copié', `EAN ${h(ean)}`);

/**
 * « Je l'ai acheté » sur un tome manquant : on choisit pour qui, puis un exemplaire est ajouté sur cette édition,
 * à confirmer par un scan (pas d'ISBN envoyé : aucune recherche en ligne).
 */
function openBoughtSheet(ed, entry, s) {
  openSheet(`<h2>Ajouter ${s && entry ? `le T.${h(entry.number)} ${h(de(s.name))}` : 'ce livre'}</h2>
    <div class="add-head">${cover(ed, 'small')}<div><b>${h(entryTitle(entry, s) || ed.title)}</b><div class="sub">${priceLine(ed, { ean: false })}</div></div></div>
    <form id="bought-form" class="form">
      <label>Chez<select name="owner">${ownerOptions(me)}</select></label>
      <p class="hint">L’édition exacte sera à confirmer en scannant le code-barre.</p>
      <div class="actions"><button type="button" class="btn" data-act="cancel">Annuler</button><button class="btn primary">Ajouter</button></div>
    </form>`);
  const form = $('#bought-form');
  $('[data-act=cancel]', form).onclick = closeSheet;
  form.onsubmit = async (e) => {
    e.preventDefault();
    const owner = form.owner.value;
    closeSheet();
    await addTiles([entry.id], owner, ed.id);
  };
}

/**
 * Les éditions d'un tome, de la plus récente à la plus ancienne, avec leurs repères (édition actuelle,
 * 1re édition connue, jamais « EO » calculée). « C'est celle-ci » corrige l'édition d'un exemplaire
 * (le serveur va chercher sa fiche).
 */
function openEditionsSheet(entry, copies) {
  const eds = (cat.linksByEntry.get(entry.id) ?? []).map((id) => cat.editions.get(id)).sort((a, b) => yearOf(b) - yearOf(a));
  const ref = cat.displayEdition(entry.id);
  const dated = eds.filter((e) => yearOf(e));
  const oldest = dated.length > 1 ? dated[dated.length - 1] : null;
  const current = [...eds].filter((e) => !cat.isSpecial(e) && cat.entriesOf(e.id).length === 1 && yearOf(e)).sort((a, b) => yearOf(b) - yearOf(a))[0];
  const target = copies.find((c) => !c.edition_verified) ?? copies[0];
  const s = cat.series.get(entry.series_id);
  openSheet(`<h2>Éditions du tome ${h(entry.number ?? '')}${s ? ` ${h(de(s.name))}` : ''}</h2>
    <ul class="list editions">${eds.map((e) => {
      const own = cat.copiesOf(e.id);
      const tags = [
        own.some((c) => !c.edition_verified) ? '<span class="tone-muted">votre exemplaire · édition à confirmer</span>' : own.length ? '<span class="tone-ok">votre exemplaire</span>' : '',
        e.id === current?.id && 'édition actuelle', e.id === oldest?.id && '1re édition connue', cat.isSpecial(e) && 'édition spéciale',
        cat.entriesOf(e.id).length > 1 && 'intégrale',
      ].filter(Boolean);
      return `<li>${cover(e, 'small')}<div><b>${h([cat.publisherOf(e), yearOf(e) || ''].filter(Boolean).join(' · ') || e.title)}</b>
      <div class="sub">${editionFacts(e)}</div>
      ${tags.length ? `<div class="sub">${tags.join(' · ')}</div>` : ''}</div>
      ${target && e.isbn13 && e.id !== target.edition_id ? `<button class="btn small" data-pick-ed="${h(e.isbn13)}">C’est celle-ci</button>` : ''}</li>`;
    }).join('')}</ul>`);
  $('#sheet').onclick = async (e) => {
    const isbn = e.target.closest('[data-pick-ed]')?.dataset.pickEd;
    if (!isbn) return;
    await store.putPending('copy', { ...target, edition_id: cat.byIsbn.get(isbn)?.id ?? target.edition_id, edition_verified: 1, updated_at: Date.now() });
    await sync.queue({ kind: 'confirm_copy', copy_id: target.id, isbn });
    closeSheet();
    await reload();
    toast('Édition enregistrée');
  };
}

/** Réglages d'un exemplaire : propriétaire, statut, état, achat, valeur, EO, dédicace, notes. */
function openCopySheet(ed, c) {
  const tags = copyTags(c.notes);
  const money = (cents) => (cents != null ? (cents / 100).toFixed(2).replace('.', ',') : '');
  openSheet(`<h2>Exemplaire de « ${h(ed.title)} »</h2>
    <form id="copy-form" class="form">
      <div class="row">
        <label>Propriétaire<select name="owner">${ownerOptions(c.owner)}</select></label>
        <label>Statut<select name="status">${Object.entries(STATUS).map(([k, l]) => `<option value="${k}" ${k === c.status ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
      </div>
      <div class="row">
        <label>État<select name="condition"><option value="">Non précisé</option>${Object.entries(CONDITIONS).map(([k, l]) => `<option value="${k}" ${k === c.condition ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
        <label>Acheté en<input type="month" name="purchase_date" value="${h(String(c.purchase_date ?? '').slice(0, 7))}"></label>
      </div>
      <div class="row">
        <label>Prix payé (€)<input name="paid" inputmode="decimal" value="${money(c.purchase_price_cents)}" placeholder="0,00"></label>
        <label>Cote de revente (€) <span class="sub">(estimation à vous)</span><input name="value" inputmode="decimal" value="${money(c.estimated_value_cents)}" placeholder="0,00"></label>
      </div>
      <div class="row checks">
        <label class="chk"><input type="checkbox" name="eo" ${tags.eo ? 'checked' : ''}> Édition originale (EO)</label>
        <label class="chk"><input type="checkbox" name="signed" ${tags.signed ? 'checked' : ''}> Dédicacé</label>
        <label class="chk"><input type="checkbox" name="exlibris" ${tags.exlibris ? 'checked' : ''}> Ex-libris</label>
      </div>
      <div class="row checks">
        <label class="chk"><input type="checkbox" name="tt" ${tags.tt ? 'checked' : ''}> Tirage de tête / limité</label>
        <label class="tt-num">n°<input name="ttNum" value="${h(tags.ttNum)}" placeholder="12/500" autocomplete="off"></label>
      </div>
      <label>Notes<textarea name="notes" rows="2">${h(tags.text)}</textarea></label>
      <p class="warn" id="copy-error" role="alert" hidden></p>
      <div class="actions"><button type="button" class="btn danger" data-act="del">Retirer de la bibliothèque</button><button class="btn primary">Enregistrer</button></div>
    </form>`);
  const form = $('#copy-form');
  form.onsubmit = async (e) => {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(form));
    const paid = parseAmount(f.paid, 'Prix payé');
    const value = parseAmount(f.value, 'Cote de revente');
    if (formError(form, '#copy-error', paid.error ? ['paid', paid.error] : value.error ? ['value', value.error] : null)) return;
    const next = {
      owner: f.owner, status: f.status, condition: f.condition || null, purchase_date: f.purchase_date || null,
      // Un champ vidé part à null : le serveur l'efface vraiment.
      purchase_price_cents: paid.cents, estimated_value_cents: value.cents,
      notes: copyNotes({ eo: !!f.eo, signed: !!f.signed, tt: !!f.tt || !!f.ttNum?.trim(), ttNum: f.ttNum ?? '', exlibris: !!f.exlibris }, f.notes) ?? (c.notes ? '' : null),
    };
    const changed = Object.fromEntries(Object.entries(next).filter(([k, v]) => (v ?? null) !== (c[k] ?? null)));
    if (Object.keys(changed).length) {
      await store.putPending('copy', { ...c, ...changed, updated_at: Date.now() });
      await sync.queue({ kind: 'update_copy', copy_id: c.id, ...changed });
    }
    closeSheet();
    await reload();
    toast('Enregistré');
  };
  $('[data-act=del]', form).onclick = async () => {
    await store.putPending('copy', { ...c, deleted_at: Date.now() });
    await sync.queue({ kind: 'delete_copy', copy_id: c.id });
    closeSheet();
    await reload();
    toast('Exemplaire retiré', {
      label: 'Annuler',
      run: async () => {
        await store.putPending('copy', { ...c, deleted_at: null });
        await sync.queue({ kind: 'restore_copy', copy_id: c.id });
        await reload();
      },
    }, 8000);
  };
}

/** Correction d'une fiche : les champs changés sont verrouillés côté serveur contre les mises à jour automatiques. */
/**
 * Changer la couverture : celles des sources pour cet ISBN côte à côte (un poche réimprimé garde son ISBN et change
 * de couverture), ou une photo du livre. Le choix est verrouillé côté serveur ; il faut être en ligne.
 */
async function openCoverSheet(ed, { after } = {}) {
  openSheet(`
    <h2>Changer la couverture</h2>
    <p class="sub">Un même ISBN peut changer de couverture au fil des réimpressions : touchez la vôtre, ou prenez le livre en photo.</p>
    <div class="cover-picks" aria-live="polite"><p class="sub">${sync.state.online ? 'Recherche des couvertures…' : 'Hors ligne : réessayez une fois connecté.'}</p></div>
    <div class="actions"><label class="btn primary cover-photo">Prendre en photo ou choisir une image<input type="file" accept="image/*" hidden></label><button class="btn" data-act="close">${after ? 'Retour' : 'Fermer'}</button></div>`);
  const sheet = $('#sheet');
  const picks = $('.cover-picks', sheet);
  const done = async (res) => {
    await res.json();
    closeSheet();
    toast('Couverture changée');
    await sync.sync();
    if (after) {
      await reload();
      after();
    }
  };
  const fail = (err) => toast(`Couverture non changée : ${h(err.message)}`);
  sheet.onclick = async (e) => {
    if (e.target.closest('[data-act=close]')) return after ? after() : closeSheet();
    const pick = e.target.closest('[data-url]');
    if (!pick) return;
    picks.classList.add('busy');
    try {
      await done(await sync.api(`/api/covers/${encodeURIComponent(ed.id)}`, { method: 'POST', body: JSON.stringify({ url: pick.dataset.url }), timeout: 30000 }));
    } catch (err) {
      picks.classList.remove('busy');
      fail(err);
    }
  };
  sheet.onchange = async (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    picks.classList.add('busy');
    try {
      // Réduite ici (une photo de téléphone pèse plusieurs Mo) ; le navigateur applique l'orientation de la photo.
      const bmp = await createImageBitmap(file);
      const k = Math.min(1, 1200 / bmp.height);
      const cv = Object.assign(document.createElement('canvas'), { width: Math.round(bmp.width * k), height: Math.round(bmp.height * k) });
      cv.getContext('2d').drawImage(bmp, 0, 0, cv.width, cv.height);
      const blob = await new Promise((ok) => cv.toBlob(ok, 'image/jpeg', 0.85));
      await done(await sync.api(`/api/covers/${encodeURIComponent(ed.id)}`, { method: 'PUT', body: blob, headers: { 'Content-Type': 'image/jpeg' }, timeout: 60000 }));
    } catch (err) {
      picks.classList.remove('busy');
      fail(err);
    }
  };
  if (!sync.state.online) return;
  let list = [];
  try {
    list = (await (await sync.api(`/api/covers/${encodeURIComponent(ed.id)}`)).json()).candidates;
  } catch (err) {
    picks.innerHTML = `<p class="sub">${h(err.message)}</p>`;
    return;
  }
  picks.innerHTML = list.map((c) => `<button class="cover-pick" data-url="${h(c.url)}" hidden><img alt="" src="${h(c.url)}" referrerpolicy="no-referrer"><span>${h(c.source)}</span></button>`).join('')
    + '<p class="sub none">Aucune couverture trouvée : prenez le livre en photo.</p>';
  // Une source qui ne connaît pas l'ISBN rend une erreur ou une vignette « pas d'image » : on ne la montre pas.
  const settle = () => picks.classList.toggle('found', !!$('.cover-pick:not([hidden])', picks));
  settle();
  for (const b of picks.querySelectorAll('.cover-pick')) {
    const img = $('img', b);
    const check = () => {
      b.hidden = !(img.naturalWidth >= 200 && img.naturalHeight >= 250);
      settle();
    };
    if (img.complete) check();
    else {
      img.onload = check;
      img.onerror = check;
    }
  }
}

/** « Chercher les infos » : le serveur interroge catalogues et libraire pour ce livre, tout de suite. */
async function fetchInfos(btn, ed, done) {
  if (!sync.state.online) return toast('Hors ligne : réessayez une fois connecté');
  btn.disabled = true;
  btn.textContent = 'Recherche…';
  try {
    const { filled } = await (await sync.api(`/api/editions/${encodeURIComponent(ed.id)}/complete`, { method: 'POST', timeout: 90000 })).json();
    if (filled.length) {
      await sync.sync();
      await reload();
    }
    const t = displayTitle(cat.editions.get(ed.id));
    toast(filled.length ? `${h(t)} : ${filled.join(', ')}` : PROVISIONAL.test(ed.title ?? '') ? 'Pas encore connu des catalogues : nouvel essai chaque jour' : 'Rien de plus à ajouter');
    if (btn.isConnected) done(filled);
  } catch (err) {
    toast(`Recherche impossible : ${h(err.message)}`);
  }
  btn.disabled = false;
  btn.textContent = 'Chercher les infos';
}

function openEditBook(editionId, { after, typed = {} } = {}) {
  const ed = cat.editions.get(editionId);
  // Titre provisoire (« Code-barre … (à compléter) ») : champ vide, le code reste visible en indication.
  const provisional = PROVISIONAL.test(ed.title ?? '');
  const fields = [
    ['title', 'Titre', provisional ? '' : ed.title],
    ['subtitle', 'Sous-titre', ed.subtitle],
    ['publisher', 'Éditeur', ed.publisher],
    ['published', 'Parution (année)', ed.published],
  ];
  openSheet(`
    <h2>Corriger la fiche</h2>
    <p class="sub">Vos corrections ne seront plus écrasées par la BnF ni les autres sources.</p>
    ${ed.isbn13 ? '<p><button type="button" class="btn small" id="edit-fetch">Chercher les infos</button></p>' : ''}
    <form id="edit-form" class="form">
      ${fields.map(([k, l, v]) => `<label>${l}<input name="${k}" value="${h(v ?? '')}" maxlength="${EDIT_LIMITS.text}" ${k === 'title' ? `required${provisional ? ` placeholder="${h(ed.title.replace(/\s*\(à compléter\)$/, ''))}"` : ''}` : ''}${k === 'published' ? ' placeholder="2004"' : ''}></label>`).join('')}
      <div class="row">
        <label>Type<select name="book_type">${Object.entries(TYPES).map(([k, l]) => `<option value="${k}" ${k === ed.book_type ? 'selected' : ''}>${l}</option>`).join('')}</select></label>
        <label>Pages<input name="pages" inputmode="numeric" value="${h(ed.pages ?? '')}"></label>
        <label>Prix éditeur (€)<input name="price" inputmode="decimal" value="${ed.price_cents != null ? (ed.price_cents / 100).toFixed(2).replace('.', ',') : ''}"></label>
      </div>
      <p class="hint">Auteurs, collection, ISBN : bientôt.</p>
      <p class="warn" id="edit-error" role="alert" hidden></p>
      <div class="actions"><button type="button" class="btn" data-act="cancel">Annuler</button><button class="btn primary">Enregistrer</button></div>
    </form>`);
  const form = $('#edit-form');
  $('[data-act=cancel]', form).onclick = () => (after ? after() : closeSheet());
  // Des infos trouvées : le formulaire se rouvre avec elles, sauf dans les champs que la personne avait changés.
  const values = () => Object.fromEntries(new FormData(form));
  const start = values();
  for (const [k, v] of Object.entries(typed)) form.elements[k].value = v;
  const find = $('#edit-fetch');
  if (find) find.onclick = () => fetchInfos(find, ed, (filled) => filled.length && openEditBook(editionId, { after, typed: typedFields(start, values()) }));
  form.onsubmit = async (e) => {
    e.preventDefault();
    // Titre fait d'espaces, pages ou prix impossibles : refusés ici comme par le serveur. Un champ vidé efface
    // la valeur (null), comme dans la feuille de l'exemplaire.
    const r = editionChanges(Object.fromEntries(new FormData(form)), ed, { provisional });
    const err = $('#edit-error', form);
    err.hidden = !r.error;
    if (r.error) {
      err.textContent = r.error;
      form.elements[r.field]?.focus();
      return;
    }
    const changed = r.changed;
    if (!Object.keys(changed).length) return after ? after() : closeSheet();
    await store.putPending('edition', { ...ed, ...changed, updated_at: Date.now() });
    await sync.queue({ kind: 'update_edition', edition_id: editionId, edition: changed });
    closeSheet();
    await reload();
    toast('Fiche corrigée');
    after?.();
  };
}

// --- À acheter : une carte par série, un panier, une liste à copier ---

// Panier commun du foyer, synchronisé : ce que l'un coche en magasin, l'autre le voit. `basket` est la vue
// (serveur + changements pas encore envoyés) ; saveBasket() envoie la différence avec la vue précédente.
const basket = new Set();
/** Qui a mis chaque article au panier (clé → identifiant). */
const basketBy = new Map();
let basketSeen = new Set();
// Ancien panier propre à l'appareil : versé une fois dans le panier commun (au premier chargement).
let basketMigrate = [];
const basketPending = (() => {
  try {
    const p = JSON.parse(localStorage.getItem('tranche.panier.attente')) ?? {};
    basketMigrate = JSON.parse(localStorage.getItem('tranche.panier')) ?? [];
    for (const k of basketMigrate) p[k] = true;
    localStorage.removeItem('tranche.panier');
    return p;
  } catch {
    return {};
  }
})();
function keepPending() {
  try {
    localStorage.setItem('tranche.panier.attente', JSON.stringify(basketPending));
  } catch {
    /* navigation privée */
  }
}
function rebuildBasket(rows) {
  const server = new Set(rows.filter((r) => !r.deleted_at).map((r) => r.id));
  basketBy.clear();
  for (const r of rows) if (!r.deleted_at) basketBy.set(r.id, r.added_by);
  // Lecteur : un reste de panier local (refusé par le serveur) disparaît, même après rechargement.
  const view = basketView(server, basketPending, { readOnly: !canEdit() });
  keepPending();
  basket.clear();
  for (const k of view) basket.add(k);
  basketSeen = new Set(basket);
  if (canEdit()) for (const key of basketMigrate.splice(0)) sync.queue({ kind: 'basket', key, on: true }).catch(() => {});
}
/** Opérations refusées par le serveur : le panier local reprend l'état du serveur au lieu de rester coché. */
function basketRefused(ops) {
  forgetRefused(basketPending, ops);
  keepPending();
}
function saveBasket() {
  if (!canEdit()) {
    // Lecture seule : rien n'est enregistré, la vue revient à l'état connu.
    basket.clear();
    for (const k of basketSeen) basket.add(k);
    return;
  }
  const ops = [];
  for (const k of basket) if (!basketSeen.has(k)) ops.push([k, true]);
  for (const k of basketSeen) if (!basket.has(k)) ops.push([k, false]);
  basketSeen = new Set(basket);
  if (!ops.length) return;
  for (const [k, on] of ops) {
    basketPending[k] = on;
    if (on) basketBy.set(k, me);
  }
  keepPending();
  (async () => {
    for (const [key, on] of ops) await sync.queue({ kind: 'basket', key, on });
    sync.sync();
  })().catch(() => {});
}

/**
 * Ce qu'il reste à acheter, série par série (séries suivies seulement) : les albums manquants (trous), la suite,
 * les numéros absents du catalogue, et à part les tomes « à vérifier » qu'une intégrale non rangée contient sans doute.
 */
/** Prix de référence d'une série aujourd'hui : médiane des prix neufs relevés chez les libraires sur ses tomes
 * simples, sinon le prix éditeur de son édition la plus récente. Sert à estimer les tomes sans prix récent. */
const priceRefs = new Map();
function seriesPriceRef(seriesId) {
  if (priceRefs.has(seriesId) && priceRefs.get(seriesId).gen === cat) return priceRefs.get(seriesId).v;
  const eds = new Set();
  for (const en of cat.entriesBySeries.get(seriesId) ?? []) for (const id of cat.linksByEntry.get(en.id) ?? []) eds.add(cat.editions.get(id));
  // Un album simple : ni intégrale, ni coffret, ni millésime (même mal rangés comme un seul tome), ni goodie.
  const notAlbum = /int[ée]grale|mill[ée]sime|coffret|luxe|tirage|collector|fourreau|[ée]dition sp[ée]ciale|recueil/i;
  const simple = [...eds].filter((e) => e && !cat.isSpecial(e) && cat.entriesOf(e.id).length === 1
    && !notAlbum.test(`${e.title} ${e.subtitle ?? ''} ${e.collection ?? ''}`) && !(e.pages > 0 && (e.pages < 20 || e.pages > 120)));
  const cur = simple.map((e) => e.current_price_cents).filter((x) => x > 0).sort((a, b) => a - b);
  let v = cur.length ? cur[Math.floor(cur.length / 2)] : null;
  if (v == null) {
    // Médiane des trois éditions datées les plus récentes : une édition anniversaire isolée ne fausse pas tout.
    const latest = simple.filter((e) => e.price_cents > 0 && yearOf(e)).sort((a, b) => yearOf(b) - yearOf(a)).slice(0, 3).map((e) => e.price_cents).sort((a, b) => a - b);
    v = latest.length ? latest[Math.floor(latest.length / 2)] : null;
  }
  priceRefs.set(seriesId, { gen: cat, v });
  return v;
}

/** Budget d'un tome : prix neuf relevé, prix éditeur récent, ou estimation d'après la série (jamais sous le vieux prix). */
function tomeBudget(ed, seriesId) {
  // Seule édition connue du tome = une intégrale, un coffret ou un luxe : son prix n'est pas celui de l'album.
  if (cat.isBundle(ed)) ed = null;
  if (ed?.current_price_cents > 0) return { cents: ed.current_price_cents, est: false };
  if (ed?.price_cents > 0 && !isOldPrice(ed)) return { cents: ed.price_cents, est: false };
  const ref = seriesPriceRef(seriesId);
  const old = ed?.price_cents > 0 ? ed.price_cents : 0;
  const cents = Math.max(ref ?? 0, old);
  return cents ? { cents, est: true } : null;
}

function buyGroups({ household = false } = {}) {
  const groups = [];
  let ignored = 0;
  // « Mes livres » : seulement les séries où la personne a des livres (pas les BD d’Alice chez Bob). Le panier, lui,
  // est commun : il se calcule sur tout le foyer (household).
  const who = !household && ui.owner && ui.owner !== 'commun' ? ui.owner : null;
  const hers = who ? new Set(cat.copies.filter((c) => c.owner === who).flatMap((c) => cat.entriesOf(c.edition_id).map((e) => e.series_id))) : null;
  for (const s of cat.ownedSeries()) {
    if (hers && !hers.has(s.id)) continue;
    if (!s.followed) {
      ignored++;
      continue;
    }
    const st = cat.seriesState(s.id);
    const tiles = cat.grid(s.id).filter((t) => t.regular);
    const lastOwned = tiles.map((t, i) => (t.state === 'possede' ? i : -1)).reduce((a, b) => Math.max(a, b), -1);
    const doubtful = (t) => !!cat.doubt(s.id, t.entry);
    const missing = tiles.filter((t) => t.state === 'manquant');
    const verify = missing.filter(doubtful);
    const holes = missing.filter((t) => !doubtful(t) && tiles.indexOf(t) < lastOwned);
    const after = missing.filter((t) => !doubtful(t) && tiles.indexOf(t) > lastOwned);
    const soon = tiles.filter((t) => t.state === 'a_paraitre');
    const waiting = st.waiting ?? [];
    const ints = waiting.length ? cat.integralesFor(s.id) : [];
    const unknown = st.unknownPub;
    const pubs = new Set([...holes, ...after].map((t) => cat.publisherOf(t.edition)).filter(Boolean));
    const budgets = [...holes, ...after].map((t) => tomeBudget(t.edition, s.id)).concat(ints.map(({ ed }) => intBudget(ed)));
    const budget = { cents: budgets.reduce((a, b) => a + (b?.cents ?? 0), 0), n: holes.length + after.length + ints.length, est: budgets.filter((b) => b?.est).length, none: budgets.filter((b) => !b).length };
    if (holes.length || after.length || soon.length || verify.length || unknown.length || ints.length) groups.push({ s, st, holes, after, soon, verify, unknown, ints, waiting, budget, publisher: pubs.size === 1 ? [...pubs][0] : null });
  }
  groups.sort((a, b) => normalize(cat.universeOf(a.s) + a.s.name).localeCompare(normalize(cat.universeOf(b.s) + b.s.name)));
  return { groups, ignored };
}

/** Prix d'une intégrale proposée : son prix actuel ou son prix éditeur (pas d'estimation d'après les albums). */
const intBudget = (ed) => (ed?.current_price_cents > 0 ? { cents: ed.current_price_cents, est: false } : ed?.price_cents > 0 ? { cents: ed.price_cents, est: false } : null);

/** Panier : tomes (id de tome) et intégrales (« ed:<édition> ») pas encore possédés. */
/** Le contenu du panier commun (aussi ce qui n'est pas dans la vue « Pour moi »), chaque article retirable. */
function openBasketSheet(groups, keys) {
  const rows = [];
  for (const g of groups) {
    for (const t of [...g.holes, ...g.after]) if (keys.includes(t.entry.id)) {
      const ed = cat.isBundle(t.edition) ? null : t.edition;
      const b = tomeBudget(ed, g.s.id);
      rows.push({ key: t.entry.id, title: `${g.s.name} T.${t.entry.number}`, sub: [entryTitle(t.entry, g.s), b && `${b.est ? '≈ ' : ''}${euros(b.cents)}`, ed?.isbn13 && `EAN ${ed.isbn13}`].filter(Boolean).join('\u00a0· '), ed, by: basketBy.get(t.entry.id) });
    }
  }
  for (const k of keys.filter((x) => x.startsWith('ed:'))) {
    const ed = cat.editions.get(k.slice(3));
    if (ed) rows.push({ key: k, title: displayTitle(ed), sub: [intBudget(ed) && euros(intBudget(ed).cents), ed.isbn13 && `EAN ${ed.isbn13}`].filter(Boolean).join('\u00a0· '), ed, by: basketBy.get(k) });
  }
  const render = () => rows.filter((r) => basket.has(r.key)).map((r) => `<li>${cover(r.ed, 'small')}<div><b>${h(r.title)}</b><div class="sub">${h(r.sub)}${r.by ? `\u00a0· ${r.by === me ? 'vous' : h(ownerName(r.by))}` : ''}</div></div><button class="btn small" data-rm="${h(r.key)}">Retirer</button></li>`).join('');
  openSheet(`<h2>Panier commun</h2><p class="sub">Ce que le foyer a mis au panier, même hors de votre vue.</p><ul class="list basket-list" id="basket-list">${render()}</ul><div class="actions"><button class="btn" data-act="close">Fermer</button></div>`);
  $('#sheet').onclick = (e) => {
    if (e.target.closest('[data-act=close]')) return closeSheet();
    const k = e.target.closest('[data-rm]')?.dataset.rm;
    if (!k) return;
    basket.delete(k);
    saveBasket();
    updateBasketBadge();
    const html = render();
    if (!html) return closeSheet();
    $('#basket-list').innerHTML = html;
  };
}

/** « Panier commun · rempli par Bob et vous » : qui a mis quoi (le panier est partagé par le foyer). */
function basketWho(keys) {
  const by = [...new Set(keys.map((k) => basketBy.get(k)).filter(Boolean))];
  if (!by.length) return 'Panier commun du foyer';
  const names = by.map((u) => (u === me ? 'vous' : ownerName(u)));
  return `Panier commun · rempli par ${h(names.length > 1 ? `${names.slice(0, -1).join(', ')} et ${names.at(-1)}` : names[0])}`;
}

function basketLive() {
  return [...basket].filter((id) => (id.startsWith('ed:')
    ? cat.editions.get(id.slice(3)) && !cat.copiesOf(id.slice(3)).length
    : cat.entries.get(id) && !cat.copiesOfEntry(id).length));
}

/** « 25, 31, 34–36 » : des numéros en plages (aussi pour la carte d'une série). */
function numRanges(nums) {
  const runs = [];
  for (const n of [...nums].sort((a, b) => a - b)) {
    const last = runs[runs.length - 1];
    if (last && n === last[1] + 1) last[1] = n;
    else runs.push([n, n]);
  }
  return runs.map(([a, b]) => (a === b ? `${a}` : b === a + 1 ? `${a}, ${b}` : `${a}–${b}`));
}

/**
 * La liste à montrer au libraire, par éditeur : « EAN · Série T3 Titre · ≈ 16,50 € », au prix affiché à l'écran
 * (tomeBudget) ; `only` : les tomes du panier seulement. Tomes douteux et inconnus signalés à part (liste entière).
 */
function buyText(groups, { only = null } = {}) {
  // Au comptoir on cherche par série : une série reste d'un bloc, sous son éditeur principal ;
  // un tome paru ailleurs garde son éditeur sur sa ligne. « ≈ » seulement pour un prix estimé.
  const byPub = new Map();
  let n = 0;
  let total = 0;
  let anyEst = false;
  const extra = [];
  for (const g of groups) {
    const tomes = [...g.holes, ...g.after].filter((t) => !only || only.has(t.entry.id));
    if (tomes.length) {
      const pubs = tomes.map((t) => cat.publisherOf(t.edition) ?? g.publisher ?? 'Éditeur inconnu');
      const tally = new Map();
      for (const p of pubs) tally.set(p, (tally.get(p) ?? 0) + 1);
      const head = g.publisher ?? [...tally].sort((a, b) => b[1] - a[1])[0][0];
      const lines = tomes.map((t, i) => {
        const ed = cat.isBundle(t.edition) ? null : t.edition;
        const b = tomeBudget(ed, g.s.id);
        if (b?.est) anyEst = true;
        const ean = onlyOldEdition(ed) ? 'réédition à demander' : ed?.isbn13 ?? 'EAN inconnu';
        n++;
        total += b?.cents ?? 0;
        const tt = entryTitle(t.entry, g.s);
        const ttShort = tt && normalize(tt) !== normalize(g.s.name) ? shelfTitle(tt, g.s) : '';
        return [ean, `${g.s.name} T.${t.entry.number}${ttShort && normalize(ttShort) !== normalize(g.s.name) ? ` · ${ttShort}` : ''}`, pubs[i] !== head && pubs[i], b && `${b.est ? '≈ ' : ''}${euros(b.cents)}`].filter(Boolean).join(' · ');
      });
      (byPub.get(head) ?? byPub.set(head, []).get(head)).push(...lines);
    }
    for (const { ed } of g.ints ?? []) {
      if (only && !only.has(`ed:${ed.id}`)) continue;
      const b = intBudget(ed);
      n++;
      total += b?.cents ?? 0;
      const head = cat.publisherOf(ed) ?? g.publisher ?? 'Éditeur inconnu';
      const nums = numbersIn(ed.id, g.s.id);
      (byPub.get(head) ?? byPub.set(head, []).get(head)).push([ed.isbn13 ?? 'EAN inconnu', `${g.s.name} Intégrale${nums ? ` T.${nums.replace('-', ' à ')}` : ''}`, b && euros(b.cents)].filter(Boolean).join(' · '));
    }
    if (only) continue;
    if (g.unknown.length) extra.push(`${g.s.name} : T${numRanges(g.unknown).join(', ')} (titres à identifier)`);
    if (g.verify.length) {
      const ns = g.verify.map((t) => Number(t.entry.number));
      const ed = cat.doubt(g.s.id, g.verify[0].entry)?.ed;
      extra.push(`${g.s.name} : T${numRanges(ns).join(', ')} à vérifier (intégrale${ed ? ` « ${ed.title} »` : ''})`);
    }
  }
  const out = [];
  for (const [pub, lines] of [...byPub].sort((a, b) => a[0].localeCompare(b[0]))) out.push(pub, ...lines, '');
  if (extra.length) out.push('À demander ou vérifier', ...extra, '');
  out.push(`${n} livre${n > 1 ? 's' : ''} · ${anyEst ? '≈ ' : ''}${euros(total)}`);
  return out.join('\n');
}

// « Sautés » : les tomes manquants au milieu d'une série (avant le dernier qu'on a) ; « Manquants » sur la page d'une
// série compte aussi la suite, d'où deux mots différents.
const BUY_VIEWS = { prochains: 'Prochains', trous: 'Sautés', tout: 'Tout' };

/** Vue « Prochains » (le premier tome à acheter de chaque série) ou « Trous » (les albums manquants seulement). */
function buyView(g, view) {
  let v = g;
  if (view === 'prochains') {
    v = { ...g, holes: g.holes.slice(0, 1), after: g.holes.length ? [] : g.after.slice(0, 1), soon: [], verify: [], unknown: [] };
  } else if (view === 'trous') {
    v = { ...g, after: [], soon: [], unknown: [], verify: [] };
  }
  if (v === g) return g;
  const budgets = [...v.holes, ...v.after].map((t) => tomeBudget(t.edition, g.s.id)).concat((v.ints ?? []).map(({ ed }) => intBudget(ed)));
  v.budget = { cents: budgets.reduce((a, b) => a + (b?.cents ?? 0), 0), n: budgets.length, est: budgets.filter((b) => b?.est).length, none: budgets.filter((b) => !b).length };
  return v.holes.length || v.after.length || v.ints?.length ? v : null;
}

/** Filtre de la recherche sur « À acheter » : série, univers, éditeur, titres des tomes. */
function buyMatches(g, q) {
  const terms = normalize(q).split(' ').filter(Boolean);
  if (!terms.length) return true;
  const hay = normalize([g.s.name, g.s.universe, g.publisher, ...(g.ints ?? []).map((i) => i.ed.title), ...[...g.holes, ...g.after, ...g.soon].flatMap((t) => [entryTitle(t.entry, g.s), cat.publisherOf(t.edition)])].filter(Boolean).join(' '));
  return terms.every((t) => hay.includes(t));
}

const HEART_ICON = '<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10z"/></svg>';
/**
 * L'EAN d'une ligne d'achat, qui se copie d'un toucher : un vrai bouton, à côté du bouton de la ligne et pas dedans
 * (un contrôle dans un autre est interdit en HTML et illisible au lecteur d'écran ; WCAG 4.1.2).
 */
const eanButton = (ean) => `<button type="button" class="ean" data-ean="${h(ean)}" title="Copier l’EAN" aria-label="Copier l’EAN ${h(ean)}">EAN ${h(ean)}</button>`;

/** Le cœur d'une ligne d'achat : envie de cet album, à côté du panier (pas pour un tome sans édition connue). */
function wishChk(ed, label) {
  // Pas d'édition connue : un emplacement vide de même taille (la colonne d'actions ne se décale jamais).
  if (!ed || !me) return '<span class="wish-chk empty" aria-hidden="true"></span>';
  const on = !!cat.wishByEdition.get(ed.id)?.has(me);
  return `<button type="button" class="wish-chk${on ? ' on' : ''}" data-wish-ed="${h(ed.id)}" aria-pressed="${on}" aria-label="Envie : ${h(label)}" title="${on ? 'Dans vos envies' : 'Envie'}">${HEART_ICON}</button>`;
}
/** Case « au panier » d'une ligne à acheter (tome ou édition). */
const basketChk = (key, inB, label) => `<label class="basket-chk" title="${inB ? 'Retirer du panier' : 'Mettre au panier'}">${BASKET_ICON}<input type="checkbox" data-basket="${h(key)}" ${inB ? 'checked' : ''} aria-label="Au panier : ${h(label)}"></label>`;
const BASKET_ICON = '<svg class="ic" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 8h14l-1.2 11.1a1 1 0 0 1-1 .9H7.2a1 1 0 0 1-1-.9zM9 8V6a3 3 0 0 1 6 0v2"/></svg>';

/** « album » pour qui achète surtout des BD, « livre » sinon (une lectrice de romans n'achète pas d'« albums »). */
const itemWord = () => (['bd', 'comics', 'manga'].includes(usualType(ui.owner || me)) ? 'album' : 'livre');
/** Le mot d'une série : celui de ses livres (« albums » d'Astérix, « livres » de Millénium), quel que soit l'acheteur. */
function seriesWord(s) {
  const n = new Map();
  for (const e of cat.entriesBySeries.get(s.id) ?? []) for (const id of cat.linksByEntry.get(e.id) ?? []) {
    const t = cat.editions.get(id)?.book_type;
    if (t && t !== 'autre') n.set(t, (n.get(t) ?? 0) + 1);
  }
  const t = [...n].sort((a, b) => b[1] - a[1])[0]?.[0];
  return t ? (['bd', 'comics', 'manga'].includes(t) ? 'album' : 'livre') : itemWord();
}

function renderBuy() {
  const el = $('#view-buy');
  const { groups: allGroups, ignored } = buyGroups();
  // Le mot de la liste suit ses séries (surtout des BD : « albums »), pas la personne qui regarde : la même liste
  // ne s'appelle pas « 24 livres » chez l'une et « 24 albums » chez l'autre.
  const albums = allGroups.filter((g) => seriesWord(g.s) === 'album').length;
  const word = allGroups.length ? (albums * 2 >= allGroups.length ? 'album' : 'livre') : itemWord();
  const view = BUY_VIEWS[prefs.buyView] ? prefs.buyView : 'prochains';
  const q = ui.search.trim();
  const shown = allGroups.filter((g) => buyMatches(g, q)).map((g) => buyView(g, view)).filter(Boolean);
  // Une série sans album à acheter (seulement des tomes à vérifier ou à identifier) n'a pas sa carte :
  // une ligne au-dessus de la grille renvoie vers ce qu'il reste à préciser.
  const groups = shown.filter((g) => g.holes.length || g.after.length || g.soon.length || g.ints?.length);
  const pending = shown.filter((g) => !groups.includes(g));
  const toBuy = groups.flatMap((g) => [...g.holes, ...g.after]);
  const nVerify = shown.reduce((a, g) => a + g.verify.length, 0);
  const nUnknown = shown.reduce((a, g) => a + g.unknown.length, 0);
  const total = groups.reduce((a, g) => a + g.budget.cents, 0);
  const unpriced = groups.reduce((a, g) => a + g.budget.none, 0);
  const nEst = groups.reduce((a, g) => a + g.budget.est, 0);
  const label = (s) => (cat.universeOf(s) !== s.name ? `${h(cat.universeOf(s))} · ${h(s.name)}` : h(s.name));
  const line = (t, g, soon = false) => {
    const tt = entryTitle(t.entry, g.s);
    // Pas d'album connu, seulement une intégrale ou un luxe : ni son EAN ni son prix pour ce tome.
    const ed = cat.isBundle(t.edition) ? null : t.edition;
    // La couverture d'une édition spéciale de ce seul tome reste la sienne ; celle d'une intégrale, non.
    const coverEd = ed ?? (t.edition && (cat.linksByEdition.get(t.edition.id) ?? []).length === 1 ? t.edition : null);
    const old = !soon && onlyOldEdition(ed);
    const b = soon ? null : tomeBudget(ed, g.s.id);
    const estTxt = b?.est ? `<span class="est-price" title="Estimation d’après le prix actuel des autres tomes de la série${ed?.price_cents ? ` (prix connu : ${euros(ed.price_cents)} en ${yearOf(ed) || '?'})` : ''}">≈ ${euros(b.cents)} (estimé)</span>` : '';
    const sub = soon ? `Annoncé${t.entry.published ? ` · ${releaseText(t.entry.published)}` : ''}` : old ? `<span class="wrap">${h(oldEditionNote(ed))}</span>${estTxt ? ` · ${estTxt}` : ''}` : b?.est ? [!g.publisher && ed && cat.publisherOf(ed) && h(cat.publisherOf(ed)), estTxt].filter(Boolean).join(' · ') : priceLine(ed, { ean: false, publisher: !g.publisher });
    const inB = basket.has(t.entry.id);
    return `<li class="${soon ? 'soon' : ''}${inB ? ' in-basket' : ''}">${soon ? '' : `<span class="line-acts">${basketChk(t.entry.id, inB, `${g.s.name} tome ${t.entry.number}`)}${wishChk(cat.isBundle(t.edition) ? null : t.edition, `${g.s.name} tome ${t.entry.number}`)}</span>`}
      <div class="buy-main"><button class="buy-item" ${ed ? `data-edition="${h(ed.id)}"` : `data-series="${h(t.entry.series_id)}" data-entry="${h(t.entry.id)}"`}>${cover(cat.coverOf(coverEd) ? coverEd : ed, 'small')}<span><b>T.${h(t.entry.number)}${tt ? ` · ${h(tt)}` : ''}</b>${inB ? '<span class="basket-tag">Dans le panier</span>' : ''}${(() => { const m = me && (cat.linksByEntry.get(t.entry.id) ?? []).map((id) => cat.readOf(id, me)).find(Boolean); return m ? `<span class="read-tag" title="${h(readNote(m))}">déjà lu${m.source ? ` · ${h(m.source)}` : ''}</span>` : ''; })()}${sub ? `<span class="sub">${sub}</span>` : ''}</span></button>${!soon && !old && ed?.isbn13 ? eanButton(ed.isbn13) : ''}</div></li>`;
  };
  const fold = (rows, max) => (rows.length > max
    ? `${rows.slice(0, max).join('')}<li class="more-li"><button class="link" data-unfold>${rows.length - max > 1 ? `voir les ${rows.length - max} autres` : 'voir l’autre'}</button></li>${rows.slice(max).map((x) => x.replace('<li class="', '<li hidden class="extra ')).join('')}`
    : rows.join(''));
  // « Prochains » : une ligne par série (le tome suivant à acheter), sans carte, pour parcourir vite en magasin.
  const nextRow = (g) => {
    const t = g.holes[0] ?? g.after[0];
    if (!t) {
      const int = g.ints?.[0]?.ed;
      if (!int) return '';
      const key = `ed:${int.id}`;
      const inB = basket.has(key);
      return `<li class="${inB ? 'in-basket' : ''}"><span class="line-acts">${basketChk(key, inB, displayTitle(int))}${wishChk(int, displayTitle(int))}</span><div class="buy-main"><button class="buy-item" data-edition="${h(int.id)}">${cover(int, 'small')}<span><b><span class="next-series">${label(g.s)}</span> Intégrale${numbersIn(int.id, g.s.id) ? ` T.${h(numbersIn(int.id, g.s.id).replace('-', ' à '))}` : ''}</b><span class="sub">${h(g.st.label)}${intBudget(int) ? ` · ${euros(intBudget(int).cents)}` : ''}</span></span></button>${int.isbn13 ? eanButton(int.isbn13) : ''}</div></li>`;
    }
    const more = g.holes.length + g.after.length - 1;
    return line(t, g)
      .replace('<span><b>', () => `<span><b><span class="next-series">${label(g.s)}</span> `)
      .replace('</b>', () => `</b><span class="sub next-why">${g.holes[0] ? 'premier manquant' : 'pour continuer'}${more > 0 ? ` · ${more} autre${more > 1 ? 's' : ''} ensuite` : ''}</span>`);
  };
  const group = (g) => {
    const first = g.after[0];
    const rest = g.after.slice(1);
    const nextTitle = first ? entryTitle(first.entry, g.s) : '';
    const dv = g.verify.length ? cat.doubt(g.s.id, g.verify[0].entry) : null;
    const doubtEd = dv?.ed;
    const may = dv?.probable ? 'sans doute' : 'peut-être';
    return `<section class="buy-group${g.st.holdBuy ? ' hold' : ''}"><h3><button class="link" data-series="${h(g.s.id)}">${label(g.s)} ›</button><span class="sub">${h(g.st.label)}${g.publisher ? ` · ${h(g.publisher)}` : ''}</span>${g.budget.n ? `<span class="buy-budget">Budget ${g.budget.est || g.budget.none ? '≈ ' : ''}<b>${euros(g.budget.cents)}</b> pour ${g.budget.n} ${seriesWord(g.s)}${g.budget.n > 1 ? 's' : ''}${g.budget.none ? ` <span class="sub">(${g.budget.none} sans prix)</span>` : ''}</span>` : ''}</h3>
      ${g.holes.length ? `<h4>${view === 'prochains' ? 'Premier album manquant' : `Tomes sautés : T.${h(numRanges(g.holes.map((t) => Number(t.entry.number)).filter(Number.isFinite)).join(', '))} (${g.holes.length})`}</h4><ul class="list">${fold(g.holes.map((t) => line(t, g)), 1)}</ul>` : ''}
      ${first ? `<h4>Pour continuer : T.${h(first.entry.number)}${nextTitle ? ` ${h(nextTitle)}` : ''}${rest.length ? `, puis T.${h(rest[0].entry.number)}${rest.length > 1 ? ` à T.${h(rest[rest.length - 1].entry.number)}` : ''} (${rest.length})` : ''}</h4><ul class="list">${line(first, g)}${rest.length ? `<li class="more-li"><button class="link" data-unfold>${rest.length > 1 ? `voir les ${rest.length} suivants` : 'voir le suivant'}</button></li>${rest.map((t) => line(t, g).replace('<li class="', '<li hidden class="extra ')).join('')}` : ''}</ul>` : ''}
      ${g.unknown.length ? `<h4>Titres à identifier (${g.unknown.length})</h4><p class="sub unknown-line">T.${h(numRanges(g.unknown).join(', '))} : titres non référencés ici · à demander au libraire</p>` : ''}
      ${g.verify.length ? `<h4 class="tone-doute">À vérifier : ${may} dans ${dv?.probable ? 'l’intégrale' : 'un livre sans numéro'} (${g.verify.length})</h4><p class="sub verify-line">${doubtEd ? `« ${h(doubtEd.title)} » contient ${may} ${g.verify.length > 1 ? `les T.${g.verify.length > 8 ? `${h(g.verify[0].entry.number)} à ${h(g.verify[g.verify.length - 1].entry.number)}` : g.verify.map((t) => h(t.entry.number)).join(', ')}` : `le T.${h(g.verify[0].entry.number)}`} : hors du total. ` : 'Hors du total. '}<button class="btn small" data-place="${h(g.s.id)}">Préciser ses tomes</button></p>` : ''}
      ${g.ints?.length ? `<h4>Intégrale disponible</h4><ul class="list">${g.ints.map(({ ed }) => {
        const key = `ed:${ed.id}`;
        const inB = basket.has(key);
        return `<li class="${inB ? 'in-basket' : ''}"><span class="line-acts">${basketChk(key, inB, displayTitle(ed))}${wishChk(ed, displayTitle(ed))}</span>
          <div class="buy-main"><button class="buy-item" data-edition="${h(ed.id)}">${cover(ed, 'small')}<span><b>${h(displayTitle(ed))}</b>${inB ? '<span class="basket-tag">Dans le panier</span>' : ''}<span class="sub">${numbersIn(ed.id, g.s.id) ? `tomes ${h(numbersIn(ed.id, g.s.id))} · ` : ''}${priceLine(ed, { ean: false })}</span></span></button>${ed.isbn13 ? eanButton(ed.isbn13) : ''}</div></li>`;
      }).join('')}</ul>` : ''}
      ${g.soon.length ? `<h4>À paraître</h4><ul class="list">${g.soon.slice(0, 2).map((t) => line(t, g, true)).join('')}</ul>` : ''}</section>`;
  };
  // Le panier : tomes encore manquants, avec leur prix (le même qu'à l'écran).
  // Panier commun : sur tout le foyer, même en « Pour moi » (sinon l'autre ne voyait qu'une partie de ce qui est coché).
  const basketGroups = ui.owner ? buyGroups({ household: true }).groups : allGroups;
  const basketTiles = basketGroups.flatMap((g) => [...g.holes, ...g.after].map((t) => ({ t, g }))).filter(({ t }) => basket.has(t.entry.id));
  const inBasket = basketLive();
  const basketCents = basketTiles.reduce((a, { t, g }) => a + (tomeBudget(t.edition, g.s.id)?.cents ?? 0), 0)
    + inBasket.filter((id) => id.startsWith('ed:')).reduce((a, id) => a + (intBudget(cat.editions.get(id.slice(3)))?.cents ?? 0), 0);
  const n = toBuy.length + groups.reduce((a, g) => a + (g.ints?.length ?? 0), 0);
  const sumLine = n || nUnknown
    ? `<p class="buy-sum"><b>${n}</b> ${word}${n > 1 ? 's' : ''} à acheter${n && (n - unpriced) * 2 >= n ? ` · environ <b>${euros(Math.round(total / 1000) * 1000).replace(/,00(?=\s*€)/, '')}</b>` : ''}${q ? ` pour « ${h(q)} »` : ''}${nUnknown ? ` · ${nUnknown} à identifier` : ''}${nVerify ? ` · <span class="tone-doute">${nVerify} à vérifier</span>` : ''}</p>`
    : '';
  const totalLine = n > 6 && (n - unpriced) * 2 >= n
    ? `<details class="buy-total"><summary>${n} ${word}${n > 1 ? 's' : ''} · environ ${euros(Math.round(total / 1000) * 1000).replace(/,00(?=\s*€)/, '')}</summary><p class="sub">${euros(total)} aux prix neufs actuels${nEst ? ` ; ${nEst} prix estimé${nEst > 1 ? 's' : ''} d’après les autres tomes de la série` : ''}${unpriced ? ` ; ${unpriced} sans prix` : ''}. Hors titres à identifier et tomes à vérifier.</p></details>`
    : n > 6 ? '<p class="sub buy-total">Prix à vérifier en librairie.</p>' : '';
  // Envies : un onglet à côté des vues d'achat (pas en tête : en magasin, on vient pour la liste d'achat).
  const wishes = new Map([...openWishes()].sort(([a], [b]) => (b === (ui.owner || me)) - (a === (ui.owner || me))));
  const nWishes = [...wishes.values()].reduce((a, l) => a + l.length, 0);
  const wishView = prefs.buyView === 'envies' && nWishes > 0;
  const seg = [...Object.entries(BUY_VIEWS), ...(nWishes ? [['envies', `Envies (${nWishes})`]] : [])]
    .map(([k, l]) => { const on = wishView ? k === 'envies' : view === k; return `<button data-buyview="${k}" class="${on ? 'on' : ''}" aria-pressed="${on}">${l}</button>`; }).join('');
  // Actions secondaires : des liens dans la ligne du résumé (pas de gros boutons entre le résumé et les vues).
  const copyBtns = inBasket.length
    ? `<button class="link" data-a="copy-basket">Copier le panier (${inBasket.length})</button><button class="link" data-a="copy">Copier la liste</button>`
    : `<button class="link" data-a="copy">Copier la liste</button>${navigator.share ? '<button class="link" data-a="share">Partager</button>' : ''}`;
  const wishHtml = wishView
    ? `<section class="buy-wishes">${wishes.size > 1 || (wishes.size && sharedHousehold()) ? `<p class="wish-family sub">Une page pour les envies de toute la famille, où chacun réserve ce qu’il offre sans que la personne qui reçoit le voie&nbsp;: <button class="link" data-share-link="*">le lien de la famille</button></p>` : ''}${[...wishes].map(([u, items]) => `<div class="wish-group"><h4>${ownerBadge(u)} ${h(ownerName(u))} <span class="sub">${items.length}</span><button class="link" data-share-wishes="${h(u)}">${navigator.share ? 'Envoyer' : 'Copier'} en texte</button><button class="link" data-share-link="${h(u)}">Lien</button></h4>
        <ul class="list">${items.map(({ ed }) => {
          const w = cat.wishByEdition.get(ed.id)?.get(u);
          const gift = u !== me ? gifts.find((g) => g.recipient === u && g.edition_id === ed.id) : null;
          return `<li data-edition="${h(ed.id)}">${cover(ed, 'small')}<div><b>${h(displayTitle(ed))}</b><div class="sub">${[seriesLabel(cat.entriesOf(ed.id)[0], ed), cat.publisherOf(ed), ed.current_price_cents > 0 ? euros(ed.current_price_cents) : ed.price_cents > 0 ? euros(ed.price_cents) : ''].filter(Boolean).map(h).join(' · ')}</div>${w?.note ? `<div class="wish-note">« ${h(w.note)} »</div>` : ''}${cat.readOf(ed.id, u) ? `<div class="read-tag">${h(readNote(cat.readOf(ed.id, u)))}</div>` : ''}${gift ? `<div class="wish-gift">🎁 Réservé par ${h(gift.giver)}</div>` : ''}${u === me ? `<button class="link wish-note-edit" data-wish-note="${h(ed.id)}">${w?.note ? 'Changer la note' : 'Ajouter une note'}</button>` : ''}</div></li>`;
        }).join('')}</ul></div>`).join('')}</section>`
    : '';
  el.innerHTML = `<div class="buy">
    ${me && sharedHousehold() ? `<div class="seg who-seg buy-who" role="group" aria-label="Pour qui"><button data-buy-who="me" class="${ui.owner === me ? 'on' : ''}" aria-pressed="${ui.owner === me}">Pour moi</button><button data-buy-who="" class="${!ui.owner ? 'on' : ''}" aria-pressed="${!ui.owner}">Tout le foyer</button></div>` : ''}
    <div class="buy-head"><div class="buy-tools"><div class="seg buy-seg" role="group" aria-label="Affichage">${seg}</div></div>
      <div class="buy-sumrow">${wishView ? `<p class="buy-sum"><b>${nWishes}</b> envie${nWishes > 1 ? 's' : ''} · pour les cadeaux ou vos prochains achats</p>` : sumLine}${allGroups.length && !wishView ? `<div class="buy-actions">${copyBtns}</div>` : ''}</div></div>
    ${wishView ? wishHtml : `${pending.length ? `<p class="buy-pending sub"><span class="tone-doute">À préciser avant d’acheter :</span> ${pending.map((g) => `<button class="link" data-series="${h(g.s.id)}">${label(g.s)}</button>${g.verify.length ? ` (${g.verify.length} à vérifier)` : g.unknown.length ? ` (${g.unknown.length} à identifier)` : ''}`).join(' · ')}</p>` : ''}
    ${groups.length ? (view === 'prochains' ? `<ul class="list buy-next">${groups.map(nextRow).join('')}</ul>` : `<div class="buy-cols">${groups.map(group).join('')}</div>`) : allGroups.length ? `<p class="empty">Rien à acheter${q ? ` pour « ${h(q)} »` : ''} dans cette vue.${q ? ' <button class="link" data-a="unfilter">Voir toute la liste</button>' : ''}</p>` : (cat.copies.length ? '<p class="empty">Rien à acheter : toutes les séries suivies sont à jour.</p>' : '<p class="empty">Rien à acheter pour l’instant : les tomes qui manquent à vos séries apparaîtront ici dès vos premiers livres scannés.</p>')}
    ${totalLine}
    ${ignored ? `<p class="sub" style="margin-top:1.5rem">${ignored} série${ignored > 1 ? 's' : ''} que vous ne complétez pas ${ignored > 1 ? 'sont ignorées' : 'est ignorée'} (réglage dans la page de la série).</p>` : ''}`}
    ${inBasket.length ? `<div class="basket-bar"><button class="basket-sum" data-a="basket-open" aria-label="Voir le panier"><span><b>${inBasket.length}</b> livre${inBasket.length > 1 ? 's' : ''}${basketCents ? ` · ≈ ${euros(basketCents)}` : ''} <span aria-hidden="true">›</span></span><span class="sub basket-note">${basketWho(inBasket)}</span></button><button class="btn primary" data-a="bought">${inBasket.length > 1 ? 'Tout acheté' : 'Acheté'}</button></div>` : ''}
  </div>`;
  el.classList.toggle('with-bar', inBasket.length > 0);
  el.onchange = (e) => {
    const id = e.target.dataset.basket;
    if (!id) return;
    if (e.target.checked) basket.add(id);
    else basket.delete(id);
    saveBasket();
    updateBasketBadge();
    const y = el.scrollTop;
    const open = $$('ul', el).map((u) => !$('li.extra[hidden]', u));
    renderBuy();
    $$('ul', el).forEach((u, i) => {
      if (!open[i]) return;
      for (const li of $$('li.extra', u)) li.hidden = false;
      $('.more-li', u)?.remove();
    });
    el.scrollTop = y;
  };
  el.onclick = async (e) => {
    const wb = e.target.closest('[data-wish-ed]');
    if (wb) {
      e.stopPropagation();
      const ed = cat.editions.get(wb.dataset.wishEd);
      if (!ed) return;
      // La vue À acheter défile elle-même : même position après le nouveau rendu.
      const y = el.scrollTop;
      await setWish(ed, !cat.wishByEdition.get(ed.id)?.has(me));
      if (tab === 'buy') {
        renderBuy();
        el.scrollTop = y;
      }
      return;
    }
    const un = e.target.closest('[data-unfold]');
    if (un) {
      for (const li of $$('li.extra', un.closest('ul'))) li.hidden = false;
      return un.closest('li').remove();
    }
    const bw = e.target.closest('[data-buy-who]');
    if (bw) {
      ui.owner = prefs.owner = bw.dataset.buyWho === 'me' ? me : '';
      savePrefs();
      return renderBuy();
    }
    const vw = e.target.closest('[data-buyview]')?.dataset.buyview;
    if (vw) {
      prefs.buyView = vw;
      savePrefs();
      return renderBuy();
    }
    const ean = e.target.closest('[data-ean]')?.dataset.ean;
    if (ean) return copyEan(ean);
    const pl = e.target.closest('[data-place]')?.dataset.place;
    if (pl) {
      const u = cat.seriesState(pl).holders[0];
      return u && openPlaceSheet(u.ed, pl);
    }
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (a === 'unfilter') return clearSearch(false);
    if (a === 'copy' || a === 'share' || a === 'copy-basket') {
      // Ce qui est à l'écran (vue Prochains / Trous / Tout, recherche, pour moi ou le foyer), ou le panier seul.
      const text = buyText(a === 'copy-basket' ? basketGroups : groups, a === 'copy-basket' ? { only: new Set(inBasket) } : {});
      try {
        if (a === 'share') await navigator.share({ title: 'Tranche · à acheter', text });
        else {
          await navigator.clipboard.writeText(text);
          toast(a === 'copy-basket' ? 'Panier copié' : `Liste copiée (${BUY_VIEWS[view] ?? 'Tout'}${q ? `, « ${h(q)} »` : ''})`);
        }
      } catch {
        /* partage annulé */
      }
      return;
    }
    const sl = e.target.closest('[data-share-link]')?.dataset.shareLink;
    if (sl) return openShareSheet('envies', sl, sl === '*' ? 'Envies de la famille' : `Envies ${de(ownerName(sl))}`);
    const wn = e.target.closest('[data-wish-note]')?.dataset.wishNote;
    if (wn) {
      e.stopPropagation();
      const ed = cat.editions.get(wn);
      const cur = cat.wishByEdition.get(wn)?.get(me)?.note ?? '';
      const note = prompt('Une précision pour qui vous l’offre (édition, format…) :', cur);
      if (note === null || !ed) return;
      await sync.queue({ kind: 'set_wish', edition_id: ed.id, on: true, note: note.trim() });
      await sync.sync();
      return reload();
    }
    const sw = e.target.closest('[data-share-wishes]')?.dataset.shareWishes;
    if (sw) {
      const text = wishText(sw, wishes.get(sw) ?? []);
      try {
        if (navigator.share) await navigator.share({ title: `Envies ${de(ownerName(sw))}`, text });
        else {
          await navigator.clipboard.writeText(text);
          toast('Liste copiée');
        }
      } catch {
        /* partage annulé */
      }
      return;
    }
    if (a === 'basket-open') return openBasketSheet(basketGroups, inBasket);
    if (a === 'bought') {
      const ids = [...inBasket];
      basket.clear();
      saveBasket();
      // Annuler l'achat remet aussi le panier tel qu'il était.
      return addTiles(ids, me, null, () => {
        for (const id of ids) basket.add(id);
        saveBasket();
        updateBasketBadge();
      });
    }
    const b = e.target.closest('[data-edition]');
    if (b) return openBook(b.dataset.edition);
    const g = e.target.closest('[data-series]');
    if (g) openSeries(g.dataset.series, g.dataset.entry);
  };
}


// --- Statistiques : éditeurs, auteurs, années de parution, ajouts et lectures par mois ---

/** Barres horizontales d'une seule série : libellé, barre, nombre écrit (la couleur ne porte rien d'autre). */
function hbars(title, rows, total) {
  if (!rows.length) return '';
  const max = Math.max(...rows.map(([, n]) => n));
  return `<div class="stat-block"><h3 class="cap">${title}</h3><ul class="hbars">${rows.map(([label, n]) => `<li title="${h(label)} : ${n} livre${n > 1 ? 's' : ''}${total ? ` (${Math.round((n / total) * 100)} %)` : ''}"><span class="hb-l">${h(label)}</span><span class="hb-t"><span class="hb-b" style="width:${Math.max(2, (n / max) * 100)}%"></span></span><span class="hb-n">${n}</span></li>`).join('')}</ul></div>`;
}

/** Colonnes par mois (12 derniers mois), une seule série ; le nombre au survol et au-dessus des colonnes non vides. */
function monthCols(title, stamps) {
  // Texte brut (il peut contenir le nom d'un membre) : échappé ici, une fois pour tous les appelants.
  title = h(title);
  const now = new Date();
  const months = Array.from({ length: 12 }, (_, i) => new Date(now.getFullYear(), now.getMonth() - 11 + i, 1));
  const key = (d) => `${d.getFullYear()}-${d.getMonth()}`;
  const counts = new Map(months.map((m) => [key(m), 0]));
  for (const t of stamps) {
    const k = key(new Date(t));
    if (counts.has(k)) counts.set(k, counts.get(k) + 1);
  }
  const max = Math.max(1, ...counts.values());
  if (![...counts.values()].some(Boolean)) return '';
  return `<div class="stat-block"><h3 class="cap">${title}</h3><div class="mcols" role="img" aria-label="${title} : ${months.map((m) => `${m.toLocaleDateString('fr-FR', { month: 'long' })} ${counts.get(key(m))}`).join(', ')}">${months.map((m) => {
    const n = counts.get(key(m));
    const lbl = m.toLocaleDateString('fr-FR', { month: 'short', year: m.getMonth() === 0 || m === months[0] ? '2-digit' : undefined }).replace('.', '');
    return `<div class="mc" title="${h(m.toLocaleDateString('fr-FR', { month: 'long', year: 'numeric' }))} : ${n}"><span class="mc-n">${n || ''}</span><span class="mc-b" style="height:${(n / max) * 100}%"></span><span class="mc-l">${h(lbl)}</span></div>`;
  }).join('')}</div></div>`;
}

function statsHtml() {
  // « Mes livres » : les statistiques de la personne, pas du foyer ; une bascule sur place change d'avis.
  const pick = ui.statsWho !== undefined ? ui.statsWho : ui.owner;
  const who = pick && pick !== 'commun' ? pick : null;
  const copies = who ? cat.copies.filter((c) => c.owner === who) : cat.copies;
  const eds = [...new Set(copies.map((c) => c.edition_id))].map((id) => cat.editions.get(id)).filter(Boolean);
  if (eds.length < 5) return '';
  const tally = (keys) => {
    const m = new Map();
    for (const k of keys) if (k) m.set(k, (m.get(k) ?? 0) + 1);
    return [...m].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  };
  const top = (rows, n = 8) => rows.slice(0, n);
  const pubs = tally(eds.map((ed) => cat.publisherOf(ed)));
  const authors = tally(eds.flatMap((ed) => [...new Set(cat.credits(ed.id).filter((a) => a.role !== 'contributeur' && a.role !== 'traduction').map((a) => a.name))]));
  const decades = tally(eds.map((ed) => yearOf(ed)).filter(Boolean).map((y) => `${Math.floor(y / 10) * 10}`)).sort((a, b) => a[0].localeCompare(b[0])).map(([d, n]) => [`Années ${d}`, n]);
  const firstCopy = new Map();
  for (const c of copies) if (!firstCopy.has(c.edition_id) || c.created_at < firstCopy.get(c.edition_id)) firstCopy.set(c.edition_id, c.created_at);
  const reader = who ?? me;
  const reads = reader ? [...cat.reads.values()].map((m) => m.get(reader)).filter(Boolean).map((m) => m.read_at).filter(Boolean) : [];
  return `<section class="panel stats"><details${ui.statsOpen ? ' open' : ''}><summary><h2 class="panel-t">Statistiques${who ? ` · ${h(ownerName(who))}` : ''}</h2><span class="sub">éditeurs, auteurs, années, ajouts et lectures</span></summary>
    ${who ? `<p class="sub stats-who">Livres ${h(de(ownerName(who)))} seulement · <button class="link" data-stats-who="">Tout le foyer</button></p>` : me && sharedHousehold() ? `<p class="sub stats-who">Tout le foyer · <button class="link" data-stats-who="${h(me)}">Mes livres</button></p>` : ''}<div class="stat-grid">
    ${hbars(`Éditeurs <span class="sub">${pubs.length}</span>`, top(pubs), eds.length)}
    ${hbars(`Auteurs <span class="sub">${authors.length}</span>`, top(authors), eds.length)}
    ${hbars('Années de parution', decades, eds.length)}
    ${monthCols('Livres ajoutés, par mois', [...firstCopy.values()])}
    ${monthCols(reader === me ? 'Vos lectures, par mois' : `Lectures ${de(ownerName(reader))}, par mois`, reads)}
  </div></details></section>`;
}

// --- Valeurs : valeur à neuf (prix éditeur) par personne, par type, et l'un dans l'autre ---

const VAL_KEYS = {
  all: () => 'all',
  owner: (c) => c.owner,
  type: (c) => cat.editions.get(c.edition_id)?.book_type ?? 'autre',
};
const valLabel = (dim, k) => (dim === 'owner' ? `${ownerBadge(k)} ${h(ownerName(k))}` : h(TYPES[k] ?? k));

/** [clé, { cents, n, none }] triés par valeur ; les livres sans prix sont comptés à part (none). */
function valueBy(dim, copies) {
  const m = new Map();
  for (const c of copies) {
    const k = VAL_KEYS[dim](c);
    const r = m.get(k) ?? m.set(k, { cents: 0, n: 0, none: 0 }).get(k);
    const p = newPrice(c.edition_id);
    r.n++;
    if (p == null) r.none++;
    else r.cents += p;
  }
  return [...m].sort((a, b) => b[1].cents - a[1].cents);
}

/** Prix à neuf d'un livre : le prix éditeur, à défaut le prix actuel en librairie. */
const newPrice = (edId) => {
  const ed = cat.editions.get(edId);
  return ed?.price_cents ?? (ed?.current_price_cents > 0 ? ed.current_price_cents : null);
};

/** Prix moyen des livres dont on connaît le prix. */
const avgOf = (r) => (r && r.n > r.none ? Math.round(r.cents / (r.n - r.none)) : 0);

/** Tableau d'une dimension ; une ligne se touche pour le détail dans l'autre dimension (sauf `flat`). */
function valueTable(title, dim, copies, flat = false) {
  const rows = valueBy(dim, copies);
  if (rows.length < 2 && !flat) return '';
  // La ligne reste une ligne de tableau (en-tête, valeur) : le détail s'ouvre par un vrai bouton dans l'en-tête de
  // ligne, nommé par son texte visible (WCAG 1.3.1, 4.1.2 et 2.5.3) ; toute la ligne reste cliquable à la souris.
  return `<table class="vals"><caption class="cap">${title}</caption><tbody>${rows.map(([k, r]) => {
    const label = `<span class="vl">${valLabel(dim, k)}${flat ? '' : ' <span class="chev" aria-hidden="true">›</span>'}</span>
        <span class="sub">${[`${r.n} livre${r.n > 1 ? 's' : ''}`, avgOf(r) && `moy. ${euros(avgOf(r))}`, r.none && `${r.none} sans prix`].filter(Boolean).join(' · ')}</span>`;
    return `<tr${flat ? '' : ` data-val="${dim}:${h(k)}"`}>
      <th scope="row">${flat ? label : `<button type="button" class="val-btn">${label}</button>`}</th>
      <td><b>${euros(r.cents)}</b></td></tr>`;
  }).join('')}</tbody></table>`;
}

/** Une personne : sa valeur par type ; un type : sa valeur par personne. */
function openValueSheet(key) {
  const [dim, k] = [key.slice(0, key.indexOf(':')), key.slice(key.indexOf(':') + 1)];
  const copies = cat.copies.filter((c) => VAL_KEYS[dim](c) === k);
  const r = valueBy('all', copies)[0]?.[1];
  const other = dim === 'owner' ? 'type' : 'owner';
  openSheet(`<h2>${valLabel(dim, k)}</h2>
    <p>Valeur à neuf <b>${euros(r?.cents ?? 0)}</b> <span class="sub">· ${r?.n ?? 0} livre${r?.n > 1 ? 's' : ''}${r?.none ? `, ${r.none} sans prix` : ''}</span></p>
    ${avgOf(r) ? `<p>Prix moyen <b>${euros(avgOf(r))}</b></p>` : ''}
    ${valueTable(other === 'type' ? 'Par type' : 'Par personne', other, copies, true)}
    <div class="actions"><button class="btn" data-act="close">Fermer</button></div>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
}

/** Tome annoncé (aucune source fiable des sorties à venir) : « à paraître » jusqu'à sa date, puis l'alerte
 *  « nouveau tome » pour qui a lu toute la série. */
function openAnnounceSheet(s) {
  const nums = (cat.entriesBySeries.get(s.id) ?? []).filter((e) => !e.out_of_numbering && /^\d+$/.test(e.number ?? '')).map((e) => Number(e.number));
  const next = nums.length ? Math.max(...nums) + 1 : 1;
  openSheet(`<h2>Tome annoncé</h2><p class="sub">${h(s.name)} : il apparaîtra « à paraître », puis comme nouveau tome à sa sortie.</p>
    <form id="announce-form" class="form">
      <div class="row"><label>Tome n°<input name="number" inputmode="numeric" required value="${next}"></label>
        <label>Sortie<input name="published" type="date" required></label></div>
      <label>Titre <span class="sub">(facultatif)</span><input name="title" autocomplete="off"></label>
      <p class="warn" id="announce-error" role="alert" hidden></p>
      <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button class="btn primary">Ajouter</button></div></form>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
  $('#announce-form').onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const number = f.number.value.trim();
    // « abc » passait l'attribut required et l'envoi s'arrêtait sans rien dire (B10 du tour 1).
    const bad = !/^\d+$/.test(number) ? ['number', 'Numéro de tome : des chiffres (par exemple 42).'] : !f.published.value ? ['published', 'Date de sortie : choisissez une date.'] : null;
    if (formError(f, '#announce-error', bad)) return;
    closeSheet();
    await sync.queue({ kind: 'announce_entry', series_id: s.id, number, title: f.title.value.trim(), published: f.published.value });
    await sync.sync();
    await reload();
    // Refusé par le serveur (tome déjà paru) : on dit pourquoi, pas « annoncé ».
    if (sync.state.error) return toast(h(sync.state.error.replace(/^\d+ opération\(s\) refusée\(s\) : /, '')));
    toast(`T.${h(number)} annoncé, ${releaseText(f.published.value)}`);
  };
}

// --- Notifications « nouveau tome » (Web Push) ---

const pushSupported = () => 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;

async function pushSubscription() {
  // Sans service worker enregistré (navigation privée, développement), ready n'aboutit jamais : on n'attend pas.
  const reg = await Promise.race([navigator.serviceWorker.ready, new Promise((_, no) => setTimeout(() => no(new Error('service worker absent')), 3000))]);
  return reg.pushManager.getSubscription();
}

/** État de cet appareil : abonné (essai, désactiver) ou non (activer). */
async function renderPushState() {
  const el = $('#push-state');
  if (!el) return;
  let sub = null;
  try {
    sub = await pushSubscription();
  } catch {
    /* service worker absent (développement) */
  }
  const denied = Notification.permission === 'denied';
  el.innerHTML = sub
    ? `<p>Activées sur cet appareil : un nouveau tome d’une série que vous avez lue en entier vous est signalé.</p><div class="actions"><button class="btn" id="push-test">Envoyer un essai</button><button class="link" id="push-off">Désactiver</button></div>`
    : denied
      ? '<p class="sub">Refusées pour Tranche dans les réglages de l’appareil : les réactiver là, puis revenir ici.</p>'
      : `<p class="sub">Être prévenu quand le nouveau tome d’une série que vous avez lue en entier sort.</p><div class="actions"><button class="btn" id="push-on">Activer les notifications</button></div>`;
  $('#push-on')?.addEventListener('click', pushOn);
  $('#push-off')?.addEventListener('click', pushOff);
  $('#push-test')?.addEventListener('click', async () => {
    try {
      const r = await (await sync.api('/api/push/test', { method: 'POST', body: '{}' })).json();
      toast(r.sent ? 'Essai envoyé' : r.failed ? 'Essai non remis : le service de notification ne l’a pas accepté' : 'Aucun appareil abonné ne répond');
    } catch (e) {
      toast(`Essai impossible : ${h(e.message)}`);
    }
  });
}

async function pushOn() {
  try {
    // Demandé au toucher (iOS l'exige), avant tout appel réseau.
    const perm = await Notification.requestPermission();
    if (perm !== 'granted') {
      if (perm === 'default') toast('Notifications non activées : la demande a été fermée sans réponse.');
      return renderPushState();
    }
    const { key } = await (await sync.api('/api/push')).json();
    const raw = Uint8Array.from(atob(key.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
    const reg = await navigator.serviceWorker.ready;
    const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: raw });
    // Abonnement refusé par le serveur : on ne garde pas un abonnement du navigateur qui ne recevrait rien.
    await sync.api('/api/push', { method: 'POST', body: JSON.stringify(sub.toJSON()) }).catch(async (e) => {
      await sub.unsubscribe().catch(() => {});
      throw e;
    });
    toast('Notifications activées');
  } catch (e) {
    toast(`Notifications non activées : ${h(e.message)}`);
  }
  renderPushState();
}

async function pushOff() {
  try {
    const sub = await pushSubscription();
    if (sub) {
      await sync.api('/api/push', { method: 'DELETE', body: JSON.stringify({ endpoint: sub.endpoint }) }).catch(() => {});
      await sub.unsubscribe();
    }
    toast('Notifications désactivées');
  } catch (e) {
    toast(h(e.message));
  }
  renderPushState();
}

// --- Envies ---

/** Envie (ou plus d'envie) d'un livre, pour soi ou pour un autre membre du foyer. */
async function setWish(ed, on, who = me, quiet = false) {
  const now = Date.now();
  const cur = cat.wishByEdition.get(ed.id)?.get(who);
  if (!on && !cur) return;
  await store.putPending('wish', on
    ? { id: cur?.id ?? crypto.randomUUID(), user: who, edition_id: ed.id, created_at: cur?.created_at ?? now, updated_at: now }
    : { ...cur, deleted_at: now, updated_at: now });
  await sync.queue({ kind: 'set_wish', edition_id: ed.id, on, ...(who !== me ? { for: who } : {}) });
  await reload();
  if (!quiet) toast(on ? `Ajouté aux envies${who !== me ? ` ${h(de(ownerName(who)))}` : ''}` : 'Retiré des envies', { label: 'Annuler', run: () => setWish(ed, !on, who) });
}

function openWishForSheet(ed) {
  const render = () => {
    $('#wish-for').innerHTML = users.map((u) => u.name).filter((u) => u !== 'commun').map((u) => {
      const on = !!cat.wishByEdition.get(ed.id)?.has(u);
      return `<li><button class="btn${on ? ' is-wished' : ''}" data-who="${h(u)}" aria-pressed="${on}">${ownerBadge(u)} ${h(ownerName(u))}<span class="sub">${on ? ' · en a envie' : ''}</span></button></li>`;
    }).join('');
  };
  openSheet(`<h2>Envie de…</h2><p class="sub">${h(displayTitle(ed))}</p><ul class="read-by" id="wish-for"></ul>
    <div class="actions"><button class="btn" data-act="close">Fermer</button></div>`);
  render();
  $('#sheet').onclick = async (e) => {
    if (e.target.closest('[data-act=close]')) return closeSheet();
    const b = e.target.closest('[data-who]');
    if (!b) return;
    await setWish(ed, !cat.wishByEdition.get(ed.id)?.has(b.dataset.who), b.dataset.who, true);
    render();
  };
}

/** Résultats en ligne (Google Books) : chaque livre s'ajoute ou se met en envie, sans passer par le scan. */
// Résultats déjà obtenus, par requête : un re-rendu (après ♡) ne relance pas la recherche en ligne.
const onlineCache = new Map();
/** Titre d'un livre trouvé en ligne (pour préremplir l'ajout avant que la fiche complète n'arrive). */
const onlineTitle = (isbn) => [...onlineCache.values()].flat().find((r) => r.isbn13 === isbn)?.title ?? '';

const LANGS = { en: 'en anglais', it: 'en italien', es: 'en espagnol', de: 'en allemand', nl: 'en néerlandais', pt: 'en portugais', ja: 'en japonais' };
/** « en anglais » pour une édition qui n'est pas en français ; rien pour le français ou une langue inconnue. */
const langName = (l) => (l && l !== 'fr' ? LANGS[l] ?? `langue : ${l}` : '');

/**
 * Fiche d'un résultat de recherche en ligne : de quoi vérifier l'édition avant de l'ajouter ou d'en avoir envie
 * (éditeur, date, pages, langue, EAN, prix, résumé), et ce que la bibliothèque a déjà de ce titre. back : revenir
 * aux résultats (la feuille de recherche se rouvre), sinon la fiche se ferme.
 */
function openOnlineInfo(isbn, back = null) {
  const r = [...onlineCache.values()].flat().find((x) => x.isbn13 === isbn);
  if (!r) return;
  const known = cat.byIsbn.get(isbn);
  const owned = known && cat.copiesOf(known.id).length;
  const title = [r.title, r.subtitle].filter(Boolean).join(' — ') || isbn;
  // Même titre ailleurs dans la bibliothèque : une autre édition (à comparer avant d'acheter celle-ci).
  const key = normalize(r.title ?? '');
  // Même livre : même titre ET même sous-titre quand le résultat en a un (sinon « Le secret de l'espadon » 1, 2 et 3,
  // trois tomes d'un même titre, passaient pour des éditions du livre cherché).
  const sub = normalize(r.subtitle ?? '');
  const others = key.length >= 3 ? [...new Set(cat.copies.map((c) => c.edition_id))].map((id) => cat.editions.get(id))
    .filter((e) => e && e.isbn13 !== isbn && (normalize(e.title) === key || normalize(displayTitle(e)) === key))
    .filter((e) => !sub || normalize(e.subtitle ?? '') === sub || cat.entriesOf(e.id).some((en) => normalize(entryTitle(en, cat.series.get(en.series_id)) ?? '') === sub))
    .slice(0, 3) : [];
  const read = known && me ? cat.readOf(known.id, me) : null;
  const wished = known && cat.wishByEdition.get(known.id)?.has(me);
  const facts = [r.publisher, r.published && (/^\d{4}-\d{2}-\d{2}/.test(r.published) ? frDate(r.published) : r.published), r.pages > 4 && `${r.pages} pages`, r.price_cents > 0 && euros(r.price_cents)].filter(Boolean);
  openSheet(`${back ? '<button class="link back-link" data-act="back">‹ Résultats</button>' : ''}
    <div class="oinfo">${r.cover_url ? `<img class="cover oinfo-cover" alt="" referrerpolicy="no-referrer" src="${h(r.cover_url)}">` : ''}
      <div><h2>${h(title)}</h2>${r.authors?.length ? `<p>${h(r.authors.join(', '))}</p>` : ''}
        <p class="sub">${h(facts.join(' · '))}</p>
        ${langName(r.language) ? `<p class="warn">Édition ${h(langName(r.language))}</p>` : ''}
        <p class="sub">EAN <button type="button" class="ean" data-ean="${h(isbn)}" title="Copier l’EAN">${h(isbn)}</button></p></div></div>
    ${owned ? `<p class="v-read-plain">✓ Cette édition est dans la bibliothèque. <button class="link" data-act="open-known">Voir la fiche</button></p>` : ''}
    ${others.length ? `<div class="oinfo-others"><p><b>Déjà dans la bibliothèque, autre édition :</b></p><ul>${others.map((e) => `<li><button class="link" data-open-ed="${h(e.id)}">${h(displayTitle(e))}</button> <span class="sub">${h([seriesLabel(cat.entriesOf(e.id)[0], e), cat.publisherOf(e), yearOf(e) || '', e.pages > 4 ? `${e.pages} p.` : ''].filter(Boolean).join(' · '))}</span></li>`).join('')}</ul></div>` : ''}
    ${read ? `<p class="v-read-plain">✓ ${h(readNote(read))}</p>` : ''}
    ${r.description ? `<details class="oinfo-desc"><summary>Lire le résumé ›</summary><p>${h(r.description)}</p></details>` : ''}
    ${r.categories?.length ? `<p class="sub">${h(r.categories.join(' · '))}</p>` : ''}
    ${known ? '' : '<p class="sub">Fiche Google Books : elle sera complétée par la BnF à l’ajout.</p>'}
    ${!owned && me && canEdit() && users.length > 1 ? '<p><button class="link" data-act="wish-for">Envie pour quelqu’un d’autre…</button></p>' : ''}
    <div class="actions">${owned ? '' : `${me ? `<button class="btn" data-act="wish" ${wished ? 'disabled' : ''}>${wished ? '♥ Dans mes envies' : '♡ Envie'}</button>` : ''}${me && !read ? '<button class="btn" data-act="read">Je l’ai lu</button>' : ''}${canEdit() ? '<button class="btn primary" data-act="add">Ajouter</button>' : ''}`}</div>`);
  $('#sheet').onclick = async (e) => {
    const a = e.target.closest('[data-act]')?.dataset.act;
    const oe = e.target.closest('[data-open-ed]')?.dataset.openEd;
    if (oe) return openBook(oe);
    const ean = e.target.closest('[data-ean]')?.dataset.ean;
    if (ean) return copyEan(ean);
    if (a === 'back') return back();
    if (a === 'open-known') return openBook(known.id);
    if (a === 'wish') {
      await wishByIsbn(isbn);
      return back ? back() : closeSheet();
    }
    if (a === 'read') return openReadElsewhere(known ? { ed: known } : { isbn, title: r.title }, back);
    if (a === 'wish-for') {
      const who = await pickPerson('Envie de qui ?');
      if (who) await wishByIsbn(isbn, who);
      return back ? back() : closeSheet();
    }
    if (a === 'add') return openAddForm(cat.verdict(isbn), { title: r.title });
  };
}

let onlineTimer = null;
const onlinePending = new Map();
/**
 * En plus de la recherche locale, la recherche en ligne part seule : 0,7 s après la dernière frappe (pas à chaque
 * lettre), à partir de 3 caractères, une fois par recherche (cache). Déjà en cache : affichée tout de suite.
 */
function autoOnline(out, q) {
  if (!out) return;
  clearTimeout(onlineTimer);
  out.dataset.q = q;
  if (onlineCache.has(q)) return searchOnlineInto(out, q);
  out.innerHTML = '<p class="sub">Recherche en ligne…</p>';
  onlineTimer = setTimeout(() => {
    // La recherche a changé ou la vue a été remplacée entre-temps : rien à faire.
    const live = out.isConnected ? out : $(`#${out.id}`);
    if (live && live.dataset.q === q) searchOnlineInto(live, q);
  }, 700);
}

async function searchOnlineInto(out, q, { cachedOnly = false } = {}) {
  if (!out) return;
  if (cachedOnly && !onlineCache.has(q)) return;
  out.dataset.q = q;
  if (!onlineCache.has(q)) out.innerHTML = '<p class="sub">Recherche en ligne…</p>';
  try {
    // Une seule requête par recherche, même si la vue se redessine pendant qu'elle est en cours.
    if (!onlineCache.has(q) && !onlinePending.has(q)) {
      onlinePending.set(q, sync.api(`/api/search?q=${encodeURIComponent(q)}`, { timeout: 20000 }).then((r) => r.json()).then((j) => j.results).finally(() => onlinePending.delete(q)));
    }
    const results = onlineCache.get(q) ?? (await onlinePending.get(q));
    onlineCache.set(q, results);
    // Vue redessinée entre-temps (frappe, synchro) : on écrit dans la zone actuelle, et seulement si c'est encore
    // cette recherche (une réponse ancienne n'écrase pas la plus récente).
    if (!out.isConnected) out = $(`#${out.id}`) ?? out;
    if (out.dataset.q !== q) return;
    out.innerHTML = results.length
      ? `<h3 class="cap">En ligne</h3><ul class="list online">${results.map((r) => {
        const ed = cat.byIsbn.get(r.isbn13);
        const owned = ed && cat.copiesOf(ed.id).length;
        const wished = ed && cat.wishByEdition.get(ed.id)?.has(me);
        const readM = ed && me ? cat.readOf(ed.id, me) : null;
        // Une ligne = la fiche (toucher ouvre le détail, avec Ajouter / Je l'ai lu) ; seul le cœur reste à portée de pouce.
        return `<li data-oinfo="${h(r.isbn13)}" class="online-row">${r.cover_url ? `<img class="cover small" alt="" loading="lazy" referrerpolicy="no-referrer" src="${h(r.cover_url)}">` : '<span class="cover small ph-mini" aria-hidden="true"></span>'}<div><b>${h(r.title ?? r.isbn13)}</b><div class="sub">${h([r.authors?.join(', '), r.publisher, r.published?.slice(0, 4)].filter(Boolean).join('\u00a0· '))}${langName(r.language) ? `\u00a0· <span class="warn">${h(langName(r.language))}</span>` : ''}</div>${owned ? '<div class="sub ok-line">✓ Vous l’avez</div>' : readM ? `<div class="sub ok-line">✓ ${h(readNote(readM))}</div>` : ''}</div>
          ${owned || !me ? '' : `<button type="button" class="wish-chk${wished ? ' on' : ''}" data-owish="${h(r.isbn13)}" ${wished ? 'disabled' : ''} aria-pressed="${!!wished}" aria-label="Envie : ${h(r.title ?? '')}" title="${wished ? 'Dans vos envies' : 'Envie'}">${HEART_ICON}</button>`}</li>`;
      }).join('')}</ul>`
      : '<p class="sub">Rien trouvé en ligne.</p>';
  } catch (err) {
    if (out.dataset.q === q) out.innerHTML = `<p class="sub">Recherche en ligne impossible : ${h(err.message)}</p>`;
  }
}

/** « Pour qui ? » : une personne du foyer (null si on ferme). */
function pickPerson(title) {
  return new Promise((done) => {
    const people = users.map((u) => u.name).filter((u) => u !== 'commun');
    openSheet(`<h2>${h(title)}</h2><ul class="read-by">${people.map((u) => `<li><button class="btn" data-who="${h(u)}">${ownerBadge(u)} ${h(ownerName(u))}</button></li>`).join('')}</ul>
      <div class="actions"><button class="btn" data-act="close">Annuler</button></div>`);
    $('#sheet').onclick = (e) => {
      const who = e.target.closest('[data-who]')?.dataset.who;
      if (!who && !e.target.closest('[data-act=close]')) return;
      closeSheet();
      done(who ?? null);
    };
  });
}

/** Envie d'un livre connu par son ISBN seulement (scan, recherche en ligne) : fiche connue, sinon créée par le
 *  serveur (même hors ligne : l'envie part à la prochaine synchro et la fiche se complète alors). */
async function wishByIsbn(isbn, who = me) {
  const known = cat.byIsbn.get(isbn);
  if (known) return setWish(known, true, who);
  // Fiche pas encore au catalogue : le titre vu dans la recherche la nomme d'emblée (la BnF la complétera).
  const title = onlineTitle(isbn);
  await sync.queue({ kind: 'set_wish', isbn, on: true, ...(title ? { edition: { title } } : {}), ...(who !== me ? { for: who } : {}) });
  await sync.sync();
  await reload();
  toast(`Ajouté aux envies${who !== me ? ` ${h(de(ownerName(who)))}` : ''}${sync.state.online ? '' : ' : la fiche arrivera à la prochaine synchro'}`);
}

/** Envies encore à combler (personne n'a ce livre ni ce tome), par personne. */
function openWishes() {
  const by = new Map();
  for (const w of cat.wishes) {
    const ed = cat.editions.get(w.edition_id);
    if (!ed || cat.wishFilled(w)) continue;
    (by.get(w.user) ?? by.set(w.user, []).get(w.user)).push({ w, ed });
  }
  return by;
}

/** Liste d'envies d'une personne, en texte : à copier ou à envoyer (cadeaux). */
function wishText(user, items) {
  const lines = items.map(({ ed }) => {
    const en = cat.entriesOf(ed.id)[0];
    const s = en && cat.series.get(en.series_id);
    const p = ed.current_price_cents > 0 ? ed.current_price_cents : ed.price_cents;
    return [displayTitle(ed), s && !displayTitle(ed).startsWith(s.name) && `${s.name}${/^\d/.test(en.number ?? '') ? ` T.${en.number}` : ''}`, cat.publisherOf(ed), ed.isbn13 && `EAN ${ed.isbn13}`, p > 0 && euros(p)].filter(Boolean).join(' · ');
  });
  return [`Envies ${de(ownerName(user))}`, ...lines.map((l) => `- ${l}`)].join('\n');
}

// --- Liens de partage publics (lecture seule) ---

/** Crée (ou retrouve) le lien public d'une liste d'envies, d'une fiche ou d'une série, et propose de l'envoyer. */
async function openShareSheet(kind, target, label) {
  if (!sync.state.online) return toast('Hors ligne : le lien se crée sur le serveur.');
  let url;
  try {
    const r = await (await sync.api('/api/share', { method: 'POST', body: JSON.stringify({ kind, target }) })).json();
    url = new URL(r.url, location.origin).href;
    openSheet(`<h2>Partager</h2><p class="sub">${h(label)} : une page en lecture seule, ouverte à qui a le lien, sans connexion. Elle ne montre ni propriétaires ni prix payés.</p>
      <p class="share-url"><input readonly value="${h(url)}" aria-label="Lien de partage"></p>
      <div class="actions">${navigator.share ? '<button class="btn primary" data-act="send">Envoyer</button>' : ''}<button class="btn${navigator.share ? '' : ' primary'}" data-act="copy">Copier</button><a class="btn" href="${h(url)}" target="_blank" rel="noopener">Ouvrir</a></div>
      <p><button class="link danger" data-act="revoke">Retirer ce lien</button> <span class="sub">(il cessera de marcher ; un nouveau partage en crée un autre)</span></p>`);
    $('#sheet').onclick = async (e) => {
      const a = e.target.closest('[data-act]')?.dataset.act;
      try {
        if (a === 'send') await navigator.share({ title: label, url });
        if (a === 'copy') {
          await navigator.clipboard.writeText(url);
          toast('Lien copié');
        }
        if (a === 'revoke') {
          await sync.api('/api/share', { method: 'DELETE', body: JSON.stringify({ token: r.token }) });
          closeSheet();
          toast('Lien retiré');
        }
      } catch {
        /* partage annulé */
      }
    };
  } catch (err) {
    toast(`Partage impossible : ${h(err.message)}`);
  }
}

// --- Prêts ---

/** « sortie le 15 mars 2027 » (tome annoncé à la main) ou « dépôt légal 2027 » (année de la BnF). */
function releaseText(p) {
  return /^\d{4}-\d{2}-\d{2}/.test(p ?? '') ? `sortie le ${frDate(p)}` : `dépôt légal ${h(p)}`;
}

/** « 15 janvier 2027 » d'une date AAAA-MM-JJ ou d'un instant en millisecondes. */
function frDate(v) {
  const d = typeof v === 'number' ? new Date(v) : new Date(`${String(v).slice(0, 10)}T12:00:00`);
  return d.toLocaleDateString('fr-FR', { day: 'numeric', month: 'long', year: 'numeric' }).replace(/^1 /, '1er ');
}

function openLendSheet(ed, copies) {
  if (!copies.length) return;
  const names = [...new Set([...cat.loans.values()].map((l) => l.borrower).concat(JSON.parse(localStorage.getItem('tranche.emprunteurs') ?? '[]')))];
  openSheet(`<h2>Prêter</h2><p class="sub">${h(displayTitle(ed))}</p>
    <form id="lend-form" class="form">
      ${copies.length > 1 ? `<label>Exemplaire<select name="copy">${copies.map((c, i) => `<option value="${h(c.id)}">${h(`Exemplaire ${i + 1} · ${ownerName(c.owner)}`)}</option>`).join('')}</select></label>` : `<input type="hidden" name="copy" value="${h(copies[0].id)}">`}
      <label>À qui<input name="borrower" required maxlength="80" list="borrowers" autocomplete="off"></label>
      <datalist id="borrowers">${names.map((n) => `<option value="${h(n)}">`).join('')}</datalist>
      <label>Retour prévu <span class="sub">(facultatif : un rappel arrive le lendemain)</span><input name="due" type="date" min="${today()}"></label>
      <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button class="btn primary">Prêter</button></div></form>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
  $('#lend-form').onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const borrower = f.borrower.value.trim();
    if (!borrower) return;
    try {
      localStorage.setItem('tranche.emprunteurs', JSON.stringify([borrower, ...names.filter((n) => n !== borrower)].slice(0, 20)));
    } catch {
      /* navigation privée */
    }
    const now = Date.now();
    const loan = { id: crypto.randomUUID(), copy_id: f.copy.value, borrower, lent_at: now, due_at: f.due.value || null, created_at: now, updated_at: now };
    closeSheet();
    await store.putPending('loan', loan);
    await sync.queue({ kind: 'lend', loan_id: loan.id, copy_id: loan.copy_id, borrower, lent_at: now, due_at: loan.due_at });
    await reload();
    toast(`« ${h(displayTitle(ed))} » prêté à ${h(borrower)}`);
  };
}

async function returnLoan(loanId) {
  const l = [...cat.loans.values()].find((x) => x.id === loanId);
  if (!l) return;
  const now = Date.now();
  await store.putPending('loan', { ...l, returned_at: now, updated_at: now });
  await sync.queue({ kind: 'return_loan', loan_id: loanId, returned_at: now });
  await reload();
  toast(`Rendu par ${h(l.borrower)}`, { label: 'Annuler', run: async () => {
    // Le même prêt rouvert (pas un nouveau prêt) : le serveur efface la date de retour.
    await store.putPending('loan', { ...l, returned_at: null, updated_at: Date.now() });
    await sync.queue({ kind: 'return_loan', loan_id: l.id, undo: true });
    await reload();
  } });
}

/** Tous les prêts en cours, les retards d'abord. */
function openLoansSheet() {
  const day = today();
  const render = () => {
    const rows = [...cat.loans.values()].map((l) => {
      const c = cat.copies.find((x) => x.id === l.copy_id);
      return { l, c, ed: c && cat.editions.get(c.edition_id), late: !!l.due_at && l.due_at < day };
    }).filter((r) => r.ed).sort((a, b) => b.late - a.late || (a.l.due_at ?? '9').localeCompare(b.l.due_at ?? '9') || a.l.lent_at - b.l.lent_at);
    return rows.length
      ? `<ul class="list loans">${rows.map(({ l, c, ed, late }) => `<li class="${late ? 'late' : ''}">${cover(ed, 'small')}<div><b>${h(displayTitle(ed))}</b><div class="sub">${h(l.borrower)} · depuis le ${h(frDate(l.lent_at))}${l.due_at ? ` · ${late ? '<span class="warn">à rendre depuis</span>' : 'retour'} le ${h(frDate(l.due_at))}` : ''}${multiOwners() ? ` · ${h(ownerName(c.owner))}` : ''}</div></div>${canEdit() ? `<button class="btn small" data-return="${h(l.id)}">Rendu</button>` : ''}</li>`).join('')}</ul>`
      : '<p class="sub">Aucun livre prêté.</p>';
  };
  openSheet(`<h2>Livres prêtés</h2><div id="loans-list">${render()}</div><div class="actions"><button class="btn" data-act="close">Fermer</button></div>`);
  $('#sheet').onclick = async (e) => {
    if (e.target.closest('[data-act=close]')) return closeSheet();
    const id = e.target.closest('[data-return]')?.dataset.return;
    if (!id) return;
    await returnLoan(id);
    $('#loans-list').innerHTML = render();
  };
}

const ROLE_FR = { admin: 'administrateur', member: 'membre', lecteur: 'lecteur' };

/** Membres du foyer (administrateurs) : rôles, noms, invitations (mode local). */
function membersHtml() {
  if (!isAdmin()) return '';
  const mode = sync.state.authMode ?? 'proxy';
  const rows = users.map((u) => {
    const roleSel = mode === 'proxy'
      ? `<span class="sub">${h(ROLE_FR[u.role] ?? u.role)}</span>`
      : `<select data-role-of="${h(u.name)}" aria-label="Rôle de ${h(ownerName(u.name))}" ${u.name === me ? 'disabled' : ''}>${Object.entries(ROLE_FR).map(([k, l]) => `<option value="${k}" ${u.role === k ? 'selected' : ''}>${l}</option>`).join('')}</select>`;
    const acct = u.account ? '<span class="sub">compte</span>' : mode === 'local' ? `<button class="link" data-invite-member="${h(u.name)}">Lui créer un compte</button>` : '<span class="sub">sans compte</span>';
    // Le nom d'un compte du mandataire vient de lui (il serait réécrit à la visite suivante) : pas de renommage ici.
    const nameEl = mode === 'proxy' && u.account ? `<span class="member-name">${h(ownerName(u.name))}</span>` : `<button class="link member-name" data-rename="${h(u.name)}" title="Renommer">${h(ownerName(u.name))}</button>`;
    return `<li>${ownerBadge(u.name)}${nameEl}<span class="member-role">${roleSel}</span><span class="member-acct">${acct}</span></li>`;
  }).join('');
  const note = mode === 'proxy' ? 'Les rôles suivent les groupes d’Authelia (admins, lecteurs).' : mode === 'oidc' ? 'Les comptes viennent de votre fournisseur d’identité : un nouveau membre se connecte simplement.' : '';
  return `<section class="panel members"><h2 class="panel-t">Membres du foyer</h2><ul class="member-list">${rows}</ul>
    ${note ? `<p class="sub">${note}</p>` : ''}
    <div class="actions">${mode === 'local' ? '<button class="btn small" id="invite-new">Inviter quelqu’un</button>' : ''}${sync.state.online ? '<button class="btn small" id="add-member">Ajouter un membre sans compte (un enfant)</button>' : ''}</div></section>`;
}

/** Lien d'invitation à envoyer (copier, partager). */
async function inviteFlow(member = null) {
  // Le compte d'un membre existant garde son rôle (un enfant lecteur reste lecteur).
  const role = member ? (users.find((u) => u.name === member)?.role ?? 'member') : await new Promise((done) => {
    openSheet(`<h2>Inviter quelqu’un</h2><p class="sub">Un lien valable 7 jours, à usage unique, pour créer son compte.</p><ul class="read-by">${Object.entries(ROLE_FR).map(([k, l]) => `<li><button class="btn" data-r="${k}">${l}${k === 'lecteur' ? ' <span class="sub">(consulte, marque ses lectures et ses envies)</span>' : ''}</button></li>`).join('')}</ul><div class="actions"><button class="btn" data-act="close">Annuler</button></div>`);
    $('#sheet').onclick = (e) => {
      const r = e.target.closest('[data-r]')?.dataset.r;
      if (r || e.target.closest('[data-act=close]')) {
        closeSheet();
        done(r ?? null);
      }
    };
  });
  if (!role) return;
  try {
    const { url } = await (await sync.api('/api/invites', { method: 'POST', body: JSON.stringify({ role, member }) })).json();
    const full = new URL(url, location.origin).href;
    openSheet(`<h2>Invitation</h2><p class="sub">${member ? `Pour ${h(ownerName(member))} : ses livres et ses lectures restent les siens.` : `Rôle : ${h(ROLE_FR[role])}.`} Valable 7 jours, une seule fois.</p><p class="share-url"><input readonly value="${h(full)}"></p>
      <div class="actions">${navigator.share ? '<button class="btn primary" data-act="send">Envoyer</button>' : ''}<button class="btn" data-act="copy">Copier</button><button class="btn" data-act="close">Fermer</button></div>`);
    $('#sheet').onclick = async (e) => {
      const a = e.target.closest('[data-act]')?.dataset.act;
      try {
        if (a === 'send') await navigator.share({ title: 'Invitation à Tranche', url: full });
        if (a === 'copy') {
          await navigator.clipboard.writeText(full);
          toast('Lien copié');
        }
      } catch {
        // partage annulé
      }
      if (a === 'close') closeSheet();
    };
  } catch (err) {
    toast(`Invitation impossible : ${h(err.message)}`);
  }
}

function openPasswordSheet() {
  openSheet(`<h2>Changer de mot de passe</h2><form id="pw-form" class="form"><label>Mot de passe actuel<input name="old" type="password" autocomplete="current-password" required></label>
    <label>Nouveau mot de passe<input name="new" type="password" autocomplete="new-password" minlength="8" required></label><p class="hint">8 caractères au moins.</p>
    <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button class="btn primary">Changer</button></div></form>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
  $('#pw-form').onsubmit = async (e) => {
    e.preventDefault();
    try {
      await sync.api('/api/password', { method: 'POST', body: JSON.stringify({ old: e.target.old.value, new: e.target.new.value }) });
      closeSheet();
      toast('Mot de passe changé');
    } catch (err) {
      toast(h(err.message));
    }
  };
}

/** Membre du foyer sans compte : il peut posséder des livres et avoir ses lectures (« Lu par… »). */
function openAddMember() {
  openSheet(`<h2>Ajouter un membre du foyer</h2>
    <p class="sub">Pour quelqu’un qui ne se connecte pas (un enfant) : il pourra posséder des livres, et vous marquerez ses lectures avec « Lu par… ».</p>
    <form id="member-form" class="form"><label>Prénom<input name="display" required maxlength="40" autocomplete="off"></label>
      <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button class="btn primary">Ajouter</button></div></form>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
  $('#member-form').onsubmit = async (e) => {
    e.preventDefault();
    const display = e.target.display.value.trim();
    if (!display) return;
    // Même identifiant que le serveur (minuscules, sans accents ni espaces) : un doublon se dit tout de suite.
    const key = (x) => normalize(x).replace(/[^a-z0-9]/g, '');
    const twin = users.find((u) => key(u.name) === key(display) || key(u.display ?? '') === key(display));
    if (twin) return toast(`${h(ownerName(twin.name))} fait déjà partie du foyer`);
    if (!key(display) || key(display) === 'commun') return toast('Ce prénom ne convient pas : il faut au moins une lettre (et pas « commun »).');
    closeSheet();
    await sync.queue({ kind: 'add_member', display });
    toast(`${h(display)} fait partie du foyer`);
  };
}

// --- Collection (résumé, à faire, valeurs, export, synchro) ---

function renderCollection() {
  const el = $('#view-collection');
  const st = sync.state;
  const books = new Set(cat.copies.map((c) => c.edition_id)).size;
  const owned = cat.ownedSeries();
  const ajour = owned.filter((s) => cat.seriesState(s.id).tone === 'ok').length;
  // Tout le foyer, même sans livre encore (un membre qu'on vient d'ajouter) ; « commun » seulement s'il sert.
  const byOwner = Object.fromEntries(users.map((u) => [u.name, 0]));
  for (const c of cat.copies) byOwner[c.owner] = (byOwner[c.owner] ?? 0) + 1;
  const byType = {};
  for (const c of cat.copies) {
    const t = cat.editions.get(c.edition_id)?.book_type ?? 'autre';
    byType[t] = (byType[t] ?? 0) + 1;
  }
  // Valeur à neuf : l'édition de référence de chaque tome (pas un tirage de luxe d'une autre édition).
  const value = cat.copies.reduce((a, c) => a + (newPrice(c.edition_id) ?? 0), 0);
  const VAL_ALL = valueBy('all', cat.copies)[0]?.[1];
  const lateLoans = [...cat.loans.values()].filter((l) => l.due_at && l.due_at < today()).length;
  const noPrice = cat.copies.filter((c) => newPrice(c.edition_id) == null).length;
  const spent = cat.copies.reduce((a, c) => a + (c.purchase_price_cents ?? 0), 0);
  const estimated = cat.copies.reduce((a, c) => a + (c.estimated_value_cents ?? 0), 0);
  const nEstimated = cat.copies.filter((c) => c.estimated_value_cents != null).length;
  // Les tâches de la personne connectée ; celles des autres membres du foyer tiennent en une ligne grise.
  const todo = todoCounts();
  const unplaced = unplacedBooks().filter(({ ed }) => !me || cat.copiesOf(ed.id).some((c) => c.owner === me));
  const others = users.map((u) => u.name).filter((o) => o !== me).map((o) => ({ o, t: todoCounts(o) })).filter(({ t }) => t.unverified || t.unplaced);
  // Contrôle de cohérence : une série dont les livres possédés n'ont pas tous le même type (« autre » mis à part).
  const mixed = cat.ownedSeries().map((s) => {
    const n = new Map();
    for (const e of cat.entriesBySeries.get(s.id) ?? []) for (const id of cat.linksByEntry.get(e.id) ?? []) {
      const t = cat.editions.get(id)?.book_type;
      if (t && t !== 'autre' && cat.copies.some((c) => c.edition_id === id)) n.set(t, (n.get(t) ?? 0) + 1);
    }
    return n.size > 1 ? { s, types: [...n].sort((a, b) => b[1] - a[1]) } : null;
  }).filter(Boolean);
  // Fiches à compléter : celles de tout le foyer (un livre scanné pour un autre membre reste à compléter par qui scanne).
  const draftList = draftEditions();
  const drafts = draftList.length;
  const draftsBy = Object.entries(draftList.reduce((a, d) => ((a[d.owner] = (a[d.owner] ?? 0) + 1), a), {}));
  const noCover = noCoverEditions().length;
  const ago = st.lastSync ? Math.round((Date.now() - st.lastSync) / 60000) : null;
  el.innerHTML = `<div class="panels">
    <section class="panel summary">
      <p class="big-line"><span class="big-num">${books}</span> livre${books > 1 ? 's' : ''}${cat.copies.length !== books ? ` <span class="sub" title="Un livre possédé en double compte pour deux exemplaires">(${cat.copies.length} exemplaires, doublons compris)</span>` : ''} · <b>${owned.length}</b> séries · <b>${ajour}</b> à jour</p>
      <p>${Object.entries(byOwner).map(([o, n]) => `<span class="nowrap">${ownerBadge(o)} ${h(ownerName(o))} <b>${n}</b></span>`).join(' · ')}${cat.copies.length !== books ? ' <span class="sub">exemplaires</span>' : ''}</p>

      <p class="sub">${Object.entries(byType).sort((x, y) => y[1] - x[1]).map(([t, n]) => `<span class="nowrap">${h(TYPES[t] ?? t)} : ${n}</span>`).join(' · ')}</p>
    </section>
    <div class="panel-stack">
    <section class="panel">
      <h2 class="panel-t">À faire</h2>
      ${todo.unverified ? `<div class="todo-row"><span><b>${todo.unverified}</b> livre${todo.unverified > 1 ? 's' : ''} à confirmer <span class="sub">(édition exacte : scanner le code-barre)</span></span><button class="btn small primary" id="go-assoc">Confirmer par étagère</button></div>` : ''}
      ${unplaced.length ? `<div class="todo-row"><span><b>${unplaced.length}</b> livre${unplaced.length > 1 ? 's' : ''} sans numéro de tome <span class="sub">(intégrales : tomes à préciser)</span></span><button class="btn small" id="go-unplaced">Préciser</button></div>` : ''}
      ${drafts ? `<div class="todo-row"><span><b>${drafts}</b> fiche${drafts > 1 ? 's' : ''} à compléter <span class="sub">(titre provisoire${draftsBy.length > 1 || draftsBy[0]?.[0] !== me ? ` : ${draftsBy.map(([o, n]) => `${h(ownerName(o))} ${n}`).join(', ')}` : ''})</span></span>${canEdit() ? '<button class="btn small" id="go-drafts">Compléter</button>' : ''}</div>` : ''}
      ${noCover ? `<div class="todo-row"><span><b>${noCover}</b> livre${noCover > 1 ? 's' : ''} sans couverture <span class="sub">(le serveur en cherche encore ; sinon, une photo)</span></span><button class="btn small" id="go-nocover">Voir</button></div>` : ''}
      ${cat.loans.size ? `<div class="todo-row"><span><b>${cat.loans.size}</b> livre${cat.loans.size > 1 ? 's' : ''} prêté${cat.loans.size > 1 ? 's' : ''}${lateLoans ? ` · <span class="warn">${lateLoans} en retard</span>` : ''}</span><button class="btn small" id="go-loans">Voir</button></div>` : ''}
      ${mixed.length ? `<div class="todo-row todo-mixed"><span><b>${mixed.length}</b> série${mixed.length > 1 ? 's' : ''} aux types mêlés <span class="sub">(${mixed.map(({ s, types }) => `<button class="link" data-series="${h(s.id)}">${h(s.name)}</button> : ${types.map(([t, k]) => `${h(TYPES[t] ?? t)} ${k}`).join(', ')}`).join(' · ')})</span></span></div>` : ''}
      ${!todo.unverified && !unplaced.length && !drafts && !noCover && !cat.loans.size && !mixed.length ? '<p class="sub">Rien à faire.</p>' : ''}
      ${others.length ? `<p class="sub">${others.map(({ o, t }) => `${h(ownerName(o))} : ${[t.unverified && `${t.unverified} à confirmer`, t.unplaced && `${t.unplaced} sans numéro`].filter(Boolean).join(', ')}`).join(' · ')}</p>` : ''}
    </section>
    ${statsHtml()}
    ${membersHtml()}
    </div>
    <section class="panel">
      <h2 class="panel-t">Valeurs</h2>
      <p>Valeur à neuf <span class="sub" title="Prix éditeur, à défaut le prix actuel en librairie">(prix éditeur)</span> <b>${euros(value)}</b>${noPrice ? ` <span class="sub">· ${noPrice} livre${noPrice > 1 ? 's' : ''} sans prix connu</span>` : ''}</p>
      ${avgOf(VAL_ALL) ? `<p>Prix moyen <b>${euros(avgOf(VAL_ALL))}</b></p>` : ''}
      ${valueTable('Par personne', 'owner', cat.copies)}
      ${valueTable('Par type', 'type', cat.copies)}
      ${spent ? `<p>Dépensé <b>${euros(spent)}</b></p>` : ''}
      ${estimated ? `<p>Cote de revente <span class="sub">(${nEstimated} livre${nEstimated > 1 ? 's' : ''} estimé${nEstimated > 1 ? 's' : ''} à la main)</span> <b>${euros(estimated)}</b></p>` : '<p class="sub">Cote de revente : à saisir livre par livre (Gérer → l’exemplaire), faute de source fiable.</p>'}
    </section>
    <section class="panel">
      <h2 class="panel-t">Cet appareil</h2>
      <div class="dev-secs"><div class="dev-sec">
      <h3 class="cap">Couvertures</h3>
      ${'caches' in window ? `<p class="sub">Pour voir les couvertures sans réseau.</p><div class="actions"><button class="btn" id="keep-covers">Garder hors ligne</button></div><p><span class="sub" id="keep-covers-state">${coversKept != null ? `${coversKept} couvertures gardées` : ''}</span></p>` : ''}
      </div><div class="dev-sec">
      <h3 class="cap">Notifications</h3>
      <div id="push-state">${pushSupported() ? '<p class="sub">…</p>' : `<p class="sub">${/iPhone|iPad/.test(navigator.userAgent) && !navigator.standalone ? 'Sur iPhone, ajoutez Tranche à l’écran d’accueil (Partager → Sur l’écran d’accueil) pour recevoir les nouveaux tomes.' : 'Ce navigateur ne reçoit pas de notifications.'}</p>`}</div>
      </div><div class="dev-sec">
      <h3 class="cap">Synchronisation</h3>
      <p>${me ? `Connecté : <b>${h(ownerName(me))}</b> <span class="sub">(${h(ROLE_FR[myRole()] ?? myRole())})</span>` : 'Pas encore connecté'}</p>
      ${sync.state.authMode && sync.state.authMode !== 'proxy' ? `<p>${sync.state.authMode === 'local' ? '<button class="link" id="pw-change">Changer de mot de passe</button> · ' : ''}<button class="link" id="logout">Se déconnecter</button></p>` : ''}
      <p class="sub">${st.online ? 'Serveur joignable' : 'Serveur injoignable (hors ligne ou VPN coupé) : tout reste utilisable'}${ago != null ? ` · dernière synchro ${ago < 1 ? 'à l’instant' : `il y a ${ago} min`}` : ''}</p>
      ${st.pending ? `<p class="sub">${st.pending} modification${st.pending > 1 ? 's' : ''} en attente d’envoi</p>` : ''}
      ${st.error ? `<p class="warn">${h(st.error)}</p>` : ''}
      ${st.needLogin ? `<p class="warn">Session expirée : les changements attendent sur cet appareil.</p>` : ''}
      <div class="actions">${st.needLogin ? `<button class="btn primary" id="do-login">Se reconnecter</button>` : ''}<button class="btn" id="do-sync">Synchroniser</button></div>
      </div><div class="dev-sec">
      <h3 class="cap">Export</h3>
      <p class="sub">${filtered() ? 'La vue filtrée de la bibliothèque' : 'Toute la bibliothèque'} (${libraryItems().length} livres), fabriquée sur cet appareil.</p>
      <div class="actions"><button class="btn" data-export="csv">Tableur (CSV)</button><button class="btn" data-export="json" title="Toute la copie locale, pour une sauvegarde">Sauvegarde (JSON)</button></div>
      </div><div class="dev-sec">
      <h3 class="cap">Journal des scans</h3>
      <p class="sub">Chaque code lu : quand, par qui, ce que l’app en a fait et la fiche qu’il désigne.</p>
      <div class="actions"><button class="btn" id="go-journal">Ouvrir le journal</button></div>
      </div></div>
    </section>
    </div>`;
  $('#go-assoc')?.addEventListener('click', openConfirmSheet);
  $('#add-member')?.addEventListener('click', openAddMember);
  $('#go-loans')?.addEventListener('click', openLoansSheet);
  $('#pw-change')?.addEventListener('click', openPasswordSheet);
  for (const b of $$('[data-stats-who]', el)) b.addEventListener('click', () => {
    ui.statsWho = b.dataset.statsWho;
    ui.statsOpen = true;
    renderCollection();
  });
  $('#logout')?.addEventListener('click', () => sync.logout());
  $('#invite-new')?.addEventListener('click', () => inviteFlow());
  for (const b of $$('[data-invite-member]', el)) b.addEventListener('click', () => inviteFlow(b.dataset.inviteMember));
  for (const sel of $$('[data-role-of]', el)) sel.addEventListener('change', async () => {
    await sync.queue({ kind: 'set_role', name: sel.dataset.roleOf, role: sel.value });
    await sync.sync();
    toast(sync.state.error ? h(sync.state.error) : `${h(ownerName(sel.dataset.roleOf))} : ${h(ROLE_FR[sel.value])}`);
  });
  for (const b of $$('[data-rename]', el)) b.addEventListener('click', async () => {
    const name = prompt('Nom affiché', ownerName(b.dataset.rename));
    if (!name?.trim()) return;
    await sync.queue({ kind: 'rename_member', name: b.dataset.rename, display: name.trim() });
    await sync.sync();
    await reload();
  });
  $('.panel.stats details')?.addEventListener('toggle', (e) => (ui.statsOpen = e.target.open));
  if (pushSupported()) renderPushState();
  // Le bouton de l'en-tête de ligne (clavier, lecteur d'écran) et toute la ligne (souris, toucher).
  for (const tr of $$('.vals [data-val]', el)) tr.addEventListener('click', () => openValueSheet(tr.dataset.val));
  $('#go-journal')?.addEventListener('click', () => openJournal());
  $('#keep-covers')?.addEventListener('click', keepCoversOffline);
  $('#go-drafts')?.addEventListener('click', openDraftsSheet);
  $('#go-nocover')?.addEventListener('click', openNoCoverSheet);
  $('#go-unplaced')?.addEventListener('click', () => openUnplacedSheet(unplaced));
  $('#do-sync').onclick = async () => {
    await sync.sync();
    await reload();
  };
  $('#do-login')?.addEventListener('click', sync.login);
  for (const b of $$('[data-export]', el)) b.onclick = () => (b.dataset.export === 'csv' ? exportCsv(libraryItems()) : exportJson());
}

const SCAN_MODES = { verifier: 'Vérifier', ajouter: 'Ajouter', inventaire: 'Inventaire', associer: 'Association' };
const SCAN_VERDICTS = {
  owned: 'déjà là', owned_other: 'autre édition', upcoming: 'à paraître', missing: 'tome manquant', unknown: 'inconnu',
  unknown_known: 'pas dans la bibliothèque', associe: 'associé', question: 'question posée',
};

/** Journal des scans (serveur, 200 par page) : ouvrir une ligne ouvre la fiche du code. */
async function openJournal() {
  openSheet('<h2>Journal des scans</h2><p class="sub" id="journal-state">Chargement…</p><ul class="list journal"></ul>');
  const list = $('#sheet .journal');
  let before = null, day = '';
  const more = async () => {
    let rows;
    try {
      rows = (await (await sync.api(`/api/scans${before ? `?before=${before}` : ''}`, { timeout: 15000 })).json()).scans;
    } catch {
      $('#journal-state').textContent = 'Serveur injoignable : le journal se lit en ligne.';
      return;
    }
    $('#sheet .journal-more')?.remove();
    $('#journal-state').textContent = rows.length || before ? '' : 'Aucun scan enregistré pour l’instant.';
    for (const r of rows) {
      const at = new Date(r.scanned_at);
      const d = at.toLocaleDateString('fr-FR', { weekday: 'long', day: 'numeric', month: 'long' });
      if (d !== day) list.insertAdjacentHTML('beforeend', `<li class="journal-day">${h((day = d).charAt(0).toUpperCase() + d.slice(1))}</li>`);
      const ed = cat.editions.get(r.edition_id);
      const title = r.title ?? 'Introuvable dans les catalogues';
      list.insertAdjacentHTML('beforeend', `<li ${r.edition_id ? `data-ed="${h(r.edition_id)}"` : ''}>${ed ? cover(ed, 'small') : ''}<div>
        <b>${h(title)}</b><div class="sub">${r.series ? `${h(r.series)} · ` : ''}${h(r.code)}</div>
        <div class="sub">${at.toLocaleTimeString('fr-FR', { hour: '2-digit', minute: '2-digit', second: '2-digit' })} · ${h(SCAN_MODES[r.mode] ?? r.mode)} · ${h(SCAN_VERDICTS[r.verdict] ?? r.verdict)}${r.user ? ` · ${h(ownerName(r.user))}` : ''}</div>
        ${r.detail ? `<div class="sub">${h(r.detail)}</div>` : ''}</div></li>`);
    }
    if (rows.length === 200) {
      before = rows[rows.length - 1].scanned_at;
      list.insertAdjacentHTML('afterend', '<div class="actions journal-more"><button class="btn">Plus anciens</button></div>');
      $('#sheet .journal-more button').onclick = more;
    }
  };
  $('#sheet').onclick = (e) => {
    const li = e.target.closest('[data-ed]');
    if (li) openBook(li.dataset.ed);
  };
  await more();
}

/** « À ranger » : chaque livre avec son formulaire (intégrale : les tomes contenus). */
/** Livres possédés au titre provisoire (code-barre sans ISBN, livre introuvable en ligne), de tout le foyer. */
function draftEditions() {
  const out = new Map();
  for (const c of cat.copies) {
    const ed = cat.editions.get(c.edition_id);
    if (ed && !out.has(ed.id) && PROVISIONAL.test(ed.title ?? '')) out.set(ed.id, { ed, owner: c.owner });
  }
  return [...out.values()].sort((a, b) => (a.owner === me ? 0 : 1) - (b.owner === me ? 0 : 1) || (a.ed.created_at ?? 0) - (b.ed.created_at ?? 0));
}

/** Livres possédés sans couverture, de tout le foyer : les siens d'abord, puis par titre. */
function noCoverEditions() {
  const out = new Map();
  for (const c of cat.copies) {
    const ed = cat.editions.get(c.edition_id);
    if (ed && !out.has(ed.id) && !cat.coverOf(ed)) out.set(ed.id, { ed, owner: c.owner });
  }
  return [...out.values()].sort((a, b) => (a.owner === me ? 0 : 1) - (b.owner === me ? 0 : 1) || displayTitle(a.ed).localeCompare(displayTitle(b.ed), 'fr'));
}

/** La liste des livres sans couverture : on en choisit une (sources ou photo), on revient à la liste. */
function openNoCoverSheet() {
  const list = noCoverEditions();
  if (!list.length) return closeSheet();
  openSheet(`<h2>Livres sans couverture</h2>
    <p class="sub">Le serveur cherche encore les couvertures manquantes, une à la fois. Pour un livre ancien ou rare, le plus simple est de le prendre en photo.</p>
    <ul class="list">${list.map(({ ed, owner }) => `<li>${cover(ed, 'small')}<div><b>${h(displayTitle(ed))}</b><div class="sub">${ownerBadge(owner)} ${h(ownerName(owner))}${ed.publisher ? `\u00a0· ${h(ed.publisher)}` : ''}</div></div>
      ${canEdit() ? `<div class="row-acts"><button class="btn small" data-nocover="${h(ed.id)}">Couverture</button></div>` : ''}</li>`).join('')}</ul>`);
  $('#sheet').onclick = (e) => {
    const b = e.target.closest('[data-nocover]');
    if (b) openCoverSheet(cat.editions.get(b.dataset.nocover), { after: openNoCoverSheet });
  };
}

/** La liste des fiches à compléter : on en ouvre une, on la corrige, on revient à la liste. */
function openDraftsSheet() {
  const list = draftEditions();
  if (!list.length) return closeSheet();
  openSheet(`<h2>Fiches à compléter</h2>
    <p class="sub">Rien à faire pour un livre tout juste paru : le serveur le cherche de nouveau chaque jour. Pour un code-barre qui n’est pas un ISBN, l’ISBN est souvent imprimé à l’intérieur, sur la page des mentions légales ; sinon, saisissez le titre.</p>
    <ul class="list drafts">${list.map(({ ed, owner }) => `<li>${cover(ed, 'small')}<div><b>${h(displayTitle(ed))}</b><div class="sub">${ownerBadge(owner)} ${h(ownerName(owner))}${ed.created_at ? `\u00a0· scanné le ${h(frDate(ed.created_at))}` : ''}</div></div>
      <div class="row-acts">${ed.isbn13 ? `<button class="btn small primary" data-fetch="${h(ed.id)}">Chercher les infos</button>` : ''}<button class="btn small" data-draft="${h(ed.id)}">Saisir</button></div></li>`).join('')}</ul>`);
  $('#sheet').onclick = (e) => {
    const f = e.target.closest('[data-fetch]');
    if (f) return fetchInfos(f, cat.editions.get(f.dataset.fetch), (filled) => filled.length && openDraftsSheet());
    const b = e.target.closest('[data-draft]');
    if (b) openEditBook(b.dataset.draft, { after: openDraftsSheet });
  };
}

function openUnplacedSheet(unplaced) {
  openSheet(`<h2>Livres sans numéro de tome</h2>
    <p class="sub">Intégrales : indiquez les tomes qu’elles contiennent, sinon ces tomes apparaîtront à acheter.</p>
    <ul class="list">${unplaced.map(({ ed, entry }) => `<li>${cover(ed, 'small')}<div><b>${h(ed.title)}</b><div class="sub">${h(cat.series.get(entry.series_id)?.name ?? '')} · ${{ integrale: 'intégrale', hs: 'hors-série', autre: 'sans numéro' }[cat.kindOf(entry, ed)]}</div></div>
      <div class="row-acts">${cat.kindOf(entry, ed) === 'integrale' ? '' : `<button class="btn small" data-hs-ed="${h(ed.id)}" data-sid="${h(entry.series_id)}">Hors-série</button>`}<button class="btn small" data-place-ed="${h(ed.id)}" data-sid="${h(entry.series_id)}">${cat.kindOf(entry, ed) === 'integrale' ? 'Indiquer les tomes' : 'C’est le tome…'}</button></div></li>`).join('')}</ul>`);
  $('#sheet').onclick = async (e) => {
    const b = e.target.closest('[data-place-ed]');
    if (b) openPlaceSheet(cat.editions.get(b.dataset.placeEd), b.dataset.sid);
    // Hors-série (préquelle, album spécial) : rangé à part, il ne réclame plus de numéro.
    const hs = e.target.closest('[data-hs-ed]');
    if (hs) {
      hs.disabled = true;
      await sync.queue({ kind: 'place_edition', edition_id: hs.dataset.hsEd, series_id: hs.dataset.sid, number: 'HS' });
      await sync.sync();
      await reload();
      toast(sync.state.pending ? 'Hors ligne : ce sera enregistré à la prochaine synchronisation' : 'Rangé en hors-série');
      const left = unplacedBooks().filter(({ ed }) => !me || cat.copiesOf(ed.id).some((c) => c.owner === me));
      if (left.length) openUnplacedSheet(left);
      else closeSheet();
    }
  };
}

/** Tome lu par la personne connectée, quelle que soit l'édition (album, intégrale). */
const entryReadByMe = (entry) => !!me && (cat.linksByEntry.get(entry.id) ?? []).some((id) => cat.readMark(id, me));

/** « Le nouveau tome de ta série est sorti » : tomes découverts par la BnF depuis moins de 3 mois, pas encore
 *  possédés, dans une série dont on a lu tous les tomes qu'on a. Le plus récent d'abord. */
function freshForMe() {
  if (!me) return [];
  const out = [];
  const since = Date.now() - 90 * 24 * 3600e3;
  for (const s of cat.series.values()) {
    const tiles = cat.grid(s.id);
    const news = s.collect === 'integrales'
      ? cat.integralesFor(s.id).filter(({ entries }) => entries.some((e) => e.discovered_at > since)).map(({ ed, entries }) => ({ entry: entries[0], state: 'manquant', ed }))
      : tiles.filter((t) => t.state === 'manquant' && (t.entry.discovered_at > since || releasedSince(t.entry, since)));
    if (!news.length) continue;
    const mine = tiles.filter((t) => t.state === 'possede' && t.copies.some((c) => c.owner === me));
    if (!mine.length || !mine.every((t) => entryReadByMe(t.entry))) continue;
    for (const t of news) {
      const ed = t.ed ?? (cat.linksByEntry.get(t.entry.id) ?? []).map((id) => cat.editions.get(id)).find(Boolean);
      // Un tome annoncé à la main n'a pas encore d'édition : la carte mène à la série. Les tomes manquants avant
      // lui sont signalés (« il manque aussi 3 tomes avant ») : le nouveau n'est pas forcément le prochain à lire.
      const k = Number(t.entry.number);
      const before = Number.isFinite(k) ? tiles.filter((x) => x.regular && x.state === 'manquant' && Number(x.entry.number) < k).length : 0;
      out.push({ entry: t.entry, ed: ed ?? null, s, integ: !!t.ed, before });
    }
  }
  const when = (x) => Math.max(x.entry.discovered_at ?? 0, Date.parse(x.entry.published ?? '') || 0);
  return out.sort((a, b) => when(b) - when(a));
}

/** Sorti (date précise connue, passée) depuis `since` : un tome annoncé arrive en librairie. */
function releasedSince(entry, since) {
  const p = entry.published ?? '';
  if (!/^\d{4}-\d{2}-\d{2}/.test(p)) return false;
  const t = Date.parse(p.slice(0, 10));
  return t >= since && t <= Date.now();
}

/** Lu par la personne connectée (l'édition, ou tous ses tomes lus ailleurs) : la marque, ou null. */
const readOf = (edId) => (me ? cat.readOf(edId, me) : null);
/** Date de lecture ; 0 = lu à une date inconnue (rattrapage, « Lu jusqu'ici »). */
const readDate = (m) => (m.read_at ? frDate(m.read_at) : 'à une date inconnue');

/** Lu / pas lu pour la personne connectée (ou, « Lu par… », un autre membre du foyer), tout de suite à l'écran
 *  (hors ligne compris), puis envoyé. */
async function setRead(ed, read, who = me, quiet = false, at = null, source = undefined) {
  const now = Date.now();
  const cur = cat.readMark(ed.id, who);
  if (!read && !cur) return;
  const readAt = at ?? now;
  await store.putPending('read_mark', read
    ? { id: cur?.id ?? `local-${who}-${ed.id}`, user: who, edition_id: ed.id, read_at: readAt, source: source === undefined ? cur?.source ?? null : source || null, created_at: now, updated_at: now }
    : { ...cur, deleted_at: now, updated_at: now });
  await sync.queue({ kind: 'set_read', edition_id: ed.id, read, read_at: readAt, ...(source !== undefined ? { source } : {}), ...(who !== me ? { for: who } : {}) });
  await reload();
  if (read && who === me && !quiet) setTimeout(() => nudgeNotifications(ed), 5500);
  if (quiet) return;
  const by = who !== me ? ` par ${h(ownerName(who))}` : '';
  // Annuler « pas lu » remet la date de lecture d'origine, pas celle d'aujourd'hui.
  toast(read ? `« ${h(displayTitle(ed))} » : lu${by}` : `« ${h(displayTitle(ed))} » : pas lu${by}`, { label: 'Annuler', run: () => setRead(ed, !read, who, false, read ? null : cur?.read_at) });
}

// --- Propositions au bon moment (une fois chacune, gardées dans les préférences de l'appareil) ---

let installEvent = null;
window.addEventListener('beforeinstallprompt', (e) => {
  e.preventDefault();
  installEvent = e;
});
const standalone = () => matchMedia('(display-mode: standalone)').matches || navigator.standalone === true;

function nudgedOnce(key) {
  prefs.nudged ??= {};
  if (prefs.nudged[key]) return false;
  prefs.nudged[key] = Date.now();
  savePrefs();
  return true;
}

/** À l'ouverture : installer l'appli (sa copie du catalogue n'est plus effacée), garder les données de l'appareil. */
function startupNudges() {
  prefs.visits = (prefs.visits ?? 0) + 1;
  savePrefs();
  // Données gardées : le navigateur n'efface plus la copie locale quand la place manque.
  if (cat.copies.length && navigator.storage?.persist && nudgedOnce('persist')) navigator.storage.persist().catch(() => {});
  // Installer : au deuxième passage, quand la bibliothèque compte déjà (pas à la première seconde).
  if (standalone() || prefs.visits < 2 || cat.copies.length < 10) return;
  const ios = /iPhone|iPad/.test(navigator.userAgent);
  if (ios && nudgedOnce('install')) {
    toast('Ajoutez Tranche à l’écran d’accueil (Partager → Sur l’écran d’accueil) : elle s’ouvre comme une appli et garde le catalogue hors ligne.', null, 12000, { low: true });
  } else if (installEvent && nudgedOnce('install')) {
    toast('Installer Tranche sur cet appareil : elle s’ouvre comme une appli et garde le catalogue hors ligne.', { label: 'Installer', run: () => installEvent?.prompt() }, 12000, { low: true });
  }
}

/** Série lue en entier : le bon moment pour proposer d'être prévenu du tome suivant. */
function nudgeNotifications(ed) {
  if (!pushSupported() || Notification.permission !== 'default' || (/iPhone|iPad/.test(navigator.userAgent) && !standalone())) return;
  const entry = cat.entriesOf(ed.id).find((e) => e && !e.out_of_numbering);
  if (!entry) return;
  const s = cat.series.get(entry.series_id);
  const owned = cat.grid(entry.series_id).filter((t) => t.regular && t.state === 'possede');
  const allRead = owned.length >= 2 && owned.every((t) => (cat.linksByEntry.get(t.entry.id) ?? []).some((id) => cat.readOf(id, me)));
  if (!allRead || !nudgedOnce('push')) return;
  toast(`Vous avez tout lu ${h(de(s?.name ?? 'la série'))}. Être prévenu quand le prochain tome sort ?`, { label: 'Oui', run: pushOn }, 12000, { low: true });
}

/**
 * « Je l'ai lu » d'un livre qui n'est pas à nous (emprunté, de la bibliothèque) : d'où il venait et quand. Ainsi, si
 * on l'achète un jour, c'est en connaissance de cause. target : { ed } (fiche connue) ou { isbn, title }.
 */
function openReadElsewhere(target, done = null) {
  const title = target.ed ? displayTitle(target.ed) : target.title || `Code ${target.isbn}`;
  const known = prefs.readSources ?? [];
  openSheet(`<h2>Je l’ai lu</h2><p class="sub">${h(title)} · pas dans la bibliothèque</p>
    <form id="re-form" class="form">
      <fieldset class="re-src"><legend>D’où venait-il ?</legend>
        <label class="re-opt"><input type="radio" name="src" value="Bibliothèque" checked> Bibliothèque</label>
        <label class="re-opt"><input type="radio" name="src" value="pret"> Prêté par <input name="who" maxlength="40" placeholder="prénom" autocomplete="off" list="re-known"></label>
        <label class="re-opt"><input type="radio" name="src" value=""> Je ne précise pas</label>
        <datalist id="re-known">${known.map((k) => `<option value="${h(k)}">`).join('')}</datalist>
      </fieldset>
      <label>Lu le <input type="date" name="d" value="${today()}" max="${today()}"></label>
      <label class="re-opt"><input type="checkbox" name="unknown"> Je ne sais plus quand</label>
      <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button class="btn primary">C’est noté</button></div>
    </form>`);
  $('#sheet').onclick = (e) => e.target.closest('[data-act=close]') && closeSheet();
  // Taper un prénom choisit « Prêté par ».
  $('#re-form [name=who]').addEventListener('input', () => { $('#re-form [name=src][value=pret]').checked = true; });
  $('#re-form').onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const choice = f.src.value;
    const who = f.who.value.trim();
    const source = choice === 'pret' ? (who ? `Prêté par ${who}` : 'Emprunté') : choice;
    if (choice === 'pret' && who) {
      prefs.readSources = [who, ...known.filter((k) => k !== who)].slice(0, 8);
      savePrefs();
    }
    const at = f.unknown.checked || !f.d.value ? 0 : new Date(`${f.d.value}T12:00:00`).getTime();
    closeSheet();
    if (target.ed) {
      await setRead(target.ed, true, me, true, at, source);
    } else {
      await sync.queue({ kind: 'set_read', isbn: target.isbn, read: true, read_at: at, source, ...(target.title ? { edition: { title: target.title } } : {}) });
      await sync.sync();
      await reload();
    }
    toast(`« ${h(title)} » : lu${source ? ` (${h(source.charAt(0).toLowerCase() + source.slice(1))})` : ''}`);
    done?.();
  };
}

/** « Déjà lu le 3 mars 2025 · Bibliothèque » : ce qu'on sait d'une lecture, pour ne pas racheter sans le savoir. */
function readNote(m) {
  if (!m) return '';
  return `Déjà lu ${m.read_at ? `le ${readDate(m)}` : '(date inconnue)'}${m.source ? ` · ${m.source}` : ''}`;
}

/** « À lire », « En cours » ou rien (state null), pour soi. */
async function setReading(ed, state) {
  const now = Date.now();
  const cur = cat.readings.get(ed.id)?.get(me);
  await store.putPending('reading', state
    ? { id: cur?.id ?? `local-${me}-${ed.id}`, user: me, edition_id: ed.id, state, created_at: cur?.created_at ?? now, updated_at: now }
    : { ...cur, deleted_at: now, updated_at: now });
  await sync.queue({ kind: 'set_reading', edition_id: ed.id, state });
  await reload();
  toast(state ? `« ${h(displayTitle(ed))} » : ${state === 'en_cours' ? 'en cours' : 'à lire'}` : `« ${h(displayTitle(ed))} » : retiré de vos lectures`);
}

/** Date de lecture : choisie (un livre lu l'été dernier, saisi aujourd'hui). */
function openReadDateSheet(ed) {
  const m = cat.readMark(ed.id, me);
  if (!m) return;
  const base = m.read_at || Date.now();
  const iso = new Date(base - new Date(base).getTimezoneOffset() * 60e3).toISOString().slice(0, 10);
  openSheet(`<h2>Lu quand ?</h2><p class="sub">${h(displayTitle(ed))}</p><form id="rd-form" class="form"><label>Date de lecture<input type="date" name="d" value="${iso}" max="${today()}" required></label>
    <div class="actions"><button type="button" class="btn" data-act="close">Annuler</button><button type="button" class="btn" data-act="unknown">Je ne sais plus</button><button class="btn primary">Enregistrer</button></div></form>`);
  $('#sheet').onclick = async (e) => {
    if (e.target.closest('[data-act=close]')) return closeSheet();
    if (e.target.closest('[data-act=unknown]')) {
      closeSheet();
      await setRead(ed, true, me, true, 0);
      toast(`« ${h(displayTitle(ed))} » : lu, date inconnue`);
    }
  };
  $('#rd-form').onsubmit = async (e) => {
    e.preventDefault();
    const at = new Date(`${e.target.d.value}T12:00:00`).getTime();
    closeSheet();
    await setRead(ed, true, me, true, at);
    toast(`« ${h(displayTitle(ed))} » : lu le ${h(frDate(e.target.d.value))}`);
  };
}

/** « Lu jusqu'ici » : tous les tomes précédents de la série, dans l'édition qu'a le foyer, marqués lus pour soi. */
async function readUpTo(ed, entry) {
  const n = Number(entry.number);
  const todo = [];
  for (const t of cat.grid(entry.series_id)) {
    if (!t.regular || !(Number(t.entry.number) <= n)) continue;
    const eds = (cat.linksByEntry.get(t.entry.id) ?? []).map((id) => cat.editions.get(id)).filter(Boolean);
    if (eds.some((x) => cat.readOf(x.id, me))) continue;
    const pick = t.entry.id === entry.id ? ed : eds.find((x) => cat.copiesOf(x.id).length);
    if (pick && !todo.includes(pick)) todo.push(pick);
  }
  if (!todo.length) return toast('Déjà tout lu jusqu’ici');
  // Les tomes d'avant ont été lus à une date qu'on ne connaît pas (pas aujourd'hui) ; celui-ci, aujourd'hui.
  for (const x of todo) await setRead(x, true, me, true, x.id === ed.id ? null : 0);
  toast(`${todo.length} tome${todo.length > 1 ? 's' : ''} marqué${todo.length > 1 ? 's' : ''} lu${todo.length > 1 ? 's' : ''}`, {
    label: 'Annuler',
    run: async () => {
      for (const x of todo) await setRead(x, false, me, true);
      toast('Annulé');
    },
  }, 8000);
}

/** « Lu par… » : chaque membre du foyer, coché s'il l'a lu (lui-même ou dans une intégrale). */
function openReadBySheet(ed) {
  const render = () => {
    const people = users.map((u) => u.name).filter((u) => u !== 'commun');
    $('#read-by').innerHTML = people.map((u) => {
      const m = cat.readOf(ed.id, u);
      const own = cat.readMark(ed.id, u);
      return `<li><button class="btn${m ? ' is-read' : ''}" data-who="${h(u)}" aria-pressed="${!!m}" ${m && !own ? 'disabled title="Lu dans une autre édition"' : ''}>${ownerBadge(u)} ${h(ownerName(u))}<span class="sub">${m ? ` · lu${m.read_at ? ` le ${readDate(m)}` : ''}` : ''}</span></button></li>`;
    }).join('');
  };
  openSheet(`<h2>Lu par…</h2><p class="sub">${h(displayTitle(ed))}</p><ul class="read-by" id="read-by"></ul>
    <div class="actions"><button class="btn" data-act="close">Fermer</button></div>`);
  render();
  $('#sheet').onclick = async (e) => {
    if (e.target.closest('[data-act=close]')) return closeSheet();
    const b = e.target.closest('[data-who]');
    if (!b || b.disabled) return;
    await setRead(ed, !cat.readMark(ed.id, b.dataset.who), b.dataset.who, true);
    render();
  };
}

/** Livres possédés rangés dans une série sans numéro (intégrales, hors-séries, import incomplet). */
function unplacedBooks() {
  const out = [];
  const seen = new Set();
  for (const c of cat.copies) {
    if (seen.has(c.edition_id)) continue;
    seen.add(c.edition_id);
    const ed = cat.editions.get(c.edition_id);
    const entries = cat.entriesOf(ed.id);
    if (!entries.length || !entries.every((e) => e.out_of_numbering) || cat.kindOf(entries[0], ed) === 'hs') continue;
    // One-shot (série sans aucun tome numéroté) : pas de numéro à trouver, ni de tomes qui apparaîtraient à acheter.
    // Sauf une intégrale, dont on ne sait pas encore quels tomes elle contient.
    const numbered = (cat.entriesBySeries.get(entries[0].series_id) ?? []).some((e) => !e.out_of_numbering);
    if (!numbered && cat.kindOf(entries[0], ed) !== 'integrale') continue;
    out.push({ ed, entry: entries[0] });
  }
  return out.sort((x, y) => normalize(x.ed.title).localeCompare(normalize(y.ed.title)));
}

/** Enregistre un fichier : partage natif sur iPhone quand il sait partager un fichier, sinon téléchargement. */
async function saveFile(name, type, content) {
  const blob = new Blob([content], { type });
  const file = typeof File === 'function' ? new File([blob], name, { type }) : null;
  if (file && narrow() && navigator.canShare?.({ files: [file] })) {
    try {
      return await navigator.share({ files: [file], title: name });
    } catch {
      /* annulé : on retombe sur le téléchargement */
    }
  }
  const a = Object.assign(document.createElement('a'), { href: URL.createObjectURL(blob), download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

function exportRows(items) {
  return items.flatMap(({ ed, copies, entry }) => {
    const s = entry ? cat.series.get(entry.series_id) : null;
    return copies.map((c) => ({
      serie: s?.name ?? '', tome: s ? numbersIn(ed.id, s.id) || entry?.number || '' : '', titre: ed.title, auteurs: authorsLine(ed.id),
      editeur: cat.publisherOf(ed) ?? ed.publisher ?? '', annee: ed.published ?? '', isbn: ed.isbn13 ?? '', type: TYPES[ed.book_type] ?? ed.book_type ?? '',
      proprietaire: ownerName(c.owner), statut: STATUS[c.status] ?? c.status, edition_confirmee: c.edition_verified ? 'oui' : 'non',
      prix_editeur: newPrice(ed.id), prix_paye: c.purchase_price_cents, valeur_estimee: c.estimated_value_cents, notes: c.notes ?? '',
      id_exemplaire: c.id, id_edition: ed.id, id_serie: s?.id ?? '',
    }));
  });
}

/** Date locale du jour (« 2026-12-11 ») : toISOString() est en UTC et donnerait la veille après minuit. */
function today() {
  const d = new Date();
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

function exportCsv(items) {
  const rows = exportRows(items);
  const cols = Object.keys(rows[0] ?? { serie: '' });
  const cell = (v) => {
    if (v == null) return '';
    let t = typeof v === 'number' ? (v / 100).toFixed(2).replace('.', ',') : String(v);
    if (typeof v !== 'number' && /^[=+\-@\t\r]/.test(t)) t = `'${t}`; // jamais une formule dans le tableur
    return /[;"\n]/.test(t) ? `"${t.replace(/"/g, '""')}"` : t;
  };
  const csv = `﻿${cols.join(';')}\r\n${rows.map((r) => cols.map((k) => cell(r[k])).join(';')).join('\r\n')}\r\n`;
  saveFile(`tranche-${today()}.csv`, 'text/csv;charset=utf-8', csv);
}

/** Sauvegarde complète de la copie locale (toutes les tables, prix en centimes), relisible telle quelle. */
async function exportJson() {
  const all = await store.loadAll();
  saveFile(`tranche-${today()}.json`, 'application/json', JSON.stringify({ format: 'tranche', version: 1, exported_at: new Date().toISOString(), money: 'centimes', ...all }, null, 1));
}

/**
 * Miniatures des livres possédés gardées dans le cache, par lots de 4 (rien en mode économie de données).
 * `silent` : préchargement au démarrage, sans affichage, pour que la bibliothèque s'affiche d'un coup ensuite.
 */
async function keepCoversOffline(silent = false) {
  const out = silent === true ? { textContent: '' } : $('#keep-covers-state');
  if (navigator.connection?.saveData) return (out.textContent = 'Économie de données activée : rien téléchargé.');
  if (!('caches' in window)) return;
  // Livres possédés, et tomes manquants des séries suivies (À acheter s'affiche aussi en boutique sans réseau).
  const eds = [...cat.copies.map((c) => cat.editions.get(c.edition_id)), ...buyGroups().groups.flatMap((g) => [...g.holes, ...g.after].map((t) => t.edition))];
  const urls = [...new Set(eds.map((ed) => cat.coverOf(ed)?.cover_path).filter(Boolean))].map((p) => `/vignettes/${encodeURIComponent(p)}`);
  const cache = await caches.open('covers');
  let done = 0;
  for (let i = 0; i < urls.length; i += 4) {
    await Promise.all(urls.slice(i, i + 4).map(async (u) => {
      if (!(await cache.match(u))) await cache.add(u).catch(() => {});
      done++;
    }));
    out.textContent = `${done}/${urls.length}`;
  }
  coversKept = urls.length;
  out.textContent = `${urls.length} couvertures gardées sur cet appareil`;
}
let coversKept = null;

/** « Confirmer par série » : la file de confirmation, série par série, la dernière reprise en tête. */
function openConfirmSheet() {
  const mineOnly = unverifiedCopies().filter((c) => !me || c.owner === me);
  const bySeries = new Map();
  for (const c of mineOnly) {
    const en = cat.entriesOf(c.edition_id)[0];
    const k = en?.series_id ?? '';
    (bySeries.get(k) ?? bySeries.set(k, []).get(k)).push(c);
  }
  const rows = [...bySeries].map(([sid, list]) => ({ sid, list, name: cat.series.get(sid)?.name ?? 'Livres seuls' }))
    .sort((a, b) => (b.sid === prefs.assocLast) - (a.sid === prefs.assocLast) || normalize(a.name).localeCompare(normalize(b.name)));
  openSheet(`<h2>Confirmer par série</h2>
    <p class="sub">Prenez une étagère et scannez ses livres${finePointer() ? ', à la douchette ou en tapant l’ISBN' : ''}. Ce qui est déjà confirmé ne revient pas.</p>
    <ul class="list">${rows.map((r) => `<li data-conf="${h(r.sid)}">${cover(cat.editions.get(r.list[0].edition_id), 'small')}<div><b>${h(r.name)}</b><div class="sub">${r.list.length} à confirmer${r.sid === prefs.assocLast ? ' · reprise' : ''}</div></div><span class="vc-go" aria-hidden="true">›</span></li>`).join('')}</ul>`);
  $('#sheet').onclick = (e) => {
    const li = e.target.closest('[data-conf]');
    if (!li) return;
    const r = rows.find((x) => x.sid === li.dataset.conf);
    prefs.assocLast = r.sid;
    savePrefs();
    startAssoc(r.list.map((c) => c.id), r.sid ? `serie:${r.sid}` : 'seuls');
  };
}

// --- Chercher un livre (scanner sans code-barre lisible, ou sur ordinateur) ---

function openManual() {
  scanner?.pause();
  const onDesk = wide() && finePointer();
  openSheet(`
    <h2>Chercher un livre</h2>
    <form id="manual-form" class="form"><label>Titre, série + n°, auteur ou ISBN<input name="q" type="search" autocomplete="off" enterkeyhint="search"></label></form>
    ${sync.state.online ? `<p class="photo-line"><label class="btn small">${SCAN_ICON} Lire une photo (couverture ou tranche)<input type="file" accept="image/*" capture="environment" hidden id="ocr-file"></label> <span class="sub" id="ocr-state"></span></p>` : ''}
    <div id="manual-results"></div>
    <div id="online-results"></div>
    <div class="actions">${onDesk ? `<button class="btn" data-act="camera">${SCAN_ICON} Utiliser la caméra</button>` : ''}<button class="btn" data-act="close">Fermer</button></div>`);
  const input = $('#manual-form input');
  const results = $('#manual-results');
  input.oninput = () => {
    const q = input.value.trim();
    if (q.length < 2) return (results.innerHTML = '');
    const wait = catalogWait();
    if (wait) {
      $('#online-results').innerHTML = '';
      return (results.innerHTML = `<p class="sub" role="status" data-wait>${wait}</p>`);
    }
    const a = cat.answer(q);
    const isbn = a.kind === 'isbn' ? a.verdict.isbn : null;
    // Treize chiffres (ou dix) qui ne forment pas un code valide : un chiffre est faux, pas une recherche en ligne.
    if (!isbn && /^\d{13}$|^\d{9}[\dxX]$/.test(q.replace(/[\s-]/g, ''))) {
      results.innerHTML = '<p class="warn">Ce code n’est pas un ISBN valide : un chiffre est sans doute faux, vérifiez-le au dos du livre.</p>';
      return;
    }
    if (!isbn && q.length >= 3 && sync.state.online) autoOnline($('#online-results'), q);
    else $('#online-results').innerHTML = '';
    const row = (d) => `<li data-edition="${h(d.edition.id)}">${cover(d.edition, 'small')}<div><b>${h(d.edition.title)}</b><div class="sub">${h(seriesLabel(d.entry, d.edition))}</div></div>${stateTag(d)}</li>`;
    const v = a.verdict;
    const same = (d) => v && ((v.entry && d.entry?.id === v.entry.id) || d.edition.id === v.edition?.id);
    const list = [...a.mine, ...a.missing].filter((d) => !same(d)).slice(0, 15);
    results.innerHTML = `${verdictCard(a.verdict, a)}
      ${list.length ? `<ul class="list">${list.map(row).join('')}</ul>` : a.verdict ? '' : '<p class="empty">Aucun livre de ce nom chez nous.</p>'}
      ${a.near.length ? `<h3 class="cap">Résultats proches</h3><ul class="list near">${a.near.slice(0, 6).map(row).join('')}</ul>` : ''}

      ${isbn && a.verdict.kind === 'unknown' && canEdit() ? `<h3 class="cap">${a.verdict.noIsbn ? 'Code-barre sans ISBN' : 'Ajouter un livre par son ISBN'}</h3><ul class="list"><li data-isbn="${isbn}"><b>${a.verdict.noIsbn ? `Ajouter le livre au code-barre ${isbn}` : `Ajouter ce livre (ISBN ${isbn})`}</b></li></ul>` : ''}
      ${isbn && a.verdict.kind !== 'unknown' && mode === 'ajouter' && canEdit() ? `<ul class="list"><li data-add-known="${isbn}"><b>Ajouter mon exemplaire</b><div class="sub">Pour l’enregistrer à votre nom, même si le foyer l’a déjà</div></li></ul>` : ''}`;
  };
  $('#manual-form').onsubmit = (e) => {
    e.preventDefault();
    input.blur();
  };
  // Photo : le texte lu devient la recherche (modifiable), puis on cherche aussi en ligne.
  $('#ocr-file')?.addEventListener('change', async (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const st = $('#ocr-state');
    st.textContent = 'Lecture de la photo…';
    try {
      const bmp = await createImageBitmap(file);
      const k = Math.min(1, 1600 / Math.max(bmp.width, bmp.height));
      const cv = Object.assign(document.createElement('canvas'), { width: Math.round(bmp.width * k), height: Math.round(bmp.height * k) });
      cv.getContext('2d').drawImage(bmp, 0, 0, cv.width, cv.height);
      const blob = await new Promise((ok) => cv.toBlob(ok, 'image/jpeg', 0.9));
      const { text } = await (await sync.api('/api/ocr', { method: 'POST', body: blob, headers: { 'Content-Type': 'image/jpeg' }, timeout: 60000 })).json();
      const q = text.split('\n').join(' ').split(/\s+/).filter(Boolean).slice(0, 10).join(' ');
      if (!q) {
        st.textContent = 'Rien de lisible : rapprochez-vous du titre, avec de la lumière.';
        return;
      }
      st.textContent = 'Texte lu : corrigez-le au besoin.';
      input.value = q;
      input.oninput();
      searchOnline(q);
    } catch (err) {
      st.textContent = `Lecture impossible : ${err.message}`;
    } finally {
      e.target.value = '';
    }
  });
  const searchOnline = (q) => searchOnlineInto($('#online-results'), q);
  $('#sheet').onclick = (e) => {
    const on = e.target.closest('[data-online]')?.dataset.online;
    if (on) return searchOnline(on);
    const ow = e.target.closest('[data-owish]')?.dataset.owish;
    if (ow) return wishByIsbn(ow).then(() => searchOnlineInto($('#online-results'), $('#manual-form input').value.trim(), { cachedOnly: true }));
    const owf = e.target.closest('[data-owish-for]')?.dataset.owishFor;
    if (owf) {
      const q = $('#manual-form input').value.trim();
      // « Pour qui ? » remplace la feuille ; on la rouvre ensuite, sur la même recherche.
      return pickPerson('Envie de qui ?').then(async (who) => {
        if (who) await wishByIsbn(owf, who);
        openManual();
        $('#manual-form input').value = q;
        $('#manual-form input').oninput();
        searchOnlineInto($('#online-results'), q, { cachedOnly: true });
      });
    }
    const oa = e.target.closest('[data-oadd]')?.dataset.oadd;
    if (oa) return openAddForm(cat.verdict(oa), { title: onlineTitle(oa) });
    // Revenir à la même recherche après une fiche ou un « Je l'ai lu ».
    const q0 = $('#manual-form input').value.trim();
    const backToResults = () => {
      openManual();
      $('#manual-form input').value = q0;
      $('#manual-form input').oninput();
      searchOnlineInto($('#online-results'), q0, { cachedOnly: true });
    };
    const ord = e.target.closest('[data-oread]')?.dataset.oread;
    if (ord) return openReadElsewhere(cat.byIsbn.get(ord) ? { ed: cat.byIsbn.get(ord) } : { isbn: ord, title: onlineTitle(ord) }, backToResults);
    const oinfo = !e.target.closest('button') && e.target.closest('[data-oinfo]')?.dataset.oinfo;
    if (oinfo) return openOnlineInfo(oinfo, backToResults);
    const ak = e.target.closest('[data-add-known]')?.dataset.addKnown;
    if (ak) return openAddForm(cat.verdict(ak));
    const li = e.target.closest('[data-isbn],[data-edition]');
    if (li?.dataset.isbn) {
      closeSheet();
      if (tab !== 'scan') goto('#/scan');
      onCode(li.dataset.isbn);
    } else if (li?.dataset.edition) {
      openBook(li.dataset.edition);
    }
    if (e.target.closest('[data-act=camera]')) goto('#/scan');
    if (e.target.closest('[data-act=close]')) {
      closeSheet();
      scanner?.pause(false);
    }
  };
}

// --- Démarrage ---

/** Voyant de synchro de la navigation : rien quand tout va bien. */
function renderSyncPill(st) {
  const pill = $('#nav-sync');
  const ago = st.lastSync ? Math.round((Date.now() - st.lastSync) / 60000) : null;
  let text = '';
  let cls = '';
  if (st.needLogin) [text, cls] = ['Reconnexion nécessaire', 'err'];
  else if (st.error) [text, cls] = ['Erreur de synchro', 'err'];
  else if (!st.online && (st.lastSync || st.pending)) [text, cls] = [`Hors ligne${st.pending ? ` · ${st.pending} en attente` : ''}`, 'off'];
  else if (st.pending) [text, cls] = [`${st.pending} en attente`, 'off'];
  pill.hidden = !text;
  pill.className = `sync-pill ${cls}`;
  pill.textContent = text;
  const last = ago != null ? `Dernière synchro ${ago < 1 ? 'à l’instant' : `il y a ${ago} min`}` : 'Pas encore synchronisé';
  const title = st.error ? `${st.error}. ${last}` : last;
  pill.title = title;
  pill.setAttribute('aria-label', `${text}. ${title}`);
  // Annoncé par une zone vivante à part : le bouton garde son rôle de bouton (« Se reconnecter »).
  const live = $('#sync-live');
  if (live && live.textContent !== text) live.textContent = text;
}

/**
 * Service worker, enregistré après la première synchro : sur un appareil neuf, son installation télécharge toute
 * l'application et le lecteur de codes-barres (zxing, 415 Ko compressés), qui partageaient la bande passante avec le
 * catalogue et retardaient son affichage d'autant (Core Web Vitals, LCP). Déjà installé, il sert l'application
 * dès l'ouverture, avant cet appel, qui ne fait que chercher une nouvelle version.
 */
function registerWorker() {
  if (!('serviceWorker' in navigator)) return;
  navigator.serviceWorker.register('/sw.js').then((r) => {
    if (r.waiting && navigator.serviceWorker.controller) r.waiting.postMessage({ type: 'hello' });
    // Nouvelle version installée pendant que la page est ouverte : le bandeau la propose tout de suite (le message
    // du service worker reste un second chemin).
    const watch = (w) => w?.addEventListener('statechange', () => {
      if (w.state === 'installed' && navigator.serviceWorker.controller) showUpdateBar();
    });
    watch(r.installing);
    r.addEventListener('updatefound', () => watch(r.installing));
    return r.update();
  }).catch(() => {});
}

async function boot() {
  if ('serviceWorker' in navigator) {
    // Nouvelle version : le service worker attend ; on propose de recharger plutôt que de couper l'utilisateur.
    navigator.serviceWorker.addEventListener('message', (e) => {
      if (e.data?.type === 'update') showUpdateBar();
    });
    let reloading = false;
    // Premier passage sur cet appareil : le service worker qui s'installe prend la main (clients.claim) sans rien
    // changer à la page, déjà à jour ; la recharger coupait la synchro en cours et refaisait tout l'affichage.
    let hadController = !!navigator.serviceWorker.controller;
    navigator.serviceWorker.addEventListener('controllerchange', () => {
      // Plus aucun service worker (déconnexion : Clear-Site-Data l'a retiré) : pas de rechargement, qui annulerait
      // la page de déconnexion en cours d'ouverture. Seule une nouvelle version qui prend la main recharge.
      if (reloading || !navigator.serviceWorker.controller) return;
      if (!hadController) {
        hadController = true;
        return;
      }
      reloading = true;
      location.reload();
    });
  }
  if (!location.hash) history.replaceState(null, '', '#/');
  route = parseRoute();
  mountSearch();
  trapSheet();
  matchMedia('(min-width: 1024px)').addEventListener('change', mountSearch);
  await sync.init();
  me = sync.state.user;
  let loginToastShown = false;
  sync.onChange((st) => {
    $('#sync-dot').className = `sync-dot ${st.online ? 'on' : 'off'}${st.pending ? ' pending' : ''}${st.needLogin ? ' login' : ''}`;
    renderSyncPill(st);
    if (st.user && st.user !== me) me = st.user;
    // Une fois par ouverture : le verdict marche toujours, mais la synchro attend une reconnexion.
    if (st.needLogin && !loginToastShown && cat.copies.length) {
      loginToastShown = true;
      toast('Session expirée : synchronisation en attente', { label: 'Se reconnecter', run: sync.login }, 8000);
    }
    if (st.refused) {
      toast(h(st.refused), null, 8000);
      st.refused = null;
    }
    if (st.refusedOps?.length) {
      basketRefused(st.refusedOps);
      st.refusedOps = null;
    }
    if (st.changed || (!users.length && st.lastSync)) reload();
    else if (!cat.copies.length) render(); // premier lancement : passer des silhouettes au message (échec, connexion)
    else if (tab === 'collection') renderCollection();
  });

  document.addEventListener('pointerdown', unlockAudio, { once: true });
  for (const b of $$('.tabbar button')) b.onclick = () => onTab(b.dataset.tab);
  window.addEventListener('hashchange', () => onRoute());
  for (const b of $$('.segmented button')) b.onclick = () => setMode(b.dataset.mode);
  $('#inventory-bar').addEventListener('click', (e) => e.stopPropagation());
  $('#manual').onclick = () => {
    // Confirmation en cours : l'ISBN tapé va au livre affiché, pas à la recherche.
    if (assoc) {
      const open = $('#assoc-bar [data-a="type"]');
      if (open && !open.hidden) open.click();
      else $('.assoc-type input')?.focus();
      return;
    }
    openManual();
  };
  $('#torch').onclick = async () => $('#torch').classList.toggle('on', await scanner.toggleTorch());
  // Recherche unique.
  const q = $('#q');
  q.oninput = onSearchInput;
  // Ordinateur : la ligne « Douchette acceptée » sous le champ ne disparaît qu'après le relâchement du clic,
  // sinon la navigation remonte sous le pointeur entre mousedown et mouseup et le clic est perdu.
  let pointerDown = false;
  document.addEventListener('pointerdown', () => { pointerDown = true; }, true);
  document.addEventListener('pointerup', () => { pointerDown = false; }, true);
  const hideCamLine = () => { if (!$('#search-box').contains(document.activeElement)) $('#search-box').classList.remove('q-on'); };
  // Tab depuis le champ : le bouton caméra reçoit le focus au lieu de disparaître sous lui.
  $('#search-box').addEventListener('focusout', () => setTimeout(hideCamLine, 0));
  q.onfocus = () => { $('#search-box').classList.add('q-on'); setTimeout(syncClear, 0); };
  q.addEventListener('blur', (e) => {
    if ($('#search-box').contains(e.relatedTarget)) return;
    if (!pointerDown) return hideCamLine();
    document.addEventListener('pointerup', () => setTimeout(hideCamLine, 0), { once: true });
  });
  q.onblur = () => setTimeout(() => {
    syncClear();
    if (!q.value && document.activeElement !== q) $('#apptop').classList.remove('finding');
  }, 150);
  // Clavier : Entrée ouvre la réponse (carte verdict) ou va au premier résultat ; ↓ descend dans les résultats ;
  // Échap efface d'abord, puis quitte le champ.
  q.onkeydown = (e) => {
    if (e.key === 'Enter' || e.key === 'ArrowDown' || e.key === 'Escape') flushSearch();
    const results = () => $$('#view-library:not([hidden]) #lib-results .vcard[data-edition], #view-library:not([hidden]) #lib-results [data-edition], #view-library:not([hidden]) #lib-results [data-series], #view-series:not([hidden]) .vcard[data-edition], #view-series:not([hidden]) .card');
    if (e.key === 'Enter') {
      e.preventDefault();
      const first = results()[0];
      if (first?.classList.contains('vcard')) return first.click();
      if (first) return first.focus();
      return q.blur();
    }
    if (e.key === 'ArrowDown' && results()[0]) {
      e.preventDefault();
      results()[0].focus();
    }
    if (e.key === 'Escape' && q.value) {
      e.preventDefault();
      e.stopPropagation();
      clearSearch(true);
    }
  };
  // ↑/↓ d'un résultat à l'autre.
  $('main').addEventListener('keydown', (e) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const list = $$('#lib-results .vcard[data-edition], #lib-results [data-edition], #lib-results [data-series]').filter((x) => x.offsetParent !== null);
    const i = list.indexOf(document.activeElement);
    if (i < 0) return;
    e.preventDefault();
    if (e.key === 'ArrowUp' && i === 0) return q.focus();
    list[Math.max(0, Math.min(list.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))].focus();
  });
  $('#top-crumbs').onclick = (e) => {
    const t = e.target.closest('[data-top]')?.dataset.top;
    if (t === 'back') return goBack();
    if (t === 'root') return goto(section === 'series' ? listHash('serieslist') : section === 'library' || !section ? listHash('home') : ROOTS[section]);
    const se = e.target.closest('[data-series]');
    if (se) return openSeries(se.dataset.series);
    const un = e.target.closest('[data-universe]');
    if (un) return openUniverse(un.dataset.universe);
  };
  // « ⋯ Gérer » dans la barre du haut (tous formats) ouvre le menu Gérer de la page (le menu de la page est masqué).
  $('#top-more').onclick = () => {
    const sum = $('.view:not([hidden]) details.manage > summary');
    if (!sum) return;
    openManageSheet(sum);
    sheetReturn = $('#top-more');
  };
  $('#top-find').onclick = () => {
    $('#apptop').classList.add('finding');
    q.focus();
  };
  // Session expirée : la pastille mène à la reconnexion ; sinon elle explique son état.
  $('#nav-sync').onclick = () => (sync.state.needLogin ? sync.login() : toast(h($('#nav-sync').title)));
  $('#cam-line')?.addEventListener('click', () => goto('#/scan?cam=1'));
  $('.search-clear').onclick = () => clearSearch(true);
  $('.search-cancel').onclick = () => {
    clearSearch(false);
    q.blur();
    $('#apptop').classList.remove('finding');
  };
  $('#back').onclick = goBack;
  $('#results-chip').onclick = (e) => {
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (a === 'results') goto(listHash('home'));
    if (a === 'clear') {
      ui.search = '';
      q.value = '';
      renderTop();
    }
  };
  const dismiss = () => {
    closeSheet();
    if (tab === 'scan') scanner?.pause(false);
  };
  $('#sheet-backdrop').onclick = dismiss;
  // Un message survolé ou atteint au clavier ne disparaît pas pendant qu'on le lit (WCAG 2.2.1).
  const toastEl = $('#toast');
  toastEl.addEventListener('pointerenter', () => { toasts.hover = true; pauseToast(); });
  toastEl.addEventListener('pointerleave', () => { toasts.hover = false; resumeToast(); });
  toastEl.addEventListener('focusin', pauseToast);
  toastEl.addEventListener('focusout', () => setTimeout(resumeToast, 0));
  $('#sheet').addEventListener('click', (e) => e.target.closest('.sheet-close') && dismiss());
  // Couverture chargée : ses vraies proportions remplacent la place réservée, et servent aux rendus suivants.
  document.addEventListener('load', (e) => {
    const img = e.target;
    if (!(img instanceof HTMLImageElement) || !img.classList.contains('sized') || !img.naturalHeight) return;
    const name = decodeURIComponent(img.src.split('/').pop());
    coverRatios.set(name, (img.naturalWidth / img.naturalHeight).toFixed(3));
    img.classList.remove('sized');
  }, true);
  // Une image de couverture qui ne charge pas : d'abord la miniature (gardée hors ligne), puis la vignette dessinée.
  document.addEventListener('error', (e) => {
    const img = e.target;
    if (!(img instanceof HTMLImageElement) || !img.classList.contains('cover') || img.dataset.broken) return;
    if (img.src.includes('/covers/') && !img.dataset.tried) {
      img.dataset.tried = '1';
      img.src = img.src.replace('/covers/', '/vignettes/');
      return;
    }
    img.dataset.broken = '1';
    const ed = cat.editions.get(img.dataset.ed);
    img.outerHTML = edPlaceholder(ed, img.dataset.cls ?? '', img.dataset.label || null);
  }, true);
  // Flèches des étagères : à jour au défilement (l'événement ne remonte pas : on écoute en capture).
  document.addEventListener('scroll', (e) => {
    if (e.target.classList?.contains('strip')) updateStripNav(e.target);
  }, true);
  let resized;
  window.addEventListener('resize', () => {
    updateStripNav();
    clearTimeout(resized);
    resized = setTimeout(skipFarCards, 200); // iPad tourné : les hauteurs changent, on les remesure.
  });
  window.addEventListener('online', () => sync.sync());
  // En magasin à deux : le panier commun se met à jour tout seul tant que « À acheter » est à l'écran.
  setInterval(() => {
    if (tab === 'buy' && !document.hidden && sync.state.online && !sync.state.needLogin) sync.sync();
  }, 20000);
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) {
      lastHidden = Date.now();
      scanner?.stop();
    } else {
      if (tab === 'scan') {
        if (Date.now() - lastHidden > 10 * 60e3 && !assoc) setMode('verifier');
        startScanner();
      }
      sync.sync();
    }
  });

  // Clavier : Échap ferme ou revient, « / » va à la recherche, ←/→ passent d'un tome à l'autre.
  document.addEventListener('keydown', (e) => {
    const typing = /^(INPUT|SELECT|TEXTAREA)$/.test(document.activeElement?.tagName);
    if (e.key === 'Escape') {
      if (!$('#sheet').hidden) return dismiss();
      if (!$('#verdict').hidden) return closeVerdict();
      const menu = $('details.manage[open]');
      if (menu) {
        menu.open = false;
        return $('summary', menu).focus();
      }
      if (typing) {
        document.activeElement.blur();
        if (narrow() && isDetail()) $('#apptop').classList.remove('finding');
        return;
      }
      if (isDetail()) return goBack();
      return;
    }
    if (typing || e.metaKey || e.ctrlKey || e.altKey || !$('#sheet').hidden) return;
    if (e.key === '/') {
      e.preventDefault();
      if (tab === 'scan') goto(listHash('home'));
      q.focus();
    }
    if (route.kind === 'book' && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) {
      const id = $('#lib-page').dataset[e.key === 'ArrowLeft' ? 'prev' : 'next'];
      if (id) goto(`#livre/${encodeURIComponent(id)}`, { replace: true });
    }
  });
  // Clic hors du menu « Gérer » : il se ferme.
  document.addEventListener('click', (e) => {
    for (const d of $$('details.manage[open]')) if (!d.contains(e.target)) d.open = false;
  });

  // Captures d'écran en local seulement : afficher un verdict sans caméra (aucune opération envoyée).
  if (location.hostname === '127.0.0.1') window.__tranche = { showVerdict: (isbn) => showVerdict(cat.verdict(isbn)), onCode: (c) => onCode(c), toast };
  setMode('verifier');
  visited.push(location.hash);
  onRoute({ replaced: true });
  await reload();
  if (store.volatile) toast('Stockage indisponible ici : le catalogue n’est pas gardé hors ligne. Ouvrez Tranche dans Safari pour l’installer.', null, 8000);
  await sync.sync();
  renderSyncPill(sync.state);
  registerWorker();
  if (tab === 'scan' && !cat.copies.length) startScanner();
  // Une fois l'écran affiché, les miniatures manquantes arrivent en fond (quelques Ko chacune).
  setTimeout(() => keepCoversOffline(true).catch(() => {}), 3000);
}

boot().catch((e) => {
  // Jamais d'écran figé sans explication.
  const v = $('#view-library');
  if (v) v.insertAdjacentHTML('beforeend', `<p class="empty">Erreur au démarrage : ${h(e?.message ?? e)}</p>`);
});
