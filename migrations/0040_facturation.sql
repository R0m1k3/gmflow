-- Module Facturation (0.17.0) : factures émises par nos sociétés. Ajouts seulement.
-- Les tables `contrat_facture` (RTMP, lot 2) et `tarif_rachat` (TTM, lot 4) viendront avec leurs lots.

-- Ce qu'il faut à une société pour émettre.
alter table societe
    add column forme_juridique      text null,
    add column capital              numeric(14, 2) null,
    add column rcs                  text null,
    add column adresse_emission     text null,
    add column telephone            text null,
    add column courriel_facturation text null,
    add column site_web             text null,
    add column iban                 text null,
    add column bic                  text null,
    add column prefixe_facture      text not null default 'FA' check (prefixe_facture ~ '^[A-Z]{1,4}$'),
    add column prefixe_avoir        text not null default 'AV' check (prefixe_avoir ~ '^[A-Z]{1,4}$'),
    add column code_site            text null,
    add column emettrice            bool not null default false,
    add column holding              bool not null default false,
    -- Boîte mail qui enverra les factures (lot 3).
    add column boite_envoi_id       bigint null references boite_mail on delete set null;

-- Tiers facturés (TTM, nos propres sociétés pour la RTMP...).
create table client_facture (
    id              bigint generated always as identity primary key,
    raison_sociale  text not null,
    adresse         text not null default '',
    siret           text null,
    tva             text null,
    -- Code client des factures (« CU2410-00002 »).
    code_client     text null,
    -- Envoi (lot 3) : destinataires, copie, objet et texte du message.
    courriels       text[] not null default '{}',
    copie           text[] not null default '{}',
    modele_objet    text null,
    modele_corps    text null,
    -- Le client est une de nos sociétés / un fournisseur déjà connu (TTM).
    societe_id      bigint null references societe on delete set null,
    -- Sans clé étrangère : la réinitialisation vide `fournisseur` (`truncate`) ; elle remet ce lien à zéro.
    fournisseur_id  bigint null,
    archive         bool not null default false,
    cree_le         timestamptz not null default now()
);

-- Dernier numéro attribué par société et par année (repart de zéro chaque 1er janvier).
-- Seul point d'attribution des numéros : `numero::attribuer`.
create table compteur_facture (
    societe_id  bigint not null references societe on delete restrict,
    annee       int not null check (annee between 2000 and 2999),
    dernier     int not null check (dernier >= 0),
    primary key (societe_id, annee)
);

create table facture_emise (
    id                  bigint generated always as identity primary key,
    societe_id          bigint not null references societe on delete restrict,
    client_id           bigint not null references client_facture on delete restrict,
    type                text not null default 'facture' check (type in ('facture', 'avoir')),
    nature              text not null default 'libre' check (nature in ('libre', 'rtmp', 'rachat')),
    statut              text not null default 'brouillon'
                        check (statut in ('brouillon', 'emise', 'envoyee', 'payee', 'annulee')),
    -- Attribués à l'émission seulement : `FA2612-0040` = annee_seq 2026, numero_seq 40.
    numero              text null,
    annee_seq           int null,
    numero_seq          int null,
    date_facture        date not null,
    date_echeance       date null,
    conditions          text not null default 'À réception',
    periode_debut       date null,
    periode_fin         date null,
    categorie           text not null default 'service' check (categorie in ('service', 'livraison', 'mixte')),
    autoliquidation     bool not null default false,
    mentions            text null,
    total_ht            numeric(14, 2) not null default 0,
    total_tva           numeric(14, 2) not null default 0,
    total_ttc           numeric(14, 2) not null default 0,
    avoir_de            bigint null references facture_emise on delete restrict,
    -- Lots 2 et 4 : appel à facture lu (TTM) et contrat (RTMP).
    -- Sans clé étrangère : la réinitialisation vide `document` (`truncate`) ; elle remet ce lien à zéro.
    appel_document_id   bigint null,
    contrat_id          bigint null,
    pdf_chemin          text null,
    pdf_sha256          text null,
    xml_sha256          text null,
    emise_le            timestamptz null,
    emise_par           bigint null references utilisateur on delete set null,
    cree_par            bigint null references utilisateur on delete set null,
    cree_le             timestamptz not null default now(),
    modifie_le          timestamptz not null default now(),
    check ((statut = 'brouillon') = (numero is null)),
    check ((numero is null) = (numero_seq is null)),
    check (periode_fin is null or periode_debut is null or periode_fin >= periode_debut)
);
-- Un numéro n'existe qu'une fois par société, et un rang de la suite n'est donné qu'une fois.
create unique index facture_emise_numero on facture_emise (societe_id, numero) where numero is not null;
create unique index facture_emise_rang on facture_emise (societe_id, annee_seq, numero_seq) where numero_seq is not null;
create index facture_emise_client on facture_emise (client_id);
create index facture_emise_avoir_de on facture_emise (avoir_de) where avoir_de is not null;
create index facture_emise_date on facture_emise (date_facture desc, id desc);

