-- Lecture en cours ou à lire, à côté des livres lus (read_mark) qui gardent leur sens : marquer lu retire l'état.
CREATE TABLE reading (
    id          TEXT PRIMARY KEY,
    user        TEXT NOT NULL,
    edition_id  TEXT NOT NULL REFERENCES edition(id),
    state       TEXT NOT NULL CHECK (state IN ('a_lire', 'en_cours')),
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER,
    UNIQUE (user, edition_id)
);
CREATE INDEX reading_updated ON reading(updated_at);
