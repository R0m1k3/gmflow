-- Module Facturation, onglet « Palettes BMB » (0.26.0) : rachat de nos palettes par BMB.
-- Une facture de palettes a sa propre nature : « rachat » est celle des appels TTM (appel joint).
alter table facture_emise drop constraint facture_emise_nature_check;
alter table facture_emise add constraint facture_emise_nature_check
    check (nature in ('libre', 'rtmp', 'rachat', 'palettes'));

-- Prix HT d'une palette, réglé dans Réglages > Facturation (table vide au départ : aucun prix inventé).
-- Une facture garde le prix du jour où son brouillon est créé.
create table tarif_palette (
    type        text primary key check (type in ('europe', 'perdue')),
    prix_ht     numeric(14, 4) not null check (prix_ht > 0),
    modifie_le  timestamptz not null default now()
);
