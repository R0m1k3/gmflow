//! Envoi d'une facture émise (tâche `EnvoyerFacture`) : mail au client depuis la boîte de la
//! société émettrice (copie dans ses envoyés), dépôt dans le Dext/Yooz d'une société, ou essai.
//!
//! La tâche n'existe que si un administrateur a confirmé l'envoi. Jamais rejouée : juste avant le
//! SMTP l'envoi est réservé (`attente` -> `en_cours`), une tâche rejouée ne trouve plus rien à
//! prendre ; un échec note l'erreur, et seule une relance explicite renvoie.

use gmflow_core::expedition::{self, Expedition, PieceJointe};
use gmflow_core::facturation::base::{self, ErreurFacturation};
use gmflow_core::facturation::envoi::{self, ALEnvoyer};
use gmflow_core::{imap, journal};
use serde_json::json;
use sqlx::PgPool;

use crate::{Contexte, envoi as alertes};

/// Un envoi parti : son Message-ID et, pour un mail, de quoi le copier dans les envoyés.
struct Parti {
    message_id: String,
    /// Noms des pièces jointes du mail (facture, puis appels TTM) : au journal.
    pieces: Vec<String>,
    copie: Option<CopieEnvoyes>,
}

struct CopieEnvoyes {
    serveur: String,
    port: i32,
    identifiant: String,
    mot_de_passe: String,
    dossier: String,
    brut: Vec<u8>,
}

async fn echec(
    ctx: &Contexte,
    e: &ALEnvoyer,
    auteur_id: Option<i64>,
    message: &str,
) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    sqlx::query!(
        "update envoi_facture set etat = 'erreur', message = $2, termine_le = now() where id = $1",
        e.id,
        message
    )
    .execute(pool)
    .await?;
    if let Some(f) = e.facture_id {
        let mut tx = pool.begin().await?;
        base::journaliser(
            &mut tx,
            f,
            "facture_envoi_echec",
            auteur_id,
            json!({"envoi_id": e.id, "canal": e.canal, "message": message}),
        )
        .await
        .map_err(anyhow::Error::from)?;
        tx.commit().await?;
    }
    if e.canal != "essai"
        && let Err(err) = alertes::alerter(
            ctx,
            "envoi de facture en échec",
            &format!(
                "L'envoi {} ({}) de la facture {} a échoué :\n{message}\n\nIl peut être relancé depuis la fiche de la facture (Facturation).",
                e.id,
                e.canal,
                e.numero.clone().unwrap_or_default()
            ),
        )
        .await
    {
        tracing::warn!(erreur = ?err, "alerte d'envoi de facture non envoyée");
    }
    Ok(())
}

