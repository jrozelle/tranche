# Dépendances copiées

- `barcode-detector-ponyfill.js` : paquet `barcode-detector` (ponyfill IIFE), avec une seule retouche :
  `detect(image, options)` accepte un second argument fusionné dans les options de lecture de zxing
  (`tryRotate`, `tryInvert`…). Le scanner s'en sert pour lire vite la bande du cadre de visée.
  À reporter si le fichier est mis à jour : chercher `textMode:\`Plain\`,formats:` et ajouter `,...(arguments[1]||{})`.
- `zxing_reader.wasm` : zxing-wasm, sans modification.
