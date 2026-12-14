//! API du rachat TTM : réservée aux administrateurs (chaque route), puis un parcours complet
//! (appel saisi, contrôles, facture de rachat, déjà facturé, tarifs, solde, PDF déposé).

mod commun;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use commun::Appli;
use serde_json::{Value, json};
use tower::ServiceExt;

const MDP: &str = "un mot de passe solide";

/// Chaque route du module TTM. Le test `toutes_les_routes_sont_listees` relit
/// `routes/facturation_ttm.rs` : une route ajoutée sans être ici fait échouer le test.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/ttm/appels"),
    ("POST", "/api/facturation/ttm/appels"),
    ("GET", "/api/facturation/ttm/appels/1"),
    ("PUT", "/api/facturation/ttm/appels/1"),
    ("GET", "/api/facturation/ttm/appels/1/pdf"),
    ("POST", "/api/facturation/ttm/appels/1/statut"),
    ("POST", "/api/facturation/ttm/appels/1/facture"),
    ("POST", "/api/facturation/ttm/depot"),
    ("GET", "/api/facturation/ttm/depots"),
    ("GET", "/api/facturation/ttm/tarifs"),
    ("POST", "/api/facturation/ttm/tarifs"),
    ("DELETE", "/api/facturation/ttm/tarifs/1"),
    ("GET", "/api/facturation/ttm/solde"),
];

#[test]
fn toutes_les_routes_sont_listees() {
    let source = include_str!("../src/routes/facturation_ttm.rs");
    let mut chemins = Vec::new();
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau
            .trim_start()
            .trim_start_matches(|c: char| c.is_whitespace() || c == '"');
        let fin = debut.find('"').unwrap();
        chemins.push(debut[..fin].to_string());
    }
    assert!(chemins.len() >= 8, "{chemins:?}");
    for c in chemins {
        let motif = format!("/api/facturation/ttm{}", c.replace("{id}", "1"));
        assert!(
            ROUTES.iter().any(|(_, p)| *p == motif),
            "route {c} absente de la liste des routes testées"
        );
    }
}

