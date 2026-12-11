# Tranche

Le catalogue de la bibliothèque du foyer. Il répond en magasin, même sans réseau, à « est-ce qu'on l'a déjà ? » et « quel est le prochain tome qui nous manque ? ».

<p align="center">
  <img src="docs/captures/mobile-bibliotheque.webp" width="190" alt="Bibliothèque rangée en étagères par série">
  <img src="docs/captures/mobile-recherche.webp" width="190" alt="Recherche : « Vous l'avez », avec le propriétaire">
  <img src="docs/captures/mobile-serie.webp" width="190" alt="Série : tomes possédés, en intégrale et manquants">
  <img src="docs/captures/mobile-acheter.webp" width="190" alt="À acheter : albums manquants et budget par série">
</p>

<p align="center">
  <img src="docs/captures/bureau-serie.webp" width="780" alt="Page d'une série sur ordinateur">
</p>

Ce qu'il sait faire :

- **Scanner** le code-barre au dos d'un album, un par un ou en rafale devant l'étagère, même hors ligne.
- **Répondre tout de suite** : vous l'avez, vous l'avez dans une autre édition, ou il vous manque.
- **Suivre les séries** : tomes possédés, rangés dans une intégrale, manquants ou à paraître, d'après la BnF.
- **Préparer les achats** : liste des albums manquants par série, avec le prix neuf actuel et un budget.
- **Partager une bibliothèque** à plusieurs, chaque livre ayant son propriétaire.

Les captures viennent d'une copie de démonstration, les noms des propriétaires y sont fictifs.

## Technique

- **Serveur** : Rust (Axum, SQLite). Il sert l'API et l'application, résout les ISBN (BnF, Google Books, Open Library) et garde les couvertures.
- **Client** : PWA en JavaScript natif, sans étape de compilation. Le catalogue entier est copié dans IndexedDB ; le verdict se calcule sur le téléphone en quelques millisecondes. La lecture des codes-barres passe par zxing-wasm (copie locale dans `web/vendor`), car Safari sur iPhone n'a pas l'API BarcodeDetector. Quand zxing ne lit rien, un petit lecteur EAN-13 maison (`web/js/ean.js`) prend le relais : il accepte les codes imprimés sur l'illustration sans marge claire, que zxing refuse, et ne retient une lecture que si deux images de suite la confirment.

## Démarrage

```sh
cargo build --release
T=target/release/tranche

$T import-xlsx "Inventaire BD.xlsx" --owner alice   # alice = identifiant Authelia
$T user-add bob Bob                          # facultatif : pour la proposer comme propriétaire avant sa première visite
$T refresh-series                                    # récupère les tomes des séries à la BnF (quelques minutes)
$T serve                                             # http://0.0.0.0:8080
```

En local, sans Authelia : `TRANCHE_DEV_USER=alice target/release/tranche serve` (tout visiteur est alors cet utilisateur).

Sur le téléphone : ouvrir l'adresse dans Safari, se connecter sur la page d'Authelia en cochant **Se souvenir de moi**, puis **Partager → Sur l'écran d'accueil**. Installée sur l'écran d'accueil, l'application garde sa copie locale ; dans un simple onglet Safari, iOS peut l'effacer au bout de quelques jours sans visite. L'application de l'écran d'accueil a ses propres cookies : on s'y connecte une fois de plus.

### Comptes : Authelia

Tranche n'a pas de mots de passe. Traefik fait passer chaque requête par le middleware forward-auth d'Authelia, qui ajoute `Remote-User`, `Remote-Name` et `Remote-Groups` :

- chaque compte est créé à sa première visite ; son identifiant Authelia sert de propriétaire (`alice`, `bob`) ;
- le groupe `admins` donne le rôle d'administrateur ;
- **Tranche fait confiance à ces en-têtes** : le conteneur ne doit être joignable que par Traefik, sans port publié.

