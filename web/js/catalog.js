// Catalogue en mémoire, construit à partir de la copie locale : verdict, manquants, recherche.
// Tout ici fonctionne sans réseau.

/**
 * Lettres sans décomposition Unicode (NFD ne leur retire rien) : translittérées comme on les tape sur un clavier
 * français, sinon le filtre final les supprimait (« Nesbø » devenait « nesb », « Indriðason » « indri ason »).
 */
const LETTERS = { œ: 'oe', æ: 'ae', ø: 'o', ð: 'd', þ: 'th', ß: 'ss', ł: 'l', đ: 'd', ı: 'i', ħ: 'h', ŋ: 'n' };

export function normalize(s) {
  // Minuscules d'abord : « Œuvre », « Øystein » et « ẞ » passent par les mêmes lettres que leurs minuscules.
  return String(s ?? '')
    .toLowerCase()
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .replace(/[œæøðþßłđıħŋ]/g, (c) => LETTERS[c])
    .replace(/[^a-z0-9]+/g, ' ')
    .trim();
}

/** EAN-13 / ISBN-10 → ISBN-13, ou null. Même règle que le serveur. */
export function isbn13(code) {
  const c = String(code).replace(/[^0-9Xx]/g, '').toUpperCase();
  const check13 = (s) => (10 - ([...s].reduce((a, d, i) => a + Number(d) * (i % 2 ? 3 : 1), 0) % 10)) % 10;
  if (c.length === 13 && /^97[89]\d{10}$/.test(c) && check13(c.slice(0, 12)) === Number(c[12])) return c;
  if (c.length === 10 && /^\d{9}[\dX]$/.test(c)) {
    const sum = [...c].reduce((a, d, i) => a + (10 - i) * (d === 'X' ? 10 : Number(d)), 0);
    if (sum % 11 !== 0) return null;
    const body = '978' + c.slice(0, 9);
    return body + check13(body);
  }
  return null;
}

/** Code-barre d'un livre : son ISBN-13, ou à défaut un EAN-13 valide (livre offert, édition de club, vieux livre). */
export function bookCode(code) {
  const isbn = isbn13(code);
  if (isbn) return isbn;
  const c = String(code).replace(/[\s-]/g, '');
  if (!/^\d{13}$/.test(c)) return null;
  const sum = [...c.slice(0, 12)].reduce((a, d, i) => a + Number(d) * (i % 2 ? 3 : 1), 0);
  return (10 - (sum % 10)) % 10 === Number(c[12]) ? c : null;
}

// Éditeurs : une seule graphie par maison (la BnF et l'import en ont plusieurs), et jamais une ville.
const CITIES = new Set(['paris', 'bruxelles', 'marcinelle', 'grenoble', 'lyon', 'geneve', 'montreal', 'toulouse', 'tournai', 'issy les moulineaux']);
const PUBLISHER_ALIAS = {
  'hachette livre': 'Hachette', 'hachette albert rene': 'Albert René', 'albert rene': 'Albert René',
  'blake et mortimer': 'Éditions Blake et Mortimer', 'blake mortimer': 'Éditions Blake et Mortimer',
  'dargaud benelux': 'Dargaud Benelux', urban: 'Urban Comics', 'urban comics': 'Urban Comics',
  'panini comics': 'Panini', 'panini france': 'Panini', lombard: 'Le Lombard', 'le lombard': 'Le Lombard',
  // La Librairie générale française publie Le Livre de poche : un seul éditeur pour le lecteur.
  'librairie generale francaise': 'Le Livre de poche', lgf: 'Le Livre de poche', 'lgf le livre de poche': 'Le Livre de poche',
  'le livre de poche': 'Le Livre de poche', 'livre de poche': 'Le Livre de poche', 'presse pocket': 'Pocket', 'presses pocket': 'Pocket',
};

/** « les Éd. du Lombard » → « Le Lombard » ; « Paris » (le lieu, pris pour l'éditeur) → null. */
/** Collections qui sont des éditeurs de poche à part entière. */
const IMPRINTS = Object.fromEntries(
  ['Pocket', 'Presses Pocket', "J'ai lu", 'Le Livre de poche', 'Livre de poche', 'Points', '10/18', 'Folio', 'Babel', 'Pocket Jeunesse', 'Le Livre de poche jeunesse']
    .map((n) => [normalize(n), n.replace('Presses Pocket', 'Pocket').replace(/^Livre de poche$/, 'Le Livre de poche')]),
);

export function publisherName(raw) {
  let s = String(raw ?? '').replace(/\s*\([^)]*\)\s*/g, ' ').trim();
  if (!s || CITIES.has(normalize(s))) return null;
  s = s.replace(/^(les\s+)?(éditions|editions|éd\.|ed\.|éds?)\s+/i, '');
  s = s.replace(/^(du\s+|de la\s+|des\s+|de l'|d')/i, (m) => ({ du: 'Le ', 'de la': 'La ', des: 'Les ' })[m.trim().toLowerCase()] ?? '');
  if (!s) return null;
  s = s.charAt(0).toUpperCase() + s.slice(1);
  return PUBLISHER_ALIAS[normalize(s)] ?? s;
}

const REGULAR = /^\d+(\/\d+)?$/;
const live = (r) => r && !r.deleted_at;
const push = (map, k, v) => (map.get(k) ?? map.set(k, []).get(k)).push(v);

