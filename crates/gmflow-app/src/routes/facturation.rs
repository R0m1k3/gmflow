//! Module Facturation (`/api/facturation/...`) : sociétés émettrices, clients, factures émises.
//!
//! Tout est réservé aux administrateurs, lecture comprise : le routeur entier passe par la garde
//! `garde_admin` (une route ajoutée plus tard est protégée sans qu'on y pense), et chaque
//! gestionnaire prend aussi `AccesAdmin` pour connaître l'auteur.

use axum::extract::{Path, Query, Request, State};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use gmflow_core::controles;
use gmflow_core::facturation::base::{
    self, EntreeFacture, ErreurFacturation, Fiche, Filtres, Resume,
};
use gmflow_core::facturation::numero;
use gmflow_core::iban;
use gmflow_core::montant::{self, Decimal};

use super::fichiers::{CSP_PDF, disposition_avec};
use crate::acces::AccesAdmin;
use crate::erreur::{ErreurApi, Refus, Resultat};
use crate::etat::Etat;

impl From<ErreurFacturation> for ErreurApi {
    fn from(e: ErreurFacturation) -> Self {
        match e {
            ErreurFacturation::Donnees(m) => ErreurApi::Donnees(m),
            ErreurFacturation::Absente => ErreurApi::Absent,
            ErreurFacturation::Etat(m) => ErreurApi::ConflitCode {
                code: Refus::Etat,
                message: m,
            },
            ErreurFacturation::CompteurAbsent => ErreurApi::ConflitCode {
                code: Refus::CompteurAbsent,
                message: e.to_string(),
            },
            ErreurFacturation::Interne(e) => ErreurApi::Interne(e),
        }
    }
}

/// Garde de tout le module : un compte qui n'est pas administrateur reçoit « accès refusé ».
async fn garde_admin(_a: AccesAdmin, req: Request, next: Next) -> Response {
    next.run(req).await
}

pub fn routeur(etat: Etat) -> Router<Etat> {
    Router::new()
        .route("/societes", get(societes))
        .route("/societes/{id}", put(modifier_societe))
        .route("/societes/{id}/compteur", put(regler_compteur))
        .route("/clients", get(clients).post(creer_client))
        .route("/clients/{id}", put(modifier_client))
        .route("/factures", get(factures).post(creer_facture))
        .route(
            "/factures/{id}",
            get(fiche).put(modifier_facture).delete(supprimer_facture),
        )
        .route("/factures/{id}/emettre", post(emettre))
        .route("/factures/{id}/avoir", post(creer_avoir))
        .route("/factures/{id}/pdf", get(pdf))
        .nest("/rtmp", super::facturation_rtmp::routeur())
        .nest("/palettes", super::facturation_palettes::routeur())
        // Envoi, dépôt Dext/Yooz, journal d'envoi, paiement (lot « envoi »).
        .merge(super::facturation_envoi::routes())
        .route_layer(middleware::from_fn_with_state(etat, garde_admin))
}

