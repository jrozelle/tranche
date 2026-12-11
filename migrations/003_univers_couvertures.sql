-- Univers : plusieurs séries d'un même monde (Descender et Ascender, le monde de Troy) se rangent ensemble.
ALTER TABLE series ADD COLUMN universe TEXT;

-- Dernière recherche de couverture sans résultat : on ne réinterroge pas les sources à chaque passage.
ALTER TABLE edition ADD COLUMN cover_checked_at INTEGER;