export class Catalog {
  constructor(data, currentYear = new Date().getFullYear()) {
    this.year = currentYear;
    this.today = currentYear === new Date().getFullYear() ? new Date().toISOString().slice(0, 10) : `${currentYear}-12-31`;
    this.editions = new Map();
    this.byIsbn = new Map();
    this.series = new Map();
    this.entries = new Map();
    this.contributors = new Map();
    this.copiesByEdition = new Map();
    this.linksByEdition = new Map();
    this.linksByEntry = new Map();
    this.entriesBySeries = new Map();
    this.authorsByEdition = new Map();
    this.copies = [];

    for (const e of data.edition.filter(live)) {
      this.editions.set(e.id, e);
      if (e.isbn13) this.byIsbn.set(e.isbn13, e);
    }
    for (const c of data.contributor.filter(live)) this.contributors.set(c.id, c);
    for (const ec of data.edition_contributor.filter(live).sort((a, b) => a.position - b.position)) {
      const c = this.contributors.get(ec.contributor_id);
      if (c) push(this.authorsByEdition, ec.edition_id, { name: c.name, role: ec.role });
    }
    for (const s of data.series.filter(live)) this.series.set(s.id, s);
    // Livres lus : édition → (personne → marque).
    this.reads = new Map();
    // Envies : par édition, les personnes qui la veulent.
    this.wishes = (data.wish ?? []).filter(live);
    this.wishByEdition = new Map();
    for (const w of this.wishes) (this.wishByEdition.get(w.edition_id) ?? this.wishByEdition.set(w.edition_id, new Map()).get(w.edition_id)).set(w.user, w);
    // Prêts en cours, par exemplaire.
    this.loans = new Map();
    for (const l of (data.loan ?? []).filter(live)) if (!l.returned_at) this.loans.set(l.copy_id, l);
    for (const r of (data.read_mark ?? []).filter(live)) (this.reads.get(r.edition_id) ?? this.reads.set(r.edition_id, new Map()).get(r.edition_id)).set(r.user, r);
    // À lire / en cours : édition → (personne → état).
    this.readings = new Map();
    for (const r of (data.reading ?? []).filter(live)) (this.readings.get(r.edition_id) ?? this.readings.set(r.edition_id, new Map()).get(r.edition_id)).set(r.user, r);
    for (const en of data.series_entry.filter(live)) {
      this.entries.set(en.id, en);
      push(this.entriesBySeries, en.series_id, en);
    }
    for (const l of data.series_entry_edition.filter(live)) {
      if (!this.entries.has(l.entry_id) || !this.editions.has(l.edition_id)) continue;
      push(this.linksByEdition, l.edition_id, l.entry_id);
      push(this.linksByEntry, l.entry_id, l.edition_id);
    }
    for (const c of data.copy.filter(live)) {
      if (!this.editions.has(c.edition_id)) continue;
      this.copies.push(c);
      push(this.copiesByEdition, c.edition_id, c);
    }
    for (const list of this.entriesBySeries.values()) {
      list.sort((a, b) => (a.sort_key ?? 1e9) - (b.sort_key ?? 1e9) || String(a.number).localeCompare(String(b.number)));
    }
    this.searchIndex = null;
  }

  copiesOf(editionId) {
    return this.copiesByEdition.get(editionId) ?? [];
  }

  /**
   * Même livre hors série : même titre et sous-titre, et un auteur en commun. Deux tomes numérotés n'en relèvent
   * pas (des tomes portent parfois tous le même titre) : leur numéro décide.
   */
  sameWork(a, b) {
    const numbered = (id) => this.entriesOf(id).some((e) => !e.out_of_numbering);
    const t = workTitle(this.editions.get(a));
    if (!t || t !== workTitle(this.editions.get(b)) || (numbered(a) && numbered(b))) return false;
    const names = new Set((this.authorsByEdition.get(a) ?? []).map((x) => normalize(x.name)));
    return (this.authorsByEdition.get(b) ?? []).some((x) => names.has(normalize(x.name)));
  }

  /** Envie comblée : cette édition est là, ou le livre est arrivé dans une autre édition après qu'on en a eu envie. */
  wishFilled(w) {
    const since = (c) => c.created_at >= w.created_at;
    return this.copiesOf(w.edition_id).length > 0
      || this.entriesOf(w.edition_id).some((e) => !e.out_of_numbering && this.copiesOfEntry(e.id).some(since))
      || this.copies.some((c) => since(c) && this.sameWork(w.edition_id, c.edition_id));
  }

  /** Exemplaires d'un tome, toutes éditions confondues. */
  /** Marque « lu » de cette édition pour cette personne, ou null. */
  /** « a_lire », « en_cours » ou null. */
  readingOf(editionId, user) {
    return this.readings.get(editionId)?.get(user)?.state ?? null;
  }

  readMark(editionId, user) {
    return this.reads.get(editionId)?.get(user) ?? null;
  }

  /** Lu par cette personne : l'édition elle-même, ou chacun de ses tomes numérotés lu dans une autre édition
   *  (un album lu dans l'intégrale). Renvoie la marque qui le dit, ou null. */
  readOf(editionId, user) {
    const own = this.readMark(editionId, user);
    if (own) return own;
    const tomes = this.entriesOf(editionId).filter((e) => e && !e.out_of_numbering);
    if (!tomes.length) return null;
    let mark = null;
    for (const e of tomes) {
      const m = (this.linksByEntry.get(e.id) ?? []).map((id) => this.readMark(id, user)).find(Boolean);
      if (!m) return null;
      mark = m;
    }
    return mark;
  }

  copiesOfEntry(entryId) {
    return (this.linksByEntry.get(entryId) ?? []).flatMap((eid) => this.copiesOf(eid));
  }

  entriesOf(editionId) {
    return (this.linksByEdition.get(editionId) ?? []).map((id) => this.entries.get(id));
  }

  authors(editionId) {
    return this.authorsByEdition.get(editionId) ?? [];
  }

  /** Médianes des pages et des prix des éditions d'une série (pour écarter les éditions de luxe). */
  medians(seriesId) {
    this._medians ??= new Map();
    if (this._medians.has(seriesId)) return this._medians.get(seriesId);
    const eds = new Set();
    for (const en of this.entriesBySeries.get(seriesId) ?? []) for (const id of this.linksByEntry.get(en.id) ?? []) eds.add(this.editions.get(id));
    const med = (xs) => {
      const v = xs.filter((x) => x > 0).sort((a, b) => a - b);
      return v.length ? v[Math.floor(v.length / 2)] : null;
    };
    const m = { pages: med([...eds].map((e) => e.pages)), price: med([...eds].map((e) => e.price_cents)) };
    this._medians.set(seriesId, m);
    return m;
  }

  /**
   * Édition à part (luxe, tirage de tête, coffret, édition limitée, ou édition presse à prix cassé) :
   * bien plus épaisse, bien plus chère ou bien moins chère que le reste de la série. Une intégrale n'en est pas une.
   */
  isSpecial(ed) {
    if (!ed) return false;
    const ens = this.entriesOf(ed.id);
    const en = ens[0];
    if (!en || ens.length > 1 || this.kindOf(en, ed) === 'integrale' || /\bcycle\b/.test(normalize(ed.title))) return false;
    if (SPECIAL_WORDS.test(normalize(`${ed.title} ${ed.subtitle ?? ''} ${ed.collection ?? ''} ${ed.format ?? ''}`))) return true;
    const m = this.medians(en.series_id);
    return !!((m.pages && ed.pages > 1.3 * m.pages) || (m.price && ed.price_cents != null && (ed.price_cents > 2 * m.price || ed.price_cents < 0.5 * m.price)));
  }