fn vide_en_null(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn champ(champ: &'static str, message: &str) -> ErreurApi {
    ErreurApi::Champ {
        champ,
        message: message.into(),
    }
}

fn controler_identite(siret: &Option<String>, tva: &Option<String>) -> Resultat<()> {
    if let Some(s) = siret
        && !controles::siret_valide(s)
    {
        return Err(champ(
            "siret",
            "SIRET invalide (14 chiffres, clé de contrôle)",
        ));
    }
    if let Some(t) = tva
        && !controles::tva_valide(t)
    {
        return Err(champ("tva", "n° de TVA invalide"));
    }
    Ok(())
}

// --- Sociétés émettrices -------------------------------------------------------------------

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CompteurFacture {
    annee: i32,
    dernier: i32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SocieteEmettrice {
    id: i64,
    raison_sociale: String,
    siret: Option<String>,
    tva: Option<String>,
    forme_juridique: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    capital: Option<Decimal>,
    rcs: Option<String>,
    adresse_emission: Option<String>,
    telephone: Option<String>,
    courriel_facturation: Option<String>,
    site_web: Option<String>,
    iban: Option<String>,
    bic: Option<String>,
    prefixe_facture: String,
    prefixe_avoir: String,
    code_site: Option<String>,
    emettrice: bool,
    holding: bool,
    boite_envoi_id: Option<i64>,
    archivee: bool,
    /// Dernier numéro attribué par année (la plus récente d'abord).
    compteurs: Vec<CompteurFacture>,
}

pub async fn societes(
    _a: AccesAdmin,
    State(etat): State<Etat>,
) -> Resultat<Json<Vec<SocieteEmettrice>>> {
    let lignes = sqlx::query!(
        "select id, raison_sociale, siret, tva, forme_juridique, capital, rcs, adresse_emission, telephone,
                courriel_facturation, site_web, iban, bic, prefixe_facture, prefixe_avoir, code_site,
                emettrice, holding, boite_envoi_id, archivee
         from societe order by holding desc, raison_sociale"
    )
    .fetch_all(&etat.pool)
    .await?;
    let compteurs =
        sqlx::query!("select societe_id, annee, dernier from compteur_facture order by annee desc")
            .fetch_all(&etat.pool)
            .await?;
    Ok(Json(
        lignes
            .into_iter()
            .map(|s| SocieteEmettrice {
                compteurs: compteurs
                    .iter()
                    .filter(|c| c.societe_id == s.id)
                    .map(|c| CompteurFacture {
                        annee: c.annee,
                        dernier: c.dernier,
                    })
                    .collect(),
                id: s.id,
                raison_sociale: s.raison_sociale,
                siret: s.siret,
                tva: s.tva,
                forme_juridique: s.forme_juridique,
                capital: s.capital,
                rcs: s.rcs,
                adresse_emission: s.adresse_emission,
                telephone: s.telephone,
                courriel_facturation: s.courriel_facturation,
                site_web: s.site_web,
                iban: s.iban,
                bic: s.bic,
                prefixe_facture: s.prefixe_facture,
                prefixe_avoir: s.prefixe_avoir,
                code_site: s.code_site,
                emettrice: s.emettrice,
                holding: s.holding,
                boite_envoi_id: s.boite_envoi_id,
                archivee: s.archivee,
            })
            .collect(),
    ))
}

/// Ce que Réglages > Facturation règle sur une société (raison sociale, SIRET et TVA se règlent
/// dans Réglages > Sociétés).
#[derive(Deserialize, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, optional_fields = nullable)
)]
pub struct EntreeEmission {
    #[serde(default)]
    forme_juridique: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    capital: Option<Decimal>,
    #[serde(default)]
    rcs: Option<String>,
    #[serde(default)]
    adresse_emission: Option<String>,
    #[serde(default)]
    telephone: Option<String>,
    #[serde(default)]
    courriel_facturation: Option<String>,
    #[serde(default)]
    site_web: Option<String>,
    #[serde(default)]
    iban: Option<String>,
    #[serde(default)]
    bic: Option<String>,
    #[serde(default)]
    prefixe_facture: Option<String>,
    #[serde(default)]
    prefixe_avoir: Option<String>,
    #[serde(default)]
    code_site: Option<String>,
    #[serde(default)]
    emettrice: bool,
    #[serde(default)]
    holding: bool,
    #[serde(default)]
    boite_envoi_id: Option<i64>,
}

