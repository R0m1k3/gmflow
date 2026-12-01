//! EasyRé@ (JJA) : API JSON du site `easyrea.com`. Connexion par formulaire, session en cookies
//! (`token`, `xsrf-token`) et jeton CSRF en en-tête. Un compte peut couvrir plusieurs magasins :
//! chaque appel porte le code du magasin, sans « changer de société ».

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::{ErreurPortail, Genre, Magasin, PiecePortail};

const RACINE: &str = "https://api-prod.easyrea.com/private/api/easyrea";
const PAR_PAGE: i64 = 50;
/// Garde-fou : pages lues au plus par liste.
const PAGES_MAX: i64 = 40;

fn racine() -> String {
    #[cfg(feature = "test-utils")]
    if let Ok(u) = std::env::var("GMFLOW_EASYREA_URL") {
        return u.trim_end_matches('/').to_string();
    }
    RACINE.to_string()
}

fn autre(m: impl Into<String>) -> ErreurPortail {
    ErreurPortail::Autre(m.into())
}

fn reseau(e: reqwest::Error) -> ErreurPortail {
    // Sans l'adresse : celle d'un export porte le jeton de session.
    let e = e.without_url();
    if e.is_timeout() {
        autre("EasyRé@ ne répond pas (délai dépassé)")
    } else {
        autre(format!("EasyRé@ injoignable : {e}"))
    }
}

/// Segment d'adresse ou valeur de paramètre venue du portail, encodée.
fn enc(s: &str) -> String {
    let mut v = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            v.push(b as char);
        } else {
            v.push_str(&format!("%{b:02X}"));
        }
    }
    v
}

fn est_html(r: &reqwest::Response) -> bool {
    r.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.contains("html"))
}

fn anti_robot() -> ErreurPortail {
    autre("EasyRé@ refuse l'accès (page web au lieu des données : protection anti-robot ?)")
}

pub struct EasyRea {
    http: reqwest::Client,
    racine: String,
    cookies: BTreeMap<String, String>,
}

/// Filtre de la liste des commandes (copie de celui du site).
pub fn filtre(magasin: &str, statut: &str, page: i64) -> Value {
    let (code, suffixe) = magasin.split_once('-').unwrap_or((magasin, "0"));
    json!({
        "codeMagasin": code, "suffixeMagasin": suffixe, "nombreAffichage": PAR_PAGE,
        "ordreAffichage": "ORDER_DATE_FACTURATION_DESC", "page": page,
        "canal": "GESTION_PAR_ENTREPOT", "statut": statut, "typeCommande": "STANDARD",
        "motifsCommande": [], "entrepots": [], "typesExpedition": [], "typesFacture": [],
        "typesCommande": [], "numerosCommande": [], "codesClient": [], "rechercheCommande": "",
        "statutsLigneCommande": [], "numBonLivraisons": []
    })
}

fn date(v: &Value) -> Option<time::Date> {
    let s = v.as_str()?.get(..10)?;
    time::Date::parse(s, time::macros::format_description!("[year]-[month]-[day]")).ok()
}

