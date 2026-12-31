//! Export d'un BL ou d'une facture vers BO Phénix : état, attente de la recherche au magasin, fichiers, droits.

mod commun;

use std::io::Cursor;

use axum::http::StatusCode;
use calamine::{Data, Reader, Xlsx};
use commun::Appli;
use serde_json::json;

const MDP: &str = "un mot de passe solide";

fn lire(octets: &[u8]) -> Vec<Vec<Data>> {
    let mut x: Xlsx<_> = Xlsx::new(Cursor::new(octets.to_vec())).unwrap();
    let nom = x.sheet_names()[0].clone();
    x.worksheet_range(&nom)
        .unwrap()
        .rows()
        .map(|l| l.to_vec())
        .collect()
}

#[tokio::test]
async fn export_du_bl_apres_la_recherche_au_magasin() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let sb = app.societe("Houdemont").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion)
         values ('Revimport', 'revimport', 'valide', 'R0041') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp-b", MDP, "responsable", Some(sb))
        .await;
    let eml = gmflow_core::fixtures::eml(
        "bl-7@test",
        "BL 7",
        &[("bl.pdf", "application/pdf", b"%PDF-1.4 x")],
        false,
    );
    let mail = app.mail_vu(&eml, &[ba]).await;
    let piece = app.piece_de(mail).await;
    let bl: i64 = sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_id, numero, lignes_lues, lu_le)
         select id, mail_id, sha256, 'lu', 'pdf_texte', 'bl', $2, $3, 'BL/7', true, now()
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(sa)
    .bind(f)
    .fetch_one(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, gencod, colis, pcb, ecomob_ht)
         values ($1, 0, '03/3484', 'BOITE LOT DE 3', 2, 18, null, 2, 1, 0.19),
                ($1, 1, 'AB123', 'SEAU', 4, 5.2, '3532156987418', null, null, null)",
    )
    .bind(bl)
    .execute(app.pool())
    .await
    .unwrap();
    let admin = app.connecter("admin", MDP).await;
    let resp_b = app.connecter("resp-b", MDP).await;
    let chemin = format!("/api/documents/{bl}/export-phenix");

    // Sans serveur du magasin : prêt, avec l'alerte.
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert_eq!(r.json["pret"], true);
    assert_eq!(r.json["code_fournisseur"], "R0041");
    assert!(
        r.json["matrice"]["alertes"][0]["message"]
            .as_str()
            .unwrap()
            .contains("non configuré")
    );

    // Serveur configuré : rien tant que la recherche n'est pas faite.
    gmflow_core::parametre::ecrire(
        app.pool(),
        gmflow_core::serveur_api::CLE,
        &json!({ "adresse": "https://api.example.test" }),
    )
    .await
    .unwrap();
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.json["pret"], false);
    let r = app
        .requete("GET", &format!("{chemin}/matrice"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    let r = app
        .requete("POST", &format!("{chemin}/verifier"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED);
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.json["en_cours"], true);

    // Le worker a trouvé le lot.
    sqlx::query(
        "update ligne_document set magasin = $2 where document_id = $1 and rang = 0;
         ",
    )
    .bind(bl)
    .bind(json!({
        "par": "reference", "no_id": "132319", "codein": "440088", "libelle": "LOT", "gencod": null,
        "composants": [
            { "no_id": "1", "codein": "440110", "libelle": "S", "lib_ticket": null, "gencod": "3262313080538",
              "reference": "03/3484-S", "quantite": 1.0, "pa": 2.0, "pv": 4.99, "pv_conseille": null,
              "eco_ht": 0.04, "famille": "310902", "pourc_marge": null },
            { "no_id": "2", "codein": "440112", "libelle": "L", "lib_ticket": null, "gencod": "3262313080552",
              "reference": "03/3484-L", "quantite": 2.0, "pa": 3.5, "pv": 7.99, "pv_conseille": null,
              "eco_ht": 0.07, "famille": "310902", "pourc_marge": null }
        ]
    }))
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query("update document set magasin_verifie_le = now() where id = $1")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.json["pret"], true, "{:?}", r.json);
    // Le lot existe au magasin avec ses composants ; le seau est inconnu : les deux dans la trame.
    assert_eq!(r.json["lots"], 1);
    assert_eq!(r.json["lots_a_decider"], 0);
    assert_eq!(r.json["trouves"], 1);
    assert_eq!(r.json["matrice"]["rangees"], 2);
    assert_eq!(r.json["trame"]["rangees"], 2);
    assert_eq!(r.json["trame_prete"], true);

    let r = app
        .requete("GET", &format!("{chemin}/matrice"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let dispo = r.entetes["content-disposition"].to_str().unwrap();
    assert!(
        dispo.contains("MATRICE INTEGRATION BACKOFFICE - Revimport - BL-7.xlsx"),
        "{dispo}"
    );
    let l = lire(&r.octets);
    assert_eq!(l[0][5], Data::String("REMISE ".into()));
    // Le lot reste sa ligne du BL : 2 colis × 1, 18 €.
    assert_eq!(l[1][0], Data::Empty);
    assert_eq!(l[1][2], Data::String("03/3484".into()));
    assert_eq!(l[1][3], Data::Float(2.0));
    assert_eq!(l[1][4], Data::Float(18.0));
    assert_eq!(l[2][1], Data::String("3532156987418".into()));

    let r = app
        .requete("GET", &format!("{chemin}/trame"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let l = lire(&r.octets);
    let col = |n: &str| {
        l[0].iter()
            .position(|c| *c == Data::String(n.into()))
            .unwrap()
    };
    // Trame complète : le lot existant (sa ligne seule, sans Codein) puis le seau.
    assert_eq!(l.len(), 3);
    assert_eq!(l[1][col("NUMERO LIGNE")], Data::Float(1.0));
    assert_eq!(l[1][col("Codein")], Data::Empty);
    assert_eq!(l[2][col("NUMERO LIGNE")], Data::Float(2.0));
    assert_eq!(l[2][col("LIBELLE")], Data::String("SEAU".into()));
    assert_eq!(l[2][col("Fournisseur")], Data::String("R0041".into()));

    // Lot inconnu du magasin : à décider, la trame attend.
    sqlx::query("update ligne_document set magasin = null where document_id = $1 and rang = 0")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.json["lots_a_decider"], 1);
    assert_eq!(r.json["trame_prete"], false);
    let r = app
        .requete("GET", &format!("{chemin}/trame"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    let r = app
        .requete("GET", &format!("{chemin}/matrice"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let lots = format!("/api/documents/{bl}/lots");
    let r = app.requete("GET", &lots, None, Some(&admin)).await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    let lot = &r.json[0];
    assert_eq!(lot["etat"], "nouveau");
    assert_eq!(lot["origine"], "propose");
    assert_eq!(lot["document_id"], bl);
    assert_eq!(lot["enfants"].as_array().unwrap().len(), 3);
    assert_eq!(lot["enfants"][0]["prix_achat_ht"], 3.0);
    let ligne = lot["ligne_id"].as_i64().unwrap();
    let decision = format!("{lots}/{ligne}");
    // Un responsable d'une autre société ne décide pas.
    let r = app
        .requete(
            "PUT",
            &decision,
            Some(json!({ "creer": true })),
            Some(&resp_b),
        )
        .await;
    assert_eq!(r.code, StatusCode::NOT_FOUND);
    let r = app
        .requete(
            "PUT",
            &decision,
            Some(json!({ "creer": true })),
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert_eq!(r.json[0]["creer"], true);
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.json["lots_a_decider"], 0);
    assert_eq!(r.json["trame"]["rangees"], 5);
    let r = app
        .requete("GET", &format!("{chemin}/trame"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let l = lire(&r.octets);
    assert_eq!(l[2][col("NUMERO DE LOT")], Data::Float(1.0));
    assert_eq!(
        l[2][col("Ref Fournisseur")],
        Data::String("03/3484/1".into())
    );
    assert_eq!(
        l[4][col("LIBELLE")],
        Data::String("BOITE LOT DE 3 T3".into())
    );
    // Un seul composant saisi : refusé.
    let r = app
        .requete(
            "PUT",
            &decision,
            Some(json!({ "creer": true, "enfants": [{ "prix_achat_ht": 18 }] })),
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    // Revenir sur la décision : de nouveau à décider.
    let r = app.requete("DELETE", &decision, None, Some(&admin)).await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert!(r.json[0]["creer"].is_null());

    // BL lu en partie seulement : alerte en tête des deux fichiers.
    sqlx::query("update document set confiance = '{\"lignes_tronquees\": true}' where id = $1")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    for f in ["matrice", "trame"] {
        assert!(
            r.json[f]["alertes"][0]["message"]
                .as_str()
                .unwrap()
                .contains("trop long pour être lu en entier"),
            "{:?}",
            r.json[f]
        );
    }

    // Un responsable d'une autre société ne voit pas ce BL.
    let r = app.requete("GET", &chemin, None, Some(&resp_b)).await;
    assert_eq!(r.code, StatusCode::NOT_FOUND);
    let r = app
        .requete("GET", &format!("{chemin}/trame"), None, Some(&resp_b))
        .await;
    assert_eq!(r.code, StatusCode::NOT_FOUND);
    app.fermer().await;
}

/// Fournisseur sans BL : les deux fichiers se font depuis la facture ; pas depuis un avoir.
#[tokio::test]
async fn export_depuis_une_facture() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let admin = app.connecter("admin", MDP).await;
    let mut ids = Vec::new();
    for (i, t) in ["facture", "avoir"].iter().enumerate() {
        let eml = gmflow_core::fixtures::eml(
            &format!("fa-{i}@test"),
            "Facture",
            &[(
                "fa.pdf",
                "application/pdf",
                format!("%PDF-1.4 {i}").as_bytes(),
            )],
            false,
        );
        let mail = app.mail_vu(&eml, &[ba]).await;
        let piece = app.piece_de(mail).await;
        let id: i64 = sqlx::query_scalar(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
                 fournisseur_nom, numero, lignes_lues, lu_le)
             select id, mail_id, sha256, 'lu', 'pdf_texte', $2, $3, 'Sans BL', 'FA 12', true, now()
             from piece_jointe where id = $1 returning id",
        )
        .bind(piece)
        .bind(*t)
        .bind(sa)
        .fetch_one(app.pool())
        .await
        .unwrap();
        sqlx::query(
            "insert into ligne_document (document_id, rang, reference, designation, quantite,
                 prix_unitaire_ht, gencod)
             values ($1, 0, 'AB123', 'SEAU', 4, 5.2, '3532156987418')",
        )
        .bind(id)
        .execute(app.pool())
        .await
        .unwrap();
        ids.push(id);
    }
    let chemin = format!("/api/documents/{}/export-phenix", ids[0]);
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert_eq!(r.json["pret"], true);
    assert_eq!(r.json["matrice"]["rangees"], 1);
    let r = app
        .requete("GET", &format!("{chemin}/matrice"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let dispo = r.entetes["content-disposition"].to_str().unwrap();
    assert!(dispo.contains("Sans BL - FA 12.xlsx"), "{dispo}");
    let l = lire(&r.octets);
    assert_eq!(l[1][1], Data::String("3532156987418".into()));
    // Trame sans BL reçu : n° de la facture, ou n° des BL qu'elle cite.
    for (cites, attendu) in [
        (vec![], "\"Sans BL - FA 12.xlsx\""),
        (vec!["BL 55".to_string()], "\"Sans BL - BL 55.xlsx\""),
    ] {
        sqlx::query("update document set numeros_bl = $2 where id = $1")
            .bind(ids[0])
            .bind(cites)
            .execute(app.pool())
            .await
            .unwrap();
        let r = app
            .requete("GET", &format!("{chemin}/trame"), None, Some(&admin))
            .await;
        assert_eq!(r.code, StatusCode::OK);
        let dispo = r.entetes["content-disposition"].to_str().unwrap();
        assert!(dispo.contains(attendu), "{dispo}");
    }

    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/export-phenix", ids[1]),
            None,
            Some(&admin),
        )
        .await;
    assert_ne!(r.code, StatusCode::OK);
    app.fermer().await;
}

/// Facture à deux BL : la trame est un seul fichier avec les lignes des deux BL, depuis l'un ou
/// l'autre BL comme depuis la facture ; la matrice reste celle de la pièce.
#[tokio::test]
async fn trame_commune_des_bl_d_une_facture() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion)
         values ('Revimport', 'revimport', 'valide', 'R0041') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    let admin = app.connecter("admin", MDP).await;
    let mut ids = Vec::new();
    for (i, (t, n, article)) in [
        ("facture", "FA 9", "FACTURE"),
        ("bl", "BL/1", "SEAU"),
        ("bl", "BL/2", "PELLE"),
    ]
    .iter()
    .enumerate()
    {
        let eml = gmflow_core::fixtures::eml(
            &format!("p-{i}@test"),
            "Pièce",
            &[(
                "p.pdf",
                "application/pdf",
                format!("%PDF-1.4 {i}").as_bytes(),
            )],
            false,
        );
        let mail = app.mail_vu(&eml, &[ba]).await;
        let piece = app.piece_de(mail).await;
        let id: i64 = sqlx::query_scalar(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
                 fournisseur_id, numero, lignes_lues, lu_le, date_document)
             select id, mail_id, sha256, 'lu', 'pdf_texte', $2, $3, $4, $5, true, now(),
                    date '2026-12-01' + $6::int
             from piece_jointe where id = $1 returning id",
        )
        .bind(piece)
        .bind(*t)
        .bind(sa)
        .bind(f)
        .bind(*n)
        .bind(i as i32)
        .fetch_one(app.pool())
        .await
        .unwrap();
        sqlx::query(
            "insert into ligne_document (document_id, rang, reference, designation, quantite,
                 prix_unitaire_ht)
             values ($1, 0, $3, $2, 4, 5.2)",
        )
        .bind(id)
        .bind(*article)
        .bind(format!("AB12{i}"))
        .execute(app.pool())
        .await
        .unwrap();
        ids.push(id);
    }
    let (fa, bl1, bl2) = (ids[0], ids[1], ids[2]);
    // La facture reprend les deux articles des BL (mêmes références, mêmes prix).
    sqlx::query("update ligne_document set reference = 'AB121', designation = 'SEAU' where document_id = $1")
        .bind(fa)
        .execute(app.pool())
        .await
        .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht)
         values ($1, 1, 'AB122', 'PELLE', 4, 5.2)",
    )
    .bind(fa)
    .execute(app.pool())
    .await
    .unwrap();
    let chemin = |id: i64| format!("/api/documents/{id}/export-phenix");
    let lier = |bl: i64| {
        sqlx::query(
            "insert into rapprochement (facture_id, bl_id, methode) values ($1, $2, 'manuel')",
        )
        .bind(fa)
        .bind(bl)
        .execute(app.pool())
    };

    // Un seul BL lié, facture lue : la trame réunit le BL et la facture (le PELLE de la facture
    // n'est sur aucun BL : repris, avec son alerte).
    lier(bl1).await.unwrap();
    for id in [bl1, fa] {
        let r = app.requete("GET", &chemin(id), None, Some(&admin)).await;
        assert_eq!(
            r.json["trame_commune"]["facture_reunie"], true,
            "{:?}",
            r.json
        );
        assert_eq!(r.json["trame"]["rangees"], 2);
        assert_eq!(r.json["prix_absents"], false);
        // Le fichier porte le n° du BL, même téléchargé depuis la facture.
        let r = app
            .requete(
                "GET",
                &format!("{}/trame?confirme=true", chemin(id)),
                None,
                Some(&admin),
            )
            .await;
        assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
        let dispo = r.entetes["content-disposition"].to_str().unwrap();
        assert!(dispo.contains("\"Revimport - BL-1.xlsx\""), "{dispo}");
    }

    // Deux BL : une seule trame, BL après BL, depuis chaque BL et depuis la facture.
    lier(bl2).await.unwrap();
    for id in [bl1, bl2, fa] {
        let r = app.requete("GET", &chemin(id), None, Some(&admin)).await;
        assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
        assert_eq!(r.json["trame_prete"], true);
        assert_eq!(r.json["trame"]["rangees"], 2, "{:?}", r.json);
        // La matrice reste celle de la pièce ouverte.
        assert_eq!(r.json["matrice"]["rangees"], if id == fa { 2 } else { 1 });
        assert_eq!(r.json["trame_commune"]["facture_numero"], "FA 9");
        assert_eq!(r.json["trame_commune"]["bl"][0]["numero"], "BL/1");
        assert_eq!(r.json["trame_commune"]["bl"][1]["numero"], "BL/2");
        let r = app
            .requete("GET", &format!("{}/trame", chemin(id)), None, Some(&admin))
            .await;
        assert_eq!(r.code, StatusCode::OK);
        let dispo = r.entetes["content-disposition"].to_str().unwrap();
        assert!(
            // Fournisseur et n° de tous les BL, que l'on parte d'un BL ou de la facture.
            dispo.contains("\"Revimport - BL-1 + BL-2.xlsx\""),
            "{dispo}"
        );
        let l = lire(&r.octets);
        let col = l[0]
            .iter()
            .position(|c| *c == Data::String("LIBELLE".into()))
            .unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[1][col], Data::String("SEAU".into()));
        assert_eq!(l[2][col], Data::String("PELLE".into()));
    }
    let r = app
        .requete(
            "GET",
            &format!("{}/matrice", chemin(bl2)),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(lire(&r.octets).len(), 2);

    // Un BL pas encore cherché au magasin : la trame commune attend.
    gmflow_core::parametre::ecrire(
        app.pool(),
        gmflow_core::serveur_api::CLE,
        &json!({ "adresse": "https://api.example.test" }),
    )
    .await
    .unwrap();
    sqlx::query("update document set magasin_verifie_le = now() where id <> $1")
        .bind(bl2)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin(bl1), None, Some(&admin)).await;
    assert_eq!(r.json["pret"], true);
    assert_eq!(r.json["trame_prete"], false);
    assert_eq!(r.json["trame_commune"]["bl"][1]["pret"], false);
    let r = app
        .requete("GET", &format!("{}/trame", chemin(bl1)), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    let r = app
        .requete(
            "GET",
            &format!("{}/matrice", chemin(bl1)),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);

    // Lien défait : le BL n'a plus que sa facture.
    sqlx::query("update rapprochement set rejete = true where bl_id = $1")
        .bind(bl2)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin(bl1), None, Some(&admin)).await;
    assert_eq!(r.json["trame_commune"]["bl"].as_array().unwrap().len(), 1);
    assert_eq!(r.json["trame_prete"], true);
    // Facture sans ligne lue et un seul BL : chacun sa trame, comme avant.
    sqlx::query("delete from ligne_document where document_id = $1")
        .bind(fa)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app.requete("GET", &chemin(bl1), None, Some(&admin)).await;
    assert_eq!(r.json["trame_commune"], serde_json::Value::Null);
    assert_eq!(r.json["trame"]["rangees"], 1);
    app.fermer().await;
}

/// MyCandyShop : le BL n'imprime ni prix ni carton en unités, la facture oui. Sans facture, l'état
/// dit que les prix manquent ; avec elle, la trame des deux pièces est la même, en unités.
#[tokio::test]
async fn trame_du_bl_sans_prix_completee_par_la_facture() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion)
         values ('MyCandyShop', 'mycandyshop', 'valide', 'M001') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    let admin = app.connecter("admin", MDP).await;
    let mut ids = Vec::new();
    for (i, (t, n)) in [("bl", "LI048372"), ("facture", "G048629")]
        .iter()
        .enumerate()
    {
        let eml = gmflow_core::fixtures::eml(
            &format!("c-{i}@test"),
            "Pièce",
            &[(
                "p.pdf",
                "application/pdf",
                format!("%PDF-1.4 c{i}").as_bytes(),
            )],
            false,
        );
        let mail = app.mail_vu(&eml, &[ba]).await;
        let piece = app.piece_de(mail).await;
        let id: i64 = sqlx::query_scalar(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
                 fournisseur_id, numero, lignes_lues, lu_le, date_document)
             select id, mail_id, sha256, 'lu', 'pdf_texte', $2, $3, $4, $5, true, now(),
                    date '2026-12-14'
             from piece_jointe where id = $1 returning id",
        )
        .bind(piece)
        .bind(*t)
        .bind(sa)
        .bind(f)
        .bind(*n)
        .fetch_one(app.pool())
        .await
        .unwrap();
        ids.push(id);
    }
    let (bl, fa) = (ids[0], ids[1]);
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite, pcb, gencod)
         values ($1, 0, 'RT-BOI667', 'Monster Nitro Blue Flash 500 ml x 12', 1, 12, '5056784917015')",
    )
    .bind(bl)
    .execute(app.pool())
    .await
    .unwrap();
    let chemin = |id: i64| format!("/api/documents/{id}/export-phenix");

    // Sans facture : message clair, une seule alerte de prix.
    let r = app.requete("GET", &chemin(bl), None, Some(&admin)).await;
    assert_eq!(r.json["prix_absents"], true, "{:?}", r.json);
    assert_eq!(r.json["trame_commune"], serde_json::Value::Null);
    let alertes = r.json["trame"]["alertes"].as_array().unwrap();
    assert!(alertes.iter().any(|a| {
        a["message"]
            .as_str()
            .unwrap()
            .starts_with("Prix absents du BL")
    }));
    assert!(
        !alertes
            .iter()
            .any(|a| a["message"] == "prix d'achat absent du BL")
    );

    // Facture liée (même n° de commande), lue : 12 unités à 1,61 € avec le gencod du BL.
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite, pcb,
             prix_unitaire_ht, montant_ht, taux_tva)
         values ($1, 0, 'RT-BOI667', 'Monster Nitro Blue Flash 500 ml x 12', 1, 12, 19.32, 19.32, 5.5)",
    )
    .bind(fa)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into rapprochement (facture_id, bl_id, methode) values ($1, $2, 'commande')",
    )
    .bind(fa)
    .bind(bl)
    .execute(app.pool())
    .await
    .unwrap();
    let mut trames = Vec::new();
    for id in [bl, fa] {
        let r = app.requete("GET", &chemin(id), None, Some(&admin)).await;
        assert_eq!(r.json["prix_absents"], false);
        assert_eq!(r.json["trame_commune"]["facture_reunie"], true);
        assert_eq!(r.json["trame_prete"], true);
        let r = app
            .requete("GET", &format!("{}/trame", chemin(id)), None, Some(&admin))
            .await;
        assert_eq!(r.code, StatusCode::OK);
        let l = lire(&r.octets);
        let col = |nom: &str| {
            l[0].iter()
                .position(|c| *c == Data::String(nom.into()))
                .unwrap()
        };
        assert_eq!(l.len(), 2);
        assert_eq!(l[1][col("Qté à commander")], Data::Float(12.0));
        assert_eq!(l[1][col("PrixAchat")], Data::Float(1.61));
        assert_eq!(l[1][col("Gencod")], Data::String("5056784917015".into()));
        trames.push(l);
    }
    assert_eq!(trames[0], trames[1]);
    app.fermer().await;
}

