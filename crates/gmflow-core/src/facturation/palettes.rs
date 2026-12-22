//! Palettes rachetées par BMB : deux prix (Europe, perdue) et une facture par enlèvement.
//!
//! Le nombre de palettes est compté au magasin et saisi à la main. La facture est ordinaire : TVA
//! 20 %, livraison de marchandises, payable à réception ; l'émission et l'envoi sont ceux du module.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use time::Date;

use crate::journal;
use crate::montant::{self, Decimal, dec};
#[cfg(feature = "ts")]
use crate::vocabulaire as v;

use super::base::{self, EntreeFacture, EntreeLigne, ErreurFacturation};

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

const TAUX_TVA: Decimal = dec!(20);
/// Garde-fou de saisie : un camion emporte quelques centaines de palettes.
const NOMBRE_MAX: i32 = 9_999;
/// Désignations des lignes. Le code en tête sert à relire les quantités d'une facture.
const EUROPE: &str = "PALEURO - Palette Europe";
const PERDUE: &str = "PALPERD - Palette perdue";

/// Prix HT d'une palette ; vide = pas encore réglé.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct TarifsPalettes {
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub europe: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub perdue: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EntreeTarifsPalettes {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub europe: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub perdue: Decimal,
}

/// Le client BMB (fiche de Facturation > Clients).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ClientPalettes {
    pub id: i64,
    pub raison_sociale: String,
    pub courriels: Vec<String>,
}

/// Une facture (ou un avoir) de palettes, avec les quantités de ses lignes.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FacturePalettes {
    pub id: i64,
    #[cfg_attr(feature = "ts", ts(as = "v::TypeFactureEmise"))]
    pub r#type: String,
    #[cfg_attr(feature = "ts", ts(as = "v::StatutFactureEmise"))]
    pub statut: String,
    pub numero: Option<String>,
    pub societe: String,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub date_facture: Date,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_enlevement: Option<Date>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub europe: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub perdue: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ttc: Decimal,
}

