# Portails fournisseurs (EasyRé@ / JJA) — conception

## Pourquoi
Certains fournisseurs (JJA d'abord, d'autres à venir) n'envoient plus leurs pièces par mail :
factures, avoirs et BL sont à télécharger sur leur portail. Un seul compte EasyRé@ couvre les
deux magasins (Houdemont 26662-1 → NANCY DIFFUSION, Frouard 12425-0 → FROUARD DISTRIBUTION).

## Approches
1. **Portail = boîte d'un type particulier** (choisie par Michael) : chaque pièce entre comme un
   mail reçu avec la pièce jointe ; toute la chaîne existante (lecture, société, rapprochement,
   Dext, Logiflow) sert telle quelle.
2. Source « portail » à part des mails : plus propre, deux à trois fois plus de travail, risque sur
   la chaîne de lecture. Écartée.
3. Robot navigateur : seulement pour un portail sans API. Écartée comme base.

## Décisions
- `boite_mail.portail` (`null` = IMAP, `'easyrea'`). Une boîte appartient à une société (droits des
  responsables) : **une boîte portail par société**, mêmes identifiants, et `dossiers` = codes
  magasin relevés (`26662-1`). « Essayer la connexion » liste les magasins du compte (comme les
  dossiers IMAP) ; on coche celui de la société.
- Relève au plus une fois par heure (la planification passe toutes les 5 min).
- Pièces : liste « FACTUREE » (factures et avoirs, `avoir` vrai) → PDF officiel ; liste
  « BON_TRANSPORT » (BL en cours) → export Excel (lu comme tableur, lignes exactes). PDF du BL non
  joint (deux documents pour un même BL sinon).
- Chaque pièce = un mail synthétique (EML construit) : `Message-ID`
  `<easyrea.<magasin>.<numero>@portail.gmflow>` (déduplication par l'unicité existante),
  expéditeur `JJA (EasyRé@) <portail@easyrea.com>`, objet « Facture JJASA… », « Avoir … », « BL … ».
  Rangé `categorie = 'document_seul'`, `categorie_par = 'regle'`, `tri_etat = 'trie'` : pas de tri
  Claude ni de réponse. `mail_boite.dossier` = code magasin, `uid` null.
- Reprise : à la première relève, pièces datées du **1er du mois courant moins `reprise_mois`**
  (défaut 0 pour un portail = 1er du mois courant), jamais avant `reprise_depuis`. Ensuite : pièces
  des 60 derniers jours (celles déjà vues ne sont pas retéléchargées).
- Liste des Mails : boîtes portail masquées ; la pièce dit « reçue par EasyRé@ ».
- Erreurs : identifiants refusés → `RefusAuth` (pause après 3 refus, comme IMAP) ; site muet ou
  anti-robot → erreur notée sur la boîte (alerte existante).
- Mot de passe chiffré comme celui des boîtes mail.

## Hors champ
- BL des commandes déjà facturées avant la première relève (non repris).
- Choix du code BO JJA (J009/J012) : inchangé (fiche fournisseur).
- Autres portails : un connecteur par portail, à ajouter au même endroit.
