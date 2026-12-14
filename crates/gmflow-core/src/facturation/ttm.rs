//! Rachat TTM : appels à facture de TTM Environnement (carton et plastique repris par TTM).
//!
//! TTM envoie un « APPEL DE FACTURE » (n° de pièce, compte du magasin, matières, tonnes × prix à la
//! tonne) ; le magasin répond par une facture de rachat, TVA 0 % (autoliquidation), à 45 jours fin de
//! mois, avec l'appel en page 2. Ce module :
//! - reconnaît et lit l'appel ([`est_un_appel`], [`schema`], [`AppelLu`]) ;
//! - le range (table `appel_ttm`, un seul par n° de pièce) depuis un document lu ou à la main ;
//! - le contrôle ([`alertes`] : tonnage et prix absents, tonnes × prix ≠ montant, écart au tarif...) ;
//! - fabrique le brouillon de la facture de rachat ([`creer_facture`]) ;
//! - donne le solde mensuel collecte / rachat ([`solde`]).
//!
//! Rien n'est inventé : un tonnage ou un prix absent bloque la facture jusqu'à sa saisie. L'appel
//! n'est jamais déposé dans Dext/Yooz comme une facture d'achat (ce n'en est pas une). Tout est
//! réservé aux administrateurs, comme le reste du module.

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use time::Date;

use super::base::{self, EntreeFacture, EntreeLigne, ErreurFacturation};
use super::modele::MENTION_AUTOLIQUIDATION;
use crate::journal;
use crate::montant::{Decimal, centimes, dec};

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

/// `document.type` d'un appel à facture lu.
pub const TYPE_DOCUMENT: &str = "appel_facture";
/// Expéditeur du mail fabriqué pour un PDF déposé à la main : la lecture le lit comme un appel,
/// même sans le titre « APPEL DE FACTURE ».
pub const EXPEDITEUR_MANUEL: &str = "appel-ttm@gmflow.invalid";
/// Conditions de règlement de TTM.
pub const CONDITIONS_DEFAUT: &str = "Virement à 45 jours fin de mois";
/// Unité du poids (tonne).
pub const UNITE: &str = "T";
/// Taille maximale d'un PDF déposé.
pub const TAILLE_MAX: usize = 10 * 1024 * 1024;

// --- Lecture ---------------------------------------------------------------------------------

fn compact(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Vrai si le texte d'un document est un appel à facture de TTM : le titre « APPEL DE FACTURE » dans
/// le haut de la première page. Un test du code, avant tout appel à Claude : les autres pièces
/// (factures, BL) ne sont pas touchées.
pub fn est_un_appel(texte: &str) -> bool {
    let debut: String = texte.chars().take(1500).collect();
    compact(&debut).contains("appel de facture")
}

pub const PROMPT_SYSTEME: &str = "Tu lis un « appel de facture » envoyé par TTM Environnement (reprise de \
carton et de plastique) à un magasin : n° de pièce, date, compte fournisseur du magasin, lignes (date \
d'enlèvement, matière, quantité en tonnes, prix à la tonne, montant HT), totaux, conditions de règlement. Tu \
réponds uniquement avec la sortie structurée demandée, selon le schéma. Tu n'inventes rien : un champ absent ou \
illisible vaut null. Les dates sont au format AAAA-MM-JJ, les montants en euros avec un point décimal. Une \
ligne par enlèvement (date, matière) : ne reprends pas les lignes de sous-total par matière.";

/// Schéma JSON de la réponse de lecture d'un appel.
pub fn schema() -> Value {
    let texte = json!({"type": ["string", "null"]});
    let nombre = json!({"type": ["number", "null"]});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["numero", "date", "compte", "periode_debut", "periode_fin", "conditions", "lignes",
                     "montant_ht", "montant_tva", "montant_ttc", "emetteur", "destinataire"],
        "properties": {
            "numero": texte, "date": texte, "compte": texte,
            "periode_debut": texte, "periode_fin": texte, "conditions": texte,
            "montant_ht": nombre, "montant_tva": nombre, "montant_ttc": nombre,
            "lignes": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["date", "matiere", "quantite", "unite", "prix_tonne", "montant_ht"],
                    "properties": {
                        "date": texte, "matiere": texte, "quantite": nombre, "unite": texte,
                        "prix_tonne": nombre, "montant_ht": nombre
                    }
                }
            },
            "emetteur": {
                "type": "object", "additionalProperties": false,
                "required": ["nom", "adresse", "tva", "siret"],
                "properties": {"nom": texte, "adresse": texte, "tva": texte, "siret": texte}
            },
            "destinataire": {
                "type": "object", "additionalProperties": false,
                "required": ["nom", "tva"],
                "properties": {"nom": texte, "tva": texte}
            }
        }
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EmetteurLu {
    #[serde(default)]
    pub nom: Option<String>,
    #[serde(default)]
    pub adresse: Option<String>,
    #[serde(default)]
    pub tva: Option<String>,
    #[serde(default)]
    pub siret: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DestinataireLu {
    #[serde(default)]
    pub nom: Option<String>,
    #[serde(default)]
    pub tva: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LigneLue {
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub matiere: Option<String>,
    #[serde(default)]
    pub quantite: Option<Decimal>,
    #[serde(default)]
    pub unite: Option<String>,
    #[serde(default)]
    pub prix_tonne: Option<Decimal>,
    #[serde(default)]
    pub montant_ht: Option<Decimal>,
}

/// Ce que Claude lit sur un appel (`document.resultat` d'un document de type `appel_facture`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AppelLu {
    #[serde(default)]
    pub numero: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub compte: Option<String>,
    #[serde(default)]
    pub periode_debut: Option<String>,
    #[serde(default)]
    pub periode_fin: Option<String>,
    #[serde(default)]
    pub conditions: Option<String>,
    #[serde(default)]
    pub lignes: Vec<LigneLue>,
    #[serde(default)]
    pub montant_ht: Option<Decimal>,
    #[serde(default)]
    pub montant_tva: Option<Decimal>,
    #[serde(default)]
    pub montant_ttc: Option<Decimal>,
    #[serde(default)]
    pub emetteur: EmetteurLu,
    #[serde(default)]
    pub destinataire: DestinataireLu,
}

fn propre(o: &Option<String>) -> Option<String> {
    o.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn date_lue(o: &Option<String>) -> Option<Date> {
    let s = o.as_deref()?.trim();
    Date::parse(
        s,
        &time::macros::format_description!("[year]-[month]-[day]"),
    )
    .ok()
}

impl AppelLu {
    /// Réponse de Claude (JSON du schéma) en appel lu.
    pub fn depuis_reponse(v: &Value) -> Result<Self, String> {
        serde_json::from_value(v.clone())
            .map_err(|e| format!("réponse de lecture non conforme : {e}"))
    }

    pub fn numero(&self) -> Option<String> {
        propre(&self.numero)
    }

    pub fn date(&self) -> Option<Date> {
        date_lue(&self.date)
    }

    /// Les lignes du tableau de l'appel, comme lignes de saisie.
    pub fn lignes_saisies(&self) -> Vec<EntreeLigneAppel> {
        self.lignes
            .iter()
            .map(|l| EntreeLigneAppel {
                date_ligne: date_lue(&l.date),
                matiere: propre(&l.matiere).unwrap_or_default(),
                quantite: l.quantite,
                unite: propre(&l.unite),
                prix_tonne: l.prix_tonne,
                montant_ht: l.montant_ht,
            })
            .collect()
    }
}

// --- Données de saisie et de lecture --------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct EntreeLigneAppel {
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_ligne: Option<Date>,
    pub matiere: String,
    /// Tonnes (3 décimales).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quantite: Option<Decimal>,
    #[serde(default)]
    pub unite: Option<String>,
    /// Prix à la tonne HT (4 décimales).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub prix_tonne: Option<Decimal>,
    /// Montant HT imprimé ; absent = quantité × prix.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub montant_ht: Option<Decimal>,
}

/// Corps de création ou de modification d'un appel (formulaire, ou appel lu à compléter).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct EntreeAppel {
    pub numero: String,
    #[serde(default)]
    pub societe_id: Option<i64>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_appel: Option<Date>,
    #[serde(default)]
    pub compte: Option<String>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_debut: Option<Date>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_fin: Option<Date>,
    #[serde(default)]
    pub conditions: Option<String>,
    /// Total HT imprimé ; absent = somme des lignes.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_ht: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub lignes: Vec<EntreeLigneAppel>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "LigneAppelTtm")
)]
pub struct LigneAppel {
    pub id: i64,
    pub rang: i32,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_ligne: Option<Date>,
    pub matiere: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quantite: Option<Decimal>,
    pub unite: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub prix_tonne: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub montant_ht: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "AlerteAppelTtm")
)]
pub struct Alerte {
    /// `bloquant` : la facture ne peut pas être créée ; `avertissement` : à relire.
    pub gravite: &'static str,
    pub code: &'static str,
    pub message: String,
}

fn bloquant(code: &'static str, message: impl Into<String>) -> Alerte {
    Alerte {
        gravite: "bloquant",
        code,
        message: message.into(),
    }
}