  /** Éditeur lisible d'une édition ; une ville ou un champ vide : celui d'une édition sœur du même tome. */
  publisherOf(ed) {
    if (!ed) return null;
    // Poche co-édité (« Christian Bourgois », collection « Pocket ») : sur la couverture et en librairie, c'est Pocket.
    const imprint = IMPRINTS[normalize(ed.collection ?? '')];
    if (imprint) return imprint;
    const own = publisherName(ed.publisher);
    if (own) return own;
    for (const en of this.linksByEdition.get(ed.id) ?? []) {
      for (const id of this.linksByEntry.get(en) ?? []) {
        const p = publisherName(this.editions.get(id)?.publisher);
        if (p) return p;
      }
    }
    return null;
  }

  /** Contributeurs connus d'une série, par nom de famille : nom complet le plus long et rôles relevés. */
  seriesPeople(seriesId) {
    this._people ??= new Map();
    if (this._people.has(seriesId)) return this._people.get(seriesId);
    const people = new Map();
    const eds = new Set();
    for (const en of this.entriesBySeries.get(seriesId) ?? []) for (const id of this.linksByEntry.get(en.id) ?? []) eds.add(id);
    for (const id of eds) {
      const list = this.authors(id);
      const drawn = list.some((a) => a.role === 'dessin' || a.role === 'illustration');
      for (const a of list) {
        const k = surname(a.name);
        const p = people.get(k) ?? people.set(k, { name: a.name, dessin: 0, scenario: 0 }).get(k);
        if (a.name.length > p.name.length) p.name = a.name;
        if (a.role === 'dessin' || a.role === 'illustration') p.dessin++;
        else if (a.role === 'scenario' || (a.role === 'auteur' && drawn)) p.scenario++;
      }
    }
    this._people.set(seriesId, people);
    return people;
  }

  /**
   * Auteurs d'une édition, rôles déduits : ceux de l'édition, sinon ceux d'une édition sœur du même tome
   * (l'import n'a souvent rien) ; noms complets ; un « auteur » à côté d'un dessinateur est le scénariste ;
   * quand tous sont « auteur », le dessinateur est celui que la série note au dessin. Scénario d'abord.
   */
  credits(edId) {
    const entries = this.entriesOf(edId);
    let list = this.authors(edId);
    const roleful = (l) => l.filter((a) => a.role !== 'auteur').length * 10 + l.length;
    if (entries.length === 1 && (!list.length || !list.some((a) => a.role !== 'auteur'))) {
      for (const id of this.linksByEntry.get(entries[0].id) ?? []) {
        if (id === edId || this.isSpecial(this.editions.get(id))) continue;
        const l = this.authors(id);
        // Même équipe (ou rien chez soi) : on reprend la fiche la mieux renseignée.
        const same = !list.length || list.every((a) => l.some((b) => surname(b.name) === surname(a.name)));
        if (same && roleful(l) > roleful(list)) list = l;
      }
    }
    const sid = entries[0]?.series_id;
    const people = sid ? this.seriesPeople(sid) : new Map();
    let out = [];
    for (const a of list) {
      const k = surname(a.name);
      if (out.some((b) => b.key === k)) continue;
      out.push({ key: k, name: people.get(k)?.name ?? a.name, role: a.role === 'illustration' ? 'dessin' : a.role });
    }
    const drawn = out.some((a) => a.role === 'dessin');
    if (drawn) out = out.map((a) => (a.role === 'auteur' ? { ...a, role: 'scenario' } : a));
    else if (out.filter((a) => a.role === 'auteur').length > 1) {
      const score = (a) => (people.get(a.key)?.dessin ?? 0) - (people.get(a.key)?.scenario ?? 0);
      const best = out.filter((a) => a.role === 'auteur').sort((x, y) => score(y) - score(x))[0];
      if (score(best) > 0) out = out.map((a) => (a === best ? { ...a, role: 'dessin' } : a.role === 'auteur' ? { ...a, role: 'scenario' } : a));
    }
    const order = { scenario: 0, auteur: 1, dessin: 2, couleurs: 3 };
    return out.sort((a, b) => (order[a.role] ?? 4) - (order[b.role] ?? 4));
  }

  /**
   * Édition de référence d'un tome : celle possédée ; sinon la plus récente des éditions courantes
   * (sans les éditions spéciales), avec une couverture à date égale ; à défaut, la première.
   */
  displayEdition(entryId) {
    const eds = (this.linksByEntry.get(entryId) ?? []).map((id) => this.editions.get(id));
    // Une intégrale possédée n'est pas l'édition du tome : on montre l'album à l'unité s'il est connu.
    const multi = (e) => (this.linksByEdition.get(e.id) ?? []).length > 1;
    const owned = eds.find((e) => this.copiesOf(e.id).length && !multi(e));
    if (owned) return owned;
    // Une édition bien plus épaisse que la plus mince du même tome est un luxe ou un recueil, pas l'album courant.
    const plain = eds.filter((e) => !this.isSpecial(e) && !multi(e));
    const thinnest = Math.min(...plain.map((e) => e.pages).filter((p) => p > 4));
    const normal = Number.isFinite(thinnest) ? plain.filter((e) => !(e.pages > 1.6 * thinnest)) : plain;
    const year = (e) => parseInt(e.published ?? '', 10) || 0;
    const best = [...normal].sort((a, b) => year(b) - year(a) || !!b.cover_path - !!a.cover_path)[0];
    return best ?? eds.find((e) => this.copiesOf(e.id).length) ?? eds[0] ?? null;
  }

  /** Intégrale, coffret ou édition de luxe : jamais le prix ni l'EAN d'un album à l'unité. */
  isBundle(ed) {
    if (!ed) return false;
    return (this.linksByEdition.get(ed.id) ?? []).length > 1 || this.isSpecial(ed);
  }

  /**
   * Couverture à montrer pour une édition : la sienne, sinon celle d'une autre édition du même tome
   * (une édition courante de préférence). C'est ce qui donne une image aux livres importés sans code-barre.
   */
  coverOf(ed) {
    if (!ed) return null;
    if (ed.cover_path) return ed;
    let special = null;
    for (const entryId of this.linksByEdition.get(ed.id) ?? []) {
      for (const eid of this.linksByEntry.get(entryId) ?? []) {
        const other = this.editions.get(eid);
        if (!other?.cover_path) continue;
        if (!this.isSpecial(other)) return other;
        special ??= other;
      }
    }
    return special;
  }

