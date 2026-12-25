// Service worker : l'application et le lecteur de codes-barres sont gardés en cache pour marcher sans réseau.
// L'API n'est jamais mise en cache (la copie du catalogue vit dans IndexedDB) ; les couvertures le sont.

const VERSION = 'tranche-v75';
const SHELL = [
  '/',
  '/index.html',
  '/style.css?v=75',
  '/manifest.webmanifest',
  // Modules versionnés (app.js les importe avec ?v=75) : jamais un app.js neuf avec un catalog.js ancien.
  '/js/app.js?v=75',
  '/js/store.js?v=75',
  '/js/sync.js?v=75',
  '/js/catalog.js?v=75',
  '/js/scanner.js?v=75',
  '/js/ean.js?v=75',
  '/js/helpers.js?v=75',
  '/vendor/barcode-detector-ponyfill.js',
  '/vendor/zxing_reader.wasm',
  '/icons/icon.svg',
  '/icons/icon-180.png',
  '/icons/icon-512.png',
];

// Derrière Authelia, une session expirée transforme toute requête en redirection vers la page de connexion :
// seule une réponse directe et réussie de Tranche est gardée en cache.
const cacheable = (res) => res.ok && !res.redirected && res.type === 'basic';

// Une nouvelle version s'installe et attend : la page propose « Recharger » (pas de coupure en pleine saisie).
self.addEventListener('install', (e) => {
  e.waitUntil(
    caches
      .open(VERSION)
      .then((c) => c.addAll(SHELL.map((u) => new Request(u, { cache: 'reload' }))))
      .then(async () => {
        const hasOld = (await caches.keys()).some((k) => k.startsWith('tranche-') && k !== VERSION);
        if (!hasOld) return self.skipWaiting(); // premier passage : rien à remplacer
        // includeUncontrolled : sans lui, un service worker qui s'installe ne voit aucune page (elles sont à l'ancien),
        // et la nouvelle version n'était proposée qu'à l'ouverture suivante.
        for (const c of await self.clients.matchAll({ type: 'window', includeUncontrolled: true })) c.postMessage({ type: 'update' });
      }),
  );
});

self.addEventListener('message', (e) => {
  if (e.data?.type === 'skipWaiting') self.skipWaiting();
  if (e.data?.type === 'hello') e.source?.postMessage({ type: 'update' }); // page ouverte après l'installation
});

self.addEventListener('activate', (e) => {
  e.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== VERSION && k !== 'covers').map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('fetch', (e) => {
  const url = new URL(e.request.url);
  // /partage/ : pages publiques servies par le serveur, jamais la coquille de l'application.
  // Pages servies par le serveur (connexion, invitation, retour OIDC, partage) : jamais la coquille de l'appli.
  const server = ['/api/', '/partage/', '/login', '/logout', '/invitation/', '/auth/'];
  if (e.request.method !== 'GET' || url.origin !== location.origin || server.some((p) => url.pathname.startsWith(p))) return;

  if (url.pathname.startsWith('/covers/') || url.pathname.startsWith('/vignettes/')) {
    e.respondWith(
      caches.open('covers').then(async (c) => {
        const hit = await c.match(e.request);
        if (hit) return hit;
        const res = await fetch(e.request);
        if (cacheable(res)) c.put(e.request, res.clone());
        return res;
      }),
    );
    return;
  }

  // Application : la coquille de CETTE version, depuis son propre cache (démarrage instantané, hors ligne compris).
  // Seul install() écrit la coquille : jamais un index.html neuf dans le cache d'une version ancienne (il pointerait
  // vers des modules ?v= absents de ce cache, et l'app ouverte hors ligne resterait blanche).
  e.respondWith(
    caches.open(VERSION).then(async (c) => {
      const key = e.request.mode === 'navigate' ? '/index.html' : e.request;
      const hit = await c.match(key);
      if (hit) return hit;
      try {
        return await fetch(e.request);
      } catch {
        return (e.request.mode === 'navigate' && (await c.match('/index.html'))) || Response.error();
      }
    }),
  );
});

// Notification « nouveau tome » (Web Push) : le serveur envoie { title, body, url, tag }.
self.addEventListener('push', (e) => {
  let d = {};
  try {
    d = e.data ? e.data.json() : {};
  } catch {
    d = { body: e.data?.text() };
  }
  e.waitUntil(self.registration.showNotification(d.title ?? 'Tranche', {
    body: d.body ?? '', tag: d.tag, data: { url: d.url ?? '/' }, icon: '/icons/icon-180.png', badge: '/icons/icon-180.png',
  }));
});

// Toucher la notification : l'application déjà ouverte va à l'adresse, sinon elle s'ouvre dessus.
self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  const url = new URL(e.notification.data?.url ?? '/', self.location.origin).href;
  e.waitUntil((async () => {
    const wins = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
    for (const w of wins) {
      if ('focus' in w) {
        await w.focus();
        if ('navigate' in w) return w.navigate(url);
        return;
      }
    }
    return self.clients.openWindow(url);
  })());
});
