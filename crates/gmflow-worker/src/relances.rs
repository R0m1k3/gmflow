//! Factures jointes à une relance (`gmflow_core::relances`) : vérifiées juste après la lecture,
//! avant tout dépôt automatique, puis reprises toutes les 5 minutes tant que Claude, seul à
//! pouvoir trancher sans signe évident, n'était pas disponible.

use gmflow_core::claude::{self, Appel};
use gmflow_core::reglages;
use gmflow_core::relances::{self, Avis};
use serde_json::json;

use crate::Contexte;

/// Pièces vérifiées par passage.
const PAR_TOUR: i64 = 50;
/// Pièces laissées en attente de Claude au-delà desquelles le passage s'arrête.
const ATTENTES_MAX: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Pas une relance, ou pièce sans rapport : la suite est inchangée.
    Facture,
    /// Écartée, son mail est dans « À répondre ».
    Relance,
    /// Claude n'a pas pu répondre : à contrôler, jamais déposée toute seule d'ici là
    /// (`depot::evaluer_et_deposer`).
    EnAttente,
}

/// Vérifie une facture lue.
pub async fn verifier(ctx: &Contexte, id: i64) -> anyhow::Result<Verdict> {
    let pool = &ctx.pool;
    let Some(c) = relances::contexte(pool, id).await? else {
        return Ok(Verdict::Facture);
    };
    let (est, par, raison) = match relances::avis(&c) {
        Avis::Relance(r) => (true, "texte", r),
        Avis::Non(r) => (false, "texte", r),
        Avis::ADemander => match demander(ctx, id, &c).await? {
            Ok((est, raison)) => (est, "claude", raison),
            Err(cause) => {
                relances::noter(pool, id, json!({ "attente": cause })).await?;
                return Ok(Verdict::EnAttente);
            }
        },
    };
    if est {
        return Ok(if relances::ecarter(pool, id, par, &raison).await? {
            Verdict::Relance
        } else {
            Verdict::Facture
        });
    }
    relances::noter(pool, id, relances::conclusion(false, par, &raison)).await?;
    Ok(Verdict::Facture)
}

/// Demande à Claude si le mail est une relance. `Err(cause)` : pas de réponse, à refaire.
async fn demander(
    ctx: &Contexte,
    id: i64,
    c: &relances::Contexte,
) -> anyhow::Result<Result<(bool, String), String>> {
    let pool = &ctx.pool;
    let r = reglages::lire(pool).await?;
    if let Some(cause) = crate::tri::claude_indisponible(pool, &r).await? {
        return Ok(Err(cause));
    }
    let Some(acces) = claude::acces(pool, &ctx.chiffreur).await? else {
        return Ok(Err("Claude n’est pas connecté".into()));
    };
    let prompt = relances::prompt(c);
    let schema = relances::schema().to_string();
    let args = [
        "--json-schema",
        &schema,
        "--system-prompt",
        relances::PROMPT_SYSTEME,
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--tools",
        "",
    ];
    // Compté dans le quota de tri : c'est une question sur le mail, pas une lecture.
    for reglage in [&r.tri_mail, &r.nouvel_essai] {
        let mut a = Appel::avec_acces(reglages::TRI_MAIL, &reglage.modele, &prompt, &acces);
        a.effort = Some(&reglage.effort);
        a.args_en_plus = &args;
        a.document_id = Some(id);
        match claude::lancer(pool, &ctx.config.claude_bin, &a).await {
            Ok(sortie) => {
                if let Some(reponse) = relances::depuis_reponse(&sortie.json) {
                    return Ok(Ok(reponse));
                }
                tracing::warn!(document = id, "relance : réponse de Claude non conforme");
            }
            Err(e) => return Ok(Err(e.to_string())),
        }
    }
    // Deux réponses inutilisables : une facture comme une autre, un humain la contrôle.
    Ok(Ok((false, "Claude n’a pas su répondre".into())))
}

/// Une lettre de relance vient d'être lue : son mail passe dans « À répondre » et les factures
/// du même mail sont revues.
pub async fn apres_lettre(ctx: &Contexte, mail_id: i64) -> anyhow::Result<()> {
    relances::marquer_mail(&ctx.pool, mail_id).await?;
    for id in relances::factures_du_mail(&ctx.pool, mail_id).await? {
        if verifier(ctx, id).await? == Verdict::Relance {
            gmflow_core::rapprochement::recalculer(&ctx.pool, id).await?;
        }
    }
    Ok(())
}

/// Reprise : factures lues avant la 0.27.0 ou en attente de Claude, et mails de relance récents
/// jamais classés. Rend le nombre de factures écartées et de mails passés dans « À répondre ».
pub async fn reprendre(ctx: &Contexte) -> anyhow::Result<(usize, usize)> {
    let (mut ecartees, mut attentes) = (0, 0);
    for (id, attendait) in relances::a_verifier(&ctx.pool, PAR_TOUR).await? {
        match verifier(ctx, id).await? {
            Verdict::Relance => {
                gmflow_core::rapprochement::recalculer(&ctx.pool, id).await?;
                ecartees += 1;
            }
            // Le dépôt automatique avait été retenu le temps de savoir.
            Verdict::Facture if attendait => {
                gmflow_core::depot::evaluer_et_deposer(&ctx.pool, id).await?;
            }
            Verdict::Facture => {}
            Verdict::EnAttente => {
                attentes += 1;
                if attentes >= ATTENTES_MAX {
                    break;
                }
            }
        }
    }
    let mails = relances::rattraper_mails(&ctx.pool).await?;
    Ok((ecartees, mails))
}
