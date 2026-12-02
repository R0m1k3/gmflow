-- Détail tableur d'une facture : certains fournisseurs envoient, avec ou après la facture PDF,
-- la même facture en Excel/CSV. Le tableur n'est alors pas une seconde facture : il devient le
-- « détail » du PDF (ses lignes remplacent celles lues sur le PDF), mis de côté (`etat = 'ignore'`)
-- et jamais envoyé à Dext/Yooz. Voir `gmflow_core::detail`.
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

alter table document add column if not exists detail_de bigint null
    references document on delete set null;
create index if not exists document_detail_de on document (detail_de) where detail_de is not null;

-- Factures en Excel du fournisseur : null = automatique (un tableur au même n° qu'une facture PDF
-- en devient le détail) ; « pdf_puis_excel » = le détail Excel suit toujours le PDF (la facture
-- l'attend pour l'export Phénix) ; « excel_seul » = le tableur est toujours la facture.
alter table fournisseur add column if not exists factures_excel text null
    check (factures_excel in ('pdf_puis_excel', 'excel_seul'));