pub async fn modifier_societe(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(mut e): Json<EntreeEmission>,
) -> Resultat<Json<serde_json::Value>> {
    e.forme_juridique = vide_en_null(e.forme_juridique);
    e.rcs = vide_en_null(e.rcs);
    e.adresse_emission = vide_en_null(e.adresse_emission);
    e.telephone = vide_en_null(e.telephone);
    e.courriel_facturation = vide_en_null(e.courriel_facturation);
    e.site_web = vide_en_null(e.site_web);
    e.code_site = vide_en_null(e.code_site);
    e.iban = vide_en_null(e.iban).map(|i| iban::compacte(&i));
    e.bic = vide_en_null(e.bic).map(|b| b.replace(' ', "").to_uppercase());
    if let Some(i) = &e.iban
        && !iban::valide(i)
    {
        return Err(champ("iban", "IBAN invalide"));
    }
    if let Some(b) = &e.bic
        && !iban::bic_valide(b)
    {
        return Err(champ("bic", "BIC invalide"));
    }
    if let Some(c) = &e.courriel_facturation
        && !c.contains('@')
    {
        return Err(champ("courriel_facturation", "adresse e-mail invalide"));
    }
    let capital = match e.capital {
        Some(c) if c < Decimal::ZERO => return Err(champ("capital", "capital négatif")),
        Some(c) => Some(montant::montant(c).ok_or_else(|| champ("capital", "capital trop grand"))?),
        None => None,
    };
    let prefixe = |v: Option<String>, defaut: &str, nom: &'static str| -> Resultat<String> {
        let p = vide_en_null(v)
            .unwrap_or_else(|| defaut.into())
            .to_uppercase();
        if p.is_empty() || p.len() > 4 || !p.chars().all(|c| c.is_ascii_uppercase()) {
            return Err(champ(nom, "1 à 4 lettres"));
        }
        Ok(p)
    };
    let prefixe_facture = prefixe(e.prefixe_facture.take(), "FA", "prefixe_facture")?;
    let prefixe_avoir = prefixe(e.prefixe_avoir.take(), "AV", "prefixe_avoir")?;
    let mut tx = etat.pool.begin().await?;
    let r = sqlx::query!(
        "update societe set forme_juridique = $2, capital = $3, rcs = $4, adresse_emission = $5,
             telephone = $6, courriel_facturation = $7, site_web = $8, iban = $9, bic = $10,
             prefixe_facture = $11, prefixe_avoir = $12, code_site = $13, emettrice = $14,
             holding = $15, boite_envoi_id = $16
         where id = $1",
        id,
        e.forme_juridique,
        capital,
        e.rcs,
        e.adresse_emission,
        e.telephone,
        e.courriel_facturation,
        e.site_web,
        e.iban,
        e.bic,
        prefixe_facture,
        prefixe_avoir,
        e.code_site,
        e.emettrice,
        e.holding,
        e.boite_envoi_id
    )
    .execute(&mut *tx)
    .await?;
    if r.rows_affected() == 0 {
        return Err(ErreurApi::Absent);
    }
    gmflow_core::journal::ecrire(
        &mut *tx,
        Some(a.utilisateur_id),
        "facturation_societe",
        "societe",
        Some(id.to_string()),
        serde_json::json!({"emettrice": e.emettrice, "holding": e.holding}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EntreeCompteur {
    annee: i32,
    dernier: i32,
}

pub async fn regler_compteur(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeCompteur>,
) -> Resultat<Json<serde_json::Value>> {
    numero::regler_dernier(&etat.pool, id, e.annee, e.dernier).await?;
    gmflow_core::journal::ecrire(
        &etat.pool,
        Some(a.utilisateur_id),
        "facturation_compteur",
        "societe",
        Some(id.to_string()),
        serde_json::json!({"annee": e.annee, "dernier": e.dernier}),
    )
    .await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

// --- Clients -------------------------------------------------------------------------------

#[derive(Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ClientFacture")
)]
pub struct Client {
    id: i64,
    raison_sociale: String,
    adresse: String,
    siret: Option<String>,
    tva: Option<String>,
    code_client: Option<String>,
    courriels: Vec<String>,
    copie: Vec<String>,
    modele_objet: Option<String>,
    modele_corps: Option<String>,
    societe_id: Option<i64>,
    fournisseur_id: Option<i64>,
    archive: bool,
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "EntreeClientFacture", optional_fields = nullable)
)]
pub struct EntreeClient {
    raison_sociale: String,
    #[serde(default)]
    adresse: String,
    #[serde(default)]
    siret: Option<String>,
    #[serde(default)]
    tva: Option<String>,
    #[serde(default)]
    code_client: Option<String>,
    #[serde(default)]
    courriels: Vec<String>,
    #[serde(default)]
    copie: Vec<String>,
    #[serde(default)]
    modele_objet: Option<String>,
    #[serde(default)]
    modele_corps: Option<String>,
    #[serde(default)]
    societe_id: Option<i64>,
    #[serde(default)]
    fournisseur_id: Option<i64>,
    #[serde(default)]
    archive: bool,
}

impl EntreeClient {
    fn nettoyer(mut self) -> Resultat<Self> {
        self.raison_sociale = self.raison_sociale.trim().to_string();
        if self.raison_sociale.is_empty() {
            return Err(champ("raison_sociale", "raison sociale obligatoire"));
        }
        self.adresse = self.adresse.trim().to_string();
        self.siret = vide_en_null(self.siret);
        self.tva = vide_en_null(self.tva);
        controler_identite(&self.siret, &self.tva)?;
        self.code_client = vide_en_null(self.code_client);
        self.modele_objet = vide_en_null(self.modele_objet);
        self.modele_corps = vide_en_null(self.modele_corps);
        for (nom, modele) in [
            ("modele_objet", &self.modele_objet),
            ("modele_corps", &self.modele_corps),
        ] {
            if let Some(m) = modele
                && let Err(e) = gmflow_core::facturation::envoi::controler_modele(m)
            {
                return Err(champ(nom, &e));
            }
        }
        for (nom, liste) in [
            ("courriels", &mut self.courriels),
            ("copie", &mut self.copie),
        ] {
            *liste = std::mem::take(liste)
                .into_iter()
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect();
            if liste.iter().any(|c| !c.contains('@')) {
                return Err(champ(nom, "adresse e-mail invalide"));
            }
        }
        Ok(self)
    }
}

