# Journal des versions

Ce qui change pour l'utilisateur, version par version. Règles : `docs/versions.md`.

## 0.28.0 — 31 décembre 2026

- **BL et facture proposés sur leur montant et leur date** : quand le montant est le même, ou à 5 %
  près, et que les deux pièces ont 2 mois d'écart au plus, GMFlow les propose en tête de la liste
  « à lier ? », avec la raison (« même montant, 3 jours d'écart »). Utile quand le BL ne porte ni n°
  ni commande (Puckator). Sans date sur la pièce, celle de son mail compte. Le lien reste à valider
  d'un clic.
- Une pièce d'une autre période (BL d'août, facture de décembre) n'est plus proposée, sauf si la
  facture cite le BL ou si la commande est la même.
- **Reliquats d'un BL** (« ON BACK ORDER », « Reliquats », « Reste à livrer » dans un tableur) :
  les articles listés sous ce titre ne sont pas livrés. Ils ne comptent plus dans les lignes, le
  montant du BL ni la trame. Le montant du BL rejoint celui de la facture, et GMFlow propose de
  nouveau de les lier (Puckator).
- Le contrôle de la trame par Claude ne réclame pas ces articles.
- Au démarrage : les BL déjà lus avec leurs reliquats, ni validés ni corrigés à la main, sont relus.

## 0.27.2 — 31 décembre 2026

- **Déloter : on voit enfin si c'est fait** (bloc « Lots » d'un BL ou d'une facture). Chaque ligne
  affiche son état : « Non déloté », puis « ✓ Déloté en 3 » après le clic. Le bouton « Déloter »
  devient alors « Annuler le délotage » : un second clic n'annule plus sans le dire. Les lots
  nouveaux affichent de même « À décider », « Créé en 3 » ou « Un seul article ».
- La ligne ne change plus de place après le clic, et la liste repliée des articles connus du magasin
  dit combien sont délotés et les laisse visibles.
- S'il manque les composants, le message s'affiche sur la ligne et non plus en haut de la fiche.

## 0.27.1 — 31 décembre 2026

- **Nom du fichier de la trame** : « fournisseur - n° de BL.xlsx » (à la place de la date). Trame
  de plusieurs BL : tous leurs n°, « 0034857 + 0034912 » ; au-delà de 4 BL, les 3 premiers puis
  « + N autres ». Facture sans BL reçu : le n° de BL qu'elle cite, sinon son propre n°.

## 0.27.0 — 22 décembre 2026

- **Relances de paiement** : une facture déjà échue jointe à un mail de relance n'est plus une
  facture à contrôler. GMFlow l'écarte (motif « Relance de paiement ») et met le mail dans
  « À répondre », en priorité haute, avec le numéro, le montant, l'échéance, et si la facture était
  déjà arrivée avant ce rappel.
- L'échéance dépassée ne suffit pas : GMFlow cherche un signe de relance dans l'objet, dans le nom
  des pièces ou une lettre de relance jointe ; sans signe, Claude lit le mail. Une facture simplement
  envoyée en retard reste à contrôler.
- Un mail qui n'apporte qu'une lettre de relance passe aussi dans « À répondre ».
- « Remettre à contrôler » annule l'écart ; la pièce n'est alors plus jamais prise pour une relance.
- Au démarrage : les factures encore à contrôler sont vérifiées, et les mails de relance des
  30 derniers jours que personne n'a classés passent dans « À répondre ».

## 0.26.0 — 22 décembre 2026

- **Facturation, nouvel onglet « Palettes BMB »** : BMB rachète nos palettes. On saisit le nombre de
  palettes Europe et de palettes perdues d'un enlèvement ; les totaux se calculent, puis « Facturer et
  envoyer… » émet la facture et l'envoie après une seule confirmation (ou « Garder en brouillon »).
  Les factures BMB de la société choisie en haut sont listées dessous.
- **Réglages > Facturation > Palettes BMB** : le prix HT de chaque palette. Un nouveau prix ne change
  pas les factures déjà créées.
- À faire une fois : régler les deux prix et créer la fiche client de BMB (nom commençant par
  « BMB », adresse, e-mail).

## 0.25.4 — 21 décembre 2026

- **Trame, composants d'un lot** : le libellé des composants T1, T2… perd la marque de quantité
  du lot (« BOITE X4 MAGNETBOX KAKI RAYA » → « BOITE MAGNETBOX KAKI RAYA T1 »), puisque chacun
  est vendu seul. Les dimensions (« 150X40 ») ne sont pas touchées ; la ligne mère garde son
  libellé.

## 0.25.3 — 18 décembre 2026

- **Lot suivi de son détail (TENDANCE)** : sur un BL en Excel, les lignes qui suivent un lot avec
  une référence qui prolonge la sienne (8816104 → 881610401…04), sans montant imprimé, et dont
  quantité × prix redonnent le montant du lot, sont ses composants et plus des articles commandés
  en plus. La trame ne commande que le lot. Les BL déjà lus sont relus au démarrage.
- **Excel GLAMA, onglet « Détail des articles »** : le code article (COSGLOSSBUNNY01) devient la
  référence et le libellé complet la désignation. Les intitulés y sont décalés d'une colonne
  par rapport aux données, et le « Code » 0107 n'est qu'un extrait du gencod. Sur la facture
  PDF, la même référence est reprise au début de la désignation (« COSGLOSSBUNNY01 - GLOSS… »).
  Les tableurs et pièces déjà lus sont repris au démarrage.
- **Gencod mal recopié (CODICO)** : un gencod lu dont la clé de contrôle est fausse est remplacé
  par le seul gencod valide imprimé sur la pièce qui n'en diffère que d'un ou deux chiffres. Dans
  une trame BL + facture, un gencod invalide n'empêche plus de réunir la ligne de la facture et
  celle du BL : la ligne n'est plus en double, sans gencod ni colisage.

## 0.25.2 — 18 décembre 2026

- **Prix d'achat remisé dans la trame** : la colonne PrixAchat de la trame prend le prix net, remise
  de ligne déduite (DISTRIFIL FA 624425 : 2,13 € remisé de 25 % = 1,5975 €), lots et composants
  compris. La matrice garde le prix brut et la remise dans sa colonne REMISE. Le contrôle des
  trames compare désormais quantité × prix net au montant de la ligne.
- **Nom du fichier de la trame** : le fournisseur et la date de la pièce, rien d'autre
  (« LIDIS - 15-12-2026.xlsx » ; date de la facture pour une trame BL + facture, du jour à défaut).
- **BL DISTRIFIL en Excel** : la partie sur fond vert (« Désignation unitaire », « Qté livrée en
  UVM », « Prix unitaire net en UVM ») est celle lue et mise dans la trame ; son prix est déjà net,
  la remise n'est pas reprise. Le code article de la première colonne (sans intitulé) devient la
  référence. Les BL déjà lus : « Relire » pour en profiter.
