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

## RTMP mensuelle (0.20.0, lot 4)

Migration 0043 : `contrat_facture` (émettrice, client, `taux` 1,2 %, `taux_tva`, `code_site` Phénix,
`base` `ca_ttc` net des retours ou `ca_ttc_brut`, `echeance_jours`, désignation, référence, `actif`),
`facture_rtmp` (CA retenu, source `apiflow` ou `saisi`, ce qu'Apiflow donnait) et un index unique
« une facture par contrat et par mois, hors annulée ». Code : `gmflow_core::facturation::rtmp`,
routes `/api/facturation/rtmp/...` (`routes/facturation_rtmp.rs`, dans le routeur admin du module).

- **CA** : `GET {Apiflow}/api/performance/ca?groupBy=mois&site=…&dateDebut=…&dateFin=…`, lu par l'app à la
  demande de l'administrateur (adresse et clé de Réglages > Serveur du magasin, pas de redirection). Le
  site est celui du contrat, à défaut `societe.code_site` de la société cliente. Une réponse sans ligne
  pour ce site et ce mois est une erreur, jamais un zéro ; la saisie à la main reste possible.
- **Calcul** : HT = CA × taux arrondi au centime, TVA arrondie, TTC = HT + TVA (398 781 → 4 785,37 /
  957,07 / 5 742,44). Une ligne : désignation du contrat, puis protocole, période, CA, calcul.
- **Préparer le mois** (`GET /rtmp/mois`, `POST /rtmp/preparer`) : un brouillon par contrat actif, en
  une transaction (tout ou rien) ; le mois doit être terminé ; la date du brouillon est celle du jour.
- **Rappel** : le worker (tâche `Alertes`, toutes les 5 min) envoie un courriel le mois suivant tant
  qu'un contrat actif n'a pas sa facture RTMP (brouillon compris), une fois par mois (`parametre`
  `rtmp_rappel`) ; `GET /rtmp/rappel` donne le même état à la page.
- **Interface** : `/facturation/preparer` (`RtmpMois.svelte`, lien « Préparer le mois » du groupe
  Facturation) ; contrats dans l'onglet « Contrats RTMP » de chaque société (Réglages > Facturation,
  `reglages/facturation/ContratsRtmp.svelte`).
- Tests : `gmflow-core/tests/facturation_rtmp.rs` (Apiflow simulé, préparation simultanée,
  rappel), `gmflow-app/tests/facturation_rtmp.rs` (refus non-admin sur chaque route, parcours).
