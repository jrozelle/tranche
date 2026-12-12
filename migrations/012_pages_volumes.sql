-- « 3 vol. » était lu comme 3 pages : aucun livre catalogué n'en a si peu, on oublie ces valeurs.
UPDATE edition SET pages = NULL, updated_at = CAST(strftime('%s','now') AS INTEGER) * 1000
 WHERE pages IS NOT NULL AND pages < 8 AND json_extract(sources, '$.pages') = 'bnf';