fn texte(v: &Value, cle: &str) -> Option<String> {
    v.get(cle)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Factures et avoirs d'une page de la liste « FACTUREE ».
pub fn factures(magasin: &str, page: &Value) -> Vec<PiecePortail> {
    let mut v = Vec::new();
    for r in page["results"].as_array().into_iter().flatten() {
        let Some(numero) = texte(r, "numeroFacture") else {
            continue;
        };
        let genre = if r["avoir"].as_bool() == Some(true) {
            Genre::Avoir
        } else {
            Genre::Facture
        };
        v.push(PiecePortail {
            magasin: magasin.to_string(),
            genre,
            nom_fichier: format!("{} {numero}.pdf", genre.libelle()),
            cle: numero.clone(),
            numero,
            date: date(&r["dateFacture"]),
        });
    }
    v
}

/// Date de commande inscrite dans la référence client (`REA20261128FX`) : la liste des BL n'a
/// pas d'autre date.
fn date_dans_reference(r: &Value) -> Option<time::Date> {
    let s = texte(r, "numeroCommandeClient")?;
    let b = s.as_bytes();
    (0..b.len().saturating_sub(7)).find_map(|i| {
        let d = s.get(i..i + 8)?;
        if !d.starts_with("20") || !d.bytes().all(|x| x.is_ascii_digit()) {
            return None;
        }
        time::Date::parse(d, time::macros::format_description!("[year][month][day]")).ok()
    })
}

/// BL d'une page de la liste « BON_TRANSPORT » (commandes expédiées).
pub fn bons(magasin: &str, page: &Value) -> Vec<PiecePortail> {
    let mut v = Vec::new();
    for r in page["results"].as_array().into_iter().flatten() {
        let Some(commande) = texte(r, "numeroCommande") else {
            continue;
        };
        let mut nums: Vec<String> = r["numBonLivraisons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_string)
            .collect();
        if nums.is_empty()
            && let Some(n) = texte(r, "numeroBonLivraison")
        {
            nums.push(n);
        }
        // Une pièce par BL (l'export accepte un seul numéro) : un BL ajouté plus tard à la
        // commande ne fait pas rentrer une deuxième fois ceux déjà relevés.
        let jour = date(&r["dateExpedition"])
            .or_else(|| date(&r["dateLivraison"]))
            .or_else(|| date_dans_reference(r));
        for numero in nums {
            v.push(PiecePortail {
                magasin: magasin.to_string(),
                genre: Genre::Bl,
                nom_fichier: format!("BL {numero}.xlsx"),
                numero,
                date: jour,
                cle: commande.clone(),
            });
        }
    }
    v
}

/// Magasins de `GET /user/stores`.
pub fn magasins_de(v: &Value) -> Vec<Magasin> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let code = texte(m, "codeMagasin")?;
            let suffixe = m
                .get("suffixeMagasin")
                .map(|s| match s {
                    Value::Number(n) => n.to_string(),
                    _ => s.as_str().unwrap_or("0").trim().to_string(),
                })
                .unwrap_or_else(|| "0".into());
            Some(Magasin {
                code: format!("{code}-{suffixe}"),
                nom: texte(m, "raisonSociale").unwrap_or_default(),
                ville: texte(m, "ville").unwrap_or_default(),
            })
        })
        .collect()
}

