//! Logiflow (API externe `/api/ext/v1`) : adresse (en clair) et clé d'API (chiffrée), essai de
//! connexion, recherche des livraisons d'un BL et écriture de la facture sur la livraison
//! (référence, HT, TTC, échéance), comme la page Rapprochement de Logiflow. Toutes les heures,
//! le worker retrouve aussi la livraison de chaque BL de GMFlow (`logiflow_livraison`). Les appels réseau partent
//! toujours du worker ; la clé n'est jamais renvoyée par l'API de GMFlow.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::crypto::Chiffreur;
use crate::fournisseurs::{meme_nom, normaliser};
use crate::montant::{self, Decimal};
use crate::parametre;
pub use crate::serveur_api::{ServeurApi, controler_adresse, fin};

/// `valeur` = [`ServeurApi`], `valeur_chiffree` = clé.
pub const CLE: &str = "logiflow";
/// Dernier essai : `{"quand", "ok", "message"}`.
pub const CLE_TEST: &str = "logiflow_test";
/// Dernière vérification régulière : `{"quand", "ok", "message"}`.
pub const CLE_SUIVI: &str = "logiflow_suivi";
/// Période de la vérification régulière.
pub const SUIVI_MINUTES: i32 = 60;
/// BL et factures suivis : ceux reçus depuis ce nombre de jours.
pub const SUIVI_JOURS: i32 = 60;

/// Racine de l'API externe : `https://logiflow.x`, `…/api` et `…/api/ext/v1` donnent
/// `…/api/ext/v1`.
pub fn racine(adresse: &str) -> String {
    let a = adresse.trim().trim_end_matches('/');
    let a = a.strip_suffix("/api/ext/v1").unwrap_or(a);
    let a = a.strip_suffix("/api").unwrap_or(a);
    format!("{a}/api/ext/v1")
}

/// Adresse et clé déchiffrée, si l'adresse est configurée.
pub async fn lire(
    pool: &PgPool,
    chiffreur: &Chiffreur,
) -> anyhow::Result<Option<(ServeurApi, Option<String>)>> {
    let Some(v) = parametre::lire(pool, CLE).await? else {
        return Ok(None);
    };
    let s: ServeurApi = serde_json::from_value(v)?;
    let jeton = match parametre::lire_secret(pool, CLE).await? {
        Some(c) => Some(chiffreur.dechiffrer_texte(&c)?),
        None => None,
    };
    Ok(Some((s, jeton)))
}

// ---------- Appels (worker) ----------

/// Client de l'API externe de Logiflow.
pub struct Client {
    http: reqwest::Client,
    racine: String,
    jeton: Option<String>,
}

