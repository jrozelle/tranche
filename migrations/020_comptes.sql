-- Comptes (modes « local » et « oidc »), sessions, invitations. Séparé de 019 : SQLite doit relire le schéma
-- réécrit avant d'ajouter des colonnes à la même table.
ALTER TABLE user ADD COLUMN password_hash TEXT;       -- mode local (Argon2id)
ALTER TABLE user ADD COLUMN oidc_sub TEXT;            -- mode oidc : identifiant stable chez le fournisseur
ALTER TABLE user ADD COLUMN last_login_at INTEGER;    -- dernière connexion (un membre sans compte n'en a jamais)

-- Sessions : seule l'empreinte SHA-256 du jeton est gardée (le jeton n'est que dans le cookie).
CREATE TABLE session (
    token_hash  TEXT PRIMARY KEY,
    user        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    user_agent  TEXT
);
CREATE INDEX session_user ON session(user);

-- Invitations (mode local) : un lien à usage unique pour créer son compte, ou en donner un à un membre existant.
CREATE TABLE invite (
    token_hash  TEXT PRIMARY KEY,
    role        TEXT NOT NULL,
    member      TEXT,                       -- membre sans compte à qui l'on donne un compte (ex. un enfant devenu grand)
    created_by  TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    used_at     INTEGER
);

-- Connexions OIDC en cours (état, vérificateur PKCE, adresse de retour), dix minutes au plus.
CREATE TABLE oidc_pending (
    state       TEXT PRIMARY KEY,
    verifier    TEXT NOT NULL,
    next        TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
