# Tranche

Le catalogue de la bibliothèque du foyer. Il répond en magasin, même sans réseau, à « est-ce qu'on l'a déjà ? » et « quel est le prochain tome qui nous manque ? ».

<p align="center">
  <img src="docs/captures/mobile-bibliotheque.webp" width="190" alt="Bibliothèque rangée en étagères par série">
  <img src="docs/captures/mobile-recherche.webp" width="190" alt="Recherche : « Vous l'avez », avec le propriétaire">
  <img src="docs/captures/mobile-serie.webp" width="190" alt="Série : tomes possédés, en intégrale et manquants">
  <img src="docs/captures/mobile-acheter.webp" width="190" alt="À acheter : albums manquants et budget par série">
  <img src="docs/captures/mobile-collection.webp" width="190" alt="Collection : valeur à neuf par personne et par type">
</p>

<p align="center">
  <img src="docs/captures/bureau-serie.webp" width="780" alt="Page d'une série sur ordinateur">
  <img src="docs/captures/bureau-bibliotheque.webp" width="780" alt="Bibliothèque sur ordinateur : étagères par série et filtres">
</p>

Ce qu'il sait faire :

- **Scanner** le code-barre au dos d'un album, un par un ou en rafale devant l'étagère, même hors ligne.
- **Répondre tout de suite** : vous l'avez, vous l'avez dans une autre édition, ou il vous manque.
- **Suivre les séries** : tomes possédés, rangés dans une intégrale, manquants ou à paraître, d'après la BnF.
- **Préparer les achats** : liste des albums manquants par série, avec le prix neuf actuel et un budget ; un panier, intégrales comprises.
- **Partager une bibliothèque** à plusieurs, chaque livre ayant son propriétaire, y compris des membres du foyer sans compte (les enfants).
- **Marquer les livres lus**, par personne (« Lu par… » pour les enfants), et signaler « le nouveau tome de ta série est sorti » quand toute la série est lue, dans la Bibliothèque et en notification.
- **Noter les tomes annoncés**, à paraître jusqu'à leur date de sortie.
- **Collectionner en intégrales** : une série peut attendre l'intégrale suivante plutôt que les albums à l'unité.
- **Estimer la valeur** de la collection à neuf, par personne et par type, avec les prix moyens.
- **Choisir la couverture** de son édition parmi les sources, ou la prendre en photo.
- **Prêter un livre** : à qui, retour prévu, rappel en cas de retard.
- **Noter ses envies** (et celles des enfants) et les partager pour les cadeaux.
- **Partager une fiche, une série ou une liste d'envies** par un lien public en lecture seule.
- **Retrouver un livre sans code-barre** en photographiant sa couverture ou sa tranche.
- **Voir des statistiques** : éditeurs, auteurs, années de parution, ajouts et lectures par mois.

Les captures viennent d'une copie de démonstration, les noms des propriétaires y sont fictifs.

## Technique

