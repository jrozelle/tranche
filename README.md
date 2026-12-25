# Tranche

Le catalogue de la bibliothèque du foyer. Il répond en magasin, même sans réseau, à « est-ce qu'on l'a déjà ? » et « quel est le prochain tome qui nous manque ? ».

<p align="center">
  <img src="docs/captures/bureau-serie.jpg" width="800" alt="Page d'une série sur ordinateur : tomes possédés et manquants, budget, panier">
</p>

## Ce qu'il sait faire

- **Scanner** le code-barre d'un livre, un par un ou en rafale devant l'étagère, même hors ligne, et **répondre tout de suite** : vous l'avez, vous l'avez dans une autre édition, ou il vous manque.
- **Suivre les séries** d'après la BnF : tomes possédés, rangés dans une intégrale, manquants ou à paraître ; les tomes annoncés se saisissent à la main ; une série peut se collectionner en intégrales.
- **Préparer les achats** : les manquants par série avec le prix neuf actuel et un budget, un panier commun au foyer, intégrales comprises.
- **Une bibliothèque à plusieurs** : chaque livre a son propriétaire, y compris les membres du foyer sans compte (les enfants), avec trois rôles (admin, membre, lecteur).
- **Les lectures de chacun** : lu, en cours, à lire, « Continuer », et l'alerte « le nouveau tome de ta série est sorti », dans la Bibliothèque et en notification.
- **Envies, cadeaux et prêts** : envies par personne, réservations de cadeaux sans gâcher la surprise, prêts avec rappel de retard.
- **Partager** une fiche, une série ou une liste d'envies par un lien public en lecture seule.
- **La collection en chiffres** : valeur à neuf par personne et par type, statistiques (éditeurs, auteurs, années, ajouts et lectures par mois).
- **Les couvertures** : choisies parmi les sources ou prises en photo ; un livre sans code-barre se retrouve en photographiant sa couverture ou sa tranche.

## Captures

Les captures viennent d'une copie de démonstration : les membres du foyer (Alice, Bruno…) y sont fictifs, et ni notes, ni prix payés, ni prêts n'y figurent.

| | Ordinateur | Téléphone |
|---|---|---|
| **Bibliothèque** : étagères par série, « Continuer », ajouts récents | <img src="docs/captures/bureau-bibliotheque.jpg" width="440" alt="Bibliothèque sur ordinateur"> | <img src="docs/captures/mobile-bibliotheque.jpg" width="180" alt="Bibliothèque sur téléphone"> |
| **Fiche d'un livre** : auteurs, tome, lecture, édition | <img src="docs/captures/bureau-fiche.jpg" width="440" alt="Fiche d'un livre sur ordinateur"> | <img src="docs/captures/mobile-fiche.jpg" width="180" alt="Fiche d'un livre sur téléphone"> |
| **Série** : carte des tomes, manquants, budget | <img src="docs/captures/bureau-serie.jpg" width="440" alt="Page d'une série sur ordinateur"> | <img src="docs/captures/mobile-serie.jpg" width="180" alt="Page d'une série sur téléphone"> |
| **Recherche et verdict** : « asterix 9 » au clavier, le code-barre d'un tome manquant en magasin | <img src="docs/captures/bureau-recherche.jpg" width="440" alt="Recherche d'un tome sur ordinateur"> | <img src="docs/captures/mobile-recherche.jpg" width="180" alt="Verdict « Il vous manque ce tome » après un scan"> |
| **À faire** (Collection) : livres à confirmer, fiches à compléter, couvertures manquantes | <img src="docs/captures/bureau-a-faire.jpg" width="440" alt="Collection et liste À faire sur ordinateur"> | <img src="docs/captures/mobile-a-faire.jpg" width="180" alt="Collection et liste À faire sur téléphone"> |
| **Page de partage** : une série ouverte sans connexion | <img src="docs/captures/bureau-partage.jpg" width="440" alt="Page de partage d'une série sur ordinateur"> | <img src="docs/captures/mobile-partage.jpg" width="180" alt="Page de partage d'une série sur téléphone"> |

## Technique

