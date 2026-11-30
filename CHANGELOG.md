# Journal des versions

Ce qui change pour l'utilisateur, version par version. Règles : `docs/versions.md`.

## 0.2.0 — 30 novembre 2026

- Factures et avoirs qui n'impriment pas tous leurs totaux (tableur avec le HT et un taux de TVA
  par ligne, sans TVA ni TTC : SUD TRADING) : la TVA et le TTC sont calculés depuis les lignes et
  marqués « calculée ». Plus d'alerte « le montant TTC manque » pour ces pièces. Les factures
  déjà lues et pas encore validées sont complétées toutes seules à la mise à jour.
  Pas de calcul si une ligne n'a pas son taux de TVA, ou si les taux diffèrent et que les lignes
  ne font pas le HT imprimé.
- Tableurs : une correspondance de colonnes gardée sur une fiche fournisseur ne masque plus des
  intitulés maintenant reconnus (BL Polyflame resté sans quantités ni prix) ; quand les colonnes
  trouvées ne donnent ni quantité ni prix, Claude est interrogé sur les colonnes.

## 0.1.0 — 30 novembre 2026

Première version numérotée : tout ce qui a été fusionné jusqu'à la PR #69.

- Le numéro de version s'affiche en bas de la barre latérale ; au survol, les versions de l'app et
  du worker (en orange si elles diffèrent).
- Les BL en tableur dont les colonnes sont titrées en anglais (Item, Quantity, Price, EAN Product…)
  sont lus avec leurs quantités et leurs prix, donc avec leur Total HT (BL Polyflame).