  /** Numéros réguliers d'une série que contient une édition (plusieurs pour une intégrale), triés. */
  numbersOf(edId, seriesId) {
    return this.entriesOf(edId)
      .filter((e) => (!seriesId || e.series_id === seriesId) && !e.out_of_numbering && /^\d+$/.test(e.number ?? ''))
      .map((e) => Number(e.number))
      .sort((a, b) => a - b);
  }

  /** Genre d'un livre hors numérotation : intégrale, hors-série ou autre. */
  kindOf(entry, ed) {
    const n = normalize(entry?.number);
    if (n.includes('integrale') || normalize(entry?.title).includes('integrale') || normalize(ed?.title).includes('integrale')) return 'integrale';
    if (ed && this.numbersOf(ed.id, entry?.series_id).length > 1) return 'integrale';
    if (n === 'hs' || n === 'hors serie' || n.startsWith('hs ')) return 'hs';
    return 'autre';
  }

  /** Nom de l'univers d'une série : son univers s'il est renseigné, sinon la série elle-même. */
  universeOf(series) {
    return series?.universe?.trim() || series?.name || '';
  }

  /** Noms d'univers déjà utilisés (pour proposer les mêmes à la saisie). */
  universeNames() {
    return [...new Set([...this.series.values()].map((s) => s.universe?.trim()).filter(Boolean))].sort((a, b) => normalize(a).localeCompare(normalize(b)));
  }

  isPublished(entry) {
    const p = entry.published ?? '';
    // Date précise (tome annoncé) : paru à partir de ce jour ; sinon l'année suffit.
    if (/^\d{4}-\d{2}-\d{2}/.test(p)) return p.slice(0, 10) <= this.today;
    const y = parseInt(p, 10);
    return !y || y <= this.year;
  }

  /** Tomes numérotés de la série, avec leur état : possede, manquant, a_paraitre. */
  grid(seriesId) {
    this._grids ??= new Map();
    if (this._grids.has(seriesId)) return this._grids.get(seriesId);
    const g = this._grid(seriesId);
    this._grids.set(seriesId, g);
    return g;
  }

  _grid(seriesId) {
    // Série collectionnée en intégrales : un tome paru qu'on n'a pas n'est pas « manquant », on attend son intégrale.
    const waits = this.series.get(seriesId)?.collect === 'integrales';
    return (this.entriesBySeries.get(seriesId) ?? []).map((entry) => {
      const copies = this.copiesOfEntry(entry.id);
      // Couvert par une intégrale possédée ; « single » : aussi possédé en album à l'unité.
      const multi = copies.filter((c) => this.numbersOf(c.edition_id, seriesId).length > 1);
      return {
        entry,
        edition: this.displayEdition(entry.id),
        copies,
        state: copies.length ? 'possede' : !this.isPublished(entry) ? 'a_paraitre' : waits ? 'attente' : 'manquant',
        regular: !entry.out_of_numbering && REGULAR.test(entry.number ?? ''),
        inIntegrale: multi.length > 0,
        single: copies.length > multi.length,
        integrale: multi[0] ? this.editions.get(multi[0].edition_id) : null,
      };
    });
  }

  /**
   * Tomes qu'une intégrale (ou un livre sans numéro) contient sans doute, d'après son titre : les mots du titre
   * (sans le nom de la série) dans les titres des tomes, puis la suite contiguë (le « Cycle de Qâ » commence au
   * « Pays Qâ »). Un seul tome reconnu : une intégrale en réunit d'habitude quatre. Rien de reconnu : ensemble vide.
   */
  guessIntegrale(ed, seriesId) {
    const s = this.series.get(seriesId);
    const regular = this.grid(seriesId).filter((t) => t.regular);
    const stop = new Set(['le', 'la', 'les', 'de', 'du', 'des', 'cycle', 'integrale', 'l', 'd', 'tome', 'tomes', ...normalize(s?.name).split(' ')]);
    const words = normalize(ed?.title).split(' ').filter((w) => w.length > 1 && !stop.has(w) && !/^\d+$/.test(w));
    const pre = new Set();
    if (!words.length) return pre;
    const hit = (t) => words.some((w) => normalize(t.entry.title).split(' ').includes(w));
    const firstHit = regular.findIndex(hit);
    if (firstHit < 0) return pre;
    for (let i = firstHit; i < regular.length; i++) {
      if (!hit(regular[i]) && !regular.slice(i + 1).some(hit)) break;
      pre.add(regular[i].entry.number);
    }
    if (pre.size === 1) for (const t of regular.slice(firstHit + 1, firstHit + 4)) pre.add(t.entry.number);
    return pre;
  }

  /**
   * État d'une série, seule source des chiffres affichés (accueil, cartes, page série, À acheter).
   * Le dénominateur est le plus grand numéro paru connu : les numéros absents du catalogue sont comptés à part.
   * Une intégrale non rangée rend douteux les tomes qu'elle contient sans doute (« suspects ») ; si l'on ne sait
   * pas lesquels, tous les manquants de la série le sont.
   */
  seriesState(seriesId) {
    this._states ??= new Map();
    if (this._states.has(seriesId)) return this._states.get(seriesId);
    const st = this._seriesState(seriesId);
    this._states.set(seriesId, st);
    return st;
  }

