//! Relève d'une boîte portail (EasyRé@) : pour chaque magasin coché (`dossiers`), les pièces
//! récentes du portail ; chaque pièce pas encore vue est téléchargée et entre comme un mail reçu
//! avec la pièce jointe (Message-ID propre à la pièce). Ces mails sont rangés « document seul »
//! d'office : ni tri par Claude, ni réponse.

use gmflow_core::imap::ErreurImap;
use gmflow_core::portail::easyrea::EasyRea;
use gmflow_core::portail::{self, ErreurPortail};
use gmflow_core::{eml, stockage};

use crate::Contexte;
use crate::releve::{Bilan, Boite};

/// Après la première relève d'un magasin : pièces des 60 derniers jours.
const FENETRE_JOURS: i64 = 60;

fn erreur(e: ErreurPortail) -> ErreurImap {
    match e {
        ErreurPortail::Refus(m) => ErreurImap::RefusAuth(m),
        ErreurPortail::Autre(m) => ErreurImap::Autre(m),
    }
}

fn base(e: impl std::fmt::Display) -> ErreurImap {
    ErreurImap::Autre(format!("base : {e}"))
}

/// Premier jour du mois courant moins `mois` mois, jamais avant `depuis`.
pub fn debut_reprise(aujourd_hui: time::Date, mois: i32, depuis: Option<time::Date>) -> time::Date {
    let total = aujourd_hui.year() * 12 + (aujourd_hui.month() as i32 - 1) - mois.max(0);
    let (annee, m) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let mois_t = time::Month::try_from(m as u8).expect("mois valide");
    let d = time::Date::from_calendar_date(annee, mois_t, 1).expect("date valide");
    depuis.map_or(d, |r| r.max(d))
}

pub(crate) async fn relever(
    ctx: &Contexte,
    boite: &Boite,
    bilan: &mut Bilan,
) -> Result<(), ErreurImap> {
    let nom_portail = boite.portail.as_deref().unwrap_or_default();
    if nom_portail != "easyrea" {
        return Err(ErreurImap::Autre(format!(
            "portail inconnu : {nom_portail}"
        )));
    }
    let mdp = ctx
        .chiffreur
        .dechiffrer_texte(&boite.mot_de_passe_chiffre)
        .map_err(|e| ErreurImap::Autre(e.to_string()))?;
    let mut c = EasyRea::connecter(&boite.identifiant, &mdp)
        .await
        .map_err(erreur)?;
    let magasins = c.magasins().await.map_err(erreur)?;
    let aujourd_hui = time::OffsetDateTime::now_utc().date();

    let mut erreurs = Vec::new();
    for magasin in &boite.dossiers {
        if !magasins.iter().any(|m| &m.code == magasin) {
            erreurs.push(format!("magasin {magasin} absent du compte EasyRé@"));
            continue;
        }
        // Jour de la première relève du magasin : la période de reprise choisie compte depuis lui,
        // et les relèves suivantes (60 derniers jours) ne remontent jamais avant.
        let premiere = sqlx::query_scalar!(
            "select min(vu_le) from mail_boite where boite_id = $1 and dossier = $2",
            boite.id,
            magasin
        )
        .fetch_one(&ctx.pool)
        .await
        .map_err(base)?;
        let plancher = debut_reprise(
            premiere.map_or(aujourd_hui, |t| t.date()),
            boite.reprise_mois,
            boite.reprise_depuis,
        );
        let depuis = if premiere.is_some() {
            (aujourd_hui - time::Duration::days(FENETRE_JOURS)).max(plancher)
        } else {
            plancher
        };
        let pieces = match c.pieces(magasin, depuis).await {
            Ok(v) => v,
            Err(e) => {
                erreurs.push(format!("{magasin} : {e}"));
                continue;
            }
        };
        for p in &pieces {
            if let Err(e) = une_piece(ctx, &mut c, boite, nom_portail, p, bilan).await {
                if matches!(e, ErreurImap::Autre(ref m) if m.starts_with("base")) {
                    return Err(e);
                }
                erreurs.push(format!("{} {} : {e}", p.genre.libelle(), p.numero));
            }
        }
    }
    if bilan.nouveaux_mails > 0 {
        crate::lecture::pompe_apres_releve(&ctx.pool).await;
    }
    if erreurs.is_empty() {
        Ok(())
    } else {
        Err(ErreurImap::Autre(erreurs.join(" ; ")))
    }
}

