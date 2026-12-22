# Module Facturation (0.18.0 : socle et envoi)

Réservé aux administrateurs : toute l'API `/api/facturation/...` (lecture comprise) répond « accès
refusé » aux autres comptes. Plan complet : 4 lots (socle, RTMP, envoi, appels TTM).

## Cycle d'une facture

`brouillon` (modifiable, sans numéro) → `emise` (numéro, PDF et XML figés) → `envoyee` → `payee`
(envoi et paiement : voir « Envoi »), ou `annulee` quand un avoir couvre toute la facture.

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
- **Envoi** : le mail au client (et l'essai, la relance, l'envoi groupé : même chemin du worker,
  `envoi_facture::pieces_en_plus`) joint les PDF d'origine des appels liés (`ttm::pieces_jointes_de_facture`,
  empreinte revérifiée, nom `Appel TTM <n°>.pdf`) après le PDF de la facture. `GET .../envoi` donne
  `pieces_jointes` et `avertissements` (rachat sans appel lié, appel saisi à la main sans PDF) pour la
  confirmation ; le journal `facture_envoyee` garde `pieces`. Pas de pièce en plus pour le dépôt
  Dext/Yooz (l'appel est déjà page 2 du PDF : un seul fichier à classer) ni pour un avoir.
- **Solde** (`GET /solde?annee=`) : par société et par mois, collecte (factures et avoirs reçus de TTM)
  moins rachat (factures et avoirs émis, appels déjà facturés).
- **Tarifs** (`tarif_rachat`) : prix à la tonne par matière et par période.
- Corpus : l'appel modèle `TTM/07-26110119` (un scan lu par OCR) est dans le corpus de rejeu
  (`docs/corpus.md`).
## Envoi (0.18.0)

Tout est au clic, après confirmation (`confirme: true` dans le corps, sinon 400) ; jamais
automatique. Routes sous `/api/facturation` (administrateurs seulement, comme le reste) :

| Route | Rôle |
|---|---|
| `GET /factures/{id}/envoi` | message proposé (modèle du client rendu), boîte, dépôts possibles, blocages, historique |
| `POST /factures/{id}/envoi` | demande : `client`, `depot_vente`, `depot_achat`, `renvoyer`, et le message modifié (`destinataires`, `copie`, `objet`, `corps`) |
| `POST /factures/{id}/envoi/essai`, `POST /clients/{id}/essai` | essai vers `a` (adresse d'un administrateur), jamais vers le client |
| `POST /envois` | envoi groupé (`facture_ids`, 100 au plus) ; une facture refusée n'arrête pas les autres |
| `GET /envois?etat=erreur&facture_id=` | journal d'envoi |
| `POST /envois/{id}/relancer` | relance d'un envoi en échec |
| `POST /factures/{id}/paiement`, `DELETE` | statut payée (date, montant) / annulation |
| `GET /boites` | boîtes qui peuvent envoyer (SMTP configuré ou non) |

- **Boîte d'envoi** : `societe.boite_envoi_id`, sinon la première boîte active de la société avec
  SMTP. Mail depuis son adresse, PDF joint, copie dans `boite_mail.dossier_envoyes` (un échec de la
  copie est noté sur l'envoi, le mail est parti).
- **Modèles** (`client_facture.modele_objet` / `modele_corps`) : variables `{numero}`, `{mois}`,
  `{montant}`, `{client}`, `{societe}`, `{date}`, `{echeance}`, `{type}` ; inconnue = refusée. Défaut :
  « Facture {numero} - {societe} » et un texte court.
- **Dépôts Dext/Yooz** : adresse de collecte de la société (`societe.adresse_depot`), depuis
  l'adresse d'expédition de GMFlow ; `depot_vente` chez l'émetteur, `depot_achat` chez la société
  cliente (`client_facture.societe_id`), coché d'office pour la nature RTMP.
- **Suivi** : table `envoi_facture`, une ligne par canal (`client`, `depot_vente`, `depot_achat`,
  `essai`), états `attente` -> `en_cours` -> `envoye` | `erreur`. Le message est figé à la demande.
  Tâche `EnvoyerFacture` de la file `envoi`, jamais rejouée : réservation `attente` -> `en_cours`
  avant le SMTP. Un deuxième clic sur un canal déjà demandé ou envoyé est refusé (`deja_envoye`)
  sauf `renvoyer`. Un envoi `en_cours` depuis plus de 15 min passe en erreur « état inconnu » (tâche
  des alertes), jamais renvoyé seul ; seule une relance confirmée le renvoie.
- **Statut** : le mail au client (pas le dépôt, pas l'essai) passe la facture de `emise` à
  `envoyee`. `payee` se pose à la main (`payee_le`, `montant_paye`), annulable ; un avoir ne se paie pas.
- Écrans : `FactureEnvoi.svelte` (dialogues Envoyer et Marquer payée, journal des envois, relance),
  branché sur `ACTIONS_FACTURE` (`lib/facturation.ts`, `actionsEnvoi` : Envoyer… principal d'une
  facture émise, Marquer payée…, Renvoyer…) et monté dans `FactureFiche.svelte` ; `ClientEnvoi.svelte`
  (boîte de chaque société et « Envoyer un essai ») sous le formulaire d'un client, dont les champs
  objet et texte du mail portent le modèle ; page `/facturation/envois` (journal, échecs, envoi
  groupé ; pas encore dans le menu).

## Écrans (web/src)

**Raccourcis (0.21.0).** « Émettre et envoyer… » (`web/src/lib/ui/EmettreEnvoyer.svelte`, logique et
tests dans `web/src/lib/enchainement.ts`) enchaîne l'émission et l'envoi d'un brouillon en une seule
confirmation : le dialogue lit la fiche, l'aperçu d'envoi et le prochain numéro, dit ce qui partira
(mail si rien ne le bloque, dépôts réglés, jamais un canal déjà parti), puis appelle `/emettre` et
`/envoi` avec le message du modèle du client. Aucune route nouvelle. Si l'envoi échoue après
l'émission, la facture reste émise et le message renvoie à sa fiche. Le bouton est sur la fiche d'un
appel TTM (« Facturer et envoyer… » crée d'abord le brouillon), sur un brouillon de facture
(`ctx.emettreEnvoyer` de `barreActions`) et sur chaque brouillon de « Préparer le mois ». Appels TTM :
trois étapes (`etapesAppel`), deux filtres, « Autres gestes » replié ; Tarifs et Solde sont dans
Réglages > Facturation > Rachat TTM (`?ttm=solde`, les anciennes adresses `?vue=` y redirigent). La
page `/facturation/envois` (envoi groupé, journal) n'est plus dans le menu : on y vient du filtre
« À envoyer » et du pied de liste des Factures émises.

**Une société à la fois (0.20.6).** Tout le module suit la société choisie en haut de l'écran, au sens
de la société **émettrice** : Factures émises (`?societe_id=`), Envois aux clients (journal
`/envois?societe_id=` et factures à envoyer), Appels TTM (liste, PDF déposés `/ttm/depots?societe_id=`
— un dépôt pas encore lu reste visible partout —, solde), Préparer le mois (contrats RTMP dont la
société est l'émetteur : la RTMP se prépare sous MS CONSULTANTS). Changer de société ferme la facture
ou l'appel ouvert ; un appel d'une autre société n'est jamais affiché ; les cases cochées pour un envoi
groupé sont vidées. Une nouvelle facture prend la société choisie comme émetteur. Clients et tarifs TTM
restent communs. « Toutes » (aucune société choisie) montre tout.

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

Migration 0043 : `contrat_facture` (émettrice, client, `taux` 1,2 %, `taux_tva`, `echeance_jours`,
désignation, référence, `actif`), `facture_rtmp` (CA TTC saisi retenu pour chaque facture) et un index
unique « une facture par contrat et par mois, hors annulée ». Code : `gmflow_core::facturation::rtmp`,
routes `/api/facturation/rtmp/...` (`routes/facturation_rtmp.rs`, dans le routeur admin du module).

- **CA** : saisi à la main chaque mois par l'administrateur (CA Phénix + cartes cadeaux, Illicado,
  etc.). Aucune lecture dans Apiflow ni ailleurs, aucun pré-remplissage, jamais 0 par défaut : un CA
  vide, nul ou négatif est refusé.
- **Calcul** : HT = CA × taux arrondi au centime, TVA arrondie, TTC = HT + TVA (398 781 → 4 785,37 /
  957,07 / 5 742,44). Une ligne : désignation du contrat, puis protocole, période, CA, calcul.
- **Préparer le mois** (`GET /rtmp/mois`, `POST /rtmp/apercu` pour le calcul en direct, `POST /rtmp/preparer`) : un brouillon par contrat actif, en
  une transaction (tout ou rien) ; le mois doit être terminé ; la date du brouillon est celle du jour.
- **Rappel** : le worker (tâche `Alertes`, toutes les 5 min) envoie un courriel le mois suivant tant
  qu'un contrat actif n'a pas sa facture RTMP (brouillon compris), une fois par mois (`parametre`
  `rtmp_rappel`) ; `GET /rtmp/rappel` donne le même état à la page.
- **Interface** : `/facturation/preparer` (`RtmpMois.svelte`, lien « Préparer le mois » du groupe
  Facturation) ; contrats dans l'onglet « Contrats RTMP » de chaque société (Réglages > Facturation,
  `reglages/facturation/ContratsRtmp.svelte`).
- Tests : `gmflow-core/tests/facturation_rtmp.rs` (préparation simultanée,
  rappel), `gmflow-app/tests/facturation_rtmp.rs` (refus non-admin sur chaque route, parcours).

## Palettes BMB (0.26.0)

BMB rachète les palettes des magasins. Page `/facturation/palettes`, API
`/api/facturation/palettes` (`GET /`, `POST /facture`, `PUT /tarifs`), module `palettes`.

- **Prix** (`tarif_palette`, migration 0047) : un prix HT par type (`europe`, `perdue`). La table est
  vide au départ : le dépôt est public, les prix se règlent dans l'application (Réglages > Facturation).
- **Client** : la fiche active dont le nom commence par « BMB » ; sans elle, la facturation est refusée.
- **Facture** : nature `palettes` (`rachat` est propre aux appels TTM), une ligne par type compté, TVA
  20 %, livraison, à réception, datée du jour. La date d'enlèvement est imprimée sur les lignes et
  gardée dans `periode_debut` / `periode_fin`.
- **Quantités de la liste** : relues sur les lignes dont la désignation commence par `PALEURO` ou
  `PALPERD`. Une désignation réécrite dans le brouillon n'est plus comptée.
- Émission, envoi, avoir et paiement : ceux du module.
