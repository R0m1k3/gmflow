//! RTMP : rémunération mensuelle du mandat de présidence (lot 2 du module Facturation).
//!
//! MS CONSULTANTS facture chaque mois NANCY DIFFUSION et FROUARD DISTRIBUTION : CA TTC du mois du
//! magasin (Phénix) × 1,2 %, TVA 20 %. Un **contrat** (`contrat_facture`) lie l'émettrice, le client,
//! le taux et le site Phénix. « Préparer le mois » lit le CA dans Apiflow
//! (`/api/performance/ca?groupBy=mois&site=…`), laisse le corriger, puis crée un brouillon par
//! contrat, d'un seul coup ; une seule facture par contrat et par mois (index unique de la base).
//! Le rappel du 1er du mois (`rappel_du`) est envoyé par le worker.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::{Date, Month};

use crate::articles_magasin::Source;
use crate::montant::{self, Decimal};

use super::base::{self, EntreeFacture, EntreeLigne, ErreurFacturation};
use super::calcul;
use super::modele::LigneFacture;

/// Plafond d'un CA mensuel saisi (garde-fou contre une faute de frappe).
const CA_MAX: i64 = 99_999_999;

fn donnees(m: impl Into<String>) -> ErreurFacturation {
    ErreurFacturation::Donnees(m.into())
}

// ---------- Mois ----------

/// Premier jour du mois qui précède `aujourdhui` (le mois écoulé, celui qu'on facture).
pub fn mois_ecoule(aujourdhui: Date) -> Date {
    let (a, m) = if aujourdhui.month() == Month::January {
        (aujourdhui.year() - 1, Month::December)
    } else {
        (aujourdhui.year(), aujourdhui.month().previous())
    };
    Date::from_calendar_date(a, m, 1).expect("1er du mois")
}

/// « 2026-11 » → 1er novembre 2026.
pub fn lire_mois(texte: &str) -> Result<Date, ErreurFacturation> {
    Date::parse(
        &format!("{}-01", texte.trim()),
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .map_err(|_| donnees("mois : AAAA-MM attendu"))
}

pub fn texte_mois(mois: Date) -> String {
    format!("{:04}-{:02}", mois.year(), u8::from(mois.month()))
}

pub fn dernier_jour(mois: Date) -> Date {
    let suivant = if mois.month() == Month::December {
        Date::from_calendar_date(mois.year() + 1, Month::January, 1)
    } else {
        Date::from_calendar_date(mois.year(), mois.month().next(), 1)
    }
    .expect("1er du mois suivant");
    suivant.previous_day().expect("jour précédent")
}

fn nom_mois(m: Month) -> &'static str {
    match m {
        Month::January => "janvier",
        Month::February => "février",
        Month::March => "mars",
        Month::April => "avril",
        Month::May => "mai",
        Month::June => "juin",
        Month::July => "juillet",
        Month::August => "août",
        Month::September => "septembre",
        Month::October => "octobre",
        Month::November => "novembre",
        Month::December => "décembre",
    }
}

/// « novembre 2026 ».
pub fn mois_en_lettres(mois: Date) -> String {
    format!("{} {}", nom_mois(mois.month()), mois.year())
}

// ---------- Contrats ----------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "ContratRtmp"))]
pub struct Contrat {
    pub id: i64,
    pub societe_id: i64,
    pub societe: String,
    pub client_id: i64,
    pub client: String,
    pub designation: String,
    pub reference: String,
    /// `ca_ttc` (net des retours) ou `ca_ttc_brut`.
    pub base: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux_tva: Decimal,
    /// Site Phénix saisi sur le contrat.
    pub code_site: Option<String>,
    /// Site utilisé : celui du contrat, sinon celui de la société cliente.
    pub site_effectif: Option<String>,
    pub echeance_jours: i32,
    pub actif: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "EntreeContratRtmp", optional_fields = nullable))]
pub struct EntreeContrat {
    pub societe_id: i64,
    pub client_id: i64,
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub taux_tva: Decimal,
    #[serde(default)]
    pub code_site: Option<String>,
    #[serde(default)]
    pub echeance_jours: Option<i32>,
    #[serde(default)]
    pub actif: Option<bool>,
}

