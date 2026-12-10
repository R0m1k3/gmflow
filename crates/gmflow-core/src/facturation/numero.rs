//! Numérotation des factures : `FA{AA}{MM}-{NNNN}`.
//!
//! AA et MM viennent de la date de la facture, NNNN est le compteur de la société pour l'année de
//! cette date : il repart à 0001 le 1er janvier. Les avoirs prennent leur numéro dans la même suite
//! (préfixe `AV` : `AV2612-0041`). Le numéro n'est attribué qu'à l'émission, dans la transaction
//! qui fige la facture : si elle échoue, le compteur revient en arrière, donc ni trou ni doublon.

use sqlx::{Postgres, Transaction};
use time::Date;

use super::base::ErreurFacturation;

/// `FA2612-0040` : préfixe, année sur deux chiffres, mois, rang sur quatre chiffres au moins.
pub fn formater(prefixe: &str, date: Date, rang: i32) -> String {
    format!(
        "{prefixe}{:02}{:02}-{rang:04}",
        date.year().rem_euclid(100),
        u8::from(date.month())
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribue {
    pub numero: String,
    pub annee: i32,
    pub rang: i32,
}

/// Attribue le numéro suivant de la société. À appeler dans la transaction d'émission : l'upsert
/// verrouille la ligne du compteur jusqu'à la fin de la transaction, les émissions simultanées de
/// la même société s'enchaînent.
pub async fn attribuer(
    tx: &mut Transaction<'_, Postgres>,
    societe_id: i64,
    date: Date,
    avoir: bool,
) -> Result<Attribue, ErreurFacturation> {
    let societe = sqlx::query!(
        "select prefixe_facture, prefixe_avoir,
                exists(select 1 from compteur_facture where societe_id = $1) as \"reglee!\"
         from societe where id = $1",
        societe_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    // Sans compteur réglé, la suite repartirait de 0001 et recouperait celle de Dolibarr.
    if !societe.reglee {
        return Err(ErreurFacturation::CompteurAbsent);
    }
    let annee = date.year();
    let rang = sqlx::query_scalar!(
        "insert into compteur_facture (societe_id, annee, dernier) values ($1, $2, 1)
         on conflict (societe_id, annee) do update set dernier = compteur_facture.dernier + 1
         returning dernier",
        societe_id,
        annee
    )
    .fetch_one(&mut **tx)
    .await?;
    let prefixe = if avoir {
        &societe.prefixe_avoir
    } else {
        &societe.prefixe_facture
    };
    Ok(Attribue {
        numero: formater(prefixe, date, rang),
        annee,
        rang,
    })
}

/// Règle le dernier numéro attribué d'une année (reprise de la suite de Dolibarr). Refusé s'il
/// repasse sous un numéro déjà émis par GMFlow.
pub async fn regler_dernier(
    pool: &sqlx::PgPool,
    societe_id: i64,
    annee: i32,
    dernier: i32,
) -> Result<(), ErreurFacturation> {
    if !(0..=9999).contains(&dernier) {
        return Err(ErreurFacturation::Donnees(
            "dernier numéro : entre 0 et 9999".into(),
        ));
    }
    if !(2000..=2999).contains(&annee) {
        return Err(ErreurFacturation::Donnees("année invalide".into()));
    }
    let mut tx = pool.begin().await?;
    sqlx::query_scalar!(
        "select id from societe where id = $1 for update",
        societe_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    // Ligne du compteur créée si besoin, puis verrouillée : plus d'émission en cours pour elle.
    sqlx::query!(
        "insert into compteur_facture (societe_id, annee, dernier) values ($1, $2, 0)
         on conflict do nothing",
        societe_id,
        annee
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query_scalar!(
        "select dernier from compteur_facture where societe_id = $1 and annee = $2 for update",
        societe_id,
        annee
    )
    .fetch_one(&mut *tx)
    .await?;
    let emis = sqlx::query_scalar!(
        "select max(numero_seq) from facture_emise where societe_id = $1 and annee_seq = $2",
        societe_id,
        annee
    )
    .fetch_one(&mut *tx)
    .await?
    .unwrap_or(0);
    if dernier < emis {
        return Err(ErreurFacturation::Donnees(format!(
            "GMFlow a déjà émis jusqu'au rang {emis} pour {annee} : le dernier numéro ne peut pas être plus bas"
        )));
    }
    sqlx::query!(
        "update compteur_facture set dernier = $3 where societe_id = $1 and annee = $2",
        societe_id,
        annee,
        dernier
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn format_du_numero() {
        assert_eq!(formater("FA", date!(2026 - 12 - 01), 40), "FA2612-0040");
        assert_eq!(formater("FA", date!(2027 - 01 - 05), 1), "FA2701-0001");
        assert_eq!(formater("AV", date!(2026 - 03 - 31), 12345), "AV2603-12345");
    }
}