fn avertissement(code: &'static str, message: impl Into<String>) -> Alerte {
    Alerte {
        gravite: "avertissement",
        code,
        message: message.into(),
    }
}

#[derive(Debug, Clone)]
pub struct Tarif {
    pub matiere: String,
    pub prix_tonne: Decimal,
    pub debut: Date,
    pub fin: Option<Date>,
}

/// Nom de matière comparable : sans accents ni casse (« Carton », « CARTON »).
fn matiere_cle(m: &str) -> String {
    m.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'à' | 'â' => 'a',
            'î' | 'ï' => 'i',
            'ô' => 'o',
            'ù' | 'û' => 'u',
            c => c,
        })
        .collect()
}

/// Tarif en vigueur pour une matière à une date.
fn tarif_de<'a>(tarifs: &'a [Tarif], matiere: &str, date: Option<Date>) -> Option<&'a Tarif> {
    let cle = matiere_cle(matiere);
    tarifs
        .iter()
        .filter(|t| matiere_cle(&t.matiere) == cle)
        .filter(|t| match date {
            Some(d) => t.debut <= d && t.fin.is_none_or(|f| d <= f),
            None => t.fin.is_none(),
        })
        .max_by_key(|t| t.debut)
}

/// Ce que les contrôles regardent d'un appel.
pub struct AppelAControler<'a> {
    pub societe_id: Option<i64>,
    pub societe_emettrice: bool,
    pub date_appel: Option<Date>,
    pub total_ht: Option<Decimal>,
    pub total_tva: Option<Decimal>,
    pub lignes: &'a [LigneAppel],
}

/// Contrôles d'un appel : tonnage ou prix absents, tonnes × prix ≠ montant, total qui ne tombe pas
/// juste, écart au tarif connu, société non reconnue.
pub fn alertes(a: &AppelAControler<'_>, tarifs: &[Tarif]) -> Vec<Alerte> {
    let mut v = Vec::new();
    if a.societe_id.is_none() {
        v.push(bloquant(
            "societe_inconnue",
            "société du magasin non reconnue : à choisir",
        ));
    } else if !a.societe_emettrice {
        v.push(bloquant(
            "societe_non_emettrice",
            "cette société n'émet pas de factures (Réglages > Facturation)",
        ));
    }
    if a.lignes.is_empty() {
        v.push(bloquant(
            "aucune_ligne",
            "aucune ligne (matière, tonnage, prix)",
        ));
    }
    let mut somme = Decimal::ZERO;
    let mut somme_complete = !a.lignes.is_empty();
    for l in a.lignes {
        let nom = if l.matiere.trim().is_empty() {
            format!("ligne {}", l.rang)
        } else {
            l.matiere.clone()
        };
        if l.quantite.is_none() {
            v.push(bloquant("poids_absent", format!("{nom} : tonnage absent")));
        }
        if l.prix_tonne.is_none() {
            v.push(bloquant(
                "prix_absent",
                format!("{nom} : prix à la tonne absent"),
            ));
        }
        if let (Some(q), Some(p)) = (l.quantite, l.prix_tonne) {
            let calcule = centimes(q * p);
            if let Some(m) = l.montant_ht
                && (calcule - m).abs() > dec!(0.01)
            {
                v.push(bloquant(
                    "montant_incoherent",
                    format!("{nom} : {q} T × {p} = {calcule} mais le montant est {m}"),
                ));
            }
            somme += l.montant_ht.unwrap_or(calcule);
            if let Some(t) = tarif_de(tarifs, &l.matiere, l.date_ligne.or(a.date_appel))
                && t.prix_tonne != p
            {
                v.push(avertissement(
                    "ecart_tarif",
                    format!("{nom} : {p} €/T, le tarif connu est {} €/T", t.prix_tonne),
                ));
            }
        } else {
            somme_complete = false;
        }
        if l.unite.trim().to_uppercase() != UNITE && !l.unite.trim().is_empty() {
            v.push(avertissement(
                "unite",
                format!("{nom} : unité « {} » au lieu de tonnes (T)", l.unite),
            ));
        }
    }
    if let Some(t) = a.total_ht
        && somme_complete
        && (somme - t).abs() > dec!(0.01)
    {
        v.push(bloquant(
            "total_incoherent",
            format!("la somme des lignes ({somme}) ne donne pas le total HT ({t})"),
        ));
    }
    if let Some(tva) = a.total_tva
        && tva != Decimal::ZERO
    {
        v.push(avertissement(
            "tva_non_nulle",
            "l'appel porte de la TVA : le rachat se facture à 0 % (autoliquidation)",
        ));
    }
    v
}

// --- Base de données ------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ResumeAppelTtm")
)]
pub struct ResumeAppel {
    pub id: i64,
    pub numero: String,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub date_appel: Option<Date>,
    pub societe_id: Option<i64>,
    pub societe: Option<String>,
    /// `mail`, `pdf` ou `formulaire`.
    pub source: String,
    /// `a_verifier`, `pret`, `brouillon`, `facturee`, `deja_facture` ou `ecarte`.
    pub etat: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_ht: Option<Decimal>,
    pub bloquantes: i32,
    pub avertissements: i32,
    pub facture_id: Option<i64>,
    pub facture_numero: Option<String>,
    pub facture_externe: Option<String>,
    pub avec_pdf: bool,
    pub matieres: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "FicheAppelTtm")
)]
pub struct FicheAppel {
    #[serde(flatten)]
    pub resume: ResumeAppel,
    pub compte: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_debut: Option<Date>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub periode_fin: Option<Date>,
    pub conditions: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_tva: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_ttc: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "Record<string, unknown>"))]
    pub emetteur: Value,
    pub document_id: Option<i64>,
    pub note: Option<String>,
    pub facture_statut: Option<String>,
    pub lignes: Vec<LigneAppel>,
    pub alertes: Vec<Alerte>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub cree_le: time::OffsetDateTime,
}

fn lignes_de(l: &[EntreeLigneAppel]) -> Vec<EntreeLigneAppel> {
    l.iter()
        .map(|l| EntreeLigneAppel {
            matiere: l.matiere.trim().to_string(),
            unite: Some(
                l.unite
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .unwrap_or(UNITE)
                    .to_string(),
            ),
            ..l.clone()
        })
        .collect()
}

fn valider(e: &EntreeAppel) -> Result<(), ErreurFacturation> {
    if e.numero.trim().is_empty() {
        return Err(ErreurFacturation::Donnees(
            "n° de l'appel obligatoire".into(),
        ));
    }
    if e.lignes.len() > 100 {
        return Err(ErreurFacturation::Donnees("trop de lignes".into()));
    }
    for l in &e.lignes {
        if l.matiere.trim().is_empty() {
            return Err(ErreurFacturation::Donnees("matière de ligne vide".into()));
        }
        if l.quantite.is_some_and(|q| q < Decimal::ZERO)
            || l.prix_tonne.is_some_and(|p| p < Decimal::ZERO)
        {
            return Err(ErreurFacturation::Donnees(
                "tonnage et prix ne peuvent pas être négatifs".into(),
            ));
        }
        if l.quantite
            .is_some_and(|q| crate::montant::quantite(q).is_none())
            || l.prix_tonne
                .is_some_and(|p| crate::montant::prix(p).is_none())
            || l.montant_ht
                .is_some_and(|m| crate::montant::montant(m).is_none())
        {
            return Err(ErreurFacturation::Donnees("valeur trop grande".into()));
        }
    }
    if let (Some(d), Some(f)) = (e.periode_debut, e.periode_fin)
        && f < d
    {
        return Err(ErreurFacturation::Donnees("période à l'envers".into()));
    }
    Ok(())
}

async fn ecrire_lignes(
    db: &mut PgConnection,
    appel_id: i64,
    lignes: &[EntreeLigneAppel],
) -> Result<Decimal, ErreurFacturation> {
    sqlx::query!("delete from appel_ttm_ligne where appel_id = $1", appel_id)
        .execute(&mut *db)
        .await?;
    let mut somme = Decimal::ZERO;
    for (i, l) in lignes_de(lignes).iter().enumerate() {
        let montant = l.montant_ht.or_else(|| match (l.quantite, l.prix_tonne) {
            (Some(q), Some(p)) => Some(centimes(q * p)),
            _ => None,
        });
        somme += montant.unwrap_or_default();
        sqlx::query!(
            "insert into appel_ttm_ligne (appel_id, rang, date_ligne, matiere, quantite, unite, prix_tonne, montant_ht)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
            appel_id,
            i as i32 + 1,
            l.date_ligne,
            l.matiere,
            l.quantite,
            l.unite.as_deref().unwrap_or(UNITE),
            l.prix_tonne,
            montant
        )
        .execute(&mut *db)
        .await?;
    }
    Ok(somme)
}

fn doublon(e: sqlx::Error) -> ErreurFacturation {
    if e.as_database_error()
        .is_some_and(|d| d.is_unique_violation())
    {
        return ErreurFacturation::Etat("cet appel est déjà enregistré (même n° de pièce)".into());
    }
    e.into()
}