/// Serveur du magasin qui échoue pour une référence précise et ne connaît aucun article.
struct MagasinCapricieux;

impl gmflow_core::articles_magasin::Source for MagasinCapricieux {
    async fn obtenir(
        &self,
        chemin: &str,
        params: &[(&str, &str)],
    ) -> Result<serde_json::Value, String> {
        if chemin.contains("PANNE") || params.iter().any(|(_, v)| v.contains("PANNE")) {
            return Err("le serveur a répondu HTTP 500".into());
        }
        Ok(json!({ "data": [], "total": 0 }))
    }
}

/// Une ligne en échec n'annule pas la recherche des autres : ce qui est cherché est gardé, la
/// ligne en échec garde sa valeur d'avant et l'erreur est notée sur la pièce.
#[tokio::test]
async fn recherche_au_magasin_garde_les_lignes_trouvees() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let eml = gmflow_core::fixtures::eml(
        "bl-panne@test",
        "BL 8",
        &[("bl.pdf", "application/pdf", b"%PDF-1.4 y")],
        false,
    );
    let mail = app.mail_vu(&eml, &[ba]).await;
    let piece = app.piece_de(mail).await;
    let bl: i64 = sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             numero, lignes_lues, lu_le)
         select id, mail_id, sha256, 'lu', 'pdf_texte', 'bl', $2, 'BL/8', true, now()
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(sa)
    .fetch_one(app.pool())
    .await
    .unwrap();
    sqlx::query(
        r#"insert into ligne_document (document_id, rang, reference, designation, quantite, magasin)
           values ($1, 0, 'REF-A', 'BOITES LOT DE 3', 2, '{"ancien": true}'),
                  ($1, 1, 'PANNE', 'VERRES LOT DE 6', 1, '{"ancien": true}'),
                  ($1, 2, 'REF-C', 'BOLS LOT DE 4', 5, '{"ancien": true}')"#,
    )
    .bind(bl)
    .execute(app.pool())
    .await
    .unwrap();
    gmflow_core::articles_magasin::verifier_document(app.pool(), &MagasinCapricieux, bl)
        .await
        .unwrap();
    let gardees: Vec<(i32, bool)> = sqlx::query_as(
        "select rang, magasin is not null from ligne_document where document_id = $1 order by rang",
    )
    .bind(bl)
    .fetch_all(app.pool())
    .await
    .unwrap();
    // Lignes 0 et 2 cherchées (inconnues du magasin) ; la ligne 1 garde sa valeur d'avant.
    assert_eq!(gardees, vec![(0, false), (1, true), (2, false)]);
    let erreur: Option<String> =
        sqlx::query_scalar("select magasin_erreur from document where id = $1")
            .bind(bl)
            .fetch_one(app.pool())
            .await
            .unwrap();
    assert_eq!(erreur.as_deref(), Some("le serveur a répondu HTTP 500"));
}

