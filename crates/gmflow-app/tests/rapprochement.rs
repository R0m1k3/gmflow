//! API du rapprochement : vue par fournisseur, détail d'un document, liens manuels, « pas de
//! correspondance attendue », relecture des BL sans lignes, et droits d'un responsable.

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use gmflow_core::montant;
use serde_json::json;

const MDP: &str = "un mot de passe solide";

struct Monde {
    app: Appli,
    admin: String,
    resp_a: String,
    resp_b: String,
    facture: i64,
    bl: i64,
    bl_autre: i64,
    bl_b: i64,
}

/// Document lu de type `type_doc` pour un nouveau mail reçu par `boite`.
#[allow(clippy::too_many_arguments)]
async fn doc(
    app: &Appli,
    boite: i64,
    societe: i64,
    fournisseur: i64,
    type_doc: &str,
    numero: &str,
    commande: &str,
    ht: f64,
) -> i64 {
    let eml = gmflow_core::fixtures::eml(
        &format!("{numero}@test"),
        numero,
        &[(&format!("{numero}.pdf"), "application/pdf", b"%PDF-1.4 x")],
        false,
    );
    let mail = app.mail_vu(&eml, &[boite]).await;
    let piece = app.piece_de(mail).await;
    sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_id, numero, numero_commande, date_document, montant_ht, lignes_lues, lu_le)
         select id, mail_id, sha256, 'lu', 'pdf_texte', $2, $3, $4, $5, $6, date '2026-11-12', $7,
                $2 = 'facture', now()
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(type_doc)
    .bind(societe)
    .bind(fournisseur)
    .bind(numero)
    .bind(commande)
    .bind(montant::depuis_f64(ht))
    .fetch_one(app.pool())
    .await
    .unwrap()
}

async fn monde() -> Monde {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let sb = app.societe("Houdemont").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let bb = app.boite(sb, "Compta Houdemont").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut) values ('Durand', 'durand', 'valide') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp-a", MDP, "responsable", Some(sa))
        .await;
    app.utilisateur("resp-b", MDP, "responsable", Some(sb))
        .await;
    let facture = doc(&app, ba, sa, f, "facture", "FA-1", "CMD-1", 75.0).await;
    let bl = doc(&app, ba, sa, f, "bl", "BL-1", "CMD-1", 50.0).await;
    let bl_autre = doc(&app, ba, sa, f, "bl", "BL-2", "CMD-2", 25.0).await;
    let bl_b = doc(&app, bb, sb, f, "bl", "BL-3", "CMD-1", 10.0).await;
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite, montant_ht)
         values ($1, 0, 'REF-1', 'Seau', 20, 50), ($2, 0, 'REF-1', 'Seau', 20, 50),
                ($2, 1, 'REF-2', 'Balai', 5, 25)",
    )
    .bind(bl)
    .bind(facture)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query("update document set lignes_lues = true where id = $1")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    for id in [facture, bl, bl_autre, bl_b] {
        gmflow_core::rapprochement::recalculer(app.pool(), id)
            .await
            .unwrap();
    }
    let admin = app.connecter("admin", MDP).await;
    let resp_a = app.connecter("resp-a", MDP).await;
    let resp_b = app.connecter("resp-b", MDP).await;
    Monde {
        app,
        admin,
        resp_a,
        resp_b,
        facture,
        bl,
        bl_autre,
        bl_b,
    }
}