fn propre(s: Option<String>) -> Option<String> {
    s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn controler(mut e: EntreeContrat) -> Result<EntreeContrat, ErreurFacturation> {
    e.designation = propre(e.designation);
    e.reference = propre(e.reference);
    e.code_site = propre(e.code_site);
    if let Some(b) = propre(e.base.clone()) {
        if b != "ca_ttc" && b != "ca_ttc_brut" {
            return Err(donnees("base : ca_ttc (net des retours) ou ca_ttc_brut"));
        }
        e.base = Some(b);
    } else {
        e.base = None;
    }
    e.taux = montant::taux(e.taux).ok_or_else(|| donnees("taux hors limites"))?;
    e.taux_tva = montant::taux(e.taux_tva).ok_or_else(|| donnees("taux de TVA hors limites"))?;
    if e.taux <= Decimal::ZERO || e.taux > Decimal::ONE_HUNDRED {
        return Err(donnees(
            "le taux doit être compris entre 0 (exclu) et 100 %",
        ));
    }
    if e.taux_tva < Decimal::ZERO || e.taux_tva > Decimal::ONE_HUNDRED {
        return Err(donnees("le taux de TVA doit être compris entre 0 et 100 %"));
    }
    if e.echeance_jours.is_some_and(|j| !(0..=365).contains(&j)) {
        return Err(donnees("échéance : de 0 (à réception) à 365 jours"));
    }
    if e.code_site.as_deref().is_some_and(|s| {
        s.len() > 20
            || !s
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    }) {
        return Err(donnees(
            "code du site : lettres, chiffres, - et _ seulement",
        ));
    }
    Ok(e)
}

const SELECTION: &str = "select c.id, c.societe_id, s.raison_sociale as societe, c.client_id,
        cl.raison_sociale as client, c.designation, c.reference, c.base, c.taux, c.taux_tva,
        c.code_site, coalesce(c.code_site, cs.code_site) as site_effectif,
        c.echeance_jours, c.actif
    from contrat_facture c
    join societe s on s.id = c.societe_id
    join client_facture cl on cl.id = c.client_id
    left join societe cs on cs.id = cl.societe_id";

#[derive(sqlx::FromRow)]
struct LigneContrat {
    id: i64,
    societe_id: i64,
    societe: String,
    client_id: i64,
    client: String,
    designation: String,
    reference: String,
    base: String,
    taux: Decimal,
    taux_tva: Decimal,
    code_site: Option<String>,
    site_effectif: Option<String>,
    echeance_jours: i32,
    actif: bool,
}

impl From<LigneContrat> for Contrat {
    fn from(l: LigneContrat) -> Self {
        Contrat {
            id: l.id,
            societe_id: l.societe_id,
            societe: l.societe,
            client_id: l.client_id,
            client: l.client,
            designation: l.designation,
            reference: l.reference,
            base: l.base,
            taux: l.taux,
            taux_tva: l.taux_tva,
            code_site: l.code_site,
            site_effectif: l.site_effectif,
            echeance_jours: l.echeance_jours,
            actif: l.actif,
        }
    }
}

pub async fn contrats(pool: &PgPool) -> Result<Vec<Contrat>, ErreurFacturation> {
    let l: Vec<LigneContrat> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECTION} order by c.actif desc, s.raison_sociale, cl.raison_sociale, c.id"
    )))
    .fetch_all(pool)
    .await?;
    Ok(l.into_iter().map(Contrat::from).collect())
}

pub async fn contrat(pool: &PgPool, id: i64) -> Result<Contrat, ErreurFacturation> {
    let l: Option<LigneContrat> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECTION} where c.id = $1")))
            .bind(id)
            .fetch_optional(pool)
            .await?;
    l.map(Contrat::from).ok_or(ErreurFacturation::Absente)
}

fn erreur_contrat(e: sqlx::Error) -> ErreurFacturation {
    if let Some(db) = e.as_database_error() {
        if db.is_unique_violation() {
            return donnees("un contrat actif existe déjà pour cette société et ce client");
        }
        if db.is_foreign_key_violation() {
            return donnees("société ou client inconnus");
        }
    }
    e.into()
}