- **Serveur** : Rust (Axum, SQLite). Il sert l'API et l'application, résout les ISBN (BnF, Google Books, Open Library), garde les couvertures, lit le texte des photos (Tesseract, installé dans l'image) et envoie les notifications.
- **Client** : PWA en JavaScript natif, sans étape de compilation. Le catalogue entier est copié dans IndexedDB ; le verdict se calcule sur le téléphone en quelques millisecondes. La lecture des codes-barres passe par zxing-wasm (copie locale dans `web/vendor`), car Safari sur iPhone n'a pas l'API BarcodeDetector. Quand zxing ne lit rien, un petit lecteur EAN-13 maison (`web/js/ean.js`) prend le relais : il accepte les codes imprimés sur l'illustration sans marge claire, que zxing refuse, et ne retient une lecture que si deux images de suite la confirment.

## Démarrage

```sh
cargo build --release
T=target/release/tranche

$T import-xlsx "Inventaire BD.xlsx" --owner alice   # alice = identifiant Authelia
$T user-add bob Bob                                  # facultatif : propriétaire avant sa première visite, ou membre sans compte
$T refresh-series                                    # récupère les tomes des séries à la BnF (quelques minutes)
$T serve                                             # http://0.0.0.0:8080
```

En local, sans Authelia : `TRANCHE_DEV_USER=alice target/release/tranche serve` (tout visiteur est alors cet utilisateur).

Sur le téléphone : ouvrir l'adresse dans Safari, se connecter sur la page d'Authelia en cochant **Se souvenir de moi**, puis **Partager → Sur l'écran d'accueil**. Installée sur l'écran d'accueil, l'application garde sa copie locale ; dans un simple onglet Safari, iOS peut l'effacer au bout de quelques jours sans visite. L'application de l'écran d'accueil a ses propres cookies : on s'y connecte une fois de plus. La barre d'état y est opaque : sous une barre translucide, iOS 26 floute le haut de la page.

### Comptes et rôles

Trois façons de se connecter, choisies par `TRANCHE_AUTH` :

| Mode | Pour qui | Comment |
|---|---|---|
| `proxy` (défaut) | Derrière un mandataire d'authentification (Authelia en forward-auth) | Le mandataire ajoute `Remote-User`, `Remote-Name` et `Remote-Groups` ; **Tranche leur fait confiance** : le conteneur ne doit être joignable que par lui, sans port publié |
| `local` | Une installation seule, sans fournisseur d'identité | Comptes intégrés (mot de passe Argon2id). Au premier passage, `/login` crée l'administrateur ; les autres arrivent par un lien d'invitation (Collection → Membres du foyer), valable 7 jours, une seule fois |
| `oidc` | Avec un fournisseur OpenID Connect (Authelia, Authentik, Keycloak…) | Code d'autorisation avec PKCE (S256), secret client en `client_secret_basic`, identité lue à l'endpoint userinfo. Adresse de retour : `<TRANCHE_PUBLIC_URL>/auth/callback` |

Dans les modes `local` et `oidc`, la session est un cookie `HttpOnly`, `SameSite=Lax`, `Secure`, valable 90 jours et prolongé à l'usage ; seule son empreinte SHA-256 est gardée en base. Une requête qui modifie doit porter `X-Requested-With` (l'application l'ajoute ; un formulaire d'un autre site ne le peut pas), et les couvertures demandent une session.

Rôles :

- **admin** : tout, dont les membres du foyer (rôles, noms, invitations, membres sans compte) ;
- **member** : le catalogue et ses livres ;
- **lecteur** : consulter, marquer ses lectures et ses envies ; ni achat, ni prêt, ni correction de fiche.

En mode `proxy`, le rôle suit les groupes du mandataire (`TRANCHE_ADMIN_GROUP`, défaut `admins` ; `TRANCHE_READER_GROUP`, défaut `lecteurs`). En `oidc`, le groupe admin donne le rôle admin, et `TRANCHE_OIDC_ALLOWED_GROUPS` peut restreindre l'accès ; les autres rôles se règlent dans Tranche. Chaque compte est créé à sa première connexion ; son identifiant (`preferred_username` en OIDC) sert de propriétaire (`alice`, `bob`). Un membre sans compte du même identifiant devient ce compte : ses livres et ses lectures restent les siens. Un membre du foyer sans compte (un enfant) s'ajoute depuis la Collection, ou avec `tranche user-add`. Seules les pages `/partage/…` se passent de connexion (voir Partage).

Passer d'Authelia en forward-auth à Authelia en OIDC : déclarer un client (exemple ci-dessous), mettre les variables `TRANCHE_AUTH=oidc` et `TRANCHE_OIDC_*`, garder les mêmes identifiants. Le middleware forward-auth peut rester devant (double barrière) : il doit alors laisser passer `/auth/callback` comme le reste.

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

