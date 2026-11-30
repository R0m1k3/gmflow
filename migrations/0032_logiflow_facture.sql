-- Suivi Logiflow des factures : pour chaque n° cité par la facture sans BL reçu dans GMFlow, et
-- pour le n° de commande (saisi comme n° de BL dans Logiflow quand le fournisseur n'envoie pas
-- de BL), la livraison retrouvée par la vérification régulière.
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

create table if not exists logiflow_facture (
    facture_id     bigint not null references document on delete cascade,
    numero         text not null,
    -- bl : n° de BL cité par la facture ; commande : n° de commande cherché comme n° de BL.
    origine        text not null check (origine in ('bl', 'commande')),
    vu_le          timestamptz not null default now(),
    -- trouve : une livraison ; ambigu : plusieurs possibles ; absent : aucune.
    etat           text not null check (etat in ('trouve', 'ambigu', 'absent')),
    possibles      int not null default 0,
    livraison_id   bigint null,
    magasin        text null,
    fournisseur    text null,
    bl             text null,
    livree_le      date null,
    montant_bl     numeric(14, 2) null,
    facture        text null,
    facture_ht     numeric(14, 2) null,
    facture_ttc    numeric(14, 2) null,
    echeance       date null,
    rapprochee     bool not null default false,
    primary key (facture_id, numero)
);
