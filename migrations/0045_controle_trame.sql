-- Contrôle de la trame BO Phénix : relecture de la trame par Claude contre la pièce d'origine
-- (0.23.0). Une ligne par pièce qui porte la trame (la facture pour une trame commune à
-- plusieurs BL). `empreinte` = trame contrôlée ; `demande_empreinte` = trame dont le contrôle a
-- été demandé (pour ne pas le demander deux fois). Une trame modifiée depuis a une autre
-- empreinte : son contrôle est à refaire.
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

create table controle_trame (
    document_id       bigint primary key references document (id) on delete cascade,
    empreinte         text null,
    demande_empreinte text null,
    demande_le        timestamptz null,
    commence_le       timestamptz null,
    tentatives        integer not null default 0,
    resultat          jsonb null,
    modele            text null,
    cout_usd          numeric(10, 6) null,
    tokens_entree     integer null,
    tokens_sortie     integer null,
    verifie_le        timestamptz null,
    erreur            text null
);
