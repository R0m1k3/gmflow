//! Envoi des factures émises (`/api/facturation/...`) : mail au client depuis la boîte de la
//! société émettrice, dépôt Dext/Yooz, essai, envoi groupé, relance, paiement. Ces routes sont
//! montées dans le routeur de `facturation` : elles passent par sa garde administrateur.
//!
//! Rien ne part sans `confirme: true` dans le corps (la confirmation de l'interface), jamais
//! automatiquement. La demande est écrite en base (`envoi_facture`), puis la tâche est poussée
//! dans la file `envoi` ; le worker envoie et note le résultat.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use time::Date;

use gmflow_core::expedition;
use gmflow_core::facturation::base::ErreurFacturation;
use gmflow_core::facturation::envoi::{
    self, Apercu, Canaux, EnvoiCree, EnvoiLigne, ErreurEnvoi, GROUPE_MAX, Surcharge,
};
use gmflow_core::file::{self, TacheEnvoi};
use gmflow_core::montant::Decimal;

use crate::acces::AccesAdmin;
use crate::erreur::{ErreurApi, Refus, Resultat};
use crate::etat::Etat;

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

impl From<ErreurEnvoi> for ErreurApi {
    fn from(e: ErreurEnvoi) -> Self {
        let code = |code: Refus, e: ErreurEnvoi| ErreurApi::ConflitCode {
            code,
            message: e.to_string(),
        };
        match e {
            ErreurEnvoi::Facturation(f) => f.into(),
            ErreurEnvoi::DejaEnvoye(_) => code(Refus::DejaEnvoye, e),
            ErreurEnvoi::SansAdresse(_) => code(Refus::SansAdresse, e),
            ErreurEnvoi::SmtpAbsent(_) => code(Refus::SmtpAbsent, e),
        }
    }
}

pub fn routes() -> Router<Etat> {
    Router::new()
        .route("/boites", get(boites))
        .route("/envois", get(liste_envois).post(envoi_groupe))
        .route("/envois/{id}/relancer", post(relancer))
        .route("/clients/{id}/essai", post(essai_client))
        .route("/factures/{id}/envoi", get(apercu).post(envoyer))
        .route("/factures/{id}/envoi/essai", post(essai_facture))
        .route(
            "/factures/{id}/paiement",
            post(payer).merge(delete(annuler_paiement)),
        )
}

fn champ(champ: &'static str, message: &str) -> ErreurApi {
    ErreurApi::Champ {
        champ,
        message: message.into(),
    }
}

fn exiger_confirmation(confirme: bool) -> Resultat<()> {
    if confirme {
        Ok(())
    } else {
        Err(champ("confirme", "confirmation de l'envoi obligatoire"))
    }
}

/// Pousse les tâches d'envoi demandées ; une tâche qui n'entre pas dans la file met sa ligne en
/// erreur (relançable) au lieu de la laisser attendre.
async fn pousser(etat: &Etat, par: i64, envois: &[EnvoiCree]) {
    for e in envois {
        let r = file::pousser_envoi(
            &etat.pool,
            TacheEnvoi::EnvoyerFacture {
                envoi_id: e.id,
                auteur_id: Some(par),
            },
        )
        .await;
        if let Err(err) = r {
            tracing::error!(envoi = e.id, erreur = ?err, "envoi de facture non poussé dans la file");
            let _ = envoi::noter_file_indisponible(&etat.pool, e.id, &err.to_string()).await;
        }
    }
}

/// Les dépôts passent par l'adresse d'expédition : elle doit exister avant la demande.
async fn exiger_expedition(etat: &Etat, c: &Canaux) -> Resultat<()> {
    if (c.depot_vente || c.depot_achat)
        && expedition::lire(&etat.pool, &etat.chiffreur)
            .await?
            .is_none()
    {
        return Err(ErreurApi::ConflitCode {
            code: Refus::Expedition,
            message: "adresse d'expédition non configurée (Administration > Expédition)".into(),
        });
    }
    Ok(())
}

// --- Boîtes d'envoi -----------------------------------------------------------------------------

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BoiteDEnvoiFacture {
    id: i64,
    societe_id: i64,
    societe: String,
    libelle: String,
    adresse: String,
    active: bool,
    smtp_ok: bool,
    dossier_envoyes: Option<String>,
}

/// Les boîtes qui peuvent envoyer des factures (réglage « boîte d'envoi » d'une société).
pub async fn boites(
    _a: AccesAdmin,
    State(etat): State<Etat>,
) -> Resultat<Json<Vec<BoiteDEnvoiFacture>>> {
    let v = sqlx::query!(
        r#"select b.id, b.societe_id, s.raison_sociale as societe, b.libelle, b.identifiant,
                  b.active, b.dossier_envoyes,
                  (coalesce(b.smtp_serveur, '') <> '' and b.smtp_port is not null
                   and b.smtp_securite is not null) as "smtp_ok!"
           from boite_mail b join societe s on s.id = b.societe_id
           order by s.raison_sociale, b.id"#
    )
    .fetch_all(&etat.pool)
    .await?
    .into_iter()
    .map(|r| BoiteDEnvoiFacture {
        id: r.id,
        societe_id: r.societe_id,
        societe: r.societe,
        libelle: r.libelle,
        adresse: r.identifiant,
        active: r.active,
        smtp_ok: r.smtp_ok,
        dossier_envoyes: r.dossier_envoyes,
    })
    .collect();
    Ok(Json(v))
}