async fn controler_parties_contrat(
    pool: &PgPool,
    e: &EntreeContrat,
) -> Result<(), ErreurFacturation> {
    let s = sqlx::query_scalar!(
        "select emettrice from societe where id = $1 and not archivee",
        e.societe_id
    )
    .fetch_optional(pool)
    .await?;
    if s != Some(true) {
        return Err(donnees(
            "cette société n'est pas une société émettrice (Réglages > Facturation)",
        ));
    }
    let c = sqlx::query_scalar!(
        "select archive from client_facture where id = $1",
        e.client_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| donnees("client inconnu"))?;
    if c {
        return Err(donnees("client archivé"));
    }
    Ok(())
}

pub async fn creer_contrat(
    pool: &PgPool,
    par: i64,
    e: EntreeContrat,
) -> Result<i64, ErreurFacturation> {
    let e = controler(e)?;
    controler_parties_contrat(pool, &e).await?;
    let id: i64 = sqlx::query_scalar(
        "insert into contrat_facture
            (societe_id, client_id, designation, reference, base, taux, taux_tva, code_site,
             echeance_jours, actif)
         values ($1, $2, coalesce($3, 'RTMP - Rémunération au titre du mandat de présidence'),
                 coalesce($4, 'Protocole d''accord du 09 février 2024'), coalesce($5, 'ca_ttc'),
                 $6, $7, $8, coalesce($9, 0), coalesce($10, true))
         returning id",
    )
    .bind(e.societe_id)
    .bind(e.client_id)
    .bind(&e.designation)
    .bind(&e.reference)
    .bind(&e.base)
    .bind(e.taux)
    .bind(e.taux_tva)
    .bind(&e.code_site)
    .bind(e.echeance_jours)
    .bind(e.actif)
    .fetch_one(pool)
    .await
    .map_err(erreur_contrat)?;
    crate::journal::ecrire(
        pool,
        Some(par),
        "contrat_creation",
        "contrat_facture",
        Some(id.to_string()),
        json!({ "societe_id": e.societe_id, "client_id": e.client_id, "taux": e.taux }),
    )
    .await?;
    Ok(id)
}

pub async fn modifier_contrat(
    pool: &PgPool,
    par: i64,
    id: i64,
    e: EntreeContrat,
) -> Result<(), ErreurFacturation> {
    let e = controler(e)?;
    controler_parties_contrat(pool, &e).await?;
    let n = sqlx::query(
        "update contrat_facture set societe_id = $2, client_id = $3,
            designation = coalesce($4, designation), reference = coalesce($5, reference),
            base = coalesce($6, base), taux = $7, taux_tva = $8, code_site = $9,
            echeance_jours = coalesce($10, echeance_jours), actif = coalesce($11, actif),
            modifie_le = now()
         where id = $1",
    )
    .bind(id)
    .bind(e.societe_id)
    .bind(e.client_id)
    .bind(&e.designation)
    .bind(&e.reference)
    .bind(&e.base)
    .bind(e.taux)
    .bind(e.taux_tva)
    .bind(&e.code_site)
    .bind(e.echeance_jours)
    .bind(e.actif)
    .execute(pool)
    .await
    .map_err(erreur_contrat)?
    .rows_affected();
    if n == 0 {
        return Err(ErreurFacturation::Absente);
    }
    crate::journal::ecrire(
        pool,
        Some(par),
        "contrat_modification",
        "contrat_facture",
        Some(id.to_string()),
        json!({ "taux": e.taux, "taux_tva": e.taux_tva, "actif": e.actif }),
    )
    .await?;
    Ok(())
}

// ---------- CA d'Apiflow ----------

/// CA TTC du mois pour un site, lu dans Apiflow : `ca_ttc` (net des retours) ou `ca_ttc_brut`.
/// Erreur en français si Apiflow ne répond pas ou ne donne rien pour ce site et ce mois : jamais
/// de zéro inventé.
pub async fn ca_apiflow<S: Source>(
    source: &S,
    site: &str,
    mois: Date,
    base: &str,
) -> Result<Decimal, String> {
    let champ = match base {
        "ca_ttc_brut" => "ca_ttc_brut",
        _ => "ca_ttc",
    };
    let debut = format!("{:04}-{:02}-01", mois.year(), u8::from(mois.month()));
    let d = dernier_jour(mois);
    let fin = format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day());
    let v: Value = source
        .obtenir(
            "/performance/ca",
            &[
                ("groupBy", "mois"),
                ("site", site),
                ("dateDebut", &debut),
                ("dateFin", &fin),
            ],
        )
        .await?;
    ca_de_reponse(&v, site, mois, champ)
}