Session expirée : le verdict, la recherche et les ajouts continuent hors ligne ; l'application propose **Se reconnecter** (`/api/login`, qui passe par la page de connexion et revient à l'accueil) et envoie ensuite ce qui attendait. Avec une session courte (inactivité de 5 minutes), cocher « Se souvenir de moi » évite de se reconnecter à chaque passage.

### Variables

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `TRANCHE_DATA` | `./data` | Base SQLite et couvertures |
| `TRANCHE_WEB` | `./web` | Fichiers de l'application |
| `TRANCHE_ADDR` | `0.0.0.0:8080` | Adresse d'écoute |
| `TRANCHE_GOOGLE_KEY` | aucune | Clé Google Books. Sans clé, Google refuse vite (erreur 429). Elle sert à compléter les fiches, à reconnaître les intégrales et à combler les tomes que la BnF ne connaît pas |
| `TRANCHE_COVER_PACE` | `30` | Secondes entre deux appels à la BnF pour les couvertures. `0` coupe toutes les tâches de fond (couvertures, fiches des libraires, mise à jour des séries). La BnF bloque toute l'adresse IP, prod comprise, au-delà d'une trentaine d'appels rapprochés |
| `TRANCHE_DEV_USER` | aucune | Développement seulement : remplace Authelia. Ne jamais la définir en production |
| `TRANCHE_AUTH` | `proxy` | `proxy`, `local` ou `oidc` (voir Comptes et rôles) |
| `TRANCHE_ADMIN_GROUP` | `admins` | Groupe qui donne le rôle admin (modes `proxy` et `oidc`) |
| `TRANCHE_READER_GROUP` | `lecteurs` | Groupe qui donne le rôle lecteur (mode `proxy`) |
| `TRANCHE_OIDC_ISSUER` | aucune | Adresse du fournisseur (sa découverte est à `/.well-known/openid-configuration`) |
| `TRANCHE_OIDC_CLIENT_ID`, `TRANCHE_OIDC_CLIENT_SECRET` | aucune | Client déclaré chez le fournisseur |
| `TRANCHE_OIDC_ALLOWED_GROUPS` | tous | Groupes autorisés, séparés par des virgules |
| `TRANCHE_PUBLIC_URL` | aucune | Adresse publique de Tranche (`https://tranche.example.org`), pour l'adresse de retour OIDC |
| `TRANCHE_COOKIE_SECURE` | `1` | `0` seulement pour un essai en HTTP local |

### Déploiement

La caméra d'un navigateur n'est accessible qu'en **HTTPS**, et les comptes viennent d'Authelia : Tranche se déploie derrière Traefik avec le middleware `authelia@docker`, comme les autres services du lab.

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

## Fonctionnement

**Verdicts** (calculés sur le téléphone, sans réseau) :

| Verdict | Couleur | Cas |
| --- | --- | --- |
| Déjà possédé | vert | Cette édition est dans la bibliothèque |
| Déjà possédé, autre édition | vert-bleu | Le tome est possédé sous un autre ISBN (réédition), ou il vient de l'inventaire importé sans code-barre : « C'est bien le mien » associe alors l'ISBN |
| Il vous manque ce tome | orange | Tome connu d'une série, pas possédé |
| Inconnu | gris | Cherché en ligne si possible ; sinon le scan est envoyé plus tard et résolu par le serveur. Un EAN-13 qui n'est pas un ISBN (livre offert, édition de club) s'ajoute à la main |

Sans code-barre lisible, l'ISBN se tape au clavier, sur téléphone comme sur ordinateur. Le journal des scans (Collection) garde ce qui a été scanné, quand, et la fiche obtenue.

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

**Synchronisation.** Le téléphone envoie des opérations idempotentes (`/api/ops`, chacune avec son `op_id`) puis reçoit tout ce qui a changé depuis sa dernière synchronisation (`/api/sync?since=`). Rien n'est effacé : les suppressions sont marquées (`deleted_at`). Les champs corrigés à la main sont verrouillés contre les mises à jour automatiques.