pub async fn clients(_a: AccesAdmin, State(etat): State<Etat>) -> Resultat<Json<Vec<Client>>> {
    let v = sqlx::query_as!(
        Client,
        "select id, raison_sociale, adresse, siret, tva, code_client, courriels, copie, modele_objet,
                modele_corps, societe_id, fournisseur_id, archive
         from client_facture order by archive, raison_sociale"
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(v))
}

pub async fn creer_client(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeClient>,
) -> Resultat<Json<Client>> {
    let e = e.nettoyer()?;
    let mut tx = etat.pool.begin().await?;
    let c = sqlx::query_as!(
        Client,
        "insert into client_facture (raison_sociale, adresse, siret, tva, code_client, courriels, copie,
             modele_objet, modele_corps, societe_id, fournisseur_id, archive)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
         returning id, raison_sociale, adresse, siret, tva, code_client, courriels, copie, modele_objet,
                   modele_corps, societe_id, fournisseur_id, archive",
        e.raison_sociale,
        e.adresse,
        e.siret,
        e.tva,
        e.code_client,
        &e.courriels,
        &e.copie,
        e.modele_objet,
        e.modele_corps,
        e.societe_id,
        e.fournisseur_id,
        e.archive
    )
    .fetch_one(&mut *tx)
    .await?;
    gmflow_core::journal::ecrire(
        &mut *tx,
        Some(a.utilisateur_id),
        "facturation_client_creation",
        "client_facture",
        Some(c.id.to_string()),
        serde_json::json!({"raison_sociale": c.raison_sociale}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(c))
}

pub async fn modifier_client(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeClient>,
) -> Resultat<Json<Client>> {
    let e = e.nettoyer()?;
    let mut tx = etat.pool.begin().await?;
    let c = sqlx::query_as!(
        Client,
        "update client_facture set raison_sociale = $2, adresse = $3, siret = $4, tva = $5,
             code_client = $6, courriels = $7, copie = $8, modele_objet = $9, modele_corps = $10,
             societe_id = $11, fournisseur_id = $12, archive = $13
         where id = $1
         returning id, raison_sociale, adresse, siret, tva, code_client, courriels, copie, modele_objet,
                   modele_corps, societe_id, fournisseur_id, archive",
        id,
        e.raison_sociale,
        e.adresse,
        e.siret,
        e.tva,
        e.code_client,
        &e.courriels,
        &e.copie,
        e.modele_objet,
        e.modele_corps,
        e.societe_id,
        e.fournisseur_id,
        e.archive
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurApi::Absent)?;
    gmflow_core::journal::ecrire(
        &mut *tx,
        Some(a.utilisateur_id),
        "facturation_client_modification",
        "client_facture",
        Some(id.to_string()),
        serde_json::json!({"raison_sociale": c.raison_sociale}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(c))
}

// --- Factures ------------------------------------------------------------------------------

pub async fn factures(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(f): Query<Filtres>,
) -> Resultat<Json<Vec<Resume>>> {
    Ok(Json(base::lister(&etat.pool, &f, 500).await?))
}

pub async fn fiche(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Fiche>> {
    Ok(Json(base::fiche(&etat.pool, id).await?))
}

pub async fn creer_facture(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeFacture>,
) -> Resultat<Json<Fiche>> {
    let id = base::creer_brouillon(&etat.pool, a.utilisateur_id, e).await?;
    Ok(Json(base::fiche(&etat.pool, id).await?))
}

pub async fn modifier_facture(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeFacture>,
) -> Resultat<Json<Fiche>> {
    base::modifier_brouillon(&etat.pool, a.utilisateur_id, id, e).await?;
    Ok(Json(base::fiche(&etat.pool, id).await?))
}

pub async fn supprimer_facture(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<serde_json::Value>> {
    base::supprimer_brouillon(&etat.pool, a.utilisateur_id, id).await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

pub async fn emettre(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Fiche>> {
    Ok(Json(
        base::emettre(&etat.pool, &etat.config.fichiers, a.utilisateur_id, id).await?,
    ))
}

pub async fn creer_avoir(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Fiche>> {
    let avoir = base::creer_avoir(&etat.pool, a.utilisateur_id, id).await?;
    Ok(Json(base::fiche(&etat.pool, avoir).await?))
}

/// PDF de la facture, affichable dans la page (aperçu) : figé pour une facture émise, avec filigrane
/// pour un brouillon.
pub async fn pdf(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let (octets, nom) = base::pdf_de(&etat.pool, &etat.config.fichiers, id).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                disposition_avec("inline", &nom),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_SECURITY_POLICY, CSP_PDF.to_string()),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        octets,
    )
        .into_response())
}