  _seriesState(seriesId) {
    const s = this.series.get(seriesId);
    const all = this.grid(seriesId);
    const tiles = all.filter((t) => t.regular);
    const owned = tiles.filter((t) => t.state === 'possede').length;
    const knownPublished = tiles.filter((t) => t.state !== 'a_paraitre').length;
    const missingTiles = tiles.filter((t) => t.state === 'manquant');
    const waiting = tiles.filter((t) => t.state === 'attente');
    const upcoming = tiles.filter((t) => t.state === 'a_paraitre').length;
    const num = (t) => (/^\d+$/.test(t.entry.number) ? Number(t.entry.number) : 0);
    const max = Math.max(0, ...tiles.map(num));
    const maxPub = Math.max(0, ...tiles.filter((t) => t.state !== 'a_paraitre').map(num));
    const known = new Set(tiles.map((t) => String(num(t))));
    const unknown = [];
    for (let n = 1; n <= max; n++) if (!known.has(String(n))) unknown.push(n);
    const inIntegrale = new Set(tiles.filter((t) => t.inIntegrale).map((t) => Number(t.entry.number)));
    const unplaced = [];
    const seen = new Set();
    for (const t of all) {
      if (t.regular) continue;
      for (const c of t.copies) {
        if (seen.has(c.edition_id)) continue;
        seen.add(c.edition_id);
        const ed = this.editions.get(c.edition_id);
        if (this.numbersOf(ed.id, seriesId).length) continue; // déjà rangé ailleurs dans la série
        unplaced.push({ ed, entry: t.entry, kind: this.kindOf(t.entry, ed) });
      }
    }
    const lastOwned = Math.max(0, ...tiles.filter((t) => t.state === 'possede').map((t) => parseInt(t.entry.number, 10) || 0));
    const catalogueIncomplete = !!s && (!s.refreshed_at || unknown.length > tiles.length);
    const integralesToPlace = unplaced.filter((u) => u.kind === 'integrale').length;
    // Un livre sans numéro qui n'est ni intégrale ni hors-série (« Ascender ») : peut-être une intégrale aussi.
    // Sauf dans une série sans aucun tome numéroté (one-shot) : il n'y a pas de numéro à trouver.
    const othersToPlace = tiles.length ? unplaced.filter((u) => u.kind === 'autre').length : 0;
    const holdBuy = integralesToPlace + othersToPlace > 0;
    // Tomes sans doute dans l'intégrale non rangée : numéro → livre qui le contient probablement.
    const suspects = new Map();
    const holders = unplaced.filter((u) => u.kind !== 'hs');
    for (const u of holders) for (const n of this.guessIntegrale(u.ed, seriesId)) if (!suspects.has(n)) suspects.set(n, u.ed);
    const unknownPub = catalogueIncomplete ? [] : unknown.filter((n) => n < maxPub);
    const published = unknownPub.length ? maxPub : knownPublished;
    const firstGap = missingTiles[0] ?? null;
    const missing = missingTiles.length;
    const followed = !!s?.followed;
    const pl = (n, one, many) => `${n} ${n > 1 ? many : one}`;
    const unk = unknownPub.length ? ` · ${pl(unknownPub.length, 'à identifier', 'à identifier')}` : '';
    let label;
    let short;
    let tone = 'muted';
    if (integralesToPlace) label = short = `⚠ ${integralesToPlace > 1 ? `${integralesToPlace} intégrales` : '1 intégrale'} : tomes à préciser`;
    else if (othersToPlace) label = short = `⚠ ${pl(othersToPlace, 'livre', 'livres')} sans numéro`;
    else if (catalogueIncomplete && tiles.length) label = short = lastOwned ? `T.${lastOwned} · tomes parus inconnus` : 'tomes parus inconnus';
    else if (!published) label = short = pl(seen.size, 'livre', 'livres');
    else if (!followed) label = short = `${pl(owned, 'tome', 'tomes')} · non complétée`;
    else if (missing) {
      tone = 'miss';
      label = missing === 1 ? `${owned}/${published} · manque le ${firstGap.entry.number}${unk}` : `${owned}/${published} · ${missing} manquants, dès le ${firstGap.entry.number}${unk}`;
      short = `${owned}/${published} · ${missing === 1 ? `manque le ${firstGap.entry.number}` : `${missing} manquent`}`;
    } else if (waiting.length) {
      label = short = `${owned}/${published} · ${pl(waiting.length, 'tome', 'tomes')} en attente de l’intégrale`;
    } else if (unknownPub.length) {
      label = short = `${owned}/${published}${unk}`;
    } else {
      tone = 'ok';
      label = short = `À jour · ${owned}/${published}`;
    }
    return {
      owned, published, knownPublished, missing, missingTiles, waiting, firstGap, upcoming, unknown, unknownPub, inIntegrale, unplaced,
      integralesToPlace, othersToPlace, suspects, holders,
      // Tant qu'un livre de la série n'est pas rangé, ses manquants douteux ne comptent pas dans le total à acheter.
      holdBuy,
      hs: unplaced.filter((u) => u.kind === 'hs').length, catalogueIncomplete, followed, label, short, tone, max, maxPub,
    };
  }

  /**
   * Doute sur un tome manquant : une intégrale (ou un livre sans numéro) non rangée le contient peut-être.
   * { ed, probable } : probable si son titre le désigne ; null si aucun doute.
   */
  doubt(seriesId, entry) {
    const st = this.seriesState(seriesId);
    if (!st.holdBuy || !entry || this.copiesOfEntry(entry.id).length) return null;
    if (st.suspects.size) return st.suspects.has(entry.number) ? { ed: st.suspects.get(entry.number), probable: true } : null;
    return { ed: st.holders[0]?.ed ?? null, probable: false };
  }

  /** Plus petit numéro de la série sans exemplaire, parmi les tomes déjà parus. */
  nextMissing(seriesId) {
    return this.grid(seriesId).find((t) => t.regular && t.state === 'manquant') ?? null;
  }

  /** Séries où le foyer possède au moins un livre. */
  ownedSeries() {
    return [...this.series.values()].filter((s) => (this.entriesBySeries.get(s.id) ?? []).some((e) => this.copiesOfEntry(e.id).length));
  }

  /**
   * Verdict d'un code lu.
   *  owned        : cette édition est possédée
   *  owned_other  : ce tome est possédé dans une autre édition (ou importé sans ISBN : verified = false)
   *  missing      : tome connu d'une série, pas possédé
   *  unknown      : rien dans la copie locale
   */
  /** Intégrales connues de la série, pas possédées, qui contiennent au moins un tome en attente. */
  /**
   * Au scan d'un tome manquant : les intégrales connues (pas possédées) qui le contiennent avec d'autres tomes
   * manquants, la plus utile d'abord. { ed, entries, missing } (missing : tomes manquants qu'elle couvre).
   */
  integralesCovering(seriesId, entryId) {
    const state = new Map(this.grid(seriesId).map((t) => [t.entry.id, t.state]));
    const out = [];
    for (const e of this.entriesBySeries.get(seriesId) ?? []) {
      for (const id of this.linksByEntry.get(e.id) ?? []) {
        if (out.some((o) => o.ed.id === id) || this.copiesOf(id).length) continue;
        const entries = this.entriesOf(id).filter((x) => x?.series_id === seriesId && !x.out_of_numbering);
        if (entries.length < 2 || !entries.some((x) => x.id === entryId)) continue;
        const missing = entries.filter((x) => state.get(x.id) === 'manquant').length;
        if (missing >= 2) out.push({ ed: this.editions.get(id), entries, missing });
      }
    }
    return out.sort((a, b) => b.missing - a.missing);
  }