- **Éco-participation d'une trame BL + facture** : jamais DEEE et Ecomob additionnées. Quand la
  facture imprime une « ECO-PART. » sans dire laquelle (JJA 116301, bougies LED : lue en Ecomob) et
  que le BL la donne en DEEE, la trame la met en DEEE, au montant de la facture.

## 0.25.1 — 18 décembre 2026

- **Taux de TVA donné par un code (LIDIS)** : quand la facture n'imprime sur chaque ligne qu'un code
  TVA (« 1 », « 2 ») que le tableau « Ventilation / code TVA » traduit (1 = 5,50 %, 2 = 20 %), chaque
  ligne prend le taux de son code. La colonne TauxTva de la trame est donc remplie pour les
  fournisseurs réglés sur « Taux lu sur la pièce ». Le taux de chaque code est retrouvé par le
  calcul : la seule correspondance code → taux imprimé qui redonne la TVA de la facture. Si deux
  correspondances conviennent, rien n'est rempli (case vide et alerte, comme avant).
- **Taxe sucre dans le prix d'achat** : une taxe par unité imprimée sous l'article (« Taxe: Taxe
  sucre 0,0204€ ») s'ajoute au prix d'achat (0,519 + 0,0204 = 0,5394 €) et au montant de la ligne.
  Elle n'est plus comptée dans les montants annexes de la facture.
- Les pièces déjà lues, pas encore validées ni parties, sont reprises au démarrage du worker, sans
  Claude (jamais une pièce dont une ligne a été corrigée à la main). Sans migration.

## 0.25.0 — 17 décembre 2026

- **TVA dans la trame, fournisseur par fournisseur** : nouveau réglage de la fiche fournisseur
  « Trame Phénix : colonne TauxTva » (admin). « Taux lu sur la pièce » remplit la colonne TauxTva
  avec le taux imprimé sur chaque ligne du BL ou de la facture (20, 5,5…) ; les composants d'un lot
  créé prennent le taux du lot ; une trame BL + facture prend celui de la facture. Taux absent de la
  pièce : case vide et alerte, jamais de taux inventé. Par défaut, la colonne reste vide comme avant.
  Le réglage d'un groupe vaut pour ses marques. Le contrôle des trames relit aussi ce taux.
- Migration 0046 (`fournisseur.tva_trame`) : mettre à jour l'app et le worker ensemble.

## 0.24.1 — 16 décembre 2026

- **Prix, éco-participations et quantités relus contre le texte de la facture** : quand ce que Claude
  a lu contredit ce que la pièce imprime, c'est le texte qui l'emporte. MAPADIS (Le Nappage) : le prix
  de 0,770 € n'est plus divisé par 30 (trame à 557,70 € au lieu de 36,16 €) ; même correction quand le
  fichier électronique donne un prix « pour 30 » alors que le total de la ligne dit que c'est le prix
  de l'unité. AUXENCE, DISTRIFIL : un prix qui ne donne pas le montant de la ligne est remplacé par
  montant ÷ quantité quand les montants des lignes font le HT de la facture. TENDANCE : l'éco-mobilier
  imprimé (0,01 ; 0,12) est repris tel quel au lieu de total ÷ quantité (0,0141 ; 0,122).
- **Max Gründl** : une ligne vendue en kg mais dont la facture imprime « 10 pelotes à 0,70 € » donne
  Qté 10 et PrixAchat 0,70 (le magasin vend des pelotes) ; l'article gratuit (« Instructions », 10 pc
  à 0,00) garde sa quantité ; la rangée « INFO CLIENT » et la liste des articles non livrés ne sont
  plus un article de la trame.
- **GLAMA** : le récapitulatif par gamme imprimé avant le détail n'est plus lu comme des articles en
  plus (quantités et trame doublées).
- **Remise déjà dans le prix** : une remise de ligne lue (la TVA « 20,00 % » de JJA, 25 % de DISTRIFIL)
  n'est plus appliquée une seconde fois par la matrice quand quantité × prix donne déjà le montant.
- Les pièces déjà lues (pas encore validées) sont corrigées au démarrage du worker, sans Claude ni
  « Relire » ; chaque changement est noté dans la trace de la ligne et au journal (`rattrapage`).

## 0.24.0 — 16 décembre 2026

- **Trame : le BL et sa facture réunis.** Quand un BL est lié à une facture lue (même un seul BL),
  la trame, téléchargée depuis le BL comme depuis la facture, reprend les deux pièces en un seul
  fichier : gencod, colisage et désignation du BL ; prix d'achat, remise, éco-participation et
  quantité de la facture, avec les règles carton, présentoir et colis appliquées sur la ligne de la
  facture. Cas MyCandyShop : le BL imprime « Qté 1 » sans prix, la facture « 1 × 19,32 € » pour un
  carton de 12 ; la trame donne désormais 12 × 1,61 € avec le gencod du BL. Les articles sont
  appariés par gencod, sinon référence, sinon désignation. Un article présent sur une seule pièce
  est repris quand même, avec l'alerte « absent de la facture » ou « absent du BL » ; une quantité
  du BL qui ne colle pas avec la facture est signalée. La matrice reste celle de la pièce ouverte.
- **BL sans aucun prix, facture pas encore arrivée** : le bloc Export Phénix dit « Prix absents du
  BL : la trame sera complète quand la facture arrivera » (une seule alerte au lieu d'une par
  ligne), et le téléchargement de la trame demande une confirmation.

## 0.23.0 — 16 décembre 2026

- **Les trames sont contrôlées avant de partir.** Une trame fausse n'est plus « prête, sans alerte » :
  GMFlow compare d'abord, sans rien dépenser, le total de la trame (quantité × prix d'achat de chaque
  rangée) au total HT de la pièce, ligne par ligne (quantité × prix = montant) et rangée par rangée
  (un article imprimé = une rangée). Sur le cas MAPADIS (36 € au lieu de 557,70 €), la fiche affiche
  « Total de la trame 36,16 € ≠ HT de la pièce 557,70 € ». Un BL sans prix n'a pas de total à
  comparer : la fiche le dit au lieu de passer sous silence.
- **Claude relit chaque trame contre le PDF**, tout seul, une fois la recherche au magasin faite, et de
  nouveau dès que la trame change (article décidé, lot, nouvelle lecture). La fiche dit « Vérifiée par
  Claude : N lignes conformes », ou liste les écarts avec la valeur de la trame en face de celle de la
  pièce. Bouton « Vérifier de nouveau ». Cette relecture compte dans la limite d'appels du jour ;
  réglable dans Réglages > Avancé (« Contrôle des trames Phénix », sonnet par défaut).
- **Un écart grave demande une confirmation** : le téléchargement de la trame propose « Télécharger
  quand même ». Les écarts légers (moins de 1,5 % du HT, souvent un frais du fournisseur) restent
  à regarder, sans bloquer.
## 0.22.0 — 16 décembre 2026