create table facture_emise_ligne (
    id                bigint generated always as identity primary key,
    facture_id        bigint not null references facture_emise on delete cascade,
    rang              int not null,
    designation       text not null,
    detail            text null,
    quantite          numeric(14, 3) not null default 1,
    unite             text null,
    prix_unitaire_ht  numeric(14, 4) not null default 0,
    taux_tva          numeric(6, 3) not null default 20,
    total_ht          numeric(14, 2) not null default 0,
    unique (facture_id, rang)
);

create table facture_emise_journal (
    id          bigint generated always as identity primary key,
    facture_id  bigint not null references facture_emise on delete cascade,
    action      text not null,
    par         bigint null references utilisateur on delete set null,
    detail      jsonb not null default '{}',
    le          timestamptz not null default now()
);
create index facture_emise_journal_facture on facture_emise_journal (facture_id, id);

-- Une facture émise ne change plus (la correction passe par un avoir) : la base le garantit aussi,
-- au cas où un chemin de code l'oublierait. Seuls le statut de suivi (envoyée, payée, annulée) et
-- la date de modification bougent.
create function facture_emise_figee() returns trigger language plpgsql as $$
begin
    if old.statut <> 'brouillon' and (
        new.societe_id is distinct from old.societe_id
        or new.client_id is distinct from old.client_id
        or new.type is distinct from old.type
        or new.numero is distinct from old.numero
        or new.numero_seq is distinct from old.numero_seq
        or new.annee_seq is distinct from old.annee_seq
        or new.date_facture is distinct from old.date_facture
        or new.date_echeance is distinct from old.date_echeance
        or new.conditions is distinct from old.conditions
        or new.autoliquidation is distinct from old.autoliquidation
        or new.mentions is distinct from old.mentions
        or new.total_ht is distinct from old.total_ht
        or new.total_tva is distinct from old.total_tva
        or new.total_ttc is distinct from old.total_ttc
        or new.pdf_chemin is distinct from old.pdf_chemin
        or new.pdf_sha256 is distinct from old.pdf_sha256
        or new.xml_sha256 is distinct from old.xml_sha256
        or new.avoir_de is distinct from old.avoir_de
    ) then
        raise exception 'facture émise : modification refusée (émettre un avoir)' using errcode = 'check_violation';
    end if;
    return new;
end $$;
create trigger facture_emise_figee_maj before update on facture_emise
    for each row execute function facture_emise_figee();

create function facture_emise_suppression() returns trigger language plpgsql as $$
begin
    if old.statut <> 'brouillon' then
        raise exception 'facture émise : suppression refusée' using errcode = 'check_violation';
    end if;
    return old;
end $$;
create trigger facture_emise_suppression_avant before delete on facture_emise
    for each row execute function facture_emise_suppression();

create function facture_emise_ligne_figee() returns trigger language plpgsql as $$
declare
    s text;
begin
    select statut into s from facture_emise
        where id = case when tg_op = 'DELETE' then old.facture_id else new.facture_id end;
    -- Facture déjà supprimée (cascade) : rien à protéger.
    if s is not null and s <> 'brouillon' then
        raise exception 'facture émise : lignes figées' using errcode = 'check_violation';
    end if;
    return case when tg_op = 'DELETE' then old else new end;
end $$;
create trigger facture_emise_ligne_figee_maj before insert or update or delete on facture_emise_ligne
    for each row execute function facture_emise_ligne_figee();