async fn une_piece(
    ctx: &Contexte,
    c: &mut EasyRea,
    boite: &Boite,
    nom_portail: &str,
    p: &portail::PiecePortail,
    bilan: &mut Bilan,
) -> Result<(), ErreurImap> {
    let mid = portail::message_id(nom_portail, p);
    let mid_court = mid
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_string();
    let existant = sqlx::query_scalar!(
        "select id from mail where message_id = $1 order by id limit 1",
        mid_court
    )
    .fetch_optional(&ctx.pool)
    .await
    .map_err(base)?;
    if let Some(mail_id) = existant {
        // Déjà relevée (par cette boîte ou une autre du même compte).
        rattacher(&ctx.pool, mail_id, boite.id, &p.magasin).await?;
        return Ok(());
    }
    crate::releve::prolonger_bail(&ctx.pool, boite.id)
        .await
        .map_err(base)?;
    let Some(contenu) = c.telecharger(p).await.map_err(erreur)? else {
        return Ok(());
    };
    bilan.messages_lus += 1;
    let brut = portail::eml(nom_portail, "JJA", p, contenu);
    let racine = ctx.config.fichiers.clone();
    let (chemin, sha, brut) = tokio::task::spawn_blocking(move || {
        stockage::ecrire_eml(&racine, &brut).map(|(c, s)| (c, s, brut))
    })
    .await
    .map_err(base)?
    .map_err(base)?;
    let d = eml::decouper(&brut).unwrap_or_else(|_| crate::releve::decoupe_de_secours(&brut));
    let mut tx = ctx.pool.begin().await.map_err(base)?;
    let (mail_id, nouveau) =
        crate::releve::inserer_mail(&mut tx, &d, &chemin, &sha, brut.len() as i64)
            .await
            .map_err(base)?;
    if nouveau {
        sqlx::query!(
            "update mail set categorie = 'document_seul', categorie_par = 'regle',
                 tri_etat = 'trie', trie_le = now()
             where id = $1",
            mail_id
        )
        .execute(&mut *tx)
        .await
        .map_err(base)?;
        bilan.nouveaux_mails += 1;
    }
    rattacher(&mut *tx, mail_id, boite.id, &p.magasin).await?;
    tx.commit().await.map_err(base)?;
    Ok(())
}

async fn rattacher(
    ex: impl sqlx::PgExecutor<'_>,
    mail_id: i64,
    boite_id: i64,
    magasin: &str,
) -> Result<(), ErreurImap> {
    sqlx::query!(
        "insert into mail_boite (mail_id, boite_id, dossier)
         select $1, $2, $3
         where not exists (select 1 from mail_boite where mail_id = $1 and boite_id = $2 and dossier = $3)",
        mail_id,
        boite_id,
        magasin
    )
    .execute(ex)
    .await
    .map_err(base)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn reprise_au_premier_du_mois() {
        assert_eq!(
            debut_reprise(date!(2026 - 12 - 01), 0, None),
            date!(2026 - 12 - 01)
        );
        assert_eq!(
            debut_reprise(date!(2026 - 12 - 15), 0, None),
            date!(2026 - 12 - 01)
        );
        assert_eq!(
            debut_reprise(date!(2026 - 01 - 15), 2, None),
            date!(2025 - 11 - 01)
        );
        assert_eq!(
            debut_reprise(date!(2026 - 12 - 15), 3, Some(date!(2026 - 11 - 20))),
            date!(2026 - 11 - 20)
        );
    }
}
