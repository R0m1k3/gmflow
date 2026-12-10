//! API RTMP : refus pour un non-admin sur chaque route, puis « Préparer le mois » avec un Apiflow simulé.

mod commun;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use commun::Appli;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const MDP: &str = "un mot de passe solide";

const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/rtmp/contrats"),
    ("POST", "/api/facturation/rtmp/contrats"),
    ("PUT", "/api/facturation/rtmp/contrats/1"),
    ("GET", "/api/facturation/rtmp/mois"),
    ("POST", "/api/facturation/rtmp/apercu"),
    ("POST", "/api/facturation/rtmp/preparer"),
    ("GET", "/api/facturation/rtmp/rappel"),
    ("GET", "/api/facturation/rtmp/source/1"),
];

#[test]
fn toutes_les_routes_rtmp_sont_listees() {
    let source = include_str!("../src/routes/facturation_rtmp.rs");
    let mut n = 0;
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau.trim_start().trim_start_matches('"');
        let chemin = &debut[..debut.find('"').unwrap()];
        let motif = format!(
            "/api/facturation/rtmp{}",
            chemin.replace("{id}", "1").replace("{facture_id}", "1")
        );
        assert!(
            ROUTES.iter().any(|(_, p)| *p == motif),
            "route {chemin} absente de la liste"
        );
        n += 1;
    }
    assert!(n >= 7, "{n}");
}

#[tokio::test]
async fn refus_pour_un_compte_non_admin_sur_chaque_route_rtmp() {
    let app = Appli::new().await;
    let s = app.societe("Frouard").await;
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp", MDP, "responsable", Some(s)).await;
    let c_resp = app.connecter("resp", MDP).await;
    let c_admin = app.connecter("admin", MDP).await;
    for (methode, chemin) in ROUTES {
        let corps = (*methode != "GET").then(|| json!({}));
        let r = app.requete(methode, chemin, corps.clone(), None).await;
        assert_eq!(r.code, StatusCode::UNAUTHORIZED, "{methode} {chemin}");
        let r = app
            .requete(methode, chemin, corps.clone(), Some(&c_resp))
            .await;
        assert_eq!(r.code, StatusCode::FORBIDDEN, "{methode} {chemin}");
        assert_eq!(r.json["code"], "interdit");
        let r = app.requete(methode, chemin, corps, Some(&c_admin)).await;
        assert!(
            r.code != StatusCode::UNAUTHORIZED && r.code != StatusCode::FORBIDDEN,
            "{methode} {chemin} -> {}",
            r.code
        );
    }
    // Sans l'en-tête X-GMFlow, une mutation est refusée même à l'administrateur.
    let r = app
        .requete_brute(
            "POST",
            "/api/facturation/rtmp/preparer",
            Some(json!({})),
            Some(&c_admin),
            false,
        )
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

type Demandes = Arc<Mutex<Vec<HashMap<String, String>>>>;

/// Apiflow simulé : clé `bon` exigée, un CA par site pour novembre 2026.
async fn faux_apiflow(demandes: Demandes) -> String {
    async fn ca(
        State(d): State<Demandes>,
        h: HeaderMap,
        Query(q): Query<HashMap<String, String>>,
    ) -> axum::response::Response {
        if h.get("x-api-key").and_then(|v| v.to_str().ok()) != Some("bon") {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Clé d'API requise" })),
            )
                .into_response();
        }
        d.lock().unwrap().push(q.clone());
        let site = q.get("site").cloned().unwrap_or_default();
        let (net, brut) = match site.as_str() {
            "579" => ("398781.0000", "401481.3100"),
            "292" => ("392908.6500", "397337.0900"),
            _ => return Json(json!({ "ca": [] })).into_response(),
        };
        Json(json!({ "groupBy": "mois", "site": site, "ca": [{
            "periode": "2026-11", "site": site, "ca_ttc": net, "ca_ttc_brut": brut }] }))
        .into_response()
    }
    let app = Router::new()
        .route("/api/performance/ca", get(ca))
        .with_state(demandes);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let adresse = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    adresse
}