- **Serveur** : Rust (Axum, SQLite). Il sert l'API et l'application, résout les ISBN (BnF, Google Books, Open Library), complète les fiches (Place des Libraires) et la numérotation des séries (Wikidata), garde les couvertures, lit le texte des photos (Tesseract, installé dans l'image) et envoie les notifications.
- **Client** : PWA en JavaScript natif, sans étape de compilation. Le catalogue entier est copié dans IndexedDB ; le verdict se calcule sur le téléphone en quelques millisecondes. La lecture des codes-barres passe par zxing-wasm (copie locale dans `web/vendor`), car Safari sur iPhone n'a pas l'API BarcodeDetector. Quand zxing ne lit rien, un petit lecteur EAN-13 maison (`web/js/ean.js`) prend le relais : il accepte les codes imprimés sur l'illustration sans marge claire, que zxing refuse, et ne retient une lecture que si deux images de suite la confirment.
- **Modules du client** : `app.js` (interface), `catalog.js` (verdict, recherche, état des séries, sans réseau), `sync.js` (file d'opérations et synchronisation), `store.js` (IndexedDB), `scanner.js` et `ean.js` (lecture des codes), `helpers.js` (règles sans DOM : échappement, saisies, panier, état du chargement). Tous sont importés avec le numéro de version du service worker (`?v=`), pour qu'une mise à jour ne mélange jamais deux versions.

## Démarrage en local

```sh
cargo build --release
T=target/release/tranche

$T import-xlsx "Inventaire BD.xlsx" --owner alice   # alice = identifiant Authelia
$T user-add bob Bob                                  # facultatif : propriétaire avant sa première visite, ou membre sans compte
$T refresh-series                                    # récupère les tomes des séries à la BnF (quelques minutes)
$T serve                                             # http://0.0.0.0:8080
```

En local, sans Authelia : `TRANCHE_DEV_USER=alice target/release/tranche serve` (tout visiteur est alors cet utilisateur, avec le rôle admin). Pour essayer les rôles, garder le mode `proxy` sans `TRANCHE_DEV_USER` et envoyer soi-même les en-têtes `Remote-User`, `Remote-Name` et `Remote-Groups` ; `TRANCHE_COVER_PACE=0` coupe les tâches de fond (aucun appel à la BnF).

Sur le téléphone : ouvrir l'adresse dans Safari, se connecter sur la page d'Authelia en cochant **Se souvenir de moi**, puis **Partager → Sur l'écran d'accueil**. Installée sur l'écran d'accueil, l'application garde sa copie locale ; dans un simple onglet Safari, iOS peut l'effacer au bout de quelques jours sans visite. L'application de l'écran d'accueil a ses propres cookies : on s'y connecte une fois de plus. La barre d'état y est opaque : sous une barre translucide, iOS 26 floute le haut de la page.

### Tests

```sh
cargo test              # dont des essais de bout en bout sur un vrai serveur (src/http_tests.rs) : sessions, mandataire de confiance, connexion OIDC simulée, pages partagées, en-têtes
node --test tests/js/   # moteur de recherche et état des séries sur un extrait figé (tests/js/fixtures), règles de helpers.js, syntaxe des modules, numéros de version, compatibilité avec la CSP, contrastes des couleurs (WCAG 1.4.3)
```

## Configuration

### Comptes et rôles

Trois façons de se connecter, choisies par `TRANCHE_AUTH` :

| Mode | Pour qui | Comment |
|---|---|---|
| `proxy` (défaut) | Derrière un mandataire d'authentification (Authelia en forward-auth) | Le mandataire ajoute `Remote-User`, `Remote-Name` et `Remote-Groups` ; **Tranche leur fait confiance** : le conteneur ne doit être joignable que par lui, sans port publié ; avec `TRANCHE_TRUSTED_PROXIES`, seulement s'ils viennent de son adresse |
| `local` | Une installation seule, sans fournisseur d'identité | Comptes intégrés (mot de passe Argon2id). Au premier passage, `/login` crée l'administrateur ; les autres arrivent par un lien d'invitation (Collection → Membres du foyer), valable 7 jours, une seule fois |
| `oidc` | Avec un fournisseur OpenID Connect (Authelia, Authentik, Keycloak…) | Code d'autorisation avec PKCE (S256), secret client en `client_secret_basic`, identité lue à l'endpoint userinfo après contrôle du jeton d'identité (émetteur, destinataire, même `sub`). Adresse de retour : `<TRANCHE_PUBLIC_URL>/auth/callback` |

Rôles :

- **admin** : tout, dont les membres du foyer (rôles, noms, invitations, membres sans compte) ;
- **member** : le catalogue et ses livres ;
- **lecteur** : consulter, marquer ses lectures et ses envies ; ni achat, ni ajout, ni panier, ni prêt, ni correction de fiche (son scanner ne fait que vérifier : ni Ajouter, ni Inventaire).

En mode `proxy`, le rôle suit les groupes du mandataire (`TRANCHE_ADMIN_GROUP`, défaut `admins` ; `TRANCHE_READER_GROUP`, défaut `lecteurs`). En `oidc`, le groupe admin donne le rôle admin à la connexion, et `TRANCHE_OIDC_ALLOWED_GROUPS` peut restreindre l'accès ; les autres rôles se règlent dans Tranche. Si le forward-auth reste devant et que `TRANCHE_TRUSTED_PROXIES` donne l'adresse de Traefik, chaque requête relit aussi `Remote-Groups` : un administrateur retiré du groupe admin redevient membre tout de suite, et la session est fermée si la personne n'est plus dans aucun groupe autorisé, ou si le portail connaît quelqu'un d'autre dans ce navigateur. Ces en-têtes ne font que retirer des droits : le rôle admin ne s'obtient qu'à la connexion OIDC. Sans cette variable, le rôle est relu à chaque connexion, donc au plus tard au bout de 30 jours. Chaque compte est créé à sa première connexion ; son identifiant (`preferred_username` en OIDC) sert de propriétaire (`alice`, `bob`). Un membre sans compte du même identifiant devient ce compte : ses livres et ses lectures restent les siens. Un membre du foyer sans compte (un enfant) s'ajoute depuis la Collection, ou avec `tranche user-add`. Seules les pages `/partage/…` se passent de connexion (voir Partage).

Passer d'Authelia en forward-auth à Authelia en OIDC : déclarer un client (exemple ci-dessous), mettre les variables `TRANCHE_AUTH=oidc` et `TRANCHE_OIDC_*`, garder les mêmes identifiants. Le middleware forward-auth peut rester devant (double barrière) : il doit alors laisser passer `/auth/callback` comme le reste, et `TRANCHE_TRUSTED_PROXIES` reçoit l'adresse de Traefik (fixe sur le réseau Docker) pour que le rôle suive les groupes d'Authelia à chaque requête.

```yaml
identity_providers:
  oidc:
    clients:
      - client_id: tranche
        client_name: Tranche
        client_secret: '$pbkdf2-sha512$…'          # authelia crypto hash generate
        authorization_policy: two_factor
        consent_mode: implicit
        require_pkce: true
        pkce_challenge_method: S256
        redirect_uris: ['https://tranche.example.org/auth/callback']
        scopes: [openid, profile, email, groups]
        token_endpoint_auth_method: client_secret_basic
        userinfo_signed_response_alg: none
```

Une session de Tranche (modes `local` et `oidc`) dure 30 jours au plus depuis la connexion, sans prolongation ; en OIDC, la reconnexion est silencieuse tant que la session du fournisseur vit. C'est pourquoi « Se déconnecter » (Collection), en OIDC, ne renvoie pas à la connexion : il passe par la déconnexion du fournisseur (son `end_session_endpoint`, sinon `TRANCHE_OIDC_LOGOUT_URL`), ou à défaut s'arrête sur une page « Vous êtes déconnecté » avec un bouton « Se reconnecter ». Dans tous les modes, la déconnexion efface de l'appareil le catalogue, la file d'envoi et les couvertures gardées hors ligne (la réponse porte aussi `Clear-Site-Data: "cache", "storage"`). Session expirée : le verdict, la recherche et les ajouts continuent hors ligne ; dès que le réseau revient, l'application propose **Se reconnecter** (`/api/login`, qui passe par la page de connexion et ramène à la page où l'on était) et envoie ensuite ce qui attendait : rien n'est effacé de l'appareil. Avec une session courte (inactivité de 5 minutes), cocher « Se souvenir de moi » évite de se reconnecter à chaque passage.

### Variables

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `TRANCHE_DATA` | `./data` | Base SQLite et couvertures |
| `TRANCHE_WEB` | `./web` | Fichiers de l'application |
| `TRANCHE_ADDR` | `0.0.0.0:8080` | Adresse d'écoute |
| `TRANCHE_GOOGLE_KEY` | aucune | Clé Google Books. Sans clé, Google refuse vite (erreur 429). Elle sert à compléter les fiches, à reconnaître les intégrales et à combler les tomes que la BnF ne connaît pas. Elle part dans l'en-tête `X-Goog-Api-Key`, jamais dans l'adresse ; côté Google Cloud, la restreindre à l'API Books |
| `TRANCHE_COVER_PACE` | `30` | Secondes entre deux appels à la BnF pour les couvertures. `0` coupe toutes les tâches de fond (couvertures, fiches des libraires, mise à jour des séries, notifications). La BnF bloque toute l'adresse IP, prod comprise, au-delà d'une trentaine d'appels rapprochés |
| `TRANCHE_DEV_USER` | aucune | Développement seulement : remplace Authelia. Ne jamais la définir en production |
| `TRANCHE_AUTH` | `proxy` | `proxy`, `local` ou `oidc` (voir Comptes et rôles) |
| `TRANCHE_ADMIN_GROUP` | `admins` | Groupe qui donne le rôle admin (modes `proxy` et `oidc`) |
| `TRANCHE_READER_GROUP` | `lecteurs` | Groupe qui donne le rôle lecteur (mode `proxy`) |
| `TRANCHE_OIDC_ISSUER` | aucune | Identifiant du fournisseur (sa découverte est à `/.well-known/openid-configuration`), identique au caractère près à l'`issuer` qu'il annonce, barre finale comprise (`https://auth.example.org` pour Authelia) : sinon la connexion est refusée |
| `TRANCHE_OIDC_CLIENT_ID`, `TRANCHE_OIDC_CLIENT_SECRET` | aucune | Client déclaré chez le fournisseur |
| `TRANCHE_OIDC_ALLOWED_GROUPS` | tous | Groupes autorisés, séparés par des virgules |
| `TRANCHE_OIDC_LOGOUT_URL` | aucune | Mode `oidc` : où envoyer le navigateur après « Se déconnecter », pour fermer aussi la session du fournisseur, quand sa découverte n'annonce pas d'`end_session_endpoint` (celui-ci, s'il existe, est pris d'abord). Authelia 4.39 n'en annonce pas : `https://auth.example.org/logout?rd=https://tranche.example.org/`. Sans elle, la déconnexion s'arrête sur une page « Vous êtes déconnecté » de Tranche, et la session du fournisseur reste ouverte. Une adresse qui n'est pas en http(s) empêche le démarrage |
| `TRANCHE_PUBLIC_URL` | aucune | Adresse publique de Tranche (`https://tranche.example.org`), pour l'adresse de retour OIDC |
| `TRANCHE_TRUSTED_PROXIES` | aucune | Adresses ou réseaux du mandataire de confiance (Traefik), séparés par des virgules : `172.21.7.250`, `10.0.0.0/8`. Jugé sur l'adresse source de la connexion, jamais sur un en-tête. En `oidc`, `Remote-User` et `Remote-Groups` venus de là peuvent retirer des droits à chaque requête (voir Comptes et rôles) ; en `proxy`, les en-têtes `Remote-*` venus d'ailleurs sont ignorés |
| `TRANCHE_COOKIE_SECURE` | `1` | `0` seulement pour un essai en HTTP local : les cookies (session, connexion OIDC en cours, donneur et message des pages de partage) perdent alors `Secure` et leur préfixe `__Host-` |

## Déploiement

L'installation sur le lab (clone, compose, règle Authelia, groupe LLDAP, mise à jour, sauvegarde) est décrite dans le dépôt `homelab`, `documentation/exploitation.md`, section « Tranche ». Ce que Tranche attend de son hôte :

- **HTTPS** : la caméra d'un navigateur n'est accessible qu'en HTTPS, et les comptes viennent d'Authelia ; Tranche se déploie derrière Traefik avec le middleware `authelia@docker`.
- **Aucun port publié** : en mode `proxy`, le conteneur fait confiance aux en-têtes du mandataire.
- **L'adresse de Traefik** dans `TRANCHE_TRUSTED_PROXIES`, fixe sur le réseau partagé (`ipv4_address`) : seuls ses en-têtes `Remote-*` comptent. C'est l'adresse source de la connexion qui est jugée ; elle suppose qu'aucun autre conteneur du réseau ne peut usurper celle de Traefik.
- **Un volume `/data`** pour la base, les couvertures et la clé VAPID des notifications.

```yaml
  tranche:
    build: ./tools/tranche        # clone de ce dépôt
    image: tranche:local
    volumes:
      - ./tools/tranche-data:/data
    networks: [app]               # aucun port publié
    labels:
      traefik.enable: "true"
      traefik.http.services.tranche.loadbalancer.server.port: "8080"
      traefik.http.routers.tranche.rule: "Host(`tranche.${DOMAIN}`)"
      traefik.http.routers.tranche.middlewares: "authelia@docker"
```

Puis, dans le conteneur : `tranche import-xlsx /data/inventaire.xlsx --owner alice` et `tranche refresh-series`.

Sauvegarder le volume `/data` (la base est en mode WAL : `sqlite3 tranche.db ".backup sauvegarde.db"`, ou copier `tranche.db*` service arrêté).

## Sécurité

- **Connexion.** Tout passe par Authelia (forward-auth) ou par une session : en mode `proxy`, Tranche croit les en-têtes `Remote-*`, d'où l'absence de port publié (avec `TRANCHE_TRUSTED_PROXIES`, seulement venus de Traefik) ; en modes `local` et `oidc`, la session est un cookie `__Host-tranche_session` (`HttpOnly`, `SameSite=Lax`, `Secure`, `Path=/`, sans `Domain` : une appli sœur du domaine ne peut ni le poser ni l'écraser), valable 30 jours au plus depuis la connexion, sans prolongation, dont seule l'empreinte SHA-256 est gardée en base. Une requête qui modifie doit porter `X-Requested-With` (l'application l'ajoute ; un formulaire d'un autre site ne le peut pas), et les couvertures demandent une session.
- **Passage à ces règles.** Les sessions ouvertes avant la limite de 30 jours sont ramenées à 30 jours après leur ouverture (les plus anciennes expirent : une reconnexion). L'ancien cookie `tranche_session` d'une session encore valable est accepté une fois (deux minutes de grâce pour les requêtes parties ensemble), puis remplacé par `__Host-tranche_session` : pas de reconnexion pour lui. Le cookie du donneur des pages d'envies, lui, n'est pas repris sous son nouveau nom : un prénom donné avant ce changement est à redonner une fois, et ce navigateur ne reconnaît plus comme siennes les réservations faites sous l'ancien.
- **Rôle et portail.** En `oidc`, avec `TRANCHE_TRUSTED_PROXIES`, chaque requête confronte la session à ce que transmet le forward-auth : un admin retiré du groupe admin redevient membre aussitôt (en base aussi) ; plus dans aucun groupe autorisé, ou une autre personne connectée au portail dans ce navigateur : session fermée. Les en-têtes ne donnent jamais de droits, même venus de Traefik : un routeur sans forward-auth ou une adresse usurpée ne pourraient que les retirer. À la connexion OIDC, si le portail connaît une autre personne que le fournisseur, la connexion est refusée.
- **Connexion OIDC.** Code d'autorisation avec PKCE (S256). L'état (`state`) est gardé en base et dans un cookie `__Host-tranche_oidc` (10 minutes) du navigateur qui a commencé la connexion : le retour du fournisseur n'est accepté que dans celui-ci, si bien qu'un `code` et un `state` valides ouverts dans le navigateur d'un autre n'y ouvrent pas de session (CSRF de connexion). Les métadonnées de découverte doivent annoncer exactement l'`issuer` configuré (OpenID Connect Discovery § 4.3) ; le jeton d'identité reçu avec le jeton d'accès doit venir de cet `issuer` (`iss`), être destiné à Tranche (`aud`, et `azp` s'il est là) et désigner la même personne que userinfo (`sub`) (OpenID Connect Core § 3.1.3.7 et § 5.3.2). Sinon, pas de session : la page dit que la connexion au fournisseur est mal réglée, le détail technique reste dans le journal. Sa signature n'est pas vérifiée : il arrive directement du fournisseur, en TLS, ce que la norme admet à la place (§ 3.1.3.7, point 6).
- **En-têtes.** CSP stricte sur toutes les réponses : scripts du site seulement, sans script en ligne ni `eval` (`'wasm-unsafe-eval'` pour compiler le lecteur zxing) ; la feuille de style du site (attributs `style` permis pour les proportions des couvertures et les barres des statistiques, pas de balise `<style>`) ; images du site et des sources de couvertures (Place des Libraires, Open Library et archive.org, Google Livres, BnF) ; `connect-src 'self'`, `object-src 'none'`, `base-uri 'none'`, `form-action 'self'`, `frame-ancestors 'none'`. Les pages du serveur (connexion, partage) n'ont aucun script et n'autorisent que leur propre style, par son empreinte SHA-256. S'y ajoutent `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy` (`same-origin`, `no-referrer` sur les pages partagées, doublé d'une balise `<meta name="referrer" content="no-referrer">` qui l'emporte pour la page si un mandataire remplace l'en-tête, et de `rel="noreferrer"` sur leurs liens sortants), `Permissions-Policy` (caméra pour le site seul) et `Cross-Origin-Opener-Policy: same-origin`. `tests/js/csp.test.mjs` vérifie que l'application reste compatible.
- **Cache.** La synchronisation (`/api/sync`) et les exports du serveur (`/api/export.json`, `/api/export.csv` : pour un script ou une sauvegarde ; l'application, elle, exporte depuis l'appareil), qui portent tout le catalogue du foyer, répondent avec `Cache-Control: no-store`, refus compris : ni le navigateur ni un intermédiaire n'en gardent de copie. Les pages de connexion et de partage aussi. Dans les deux exports CSV (serveur et application), une cellule qui commencerait par `=`, `+`, `-`, `@`, une tabulation ou un retour chariot est préfixée d'une apostrophe : un tableur n'y voit jamais une formule. La copie locale de l'application (IndexedDB) et les couvertures gardées hors ligne, elles, sont voulues pour le hors-ligne, et s'effacent à la déconnexion.
- **Rôles.** Le serveur vérifie chaque opération selon le rôle (voir Comptes et rôles) : un lecteur ne peut modifier que ses lectures, ses envies (et en partager la liste) et le journal des scans ; l'interface ne lui propose ni panier, ni ajout, ni correction.
- **Pages de partage.** Seules pages de contenu ouvertes sans connexion : `/partage/<jeton>` (24 octets tirés au hasard), en lecture seule, sauf les formulaires de cadeaux d'une page d'envies. Ni propriétaires ni prix payés ; seules les couvertures affichées sont servies. La personne qui reçoit, connectée à Tranche dans ce navigateur, ne voit pas les réservations de ses envies et ne peut ni réserver ni annuler (voir Cadeaux). Dans Authelia, la règle `bypass` se limite à ces adresses (voir Partage). Le prénom et la clé du donneur (un an) et le message qui suit un formulaire (une minute, lu sur sa seule page) sont dans les cookies `__Host-tranche_don` et `__Host-tranche_msg` (`HttpOnly`, `SameSite=Lax`, `Secure`, `Path=/`, sans `Domain`) : comme pour la session, une appli sœur du domaine ne peut ni les poser ni les écraser.
- **Notifications.** Le serveur ne contacte que les services de push des navigateurs : `fcm.googleapis.com` (Chrome et navigateurs dérivés), `updates.push.services.mozilla.com` (Firefox), `*.push.apple.com` (Safari, macOS et iOS) et `*.notify.windows.com` (Edge, service WNS), en HTTPS sur le port par défaut, jamais vers une adresse IP. Un autre abonnement est refusé (400). « Envoyer un essai » ne renvoie que des nombres (envoyés, échecs) ; le détail reste dans le journal. On ne retire que ses propres appareils.
- **Données venues d'ailleurs.** Ce qui vient de la BnF, de Google Books, d'Open Library, des libraires ou de Wikidata est échappé à l'affichage (`h()`), et le texte des fiches des libraires perd ses chevrons. Une couverture choisie à la main ne se télécharge que depuis les hôtes des sources connues, en HTTPS.
- **Secrets et erreurs.** La clé Google part dans un en-tête, jamais dans une adresse. Une erreur réseau arrive au client comme une phrase en français (« service en ligne injoignable »), sans l'adresse appelée ; le journal garde la cause technique ; pour Google, sans l'adresse non plus. La clé VAPID (`/data/vapid.key`) est lisible par le seul compte du serveur.
- **Saisies.** Une fiche corrigée à la main est vérifiée par l'application et par le serveur (voir Corrections).

## Fonctionnement

**Verdicts** (calculés sur le téléphone, sans réseau) :

| Verdict | Couleur | Cas |
| --- | --- | --- |
| Déjà possédé | vert | Cette édition est dans la bibliothèque |
| Déjà possédé, autre édition | vert-bleu | Le tome est possédé sous un autre ISBN (réédition), ou il vient de l'inventaire importé sans code-barre : « C'est bien le mien » associe alors l'ISBN |
| Il vous manque ce tome | orange | Tome connu d'une série, pas possédé |
| Inconnu | gris | Cherché en ligne si possible ; sinon le scan est envoyé plus tard et résolu par le serveur. Un EAN-13 qui n'est pas un ISBN (livre offert, édition de club) s'ajoute à la main |

Sans code-barre lisible, l'ISBN se tape au clavier, sur téléphone comme sur ordinateur. Le journal des scans (Collection) garde ce qui a été scanné, quand, et la fiche obtenue. Sur un appareil neuf, tant que le catalogue n'est pas téléchargé, la recherche l'annonce (« Téléchargement du catalogue… ») et répond dès qu'il arrive ; un code scanné entre-temps est à scanner de nouveau, plutôt qu'un faux « inconnu ».

Chaque verdict a son propre son : iOS ne permet pas la vibration depuis le web.

**Séries.** La BnF n'a pas d'index « tomes de cette série » : `refresh-series` cherche le nom de la série dans le catalogue, restreint aux éditeurs déjà connus de la série et au français, et garde les notices dont la zone 461 porte ce nom. Chaque notice devient une édition liée au tome, rééditions comprises. C'est ce qui permet de reconnaître hors ligne un livre importé sans ISBN, et de signaler un tome manquant. Les intégrales (« 1-3 ») et variantes (« 29 bis ») sont hors numérotation. La BnF ne numérote pas toujours un tome (édition originale sans numéro, réédition dans une autre collection) : `refresh-series` complète alors d'après Wikidata (« partie de la série » avec un numéro), qui ne fournit que le numéro, le titre et l'année. Un livre scanné sans numéro de tome se range au tome qui porte son titre, s'il est seul à le porter. `tranche wikidata` fait ce complément pour toutes les séries sans appeler la BnF.

Règles générales appliquées à toutes les séries (au démarrage du serveur et après chaque mise à jour) :

- **Intégrales.** Une notice « 1-3 » (coffret, intégrale) est rangée sur les tomes 1 à 3. Une intégrale que la BnF numérote comme un tome est reconnue par son titre chez Google Books, ou parce qu'elle porte le nom de la série et fait au moins 1,8 fois le plus gros tome. Un livre au nom de la série, aussi épais que tous ses tomes réunis, est l'intégrale de la série. « 3 vol. » est un coffret, pas un livre de 3 pages.
- **Le titre l'emporte sur le numéro** quand la BnF suit un autre découpage que la série (six volumes pour trois tomes, réédition numérotée à part), seulement sans ambiguïté : un seul tome porte ce titre, ce n'est ni le nom de la série ni une partie du titre d'un autre tome (diptyques).
- **Tomes manquants à la BnF.** Les trous de numérotation des séries suivies sont cherchés tome par tome chez Google Books : ISBN français, même éditeur, numéro dans le titre.
- **Premier tome sans numéro.** Dans une série qui commence au T.2, le seul livre sans numéro paru avant le T.2 est le T.1.
- **Titres.** Une mention de genre (« roman », « récit », « nouvelles »…) n'est jamais un titre ; une série sans tome numéroté dont le seul livre porte son nom en fait son T.1.
- **Types.** La mention « ill. » de la BnF marque aussi les romans à cartes et les manga : un type seulement deviné est revu d'après la fiche des libraires. Collection « Shônen », « Seinen »… ou résumé qui dit « manga » : manga ; collection de comics (Contrebande, Marvel) : comics ; collection ou résumé « BD », « roman graphique », ou grand format (21 cm et plus) d'un éditeur de BD : BD ; collection de photographie : livre photo ; guide, santé, vie pratique, jeux : guide ; roman, polar, thriller : roman ; très grand format épais (28 cm, 120 pages) : beau livre ; essai ou document : autre. Ensuite, dans une série, un type sûr (donné par une source ou corrigé à la main) vaut pour les tomes devinés quand il domine ; sinon la majorité des livres possédés décide. Collection → À faire signale les séries dont les livres ont encore des types différents. « Jeunesse » est deviné pour un livre illustré d'au plus 80 pages d'un éditeur jeunesse, ou pour un public jeunesse selon la BnF.
- **Collections d'éditeur** (poches, « … poche », numéros au-delà de 500) : ce ne sont pas des séries.
- **Type inconnu.** Un livre sans type renseigné (fiche venue d'ailleurs que la BnF) prend celui de sa série.

Le serveur passe en tâche de fond les séries jamais mises à jour, puis chaque série suivie tous les 30 jours ; un tome découvert ainsi alimente l'alerte « nouveau tome ».

**Synchronisation.** Le téléphone envoie des opérations idempotentes (`/api/ops`, chacune avec son `op_id`) puis reçoit tout ce qui a changé depuis sa dernière synchronisation (`/api/sync?since=`). Rien n'est effacé : les suppressions sont marquées (`deleted_at`). Les champs corrigés à la main sont verrouillés contre les mises à jour automatiques. Un ajout garde le même identifiant d'exemplaire et d'opération tant que son verdict est affiché : un double clic ou un renvoi ne crée pas de second exemplaire. Une opération refusée par le serveur (rôle, saisie) est retirée de la file et signalée ; l'appareil reprend l'état du serveur, panier compris.

**Couvertures.** Cherchées par ISBN chez Place des Libraires, puis Open Library, puis à la BnF (ARK de la notice), réduites à 480 px. Le serveur les récupère seul, une toutes les `TRANCHE_COVER_PACE` secondes, livres possédés d'abord, avec une heure de pause au premier refus. Un livre sans couverture montre celle d'une autre édition du même tome, signalée comme telle. Un poche réimprimé garde son ISBN et change de couverture : « Changer la couverture » (menu Gérer de la fiche) montre côte à côte celles des sources, ou prend une photo ; le choix est verrouillé. `refresh-series` renseigne l'adresse des couvertures sans appel supplémentaire ; `fetch-covers` force un passage (même rythme). Un fichier `covers/<isbn>.jpg` déjà présent est repris tel quel.

**Corrections.** « Corriger la fiche » (menu Gérer) modifie titre, sous-titre, éditeur, parution, type, pages et prix éditeur ; le champ corrigé n'est plus écrasé par les sources. L'application et le serveur appliquent les mêmes règles : titre non vide, textes de 300 caractères au plus, parution en année ou en date (`2004`, `2004-03-15`), pages entières de 1 à 5 000, prix de 0 à 5 000 €. Une valeur laissée telle quelle n'est pas revérifiée (une date venue d'une source peut avoir une autre forme) ; un champ vidé efface la valeur. Le prix d'achat (ajout), le prix payé et la cote de revente (exemplaire) suivent la même règle de montant, dans l'application comme sur le serveur : de 0 à 5 000 €, « 14,95 » ou « 1 499,00 », ni signe ni exposant.

**Lu.** Chaque personne marque ses lectures ; « Lu par… » (menu Gérer de la fiche) marque celles d'un autre membre du foyer, un enfant par exemple. Un album lu dans son intégrale l'est aussi. Une série entièrement lue dont un nouveau tome paraît remonte en tête de la Bibliothèque.

**Notifications.** Collection → Notifications abonne l'appareil (Web Push ; sur iPhone, l'application doit être sur l'écran d'accueil). Le serveur annonce chaque nouveau tome une fois par personne, quand elle a lu tous ses tomes de la série. Le message est chiffré selon la RFC 8291 et signé selon la RFC 8292 (VAPID) ; la clé du serveur est créée au premier lancement dans `/data/vapid.key`. Seuls les services de push des navigateurs sont acceptés comme adresse d'abonnement (voir Sécurité).

