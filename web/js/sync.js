// Échanges avec le serveur : envoi des opérations en attente, puis réception des changements.
// Sans réseau (ou sans VPN), tout échoue en silence et l'application continue sur sa copie locale.
//
// Les comptes viennent d'Authelia : la session est un cookie, posé lors de la connexion sur la page d'Authelia.
// Quand elle expire, Traefik répond par une redirection vers cette page (ou un 401) : l'application continue
// hors ligne et propose de se reconnecter, sans jamais perdre les opérations en attente.

import * as store from './store.js?v=73'; // même version que app.js : un seul module en mémoire

let running = null;
const listeners = new Set();

export const state = { online: false, needLogin: false, lastSync: null, pending: 0, error: null, user: null };

export function onChange(fn) {
  listeners.add(fn);
}

function emit() {
  for (const fn of listeners) fn(state);
}

export async function init() {
  state.user = (await store.getMeta('user')) ?? null;
  state.lastSync = (await store.getMeta('lastSync')) ?? null;
  state.pending = (await store.outbox()).filter((o) => o.kind !== 'scan').length;
  const session = await store.getMeta('session');
  state.authMode = session?.auth ?? null;
  state.role = session?.role ?? null;
}

/** Déconnexion : vide l'appareil (rien ne reste pour la personne suivante), puis ferme la session. */
export async function logout() {
  const pending = (await store.outbox()).filter((o) => o.kind !== 'scan').length;
  if (pending && !confirm(`${pending} modification${pending > 1 ? 's' : ''} pas encore envoyée${pending > 1 ? 's' : ''} : elle${pending > 1 ? 's' : ''} sera perdue${pending > 1 ? 's' : ''}. Se déconnecter quand même ?`)) return;
  await store.wipe();
  try {
    localStorage.clear();
    sessionStorage.clear();
  } catch {
    // stockage indisponible
  }
  location.href = '/logout';
}

/** Ouvre la page de connexion (Authelia, ou celle de Tranche), qui ramène à l'accueil une fois connecté. */
export function login() {
  location.href = '/api/login';
}

export async function api(path, opts = {}) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), opts.timeout ?? 15000);
  try {
    const res = await fetch(path, {
      ...opts,
      signal: ctrl.signal,
      credentials: 'same-origin',
      // Une redirection vers Authelia ne doit pas être suivie : elle signifie « session expirée ».
      redirect: 'manual',
      headers: { 'Content-Type': 'application/json', 'X-Requested-With': 'XMLHttpRequest', ...(opts.headers ?? {}) },
    });
    if (res.type === 'opaqueredirect' || res.status === 401 || res.status === 403) {
      throw Object.assign(new Error('Session expirée : reconnectez-vous'), { auth: true });
    }
    if (!(res.headers.get('Content-Type') ?? '').match(/json|csv|octet/)) {
      throw Object.assign(new Error('Réponse inattendue du serveur (page de connexion ?)'), { auth: true });
    }
    if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error ?? `Erreur ${res.status}`);
    return res;
  } finally {
    clearTimeout(timer);
  }
}

/** Met une opération en file et tente l'envoi tout de suite. */
export async function queue(op) {
  await store.enqueue({ op_id: crypto.randomUUID(), ...op });
  state.attempted = true; // au moins une tentative terminée (premier lancement : afficher l'échec, pas attendre)
  state.pending = (await store.outbox()).filter((o) => o.kind !== 'scan').length;
  emit();
  sync();
  // Livre ajouté ou confirmé par son code : le serveur cherche sa fiche (titre, couverture, série) après coup.
  // On revient la chercher sans attendre la prochaine action.
  if (op.isbn && (op.kind === 'add_copy' || op.kind === 'confirm_copy')) followUp();
}

let followTimers = [];
function followUp() {
  for (const t of followTimers) clearTimeout(t);
  followTimers = [4000, 12000, 30000].map((ms) => setTimeout(sync, ms));
}