#[tokio::test]
async fn vue_par_fournisseur_et_droits_du_responsable() {
    let m = monde().await;
    let app = &m.app;
    // Admin : la facture est rapprochée du BL de même commande et de même structure ; le BL de
    // l'autre structure n'est pas relié malgré la même commande.
    let r = app
        .requete("GET", "/api/rapprochement", None, Some(&m.admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let v = &r.json;
    assert_eq!(v["avec_ecart"].as_array().unwrap().len(), 1, "{v}");
    let a = &v["avec_ecart"][0];
    assert_eq!(a["facture"]["id"], m.facture);
    assert_eq!(a["bls"][0]["id"], m.bl);
    assert_eq!(a["bls"][0]["methode"], "commande");
    assert_eq!(a["ecart_montant"], 25.0);
    assert_eq!(a["ecarts"][0]["reference"], "REF-2");
    let sans: Vec<i64> = v["bl_sans_facture"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(sans.len(), 2);
    assert!(sans.contains(&m.bl_autre) && sans.contains(&m.bl_b));
    assert_eq!(v["resume"][0]["bls"], 3);
    assert_eq!(v["resume"][0]["factures_avec_ecart"], 1);
    assert_eq!(v["bl_sans_lignes"], 2);

    // Responsable B : seulement son BL.
    let r = app
        .requete("GET", "/api/rapprochement", None, Some(&m.resp_b))
        .await;
    assert_eq!(r.json["avec_ecart"], json!([]));
    assert_eq!(r.json["bl_sans_facture"].as_array().unwrap().len(), 1);
    assert_eq!(r.json["bl_sans_facture"][0]["id"], m.bl_b);
    assert_eq!(
        app.requete(
            "GET",
            &format!("/api/documents/{}/rapprochement", m.facture),
            None,
            Some(&m.resp_b)
        )
        .await
        .code,
        StatusCode::NOT_FOUND
    );
    // Il ne peut pas relier un document d'une autre structure.
    let r = app
        .requete(
            "POST",
            "/api/rapprochement",
            Some(json!({ "facture_id": m.facture, "bl_id": m.bl_b })),
            Some(&m.resp_b),
        )
        .await;
    assert_eq!(r.code, StatusCode::NOT_FOUND);
    // Relecture des BL : administrateur seulement.
    assert_eq!(
        app.requete(
            "POST",
            "/api/admin/rapprochement/relire-bl",
            None,
            Some(&m.resp_a)
        )
        .await
        .code,
        StatusCode::FORBIDDEN
    );
    m.app.fermer().await;
}

#[tokio::test]
async fn liens_manuels_et_pas_de_correspondance_attendue() {
    let m = monde().await;
    let app = &m.app;
    let c = Some(m.resp_a.as_str());
    // Détail de la facture : lignes, lien, et le second BL du fournisseur comme candidat.
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/rapprochement", m.facture),
            None,
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert_eq!(r.json["lignes"].as_array().unwrap().len(), 2);
    assert_eq!(r.json["liens"][0]["autre"]["id"], m.bl);
    let candidats: Vec<i64> = r.json["candidats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        candidats,
        [m.bl_autre],
        "le BL de l'autre structure n'est pas proposé"
    );

    // Lien manuel avec le second BL : l'écart de montant tombe à 0.
    let r = app
        .requete(
            "POST",
            "/api/rapprochement",
            Some(json!({ "facture_id": m.facture, "bl_id": m.bl_autre })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT);
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/rapprochement", m.facture),
            None,
            c,
        )
        .await;
    let liens = r.json["liens"].as_array().unwrap();
    assert_eq!(liens.len(), 2);
    assert!(liens.iter().all(|l| l["ecart_montant"] == 0.0), "{liens:?}");
    let manuel = liens.iter().find(|l| l["methode"] == "manuel").unwrap();
    assert_eq!(manuel["auteur"], "resp-a");
    assert_eq!(
        app.compter("select count(*) from journal where action = 'rapprochement'")
            .await,
        1
    );

    // Lien automatique défait : il n'est pas recréé.
    let auto = liens.iter().find(|l| l["methode"] == "commande").unwrap();
    let r = app
        .requete(
            "DELETE",
            &format!("/api/rapprochement/{}", auto["id"]),
            None,
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT);
    gmflow_core::rapprochement::recalculer(app.pool(), m.facture)
        .await
        .unwrap();
    assert_eq!(
        app.compter("select count(*) from rapprochement where not rejete")
            .await,
        1
    );

    // BL marqué « pas de correspondance attendue » : sort de la vue.
    let r = app
        .requete(
            "POST",
            &format!("/api/documents/{}/rapprochement-ignore", m.bl),
            Some(json!({ "ignore": true })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT);
    let v = app
        .requete("GET", "/api/rapprochement", None, Some(&m.admin))
        .await
        .json;
    let sans: Vec<i64> = v["bl_sans_facture"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(sans, [m.bl_b]);

    // Relecture des BL lus sans lignes (administrateur).
    let r = app
        .requete(
            "POST",
            "/api/admin/rapprochement/relire-bl",
            None,
            Some(&m.admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK);
    assert_eq!(r.json["n"], 2);
    assert_eq!(
        app.compter("select count(*) from document where type = 'bl' and etat = 'a_lire'")
            .await,
        2
    );
    m.app.fermer().await;
}

/// BL au HT calculé depuis ses lignes (éco-participation comprise) face à une facture qui
/// compte la même éco-participation dans ses annexes : elle n'est pas retirée deux fois, la
/// remise explique seule l'écart.
#[tokio::test]
async fn eco_participation_du_bl_calcule_pas_comptee_deux_fois() {
    let app = Appli::new().await;
    let s = app.societe("Frouard").await;
    let b = app.boite(s, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut) values ('U10', 'u10', 'valide') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    // Facture : 77,50 − 2,33 (remise 3 %) + 2,50 d'éco = 77,67. BL : 77,50 + 2,50 = 80,00.
    let facture = doc(&app, b, s, f, "facture", "FA-9", "CMD-9", 77.67).await;
    let bl = doc(&app, b, s, f, "bl", "BL-9", "CMD-9", 80.0).await;
    sqlx::query(
        "update document set remise_ht = 2.33, remise_taux = 3, annexes_ht = 2.5 where id = $1",
    )
    .bind(facture)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query(
        r#"update document set lignes_lues = true,
               confiance = '{"montants_calcules": ["ht", "tva", "ttc"]}' where id = $1"#,
    )
    .bind(bl)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, montant_ht, deee_ht)
         values ($1, 0, 'A', 'Lampe', 10, 6.2, 62, 0.25), ($1, 1, 'B', 'Vase', 5, 3.1, 15.5, null),
                ($2, 0, 'A', 'Lampe', 10, 6.2, 62, null), ($2, 1, 'B', 'Vase', 5, 3.1, 15.5, null)",
    )
    .bind(bl)
    .bind(facture)
    .execute(app.pool())
    .await
    .unwrap();
    for id in [facture, bl] {
        gmflow_core::rapprochement::recalculer(app.pool(), id)
            .await
            .unwrap();
    }
    let admin = app.connecter("admin", MDP).await;
    let r = app
        .requete("GET", "/api/rapprochement", None, Some(&admin))
        .await;
    assert_eq!(r.code, StatusCode::OK);
    let v = &r.json;
    assert_eq!(v["avec_ecart"].as_array().unwrap().len(), 0, "{v}");
    let a = &v["sans_ecart"][0];
    assert_eq!(a["facture"]["id"], facture);
    assert_eq!(a["ecart_montant"], -2.33);
    assert_eq!(a["eco_bl"], 2.5);
    let d = app
        .requete(
            "GET",
            &format!("/api/documents/{facture}/rapprochement"),
            None,
            Some(&admin),
        )
        .await;
    assert_eq!(d.code, StatusCode::OK, "{}", d.json);
    assert_eq!(d.json["liens"][0]["eco_bl"], 2.5);
}

#[tokio::test]
async fn bl_d_une_autre_societe_jamais_propose_ni_lie() {
    // Un BL arrivé dans la boîte de Houdemont, sans société lue sur le document : ni lien
    // automatique, ni candidat (même pour l'administrateur), ni lien manuel avec une facture
    // de Frouard.
    let m = monde().await;
    let app = &m.app;
    let (bb, f): (i64, i64) = sqlx::query_as(
        "select (select id from boite_mail where libelle = 'Compta Houdemont'),
                (select fournisseur_id from document where id = $1)",
    )
    .bind(m.facture)
    .fetch_one(app.pool())
    .await
    .unwrap();
    let sb: i64 = sqlx::query_scalar("select societe_id from boite_mail where id = $1")
        .bind(bb)
        .fetch_one(app.pool())
        .await
        .unwrap();
    let bl_h = doc(app, bb, sb, f, "bl", "BL-9", "CMD-1", 75.0).await;
    sqlx::query("update document set societe_id = null where id = $1")
        .bind(bl_h)
        .execute(app.pool())
        .await
        .unwrap();
    gmflow_core::rapprochement::recalculer(app.pool(), bl_h)
        .await
        .unwrap();
    gmflow_core::rapprochement::recalculer(app.pool(), m.facture)
        .await
        .unwrap();
    let lies: i64 = sqlx::query_scalar("select count(*) from rapprochement where bl_id = $1")
        .bind(bl_h)
        .fetch_one(app.pool())
        .await
        .unwrap();
    assert_eq!(lies, 0, "pas de lien automatique entre sociétés");
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{}/rapprochement", m.facture),
            None,
            Some(&m.admin),
        )
        .await;
    let candidats: Vec<i64> = r.json["candidats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect();
    assert_eq!(candidats, [m.bl_autre]);
    let r = app
        .requete(
            "POST",
            "/api/rapprochement",
            Some(json!({ "facture_id": m.facture, "bl_id": bl_h })),
            Some(&m.admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST, "{}", r.json);
    m.app.fermer().await;
}

/// Cas réel (facture 261201105) : elle cite le BL « 261200737 », reçu sous le n°
/// « BL.261200737 » et en deux exemplaires ; un autre BL est déjà sur une autre facture.
#[tokio::test]
async fn candidats_ni_deja_lies_ni_doubles_ni_hors_montant() {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let ba = app.boite(sa, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut) values ('Durand', 'durand', 'valide') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let facture = doc(&app, ba, sa, f, "facture", "261201105", "C-1", 1148.0).await;
    sqlx::query("update document set numeros_bl = '{261200737}' where id = $1")
        .bind(facture)
        .execute(app.pool())
        .await
        .unwrap();
    let bl = doc(&app, ba, sa, f, "bl", "BL.261200737", "C-9", 1148.0).await;
    let bl_double = doc(&app, ba, sa, f, "bl", "261200737", "C-9", 1148.0).await;
    // Déjà sur une autre facture (même n° de commande).
    let autre = doc(&app, ba, sa, f, "facture", "261100001", "C-2", 484.8).await;
    let bl_autre = doc(&app, ba, sa, f, "bl", "BL.261106602", "C-2", 484.8).await;
    // Libre, mais la facture est déjà couverte.
    let bl_libre = doc(&app, ba, sa, f, "bl", "BL.261106700", "C-3", 484.8).await;
    for id in [autre, bl_autre, facture, bl, bl_double, bl_libre] {
        gmflow_core::rapprochement::recalculer(app.pool(), id)
            .await
            .unwrap();
    }
    let lies = |id: i64| {
        let app = &app;
        async move {
            sqlx::query_scalar::<_, i64>(
                "select facture_id from rapprochement where bl_id = $1 and not rejete",
            )
            .bind(id)
            .fetch_all(app.pool())
            .await
            .unwrap()
        }
    };
    assert_eq!(
        lies(bl).await,
        [facture],
        "« BL.261200737 » = « 261200737 »"
    );
    // Facture lue avant la 0.7.1 (lien absent) : le rattrapage du démarrage la relie.
    sqlx::query("delete from rapprochement where bl_id = $1")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    assert!(
        gmflow_core::rapprochement::relier_bl_cites(app.pool())
            .await
            .unwrap()
            >= 1
    );
    assert_eq!(lies(bl).await, [facture]);
    assert_eq!(
        lies(bl_double).await,
        Vec::<i64>::new(),
        "second exemplaire : pas lié"
    );
    assert_eq!(lies(bl_autre).await, [autre]);
    let ids = |r: &serde_json::Value| -> Vec<i64> {
        r["candidats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["id"].as_i64().unwrap())
            .collect()
    };
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{facture}/rapprochement"),
            None,
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(ids(&r.json), Vec::<i64>::new(), "{}", r.json["candidats"]);
    // Côté BL : le second exemplaire ne propose aucune facture ; le BL libre ne propose pas la
    // facture déjà couverte.
    for b in [bl_double, bl_libre] {
        let r = app
            .requete(
                "GET",
                &format!("/api/documents/{b}/rapprochement"),
                None,
                Some(&c),
            )
            .await;
        assert_eq!(
            ids(&r.json),
            Vec::<i64>::new(),
            "{b} : {}",
            r.json["candidats"]
        );
    }
    // Une fois le BL délié, la facture a de nouveau 1 148 € à couvrir : ses deux exemplaires
    // (cités) reviennent en tête, pas le BL d'une autre facture.
    let lien: i64 = sqlx::query_scalar("select id from rapprochement where bl_id = $1")
        .bind(bl)
        .fetch_one(app.pool())
        .await
        .unwrap();
    let r = app
        .requete(
            "DELETE",
            &format!("/api/rapprochement/{lien}"),
            None,
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{}", r.json);
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{facture}/rapprochement"),
            None,
            Some(&c),
        )
        .await;
    let cands = ids(&r.json);
    assert_eq!(cands[..2].len(), 2, "{}", r.json["candidats"]);
    assert!(
        cands[..2].contains(&bl) && cands[..2].contains(&bl_double),
        "{cands:?}"
    );
    assert!(!cands.contains(&bl_autre), "{cands:?}");
    app.fermer().await;
}

/// Cas Puckator : le BL ne porte ni n°, ni commande, ni date. Son montant et la date de son mail
/// désignent la facture, qui passe en tête ; le lien reste à valider. Une facture d'août n'est pas
/// proposée pour un BL de décembre, sauf même commande.
#[tokio::test]
async fn bl_sans_numero_propose_par_son_montant_et_sa_date() {
    let app = Appli::new().await;
    let s = app.societe("Frouard").await;
    let b = app.boite(s, "Compta Frouard").await;
    let f: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut) values ('Durand', 'durand', 'valide') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let bonne = doc(&app, b, s, f, "facture", "F-1", "C-1", 500.0).await;
    let recente = doc(&app, b, s, f, "facture", "F-2", "C-2", 620.0).await;
    let proche = doc(&app, b, s, f, "facture", "F-4", "C-6", 510.0).await;
    let ancienne = doc(&app, b, s, f, "facture", "F-3", "C-3", 500.0).await;
    let bl = doc(&app, b, s, f, "bl", "X", "C-4", 500.0).await;
    let autre = doc(&app, b, s, f, "bl", "BL-77", "C-5", 120.0).await;
    for (id, jour, mail) in [
        (bonne, Some("2026-12-22"), "2026-12-23"),
        (recente, Some("2026-12-28"), "2026-12-28"),
        (proche, Some("2026-12-23"), "2026-12-23"),
        (ancienne, Some("2026-08-14"), "2026-12-23"),
        (bl, None, "2026-12-23"),
        (autre, Some("2026-12-20"), "2026-12-20"),
    ] {
        sqlx::query(
            "with d as (update document set date_document = $2::text::date where id = $1 returning mail_id)
             update mail set date_mail = ($3 || ' 09:00+01')::timestamptz where id = (select mail_id from d)",
        )
        .bind(id)
        .bind(jour)
        .bind(mail)
        .execute(app.pool())
        .await
        .unwrap();
    }
    sqlx::query("update document set numero = null, numero_commande = null where id = $1")
        .bind(bl)
        .execute(app.pool())
        .await
        .unwrap();
    for id in [bonne, bl] {
        gmflow_core::rapprochement::recalculer(app.pool(), id)
            .await
            .unwrap();
    }
    let candidats = async |id: i64| -> Vec<(i64, Option<i64>, bool)> {
        let r = app
            .requete(
                "GET",
                &format!("/api/documents/{id}/rapprochement"),
                None,
                Some(&c),
            )
            .await;
        assert_eq!(r.code, StatusCode::OK, "{}", r.json);
        assert_eq!(r.json["liens"], json!([]), "aucun lien posé tout seul");
        r.json["candidats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    x["id"].as_i64().unwrap(),
                    x["jours_ecart"].as_i64(),
                    x["montant_approche"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(
        candidats(bl).await,
        [
            (bonne, Some(1), false),
            (proche, Some(0), true),
            (recente, None, false)
        ]
    );
    assert_eq!(
        candidats(bonne).await,
        [(bl, Some(1), false), (autre, None, false)]
    );
    assert_eq!(candidats(ancienne).await, []);
    // Même commande : la période ne compte plus.
    sqlx::query("update document set numero_commande = 'c 3' where id = $1")
        .bind(autre)
        .execute(app.pool())
        .await
        .unwrap();
    assert_eq!(candidats(ancienne).await, [(autre, None, false)]);
    app.fermer().await;
}