**Couvertures.** Cherchées par ISBN chez Place des Libraires, puis Open Library, puis à la BnF (ARK de la notice), réduites à 480 px. Le serveur les récupère seul, une toutes les `TRANCHE_COVER_PACE` secondes, livres possédés d'abord, avec une heure de pause au premier refus. Un livre sans couverture montre celle d'une autre édition du même tome, signalée comme telle. Un poche réimprimé garde son ISBN et change de couverture : « Changer la couverture » (menu Gérer de la fiche) montre côte à côte celles des sources, ou prend une photo ; le choix est verrouillé. `refresh-series` renseigne l'adresse des couvertures sans appel supplémentaire ; `fetch-covers` force un passage (même rythme). Un fichier `covers/<isbn>.jpg` déjà présent est repris tel quel.

**Lu.** Chaque personne marque ses lectures ; « Lu par… » (menu Gérer de la fiche) marque celles d'un autre membre du foyer, un enfant par exemple. Un album lu dans son intégrale l'est aussi. Une série entièrement lue dont un nouveau tome paraît remonte en tête de la Bibliothèque.

**Notifications.** Collection → Notifications abonne l'appareil (Web Push ; sur iPhone, l'application doit être sur l'écran d'accueil). Le serveur annonce chaque nouveau tome une fois par personne, quand elle a lu tous ses tomes de la série. Le message est chiffré selon la RFC 8291 et signé selon la RFC 8292 (VAPID) ; la clé du serveur est créée au premier lancement dans `/data/vapid.key`.

**Tomes annoncés.** Aucune source fiable ne donne les sorties à venir : « Ajouter un tome annoncé… » (page de la série) prend le numéro, le titre et la date ; le tome est « à paraître » jusqu'à cette date, puis déclenche l'alerte.

**Valeurs.** Valeur à neuf au prix éditeur (à défaut le prix actuel en librairie), par personne et par type ; chaque ligne se détaille dans l'autre dimension, avec le prix moyen des livres dont le prix est connu.

**Prêts.** « Prêter… » (menu Gérer de la fiche) : à qui, et une date de retour facultative. La fiche, les cartes (« Prêté ») et le filtre « Prêtés » le montrent ; la Collection liste les prêts, retards en tête. Le lendemain de la date prévue, le propriétaire reçoit un rappel par notification.

**Envies.** « Envie » sur la fiche d'un livre qu'on n'a pas, « Envie de… » pour un autre membre du foyer. Les envies, par personne, sont en tête d'À acheter ; « Envoyer la liste » les partage en texte (titre, série, éditeur, EAN, prix). Une envie disparaît quand le livre arrive.

**Partage.** « Partager la fiche… », « Partager la série… » (menus Gérer) et « Lien » sur une liste d'envies créent une page en lecture seule à `/partage/<jeton>` (24 octets tirés au hasard), ouverte sans connexion : la fiche d'un livre, une série avec les tomes qu'on a et ceux qui manquent, ou les envies encore à combler. Ni propriétaires ni prix payés ; seules les couvertures affichées sont servies. Un lien par objet, qu'on peut retirer. Derrière Authelia, il faut une règle `bypass` limitée à ces adresses, avant la règle de Tranche :

