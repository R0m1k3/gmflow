# Module Facturation (0.17.0, lot 1 : socle)

Réservé aux administrateurs : toute l'API `/api/facturation/...` (lecture comprise) répond « accès
refusé » aux autres comptes. Plan complet : 4 lots (socle, RTMP, envoi, appels TTM).

## Cycle d'une facture

`brouillon` (modifiable, sans numéro) → `emise` (numéro, PDF et XML figés) → `envoyee` → `payee`
(envoi et paiement : lot 3), ou `annulee` quand un avoir couvre toute la facture.

- **Émettre** (`POST /factures/{id}/emettre`) : une transaction verrouille la facture, attribue le
  numéro, fabrique le PDF Factur-X, écrit `factures/<société>/<numéro>.pdf` et `.xml` sous le volume
  des fichiers, garde les empreintes SHA-256 et passe la facture en `emise`. Si une étape échoue, le
  compteur revient en arrière : pas de trou.
- **Figée** : l'API refuse toute modification ou suppression ; un déclencheur de la base refuse aussi
  (lignes, totaux, numéro, date, émetteur, client, PDF). Seul le suivi (statut) bouge.
- **Avoir** (`POST /factures/{id}/avoir`) : brouillon d'avoir avec les lignes de la facture (à retoucher
  pour un avoir partiel), puis émission. Total des avoirs émis ≤ facture. Le PDF est servi depuis le
  fichier figé, dont l'empreinte est revérifiée.

## Numérotation

`FA{AA}{MM}-{NNNN}` : AA et MM de la date de facture, NNNN = compteur de la société pour l'année de
cette date (table `compteur_facture`). Les avoirs : préfixe `AV`, même compteur (`AV2612-0041`). Les
préfixes se règlent par société. **Reprise de Dolibarr** : `PUT /societes/{id}/compteur`
`{annee, dernier}` ; NANCY DIFFUSION 39, FROUARD DISTRIBUTION 53, MS CONSULTANTS 2 (2026). Sans
compteur réglé pour la société, l'émission est refusée (code `compteur_absent`). On ne peut pas
descendre sous un rang déjà émis par GMFlow.

## Montants

`rust_decimal`, jamais de flottant : total de ligne = quantité × PU arrondi au centime, puis base HT
et TVA arrondies par taux ; TTC = HT + TVA arrondie. Quantité à 3 décimales (unité libre : « T »), PU
à 4. Autoliquidation : toutes les lignes à 0 %, n° de TVA du client obligatoire, mention
« Autoliquidation - art. 283-2 sexies du CGI » (catégorie `AE` dans le XML).

## PDF Factur-X

`facturation::pdf` : Typst 0.15 (`typst`, `typst-pdf`, `typst-layout`) compile le gabarit
`crates/gmflow-core/src/facturation/facture.typ` (versionné) avec les données de la facture en JSON ;
polices Source Sans 3 (OFL) dans `crates/gmflow-core/assets/polices/`, embarquées. Typst produit le
**PDF/A-3b** avec le XML en pièce jointe (`factur-x.xml`, relation `Alternative`) ; `lopdf` ajoute
au flux XMP les propriétés Factur-X (`fx:DocumentType`, `ConformanceLevel` = `EN 16931`…) et leur
déclaration PDF/A. Le XML CII (profil EN 16931) est écrit à la main dans `facturation::cii`.
Un brouillon donne un aperçu avec filigrane, sans XML. À faire passer par un validateur externe
(veraPDF, Mustang) avant la bascule en production.

## Tests

`gmflow-core/tests/facturation_pdf.rs` (PDF relu par le lecteur Factur-X de GMFlow),
`facturation_base.rs` (numéros simultanés, remise à zéro annuelle, reprise, factures figées, avoirs),
`gmflow-app/tests/facturation.rs` (refus non-admin sur chaque route, parcours complet).
Exemples de PDF : `GMFLOW_EXEMPLES=/dossier cargo test -p gmflow-core --test facturation_pdf`.

## Rachat TTM (0.19.0, lot 3)

TTM Environnement rachète le carton et le plastique des magasins : elle envoie un « appel de
facture » (n°, date, compte, lignes matière / tonnes / prix à la tonne), le magasin émet la facture
de rachat. Tout est réservé aux administrateurs (`/api/facturation/ttm/*`, page
`/facturation/appels-ttm`).

- **Lecture** (`worker/src/lecture/appel.rs`) : un PDF dont le début dit « appel de facture » (ou
  déposé à la main) est lu avec son propre schéma, jamais comme une facture. Le document a le type
  `appel_facture` et l'état `ignore` (ni liste, ni dépôt, ni rapprochement) ; `ttm::ranger_document`
  crée la fiche `appel_ttm` (n° unique par `numero_cle`, copie du PDF sous `appels-ttm/`). Texte du
  PDF ou OCR d'un scan : les deux sont reconnus.
- **Contrôles** (`ttm::alertes`) : bloquants (société inconnue ou non émettrice, aucune ligne, poids
  ou prix absent, tonnes × prix différent du montant, somme différente du total) et avertissements
  (écart de tarif, unité autre que T, TVA non nulle). L'état d'un appel se déduit : `a_verifier`,
  `pret`, `brouillon`, `facturee`, `deja_facture`, `ecarte`.
- **Facture de rachat** (`ttm::creer_facture`) : brouillon de nature rachat, client TTM, TVA 0 %
  autoliquidation, échéance 45 jours fin de mois, virement. À l'émission, l'appel est la page 2 du
  PDF : Typst ne peut pas inclure un PDF en PDF/A, les pages sont rastérisées (`pdftoppm`) et le PDF
  d'origine est joint (relation `supplement`) ; le Factur-X reste valide.
- **Rattrapage** : dépôt de PDF (`POST /depot`, lecture suivie par `GET /depots`), saisie à la main,
  ou « déjà facturé hors GMFlow » (n° externe facultatif) : l'appel compte dans le solde sans facture.
- **Solde** (`GET /solde?annee=`) : par société et par mois, collecte (factures et avoirs reçus de TTM)
  moins rachat (factures et avoirs émis, appels déjà facturés).
- **Tarifs** (`tarif_rachat`) : prix à la tonne par matière et par période.
- Corpus : l'appel modèle `TTM/07-26110119` (un scan lu par OCR) est dans le corpus de rejeu
  (`docs/corpus.md`).

## Écrans (web/src)

Réservés aux admins (menu et pages masqués, refus clair sur lien direct).

- `/facturation/factures` : liste (`?filtre=`), facture ouverte (`?id=`), nouveau brouillon
  (`?nouvelle=1`). Composant `lib/ui/FactureFiche.svelte` : frise (`DocFrise`), formulaire ou
  lecture, PDF (`/api/facturation/factures/{id}/pdf`). Logique pure testée : `lib/facturation.ts`.
- `/facturation/clients` : clients facturés (une de nos sociétés, TTM…).
- `/reglages/facturation` : une carte par société (`routes/reglages/Facturation.svelte`).
- Points d'accroche pour les lots suivants : `ACTIONS_FACTURE` (`lib/facturation.ts`, boutons de la
  fiche : Envoyer, Payée…) ; `ONGLETS` (`Facturation.svelte`, un composant par onglet de la carte
  société : envoi, appels TTM, contrats RTMP, avec `entreeDe(société, changements)` pour le PUT) ;
  `CleEtape` (`ui/frise.ts`) pour de nouvelles étapes de frise.
