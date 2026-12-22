//! Factures émises en base : brouillon, émission, avoir, journal, PDF.
//!
//! Cycle : `brouillon` (modifiable, sans numéro) → `emise` (numéro, PDF et XML figés) → `envoyee`
//! → `payee` (lot 3), ou `annulee` quand un avoir couvre toute la facture. Une facture émise ne se
//! modifie plus (l'API refuse, un déclencheur de la base aussi) : l'erreur se corrige par un avoir.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use time::Date;

use crate::journal;
use crate::montant::{self, Decimal};
#[cfg(feature = "ts")]
use crate::vocabulaire as v;

use super::calcul;
use super::modele::{Categorie, FactureAImprimer, LigneFacture, Partie};
use super::{numero, pdf};

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

#[derive(Debug, thiserror::Error)]
pub enum ErreurFacturation {
    #[error("{0}")]
    Donnees(String),
    #[error("introuvable")]
    Absente,
    /// La facture n'est pas dans l'état attendu (déjà émise, pas encore émise...).
    #[error("{0}")]
    Etat(String),
    /// La société n'a pas de dernier numéro réglé (suite de Dolibarr à reprendre).
    #[error(
        "le dernier numéro de facture de cette société n'est pas réglé (Réglages > Facturation) : GMFlow reprend la suite de Dolibarr"
    )]
    CompteurAbsent,
    #[error(transparent)]
    Interne(#[from] anyhow::Error),
}

impl From<sqlx::Error> for ErreurFacturation {
    fn from(e: sqlx::Error) -> Self {
        if let Some(db) = e.as_database_error() {
            if db.is_foreign_key_violation() {
                return Self::Donnees("société, client ou facture inconnus".into());
            }
            if db.is_check_violation() {
                return Self::Etat(db.message().to_string());
            }
        }
        Self::Interne(e.into())
    }
}

pub const NATURES: [&str; 4] = ["libre", "rtmp", "rachat", "palettes"];
pub const CATEGORIES: [&str; 3] = ["service", "livraison", "mixte"];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EntreeLigne {
    pub designation: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub quantite: Decimal,
    #[serde(default)]
    pub unite: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub prix_unitaire_ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux_tva: Decimal,
}

