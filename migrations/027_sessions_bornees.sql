-- Sessions : 30 jours au plus depuis la connexion, sans prolongation (avant : 90 jours prolongés à chaque usage, donc
-- sans fin pour qui ouvrait l'appli). Les sessions en cours sont ramenées à cette limite ; les plus anciennes
-- expirent, et la personne repasse une fois par la connexion.
UPDATE session SET expires_at = MIN(expires_at, created_at + 30 * 86400000);

-- Cookie de session renommé « __Host-tranche_session » (HTTPS). L'ancien nom n'est accepté que pour les sessions
-- ouvertes avant ce changement, une fois, puis remplacé par le nouveau (voir auth::accept_legacy_cookie).
ALTER TABLE session ADD COLUMN legacy_cookie_until INTEGER;
UPDATE session SET legacy_cookie_until = expires_at;
