-- Ce que l'on sait d'un article d'un fournisseur, d'une pièce à l'autre (bloc « Lots ») : le créer
-- en lot dans la trame (avec ses composants) ou le laisser en un seul article. Clé de l'article
-- (`lots::cles_article`) : « g:<gencod> » et « r:<RÉFÉRENCE> » ; une décision est notée sous les
-- deux clés de la ligne (la facture n'a parfois que la référence, le BL le gencod). Survit aux
-- relectures ; « revenir sur la décision » d'une pièce l'efface.
create table article_memoire (
    fournisseur_id bigint not null references fournisseur (id) on delete cascade,
    cle text not null,
    lot_creer boolean not null,
    lot_enfants jsonb,
    decide_par bigint references utilisateur (id) on delete set null,
    decide_le timestamptz not null default now(),
    primary key (fournisseur_id, cle)
);

-- Décisions déjà prises sur les pièces : la plus récente par article.
insert into article_memoire (fournisseur_id, cle, lot_creer, lot_enfants, decide_par, decide_le)
select distinct on (fournisseur_id, cle) fournisseur_id, cle, creer, enfants, decide_par, decide_le
from (
    select doc.fournisseur_id, 'g:' || regexp_replace(l.gencod, '\s', '', 'g') as cle,
           d.creer, d.enfants, d.decide_par, d.decide_le
    from lot_decision d
    join ligne_document l on l.id = d.ligne_id
    join document doc on doc.id = l.document_id
    where doc.fournisseur_id is not null
      and regexp_replace(coalesce(l.gencod, ''), '\s', '', 'g') <> ''
    union all
    select doc.fournisseur_id, 'r:' || upper(btrim(l.reference)) as cle,
           d.creer, d.enfants, d.decide_par, d.decide_le
    from lot_decision d
    join ligne_document l on l.id = d.ligne_id
    join document doc on doc.id = l.document_id
    where doc.fournisseur_id is not null and btrim(coalesce(l.reference, '')) <> ''
) x
order by fournisseur_id, cle, decide_le desc;
