# Portails fournisseurs (EasyRé@) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** relever factures, avoirs et BL du portail EasyRé@ (JJA) comme une boîte mail.

**Architecture:** une boîte `boite_mail` avec `portail = 'easyrea'` ; le client HTTP du portail
vit dans `gmflow-core` (`portail::easyrea`), la relève dans le worker (`portail.rs`) construit un
EML par pièce et réutilise l'insertion des mails de `releve.rs`. Fiche de boîte adaptée côté web.

**Tech Stack:** Rust (reqwest 0.12 sans cookie store : cookies gérés à la main, lettre pour l'EML,
sqlx), SvelteKit 3.

**Spec:** `docs/superpowers/specs/2026-12-01-portails-fournisseurs-design.md`

## Global Constraints
- API : base `https://api-prod.easyrea.com/private/api/easyrea` (surchargée par
  `GMFLOW_EASYREA_URL` en build `test-utils`) ; login `POST /user/login` en
  `application/x-www-form-urlencoded` (`login`, `password`) ; cookies `token` + `xsrf-token` ;
  en-têtes `X-CSRF-Token: <xsrf-token>`, `lang: fr`, `Origin/Referer: https://easyrea.com`.
- Magasins : `GET /user/stores` (`codeMagasin`, `suffixeMagasin`, `raisonSociale`, `ville`).
- Liste : `POST /magasins/{c}/{s}/commandes/commandesX3`, corps = filtre (`statut` `FACTUREE` ou
  `BON_TRANSPORT`, `canal` `GESTION_PAR_ENTREPOT`, `typeCommande` `STANDARD`, `ordreAffichage`
  `ORDER_DATE_FACTURATION_DESC`, `nombreAffichage` 50, `page`), réponse `{results, nbResult}`.
- Facture/avoir PDF : `GET .../commandes/verifier/FACTUREE/{numeroFacture}` → `archiveTicket`, puis
  `GET .../commandes/fichier/agice/FACTUREE/{numeroFacture}/{archiveTicket}`.
- BL Excel : `GET /fo/commande/export/xls/{c}/{s}/{numeroCommande}/GESTION_PAR_ENTREPOT/BON_TRANSPORT?lang=fr&numBonLivraisons={n1,n2}&token={xsrf}` (contenu xlsx, nommé `.xlsx`).
- Migration additive uniquement (`0033_portail.sql`). Version 0.5.0 (+ `cargo update -w`, CHANGELOG).
- Aucun identifiant ni mot de passe réel dans le code, les tests ou les fixtures.

## Review Focus
- Anti-robot (réponse HTML au lieu de JSON) → erreur lisible « le portail refuse l'accès », pas de panique.
- Pièce déjà relevée (même Message-ID) → ni retéléchargée ni dupliquée (test `deja_vue_pas_retelechargee`).
- `verifier` renvoie `factureExist: false` → pièce sautée, relève continue (test `facture_absente_sautee`).
- Magasin coché qui n'existe plus sur le compte → erreur notée sur la boîte (test `magasin_inconnu`).
- Mot de passe refusé (401 au login) → `RefusAuth`, pause après 3 échecs (test `login_refuse`).

---

### Task 1: Migration et client EasyRé@ (core)
**Files:** Create `migrations/0033_portail.sql`, `crates/gmflow-core/src/portail/mod.rs`,
`crates/gmflow-core/src/portail/easyrea.rs` ; Modify `crates/gmflow-core/src/lib.rs`.
**Interfaces (Produces):**
- `alter table boite_mail add column portail text null check (portail in ('easyrea'))`.
- `pub enum ErreurPortail { Refus(String), Autre(String) }` (Display en français).
- `pub struct Magasin { code: String /* "26662-1" */, nom: String, ville: String }`
- `pub enum Genre { Facture, Avoir, Bl }`
- `pub struct PiecePortail { magasin: String, genre: Genre, numero: String, date: Option<time::Date>, nom_fichier: String, cle: String }`
  (`cle` = numéro de facture ou `numeroCommande|bl1,bl2`).
