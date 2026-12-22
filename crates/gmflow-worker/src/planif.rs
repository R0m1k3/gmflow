//! Toutes les 5 minutes (heure ronde, UTC) : battement du worker, une relève par boîte active
//! et non en pause (portail : toutes les 30 min), les pompes de lecture et de tri, la tâche d'alertes et, toutes les 12 h, la
//! copie des fournisseurs du magasin, toutes les heures la vérification Logiflow ; une fois par
//! jour, la purge des publicités de plus de 90 jours et des tâches terminées de plus de 7 jours.
//! Hors des files : la surveillance des relèves arrêtées (`envoi::releves_muettes`).

use std::time::Duration;

use gmflow_core::{file, parametre};
use serde_json::json;
use sqlx::PgPool;

pub const PERIODE: Duration = Duration::from_secs(300);
/// Une boîte portail est relevée toutes les 30 minutes au plus, en erreur comme en succès (le
/// portail n'est pas un serveur de mail : on le ménage ; la surveillance des relèves arrêtées
/// alerte après 60 min). 25 et non 30 : les tours tombent toutes les 5 min, un tour à 29 min 59 s
/// d'écart sauterait sinon jusqu'à 35 min.
pub const PORTAIL_MINUTES: i32 = 25;
/// Délai après le démarrage avant de surveiller les relèves arrêtées.
const SURVEILLANCE_APRES: Duration = Duration::from_secs(15 * 60);

pub async fn tour(pool: &PgPool) -> anyhow::Result<usize> {
    let quand =
        time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?;
    parametre::ecrire(
        pool,
        parametre::WORKER_BATTEMENT,
        &json!({ "quand": quand }),
    )
    .await?;
    let boites = sqlx::query_scalar!(
        "select id from boite_mail where active and not pause_auto
           and (portail is null or derniere_tentative is null
                or derniere_tentative < now() - make_interval(mins => $1))
         order by id",
        PORTAIL_MINUTES
    )
    .fetch_all(pool)
    .await?;
    for id in &boites {
        file::pousser_releve(pool, *id).await?;
    }
    crate::lecture::pompe_apres_releve(pool).await;
    crate::tri::pompe_apres_releve(pool).await;
    file::pousser_envoi(pool, file::TacheEnvoi::Alertes).await?;
    // Validations dont la tâche d'envoi s'est perdue (worker arrêté pendant le délai).
    gmflow_core::envoi_prevu::relancer_en_retard(pool).await?;
    if crate::serveur_api::synchro_due(pool).await? {
        file::pousser_envoi(pool, file::TacheEnvoi::SynchroMagasin).await?;
    }
    if crate::logiflow::suivi_du(pool).await? {
        file::pousser_envoi(pool, file::TacheEnvoi::SuiviLogiflow).await?;
    }
    Ok(boites.len())
}

fn jusqu_au_prochain_tour() -> Duration {
    let s = time::OffsetDateTime::now_utc()
        .unix_timestamp()
        .rem_euclid(PERIODE.as_secs() as i64) as u64;
    Duration::from_secs(PERIODE.as_secs() - s)
}

pub async fn boucle(ctx: crate::Contexte) {
    let (pool, fichiers) = (ctx.pool.clone(), ctx.config.fichiers.clone());
    let demarre = std::time::Instant::now();
    // Battement immédiat : /health est vert dès le démarrage.
    let quand = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    let _ = parametre::ecrire(
        &pool,
        parametre::WORKER_BATTEMENT,
        &json!({ "quand": quand }),
    )
    .await;
    loop {
        tokio::time::sleep(jusqu_au_prochain_tour()).await;
        match tour(&pool).await {
            Ok(n) => tracing::info!(boites = n, "relèves planifiées"),
            Err(e) => tracing::error!(erreur = ?e, "planification impossible"),
        }
        // Juste après un démarrage, les relèves n'ont pas encore eu le temps de passer.
        if demarre.elapsed() >= SURVEILLANCE_APRES
            && let Err(e) = crate::envoi::releves_muettes(&ctx).await
        {
            tracing::error!(erreur = ?e, "surveillance des relèves impossible");
        }
        if let Err(e) = crate::purge::si_due(&pool, &fichiers).await {
            tracing::error!(erreur = ?e, "purge impossible");
        }
        match crate::controle_trame::reprendre(&pool).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(pieces = n, "contrôles de trame repris"),
            Err(e) => tracing::warn!(erreur = ?e, "reprise des contrôles de trame impossible"),
        }
        match crate::fournisseur::reprendre_en_attente(&ctx).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(
                pieces = n,
                "pièces en attente rattachées à leur fournisseur"
            ),
            Err(e) => tracing::warn!(erreur = ?e, "reprise des pièces sans fournisseur impossible"),
        }
        match crate::relances::reprendre(&ctx).await {
            Ok((0, 0)) => {}
            Ok((factures, mails)) => {
                tracing::info!(factures, mails, "relances écartées, mails à répondre")
            }
            Err(e) => tracing::warn!(erreur = ?e, "vérification des relances impossible"),
        }
    }
}
