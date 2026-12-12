-- Prix en francs convertis par erreur (12 décembre 2026, entre 13 h 25 et le retour à la règle « euros
-- seulement ») : effacés ; le livre repasse par la recherche de prix (édition actuelle en dernier recours).
UPDATE edition
   SET price_cents = NULL,
       sources = json_remove(sources, '$.price_cents', '$.price_checked', '$.estimate_checked'),
       updated_at = CAST(strftime('%s', 'now') AS INTEGER) * 1000
 WHERE json_extract(sources, '$.price_cents') = 'bnf'
   AND CAST(substr(published, 1, 4) AS INTEGER) < 2002
   AND updated_at >= 1797078300000;
