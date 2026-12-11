-- Fusion de séries : la série absorbée reste (supprimée) et pointe vers celle qui l'a reprise, pour que la BnF
-- n'en recrée pas une copie au prochain livre. Prix actuel relevé chez les libraires (neuf, en stock ou non).
ALTER TABLE series ADD COLUMN merged_into TEXT;
ALTER TABLE edition ADD COLUMN current_price_cents INTEGER;
ALTER TABLE edition ADD COLUMN current_price_at INTEGER;
-- Repasser sur toutes les fiches pour y prendre le prix actuel.
UPDATE edition SET details_checked_at = NULL WHERE isbn13 IS NOT NULL;
