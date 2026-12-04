-- Articles « filles » d'une ligne donnés par le fournisseur (JJA : feuille « détail gencod
-- fille ») : composants d'un lot (avec prix d'achat) ou gencods d'un assortiment (sans prix).
alter table ligne_document add column enfants jsonb not null default '[]'::jsonb;
