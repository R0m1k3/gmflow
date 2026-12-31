# Export des BL et des factures vers BO Phénix

Sur la fiche d'un BL lu, ou d'une facture lue (fournisseurs qui n'envoient pas de BL ; pas les avoirs), le bloc **Export Phénix** propose deux fichiers Excel, aux en-têtes des
modèles du magasin :

| Fichier | Sert à | Colonnes remplies |
|---|---|---|
| **Matrice d'intégration** (onglet `Feuil1`) | intégrer la commande ; le fournisseur se choisit dans Phénix | une rangée par ligne du BL, telle quelle (un lot reste sa ligne) : `GENCOD`, `REFERENCE`, `QTECDE`, `PA`, `REMISE ` (avec l'espace du modèle) |
| **Trame BO Phénix** (onglet `TRAME MODELE`, en premier) | créer les fiches produits **qui n'existent pas** au magasin | N° de ligne, Fournisseur (code BO Phénix), réf., gencod, libellé, colisage, quantité à commander, prix d'achat, DEEE HT, Ecomob HT, PV conseillé ; pour un lot créé : ses composants (voir « Lots »). Prix de vente et famille laissés vides : le magasin les saisit. TVA vide aussi, sauf pour les fournisseurs réglés « Trame Phénix : colonne TauxTva : taux lu sur la pièce » (`fournisseur.tva_trame`, ou celui du groupe) : taux imprimé sur la ligne, alerte s'il manque |

## Règles

- **Facture avec détail Excel** (STOF, CMP : la même facture envoyée aussi en Excel ou CSV, dans
  le même mail ou plus tard) : le tableur devient le *détail* de la facture PDF et ses lignes
  remplacent celles lues sur le PDF (`gmflow_core::detail`). Le tableur est mis de côté, seul le
  PDF part en compta. Un tableur seul reste une facture. Fiche fournisseur > « Factures : ce que le
  fournisseur envoie » : automatique, « Le PDF, puis le détail en Excel » (la carte Export Phénix
  dit que l'Excel n'est pas encore arrivé) ou « L'Excel seul » (jamais de détail).

- **Trame = toute la pièce** (règle de Michael, 8 décembre 2026) : tous les articles du BL ou de
  la facture, connus du magasin ou non, une fois chacun (un article sur deux lignes du BL : une
  rangée, quantités additionnées) ; un lot à créer y est suivi de ses composants, un lot existant
  ou « ne pas créer » n'a que sa ligne. Toutes les rangées sont numérotées (`NUMERO LIGNE`). Pas
  de code article (Codein), sauf la mère d'un lot connu sans composants que l'on crée.
- **Référence et/ou gencod** : réglage par fournisseur (fiche fournisseur > « Export Phénix :
  colonnes reprises du BL » : les deux, référence seulement ou gencod seulement ; une marque sans
  réglage suit son groupe). Vaut pour la matrice et la trame.
- **Prix d'achat remisé dans la trame** (demande de Michael, 18 décembre 2026) : la trame prend le
  prix d'achat net, remise de ligne déduite (DISTRIFIL : 2,13 − 25 % = 1,5975), lots et composants
  compris (`export_phenix::prix_achat_net`). La matrice garde le prix brut et la remise à part
  (colonne `REMISE `).