- **Lots : une décision vaut pour l'article**. « Créer » ou « Ne pas créer » sur un lot est retenu
  pour cet article chez ce fournisseur (par gencod et par référence) : la pièce suivante, BL ou
  facture, ne le redemande pas, et une relecture ne l'efface plus. Les composants saisis sont repris,
  leurs prix recalés sur le prix du lot de la nouvelle pièce. La ligne dit « décidé sur une pièce
  précédente » ; revenir sur la décision l'efface pour toutes les pièces. Les décisions déjà prises
  sont reprises à la mise à jour.
- **Articles connus du magasin : plus de question**. Un article que le magasin vend déjà comme un
  seul article (« Monster 500 ml x 12 », « LOT DE 3 … » sans composants dans Phénix) n'est plus « à
  décider » et ne bloque plus la trame. Ces articles sont repliés en bas du bloc Lots (« N articles
  connus du magasin ») ; « Déloter » en crée les composants si besoin. Sur les 158 pièces lues, cela
  retire environ 1 090 des 1 190 questions.
- **Factures : colonne Montant HT** dans la liste des factures d'achat, à côté du TTC.

## 0.21.0 — 14 décembre 2026

- **Facturation plus courte** : un seul bouton enchaîne ce qui demandait deux pages et sept clics.
  Sur un appel TTM, « Facturer et envoyer… » crée la facture de rachat, puis une confirmation unique
  dit ce qui va se passer (numéro définitif, mail à TTM avec l'appel joint, dépôt Dext/Yooz), émet et
  envoie. Le même bouton « Émettre et envoyer… » existe sur un brouillon de facture et sur chaque
  brouillon de « Préparer le mois » (RTMP). Rien ne part sans cette confirmation ; pour modifier le
  mail ou les dépôts, on ouvre la facture comme avant (Émettre, puis Envoyer).
- **Appels TTM allégés** : trois étapes au lieu de quatre (Reçu et contrôlé, Facturé, Envoyé à TTM),
  deux filtres (À facturer, Tous), les gestes rares repliés sous « Autres gestes ». Tarifs et Solde
  passent dans Réglages > Facturation > Rachat TTM (lien en bas de la liste des appels).
- **Menu Facturation** : quatre entrées au lieu de cinq. « Envois aux clients » devient le filtre
  « À envoyer » des Factures émises, d'où l'on atteint l'envoi groupé et le journal d'envoi.

## 0.20.6 — 14 décembre 2026

- **Facturation séparée par société** : tout le module suit la société choisie en haut de l'écran
  (société qui facture). Factures émises, Envois aux clients, Appels TTM (liste, PDF déposés, solde) et
  Préparer le mois ne montrent que ses factures, appels et envois. Changer de société ferme la facture
  ou l'appel ouvert et vide les factures cochées pour un envoi groupé ; un appel d'une autre société
  ne s'affiche plus. Une nouvelle facture prend la société choisie comme émetteur. La RTMP, émise par
  MS CONSULTANTS, se prépare sous MS CONSULTANTS. Clients et tarifs TTM restent communs.

## 0.20.5 — 14 décembre 2026

- Facture de rachat TTM : l'aperçu du brouillon et l'émission ne tombent plus en « erreur interne ».
  L'image de l'application n'avait pas `pdftoppm`, qui dessine l'appel TTM joint en dernière page.

## 0.20.4 — 14 décembre 2026

- Appels TTM : « Ouvrir la facture » mène à la fiche de la facture de rachat (Factures émises),
  où elle s'émet puis s'envoie. Avant, le bouton ne faisait rien. Une phrase rappelle ces étapes
  tant que la facture est en brouillon.

## 0.20.3 — 11 décembre 2026

- Lots : quand le gencod de la pièce mène à une ancienne fiche sans composants, GMFlow cherche
  aussi le lot créé au magasin sous un autre article (même référence fournisseur, sinon même
  libellé chez le fournisseur) et le prend s'il a ses composants. Facture JJA
  JJASA26FAC0170716 : le « Lot de 4 boîtes Bonie PU kaki » (gencod → fiche 498206 sans
  composants) est retrouvé comme lot 503118 à 4 composants, « existe » au lieu de « à décider ».
- Bloc Lots : chaque lot affiche la référence et le gencod lus sur la facture ou le BL.

## 0.20.2 — 11 décembre 2026

- **Barre latérale réorganisée en deux espaces** : un sélecteur « Achats | Facturation » (administrateurs)
  sous le choix de la société ; la barre ne montre que les liens de l'espace ouvert (10 au plus).
  Achats : Accueil, Mails, À répondre ; Pièces reçues (Factures, Avoirs, Bons de livraison, Fournisseurs) ;
  Compta (Envois Dext / Yooz, Export Phénix, Bilan du mois). Facturation : Préparer le mois, Factures
  émises, Appels TTM, Envois aux clients, Clients.
- « À confirmer » n'est plus un lien à part : c'est le compteur de **Fournisseurs**, qui ouvre l'onglet
  des fournisseurs à confirmer quand il y en a.
- Une icône par lien, plus de numéros d'étape. `/facturation` s'ouvre sur « Préparer le mois ».

## 0.20.1 — 11 décembre 2026

- Export Phénix : le CLAC'DOIGT LE TIGRE de PYRAGRIC (réf. P052189, « PRESENTOIR X 50 BOITES »)
  est facturé au présentoir mais vendu à la boîte. Dans la trame et la matrice, la quantité est
  multipliée par le « x 50 » de la désignation et le prix d'achat divisé d'autant (facture
  126120084 : 60 présentoirs à 11,50 € → 3 000 boîtes à 0,23 €), et la ligne n'est plus vue
  comme un lot. Règle propre à cet article (liste `VENDUS_AU_PRESENTOIR`).

## 0.20.0 — 10 décembre 2026

- **Facturation, RTMP mensuelle** (réservé aux administrateurs) : MS CONSULTANTS facture chaque mois
  NANCY DIFFUSION et FROUARD DISTRIBUTION (CA TTC du mois × 1,2 %, TVA 20 %). Les **contrats RTMP**
  (émettrice, client, taux, TVA, désignation, échéance) se règlent dans l'onglet « Contrats RTMP » de
  chaque société (Réglages > Facturation).
- Page **Préparer le mois** : le CA TTC du mois est **saisi à la main** (CA Phénix, cartes cadeaux,
  Illicado…), champ vide et obligatoire, jamais 0 par défaut ; le calcul s'affiche en direct
  (novembre : 4 785,37 HT, 957,07 de TVA, 5 742,44 TTC) et un clic crée les brouillons de toutes les
  sociétés. Une société déjà facturée pour le mois est signalée et ne se recrée pas (la base
  l'interdit aussi). Rien n'est lu dans Apiflow.
- **Rappel** le 1er du mois : un courriel aux destinataires des alertes dit que la RTMP du mois écoulé
  est à préparer (une seule fois par mois, tant qu'un contrat n'est pas facturé) ; la page affiche le même rappel.
- Migration 0043 : mettre à jour l'app et le worker ensemble.

## 0.19.0 — 10 décembre 2026

- Facturation, lot 3 : **rachat carton et plastique à TTM Environnement** (réservé aux
  administrateurs). Les « appels de facture » de TTM reçus par mail sont reconnus à leur titre,
  lus à part (n° de pièce, date, compte, matières, tonnes, prix à la tonne, montant) et rangés dans
  Facturation > Appels TTM ; ils ne sont ni des factures reçues ni des BL, et ne partent jamais vers
  Dext ou Yooz. Le même n° reçu deux fois ne fait qu'un appel.
- Contrôles : tonnes × prix = montant, somme des lignes = total, société reconnue par son n° de TVA,
  écart avec le tarif connu (tarifs réglables par matière). Un point bloquant empêche de facturer.
- Rattrapage depuis janvier : dépôt de plusieurs PDF d'un coup (suivi de la lecture) ou saisie à la
  main ; case « déjà facturé hors GMFlow » avec le n° de la facture émise ailleurs.
- « Créer la facture » : brouillon au nom de la société, client TTM, TVA 0 % en autoliquidation,
  échéance à 45 jours fin de mois, virement. L'appel est la page 2 du PDF (le PDF/A-3 Factur-X reste
  valide, l'appel d'origine est aussi joint au fichier). Un avoir qui annule la facture rouvre l'appel.
- Solde mensuel par société : collecte facturée par TTM moins rachat facturé à TTM.
- Envoi d'une facture de rachat à TTM : le mail joint aussi le PDF d'origine de l'appel, en pièce
  séparée (« Appel TTM 07-26110119.pdf »), en plus du PDF Factur-X de la facture (qui garde l'appel
  en page 2). Vaut pour le mail au client, l'envoi groupé, la relance et l'essai. La confirmation
  annonce « Pièces jointes : facture + appel » et signale un rachat sans PDF d'appel ; le journal
  garde les noms des pièces parties. Dépôt Dext/Yooz : la facture seule. Un avoir ne joint rien.
- Migration 0042 : mettre à jour l'app et le worker ensemble.

## 0.18.0 — 10 décembre 2026

- Module **Facturation**, lot envoi (administrateurs seulement) : une facture émise part **au clic,
  après confirmation**, jamais seule. Le mail part depuis la boîte de la société qui émet (SMTP de
  la boîte, réglée sur la société, sinon sa première boîte avec SMTP), le PDF Factur-X en pièce
  jointe, avec copie dans le dossier des envoyés de la boîte.
- Réglages d'envoi sur le **client facturé** : destinataires, copie, objet et texte du mail, avec
  les variables `{numero}`, `{mois}`, `{montant}`, `{client}`, `{societe}`, `{date}`, `{echeance}`,
  `{type}` (une variable inconnue est refusée à l'enregistrement). Le message est figé à la demande
  et modifiable dans la confirmation. « Envoyer un essai » : le même message, vers l'adresse d'un
  administrateur seulement.
- **Dépôt Dext/Yooz** aux adresses déjà configurées : en facture de vente chez l'émetteur, et pour
  la RTMP (client = une de nos sociétés) aussi en facture d'achat chez la société facturée.
- **Envoi groupé** (« Envoyer les 12 factures sélectionnées »), **journal d'envoi** par facture et
  global, **relance** d'un envoi en échec (jamais rejoué seul ; un envoi interrompu par un arrêt du
  worker est signalé « état inconnu » avant toute relance), alerte par mail en cas d'échec.
- Statut **payée** posé à la main (date, montant), annulable ; frise Brouillon, Émise, Envoyée, Payée.
- Migration 0041 : mettre à jour l'app et le worker ensemble.
## 0.17.0 — 10 décembre 2026

- Nouveau module **Facturation** (socle, réservé aux administrateurs) : GMFlow sait émettre des
  factures et des avoirs au nom de ses sociétés. Le lot 1 pose les données, la numérotation, le PDF
  Factur-X, l'API et les écrans.
- Écrans (menu de gauche : groupe « Facturation » marqué Admin, caché aux autres comptes) :
  **Factures émises** (liste par mois et statut, puis la facture ouverte : frise Brouillon → Émise
  → Envoyée → Payée, formulaire tant que c'est un brouillon, PDF à droite ; Émettre avec
  confirmation et numéro annoncé, Créer un avoir, Supprimer un brouillon), **Clients**, et
  **Réglages > Facturation** (une carte par société : coordonnées légales, IBAN, préfixes, dernier
  numéro de l'année et prochain numéro).
- Numérotation `FA{AA}{MM}-{NNNN}` par société : la suite de Dolibarr est reprise (dernier numéro
  réglable par société et par année), le compteur repart à 0001 le 1er janvier, le numéro n'est
  donné qu'à l'émission, sans trou ni doublon. Les avoirs prennent leur numéro (`AV…`) dans la même
  suite. Sans dernier numéro réglé, une société n'émet pas.
- Brouillon modifiable sans numéro, puis « Émettre » : numéro, PDF et XML figés (empreintes SHA-256
  gardées). Une facture émise ne se modifie plus (l'API refuse, la base aussi) ; l'erreur se corrige
  par un avoir lié, qui annule la facture quand il la couvre en entier. Chaque action est au journal.
- Montants exacts : arrondi au centime ligne par ligne puis par taux de TVA, TTC = HT arrondi + TVA
  arrondie (RTMP de novembre : 4 785,37 + 957,07 = 5 742,44, là où Dolibarr affichait 5 742,45).
- PDF **Factur-X** (PDF/A-3 avec XML CII EN 16931 joint) fabriqué dans l'app par Typst, sans
  navigateur ni service en plus ; mentions B2B d'office (pénalités, indemnité de 40 €, TVA, RCS,
  SIRET, capital) et mention d'autoliquidation (art. 283-2 sexies du CGI) à 0 %. GMFlow relit ses
  propres PDF avec son lecteur de factures reçues.
- Migration 0040 : mettre à jour l'app et le worker ensemble.

## 0.16.3 — 9 décembre 2026

- Lecture des tableurs : quand une ligne donne le prix brut et le prix net (détail Excel
  METALTEX : « puht.tarif », « puht.net », « mtht.net »), le prix net et le montant net sont
  repris. La facture FAC2612MTX0297 sonnait « prix changé » sur 10 articles remisés (1,44 €
  facturé contre 0,92 € au BL) alors que le net était le même. Avec une colonne de remise, le
  brut reste pris et la remise s'applique dessus, comme avant.
- Rapprochement : un BL sans totaux qui donne l'éco-participation de la ligne entière
  (METALTEX : « Eco Mobilier HT » 0,48 pour 12 crochets) la voit ramenée à l'unité quand la
  facture donne, pour le même article, 0,04 l'unité ; le HT calculé du BL perd les 5,28 €
  comptés en trop.
- Au démarrage du worker, les tableurs déjà lus au prix brut sont relus une fois.

## 0.16.2 — 8 décembre 2026

- À répondre et Mails : un mail rangé dans deux dossiers de la même boîte (par exemple Boîte de
  réception et Archives) ouvrait la page d'erreur « La page n'a pas pu s'ouvrir ». Il s'ouvre
  normalement ; « Répondre depuis » ne propose chaque boîte qu'une fois.

## 0.16.1 — 8 décembre 2026

- Logiflow : une livraison au même n° de BL rangée chez une autre fiche de la même maison
  (« JJA Five » pour la fiche JJA, autre code ou sans code) est reconnue quand elle est la seule
  possible (BL JJA FX2600088563-0218498 dit « pas dans Logiflow »). La fiche au bon code passe
  toujours avant.
- Logiflow : quand le n° de BL existe dans Logiflow mais chez un autre fournisseur, la pièce le
  dit (« autre fournisseur dans Logiflow », avec son nom et son code) au lieu de « pas dans
  Logiflow ».

## 0.16.0 — 8 décembre 2026

- Logiflow : la facture est écrite sur la livraison de ses BL **dès qu'une livraison est trouvée**,
  sans attendre l'envoi à Dext/Yooz (avant : seulement après l'envoi). Elle est réécrite à la
  validation et à l'envoi, avec les valeurs corrigées.
- Logiflow : un n° de BL écrit avec un préfixe de site (« 00005/001451638 » sur les factures CMP)
  retrouve la livraison « 001451638 », et le même bon n'apparaît plus deux fois dans la chaîne.
- Fiche d'une facture pas encore envoyée : bouton « Relancer la recherche » pour chercher tout de
  suite dans Logiflow sans attendre la vérification horaire.
- Export Phénix : les BL cherchés au magasin avant 0.15.0 (seuls les lots l'étaient) sont cherchés
  à nouveau, une fois, au démarrage du worker : la trame ne les donne plus « tout nouveaux »
  (BL STC 261202125 : 108 nouveaux, 0 connu).

## 0.15.3 — 8 décembre 2026

- Export Phénix : la trame reprend désormais **toutes** les lignes du BL ou de la facture, que le
  magasin connaisse l'article ou non (avant : seulement les articles inconnus). Un lot à créer
  reste suivi de ses composants T1, T2… ; un lot existant ou laissé « Ne pas créer » n'a que sa
  ligne. La matrice ne change pas.

## 0.15.2 — 7 décembre 2026

- Export Phénix : un article vendu au carton dont la désignation porte « x 12 », « x 24 »…
  (boissons MYCANDYSHOP : Qté 1 au prix du carton) passe en unités dans la matrice et la trame :
  quantité × 12, prix d'achat ÷ 12. Ces lignes ne sont plus présentées comme des lots à décider.
  Quand la quantité vaut le « x N » ou plus, on ne peut pas savoir si ce sont des cartons ou des
  unités : la ligne est exportée telle qu'imprimée avec une alerte à vérifier.

## 0.15.1 — 4 décembre 2026

- Fiche d'un BL ou d'une facture : nouveau bloc **Lots**, au-dessus de l'export Phénix. Une ligne
  par lot avec son état (nouveau, sans composants, existe, identique), ses composants et leurs
  prix d'achat, et le choix « Créer | Ne pas créer » (cliquer de nouveau le choix fait le remet à
  décider). En dépliant la ligne : les composants T1, T2… avec gencod, PA et PV conseillé
  modifiables, le total comparé au prix du lot, « Ajouter un composant » pour un lot dont le
  nombre n'a pas pu être lu. « Tout créer » crée d'un clic les lots dont les composants sont
  connus (BL JJA). L'export Phénix se met à jour à chaque décision.

## 0.15.0 — 4 décembre 2026

- Export Phénix, refonte des lots. La **matrice** (commande) reprend chaque ligne du BL telle
  quelle : un lot reste sa ligne, il n'est plus remplacé par les composants du magasin. La
  **trame** ne sert plus qu'à créer ce qui n'existe pas : seulement les articles inconnus du
  magasin (une fois chacun, quantités additionnées) et les lots à créer, toutes les lignes
  numérotées.
- Chaque ligne d'un BL est désormais cherchée au magasin, pas seulement les lots présumés.
- Lots : un lot inconnu, ou connu sans composants, attend une décision (« Créer le lot » ou
  « Ne pas créer ») avant que la trame soit téléchargeable. Composants proposés : ceux de JJA
  (feuille de détail), sinon calculés d'après la désignation (« X3 », « LOT DE 3 ») avec les prix
  répartis selon la taille. Un lot créé : la mère, puis T1 (le plus petit), T2… : réf. de la
  mère + « /1 », libellé + « T1 », gencod, colisage 1, prix d'achat et PV conseillé, « NUMERO DE
  LOT » = n° de ligne de la mère ; chaque lot sur son fond de couleur. Lot de produits
  identiques : pas de délotage.

## 0.14.0 — 4 décembre 2026

- BL JJA en Excel : la feuille « détail gencod fille » n'est plus ignorée. Chaque article garde
  ses « filles » : les composants d'un lot (gencod, désignation, prix d'achat et PV conseillé
  donnés par JJA) ou les autres gencods d'un assortiment (sans prix). La ligne du lot répétée
  dans le détail n'est pas une fille. Ces données serviront à préparer la création des lots
  dans la trame BO Phénix.