impl EasyRea {
    /// Se connecte au portail.
    pub async fn connecter(identifiant: &str, mot_de_passe: &str) -> Result<Self, ErreurPortail> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(15))
            .user_agent("Mozilla/5.0 (compatible; GMFlow)")
            .build()
            .map_err(|e| autre(e.to_string()))?;
        let mut s = Self {
            http,
            racine: racine(),
            cookies: BTreeMap::new(),
        };
        let r = s
            .requete(reqwest::Method::POST, "/user/login")
            .form(&[("login", identifiant), ("password", mot_de_passe)])
            .send()
            .await
            .map_err(reseau)?;
        s.garder_cookies(&r);
        let statut = r.status();
        // Une page web (protection anti-robot) n'est pas un refus du mot de passe : pas de pause.
        if est_html(&r) {
            return Err(anti_robot());
        }
        if statut == reqwest::StatusCode::UNAUTHORIZED || statut == reqwest::StatusCode::FORBIDDEN {
            return Err(ErreurPortail::Refus(
                "EasyRé@ refuse l'identifiant ou le mot de passe".into(),
            ));
        }
        let corps = Self::json(r).await?;
        if !s.cookies.contains_key("token") {
            let message =
                texte(&corps, "message").unwrap_or_else(|| "pas de session ouverte".into());
            return Err(autre(format!("EasyRé@ : connexion impossible ({message})")));
        }
        Ok(s)
    }

    fn requete(&self, m: reqwest::Method, chemin: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .request(m, format!("{}{chemin}", self.racine))
            .header("Accept", "application/json, text/plain, */*")
            .header("Origin", "https://easyrea.com")
            .header("Referer", "https://easyrea.com/")
            .header("lang", "fr");
        if !self.cookies.is_empty() {
            let c: Vec<String> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            r = r.header("Cookie", c.join("; "));
        }
        if let Some(x) = self.cookies.get("xsrf-token") {
            r = r.header("X-CSRF-Token", x);
        }
        r
    }

    fn garder_cookies(&mut self, r: &reqwest::Response) {
        for v in r.headers().get_all(reqwest::header::SET_COOKIE) {
            let Ok(v) = v.to_str() else { continue };
            let paire = v.split(';').next().unwrap_or("");
            if let Some((k, val)) = paire.split_once('=') {
                self.cookies
                    .insert(k.trim().to_string(), val.trim().to_string());
            }
        }
    }

    async fn json(r: reqwest::Response) -> Result<Value, ErreurPortail> {
        let statut = r.status();
        let html = est_html(&r);
        if statut == reqwest::StatusCode::UNAUTHORIZED {
            return Err(autre("EasyRé@ a fermé la session"));
        }
        if !statut.is_success() {
            return Err(autre(format!("EasyRé@ répond {statut}")));
        }
        if html {
            return Err(anti_robot());
        }
        r.json()
            .await
            .map_err(|e| autre(format!("réponse EasyRé@ illisible : {e}")))
    }

    async fn get(&mut self, chemin: &str) -> Result<Value, ErreurPortail> {
        let r = self
            .requete(reqwest::Method::GET, chemin)
            .send()
            .await
            .map_err(reseau)?;
        self.garder_cookies(&r);
        Self::json(r).await
    }

    async fn post(&mut self, chemin: &str, corps: &Value) -> Result<Value, ErreurPortail> {
        let r = self
            .requete(reqwest::Method::POST, chemin)
            .json(corps)
            .send()
            .await
            .map_err(reseau)?;
        self.garder_cookies(&r);
        Self::json(r).await
    }

    async fn fichier(&mut self, chemin: &str) -> Result<Vec<u8>, ErreurPortail> {
        let r = self
            .requete(reqwest::Method::GET, chemin)
            .send()
            .await
            .map_err(reseau)?;
        self.garder_cookies(&r);
        if !r.status().is_success() {
            return Err(autre(format!("EasyRé@ répond {} (fichier)", r.status())));
        }
        Ok(r.bytes().await.map_err(reseau)?.to_vec())
    }

    pub async fn magasins(&mut self) -> Result<Vec<Magasin>, ErreurPortail> {
        Ok(magasins_de(&self.get("/user/stores").await?))
    }

    fn base(magasin: &str) -> String {
        let (code, suffixe) = magasin.split_once('-').unwrap_or((magasin, "0"));
        format!("/magasins/{}/{}/commandes", enc(code), enc(suffixe))
    }

    /// Factures et avoirs datés de `depuis` ou après, puis tous les BL en cours d'expédition.
    pub async fn pieces(
        &mut self,
        magasin: &str,
        depuis: time::Date,
    ) -> Result<Vec<PiecePortail>, ErreurPortail> {
        let chemin = format!("{}/commandesX3", Self::base(magasin));
        let mut v = Vec::new();
        'pages: for page in 0..PAGES_MAX {
            let r = self
                .post(&chemin, &filtre(magasin, "FACTUREE", page))
                .await?;
            let lus = factures(magasin, &r);
            let n = r["results"].as_array().map_or(0, Vec::len) as i64;
            for p in lus {
                // Liste triée de la plus récente à la plus ancienne.
                if p.date.is_some_and(|d| d < depuis) {
                    break 'pages;
                }
                v.push(p);
            }
            let total = r["nbResult"].as_i64().unwrap_or(0);
            if n < PAR_PAGE || (page + 1) * PAR_PAGE >= total {
                break;
            }
        }
        // BL : liste des commandes expédiées, de la plus récente à la plus ancienne, datées par
        // leur date de commande (un mois avant la livraison au plus). Un BL sans date compte comme
        // celui qui le précède.
        let limite_bl = depuis - time::Duration::days(31);
        'bl: for page in 0..PAGES_MAX {
            let r = self
                .post(&chemin, &filtre(magasin, "BON_TRANSPORT", page))
                .await?;
            for p in bons(magasin, &r) {
                if p.date.is_some_and(|d| d < limite_bl) {
                    break 'bl;
                }
                v.push(p);
            }
            let n = r["results"].as_array().map_or(0, Vec::len) as i64;
            let total = r["nbResult"].as_i64().unwrap_or(0);
            if n < PAR_PAGE || (page + 1) * PAR_PAGE >= total {
                break;
            }
        }
        Ok(v)
    }

    /// Contenu de la pièce ; `None` si le portail ne l'a pas (facture pas encore archivée).
    pub async fn telecharger(
        &mut self,
        p: &PiecePortail,
    ) -> Result<Option<Vec<u8>>, ErreurPortail> {
        let (code, suffixe) = p.magasin.split_once('-').unwrap_or((&p.magasin, "0"));
        match p.genre {
            Genre::Facture | Genre::Avoir => {
                let base = Self::base(&p.magasin);
                let v = self
                    .get(&format!("{base}/verifier/FACTUREE/{}", enc(&p.cle)))
                    .await?;
                let (Some(true), Some(ticket)) =
                    (v["factureExist"].as_bool(), v["archiveTicket"].as_str())
                else {
                    return Ok(None);
                };
                let b = self
                    .fichier(&format!(
                        "{base}/fichier/agice/FACTUREE/{}/{}",
                        enc(&p.cle),
                        enc(ticket)
                    ))
                    .await?;
                if !b.starts_with(b"%PDF") {
                    return Err(autre(format!(
                        "EasyRé@ : {} {} n'est pas un PDF",
                        p.genre.libelle(),
                        p.numero
                    )));
                }
                Ok(Some(b))
            }
            Genre::Bl => {
                let jeton = self.cookies.get("xsrf-token").cloned().unwrap_or_default();
                let b = self
                    .fichier(&format!(
                        "/fo/commande/export/xls/{}/{}/{}/GESTION_PAR_ENTREPOT/BON_TRANSPORT?lang=fr&numBonLivraisons={}&token={}",
                        enc(code),
                        enc(suffixe),
                        enc(&p.cle),
                        enc(&p.numero),
                        enc(&jeton)
                    ))
                    .await?;
                if !b.starts_with(b"PK") {
                    return Err(autre(format!(
                        "EasyRé@ : BL {} n'est pas un tableur",
                        p.numero
                    )));
                }
                Ok(Some(b))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn factures_et_avoirs() {
        let page = json!({"nbResult": 2, "results": [
            {"numeroFacture": "JJASA26FAC0154971", "dateFacture": "2026-11-23T00:00:00", "avoir": false},
            {"numeroFacture": "JJASA26AVO0043996", "dateFacture": "2026-11-16T00:00:00", "avoir": true},
            {"numeroFacture": null, "dateFacture": "2026-11-16T00:00:00"}
        ]});
        let v = factures("26662-1", &page);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].genre, Genre::Facture);
        assert_eq!(v[0].nom_fichier, "Facture JJASA26FAC0154971.pdf");
        assert_eq!(v[0].date, Some(time::macros::date!(2026 - 11 - 23)));
        assert_eq!(v[1].genre, Genre::Avoir);
        assert_eq!(v[1].nom_fichier, "Avoir JJASA26AVO0043996.pdf");
    }

    #[test]
    fn bons_avec_plusieurs_numeros() {
        let page = json!({"nbResult": 2, "results": [
            {"numeroCommande": "FR26STD0216001", "numeroCommandeClient": "REA20261128FX", "numBonLivraisons": ["FX2600088048-0216001", "FX2600088049-0216001"]},
            {"numeroCommande": "FR26STD0216002", "numBonLivraisons": []}
        ]});
        let v = bons("26662-1", &page);
        // Une pièce par BL : un BL ajouté plus tard à la commande n'en refait pas entrer un autre.
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].genre, Genre::Bl);
        assert_eq!(v[0].numero, "FX2600088048-0216001");
        assert_eq!(v[1].numero, "FX2600088049-0216001");
        assert_eq!(v[1].cle, "FR26STD0216001");
        assert_eq!(v[1].nom_fichier, "BL FX2600088049-0216001.xlsx");
        assert_eq!(v[0].date, Some(time::macros::date!(2026 - 11 - 28)));
    }

    #[test]
    fn segments_encodes() {
        assert_eq!(enc("JJASA26FAC0154971"), "JJASA26FAC0154971");
        assert_eq!(enc("a/b?c&d e"), "a%2Fb%3Fc%26d%20e");
    }

    #[test]
    fn date_valide_dans_la_reference() {
        let r = json!({"numeroCommandeClient": "X2099REA20261128FX"});
        assert_eq!(
            date_dans_reference(&r),
            Some(time::macros::date!(2026 - 11 - 28))
        );
        assert_eq!(
            date_dans_reference(&json!({"numeroCommandeClient": "WEB995989"})),
            None
        );
    }

    #[test]
    fn magasins_codes() {
        let v = magasins_de(&json!([
            {"codeMagasin": "26662", "suffixeMagasin": "1", "raisonSociale": "FOIR FOUILLE HOUDEMONT", "ville": "54180 HEILLECOURT"},
            {"codeMagasin": "12425", "suffixeMagasin": 0, "raisonSociale": "FOIR FOUILLE NANCY", "ville": "54390 FROUARD"}
        ]));
        assert_eq!(v[0].code, "26662-1");
        assert_eq!(v[1].code, "12425-0");
        assert_eq!(v[1].nom, "FOIR FOUILLE NANCY");
    }

    #[test]
    fn filtre_magasin() {
        let f = filtre("26662-1", "FACTUREE", 2);
        assert_eq!(f["codeMagasin"], "26662");
        assert_eq!(f["suffixeMagasin"], "1");
        assert_eq!(f["page"], 2);
        assert_eq!(f["nombreAffichage"], 50);
    }
}

