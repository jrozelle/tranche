-- Livres lus : une marque par personne et par édition. Une intégrale lue vaut pour ses tomes (par leurs liens).
CREATE TABLE read_mark (
    id          TEXT PRIMARY KEY,
    user        TEXT NOT NULL,
    edition_id  TEXT NOT NULL REFERENCES edition(id),
    read_at     INTEGER NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER,
    UNIQUE (user, edition_id)
);
CREATE INDEX read_mark_updated ON read_mark(updated_at);