/// BL cherché au magasin avant 0.15.0 (seuls les lots l'étaient) : aucune ligne retrouvée,
/// la trame disait « 108 nouveaux, 0 connu » (STC). Cherché de nouveau une fois au démarrage
/// du worker ; un BL dont une ligne a été trouvée ne l'est pas.
#[tokio::test]
async fn recherche_d_avant_la_trame_complete_reprise() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let mut bls = Vec::new();
    for n in ["BL-1", "BL-2"] {
        let eml = gmflow_core::fixtures::eml(
            &format!("{n}@test"),
            n,
            &[("bl.pdf", "application/pdf", b"%PDF-1.4 x")],
            false,
        );
        let mail = app.mail_vu(&eml, &[ba]).await;
        let piece = app.piece_de(mail).await;
        let bl: i64 = sqlx::query_scalar(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
                 numero, lignes_lues, lu_le, magasin_verifie_le)
             select id, mail_id, sha256, 'lu', 'tableur', 'bl', $2, $3, true, now(),
                    '2026-12-04 15:00:45+00'
             from piece_jointe where id = $1 returning id",
        )
        .bind(piece)
        .bind(sa)
        .bind(n)
        .fetch_one(app.pool())
        .await
        .unwrap();
        sqlx::query(
            "insert into ligne_document (document_id, rang, reference, designation, quantite,
                 prix_unitaire_ht, gencod)
             values ($1, 0, 'CD10128BV02', 'GRAND MUG', 6, 2.77, '3609810154704')",
        )
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
        bls.push(bl);
    }
    // BL-2 : sa ligne a été trouvée.
    sqlx::query("update ligne_document set magasin = '{\"no_id\": \"1\"}' where document_id = $1")
        .bind(bls[1])
        .execute(app.pool())
        .await
        .unwrap();
    let reprendre = || gmflow_core::articles_magasin::reprendre_recherches_partielles(app.pool());

    // Sans serveur du magasin : rien.
    assert_eq!(reprendre().await.unwrap(), 0);
    gmflow_core::parametre::ecrire(
        app.pool(),
        gmflow_core::serveur_api::CLE,
        &json!({ "adresse": "https://api.example.test" }),
    )
    .await
    .unwrap();
    assert_eq!(reprendre().await.unwrap(), 1);
    let demande: Option<time::OffsetDateTime> =
        sqlx::query_scalar("select magasin_demande_le from document where id = $1")
            .bind(bls[0])
            .fetch_one(app.pool())
            .await
            .unwrap();
    assert!(demande.is_some());
    // Une seule fois.
    assert_eq!(reprendre().await.unwrap(), 0);
}

