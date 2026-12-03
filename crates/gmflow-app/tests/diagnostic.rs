//! API de diagnostic en lecture seule : clé créée par un administrateur, refus sans clé
//! valable, aucune écriture possible, IBAN masqués, fichier d'origine rendu tel quel.

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::json;

const MDP: &str = "un mot de passe solide";
const IBAN: &str = "FR14 2004 1010 0505 0001 3M02 606";

struct Monde {
    app: Appli,
    admin: String,
    facture: i64,
    fournisseur: i64,
    pdf: Vec<u8>,
}

async fn monde() -> Monde {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let fournisseur: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion, domaines)
         values ('Revimport', 'revimport', 'valide', 'R0041', '{revimport.test}') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp", MDP, "responsable", Some(sa)).await;
    let pdf = gmflow_core::fixtures::pdf_texte(&["FACTURE FA 12 REVIMPORT", "Total TTC 24,96"]);
    let eml = gmflow_core::fixtures::eml(
        "diag-1@test",
        "Facture FA 12",
        &[("fa12.pdf", "application/pdf", &pdf)],
        false,
    );
    let mail = app.mail_vu(&eml, &[ba]).await;
    let piece = app.piece_de(mail).await;
    let facture: i64 = sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_id, numero, lignes_lues, lu_le, montant_ht, montant_ttc, iban, texte,
             resultat, corrections)
         select id, mail_id, sha256, 'lu', 'pdf_texte', 'facture', $2, $3, 'FA 12', true, now(),
                20.8, 24.96, $4, 'Facture FA 12 payable sur ' || $4,
                jsonb_build_object('iban', $4, 'numero', 'FA 12'),
                '{\"numero\": {\"avant\": \"FA 1Z\", \"apres\": \"FA 12\"}}'::jsonb
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(sa)
    .bind(fournisseur)
    .bind(IBAN)
    .fetch_one(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, gencod, corrigee_le)
         values ($1, 0, 'AB123', 'SEAU', 4, 5.2, '3532156987418', now())",
    )
    .bind(facture)
    .execute(app.pool())
    .await
    .unwrap();
    let admin = app.connecter("admin", MDP).await;
    Monde {
        app,
        admin,
        facture,
        fournisseur,
        pdf,
    }
}