**Tomes annoncés.** Aucune source fiable ne donne les sorties à venir : « Ajouter un tome annoncé… » (page de la série) prend le numéro, le titre et la date ; le tome est « à paraître » jusqu'à cette date, puis déclenche l'alerte.

**Valeurs.** Valeur à neuf au prix éditeur (à défaut le prix actuel en librairie), par personne et par type ; chaque ligne se détaille dans l'autre dimension, avec le prix moyen des livres dont le prix est connu.

**Prêts.** « Prêter… » (menu Gérer de la fiche) : à qui, et une date de retour facultative. La fiche, les cartes (« Prêté ») et le filtre « Prêtés » le montrent ; la Collection liste les prêts, retards en tête. Le lendemain de la date prévue, le propriétaire reçoit un rappel par notification.

**Envies.** « Envie » sur la fiche d'un livre qu'on n'a pas, « Envie de… » pour un autre membre du foyer. Les envies, par personne, sont en tête d'À acheter ; « Envoyer la liste » les partage en texte (titre, série, éditeur, EAN, prix). Une envie disparaît quand le livre arrive.

**Partage.** « Partager la fiche… », « Partager la série… » (menus Gérer) et « Lien » sur une liste d'envies créent une page en lecture seule à `/partage/<jeton>` (24 octets tirés au hasard), ouverte sans connexion : la fiche d'un livre, une série avec les tomes qu'on a et ceux qui manquent, ou les envies encore à combler. Ni propriétaires ni prix payés ; seules les couvertures affichées sont servies. Un lien par objet, qu'on peut retirer. Derrière Authelia, il faut une règle `bypass` limitée à ces adresses, avant la règle de Tranche :