- Tableurs : la colonne « PVP » est lue comme PV conseillé (BL JJA).
- Au démarrage, les tableurs déjà lus avec un lot présumé, pas encore validés ni partis, sont
  relus une fois pour récupérer leurs composants et leurs PV conseillés.

## 0.13.2 — 3 décembre 2026

- Lignes sans montant imprimé (JJA, détail Excel CMP) : elles prennent quantité × prix
  unitaire quand les lignes ainsi complétées font le total HT ; le contrôle « la somme des
  lignes fait le HT » joue alors aussi pour ces pièces. Le composant d'un présentoir (LUANCE,
  compris dans le prix du présentoir) reste sans montant, et sa référence perd la flèche
  (« ---->8621295 » devient « 8621295 »).
- Avoir aux lignes imprimées en négatif (U10) : lignes remises en positif comme ses totaux.
- Détail Excel d'une facture déjà envoyée lu avec une colonne mal prise (CMP 000857798) :
  relu aussi, seules ses lignes changent.
- Traitements, dépôt vers Dext ou Yooz : une facture validée sans société destinataire n'est
  plus annoncée « sans adresse de collecte » ; le message dit de choisir la société sur la
  pièce, ou de l'écarter.
- Au démarrage, les pièces déjà lues sont rattrapées (flèches, avoirs, montants calculés).

