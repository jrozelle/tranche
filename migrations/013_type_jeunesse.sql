-- Type « Jeunesse » (albums et livres pour enfants). SQLite ne sait pas modifier une contrainte CHECK : on
-- réécrit sa définition dans le schéma (sans effet sur le stockage), méthode documentée par SQLite.
PRAGMA writable_schema = ON;
UPDATE sqlite_master SET sql = replace(sql, '''guide'',''autre'')', '''guide'',''autre'',''jeunesse'')')
 WHERE type = 'table' AND name = 'edition';
PRAGMA writable_schema = OFF;
