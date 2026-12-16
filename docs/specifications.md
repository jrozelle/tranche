# Tranche, spécifications

Dec 10, 2026 · état mis à jour le 12 décembre 2026

## Vision et périmètre

Tranche est le catalogue de la bibliothèque du foyer : il répond en moins de 2 secondes, en magasin, à « est-ce qu'on l'a déjà ? » et « quel est le prochain tome qui nous manque ? ». Le serveur est écrit en Rust, hébergé sur l'infrastructure personnelle ; l'application est une application web installable (PWA), pensée d'abord pour le téléphone.

**Dans le périmètre**

- Tous les livres du foyer : BD, comics, mangas, romans, livres illustrés, beaux livres, livres photo, guides.
- Deux propriétaires, Alice et Bob, plus une propriété « commune » et des membres du foyer sans compte (les enfants).
- Les séries, avec les tomes possédés, manquants et à paraître.
- Les métadonnées complétées automatiquement à partir du code-barre ou d'une recherche.
- La valeur estimée de la collection, les prêts, la liste d'envies.

**Hors périmètre de la première version**

- Les livres numériques (déjà gérés par d'autres outils).
- Le partage public de la collection et le côté réseau social.
- La revente ou l'achat directement depuis l'application.

**Principes**

1. Le téléphone d'abord : chaque action fréquente se fait à une main, en 3 touchers au plus.
2. Hors ligne par défaut : la vérification en magasin marche sans réseau et sans VPN (Virtual Private Network).
3. Saisie quasi nulle : un scan doit suffire à créer une fiche complète.
4. Données à soi : tout est hébergé chez soi, exportable en CSV (Comma-Separated Values) et en JSON (JavaScript Object Notation), sans compte chez un tiers.
5. Ce qui marche chez Bubble (le scan, la vue des séries, les manquants) et chez Koillection (les champs libres, les types de collection) est repris ; le reste est laissé de côté.

## Utilisateurs et cas d'usage

Deux utilisateurs partagent une seule bibliothèque : Alice (administrateur) et Bob. Chaque livre a un propriétaire (Alice, Bob ou commun), mais chacun voit tout le catalogue.

| Cas d'usage | Où | Fréquence | Ce que l'utilisateur attend |
| --- | --- | --- | --- |
| Vérifier si un livre est déjà possédé | En magasin, sur mobile | Plusieurs fois par mois | Un verdict clair en moins de 2 s, même sans réseau |
| Trouver le prochain tome manquant d'une série | En magasin ou à la maison | Plusieurs fois par mois | Le numéro et le titre du tome, et s'il est déjà paru |
| Ajouter un livre acheté | À la maison, sur mobile | Chaque achat | Scan, vérification, enregistré : 3 touchers |
| Inventaire initial (environ 166 BD plus les autres livres) | Devant les étagères | Une fois | Scan en rafale, sans validation à chaque livre |
| Prêter un livre et s'en souvenir | Mobile | Occasionnel | À qui, depuis quand, rappel à la date prévue |
| Connaître la valeur de la collection | Ordinateur | Rare (assurance) | Valeur à neuf et valeur de revente, export PDF ou CSV |
| Parcourir et trier la collection | Ordinateur ou tablette | Régulier | Vue étagère, filtres par type, propriétaire, série, statut |
| Tenir une liste d'envies et de cadeaux | Mobile | Régulier | Ajouter depuis un scan en magasin, partager une liste à offrir |

Le premier cas pilote les choix techniques : il impose une copie locale du catalogue sur le téléphone, parce que le lab n'est joignable de l'extérieur que par WireGuard et que le réseau en magasin est souvent faible.

## Fonctionnalités par lot

Le MVP (Minimum Viable Product) couvre le scan, le verdict « déjà possédé » et les manquants de série ; tout le reste vient ensuite.

| Fonctionnalité | Lot | Détail |
| --- | --- | --- |
| Scan code-barre EAN-13 / ISBN | MVP | Caméra du navigateur, détection continue, son distinct par verdict (vibration là où le système l'autorise), lampe torche si disponible |
| Verdict « possédé / pas possédé » | MVP | Plein écran, couleur + icône + texte, fonctionne hors ligne |
| Prochain tome manquant | MVP | Affiché dans le verdict quand le livre appartient à une série |
| Ajout par scan avec métadonnées auto | MVP | Titre, auteurs, éditeur, date, couverture, série, tome, prix éditeur |
| Recherche plein texte avec autocomplétion | MVP | Titre, auteur, série, ISBN ; tolérante aux fautes et aux accents |
| Propriétaire (Alice, Bob, commun) | MVP | Un champ par exemplaire |
| Types de livre | MVP | BD, comics, manga, roman, livre illustré, beau livre, photo, guide, autre |
| Séries et tomes | MVP | Vue grille des tomes : possédé, manquant, à paraître, hors série |
| Mode inventaire en rafale | MVP | Scans enchaînés, file d'attente, validation groupée à la fin |
| Import CSV | MVP | Reprise de l'inventaire BD existant (166 lignes) |
| Export CSV et JSON | MVP | Toute la base, à tout moment |
| Exemplaires multiples et doublons | V1 | Plusieurs exemplaires d'un même livre, statut « doublon » |
| Prêts | V1 | Emprunteur, date de prêt, retour prévu, rappel par notification Ntfy |
| Liste d'envies et cadeaux | V1 | Ajout depuis un scan, partage d'une liste en lecture seule |
| Prix et valeur | V1 | Prix d'achat, prix éditeur, valeur de revente saisie ; totaux par type et propriétaire |
| Emplacement physique | V1 | Pièce, meuble, étagère ; utile pour retrouver un livre |
| Suivi des sorties | V1 | Alerte quand un nouveau tome d'une série suivie paraît |
| Champs personnalisés | V1 | À la Koillection : champs libres par type de livre (édition, tirage, dédicace) |
| Statut de lecture | V2 | À lire, en cours, lu ; par personne |
| Photo de la tranche ou de la couverture pour reconnaître un livre sans code-barre | V2 | Reconnaissance de texte sur l'image, puis recherche |
| Statistiques | V2 | Répartition par type, éditeur, auteur, année ; évolution de la valeur |
| Cote de revente | V2 | Selon les sources disponibles, voir la section sur les sources |

Les livres sans code-barre lisible (éditions anciennes, code masqué par une étiquette) passent par la recherche texte ou, en V2, par la photo.

## Parcours mobiles clés

Le parcours en magasin est le cœur de l'application : il part de l'onglet du scanner, au centre de la barre du bas.

**1. Vérifier en magasin (hors ligne)**

1. L'application s'ouvre sur la caméra, scanner actif. Aucun écran intermédiaire.
2. Le code-barre est lu ; l'application cherche l'ISBN (International Standard Book Number) dans la copie locale du catalogue.
3. Quatre verdicts possibles, en plein écran :
   - **Déjà possédé** (vert) : titre, couverture, propriétaire, emplacement. Si c'est un tome de série, le prochain tome manquant est affiché dessous.
   - **Déjà possédé, autre édition** (vert-bleu) : le tome est possédé sous un autre ISBN (réédition), ou il vient de l'inventaire importé sans code-barre ; « C'est bien le mien » enregistre alors l'ISBN.
   - **Pas possédé, série connue** (orange) : « Il vous manque ce tome ». La grille de la série montre où il se place et les autres trous.
   - **Inconnu** (gris) : la fiche est cherchée en ligne si le réseau le permet ; sinon le scan est mis en attente.
4. Depuis le verdict, un geste : « Je l'achète » (ajouté à la collection), « Envie » (liste d'envies) ou retour au scanner.

**2. Ajouter un livre acheté**

1. Scan.
2. Fiche préremplie par les sources de métadonnées ; l'utilisateur corrige si besoin (propriétaire, type, série).
3. Enregistrer. Le propriétaire par défaut est celui qui scanne.

**3. Inventaire en rafale**

1. Mode « Inventaire » : le scanner reste ouvert et enchaîne les lectures, avec un bip et un compteur.
2. Chaque scan part dans une file ; les métadonnées sont récupérées en tâche de fond.
3. À la fin, un écran de revue liste les fiches incomplètes ou ambiguës à valider en une passe.

**4. Prêter un livre**

1. Depuis la fiche, « Prêter » : nom de l'emprunteur (autocomplété), date de retour prévue.
2. Rappel par notification à la date prévue ; retour en un toucher.

&#91;embedded content: parcours de scan en magasin · 3 décisions, 4 issues\]

Les deux verdicts utiles en magasin sortent de la base locale ; depuis chacun, l'utilisateur choisit « Je l'achète », « Envie » ou retourne au scanner.

## UI et UX

L'interface met les couvertures au premier plan et le texte au second : on reconnaît un livre à sa couverture avant de lire son titre.

**Principes**

- **Le scanner est à un geste.** L'application s'ouvre sur la bibliothèque ; le scanner est l'onglet du centre sur mobile, un onglet comme les autres sur ordinateur (barre en haut).
- **Une main, le pouce.** Navigation en bas d'écran, cibles d'au moins 48 px, actions principales dans la moitié basse.
- **Le verdict se lit de loin.** Couleur, icône et mot ensemble (jamais la couleur seule), plus un son distinct par verdict : iOS ne permet pas la vibration depuis le web.
- **Les couvertures d'abord.** Grilles de couvertures partout où l'on parcourt ; listes compactes en option.
- **Rien ne bloque.** Pas d'écran de chargement sur le chemin du scan ; les métadonnées arrivent en arrière-plan.
- **Thème clair et sombre**, suivant le système.
- **Annuler plutôt que confirmer.** Une action réversible s'exécute tout de suite avec un bandeau « Annuler », au lieu d'une boîte de confirmation.

**Navigation mobile** : cinq onglets en bas d'écran, le scanner au centre.

| Onglet | Contenu |
| --- | --- |
| Bibliothèque | Grille des couvertures, filtres rapides (type, propriétaire, statut), recherche en haut |
| Séries | Liste des séries avec une barre de complétude ; en tête, celles qui ont des tomes manquants |
| Scanner (centre) | Caméra plein écran, bascule Vérifier / Ajouter / Inventaire |
| Envies | Liste d'envies et prochains tomes à acheter, regroupés par série (au MVP : « À acheter », les tomes manquants seulement) |
| Plus | Prêts, statistiques, valeur, import et export, réglages |

**Écrans principaux**

| Écran | Mobile | Ordinateur |
| --- | --- | --- |
| Verdict de scan | Plein écran, couverture, verdict, prochain tome manquant, 3 actions | Sans objet |
| Fiche livre | Couverture en grand, métadonnées, exemplaires, prêt, série | Deux colonnes : couverture et fiche, historique à droite |
| Série | Grille de tomes numérotés : pleine (possédé), vide (manquant), pointillée (à paraître) | Même grille, plus la liste détaillée |
| Bibliothèque | Grille de couvertures, 3 par ligne | Vue étagère, filtres latéraux, tri, sélection multiple |
| Revue d'inventaire | Liste des fiches à compléter, correction en ligne | Tableau éditable |
| Valeur | Total, répartition | Tableau par série et type, export PDF (Portable Document Format) |

**Composants communs** : barre de recherche avec autocomplétion dès la deuxième lettre, pastilles de statut, barre de complétude de série, carte de couverture avec badge du propriétaire (initiale J, P ou commun).

Les maquettes des écrans mobiles sont à produire avant le développement de l'interface.

## Modèle de données

Le modèle sépare l'édition (ce que décrit un ISBN) de l'exemplaire (le livre physique sur l'étagère) : c'est ce qui permet les doublons, les prêts et deux propriétaires pour un même titre.

| Entité | Rôle | Champs principaux |
| --- | --- | --- |
| `edition` | Un livre publié, tel que décrit par les sources | ISBN-13, EAN, titre, sous-titre, éditeur, date de parution, pages, langue, type, couverture, prix éditeur, source et date de mise à jour |
| `contributor` et `edition_contributor` | Auteurs et rôles | Nom, rôle (scénario, dessin, couleurs, auteur, traduction, illustration) |
| `series` | Une série ou un cycle | Nom, type, statut (en cours, terminée), suivie ou non, nombre de tomes connu |
| `series_entry` | Un tome d'une série, possédé ou non | Série, numéro (texte, pour « 1/2 » ou « HS »), clé de tri numérique, titre, date de parution |
| `series_entry_edition` | Les éditions d'un tome | Tome, édition : un tome a plusieurs ISBN (originale, rééditions) |
| `copy` | Un exemplaire physique | Édition, propriétaire, emplacement, état, statut (possédé, doublon, à vendre), prix et date d'achat, valeur estimée, notes |
| `loan` | Un prêt | Exemplaire, emprunteur, date de prêt, retour prévu, retour effectif |
| `wish` | Une envie | Édition ou tome de série, pour qui, priorité, « à offrir » oui ou non |
| `location` | Un emplacement | Pièce, meuble, étagère |
| `user` | Un utilisateur | Nom, rôle (administrateur, membre), appareils synchronisés |
| `custom_field` et `custom_value` | Champs libres à la Koillection | Type de livre concerné, nom, type de valeur (texte, nombre, date, oui ou non, liste) |
| `scan_event` | Historique des scans | Code lu, date, verdict, appareil ; sert au mode inventaire et au débogage |

**Règles**

- Un tome manquant est un `series_entry` sans exemplaire, toutes éditions confondues : la liste des manquants est une simple requête.
- Un tome possédé dans une autre édition que celle scannée compte comme possédé.
- Le « prochain tome manquant » est le plus petit numéro de la série sans exemplaire, parmi les tomes déjà parus.
- Les intégrales (« 1-3 »), variantes (« 29 bis ») et hors-série sont des `series_entry` avec un numéro libre et un drapeau « hors numérotation ».
- Toutes les tables portent `created_at`, `updated_at`, `deleted_at` (suppression marquée) et un identifiant UUID (Universally Unique Identifier), nécessaires à la synchronisation.

## Sources de métadonnées et de prix

La source principale est le catalogue de la BnF (Bibliothèque nationale de France) : gratuite, sans authentification et exhaustive pour les livres publiés en France, dépôt légal oblige. Les autres sources complètent ce qui lui manque (couvertures, comics américains).

| Source | Apport | Accès | Limites |
| --- | --- | --- | --- |
| [BnF, API SRU du catalogue général](https://www.bnf.fr/fr/centre-d-aide/recuperation-de-donnees) | Notice complète : titre, auteurs et rôles, éditeur, date, collection ou série et numéro | Requête HTTP, réponse XML en UNIMARC ; recherche par EAN, ISBN-10 ou ISBN-13 avec le critère `bib.fuzzyIsbn` | Pas de couverture ; série et tome en zone 461 ($t, $v), vérifié sur l'inventaire ; titre du tome en 200 $i ; les Astérix récents n'ont pas de numéro de tome |
| Google Books API | Couvertures, résumé, parfois le prix | Gratuite avec une clé | Couverture inégale pour la BD française ; quotas journaliers |
| Open Library | Couvertures, complément de notice | Gratuite, sans clé | Données françaises plus pauvres |
| Comic Vine | Comics américains : séries, numéros, couvertures | Gratuite avec une clé, usage non commercial | Éditions originales, pas les éditions françaises (Urban, Panini) |
| Bedetheque / BDGest | La meilleure base sur la BD franco-belge, avec les cotes | Pas d'API publique connue (à vérifier) | Une récupération par lecture des pages est fragile et peut aller contre leurs conditions d'utilisation : à exclure sans leur accord |

**Stratégie de résolution d'un ISBN**

1. Cache local d'abord : une notice déjà connue n'est jamais redemandée.
2. BnF pour la notice, puis Google Books et Open Library en parallèle pour la couverture et les manques.
3. Fusion champ par champ avec une priorité par source ; chaque champ garde sa source d'origine.
4. Ce que l'utilisateur corrige à la main n'est plus jamais écrasé par une mise à jour automatique.

**Prix**

- **Prix éditeur** : récupéré quand une source le fournit (la notice BnF le contient parfois, Google Books aussi), sinon saisi.
- **Prix d'achat** : saisi à l'ajout, facultatif.
- **Valeur de revente** : aucune source libre fiable n'a été identifiée. La V1 propose une valeur par défaut (un pourcentage du prix éditeur, réglable) et une saisie manuelle pour les pièces de valeur.

**Séries et tomes à paraître**

La liste complète des tomes d'une série vient de la BnF (tomes déjà parus et déposés) et peut être complétée à la main. La BnF n'a pas d'index « tomes de cette série » : Tranche cherche le nom de la série, restreint aux éditeurs connus de la série et au français, et garde les notices dont la zone 461 porte ce nom, rééditions comprises. Les tomes annoncés mais pas encore parus n'ont pas de source libre identifiée : point ouvert.

## Architecture technique

Un serveur Rust sur le lab sert l'API et une application web installable (PWA). On l'ouvre dans Safari, on scanne : pas de store, pas d'abonnement Apple Developer, une seule base de code côté client.

| Brique | Choix | Pourquoi |
| --- | --- | --- |
| Serveur HTTP et API | Axum + Tokio | Standard de fait en Rust, léger, bien outillé |
| Base serveur | SQLite (rusqlite), mode WAL (Write-Ahead Logging) | Deux utilisateurs, quelques milliers de livres : un seul fichier, sauvegarde triviale, pas de service à maintenir |
| Interface | PWA en JavaScript natif, sans étape de compilation | S'ouvre dans le navigateur, s'installe sur l'écran d'accueil, aucune chaîne de build à entretenir |
| Copie locale | Tout le catalogue dans IndexedDB, chargé en mémoire au démarrage | Verdict hors ligne en quelques millisecondes |
| Scan | Caméra du navigateur ; API BarcodeDetector quand elle existe, sinon zxing-wasm servi par Tranche | Safari sur iOS n'a pas l'API de détection activée par défaut ; zxing-wasm la remplace, hors ligne |
| Hors ligne | Service worker : application et lecteur WebAssembly en cache, couvertures en cache au fil de l'eau | L'application s'ouvre en mode avion |
| Recherche | Index en mémoire sur le téléphone, sans accents, une faute de frappe tolérée par mot | Autocomplétion locale instantanée |
| Synchronisation | Opérations idempotentes envoyées par le téléphone (`op_id`), puis réception des changements depuis un horodatage ; suppressions marquées | Deux utilisateurs, peu de conflits : la dernière écriture gagne |
| Sources externes | Module par source (BnF, Google Books, Open Library), appelées par le serveur seulement, délai maximal par source | Isole les API externes et leurs quotas |
| Images | Couvertures copiées sur le serveur, mises en cache par le service worker | Grilles fluides hors ligne |
| Authentification | Trois modes (`TRANCHE_AUTH`) : `proxy` (forward-auth, en-têtes `Remote-*`), `local` (comptes Argon2id, invitations), `oidc` (code + PKCE, userinfo, état lié au navigateur par un cookie, `issuer` de la découverte et jeton d'identité contrôlés) ; sessions par cookie `__Host-` (empreinte SHA-256 en base), 30 jours au plus. En `oidc` derrière le forward-auth, `Remote-Groups` venu de Traefik (adresse de confiance) retire le rôle admin dès la requête suivante. Rôles admin / member / lecteur | Le lab garde son SSO ; une installation sans fournisseur d'identité a ses propres comptes ; un droit retiré dans l'annuaire l'est aussi dans Tranche |
| En-têtes de sécurité | CSP stricte (scripts du site seulement, WebAssembly du lecteur, aucun cadre), pages du serveur sans script | Une injection de HTML ne peut pas exécuter de script ; Tranche ne s'affiche pas dans le cadre d'un autre site |
| Déploiement | Une image Docker, un binaire unique qui sert l'API et l'interface | Cohérent avec le lab existant |

**Contraintes de la PWA sur iPhone**

- La caméra n'est accessible qu'en HTTPS : Tranche passe par le reverse proxy du lab.
- L'application doit être ajoutée à l'écran d'accueil : dans un simple onglet, Safari peut effacer la copie locale après quelques jours sans visite.
- Pas de vibration depuis le web : chaque verdict a son propre son.

**Alternative écartée : Tauri 2 et Leptos.** Le scanner natif serait plus rapide et permettrait la vibration, mais sur iPhone il faut signer l'application : abonnement Apple Developer et TestFlight, ou une réinstallation tous les 7 jours. Le foyer est sur iPhone ; la simplicité l'emporte.

&#91;embedded content: architecture · téléphone, lab, sources externes\]

Le téléphone ne parle qu'au serveur du lab, jamais directement aux sources externes : les clés d'API et les quotas restent côté serveur.

## Hébergement, accès distant, sécurité, sauvegarde

Tranche tourne dans un conteneur Docker sur le lab et n'est jamais exposé sur Internet : le téléphone travaille sur sa copie locale et se synchronise dès qu'il voit le serveur, à la maison ou par WireGuard.

| Sujet | Choix |
| --- | --- |
| Hôte | Conteneur Docker sur un NAS ou un petit serveur du foyer |
| Ressources | Un binaire Rust et un fichier SQLite : quelques dizaines de Mo de mémoire au repos, à mesurer |
| Exposition | Réseau local et WireGuard uniquement ; aucun port ouvert sur Internet |
| HTTPS (HTTP Secure) | Derrière le reverse proxy du lab, avec un certificat valide pour le nom interne |
| Synchronisation mobile | Automatique quand le serveur répond (Wi-Fi maison ou tunnel WireGuard actif) ; sinon les changements attendent dans une file locale |
| Hors ligne | Le verdict « déjà possédé » et le prochain tome manquant ne dépendent jamais du réseau |
| Sauvegarde | Copie à chaud de la base chaque nuit (`VACUUM INTO`), plus le dossier des couvertures, vers le NAS (Network Attached Storage) puis une copie hors site ; 30 jours de rétention |
| Restauration | Procédure testée : une commande restaure la base et les images dans un conteneur neuf |
| Supervision | Point `/metrics` au format Prometheus, journaux structurés repris par Alloy vers Loki, un tableau de bord Grafana |
| Notifications | Rappels de prêt et nouvelles parutions envoyés par Ntfy |
| Comptes | Authelia (annuaire LLDAP) : accès réservé aux groupes `famille` et `admins` ; Alice administrateur. Tranche fait confiance aux en-têtes d'Authelia venus de l'adresse de Traefik, donc aucun port publié ; une session dure 30 jours au plus |
| Mises à jour | Image versionnée, migrations SQL automatiques au démarrage, sauvegarde automatique juste avant chaque migration |

**Installation sur les téléphones**

Ouvrir l'adresse de Tranche dans Safari (ou Chrome), se connecter sur la page d'Authelia en cochant « Se souvenir de moi », puis « Partager → Sur l'écran d'accueil ». Aucun store, aucune signature. Session expirée : l'application continue hors ligne et propose de se reconnecter.

## Reprise de l'existant et roadmap

L'inventaire BD déjà fait (166 albums, dont un doublon) est importé tel quel ; les autres livres sont ajoutés par scan en mode inventaire.

**Reprise**

1. Import direct du classeur « Inventaire BD.xlsx » (série, tome, titre, auteurs, éditeur, prix estimé, statut, note ; feuille « Hors BD » comprise).
2. Import dans Tranche : création des séries, des tomes et des exemplaires, propriétaire Alice par défaut.
3. Ces fiches n'ont pas d'ISBN, mais la récupération des tomes à la BnF les rend reconnaissables au scan (136 BD sur 166) ; un passage au scanner en mode inventaire enregistre l'ISBN exact et complète couvertures et métadonnées.
4. Les livres de Bob, les romans et les livres illustrés sont scannés directement en mode inventaire.
5. La liste des tomes manquants (Astérix, XIII, Thorgal, Lanfeust des Étoiles…) est recalculée par Tranche à partir des séries complètes.

**Lots**

1. **Lot 0, socle** : fait. Schéma SQLite, API Axum, connecteur BnF, import du classeur, récupération des tomes de série. Critère vérifié : l'inventaire est importé et un ISBN saisi à la main renvoie une notice complète.
2. **Lot 1, MVP** : fait, à valider sur iPhone. PWA (bibliothèque, fiche, série, recherche, À acheter), scanner, verdict hors ligne, prochain tome manquant, mode inventaire, synchronisation, export, Google Books et Open Library. Critère : un scan en magasin, mode avion activé, donne le bon verdict en moins de 2 s.
3. **Lot 2, mise en service** : fait. Image Docker sur le lab, HTTPS derrière le reverse proxy et Authelia, sauvegarde nocturne ; inventaire des étagères au scanner en cours.
4. **Lot 3, V1** : en partie fait.
   - Fait : exemplaires multiples et doublons ; prix et valeur (valeur à neuf par personne et par type, prix moyens) ; suivi des sorties (tomes découverts à la BnF, trous comblés par Google Books, tomes annoncés saisis à la main) avec l'alerte « nouveau tome » dans la Bibliothèque et en notification Web Push (à la place de Ntfy) ; panier et budget d'achat, intégrales comprises.
   - Fait aussi : prêts (rappel de retard par notification), liste d'envies par personne, partagée en texte.
   - Fait aussi : connexion sans Authelia (comptes locaux, OIDC) et rôles, profil par personne (« Mes livres / Tout le foyer », achats pour soi).
   - Fait aussi : liens publics en lecture seule pour une liste d'envies, une fiche ou une série (exception Authelia limitée à `/partage/<jeton>`).
   - Reste : supervision complète.
   - Écartés : emplacements, champs personnalisés (seules les marques EO, dédicace, tirage de tête et ex-libris existent, dans les notes).
5. **Lot 4, V2** : en partie fait.
   - Fait : statut de lecture « lu » par personne, y compris pour les enfants (« Lu par… ») ; couverture prise en photo.
   - Fait aussi : livre retrouvé par photo de sa couverture ou de sa tranche (texte lu par Tesseract, puis recherche) ; statistiques (éditeurs, auteurs, décennies, ajouts et lectures par mois) ; cote de revente saisie à la main.
   - Reste : cote de revente automatique, faute de source.
   - Écarté : synchronisation du statut de lecture avec Komga.

**Ajouté en route** : journal des scans ; saisie de l'ISBN au clavier ; codes-barres sans ISBN ; séries collectionnées en intégrales ; types « Jeunesse » ; choix de la couverture parmi les sources ; règles générales de rangement (intégrales, découpages différents, collections d'éditeur, premier tome sans numéro, types alignés sur la série), décrites dans le README.

Le développement peut se faire avec Claude Code sur le lab, lot par lot, chaque lot se terminant par son critère de fin vérifié.

## Points ouverts et décisions à prendre

- [x] Tester l'API BnF sur les albums de l'inventaire : série et tome fiables en zone 461 ; 136 BD sur 166 rattachées automatiquement. Reste les Astérix récents, sans numéro de tome dans leur notice.
- [x] Choisir la distribution iOS : PWA, pas d'abonnement Apple Developer. Alice et Bob sont sur iPhone.
- [ ] Valider le scan zxing-wasm sur un vrai iPhone : rapidité, mise au point, faible lumière.
- [x] Tomes annoncés : aucune source automatique fiable (catalogues de libraires trop pauvres, sites de BD fermés aux robots) ; saisie manuelle « Ajouter un tome annoncé… » sur la page de la série.
- [ ] Décider si la cote de revente vaut un effort (source, accord de Bedetheque) ou reste une saisie manuelle.
- [x] Fixer le nom interne, le certificat et le reverse proxy de Tranche sur le lab.
- [x] Choisir l'hôte : un conteneur Docker sur le serveur du foyer.
- [x] Obtenir une clé Google Books : sans clé, Google refuse vite les requêtes.
- [ ] Valider sur un vrai iPhone : notifications Web Push (application sur l'écran d'accueil), photo de couverture.