## 0.13.1 — 3 décembre 2026

Corrections trouvées sur les vraies pièces après la 0.13.0 :

- Détail Excel de CMP : la colonne « Poids Colis » (en kg) n'est plus prise pour le nombre de
  colis, et « Ecotaxe unitaire » passe avant « Ecotaxe » (montant de la ligne) : l'écotaxe
  d'un article est de nouveau 0,02 € et non 0,48 €. Les tableurs déjà lus avec une colonne
  mal prise (écotaxe plus chère que l'article, ou « Code douanier » pris pour la référence de
  plusieurs articles) sont relus une fois au démarrage, s'ils ne sont ni validés ni partis.
- Facture Pyramid : le récapitulatif douanier de la dernière page n'ajoute plus deux lignes
  sans article (702,25 € et 36,48 €) qui faussaient la somme des lignes. Une ligne qui ne
  nomme aucun article (ni référence, ni désignation, ni gencod) n'est plus gardée ; celles
  déjà lues sont effacées au démarrage.

## 0.13.0 — 3 décembre 2026

- Notes internes : une case « Signaler un problème sur cette pièce (lecture, fournisseur, lien,
  trame) ». La note cochée porte l'étiquette « Problème signalé » ; ces pièces sont listées par
  l'accès de diagnostic pour être corrigées.