```yaml
    - domain: tranche.example.com
      policy: bypass
      resources:
      - '^/partage/[A-Za-z0-9_-]{32}(/c/[A-Za-z0-9._-]+)?$'
```

**Cadeaux.** Sur une page d'envies partagée, qui veut offrir donne son prénom (gardé dans un cookie de son navigateur, sans compte) : il voit ce que d'autres ont déjà réservé, réserve (« Je l'offre ») ou annule ses réservations. La personne qui reçoit ne voit rien dans l'appli ; sur la page, si elle est connectée à Tranche dans ce navigateur, ses envies ne montrent ni réservation ni bouton, et « Je l'offre » ou « Annuler » sur ses envies lui sont refusés, avec son lien comme avec celui de la famille, même après avoir donné un prénom. Les autres membres du foyer voient « Réservé par … » sur ses envies. La page s'ouvre sans compte (le lien fait foi) : dans un navigateur où elle n'est pas connectée (fenêtre privée, ou Safari quand l'appli est installée sur l'écran d'accueil d'un iPhone, qui a ses propres cookies), rien ne la distingue d'un donneur. La surprise est protégée au mieux, pas garantie. « Lien des envies de la famille » (À acheter → Envies) fait une seule page pour tout le foyer. Chaque envie montre la note de la personne (« en poche de préférence »), un lien libraire et le code-barre ; « L'ont-ils déjà ? » vérifie un code-barre en librairie (déjà là, autre édition du tome, dans les envies). Ces formulaires passent par la même adresse `/partage/<jeton>` (POST) : la règle `bypass` d'Authelia les couvre.

**En magasin.** Chaque tome à acheter a deux cases : le panier (commun au foyer et synchronisé : ce que l'un coche, l'autre le voit) et un cœur pour l'ajouter à ses envies (mise à jour toutes les 20 s tant que « À acheter » est ouvert). « Prochains » montre une ligne par série, « Sautés » les tomes manquants au milieu d'une série ; « Copier la liste » copie ce qui est affiché (vue, recherche, pour moi ou le foyer). Au scan d'un tome manquant, Tranche signale l'intégrale qui le contient avec d'autres tomes manquants. Le panier n'est pas proposé à un lecteur.

**Lecture.** Sur la fiche, à côté de « Marquer lu » : « En cours » et « À lire » (pour soi). Un livre lu montre sa date, qu'on peut changer (« lu cet été », saisi plus tard). « Lu jusqu'ici » (Gérer) marque d'un coup les tomes précédents de la série, dans l'édition qu'a le foyer. L'accueil commence par « Continuer » : ce qu'on lit, puis dans chaque série commencée le tome suivant le dernier lu s'il est dans la bibliothèque, enfin ce qu'on a mis à lire. Le filtre « Lecture » ajoute En cours, À lire et « Lus en <année> ». Les tomes lus portent une coche sur la carte de la série. Un livre lu qui n'est pas au foyer (emprunté, de la bibliothèque) se note « Je l'ai lu » au scan, sur sa fiche ou dans la recherche en ligne, avec sa provenance (« Bibliothèque », « Prêté par Marc ») et sa date, ou « je ne sais plus ». Il n'entre pas dans la bibliothèque : il se retrouve avec le filtre « Lus, pas à nous », et s'il est scanné en librairie, mis au panier ou en envie, Tranche rappelle « Déjà lu · Bibliothèque » pour qu'un achat se fasse en connaissance de cause.

**Premiers pas.** Une bibliothèque vide montre comment démarrer (Inventaire, ajout sans code-barre). Les propositions arrivent au bon moment, une fois chacune : installer l'appli au deuxième passage quand la bibliothèque compte déjà, être prévenu du prochain tome quand on vient de finir une série, garder les données de l'appareil (`navigator.storage.persist`). Une invitation attend qu'aucun autre message ne soit affiché, et ne remplace jamais un « Annuler » ; un message reste tant qu'on le survole ou qu'il a le focus. Une nouvelle version de l'application s'annonce dès son installation par un bandeau en haut, qui reste jusqu'à « Recharger » (ou « Plus tard »). Deux membres de même initiale ont deux lettres dans leur pastille (« Ad », « Al ») ; les siennes portent un anneau. Sur écran tactile, les boutons font au moins 44 px.

**Livre sans code-barre.** Dans « Chercher un livre », « Lire une photo » envoie une photo de la couverture ou de la tranche ; le serveur en lit le texte avec Tesseract (droit, puis tourné d'un quart de tour dans les deux sens pour une tranche) et la recherche le prend, dans le catalogue puis en ligne (Google Books). Un résultat s'ajoute comme un scan.

**Recherche.** Titre, série et numéro (« largo 23 », « astérix t8 »), auteur, même approché, ou ISBN avec ou sans tirets ; sans accents ni majuscules, ligatures et lettres nordiques ou d'Europe centrale comprises (« oeuvre » trouve « Œuvre », « nesbo » trouve « Nesbø », « indridason » trouve « Indriðason »).

**Statistiques.** Éditeurs, auteurs, décennies de parution, livres ajoutés et lectures par mois, dans la Collection. La cote de revente se saisit par exemplaire (aucune source fiable) et s'additionne dans les valeurs.

**Univers.** Plusieurs séries d'un même monde (Descender et Ascender, le monde de Troy) se rangent ensemble : champ « Univers » de la page série, ou `tranche universe "Monde de Troy" "Lanfeust de Troy" "Trolls de Troy"`. La bibliothèque les montre comme une collection.

**Diagnostic** : `tranche bnf-search Thorgal --publisher lombard` affiche les notices BnF telles que Tranche les comprend.
