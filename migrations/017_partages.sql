-- Liens de partage publics (lecture seule) : la liste d'envies d'une personne, la fiche d'un livre, une série.
CREATE TABLE share (
    token       TEXT PRIMARY KEY,           -- 24 octets tirés au hasard, en base64url
    kind        TEXT NOT NULL CHECK (kind IN ('envies', 'livre', 'serie')),
    target      TEXT NOT NULL,              -- identifiant de la personne, de l'édition ou de la série
    created_by  TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    revoked_at  INTEGER
);
CREATE INDEX share_target ON share(kind, target);
