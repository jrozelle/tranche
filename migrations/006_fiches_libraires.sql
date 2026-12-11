-- Fiches détaillées des libraires : format (relié, broché), dimensions, collection.
ALTER TABLE edition ADD COLUMN format TEXT;
ALTER TABLE edition ADD COLUMN dimensions TEXT;
ALTER TABLE edition ADD COLUMN collection TEXT;
ALTER TABLE edition ADD COLUMN details_checked_at INTEGER;
