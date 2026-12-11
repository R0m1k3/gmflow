-- Module Facturation, lot « envoi » (0.18.0) : envoi d'une facture émise au client depuis la boîte
-- mail de la société émettrice, dépôt Dext/Yooz, journal d'envoi et paiement. Ajouts seulement.

-- Paiement posé à la main (statut `payee`) : date et montant reçus. Ces colonnes ne font pas partie
-- de celles que `facture_emise_figee` protège : le suivi bouge, la facture non.
alter table facture_emise
    add column payee_le     date null,
    add column montant_paye numeric(14, 2) null,
    add constraint facture_emise_paiement check ((payee_le is null) = (montant_paye is null));

-- Un envoi demandé par un clic (jamais automatique). `canal` :
--   client       : mail au client, depuis la boîte de la société émettrice ;
--   depot_vente  : dépôt dans le Dext/Yooz de la société émettrice (facture de vente) ;
--   depot_achat  : dépôt dans le Dext/Yooz de la société cliente (facture d'achat, RTMP) ;
--   essai        : message d'essai vers un administrateur (rien n'est envoyé au client).
-- Le message est figé à la demande (destinataires, objet, texte) : modifier le client plus tard
-- ne change pas ce qui est parti. `attente` -> `en_cours` (réservation avant le SMTP) -> `envoye`
-- ou `erreur` ; une relance remet un envoi en erreur à `attente`.
create table envoi_facture (
    id             bigint generated always as identity primary key,
    -- Sans facture : essai d'un client qui n'a encore rien reçu.
    facture_id     bigint null references facture_emise on delete cascade,
    client_id      bigint not null references client_facture on delete restrict,
    societe_id     bigint not null references societe on delete restrict,
    canal          text not null check (canal in ('client', 'depot_vente', 'depot_achat', 'essai')),
    etat           text not null default 'attente' check (etat in ('attente', 'en_cours', 'envoye', 'erreur')),
    boite_id       bigint null references boite_mail on delete set null,
    destinataires  text[] not null default '{}',
    copie          text[] not null default '{}',
    objet          text null,
    corps          text null,
    -- Dépôt : adresse et outil de la société qui reçoit (copiés à la demande).
    adresse_depot  text null,
    outil_depot    text null,
    message_id     text null,
    message        text null,
    auteur_id      bigint null references utilisateur on delete set null,
    demande_le     timestamptz not null default now(),
    pris_le        timestamptz null,
    termine_le     timestamptz null
);
create index envoi_facture_facture on envoi_facture (facture_id, id desc);
create index envoi_facture_etat on envoi_facture (etat, id desc);