pub async fn envoyer(ctx: &Contexte, envoi_id: i64, auteur_id: Option<i64>) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let Some(e) = envoi::reserver(pool, envoi_id).await? else {
        return Ok(());
    };
    let resultat = match e.canal.as_str() {
        "client" | "essai" => mail(ctx, &e).await,
        _ => depot(ctx, &e).await,
    };
    let parti = match resultat {
        Ok(p) => p,
        Err(err) => return echec(ctx, &e, auteur_id, &format!("{err:#}")).await,
    };
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "update envoi_facture set etat = 'envoye', message_id = $2, message = null, termine_le = now()
         where id = $1",
        e.id,
        parti.message_id
    )
    .execute(&mut *tx)
    .await?;
    if let Some(f) = e.facture_id {
        if e.canal == "client" {
            sqlx::query!(
                "update facture_emise set statut = 'envoyee', modifie_le = now()
                 where id = $1 and statut = 'emise'",
                f
            )
            .execute(&mut *tx)
            .await?;
        }
        let action = match e.canal.as_str() {
            "client" => "facture_envoyee",
            "essai" => "facture_essai_envoye",
            _ => "facture_deposee",
        };
        base::journaliser(
            &mut tx,
            f,
            action,
            auteur_id,
            json!({
                "envoi_id": e.id, "canal": e.canal, "message_id": parti.message_id,
                "a": e.destinataires, "depot": e.adresse_depot, "pieces": parti.pieces
            }),
        )
        .await
        .map_err(anyhow::Error::from)?;
    } else {
        journal::ecrire(
            &mut *tx,
            auteur_id,
            "facture_essai_envoye",
            "client_facture",
            None,
            json!({"envoi_id": e.id, "a": e.destinataires, "pieces": parti.pieces}),
        )
        .await?;
    }
    tx.commit().await?;

    // Copie dans les envoyés : le mail est parti, un échec ici est seulement noté sur l'envoi.
    if let Some(c) = parti.copie {
        let copie = async {
            let port = u16::try_from(c.port)?;
            let mut s = imap::connecter(
                &c.serveur,
                port,
                &c.identifiant,
                &c.mot_de_passe,
                ctx.transport,
            )
            .await?;
            let r = imap::ajouter(&mut s, &c.dossier, &c.brut).await;
            imap::deconnecter(&mut s).await;
            anyhow::Ok(r?)
        };
        if let Err(err) = copie.await {
            tracing::warn!(envoi = e.id, erreur = %err, "copie dans les envoyés impossible");
            sqlx::query!(
                "update envoi_facture set message = $2 where id = $1",
                e.id,
                format!(
                    "envoyé, mais copie dans « {} » impossible : {err}",
                    c.dossier
                )
            )
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

/// Le PDF figé de la facture (empreinte revérifiée), s'il y en a une.
async fn pdf(ctx: &Contexte, e: &ALEnvoyer) -> anyhow::Result<Option<(String, Vec<u8>)>> {
    let Some(f) = e.facture_id else {
        return Ok(None);
    };
    match base::pdf_de(&ctx.pool, &ctx.config.fichiers, f).await {
        Ok((contenu, nom)) => Ok(Some((nom, contenu))),
        Err(ErreurFacturation::Interne(err)) => Err(err),
        Err(err) => Err(err.into()),
    }
}

/// Les appels TTM d'une facture de rachat, joints au mail au client et à l'essai (jamais au dépôt
/// Dext/Yooz : l'appel est déjà en page 2 du PDF de la facture). Rien pour un avoir.
async fn pieces_en_plus(ctx: &Contexte, e: &ALEnvoyer) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let Some(f) = e.facture_id else {
        return Ok(Vec::new());
    };
    if e.genre.as_deref() == Some("avoir") {
        return Ok(Vec::new());
    }
    match gmflow_core::facturation::ttm::pieces_jointes_de_facture(
        &ctx.pool,
        &ctx.config.fichiers,
        f,
    )
    .await
    {
        Ok(v) => Ok(v),
        Err(ErreurFacturation::Interne(err)) => Err(err),
        Err(err) => Err(err.into()),
    }
}

/// Mail au client (ou d'essai) depuis la boîte réglée sur la société émettrice.
async fn mail(ctx: &Contexte, e: &ALEnvoyer) -> anyhow::Result<Parti> {
    let pool = &ctx.pool;
    let boite_id = e
        .boite_id
        .ok_or_else(|| anyhow::anyhow!("boîte d'envoi supprimée depuis la demande"))?;
    let b = sqlx::query!(
        "select identifiant, serveur, port, mot_de_passe_chiffre, smtp_serveur, smtp_port,
                smtp_securite, dossier_envoyes
         from boite_mail where id = $1",
        boite_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| anyhow::anyhow!("boîte d'envoi supprimée depuis la demande"))?;
    let (Some(serveur), Some(port), Some(securite)) = (
        b.smtp_serveur.filter(|s| !s.trim().is_empty()),
        b.smtp_port,
        b.smtp_securite,
    ) else {
        anyhow::bail!("SMTP de la boîte non configuré (Administration > Boîtes)");
    };
    let mdp = ctx.chiffreur.dechiffrer_texte(&b.mot_de_passe_chiffre)?;
    let piece = pdf(ctx, e).await?;
    let en_plus = pieces_en_plus(ctx, e).await?;
    let c = envoi::construire(
        &b.identifiant,
        Some(&e.societe),
        &e.destinataires,
        &e.copie,
        e.objet.as_deref().unwrap_or_default(),
        e.corps.as_deref().unwrap_or_default(),
        piece.as_ref().map(|(n, c)| (n.as_str(), c.clone())),
        &en_plus,
    )?;
    let pieces: Vec<String> = piece
        .iter()
        .map(|(n, _)| n.clone())
        .chain(en_plus.iter().map(|(n, _)| n.clone()))
        .collect();
    let config = Expedition {
        serveur,
        port: u16::try_from(port).unwrap_or(465),
        securite,
        identifiant: b.identifiant.clone(),
        adresse: b.identifiant.clone(),
        nom: Some(e.societe.clone()),
    };
    expedition::envoyer_message(&config, Some(&mdp), c.message)
        .await
        .map_err(|err| anyhow::anyhow!("envoi SMTP : {err}"))?;
    Ok(Parti {
        message_id: c.message_id,
        pieces,
        copie: b
            .dossier_envoyes
            .filter(|d| !d.is_empty())
            .map(|dossier| CopieEnvoyes {
                serveur: b.serveur,
                port: b.port,
                identifiant: b.identifiant,
                mot_de_passe: mdp,
                dossier,
                brut: c.brut,
            }),
    })
}

/// Dépôt dans le Dext/Yooz d'une société, depuis l'adresse d'expédition (comme les factures reçues).
async fn depot(ctx: &Contexte, e: &ALEnvoyer) -> anyhow::Result<Parti> {
    let adresse = e
        .adresse_depot
        .clone()
        .filter(|a| !a.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("adresse Dext/Yooz absente"))?;
    let (config, mdp) = expedition::lire(&ctx.pool, &ctx.chiffreur)
        .await?
        .ok_or_else(|| {
            anyhow::anyhow!("adresse d'expédition non configurée (Administration > Expédition)")
        })?;
    let (nom, contenu) = pdf(ctx, e)
        .await?
        .ok_or_else(|| anyhow::anyhow!("dépôt sans facture"))?;
    let genre = if e.genre.as_deref() == Some("avoir") {
        "Avoir"
    } else {
        "Facture"
    };
    let numero = e.numero.clone().unwrap_or_default();
    let (sens, tiers) = if e.canal == "depot_vente" {
        ("de vente", e.client.as_str())
    } else {
        ("d'achat", e.societe.as_str())
    };
    let objet = format!("{genre} {sens} {tiers} {numero}");
    let corps = format!(
        "{genre} {sens} déposée par GMFlow.\n\nÉmetteur : {}\nClient : {}\nNuméro : {numero}\nDate : {}\nMontant TTC : {}\nFichier : {nom}\n",
        e.societe,
        e.client,
        e.date_facture.map(envoi::date_fr).unwrap_or_default(),
        e.total_ttc
            .map(|x| format!("{} €", gmflow_core::montant::euros(x)))
            .unwrap_or_default(),
    );
    let message_id = expedition::envoyer(
        &config,
        mdp.as_deref(),
        std::slice::from_ref(&adresse),
        &objet,
        &corps,
        Some(PieceJointe {
            nom: &nom,
            type_mime: "application/pdf",
            contenu,
        }),
    )
    .await
    .map_err(|err| anyhow::anyhow!("envoi SMTP : {err}"))?;
    Ok(Parti {
        message_id,
        pieces: vec![nom],
        copie: None,
    })
}

/// Envois restés en cours ou jamais pris : rendus en erreur (relançables à la main).
pub async fn interrompus(pool: &PgPool) -> anyhow::Result<u64> {
    envoi::interrompus(pool).await
}
