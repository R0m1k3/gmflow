//! API RTMP : refus pour un non-admin sur chaque route, puis « Préparer le mois » (CA saisi).

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::{Value, json};

const MDP: &str = "un mot de passe solide";

const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/rtmp/contrats"),
    ("POST", "/api/facturation/rtmp/contrats"),
    ("PUT", "/api/facturation/rtmp/contrats/1"),
    ("GET", "/api/facturation/rtmp/mois"),
    ("POST", "/api/facturation/rtmp/apercu"),
    ("POST", "/api/facturation/rtmp/preparer"),
    ("GET", "/api/facturation/rtmp/rappel"),
];

#[test]
fn toutes_les_routes_rtmp_sont_listees() {
    let source = include_str!("../src/routes/facturation_rtmp.rs");
    let mut n = 0;
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau.trim_start().trim_start_matches('"');
        let chemin = &debut[..debut.find('"').unwrap()];
        let motif = format!("/api/facturation/rtmp{}", chemin.replace("{id}", "1"));
        assert!(
            ROUTES.iter().any(|(_, p)| *p == motif),
            "route {chemin} absente de la liste"
        );
        n += 1;
    }
    assert!(n >= 6, "{n}");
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

    // L'écran du mois : un contrat, rien de pré-rempli (le CA est saisi), rien de déjà facturé.
    let r = app
        .requete("GET", "/api/facturation/rtmp/mois?mois=2026-11", None, c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["libelle"], "novembre 2026");
    assert_eq!(r.json["lignes"].as_array().unwrap().len(), 1);
    assert!(r.json["lignes"][0]["deja"].is_null());
    assert!(r.json["lignes"][0].get("ca").is_none());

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

    // Sans CA : refusé. Création du brouillon ; deuxième tentative : 409 « déjà facturé ».
    let corps =
        json!({ "mois": "2026-11", "contrats": [{ "contrat_id": contrat, "ca_ttc": 398781.0 }] });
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

    // L'envoi propose le dépôt en achat chez la société cliente (nature RTMP) dès qu'elle a une adresse de dépôt.
    let url = format!("/api/facturation/factures/{id}/envoi");
    let r = app.requete("GET", &url, None, c).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["depot_achat_propose"], false);
    sqlx::query("update societe set adresse_depot = 'achats@nancy.test', outil_depot = 'dext' where id = $1")
        .bind(nancy)
        .execute(pool)
        .await
        .unwrap();
    let r = app.requete("GET", &url, None, c).await;
    assert_eq!(r.json["depot_achat_propose"], true, "{}", r.json);
    assert!(!r.json["depot_achat"].is_null());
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
