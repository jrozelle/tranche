-- Panier commun du foyer : en magasin, ce que l'un coche, l'autre le voit (clé : id du tome, ou « ed:<id> » d'une
-- intégrale). Synchronisé comme le catalogue.
CREATE TABLE basket (
    id          TEXT PRIMARY KEY,
    added_by    TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    deleted_at  INTEGER
);
CREATE INDEX basket_updated ON basket(updated_at);