// --- Une facture --------------------------------------------------------------------------------

pub async fn apercu(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Apercu>> {
    Ok(Json(envoi::apercu(&etat.pool, id).await?))
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct DemandeEnvoiFacture {
    /// La confirmation de l'interface : sans elle, rien ne part.
    #[serde(default)]
    confirme: bool,
    #[serde(default)]
    client: bool,
    #[serde(default)]
    depot_vente: bool,
    #[serde(default)]
    depot_achat: bool,
    /// Renvoyer par un canal déjà utilisé.
    #[serde(default)]
    renvoyer: bool,
    /// Message modifié dans la confirmation (sinon : modèle du client).
    #[serde(default)]
    destinataires: Option<Vec<String>>,
    #[serde(default)]
    copie: Option<Vec<String>>,
    #[serde(default)]
    objet: Option<String>,
    #[serde(default)]
    corps: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReponseEnvoiFacture {
    envois: Vec<EnvoiCree>,
}

pub async fn envoyer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(d): Json<DemandeEnvoiFacture>,
) -> Resultat<(StatusCode, Json<ReponseEnvoiFacture>)> {
    exiger_confirmation(d.confirme)?;
    let canaux = Canaux {
        client: d.client,
        depot_vente: d.depot_vente,
        depot_achat: d.depot_achat,
    };
    exiger_expedition(&etat, &canaux).await?;
    let surcharge = Surcharge {
        destinataires: d.destinataires,
        copie: d.copie,
        objet: d.objet,
        corps: d.corps,
    };
    let envois = envoi::demander(
        &etat.pool,
        a.utilisateur_id,
        id,
        canaux,
        d.renvoyer,
        Some(surcharge),
    )
    .await?;
    pousser(&etat, a.utilisateur_id, &envois).await;
    Ok((StatusCode::ACCEPTED, Json(ReponseEnvoiFacture { envois })))
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DemandeEssaiFacture {
    /// Adresse qui reçoit l'essai (un administrateur).
    a: String,
    /// Essai d'un client : société dont la boîte envoie.
    #[serde(default)]
    societe_id: Option<i64>,
}

/// Message d'essai de cette facture (son message et son PDF) vers l'adresse de l'administrateur.
pub async fn essai_facture(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(d): Json<DemandeEssaiFacture>,
) -> Resultat<(StatusCode, Json<ReponseEnvoiFacture>)> {
    let f = sqlx::query!(
        "select client_id, societe_id from facture_emise where id = $1",
        id
    )
    .fetch_optional(&etat.pool)
    .await?
    .ok_or(ErreurApi::Absent)?;
    let envoi_id = envoi::demander_essai(
        &etat.pool,
        a.utilisateur_id,
        f.client_id,
        f.societe_id,
        Some(id),
        &d.a,
    )
    .await?;
    let envois = vec![EnvoiCree {
        id: envoi_id,
        canal: "essai".into(),
    }];
    pousser(&etat, a.utilisateur_id, &envois).await;
    Ok((StatusCode::ACCEPTED, Json(ReponseEnvoiFacture { envois })))
}

/// Essai d'un client (section Envoi de sa fiche) : son modèle avec sa dernière facture émise par
/// cette société (et son PDF), ou des valeurs d'exemple s'il n'en a pas encore.
pub async fn essai_client(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(d): Json<DemandeEssaiFacture>,
) -> Resultat<(StatusCode, Json<ReponseEnvoiFacture>)> {
    let societe_id = d
        .societe_id
        .ok_or_else(|| champ("societe_id", "société émettrice obligatoire"))?;
    let facture = sqlx::query_scalar!(
        "select id from facture_emise
         where client_id = $1 and societe_id = $2 and statut in ('emise', 'envoyee', 'payee')
         order by id desc limit 1",
        id,
        societe_id
    )
    .fetch_optional(&etat.pool)
    .await?;
    let envoi_id =
        envoi::demander_essai(&etat.pool, a.utilisateur_id, id, societe_id, facture, &d.a).await?;
    let envois = vec![EnvoiCree {
        id: envoi_id,
        canal: "essai".into(),
    }];
    pousser(&etat, a.utilisateur_id, &envois).await;
    Ok((StatusCode::ACCEPTED, Json(ReponseEnvoiFacture { envois })))
}

// --- Envoi groupé, journal, relance ---------------------------------------------------------------

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DemandeGroupeFacture {
    #[serde(default)]
    confirme: bool,
    facture_ids: Vec<i64>,
    #[serde(default)]
    client: bool,
    #[serde(default)]
    depot_vente: bool,
    #[serde(default)]
    depot_achat: bool,
    #[serde(default)]
    renvoyer: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ResultatGroupeFacture {
    facture_id: i64,
    envois: Vec<EnvoiCree>,
    /// Pourquoi cette facture n'est pas partie (les autres partent quand même).
    erreur: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReponseGroupeFacture {
    resultats: Vec<ResultatGroupeFacture>,
}

/// Envoi de plusieurs factures par les mêmes canaux, avec le modèle de chacun de leurs clients.
/// Une facture refusée (déjà envoyée, client sans destinataire...) n'arrête pas les autres.
pub async fn envoi_groupe(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Json(d): Json<DemandeGroupeFacture>,
) -> Resultat<(StatusCode, Json<ReponseGroupeFacture>)> {
    exiger_confirmation(d.confirme)?;
    if d.facture_ids.is_empty() {
        return Err(champ("facture_ids", "aucune facture choisie"));
    }
    if d.facture_ids.len() > GROUPE_MAX {
        return Err(champ(
            "facture_ids",
            "trop de factures d'un coup (100 au plus)",
        ));
    }
    let canaux = Canaux {
        client: d.client,
        depot_vente: d.depot_vente,
        depot_achat: d.depot_achat,
    };
    exiger_expedition(&etat, &canaux).await?;
    let mut ids = d.facture_ids;
    ids.sort_unstable();
    ids.dedup();
    let mut resultats = Vec::new();
    for id in ids {
        match envoi::demander(&etat.pool, a.utilisateur_id, id, canaux, d.renvoyer, None).await {
            Ok(envois) => {
                pousser(&etat, a.utilisateur_id, &envois).await;
                resultats.push(ResultatGroupeFacture {
                    facture_id: id,
                    envois,
                    erreur: None,
                });
            }
            Err(ErreurEnvoi::Facturation(ErreurFacturation::Interne(e))) => {
                return Err(ErreurApi::Interne(e));
            }
            Err(e) => resultats.push(ResultatGroupeFacture {
                facture_id: id,
                envois: Vec::new(),
                erreur: Some(e.to_string()),
            }),
        }
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(ReponseGroupeFacture { resultats }),
    ))
}

#[derive(Deserialize)]
pub struct FiltreEnvois {
    facture_id: Option<i64>,
    etat: Option<String>,
    /// Société émettrice (choix du haut de l'écran) ; absent = toutes.
    societe_id: Option<i64>,
    limite: Option<i64>,
}

/// Journal d'envoi : les derniers envois, ou ceux d'une facture, ou ceux en échec (`etat=erreur`).
pub async fn liste_envois(
    _a: AccesAdmin,
    State(etat): State<Etat>,
    Query(f): Query<FiltreEnvois>,
) -> Resultat<Json<Vec<EnvoiLigne>>> {
    if let Some(e) = &f.etat
        && !["attente", "en_cours", "envoye", "erreur"].contains(&e.as_str())
    {
        return Err(champ("etat", "attente, en_cours, envoye ou erreur"));
    }
    Ok(Json(
        envoi::envois(
            &etat.pool,
            f.facture_id,
            f.etat.as_deref(),
            f.societe_id,
            f.limite.unwrap_or(200).clamp(1, 500),
        )
        .await?,
    ))
}

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DemandeRelanceFacture {
    #[serde(default)]
    confirme: bool,
}

/// Relance un envoi en échec (même message, mêmes destinataires), après confirmation.
pub async fn relancer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(d): Json<DemandeRelanceFacture>,
) -> Resultat<(StatusCode, Json<ReponseEnvoiFacture>)> {
    exiger_confirmation(d.confirme)?;
    let canal = sqlx::query_scalar!("select canal from envoi_facture where id = $1", id)
        .fetch_optional(&etat.pool)
        .await?
        .ok_or(ErreurApi::Absent)?;
    exiger_expedition(
        &etat,
        &Canaux {
            client: false,
            depot_vente: canal == "depot_vente",
            depot_achat: canal == "depot_achat",
        },
    )
    .await?;
    envoi::relancer(&etat.pool, a.utilisateur_id, id).await?;
    let envois = vec![EnvoiCree { id, canal }];
    pousser(&etat, a.utilisateur_id, &envois).await;
    Ok((StatusCode::ACCEPTED, Json(ReponseEnvoiFacture { envois })))
}

// --- Paiement -----------------------------------------------------------------------------------

#[derive(Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct DemandePaiementFacture {
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    date: Date,
    /// Montant reçu ; le TTC de la facture par défaut.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant: Option<Decimal>,
}

pub async fn payer(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(d): Json<DemandePaiementFacture>,
) -> Resultat<Json<serde_json::Value>> {
    envoi::marquer_payee(&etat.pool, a.utilisateur_id, id, d.date, d.montant).await?;
    Ok(Json(serde_json::json!({"ok": true})))
}

pub async fn annuler_paiement(
    AccesAdmin(a): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<serde_json::Value>> {
    envoi::annuler_paiement(&etat.pool, a.utilisateur_id, id).await?;
    Ok(Json(serde_json::json!({"ok": true})))
}
