//! Palettes BMB (`/api/facturation/palettes/...`) : écran, brouillon d'un enlèvement, prix.
//!
//! Monté dans le routeur de `facturation` : sa garde `garde_admin` s'applique à toutes ces routes,
//! et chaque gestionnaire prend aussi `AccesAdmin`.

use axum::extract::{Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use gmflow_core::facturation::palettes::{
    self, EcranPalettes, EntreeEnlevement, EntreeTarifsPalettes, TarifsPalettes,
};

use crate::acces::AccesAdmin;
use crate::erreur::Resultat;
use crate::etat::Etat;

pub fn routeur() -> Router<Etat> {
    Router::new()
        .route("/", get(ecran))
        .route("/facture", post(facturer))
        .route("/tarifs", put(enregistrer_tarifs))
}

#[derive(Deserialize)]
pub struct ParSociete {
    societe_id: Option<i64>,
}

pub async fn ecran(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(q): Query<ParSociete>,
) -> Resultat<Json<EcranPalettes>> {
    Ok(Json(palettes::ecran(&etat.pool, q.societe_id).await?))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FacturePalettesCreee {
    pub facture_id: i64,
}

/// Crée le brouillon ; l'émission et l'envoi suivent les routes communes, après confirmation.
pub async fn facturer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeEnlevement>,
) -> Resultat<Json<FacturePalettesCreee>> {
    let facture_id = palettes::creer_facture(&etat.pool, a.utilisateur_id, e).await?;
    Ok(Json(FacturePalettesCreee { facture_id }))
}

pub async fn enregistrer_tarifs(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(e): Json<EntreeTarifsPalettes>,
) -> Resultat<Json<TarifsPalettes>> {
    Ok(Json(
        palettes::enregistrer_tarifs(&etat.pool, a.utilisateur_id, e).await?,
    ))
}
