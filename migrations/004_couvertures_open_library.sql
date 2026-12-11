-- Open Library s'ajoute à la BnF : on réessaie tout de suite les éditions restées sans couverture.
UPDATE edition SET cover_checked_at = NULL WHERE cover_path IS NULL;
