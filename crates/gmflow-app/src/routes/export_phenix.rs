//! Export d'un BL ou d'une facture (fournisseur sans BL) vers BO Phénix : état de la recherche des articles au magasin, alertes,
//! et les deux fichiers (matrice d'intégration de la commande, trame des fiches produits).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use gmflow_core::export_phenix::{self, Alerte, Colonnes, Export, LigneBl, PieceTrame};
use gmflow_core::{articles_magasin, serveur_api};
use serde::Serialize;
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
    /// Lignes cherchées au magasin : celles qui ressemblent à un lot.
    pub cherchees: usize,
    pub trouves: usize,
    pub lots: usize,
    pub composants: usize,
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
    /// La trame peut être téléchargée (tous les BL de la trame commune lus et cherchés).
    pub trame_prete: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TrameCommune {
    pub facture_id: i64,
    pub facture_numero: Option<String>,
    pub bl: Vec<BlTrame>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BlTrame {
    pub id: i64,
    pub numero: Option<String>,
    /// Lu, et recherche au magasin faite sans erreur (ou pas de serveur).
    pub pret: bool,
}

struct Donnees {
    numero: Option<String>,
    fournisseur: Option<String>,
    lignes: Vec<LigneBl>,
    colonnes: Colonnes,
    /// Trame telle qu'elle sera téléchargée (celle des BL de la facture, ou de la pièce seule).
    trame: Export,
    /// N° repris dans le nom du fichier de la trame : ceux des BL pour une trame commune.
    numero_trame: Option<String>,
    etat: EtatExportPhenix,
}

/// Recherche au magasin faite sans erreur (ou pas de serveur du magasin).
fn recherche_faite(
    serveur: bool,
    demande: Option<OffsetDateTime>,
    verifie: Option<OffsetDateTime>,
    erreur: Option<&str>,
) -> bool {
    let en_cours = demande.is_some_and(|dem| verifie.is_none_or(|v| v < dem));
    !serveur || (!en_cours && verifie.is_some() && erreur.is_none())
}

/// BL de la trame commune : ceux de la facture (la pièce elle-même, ou celle du BL), s'il y en a
/// au moins deux. Un BL lié à plusieurs factures suit celle qui a le plus de BL.
async fn trame_commune(
    etat: &Etat,
    id: i64,
    facture: bool,
    serveur: bool,
) -> Resultat<Option<(TrameCommune, Vec<PieceTrame>, Vec<bool>)>> {
    let bl = sqlx::query!(
        r#"with f as (
               select $1::bigint as id where $2
               union all
               (select r.facture_id from rapprochement r
                join document fd on fd.id = r.facture_id
                where not $2 and r.bl_id = $1 and not r.rejete and fd.etat <> 'ignore'
                order by (select count(*) from rapprochement x
                          where x.facture_id = r.facture_id and not x.rejete) desc,
                         r.facture_id
                limit 1)
           )
           select f.id as "facture_id!", fd.numero as facture_numero, b.id, b.numero, b.etat,
                  b.magasin_demande_le, b.magasin_verifie_le, b.magasin_erreur,
                  coalesce((b.confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from f join document fd on fd.id = f.id
           join rapprochement r on r.facture_id = f.id and not r.rejete
           join document b on b.id = r.bl_id
           where b.type = 'bl' and b.etat <> 'ignore'
           order by b.date_document nulls last, b.numero, b.id"#,
        id,
        facture
    )
    .fetch_all(&etat.pool)
    .await?;
    if bl.len() < 2 {
        return Ok(None);
    }
    let mut pieces = Vec::new();
    let mut tronques = Vec::new();
    let mut liste = Vec::new();
    for b in &bl {
        pieces.push(PieceTrame {
            numero: b.numero.clone(),
            lignes: export_phenix::lignes(&etat.pool, b.id).await?,
        });
        tronques.push(b.tronque);
        liste.push(BlTrame {
            id: b.id,
            numero: b.numero.clone(),
            pret: b.etat == "lu"
                && recherche_faite(
                    serveur,
                    b.magasin_demande_le,
                    b.magasin_verifie_le,
                    b.magasin_erreur.as_deref(),
                ),
        });
    }
    let commune = TrameCommune {
        facture_id: bl[0].facture_id,
        facture_numero: bl[0].facture_numero.clone(),
        bl: liste,
    };
    Ok(Some((commune, pieces, tronques)))
}

fn fichier(e: &Export) -> FichierExport {
    FichierExport {
        rangees: e.rangees.len(),
        alertes: e.alertes.clone(),
    }
}

async fn charger(etat: &Etat, acces: &Acces, id: i64) -> Resultat<Donnees> {
    controler_visible(etat, acces, id).await?;
    let d = sqlx::query!(
        r#"select d.type, d.numero, coalesce(f.nom, d.fournisseur_nom) as fournisseur,
                  d.magasin_demande_le, d.magasin_verifie_le, d.magasin_erreur,
                  coalesce(f.colonnes_export, g.colonnes_export) as colonnes,
                  coalesce((d.confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from document d left join fournisseur f on f.id = d.fournisseur_id
           left join fournisseur g on g.id = f.groupe_id
           where d.id = $1"#,
        id
    )
    .fetch_one(&etat.pool)
    .await?;
    let piece = match d.r#type.as_deref() {
        Some("bl") => "BL",
        Some("facture") => "facture",
        _ => {
            return Err(ErreurApi::Donnees(
                "l'export vers Phénix ne concerne que les BL et les factures".into(),
            ));
        }
    };
    let serveur = gmflow_core::parametre::lire(&etat.pool, serveur_api::CLE)
        .await?
        .is_some();
    let lignes = export_phenix::lignes(&etat.pool, id).await?;
    let code = articles_magasin::codes_du_document(&etat.pool, id)
        .await?
        .into_iter()
        .next();
    let en_cours = d
        .magasin_demande_le
        .is_some_and(|dem| d.magasin_verifie_le.is_none_or(|v| v < dem));
    let pret = recherche_faite(
        serveur,
        d.magasin_demande_le,
        d.magasin_verifie_le,
        d.magasin_erreur.as_deref(),
    );
    let colonnes = Colonnes::depuis(d.colonnes.as_deref());
    let mut m = export_phenix::matrice(&lignes, colonnes);
    let trop_long = |p: &str| Alerte {
        rang: None,
        article: None,
        message: format!(
            "{p} trop long pour être lu en entier : des articles manquent dans les fichiers, à compléter dans Phénix"
        ),
    };
    if d.tronque {
        m.alertes.insert(0, trop_long(piece));
    }
    let commune = trame_commune(etat, id, piece == "facture", serveur).await?;
    let (mut t, trame_commune, trame_prete, numero_trame) = match commune {
        Some((c, pieces, tronques)) => {
            let courant = c.bl.iter().position(|b| b.id == id);
            let mut t = export_phenix::trame_commune(&pieces, courant, code.as_deref(), colonnes);
            for (i, b) in c.bl.iter().enumerate().rev() {
                if tronques[i] {
                    let p = match &b.numero {
                        Some(n) if Some(i) != courant => format!("BL {}", n.trim()),
                        _ => "BL".to_string(),
                    };
                    t.alertes.insert(0, trop_long(&p));
                }
            }
            let prete = c.bl.iter().all(|b| b.pret);
            let numeros: Vec<&str> =
                c.bl.iter()
                    .filter_map(|b| b.numero.as_deref().map(str::trim))
                    .filter(|n| !n.is_empty())
                    .collect();
            let numero = (!numeros.is_empty()).then(|| numeros.join(" + "));
            (t, Some(c), prete, numero)
        }
        None => {
            let mut t = export_phenix::trame(&lignes, code.as_deref(), colonnes);
            if d.tronque {
                t.alertes.insert(0, trop_long(piece));
            }
            (t, None, pret, d.numero.clone())
        }
    };
    let detail_attendu =
        piece == "facture" && gmflow_core::detail::detail_attendu(&etat.pool, id).await?;
    if !serveur {
        let a = Alerte {
            rang: None,
            article: None,
            message: "serveur du magasin non configuré (Réglages > Serveur du magasin) : lots non détaillés, codes article absents".into(),
        };
        m.alertes.insert(0, a.clone());
        t.alertes.insert(0, a);
    }
    let a_relire = !lignes.is_empty()
        && lignes
            .iter()
            .all(|l| l.gencod.is_none() && l.pcb.is_none() && l.colis.is_none());
    let etat_export = EtatExportPhenix {
        serveur,
        en_cours,
        verifie_le: d.magasin_verifie_le,
        erreur: d.magasin_erreur,
        pret,
        code_fournisseur: code.clone(),
        colonnes,
        lignes: lignes.len(),
        cherchees: lignes
            .iter()
            .filter(|l| articles_magasin::semble_lot(l.designation.as_deref()))
            .count(),
        trouves: lignes.iter().filter(|l| l.magasin.is_some()).count(),
        lots: lignes
            .iter()
            .filter(|l| l.magasin.as_ref().is_some_and(|a| !a.composants.is_empty()))
            .count(),
        composants: lignes
            .iter()
            .filter_map(|l| l.magasin.as_ref())
            .map(|a| a.composants.len())
            .sum(),
        a_relire,
        detail_attendu,
        matrice: fichier(&m),
        trame: fichier(&t),
        trame_commune,
        trame_prete,
    };
    Ok(Donnees {
        numero: d.numero,
        fournisseur: d.fournisseur,
        lignes,
        colonnes,
        trame: t,
        numero_trame,
        etat: etat_export,
    })
}

pub async fn etat(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<EtatExportPhenix>> {
    Ok(Json(charger(&etat, &acces, id).await?.etat))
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
    if trame && d.etat.trame_commune.is_some() {
        if !d.etat.trame_prete {
            return Err(ErreurApi::Conflit(
                "un BL de la facture n'est pas encore lu ou cherché au magasin, réessayer dans un instant"
                    .into(),
            ));
        }
        if d.trame.rangees.is_empty() {
            return Err(ErreurApi::Conflit(
                "aucune ligne article lue sur les BL de la facture".into(),
            ));
        }
        return Ok(d);
    }
    if !d.etat.pret {
        return Err(ErreurApi::Conflit(
            if d.etat.en_cours {
                "recherche des articles au magasin en cours, réessayer dans un instant"
            } else {
                "les articles n'ont pas encore été retrouvés au magasin (lots non détaillés)"
            }
            .into(),
        ));
    }
    if d.lignes.is_empty() {
        return Err(ErreurApi::Conflit(
            "aucune ligne article lue sur cette pièce".into(),
        ));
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

pub async fn trame(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let d = pret(&etat, &acces, id, true).await?;
    let octets = export_phenix::xlsx_trame(&d.trame).map_err(|e| ErreurApi::Interne(e.into()))?;
    Ok(telecharger(
        nom(
            "TRAME BO PHENIX IMPORT",
            d.fournisseur.as_deref(),
            d.numero_trame.as_deref(),
        ),
        octets,
    ))
}
