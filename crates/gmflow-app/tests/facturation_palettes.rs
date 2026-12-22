//! API des palettes BMB : refus pour un non-admin sur chaque route, puis prix et enlèvement.

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::json;

const MDP: &str = "un mot de passe solide";

const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/palettes"),
    ("POST", "/api/facturation/palettes/facture"),
    ("PUT", "/api/facturation/palettes/tarifs"),
];

#[test]
fn toutes_les_routes_palettes_sont_listees() {
    let source = include_str!("../src/routes/facturation_palettes.rs");
    let mut n = 0;
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau.trim_start().trim_start_matches('"');
        let chemin = &debut[..debut.find('"').unwrap()];
        let motif = format!("/api/facturation/palettes{}", chemin.trim_end_matches('/'));
        assert!(
            ROUTES.iter().any(|(_, p)| *p == motif),
            "route {chemin} absente de la liste"
        );
        n += 1;
    }
    assert!(n >= 3, "{n}");
}

#[tokio::test]
async fn refus_pour_un_compte_non_admin_sur_chaque_route_palettes() {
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
            "/api/facturation/palettes/facture",
            Some(json!({})),
            Some(&c_admin),
            false,
        )
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

#[tokio::test]
async fn prix_puis_enlevement() {
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let c = Some(c.as_str());
    let s = app.societe("MAGASIN A").await;
    sqlx::query("update societe set emettrice = true where id = $1")
        .bind(s)
        .execute(app.pool())
        .await
        .unwrap();
    sqlx::query("insert into client_facture (raison_sociale, adresse) values ('BMB', 'Metz')")
        .execute(app.pool())
        .await
        .unwrap();
    let r = app
        .requete(
            "PUT",
            "/api/facturation/palettes/tarifs",
            Some(json!({"europe": 4.25, "perdue": 1.1})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json, json!({"europe": 4.25, "perdue": 1.1}));
    let r = app
        .requete("GET", "/api/facturation/palettes", None, c)
        .await;
    assert_eq!(r.json["client"]["raison_sociale"], "BMB");
    let jour = r.json["aujourdhui"].clone();
    let r = app
        .requete(
            "POST",
            "/api/facturation/palettes/facture",
            Some(json!({"societe_id": s, "date_enlevement": jour, "europe": 10, "perdue": 7})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let id = r.json["facture_id"].as_i64().unwrap();
    let chemin = format!("/api/facturation/palettes?societe_id={s}");
    let r = app.requete("GET", &chemin, None, c).await;
    assert_eq!(r.json["factures"][0]["id"], id);
    assert_eq!(r.json["factures"][0]["europe"], 10.0);
    assert_eq!(r.json["factures"][0]["total_ttc"], 60.24);
    app.fermer().await;
}
