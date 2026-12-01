//! Relève d'une boîte portail (EasyRé@) contre un faux portail. Le faux portail est unique pour
//! tout le binaire de test (`GMFLOW_EASYREA_URL`) ; le scénario dépend de l'identifiant.

mod commun;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use axum::Router;
use axum::extract::{Form, Path};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use commun::Banc;
use gmflow_core::crypto::Chiffreur;
use gmflow_core::test_utils::CLE_TEST;
use gmflow_worker::{releve, test_boite};
use serde_json::{Value, json};

static TELECHARGEMENTS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
static DEMARRE: OnceLock<()> = OnceLock::new();
static PORT: AtomicUsize = AtomicUsize::new(0);

fn compte(h: &HeaderMap) -> String {
    h.get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split("; ")
                .find_map(|p| p.strip_prefix("token=").map(str::to_string))
        })
        .unwrap_or_default()
}

fn compter(login: &str) {
    *TELECHARGEMENTS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(login.to_string())
        .or_default() += 1;
}

fn telechargements(login: &str) -> usize {
    TELECHARGEMENTS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .get(login)
        .copied()
        .unwrap_or(0)
}

fn aujourd_hui() -> String {
    time::OffsetDateTime::now_utc().date().to_string()
}

async fn login(Form(f): Form<HashMap<String, String>>) -> Response {
    let l = f.get("login").cloned().unwrap_or_default();
    if l.starts_with("bloque") {
        return (
            StatusCode::FORBIDDEN,
            [(header::CONTENT_TYPE, "text/html")],
            "<html>Access denied</html>",
        )
            .into_response();
    }
    if l.starts_with("refus") || f.get("password").map(String::as_str) != Some("secret") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    (
        axum::response::AppendHeaders([
            (header::SET_COOKIE, format!("token={l}; Path=/; HttpOnly")),
            (header::SET_COOKIE, "xsrf-token=x1; Path=/".to_string()),
        ]),
        axum::Json(json!({ "login": l, "type": "client" })),
    )
        .into_response()
}

async fn magasins(h: HeaderMap) -> Response {
    if compte(&h).starts_with("html") {
        return (
            [(header::CONTENT_TYPE, "text/html")],
            "<html>Request unsuccessful. Incapsula incident</html>",
        )
            .into_response();
    }
    if h.get("x-csrf-token").and_then(|v| v.to_str().ok()) != Some("x1") {
        return StatusCode::FORBIDDEN.into_response();
    }
    axum::Json(json!([
        {"codeMagasin": "26662", "suffixeMagasin": "1", "raisonSociale": "FOIR FOUILLE HOUDEMONT", "ville": "54180 HEILLECOURT"},
        {"codeMagasin": "12425", "suffixeMagasin": "0", "raisonSociale": "FOIR FOUILLE NANCY", "ville": "54390 FROUARD"}
    ]))
    .into_response()
}

async fn liste(Path((c, s)): Path<(String, String)>, axum::Json(f): axum::Json<Value>) -> Response {
    let jour = format!("{}T00:00:00", aujourd_hui());
    let ref_client = format!("REA{}FX", aujourd_hui().replace('-', ""));
    let r = match (f["statut"].as_str(), f["page"].as_i64()) {
        (Some("FACTUREE"), Some(0)) => json!({"nbResult": 5, "results": [
            {"numeroFacture": format!("FAC{c}{s}1"), "dateFacture": jour, "avoir": false},
            {"numeroFacture": format!("ABSENTE{c}"), "dateFacture": jour, "avoir": false},
            {"numeroFacture": format!("AVO{c}{s}1"), "dateFacture": jour, "avoir": true},
            {"numeroFacture": "MOISDERNIER", "dateFacture": format!("{}T00:00:00", time::OffsetDateTime::now_utc().date() - time::Duration::days(45)), "avoir": false},
            {"numeroFacture": "ANCIENNE", "dateFacture": "2020-01-01T00:00:00", "avoir": false}
        ]}),
        (Some("BON_TRANSPORT"), Some(0)) => json!({"nbResult": 2, "results": [
            {"numeroCommande": "FR26STD1", "numeroCommandeClient": ref_client, "numBonLivraisons": [format!("FX{c}-1")]},
            {"numeroCommande": "FR26STD0", "numeroCommandeClient": "REA20200101FX", "numBonLivraisons": ["FXVIEUX-1"]}
        ]}),
        _ => json!({"nbResult": 0, "results": []}),
    };
    axum::Json(r).into_response()
}

async fn verifier(Path((_c, _s, n)): Path<(String, String, String)>) -> Response {
    if n.starts_with("ABSENTE") {
        return axum::Json(json!({"factureExist": false})).into_response();
    }
    axum::Json(json!({"factureExist": true, "archiveTicket": "T1"})).into_response()
}

