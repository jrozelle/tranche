-- Cadeaux : « Je l'offre » sur une liste d'envies partagée. Le donneur n'a pas de compte : un prénom et une clé
-- tirée au hasard (gardée dans un cookie de son navigateur) pour annuler. Invisible pour la personne qui reçoit.
CREATE TABLE gift (
    id          TEXT PRIMARY KEY,
    recipient   TEXT NOT NULL,              -- identifiant du membre du foyer
    edition_id  TEXT NOT NULL REFERENCES edition(id),
    giver       TEXT NOT NULL,              -- prénom libre
    giver_key   TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    cancelled_at INTEGER
);
CREATE UNIQUE INDEX gift_active ON gift(recipient, edition_id) WHERE cancelled_at IS NULL;