#[tokio::test]
async fn preparer_le_mois_de_bout_en_bout() {
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let c = Some(c.as_str());
    let pool = app.pool();
    let ms = app.societe("MS CONSULTANTS").await;
    let nancy = app.societe("NANCY DIFFUSION").await;
    sqlx::query("update societe set emettrice = true, holding = true where id = $1")
        .bind(ms)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("update societe set code_site = '579' where id = $1")
        .bind(nancy)
        .execute(pool)
        .await
        .unwrap();
    let client: i64 = sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, societe_id) values ('NANCY DIFFUSION', 'Houdemont', $1) returning id",
    )
    .bind(nancy)
    .fetch_one(pool)
    .await
    .unwrap();

    // Contrat : taux hors limites refusé, puis créé.
    let corps = json!({ "societe_id": ms, "client_id": client, "taux": 1.2, "taux_tva": 20 });
    let r = app
        .requete(
            "POST",
            "/api/facturation/rtmp/contrats",
            Some(json!({ "societe_id": ms, "client_id": client, "taux": 0, "taux_tva": 20 })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    let r = app
        .requete("POST", "/api/facturation/rtmp/contrats", Some(corps), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let contrat = r.json["id"].as_i64().unwrap();
    assert_eq!(r.json["site_effectif"], "579");

    // Sans serveur du magasin : l'écran répond, avec le message et la saisie possible.
    let r = app
        .requete("GET", "/api/facturation/rtmp/mois?mois=2026-11", None, c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert!(r.json["lignes"][0]["ca"]["valeur"].is_null());
    assert!(
        r.json["lignes"][0]["ca"]["erreur"]
            .as_str()
            .unwrap()
            .contains("non configuré")
    );

    // Apiflow simulé.
    let demandes: Demandes = Arc::default();
    let adresse = faux_apiflow(demandes.clone()).await;
    let r = app
        .requete(
            "PUT",
            "/api/admin/serveur-api",
            Some(json!({ "adresse": adresse, "jeton": "bon" })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{}", r.json);
    let r = app
        .requete("GET", "/api/facturation/rtmp/mois?mois=2026-11", None, c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["libelle"], "novembre 2026");
    let l = &r.json["lignes"][0];
    assert_eq!(l["ca"]["valeur"].as_f64(), Some(398781.0));
    assert_eq!(l["calcul"]["ht"].as_f64(), Some(4785.37));
    assert_eq!(l["calcul"]["tva"].as_f64(), Some(957.07));
    assert_eq!(l["calcul"]["ttc"].as_f64(), Some(5742.44));
    let d = demandes.lock().unwrap().clone();
    assert_eq!(d[0]["site"], "579");
    assert_eq!(d[0]["groupBy"], "mois");
    assert_eq!(
        (d[0]["dateDebut"].as_str(), d[0]["dateFin"].as_str()),
        ("2026-11-01", "2026-11-30")
    );

    // Aperçu d'un CA saisi.
    let r = app
        .requete(
            "POST",
            "/api/facturation/rtmp/apercu",
            Some(json!({ "contrat_id": contrat, "ca_ttc": 1000 })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert_eq!(r.json["ht"].as_f64(), Some(12.0));

    // Mois en cours ou futur : refusé ; CA nul : refusé.
    let r = app
        .requete("POST", "/api/facturation/rtmp/preparer", Some(json!({ "mois": "2099-01", "contrats": [{ "contrat_id": contrat, "ca_ttc": 1000 }] })), c)
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    let r = app
        .requete(
            "POST",
            "/api/facturation/rtmp/preparer",
            Some(
                json!({ "mois": "2026-11", "contrats": [{ "contrat_id": contrat, "ca_ttc": 0 }] }),
            ),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);

    // Création du brouillon, source notée ; deuxième tentative : 409 « déjà facturé ».
    let corps = json!({ "mois": "2026-11", "contrats": [{ "contrat_id": contrat, "ca_ttc": 398781.0, "ca_apiflow": 398781.0 }] });
    let r = app
        .requete(
            "POST",
            "/api/facturation/rtmp/preparer",
            Some(corps.clone()),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let id = r.json["factures"][0].as_i64().unwrap();
    let r = app
        .requete("GET", &format!("/api/facturation/factures/{id}"), None, c)
        .await;
    assert_eq!(r.json["nature"], "rtmp");
    assert_eq!(r.json["total_ttc"].as_f64(), Some(5742.44));
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/rtmp/source/{id}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.json["ca_source"], "apiflow");
    let r = app
        .requete("POST", "/api/facturation/rtmp/preparer", Some(corps), c)
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    assert_eq!(r.json["code"], "etat");
    let r = app
        .requete("GET", "/api/facturation/rtmp/mois?mois=2026-11", None, c)
        .await;
    assert_eq!(r.json["lignes"][0]["deja"]["facture_id"].as_i64(), Some(id));

    // Désactivation.
    let r = app
        .requete("PUT", &format!("/api/facturation/rtmp/contrats/{contrat}"), Some(json!({ "societe_id": ms, "client_id": client, "taux": 1.2, "taux_tva": 20, "actif": false })), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let r = app
        .requete("GET", "/api/facturation/rtmp/mois?mois=2026-11", None, c)
        .await;
    assert_eq!(r.json["lignes"].as_array().unwrap().len(), 0);
    let _: Value = r.json;
    app.fermer().await;
}
