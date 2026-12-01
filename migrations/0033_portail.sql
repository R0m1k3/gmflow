-- Portails fournisseurs : une boîte peut être un portail (EasyRé@ pour JJA) au lieu d'un serveur
-- IMAP. Ses `dossiers` sont alors les codes magasin relevés (`26662-1`).
-- Règle : une migration ne fait qu'ajouter (voir CLAUDE.md).

alter table boite_mail add column if not exists portail text null check (portail in ('easyrea'));

-- Dernier essai de relève, réussi ou non : un portail en erreur n'est pas réinterrogé toutes les
-- 5 minutes (`planif::PORTAIL_MINUTES`).
alter table boite_mail add column if not exists derniere_tentative timestamptz null;
