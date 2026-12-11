-- Tome découvert par une mise à jour d'une série déjà connue (pas lors de son tout premier passage) : un nouveau tome.
ALTER TABLE series_entry ADD COLUMN discovered_at INTEGER;