- **Tout vient du BL** : prix d'achat brut HT, remise de ligne, quantités, DEEE / Ecomob
  (selon ce que le BL imprime ; dans la trame, 0 quand le BL n'en donne pas), PV conseillé. Le prix de vente et la famille d'un nouveau produit restent vides : le magasin les fixe.
- **Quantité** en unités = colis × PCB quand le BL donne les deux, sinon la quantité imprimée.
- **Prix par colis** : ramené à l'unité quand le montant de la ligne montre que le prix imprimé
  est celui du colis. Sans prix unitaire : montant ÷ quantité (déjà net, sans remise en plus).
- **Carton dans la désignation** (« Monster 500 ml x 12 », Qté 1 à 18,24 €) : sans colis lu,
  quand le PCB vaut le « x N » de la désignation et que quantité × prix = montant de la ligne,
  une quantité inférieure à N compte des cartons : quantité = Qté × N, prix d'achat = prix ÷ N,
  et la ligne n'est pas un lot. Qté de N ou plus (cartons ou unités ?) : exportée telle
  qu'imprimée, avec une alerte (`export_phenix::carton`).
- **Présentoir vendu à l'unité** (`export_phenix::presentoir`, liste `VENDUS_AU_PRESENTOIR` par
  gencod, un article à la fois, sur demande de Michael) : PYRAGRIC P052189 « CLAC'DOIGT® LE TIGRE®
  PRESENTOIR X 50 BOITES », facturé au présentoir, vendu à la boîte. Quantité facturée × N et prix
  d'achat ÷ N (N = le « x N » de la désignation), pas un lot.
## Lots (`gmflow_core::lots`, bloc « Lots » de la fiche)