  integralesFor(seriesId) {
    const waiting = new Set(this.grid(seriesId).filter((t) => t.state === 'attente').map((t) => t.entry.id));
    const out = new Map();
    for (const e of this.entriesBySeries.get(seriesId) ?? []) {
      for (const id of this.linksByEntry.get(e.id) ?? []) {
        if (out.has(id) || this.copiesOf(id).length) continue;
        const entries = this.entriesOf(id).filter((x) => x?.series_id === seriesId);
        const ed = this.editions.get(id);
        const isInt = entries.length > 1 || (entries[0] && this.kindOf(entries[0], ed) === 'integrale');
        if (isInt && (entries.some((x) => waiting.has(x.id)) || entries.every((x) => x.out_of_numbering))) out.set(id, { ed, entries });
      }
    }
    return [...out.values()];
  }

  verdict(code) {
    const isbn = bookCode(code);
    if (!isbn) return { kind: 'invalid', code };
    const edition = this.byIsbn.get(isbn);
    if (!edition) return { kind: 'unknown', isbn, noIsbn: !isbn13(isbn) };
    const entries = this.entriesOf(edition.id);
    // Une intégrale (plusieurs tomes) : le plus petit tome en tête, et on dit lesquels elle contient (possédée ou non).
    const regular = entries.filter((e) => e && !e.out_of_numbering && /^\d/.test(e.number ?? '')).sort((a, b) => (a.sort_key ?? 0) - (b.sort_key ?? 0));
    const lead = regular[0] ?? entries[0] ?? null;
    const series = lead ? this.series.get(lead.series_id) : null;
    const isInt = !!lead && (regular.length > 1 || this.kindOf(lead, edition) === 'integrale');
    const base = { isbn, edition, entry: lead, series, next: series ? this.nextMissing(series.id) : null, integrale: isInt };
    const own = this.copiesOf(edition.id);
    if (own.length) return { ...base, kind: 'owned', copies: own };
    for (const entry of entries) {
      const other = this.copiesOfEntry(entry.id);
      if (other.length) {
        const s = this.series.get(entry.series_id);
        return {
          ...base,
          entry,
          series: s,
          next: this.nextMissing(s.id),
          kind: 'owned_other',
          copies: other,
          verified: other.some((c) => c.edition_verified),
        };
      }
    }
    if (entries.length) {
      const first = lead;
      const s = series;
      const integrale = isInt;
      const at = { ...base, entry: first, series: s, next: s ? this.nextMissing(s.id) : null, integrale };
      // Album à l'unité d'une série qu'on collectionne en intégrales : on attend l'intégrale, on ne l'achète pas.
      if (!integrale && s?.collect === 'integrales' && !first.out_of_numbering && this.isPublished(first)) {
        return { ...at, kind: 'waiting', copies: [], integrales: this.integralesFor(s.id).filter(({ entries: es }) => es.some((e) => e.id === first.id)) };
      }
      return { ...at, kind: 'missing', doubt: s && !integrale ? this.doubt(s.id, first) : null };
    }
    return { ...base, kind: 'unknown_known', copies: [] }; // fiche connue (déjà recherchée), ni possédée ni en série
  }

  // --- Recherche ---

  /** ISBN de toutes les éditions des tomes que contient une édition (l'ISBN d'une autre édition répond aussi). */
  siblingIsbns(edId) {
    const out = new Set();
    for (const en of this.linksByEdition.get(edId) ?? []) for (const id of this.linksByEntry.get(en) ?? []) if (this.editions.get(id)?.isbn13) out.add(this.editions.get(id).isbn13);
    const own = this.editions.get(edId)?.isbn13;
    if (own) out.add(own);
    return [...out];
  }

  buildIndex() {
    const docs = [];
    const words = (...parts) => normalize(parts.join(' ')).split(' ').filter(Boolean);
    // Les livres possédés d'abord, puis les tomes connus et pas possédés (« est-ce que j'ai Les Archers ? » → « non, c'est le tome 9 »).
    for (const id of this.copiesByEdition.keys()) {
      const ed = this.editions.get(id);
      const entries = this.entriesOf(ed.id);
      const series = entries.map((e) => this.series.get(e.series_id)).filter(Boolean);
      const numbers = [...new Set(series.flatMap((x) => this.numbersOf(ed.id, x.id)).map(String))];
      const multi = series.some((x) => this.numbersOf(ed.id, x.id).length > 1) || entries.some((e) => this.kindOf(e, ed) === 'integrale');
      const isbns = this.siblingIsbns(ed.id);
      // Noms complets : l'import n'a que des noms de famille, les éditions sœurs (BnF) ont le prénom.
      const names = new Set(this.authors(ed.id).map((a) => a.name));
      for (const en of this.linksByEdition.get(ed.id) ?? []) for (const id of this.linksByEntry.get(en) ?? []) for (const a of this.authors(id)) names.add(a.name);
      docs.push({
        edition: ed, entry: entries.find((e) => !e.out_of_numbering) ?? entries[0] ?? null, numbers, isbn: isbns.join(' '),
        words: [...words(ed.title, ed.subtitle, ed.collection, ...series.map((x) => x.name), ...names, ed.publisher, multi ? 'integrale' : '', entries.some((e) => this.kindOf(e, ed) === 'hs') ? 'hors serie hs' : ''), ...elided(ed.title, ed.subtitle ?? ''), ...numbers],
        seriesName: normalize(series[0]?.name ?? ed.title),
      });
    }
    for (const [seriesId, list] of this.entriesBySeries) {
      const s = this.series.get(seriesId);
      for (const entry of list) {
        if (this.copiesOfEntry(entry.id).length) continue;
        const ed = this.displayEdition(entry.id);
        if (!ed) continue;
        // Une intégrale (ou « [intégrale] … ») jamais possédée : une fiche fantôme, hors de la recherche.
        if (this.kindOf(entry, null) === 'integrale') continue;
        const numbers = !entry.out_of_numbering && /^\d+$/.test(entry.number ?? '') ? [String(Number(entry.number))] : [];
        docs.push({
          edition: ed, entry, missing: true, numbers,
          isbn: (this.linksByEntry.get(entry.id) ?? []).map((id) => this.editions.get(id)?.isbn13 ?? '').join(' '),
          words: [...words(entry.title, ed.title, s?.name, ...this.authors(ed.id).map((a) => a.name), this.kindOf(entry, ed) === 'hs' ? 'hors serie hs' : ''), ...elided(entry.title ?? '', ed.title), ...numbers],
          seriesName: normalize(s?.name ?? ''),
        });
      }
    }
    this.searchIndex = docs;
  }

