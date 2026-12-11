//! Lecture d'un appel à facture de TTM Environnement (module Facturation, rachat TTM).
//!
//! Reconnu par le code (titre « APPEL DE FACTURE » en haut de la première page, ou PDF déposé à la main
//! dans Facturation > Appels TTM), puis lu par Claude avec son propre schéma : les factures et les BL
//! ne passent jamais par ici, leur lecture et son corpus de rejeu ne changent pas. Le document devient
//! de type `appel_facture`, état `ignore` (comme un devis : ni facture, ni BL, jamais déposé dans
//! Dext/Yooz) ; la fiche d'appel est rangée par [`ranger`] après la lecture.

use gmflow_core::claude::{self, Appel};
use gmflow_core::facturation::ttm;
use gmflow_core::lecture::Voie;
use gmflow_core::lecture::extraction::{Fournisseur, Ligne, TEXTE_MAX};
use gmflow_core::lecture::societe::{self, SocieteRef};
use gmflow_core::{attente, reglages};
use serde_json::json;

use super::{Lu, apres_panne, noter_utilisation, remettre};
use crate::Contexte;

/// Ce texte est-il un appel à dire à la lecture « appel » plutôt qu'à la lecture des factures ?
pub(super) fn a_lire(texte: &str, expediteur: &str) -> bool {
    expediteur == ttm::EXPEDITEUR_MANUEL || ttm::est_un_appel(texte)
}

fn tronquer(s: &str) -> &str {
    match s.char_indices().nth(TEXTE_MAX) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Lit l'appel. `None` : Claude indisponible, le document attend (`a_lire`).
pub(super) async fn lire(
    ctx: &Contexte,
    id: i64,
    voie: Voie,
    texte: &str,
    societes: &[SocieteRef],
    hors_quota: bool,
) -> anyhow::Result<Option<Lu>> {
    let pool = &ctx.pool;
    let r = reglages::lire(pool).await?;
    if let Some(i) = attente::lecture_indisponible(pool, &r, hors_quota).await? {
        remettre(pool, id, voie, &i.message).await?;
        return Ok(None);
    }
    let Some(acces) = claude::acces(pool, &ctx.chiffreur).await? else {
        remettre(pool, id, voie, "Claude n’est pas connecté").await?;
        return Ok(None);
    };
    let reglage = r.pour(reglages::EXTRACTION_TEXTE).clone();
    let schema = ttm::schema().to_string();
    let args: Vec<&str> = vec![
        "--json-schema",
        &schema,
        "--system-prompt",
        ttm::PROMPT_SYSTEME,
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--tools",
        "",
    ];
    let prompt = format!(
        "Voici le texte de l'appel de facture (PDF) :\n\n{}",
        tronquer(texte)
    );
    let mut a = Appel::avec_acces(reglages::EXTRACTION_TEXTE, &reglage.modele, &prompt, &acces);
    a.effort = Some(&reglage.effort);
    a.args_en_plus = &args;
    a.delai = claude::DELAI_LECTURE;
    a.document_id = Some(id);
    let sortie = match claude::lancer(pool, &ctx.config.claude_bin, &a).await {
        Ok(s) => s,
        Err(e) => {
            return Ok(match apres_panne(pool, id, voie, &e).await? {
                super::Lecture::Echec(lu) => Some(lu),
                _ => None,
            });
        }
    };
    noter_utilisation(pool).await;
    let structuree =
        gmflow_core::claude::sortie_structuree(&sortie.json).unwrap_or(serde_json::Value::Null);
    let lu = match ttm::AppelLu::depuis_reponse(&structuree) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(document = id, erreur = %e, "réponse de lecture de l'appel non conforme");
            return Ok(Some(Lu {
                etat: "erreur",
                voie: Some(voie.code()),
                message: Some("Claude n’a pas réussi à lire cet appel à facture.".into()),
                confiance: json!({}),
                ..Default::default()
            }));
        }
    };
    Ok(Some(en_document(voie, lu, texte, societes, &reglage)))
}

/// L'appel lu, prêt à enregistrer comme document `appel_facture`.
pub(super) fn en_document(
    voie: Voie,
    lu: ttm::AppelLu,
    texte: &str,
    societes: &[SocieteRef],
    reglage: &reglages::Reglage,
) -> Lu {
    // Société : par les identifiants imprimés (SIRET, n° de TVA du magasin), sinon par le nom lu.
    let societe_id = societe::dans_texte(texte, societes).or_else(|| {
        let nom = lu.destinataire.nom.as_deref()?;
        societe::pour_acheteur(
            &gmflow_core::lecture::xml::Partie {
                nom: Some(nom.to_string()),
                tva: lu.destinataire.tva.clone(),
                ..Default::default()
            },
            societes,
        )
    });
    let lignes = lu
        .lignes_saisies()
        .into_iter()
        .map(|l| Ligne {
            designation: Some(l.matiere),
            quantite: l.quantite,
            unite: l.unite,
            prix_unitaire_ht: l.prix_tonne,
            montant_ht: l.montant_ht,
            ..Default::default()
        })
        .collect();
    Lu {
        etat: "ignore",
        message: Some(
            "Appel à facture TTM : rangé dans Facturation > Appels TTM (ni facture ni BL, jamais déposé dans Dext/Yooz)."
                .into(),
        ),
        voie: Some(voie.code()),
        type_doc: Some(ttm::TYPE_DOCUMENT.into()),
        societe_id,
        fournisseur: Fournisseur {
            nom: lu.emetteur.nom.clone(),
            siret: lu.emetteur.siret.clone(),
            tva: lu.emetteur.tva.clone(),
            ..Default::default()
        },
        numero: lu.numero(),
        date: lu.date(),
        ht: lu.montant_ht,
        tva: lu.montant_tva,
        ttc: lu.montant_ttc,
        confiance: json!({ "appel_facture": true }),
        lignes,
        lignes_lues: true,
        texte: Some(texte.to_string()),
        resultat: serde_json::to_value(&lu).ok(),
        modele: Some(reglage.modele.clone()),
        effort: Some(reglage.effort.clone()),
        ..Default::default()
    }
}

/// Après la lecture : l'appel est rangé dans les appels TTM (fiche, lignes, copie du PDF).
pub(super) async fn ranger(ctx: &Contexte, document_id: i64) {
    match ttm::ranger_document(&ctx.pool, &ctx.config.fichiers, document_id).await {
        Ok(r) => {
            tracing::info!(document = document_id, rangement = ?r, "appel à facture TTM rangé")
        }
        Err(e) => {
            tracing::warn!(document = document_id, erreur = ?e, "appel à facture TTM non rangé");
            let _ = sqlx::query!(
                "update document set message = $2 where id = $1",
                document_id,
                format!("Appel à facture lu mais non rangé : {e:#}")
            )
            .execute(&ctx.pool)
            .await;
        }
    }
}
