-- Ce qu'on collectionne d'une série : les albums (par défaut) ou les intégrales (on attend l'intégrale suivante).
ALTER TABLE series ADD COLUMN collect TEXT;