/// Crée un appel à la main (formulaire, ou lecture d'un PDF corrigée). Un n° déjà connu est refusé.
pub async fn creer(
    pool: &PgPool,
    par: i64,
    source: &str,
    e: EntreeAppel,
) -> Result<i64, ErreurFacturation> {
    valider(&e)?;
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "insert into appel_ttm (numero, societe_id, date_appel, compte, periode_debut, periode_fin,
                                conditions, source, note, cree_par)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) returning id",
        e.numero.trim(),
        e.societe_id,
        e.date_appel,
        e.compte,
        e.periode_debut,
        e.periode_fin,
        e.conditions,
        source,
        e.note,
        par
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(doublon)?;
    let somme = ecrire_lignes(&mut tx, id, &e.lignes).await?;
    let total = e.total_ht.or((!e.lignes.is_empty()).then_some(somme));
    sqlx::query!(
        "update appel_ttm set total_ht = $2 where id = $1",
        id,
        total
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(par),
        "appel_ttm_creation",
        "appel_ttm",
        Some(id.to_string()),
        json!({"numero": e.numero.trim(), "source": source}),
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Une facture en cours (brouillon ou émise) ferme la fiche à la modification.
async fn facture_active(
    db: &mut PgConnection,
    appel_id: i64,
) -> Result<Option<String>, ErreurFacturation> {
    Ok(sqlx::query_scalar!(
        r#"select f.statut from appel_ttm a join facture_emise f on f.id = a.facture_id
           where a.id = $1 and f.statut <> 'annulee'"#,
        appel_id
    )
    .fetch_optional(&mut *db)
    .await?)
}

/// Corrige un appel (lecture à compléter, saisie fausse) tant qu'aucune facture n'en est tirée.
pub async fn modifier(
    pool: &PgPool,
    par: i64,
    id: i64,
    e: EntreeAppel,
) -> Result<(), ErreurFacturation> {
    valider(&e)?;
    let mut tx = pool.begin().await?;
    let courant = sqlx::query!("select statut from appel_ttm where id = $1 for update", id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErreurFacturation::Absente)?;
    if facture_active(&mut tx, id).await?.is_some() {
        return Err(ErreurFacturation::Etat(
            "une facture est tirée de cet appel : supprimez le brouillon, ou émettez un avoir, avant de le corriger".into(),
        ));
    }
    if courant.statut == "deja_facture" {
        return Err(ErreurFacturation::Etat(
            "appel marqué déjà facturé : rouvrez-le pour le corriger".into(),
        ));
    }
    sqlx::query!(
        "update appel_ttm set numero = $2, societe_id = $3, date_appel = $4, compte = $5,
             periode_debut = $6, periode_fin = $7, conditions = $8, note = $9, modifie_le = now()
         where id = $1",
        id,
        e.numero.trim(),
        e.societe_id,
        e.date_appel,
        e.compte,
        e.periode_debut,
        e.periode_fin,
        e.conditions,
        e.note
    )
    .execute(&mut *tx)
    .await
    .map_err(doublon)?;
    let somme = ecrire_lignes(&mut tx, id, &e.lignes).await?;
    let total = e.total_ht.or((!e.lignes.is_empty()).then_some(somme));
    sqlx::query!(
        "update appel_ttm set total_ht = $2 where id = $1",
        id,
        total
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(par),
        "appel_ttm_modification",
        "appel_ttm",
        Some(id.to_string()),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Change le statut de suivi d'un appel : `ouvert`, `deja_facture` (avec le n° de la facture
/// d'ailleurs, s'il est connu) ou `ecarte`. Refusé quand une facture GMFlow en est tirée.
pub async fn changer_statut(
    pool: &PgPool,
    par: i64,
    id: i64,
    statut: &str,
    facture_externe: Option<String>,
) -> Result<(), ErreurFacturation> {
    if !matches!(statut, "ouvert" | "deja_facture" | "ecarte") {
        return Err(ErreurFacturation::Donnees("statut inconnu".into()));
    }
    let externe = facture_externe
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty() && statut == "deja_facture");
    let mut tx = pool.begin().await?;
    sqlx::query_scalar!("select id from appel_ttm where id = $1 for update", id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ErreurFacturation::Absente)?;
    if facture_active(&mut tx, id).await?.is_some() {
        return Err(ErreurFacturation::Etat(
            "une facture est tirée de cet appel".into(),
        ));
    }
    sqlx::query!(
        "update appel_ttm set statut = $2, facture_externe = $3, modifie_le = now() where id = $1",
        id,
        statut,
        externe
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(par),
        "appel_ttm_statut",
        "appel_ttm",
        Some(id.to_string()),
        json!({"statut": statut, "facture_externe": externe}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn tarifs(db: &mut PgConnection) -> Result<Vec<Tarif>, ErreurFacturation> {
    Ok(
        sqlx::query!("select matiere, prix_tonne, debut, fin from tarif_rachat")
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .map(|t| Tarif {
                matiere: t.matiere,
                prix_tonne: t.prix_tonne,
                debut: t.debut,
                fin: t.fin,
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Default)]
pub struct Filtres {
    /// `a_verifier`, `pret`, `brouillon`, `facturee`, `deja_facture`, `ecarte`, ou `a_facturer` (les deux premiers).
    pub etat: Option<String>,
    pub societe_id: Option<i64>,
    /// `AAAA-MM` (mois de la date de l'appel).
    pub mois: Option<String>,
    pub q: Option<String>,
}

struct Brut {
    id: i64,
    numero: String,
    societe_id: Option<i64>,
    societe: Option<String>,
    emettrice: Option<bool>,
    date_appel: Option<Date>,
    source: String,
    statut: String,
    total_ht: Option<Decimal>,
    total_tva: Option<Decimal>,
    facture_id: Option<i64>,
    facture_numero: Option<String>,
    facture_statut: Option<String>,
    facture_externe: Option<String>,
    avec_pdf: bool,
}

fn resume_de(b: &Brut, lignes: &[LigneAppel], tarifs: &[Tarif]) -> (ResumeAppel, Vec<Alerte>) {
    let al = alertes(
        &AppelAControler {
            societe_id: b.societe_id,
            societe_emettrice: b.emettrice.unwrap_or(false),
            date_appel: b.date_appel,
            total_ht: b.total_ht,
            total_tva: b.total_tva,
            lignes,
        },
        tarifs,
    );
    let bloquantes = al.iter().filter(|a| a.gravite == "bloquant").count() as i32;
    let etat = match (b.statut.as_str(), b.facture_statut.as_deref()) {
        ("ecarte", _) => "ecarte",
        ("deja_facture", _) => "deja_facture",
        (_, Some("brouillon")) => "brouillon",
        (_, Some("emise" | "envoyee" | "payee")) => "facturee",
        _ if bloquantes > 0 => "a_verifier",
        _ => "pret",
    };
    let mut matieres: Vec<String> = Vec::new();
    for l in lignes {
        if !matieres
            .iter()
            .any(|m| matiere_cle(m) == matiere_cle(&l.matiere))
        {
            matieres.push(l.matiere.clone());
        }
    }
    (
        ResumeAppel {
            id: b.id,
            numero: b.numero.clone(),
            date_appel: b.date_appel,
            societe_id: b.societe_id,
            societe: b.societe.clone(),
            source: b.source.clone(),
            etat: etat.into(),
            total_ht: b.total_ht,
            bloquantes,
            avertissements: al.len() as i32 - bloquantes,
            facture_id: b.facture_id,
            facture_numero: b.facture_numero.clone(),
            facture_externe: b.facture_externe.clone(),
            avec_pdf: b.avec_pdf,
            matieres,
        },
        al,
    )
}

async fn lignes_des(
    db: &mut PgConnection,
    ids: &[i64],
) -> Result<Vec<(i64, LigneAppel)>, ErreurFacturation> {
    Ok(sqlx::query!(
        "select id, appel_id, rang, date_ligne, matiere, quantite, unite, prix_tonne, montant_ht
         from appel_ttm_ligne where appel_id = any($1) order by appel_id, rang",
        ids
    )
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .map(|l| {
        (
            l.appel_id,
            LigneAppel {
                id: l.id,
                rang: l.rang,
                date_ligne: l.date_ligne,
                matiere: l.matiere,
                quantite: l.quantite,
                unite: l.unite,
                prix_tonne: l.prix_tonne,
                montant_ht: l.montant_ht,
            },
        )
    })
    .collect())
}

pub async fn lister(
    pool: &PgPool,
    f: &Filtres,
    limite: i64,
) -> Result<Vec<ResumeAppel>, ErreurFacturation> {
    let mut conn = pool.acquire().await?;
    let motif =
        f.q.as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(|q| format!("%{}%", q.replace('%', "")));
    let debut_mois = match f.mois.as_deref() {
        Some(m) => Some(
            Date::parse(
                &format!("{m}-01"),
                &time::macros::format_description!("[year]-[month]-[day]"),
            )
            .map_err(|_| ErreurFacturation::Donnees("mois attendu au format AAAA-MM".into()))?,
        ),
        None => None,
    };
    let bruts = sqlx::query_as!(
        Brut,
        r#"select a.id, a.numero, a.societe_id, s.raison_sociale as "societe?", s.emettrice as "emettrice?",
                  a.date_appel, a.source, a.statut, a.total_ht, a.total_tva, a.facture_id,
                  fe.numero as "facture_numero?", fe.statut as "facture_statut?", a.facture_externe,
                  (a.pdf_chemin is not null) as "avec_pdf!"
           from appel_ttm a
           left join societe s on s.id = a.societe_id
           left join facture_emise fe on fe.id = a.facture_id and fe.statut <> 'annulee'
           where ($1::bigint is null or a.societe_id = $1)
             and ($2::date is null or date_trunc('month', a.date_appel) = $2::date)
             and ($3::text is null or a.numero ilike $3 or s.raison_sociale ilike $3
                  or a.facture_externe ilike $3 or fe.numero ilike $3
                  or exists (select 1 from appel_ttm_ligne l where l.appel_id = a.id and l.matiere ilike $3))
           order by a.date_appel desc nulls last, a.id desc
           limit $4"#,
        f.societe_id,
        debut_mois,
        motif,
        limite
    )
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = bruts.iter().map(|b| b.id).collect();
    let lignes = lignes_des(&mut conn, &ids).await?;
    let tarifs = tarifs(&mut conn).await?;
    let mut sortie = Vec::new();
    for b in &bruts {
        let l: Vec<LigneAppel> = lignes
            .iter()
            .filter(|(a, _)| *a == b.id)
            .map(|(_, l)| l.clone())
            .collect();
        let (r, _) = resume_de(b, &l, &tarifs);
        let garde = match f.etat.as_deref() {
            None | Some("") => true,
            Some("a_facturer") => matches!(r.etat.as_str(), "a_verifier" | "pret"),
            Some(e) => r.etat == e,
        };
        if garde {
            sortie.push(r);
        }
    }
    Ok(sortie)
}

pub async fn fiche(pool: &PgPool, id: i64) -> Result<FicheAppel, ErreurFacturation> {
    let mut conn = pool.acquire().await?;
    let b = sqlx::query_as!(
        Brut,
        r#"select a.id, a.numero, a.societe_id, s.raison_sociale as "societe?", s.emettrice as "emettrice?",
                  a.date_appel, a.source, a.statut, a.total_ht, a.total_tva, a.facture_id,
                  fe.numero as "facture_numero?", fe.statut as "facture_statut?", a.facture_externe,
                  (a.pdf_chemin is not null) as "avec_pdf!"
           from appel_ttm a
           left join societe s on s.id = a.societe_id
           left join facture_emise fe on fe.id = a.facture_id and fe.statut <> 'annulee'
           where a.id = $1"#,
        id
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let autres = sqlx::query!(
        "select compte, periode_debut, periode_fin, conditions, total_ttc, emetteur, document_id, note, cree_le
         from appel_ttm where id = $1",
        id
    )
    .fetch_one(&mut *conn)
    .await?;
    let lignes: Vec<LigneAppel> = lignes_des(&mut conn, &[id])
        .await?
        .into_iter()
        .map(|(_, l)| l)
        .collect();
    let tarifs = tarifs(&mut conn).await?;
    let (resume, alertes) = resume_de(&b, &lignes, &tarifs);
    Ok(FicheAppel {
        resume,
        compte: autres.compte,
        periode_debut: autres.periode_debut,
        periode_fin: autres.periode_fin,
        conditions: autres.conditions,
        total_tva: b.total_tva,
        total_ttc: autres.total_ttc,
        emetteur: autres.emetteur,
        document_id: autres.document_id,
        note: autres.note,
        facture_statut: b.facture_statut,
        lignes,
        alertes,
        cree_le: autres.cree_le,
    })
}

// --- Appel lu dans un document ---------------------------------------------------------------

/// Dossier des copies de PDF d'appel sous le volume des fichiers.
pub fn dossier_appels(racine: &Path) -> std::path::PathBuf {
    racine.join("appels-ttm")
}

fn ecrire_copie(racine: &Path, id: i64, contenu: &[u8]) -> anyhow::Result<(String, String)> {
    let dossier = dossier_appels(racine);
    std::fs::create_dir_all(&dossier)?;
    let relatif = format!("appels-ttm/{id}.pdf");
    let tmp = dossier.join(format!(".{id}.{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, contenu)?;
    std::fs::rename(&tmp, racine.join(&relatif))?;
    Ok((relatif, hex::encode(Sha256::digest(contenu))))
}

/// Résultat du rangement d'un document lu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rangement {
    /// Nouvel appel.
    Cree(i64),
    /// Même appel déjà connu (n° identique) : l'appel existant, rien de plus.
    Doublon(i64),
    /// Numéro illisible : rien n'est rangé, le document le dit.
    SansNumero,
}

/// Range l'appel que la lecture a reconnu dans un document (`document.type = 'appel_facture'`) :
/// fiche, lignes et copie du PDF. Un appel déjà connu (même n° de pièce) n'est pas recréé : s'il
/// n'avait pas de PDF ni de document, il prend ceux-ci. Rejouable (relecture).
pub async fn ranger_document(
    pool: &PgPool,
    racine: &Path,
    document_id: i64,
) -> anyhow::Result<Rangement> {
    let d = sqlx::query!(
        "select d.type, d.societe_id, d.resultat, d.message, p.rang, p.page_debut, p.page_fin,
                m.chemin_eml, m.expediteur
         from document d join piece_jointe p on p.id = d.piece_jointe_id join mail m on m.id = d.mail_id
         where d.id = $1",
        document_id
    )
    .fetch_optional(pool)
    .await?
    .context("document introuvable")?;
    if d.r#type.as_deref() != Some(TYPE_DOCUMENT) {
        anyhow::bail!("ce document n'est pas un appel à facture");
    }
    let lu: AppelLu = serde_json::from_value(d.resultat.unwrap_or(Value::Null))
        .context("résultat de lecture de l'appel")?;
    let Some(numero) = lu.numero() else {
        sqlx::query!(
            "update document set message = $2 where id = $1",
            document_id,
            "Appel à facture : n° de pièce illisible. Ajoutez l'appel au formulaire (Facturation > Appels TTM)."
        )
        .execute(pool)
        .await?;
        return Ok(Rangement::SansNumero);
    };
    let source = if d.expediteur == EXPEDITEUR_MANUEL {
        "pdf"
    } else {
        "mail"
    };
    let brut = tokio::fs::read(crate::stockage::chemin_absolu(racine, &d.chemin_eml)).await?;
    let (rang, pages) = (d.rang, d.page_debut.zip(d.page_fin));
    let pdf = tokio::task::spawn_blocking(move || {
        crate::lecture::decoupage::contenu_piece(&brut, rang, pages)
    })
    .await??;
    let existant = sqlx::query!(
        "select id, document_id, pdf_chemin from appel_ttm
         where numero_cle = upper(regexp_replace($1, '[^A-Za-z0-9]', '', 'g'))",
        numero
    )
    .fetch_optional(pool)
    .await?;
    let (id, cree) = match existant {
        Some(e) => {
            // Même appel déjà connu : complété seulement de ce qui lui manque.
            if e.document_id.is_none() || e.pdf_chemin.is_none() {
                let (chemin, sha) = {
                    let racine = racine.to_path_buf();
                    let pdf = pdf.clone();
                    tokio::task::spawn_blocking(move || ecrire_copie(&racine, e.id, &pdf)).await??
                };
                sqlx::query!(
                    "update appel_ttm set document_id = coalesce(document_id, $2),
                         pdf_chemin = coalesce(pdf_chemin, $3), pdf_sha256 = coalesce(pdf_sha256, $4),
                         modifie_le = now()
                     where id = $1",
                    e.id,
                    document_id,
                    chemin,
                    sha
                )
                .execute(pool)
                .await?;
            }
            (e.id, false)
        }
        None => {
            let mut tx = pool.begin().await?;
            let emetteur = json!({
                "nom": propre(&lu.emetteur.nom), "adresse": propre(&lu.emetteur.adresse),
                "tva": propre(&lu.emetteur.tva), "siret": propre(&lu.emetteur.siret),
            });
            let id = sqlx::query_scalar!(
                "insert into appel_ttm (numero, societe_id, date_appel, compte, periode_debut, periode_fin,
                                        conditions, total_ht, total_tva, total_ttc, emetteur, source, document_id)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                 on conflict do nothing returning id",
                numero,
                d.societe_id,
                lu.date(),
                propre(&lu.compte),
                date_lue(&lu.periode_debut),
                date_lue(&lu.periode_fin),
                propre(&lu.conditions),
                lu.montant_ht,
                lu.montant_tva,
                lu.montant_ttc,
                emetteur,
                source,
                document_id
            )
            .fetch_optional(&mut *tx)
            .await?;
            let Some(id) = id else {
                // Le même appel vient d'être rangé par une autre lecture en parallèle.
                tx.rollback().await?;
                let id = sqlx::query_scalar!(
                    "select id from appel_ttm
                     where numero_cle = upper(regexp_replace($1, '[^A-Za-z0-9]', '', 'g'))",
                    numero
                )
                .fetch_one(pool)
                .await?;
                return finir_rangement(pool, document_id, &numero, id, false).await;
            };
            ecrire_lignes(&mut tx, id, &lu.lignes_saisies())
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            journal::ecrire(
                &mut *tx,
                None,
                "appel_ttm_lecture",
                "appel_ttm",
                Some(id.to_string()),
                json!({"numero": numero, "document": document_id, "source": source}),
            )
            .await?;
            tx.commit().await?;
            let (chemin, sha) = {
                let racine = racine.to_path_buf();
                let pdf = pdf.clone();
                tokio::task::spawn_blocking(move || ecrire_copie(&racine, id, &pdf)).await??
            };
            sqlx::query!(
                "update appel_ttm set pdf_chemin = $2, pdf_sha256 = $3 where id = $1",
                id,
                chemin,
                sha
            )
            .execute(pool)
            .await?;
            (id, true)
        }
    };
    finir_rangement(pool, document_id, &numero, id, cree).await
}

async fn finir_rangement(
    pool: &PgPool,
    document_id: i64,
    numero: &str,
    id: i64,
    cree: bool,
) -> anyhow::Result<Rangement> {
    let message = if cree {
        format!("Appel à facture TTM n° {numero} : rangé dans Facturation > Appels TTM.")
    } else {
        format!(
            "Appel à facture TTM n° {numero} : déjà enregistré (même n° de pièce), pas de doublon."
        )
    };
    sqlx::query!(
        "update document set message = $2 where id = $1",
        document_id,
        message
    )
    .execute(pool)
    .await?;
    Ok(if cree {
        Rangement::Cree(id)
    } else {
        Rangement::Doublon(id)
    })
}

/// PDF d'un appel (la copie gardée), avec son nom de fichier.
pub async fn pdf_de(
    pool: &PgPool,
    racine: &Path,
    id: i64,
) -> Result<(Vec<u8>, String), ErreurFacturation> {
    let r = sqlx::query!(
        "select numero, pdf_chemin, pdf_sha256 from appel_ttm where id = $1",
        id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let (Some(chemin), Some(sha)) = (r.pdf_chemin, r.pdf_sha256) else {
        return Err(ErreurFacturation::Absente);
    };
    let contenu =
        std::fs::read(racine.join(&chemin)).with_context(|| format!("lecture de {chemin}"))?;
    if hex::encode(Sha256::digest(&contenu)) != sha {
        return Err(ErreurFacturation::Interne(anyhow::anyhow!(
            "le PDF de l'appel {} ne correspond plus à son empreinte",
            r.numero
        )));
    }
    let nom = format!(
        "appel-{}.pdf",
        r.numero
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect::<String>()
    );
    Ok((contenu, nom))
}

/// PDF de l'appel dont la facture `facture_id` est tirée : page jointe de la facture de rachat.
pub async fn annexe_de_facture(
    db: &mut PgConnection,
    racine: &Path,
    facture_id: i64,
) -> Result<Option<Vec<u8>>, ErreurFacturation> {
    let Some(a) = sqlx::query!(
        "select numero, pdf_chemin, pdf_sha256 from appel_ttm where facture_id = $1",
        facture_id
    )
    .fetch_optional(&mut *db)
    .await?
    else {
        return Ok(None);
    };
    let (Some(chemin), Some(sha)) = (a.pdf_chemin, a.pdf_sha256) else {
        return Ok(None);
    };
    let contenu =
        std::fs::read(racine.join(&chemin)).with_context(|| format!("lecture de {chemin}"))?;
    if hex::encode(Sha256::digest(&contenu)) != sha {
        return Err(ErreurFacturation::Interne(anyhow::anyhow!(
            "le PDF de l'appel {} ne correspond plus à son empreinte",
            a.numero
        )));
    }
    Ok(Some(contenu))
}

/// Nom lisible de l'appel joint à un mail : « Appel TTM 07-26110119.pdf ».
pub fn nom_piece_appel(numero: &str) -> String {
    let propre: String = numero
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    format!("Appel TTM {propre}.pdf")
}

/// Pièces jointes en plus du PDF d'une facture : le PDF d'origine des appels TTM dont elle est
/// tirée (relu avec son empreinte). Vide pour un avoir, une facture sans appel, ou un appel saisi
/// à la main (sans PDF). Utilisé par l'envoi au client, l'envoi groupé, la relance et l'essai.
pub async fn pieces_jointes_de_facture(
    pool: &PgPool,
    racine: &Path,
    facture_id: i64,
) -> Result<Vec<(String, Vec<u8>)>, ErreurFacturation> {
    let appels = sqlx::query!(
        "select numero, pdf_chemin, pdf_sha256 from appel_ttm where facture_id = $1 order by id",
        facture_id
    )
    .fetch_all(pool)
    .await?;
    let mut v = Vec::new();
    for a in appels {
        let (Some(chemin), Some(sha)) = (a.pdf_chemin, a.pdf_sha256) else {
            continue;
        };
        let contenu =
            std::fs::read(racine.join(&chemin)).with_context(|| format!("lecture de {chemin}"))?;
        if hex::encode(Sha256::digest(&contenu)) != sha {
            return Err(ErreurFacturation::Interne(anyhow::anyhow!(
                "le PDF de l'appel {} ne correspond plus à son empreinte",
                a.numero
            )));
        }
        v.push((nom_piece_appel(&a.numero), contenu));
    }
    Ok(v)
}

/// Ce que l'aperçu d'envoi annonce : les noms des appels qui seront joints, et un avertissement
/// quand une facture de rachat n'a pas de PDF d'appel à joindre.
pub async fn pieces_annoncees(
    pool: &PgPool,
    facture_id: i64,
) -> sqlx::Result<(Vec<String>, Vec<String>)> {
    let appels = sqlx::query!(
        "select numero, pdf_chemin is not null as \"avec_pdf!\" from appel_ttm where facture_id = $1 order by id",
        facture_id
    )
    .fetch_all(pool)
    .await?;
    let rachat = sqlx::query_scalar!(
        "select nature = 'rachat' as \"r!\" from facture_emise where id = $1",
        facture_id
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);
    let mut noms = Vec::new();
    let mut avert = Vec::new();
    for a in appels {
        if a.avec_pdf {
            noms.push(nom_piece_appel(&a.numero));
        } else {
            avert.push(format!(
                "l'appel TTM {} n'a pas de PDF : seul le PDF de la facture sera joint",
                a.numero
            ));
        }
    }
    if rachat && noms.is_empty() && avert.is_empty() {
        avert.push(
            "facture de rachat sans appel TTM lié : seul le PDF de la facture sera joint".into(),
        );
    }
    Ok((noms, avert))
}

// --- PDF déposé à la main -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Depot {
    pub document_id: i64,
    /// Ce PDF avait déjà été déposé : rien n'est relu.
    pub deja: bool,
}

/// Dépose le PDF d'un appel : il entre dans la chaîne de lecture comme un mail reçu (un mail
/// fabriqué, expéditeur [`EXPEDITEUR_MANUEL`], le PDF en pièce jointe), puis la lecture le range dans
/// les appels. Le même fichier déposé deux fois ne donne qu'un document.
pub async fn deposer_pdf(
    pool: &PgPool,
    racine: &Path,
    par: i64,
    nom: &str,
    contenu: Vec<u8>,
) -> Result<Depot, ErreurFacturation> {
    use lettre::message::header::ContentType;
    use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};

    if contenu.len() > TAILLE_MAX {
        return Err(ErreurFacturation::Donnees(
            "PDF trop gros (10 Mo au plus)".into(),
        ));
    }
    if !contenu.starts_with(b"%PDF") {
        return Err(ErreurFacturation::Donnees(
            "ce fichier n'est pas un PDF (photo ou scan : saisissez l'appel au formulaire)".into(),
        ));
    }
    let nom_propre: String = nom
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(80)
        .collect();
    let nom_propre = if nom_propre.is_empty() {
        "appel.pdf".into()
    } else {
        nom_propre
    };
    let sha = hex::encode(Sha256::digest(&contenu));
    let message_id = format!("appel-ttm.{}@gmflow.invalid", &sha[..32]);
    let brut = {
        let de = Mailbox::new(
            Some("Appel TTM (ajouté à la main)".into()),
            EXPEDITEUR_MANUEL.parse().expect("adresse fixe valide"),
        );
        let a: Mailbox = "gmflow@gmflow.invalid"
            .parse()
            .expect("adresse fixe valide");
        lettre::Message::builder()
            .from(de)
            .to(a)
            .subject(format!(
                "Appel à facture TTM ajouté à la main : {nom_propre}"
            ))
            .message_id(Some(format!("<{message_id}>")))
            .multipart(
                MultiPart::mixed()
                    .singlepart(SinglePart::plain(
                        "Appel à facture TTM déposé dans GMFlow.".to_string(),
                    ))
                    .singlepart(Attachment::new(nom_propre.clone()).body(
                        contenu,
                        ContentType::parse("application/pdf").expect("type fixe"),
                    )),
            )
            .map_err(|e| ErreurFacturation::Interne(e.into()))?
            .formatted()
    };
    let racine_eml = racine.to_path_buf();
    let (chemin, sha_eml, brut) = tokio::task::spawn_blocking(move || {
        crate::stockage::ecrire_eml(&racine_eml, &brut).map(|(c, s)| (c, s, brut))
    })
    .await
    .map_err(|e| ErreurFacturation::Interne(e.into()))?
    .map_err(|e| ErreurFacturation::Interne(e.into()))?;
    let d = crate::eml::decouper(&brut).map_err(|e| ErreurFacturation::Interne(e.into()))?;
    // Même fichier déjà déposé (le mail fabriqué porte la date du jour : seul le Message-ID, tiré du
    // contenu, le reconnaît).
    if let Some(document_id) = sqlx::query_scalar!(
        "select d.id from document d join mail m on m.id = d.mail_id
         where m.message_id = $1 order by d.id limit 1",
        d.message_id
    )
    .fetch_optional(pool)
    .await?
    {
        return Ok(Depot {
            document_id,
            deja: true,
        });
    }
    let mut tx = pool.begin().await?;
    let mail_id = sqlx::query_scalar!(
        "insert into mail (message_id, empreinte_contenu, expediteur, destinataires, objet, date_mail,
                           corps_texte, chemin_eml, sha256, taille, categorie, categorie_par, tri_etat, trie_le)
         values ($1, $2, $3, $4, $5, now(), $6, $7, $8, $9, 'document_seul', 'regle', 'trie', now())
         on conflict (message_id, empreinte_contenu) do nothing returning id",
        d.message_id,
        d.empreinte_contenu,
        d.expediteur,
        &d.destinataires,
        d.objet,
        d.corps_texte.replace('\0', ""),
        chemin,
        sha_eml,
        brut.len() as i64
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(mail_id) = mail_id else {
        // Déjà déposé : le document existe.
        let doc = sqlx::query_scalar!(
            "select d.id from document d join mail m on m.id = d.mail_id
             where m.message_id = $1 order by d.id limit 1",
            d.message_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        return match doc {
            Some(document_id) => Ok(Depot {
                document_id,
                deja: true,
            }),
            None => Err(ErreurFacturation::Etat(
                "ce PDF vient d'être déposé : la lecture démarre".into(),
            )),
        };
    };
    let mut piece_id = None;
    for p in &d.pieces {
        piece_id = Some(
            sqlx::query_scalar!(
                "insert into piece_jointe (mail_id, rang, nom, type_mime, taille, sha256)
                 values ($1, $2, $3, $4, $5, $6) returning id",
                mail_id,
                p.rang,
                p.nom,
                p.type_mime,
                p.taille,
                p.sha256
            )
            .fetch_one(&mut *tx)
            .await?,
        );
    }
    let piece_id = piece_id
        .ok_or_else(|| ErreurFacturation::Interne(anyhow::anyhow!("pièce jointe absente")))?;
    let piece_sha = d
        .pieces
        .first()
        .map(|p| p.sha256.clone())
        .unwrap_or_default();
    let document_id = sqlx::query_scalar!(
        "insert into document (piece_jointe_id, mail_id, sha256) values ($1, $2, $3) returning id",
        piece_id,
        mail_id,
        piece_sha
    )
    .fetch_one(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(par),
        "appel_ttm_depot",
        "document",
        Some(document_id.to_string()),
        json!({"nom": nom_propre}),
    )
    .await?;
    tx.commit().await?;
    if let Err(e) =
        crate::file::pousser_lecture_auto(pool, document_id, crate::file::PRIORITE_HUMAIN).await
    {
        // La pompe du worker le reprendra.
        tracing::warn!(document = document_id, erreur = ?e, "mise en file de la lecture de l'appel impossible");
    }
    Ok(Depot {
        document_id,
        deja: false,
    })
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "DepotAppelTtm")
)]
pub struct DepotSuivi {
    pub document_id: i64,
    pub nom: String,
    /// État de la lecture : `a_lire`, `en_cours`, `lu`, `ignore`, `erreur`.
    pub etat: String,
    pub message: Option<String>,
    pub appel_id: Option<i64>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub depose_le: time::OffsetDateTime,
}

/// Les derniers PDF déposés à la main et ce que la lecture en a fait.
/// `societe_id` : seulement les dépôts dont l'appel lu est de cette société, plus ceux pas encore
/// lus (leur société n'est pas connue).
pub async fn depots_recents(
    pool: &PgPool,
    societe_id: Option<i64>,
    limite: i64,
) -> Result<Vec<DepotSuivi>, ErreurFacturation> {
    Ok(sqlx::query!(
        r#"select d.id, p.nom, d.etat, d.message, m.recu_le,
                  (select a.id from appel_ttm a where a.document_id = d.id) as "appel_id?"
           from document d join piece_jointe p on p.id = d.piece_jointe_id join mail m on m.id = d.mail_id
           where m.expediteur = $1
             and ($3::bigint is null
                  or not exists (select 1 from appel_ttm a where a.document_id = d.id)
                  or exists (select 1 from appel_ttm a where a.document_id = d.id and a.societe_id = $3))
           order by d.id desc limit $2"#,
        EXPEDITEUR_MANUEL,
        limite,
        societe_id
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| DepotSuivi {
        document_id: r.id,
        nom: r.nom,
        etat: r.etat,
        message: r.message,
        appel_id: r.appel_id,
        depose_le: r.recu_le,
    })
    .collect())
}

// --- Tarifs -----------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "TarifRachat"))]
pub struct TarifFiche {
    pub id: i64,
    pub matiere: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub prix_tonne: Decimal,
    #[serde(with = "date_iso")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub debut: Date,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub fin: Option<Date>,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "EntreeTarifRachat", optional_fields = nullable))]
pub struct EntreeTarif {
    pub matiere: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub prix_tonne: Decimal,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub debut: Option<Date>,
    #[serde(default, with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub fin: Option<Date>,
}

pub async fn lister_tarifs(pool: &PgPool) -> Result<Vec<TarifFiche>, ErreurFacturation> {
    Ok(sqlx::query!(
        "select id, matiere, prix_tonne, debut, fin from tarif_rachat order by lower(matiere), debut desc"
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|t| TarifFiche {
        id: t.id,
        matiere: t.matiere,
        prix_tonne: t.prix_tonne,
        debut: t.debut,
        fin: t.fin,
    })
    .collect())
}

/// Ajoute un tarif (une matière a un seul tarif par date de début : le même début le remplace).
pub async fn enregistrer_tarif(
    pool: &PgPool,
    par: i64,
    t: EntreeTarif,
) -> Result<i64, ErreurFacturation> {
    let matiere = t.matiere.trim().to_string();
    if matiere.is_empty() {
        return Err(ErreurFacturation::Donnees("matière obligatoire".into()));
    }
    if t.prix_tonne < Decimal::ZERO || crate::montant::prix(t.prix_tonne).is_none() {
        return Err(ErreurFacturation::Donnees(
            "prix à la tonne invalide".into(),
        ));
    }
    let debut = t.debut.unwrap_or(time::macros::date!(2000 - 01 - 01));
    if t.fin.is_some_and(|f| f < debut) {
        return Err(ErreurFacturation::Donnees("fin avant le début".into()));
    }
    let id = sqlx::query_scalar!(
        "insert into tarif_rachat (matiere, prix_tonne, debut, fin) values ($1, $2, $3, $4)
         on conflict (lower(btrim(matiere)), debut) do update set prix_tonne = excluded.prix_tonne, fin = excluded.fin
         returning id",
        matiere,
        t.prix_tonne,
        debut,
        t.fin
    )
    .fetch_one(pool)
    .await?;
    journal::ecrire(
        pool,
        Some(par),
        "tarif_rachat_enregistre",
        "tarif_rachat",
        Some(id.to_string()),
        json!({"matiere": matiere, "prix_tonne": t.prix_tonne}),
    )
    .await?;
    Ok(id)
}

pub async fn supprimer_tarif(pool: &PgPool, par: i64, id: i64) -> Result<(), ErreurFacturation> {
    let r = sqlx::query!("delete from tarif_rachat where id = $1", id)
        .execute(pool)
        .await?;
    if r.rows_affected() == 0 {
        return Err(ErreurFacturation::Absente);
    }
    journal::ecrire(
        pool,
        Some(par),
        "tarif_rachat_supprime",
        "tarif_rachat",
        Some(id.to_string()),
        json!({}),
    )
    .await?;
    Ok(())
}

// --- Facture de rachat -----------------------------------------------------------------------

/// Dernier jour du mois qui suit de 45 jours la date : « 45 jours fin de mois ».
pub fn echeance_45_fin_de_mois(date: Date) -> Date {
    let apres = date + time::Duration::days(45);
    let jours = time::util::days_in_month(apres.month(), apres.year());
    Date::from_calendar_date(apres.year(), apres.month(), jours).unwrap_or(apres)
}

fn fr_date(d: Date) -> String {
    format!("{:02}/{:02}/{:04}", d.day(), u8::from(d.month()), d.year())
}

fn tva_compacte(t: &str) -> String {
    t.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Le client TTM : le client déjà connu (même n° de TVA, sinon nom « TTM »), sinon créé depuis
/// l'identité imprimée sur l'appel (nom, adresse, TVA, SIRET), lié à la fiche fournisseur TTM.
async fn client_ttm(
    tx: &mut PgConnection,
    emetteur: &Value,
) -> Result<(i64, bool), ErreurFacturation> {
    let tva = emetteur["tva"]
        .as_str()
        .map(tva_compacte)
        .filter(|t| !t.is_empty());
    if let Some(t) = &tva
        && let Some(id) = sqlx::query_scalar!(
            "select id from client_facture
             where not archive and upper(regexp_replace(coalesce(tva, ''), '[^A-Za-z0-9]', '', 'g')) = $1
             order by id limit 1",
            t
        )
        .fetch_optional(&mut *tx)
        .await?
    {
        return Ok((id, false));
    }
    if let Some(id) = sqlx::query_scalar!(
        "select id from client_facture where not archive and raison_sociale ilike 'TTM%' order by id limit 1"
    )
    .fetch_optional(&mut *tx)
    .await?
    {
        return Ok((id, false));
    }
    // Appel saisi à la main : l'identité de TTM est celle du dernier appel lu qui la portait.
    let connu: Option<Value> = if emetteur["adresse"]
        .as_str()
        .is_some_and(|a| !a.trim().is_empty())
    {
        None
    } else {
        sqlx::query_scalar!(
            "select emetteur from appel_ttm where coalesce(btrim(emetteur->>'adresse'), '') <> ''
             order by id desc limit 1"
        )
        .fetch_optional(&mut *tx)
        .await?
    };
    let emetteur = connu.as_ref().unwrap_or(emetteur);
    let tva = emetteur["tva"]
        .as_str()
        .map(tva_compacte)
        .filter(|t| !t.is_empty());
    let nom = emetteur["nom"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    let adresse = emetteur["adresse"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    let (Some(nom), Some(adresse)) = (nom, adresse) else {
        return Err(ErreurFacturation::Donnees(
            "client TTM introuvable : créez-le (Réglages > Facturation > Clients) avec son adresse et son n° de TVA".into(),
        ));
    };
    let siret = emetteur["siret"]
        .as_str()
        .map(|s| s.chars().filter(char::is_ascii_digit).collect::<String>())
        .filter(|s| !s.is_empty());
    let fournisseur = sqlx::query_scalar!(
        "select id from fournisseur where fusionne_dans is null and (nom_normalise like 'ttm%'
             or ($1::text is not null and tva = $1)) order by id limit 1",
        tva
    )
    .fetch_optional(&mut *tx)
    .await?;
    let id = sqlx::query_scalar!(
        "insert into client_facture (raison_sociale, adresse, siret, tva, fournisseur_id)
         values ($1, $2, $3, $4, $5) returning id",
        nom,
        adresse,
        siret,
        emetteur["tva"].as_str().map(str::trim),
        fournisseur
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok((id, true))
}

/// Crée le brouillon de la facture de rachat d'un appel : émetteur = la société du magasin, client =
/// TTM, une ligne par matière (tonnes × prix), TVA 0 % en autoliquidation, échéance 45 jours fin de
/// mois, appel cité en mention et joint en page 2 à l'émission. Daté du jour (`aujourdhui`) : on ne
/// date pas une facture dans le passé, les numéros suivent l'ordre des dates.
pub async fn creer_facture(
    pool: &PgPool,
    par: i64,
    id: i64,
    aujourdhui: Date,
) -> Result<i64, ErreurFacturation> {
    let fiche = fiche(pool, id).await?;
    match fiche.resume.etat.as_str() {
        "brouillon" | "facturee" => {
            return Err(ErreurFacturation::Etat(
                "une facture est déjà tirée de cet appel".into(),
            ));
        }
        "deja_facture" => {
            return Err(ErreurFacturation::Etat(
                "appel marqué déjà facturé hors GMFlow : rouvrez-le pour le refacturer".into(),
            ));
        }
        "ecarte" => {
            return Err(ErreurFacturation::Etat(
                "appel écarté : rouvrez-le d'abord".into(),
            ));
        }
        _ => {}
    }
    let bloquantes: Vec<&str> = fiche
        .alertes
        .iter()
        .filter(|a| a.gravite == "bloquant")
        .map(|a| a.message.as_str())
        .collect();
    if !bloquantes.is_empty() {
        return Err(ErreurFacturation::Donnees(format!(
            "appel à compléter avant de facturer : {}",
            bloquantes.join(" ; ")
        )));
    }
    let societe_id = fiche
        .resume
        .societe_id
        .ok_or_else(|| ErreurFacturation::Donnees("société du magasin à choisir".into()))?;
    let mut tx = pool.begin().await?;
    // Verrou : un seul brouillon par appel, même sur deux clics simultanés.
    sqlx::query_scalar!("select id from appel_ttm where id = $1 for update", id)
        .fetch_one(&mut *tx)
        .await?;
    if facture_active(&mut tx, id).await?.is_some() {
        return Err(ErreurFacturation::Etat(
            "une facture est déjà tirée de cet appel".into(),
        ));
    }
    let (client_id, _) = client_ttm(&mut tx, &fiche.emetteur).await?;
    tx.commit().await?;

    let date_appel = fiche.resume.date_appel;
    let mut mention = format!("Votre appel de facture n° {}", fiche.resume.numero);
    if let Some(d) = date_appel {
        mention.push_str(&format!(" du {}", fr_date(d)));
    }
    mention.push('.');
    let lignes = fiche
        .lignes
        .iter()
        .map(|l| EntreeLigne {
            designation: l.matiere.clone(),
            detail: Some(match l.date_ligne {
                Some(d) => format!("Enlèvement du {}", fr_date(d)),
                None => format!("Appel de facture n° {}", fiche.resume.numero),
            }),
            quantite: l.quantite.unwrap_or_default(),
            unite: Some(l.unite.clone()),
            prix_unitaire_ht: l.prix_tonne.unwrap_or_default(),
            taux_tva: Decimal::ZERO,
        })
        .collect();
    let conditions = fiche
        .conditions
        .clone()
        .filter(|c| !c.trim().is_empty())
        .unwrap_or_else(|| CONDITIONS_DEFAUT.into());
    let entree = EntreeFacture {
        societe_id,
        client_id,
        nature: Some("rachat".into()),
        categorie: Some("livraison".into()),
        date_facture: aujourdhui,
        date_echeance: Some(echeance_45_fin_de_mois(aujourdhui)),
        conditions: Some(conditions),
        periode_debut: fiche.periode_debut,
        periode_fin: fiche.periode_fin,
        autoliquidation: true,
        mentions: Some(mention),
        lignes,
    };
    let facture_id = base::creer_brouillon(pool, par, entree).await?;
    let lie = sqlx::query!(
        "update appel_ttm set facture_id = $2, modifie_le = now()
         where id = $1 and (facture_id is null or not exists
            (select 1 from facture_emise f where f.id = appel_ttm.facture_id and f.statut <> 'annulee'))",
        id,
        facture_id
    )
    .execute(pool)
    .await?;
    if lie.rows_affected() == 0 {
        // Perdu une course : le brouillon qu'on vient de créer n'a pas de raison d'être.
        let _ = base::supprimer_brouillon(pool, par, facture_id).await;
        return Err(ErreurFacturation::Etat(
            "une facture est déjà tirée de cet appel".into(),
        ));
    }
    sqlx::query!(
        "update facture_emise set appel_document_id = $2 where id = $1",
        facture_id,
        fiche.document_id
    )
    .execute(pool)
    .await?;
    journal::ecrire(
        pool,
        Some(par),
        "appel_ttm_facture",
        "appel_ttm",
        Some(id.to_string()),
        json!({"facture": facture_id, "autoliquidation": MENTION_AUTOLIQUIDATION}),
    )
    .await?;
    Ok(facture_id)
}

// --- Solde mensuel --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "SoldeTtmMois"))]
pub struct SoldeMois {
    pub societe_id: i64,
    pub societe: String,
    /// `AAAA-MM`.
    pub mois: String,
    /// Collecte facturée par TTM (factures reçues moins avoirs), HT.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub collecte_ht: Decimal,
    /// Rachat facturé à TTM (factures émises moins avoirs, et appels déjà facturés hors GMFlow), HT.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub rachat_ht: Decimal,
    /// Rachat moins collecte : positif = TTM nous doit, négatif = nous devons à TTM.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub solde_ht: Decimal,
    pub pieces_collecte: Vec<i64>,
    pub appels: Vec<i64>,
    /// Appels du mois pas encore facturés ni écartés (hors solde).
    pub appels_a_facturer: i32,
}

fn entree<'a>(
    table: &'a mut std::collections::BTreeMap<(String, i64), SoldeMois>,
    mois: &str,
    id: i64,
    nom: &str,
) -> &'a mut SoldeMois {
    table
        .entry((mois.to_string(), id))
        .or_insert_with(|| SoldeMois {
            societe_id: id,
            societe: nom.to_string(),
            mois: mois.to_string(),
            collecte_ht: Decimal::ZERO,
            rachat_ht: Decimal::ZERO,
            solde_ht: Decimal::ZERO,
            pieces_collecte: vec![],
            appels: vec![],
            appels_a_facturer: 0,
        })
}

/// Solde TTM par société et par mois de l'année. La collecte vient des factures reçues du fournisseur
/// TTM (reconnu par son n° de TVA, vu sur les appels et chez le client TTM, ou son nom), rangée au
/// mois de leur date ; le rachat, des factures émises tirées d'appels (rangées au mois de l'appel)
/// et des appels déjà facturés hors GMFlow. TTM règle par virement : aucune compensation.
pub async fn solde(pool: &PgPool, annee: i32) -> Result<Vec<SoldeMois>, ErreurFacturation> {
    let debut = Date::from_calendar_date(annee, time::Month::January, 1)
        .map_err(|_| ErreurFacturation::Donnees("année invalide".into()))?;
    let fin = Date::from_calendar_date(annee + 1, time::Month::January, 1)
        .map_err(|_| ErreurFacturation::Donnees("année invalide".into()))?;
    let mut conn = pool.acquire().await?;
    let tvas: Vec<String> = sqlx::query_scalar!(
        r#"select distinct upper(regexp_replace(t, '[^A-Za-z0-9]', '', 'g')) as "t!" from (
               select emetteur->>'tva' as t from appel_ttm
               union all select tva from client_facture where raison_sociale ilike 'TTM%') x
           where t is not null and btrim(t) <> ''"#
    )
    .fetch_all(&mut *conn)
    .await?;
    let collecte = sqlx::query!(
        r#"select d.id, d.societe_id as "societe_id!", s.raison_sociale as "societe!",
                  to_char(d.date_document, 'YYYY-MM') as "mois!",
                  case when d.type = 'avoir' then -coalesce(d.montant_ht, 0) else coalesce(d.montant_ht, 0) end as "ht!"
           from document d join societe s on s.id = d.societe_id
           where d.etat = 'lu' and d.type in ('facture', 'avoir') and d.societe_id is not null
             and d.date_document >= $1 and d.date_document < $2
             and (d.fournisseur_nom ilike 'ttm%'
                  or upper(regexp_replace(coalesce(d.fournisseur_tva, ''), '[^A-Za-z0-9]', '', 'g')) = any($3))"#,
        debut,
        fin,
        &tvas
    )
    .fetch_all(&mut *conn)
    .await?;
    let appels = sqlx::query!(
        r#"select a.id, a.societe_id as "societe_id!", s.raison_sociale as "societe!",
                  to_char(a.date_appel, 'YYYY-MM') as "mois!", a.statut,
                  f.statut as "facture_statut?",
                  coalesce(f.total_ht, a.total_ht, 0) as "ht!"
           from appel_ttm a join societe s on s.id = a.societe_id
           left join facture_emise f on f.id = a.facture_id and f.statut <> 'annulee'
           where a.date_appel >= $1 and a.date_appel < $2"#,
        debut,
        fin
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut table: std::collections::BTreeMap<(String, i64), SoldeMois> = Default::default();
    for c in &collecte {
        let e = entree(&mut table, &c.mois, c.societe_id, &c.societe);
        e.collecte_ht += c.ht;
        e.pieces_collecte.push(c.id);
    }
    for a in &appels {
        let e = entree(&mut table, &a.mois, a.societe_id, &a.societe);
        match (a.statut.as_str(), a.facture_statut.as_deref()) {
            ("ecarte", _) => {}
            ("deja_facture", _) => {
                e.rachat_ht += a.ht;
                e.appels.push(a.id);
            }
            (_, Some("emise" | "envoyee" | "payee")) => {
                e.rachat_ht += a.ht;
                e.appels.push(a.id);
            }
            _ => e.appels_a_facturer += 1,
        }
    }
    let mut v: Vec<SoldeMois> = table.into_values().collect();
    for e in &mut v {
        e.solde_ht = e.rachat_ht - e.collecte_ht;
    }
    v.sort_by(|a, b| a.mois.cmp(&b.mois).then(a.societe.cmp(&b.societe)));
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn ligne(q: Option<Decimal>, p: Option<Decimal>, m: Option<Decimal>) -> LigneAppel {
        LigneAppel {
            id: 1,
            rang: 1,
            date_ligne: Some(date!(2026 - 11 - 17)),
            matiere: "CARTON".into(),
            quantite: q,
            unite: "T".into(),
            prix_tonne: p,
            montant_ht: m,
        }
    }

    fn controle(l: &[LigneAppel], total: Option<Decimal>, tarifs: &[Tarif]) -> Vec<Alerte> {
        alertes(
            &AppelAControler {
                societe_id: Some(1),
                societe_emettrice: true,
                date_appel: Some(date!(2026 - 11 - 30)),
                total_ht: total,
                total_tva: Some(Decimal::ZERO),
                lignes: l,
            },
            tarifs,
        )
    }

    #[test]
    fn reconnait_le_titre_de_l_appel() {
        assert!(est_un_appel(
            "                APPEL  DE\nFACTURE\nCOMPTE FOURNIS"
        ));
        assert!(!est_un_appel("FACTURE FV 07-26101131\nCollecte"));
        // Cité plus bas dans une facture : pas un appel.
        assert!(!est_un_appel(&format!(
            "FACTURE\n{}\nVotre appel de facture n° 1",
            " ".repeat(2000)
        )));
    }

    #[test]
    fn appel_modele_sans_alerte() {
        let l = [ligne(Some(dec!(3.520)), Some(dec!(38)), Some(dec!(133.76)))];
        assert!(controle(&l, Some(dec!(133.76)), &[]).is_empty());
    }

    #[test]
    fn rien_n_est_invente() {
        let a = controle(&[ligne(None, Some(dec!(38)), None)], None, &[]);
        assert!(
            a.iter()
                .any(|a| a.code == "poids_absent" && a.gravite == "bloquant")
        );
        let a = controle(&[ligne(Some(dec!(3.52)), None, None)], None, &[]);
        assert!(a.iter().any(|a| a.code == "prix_absent"));
        assert!(
            controle(&[], None, &[])
                .iter()
                .any(|a| a.code == "aucune_ligne")
        );
    }

    #[test]
    fn incoherences_de_montant() {
        let a = controle(
            &[ligne(Some(dec!(3.520)), Some(dec!(38)), Some(dec!(150)))],
            None,
            &[],
        );
        assert!(a.iter().any(|a| a.code == "montant_incoherent"));
        let a = controle(
            &[ligne(Some(dec!(3.520)), Some(dec!(38)), Some(dec!(133.76)))],
            Some(dec!(140)),
            &[],
        );
        assert!(a.iter().any(|a| a.code == "total_incoherent"));
    }

    #[test]
    fn ecart_au_tarif_connu() {
        let t = [Tarif {
            matiere: "Carton".into(),
            prix_tonne: dec!(40),
            debut: date!(2026 - 01 - 01),
            fin: None,
        }];
        let a = controle(
            &[ligne(Some(dec!(3.520)), Some(dec!(38)), Some(dec!(133.76)))],
            None,
            &t,
        );
        assert!(
            a.iter()
                .any(|a| a.code == "ecart_tarif" && a.gravite == "avertissement")
        );
        // Un tarif d'une autre période ne compte pas.
        let t2 = [Tarif {
            fin: Some(date!(2026 - 06 - 30)),
            ..t[0].clone()
        }];
        assert!(
            controle(
                &[ligne(Some(dec!(3.520)), Some(dec!(38)), Some(dec!(133.76)))],
                None,
                &t2
            )
            .is_empty()
        );
    }

    #[test]
    fn echeance_45_jours_fin_de_mois() {
        // 10/12/2026 + 45 jours = 24/01/2027 -> 31/01/2027.
        assert_eq!(
            echeance_45_fin_de_mois(date!(2026 - 12 - 10)),
            date!(2027 - 01 - 31)
        );
        // 30/11/2026 + 45 = 14/01/2027 -> 31/01/2027.
        assert_eq!(
            echeance_45_fin_de_mois(date!(2026 - 11 - 30)),
            date!(2027 - 01 - 31)
        );
        // 01/01/2027 + 45 = 15/02/2027 -> 28/02/2027.
        assert_eq!(
            echeance_45_fin_de_mois(date!(2027 - 01 - 01)),
            date!(2027 - 02 - 28)
        );
    }

    #[test]
    fn reponse_de_claude_lue() {
        let v = json!({
            "numero": "07-26110119", "date": "2026-11-30", "compte": "401FRODIS",
            "periode_debut": null, "periode_fin": null, "conditions": "Virement à 45 jours fin de mois",
            "lignes": [{"date": "2026-11-17", "matiere": "CARTON", "quantite": 3.52, "unite": "T",
                        "prix_tonne": 38.0, "montant_ht": 133.76}],
            "montant_ht": 133.76, "montant_tva": 0, "montant_ttc": 133.76,
            "emetteur": {"nom": "TTM Environnement 54", "adresse": null, "tva": "FR16451274815", "siret": null},
            "destinataire": {"nom": "FROUARD DISTRIBUTION", "tva": "FR28478693518"}
        });
        let a = AppelLu::depuis_reponse(&v).unwrap();
        assert_eq!(a.numero().as_deref(), Some("07-26110119"));
        assert_eq!(a.date(), Some(date!(2026 - 11 - 30)));
        assert_eq!(a.lignes[0].quantite, Some(dec!(3.52)));
        assert_eq!(
            a.lignes_saisies()[0].date_ligne,
            Some(date!(2026 - 11 - 17))
        );
    }
}