  /**
   * Recherche tolérante aux accents et à une faute de frappe par mot. Un nombre est un filtre strict sur le
   * numéro de tome (« asterix 3 » ne donne jamais le 38). Un mot absent ne tue plus un document quand les autres
   * valent au moins les 2/3 : il est alors marqué « partial » (résultats proches).
   */
  search(query, limit = 30) {
    query = bookshopForms(query);
    const q = normalize(query);
    if (q.length < 2) return [];
    this.searchIndex ??= (this.buildIndex(), this.searchIndex);
    const compact = String(query).replace(/[\s-]/g, '');
    const isbnLike = /^\d{6,}[\dxX]?$/.test(compact);
    const all = q.split(' ').filter((t) => !STOP.has(t));
    const nums = all.filter((t) => /^\d+$/.test(t) && !isbnLike).map((t) => String(Number(t)));
    const terms = all.filter((t) => !/^\d+$/.test(t));
    const scored = [];
    for (const doc of this.searchIndex) {
      if (isbnLike) {
        const full = isbn13(compact);
        if ((full && doc.isbn.includes(full)) || doc.isbn.includes(compact)) scored.push({ doc, score: 100 });
        continue;
      }
      if (nums.some((n) => !doc.numbers.includes(n))) continue;
      let score = 0;
      let found = 0;
      let fuzzy = false;
      for (const t of terms) {
        let best = 0;
        let seriesTypo = false;
        for (const w of doc.words) {
          if (w === t) best = Math.max(best, 3);
          else if (w.startsWith(t)) best = Math.max(best, 2);
          else if (t.length >= 4 && ((Math.abs(w.length - t.length) <= 1 && within1(w, t)) || (w.length > t.length && within1(w.slice(0, t.length), t)))) {
            best = Math.max(best, 1);
            if (` ${doc.seriesName} `.includes(` ${w} `)) seriesTypo = true;
          }
        }
        if (best) found++;
        // Une faute sur le nom de la série reste une réponse sûre (« asterxi ») ; sur un auteur ou un titre, non.
        if (best === 1 && !seriesTypo) fuzzy = true;
        score += best;
      }
      if (!terms.length) score = nums.length ? 1 : 0;
      if (!score) continue;
      // Trouvé seulement à une faute près (« bussi » → « Jussi ») : un résultat proche, pas une réponse sûre.
      const partial = found < terms.length || fuzzy;
      if (partial && found < (terms.length * 2) / 3) continue;
      scored.push({ doc: partial ? { ...doc, partial: true } : doc, score });
    }
    const top = Math.max(0, ...scored.filter((x) => !x.doc.partial).map((x) => x.score));
    return scored
      .sort((a, b) =>
        !!a.doc.partial - !!b.doc.partial ||
        (a.score >= top * 0.75 ? 0 : 1) - (b.score >= top * 0.75 ? 0 : 1) ||
        a.doc.seriesName.localeCompare(b.doc.seriesName) ||
        (a.doc.entry?.sort_key ?? 1e9) - (b.doc.entry?.sort_key ?? 1e9))
      .slice(0, limit)
      .map((s) => s.doc);
  }

  /**
   * Une seule réponse pour la bibliothèque, les séries et le scanner.
   *  kind : 'isbn' (code-barre), 'tome' (série reconnue + numéro), 'texte'
   *  verdict : verdict d'un ISBN, ou pseudo-verdict du tome demandé ; exact : la tuile du tome demandé
   *  mine / missing / near : livres possédés, tomes connus non possédés, résultats proches (partiels)
   */
  answer(query, { keep = null } = {}) {
    query = bookshopForms(query);
    const out = { kind: 'texte', verdict: null, exact: null, series: [], mine: [], missing: [], near: [], number: null, seriesHit: null };
    const compact = String(query ?? '').replace(/[\s-]/g, '');
    const isbn = /^\d{9}[\dxX]$|^\d{13}$/.test(compact) ? bookCode(compact) : null;
    if (isbn) {
      out.kind = 'isbn';
      out.verdict = this.verdict(isbn);
    } else {
      const toks = normalize(query).split(' ').filter((t) => t && !STOP.has(t));
      const nums = toks.filter((t) => /^\d+$/.test(t));
      const text = toks.filter((t) => !/^\d+$/.test(t)).join(' ');
      if (nums.length === 1 && text) {
        const hits = this.searchSeries(text);
        const n = Number(nums[0]);
        const tileOf = (x) => this.grid(x.id).find((t) => t.regular && Number(t.entry.number) === n) ?? null;
        // « descender 4 » : la série au nom exact l'emporte sur celle qui ne correspond que par son univers.
        // Sinon on ne tranche que si une seule série a ce numéro (plusieurs séries au nom proche : on les liste).
        let s = hits.find((x) => normalize(x.name) === text) ?? null;
        if (!s) {
          const withN = hits.filter((x) => tileOf(x));
          if (withN.length > 1) {
            const owned = (x) => this.grid(x.id).filter((t) => t.state === 'possede').length;
            out.kind = 'tome-ambigu';
            out.number = n;
            out.choices = withN.map((x) => ({ series: x, tile: tileOf(x) })).sort((a, b) => owned(b.series) - owned(a.series) || a.series.name.localeCompare(b.series.name));
          } else s = withN[0] ?? hits.find((x) => normalize(x.name).startsWith(text)) ?? (hits.length === 1 ? hits[0] : null);
        }
        if (s) {
          out.kind = 'tome';
          out.number = Number(nums[0]);
          out.seriesHit = s;
          const tiles = this.grid(s.id).filter((t) => t.regular);
          out.exact = tiles.find((t) => Number(t.entry.number) === out.number) ?? null;
          if (out.exact) out.verdict = this.tileVerdict(s, out.exact);
        }
      }
    }
    const results = this.search(query, 160);
    const kept = (d) => !keep || this.copiesOf(d.edition.id).some((c) => keep(c, d.edition));
    out.mine = results.filter((d) => !d.missing && !d.partial && kept(d));
    out.hidden = results.filter((d) => !d.missing && !d.partial && !kept(d));
    out.filteredOut = out.hidden.length;
    out.missing = results.filter((d) => d.missing && !d.partial).slice(0, 30);
    out.near = results.filter((d) => d.partial).slice(0, 12);
    out.series = this.searchSeries(query).filter((s) => this.ownedSeries().includes(s));
    // Un titre (« la serpe d'or ») : quand la recherche désigne un seul tome, ou un titre exact, on répond aussi.
    if (out.kind === 'texte' && !out.verdict) {
      const exact = results.filter((d) => !d.partial);
      const q = normalize(query);
      const sameTitle = exact.filter((d) => normalize(d.entry?.title) === q || normalize(d.edition.title) === q);
      const ids = new Set(exact.map((d) => d.entry?.id ?? d.edition.id));
      const pick = sameTitle.length === 1 ? sameTitle[0] : ids.size === 1 && exact.length ? exact[0] : null;
      if (pick) out.verdict = this.docVerdict(pick);
    }
    out.allMine = results.filter((d) => !d.missing && !d.partial).length;
    return out;
  }