/// Le CA d'un site et d'un mois dans la réponse d'Apiflow (valeurs en nombre ou en texte).
pub fn ca_de_reponse(v: &Value, site: &str, mois: Date, champ: &str) -> Result<Decimal, String> {
    let periode = texte_mois(mois);
    let lignes = v
        .get("ca")
        .and_then(Value::as_array)
        .ok_or("réponse d'Apiflow inattendue (liste « ca » absente)")?;
    let mut trouve: Option<Decimal> = None;
    for l in lignes {
        if l.get("periode").and_then(Value::as_str) != Some(periode.as_str()) {
            continue;
        }
        if l.get("site")
            .and_then(Value::as_str)
            .is_some_and(|s| s != site)
        {
            continue;
        }
        let x = l
            .get(champ)
            .ok_or_else(|| format!("champ « {champ} » absent de la réponse d'Apiflow"))?;
        let d = montant::depuis_json(x)
            .or_else(|| {
                x.as_str()
                    .and_then(|t| montant::depuis_texte(&t.trim().replace(',', ".")))
            })
            .ok_or_else(|| format!("champ « {champ} » illisible dans la réponse d'Apiflow"))?;
        if trouve.is_some() {
            return Err("Apiflow donne plusieurs lignes pour ce site et ce mois".into());
        }
        trouve = Some(d);
    }
    let d = trouve.ok_or_else(|| {
        format!(
            "Apiflow ne donne pas de CA pour le site {site} en {}",
            mois_en_lettres(mois)
        )
    })?;
    montant::montant(d).ok_or_else(|| "CA hors limites".to_string())
}

// ---------- Calcul et ligne de facture ----------

/// Résultat du calcul d'un mois : HT = CA × taux arrondi au centime, TVA arrondie, TTC = HT + TVA.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "CalculRtmp"))]
pub struct Calcul {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ht: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tva: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ttc: Decimal,
}

fn ligne_facture(taux: Decimal, taux_tva: Decimal, ca: Decimal) -> LigneFacture {
    LigneFacture {
        designation: String::new(),
        detail: None,
        quantite: Decimal::ONE,
        unite: None,
        prix_unitaire_ht: montant::centimes(ca * taux / Decimal::ONE_HUNDRED),
        taux_tva,
    }
}

pub fn calculer(ca: Decimal, taux: Decimal, taux_tva: Decimal) -> Calcul {
    let t = calcul::totaux(&[ligne_facture(taux, taux_tva, ca)]);
    Calcul {
        ht: t.ht,
        tva: t.tva,
        ttc: t.ttc,
    }
}

/// La ligne unique de la facture : désignation du contrat, puis protocole, période, CA et calcul.
pub fn ligne(c: &Contrat, mois: Date, ca: Decimal) -> EntreeLigne {
    let debut = mois;
    let fin = dernier_jour(mois);
    let ht = calculer(ca, c.taux, c.taux_tva).ht;
    let detail = format!(
        "{}\nPériode du 1er au {} {} {}\nCA TTC du mois : {}\u{a0}€\nCalcul : {}\u{a0}€ × {} = {}\u{a0}€ HT",
        c.reference,
        fin.day(),
        nom_mois(fin.month()),
        debut.year(),
        calcul::fr(ca, 2),
        calcul::fr(ca, 2),
        calcul::fr_taux(c.taux),
        calcul::fr(ht, 2),
    );
    EntreeLigne {
        designation: c.designation.clone(),
        detail: Some(detail),
        quantite: Decimal::ONE,
        unite: None,
        prix_unitaire_ht: ht,
        taux_tva: c.taux_tva,
    }
}

// ---------- Le mois : état et préparation ----------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "DejaFactureRtmp")
)]
pub struct DejaFacture {
    pub facture_id: i64,
    pub numero: Option<String>,
    pub statut: String,
}