async fn creer_cle(m: &Monde) -> String {
    let r = m
        .app
        .requete("POST", "/api/admin/diagnostic/cles", None, Some(&m.admin))
        .await;
    assert_eq!(r.code, StatusCode::CREATED, "{:?}", r.json);
    r.json["cle"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn sans_cle_valable_rien_ne_s_ouvre() {
    let m = monde().await;
    let app = &m.app;
    let chemins = [
        "/api/diagnostic/resume".to_string(),
        "/api/diagnostic/pieces".to_string(),
        format!("/api/diagnostic/pieces/{}", m.facture),
        format!("/api/diagnostic/pieces/{}/fichier", m.facture),
        format!("/api/diagnostic/pieces/{}/export", m.facture),
        "/api/diagnostic/fournisseurs".to_string(),
        format!("/api/diagnostic/fournisseurs/{}", m.fournisseur),
    ];
    // Pas de clé, clé inventée, et même une session d'administrateur : 401.
    for c in &chemins {
        let r = app.requete("GET", c, None, None).await;
        assert_eq!(r.code, StatusCode::UNAUTHORIZED, "{c}");
        let r = app.requete_cle("GET", c, "gmd_0000").await;
        assert_eq!(r.code, StatusCode::UNAUTHORIZED, "{c}");
        let r = app.requete("GET", c, None, Some(&m.admin)).await;
        assert_eq!(r.code, StatusCode::UNAUTHORIZED, "{c}");
    }
    // Seul un administrateur crée ou voit les clés.
    let resp = app.connecter("resp", MDP).await;
    for (methode, c) in [
        ("GET", "/api/admin/diagnostic"),
        ("POST", "/api/admin/diagnostic/cles"),
    ] {
        let r = app.requete(methode, c, None, Some(&resp)).await;
        assert_eq!(r.code, StatusCode::FORBIDDEN, "{c}");
    }
    let cle = creer_cle(&m).await;
    assert!(cle.starts_with("gmd_") && cle.len() == 68, "{cle}");
    // La clé n'est gardée que sous forme d'empreinte.
    assert_eq!(
        app.compter(&format!(
            "select count(*) from cle_diagnostic where encode(empreinte, 'hex') like '%{}%' or fin = '{}'",
            &cle[4..20],
            &cle[cle.len() - 4..]
        ))
        .await,
        1
    );
    for c in &chemins {
        let r = app.requete_cle("GET", c, &cle).await;
        assert_eq!(r.code, StatusCode::OK, "{c} : {:?}", r.json);
    }
    // Chaque appel est noté, et visible de l'administrateur.
    assert_eq!(
        app.compter("select count(*) from diagnostic_appel").await,
        chemins.len() as i64
    );
    let r = app
        .requete("GET", "/api/admin/diagnostic", None, Some(&m.admin))
        .await;
    assert_eq!(r.json["cles"][0]["appels"], chemins.len());
    assert_eq!(r.json["cles"][0]["valable"], true);
    assert_eq!(r.json["appels"].as_array().unwrap().len(), chemins.len());
    assert!(r.json["cles"][0].get("empreinte").is_none());
    // Aucune écriture par la clé : ni sur l'API de diagnostic, ni sur le reste de l'application.
    for (methode, c) in [
        ("POST", "/api/diagnostic/pieces".to_string()),
        ("DELETE", format!("/api/diagnostic/pieces/{}", m.facture)),
        (
            "PUT",
            format!("/api/diagnostic/fournisseurs/{}", m.fournisseur),
        ),
        ("POST", format!("/api/documents/{}/valider", m.facture)),
        ("GET", format!("/api/documents/{}", m.facture)),
        ("GET", "/api/admin/diagnostic".to_string()),
    ] {
        let r = app.requete_cle(methode, &c, &cle).await;
        assert!(
            matches!(
                r.code,
                StatusCode::UNAUTHORIZED | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_FOUND
            ),
            "{methode} {c} : {}",
            r.code
        );
    }
    assert_eq!(
        app.compter("select count(*) from document where verifie_le is not null")
            .await,
        0
    );
    // Clé expirée, puis révoquée : 401.
    sqlx::query("update cle_diagnostic set expire_le = now() - interval '1 minute'")
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete_cle("GET", &chemins[0], &cle).await;
    assert_eq!(r.code, StatusCode::UNAUTHORIZED);
    let cle2 = creer_cle(&m).await;
    assert_eq!(
        app.requete_cle("GET", &chemins[0], &cle2).await.code,
        StatusCode::OK
    );
    let id = app.compter("select max(id) from cle_diagnostic").await;
    let r = app
        .requete(
            "DELETE",
            &format!("/api/admin/diagnostic/cles/{id}"),
            None,
            Some(&m.admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert_eq!(r.json["cles"][0]["valable"], false);
    assert_eq!(
        app.requete_cle("GET", &chemins[0], &cle2).await.code,
        StatusCode::UNAUTHORIZED
    );
    // La clé d'un administrateur désactivé ne vaut plus rien.
    let cle3 = creer_cle(&m).await;
    sqlx::query("update utilisateur set actif = false where identifiant = 'admin'")
        .execute(app.pool())
        .await
        .unwrap();
    assert_eq!(
        app.requete_cle("GET", &chemins[0], &cle3).await.code,
        StatusCode::UNAUTHORIZED
    );
    m.app.fermer().await;
}

#[tokio::test]
async fn piece_complete_sans_iban_et_fichier_d_origine() {
    let m = monde().await;
    let app = &m.app;
    let cle = creer_cle(&m).await;
    // Signalement : une note marquée, posée par un utilisateur.
    let r = app
        .requete(
            "POST",
            &format!("/api/documents/{}/notes", m.facture),
            Some(json!({ "texte": "La quantité du seau est fausse", "signalement": true })),
            Some(&m.admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::CREATED, "{:?}", r.json);
    assert_eq!(r.json["signalement"], true);

    let r = app
        .requete_cle(
            "GET",
            &format!("/api/diagnostic/pieces/{}", m.facture),
            &cle,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    let d = &r.json["document"];
    assert_eq!(d["numero"], "FA 12");
    assert_eq!(d["corrections"]["numero"]["avant"], "FA 1Z");
    assert_eq!(r.json["lignes"][0]["reference"], "AB123");
    assert!(r.json["lignes"][0]["corrigee_le"].is_string());
    assert_eq!(r.json["fournisseur"]["code_gestion"], "R0041");
    assert_eq!(r.json["mail"]["objet"], "Facture FA 12");
    assert_eq!(r.json["notes"][0]["signalement"], true);
    assert_eq!(r.json["fichier"]["nom"], "fa12.pdf");
    // L'IBAN est masqué partout : colonne, texte extrait, réponse de Claude.
    let brut = String::from_utf8(r.octets.clone()).unwrap();
    assert!(!brut.contains("2004 1010"), "{brut}");
    assert!(!brut.contains("20041010"), "{brut}");
    assert_eq!(d["iban"], "FR14…2606");
    assert_eq!(d["resultat"]["iban"], "FR14…2606");
    assert_eq!(d["texte"], "Facture FA 12 payable sur FR14…2606");

    // Listes : filtres « corrigée » et « signalée ».
    for filtre in [
        "corrigee=true",
        "signalee=true",
        "type=facture",
        "numero=FA",
    ] {
        let r = app
            .requete_cle("GET", &format!("/api/diagnostic/pieces?{filtre}"), &cle)
            .await;
        assert_eq!(
            r.json["pieces"][0]["id"], m.facture,
            "{filtre} : {:?}",
            r.json
        );
        assert_eq!(r.json["pieces"][0]["lignes_corrigees"], 1);
        assert_eq!(r.json["pieces"][0]["champs_corriges"], json!(["numero"]));
    }
    for filtre in [
        "corrigee=false",
        "signalee=false",
        "type=bl",
        "validee=true",
    ] {
        let r = app
            .requete_cle("GET", &format!("/api/diagnostic/pieces?{filtre}"), &cle)
            .await;
        assert_eq!(r.json["pieces"], json!([]), "{filtre}");
    }
    let r = app.requete_cle("GET", "/api/diagnostic/resume", &cle).await;
    assert_eq!(r.json["resume"]["pieces_signalees"], 1);
    assert_eq!(r.json["resume"]["fournisseurs"][0]["lignes_corrigees"], 1);
    assert_eq!(r.json["resume"]["fournisseurs"][0]["entete_corrige"], 1);

    // Le fichier d'origine, octet pour octet.
    let r = app
        .requete_cle(
            "GET",
            &format!("/api/diagnostic/pieces/{}/fichier", m.facture),
            &cle,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert_eq!(r.octets, m.pdf);
    // Pièce ou fiche inconnue : 404.
    for c in [
        "/api/diagnostic/pieces/999999",
        "/api/diagnostic/fournisseurs/999999",
    ] {
        assert_eq!(
            app.requete_cle("GET", c, &cle).await.code,
            StatusCode::NOT_FOUND
        );
    }
    let r = app
        .requete_cle(
            "GET",
            &format!("/api/diagnostic/fournisseurs/{}", m.fournisseur),
            &cle,
        )
        .await;
    assert_eq!(r.json["fiche"]["nom"], "Revimport");
    assert_eq!(r.json["pieces"][0]["n"], 1);
    m.app.fermer().await;
}
