-- Nouvelle source de couvertures (libraires) : on réessaie tout de suite les éditions restées sans couverture.
UPDATE edition SET cover_checked_at = NULL WHERE cover_path IS NULL;
