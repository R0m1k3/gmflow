//! Envois depuis l'adresse d'expédition : dépôt d'une facture dans Dext ou Yooz (une facture
//! par mail, le fichier d'origine en pièce jointe), test de l'expédition et alertes.

use gmflow_core::expedition::{self, PieceJointe};
use gmflow_core::{depot, envoi_prevu, file, journal, parametre, stockage};
use serde_json::json;
use sqlx::PgPool;

use crate::Contexte;

/// Un envoi resté « en cours » plus longtemps a été interrompu (worker arrêté) : on ne sait
/// pas s'il est parti.
const ENVOI_BLOQUE_MINUTES: i32 = 15;

fn maintenant() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Envoie une alerte aux destinataires configurés. Rend faux si rien n'est configuré.
pub async fn alerter(ctx: &Contexte, objet: &str, corps: &str) -> anyhow::Result<bool> {
    let a = expedition::destinataires_alertes(&ctx.pool).await?;
    if a.is_empty() {
        return Ok(false);
    }
    let Some((e, mdp)) = expedition::lire(&ctx.pool, &ctx.chiffreur).await? else {
        return Ok(false);
    };
    expedition::envoyer(
        &e,
        mdp.as_deref(),
        &a,
        &format!("[GMFlow] {objet}"),
        corps,
        None,
    )
    .await?;
    Ok(true)
}

async fn alerter_sans_echec(ctx: &Contexte, objet: &str, corps: &str) {
    if let Err(e) = alerter(ctx, objet, corps).await {
        tracing::warn!(erreur = ?e, objet, "alerte non envoyée");
    }
}