/** Retire une opération pas encore envoyée (pour « Annuler »). Renvoie false si elle est déjà partie. */
export async function unqueue(predicate) {
  const ops = await store.outbox();
  const found = ops.filter(predicate);
  if (!found.length) return false;
  await store.dequeue(found.map((o) => o.op_id));
  state.attempted = true; // au moins une tentative terminée (premier lancement : afficher l'échec, pas attendre)
  state.pending = (await store.outbox()).filter((o) => o.kind !== 'scan').length;
  emit();
  return true;
}

export function sync() {
  running ??= doSync().finally(async () => {
    running = null;
    // Une opération mise en file pendant cette synchro n'attend pas la prochaine action pour partir.
    if (state.online && (await store.outbox()).length) sync();
  });
  return running;
}

async function doSync() {
  let opError = null;
  try {
    const ops = await store.outbox();
    if (ops.length) {
      const res = await (await api('/api/ops', { method: 'POST', body: JSON.stringify({ ops }) })).json();
      // Une opération refusée (données invalides) n'est pas renvoyée indéfiniment : on la retire et on le signale.
      const failed = res.results.filter((r) => !r.ok);
      await store.dequeue(res.results.map((r) => r.op_id));
      if (failed.length) {
        opError = `${failed.length} opération(s) refusée(s) : ${failed[0].error}`;
        // Pour défaire leur effet local qui ne vit pas dans IndexedDB (panier en attente).
        const ids = new Set(failed.map((r) => r.op_id));
        state.refusedOps = [...(state.refusedOps ?? []), ...ops.filter((o) => ids.has(o.op_id))];
        // Refusée : la copie locale reprend l'état du serveur (envoi complet), et on le dit à l'écran.
        await store.setMeta('since', 0);
        state.refused = failed.length > 1 ? opError : `Refusé : ${failed[0].error}`;
      }
    }
    const since = (await store.getMeta('since')) ?? 0;
    const payload = await (await api(`/api/sync?since=${since}`, { timeout: 30000 })).json();
    if (ops.length) await store.dropPending();
    await store.applyServerRows(payload);
    // Cadeaux réservés par d'autres sur les listes partagées (jamais les siens : la surprise reste).
    await store.setMeta('gifts', payload.gifts ?? []);
    // Mode de connexion (proxy, local, oidc) et rôle (admin, member, lecteur) : l'interface s'y adapte.
    if (payload.auth) {
      state.authMode = payload.auth;
      state.role = payload.role;
      await store.setMeta('session', { auth: payload.auth, role: payload.role });
    }
    if (payload.me && payload.me !== state.user) {
      state.user = payload.me;
      await store.setMeta('user', payload.me);
    }
    state.online = true;
    state.needLogin = false;
    state.lastSync = Date.now();
    await store.setMeta('lastSync', state.lastSync);
    state.error = opError;
    // Re-rendu seulement si quelque chose a bougé : une synchro vide (retour au premier plan) ne touche pas l'écran.
    const rows = Object.values(payload).reduce((n, v) => n + (Array.isArray(v) && v.length ? v.length : 0), 0);
    state.changed = rows - (Array.isArray(payload.users) ? payload.users.length : 0) > 0 || ops.length > 0;
  } catch (e) {
    state.online = false;
    state.needLogin = !!e.auth;
  }
  state.attempted = true; // au moins une tentative terminée (premier lancement : afficher l'échec, pas attendre)
  state.pending = (await store.outbox()).filter((o) => o.kind !== 'scan').length;
  emit();
  state.changed = false;
  return state.online;
}

/** Recherche en ligne d'un code inconnu ; null si hors ligne, déconnecté ou introuvable. */
export async function lookup(isbn13) {
  try {
    const r = await (await api(`/api/lookup/${isbn13}`, { timeout: 12000 })).json();
    if (r.edition_id) await sync();
    return r.edition_id ?? null;
  } catch {
    return null;
  }
}