/// La facture RTMP déjà créée (brouillon compris) pour un contrat et un mois, hors annulée.
pub async fn deja_facture(
    pool: &PgPool,
    contrat_id: i64,
    mois: Date,
) -> Result<Option<DejaFacture>, ErreurFacturation> {
    let r = sqlx::query!(
        "select id, numero, statut from facture_emise
         where contrat_id = $1 and periode_debut = $2 and type = 'facture' and statut <> 'annulee'",
        contrat_id,
        mois
    )
    .fetch_optional(pool)
    .await?;
    Ok(r.map(|r| DejaFacture {
        facture_id: r.id,
        numero: r.numero,
        statut: r.statut,
    }))
}

/// Ce qu'Apiflow propose pour un contrat.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "CaProposeRtmp")
)]
pub struct CaPropose {
    /// `None` : Apiflow n'a rien donné (voir `erreur`) ; la saisie reste possible.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub valeur: Option<Decimal>,
    pub site: Option<String>,
    pub erreur: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "LigneMoisRtmp")
)]
pub struct LigneMois {
    pub contrat: Contrat,
    pub deja: Option<DejaFacture>,
    pub ca: CaPropose,
    /// Calcul sur le CA proposé (si Apiflow en a donné un).
    pub calcul: Option<Calcul>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "MoisRtmp"))]
pub struct Mois {
    pub mois: String,
    pub libelle: String,
    pub lignes: Vec<LigneMois>,
}

/// L'écran « Préparer le mois » : un contrat actif par ligne, avec le CA d'Apiflow (une demande par
/// contrat ; `source` absente = Apiflow non configuré) et le contrôle « déjà facturé ».
pub async fn etat_du_mois<S: Source>(
    pool: &PgPool,
    source: Option<&S>,
    mois: Date,
) -> Result<Mois, ErreurFacturation> {
    let mut lignes = Vec::new();
    for c in contrats(pool).await?.into_iter().filter(|c| c.actif) {
        let deja = deja_facture(pool, c.id, mois).await?;
        let ca = match (&c.site_effectif, source) {
            _ if deja.is_some() => CaPropose {
                valeur: None,
                site: c.site_effectif.clone(),
                erreur: None,
            },
            (None, _) => CaPropose {
                valeur: None,
                site: None,
                erreur: Some(
                    "aucun site Phénix : le régler sur le contrat ou sur la société cliente".into(),
                ),
            },
            (Some(site), None) => CaPropose {
                valeur: None,
                site: Some(site.clone()),
                erreur: Some(
                    "serveur du magasin non configuré (Réglages > Serveur du magasin)".into(),
                ),
            },
            (Some(site), Some(s)) => match ca_apiflow(s, site, mois, &c.base).await {
                Ok(v) => CaPropose {
                    valeur: Some(v),
                    site: Some(site.clone()),
                    erreur: None,
                },
                Err(e) => CaPropose {
                    valeur: None,
                    site: Some(site.clone()),
                    erreur: Some(e),
                },
            },
        };
        let calcul = ca.valeur.map(|v| calculer(v, c.taux, c.taux_tva));
        lignes.push(LigneMois {
            contrat: c,
            deja,
            ca,
            calcul,
        });
    }
    Ok(Mois {
        mois: texte_mois(mois),
        libelle: mois_en_lettres(mois),
        lignes,
    })
}

/// Un contrat à facturer pour le mois, avec le CA retenu.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "DemandeRtmp", optional_fields = nullable))]
pub struct Demande {
    pub contrat_id: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ca_ttc: Decimal,
    /// Ce qu'Apiflow proposait à l'écran, s'il a répondu : sert à noter la source (`apiflow` si le
    /// CA retenu est identique, `saisi` sinon).
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub ca_apiflow: Option<Decimal>,
}