/// Corps d'un brouillon (création et modification : le brouillon est remplacé en entier).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct EntreeFacture {
    pub societe_id: i64,
    pub client_id: i64,
    /// `libre` (défaut), `rtmp`, `rachat` ou `palettes`.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<v::NatureFacture>"))]
    pub nature: Option<String>,
    /// `service` (défaut), `livraison` ou `mixte`.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<v::CategorieOperation>"))]
    pub categorie: Option<String>,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub date_facture: Date,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_echeance: Option<Date>,
    #[serde(default)]
    pub conditions: Option<String>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_debut: Option<Date>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_fin: Option<Date>,
    /// Autoliquidation de la TVA (art. 283-2 sexies du CGI) : toutes les lignes à 0 %.
    #[serde(default)]
    pub autoliquidation: bool,
    #[serde(default)]
    pub mentions: Option<String>,
    #[serde(default)]
    pub lignes: Vec<EntreeLigne>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "LigneFactureEmise")
)]
pub struct LigneFiche {
    pub id: i64,
    pub rang: i32,
    pub designation: String,
    pub detail: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub quantite: Decimal,
    pub unite: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub prix_unitaire_ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux_tva: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ht: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "TotalTauxFacture")
)]
pub struct TotalTauxFiche {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub base_ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tva: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "JournalFactureEmise")
)]
pub struct JournalFiche {
    pub id: i64,
    pub action: String,
    pub par: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub le: time::OffsetDateTime,
    /// Détail libre de l'action (numéro attribué, empreintes, motif...).
    #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
    pub detail: Value,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "AvoirDeFacture")
)]
pub struct AvoirLie {
    pub id: i64,
    pub numero: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "v::StatutFactureEmise"))]
    pub statut: String,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "FicheFactureEmise")
)]
pub struct Fiche {
    pub id: i64,
    pub societe_id: i64,
    pub societe: String,
    pub client_id: i64,
    pub client: String,
    #[cfg_attr(feature = "ts", ts(as = "v::TypeFactureEmise"))]
    pub r#type: String,
    #[cfg_attr(feature = "ts", ts(as = "v::NatureFacture"))]
    pub nature: String,
    #[cfg_attr(feature = "ts", ts(as = "v::StatutFactureEmise"))]
    pub statut: String,
    pub numero: Option<String>,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub date_facture: Date,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_echeance: Option<Date>,
    pub conditions: String,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_debut: Option<Date>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_fin: Option<Date>,
    #[cfg_attr(feature = "ts", ts(as = "v::CategorieOperation"))]
    pub categorie: String,
    pub autoliquidation: bool,
    pub mentions: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_tva: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ttc: Decimal,
    pub par_taux: Vec<TotalTauxFiche>,
    pub avoir_de: Option<i64>,
    pub avoir_de_numero: Option<String>,
    pub avoirs: Vec<AvoirLie>,
    pub pdf_sha256: Option<String>,
    pub xml_sha256: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub emise_le: Option<time::OffsetDateTime>,
    pub emise_par: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub cree_le: time::OffsetDateTime,
    /// Modifiable : brouillon seulement.
    pub modifiable: bool,
    pub lignes: Vec<LigneFiche>,
    pub journal: Vec<JournalFiche>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ResumeFactureEmise")
)]
pub struct Resume {
    pub id: i64,
    pub societe_id: i64,
    pub societe: String,
    pub client_id: i64,
    pub client: String,
    #[cfg_attr(feature = "ts", ts(as = "v::TypeFactureEmise"))]
    pub r#type: String,
    #[cfg_attr(feature = "ts", ts(as = "v::NatureFacture"))]
    pub nature: String,
    #[cfg_attr(feature = "ts", ts(as = "v::StatutFactureEmise"))]
    pub statut: String,
    pub numero: Option<String>,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub date_facture: Date,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ttc: Decimal,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Filtres {
    pub societe_id: Option<i64>,
    pub client_id: Option<i64>,
    pub statut: Option<String>,
    pub nature: Option<String>,
    pub r#type: Option<String>,
    /// `AAAA-MM` : mois de la date de facture.
    pub mois: Option<String>,
}

fn nettoyer(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Entrée contrôlée et arrondie à la précision des colonnes.
pub(super) fn valider(mut e: EntreeFacture) -> Result<EntreeFacture, ErreurFacturation> {
    let d = |m: &str| ErreurFacturation::Donnees(m.to_string());
    e.nature = Some(nettoyer(e.nature).unwrap_or_else(|| "libre".into()));
    e.categorie = Some(nettoyer(e.categorie).unwrap_or_else(|| "service".into()));
    if !NATURES.contains(&e.nature.as_deref().unwrap_or_default()) {
        return Err(d("nature : libre, rtmp, rachat ou palettes"));
    }
    if !CATEGORIES.contains(&e.categorie.as_deref().unwrap_or_default()) {
        return Err(d("catégorie d'opérations : service, livraison ou mixte"));
    }
    if e.date_echeance.is_some_and(|x| x < e.date_facture) {
        return Err(d("l'échéance ne peut pas précéder la date de facture"));
    }
    if let (Some(a), Some(b)) = (e.periode_debut, e.periode_fin)
        && b < a
    {
        return Err(d("la fin de période précède son début"));
    }
    e.conditions = nettoyer(e.conditions);
    e.mentions = nettoyer(e.mentions);
    if e.lignes.len() > 200 {
        return Err(d("200 lignes au plus"));
    }
    for (i, l) in e.lignes.iter_mut().enumerate() {
        let n = i + 1;
        l.designation = l.designation.trim().to_string();
        if l.designation.is_empty() {
            return Err(ErreurFacturation::Donnees(format!(
                "ligne {n} : désignation obligatoire"
            )));
        }
        l.detail = nettoyer(l.detail.take());
        l.unite = nettoyer(l.unite.take());
        let hors = |c: &str| ErreurFacturation::Donnees(format!("ligne {n} : {c} hors limites"));
        l.quantite = montant::quantite(l.quantite).ok_or_else(|| hors("quantité"))?;
        l.prix_unitaire_ht = montant::prix(l.prix_unitaire_ht).ok_or_else(|| hors("prix"))?;
        l.taux_tva = montant::taux(l.taux_tva).ok_or_else(|| hors("taux de TVA"))?;
        if l.quantite <= Decimal::ZERO {
            return Err(ErreurFacturation::Donnees(format!(
                "ligne {n} : quantité positive attendue (un retour passe par un avoir)"
            )));
        }
        if l.prix_unitaire_ht < Decimal::ZERO {
            return Err(ErreurFacturation::Donnees(format!(
                "ligne {n} : prix positif attendu"
            )));
        }
        if l.taux_tva < Decimal::ZERO || l.taux_tva > Decimal::ONE_HUNDRED {
            return Err(ErreurFacturation::Donnees(format!(
                "ligne {n} : taux de TVA entre 0 et 100"
            )));
        }
        if calcul::total_ligne(&LigneFacture {
            designation: String::new(),
            detail: None,
            quantite: l.quantite,
            unite: None,
            prix_unitaire_ht: l.prix_unitaire_ht,
            taux_tva: l.taux_tva,
        }) > Decimal::from(99_999_999_999i64)
        {
            return Err(hors("montant"));
        }
    }
    Ok(e)
}

fn lignes_facture(l: &[EntreeLigne]) -> Vec<LigneFacture> {
    l.iter()
        .map(|l| LigneFacture {
            designation: l.designation.clone(),
            detail: l.detail.clone(),
            quantite: l.quantite,
            unite: l.unite.clone(),
            prix_unitaire_ht: l.prix_unitaire_ht,
            taux_tva: l.taux_tva,
        })
        .collect()
}

pub async fn journaliser(
    tx: &mut Transaction<'_, Postgres>,
    facture_id: i64,
    action: &str,
    par: Option<i64>,
    detail: Value,
) -> Result<(), ErreurFacturation> {
    sqlx::query!(
        "insert into facture_emise_journal (facture_id, action, par, detail) values ($1, $2, $3, $4)",
        facture_id,
        action,
        par,
        &detail
    )
    .execute(&mut **tx)
    .await?;
    // Journal général des actions de l'application (Réglages > Journal).
    journal::ecrire(
        &mut **tx,
        par,
        action,
        "facture_emise",
        Some(facture_id.to_string()),
        detail,
    )
    .await?;
    Ok(())
}

pub(super) async fn ecrire_lignes(
    tx: &mut Transaction<'_, Postgres>,
    facture_id: i64,
    lignes: &[EntreeLigne],
) -> Result<(), ErreurFacturation> {
    sqlx::query!(
        "delete from facture_emise_ligne where facture_id = $1",
        facture_id
    )
    .execute(&mut **tx)
    .await?;
    for (i, l) in lignes.iter().enumerate() {
        let total = calcul::total_ligne(&LigneFacture {
            designation: String::new(),
            detail: None,
            quantite: l.quantite,
            unite: None,
            prix_unitaire_ht: l.prix_unitaire_ht,
            taux_tva: l.taux_tva,
        });
        sqlx::query!(
            "insert into facture_emise_ligne
                (facture_id, rang, designation, detail, quantite, unite, prix_unitaire_ht, taux_tva, total_ht)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            facture_id,
            i as i32 + 1,
            l.designation,
            l.detail,
            l.quantite,
            l.unite,
            l.prix_unitaire_ht,
            l.taux_tva,
            total
        )
        .execute(&mut **tx)
        .await?;
    }
    let t = calcul::totaux(&lignes_facture(lignes));
    sqlx::query!(
        "update facture_emise set total_ht = $2, total_tva = $3, total_ttc = $4, modifie_le = now() where id = $1",
        facture_id,
        t.ht,
        t.tva,
        t.ttc
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(super) async fn controler_parties(
    tx: &mut Transaction<'_, Postgres>,
    e: &EntreeFacture,
) -> Result<(), ErreurFacturation> {
    let s = sqlx::query!(
        "select emettrice, archivee from societe where id = $1",
        e.societe_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| ErreurFacturation::Donnees("société inconnue".into()))?;
    if !s.emettrice || s.archivee {
        return Err(ErreurFacturation::Donnees(
            "cette société n'est pas une société émettrice (Réglages > Facturation)".into(),
        ));
    }
    let c = sqlx::query_scalar!(
        "select archive from client_facture where id = $1",
        e.client_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| ErreurFacturation::Donnees("client inconnu".into()))?;
    if c {
        return Err(ErreurFacturation::Donnees("client archivé".into()));
    }
    Ok(())
}

pub async fn creer_brouillon(
    pool: &PgPool,
    par: i64,
    e: EntreeFacture,
) -> Result<i64, ErreurFacturation> {
    let e = valider(e)?;
    let mut tx = pool.begin().await?;
    controler_parties(&mut tx, &e).await?;
    let id = sqlx::query_scalar!(
        "insert into facture_emise
            (societe_id, client_id, nature, categorie, date_facture, date_echeance, conditions,
             periode_debut, periode_fin, autoliquidation, mentions, cree_par)
         values ($1, $2, $3, $4, $5, $6, coalesce($7, 'À réception'), $8, $9, $10, $11, $12)
         returning id",
        e.societe_id,
        e.client_id,
        e.nature,
        e.categorie,
        e.date_facture,
        e.date_echeance,
        e.conditions,
        e.periode_debut,
        e.periode_fin,
        e.autoliquidation,
        e.mentions,
        par
    )
    .fetch_one(&mut *tx)
    .await?;
    ecrire_lignes(&mut tx, id, &e.lignes).await?;
    journaliser(&mut tx, id, "facture_creation", Some(par), json!({})).await?;
    tx.commit().await?;
    Ok(id)
}

/// Verrouille la facture et vérifie qu'elle est encore un brouillon.
async fn brouillon_verrouille(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
) -> Result<(), ErreurFacturation> {
    let statut = sqlx::query_scalar!(
        "select statut from facture_emise where id = $1 for update",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if statut != "brouillon" {
        return Err(ErreurFacturation::Etat(
            "facture déjà émise : elle ne se modifie plus (émettre un avoir pour la corriger)"
                .into(),
        ));
    }
    Ok(())
}

pub async fn modifier_brouillon(
    pool: &PgPool,
    par: i64,
    id: i64,
    e: EntreeFacture,
) -> Result<(), ErreurFacturation> {
    let e = valider(e)?;
    let mut tx = pool.begin().await?;
    brouillon_verrouille(&mut tx, id).await?;
    controler_parties(&mut tx, &e).await?;
    sqlx::query!(
        "update facture_emise set societe_id = $2, client_id = $3, nature = $4, categorie = $5,
             date_facture = $6, date_echeance = $7, conditions = coalesce($8, 'À réception'),
             periode_debut = $9, periode_fin = $10, autoliquidation = $11, mentions = $12,
             modifie_le = now()
         where id = $1",
        id,
        e.societe_id,
        e.client_id,
        e.nature,
        e.categorie,
        e.date_facture,
        e.date_echeance,
        e.conditions,
        e.periode_debut,
        e.periode_fin,
        e.autoliquidation,
        e.mentions
    )
    .execute(&mut *tx)
    .await?;
    ecrire_lignes(&mut tx, id, &e.lignes).await?;
    journaliser(&mut tx, id, "facture_modification", Some(par), json!({})).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn supprimer_brouillon(
    pool: &PgPool,
    par: i64,
    id: i64,
) -> Result<(), ErreurFacturation> {
    let mut tx = pool.begin().await?;
    brouillon_verrouille(&mut tx, id).await?;
    // Le journal général garde la trace (celui de la facture part avec elle).
    journal::ecrire(
        &mut *tx,
        Some(par),
        "facture_suppression",
        "facture_emise",
        Some(id.to_string()),
        json!({}),
    )
    .await?;
    sqlx::query!("delete from facture_emise where id = $1", id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn lister(
    pool: &PgPool,
    f: &Filtres,
    limite: i64,
) -> Result<Vec<Resume>, ErreurFacturation> {
    let (debut, fin) = match f.mois.as_deref() {
        Some(m) => {
            let d = Date::parse(
                &format!("{m}-01"),
                time::macros::format_description!("[year]-[month]-[day]"),
            )
            .map_err(|_| ErreurFacturation::Donnees("mois : AAAA-MM attendu".into()))?;
            let suivant = if d.month() == time::Month::December {
                Date::from_calendar_date(d.year() + 1, time::Month::January, 1)
            } else {
                Date::from_calendar_date(d.year(), d.month().next(), 1)
            }
            .map_err(|e| ErreurFacturation::Interne(e.into()))?;
            (Some(d), Some(suivant))
        }
        None => (None, None),
    };
    let v = sqlx::query_as!(
        Resume,
        r#"select f.id, f.societe_id, s.raison_sociale as societe, f.client_id, c.raison_sociale as client,
                  f.type as "type", f.nature, f.statut, f.numero, f.date_facture, f.total_ht, f.total_ttc
           from facture_emise f
           join societe s on s.id = f.societe_id
           join client_facture c on c.id = f.client_id
           where ($1::bigint is null or f.societe_id = $1)
             and ($2::bigint is null or f.client_id = $2)
             and ($3::text is null or f.statut = $3)
             and ($4::text is null or f.nature = $4)
             and ($5::text is null or f.type = $5)
             and ($6::date is null or (f.date_facture >= $6 and f.date_facture < $7))
           order by f.date_facture desc, f.id desc
           limit $8"#,
        f.societe_id,
        f.client_id,
        f.statut,
        f.nature,
        f.r#type,
        debut,
        fin,
        limite
    )
    .fetch_all(pool)
    .await?;
    Ok(v)
}

pub async fn fiche(pool: &PgPool, id: i64) -> Result<Fiche, ErreurFacturation> {
    let f = sqlx::query!(
        r#"select f.id, f.societe_id, s.raison_sociale as societe, f.client_id, c.raison_sociale as client,
                  f.type as "type", f.nature, f.statut, f.numero, f.date_facture, f.date_echeance,
                  f.conditions, f.periode_debut, f.periode_fin, f.categorie, f.autoliquidation, f.mentions,
                  f.total_ht, f.total_tva, f.total_ttc, f.avoir_de, o.numero as "avoir_de_numero?",
                  f.pdf_sha256, f.xml_sha256, f.emise_le, u.identifiant as "emise_par?", f.cree_le
           from facture_emise f
           join societe s on s.id = f.societe_id
           join client_facture c on c.id = f.client_id
           left join facture_emise o on o.id = f.avoir_de
           left join utilisateur u on u.id = f.emise_par
           where f.id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let lignes = sqlx::query_as!(
        LigneFiche,
        "select id, rang, designation, detail, quantite, unite, prix_unitaire_ht, taux_tva, total_ht
         from facture_emise_ligne where facture_id = $1 order by rang",
        id
    )
    .fetch_all(pool)
    .await?;
    let journal = sqlx::query_as!(
        JournalFiche,
        r#"select j.id, j.action, u.identifiant as "par?", j.le, j.detail
           from facture_emise_journal j left join utilisateur u on u.id = j.par
           where j.facture_id = $1 order by j.id"#,
        id
    )
    .fetch_all(pool)
    .await?;
    let avoirs = sqlx::query_as!(
        AvoirLie,
        "select id, numero, statut from facture_emise where avoir_de = $1 order by id",
        id
    )
    .fetch_all(pool)
    .await?;
    let par_taux = calcul::totaux(&lignes_depuis_fiche(&lignes))
        .par_taux
        .into_iter()
        .map(|t| TotalTauxFiche {
            taux: t.taux,
            base_ht: t.base_ht,
            tva: t.tva,
        })
        .collect();
    Ok(Fiche {
        id: f.id,
        societe_id: f.societe_id,
        societe: f.societe,
        client_id: f.client_id,
        client: f.client,
        r#type: f.r#type,
        nature: f.nature,
        modifiable: f.statut == "brouillon",
        statut: f.statut,
        numero: f.numero,
        date_facture: f.date_facture,
        date_echeance: f.date_echeance,
        conditions: f.conditions,
        periode_debut: f.periode_debut,
        periode_fin: f.periode_fin,
        categorie: f.categorie,
        autoliquidation: f.autoliquidation,
        mentions: f.mentions,
        total_ht: f.total_ht,
        total_tva: f.total_tva,
        total_ttc: f.total_ttc,
        par_taux,
        avoir_de: f.avoir_de,
        avoir_de_numero: f.avoir_de_numero,
        avoirs,
        pdf_sha256: f.pdf_sha256,
        xml_sha256: f.xml_sha256,
        emise_le: f.emise_le,
        emise_par: f.emise_par,
        cree_le: f.cree_le,
        lignes,
        journal,
    })
}

fn lignes_depuis_fiche(l: &[LigneFiche]) -> Vec<LigneFacture> {
    l.iter()
        .map(|l| LigneFacture {
            designation: l.designation.clone(),
            detail: l.detail.clone(),
            quantite: l.quantite,
            unite: l.unite.clone(),
            prix_unitaire_ht: l.prix_unitaire_ht,
            taux_tva: l.taux_tva,
        })
        .collect()
}

struct Charge {
    /// PDF joint en pages suivantes (l'appel à facture de TTM pour un rachat).
    annexe: Option<Vec<u8>>,
    facture: FactureAImprimer,
    societe_id: i64,
    type_avoir: bool,
    avoir_de: Option<i64>,
}

/// Ce qu'il faut pour fabriquer le PDF, lu en base (dans la transaction d'émission ou pour un aperçu).
async fn charger(
    db: &mut sqlx::PgConnection,
    racine: &Path,
    id: i64,
    numero: Option<String>,
) -> Result<Charge, ErreurFacturation> {
    let f = sqlx::query!(
        r#"select f.societe_id, f.client_id, f.type as "type", f.date_facture, f.date_echeance, f.conditions,
                  f.categorie, f.autoliquidation, f.mentions, f.avoir_de,
                  o.numero as "avoir_de_numero?", o.date_facture as "avoir_de_date?"
           from facture_emise f left join facture_emise o on o.id = f.avoir_de
           where f.id = $1"#,
        id
    )
    .fetch_optional(&mut *db)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let s = sqlx::query!(
        "select raison_sociale, forme_juridique, capital, rcs, adresse_emission, siret, tva, telephone,
                courriel_facturation, site_web, iban, bic
         from societe where id = $1",
        f.societe_id
    )
    .fetch_one(&mut *db)
    .await?;
    let c = sqlx::query!(
        "select raison_sociale, adresse, siret, tva, code_client from client_facture where id = $1",
        f.client_id
    )
    .fetch_one(&mut *db)
    .await?;
    let lignes = sqlx::query!(
        "select designation, detail, quantite, unite, prix_unitaire_ht, taux_tva
         from facture_emise_ligne where facture_id = $1 order by rang",
        id
    )
    .fetch_all(&mut *db)
    .await?;
    let avoir = f.r#type == "avoir";
    let annexe = super::ttm::annexe_de_facture(&mut *db, racine, id).await?;
    Ok(Charge {
        annexe,
        societe_id: f.societe_id,
        type_avoir: avoir,
        avoir_de: f.avoir_de,
        facture: FactureAImprimer {
            numero,
            avoir,
            date_facture: f.date_facture,
            date_echeance: f.date_echeance,
            conditions: f.conditions,
            categorie: Categorie::depuis(&f.categorie).unwrap_or(Categorie::Service),
            autoliquidation: f.autoliquidation,
            mentions: f.mentions,
            avoir_de: f.avoir_de_numero.zip(f.avoir_de_date),
            emetteur: Partie {
                raison_sociale: s.raison_sociale,
                forme_juridique: s.forme_juridique,
                capital: s.capital,
                rcs: s.rcs,
                adresse: s.adresse_emission.unwrap_or_default(),
                siret: s.siret,
                tva: s.tva,
                telephone: s.telephone,
                courriel: s.courriel_facturation,
                site_web: s.site_web,
                iban: s.iban,
                bic: s.bic,
                code_client: None,
            },
            client: Partie {
                raison_sociale: c.raison_sociale,
                adresse: c.adresse,
                siret: c.siret,
                tva: c.tva,
                code_client: c.code_client,
                ..Partie::default()
            },
            lignes: lignes
                .into_iter()
                .map(|l| LigneFacture {
                    designation: l.designation,
                    detail: l.detail,
                    quantite: l.quantite,
                    unite: l.unite,
                    prix_unitaire_ht: l.prix_unitaire_ht,
                    taux_tva: l.taux_tva,
                })
                .collect(),
        },
    })
}

/// Ce qui manque pour émettre : une liste de phrases (vide = prête).
fn manques(c: &FactureAImprimer) -> Vec<String> {
    let mut m = Vec::new();
    let vide = |o: &Option<String>| o.as_deref().is_none_or(|v| v.trim().is_empty());
    if c.lignes.is_empty() {
        m.push("aucune ligne".to_string());
    }
    if c.emetteur.adresse.trim().is_empty() {
        m.push("adresse de la société émettrice (Réglages > Facturation)".into());
    }
    if vide(&c.emetteur.siret) {
        m.push("SIRET de la société émettrice".into());
    }
    if c.client.adresse.trim().is_empty() {
        m.push("adresse du client".into());
    }
    let tva_due = c.autoliquidation || c.lignes.iter().any(|l| l.taux_tva > Decimal::ZERO);
    if tva_due && vide(&c.emetteur.tva) {
        m.push("n° de TVA de la société émettrice".into());
    }
    if c.autoliquidation {
        if vide(&c.client.tva) {
            m.push("n° de TVA du client (obligatoire en autoliquidation)".into());
        }
        if c.lignes.iter().any(|l| l.taux_tva > Decimal::ZERO) {
            m.push("autoliquidation : toutes les lignes doivent être à 0 % de TVA".into());
        }
    }
    if let Some(e) = c.date_echeance
        && e < c.date_facture
    {
        m.push("échéance avant la date de facture".into());
    }
    m
}

pub fn dossier_pdf(racine: &Path, societe_id: i64) -> PathBuf {
    racine.join("factures").join(societe_id.to_string())
}

/// Écrit un fichier (temporaire, fsync, renommage) : jamais à moitié écrit.
fn ecrire_fichier(chemin: &Path, contenu: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let dossier = chemin.parent().context("dossier")?;
    std::fs::create_dir_all(dossier)?;
    let tmp = dossier.join(format!(
        ".{}.{}.tmp",
        chemin.file_name().and_then(|n| n.to_str()).unwrap_or("f"),
        uuid::Uuid::new_v4()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contenu)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, chemin)?;
    if let Ok(d) = std::fs::File::open(dossier) {
        let _ = d.sync_all();
    }
    Ok(())
}

fn sha256_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

/// Émet un brouillon : numéro attribué, PDF Factur-X et XML fabriqués puis figés (empreintes
/// SHA-256 gardées), le tout dans une seule transaction. `racine` est le volume des fichiers.
pub async fn emettre(
    pool: &PgPool,
    racine: &Path,
    par: i64,
    id: i64,
) -> Result<Fiche, ErreurFacturation> {
    let mut tx = pool.begin().await?;
    let (statut, date_facture) = sqlx::query!(
        "select statut, date_facture from facture_emise where id = $1 for update",
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| (r.statut, r.date_facture))
    .ok_or(ErreurFacturation::Absente)?;
    if statut != "brouillon" {
        return Err(ErreurFacturation::Etat("facture déjà émise".into()));
    }
    let mut c = charger(&mut tx, racine, id, None).await?;
    let mut manque = manques(&c.facture);
    if c.type_avoir {
        match c.avoir_de {
            None => manque.push("avoir sans facture d'origine".into()),
            Some(origine) => {
                manque.extend(controler_avoir(&mut tx, id, origine, &c.facture).await?)
            }
        }
    }
    if !manque.is_empty() {
        return Err(ErreurFacturation::Donnees(format!(
            "émission impossible : {}",
            manque.join(", ")
        )));
    }
    let attribue = numero::attribuer(&mut tx, c.societe_id, date_facture, c.type_avoir).await?;
    c.facture.numero = Some(attribue.numero.clone());
    if c.facture.date_echeance.is_none() {
        c.facture.date_echeance = Some(c.facture.date_facture);
    }
    let a_imprimer = c.facture.clone();
    let annexe = c.annexe.clone();
    let fabrique = tokio::task::spawn_blocking(move || {
        pdf::fabriquer_avec_annexe(&a_imprimer, annexe.as_deref())
    })
    .await
    .map_err(|e| ErreurFacturation::Interne(e.into()))??;
    let xml = fabrique
        .xml
        .context("XML Factur-X absent du PDF fabriqué")?
        .into_bytes();
    let pdf_sha = sha256_hex(&fabrique.pdf);
    let xml_sha = sha256_hex(&xml);
    let dossier = dossier_pdf(racine, c.societe_id);
    let relatif = format!("factures/{}/{}.pdf", c.societe_id, attribue.numero);
    {
        let (pdf_bytes, chemin_pdf, chemin_xml) = (
            fabrique.pdf,
            dossier.join(format!("{}.pdf", attribue.numero)),
            dossier.join(format!("{}.xml", attribue.numero)),
        );
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            ecrire_fichier(&chemin_pdf, &pdf_bytes)?;
            ecrire_fichier(&chemin_xml, &xml)
        })
        .await
        .map_err(|e| ErreurFacturation::Interne(e.into()))??;
    }
    let t = calcul::totaux(&c.facture.lignes);
    sqlx::query!(
        "update facture_emise set statut = 'emise', numero = $2, annee_seq = $3, numero_seq = $4,
             date_echeance = $5, total_ht = $6, total_tva = $7, total_ttc = $8,
             pdf_chemin = $9, pdf_sha256 = $10, xml_sha256 = $11, emise_le = now(), emise_par = $12,
             modifie_le = now()
         where id = $1",
        id,
        attribue.numero,
        attribue.annee,
        attribue.rang,
        c.facture.date_echeance,
        t.ht,
        t.tva,
        t.ttc,
        relatif,
        pdf_sha,
        xml_sha,
        par
    )
    .execute(&mut *tx)
    .await?;
    if let Some(origine) = c.avoir_de {
        // Avoir qui couvre toute la facture : elle est annulée.
        let r = sqlx::query!(
            "update facture_emise set statut = 'annulee', modifie_le = now()
             where id = $1 and statut in ('emise', 'envoyee') and total_ttc = $2",
            origine,
            t.ttc
        )
        .execute(&mut *tx)
        .await?;
        if r.rows_affected() > 0 {
            journaliser(
                &mut tx,
                origine,
                "facture_annulee_par_avoir",
                Some(par),
                json!({"avoir": attribue.numero}),
            )
            .await?;
        }
    }
    journaliser(
        &mut tx,
        id,
        if c.type_avoir { "avoir_emission" } else { "facture_emission" },
        Some(par),
        json!({"numero": attribue.numero, "pdf_sha256": pdf_sha, "xml_sha256": xml_sha, "total_ttc": t.ttc}),
    )
    .await?;
    tx.commit().await?;
    fiche(pool, id).await
}

/// Un avoir porte sur une facture émise de la même société, pour un montant qui ne dépasse pas
/// ce qui reste à créditer.
async fn controler_avoir(
    tx: &mut Transaction<'_, Postgres>,
    avoir_id: i64,
    origine: i64,
    avoir: &FactureAImprimer,
) -> Result<Vec<String>, ErreurFacturation> {
    let o = sqlx::query!(
        r#"select statut, type as "type", societe_id, total_ttc from facture_emise where id = $1"#,
        origine
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(o) = o else {
        return Ok(vec!["facture d'origine introuvable".into()]);
    };
    let mut m = Vec::new();
    if o.r#type != "facture" || !matches!(o.statut.as_str(), "emise" | "envoyee" | "payee") {
        m.push("l'avoir porte sur une facture émise".into());
    }
    let deja = sqlx::query_scalar!(
        r#"select coalesce(sum(total_ttc), 0) as "somme!" from facture_emise
           where avoir_de = $1 and id <> $2 and statut <> 'brouillon'"#,
        origine,
        avoir_id
    )
    .fetch_one(&mut **tx)
    .await?;
    let ce_avoir = calcul::totaux(&avoir.lignes).ttc;
    if deja + ce_avoir > o.total_ttc {
        m.push(format!(
            "l'avoir dépasse la facture (reste {} € à créditer)",
            calcul::fr(o.total_ttc - deja, 2)
        ));
    }
    Ok(m)
}

/// Crée le brouillon d'un avoir total sur une facture émise : mêmes lignes, à modifier avant
/// l'émission pour un avoir partiel.
pub async fn creer_avoir(pool: &PgPool, par: i64, origine: i64) -> Result<i64, ErreurFacturation> {
    let mut tx = pool.begin().await?;
    let o = sqlx::query!(
        r#"select statut, type as "type", societe_id, client_id, nature, categorie, autoliquidation,
                  numero, periode_debut, periode_fin, conditions,
                  (now() at time zone 'Europe/Paris')::date as "aujourdhui!"
           from facture_emise where id = $1 for update"#,
        origine
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if o.r#type != "facture" || !matches!(o.statut.as_str(), "emise" | "envoyee" | "payee") {
        return Err(ErreurFacturation::Etat(
            "un avoir se crée sur une facture émise".into(),
        ));
    }
    let en_cours = sqlx::query_scalar!(
        "select id from facture_emise where avoir_de = $1 and statut = 'brouillon'",
        origine
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(a) = en_cours {
        return Err(ErreurFacturation::Etat(format!(
            "un brouillon d'avoir existe déjà pour cette facture (n° interne {a})"
        )));
    }
    let id = sqlx::query_scalar!(
        "insert into facture_emise
            (societe_id, client_id, type, nature, categorie, date_facture, conditions,
             periode_debut, periode_fin, autoliquidation, avoir_de, cree_par)
         values ($1, $2, 'avoir', $3, $4, $5, $6, $7, $8, $9, $10, $11)
         returning id",
        o.societe_id,
        o.client_id,
        o.nature,
        o.categorie,
        o.aujourdhui,
        o.conditions,
        o.periode_debut,
        o.periode_fin,
        o.autoliquidation,
        origine,
        par
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into facture_emise_ligne
            (facture_id, rang, designation, detail, quantite, unite, prix_unitaire_ht, taux_tva, total_ht)
         select $1, rang, designation, detail, quantite, unite, prix_unitaire_ht, taux_tva, total_ht
         from facture_emise_ligne where facture_id = $2",
        id,
        origine
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update facture_emise n set total_ht = o.total_ht, total_tva = o.total_tva, total_ttc = o.total_ttc
         from facture_emise o where n.id = $1 and o.id = $2",
        id,
        origine
    )
    .execute(&mut *tx)
    .await?;
    journaliser(
        &mut tx,
        id,
        "avoir_creation",
        Some(par),
        json!({"facture": o.numero}),
    )
    .await?;
    journaliser(
        &mut tx,
        origine,
        "avoir_demande",
        Some(par),
        json!({"avoir_id": id}),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// PDF d'une facture : le fichier figé pour une facture émise (empreinte revérifiée), un aperçu
/// avec filigrane pour un brouillon.
pub async fn pdf_de(
    pool: &PgPool,
    racine: &Path,
    id: i64,
) -> Result<(Vec<u8>, String), ErreurFacturation> {
    let f = sqlx::query!(
        "select statut, numero, societe_id, pdf_chemin, pdf_sha256 from facture_emise where id = $1",
        id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if f.statut == "brouillon" {
        let mut conn = pool.acquire().await?;
        let c = charger(&mut conn, racine, id, None).await?;
        let (imprimable, annexe) = (c.facture, c.annexe);
        let fabrique = tokio::task::spawn_blocking(move || {
            pdf::fabriquer_avec_annexe(&imprimable, annexe.as_deref())
        })
        .await
        .map_err(|e| ErreurFacturation::Interne(e.into()))??;
        return Ok((fabrique.pdf, format!("brouillon-{id}.pdf")));
    }
    let (chemin, sha, numero) = f
        .pdf_chemin
        .zip(f.pdf_sha256)
        .zip(f.numero)
        .map(|((c, s), n)| (c, s, n))
        .ok_or_else(|| ErreurFacturation::Interne(anyhow::anyhow!("facture émise sans PDF")))?;
    let contenu =
        std::fs::read(racine.join(&chemin)).with_context(|| format!("lecture de {chemin}"))?;
    if sha256_hex(&contenu) != sha {
        return Err(ErreurFacturation::Interne(anyhow::anyhow!(
            "le PDF de la facture {numero} ne correspond plus à son empreinte"
        )));
    }
    Ok((contenu, format!("{numero}.pdf")))
}
