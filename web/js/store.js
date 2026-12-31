// Copie locale du catalogue (IndexedDB) et file d'opérations en attente.
// Le téléphone garde tout : le verdict en magasin ne dépend jamais du réseau.

const DB_NAME = 'tranche';
const DB_VERSION = 6; // 6 : à lire / en cours ; 2 : read_mark (livres lus) ; 3 : synchro complète forcée (marques manquées en v2) ; 4 : prêts et envies ; 5 : panier commun
export const TABLES = ['edition', 'contributor', 'edition_contributor', 'series', 'series_entry', 'series_entry_edition', 'copy', 'read_mark', 'loan', 'wish', 'basket', 'reading'];

let dbp;

/** Vrai quand IndexedDB est indisponible (vue web intégrée d'iOS, navigation privée) : tout tient en mémoire. */
export let volatile = false;

function open() {
  dbp ??= new Promise((resolve) => {
    // Certaines vues web d'iOS (lien ouvert depuis une appli épinglée) ne répondent jamais à indexedDB.open :
    // au bout de 3 s, ou à la moindre erreur, on continue en mémoire plutôt que de rester figé.
    const fallback = () => {
      if (settled) return;
      settled = true;
      volatile = true;
      resolve(memoryDb());
    };
    let settled = false;
    const timer = setTimeout(fallback, 3000);
    try {
      const req = indexedDB.open(DB_NAME, DB_VERSION);
      req.onupgradeneeded = (e) => {
        const db = req.result;
        // Montée de version : seules les tables qui manquent sont créées (la copie locale et la file restent).
        for (const t of TABLES) if (!db.objectStoreNames.contains(t)) db.createObjectStore(t, { keyPath: 'id' });
        if (!db.objectStoreNames.contains('meta')) db.createObjectStore('meta');
        if (!db.objectStoreNames.contains('outbox')) db.createObjectStore('outbox', { keyPath: 'op_id' });
        // Nouvelle version de la base (souvent : une table de plus) : synchro complète. Une version précédente de l'app
        // a pu recevoir ces lignes sans les garder, tout en notant « synchronisé jusqu'ici ».
        if (e.oldVersion > 0) req.transaction.objectStore('meta').delete('since');
      };
      req.onsuccess = () => {
        clearTimeout(timer);
        if (settled) return req.result.close();
        settled = true;
        // Une version plus récente de l'app s'ouvre (autre onglet) : on lui laisse la place pour sa mise à niveau.
        req.result.onversionchange = () => req.result.close();
        resolve(req.result);
      };
      req.onerror = req.onblocked = () => {
        clearTimeout(timer);
        fallback();
      };
    } catch {
      clearTimeout(timer);
      fallback();
    }
  });
  return dbp;
}

/** Imitation minimale d'IndexedDB en mémoire (les seules opérations utilisées ici). */
function memoryDb() {
  const keyPaths = { outbox: 'op_id', meta: null };
  const data = new Map([...TABLES, 'meta', 'outbox'].map((t) => [t, new Map()]));
  const request = (fn) => {
    const r = {};
    queueMicrotask(() => {
      r.result = fn();
      r.onsuccess?.();
    });
    return r;
  };
  return {
    transaction() {
      const tx = {
        objectStore(name) {
          const m = data.get(name);
          const kp = name in keyPaths ? keyPaths[name] : 'id';
          return {
            get: (k) => request(() => m.get(k)),
            getAll: () => request(() => [...m.values()].map((v) => structuredClone(v))),
            put: (v, k) => request(() => m.set(kp ? v[kp] : k, structuredClone(v))),
            delete: (k) => request(() => m.delete(k)),
            clear: () => request(() => m.clear()),
          };
        },
      };
      // oncomplete est posé après les écritures : on le déclenche au tour suivant de la boucle.
      let complete;
      Object.defineProperty(tx, 'oncomplete', {
        get: () => complete,
        set: (fn) => {
          complete = fn;
          setTimeout(() => fn?.(), 0);
        },
      });
      return tx;
    },
  };
}

function done(tx) {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = tx.onabort = () => reject(tx.error);
  });
}