/// Crée en une transaction un brouillon par contrat demandé. Tout ou rien : un contrat déjà
/// facturé ce mois-là, inactif ou un CA nul refuse l'ensemble. `aujourdhui` date les brouillons
/// (modifiable ensuite, la date compte pour la numérotation à l'émission).
pub async fn preparer(
    pool: &PgPool,
    par: i64,
    mois: Date,
    aujourdhui: Date,
    demandes: Vec<Demande>,
) -> Result<Vec<i64>, ErreurFacturation> {
    if demandes.is_empty() {
        return Err(donnees("aucun contrat à facturer"));
    }
    let mut vus = std::collections::BTreeSet::new();
    if !demandes.iter().all(|d| vus.insert(d.contrat_id)) {
        return Err(donnees("un contrat n'est demandé qu'une fois"));
    }
    let mut tx = pool.begin().await?;
    let mut ids = Vec::new();
    // Dans l'ordre des contrats : deux préparations simultanées se croisent sans interblocage.
    let mut demandes = demandes;
    demandes.sort_by_key(|d| d.contrat_id);
    for d in demandes {
        let ca = montant::montant(d.ca_ttc).ok_or_else(|| donnees("CA hors limites"))?;
        if ca <= Decimal::ZERO || ca > Decimal::from(CA_MAX) {
            return Err(donnees("le CA du mois doit être un montant positif"));
        }
        let l: Option<LigneContrat> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECTION} where c.id = $1 for update of c"
        )))
        .bind(d.contrat_id)
        .fetch_optional(&mut *tx)
        .await?;
        let c = Contrat::from(l.ok_or_else(|| donnees("contrat inconnu"))?);
        if !c.actif {
            return Err(donnees(format!(
                "le contrat {} → {} est désactivé",
                c.societe, c.client
            )));
        }
        let deja: Option<(i64, Option<String>)> = sqlx::query_as(
            "select id, numero from facture_emise
             where contrat_id = $1 and periode_debut = $2 and type = 'facture' and statut <> 'annulee'",
        )
        .bind(c.id)
        .bind(mois)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((_, numero)) = deja {
            return Err(ErreurFacturation::Etat(format!(
                "{} a déjà une facture RTMP pour {}{}",
                c.client,
                mois_en_lettres(mois),
                numero
                    .map(|n| format!(" ({n})"))
                    .unwrap_or_else(|| " (brouillon)".into())
            )));
        }
        let (conditions, echeance) = if c.echeance_jours == 0 {
            ("À réception".to_string(), None)
        } else {
            (
                format!("{} jours", c.echeance_jours),
                Some(aujourdhui + time::Duration::days(c.echeance_jours.into())),
            )
        };
        let entree = EntreeFacture {
            societe_id: c.societe_id,
            client_id: c.client_id,
            nature: Some("rtmp".into()),
            categorie: Some("service".into()),
            date_facture: aujourdhui,
            date_echeance: echeance,
            conditions: Some(conditions),
            periode_debut: Some(mois),
            periode_fin: Some(dernier_jour(mois)),
            autoliquidation: false,
            mentions: None,
            lignes: vec![ligne(&c, mois, ca)],
        };
        let entree = base::valider(entree)?;
        base::controler_parties(&mut tx, &entree).await?;
        let id: i64 = sqlx::query_scalar(
            "insert into facture_emise
                (societe_id, client_id, nature, categorie, date_facture, date_echeance, conditions,
                 periode_debut, periode_fin, autoliquidation, mentions, contrat_id, cree_par)
             values ($1, $2, 'rtmp', 'service', $3, $4, $5, $6, $7, false, null, $8, $9)
             returning id",
        )
        .bind(entree.societe_id)
        .bind(entree.client_id)
        .bind(entree.date_facture)
        .bind(entree.date_echeance)
        .bind(&entree.conditions)
        .bind(mois)
        .bind(dernier_jour(mois))
        .bind(c.id)
        .bind(par)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(db) if db.is_unique_violation() => ErreurFacturation::Etat(format!(
                "{} a déjà une facture RTMP pour {}",
                c.client,
                mois_en_lettres(mois)
            )),
            _ => e.into(),
        })?;
        base::ecrire_lignes(&mut tx, id, &entree.lignes).await?;
        let apiflow = d.ca_apiflow.and_then(montant::montant);
        let source = if apiflow == Some(ca) {
            "apiflow"
        } else {
            "saisi"
        };
        sqlx::query(
            "insert into facture_rtmp (facture_id, contrat_id, mois, ca_ttc, ca_source, ca_apiflow, site)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(c.id)
        .bind(mois)
        .bind(ca)
        .bind(source)
        .bind(apiflow)
        .bind(&c.site_effectif)
        .execute(&mut *tx)
        .await?;
        base::journaliser(
            &mut tx,
            id,
            "facture_creation",
            Some(par),
            json!({ "rtmp": texte_mois(mois), "contrat_id": c.id, "ca_ttc": ca, "source": source }),
        )
        .await?;
        ids.push(id);
    }
    tx.commit().await?;
    Ok(ids)
}