/// Essai sur le vrai portail (lecture seule) :
/// `EASYREA_LOGIN=… EASYREA_MDP=… cargo test -p gmflow-core vrai_portail -- --ignored --nocapture`.
#[cfg(test)]
mod reel {
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn vrai_portail() {
        let (Ok(l), Ok(m)) = (std::env::var("EASYREA_LOGIN"), std::env::var("EASYREA_MDP")) else {
            return;
        };
        let mut c = EasyRea::connecter(&l, &m).await.unwrap();
        let mags = c.magasins().await.unwrap();
        println!("{mags:?}");
        let depuis = time::macros::date!(2026 - 11 - 15);
        let v = c.pieces(&mags[0].code, depuis).await.unwrap();
        for p in &v {
            println!("{:?} {} {:?} {}", p.genre, p.numero, p.date, p.nom_fichier);
        }
        for g in [Genre::Facture, Genre::Bl] {
            if let Some(p) = v.iter().find(|p| p.genre == g) {
                let b = c.telecharger(p).await.unwrap().unwrap();
                println!("{} : {} octets", p.nom_fichier, b.len());
            }
        }
        assert!(matches!(
            EasyRea::connecter(&l, "mauvais-mot-de-passe").await,
            Err(ErreurPortail::Refus(_))
        ));
    }
}
