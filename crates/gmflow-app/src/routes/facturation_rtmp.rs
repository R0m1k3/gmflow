//! RTMP (`/api/facturation/rtmp/...`) : contrats, CA d'Apiflow, « Préparer le mois ».
//!
//! Monté dans le routeur de `facturation` : la garde `garde_admin` de ce routeur s'applique à
//! toutes ces routes, et chaque gestionnaire prend aussi `AccesAdmin`. Le CA est lu dans Apiflow
//! à la demande de l'administrateur (une requête GET par contrat, sans redirection) ; Apiflow qui
//! ne répond pas laisse la saisie à la main.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use gmflow_core::articles_magasin::Http;
use gmflow_core::facturation::rtmp::{
    self, Calcul, Contrat, Demande, EntreeContrat, Mois, Rappel, SourceCa,
};
use gmflow_core::montant::Decimal;
use gmflow_core::serveur_api;

use crate::acces::AccesAdmin;
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;

pub fn routeur() -> Router<Etat> {
    Router::new()
        .route("/contrats", get(contrats).post(creer_contrat))
        .route("/contrats/{id}", put(modifier_contrat))
        .route("/mois", get(mois))
        .route("/apercu", post(apercu))
        .route("/preparer", post(preparer))
        .route("/rappel", get(rappel))
        .route("/source/{facture_id}", get(source))
}

pub async fn contrats(_a: AccesAdmin, State(etat): State<Etat>) -> Resultat<Json<Vec<Contrat>>> {
    Ok(Json(rtmp::contrats(&etat.pool).await?))
}

pub async fn creer_contrat(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeContrat>,
) -> Resultat<Json<Contrat>> {
    let id = rtmp::creer_contrat(&etat.pool, a.utilisateur_id, e).await?;
    Ok(Json(rtmp::contrat(&etat.pool, id).await?))
}

pub async fn modifier_contrat(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(e): Json<EntreeContrat>,
) -> Resultat<Json<Contrat>> {
    rtmp::modifier_contrat(&etat.pool, a.utilisateur_id, id, e).await?;
    Ok(Json(rtmp::contrat(&etat.pool, id).await?))
}

#[derive(Deserialize)]
pub struct ParMois {
    /// `AAAA-MM` ; défaut : le mois écoulé.
    #[serde(default)]
    mois: Option<String>,
}

async fn mois_demande(etat: &Etat, m: Option<&str>) -> Resultat<time::Date> {
    match m.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => Ok(rtmp::lire_mois(m)?),
        None => Ok(rtmp::mois_ecoule(rtmp::aujourdhui(&etat.pool).await?)),
    }
}

/// L'écran du mois : un contrat actif par ligne, CA proposé par Apiflow, « déjà facturé ».
pub async fn mois(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(q): Query<ParMois>,
) -> Resultat<Json<Mois>> {
    let m = mois_demande(&etat, q.mois.as_deref()).await?;
    let serveur = serveur_api::lire(&etat.pool, &etat.chiffreur)
        .await
        .map_err(ErreurApi::Interne)?;
    let source = serveur.map(|(s, jeton)| Http::new(&s.adresse, jeton));
    Ok(Json(
        rtmp::etat_du_mois(&etat.pool, source.as_ref(), m).await?,
    ))
}

#[derive(Deserialize)]
pub struct EntreeApercu {
    contrat_id: i64,
    ca_ttc: Decimal,
}

/// Calcul d'un contrat sur un CA saisi : le même que celui des brouillons (jamais refait côté page).
pub async fn apercu(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeApercu>,
) -> Resultat<Json<Calcul>> {
    let c = rtmp::contrat(&etat.pool, e.contrat_id).await?;
    Ok(Json(rtmp::calculer(e.ca_ttc, c.taux, c.taux_tva)))
}

#[derive(Deserialize)]
pub struct EntreePreparation {
    mois: String,
    contrats: Vec<Demande>,
}

#[derive(Serialize)]
pub struct Preparation {
    /// Identifiants des brouillons créés, dans l'ordre des contrats.
    factures: Vec<i64>,
}

/// Crée les brouillons du mois (tout ou rien).
pub async fn preparer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreePreparation>,
) -> Resultat<Json<Preparation>> {
    let mois = rtmp::lire_mois(&e.mois)?;
    let aujourdhui = rtmp::aujourdhui(&etat.pool).await?;
    if mois
        >= time::Date::from_calendar_date(aujourdhui.year(), aujourdhui.month(), 1)
            .map_err(|e| ErreurApi::Interne(e.into()))?
    {
        return Err(ErreurApi::Donnees(
            "on ne facture qu'un mois terminé".into(),
        ));
    }
    let factures =
        rtmp::preparer(&etat.pool, a.utilisateur_id, mois, aujourdhui, e.contrats).await?;
    Ok(Json(Preparation { factures }))
}

/// Rappel : le mois écoulé s'il reste un contrat sans facture (corps `null` sinon).
pub async fn rappel(_a: AccesAdmin, State(etat): State<Etat>) -> Resultat<Json<Option<Rappel>>> {
    let aujourdhui = rtmp::aujourdhui(&etat.pool).await?;
    Ok(Json(rtmp::rappel_visible(&etat.pool, aujourdhui).await?))
}

/// D'où vient le CA d'une facture RTMP (`null` pour une autre facture).
pub async fn source(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(facture_id): Path<i64>,
) -> Resultat<Json<Option<SourceCa>>> {
    Ok(Json(rtmp::source_ca(&etat.pool, facture_id).await?))
}
