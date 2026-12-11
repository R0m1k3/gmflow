-- Facturation, lot « RTMP » (0.20.0) : contrats de facturation mensuelle. Ajouts seulement.

-- Un contrat = une facture par mois : la société émettrice facture son client d'un pourcentage du
-- CA du mois (RTMP : rémunération du mandat de présidence, CA TTC Phénix × 1,2 %).
create table contrat_facture (
    id              bigint generated always as identity primary key,
    societe_id      bigint not null references societe on delete restrict,
    client_id       bigint not null references client_facture on delete restrict,
    nature          text not null default 'rtmp' check (nature in ('rtmp')),
    designation     text not null default 'RTMP - Rémunération au titre du mandat de présidence',
    reference       text not null default 'Protocole d''accord du 09 février 2024',
    taux            numeric(6, 3) not null default 1.2 check (taux > 0 and taux <= 100),
    taux_tva        numeric(6, 3) not null default 20 check (taux_tva >= 0 and taux_tva <= 100),
    -- 0 = à réception.
    echeance_jours  int not null default 0 check (echeance_jours between 0 and 365),
    actif           bool not null default true,
    cree_le         timestamptz not null default now(),
    modifie_le      timestamptz not null default now()
);
create unique index contrat_facture_actif on contrat_facture (societe_id, client_id, nature) where actif;

alter table facture_emise
    add constraint facture_emise_contrat foreign key (contrat_id) references contrat_facture on delete restrict;
-- Une seule facture par contrat et par mois, sauf si elle a été annulée par un avoir.
create unique index facture_emise_contrat_mois on facture_emise (contrat_id, periode_debut)
    where contrat_id is not null and type = 'facture' and statut <> 'annulee';

-- Le CA TTC du mois est saisi à la main (CA Phénix + cartes cadeaux, Illicado...) : on garde celui
-- qui a servi au calcul de chaque facture RTMP.
create table facture_rtmp (
    facture_id   bigint primary key references facture_emise on delete cascade,
    contrat_id   bigint not null references contrat_facture on delete restrict,
    mois         date not null check (extract(day from mois) = 1),
    ca_ttc       numeric(14, 2) not null check (ca_ttc > 0),
    cree_le      timestamptz not null default now()
);
create index facture_rtmp_contrat on facture_rtmp (contrat_id, mois);