function all(store) {
  return new Promise((resolve, reject) => {
    const r = store.getAll();
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

export async function getMeta(key) {
  const db = await open();
  return new Promise((resolve, reject) => {
    const r = db.transaction('meta').objectStore('meta').get(key);
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
}

export async function setMeta(key, value) {
  const db = await open();
  const tx = db.transaction('meta', 'readwrite');
  tx.objectStore('meta').put(value, key);
  return done(tx);
}

/** Tout le catalogue local, table par table. */
export async function loadAll() {
  const db = await open();
  const tx = db.transaction(TABLES);
  const out = {};
  for (const t of TABLES) out[t] = await all(tx.objectStore(t));
  return out;
}

/** Applique un lot reçu du serveur. Un envoi complet remplace la copie locale. */
export async function applyServerRows(payload) {
  const db = await open();
  const tx = db.transaction([...TABLES, 'meta'], 'readwrite');
  for (const t of TABLES) {
    const store = tx.objectStore(t);
    if (payload.full) store.clear();
    for (const row of payload[t] ?? []) store.put(row);
  }
  tx.objectStore('meta').put(payload.now, 'since');
  tx.objectStore('meta').put(payload.users ?? [], 'users');
  return done(tx);
}

/** Remet une ligne telle que le serveur l'a envoyée (annulation d'une modification locale pas encore partie). */
export async function restoreRow(table, row) {
  const db = await open();
  const tx = db.transaction(table, 'readwrite');
  const { _pending, ...clean } = row;
  tx.objectStore(table).put(clean);
  return done(tx);
}

/** Ligne créée sur le téléphone en attendant le serveur ; effacée au retour de la synchronisation. */
export async function putPending(table, row) {
  const db = await open();
  const tx = db.transaction(table, 'readwrite');
  tx.objectStore(table).put({ ...row, _pending: true });
  return done(tx);
}

/**
 * « Annuler » un ajout : efface les exemplaires donnés de la copie locale, et la fiche provisoire créée avec eux si plus aucun
 * exemplaire ne s'en sert. Tout le reste de ce qui attend l'envoi (autres ajouts, corrections) reste à l'écran.
 */
export async function dropPendingCopies(copyIds) {
  const db = await open();
  const tx = db.transaction(['copy', 'edition'], 'readwrite');
  const [copies, editions] = [tx.objectStore('copy'), tx.objectStore('edition')];
  const rows = await all(copies);
  const gone = new Set(rows.filter((c) => copyIds.includes(c.id)));
  for (const c of gone) copies.delete(c.id);
  const used = new Set(rows.filter((c) => !gone.has(c)).map((c) => c.edition_id));
  const orphans = new Set([...gone].map((c) => c.edition_id).filter((id) => id.startsWith('local-') && !used.has(id)));
  for (const e of await all(editions)) if (orphans.has(e.id)) editions.delete(e.id);
  return done(tx);
}

/** Après un envoi : toutes les lignes en attente s'effacent, celles du serveur les remplacent (sync.js seulement). */
export async function dropPending() {
  const db = await open();
  const tx = db.transaction(TABLES, 'readwrite');
  for (const t of TABLES) {
    const store = tx.objectStore(t);
    for (const row of await all(store)) if (row._pending) store.delete(row.id);
  }
  return done(tx);
}

export async function enqueue(op) {
  const db = await open();
  const tx = db.transaction('outbox', 'readwrite');
  tx.objectStore('outbox').put({ ...op, queued_at: Date.now() });
  return done(tx);
}

export async function dequeue(opIds) {
  const db = await open();
  const tx = db.transaction('outbox', 'readwrite');
  for (const id of opIds) tx.objectStore('outbox').delete(id);
  return done(tx);
}

export async function outbox() {
  const db = await open();
  const ops = await all(db.transaction('outbox').objectStore('outbox'));
  return ops.sort((a, b) => a.queued_at - b.queued_at);
}

/** Déconnexion : plus rien de la personne sur l'appareil (catalogue, file d'envoi, réglages de session). */
export async function wipe() {
  const db = await open();
  const names = [...db.objectStoreNames];
  const tx = db.transaction(names, 'readwrite');
  for (const n of names) tx.objectStore(n).clear();
  return done(tx);
}
