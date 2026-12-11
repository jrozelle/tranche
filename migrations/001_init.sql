-- Tranche, schéma initial (MVP).
-- Toutes les tables synchronisées portent id (UUID texte), created_at, updated_at
-- (millisecondes depuis l'époque Unix) et deleted_at (suppression marquée, jamais effacée).

CREATE TABLE user (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,         -- identifiant court : alice, bob
    display     TEXT NOT NULL,
    role        TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);

-- Un jeton par appareil ; seul son empreinte SHA-256 est stockée.
CREATE TABLE device (
    id          TEXT PRIMARY KEY,
    user_id     TEXT NOT NULL REFERENCES user(id),
    label       TEXT NOT NULL,
    token_hash  TEXT NOT NULL UNIQUE,
    created_at  INTEGER NOT NULL,
    last_seen   INTEGER
);

-- Ce que décrit un ISBN. isbn13 est NULL pour un livre importé sans code-barre.
CREATE TABLE edition (
    id            TEXT PRIMARY KEY,
    isbn13        TEXT UNIQUE,
    title         TEXT NOT NULL,
    subtitle      TEXT,
    publisher     TEXT,
    published     TEXT,                       -- AAAA ou AAAA-MM-JJ
    pages         INTEGER,
    language      TEXT,
    book_type     TEXT NOT NULL DEFAULT 'autre'
                  CHECK (book_type IN ('bd','comics','manga','roman','livre_illustre',
                                       'beau_livre','photo','guide','autre')),
    cover_url     TEXT,                       -- URL d'origine
    cover_path    TEXT,                       -- copie locale, servie sous /covers/
    price_cents   INTEGER,                    -- prix éditeur
    description   TEXT,
    sources       TEXT NOT NULL DEFAULT '{}', -- JSON : champ -> source (bnf, google, openlibrary, inventaire, manuel)
    locked        TEXT NOT NULL DEFAULT '[]', -- JSON : champs corrigés à la main, jamais écrasés
    fetched_at    INTEGER,                    -- dernière résolution en ligne
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    deleted_at    INTEGER
);

CREATE TABLE contributor (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);

CREATE TABLE edition_contributor (
    id              TEXT PRIMARY KEY,
    edition_id      TEXT NOT NULL REFERENCES edition(id),
    contributor_id  TEXT NOT NULL REFERENCES contributor(id),
    role            TEXT NOT NULL,            -- auteur, scenario, dessin, couleurs, traduction, illustration, photographie
    position        INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    deleted_at      INTEGER,
    UNIQUE (edition_id, contributor_id, role)
);

CREATE TABLE series (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    name_key    TEXT NOT NULL UNIQUE,         -- nom normalisé (minuscules, sans accents)
    book_type   TEXT NOT NULL DEFAULT 'bd',
    status      TEXT NOT NULL DEFAULT 'en_cours' CHECK (status IN ('en_cours','terminee')),
    followed    INTEGER NOT NULL DEFAULT 1,
    known_count INTEGER,
    bnf_ids     TEXT NOT NULL DEFAULT '[]',   -- JSON : identifiants BnF des notices de série (461 $0)
    refreshed_at INTEGER,                     -- dernière récupération des tomes à la BnF
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);

-- Un tome, possédé ou non. number est du texte (« 1 », « 1/2 », « HS ») ;
-- sort_key sert au tri et au calcul du prochain tome manquant.
CREATE TABLE series_entry (
    id               TEXT PRIMARY KEY,
    series_id        TEXT NOT NULL REFERENCES series(id),
    number           TEXT,
    sort_key         REAL,
    title            TEXT,
    published        TEXT,
    out_of_numbering INTEGER NOT NULL DEFAULT 0, -- hors-série, intégrale
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL,
    deleted_at       INTEGER
);
CREATE INDEX series_entry_series ON series_entry(series_id);
-- Un seul tome numéroté par numéro dans une série.
CREATE UNIQUE INDEX series_entry_number ON series_entry(series_id, number)
    WHERE number IS NOT NULL AND out_of_numbering = 0 AND deleted_at IS NULL;

-- Les éditions d'un tome : originale, rééditions, édition sans ISBN importée.
CREATE TABLE series_entry_edition (
    id          TEXT PRIMARY KEY,
    entry_id    TEXT NOT NULL REFERENCES series_entry(id),
    edition_id  TEXT NOT NULL REFERENCES edition(id),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER,
    UNIQUE (entry_id, edition_id)
);
CREATE INDEX see_edition ON series_entry_edition(edition_id);

-- Un exemplaire physique.
CREATE TABLE copy (
    id                    TEXT PRIMARY KEY,
    edition_id            TEXT NOT NULL REFERENCES edition(id),
    owner                 TEXT NOT NULL,      -- nom d'utilisateur ou « commun »
    status                TEXT NOT NULL DEFAULT 'possede'
                          CHECK (status IN ('possede','doublon','a_vendre')),
    condition             TEXT,
    purchase_price_cents  INTEGER,
    purchase_date         TEXT,
    estimated_value_cents INTEGER,
    notes                 TEXT,
    edition_verified      INTEGER NOT NULL DEFAULT 1, -- 0 : importé sans ISBN, édition exacte inconnue
    created_by            TEXT,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL,
    deleted_at            INTEGER
);
CREATE INDEX copy_edition ON copy(edition_id);

CREATE TABLE scan_event (
    id          TEXT PRIMARY KEY,
    code        TEXT NOT NULL,
    verdict     TEXT NOT NULL,
    mode        TEXT NOT NULL,
    device_id   TEXT,
    scanned_at  INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);

-- Opérations envoyées par les appareils : rejouer une opération déjà appliquée ne fait rien.
CREATE TABLE applied_op (
    op_id       TEXT PRIMARY KEY,
    device_id   TEXT NOT NULL,
    applied_at  INTEGER NOT NULL,
    result      TEXT NOT NULL
);

CREATE INDEX edition_updated ON edition(updated_at);
CREATE INDEX copy_updated ON copy(updated_at);
CREATE INDEX series_updated ON series(updated_at);
CREATE INDEX series_entry_updated ON series_entry(updated_at);