async fn fichier(
    h: HeaderMap,
    Path((_c, _s, n, _t)): Path<(String, String, String, String)>,
) -> Response {
    compter(&compte(&h));
    (
        [(header::CONTENT_TYPE, "application/pdf")],
        format!("%PDF-1.4 pièce {n}").into_bytes(),
    )
        .into_response()
}

async fn export(h: HeaderMap) -> Response {
    compter(&compte(&h));
    (
        [(header::CONTENT_TYPE, "application/vnd.ms-excel")],
        b"PK\x03\x04 faux tableur".to_vec(),
    )
        .into_response()
}

fn demarrer() {
    DEMARRE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let p = "/private/api/easyrea";
                let app = Router::new()
                    .route(&format!("{p}/user/login"), post(login))
                    .route(&format!("{p}/user/stores"), get(magasins))
                    .route(
                        &format!("{p}/magasins/{{c}}/{{s}}/commandes/commandesX3"),
                        post(liste),
                    )
                    .route(
                        &format!("{p}/magasins/{{c}}/{{s}}/commandes/verifier/FACTUREE/{{n}}"),
                        get(verifier),
                    )
                    .route(
                        &format!(
                            "{p}/magasins/{{c}}/{{s}}/commandes/fichier/agice/FACTUREE/{{n}}/{{t}}"
                        ),
                        get(fichier),
                    )
                    .route(
                        &format!(
                            "{p}/fo/commande/export/xls/{{c}}/{{s}}/{{n}}/{{canal}}/{{statut}}"
                        ),
                        get(export),
                    );
                let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(l.local_addr().unwrap().port()).unwrap();
                axum::serve(l, app).await.unwrap();
            });
        });
        let port = rx.recv().unwrap();
        PORT.store(port as usize, Ordering::SeqCst);
        // SAFETY : posée une seule fois, avant tout appel au portail.
        unsafe {
            std::env::set_var(
                "GMFLOW_EASYREA_URL",
                format!("http://127.0.0.1:{port}/private/api/easyrea"),
            )
        };
    });
}

async fn boite_portail(banc: &Banc, login: &str, magasins: &[&str]) -> i64 {
    demarrer();
    let soc = banc.societe("NANCY DIFFUSION").await;
    let chiffre = Chiffreur::new(&CLE_TEST).chiffrer(b"secret");
    let dossiers: Vec<String> = magasins.iter().map(|d| d.to_string()).collect();
    sqlx::query_scalar(
        "insert into boite_mail (societe_id, libelle, serveur, port, identifiant, mot_de_passe_chiffre,
                                 dossiers, reprise_mois, active, portail)
         values ($1, 'JJA', 'easyrea.com', 443, $2, $3, $4, 0, true, 'easyrea') returning id",
    )
    .bind(soc)
    .bind(login)
    .bind(chiffre)
    .bind(dossiers)
    .fetch_one(banc.pool())
    .await
    .unwrap()
}

async fn erreur(banc: &Banc, boite: i64) -> (Option<String>, i32, bool) {
    sqlx::query_as("select derniere_erreur, echecs_auth, pause_auto from boite_mail where id = $1")
        .bind(boite)
        .fetch_one(banc.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn releve_factures_avoirs_bl() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-releve", &["26662-1"]).await;

    let b = releve::relever(&banc.ctx, boite).await.unwrap();
    assert!(b.bail_obtenu);
    // Facture, avoir, BL récent ; ni la facture absente du portail, ni l'ancienne, ni le vieux BL.
    assert_eq!((b.messages_lus, b.nouveaux_mails), (3, 3));
    let pieces: Vec<(String, String)> =
        sqlx::query_as("select p.nom, p.type_mime from piece_jointe p order by p.nom")
            .fetch_all(banc.pool())
            .await
            .unwrap();
    let noms: Vec<&str> = pieces.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(
        noms,
        [
            "Avoir AVO2666211.pdf",
            "BL FX26662-1.xlsx",
            "Facture FAC2666211.pdf"
        ]
    );
    assert_eq!(
        banc.compter(
            "select count(*) from mail where categorie = 'document_seul' and categorie_par = 'regle'
               and tri_etat = 'trie' and message_id like 'easyrea.26662-1.%@portail.gmflow'"
        )
        .await,
        3
    );
    assert_eq!(
        banc.compter(&format!(
            "select count(*) from mail_boite where boite_id = {boite} and dossier = '26662-1'"
        ))
        .await,
        3
    );
    let (err, _, _) = erreur(&banc, boite).await;
    assert_eq!(err, None);
    assert_eq!(telechargements("ok-releve"), 3);
    banc.fermer().await;
}

#[tokio::test]
async fn deja_vue_pas_retelechargee() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-deux", &["26662-1"]).await;
    releve::relever(&banc.ctx, boite).await.unwrap();
    let b = releve::relever(&banc.ctx, boite).await.unwrap();
    assert_eq!((b.messages_lus, b.nouveaux_mails), (0, 0));
    assert_eq!(telechargements("ok-deux"), 3);
    assert_eq!(banc.compter("select count(*) from mail").await, 3);
    assert_eq!(banc.compter("select count(*) from mail_boite").await, 3);
    banc.fermer().await;
}

