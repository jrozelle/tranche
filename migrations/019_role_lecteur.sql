-- Connexion sans Authelia (modes « local » et « oidc ») et rôles.
-- Rôle « lecteur » : consulter, marquer ses lectures et ses envies, sans modifier le catalogue.
PRAGMA writable_schema = ON;
UPDATE sqlite_master SET sql = replace(sql, 'role IN (''admin'', ''member'')', 'role IN (''admin'', ''member'', ''lecteur'')')
 WHERE type = 'table' AND name = 'user';
PRAGMA writable_schema = OFF;