Session expirée : le verdict, la recherche et les ajouts continuent hors ligne ; l'application propose **Se reconnecter** (`/api/login`, qui passe par la page d'Authelia et revient à l'accueil) et envoie ensuite ce qui attendait. Avec une session courte (inactivité de 5 minutes), cocher « Se souvenir de moi » évite de se reconnecter à chaque passage.

### Variables

| Variable | Défaut | Rôle |
| --- | --- | --- |
| `TRANCHE_DATA` | `./data` | Base SQLite et couvertures |
| `TRANCHE_WEB` | `./web` | Fichiers de l'application |
| `TRANCHE_ADDR` | `0.0.0.0:8080` | Adresse d'écoute |
| `TRANCHE_GOOGLE_KEY` | aucune | Clé Google Books. Sans clé, Google refuse vite (erreur 429) ; la BnF et Open Library suffisent pour l'essentiel |
| `TRANCHE_COVER_PACE` | `30` | Secondes entre deux appels à la BnF pour les couvertures (tâche de fond du serveur ; `0` la coupe). La BnF bloque toute l'adresse IP, prod comprise, au-delà d'une trentaine d'appels rapprochés |
| `TRANCHE_DEV_USER` | aucune | Développement seulement : remplace Authelia. Ne jamais la définir en production |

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
| Inconnu | gris | Cherché en ligne si possible ; sinon le scan est envoyé plus tard et résolu par le serveur |

Chaque verdict a son propre son : iOS ne permet pas la vibration depuis le web.

**Séries.** La BnF n'a pas d'index « tomes de cette série » : `refresh-series` cherche le nom de la série dans le catalogue, restreint aux éditeurs déjà connus de la série et au français, et garde les notices dont la zone 461 porte ce nom. Chaque notice devient une édition liée au tome, rééditions comprises. C'est ce qui permet de reconnaître hors ligne un livre importé sans ISBN, et de signaler un tome manquant. Les intégrales (« 1-3 ») et variantes (« 29 bis ») sont hors numérotation. La BnF ne numérote pas toujours un tome (édition originale sans numéro, réédition dans une autre collection) : `refresh-series` complète alors d'après Wikidata (« partie de la série » avec un numéro), qui ne fournit que le numéro, le titre et l'année. Un livre scanné sans numéro de tome se range au tome qui porte son titre, s'il est seul à le porter. `tranche wikidata` fait ce complément pour toutes les séries sans appeler la BnF.

**Synchronisation.** Le téléphone envoie des opérations idempotentes (`/api/ops`, chacune avec son `op_id`) puis reçoit tout ce qui a changé depuis sa dernière synchronisation (`/api/sync?since=`). Rien n'est effacé : les suppressions sont marquées (`deleted_at`). Les champs corrigés à la main sont verrouillés contre les mises à jour automatiques.

**Couvertures.** Prises à la BnF (ARK de la notice), réduites à 480 px. Le serveur les récupère seul, une toutes les `TRANCHE_COVER_PACE` secondes, livres possédés d'abord, avec une heure de pause au premier refus. Un livre importé sans code-barre montre la couverture d'une autre édition du même tome. `refresh-series` renseigne l'adresse des couvertures sans appel supplémentaire ; `fetch-covers` force un passage (même rythme). Un fichier `covers/<isbn>.jpg` déjà présent est repris tel quel.

**Univers.** Plusieurs séries d'un même monde (Descender et Ascender, le monde de Troy) se rangent ensemble : champ « Univers » de la page série, ou `tranche universe "Monde de Troy" "Lanfeust de Troy" "Trolls de Troy"`. La bibliothèque les montre comme une collection.

**Diagnostic** : `tranche bnf-search Thorgal --publisher lombard` affiche les notices BnF telles que Tranche les comprend.

## Tests

```sh
cargo test
node --test tests/js/   # moteur de recherche et état des séries, sur un extrait figé (tests/js/fixtures)
```
