-- Décision sur un lot d'une ligne de BL ou de facture (bloc « Lots » de la fiche) : le créer dans
-- la trame BO Phénix (mère et composants) ou le laisser en un seul article. `enfants` : composants
-- saisis ou corrigés (null : ceux proposés). Une relecture recrée les lignes : la décision part
-- avec elles.
create table lot_decision (
    ligne_id bigint primary key references ligne_document (id) on delete cascade,
    creer boolean not null,
    enfants jsonb,
    decide_par bigint references utilisateur (id) on delete set null,
    decide_le timestamptz not null default now()
);