/// Source du CA d'un brouillon ou d'une facture RTMP (affichée sur la fiche).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "SourceCaRtmp"))]
pub struct SourceCa {
    pub mois: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ca_ttc: Decimal,
    pub ca_source: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub ca_apiflow: Option<Decimal>,
    pub site: Option<String>,
}

pub async fn source_ca(
    pool: &PgPool,
    facture_id: i64,
) -> Result<Option<SourceCa>, ErreurFacturation> {
    type Ligne = (Date, Decimal, String, Option<Decimal>, Option<String>);
    let r: Option<Ligne> = sqlx::query_as(
        "select mois, ca_ttc, ca_source, ca_apiflow, site from facture_rtmp where facture_id = $1",
    )
    .bind(facture_id)
    .fetch_optional(pool)
    .await?;
    Ok(
        r.map(|(mois, ca_ttc, ca_source, ca_apiflow, site)| SourceCa {
            mois: texte_mois(mois),
            ca_ttc,
            ca_source,
            ca_apiflow,
            site,
        }),
    )
}

// ---------- Rappel du 1er du mois ----------

/// Clé de `parametre` : dernier mois pour lequel le rappel est parti.
pub const CLE_RAPPEL: &str = "rtmp_rappel";

/// Mois à rappeler : le mois écoulé, s'il reste un contrat actif sans facture RTMP et si le rappel
/// de ce mois-là n'est pas déjà parti. `None` sinon. Rien avant le 1er du mois suivant : on ne
/// rappelle pas un mois en cours.
pub async fn rappel_du(
    pool: &PgPool,
    aujourdhui: Date,
) -> Result<Option<(Date, Vec<String>)>, ErreurFacturation> {
    let mois = mois_ecoule(aujourdhui);
    let deja = crate::parametre::lire(pool, CLE_RAPPEL).await?;
    if deja
        .as_ref()
        .and_then(|v| v.get("mois"))
        .and_then(Value::as_str)
        == Some(texte_mois(mois).as_str())
    {
        return Ok(None);
    }
    let restants = clients_a_facturer(pool, mois).await?;
    Ok((!restants.is_empty()).then_some((mois, restants)))
}

/// Clients des contrats actifs qui n'ont pas encore de facture RTMP pour ce mois.
pub async fn clients_a_facturer(
    pool: &PgPool,
    mois: Date,
) -> Result<Vec<String>, ErreurFacturation> {
    let l = sqlx::query_scalar!(
        "select cl.raison_sociale from contrat_facture c
         join client_facture cl on cl.id = c.client_id
         where c.actif and not exists (
             select 1 from facture_emise f
             where f.contrat_id = c.id and f.periode_debut = $1 and f.type = 'facture' and f.statut <> 'annulee')
         order by cl.raison_sociale",
        mois
    )
    .fetch_all(pool)
    .await?;
    Ok(l)
}

/// Note que le rappel de ce mois est parti.
pub async fn noter_rappel(pool: &PgPool, mois: Date) -> Result<(), ErreurFacturation> {
    crate::parametre::ecrire(pool, CLE_RAPPEL, &json!({ "mois": texte_mois(mois) })).await?;
    Ok(())
}

/// Rappel affiché sur la page (même règle que le courriel, sans tenir compte de l'envoi).
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "RappelRtmp"))]
pub struct Rappel {
    pub mois: String,
    pub libelle: String,
    pub clients: Vec<String>,
}

pub async fn rappel_visible(
    pool: &PgPool,
    aujourdhui: Date,
) -> Result<Option<Rappel>, ErreurFacturation> {
    let mois = mois_ecoule(aujourdhui);
    let clients = clients_a_facturer(pool, mois).await?;
    Ok((!clients.is_empty()).then(|| Rappel {
        mois: texte_mois(mois),
        libelle: mois_en_lettres(mois),
        clients,
    }))
}

/// Date du jour à Paris (les dates de facture et le mois écoulé suivent l'heure de Paris).
pub async fn aujourdhui(pool: &PgPool) -> Result<Date, ErreurFacturation> {
    let d: Date = sqlx::query_scalar("select (now() at time zone 'Europe/Paris')::date")
        .fetch_one(pool)
        .await?;
    Ok(d)
}