Corrections trouvées sur les vraies pièces après la 0.12.1 :

- Facture U10 qui cite un BL par bloc de pages (FH1261102676) : plus coupée en deux pièces
  « BL ». Le texte du PDF sort l'en-tête à l'envers (« FH1261102676FACTURE N° ») ; ce numéro
  est maintenant reconnu. Au démarrage, les fichiers déjà coupés sont revus une seconde fois,
  même si une partie a été écartée comme doublon de l'autre, et relus en entier.
- Factures longues lues avant 0.12.1 sans aucun total (totaux avant plusieurs pages de
  conditions de vente, U10 FH1261102677) : relues une fois au démarrage.
- Détail Excel/CSV de STOF : les colonnes « TaxeEcoMob » et « TaxeDEEE » sont lues. Données
  pour la ligne entière, elles sont ramenées à l'unité quand c'est ainsi que les lignes font le
  HT de la facture (trace « eco_par_ligne »). Les détails déjà rattachés sont relus.

## 0.12.1 — 3 décembre 2026

Corrections trouvées sur les vraies pièces (accès de diagnostic) :

- Tableur « pivot » de JJA : la quantité (« Nb_pieces ») est lue ; « Montant_DEEE » et
  « Montant_Ecomobilier » ne sont plus pris pour le montant de la ligne (lignes à 0 €, total
  faux). Les pièces déjà lues ainsi sont relues au démarrage.
- Liste de colisage (« packing list » d'Easy Logistique, sans aucun prix) : plus gardée comme
  un second bon de livraison.
- Un même BL reçu en plusieurs fichiers (tableur du portail, tableur de la notification, PDF du
  transporteur) : un seul reste, le plus complet ; les autres sont écartés comme doublons et
  peuvent être remis à contrôler. Jamais une pièce validée, liée ou corrigée à la main.
- Pièces du portail EasyRé@ : toujours rattachées à JJA (plus de fiche « easyrea.com »).
- Une entité lue qui est un autre nom du groupe (« Noms sur les documents ») ne crée plus de
  marque.
- Liaison facture / BL : n° de BL écrit avec un préfixe de site (« 00005/001450944 », CMP) ou
  avec le n° de commande à la suite (« AM2600088812-0215999 », JJA) ; n° de commande de la
  facture cité dans le BL (« Réf client » JJA). Les factures sans BL sont rapprochées de
  nouveau au démarrage.
- Longues factures : pages sans article (conditions de vente) plus signalées « non lues »
  quand les lignes font le total HT ; les totaux sont cherchés avant ces pages (factures U10).
- Montants écrits avec une espace fine entre les milliers (« 2 436,41 », IDVPC) reconnus.
- Détail Excel lu avant la reconnaissance de l'éco-mobilier (facture STOF : lignes à
  1 217,05 € pour un HT de 1 254,01 €) : relu une fois au démarrage.
- Texte avec un caractère nul : Claude se lance (pièce restée en erreur relue).

## 0.12.0 — 3 décembre 2026

- Valeurs lues gardées : quand GMFlow corrige de lui-même une ligne (quantité imprimée en
  colis, colonne prise pour une autre, montant calculé, code lu à la place d'un montant), la
  valeur lue sur le document et la règle appliquée restent notées sur la ligne, à la lecture
  comme lors des rattrapages du démarrage. Pas encore affiché sur la fiche ; visible par
  l'accès de diagnostic. Détail : `docs/trace-valeurs.md`.

## 0.11.0 — 3 décembre 2026

- Accès de diagnostic (Réglages > Avancé) : un administrateur crée une clé qui ouvre, en
  lecture seule, les pièces et les fiches fournisseurs à qui aide à comprendre une erreur
  (valeurs lues et corrigées, liens, trames, fichier d'origine). La clé est affichée une seule
  fois, vaut 30 jours, se révoque d'un clic ; chaque appel est noté et affiché. Elle ne
  permet aucune modification, ne donne ni le courrier ni les mots de passe, et les IBAN sont
  masqués. Détail : `docs/diagnostic.md`.
- Une note interne peut « signaler un problème » sur une pièce (le bouton arrive ensuite).

## 0.10.2 — 3 décembre 2026

Premier lot du chantier « fiabilité » : des corrections sans changement d'écran.

- Une ligne corrigée à la main n'est plus jamais modifiée par les rattrapages du démarrage
  (quantités recalées, code éco-mobilier effacé). Chaque rattrapage note au journal ce qu'il
  a changé, avec la valeur d'avant.
- Fournisseurs : une fiche trouvée par son nom, son domaine ou par Claude n'apprend plus le
  SIRET ni la TVA lus sur la pièce (une erreur devenait un identifiant sûr). Ils sont appris
  quand la fiche est trouvée par un identifiant, ou quand vous validez la pièce.
- Fournisseurs : si Claude ne peut pas répondre au moment de départager plusieurs fiches
  possibles, aucune fiche n'est plus créée en double. La pièce reste « sans fournisseur » et
  la question est reposée toutes les quelques minutes (5 essais, puis fiche « à confirmer »
  comme avant).
- Liaison BL / facture : un n° de facture « retrouvé » dans le texte d'un BL ne compte que
  s'il contient un chiffre et, s'il est tout en chiffres, s'il en a au moins 5 (une année
  comme « 2026 » liait à tort).
- Recherche au magasin : une coupure passagère est réessayée deux fois ; une ligne en échec
  n'annule plus la recherche des autres lignes, qui sont gardées.

## 0.10.1 — 3 décembre 2026

- Tableurs JJA : la colonne « Code produit éco-mobilier » n'est plus prise pour l'éco-mobilier
  HT ; c'est la colonne « ECOMOB HT » qui est lue (la trame Phénix portait le code, 2,02E+09,
  au lieu du montant). Une éco-participation par unité de 1 000 € ou plus est ignorée.
- Au démarrage, les tableurs touchés pas encore validés sont relus une fois ; sur les autres
  pièces, le code est effacé (éco-mobilier vide, donc 0 dans la trame).
## 0.10.0 — 3 décembre 2026

