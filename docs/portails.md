# Portails fournisseurs

Certains fournisseurs déposent leurs pièces sur leur site au lieu de les envoyer par mail. Une
boîte `boite_mail` dont `portail` n'est pas nul est relevée par le connecteur de ce portail au lieu
d'IMAP ; chaque pièce entre comme un mail reçu (EML construit, pièce jointe), donc la lecture, la
société, le rapprochement, Dext et Logiflow fonctionnent sans rien changer.

## Fonctionnement commun
- `boite_mail.portail` : `easyrea` (migration 0033) ; `serveur` = `easyrea.com`, port 443, pas de SMTP.
- `dossiers` = codes magasin relevés (`26662-1`) ; « Essayer la connexion » (`test_boite`) liste les
  magasins du compte dans `dernier_test.dossiers_detail`, comme des dossiers IMAP.
- Une boîte appartient à une société (droits des responsables) : un compte qui couvre deux sociétés
  s'ajoute deux fois, chaque boîte avec son magasin.
- Relève (`worker/src/portail.rs`) : au plus toutes les 30 min, en erreur comme en succès
  (`planif::PORTAIL_MINUTES`, colonne `derniere_tentative`). Période : pièces datées du 1er du mois
  de la première relève du magasin moins `reprise_mois`, jamais avant `reprise_depuis` ; les relèves
  suivantes regardent les 60 derniers jours sans passer sous ce plancher. Une pièce déjà vue (même Message-ID
  `<portail.magasin.numero@portail.gmflow>`) n'est pas retéléchargée.
- Mails rangés `document_seul` par `regle`, `tri_etat = trie` : ni tri par Claude ni réponse ;
  absents de `GET /api/mails`. `mail_boite.dossier` = code magasin, `uid` nul.
- Erreurs : identifiants refusés = refus d'authentification (pause après 3) ; page web au lieu des
  données (anti-robot) ou magasin absent du compte = erreur notée sur la boîte.

## EasyRé@ (JJA) — `gmflow-core/src/portail/easyrea.rs`
- API `https://api-prod.easyrea.com/private/api/easyrea` (`GMFLOW_EASYREA_URL` en test) ; connexion
  `POST /user/login` (formulaire `login`, `password`), cookies `token` et `xsrf-token`, en-tête
  `X-CSRF-Token`. Magasins : `GET /user/stores`.
- Factures et avoirs : `POST /magasins/{code}/{suffixe}/commandes/commandesX3` statut `FACTUREE`
  (`avoir` vrai pour un avoir), puis `verifier/FACTUREE/{n}` → `archiveTicket` et
  `fichier/agice/FACTUREE/{n}/{ticket}` (PDF).
- BL : même liste, statut `BON_TRANSPORT` ; une pièce par numéro de BL, export Excel
  `/fo/commande/export/xls/…?numBonLivraisons=<un BL>` (xlsx).
  La liste n'a pas de date : un BL est daté par la date de commande de sa référence client
  (`REA20261128FX`), et retenu jusqu'à 31 jours avant le début de la période.
- Essai réel (lecture seule) : `EASYREA_LOGIN=… EASYREA_MDP=… cargo test -p gmflow-core vrai_portail -- --ignored --nocapture`.

## Ajouter un portail
1. Une valeur de plus dans la contrainte de `boite_mail.portail` (migration), dans
   `portail::PORTAILS` et `vocabulaire::Portail`.
2. Un module `gmflow-core/src/portail/<nom>.rs` (connexion, magasins, pièces, téléchargement).
3. Le choix du connecteur dans `worker/src/portail.rs` et `test_boite::tester_portail`.
4. La page d'ajout `web/src/routes/reglages/boites/portail/`.