/// Une décision sur un lot vaut pour l'article chez ce fournisseur : la pièce suivante ne la
/// redemande pas (même référence, sans gencod sur la facture) ; revenir dessus l'efface partout.
#[tokio::test]
async fn decision_de_lot_retenue_pour_la_piece_suivante() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion)
         values ('Amefa', 'amefa', 'valide', 'A0001') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    let admin = app.connecter("admin", MDP).await;
    let mut pieces = Vec::new();
    for (n, gencod) in [("BL/1", Some("3263851234565")), ("F/2", None)] {
        let eml = gmflow_core::fixtures::eml(
            &format!("{n}@test"),
            n,
            &[("p.pdf", "application/pdf", n.as_bytes())],
            false,
        );
        let mail = app.mail_vu(&eml, &[ba]).await;
        let piece = app.piece_de(mail).await;
        let d: i64 = sqlx::query_scalar(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
                 fournisseur_id, numero, lignes_lues, lu_le)
             select id, mail_id, sha256, 'lu', 'pdf_texte', $4, $2, $3, $5, true, now()
             from piece_jointe where id = $1 returning id",
        )
        .bind(piece)
        .bind(sa)
        .bind(f)
        .bind(if n.starts_with("BL") { "bl" } else { "facture" })
        .bind(n)
        .fetch_one(app.pool())
        .await
        .unwrap();
        sqlx::query(
            "insert into ligne_document (document_id, rang, reference, designation, quantite,
                 prix_unitaire_ht, gencod)
             values ($1, 0, 'tam-3', 'LOT 3 CTX TABLE TAM TAM', 6, 6.6, $2)",
        )
        .bind(d)
        .bind(gencod)
        .execute(app.pool())
        .await
        .unwrap();
        pieces.push(d);
    }
    let etat = |d: i64| format!("/api/documents/{d}/export-phenix");
    let r = app
        .requete("GET", &etat(pieces[1]), None, Some(&admin))
        .await;
    assert_eq!(r.json["lots_a_decider"], 1, "{:?}", r.json);

    // « Ne pas créer » sur le BL : la facture ne le redemande pas.
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/lots", pieces[0]),
            None,
            Some(&admin),
        )
        .await;
    let ligne = r.json[0]["ligne_id"].as_i64().unwrap();
    let decision = format!("/api/documents/{}/lots/{ligne}", pieces[0]);
    let r = app
        .requete(
            "PUT",
            &decision,
            Some(json!({ "creer": false })),
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    let r = app
        .requete("GET", &etat(pieces[1]), None, Some(&admin))
        .await;
    assert_eq!(r.json["lots_a_decider"], 0, "{:?}", r.json);
    assert_eq!(r.json["trame_prete"], true);
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/lots", pieces[1]),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(r.json[0]["creer"], false);
    assert_eq!(r.json[0]["retenue"], true);

    // Une relecture recrée les lignes : la décision reste.
    sqlx::query("delete from ligne_document where document_id = $1")
        .bind(pieces[0])
        .execute(app.pool())
        .await
        .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, gencod)
         values ($1, 0, 'TAM-3', 'LOT 3 CTX TABLE TAM TAM', 6, 6.6, '3263851234565')",
    )
    .bind(pieces[0])
    .execute(app.pool())
    .await
    .unwrap();
    let r = app
        .requete("GET", &etat(pieces[0]), None, Some(&admin))
        .await;
    assert_eq!(r.json["lots_a_decider"], 0, "{:?}", r.json);

    // Revenir sur la décision (depuis la facture) : de nouveau à décider partout.
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/lots", pieces[1]),
            None,
            Some(&admin),
        )
        .await;
    let ligne = r.json[0]["ligne_id"].as_i64().unwrap();
    let r = app
        .requete(
            "DELETE",
            &format!("/api/documents/{}/lots/{ligne}", pieces[1]),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    for d in &pieces {
        let r = app.requete("GET", &etat(*d), None, Some(&admin)).await;
        assert_eq!(r.json["lots_a_decider"], 1, "{:?}", r.json);
    }
}