- Export Phénix : quand une facture a plusieurs BL liés, la trame BO Phénix est un seul fichier
  avec les lignes de tous ses BL, BL après BL. On la télécharge depuis n'importe lequel de ces BL
  ou depuis la facture ; la carte cite les BL réunis. Elle attend que chaque BL soit lu et cherché
  au magasin. La matrice d'intégration reste celle de la pièce ouverte.

## 0.9.1 — 3 décembre 2026

- Une facture de plusieurs pages qui cite ses BL page après page (Homea / U10) n'est plus
  coupée en morceaux de quelques pages : un PDF qui porte sa pagination (« 3/9 », avec ou sans
  le mot page) sur chaque page est une seule pièce, et le numéro de facture l'emporte sur les
  numéros de BL cités. Au démarrage, les fichiers déjà coupés ainsi (aucune partie validée) sont
  remis en un seul morceau et relus en entier.
- Scan lu par l'OCR : un montant mal lu par l'OCR (petits chiffres) ne déclenche plus « le
  montant … n'apparaît pas dans le texte » quand HT + TVA = TTC.

## 0.9.0 — 3 décembre 2026

- Code BO Phénix = identité du fournisseur. Sur une fiche sans code, un code du magasin déjà
  pris par une autre fiche n'est plus grisé : « Fusionner » (après confirmation) verse la fiche
  dans celle qui a déjà ce code, avec ses documents ; son nom devient un autre nom de la fiche
  gardée.
- Une fiche qui a un code BO Phénix porte toujours le nom du fournisseur sur le serveur du
  magasin : à l'association du code, à chaque modification de la fiche et à chaque copie des
  fournisseurs du magasin (toutes les 12 h). L'ancien nom passe dans « Noms sur les documents »,
  les pièces à ce nom continuent d'aller sur la fiche.

## 0.8.0 — 3 décembre 2026

- Fournisseurs : une fiche peut avoir d'autres noms (« Noms sur les documents », maintenant
  sur toutes les fiches, plus seulement les marques d'un groupe). Une facture ou un BL à l'un de
  ces noms va directement sur la fiche, sans en créer une nouvelle.
- Quand un administrateur choisit à la main le fournisseur d'une pièce, le nom lu sur la pièce
  est ajouté aux autres noms de la fiche : les pièces suivantes à ce nom y vont seules.
- Fusionner deux fiches garde le nom de la fiche fusionnée comme autre nom de celle qu'on garde.
- Deux relèves en même temps (les deux boîtes EasyRé@ de JJA, par exemple) ne créent plus deux
  fiches pour le même nouveau fournisseur.

## 0.7.3 — 2 décembre 2026

- BL JJA (tableur EasyRé@) : la feuille « détail gencod fille » n'est plus lue comme des lignes
  en plus. Elle reprend chaque article du bon avec ses gencods « filles » sans prix, d'où des
  lignes en trop (130 au lieu de 64) et l'alerte « prix d'achat absent du BL » à l'export Phénix.
  Une feuille dont au moins la moitié des articles (référence ou gencod) sont déjà lus est
  ignorée.
- Tableurs : la colonne « Code produit éco-mobilier » (ou « Code douanier ») n'est plus prise
  pour la référence de l'article ; la « Référence JJA » est reprise dans les fichiers Phénix.
- Au démarrage du worker, les tableurs déjà lus avec l'un de ces défauts, pas encore validés ni
  envoyés et sans ligne corrigée à la main, sont relus une fois.

## 0.7.2 — 2 décembre 2026

- Écarts facture – BL : une ligne dont le nombre de colis a été mal lu (par exemple 4 colis
  de 12 alors que la facture dit 12 pièces à 2,95 € = 35,40 €) n'est plus comptée 48 pièces.
  Quand la quantité donne le montant de la ligne et que colis × conditionnement ne le donne pas,
  la quantité fait foi. Les pièces pas encore validées sont corrigées au démarrage du worker et
  leurs écarts recalculés.

## 0.7.1 — 2 décembre 2026

- Rapprochement : un BL lu « BL.261200737 » est reconnu comme le BL « 261200737 » cité par la
  facture (préfixe « BL » et zéros de tête ignorés, comme pour Logiflow) et s'y lie tout seul.
  Au démarrage, les factures pas encore contrôlées qui citent des BL sont rapprochées de nouveau.
- Un BL reçu deux fois (même n°) ne se lie qu'une fois : le second exemplaire ne compte pas
  double dans la somme des BL.
- « À lier ? » ne propose plus : un BL déjà lié à une autre facture, un BL marqué « Pas de
  correspondance attendue », l'autre exemplaire d'un BL déjà lié, ni un BL dont le montant
  creuserait l'écart (facture déjà couverte par ses BL, ou BL bien plus gros que ce qui reste).
  Un BL cité par la facture est toujours proposé, en tête. Même règle dans l'autre sens, depuis
  un BL.

## 0.7.0 — 2 décembre 2026

- Pièces écartées : une facture, un avoir ou un BL écarté disparaît de toutes les listes ; seul
  l'onglet « Écartées » (ou « Écartés ») le montre encore. Les doublons écartés restaient visibles
  dans « Toutes » et « Doublons », sur la fiche fournisseur et parmi les BL à rapprocher : ils sont
  désormais écartés comme les autres, y compris ceux écartés avant cette version (migration).
  « Remettre à contrôler » leur rend leur statut de doublon.
- Export Phénix : dans la trame, les désignations (colonne LIBELLE) sont écrites en majuscules,
  accents gardés, pour les articles comme pour les composants des lots.

## 0.6.1 — 2 décembre 2026

- Quantités des lignes : un article vendu à la pièce a une quantité entière. Quand la lecture
  prend le montant de la ligne pour la quantité (« 59,04 facturés, 24 livrés »), la quantité est
  recalculée (montant ÷ prix unitaire, s'il tombe sur un nombre entier). Sinon la lecture est
  refaite avec le modèle plus fort et la pièce reste à contrôler. Les articles vendus au poids,
  au mètre ou au litre (kg, m, L, « à la coupe ») gardent leurs décimales.
- Au premier démarrage du worker, les lignes déjà lues des pièces pas encore validées sont
  recalées de la même façon, puis comparées de nouveau aux BL.

## 0.6.0 — 2 décembre 2026

- Factures en Excel : quand un fournisseur envoie la même facture en PDF et en Excel (ou CSV),
  dans le même mail ou plus tard (STOF, CMP), l'Excel n'est plus une seconde facture ni un
  doublon : il devient le **détail** de la facture PDF. Ses lignes, exactes, remplacent celles lues
  sur le PDF (comparaison aux BL, export Phénix, contrôle de la somme des lignes) ; seul le PDF
  part chez Dext/Yooz. La fiche de la facture dit d'où viennent ses lignes, celle de l'Excel
  renvoie à sa facture.
- Un Excel seul reste une facture. Arrivé avant son PDF, il est traité comme la facture jusqu'à
  l'arrivée du PDF ; s'il a déjà été validé ou envoyé, il le reste et le PDF devient son doublon.
- Fiche fournisseur > « Factures : ce que le fournisseur envoie » : automatique (par défaut),
  « Le PDF, puis le détail en Excel » (la carte Export Phénix signale que l'Excel n'est pas encore
  arrivé) ou « L'Excel seul » (l'Excel est toujours la facture).
