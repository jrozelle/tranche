-- Noms de série entre guillemets (« "Millénium" » venu d'une notice) : guillemets retirés. Les nouvelles séries
-- sont nettoyées à la création (db::clean_series_name).
UPDATE series SET name = trim(substr(name, 2, length(name) - 2)), updated_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
 WHERE length(name) > 2 AND ((name LIKE '"%"') OR (name LIKE '«%»') OR (name LIKE '“%”'));
