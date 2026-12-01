//! Test de connexion d'une boîte : LOGIN puis LIST ; le résultat va dans `dernier_test`
//! (message en clair, dossiers décodés, dossier des envoyés repéré).

use gmflow_core::imap;
use serde_json::json;

use crate::Contexte;

pub async fn tester(ctx: &Contexte, boite_id: i64) -> anyhow::Result<()> {
    let b = sqlx::query!(
        "select serveur, port, identifiant, mot_de_passe_chiffre, portail from boite_mail where id = $1",
        boite_id
    )
    .fetch_optional(&ctx.pool)
    .await?
    .ok_or_else(|| anyhow::anyhow!("boîte {boite_id} introuvable"))?;

    if b.portail.is_some() {
        return tester_portail(ctx, boite_id, &b.identifiant, &b.mot_de_passe_chiffre).await;
    }
    let resultat = async {
        let mdp = ctx
            .chiffreur
            .dechiffrer_texte(&b.mot_de_passe_chiffre)
            .map_err(|e| (format!("Essai impossible : {e}."), e.to_string()))?;
        let port = u16::try_from(b.port).map_err(|_| {
            (
                "Port IMAP invalide.".to_string(),
                "port invalide".to_string(),
            )
        })?;
        let mut s = imap::connecter(&b.serveur, port, &b.identifiant, &mdp, ctx.transport)
            .await
            .map_err(|e| gmflow_core::essai_boite::message_imap(&e))?;
        let dossiers = imap::dossiers_detail(&mut s)
            .await
            .map_err(|e| gmflow_core::essai_boite::message_imap(&e))?;
        imap::deconnecter(&mut s).await;
        Ok::<_, (String, String)>(dossiers)
    }
    .await;

    let quand =
        time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?;
    // `dossiers` : noms IMAP (à enregistrer tels quels) ; `dossiers_detail` : noms décodés et
    // attributs ; `envoyes` : dossier des envoyés repéré.
    let test = match &resultat {
        Ok(d) => {
            let noms: Vec<&str> = d.iter().map(|x| x.nom.as_str()).collect();
            json!({
                "quand": quand, "ok": true,
                "message": format!("Connexion réussie : {} dossiers trouvés.", d.len()),
                "dossiers": noms, "dossiers_detail": d,
                "envoyes": imap::dossier_envoyes(d).map(|x| x.nom.clone()),
            })
        }
        Err((message, detail)) => json!({
            "quand": quand, "ok": false, "message": message, "detail": detail,
            "dossiers": [], "dossiers_detail": [], "envoyes": null,
        }),
    };
    sqlx::query!(
        "update boite_mail set dernier_test = $2 where id = $1",
        boite_id,
        test
    )
    .execute(&ctx.pool)
    .await?;
    Ok(())
}

/// Test d'une boîte portail : connexion puis liste des magasins du compte, présentés comme des
/// dossiers (`nom` = code magasin à cocher, `affiche` = code · raison sociale · ville).
async fn tester_portail(
    ctx: &Contexte,
    boite_id: i64,
    identifiant: &str,
    mot_de_passe_chiffre: &[u8],
) -> anyhow::Result<()> {
    use gmflow_core::portail::easyrea::EasyRea;
    let resultat = async {
        let mdp = ctx
            .chiffreur
            .dechiffrer_texte(mot_de_passe_chiffre)
            .map_err(|e| e.to_string())?;
        let mut c = EasyRea::connecter(identifiant, &mdp)
            .await
            .map_err(|e| e.to_string())?;
        c.magasins().await.map_err(|e| e.to_string())
    }
    .await;
    let quand =
        time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?;
    let test = match &resultat {
        Ok(m) => {
            let detail: Vec<imap::Dossier> = m
                .iter()
                .map(|x| imap::Dossier {
                    nom: x.code.clone(),
                    affiche: format!("{} · {} · {}", x.code, x.nom, x.ville),
                    envoyes: false,
                    non_selectionnable: false,
                })
                .collect();
            let noms: Vec<&str> = m.iter().map(|x| x.code.as_str()).collect();
            json!({
                "quand": quand, "ok": true,
                "message": format!("Connexion réussie : {} magasin(s) sur ce compte.", m.len()),
                "dossiers": noms, "dossiers_detail": detail, "envoyes": null,
            })
        }
        Err(m) => json!({
            "quand": quand, "ok": false, "message": m, "detail": m,
            "dossiers": [], "dossiers_detail": [], "envoyes": null,
        }),
    };
    sqlx::query!(
        "update boite_mail set dernier_test = $2 where id = $1",
        boite_id,
        test
    )
    .execute(&ctx.pool)
    .await?;
    Ok(())
}

