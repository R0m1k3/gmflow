//! Détail tableur d'une facture. Certains fournisseurs envoient, avec ou après la facture PDF,
//! la même facture en Excel ou CSV (STOF, CMP). Ce tableur n'est pas une seconde facture : il
//! devient le « détail » du PDF.
//!
//! - Ses lignes (exactes) remplacent celles lues sur le PDF : comparaison aux BL, export Phénix
//!   d'une facture sans BL, contrôle de la somme des lignes contre le HT du PDF.
//! - Il est mis de côté (`etat = 'ignore'`, `detail_de` = la facture) : ni à contrôler, ni
//!   envoyé à Dext/Yooz. Le PDF reste la pièce officielle.
//! - Arrivé avant le PDF, le tableur est une facture jusqu'à l'arrivée du PDF ; s'il a déjà été
//!   validé ou envoyé, il le reste et le PDF devient son doublon (`depot::doublon_de`).
//! - Un tableur seul reste une facture ; un PDF seul aussi.
//!
//! Réglage par fournisseur (`fournisseur.factures_excel`) : null = automatique ;
//! `pdf_puis_excel` = la facture PDF attend son détail pour l'export Phénix ; `excel_seul` = le
//! tableur est toujours la facture (jamais de détail).

use serde_json::json;
use sqlx::PgPool;

/// Raison notée sur un tableur devenu le détail d'une facture.
fn message(numero: &str) -> String {
    format!("Détail Excel de la facture n° {numero} : ses lignes complètent la facture PDF")
}