- `pub struct EasyRea` : `connecter(identifiant, mdp) -> Result<EasyRea, ErreurPortail>`,
  `magasins() -> Vec<Magasin>`, `pieces(magasin, depuis: time::Date) -> Vec<PiecePortail>`
  (factures/avoirs paginés jusqu'à `date < depuis`, plus tous les BL en cours),
  `telecharger(&PiecePortail) -> Result<Option<Vec<u8>>, ErreurPortail>` (None : absente).
- [ ] Tests unitaires de l'analyse JSON (`results` → `PiecePortail`, avoir si `avoir: true`, BL
  avec `numBonLivraisons` joints par `,`), et `Message-ID` : `message_id(&p) == "<easyrea.26662-1.JJASA26FAC0154971@portail.gmflow>"`.
- [ ] Implémenter, `cargo test -p gmflow-core portail`, commit.

### Task 2: Relève d'une boîte portail (worker)
**Files:** Create `crates/gmflow-worker/src/portail.rs` ; Modify `releve.rs` (dispatch dans
`relever` selon `portail`, `inserer_mail`/`rattacher` rendus `pub(crate)`), `test_boite.rs`
(test portail : liste des magasins en `dossiers_detail` `{nom: "26662-1", affiche: "26662-1 · FOIR FOUILLE HOUDEMONT", envoyes: false, non_selectionnable: false}`), `lib.rs`.
**Interfaces:** `pub async fn relever(ctx, boite: &Boite, bilan: &mut Bilan) -> Result<(), ErreurImap>` ;
au plus une relève par heure (`derniere_releve > now() - 1 h` → rien) ; EML via `lettre`
(expéditeur `portail@easyrea.com`, nom « JJA (EasyRé@) »), stocké par `stockage::ecrire_eml` ;
mail inséré avec `categorie 'document_seul'`, `categorie_par 'regle'`, `tri_etat 'trie'`.
- [ ] Tests d'intégration `crates/gmflow-worker/tests/portail.rs` avec un faux EasyRé@ axum
  (`GMFLOW_EASYREA_URL`) : `releve_factures_avoirs_bl` (3 mails, 3 pièces jointes, bons noms),
  + les cinq tests de la Review Focus.
- [ ] Implémenter, tests verts, commit.

### Task 3: API d'administration et liste des mails (app)
**Files:** Modify `routes/admin_boites.rs` (`portail` dans `Boite`/`EntreeBoite` ; pour un portail :
`serveur` = `easyrea.com`, port 443, `dossiers` vide permis à la création, SMTP refusé ;
`activer` exige au moins un magasin), `routes/mails.rs` (liste : mails des boîtes portail exclus),
types TS régénérés (`./scripts/types-ts.sh`), `.sqlx`.
- [ ] Tests `crates/gmflow-app/tests/` : création portail sans dossier, activation refusée sans
  magasin, mail portail absent de `GET /api/mails`.
- [ ] Implémenter, commit.

### Task 4: Interface (web)
**Files:** `web/src/routes/reglages/boites/nouvelle/+page.svelte` (choix « Boîte mail » /
« Portail fournisseur » ; portail : nom, société, portail EasyRé@, identifiant, mot de passe →
création puis fiche), `reglages/boites/[id]/+page.svelte` (portail : pas de serveur/port ni
Réponses ; « Dossiers lus » → « Magasins relevés »), `reglages/Boites.svelte` (sous-titre
« Portail EasyRé@ »), origine de la pièce « reçue par EasyRé@ ».
- [ ] `npm run check`, `npm test`, captures sur le banc, commit.

### Task 5: Version, doc, PR
- [ ] 0.5.0, `cargo update -w`, CHANGELOG, `docs/portails.md` (ajouter un portail), PR.