- **Un lot** : une ligne dont le fournisseur donne les composants (BL JJA en Excel : feuille
  « détail gencod fille », filles avec un prix d'achat), ou dont la désignation le laisse penser
  (le mot « lot », « SET … », un multiple « X3 », « 4X », « (x6) » ; pas les dimensions « 30x40 »).
  Filles sans prix (« - ») : un assortiment, pas un lot.
- **États** : *existe* (connu du magasin avec ses composants : rien à créer) ; *nouveau*
  (inconnu) : délotage proposé, à décider ; *sans composants* (connu du magasin comme un seul
  article) : rien à décider, la ligne reste un article, « Déloter » possible (16 décembre 2026) ; *identique* (le fournisseur détaille ses articles mais pas celui-ci en composants
  distincts : lot de produits identiques, pas de délotage, Phénix le refuse).
- **Composants proposés** : ceux du fournisseur (JJA : gencod, prix d'achat, PV conseillé ; le
  centime d'arrondi qui manque pour retomber sur le prix du lot va sur le plus grand) ; sinon
  GMFlow lit leur nombre dans la désignation et répartit le prix d'achat et le PV conseillé du lot
  selon la taille (poids 1, 2, 3…). Classés du plus petit au plus grand (prix d'achat croissant) :
  T1, T2… Modifiables dans le bloc Lots avant de créer.
- **Décision** (bloc Lots, `lot_decision`) : « Créer le lot » ou « Ne pas créer » (le lot reste un
  seul article). Tant qu'un lot attend sa décision, la trame n'est pas téléchargeable (la matrice
  l'est). La décision vaut pour l'article chez ce fournisseur (`article_memoire`, clés gencod et
  référence, la plus récente l'emporte) : reprise sur les pièces suivantes et après une relecture,
  composants saisis recalés sur le prix du lot de la pièce. Revenir dessus l'efface pour toutes
  les clés de l'article.
- **Bloc Lots** (`web/src/lib/ui/DocLots.svelte`, au-dessus du bloc Export Phénix) : une ligne par
  lot (désignation ; état · composants · PA), « Créer | Ne pas créer » à droite (re-cliquer le choix
  fait = `DELETE`, le lot redevient à décider) ; la ligne se déplie sur les composants (PA, PV
  conseillé modifiables, gencod aussi pour des composants proposés ou saisis, « Ajouter un
  composant », total comparé au prix du lot). « Tout créer » : lots à décider ayant au moins deux
  composants. Lot existant ou identique : étiquette, sans choix. Articles connus du magasin sans
  composants : repliés en fin de bloc (sauf ceux délotés, toujours visibles), un seul bouton
  « Déloter », puis « Annuler le délotage » (`DELETE`). Chaque ligne affiche son état
  (`etatDecision`) : « À décider », « Créé en n », « Un seul article », « Non déloté »,
  « Déloté en n », ou « Composants à saisir ». Un refus s'affiche sur la ligne. Trame commune :
  le n° du BL d'origine est donné.
- **Dans la trame**, un lot créé : la ligne mère telle que sur le BL (quantité, colisage, prix,
  éco-participation), puis chaque composant : `NUMERO DE LOT` = n° de ligne de la mère, réf. de la
  mère + `/1`, `/2`…, libellé de la mère sans sa marque de quantité (`X4`, `X 4`) + ` T1`, ` T2`…, gencod du composant, colisage 1, prix
  d'achat, PV conseillé ; ni quantité (elle est sur la mère) ni éco-participation (Phénix la
  calcule). La mère et ses composants ont un fond de couleur, différent d'un lot à l'autre (vert,
  jaune, bleu pâles).

- **Facture à plusieurs BL** : la trame est un seul fichier avec les lignes de tous les BL liés à
  la facture (liens non défaits, BL non écartés), BL après BL dans l'ordre de leur date, que
  l'on parte d'un de ces BL ou de la facture (`export_phenix::trame_commune`). Le fichier porte
  les n° des BL (« LIDIS - 0034857 + 0034912.xlsx » ; au-delà de 4 BL, les 3 premiers puis
  « + N autres » ; sans BL reçu, le n° de BL cité par la facture, sinon le n° de la facture). Il n'est téléchargeable que quand chaque BL est
  lu et cherché au magasin. Les alertes des lignes d'un autre BL citent son n°. Un BL lié à
  plusieurs factures suit celle qui a le plus de BL. La matrice reste celle de la pièce ouverte.
- **BL + facture réunis** (0.24.0, `export_phenix::reunir` / `trame_reunie`) : dès qu'un BL est lié
  à une facture dont les lignes sont lues, même avec un seul BL, la trame réunit les deux pièces
  (depuis le BL comme depuis la facture : même fichier, au même nom : le n° du BL).
  - Appariement, dans cet ordre : gencod (zéros de tête ignorés), référence (normalisée : sans
    espaces ni tirets, majuscules), désignation (normalisée). Deux gencods différents ne sont
    jamais le même article. Plusieurs lignes de BL du même article se réunissent à une ligne de
    facture.
  - Ligne réunie : identité du BL (gencod, référence, désignation, colisage, lot décidé sur sa
    ligne) ; quantité, prix d'achat, remise, éco-participation et TVA de la facture. Les règles
    carton (« x N », quantité < N), présentoir et colis × PCB s'appliquent sur la ligne de la
    **facture**, qui a les prix, avec le gencod et le colisage du BL (cas MyCandyShop : BL « Qté 1 »
    sans prix, facture « 1 × 19,32 € » = 12 × 1,61 €).
  - Article sur une seule pièce : repris, avec l'alerte « absent de la facture » ou « absent du BL » ;
    quantité du BL (en unités, ou en cartons × PCB) ≠ quantité facturée : alerte. Les alertes de la
    pièce ouverte gardent leur rang, celles de l'autre pièce citent son n°.
  - Facture sans ligne lue, avec un seul BL : trame du BL seule, comme avant. La matrice reste celle
    de la pièce ouverte (c'est la commande telle que la pièce la porte : y mêler les prix de la
    facture changerait aussi les lignes qu'elle contient).
  - Un lot reste identifié par la ligne du BL (`lot_decision.ligne_id`) ; un lot présent seulement
    sur la facture l'est par la ligne de la facture.
- **BL sans aucun prix et sans facture réunie** : `prix_absents` (état de l'export) ; une seule
  alerte « Prix absents du BL : la trame sera complète quand la facture arrivera » remplace les
  « prix d'achat absent du BL » ligne à ligne, et l'interface demande confirmation avant de
  télécharger la trame. Aucun carton n'est converti sans facture : jamais de PCB ni de quantité
  inventés.

## Contrôle de la trame (`gmflow_core::controle_trame`, 0.23.0)

Avant son téléchargement, la trame est contrôlée deux fois ; le résultat est dans l'état de l'API
(`GET /api/documents/:id/export-phenix`, champ `controle`) et affiché dans le bloc Export Phénix.

**1. Arithmétique (gratuite, à chaque affichage).**
- Total : Σ Qté × PrixAchat (+ éco-participations) de la trame comparé au HT de la pièce, avec les
  mêmes variantes que `controles::lignes_font_le_ht` (remise de pied, annexes, port), ou à la somme
  des montants de ligne lus (le HT lu peut porter une convention du fournisseur : JJA +1 %). Écart
  au plus proche des deux : au-delà de 1,5 % du HT = grave ; en deçà = à regarder.
- Ligne : quantité × prix (× remise) = montant imprimé (quantité, colis ou unités acceptés) ; rangée :
  Qté × PrixAchat = Σ des montants du même article. Un article imprimé = une rangée (moins de rangées
  que d'articles distincts = grave).
- Pas de total comparé (note affichée) : BL sans prix d'achat, total HT non lu, pièce lue en partie.

**2. Relecture par Claude (automatique).** Tâche `controle_trame` de la file `claude` : la trame (CSV)
et le texte de la pièce (PDF joint si le texte manque), réponse `--json-schema` (lignes conformes,
écarts avec valeur de la trame / valeur imprimée / preuve, articles manquants, rangées en trop,
total). Déclenchée à la fin de la recherche au magasin et quand l'empreinte de la trame change
(table `controle_trame`, migration 0045, une ligne par pièce, ou par facture pour une trame commune) ;
reprise toutes les 5 minutes si elle échoue (5 tentatives). Réglage `parametre.claude_reglages`
tâche `controle_trame` (sonnet / low par défaut) ; comptée dans la limite d'appels du jour ; chaque
appel est dans le journal `appel_claude` avec son coût. Lot à décider : pas de contrôle.

**Confirmation.** `GET …/export-phenix/trame` répond 409 s'il y a un écart grave (arithmétique ou
Claude) sauf avec `?confirme=true` (« Télécharger quand même »). `POST …/export-phenix/controle` force
une nouvelle relecture. L'accès de diagnostic télécharge toujours la trame.

## Recherche au magasin

Après la lecture d'un BL ou d'une facture (et sur « Chercher de nouveau »), le worker cherche **chaque** ligne sur le
serveur du magasin (Apiflow, Réglages > Serveur du magasin) : par gencod (tous les GTIN de
l'article), sinon par référence fournisseur chez les codes BO Phénix de la fiche (puis groupe,
puis marques) — filtre `ref` d'Apiflow, chaque candidat revérifié sur sa fiche. Pour un article
trouvé qui est un lot présumé ou détaillé par le fournisseur, `GET /api/appro/article/:id` donne ses composants, puis
`/api/articles/:id/referentiel` le détail de chacun. Le résultat est gardé par ligne
(`ligne_document.magasin`) ; `document.magasin_demande_le` / `magasin_verifie_le` /
`magasin_erreur` disent où en est la recherche.

Tant que la recherche n'est pas faite sans erreur, les deux boutons restent grisés (la trame ne
saurait pas quels articles sont nouveaux). Sans serveur du magasin configuré, les fichiers sont
téléchargeables, tous les articles pris pour nouveaux (alerte affichée).

API : `GET /api/documents/{id}/export-phenix` (état, alertes), `POST …/verifier`,
`GET …/matrice` et `GET …/trame` (fichiers) ; `GET /api/documents/{id}/lots` (lots de la trame),
`PUT /api/documents/{id}/lots/{ligne_id}` (`{ "creer": bool, "enfants"?: [...] }`) et `DELETE`
(revenir sur la décision).

Les BL lus avant cette version n'ont ni gencod ni colisage : « Relire en détail ».

Une facture suit exactement les mêmes règles qu'un BL : « BL » ci-dessus vaut aussi pour la facture
(quantités, prix et remises lus sur la facture). Quand le fournisseur envoie aussi un BL, exporter
l'un ou l'autre, pas les deux.
