//! Rachat TTM (`/api/facturation/ttm/...`) : appels à facture de TTM Environnement, ajout à la
//! main (PDF déposé ou formulaire), facture de rachat, tarifs, solde mensuel.
//!
//! Réservé aux administrateurs, comme tout le module Facturation : le routeur entier passe par la
//! garde `garde_admin`, et chaque gestionnaire prend aussi `AccesAdmin`.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use gmflow_core::facturation::ttm::{
    self, Depot, DepotSuivi, EntreeAppel, EntreeTarif, FicheAppel, Filtres, ResumeAppel, SoldeMois,
    TAILLE_MAX, TarifFiche,
};

use super::fichiers::{CSP_PDF, disposition_avec};
use crate::acces::AccesAdmin;
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;

async fn garde_admin(_a: AccesAdmin, req: Request, next: Next) -> Response {
    next.run(req).await
}

pub fn routeur(etat: Etat) -> Router<Etat> {
    Router::new()
        .route("/appels", get(lister).post(creer))
        .route("/appels/{id}", get(fiche).put(modifier))
        .route("/appels/{id}/pdf", get(pdf))
        .route("/appels/{id}/statut", post(statut))
        .route("/appels/{id}/facture", post(facturer))
        .route(
            "/depot",
            post(deposer).layer(DefaultBodyLimit::max(TAILLE_MAX + 1024)),
        )
        .route("/depots", get(depots))
        .route("/tarifs", get(tarifs).post(enregistrer_tarif))
        .route("/tarifs/{id}", delete(supprimer_tarif))
        .route("/solde", get(solde))
        .route_layer(middleware::from_fn_with_state(etat, garde_admin))
}

#[derive(Deserialize)]
pub struct FiltresAppels {
    etat: Option<String>,
    societe_id: Option<i64>,
    mois: Option<String>,
    q: Option<String>,
}

pub async fn lister(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(f): Query<FiltresAppels>,
) -> Resultat<Json<Vec<ResumeAppel>>> {
    let filtres = Filtres {
        etat: f.etat,
        societe_id: f.societe_id,
        mois: f.mois,
        q: f.q,
    };
    Ok(Json(ttm::lister(&etat.pool, &filtres, 1000).await?))
}

pub async fn fiche(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<FicheAppel>> {
    Ok(Json(ttm::fiche(&etat.pool, id).await?))
}

/// Ajout à la main : formulaire (ou appel lu corrigé). Un n° déjà connu est refusé.
pub async fn creer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeAppel>,
) -> Resultat<Json<FicheAppel>> {
    let id = ttm::creer(&etat.pool, a.utilisateur_id, "formulaire", e).await?;
    Ok(Json(ttm::fiche(&etat.pool, id).await?))
}

pub async fn modifier(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeAppel>,
) -> Resultat<Json<FicheAppel>> {
    ttm::modifier(&etat.pool, a.utilisateur_id, id, e).await?;
    Ok(Json(ttm::fiche(&etat.pool, id).await?))
}

/// PDF de l'appel (la copie gardée), affichable dans la page.
pub async fn pdf(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let (octets, nom) = ttm::pdf_de(&etat.pool, &etat.config.fichiers, id).await?;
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

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "EntreeStatutAppelTtm", optional_fields = nullable))]
pub struct EntreeStatut {
    /// `ouvert`, `deja_facture` ou `ecarte`.
    statut: String,
    /// N° de la facture émise hors GMFlow (`deja_facture`), s'il est connu.
    #[serde(default)]
    facture_externe: Option<String>,
}

pub async fn statut(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeStatut>,
) -> Resultat<Json<FicheAppel>> {
    ttm::changer_statut(
        &etat.pool,
        a.utilisateur_id,
        id,
        &e.statut,
        e.facture_externe,
    )
    .await?;
    Ok(Json(ttm::fiche(&etat.pool, id).await?))
}

#[derive(Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "FactureRachatCreee")
)]
pub struct FactureCreee {
    pub facture_id: i64,
    pub appel: FicheAppel,
}

/// Crée le brouillon de la facture de rachat (datée du jour). Les alertes bloquantes le refusent.
pub async fn facturer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<FactureCreee>> {
    let aujourdhui =
        sqlx::query_scalar!(r#"select (now() at time zone 'Europe/Paris')::date as "d!""#)
            .fetch_one(&etat.pool)
            .await
            .map_err(|e| ErreurApi::Interne(e.into()))?;
    let facture_id = ttm::creer_facture(&etat.pool, a.utilisateur_id, id, aujourdhui).await?;
    Ok(Json(FactureCreee {
        facture_id,
        appel: ttm::fiche(&etat.pool, id).await?,
    }))
}

#[derive(Deserialize)]
pub struct NomDepot {
    nom: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "DepotAppelTtmRecu")
)]
pub struct DepotRecu {
    pub document_id: i64,
    /// Ce PDF avait déjà été déposé.
    pub deja: bool,
}

/// Dépose le PDF d'un appel (corps = le fichier ; `?nom=` son nom) : lu comme un mail reçu, il
/// apparaît dans la liste des appels quand la lecture est faite (`/depots` en donne l'avancement).
pub async fn deposer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Query(q): Query<NomDepot>,
    corps: Bytes,
) -> Resultat<Json<DepotRecu>> {
    let Depot { document_id, deja } = ttm::deposer_pdf(
        &etat.pool,
        &etat.config.fichiers,
        a.utilisateur_id,
        q.nom.as_deref().unwrap_or("appel.pdf"),
        corps.to_vec(),
    )
    .await?;
    Ok(Json(DepotRecu { document_id, deja }))
}

#[derive(Deserialize)]
pub struct FiltreDepots {
    societe_id: Option<i64>,
}

pub async fn depots(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(f): Query<FiltreDepots>,
) -> Resultat<Json<Vec<DepotSuivi>>> {
    Ok(Json(
        ttm::depots_recents(&etat.pool, f.societe_id, 40).await?,
    ))
}

pub async fn tarifs(_a: AccesAdmin, State(etat): State<Etat>) -> Resultat<Json<Vec<TarifFiche>>> {
    Ok(Json(ttm::lister_tarifs(&etat.pool).await?))
}

pub async fn enregistrer_tarif(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(t): Json<EntreeTarif>,
) -> Resultat<Json<Vec<TarifFiche>>> {
    ttm::enregistrer_tarif(&etat.pool, a.utilisateur_id, t).await?;
    Ok(Json(ttm::lister_tarifs(&etat.pool).await?))
}

pub async fn supprimer_tarif(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Vec<TarifFiche>>> {
    ttm::supprimer_tarif(&etat.pool, a.utilisateur_id, id).await?;
    Ok(Json(ttm::lister_tarifs(&etat.pool).await?))
}

#[derive(Deserialize)]
pub struct AnneeSolde {
    annee: Option<i32>,
}

pub async fn solde(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(q): Query<AnneeSolde>,
) -> Resultat<Json<Vec<SoldeMois>>> {
    let annee = match q.annee {
        Some(a) => a,
        None => sqlx::query_scalar!(
            r#"select extract(year from now() at time zone 'Europe/Paris')::int as "a!""#
        )
        .fetch_one(&etat.pool)
        .await
        .map_err(|e| ErreurApi::Interne(e.into()))?,
    };
    Ok(Json(ttm::solde(&etat.pool, annee).await?))
}