/// Essai demandé par l'assistant d'ajout ou la fiche d'une boîte (module `essai_boite`) :
/// IMAP (LOGIN, LIST, dossiers de réception et des envoyés) et/ou SMTP (connexion et
/// authentification, sans envoi). Le mot de passe est effacé de la demande à la fin.
pub async fn essayer(ctx: &Contexte, essai_id: uuid::Uuid) -> anyhow::Result<()> {
    use gmflow_core::essai_boite::{self, Essai, ResultatImap, ResultatSmtp};
    use gmflow_core::{expedition, parametre};

    let cle = essai_boite::cle(essai_id);
    let Some(v) = parametre::lire(&ctx.pool, &cle).await? else {
        return Ok(());
    };
    let mut essai: Essai = serde_json::from_value(v)?;
    if essai.etat != "en_cours" {
        return Ok(());
    }
    let mdp = match parametre::lire_secret(&ctx.pool, &cle).await? {
        Some(c) => ctx
            .chiffreur
            .dechiffrer_texte(&c)
            .map_err(|e| e.to_string()),
        None => Err("mot de passe absent".to_string()),
    };

    if let Some(p) = &essai.imap {
        essai.resultat_imap = Some(match &mdp {
            Err(m) => ResultatImap {
                ok: false,
                message: format!("Essai impossible : {m}."),
                detail: None,
                dossiers: Vec::new(),
                reception: None,
                envoyes: None,
            },
            Ok(mdp) => {
                let r = async {
                    let mut s =
                        imap::connecter(&p.serveur, p.port, &essai.identifiant, mdp, ctx.transport)
                            .await?;
                    let d = imap::dossiers_detail(&mut s).await;
                    imap::deconnecter(&mut s).await;
                    d
                }
                .await;
                match r {
                    Ok(dossiers) => {
                        let reception = dossiers
                            .iter()
                            .find(|d| d.nom.eq_ignore_ascii_case("INBOX"))
                            .map(|d| d.nom.clone());
                        let envoyes = imap::dossier_envoyes(&dossiers).map(|d| d.nom.clone());
                        ResultatImap {
                            ok: true,
                            message: format!(
                                "Connexion réussie : {} dossiers trouvés.",
                                dossiers.len()
                            ),
                            detail: None,
                            dossiers,
                            reception,
                            envoyes,
                        }
                    }
                    Err(e) => {
                        let (message, detail) = essai_boite::message_imap(&e);
                        ResultatImap {
                            ok: false,
                            message,
                            detail: Some(detail),
                            dossiers: Vec::new(),
                            reception: None,
                            envoyes: None,
                        }
                    }
                }
            }
        });
    }

    if let Some(p) = &essai.smtp {
        essai.resultat_smtp = Some(match &mdp {
            Err(m) => ResultatSmtp {
                ok: false,
                message: format!("Essai impossible : {m}."),
                detail: None,
            },
            Ok(mdp) => {
                let config = expedition::Expedition {
                    serveur: p.serveur.clone(),
                    port: p.port,
                    securite: p.securite.clone(),
                    identifiant: essai.identifiant.clone(),
                    adresse: essai.identifiant.clone(),
                    nom: None,
                };
                match expedition::tester_connexion(&config, Some(mdp)).await {
                    Ok(()) => ResultatSmtp {
                        ok: true,
                        message:
                            "Envoi des réponses possible : le serveur SMTP accepte la connexion."
                                .into(),
                        detail: None,
                    },
                    Err(e) => {
                        let (message, detail) = essai_boite::message_smtp(&e);
                        ResultatSmtp {
                            ok: false,
                            message,
                            detail: Some(detail),
                        }
                    }
                }
            }
        });
    }

    essai.etat = "termine".into();
    essai.termine_le = Some(
        time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339)?,
    );
    let mut tx = ctx.pool.begin().await?;
    parametre::ecrire(&mut *tx, &cle, &serde_json::to_value(&essai)?).await?;
    sqlx::query!(
        "update parametre set valeur_chiffree = null where cle = $1",
        cle
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
