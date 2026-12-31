//! Export d'un BL ou d'une facture (fournisseur sans BL) vers BO Phénix : état de la recherche des articles au magasin, alertes,
//! et les deux fichiers (matrice d'intégration de la commande, trame des fiches produits).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use gmflow_core::controle_trame::{self, Arithmetique, Ecart, Gravite, ResultatClaude};
use gmflow_core::export_phenix::{self, Alerte, Colonnes, Export, LigneBl};
use gmflow_core::journal;
use gmflow_core::lots::{self, DecisionLot};
use gmflow_core::trame_piece::{self, LotPiece, TrameCommune};
use gmflow_core::{articles_magasin, file, montant, serveur_api};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;

use super::documents::controler_visible;
use super::fichiers::{CSP_TELECHARGEMENT, disposition};
use crate::acces::Acces;
use crate::erreur::{ErreurApi, Refus, Resultat};
use crate::etat::Etat;

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FichierExport {
    pub rangees: usize,
    pub alertes: Vec<Alerte>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EtatExportPhenix {
    /// Serveur du magasin configuré : sans lui, ni lots détaillés ni codes article.
    pub serveur: bool,
    pub en_cours: bool,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub verifie_le: Option<OffsetDateTime>,
    pub erreur: Option<String>,
    /// Les fichiers peuvent être téléchargés (recherche faite sans erreur, ou pas de serveur).
    pub pret: bool,
    pub code_fournisseur: Option<String>,
    /// Colonnes d'identification reprises du BL (réglage de la fiche fournisseur).
    pub colonnes: Colonnes,
    pub lignes: usize,
    /// Lignes retrouvées au magasin (toutes les lignes y sont cherchées).
    pub trouves: usize,
    /// Lots de la trame (pièce, ou BL de la facture) ; ceux qui attendent une décision.
    pub lots: usize,
    pub lots_a_decider: usize,
    /// Aucun gencod ni colisage lu : BL lu avant l'export, à relire.
    pub a_relire: bool,
    /// Facture d'un fournisseur « PDF puis détail Excel » dont l'Excel n'est pas encore arrivé :
    /// lignes lues sur le PDF, mieux vaut attendre le détail pour exporter.
    pub detail_attendu: bool,
    pub matrice: FichierExport,
    pub trame: FichierExport,
    /// Facture à plusieurs BL : la trame est un seul fichier avec les lignes de tous ses BL,
    /// qu'on la télécharge depuis l'un d'eux ou depuis la facture.
    pub trame_commune: Option<TrameCommune>,
    /// BL sans aucun prix et sans facture lue qui lui soit liée : la trame n'aura ni prix ni
    /// quantités en unités avant l'arrivée de la facture (téléchargement avec confirmation).
    pub prix_absents: bool,
    /// La trame peut être téléchargée (tous les BL de la trame commune lus et cherchés, chaque
    /// lot décidé).
    pub trame_prete: bool,
    /// Contrôle de la trame : arithmétique et relecture par Claude.
    pub controle: ControleTrame,
}

/// Contrôle de la trame avant son téléchargement (`gmflow_core::controle_trame`).
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ControleTrame {
    pub arithmetique: Arithmetique,
    pub claude: ControleClaude,
    /// Un écart grave (total, quantité, prix, article manquant) : le téléchargement de la trame
    /// demande une confirmation.
    pub grave: bool,
}

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum EtatControleClaude {
    /// Trame pas prête (lot à décider, recherche au magasin…) ou vide : rien à relire.
    NonApplicable,
    /// Relecture demandée, pas encore commencée.
    EnAttente,
    EnCours,
    Fait,
    /// La relecture n'a pas pu se faire (Claude indisponible…) ; reprise automatique.
    Echec,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ControleClaude {
    pub etat: EtatControleClaude,
    /// La trame a changé depuis la dernière relecture : refaite automatiquement.
    pub a_refaire: bool,
    pub resultat: Option<ResultatClaude>,
    /// Écarts de la relecture (écarts, articles manquants, rangées en trop, total), graves d'abord.
    pub ecarts: Vec<Ecart>,
    pub modele: Option<String>,
    pub cout_usd: Option<f64>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub verifie_le: Option<OffsetDateTime>,
    pub message: Option<String>,
}

struct Donnees {
    numero: Option<String>,
    fournisseur: Option<String>,
    lignes: Vec<LigneBl>,
    colonnes: Colonnes,
    /// Trame telle qu'elle sera téléchargée (celle des BL de la facture, ou de la pièce seule).
    trame: Export,
    /// Lots de la trame.
    lots: Vec<LotPiece>,
    etat: EtatExportPhenix,
    /// Contrôle de la trame par Claude à demander (pièce porteuse, empreinte de la trame).
    controle_a_demander: Option<(i64, String)>,
    /// Pièce qui porte le contrôle, quand la trame est prête à être contrôlée.
    controle_cle: Option<i64>,
}

fn fichier(e: &Export) -> FichierExport {
    FichierExport {
        rangees: e.rangees.len(),
        alertes: e.alertes.clone(),
    }
}

async fn charger(etat: &Etat, acces: &Acces, id: i64) -> Resultat<Donnees> {
    controler_visible(etat, acces, id).await?;
    let p = trame_piece::trame_de_la_piece(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?
        .ok_or_else(|| {
            ErreurApi::Donnees("l'export vers Phénix ne concerne que les BL et les factures".into())
        })?;
    let mut m = export_phenix::matrice(&p.lignes, p.colonnes);
    if p.tronque {
        m.alertes.insert(0, trame_piece::alerte_trop_long(p.piece));
    }
    let mut t = p.trame;
    // La matrice reste celle de la pièce ouverte : son alerte de prix dit que la trame, elle, les prend sur la facture.
    if p.commune.as_ref().is_some_and(|c| c.facture_reunie) {
        for a in &mut m.alertes {
            if a.message == "prix d'achat absent du BL" {
                a.message =
                    "prix d'achat absent du BL (matrice ; la trame le prend sur la facture)".into();
            }
        }
    }
    // BL sans aucun prix, sans facture réunie : un seul message à la place d'une alerte par ligne.
    let prix_absents = p.piece == "BL"
        && p.commune.as_ref().is_none_or(|c| !c.facture_reunie)
        && export_phenix::sans_aucun_prix(&p.lignes);
    if prix_absents {
        let message = "Prix absents du BL : la trame sera complète quand la facture arrivera";
        for e in [&mut m, &mut t] {
            e.alertes
                .retain(|a| a.message != "prix d'achat absent du BL");
            e.alertes.insert(
                0,
                Alerte {
                    rang: None,
                    article: None,
                    message: message.into(),
                },
            );
        }
    }
    let detail_attendu =
        p.piece == "facture" && gmflow_core::detail::detail_attendu(&etat.pool, id).await?;
    if !p.serveur {
        let a = Alerte {
            rang: None,
            article: None,
            message: "serveur du magasin non configuré (Réglages > Serveur du magasin) : tous les articles sont pris pour nouveaux".into(),
        };
        m.alertes.insert(0, a.clone());
        t.alertes.insert(0, a);
    }
    let a_relire = !p.lignes.is_empty()
        && p.lignes
            .iter()
            .all(|l| l.gencod.is_none() && l.pcb.is_none() && l.colis.is_none());
    let applicable = p.trame_prete && !t.rangees.is_empty();
    let (controle, a_demander) =
        controle(etat, &t, &p.lignes, &p.totaux, p.controle_id, applicable).await?;
    let etat_export = EtatExportPhenix {
        serveur: p.serveur,
        en_cours: p.en_cours,
        verifie_le: p.verifie_le,
        erreur: p.erreur,
        pret: p.pret,
        code_fournisseur: p.code.clone(),
        colonnes: p.colonnes,
        lignes: p.lignes.len(),
        trouves: p.lignes.iter().filter(|l| l.magasin.is_some()).count(),
        lots: p.lots.len(),
        lots_a_decider: p.lots_a_decider,
        a_relire,
        detail_attendu,
        matrice: fichier(&m),
        trame: fichier(&t),
        trame_commune: p.commune,
        prix_absents,
        trame_prete: p.trame_prete,
        controle,
    };
    Ok(Donnees {
        numero: p.numero,
        fournisseur: p.fournisseur,
        lignes: p.lignes,
        colonnes: p.colonnes,
        trame: t,
        lots: p.lots,
        etat: etat_export,
        controle_a_demander: a_demander,
        controle_cle: applicable.then_some(p.controle_id),
    })
}

/// État du contrôle de la trame : arithmétique (toujours), relecture par Claude (celle gardée si
/// la trame n'a pas changé depuis). Rend aussi la demande à pousser quand aucun contrôle de
/// cette trame n'a été demandé (voir [`etat`]).
async fn controle(
    etat: &Etat,
    t: &Export,
    lignes: &[LigneBl],
    totaux: &controle_trame::Totaux,
    controle_id: i64,
    prete: bool,
) -> Resultat<(ControleTrame, Option<(i64, String)>)> {
    let arithmetique = controle_trame::arithmetique(t, lignes, totaux);
    let applicable = prete && !t.rangees.is_empty();
    let empreinte = controle_trame::empreinte(t);
    let ligne = controle_trame::lire(&etat.pool, controle_id).await?;
    let mut claude = ControleClaude {
        etat: EtatControleClaude::NonApplicable,
        a_refaire: false,
        resultat: None,
        ecarts: Vec::new(),
        modele: None,
        cout_usd: None,
        verifie_le: None,
        message: None,
    };
    let mut a_demander = None;
    if applicable {
        match &ligne {
            Some(l) if l.empreinte.as_deref() == Some(empreinte.as_str()) => {
                let r = l
                    .resultat
                    .as_ref()
                    .and_then(|v| ResultatClaude::depuis_reponse(v).ok());
                claude.etat = EtatControleClaude::Fait;
                claude.ecarts = r.as_ref().map(ResultatClaude::ecarts).unwrap_or_default();
                claude.resultat = r;
                claude.modele = l.modele.clone();
                claude.cout_usd = l.cout_usd;
                claude.verifie_le = l.verifie_le;
            }
            l => {
                claude.a_refaire = l.as_ref().is_some_and(|l| l.empreinte.is_some());
                let demandee = l
                    .as_ref()
                    .is_some_and(|l| l.demande_empreinte.as_deref() == Some(empreinte.as_str()));
                match l {
                    Some(l) if demandee && l.erreur.is_some() => {
                        claude.etat = EtatControleClaude::Echec;
                        claude.message = l.erreur.clone();
                    }
                    Some(l) if demandee && l.en_cours => {
                        claude.etat = EtatControleClaude::EnCours;
                    }
                    _ => {
                        claude.etat = EtatControleClaude::EnAttente;
                        if !demandee {
                            a_demander = Some((controle_id, empreinte.clone()));
                        }
                    }
                }
            }
        }
    }
    let grave = arithmetique.grave() || claude.ecarts.iter().any(|e| e.gravite == Gravite::Grave);
    Ok((
        ControleTrame {
            arithmetique,
            claude,
            grave,
        },
        a_demander,
    ))
}

pub async fn etat(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<EtatExportPhenix>> {
    let d = charger(&etat, &acces, id).await?;
    // Trame prête et pas encore contrôlée (lot décidé, relecture, détail Excel…) : le contrôle
    // par Claude est demandé, une seule fois par trame.
    if let Some((cle, empreinte)) = &d.controle_a_demander
        && controle_trame::demander(&etat.pool, *cle, empreinte, false).await?
    {
        file::pousser_controle_trame(&etat.pool, *cle, false)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    Ok(Json(d.etat))
}

/// « Vérifier de nouveau » : la trame est relue par Claude même si elle l'a déjà été.
pub async fn reverifier_trame(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<StatusCode> {
    let d = charger(&etat, &acces, id).await?;
    let Some(cle) = d.controle_cle else {
        return Err(ErreurApi::Conflit(
            "la trame n'est pas prête : rien à vérifier".into(),
        ));
    };
    controle_trame::demander(&etat.pool, cle, &controle_trame::empreinte(&d.trame), true).await?;
    file::pousser_controle_trame(&etat.pool, cle, true)
        .await
        .map_err(ErreurApi::Interne)?;
    Ok(StatusCode::ACCEPTED)
}

/// Relance la recherche des articles au magasin.
pub async fn verifier(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<StatusCode> {
    charger(&etat, &acces, id).await?;
    if gmflow_core::parametre::lire(&etat.pool, serveur_api::CLE)
        .await?
        .is_none()
    {
        return Err(ErreurApi::ConflitCode {
            code: Refus::ServeurMagasinAbsent,
            message: "serveur du magasin non configuré".into(),
        });
    }
    articles_magasin::demander(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    Ok(StatusCode::ACCEPTED)
}

/// Nom de fichier : modèle, fournisseur et n° de la pièce (ou des BL), sans caractère gênant.
fn nom(modele: &str, fournisseur: Option<&str>, numero: Option<&str>) -> String {
    let mut n = modele.to_string();
    for p in [fournisseur, numero.map(|x| x.trim())]
        .into_iter()
        .flatten()
    {
        n.push_str(" - ");
        n.push_str(p);
    }
    let n: String = n
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("{}.xlsx", n.trim())
}

pub(crate) fn telecharger(nom: String, octets: Vec<u8>) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
            ),
            (header::CONTENT_DISPOSITION, disposition(&nom)),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (
                header::CONTENT_SECURITY_POLICY,
                CSP_TELECHARGEMENT.to_string(),
            ),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        octets,
    )
        .into_response()
}

async fn pret(etat: &Etat, acces: &Acces, id: i64, trame: bool) -> Resultat<Donnees> {
    let d = charger(etat, acces, id).await?;
    if trame && d.etat.lots_a_decider > 0 {
        return Err(ErreurApi::Conflit(format!(
            "{} lot(s) à décider dans le bloc Lots avant de télécharger la trame",
            d.etat.lots_a_decider
        )));
    }
    let rien_a_creer = || {
        ErreurApi::Conflit(
            "tous les articles existent déjà au magasin : la trame n'a rien à créer".into(),
        )
    };
    if trame && d.etat.trame_commune.is_some() {
        if !d.etat.trame_prete {
            return Err(ErreurApi::Conflit(
                "un BL de la facture n'est pas encore lu ou cherché au magasin, réessayer dans un instant"
                    .into(),
            ));
        }
        if d.trame.rangees.is_empty() {
            return Err(rien_a_creer());
        }
        return Ok(d);
    }
    if !d.etat.pret {
        return Err(ErreurApi::Conflit(
            if d.etat.en_cours {
                "recherche des articles au magasin en cours, réessayer dans un instant"
            } else {
                "les articles n'ont pas encore été cherchés au magasin"
            }
            .into(),
        ));
    }
    if d.lignes.is_empty() {
        return Err(ErreurApi::Conflit(
            "aucune ligne article lue sur cette pièce".into(),
        ));
    }
    if trame && d.trame.rangees.is_empty() {
        return Err(rien_a_creer());
    }
    Ok(d)
}

pub async fn matrice(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let d = pret(&etat, &acces, id, false).await?;
    let e = export_phenix::matrice(&d.lignes, d.colonnes);
    let octets = export_phenix::xlsx_matrice(&e).map_err(|e| ErreurApi::Interne(e.into()))?;
    Ok(telecharger(
        nom(
            "MATRICE INTEGRATION BACKOFFICE",
            d.fournisseur.as_deref(),
            d.numero.as_deref(),
        ),
        octets,
    ))
}

/// `?confirme=true` : l'utilisateur a lu l'écart grave de la trame et la télécharge quand même.
#[derive(Deserialize)]
pub struct ConfirmeTrame {
    #[serde(default)]
    pub confirme: bool,
}

pub async fn trame(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Query(c): Query<ConfirmeTrame>,
) -> Resultat<Response> {
    let d = pret(&etat, &acces, id, true).await?;
    if d.etat.controle.grave && !c.confirme {
        return Err(ErreurApi::Conflit(
            "la trame a un écart grave avec la pièce (voir le contrôle de la trame) : \
             à confirmer pour la télécharger quand même"
                .into(),
        ));
    }
    let octets = export_phenix::xlsx_trame(&d.trame).map_err(|e| ErreurApi::Interne(e.into()))?;
    // Nom du fichier : fournisseur puis n° de BL (demande de Michael du 31 décembre 2026). Les BL
    // liés, sinon ceux que la facture cite, sinon le n° de la pièce, sinon sa date.
    let (type_piece, cites, date) =
        sqlx::query_as::<_, (Option<String>, Vec<String>, Option<time::Date>)>(
            "select type, numeros_bl, date_document from document where id = $1",
        )
        .bind(id)
        .fetch_one(&etat.pool)
        .await
        .map_err(|e| ErreurApi::Interne(e.into()))?;
    let lies = d.etat.trame_commune.iter().flat_map(|c| &c.bl);
    let numero = numeros(lies.filter_map(|b| b.numero.as_deref()))
        .or_else(|| {
            (type_piece.as_deref() == Some("facture"))
                .then(|| numeros(cites.iter().map(String::as_str)))
                .flatten()
        })
        .or_else(|| numeros(d.numero.as_deref()))
        .unwrap_or_else(|| {
            let j = date.unwrap_or_else(|| OffsetDateTime::now_utc().date());
            format!("{:02}-{:02}-{}", j.day(), u8::from(j.month()), j.year())
        });
    Ok(telecharger(
        nom_trame(d.fournisseur.as_deref(), &numero),
        octets,
    ))
}

/// « BL1 + BL2 » ; au-delà de 4, les 3 premiers et le nombre des autres (nom de fichier trop
/// long refusé par Windows). `None` si aucun n° lu.
fn numeros<'a>(liste: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut n: Vec<&str> = Vec::new();
    for x in liste.into_iter().map(str::trim) {
        if !x.is_empty() && !n.contains(&x) {
            n.push(x);
        }
    }
    match n.len() {
        0 => None,
        1..=4 => Some(n.join(" + ")),
        t => Some(format!("{} + {} autres", n[..3].join(" + "), t - 3)),
    }
}

/// « LIDIS - 0034857.xlsx » : fournisseur puis n° de BL.
fn nom_trame(fournisseur: Option<&str>, numero: &str) -> String {
    match fournisseur.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => nom(f, None, Some(numero)),
        None => nom(numero, None, None),
    }
}

/// Lots de la trame (pièce seule, ou BL de la facture) : état, composants proposés, décision.
pub async fn lots(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<Vec<LotPiece>>> {
    Ok(Json(charger(&etat, &acces, id).await?.lots))
}

/// Décision sur un lot : le créer (avec ses composants, proposés ou corrigés) ou non.
#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DemandeDecisionLot {
    pub creer: bool,
    /// Composants corrigés ou saisis ; absents : ceux proposés.
    #[serde(default)]
    pub enfants: Option<Vec<lots::EnfantLot>>,
}

/// Lot de la trame de la pièce, sinon refus.
async fn lot_de_la_trame(etat: &Etat, acces: &Acces, id: i64, ligne_id: i64) -> Resultat<LotPiece> {
    charger(etat, acces, id)
        .await?
        .lots
        .into_iter()
        .find(|l| l.lot.ligne_id == ligne_id)
        .ok_or(ErreurApi::Absent)
}

pub async fn decider_lot(
    acces: Acces,
    State(etat): State<Etat>,
    Path((id, ligne_id)): Path<(i64, i64)>,
    Json(d): Json<DemandeDecisionLot>,
) -> Resultat<Json<Vec<LotPiece>>> {
    let lot = lot_de_la_trame(&etat, &acces, id, ligne_id).await?;
    if !matches!(
        lot.lot.etat,
        lots::EtatLot::Nouveau | lots::EtatLot::SansComposants
    ) {
        return Err(ErreurApi::Conflit(
            "ce lot existe déjà au magasin ou ne se délote pas".into(),
        ));
    }
    let enfants = d.enfants.filter(|e| !e.is_empty());
    if let Some(e) = &enfants {
        if e.len() < 2 {
            return Err(ErreurApi::Donnees(
                "un lot a au moins deux composants".into(),
            ));
        }
        if e.iter()
            .any(|c| c.prix_achat_ht.is_some_and(|p| p < montant::Decimal::ZERO))
        {
            return Err(ErreurApi::Donnees("prix d'achat négatif".into()));
        }
    }
    let decision = DecisionLot {
        creer: d.creer,
        enfants,
    };
    let enfants_json = decision
        .enfants
        .as_ref()
        .map(|e| serde_json::to_value(e).unwrap_or_default());
    let mut tx = etat.pool.begin().await?;
    sqlx::query!(
        "insert into lot_decision (ligne_id, creer, enfants, decide_par)
         values ($1, $2, $3, $4)
         on conflict (ligne_id) do update
         set creer = excluded.creer, enfants = excluded.enfants,
             decide_par = excluded.decide_par, decide_le = now()",
        ligne_id,
        decision.creer,
        enfants_json,
        acces.utilisateur_id
    )
    .execute(&mut *tx)
    .await?;
    // Retenue pour l'article chez ce fournisseur : pièces suivantes et relectures.
    let cles = lots::cles(lot.lot.gencod.as_deref(), lot.lot.reference.as_deref());
    sqlx::query!(
        "insert into article_memoire (fournisseur_id, cle, lot_creer, lot_enfants, decide_par)
         select d.fournisseur_id, k, $3, $4, $5
         from document d cross join unnest($2::text[]) k
         where d.id = $1 and d.fournisseur_id is not null
         on conflict (fournisseur_id, cle) do update
         set lot_creer = excluded.lot_creer, lot_enfants = excluded.lot_enfants,
             decide_par = excluded.decide_par, decide_le = now()",
        lot.document_id,
        &cles,
        decision.creer,
        enfants_json,
        acces.utilisateur_id
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "lot_decide",
        "document",
        Some(lot.document_id.to_string()),
        json!({ "ligne": ligne_id, "creer": decision.creer, "enfants": decision.enfants }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(charger(&etat, &acces, id).await?.lots))
}

/// Revient sur une décision : le lot attend de nouveau une décision, composants proposés.
pub async fn annuler_decision_lot(
    acces: Acces,
    State(etat): State<Etat>,
    Path((id, ligne_id)): Path<(i64, i64)>,
) -> Resultat<Json<Vec<LotPiece>>> {
    let lot = lot_de_la_trame(&etat, &acces, id, ligne_id).await?;
    let mut tx = etat.pool.begin().await?;
    sqlx::query!("delete from lot_decision where ligne_id = $1", ligne_id)
        .execute(&mut *tx)
        .await?;
    let cles = lots::cles(lot.lot.gencod.as_deref(), lot.lot.reference.as_deref());
    // Toutes les clés de l'article : celles de cette ligne, et celles des lignes du fournisseur
    // qui partagent l'une d'elles (la facture n'a que la référence, le BL aussi le gencod).
    sqlx::query!(
        r#"delete from article_memoire m using document d
           where d.id = $1 and m.fournisseur_id = d.fournisseur_id
             and (m.cle = any($2) or m.cle in (
                 select v.k from ligne_document l
                 join document dl on dl.id = l.document_id
                 cross join lateral (values
                     ('g:' || regexp_replace(coalesce(l.gencod, ''), '\s', '', 'g')),
                     ('r:' || upper(btrim(coalesce(l.reference, ''))))) v(k)
                 where dl.fournisseur_id = d.fournisseur_id
                   and ('g:' || regexp_replace(coalesce(l.gencod, ''), '\s', '', 'g') = any($2)
                        or 'r:' || upper(btrim(coalesce(l.reference, ''))) = any($2))))"#,
        lot.document_id,
        &cles
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "lot_decision_annulee",
        "document",
        Some(lot.document_id.to_string()),
        json!({ "ligne": ligne_id }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(charger(&etat, &acces, id).await?.lots))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nom_de_la_trame() {
        assert_eq!(
            nom_trame(Some(" Revimport "), "BL/7"),
            "Revimport - BL-7.xlsx"
        );
        assert_eq!(nom_trame(None, "BL/7"), "BL-7.xlsx");
        assert_eq!(numeros([" 1 ", "", "2", "1"]).as_deref(), Some("1 + 2"));
        assert_eq!(
            numeros(["1", "2", "3", "4"]).as_deref(),
            Some("1 + 2 + 3 + 4")
        );
        assert_eq!(
            numeros(["1", "2", "3", "4", "5"]).as_deref(),
            Some("1 + 2 + 3 + 2 autres")
        );
        assert_eq!(numeros([""]), None);
    }
}