- Au premier démarrage du worker, les Excel déjà reçus qui doublent une facture PDF en deviennent
  le détail.
- « Remettre à contrôler » sur un détail Excel en refait une facture à part.

## 0.5.2 — 2 décembre 2026

- Logiflow : un BL ou une facture pas encore envoyée a maintenant un bouton « Vérifier dans
  Logiflow » sur sa fiche. La vérification part tout de suite au lieu d'attendre le passage de
  l'heure suivante (livraison saisie dans Logiflow après l'arrivée de la pièce). Avant, le bouton
  d'une facture non envoyée était refusé et un BL n'en avait pas.

## 0.5.1 — 2 décembre 2026

- Les factures et BL d'une société ne se mélangent plus avec ceux de l'autre : un BL n'est relié
  (automatiquement ou à la main) et proposé « à lier ? » que s'il est arrivé dans une boîte mail
  de la même société que la facture. Au démarrage, les liens automatiques déjà posés entre deux
  sociétés sont défaits et recalculés.
- Doublons : deux factures d'un fournisseur au même numéro sont un doublon même si l'une a un
  montant mal lu, dès qu'elles ont la même date ou arrivent par le même mail (le PDF et le tableur
  d'une même facture, par exemple). Les factures à contrôler sont revues au démarrage.
- Écarter la mauvaise lecture d'un doublon rend l'autre exemplaire à contrôler.

## 0.5.0 — 1er décembre 2026

- Portails fournisseurs : GMFlow va chercher lui-même les factures, avoirs et BL de JJA sur
  EasyRé@ (Réglages > Boîtes mail > « Ajouter un portail fournisseur »). Un même compte EasyRé@
  couvre plusieurs magasins : on ajoute le portail une fois par société et on coche son magasin
  (Houdemont 26662-1, Frouard 12425-0). Relève toutes les 30 minutes, à partir du 1er du mois
  (réglable). Factures et avoirs arrivent en PDF, chaque BL en Excel (lignes exactes) ; chaque pièce
  entre comme un mail reçu de « JJA (EasyRé@) » et suit le circuit habituel (lecture, rapprochement,
  Dext, Logiflow). Ces mails n'apparaissent pas dans la liste des mails. Les BL des commandes
  facturées avant la première relève ne sont pas repris.

## 0.4.1 — 1er décembre 2026

- Lecture plus facile dans toute l'application : plus aucun texte sous 14 px (frise, en-têtes de
  colonnes, barre latérale, onglets du téléphone), moins de gris pâle, montants alignés en colonne.
- Tableaux : le fournisseur et le montant ressortent en gras, les jours sont mieux séparés, et
  les étiquettes d'état passent à la ligne au lieu d'être coupées (« Remise 56,01 € » entier).
- Fiche d'une pièce : quand il y a plusieurs choses à voir, elles sont réunies dans une carte
  « À régler · N points », une par ligne avec son titre en gras et son bouton à droite (au lieu
  de « Aussi : … » sous le bandeau).
- « Bons de livraison » entier dans la barre latérale sur les écrans de 1366 px.

## 0.4.0 — 1er décembre 2026

- Valider une facture valide aussi ses BL liés (lus et pas encore validés) : ils passent dans
  « Export Phénix » sans les ouvrir un par un. Un lien défait à la main ne compte pas. Le journal
  note « validé avec la facture ». « Annuler » pendant les 10 s remet aussi ces BL à valider.

## 0.3.1 — 1er décembre 2026

- Lecture des lignes : une quantité imprimée en cartons à côté d'un conditionnement (« Cond. 10 »,
  « Quantité 2 », comme sur les factures LIDIS) donne maintenant 20 unités, avec 2 colis de 10.
  La lecture le demande à Claude, puis le vérifie sur le montant de la ligne : si quantité × prix
  ne donne pas le montant mais quantité × conditionnement × prix le donne, la quantité est
  recalculée.
- Prix d'achat de l'Export Phénix divisés par la quantité (facture Le Nappage : 0,0334 au lieu
  de 0,868) : quand la lecture prend le prix unitaire pour le montant de la ligne, et que le
  total des lignes ne donne donc pas le HT de la pièce alors que Σ prix × quantité le donne, les
  montants des lignes sont recalculés (prix × quantité).
- Les pièces déjà lues gardent leurs anciennes valeurs : « Relire en détail ».

## 0.3.0 — 1er décembre 2026

- Pièce ouverte : une frise en haut, sur la fiche et l'aperçu, montre le cheminement
  BL → Logiflow → Facture → Dext / Yooz (avoir : Facture d'origine → Avoir → Dext / Yooz). La même
  frise s'affiche sur un BL et sur sa facture ; seule la case « ici » change. Chaque case a une
  pastille (vert : fait, orange : à voir, vide : pas encore), les n° des pièces (un clic ouvre la
  pièce sur sa page), une ou deux lignes, et des étiquettes : n° de commande, écart avec les BL,
  Phénix (un clic amène la carte Export Phénix).
- Un clic sur une case amène son détail dans la fiche : la colonne montre maintenant une carte
  par case (BL avec Lier / Délier, Logiflow, la pièce avec ses montants et l'addition, Dext / Yooz),
  à la place de l'ancienne chaîne verticale.
- La liste « Aussi » ne répète plus ce que la frise montre déjà (aucun BL rattaché, n° pas encore
  dans Logiflow).

## 0.2.0 — 30 novembre 2026

- Factures et avoirs qui n'impriment pas tous leurs totaux (tableur avec le HT et un taux de TVA
  par ligne, sans TVA ni TTC : SUD TRADING) : la TVA et le TTC sont calculés depuis les lignes et
  marqués « calculée ». Plus d'alerte « le montant TTC manque » pour ces pièces. Les factures
  déjà lues et pas encore validées sont complétées toutes seules à la mise à jour.
  Pas de calcul si une ligne n'a pas son taux de TVA, ou si les taux diffèrent et que les lignes
  ne font pas le HT imprimé.
- Tableurs : une correspondance de colonnes gardée sur une fiche fournisseur ne masque plus des
  intitulés maintenant reconnus (BL Polyflame resté sans quantités ni prix) ; quand les colonnes
  trouvées ne donnent ni quantité ni prix, Claude est interrogé sur les colonnes.

## 0.1.0 — 30 novembre 2026

Première version numérotée : tout ce qui a été fusionné jusqu'à la PR #69.

- Le numéro de version s'affiche en bas de la barre latérale ; au survol, les versions de l'app et
  du worker (en orange si elles diffèrent).
- Les BL en tableur dont les colonnes sont titrées en anglais (Item, Quantity, Price, EAN Product…)
  sont lus avec leurs quantités et leurs prix, donc avec leur Total HT (BL Polyflame).