/// Contrôle de la trame : total de la trame très loin du HT de la pièce = écart grave, le
/// téléchargement demande une confirmation ; la relecture par Claude est demandée une fois.
#[tokio::test]
async fn trame_a_ecart_grave_demande_une_confirmation() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    app.utilisateur("admin", MDP, "admin", None).await;
    let admin = app.connecter("admin", MDP).await;
    let eml = gmflow_core::fixtures::eml(
        "fa-ctrl@test",
        "Facture",
        &[("fa.pdf", "application/pdf", b"%PDF-1.4 ctrl")],
        false,
    );
    let mail = app.mail_vu(&eml, &[ba]).await;
    let piece = app.piece_de(mail).await;
    let id: i64 = sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_nom, numero, lignes_lues, lu_le, montant_ht)
         select id, mail_id, sha256, 'lu', 'pdf_texte', 'facture', $2, 'Sans BL', 'FA 99', true,
                now(), 557.70
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(sa)
    .fetch_one(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, gencod, montant_ht)
         values ($1, 0, 'AB123', 'SEAU', 4, 5.2, '3532156987418', 557.70)",
    )
    .bind(id)
    .execute(app.pool())
    .await
    .unwrap();
    let chemin = format!("/api/documents/{id}/export-phenix");
    let r = app.requete("GET", &chemin, None, Some(&admin)).await;
    assert_eq!(r.code, StatusCode::OK, "{:?}", r.json);
    assert_eq!(
        r.json["controle"]["grave"], true,
        "{:?}",
        r.json["controle"]
    );
    assert_eq!(r.json["controle"]["arithmetique"]["total_ecart"], true);
    assert_eq!(r.json["controle"]["claude"]["etat"], "en_attente");

    let r = app
        .requete("GET", &format!("{chemin}/trame"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT, "{:?}", r.json);
    let r = app
        .requete(
            "GET",
            &format!("{chemin}/trame?confirme=true"),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);

    // Relecture demandée une seule fois, puis sur demande.
    let n: i64 = sqlx::query_scalar("select count(*) from controle_trame where document_id = $1")
        .bind(id)
        .fetch_one(app.pool())
        .await
        .unwrap();
    assert_eq!(n, 1);
    let r = app
        .requete("POST", &format!("{chemin}/controle"), None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{:?}", r.json);
    app.fermer().await;
}