#[tokio::test]
async fn refus_pour_un_compte_non_admin_sur_chaque_route() {
    let app = Appli::new().await;
    let s = app.societe("Frouard").await;
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp", MDP, "responsable", Some(s)).await;
    let c_resp = app.connecter("resp", MDP).await;
    let c_admin = app.connecter("admin", MDP).await;
    for (methode, chemin) in ROUTES {
        let corps = (*methode != "GET" && *methode != "DELETE").then(|| json!({}));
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
    // Un PDF déposé par un non-admin : refusé, rien n'est créé.
    let req = Request::builder()
        .method("POST")
        .uri("/api/facturation/ttm/depot?nom=a.pdf")
        .header("x-gmflow", "1")
        .header(header::COOKIE, &c_resp)
        .body(Body::from(b"%PDF-1.4 x".to_vec()))
        .unwrap();
    let rep = app.routeur.clone().oneshot(req).await.unwrap();
    assert_eq!(rep.status(), StatusCode::FORBIDDEN);
    assert_eq!(app.compter("select count(*) from document").await, 0);
    // Mutation sans l'en-tête X-GMFlow : refusée même pour l'administrateur.
    let r = app
        .requete_brute(
            "POST",
            "/api/facturation/ttm/appels",
            Some(json!({})),
            Some(&c_admin),
            false,
        )
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

#[tokio::test]
async fn parcours_complet() {
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let soc = app.societe("FROUARD DISTRIBUTION").await;
    let cookie_brut = app.connecter("admin", MDP).await;
    let cookie = cookie_brut.as_str();
    let c = Some(cookie);
    sqlx::query(
        "update societe set siret = '47869351800050', tva = 'FR28478693518', emettrice = true,
             adresse_emission = '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard' where id = $1",
    )
    .bind(soc)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query("insert into compteur_facture (societe_id, annee, dernier) values ($1, 2026, 53)")
        .bind(soc)
        .execute(app.pool())
        .await
        .unwrap();
    sqlx::query(
        "insert into client_facture (raison_sociale, adresse, siret, tva)
         values ('TTM ENVIRONNEMENT', '297, chemin de l''écluse' || chr(10) || '54670 Custines', '45127481500013', 'FR16451274815')",
    )
    .execute(app.pool())
    .await
    .unwrap();

    // Appel sans tonnage : créé en alerte, facture refusée.
    let r = app
        .requete("POST", "/api/facturation/ttm/appels", Some(json!({
            "numero": "07-26110119", "societe_id": soc, "date_appel": "2026-11-30", "compte": "401FRODIS",
            "lignes": [{"date_ligne": "2026-11-17", "matiere": "CARTON", "prix_tonne": 38}]
        })), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let id = r.json["id"].as_i64().unwrap();
    assert_eq!(r.json["etat"], "a_verifier");
    assert_eq!(r.json["source"], "formulaire");
    let facture = format!("/api/facturation/ttm/appels/{id}/facture");
    let r = app.requete("POST", &facture, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST, "{}", r.json);
    assert!(r.json["erreur"].as_str().unwrap().contains("tonnage"));

    // Doublon par n° d'appel.
    let r = app
        .requete(
            "POST",
            "/api/facturation/ttm/appels",
            Some(json!({"numero": "07 26110119"})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT, "{}", r.json);

    // Complété, puis facturé : brouillon de rachat, autoliquidation, échéance 45 jours fin de mois.
    let r = app
        .requete("PUT", &format!("/api/facturation/ttm/appels/{id}"), Some(json!({
            "numero": "07-26110119", "societe_id": soc, "date_appel": "2026-11-30", "compte": "401FRODIS",
            "lignes": [{"date_ligne": "2026-11-17", "matiere": "CARTON", "quantite": 3.52, "prix_tonne": 38}]
        })), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["etat"], "pret");
    assert_eq!(r.json["total_ht"].as_f64(), Some(133.76));
    let r = app.requete("POST", &facture, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let fid = r.json["facture_id"].as_i64().unwrap();
    assert_eq!(r.json["appel"]["etat"], "brouillon");
    let r = app
        .requete("GET", &format!("/api/facturation/factures/{fid}"), None, c)
        .await;
    assert_eq!(r.json["nature"], "rachat");
    assert_eq!(r.json["autoliquidation"], true);
    assert_eq!(r.json["total_ttc"].as_f64(), Some(133.76));
    // Aperçu du brouillon (sans appel joint : saisi à la main).
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/factures/{fid}/pdf"),
            None,
            c,
        )
        .await;
    assert!(r.octets.starts_with(b"%PDF-"));
    // Appel avec son PDF (cas d'un appel déposé) : l'aperçu du brouillon dessine l'appel en
    // dernière page avec `pdftoppm`, qui doit donc être dans l'image de l'application.
    {
        use sha2::{Digest, Sha256};
        let pdf_appel = r.octets.clone();
        std::fs::write(app.fichiers.0.join("appel-joint.pdf"), &pdf_appel).unwrap();
        sqlx::query(
            "update appel_ttm set pdf_chemin = 'appel-joint.pdf', pdf_sha256 = $2 where id = $1",
        )
        .bind(id)
        .bind(hex::encode(Sha256::digest(&pdf_appel)))
        .execute(app.pool())
        .await
        .unwrap();
        let r = app
            .requete(
                "GET",
                &format!("/api/facturation/factures/{fid}/pdf"),
                None,
                c,
            )
            .await;
        assert_eq!(
            r.code,
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&r.octets)
        );
        assert!(r.octets.starts_with(b"%PDF-"));
        assert!(r.octets.len() > pdf_appel.len(), "l'appel n'est pas joint");
        sqlx::query("update appel_ttm set pdf_chemin = null, pdf_sha256 = null where id = $1")
            .bind(id)
            .execute(app.pool())
            .await
            .unwrap();
    }
    // Pas de PDF d'appel pour un appel saisi.
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/ttm/appels/{id}/pdf"),
            None,
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::NOT_FOUND);

    // Déjà facturé hors GMFlow : un second appel, compté sans facture.
    let r = app
        .requete(
            "POST",
            "/api/facturation/ttm/appels",
            Some(json!({
                "numero": "07-26100050", "societe_id": soc, "date_appel": "2026-10-31",
                "lignes": [{"matiere": "CARTON", "quantite": 2, "prix_tonne": 38}]
            })),
            c,
        )
        .await;
    let autre = r.json["id"].as_i64().unwrap();
    let r = app
        .requete(
            "POST",
            &format!("/api/facturation/ttm/appels/{autre}/statut"),
            Some(json!({"statut": "deja_facture", "facture_externe": "FA2611-0048"})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["etat"], "deja_facture");
    let r = app
        .requete(
            "POST",
            &format!("/api/facturation/ttm/appels/{autre}/facture"),
            Some(json!({})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    let r = app
        .requete(
            "GET",
            "/api/facturation/ttm/appels?etat=deja_facture",
            None,
            c,
        )
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    let r = app
        .requete("GET", "/api/facturation/ttm/appels?q=FA2611-0048", None, c)
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    let r = app
        .requete("GET", "/api/facturation/ttm/solde?annee=2026", None, c)
        .await;
    let s = r.json.as_array().unwrap();
    assert_eq!(s.len(), 2, "{s:?}");
    assert_eq!(s[0]["mois"], "2026-10");
    assert_eq!(s[0]["rachat_ht"].as_f64(), Some(76.0));
    // Novembre : l'appel en brouillon n'est pas encore dans le solde, il attend son émission.
    assert_eq!(s[1]["rachat_ht"].as_f64(), Some(0.0));
    assert_eq!(s[1]["appels_a_facturer"], 1);

    // Tarifs.
    let r = app
        .requete(
            "POST",
            "/api/facturation/ttm/tarifs",
            Some(json!({"matiere": "Carton", "prix_tonne": 38})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let tid = r.json[0]["id"].as_i64().unwrap();
    let r = app
        .requete(
            "POST",
            "/api/facturation/ttm/tarifs",
            Some(json!({"matiere": "", "prix_tonne": 38})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    let r = app
        .requete(
            "DELETE",
            &format!("/api/facturation/ttm/tarifs/{tid}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 0);

    // PDF déposé : un document est créé et mis en lecture ; autre chose qu'un PDF est refusé.
    let depot = |octets: Vec<u8>| {
        Request::builder()
            .method("POST")
            .uri("/api/facturation/ttm/depot?nom=appel.pdf")
            .header("x-gmflow", "1")
            .header(header::COOKIE, cookie)
            .body(Body::from(octets))
            .unwrap()
    };
    let rep = app
        .routeur
        .clone()
        .oneshot(depot(b"pas un pdf".to_vec()))
        .await
        .unwrap();
    assert_eq!(rep.status(), StatusCode::BAD_REQUEST);
    let rep = app
        .routeur
        .clone()
        .oneshot(depot(b"%PDF-1.4\n%%EOF\n".to_vec()))
        .await
        .unwrap();
    assert_eq!(rep.status(), StatusCode::OK);
    let corps: Value = serde_json::from_slice(
        &axum::body::to_bytes(rep.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(corps["deja"], false);
    let r = app
        .requete("GET", "/api/facturation/ttm/depots", None, c)
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    assert_eq!(r.json[0]["etat"], "a_lire");

    // Facturation séparée par société : dépôts et factures de la société choisie seulement.
    let autre = app.societe("SAS NANCY DIFFUSION").await;
    let depots = |s: i64| format!("/api/facturation/ttm/depots?societe_id={s}");
    // Pas encore lu : sa société n'est pas connue, il reste visible partout.
    let r = app.requete("GET", &depots(autre), None, c).await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    sqlx::query("update appel_ttm set document_id = $2 where id = $1")
        .bind(id)
        .bind(corps["document_id"].as_i64().unwrap())
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &depots(autre), None, c).await;
    assert_eq!(r.json.as_array().unwrap().len(), 0, "{}", r.json);
    let r = app.requete("GET", &depots(soc), None, c).await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/factures?societe_id={autre}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 0, "{}", r.json);
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/factures?societe_id={soc}"),
            None,
            c,
        )
        .await;
    assert!(!r.json.as_array().unwrap().is_empty());
    app.fermer().await;
}
