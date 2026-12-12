-- Envies : un livre (une édition) que quelqu'un du foyer voudrait, pour l'acheter ou le lui offrir.
CREATE TABLE wish (
    id          TEXT PRIMARY KEY,
    user        TEXT NOT NULL,
    edition_id  TEXT NOT NULL REFERENCES edition(id),
    note        TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER,
    UNIQUE (user, edition_id)
);
CREATE INDEX wish_updated ON wish(updated_at);
