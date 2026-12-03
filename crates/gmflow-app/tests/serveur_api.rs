mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::json;

const MDP: &str = "un mot de passe solide";

#[tokio::test]
async fn adresse_et_jeton_du_serveur_api() {
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;

    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert!(r.json["serveur"].is_null());
    // Essai sans adresse : refusé.
    let r = app
        .requete("POST", "/api/admin/serveur-api/test", None, Some(&c))
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);

    let r = app
        .requete(
            "PUT",
            "/api/admin/serveur-api",
            Some(json!({ "adresse": "api.exemple.fr", "jeton": "abc" })),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);

    let r = app
        .requete(
            "PUT",
            "/api/admin/serveur-api",
            Some(
                json!({ "adresse": " https://api.exemple.fr/v1 ", "jeton": "secret-du-test-WXYZ" }),
            ),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{:?}", r.json);
    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert_eq!(r.json["serveur"]["adresse"], "https://api.exemple.fr/v1");
    assert_eq!(r.json["serveur"]["fin"], "WXYZ");
    assert_eq!(r.json["jeton_enregistre"], true);
    assert!(!r.json.to_string().contains("secret-du-test"));

    // Adresse changée sans jeton : le jeton reste.
    app.requete(
        "PUT",
        "/api/admin/serveur-api",
        Some(json!({ "adresse": "https://api2.exemple.fr" })),
        Some(&c),
    )
    .await;
    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert_eq!(r.json["serveur"]["adresse"], "https://api2.exemple.fr");
    assert_eq!(r.json["jeton_enregistre"], true);
    assert_eq!(r.json["serveur"]["fin"], "WXYZ");

    let r = app
        .requete("POST", "/api/admin/serveur-api/test", None, Some(&c))
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED);

    // Jeton vide : supprimé.
    app.requete(
        "PUT",
        "/api/admin/serveur-api",
        Some(json!({ "adresse": "https://api2.exemple.fr", "jeton": "" })),
        Some(&c),
    )
    .await;
    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert_eq!(r.json["jeton_enregistre"], false);
    assert!(r.json["serveur"]["fin"].is_null());

    let r = app
        .requete("DELETE", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT);
    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c))
        .await;
    assert!(r.json["serveur"].is_null());

    // Un responsable n'y a pas accès.
    let sa = app.societe("A").await;
    app.utilisateur("resp", MDP, "responsable", Some(sa)).await;
    let c2 = app.connecter("resp", MDP).await;
    let r = app
        .requete("GET", "/api/admin/serveur-api", None, Some(&c2))
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

/// Un code BO Phénix identifie un fournisseur : l'associer à une fiche lui donne le nom du
/// magasin ; l'associer à une seconde fiche fusionne les deux.
#[tokio::test]
async fn code_du_magasin_associe_puis_fusion() {
    use gmflow_core::serveur_api::{FournisseurMagasin, enregistrer};
    let app = Appli::new().await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let pool = app.pool();
    let magasin = |code: &str, nom: &str| FournisseurMagasin {
        code: code.into(),
        nom: Some(nom.into()),
        adresse: None,
        telephone: None,
        email: None,
        nb_articles: None,
        nb_actifs: None,
    };
    enregistrer(
        pool,
        &[
            magasin("J009", "JJA"),
            magasin("J012", "JJA - NOEL/PLEIN AIR"),
        ],
    )
    .await
    .unwrap();
    let fiche = |nom: &'static str| async move {
        sqlx::query_scalar::<_, i64>(
            "insert into fournisseur (nom, nom_normalise, statut) values ($1, lower($1), 'valide') returning id",
        )
        .bind(nom)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let a = fiche("J.J.A. SA").await;
    let b = fiche("Jja Noël").await;
    let lire = |id: i64| async move {
        sqlx::query_as::<_, (String, Option<String>, Vec<String>, Option<i64>)>(
            "select nom, code_gestion, noms_documents, fusionne_dans from fournisseur where id = $1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    };

    // Code libre : associé, la fiche prend le nom du magasin, l'ancien est gardé.
    let r = app
        .requete(
            "POST",
            &format!("/api/admin/fournisseurs/{a}/code-magasin"),
            Some(json!({ "code": "J009" })),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(
        r.json,
        json!({ "id": a, "fusionnee": false, "documents": 0 })
    );
    assert_eq!(
        lire(a).await,
        (
            "JJA".into(),
            Some("J009".into()),
            vec!["J.J.A. SA".to_string()],
            None
        )
    );

    // Même code sur une autre fiche : c'est le même fournisseur, b est fusionnée dans a.
    let r = app
        .requete(
            "POST",
            &format!("/api/admin/fournisseurs/{b}/code-magasin"),
            Some(json!({ "code": "j009" })),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["id"], a);
    assert_eq!(r.json["fusionnee"], true);
    assert_eq!(lire(b).await.3, Some(a));
    let (nom, code, noms, _) = lire(a).await;
    assert_eq!((nom.as_str(), code.as_deref()), ("JJA", Some("J009")));
    assert!(noms.contains(&"Jja Noël".to_string()), "{noms:?}");

    // Le magasin renomme le fournisseur : la fiche suit à la copie suivante.
    enregistrer(
        pool,
        &[
            magasin("J009", "JJA SA"),
            magasin("J012", "JJA - NOEL/PLEIN AIR"),
        ],
    )
    .await
    .unwrap();
    let (nom, _, noms, _) = lire(a).await;
    assert_eq!(nom, "JJA SA");
    assert!(noms.contains(&"JJA".to_string()), "{noms:?}");

    // Modifier le nom d'une fiche qui a un code : le nom du magasin reste.
    let r = app
        .requete(
            "PATCH",
            &format!("/api/admin/fournisseurs/{a}"),
            Some(json!({ "nom": "Autre nom" })),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["nom"], "JJA SA");
    app.fermer().await;
}
