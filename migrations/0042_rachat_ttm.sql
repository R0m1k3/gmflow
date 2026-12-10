-- Module Facturation, lot « rachat TTM » (0.19.0) : appels à facture de TTM Environnement
-- (carton, plastique repris par TTM), tarifs de contrôle. Ajouts seulement.
-- Le numéro 0041 est celui du lot « envoi » (développé à part).

-- Un appel à facture lu par la chaîne de lecture a le type `appel_facture` : il n'est ni une facture
-- ni un BL (rangé « ignoré » comme un devis, jamais déposé dans Dext/Yooz).
alter table document drop constraint document_type_check;
alter table document add constraint document_type_check
    check (type in ('facture', 'avoir', 'bl', 'relance', 'devis', 'autre', 'appel_facture'));

-- Appel à facture de TTM : ce que TTM nous doit (tonnes × prix à la tonne). Lu dans un mail, dans
-- un PDF déposé à la main, ou saisi au formulaire.
create table appel_ttm (
    id              bigint generated always as identity primary key,
    -- N° de pièce de TTM (« 07-26110119 »). `numero_cle` : sans espaces ni ponctuation, en capitales
    -- (un appel n'existe qu'une fois).
    numero          text not null check (btrim(numero) <> ''),
    numero_cle      text generated always as (upper(regexp_replace(numero, '[^A-Za-z0-9]', '', 'g'))) stored,
    -- Société du magasin (le compte « 401FRODIS » de TTM) ; vide = non reconnue.
    societe_id      bigint null references societe on delete set null,
    date_appel      date null,
    compte          text null,
    periode_debut   date null,
    periode_fin     date null,
    -- Conditions imprimées (« Virement à 45 jours fin de mois »).
    conditions      text null,
    total_ht        numeric(14, 2) null,
    total_tva       numeric(14, 2) null,
    total_ttc       numeric(14, 2) null,
    -- Identité de TTM imprimée sur l'appel : {nom, adresse, tva, siret}.
    emetteur        jsonb not null default '{}',
    source          text not null check (source in ('mail', 'pdf', 'formulaire')),
    -- Document lu. Sans clé étrangère : la réinitialisation vide `document` (`truncate`) ; elle remet ce lien à zéro.
    document_id     bigint null,
    -- Copie du PDF de l'appel (volume des fichiers, `appels-ttm/<id>.pdf`) : aperçu, page jointe à la facture.
    pdf_chemin      text null,
    pdf_sha256      text null,
    -- `ouvert` : à facturer ; `deja_facture` : facturé hors GMFlow (compte dans le solde, jamais refacturé) ;
    -- `ecarte` : mis de côté.
    statut          text not null default 'ouvert' check (statut in ('ouvert', 'deja_facture', 'ecarte')),
    facture_externe text null,
    -- Facture de rachat créée par GMFlow (brouillon ou émise).
    facture_id      bigint null references facture_emise on delete set null,
    note            text null,
    cree_par        bigint null references utilisateur on delete set null,
    cree_le         timestamptz not null default now(),
    modifie_le      timestamptz not null default now(),
    check (periode_fin is null or periode_debut is null or periode_fin >= periode_debut)
);
create unique index appel_ttm_numero on appel_ttm (numero_cle);
create index appel_ttm_societe on appel_ttm (societe_id, date_appel desc);
create index appel_ttm_facture on appel_ttm (facture_id) where facture_id is not null;

create table appel_ttm_ligne (
    id          bigint generated always as identity primary key,
    appel_id    bigint not null references appel_ttm on delete cascade,
    rang        int not null,
    -- Date d'enlèvement imprimée sur la ligne.
    date_ligne  date null,
    matiere     text not null,
    quantite    numeric(14, 3) null,
    unite       text not null default 'T',
    prix_tonne  numeric(14, 4) null,
    montant_ht  numeric(14, 2) null,
    unique (appel_id, rang)
);

-- Prix à la tonne connus par matière : servent à contrôler un appel (écart = alerte), jamais à
-- remplacer un prix absent.
create table tarif_rachat (
    id          bigint generated always as identity primary key,
    matiere     text not null check (btrim(matiere) <> ''),
    prix_tonne  numeric(14, 4) not null check (prix_tonne >= 0),
    debut       date not null default date '2000-01-01',
    fin         date null,
    cree_le     timestamptz not null default now(),
    check (fin is null or fin >= debut)
);
create unique index tarif_rachat_matiere_debut on tarif_rachat (lower(btrim(matiere)), debut);
