//! Rappel RTMP : à partir du 1er du mois, un courriel aux destinataires des alertes (Réglages >
//! Envoi) dit que la RTMP du mois écoulé est à préparer, tant qu'un contrat actif n'a pas sa facture
//! (brouillon compris). Un seul rappel par mois ; sans expédition configurée, il reste à envoyer
//! et la page « Préparer le mois » affiche le même rappel.

use gmflow_core::facturation::rtmp;

use crate::Contexte;
use crate::envoi::alerter;

/// Appelé à chaque tour des alertes (toutes les 5 minutes) ; l'état du rappel est en base.
pub async fn rappel(ctx: &Contexte) -> anyhow::Result<()> {
    let aujourdhui = rtmp::aujourdhui(&ctx.pool).await?;
    let Some((mois, clients)) = rtmp::rappel_du(&ctx.pool, aujourdhui).await? else {
        return Ok(());
    };
    let corps = format!(
        "La RTMP de {} est à préparer pour : {}.\n\nFacturation > Préparer le mois : le CA est repris d'Apiflow, vous \
         le relisez, puis GMFlow crée les brouillons.",
        rtmp::mois_en_lettres(mois),
        clients.join(", ")
    );
    if alerter(
        ctx,
        &format!("RTMP de {} à préparer", rtmp::mois_en_lettres(mois)),
        &corps,
    )
    .await?
    {
        rtmp::noter_rappel(&ctx.pool, mois).await?;
    }
    Ok(())
}
