-- Prêts : un exemplaire prêté à quelqu'un (un nom libre), avec une date de retour prévue facultative.
CREATE TABLE loan (
    id           TEXT PRIMARY KEY,
    copy_id      TEXT NOT NULL REFERENCES copy(id),
    borrower     TEXT NOT NULL,
    lent_at      INTEGER NOT NULL,
    due_at       TEXT,                       -- AAAA-MM-JJ
    returned_at  INTEGER,
    reminded_at  INTEGER,                    -- rappel « retour attendu » envoyé
    created_by   TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    deleted_at   INTEGER
);
CREATE INDEX loan_copy ON loan(copy_id);
CREATE INDEX loan_updated ON loan(updated_at);