  /** Verdict d'un tome de série (sans code-barre) : même forme que verdict(). */
  tileVerdict(series, tile) {
    const base = { entry: tile.entry, series, next: this.nextMissing(series.id), fromTile: true };
    if (tile.state === 'possede') {
      const ed = this.editions.get(tile.copies[0].edition_id);
      return { ...base, kind: 'owned', edition: ed, isbn: ed.isbn13, copies: tile.copies, viaIntegrale: !tile.single && tile.inIntegrale };
    }
    const doubt = tile.state === 'manquant' ? this.doubt(series.id, tile.entry) : null;
    // Série collectionnée en intégrales : le tome n'est pas « manquant », on attend son intégrale.
    const kind = tile.state === 'a_paraitre' ? 'upcoming' : tile.state === 'attente' ? 'waiting' : 'missing';
    return { ...base, kind, edition: tile.edition, isbn: tile.edition?.isbn13 ?? null, copies: [], doubt };
  }

  /** Verdict d'un résultat de recherche (un livre possédé ou un tome connu). */
  docVerdict(d) {
    const entry = d.entry;
    const series = entry ? this.series.get(entry.series_id) : null;
    if (series && entry && !entry.out_of_numbering) {
      const tile = this.grid(series.id).find((t) => t.entry.id === entry.id);
      if (tile && (d.missing || tile.state === 'possede')) {
        // Un livre possédé trouvé par son titre : c'est ce livre-là qui répond (pas l'intégrale qui contient le tome).
        if (!d.missing && !this.copiesOf(d.edition.id).length) return this.tileVerdict(series, tile);
        if (!d.missing) return { entry, series, edition: d.edition, isbn: d.edition.isbn13, copies: this.copiesOf(d.edition.id), kind: 'owned', fromTile: true };
        return this.tileVerdict(series, tile);
      }
    }
    const copies = this.copiesOf(d.edition.id);
    if (copies.length) return { entry: entry ?? null, series, edition: d.edition, isbn: d.edition.isbn13, copies, kind: 'owned', fromTile: true };
    return null;
  }
}

/** Titre et sous-titre d'une édition, sans articles : « X - Intégrale » et « X », « l'intégrale » se valent. */
const workTitle = (ed) => normalize([ed?.title, ed?.subtitle].filter(Boolean).join(' ')).split(' ').filter((w) => !/^(le|la|les|l)$/.test(w)).join(' ');

const SPECIAL_WORDS = /\b(edition (limitee|speciale|collector|luxe|prestige)|dossier special|tirage (de tete|limite)|coffret|luxe)\b/;
/** Clé d'une personne : son nom de famille (l'import n'a que lui, la BnF a le prénom). */
export const surname = (name) => normalize(String(name ?? '').split(',')[0]).split(' ').pop() ?? '';

const STOP = new Set(['tome', 't', 'tomes', 'le', 'la', 'les', 'l', 'de', 'du', 'des', 'd', 'n', 'no', 'vol']);

/** Formes de libraire et de dos de livre : « T12 », « T.12 », « n°12 », « vol. 3 », « tome12 » → « 12 ». */
export const bookshopForms = (q) => String(q ?? '').replace(/\b(?:t|n|no|vol|tome)\.?\s*[°º]?\s*(\d+)\b/gi, ' $1');

/** Mots élidés collés (« d'or » → « dor », « l'île » → « lile ») : on les tape souvent ainsi. */
const elided = (...parts) => [...parts.join(' ').matchAll(/(?:^|[^\p{L}])(\p{L})['’](\p{L}+)/gu)].map((m) => normalize(m[1] + m[2])).filter(Boolean);

/** Séries dont le nom (ou l'univers) contient tous les mots cherchés (à une faute de frappe près). */
Catalog.prototype.searchSeries = function (query) {
  query = bookshopForms(query);
  const terms = normalize(query).split(' ').filter((t) => t && !STOP.has(t) && !/^\d+$/.test(t));
  if (!terms.length || normalize(query).length < 2) return [];
  const match = (w, t) => w.startsWith(t) || (t.length >= 4 && (within1(w, t) || (w.length > t.length && within1(w.slice(0, t.length), t))));
  return [...this.series.values()]
    .filter((s) => {
      const words = normalize(`${s.name} ${s.universe ?? ''}`).split(' ');
      return terms.every((t) => words.some((w) => match(w, t)));
    })
    .sort((a, b) => normalize(a.name).length - normalize(b.name).length);
};

/** Distance d'édition au plus 1 (substitution, insertion, suppression, ou deux lettres inversées). */
function within1(a, b) {
  if (a === b) return true;
  if (Math.abs(a.length - b.length) > 1) return false;
  let i = 0;
  let j = 0;
  let edits = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      i++;
      j++;
      continue;
    }
    if (++edits > 1) return false;
    if (a.length === b.length && a[i] === b[j + 1] && a[i + 1] === b[j]) {
      i += 2;
      j += 2;
      continue;
    }
    if (a.length > b.length) i++;
    else if (a.length < b.length) j++;
    else {
      i++;
      j++;
    }
  }
  return edits + (a.length - i) + (b.length - j) <= 1;
}
