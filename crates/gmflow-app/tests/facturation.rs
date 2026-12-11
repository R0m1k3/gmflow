//! API Facturation : réservée aux administrateurs (toutes les routes), puis un parcours complet.

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::{Value, json};

const MDP: &str = "un mot de passe solide";

/// Chaque route du module, avec ses méthodes. Le test `toutes_les_routes_sont_listees` relit
/// `routes/facturation.rs` : une route ajoutée sans être ici fait échouer le test.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/societes"),
    ("PUT", "/api/facturation/societes/1"),
    ("PUT", "/api/facturation/societes/1/compteur"),
    ("GET", "/api/facturation/clients"),
    ("POST", "/api/facturation/clients"),
    ("PUT", "/api/facturation/clients/1"),
    ("GET", "/api/facturation/factures"),
    ("POST", "/api/facturation/factures"),
    ("GET", "/api/facturation/factures/1"),
    ("PUT", "/api/facturation/factures/1"),
    ("DELETE", "/api/facturation/factures/1"),
    ("POST", "/api/facturation/factures/1/emettre"),
    ("POST", "/api/facturation/factures/1/avoir"),
    ("GET", "/api/facturation/factures/1/pdf"),
];

#[test]
fn toutes_les_routes_sont_listees() {
    let source = include_str!("../src/routes/facturation.rs");
    let mut chemins = Vec::new();
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau.trim_start().trim_start_matches('"');
        let fin = debut.find('"').unwrap();
        chemins.push(debut[..fin].to_string());
    }
    assert!(chemins.len() >= 10, "{chemins:?}");
    for c in chemins {
        let motif = format!("/api/facturation{}", c.replace("{id}", "1"));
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
        // Sans session : non connecté.
        let r = app.requete(methode, chemin, corps.clone(), None).await;
        assert_eq!(r.code, StatusCode::UNAUTHORIZED, "{methode} {chemin}");
        // Responsable : refusé, lecture comprise.
        let r = app
            .requete(methode, chemin, corps.clone(), Some(&c_resp))
            .await;
        assert_eq!(r.code, StatusCode::FORBIDDEN, "{methode} {chemin}");
        assert_eq!(r.json["code"], "interdit");
        // L'administrateur passe la garde (la réponse peut être une erreur de données, jamais 401/403).
        let r = app.requete(methode, chemin, corps, Some(&c_admin)).await;
        assert!(
            r.code != StatusCode::UNAUTHORIZED && r.code != StatusCode::FORBIDDEN,
            "{methode} {chemin} -> {}",
            r.code
        );
    }
    // Une mutation sans l'en-tête X-GMFlow est refusée même pour l'administrateur.
    let r = app
        .requete_brute(
            "POST",
            "/api/facturation/clients",
            Some(json!({})),
            Some(&c_admin),
            false,
        )
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

#[tokio::test]
async fn parcours_complet_facture_libre() {
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let soc = app.societe("MS CONSULTANTS").await;
    let c = app.connecter("admin", MDP).await;
    let c = Some(c.as_str());

    // Société émettrice : IBAN invalide refusé, puis réglée.
    let corps = json!({
        "forme_juridique": "Société par actions simplifiée (SAS)", "capital": 4000,
        "rcs": "Nancy 429 844 004", "adresse_emission": "23, rue de Vigneul\n54460 Liverdun",
        "telephone": "06 74 09 47 86", "iban": "FR00 1234", "emettrice": true, "holding": true
    });
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/societes/{soc}"),
            Some(corps.clone()),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["champ"], "iban");
    let mut ok = corps.clone();
    ok["iban"] = json!("FR7630004000031234567890143");
    ok["bic"] = json!("BNPAFRPP");
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/societes/{soc}"),
            Some(ok),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    sqlx::query("update societe set siret = '42984400400037', tva = null where id = $1")
        .bind(soc)
        .execute(app.pool())
        .await
        .unwrap();

    // Sans compteur réglé : émission refusée avec un code propre.
    let r = app
        .requete("POST", "/api/facturation/clients", Some(json!({
            "raison_sociale": "NANCY DIFFUSION", "adresse": "23, rue de Vigneul\n54460 Liverdun",
            "siret": "98451800100024", "tva": "FR45984518001", "code_client": "CU2412-00001",
            "courriels": ["compta@example.test"]
        })), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let client = r.json["id"].as_i64().unwrap();

    let facture = json!({
        "societe_id": soc, "client_id": client, "date_facture": "2026-12-01", "date_echeance": "2026-12-01",
        "lignes": [{
            "designation": "RTMP - Rémunération au titre du mandat de présidence",
            "detail": "Période du 1er au 30 Novembre 2026", "quantite": 1, "prix_unitaire_ht": 4785.37, "taux_tva": 20
        }]
    });
    let r = app
        .requete("POST", "/api/facturation/factures", Some(facture), c)
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let id = r.json["id"].as_i64().unwrap();
    assert_eq!(r.json["statut"], "brouillon");
    assert_eq!(r.json["total_ttc"].as_f64(), Some(5742.44));
    assert!(r.json["numero"].is_null());

    // Aperçu du brouillon.
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/factures/{id}/pdf"),
            None,
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert!(r.octets.starts_with(b"%PDF-"));
    assert_eq!(r.entetes["content-type"], "application/pdf");

    // MS CONSULTANTS n'a pas de n° de TVA : la TVA à 20 % ne peut pas être facturée.
    let emettre = format!("/api/facturation/factures/{id}/emettre");
    let r = app.requete("POST", &emettre, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    assert!(r.json["erreur"].as_str().unwrap().contains("TVA"));
    sqlx::query("update societe set tva = 'FR00429844004' where id = $1")
        .bind(soc)
        .execute(app.pool())
        .await
        .unwrap();
    // Sans dernier numéro réglé (suite de Dolibarr) : refus avec un code propre.
    let r = app.requete("POST", &emettre, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    assert_eq!(r.json["code"], "compteur_absent");
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/societes/{soc}/compteur"),
            Some(json!({"annee": 2026, "dernier": 2})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let r = app.requete("POST", &emettre, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["numero"], "FA2612-0003");
    assert_eq!(r.json["statut"], "emise");

    // Figée : modification et suppression refusées (409 « état »), PDF servi depuis le fichier.
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/factures/{id}"),
            Some(json!({
                "societe_id": soc, "client_id": client, "date_facture": "2026-12-01", "lignes": []
            })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT, "{}", r.json);
    assert_eq!(r.json["code"], "etat");
    let r = app
        .requete(
            "DELETE",
            &format!("/api/facturation/factures/{id}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/factures/{id}/pdf"),
            None,
            c,
        )
        .await;
    assert!(r.octets.starts_with(b"%PDF-"));

    // Avoir, puis liste filtrée.
    let r = app
        .requete(
            "POST",
            &format!("/api/facturation/factures/{id}/avoir"),
            Some(json!({})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["type"], "avoir");
    let r = app
        .requete(
            "GET",
            "/api/facturation/factures?statut=emise&mois=2026-12",
            None,
            c,
        )
        .await;
    let liste: &Vec<Value> = r.json.as_array().unwrap();
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0]["numero"], "FA2612-0003");
    let r = app
        .requete("GET", "/api/facturation/societes", None, c)
        .await;
    let compteurs = &r
        .json
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == soc)
        .unwrap()["compteurs"];
    assert_eq!(compteurs[0]["dernier"], 3);
    app.fermer().await;
}