/// Tout l'écran « Palettes BMB ».
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EcranPalettes {
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub aujourdhui: Date,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux_tva: Decimal,
    /// Vide : la fiche du client BMB reste à créer.
    pub client: Option<ClientPalettes>,
    pub tarifs: TarifsPalettes,
    pub factures: Vec<FacturePalettes>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EntreeEnlevement {
    pub societe_id: i64,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub date_enlevement: Date,
    pub europe: i32,
    pub perdue: i32,
}

pub async fn tarifs(pool: &PgPool) -> Result<TarifsPalettes, ErreurFacturation> {
    let mut t = TarifsPalettes::default();
    for r in sqlx::query!(r#"select type as "type", prix_ht from tarif_palette"#)
        .fetch_all(pool)
        .await?
    {
        match r.r#type.as_str() {
            "europe" => t.europe = Some(r.prix_ht),
            _ => t.perdue = Some(r.prix_ht),
        }
    }
    Ok(t)
}

pub async fn enregistrer_tarifs(
    pool: &PgPool,
    par: i64,
    e: EntreeTarifsPalettes,
) -> Result<TarifsPalettes, ErreurFacturation> {
    let mut tx = pool.begin().await?;
    for (genre, prix) in [("europe", e.europe), ("perdue", e.perdue)] {
        let prix = montant::prix(prix)
            .filter(|p| *p > Decimal::ZERO)
            .ok_or_else(|| {
                ErreurFacturation::Donnees(format!("palette {genre} : prix HT positif attendu"))
            })?;
        sqlx::query!(
            "insert into tarif_palette (type, prix_ht) values ($1, $2)
             on conflict (type) do update set prix_ht = excluded.prix_ht, modifie_le = now()",
            genre,
            prix
        )
        .execute(&mut *tx)
        .await?;
    }
    journal::ecrire(
        &mut *tx,
        Some(par),
        "tarif_palette_enregistre",
        "tarif_palette",
        None,
        json!({"europe": e.europe, "perdue": e.perdue}),
    )
    .await?;
    tx.commit().await?;
    tarifs(pool).await
}

/// Le client BMB : la fiche active dont le nom commence par « BMB » (comme TTM pour ses appels).
async fn client(pool: &PgPool) -> Result<Option<ClientPalettes>, ErreurFacturation> {
    Ok(sqlx::query_as!(
        ClientPalettes,
        "select id, raison_sociale, courriels from client_facture
         where not archive and raison_sociale ~* '^\\s*BMB\\M' order by id limit 1"
    )
    .fetch_optional(pool)
    .await?)
}

async fn aujourdhui(pool: &PgPool) -> Result<Date, ErreurFacturation> {
    Ok(
        sqlx::query_scalar!(r#"select (now() at time zone 'Europe/Paris')::date as "d!""#)
            .fetch_one(pool)
            .await?,
    )
}

pub async fn ecran(
    pool: &PgPool,
    societe_id: Option<i64>,
) -> Result<EcranPalettes, ErreurFacturation> {
    let factures = sqlx::query_as!(
        FacturePalettes,
        r#"select f.id, f.type as "type", f.statut, f.numero, s.raison_sociale as societe,
                  f.date_facture, f.periode_debut as date_enlevement, f.total_ttc,
                  coalesce(sum(l.quantite) filter (where l.designation like 'PALEURO%'), 0) as "europe!",
                  coalesce(sum(l.quantite) filter (where l.designation like 'PALPERD%'), 0) as "perdue!"
           from facture_emise f
           join societe s on s.id = f.societe_id
           left join facture_emise_ligne l on l.facture_id = f.id
           where f.nature = 'palettes' and ($1::bigint is null or f.societe_id = $1)
           group by f.id, s.raison_sociale
           order by f.date_facture desc, f.id desc
           limit 200"#,
        societe_id
    )
    .fetch_all(pool)
    .await?;
    Ok(EcranPalettes {
        aujourdhui: aujourdhui(pool).await?,
        taux_tva: TAUX_TVA,
        client: client(pool).await?,
        tarifs: tarifs(pool).await?,
        factures,
    })
}

/// Crée le brouillon d'un enlèvement, une ligne par type de palette compté. Daté du jour : on ne
/// date pas une facture dans le passé, la date d'enlèvement est imprimée sur les lignes.
pub async fn creer_facture(
    pool: &PgPool,
    par: i64,
    e: EntreeEnlevement,
) -> Result<i64, ErreurFacturation> {
    let refus = |m: &str| ErreurFacturation::Donnees(m.to_string());
    if !(0..=NOMBRE_MAX).contains(&e.europe) || !(0..=NOMBRE_MAX).contains(&e.perdue) {
        return Err(refus("nombre de palettes : entre 0 et 9 999"));
    }
    if e.europe == 0 && e.perdue == 0 {
        return Err(refus("indiquez au moins une palette"));
    }
    let jour = aujourdhui(pool).await?;
    if e.date_enlevement > jour {
        return Err(refus("la date d'enlèvement est dans le futur"));
    }
    let client = client(pool).await?.ok_or_else(|| {
        refus("client BMB introuvable : créez sa fiche dans Facturation > Clients")
    })?;
    let tarifs = tarifs(pool).await?;
    let detail = format!("Enlèvement du {}", super::envoi::date_fr(e.date_enlevement));
    let mut lignes = Vec::new();
    for (designation, nombre, prix) in [
        (EUROPE, e.europe, tarifs.europe),
        (PERDUE, e.perdue, tarifs.perdue),
    ] {
        if nombre == 0 {
            continue;
        }
        lignes.push(EntreeLigne {
            designation: designation.into(),
            detail: Some(detail.clone()),
            quantite: nombre.into(),
            unite: None,
            prix_unitaire_ht: prix
                .ok_or_else(|| refus("prix des palettes à régler (Réglages > Facturation)"))?,
            taux_tva: TAUX_TVA,
        });
    }
    base::creer_brouillon(
        pool,
        par,
        EntreeFacture {
            societe_id: e.societe_id,
            client_id: client.id,
            nature: Some("palettes".into()),
            categorie: Some("livraison".into()),
            date_facture: jour,
            date_echeance: Some(jour),
            conditions: Some("À réception".into()),
            periode_debut: Some(e.date_enlevement),
            periode_fin: Some(e.date_enlevement),
            autoliquidation: false,
            mentions: None,
            lignes,
        },
    )
    .await
}