#[tokio::test]
async fn facture_absente_sautee() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-absente", &["12425-0"]).await;
    releve::relever(&banc.ctx, boite).await.unwrap();
    assert_eq!(
        banc.compter("select count(*) from mail where objet like '%ABSENTE%'")
            .await,
        0
    );
    assert_eq!(banc.compter("select count(*) from mail").await, 3);
    banc.fermer().await;
}

#[tokio::test]
async fn magasin_inconnu() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-inconnu", &["99999-0", "26662-1"]).await;
    assert!(releve::relever(&banc.ctx, boite).await.is_err());
    let (err, echecs, _) = erreur(&banc, boite).await;
    assert!(err.unwrap().contains("magasin 99999-0 absent"));
    assert_eq!(echecs, 0);
    // L'autre magasin est quand même relevé.
    assert_eq!(banc.compter("select count(*) from mail").await, 3);
    banc.fermer().await;
}

#[tokio::test]
async fn login_refuse() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "refus-1", &["26662-1"]).await;
    for _ in 0..3 {
        assert!(releve::relever(&banc.ctx, boite).await.is_err());
    }
    let (err, echecs, pause) = erreur(&banc, boite).await;
    assert!(err.unwrap().contains("refuse"));
    assert_eq!((echecs, pause), (3, true));
    banc.fermer().await;
}

#[tokio::test]
async fn page_web_au_lieu_des_donnees() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "html-1", &["26662-1"]).await;
    assert!(releve::relever(&banc.ctx, boite).await.is_err());
    let (err, echecs, _) = erreur(&banc, boite).await;
    assert!(err.unwrap().contains("anti-robot"));
    assert_eq!(echecs, 0);
    banc.fermer().await;
}

#[tokio::test]
async fn page_anti_robot_au_login_pas_un_refus() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "bloque-1", &["26662-1"]).await;
    for _ in 0..3 {
        assert!(releve::relever(&banc.ctx, boite).await.is_err());
    }
    let (err, echecs, pause) = erreur(&banc, boite).await;
    assert!(err.unwrap().contains("anti-robot"));
    assert_eq!((echecs, pause), (0, false));
    banc.fermer().await;
}

#[tokio::test]
async fn reprise_gardee_apres_la_premiere_releve() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-reprise", &["26662-1"]).await;
    // Première relève il y a 10 jours, avec la reprise « ce mois-ci » : rien d'avant ce mois-là.
    releve::relever(&banc.ctx, boite).await.unwrap();
    sqlx::query("update mail_boite set vu_le = now() - interval '10 days'")
        .execute(banc.pool())
        .await
        .unwrap();
    sqlx::query("delete from mail where objet like 'Facture%'")
        .execute(banc.pool())
        .await
        .unwrap();
    releve::relever(&banc.ctx, boite).await.unwrap();
    // La facture du jour revient ; celle d'il y a 45 jours (avant le début de la reprise) jamais.
    assert_eq!(
        banc.compter("select count(*) from mail where objet like '%MOISDERNIER%'")
            .await,
        0
    );
    assert_eq!(
        banc.compter("select count(*) from mail where objet like 'Facture%'")
            .await,
        1
    );
    banc.fermer().await;
}

#[tokio::test]
async fn portail_en_erreur_pas_relance_toutes_les_5_minutes() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-espace", &["99999-0"]).await;
    assert!(releve::relever(&banc.ctx, boite).await.is_err());
    // Relève en échec il y a une minute : le tour suivant ne la repousse pas.
    assert_eq!(gmflow_worker::planif::tour(banc.pool()).await.unwrap(), 0);
    banc.fermer().await;
}

#[tokio::test]
async fn test_de_boite_portail() {
    let banc = Banc::new().await;
    let boite = boite_portail(&banc, "ok-test", &[]).await;
    test_boite::tester(&banc.ctx, boite).await.unwrap();
    let t: Value = sqlx::query_scalar("select dernier_test from boite_mail where id = $1")
        .bind(boite)
        .fetch_one(banc.pool())
        .await
        .unwrap();
    assert_eq!(t["ok"], true);
    assert_eq!(t["dossiers"], json!(["26662-1", "12425-0"]));
    assert_eq!(
        t["dossiers_detail"][0]["affiche"],
        "26662-1 · FOIR FOUILLE HOUDEMONT · 54180 HEILLECOURT"
    );
    banc.fermer().await;
}