/// Envoi en échec : ligne `envoi_depot` et statut du document.
async fn noter_echec(
    pool: &PgPool,
    envoi_id: i64,
    document_id: i64,
    message: &str,
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "update envoi_depot set etat = 'erreur', message = $2 where id = $1",
        envoi_id,
        message
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update document set statut_depot = 'erreur' where id = $1",
        document_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn deposer(
    ctx: &Contexte,
    document_id: i64,
    forcer: bool,
    auteur_id: Option<i64>,
) -> anyhow::Result<()> {
    deposer_avec(ctx, document_id, forcer, auteur_id, None).await
}

/// Dépôt d'une validation faite dans l'interface (`envoi_prevu`) : attend l'heure prévue (fin
/// du délai d'annulation), puis dépose seulement si l'envoi est pris avant toute annulation.
pub async fn deposer_prevu(
    ctx: &Contexte,
    prevu_id: i64,
    document_id: i64,
    forcer: bool,
    auteur_id: Option<i64>,
) -> anyhow::Result<()> {
    let Some(s) = envoi_prevu::attente_restante(&ctx.pool, prevu_id).await? else {
        return Ok(());
    };
    if s > 0.0 {
        tokio::time::sleep(std::time::Duration::from_secs_f64(s)).await;
    }
    deposer_avec(ctx, document_id, forcer, auteur_id, Some(prevu_id)).await
}

async fn deposer_avec(
    ctx: &Contexte,
    document_id: i64,
    forcer: bool,
    auteur_id: Option<i64>,
    prevu: Option<i64>,
) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    // Doublon revérifié juste avant l'envoi (la file `envoi` traite une tâche à la fois).
    let doublon = if forcer {
        None
    } else {
        depot::doublon_de(pool, document_id).await?
    };
    let mut tx = pool.begin().await?;
    let Some(d) = sqlx::query!(
        r#"select d.statut_depot, d.valide_le is not null as "valide!", d.societe_id, d.type,
                  d.numero, d.date_document, d.montant_ttc as ttc, d.fournisseur_nom,
                  f.nom as "fiche?", s.adresse_depot as "adresse?", s.outil_depot as "outil?",
                  coalesce(s.depot_auto, false) as "auto!", s.raison_sociale as "societe?",
                  p.nom, p.type_mime, coalesce(ps.rang, p.rang) as "rang!", p.page_debut,
                  p.page_fin, m.chemin_eml
           from document d
           join piece_jointe p on p.id = d.piece_jointe_id
           left join piece_jointe ps on ps.id = p.source_id
           join mail m on m.id = d.mail_id
           left join societe s on s.id = d.societe_id
           left join fournisseur f on f.id = d.fournisseur_id
           where d.id = $1
           for update of d"#,
        document_id
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(());
    };
    // Envoi prévu par une validation : il ne part que si le worker le prend ici, avant une
    // annulation (même verrou sur le document, passage `attente` → `pris` unique). Sans envoi
    // prévu : un envoi prévu en attente passe d'abord (son délai et son annulation comptent).
    match prevu {
        Some(p) => {
            if !envoi_prevu::prendre(&mut tx, p, document_id).await? {
                tracing::info!(
                    document = document_id,
                    prevu = p,
                    "dépôt ignoré (validation annulée)"
                );
                return Ok(());
            }
        }
        None => {
            if envoi_prevu::en_attente(&mut *tx, document_id).await? {
                tracing::info!(
                    document = document_id,
                    "dépôt ignoré (envoi prévu en attente)"
                );
                return Ok(());
            }
        }
    }
    let statut = d.statut_depot.as_deref().unwrap_or("");
    let autorise = if d.valide {
        matches!(statut, "a_verifier" | "pret" | "erreur") || (statut == "doublon" && forcer)
    } else {
        // Validation annulée par un humain : pas d'envoi automatique sans nouvelle validation.
        statut == "pret" && d.auto && !envoi_prevu::annulee(&mut *tx, document_id).await?
    };
    if !autorise {
        tracing::info!(
            document = document_id,
            statut,
            "dépôt ignoré (statut ou validation)"
        );
        if let Some(p) = prevu {
            envoi_prevu::sans_suite(&mut tx, p).await?;
            tx.commit().await?;
        }
        return Ok(());
    }
    if let (Some(p), true) = (
        prevu,
        doublon.is_some()
            || d.societe_id.is_none()
            || d.adresse.as_deref().is_none_or(|a| a.trim().is_empty()),
    ) {
        // Rien ne partira (doublon, société ou adresse manquante) : noté sans suite.
        envoi_prevu::sans_suite(&mut tx, p).await?;
    }
    if let Some((autre, _)) = doublon {
        let echec = json!([{ "code": "doublon", "message": format!("Même facture que le document {autre}") }]);
        sqlx::query!(
            "update document set statut_depot = 'doublon', controles = $2 || controles where id = $1",
            document_id,
            echec
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(());
    }
    let (Some(societe_id), Some(adresse)) = (
        d.societe_id,
        d.adresse.clone().filter(|a| !a.trim().is_empty()),
    ) else {
        sqlx::query!(
            "update document set statut_depot = 'a_verifier',
                controles = controles || '[{\"code\": \"depot\", \"message\": \"Société ou adresse Dext/Yooz manquante\", \"champs\": [\"societe_id\"]}]'::jsonb
             where id = $1",
            document_id
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(());
    };
    let envoi_id = sqlx::query_scalar!(
        "insert into envoi_depot (document_id, societe_id, adresse, outil, auteur_id)
         values ($1, $2, $3, $4, $5) returning id",
        document_id,
        societe_id,
        adresse,
        d.outil,
        auteur_id
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "update document set statut_depot = 'en_envoi' where id = $1",
        document_id
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let resultat = async {
        let Some((e, mdp)) = expedition::lire(pool, &ctx.chiffreur).await? else {
            anyhow::bail!("adresse d'expédition non configurée (Administration > Expédition)");
        };
        let brut =
            tokio::fs::read(stockage::chemin_absolu(&ctx.config.fichiers, &d.chemin_eml)).await?;
        let (rang, pages) = (d.rang, d.page_debut.zip(d.page_fin));
        // Pièce découpée d'un PDF de plusieurs pièces : seulement ses pages.
        let contenu = tokio::task::spawn_blocking(move || {
            gmflow_core::lecture::decoupage::contenu_piece(&brut, rang, pages)
        })
        .await??;
        let genre = if d.r#type.as_deref() == Some("avoir") {
            "Avoir"
        } else {
            "Facture"
        };
        let fournisseur = d
            .fiche
            .clone()
            .or_else(|| d.fournisseur_nom.clone())
            .unwrap_or_else(|| "fournisseur inconnu".into());
        let numero = d.numero.clone().unwrap_or_default();
        let objet = format!("{genre} {fournisseur} {numero}").trim().to_string();
        let corps = format!(
            "{genre} déposée par GMFlow.\n\nStructure : {}\nFournisseur : {fournisseur}\nNuméro : {numero}\nDate : {}\nMontant TTC : {}\nFichier : {}\n",
            d.societe.clone().unwrap_or_default(),
            d.date_document.map(|x| x.to_string()).unwrap_or_default(),
            d.ttc
                .map(|x| format!("{} €", gmflow_core::montant::euros(x)))
                .unwrap_or_default(),
            d.nom
        );
        expedition::envoyer(
            &e,
            mdp.as_deref(),
            std::slice::from_ref(&adresse),
            &objet,
            &corps,
            Some(PieceJointe {
                nom: &d.nom,
                type_mime: &d.type_mime,
                contenu,
            }),
        )
        .await
    }
    .await;

    match resultat {
        Ok(message_id) => {
            let mut tx = pool.begin().await?;
            sqlx::query!(
                "update envoi_depot set etat = 'envoye', message_id_smtp = $2 where id = $1",
                envoi_id,
                message_id
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "update document set statut_depot = 'depose', controles = '[]' where id = $1",
                document_id
            )
            .execute(&mut *tx)
            .await?;
            journal::ecrire(
                &mut *tx,
                auteur_id,
                "depot",
                "document",
                Some(document_id.to_string()),
                json!({ "adresse": adresse, "outil": d.outil, "message_id": message_id, "force": forcer }),
            )
            .await?;
            tx.commit().await?;
            // Facture envoyée : ses livraisons dans Logiflow (si configuré) reçoivent la facture.
            if d.r#type.as_deref() == Some("facture")
                && parametre::lire(pool, gmflow_core::logiflow::CLE)
                    .await?
                    .is_some()
            {
                file::pousser_envoi(pool, file::TacheEnvoi::RapprocherLogiflow { document_id })
                    .await?;
            }
        }
        Err(e) => {
            let message = format!("{e:#}");
            noter_echec(pool, envoi_id, document_id, &message).await?;
            journal::ecrire(
                pool,
                auteur_id,
                "depot_echec",
                "document",
                Some(document_id.to_string()),
                json!({ "adresse": adresse, "message": message }),
            )
            .await?;
            alerter_sans_echec(
                ctx,
                "dépôt en échec",
                &format!(
                    "Le dépôt du document {document_id} ({}) vers {adresse} a échoué :\n{message}\n\nLe document est en erreur dans GMFlow ; un administrateur peut le redéposer.",
                    d.nom
                ),
            )
            .await;
        }
    }
    Ok(())
}

pub async fn tester_expedition(ctx: &Contexte, destinataire: &str) -> anyhow::Result<()> {
    let resultat = async {
        let Some((e, mdp)) = expedition::lire(&ctx.pool, &ctx.chiffreur).await? else {
            anyhow::bail!("adresse d'expédition non configurée");
        };
        expedition::envoyer(
            &e,
            mdp.as_deref(),
            &[destinataire.to_string()],
            "[GMFlow] test de l'adresse d'expédition",
            "Ce mail de test confirme que GMFlow peut envoyer des mails (dépôts Dext ou Yooz, alertes).",
            None,
        )
        .await
    }
    .await;
    let (ok, message) = match resultat {
        Ok(_) => (true, format!("mail de test envoyé à {destinataire}")),
        Err(e) => (false, format!("{e:#}")),
    };
    parametre::ecrire(
        &ctx.pool,
        expedition::CLE_TEST,
        &json!({ "quand": maintenant(), "ok": ok, "message": message }),
    )
    .await?;
    Ok(())
}

/// Envois restés « en cours » (worker arrêté pendant l'envoi) : passés en erreur, jamais
/// renvoyés automatiquement. Rend les documents concernés.
pub async fn envois_interrompus(pool: &PgPool) -> anyhow::Result<Vec<i64>> {
    let ids = sqlx::query_scalar!(
        "update envoi_depot set etat = 'erreur',
            message = 'envoi interrompu : état inconnu, vérifier dans Dext ou Yooz avant de redéposer'
         where etat = 'en_cours' and quand < now() - make_interval(mins => $1)
         returning document_id",
        ENVOI_BLOQUE_MINUTES
    )
    .fetch_all(pool)
    .await?;
    if !ids.is_empty() {
        sqlx::query!(
            "update document set statut_depot = 'erreur' where id = any($1) and statut_depot = 'en_envoi'",
            &ids
        )
        .execute(pool)
        .await?;
    }
    Ok(ids)
}

/// Une boîte active, sans erreur, pas relevée depuis ce temps : la relève s'est arrêtée sans
/// rien dire (file bloquée, tâche coincée).
pub const SILENCE_MINUTES: i32 = 60;

/// Boîtes actives et non en pause, sans erreur enregistrée, dont la dernière relève réussie
/// (ou l'activation, ou la création) date de plus d'une heure et qu'aucune relève ne tient en
/// ce moment : une alerte par incident (`alerte_silence_le`), puis un mail quand la relève
/// reprend. Appelée directement par le planificateur, sans passer par les files apalis : elle
/// prévient même si les files sont bloquées.
pub async fn releves_muettes(ctx: &Contexte) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let reprises = sqlx::query!(
        r#"with closes as (
             select id, libelle, coalesce(derniere_releve > alerte_silence_le, false) as reprise
             from boite_mail
             where alerte_silence_le is not null
               and (derniere_releve > alerte_silence_le or not active or pause_auto
                    or erreur_depuis is not null)
             for update
           )
           update boite_mail b set alerte_silence_le = null from closes c where b.id = c.id
           returning c.libelle, c.reprise as "reprise!""#
    )
    .fetch_all(pool)
    .await?;
    let noms: Vec<&str> = reprises
        .iter()
        .filter(|r| r.reprise)
        .map(|r| r.libelle.as_str())
        .collect();
    if !noms.is_empty() {
        alerter_sans_echec(
            ctx,
            "relève IMAP repartie",
            &format!("La relève a repris pour : {}.", noms.join(", ")),
        )
        .await;
    }
    let muettes = sqlx::query!(
        r#"select id, libelle,
                  to_char(derniere_releve at time zone 'Europe/Paris', 'DD/MM/YYYY à HH24:MI') as derniere
           from boite_mail
           where active and not pause_auto and erreur_depuis is null and alerte_silence_le is null
             and greatest(derniere_releve, activee_le, cree_le) < now() - make_interval(mins => $1)
             and (releve_jusqu_a is null or releve_jusqu_a < now())
           order by id"#,
        SILENCE_MINUTES
    )
    .fetch_all(pool)
    .await?;
    if muettes.is_empty() {
        return Ok(());
    }
    let mut corps = format!(
        "Ces boîtes n'ont pas été relevées depuis plus de {} minutes, sans erreur enregistrée :\n\n",
        SILENCE_MINUTES
    );
    for b in &muettes {
        corps.push_str(&format!(
            "- {} : {}\n",
            b.libelle,
            match &b.derniere {
                Some(d) => format!("dernière relève le {d}"),
                None => "jamais relevée".into(),
            }
        ));
    }
    corps.push_str(
        "\nLe worker tourne (ce message vient de lui), mais les relèves n'aboutissent plus : \
         file bloquée ou tâche coincée. Redémarrer le worker les relance. Un mail de suivi partira \
         quand la relève reprendra.",
    );
    if alerter(ctx, "relève IMAP arrêtée", &corps).await? {
        let ids: Vec<i64> = muettes.iter().map(|b| b.id).collect();
        sqlx::query!(
            "update boite_mail set alerte_silence_le = now() where id = any($1)",
            &ids
        )
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Tâche `Alertes` (à chaque tour du planificateur) : envois interrompus, boîtes en échec
/// depuis plus de 30 min (une alerte par incident), boîtes rétablies.
pub async fn alertes(ctx: &Contexte) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    // Rappel du 1er du mois : la RTMP du mois écoulé est à préparer.
    if let Err(e) = crate::rtmp::rappel(ctx).await {
        tracing::warn!(erreur = ?e, "rappel RTMP non envoyé");
    }
    let interrompus = envois_interrompus(pool).await?;
    if !interrompus.is_empty() {
        alerter_sans_echec(
            ctx,
            "dépôt interrompu",
            &format!(
                "L'envoi des documents {interrompus:?} a été interrompu. Vérifiez dans Dext ou Yooz s'ils sont arrivés avant de les redéposer."
            ),
        )
        .await;
    }
    if expedition::destinataires_alertes(pool).await?.is_empty()
        || expedition::lire(pool, &ctx.chiffreur).await?.is_none()
    {
        return Ok(());
    }
    let en_echec = sqlx::query!(
        "select id, libelle, derniere_erreur, erreur_depuis, pause_auto from boite_mail
         where erreur_depuis < now() - interval '30 minutes' and alerte_le is null
         order by id"
    )
    .fetch_all(pool)
    .await?;
    if !en_echec.is_empty() {
        let mut corps =
            String::from("La relève de ces boîtes échoue depuis plus de 30 minutes :\n\n");
        for b in &en_echec {
            corps.push_str(&format!(
                "- {} : {}{}\n",
                b.libelle,
                b.derniere_erreur.as_deref().unwrap_or("erreur inconnue"),
                if b.pause_auto {
                    " (en pause automatique après 3 refus de connexion)"
                } else {
                    ""
                }
            ));
        }
        corps.push_str("\nUn mail de suivi partira quand la relève fonctionnera de nouveau.");
        if alerter(ctx, "relève IMAP en échec", &corps).await? {
            let ids: Vec<i64> = en_echec.iter().map(|b| b.id).collect();
            sqlx::query!(
                "update boite_mail set alerte_le = now() where id = any($1)",
                &ids
            )
            .execute(pool)
            .await?;
        }
    }
    let retablies = sqlx::query!(
        "select id, libelle from boite_mail where alerte_le is not null and erreur_depuis is null order by id"
    )
    .fetch_all(pool)
    .await?;
    if !retablies.is_empty() {
        let noms: Vec<&str> = retablies.iter().map(|b| b.libelle.as_str()).collect();
        if alerter(
            ctx,
            "relève IMAP rétablie",
            &format!(
                "La relève fonctionne de nouveau pour : {}.",
                noms.join(", ")
            ),
        )
        .await?
        {
            let ids: Vec<i64> = retablies.iter().map(|b| b.id).collect();
            sqlx::query!(
                "update boite_mail set alerte_le = null where id = any($1)",
                &ids
            )
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}
