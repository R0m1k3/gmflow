//! Un même bon de livraison reçu en plusieurs exemplaires (JJA : le tableur du portail, le
//! tableur de la notification, le PDF du transporteur) : un seul est gardé, les autres sont
//! écartés comme doubles, avec leur état d'avant (« Remettre à contrôler » les rend).
//!
//! Doubles = BL lus du même fournisseur (ou du même groupe), de la même société, au même n°
//! (`rapprochement::meme_bl` : « AM2600088812 » = « AM2600088812-0215999 »). Gardé, dans
//! l'ordre : celui qu'un humain a validé, celui qui est lié à une facture, celui dont le
//! total HT est imprimé, celui qui a le plus de lignes chiffrées, le plus ancien. Un exemplaire
//! validé, lié ou corrigé à la main n'est jamais écarté.

use serde_json::json;
use sqlx::{PgPool, Row};

use crate::{journal, rapprochement};

struct Exemplaire {
    id: i64,
    numero: String,
    valide: bool,
    lie: bool,
    ht_imprime: bool,
    chiffrees: i64,
    corrige: bool,
}

impl Exemplaire {
    fn rang(&self) -> (bool, bool, bool, i64, i64) {
        (
            self.valide,
            self.lie,
            self.ht_imprime,
            self.chiffrees,
            -self.id,
        )
    }
}

/// Range le BL `document_id` avec ses doubles. Rend les pièces écartées (lui-même, ou les
/// autres exemplaires quand c'est lui qu'on garde).
pub async fn ranger(pool: &PgPool, document_id: i64) -> anyhow::Result<Vec<i64>> {
    let Some(d) = sqlx::query(
        "select d.numero, coalesce(f.groupe_id, f.id) as famille
         from document d join fournisseur f on f.id = d.fournisseur_id
         where d.id = $1 and d.type = 'bl' and d.etat = 'lu' and d.numero is not null",
    )
    .bind(document_id)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(Vec::new());
    };
    let (numero, famille): (String, i64) = (d.get("numero"), d.get("famille"));
    let rangs = sqlx::query(
        "select o.id, o.numero, o.verifie_le is not null as valide,
                exists (select 1 from rapprochement r where r.bl_id = o.id and not r.rejete) as lie,
                (o.montant_ht is not null
                 and not coalesce(o.confiance->'montants_calcules' ? 'ht', false)) as ht_imprime,
                (select count(*) from ligne_document l
                  where l.document_id = o.id and coalesce(l.prix_unitaire_ht, 0) > 0) as chiffrees,
                exists (select 1 from ligne_document l
                         where l.document_id = o.id and l.corrigee_le is not null) as corrige
         from document o join fournisseur f on f.id = o.fournisseur_id
         where o.type = 'bl' and o.etat = 'lu' and o.numero is not null
           and coalesce(f.groupe_id, f.id) = $1
         order by o.id",
    )
    .bind(famille)
    .fetch_all(pool)
    .await?;
    let mut exemplaires = Vec::new();
    for r in rangs {
        let e = Exemplaire {
            id: r.get("id"),
            numero: r.get("numero"),
            valide: r.get("valide"),
            lie: r.get("lie"),
            ht_imprime: r.get("ht_imprime"),
            chiffrees: r.get("chiffrees"),
            corrige: r.get("corrige"),
        };
        if e.id == document_id
            || (rapprochement::meme_bl(&numero, &e.numero)
                && rapprochement::meme_societe(pool, document_id, e.id).await?)
        {
            exemplaires.push(e);
        }
    }
    if exemplaires.len() < 2 {
        return Ok(Vec::new());
    }
    let garde = exemplaires
        .iter()
        .max_by_key(|e| e.rang())
        .map(|e| (e.id, e.numero.clone()))
        .expect("au moins deux exemplaires");
    let mut ecartes = Vec::new();
    for e in exemplaires
        .iter()
        .filter(|e| e.id != garde.0 && !e.valide && !e.lie && !e.corrige)
    {
        let texte = format!(
            "double du bon de livraison n° {} déjà reçu (autre fichier de la même livraison)",
            garde.1
        );
        let mut tx = pool.begin().await?;
        let fait = sqlx::query(
            "update document d set
                 ecartement = jsonb_build_object(
                     'le', now(), 'par', null, 'par_nom', 'GMFlow', 'motif', 'doublon',
                     'texte', $2::text, 'double_de', $3::bigint,
                     'avant', jsonb_build_object('etat', d.etat, 'statut_depot', d.statut_depot,
                                                 'controles', d.controles, 'verifie_le', d.verifie_le,
                                                 'verifie_par', d.verifie_par)),
                 etat = 'ignore', verifie_le = now(), verifie_par = null, statut_depot = null,
                 controles = '[]'
             where d.id = $1 and d.etat = 'lu' and d.verifie_le is null",
        )
        .bind(e.id)
        .bind(&texte)
        .bind(garde.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if fait == 1 {
            journal::ecrire(
                &mut *tx,
                None,
                "double_bl_ecarte",
                "document",
                Some(e.id.to_string()),
                json!({ "garde": garde.0, "numero": e.numero, "numero_garde": garde.1 }),
            )
            .await?;
            ecartes.push(e.id);
        }
        tx.commit().await?;
    }
    Ok(ecartes)
}

/// Rattrapage au démarrage du worker : range les BL déjà lus avant cette règle. Rend le
/// nombre de pièces écartées.
pub async fn ranger_tout(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select id from document
         where type = 'bl' and etat = 'lu' and numero is not null and fournisseur_id is not null
         order by id",
    )
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for id in ids {
        n += ranger(pool, id).await?.len();
    }
    Ok(n)
}
