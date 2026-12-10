//! Téléchargement d'une pièce jointe, extraite du `.eml` et vérifiée par son SHA-256.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::acces::Acces;
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;
use crate::routes::mails::mail_visible;

fn type_sur(t: &str) -> String {
    let ok = !t.is_empty()
        && t.len() < 100
        && t.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/.+-_".contains(&c));
    if ok {
        t.to_string()
    } else {
        "application/octet-stream".into()
    }
}

/// Aperçu (`?inline=1`) : seulement si le contenu est un PDF ou une image
/// (`gmflow_core::eml::type_reel`), jamais d'après le type déclaré ; tout le reste (HTML, SVG...)
/// reste en téléchargement.
///
/// CSP de la réponse d'aperçu : rien d'autre que le document lui-même, affichable seulement
/// dans une page de GMFlow. Le PDF n'est pas en `sandbox` : les lecteurs PDF de Chrome et de
/// Firefox refusent de s'ouvrir dans un document isolé.
pub(crate) const CSP_PDF: &str = "default-src 'none'; object-src 'self'; img-src 'self' data:; style-src 'unsafe-inline'; frame-ancestors 'self'";
const CSP_IMAGE: &str = "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'; sandbox";
/// Téléchargement : rien ne doit s'exécuter si le navigateur l'ouvrait quand même.
pub(crate) const CSP_TELECHARGEMENT: &str = "default-src 'none'; frame-ancestors 'none'; sandbox";

#[derive(Deserialize)]
pub struct Options {
    inline: Option<String>,
}

/// `Content-Disposition` avec un nom ASCII de secours et le nom UTF-8 (RFC 5987).
pub(crate) fn disposition(nom: &str) -> String {
    disposition_avec("attachment", nom)
}

pub(crate) fn disposition_avec(mode: &str, nom: &str) -> String {
    let ascii: String = nom
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut encode = String::new();
    for b in nom.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            encode.push(b as char);
        } else {
            encode.push_str(&format!("%{b:02X}"));
        }
    }
    format!("{mode}; filename=\"{ascii}\"; filename*=UTF-8''{encode}")
}

/// Pièce jointe : téléchargement, ou aperçu dans la page avec `?inline=1` (PDF et images
/// seulement ; tout autre type reste en téléchargement).
pub(crate) struct Piece {
    pub(crate) nom: String,
    pub(crate) type_mime: String,
}

/// Octets d'une pièce visible par cet accès, extraits du `.eml` et vérifiés (SHA-256).
pub(crate) async fn charger(etat: &Etat, acces: &Acces, id: i64) -> Resultat<(Piece, Vec<u8>)> {
    let p = sqlx::query!(
        r#"select p.mail_id, coalesce(ps.rang, p.rang) as "rang!", p.nom, p.type_mime,
                  coalesce(ps.sha256, p.sha256) as "sha256!", p.page_debut, p.page_fin,
                  m.chemin_eml
           from piece_jointe p join mail m on m.id = p.mail_id
           left join piece_jointe ps on ps.id = p.source_id
           where p.id = $1"#,
        id
    )
    .fetch_optional(&etat.pool)
    .await?
    .ok_or(ErreurApi::Absent)?;
    if !mail_visible(etat, acces, p.mail_id).await? {
        return Err(ErreurApi::Absent);
    }
    let chemin = gmflow_core::stockage::chemin_absolu(&etat.config.fichiers, &p.chemin_eml);
    let rang = p.rang;
    let octets = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
        let brut = std::fs::read(&chemin)?;
        Ok(gmflow_core::eml::extraire_piece(&brut, rang)?)
    })
    .await
    .map_err(|e| ErreurApi::Interne(e.into()))??;
    // Pièce découpée (`source_id`) : l'original est vérifié, puis ses pages sont extraites.
    if gmflow_core::eml::sha256(&octets) != p.sha256 {
        gmflow_core::journal::ecrire(
            &etat.pool,
            Some(acces.utilisateur_id),
            "piece_alteree",
            "piece_jointe",
            Some(id.to_string()),
            json!({ "mail_id": p.mail_id }),
        )
        .await?;
        return Err(ErreurApi::Interne(anyhow::anyhow!(
            "SHA-256 de la pièce {id} différent de l'original"
        )));
    }
    let octets = match p.page_debut.zip(p.page_fin) {
        Some((d, f)) => tokio::task::spawn_blocking(move || {
            gmflow_core::lecture::decoupage::extraire_pages(&octets, d as usize, f as usize)
        })
        .await
        .map_err(|e| ErreurApi::Interne(e.into()))?
        .ok_or_else(|| {
            ErreurApi::Interne(anyhow::anyhow!(
                "pages {d}-{f} introuvables dans la pièce {id}"
            ))
        })?,
        None => octets,
    };
    Ok((
        Piece {
            nom: p.nom,
            type_mime: p.type_mime,
        },
        octets,
    ))
}

/// `GET /api/pieces/{id}/tableau` : feuilles d'un tableur (xlsx, xls, ods, csv) pour l'aperçu.
pub async fn tableau(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<axum::Json<Vec<gmflow_core::lecture::tableur::Feuille>>> {
    let (p, octets) = charger(&etat, &acces, id).await?;
    // Fichier piégé ou anormal (C9) : pas d'aperçu, le fichier reste téléchargeable.
    use gmflow_core::lecture::limites;
    let analyse = tokio::task::spawn_blocking(move || {
        limites::controler(&p.nom, &p.type_mime, &octets)
            .map(|()| gmflow_core::lecture::apercu_tableur(&p.nom, &p.type_mime, &octets))
    });
    let feuilles = match tokio::time::timeout(limites::limites().duree_max, analyse).await {
        Ok(r) => r.map_err(|e| ErreurApi::Interne(e.into()))?,
        Err(_) => Err(limites::Depassement::Duree {
            secondes: limites::limites().duree_max.as_secs(),
        }),
    }
    .map_err(|d| ErreurApi::Donnees(format!("{} Téléchargez-le pour l'ouvrir.", d.constat())))?;
    feuilles
        .map(axum::Json)
        .ok_or_else(|| ErreurApi::Donnees("ce fichier n'est pas un tableur lisible".into()))
}

pub async fn piece(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Query(o): Query<Options>,
) -> Resultat<Response> {
    let (p, octets) = charger(&etat, &acces, id).await?;
    let mut type_mime = type_sur(&p.type_mime.to_ascii_lowercase());
    let apercu = match gmflow_core::eml::type_reel(&octets) {
        Some(t) if matches!(o.inline.as_deref(), Some("1" | "true" | "oui")) => {
            type_mime = t.to_string();
            true
        }
        _ => false,
    };
    let (disp, csp) = if apercu {
        let csp = if type_mime == "application/pdf" {
            CSP_PDF
        } else {
            CSP_IMAGE
        };
        (disposition_avec("inline", &p.nom), csp)
    } else {
        (disposition(&p.nom), CSP_TELECHARGEMENT)
    };
    Ok((
        [
            (header::CONTENT_TYPE, type_mime),
            (header::CONTENT_DISPOSITION, disp),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CONTENT_SECURITY_POLICY, csp.to_string()),
            (
                header::HeaderName::from_static("cross-origin-resource-policy"),
                "same-origin".to_string(),
            ),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        octets,
    )
        .into_response())
}
