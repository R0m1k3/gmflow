-- Trame BO Phénix : colonne « TauxTva » remplie avec le taux lu sur la pièce, pour les
-- fournisseurs qui le demandent (0.25.0). Faux : colonne vide, le magasin saisit la TVA. Le
-- réglage d'un groupe vaut pour ses marques.
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

alter table fournisseur add column if not exists tva_trame boolean not null default false;