**Cadeaux.** Sur une page d'envies partagée, qui veut offrir donne son prénom (gardé dans un cookie de son navigateur, sans compte) : il voit ce que d'autres ont déjà réservé, réserve (« Je l'offre ») ou annule ses réservations. La personne qui reçoit ne voit rien, ni sur la page ni dans l'appli ; les autres membres du foyer voient « Réservé par … » sur ses envies. « Lien des envies de la famille » (À acheter → Envies) fait une seule page pour tout le foyer. Chaque envie montre la note de la personne (« en poche de préférence »), un lien libraire et le code-barre ; « L'ont-ils déjà ? » vérifie un code-barre en librairie (déjà là, autre édition du tome, dans les envies). Ces formulaires passent par la même adresse `/partage/<jeton>` (POST) : la règle `bypass` d'Authelia les couvre.

**En magasin.** Chaque tome à acheter a deux cases : le panier (commun au foyer et synchronisé : ce que l'un coche, l'autre le voit) et un cœur pour l'ajouter à ses envies (mise à jour toutes les 20 s tant que « À acheter » est ouvert). « Prochains » montre une ligne par série, « Sautés » les tomes manquants au milieu d'une série ; « Copier la liste » copie ce qui est affiché (vue, recherche, pour moi ou le foyer). Au scan d'un tome manquant, Tranche signale l'intégrale qui le contient avec d'autres tomes manquants.

**Lecture.** Sur la fiche, à côté de « Marquer lu » : « En cours » et « À lire » (pour soi). Un livre lu montre sa date, qu'on peut changer (« lu cet été », saisi plus tard). « Lu jusqu'ici » (Gérer) marque d'un coup les tomes précédents de la série, dans l'édition qu'a le foyer. L'accueil commence par « Continuer » : ce qu'on lit, puis dans chaque série commencée le tome suivant le dernier lu s'il est dans la bibliothèque, enfin ce qu'on a mis à lire. Le filtre « Lecture » ajoute En cours, À lire et « Lus en <année> ». Les tomes lus portent une coche sur la carte de la série. Un livre lu qui n'est pas au foyer (emprunté, de la bibliothèque) se note « Je l'ai lu » au scan, sur sa fiche ou dans la recherche en ligne, avec sa provenance (« Bibliothèque », « Prêté par Marc ») et sa date, ou « je ne sais plus ». Il n'entre pas dans la bibliothèque : il se retrouve avec le filtre « Lus, pas à nous », et s'il est scanné en librairie, mis au panier ou en envie, Tranche rappelle « Déjà lu · Bibliothèque » pour qu'un achat se fasse en connaissance de cause.

**Premiers pas.** Une bibliothèque vide montre comment démarrer (Inventaire, ajout sans code-barre). Les propositions arrivent au bon moment, une fois chacune : installer l'appli au deuxième passage quand la bibliothèque compte déjà, être prévenu du prochain tome quand on vient de finir une série, garder les données de l'appareil (`navigator.storage.persist`). Deux membres de même initiale ont deux lettres dans leur pastille (« Ad », « Al ») ; les siennes portent un anneau. Sur écran tactile, les boutons font au moins 44 px.

```yaml
    - domain: tranche.example.com
      policy: bypass
      resources:
      - '^/partage/[A-Za-z0-9_-]{32}(/c/[A-Za-z0-9._-]+)?$'
```

**Livre sans code-barre.** Dans « Chercher un livre », « Lire une photo » envoie une photo de la couverture ou de la tranche ; le serveur en lit le texte avec Tesseract (droit, puis tourné d'un quart de tour dans les deux sens pour une tranche) et la recherche le prend, dans le catalogue puis en ligne (Google Books). Un résultat s'ajoute comme un scan.

**Statistiques.** Éditeurs, auteurs, décennies de parution, livres ajoutés et lectures par mois, dans la Collection. La cote de revente se saisit par exemplaire (aucune source fiable) et s'additionne dans les valeurs.

**Univers.** Plusieurs séries d'un même monde (Descender et Ascender, le monde de Troy) se rangent ensemble : champ « Univers » de la page série, ou `tranche universe "Monde de Troy" "Lanfeust de Troy" "Trolls de Troy"`. La bibliothèque les montre comme une collection.

**Diagnostic** : `tranche bnf-search Thorgal --publisher lombard` affiche les notices BnF telles que Tranche les comprend.

## Tests

```sh
cargo test
node --test tests/js/   # moteur de recherche et état des séries, sur un extrait figé (tests/js/fixtures)
```