fn source_la_plus_profonde(e: &(dyn std::error::Error + 'static)) -> String {
    let mut s = e;
    while let Some(suivante) = s.source() {
        s = suivante;
    }
    s.to_string()
}

impl Client {
    pub fn new(adresse: &str, jeton: Option<&str>) -> Result<Self, String> {
        // Jamais de redirection suivie : la clé ne part qu'à l'adresse saisie.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("GMFlow")
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            http,
            racine: racine(adresse),
            jeton: jeton.map(str::to_string),
        })
    }

    /// Appel authentifié (clé en `X-API-Key`) ; erreur en français.
    async fn appeler(&self, req: reqwest::RequestBuilder) -> Result<Value, String> {
        let req = match &self.jeton {
            Some(j) => req.header("X-API-Key", j),
            None => req,
        };
        let r = req.send().await.map_err(|e| {
            if e.is_timeout() {
                "Logiflow ne répond pas".to_string()
            } else if e.is_connect() {
                format!("connexion impossible : {}", source_la_plus_profonde(&e))
            } else {
                source_la_plus_profonde(&e)
            }
        })?;
        let s = r.status().as_u16();
        if (200..300).contains(&s) {
            return r
                .json::<Value>()
                .await
                .map_err(|_| "réponse illisible (JSON attendu)".to_string());
        }
        if (300..400).contains(&s) {
            return Err(crate::serveur_api::redirection_refusee(&r));
        }
        // Logiflow détaille ses refus dans `message` ou `error`.
        let detail = r
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| {
                v.get("message")
                    .or_else(|| v.get("error"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .map(|m| format!(" : {m}"))
            .unwrap_or_default();
        Err(match s {
            401 => "clé d'API refusée (HTTP 401) : clé fausse, révoquée ou expirée".into(),
            403 => "clé d'API en lecture seule (HTTP 403) : il faut une clé « lecture + écriture »".into(),
            404 => format!("introuvable (HTTP 404){detail}"),
            409 => format!("refusé par Logiflow (HTTP 409){detail}"),
            429 => "trop de requêtes (HTTP 429), réessayer dans une minute".into(),
            503 => "API externe désactivée dans Logiflow (HTTP 503) : créer une clé dans Paramètres > API externe".into(),
            c => format!("Logiflow a répondu HTTP {c}{detail}"),
        })
    }

    async fn obtenir(&self, chemin: &str, requete: &[(&str, String)]) -> Result<Value, String> {
        let url = format!("{}{chemin}", self.racine);
        self.appeler(self.http.get(url).query(requete)).await
    }

    /// Essai de connexion : la liste des magasins visibles par la clé.
    pub async fn essayer(&self) -> Result<String, String> {
        let v = self.obtenir("/stores", &[]).await?;
        let Some(magasins) = v.as_array() else {
            return Err(
                "Logiflow répond, mais pas comme son API externe (liste des magasins attendue)"
                    .into(),
            );
        };
        let noms: Vec<&str> = magasins
            .iter()
            .filter_map(|m| m.get("name").and_then(Value::as_str))
            .collect();
        Ok(match noms.len() {
            0 => "connexion réussie, mais aucun magasin visible avec cette clé".into(),
            n => format!(
                "connexion réussie : {n} magasin{} ({})",
                if n > 1 { "s" } else { "" },
                noms.join(", ")
            ),
        })
    }

    /// Fournisseurs de Logiflow : `(id, code, nom)`.
    pub async fn fournisseurs(&self) -> Result<Vec<(i64, Option<String>, String)>, String> {
        let v = self.obtenir("/suppliers", &[]).await?;
        Ok(v.as_array()
            .map(|l| {
                l.iter()
                    .filter_map(|f| {
                        Some((
                            f.get("id")?.as_i64()?,
                            f.get("code")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|c| !c.is_empty())
                                .map(str::to_string),
                            f.get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Livraisons livrées dont le n° de BL est exactement `bl` (casse et espaces ignorés).
    pub async fn livraisons_du_bl(&self, bl: &str) -> Result<Vec<Livraison>, String> {
        let v = self
            .obtenir(
                "/deliveries",
                &[("blNumber", bl.to_string()), ("limit", "50".into())],
            )
            .await?;
        Ok(livraisons(&v))
    }

    /// Livraisons livrées d'un fournisseur, encore sans facture (500 au plus, les plus récentes).
    pub async fn livraisons_sans_facture(
        &self,
        fournisseur: i64,
    ) -> Result<Vec<Livraison>, String> {
        let v = self
            .obtenir(
                "/deliveries",
                &[
                    ("supplierId", fournisseur.to_string()),
                    ("hasInvoice", "false".into()),
                    ("limit", "500".into()),
                ],
            )
            .await?;
        Ok(livraisons(&v))
    }

    /// Livraisons livrées avec un n° de BL depuis `depuis` (AAAA-MM-JJ), toutes pages lues
    /// (5 000 au plus).
    pub async fn livraisons_livrees(&self, depuis: &str) -> Result<Vec<Livraison>, String> {
        let mut toutes = Vec::new();
        let mut offset = 0usize;
        loop {
            let v = self
                .obtenir(
                    "/deliveries",
                    &[
                        ("hasBl", "true".into()),
                        ("from", depuis.to_string()),
                        ("limit", "500".into()),
                        ("offset", offset.to_string()),
                    ],
                )
                .await?;
            let page = livraisons(&v);
            let n = page.len();
            toutes.extend(page);
            offset += n;
            let total = v.get("total").and_then(Value::as_u64).unwrap_or(0) as usize;
            if n == 0 || offset >= total || offset >= 5_000 {
                return Ok(toutes);
            }
        }
    }

    /// Écrit la facture sur la livraison ; rend la livraison mise à jour.
    pub async fn ecrire_facture(&self, livraison: i64, corps: &Value) -> Result<Livraison, String> {
        let url = format!("{}/deliveries/{livraison}", self.racine);
        let v = self.appeler(self.http.patch(url).json(corps)).await?;
        Livraison::lire(&v).ok_or_else(|| "réponse illisible après l'écriture".to_string())
    }
}

/// Une livraison de Logiflow, réduite à ce qui sert au rapprochement.
#[derive(Debug, Clone, PartialEq)]
pub struct Livraison {
    pub id: i64,
    pub magasin: Option<String>,
    pub fournisseur_id: Option<i64>,
    pub fournisseur: Option<String>,
    pub code_fournisseur: Option<String>,
    pub bl: Option<String>,
    pub facture: Option<String>,
    pub rapprochee: bool,
    pub automatique: bool,
    /// Jour de livraison (sinon jour prévu), AAAA-MM-JJ.
    pub livree_le: Option<String>,
    pub montant_bl: Option<Decimal>,
    pub facture_ht: Option<Decimal>,
    pub facture_ttc: Option<Decimal>,
    pub echeance: Option<String>,
}

impl Livraison {
    fn lire(v: &Value) -> Option<Self> {
        let t = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(Self {
            id: v.get("id")?.as_i64()?,
            magasin: t("storeName"),
            fournisseur_id: v.get("supplierId").and_then(Value::as_i64),
            fournisseur: t("supplierName"),
            code_fournisseur: t("supplierCode"),
            bl: t("blNumber"),
            facture: t("invoiceReference"),
            rapprochee: v.get("reconciled").and_then(Value::as_bool) == Some(true),
            automatique: v.get("automaticReconciliation").and_then(Value::as_bool) == Some(true),
            livree_le: t("deliveredDate")
                .or_else(|| t("scheduledDate"))
                .filter(|d| d.len() >= 10)
                .map(|d| d[..10].to_string()),
            montant_bl: montant(v.get("blAmount")),
            facture_ht: montant(v.get("invoiceAmount")),
            facture_ttc: montant(v.get("invoiceAmountTTC")),
            echeance: t("dueDate"),
        })
    }
}

/// Montant en nombre, ou en texte (« 1234.5 », « 1 234,50 »), en décimal arrondi au centime.
fn montant(v: Option<&Value>) -> Option<Decimal> {
    match v? {
        n @ Value::Number(_) => montant::depuis_json(n),
        Value::String(s) => montant::depuis_texte(
            &s.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .replace(',', "."),
        ),
        _ => None,
    }
    .and_then(montant::montant)
}

fn livraisons(v: &Value) -> Vec<Livraison> {
    v.get("items")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(Livraison::lire).collect())
        .unwrap_or_default()
}

// ---------- Choix de la livraison (pur) ----------

/// N° de BL comparable : lettres et chiffres en majuscules, sans préfixe « BL » ni zéros de tête
/// (« BL-004567 », « bl 4567 » et « 4567 » se valent).
pub fn bl_comparable(bl: &str) -> String {
    let t: String = bl
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    let t = t.strip_prefix("BL").unwrap_or(&t);
    let t = t.trim_start_matches('0');
    t.to_string()
}

/// Livraisons rangées sous toutes les clés de leur n° de BL ([`crate::rapprochement::cles_bl`]) :
/// « 00005/001451638 » (facture CMP) retrouve « 001451638 » (Logiflow), et l'inverse.
#[derive(Debug, Default)]
pub struct ParBl(std::collections::HashMap<String, Vec<Livraison>>);

impl ParBl {
    pub fn new(livraisons: impl IntoIterator<Item = Livraison>) -> Self {
        let mut m: std::collections::HashMap<String, Vec<Livraison>> = Default::default();
        for l in livraisons {
            let Some(bl) = l.bl.clone() else { continue };
            for c in crate::rapprochement::cles_bl(&bl) {
                m.entry(c).or_default().push(l.clone());
            }
        }
        Self(m)
    }

    /// Livraisons dont le n° de BL désigne le même bon que `numero`
    /// ([`crate::rapprochement::meme_bl`]), chacune une fois.
    pub fn du_bl(&self, numero: &str) -> Vec<Livraison> {
        let mut vues = std::collections::BTreeSet::new();
        crate::rapprochement::cles_bl(numero)
            .iter()
            .filter_map(|c| self.0.get(c))
            .flatten()
            .filter(|l| {
                l.bl.as_deref()
                    .is_some_and(|b| crate::rapprochement::meme_bl(numero, b))
            })
            .filter(|l| vues.insert(l.id))
            .cloned()
            .collect()
    }
}

/// Ce que GMFlow sait de la facture pour reconnaître ses livraisons.
#[derive(Debug, Default)]
pub struct Reperes {
    /// Codes BO Phénix du fournisseur, de son groupe et de ses marques.
    pub codes: Vec<String>,
    /// Noms de la fiche fournisseur et du fournisseur lu sur la facture.
    pub noms: Vec<String>,
    /// Raison sociale et autres noms de la société (magasin) de la facture.
    pub societe: Vec<String>,
}

impl Reperes {
    /// `Some(true)` : même code BO Phénix, ou même nom sans code qui contredise ;
    /// `None` : on ne sait pas, ou nom proche (« JJA Five » pour la fiche « JJA ») ou même
    /// nom sous un autre code ; `Some(false)` : autre fournisseur.
    fn meme_fournisseur(&self, l: &Livraison) -> Option<bool> {
        let code = l
            .code_fournisseur
            .as_ref()
            .filter(|_| !self.codes.is_empty())
            .map(|c| self.codes.iter().any(|x| x.eq_ignore_ascii_case(c)));
        if code == Some(true) {
            return code;
        }
        let Some(nom) = l.fournisseur.as_deref() else {
            return code;
        };
        if self.noms.is_empty() {
            return code;
        }
        if self.noms.iter().any(|n| meme_nom(n, nom)) {
            return if code.is_none() { Some(true) } else { None };
        }
        if self.noms.iter().any(|n| nom_proche(n, nom)) {
            return None;
        }
        Some(false)
    }

    fn meme_magasin(&self, l: &Livraison) -> bool {
        let Some(m) = l.magasin.as_deref() else {
            return false;
        };
        let m = normaliser(m);
        self.societe.iter().any(|s| {
            let s = normaliser(s);
            !s.is_empty()
                && (m.contains(&s)
                    || s.contains(&m)
                    || s.split_whitespace()
                        .any(|mot| mot.len() > 3 && m.split_whitespace().any(|x| x == mot)))
        })
    }
}

/// Vrai si un nom prolonge l'autre (« JJA » et « JJA Five », « JJA - Noël/Plein air ») : même
/// maison, autre fiche dans Logiflow. Nom court de moins de 3 lettres : jamais.
fn nom_proche(a: &str, b: &str) -> bool {
    let (a, b) = (normaliser(a), normaliser(b));
    let court = |n: &str| n.replace(' ', "").chars().count() < 3;
    if court(&a) || court(&b) {
        return false;
    }
    b.starts_with(&format!("{a} ")) || a.starts_with(&format!("{b} "))
}

/// Résultat du choix pour un n° de BL.
#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Choix {
    Une(Livraison),
    Aucune,
    /// Des livraisons portent ce n° de BL, toutes chez un autre fournisseur.
    Ecartees(Vec<Livraison>),
    /// Plusieurs livraisons possibles : rien n'est écrit.
    Plusieurs(usize),
}

/// Parmi les livraisons d'un n° de BL, celle de la facture : même fournisseur (code BO Phénix,
/// sinon nom), puis même magasin s'il en reste plusieurs. Un fournisseur différent écarte la
/// livraison ; un fournisseur inconnu des deux côtés n'est accepté que s'il est seul.
pub fn choisir(candidates: Vec<Livraison>, r: &Reperes) -> Choix {
    let mut sures = Vec::new();
    let mut douteuses = Vec::new();
    let mut autres = Vec::new();
    for l in candidates {
        match r.meme_fournisseur(&l) {
            Some(true) => sures.push(l),
            Some(false) => autres.push(l),
            None => douteuses.push(l),
        }
    }
    let liste = if sures.is_empty() { douteuses } else { sures };
    if liste.is_empty() && !autres.is_empty() {
        return Choix::Ecartees(autres);
    }
    if liste.len() <= 1 {
        return liste.into_iter().next().map_or(Choix::Aucune, Choix::Une);
    }
    let n = liste.len();
    let mut meme: Vec<Livraison> = liste.into_iter().filter(|l| r.meme_magasin(l)).collect();
    if meme.len() == 1 {
        Choix::Une(meme.remove(0))
    } else {
        Choix::Plusieurs(n)
    }
}

/// Fournisseurs Logiflow des livraisons écartées, pour le dire : « JJA Five (code J044) ».
pub fn fournisseurs_ecartes(livraisons: &[Livraison]) -> String {
    let mut vus: Vec<String> = Vec::new();
    for l in livraisons {
        let nom = l.fournisseur.as_deref().unwrap_or("fournisseur sans nom");
        let t = match &l.code_fournisseur {
            Some(c) => format!("{nom} (code {c})"),
            None => format!("{nom} (sans code)"),
        };
        if !vus.contains(&t) {
            vus.push(t);
        }
    }
    vus.join(", ")
}

/// Corps du `PATCH` : référence toujours, montants HT et TTC de la part de la facture qui
/// revient à ce BL (voir [`repartir`]) quand ils sont connus, échéance si elle est lue (sinon
/// Logiflow la reprend de NocoDB). `reconciled` n'est jamais envoyé : la validation reste
/// faite dans Logiflow.
pub fn corps_facture(
    numero: &str,
    montants: Option<(Decimal, Decimal)>,
    echeance: Option<&str>,
) -> Value {
    let mut c = json!({ "invoiceReference": numero });
    if let Some((h, t)) = montants {
        c["invoiceAmount"] = json!(h);
        c["invoiceAmountTTC"] = json!(t);
    }
    if let Some(e) = echeance {
        c["dueDate"] = json!(e);
    }
    c
}

/// Part de la facture (HT, TTC) de chaque BL. Un seul BL : toute la facture. Plusieurs : au
/// prorata du montant de chaque BL, arrondie au centime, le dernier BL prenant le reste (la
/// somme des parts vaut la facture, remise comprise). `None` si un montant manque, ou si les
/// BL n'ont pas de montant pour répartir.
pub fn repartir(
    ht: Option<Decimal>,
    ttc: Option<Decimal>,
    montants_bl: &[Option<Decimal>],
) -> Option<Vec<(Decimal, Decimal)>> {
    let (ht, ttc) = (ht?, ttc?);
    if montants_bl.len() == 1 {
        return Some(vec![(ht, ttc)]);
    }
    let bl: Vec<Decimal> = montants_bl.iter().copied().collect::<Option<_>>()?;
    let h = montant::repartir(ht, &bl, montant::DEC_MONTANT)?;
    let t = montant::repartir(ttc, &bl, montant::DEC_MONTANT)?;
    Some(h.into_iter().zip(t).collect())
}

/// Ligne du résultat, par n° de BL.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LigneResultat {
    pub bl: String,
    pub livraison_id: Option<i64>,
    pub magasin: Option<String>,
    /// complete, deja_fait, deja_rapproche, autre_facture, introuvable, ambigu, erreur.
    #[cfg_attr(feature = "ts", ts(as = "crate::vocabulaire::EtatLivraisonLogiflow"))]
    pub etat: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montant::dec;

    fn liv(id: i64, code: Option<&str>, nom: &str, magasin: &str) -> Livraison {
        Livraison {
            id,
            magasin: Some(magasin.into()),
            fournisseur_id: Some(id * 10),
            fournisseur: Some(nom.into()),
            code_fournisseur: code.map(str::to_string),
            bl: Some("BL1".into()),
            facture: None,
            rapprochee: false,
            automatique: false,
            livree_le: None,
            montant_bl: None,
            facture_ht: None,
            facture_ttc: None,
            echeance: None,
        }
    }

    #[test]
    fn racines() {
        for a in [
            "https://l.x",
            "https://l.x/",
            "https://l.x/api",
            "https://l.x/api/ext/v1/",
        ] {
            assert_eq!(racine(a), "https://l.x/api/ext/v1", "{a}");
        }
    }

    #[test]
    fn livraisons_par_bl_avec_prefixe_de_site() {
        let mut a = liv(1, Some("C023"), "CMP", "Frouard");
        a.bl = Some("001451638".into());
        let mut b = liv(2, Some("C023"), "CMP", "Houdemont");
        b.bl = Some("00007/001450944".into());
        let par = ParBl::new([a, b]);
        let ids = |n: &str| par.du_bl(n).iter().map(|l| l.id).collect::<Vec<_>>();
        // N° de la facture avec préfixe de site, Logiflow sans : même bon, une fois.
        assert_eq!(ids("00005/001451638"), [1]);
        assert_eq!(ids("1451638"), [1]);
        // Logiflow avec préfixe, GMFlow sans.
        assert_eq!(ids("001450944"), [2]);
        // Autre site, même fin : pas le même bon.
        assert_eq!(ids("00005/001450944"), Vec::<i64>::new());
        assert!(ids("999").is_empty());
    }

    #[test]
    fn bl_comparables() {
        assert_eq!(bl_comparable("BL-004567"), "4567");
        assert_eq!(bl_comparable("bl 4567"), "4567");
        assert_eq!(bl_comparable("4567"), "4567");
        assert_eq!(bl_comparable("A-12"), "A12");
    }

    #[test]
    fn choix() {
        let r = Reperes {
            codes: vec!["J009".into()],
            noms: vec!["JJA".into()],
            societe: vec![
                "SAS Frouard Distribution".into(),
                "La Foir'Fouille Frouard".into(),
            ],
        };
        // Autre fournisseur écarté, même code gardé.
        let c = choisir(
            vec![
                liv(1, Some("L0091"), "L3C", "Frouard"),
                liv(2, Some("j009"), "JJA", "Frouard"),
            ],
            &r,
        );
        assert!(matches!(c, Choix::Une(l) if l.id == 2));
        // Deux magasins : celui de la société.
        let c = choisir(
            vec![
                liv(1, Some("J009"), "JJA", "Houdemont"),
                liv(2, Some("J009"), "JJA", "Magasin Frouard"),
            ],
            &r,
        );
        assert!(matches!(c, Choix::Une(l) if l.id == 2));
        // Deux livraisons dans le même magasin : ambigu.
        let c = choisir(
            vec![
                liv(1, Some("J009"), "JJA", "Frouard"),
                liv(2, Some("J009"), "JJA", "Frouard"),
            ],
            &r,
        );
        assert_eq!(c, Choix::Plusieurs(2));
        // Rien du même fournisseur.
        assert!(matches!(
            choisir(vec![liv(1, Some("X1"), "Autre", "Frouard")], &r),
            Choix::Ecartees(l) if l.len() == 1
        ));
        assert_eq!(choisir(vec![], &r), Choix::Aucune);
        // Autre fiche de la même maison dans Logiflow (« JJA Five », autre code ou sans
        // code) : gardée si elle est seule.
        for code in [Some("J044"), None] {
            let c = choisir(vec![liv(3, code, "JJA Five", "Frouard")], &r);
            assert!(matches!(c, Choix::Une(l) if l.id == 3), "{code:?}");
        }
        // … mais la fiche au bon code passe avant.
        let c = choisir(
            vec![
                liv(3, None, "JJA Five", "Frouard"),
                liv(4, Some("J009"), "JJA", "Houdemont"),
            ],
            &r,
        );
        assert!(matches!(c, Choix::Une(l) if l.id == 4));
        // Même nom sous un autre code : gardée si seule.
        let c = choisir(vec![liv(5, Some("J012"), "JJA", "Frouard")], &r);
        assert!(matches!(c, Choix::Une(l) if l.id == 5));
        // Un nom qui ne fait que commencer pareil n'est pas proche (« JJAX »).
        assert!(matches!(
            choisir(vec![liv(6, Some("X9"), "JJAX Diffusion", "Frouard")], &r),
            Choix::Ecartees(_)
        ));
        assert_eq!(
            fournisseurs_ecartes(&[
                liv(1, Some("X1"), "Autre", "F"),
                liv(2, None, "Lui", "F"),
                liv(3, Some("X1"), "Autre", "F")
            ]),
            "Autre (code X1), Lui (sans code)"
        );
        // Sans code côté GMFlow : par le nom.
        let r2 = Reperes {
            codes: vec![],
            noms: vec!["JJA SA".into()],
            societe: vec![],
        };
        let c = choisir(
            vec![
                liv(1, Some("X1"), "Autre", "F"),
                liv(2, Some("J009"), "JJA", "F"),
            ],
            &r2,
        );
        assert!(matches!(c, Choix::Une(l) if l.id == 2));
    }

    #[test]
    fn corps() {
        assert_eq!(
            corps_facture("F1", Some((dec!(10.0), dec!(12.0))), Some("2026-12-31")),
            json!({"invoiceReference": "F1", "invoiceAmount": 10.0, "invoiceAmountTTC": 12.0,
                   "dueDate": "2026-12-31"})
        );
        assert_eq!(
            corps_facture("F1", None, None),
            json!({"invoiceReference": "F1"})
        );
    }

    #[test]
    fn repartition() {
        assert_eq!(
            repartir(Some(dec!(100.0)), Some(dec!(120.0)), &[None]),
            Some(vec![(dec!(100.0), dec!(120.0))])
        );
        // Remise de 10 % sur deux BL de 60 et 40 : chaque BL reçoit sa part de la facture.
        assert_eq!(
            repartir(
                Some(dec!(90.0)),
                Some(dec!(108.0)),
                &[Some(dec!(60.0)), Some(dec!(40.0))]
            ),
            Some(vec![(dec!(54.0), dec!(64.8)), (dec!(36.0), dec!(43.2))])
        );
        // Les centimes tombent juste : la somme vaut la facture, le reste sur le dernier BL.
        let un = Some(Decimal::ONE);
        let p = repartir(Some(dec!(100.0)), Some(dec!(120.0)), &[un, un, un]).unwrap();
        assert_eq!(
            p,
            vec![
                (dec!(33.33), dec!(40)),
                (dec!(33.33), dec!(40)),
                (dec!(33.34), dec!(40))
            ]
        );
        let h: Decimal = p.iter().map(|x| x.0).sum();
        let t: Decimal = p.iter().map(|x| x.1).sum();
        assert_eq!((h, t), (dec!(100), dec!(120)));
        // Trois BL inégaux, facture en ,x5 : chaque part au centime, total exact.
        let p = repartir(
            Some(dec!(1001.15)),
            Some(dec!(1201.38)),
            &[Some(dec!(333.35)), Some(dec!(333.35)), Some(dec!(334.45))],
        )
        .unwrap();
        assert_eq!(p.iter().map(|x| x.0).sum::<Decimal>(), dec!(1001.15));
        assert_eq!(p.iter().map(|x| x.1).sum::<Decimal>(), dec!(1201.38));
        assert!(p.iter().all(|x| x.0.scale() <= 2 && x.1.scale() <= 2));
        assert_eq!(
            repartir(Some(dec!(100.0)), Some(dec!(120.0)), &[un, None]),
            None
        );
        assert_eq!(repartir(None, Some(dec!(120.0)), &[un]), None);
        let zero = Some(Decimal::ZERO);
        assert_eq!(
            repartir(Some(dec!(1.0)), Some(dec!(1.2)), &[zero, zero]),
            None
        );
    }

    #[test]
    fn montants_en_texte() {
        assert_eq!(montant(Some(&json!("1 234,50"))), Some(dec!(1234.5)));
        assert_eq!(montant(Some(&json!(12.3))), Some(dec!(12.3)));
        // Arrondi au centime à l'entrée.
        assert_eq!(montant(Some(&json!(0.125))), Some(dec!(0.13)));
        assert_eq!(montant(Some(&Value::Null)), None);
    }
}