/// Rattache un document lu à sa facture ou à son détail, et recopie les lignes du détail dans
/// la facture. Rend la facture PDF dont les lignes ont changé (à recontrôler et rapprocher),
/// ou rien.
pub async fn rattacher(pool: &PgPool, id: i64) -> anyhow::Result<Option<i64>> {
    let Some(d) = sqlx::query!(
        r#"select d.etat, d.type, d.voie, d.numero, d.fournisseur_id, d.detail_de,
                  f.factures_excel
           from document d left join fournisseur f on f.id = d.fournisseur_id
           where d.id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    if d.etat != "lu"
        || !matches!(d.r#type.as_deref(), Some("facture" | "avoir"))
        || d.fournisseur_id.is_none()
        || d.factures_excel.as_deref() == Some("excel_seul")
        || d.numero
            .as_deref()
            .is_none_or(|n| !n.chars().any(char::is_alphanumeric))
    {
        return Ok(None);
    }
    let facture = if d.voie.as_deref() == Some("tableur") {
        // Un tableur : la facture PDF au même numéro, s'il y en a une (la plus ancienne qui
        // n'est pas un doublon, même société). Un tableur déjà validé ou envoyé reste la facture.
        let pdf = sqlx::query_scalar!(
            r#"select o.id from document d, document o
               where d.id = $1 and o.id <> d.id and o.etat = 'lu'
                 and coalesce(o.voie, '') <> 'tableur'
                 and o.fournisseur_id = d.fournisseur_id and o.type = d.type
                 and regexp_replace(upper(o.numero), '[^[:alnum:]]', '', 'g')
                     = regexp_replace(upper(d.numero), '[^[:alnum:]]', '', 'g')
                 and coalesce(o.statut_depot, '') <> 'doublon'
                 and d.valide_le is null
                 and coalesce(d.statut_depot, '') not in ('en_envoi', 'depose', 'erreur')
                 and exists (select 1 from mail_boite_vue m1
                             join boite_mail b1 on b1.id = m1.boite_id
                             join mail_boite_vue m2 on m2.mail_id = o.mail_id
                             join boite_mail b2 on b2.id = m2.boite_id
                             where m1.mail_id = d.mail_id and b2.societe_id = b1.societe_id)
               order by (o.statut_depot in ('en_envoi', 'depose')) desc nulls last, o.id
               limit 1"#,
            id
        )
        .fetch_optional(pool)
        .await?;
        let Some(pdf) = pdf else {
            return Ok(None);
        };
        mettre_de_cote(pool, &[id], pdf, d.numero.as_deref().unwrap_or("")).await?;
        pdf
    } else {
        // Un PDF (ou une facture électronique) : les tableurs au même numéro pas encore validés
        // ni envoyés deviennent son détail.
        let tableurs = sqlx::query_scalar!(
            r#"select o.id from document d, document o
               where d.id = $1 and o.id <> d.id and o.etat = 'lu' and o.voie = 'tableur'
                 and o.fournisseur_id = d.fournisseur_id and o.type = d.type
                 and regexp_replace(upper(o.numero), '[^[:alnum:]]', '', 'g')
                     = regexp_replace(upper(d.numero), '[^[:alnum:]]', '', 'g')
                 and o.valide_le is null
                 and coalesce(o.statut_depot, '') not in ('en_envoi', 'depose', 'erreur')
                 and coalesce(d.statut_depot, '') <> 'doublon'
                 and exists (select 1 from mail_boite_vue m1
                             join boite_mail b1 on b1.id = m1.boite_id
                             join mail_boite_vue m2 on m2.mail_id = o.mail_id
                             join boite_mail b2 on b2.id = m2.boite_id
                             where m1.mail_id = d.mail_id and b2.societe_id = b1.societe_id)
               order by o.id"#,
            id
        )
        .fetch_all(pool)
        .await?;
        if !tableurs.is_empty() {
            mettre_de_cote(pool, &tableurs, id, d.numero.as_deref().unwrap_or("")).await?;
        }
        id
    };
    Ok(recopier_lignes(pool, facture).await?.then_some(facture))
}

/// Les tableurs deviennent le détail de `facture` : mis de côté, sans statut d'envoi. Leurs
/// liens automatiques tombent, et le PDF qu'ils rendaient doublon est réévalué.
async fn mettre_de_cote(
    pool: &PgPool,
    tableurs: &[i64],
    facture: i64,
    numero: &str,
) -> anyhow::Result<()> {
    sqlx::query!(
        "update document set etat = 'ignore', detail_de = $2, statut_depot = null,
                controles = '[]', message = $3
         where id = any($1)",
        tableurs,
        facture,
        message(numero)
    )
    .execute(pool)
    .await?;
    for t in tableurs {
        crate::rapprochement::recalculer(pool, *t).await?;
        crate::depot::liberer_doublons(pool, *t).await?;
    }
    Ok(())
}

/// Recopie dans la facture les lignes de son détail (celui qui en a le plus : le xlsx plutôt
/// que le csv vide). Rend vrai si la facture a un détail.
async fn recopier_lignes(pool: &PgPool, facture: i64) -> anyhow::Result<bool> {
    let source = sqlx::query_scalar!(
        r#"select t.id from document t
           where t.detail_de = $1 and t.etat = 'ignore'
           order by (select count(*) from ligne_document l where l.document_id = t.id) desc,
                    (t.voie = 'tableur') desc, t.id
           limit 1"#,
        facture
    )
    .fetch_optional(pool)
    .await?;
    let Some(source) = source else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    let lignes: i64 = sqlx::query_scalar!(
        r#"select count(*) as "n!" from ligne_document where document_id = $1"#,
        source
    )
    .fetch_one(&mut *tx)
    .await?;
    if lignes > 0 {
        sqlx::query!("delete from ligne_document where document_id = $1", facture)
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "insert into ligne_document (document_id, rang, reference, designation, quantite,
                    unite, prix_unitaire_ht, montant_ht, gencod, colis, pcb, remise_taux,
                    taux_tva, deee_ht, ecomob_ht, pv_conseille, ajustements, enfants)
             select $1, rang, reference, designation, quantite, unite, prix_unitaire_ht,
                    montant_ht, gencod, colis, pcb, remise_taux, taux_tva, deee_ht, ecomob_ht,
                    pv_conseille, ajustements, enfants
             from ligne_document where document_id = $2 order by rang",
            facture,
            source
        )
        .execute(&mut *tx)
        .await?;
        eco_a_l_unite(&mut tx, facture).await?;
        crate::rapprochement::completer_montants_lignes(&mut tx, facture).await?;
    }
    sqlx::query!(
        "update document set lignes_lues = lignes_lues or $3,
                confiance = (coalesce(confiance, '{}'::jsonb) - 'lignes_tronquees')
                            || jsonb_build_object('lignes_detail', $2::bigint)
         where id = $1",
        facture,
        source,
        lignes > 0
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Éco-participations du détail données pour la ligne entière (STOF : « TaxeEcoMob » = 1,20
/// pour 4 coussins à 0,30) : si la somme des lignes plus ces montants fait le HT de la facture
/// et que, prises par unité, elles ne le font pas, elles sont ramenées à l'unité (÷ quantité),
/// comme partout ailleurs (contrôle de la somme, trame Phénix). Trace `eco_par_ligne`.
async fn eco_a_l_unite(c: &mut sqlx::PgConnection, facture: i64) -> sqlx::Result<u64> {
    let r = sqlx::query(
        r#"with s as (
               select coalesce(sum(coalesce(montant_ht, quantite * prix_unitaire_ht)), 0) as m,
                      coalesce(sum(coalesce(deee_ht, 0) + coalesce(ecomob_ht, 0)), 0) as e_ligne,
                      coalesce(sum((coalesce(deee_ht, 0) + coalesce(ecomob_ht, 0))
                                   * coalesce(quantite, 0)), 0) as e_unite
               from ligne_document where document_id = $1),
           h as (
               select montant_ht as b, montant_ht - coalesce(annexes_ht, 0) as a
               from document where id = $1 and montant_ht is not null)
           update ligne_document l
              set deee_ht = round(l.deee_ht / l.quantite, 4),
                  ecomob_ht = round(l.ecomob_ht / l.quantite, 4),
                  ajustements = l.ajustements
                      || case when coalesce(l.deee_ht, 0) <> 0 then jsonb_build_array(
                             jsonb_build_object('regle', $2::text, 'champ', 'deee_ht',
                                 'avant', trim_scale(l.deee_ht)::text,
                                 'apres', trim_scale(round(l.deee_ht / l.quantite, 4))::text))
                         else '[]'::jsonb end
                      || case when coalesce(l.ecomob_ht, 0) <> 0 then jsonb_build_array(
                             jsonb_build_object('regle', $2::text, 'champ', 'ecomob_ht',
                                 'avant', trim_scale(l.ecomob_ht)::text,
                                 'apres', trim_scale(round(l.ecomob_ht / l.quantite, 4))::text))
                         else '[]'::jsonb end
             from s, h
            where l.document_id = $1 and l.quantite > 0
              and coalesce(l.deee_ht, 0) + coalesce(l.ecomob_ht, 0) <> 0
              and s.e_ligne > 0 and s.e_ligne <> s.e_unite
              and least(abs(s.m + s.e_ligne - h.a), abs(s.m + s.e_ligne - h.b)) <= 0.05
              and least(abs(s.m + s.e_unite - h.a), abs(s.m + s.e_unite - h.b)) > 0.05"#,
    )
    .bind(facture)
    .bind(crate::lecture::extraction::regle::ECO_PAR_LIGNE)
    .execute(c)
    .await?;
    Ok(r.rows_affected())
}

/// Facture PDF d'un fournisseur « PDF puis détail Excel » dont le détail n'est pas encore
/// arrivé : l'export Phénix l'attend.
pub async fn detail_attendu(pool: &PgPool, facture: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"select exists (
               select 1 from document d join fournisseur f on f.id = d.fournisseur_id
               where d.id = $1 and d.type = 'facture' and coalesce(d.voie, '') <> 'tableur'
                 and f.factures_excel = 'pdf_puis_excel'
                 and not exists (select 1 from document t where t.detail_de = d.id)) as "v!""#,
        facture
    )
    .fetch_one(pool)
    .await
}

/// Au démarrage du worker (une fois) : les tableurs déjà lus qui doublent une facture PDF en
/// deviennent le détail. Rend les factures dont les lignes ont changé.
pub async fn rattacher_existants(pool: &PgPool) -> anyhow::Result<Vec<i64>> {
    const CLE: &str = "detail_tableur_repris";
    if crate::parametre::lire(pool, CLE).await?.is_some() {
        return Ok(Vec::new());
    }
    let tableurs = sqlx::query_scalar!(
        "select id from document
         where etat = 'lu' and voie = 'tableur' and type in ('facture', 'avoir')
           and valide_le is null
           and coalesce(statut_depot, '') not in ('en_envoi', 'depose', 'erreur')
         order by id"
    )
    .fetch_all(pool)
    .await?;
    let mut factures = Vec::new();
    for t in tableurs {
        if let Some(f) = rattacher(pool, t).await? {
            factures.push(f);
        }
    }
    factures.sort_unstable();
    factures.dedup();
    crate::parametre::ecrire(pool, CLE, &json!(1)).await?;
    Ok(factures)
}
