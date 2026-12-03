//! Lot 3 côté API : droits sur la correction et le dépôt, corrections enregistrées, contrôles
//! relancés, fiches fournisseurs (validation, fusion), suivi des dépôts.

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::json;

const MDP: &str = "un mot de passe solide";

struct Monde {
    app: Appli,
    c_admin: String,
    c_resp_a: String,
    sa: i64,
    sb: i64,
    boite_a: i64,
    boite_b: i64,
    fournisseur: i64,
}

async fn monde() -> Monde {
    let app = Appli::new().await;
    let sa = app.societe("Frouard").await;
    let sb = app.societe("Houdemont").await;
    sqlx::query("update societe set siret = '12345678900014', adresse_depot = 'depot@dext.test', outil_depot = 'dext' where id = $1")
        .bind(sa)
        .execute(app.pool())
        .await
        .unwrap();
    let boite_a = app.boite(sa, "Compta Frouard").await;
    let boite_b = app.boite(sb, "Compta Houdemont").await;
    app.utilisateur("admin", MDP, "admin", None).await;
    app.utilisateur("resp-a", MDP, "responsable", Some(sa))
        .await;
    let fournisseur: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, siret, statut)
         values ('Grossiste Durand', 'grossiste durand', '55210055400013', 'a_confirmer') returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    let c_admin = app.connecter("admin", MDP).await;
    let c_resp_a = app.connecter("resp-a", MDP).await;
    Monde {
        app,
        c_admin,
        c_resp_a,
        sa,
        sb,
        boite_a,
        boite_b,
        fournisseur,
    }
}

/// Facture lue, complète et datée d'aujourd'hui, rattachée au fournisseur du monde.
async fn facture(m: &Monde, boites: &[i64], societe_id: i64, numero: &str) -> i64 {
    let id = facture_lue(m, boites, societe_id, numero).await;
    gmflow_core::depot::evaluer(m.app.pool(), id).await.unwrap();
    id
}

/// Comme `facture`, sans l'évaluation (statut de dépôt pas encore calculé).
async fn facture_lue(m: &Monde, boites: &[i64], societe_id: i64, numero: &str) -> i64 {
    let app = &m.app;
    let eml = gmflow_core::fixtures::eml(
        &format!("{numero}-{}@test", rand_suffixe()),
        "Facture",
        &[("f.pdf", "application/pdf", b"%PDF-1.4 test")],
        false,
    );
    let mail = app.mail_vu(&eml, boites).await;
    let piece = app.piece_de(mail).await;
    sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_nom, fournisseur_id, numero, date_document, montant_ht, montant_tva,
             montant_ttc, confiance, texte, lu_le)
         select id, mail_id, decode(md5(random()::text), 'hex'), 'lu', 'pdf_texte', 'facture', $2,
                'Durand', $3, $4, current_date, 50.00, 10.00, 60.00,
                '{\"type\": 0.95, \"societe\": 0.95}', 'FACTURE', now()
         from piece_jointe where id = $1 returning id",
    )
    .bind(piece)
    .bind(societe_id)
    .bind(m.fournisseur)
    .bind(numero)
    .fetch_one(app.pool())
    .await
    .unwrap()
}

fn rand_suffixe() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::SeqCst)
}

async fn statut(app: &Appli, id: i64) -> Option<String> {
    sqlx::query_scalar("select statut_depot from document where id = $1")
        .bind(id)
        .fetch_one(app.pool())
        .await
        .unwrap()
}

async fn configurer_expedition(app: &Appli) {
    gmflow_core::parametre::ecrire(
        app.pool(),
        gmflow_core::expedition::CLE,
        &json!({ "serveur": "smtp.test", "port": 465, "securite": "tls", "adresse": "gmflow@test.local" }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn correction_droits_et_controles_relances() {
    let m = monde().await;
    let app = &m.app;
    let resp = Some(m.c_resp_a.as_str());
    let doc = facture(&m, &[m.boite_a], m.sa, "F-1").await;
    assert_eq!(statut(app, doc).await.as_deref(), Some("a_verifier"));

    // Mail vu dans les deux boîtes, document classé à Houdemont : visible, pas modifiable.
    let doc_b = facture(&m, &[m.boite_a, m.boite_b], m.sb, "F-2").await;
    assert_eq!(
        app.requete("GET", &format!("/api/documents/{doc_b}"), None, resp)
            .await
            .code,
        StatusCode::OK
    );
    let aujourdhui: String = sqlx::query_scalar("select current_date::text")
        .fetch_one(app.pool())
        .await
        .unwrap();
    let correction = json!({
        "type": "facture", "societe_id": m.sa, "fournisseur_id": m.fournisseur,
        "numero": "F-2", "date_document": aujourdhui, "numero_commande": null,
        "montant_ht": 50.0, "montant_tva": 10.0, "montant_ttc": 60.0
    });
    assert_eq!(
        app.requete(
            "PUT",
            &format!("/api/documents/{doc_b}"),
            Some(correction.clone()),
            resp
        )
        .await
        .code,
        StatusCode::FORBIDDEN
    );
    // Vers une autre structure que la sienne : refusé aussi.
    let mut vers_b = correction.clone();
    vers_b["societe_id"] = json!(m.sb);
    vers_b["numero"] = json!("F-1");
    assert_ne!(
        app.requete("PUT", &format!("/api/documents/{doc}"), Some(vers_b), resp)
            .await
            .code,
        StatusCode::NO_CONTENT
    );

    // Correction des montants sur son propre document : enregistrée avec la valeur lue.
    let mut c = correction.clone();
    c["numero"] = json!("F-1");
    c["montant_ht"] = json!(50.5);
    c["montant_tva"] = json!(9.5);
    let r = app
        .requete("PUT", &format!("/api/documents/{doc}"), Some(c), resp)
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{}", r.json);
    let r = app
        .requete("GET", &format!("/api/documents/{doc}"), None, resp)
        .await;
    assert_eq!(r.json["corrections"]["montant_ht"]["avant"], 50.0);
    assert_eq!(r.json["corrections"]["montant_ht"]["apres"], 50.5);
    assert!(r.json["verifie_le"].is_string());
    let codes: Vec<&str> = r.json["controles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["fournisseur"], "fiche encore à confirmer");

    // Un responsable ne gère pas le référentiel ; l'administrateur valide la fiche et la
    // facture devient prête.
    let fiche =
        json!({ "nom": "Grossiste Durand", "siret": "552 100 554 00013", "statut": "valide" });
    assert_eq!(
        app.requete(
            "PUT",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(fiche.clone()),
            resp
        )
        .await
        .code,
        StatusCode::FORBIDDEN
    );
    let r = app
        .requete(
            "PUT",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(fiche),
            Some(&m.c_admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["siret"], "55210055400013");
    assert_eq!(statut(app, doc).await.as_deref(), Some("pret"));
    // SIRET faux : refusé.
    let r = app
        .requete(
            "PUT",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(json!({ "nom": "Durand", "siret": "55210055400014" })),
            Some(&m.c_admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    m.app.fermer().await;
}

#[tokio::test]
async fn validation_et_depot() {
    let m = monde().await;
    let app = &m.app;
    let resp = Some(m.c_resp_a.as_str());
    let admin = Some(m.c_admin.as_str());
    let doc = facture(&m, &[m.boite_a], m.sa, "F-10").await;
    let url = format!("/api/documents/{doc}/deposer");

    // Sans adresse d'expédition : impossible.
    let r = app.requete("POST", &url, Some(json!({})), resp).await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    configurer_expedition(app).await;

    // Validation humaine malgré la fiche à confirmer : le dépôt part dans la file.
    let r = app.requete("POST", &url, Some(json!({})), resp).await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{}", r.json);
    assert_eq!(
        app.compter("select count(*) from apalis.jobs where job_type = 'envoi' and convert_from(job, 'UTF8') like '%Deposer%'").await,
        1
    );
    let valide: Option<i64> = sqlx::query_scalar("select valide_par from document where id = $1")
        .bind(doc)
        .fetch_one(app.pool())
        .await
        .unwrap();
    assert!(valide.is_some());

    // Même numéro, même fournisseur, même montant : doublon, bloqué sauf forçage admin.
    let double = facture(&m, &[m.boite_a], m.sa, "F-10").await;
    assert_eq!(statut(app, double).await.as_deref(), Some("doublon"));
    let url2 = format!("/api/documents/{double}/deposer");
    assert_eq!(
        app.requete("POST", &url2, Some(json!({})), resp).await.code,
        StatusCode::CONFLICT
    );
    assert_eq!(
        app.requete("POST", &url2, Some(json!({ "forcer": true })), resp)
            .await
            .code,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.requete("POST", &url2, Some(json!({ "forcer": true })), admin)
            .await
            .code,
        StatusCode::ACCEPTED
    );

    // Structure sans adresse de dépôt : refusé avec le motif.
    let sans = facture(&m, &[m.boite_b], m.sb, "F-11").await;
    let r = app
        .requete(
            "POST",
            &format!("/api/documents/{sans}/deposer"),
            Some(json!({})),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);

    // Envoyé : plus de correction possible.
    sqlx::query("update document set statut_depot = 'depose' where id = $1")
        .bind(doc)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app
        .requete(
            "PUT",
            &format!("/api/documents/{doc}"),
            Some(
                json!({ "type": "facture", "societe_id": m.sa, "fournisseur_id": m.fournisseur,
                          "numero": "F-99", "date_document": null, "numero_commande": null,
                          "montant_ht": 50.0, "montant_tva": 10.0, "montant_ttc": 60.0 }),
            ),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);

    // Un avoir envoyé se retranche du montant du mois.
    let avoir = facture(&m, &[m.boite_a], m.sa, "A-1").await;
    sqlx::query(
        "update document set type = 'avoir', montant_ttc = 24, statut_depot = 'depose'
         where id = $1",
    )
    .bind(avoir)
    .execute(app.pool())
    .await
    .unwrap();

    // Suivi du mois.
    let r = app.requete("GET", "/api/depots/suivi", None, admin).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let frouard = r.json["lignes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["societe_id"] == m.sa)
        .unwrap()
        .clone();
    assert_eq!(frouard["deposees"], 2);
    assert_eq!(
        frouard["montant_depose"], 36.0,
        "60 de facture moins 24 d'avoir"
    );
    m.app.fermer().await;
}

#[tokio::test]
async fn fusion_de_fiches() {
    let m = monde().await;
    let app = &m.app;
    let admin = Some(m.c_admin.as_str());
    let doc = facture(&m, &[m.boite_a], m.sa, "F-20").await;
    let r = app
        .requete(
            "POST",
            "/api/admin/fournisseurs",
            Some(json!({ "nom": "Durand SAS", "domaines": ["factures@durand.fr"], "statut": "valide" })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let cible = r.json["id"].as_i64().unwrap();
    assert_eq!(r.json["domaines"], json!(["durand.fr"]));
    let r = app
        .requete(
            "POST",
            &format!("/api/admin/fournisseurs/{}/fusionner", m.fournisseur),
            Some(json!({ "cible_id": cible })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["documents"], 1);
    let fiche = app
        .requete("GET", &format!("/api/fournisseurs/{cible}"), None, admin)
        .await;
    assert_eq!(fiche.json["siret"], "55210055400013", "identifiants repris");
    let d: Option<i64> = sqlx::query_scalar("select fournisseur_id from document where id = $1")
        .bind(doc)
        .fetch_one(app.pool())
        .await
        .unwrap();
    assert_eq!(d, Some(cible));
    // Le nom de la fiche fusionnée devient un autre nom de la cible : les prochaines pièces
    // à ce nom y vont seules.
    assert_eq!(fiche.json["noms_documents"], json!(["Grossiste Durand"]));
    assert_eq!(
        gmflow_core::fournisseurs::identifier(
            app.pool(),
            &gmflow_core::fournisseurs::Indices {
                nom: Some("GROSSISTE DURAND".into()),
                ..Default::default()
            }
        )
        .await
        .unwrap(),
        gmflow_core::fournisseurs::Identification::Trouve {
            id: cible,
            par: "nom"
        }
    );
    // La fiche cible est validée : le contrôle « fournisseur » ne bloque plus.
    assert_eq!(statut(app, doc).await.as_deref(), Some("pret"));
    // La fiche fusionnée disparaît de la liste.
    let r = app
        .requete("GET", "/api/fournisseurs", None, Some(&m.c_resp_a))
        .await;
    assert_eq!(r.json["total"], 1);
    m.app.fermer().await;
}

#[tokio::test]
async fn nom_lu_retenu_quand_l_admin_choisit_la_fiche() {
    let m = monde().await;
    let app = &m.app;
    let admin = Some(m.c_admin.as_str());
    let r = app
        .requete(
            "POST",
            "/api/admin/fournisseurs",
            Some(json!({ "nom": "JJA", "statut": "valide" })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let jja = r.json["id"].as_i64().unwrap();
    let corriger = |_doc: i64, numero: &str| {
        json!({
            "type": "facture", "societe_id": m.sa, "fournisseur_id": jja,
            "numero": numero, "date_document": null, "numero_commande": null,
            "montant_ht": 50.0, "montant_tva": 10.0, "montant_ttc": 60.0
        })
    };
    let noms = || async {
        sqlx::query_scalar::<_, Vec<String>>("select noms_documents from fournisseur where id = $1")
            .bind(jja)
            .fetch_one(app.pool())
            .await
            .unwrap()
    };
    // Responsable : la pièce change de fiche, la fiche ne change pas.
    let doc = facture(&m, &[m.boite_a], m.sa, "F-40").await;
    sqlx::query("update document set fournisseur_nom = 'J.J.A. Noël Plein Air' where id = $1")
        .bind(doc)
        .execute(app.pool())
        .await
        .unwrap();
    let r = app
        .requete(
            "PUT",
            &format!("/api/documents/{doc}"),
            Some(corriger(doc, "F-40")),
            Some(&m.c_resp_a),
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{}", r.json);
    assert!(noms().await.is_empty());
    // Admin : le nom lu devient un autre nom de JJA.
    let doc = facture(&m, &[m.boite_a], m.sa, "F-41").await;
    sqlx::query(
        "update document set fournisseur_nom = 'J.J.A. Noël Plein Air (Paris)' where id = $1",
    )
    .bind(doc)
    .execute(app.pool())
    .await
    .unwrap();
    let r = app
        .requete(
            "PUT",
            &format!("/api/documents/{doc}"),
            Some(corriger(doc, "F-41")),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::NO_CONTENT, "{}", r.json);
    assert_eq!(noms().await, vec!["J.J.A. Noël Plein Air".to_string()]);
    let ind = |n: &str| gmflow_core::fournisseurs::Indices {
        nom: Some(n.into()),
        ..Default::default()
    };
    assert_eq!(
        gmflow_core::fournisseurs::identifier(app.pool(), &ind("JJA NOEL PLEIN AIR"))
            .await
            .unwrap(),
        gmflow_core::fournisseurs::Identification::Trouve {
            id: jja,
            par: "nom"
        }
    );
    // Le nom même de la fiche, écrit autrement : rien à retenir.
    let doc = facture(&m, &[m.boite_a], m.sa, "F-42").await;
    sqlx::query("update document set fournisseur_nom = 'J J A' where id = $1")
        .bind(doc)
        .execute(app.pool())
        .await
        .unwrap();
    app.requete(
        "PUT",
        &format!("/api/documents/{doc}"),
        Some(corriger(doc, "F-42")),
        admin,
    )
    .await;
    assert_eq!(noms().await.len(), 1);
    m.app.fermer().await;
}

#[tokio::test]
async fn doublon_lu_avant_l_original() {
    // Première relève : les deux exemplaires sont lus en parallèle, le plus récent est évalué
    // le premier. Le plus récent devient quand même le doublon.
    let m = monde().await;
    let app = &m.app;
    let original = facture_lue(&m, &[m.boite_a], m.sa, "F-30").await;
    let copie = facture_lue(&m, &[m.boite_a], m.sa, "F-30").await;
    gmflow_core::depot::evaluer(app.pool(), copie)
        .await
        .unwrap();
    assert_ne!(statut(app, copie).await.as_deref(), Some("doublon"));
    gmflow_core::depot::evaluer(app.pool(), original)
        .await
        .unwrap();
    assert_ne!(statut(app, original).await.as_deref(), Some("doublon"));
    assert_eq!(statut(app, copie).await.as_deref(), Some("doublon"));
}

#[tokio::test]
async fn doublon_sur_numero_normalise_et_meme_type() {
    let m = monde().await;
    let app = &m.app;
    let original = facture(&m, &[m.boite_a], m.sa, "FA 2026-001").await;
    assert_ne!(statut(app, original).await.as_deref(), Some("doublon"));
    // Même numéro écrit autrement : doublon.
    let copie = facture(&m, &[m.boite_a], m.sa, "fa2026/001").await;
    assert_eq!(statut(app, copie).await.as_deref(), Some("doublon"));
    // Un avoir au même numéro (et même montant) n'est pas un doublon de la facture.
    let avoir = facture_lue(&m, &[m.boite_a], m.sa, "FA2026001").await;
    sqlx::query("update document set type = 'avoir' where id = $1")
        .bind(avoir)
        .execute(app.pool())
        .await
        .unwrap();
    gmflow_core::depot::evaluer(app.pool(), avoir)
        .await
        .unwrap();
    assert_ne!(statut(app, avoir).await.as_deref(), Some("doublon"));
}

#[tokio::test]
async fn controles_de_la_facture_en_base() {
    let m = monde().await;
    let app = &m.app;
    let id = facture_lue(&m, &[m.boite_a], m.sa, "F-50").await;
    // Échéance avant la date, SIRET lu d'une autre société que la fiche, lignes trop courtes,
    // devise d'une facture électronique.
    sqlx::query(
        "update document set date_echeance = current_date - 10, fournisseur_siret = '73282932000074',
                resultat = '{\"devise\": \"USD\"}' where id = $1;",
    )
    .bind(id)
    .execute(app.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, designation, quantite, montant_ht)
         values ($1, 0, 'Seau', 2, 20), ($1, 1, 'Balai', 1, 10)",
    )
    .bind(id)
    .execute(app.pool())
    .await
    .unwrap();
    gmflow_core::depot::evaluer(app.pool(), id).await.unwrap();
    let controles: serde_json::Value =
        sqlx::query_scalar("select controles from document where id = $1")
            .bind(id)
            .fetch_one(app.pool())
            .await
            .unwrap();
    let codes: Vec<&str> = controles
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["code"].as_str())
        .collect();
    for c in ["echeance", "identite", "lignes", "devise"] {
        assert!(codes.contains(&c), "{c} absent de {codes:?}");
    }
    assert_eq!(statut(app, id).await.as_deref(), Some("a_verifier"));
    // Lignes complètes (50 € HT) : plus d'alerte sur la somme.
    sqlx::query("update ligne_document set montant_ht = 30 where document_id = $1 and rang = 1")
        .bind(id)
        .execute(app.pool())
        .await
        .unwrap();
    gmflow_core::depot::evaluer(app.pool(), id).await.unwrap();
    let n: i64 = sqlx::query_scalar(
        "select count(*) from document, jsonb_array_elements(controles) c
         where id = $1 and c->>'code' = 'lignes'",
    )
    .bind(id)
    .fetch_one(app.pool())
    .await
    .unwrap();
    assert_eq!(n, 0);
    // Lignes coupées à la lecture : pas de contrôle de la somme.
    sqlx::query("update ligne_document set montant_ht = 1 where document_id = $1")
        .bind(id)
        .execute(app.pool())
        .await
        .unwrap();
    sqlx::query(
        "update document set confiance = confiance || '{\"lignes_tronquees\": true}' where id = $1",
    )
    .bind(id)
    .execute(app.pool())
    .await
    .unwrap();
    gmflow_core::depot::evaluer(app.pool(), id).await.unwrap();
    let n: i64 = sqlx::query_scalar(
        "select count(*) from document, jsonb_array_elements(controles) c
         where id = $1 and c->>'code' = 'lignes'",
    )
    .bind(id)
    .fetch_one(app.pool())
    .await
    .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn doublon_malgre_un_ttc_mal_lu_et_libere_quand_l_autre_est_ecarte() {
    // Le PDF et le tableur d'une même facture : même numéro, même date, un TTC mal lu. C'est un
    // doublon ; écarter le premier (la mauvaise lecture) rend le second à contrôler.
    let m = monde().await;
    let app = &m.app;
    let premier = facture_lue(&m, &[m.boite_a], m.sa, "000857799").await;
    let second = facture_lue(&m, &[m.boite_a], m.sa, "000857799").await;
    sqlx::query("update document set montant_ttc = 50.00 where id = $1")
        .bind(premier)
        .execute(app.pool())
        .await
        .unwrap();
    gmflow_core::depot::evaluer(app.pool(), premier)
        .await
        .unwrap();
    gmflow_core::depot::evaluer(app.pool(), second)
        .await
        .unwrap();
    assert_eq!(statut(app, second).await.as_deref(), Some("doublon"));
    // Autre date et autre TTC : deux factures distinctes (numérotation réutilisée).
    let autre = facture_lue(&m, &[m.boite_a], m.sa, "000857799").await;
    sqlx::query(
        "update document set montant_ttc = 99.00, date_document = current_date - 400 where id = $1",
    )
    .bind(autre)
    .execute(app.pool())
    .await
    .unwrap();
    gmflow_core::depot::evaluer(app.pool(), autre)
        .await
        .unwrap();
    assert_ne!(statut(app, autre).await.as_deref(), Some("doublon"));
    let r = app
        .requete(
            "POST",
            &format!("/api/documents/{premier}/ecarter"),
            Some(json!({ "motif": "autre", "texte": "mauvaise lecture" })),
            Some(&m.c_admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_ne!(statut(app, second).await.as_deref(), Some("doublon"));
    assert!(statut(app, second).await.is_some());
}

/// Facture lue en tableur (voie `tableur`) avec `n` lignes, à 10 € l'une.
async fn tableur_lu(m: &Monde, boites: &[i64], numero: &str, n: i32) -> i64 {
    let id = facture_lue(m, boites, m.sa, numero).await;
    sqlx::query("update document set voie = 'tableur', lignes_lues = true where id = $1")
        .bind(id)
        .execute(m.app.pool())
        .await
        .unwrap();
    lignes(m, id, n).await;
    id
}

async fn lignes(m: &Monde, id: i64, n: i32) {
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
                prix_unitaire_ht, montant_ht, gencod)
         select $1, r, 'REF' || r, 'Article ' || r, 1, 10, 10, '36600000000' || r
         from generate_series(0, $2 - 1) r",
    )
    .bind(id)
    .bind(n)
    .execute(m.app.pool())
    .await
    .unwrap();
}

async fn nb_lignes(app: &Appli, id: i64) -> i64 {
    sqlx::query_scalar("select count(*) from ligne_document where document_id = $1")
        .bind(id)
        .fetch_one(app.pool())
        .await
        .unwrap()
}

async fn etat_et_detail(app: &Appli, id: i64) -> (String, Option<i64>) {
    sqlx::query_as("select etat, detail_de from document where id = $1")
        .bind(id)
        .fetch_one(app.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn detail_excel_apres_le_pdf() {
    // STOF : le PDF d'abord, l'Excel quelques heures plus tard. L'Excel devient le détail du
    // PDF : ses lignes passent dans la facture, il n'est ni à contrôler ni envoyé.
    let m = monde().await;
    let app = &m.app;
    let pdf = facture(&m, &[m.boite_a], m.sa, "VE00088670").await;
    lignes(&m, pdf, 1).await;
    let xlsx = tableur_lu(&m, &[m.boite_a], "VE00088670", 5).await;
    let f = gmflow_core::detail::rattacher(app.pool(), xlsx)
        .await
        .unwrap();
    assert_eq!(f, Some(pdf));
    assert_eq!(
        etat_et_detail(app, xlsx).await,
        ("ignore".into(), Some(pdf))
    );
    assert_eq!(statut(app, xlsx).await, None, "jamais envoyé");
    assert_eq!(nb_lignes(app, pdf).await, 5, "lignes reprises de l'Excel");
    gmflow_core::depot::evaluer(app.pool(), pdf).await.unwrap();
    assert_ne!(statut(app, pdf).await.as_deref(), Some("doublon"));
    // La fiche du PDF montre son détail, celle du tableur sa facture.
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{pdf}"),
            None,
            Some(&m.c_admin),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["detail"]["id"], xlsx);
    assert_eq!(r.json["detail_attendu"], false);
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{xlsx}"),
            None,
            Some(&m.c_admin),
        )
        .await;
    assert_eq!(r.json["detail_de"]["id"], pdf);
    // Le PDF relu (ses lignes relues sur le PDF) reprend celles du détail.
    sqlx::query("delete from ligne_document where document_id = $1")
        .bind(pdf)
        .execute(app.pool())
        .await
        .unwrap();
    lignes(&m, pdf, 2).await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), pdf)
            .await
            .unwrap(),
        Some(pdf)
    );
    assert_eq!(nb_lignes(app, pdf).await, 5);
    // Le CSV du même envoi, sans lignes : détail aussi, les lignes du xlsx restent.
    let csv = tableur_lu(&m, &[m.boite_a], "VE00088670", 0).await;
    gmflow_core::detail::rattacher(app.pool(), csv)
        .await
        .unwrap();
    assert_eq!(etat_et_detail(app, csv).await.0, "ignore");
    assert_eq!(nb_lignes(app, pdf).await, 5);
}

#[tokio::test]
async fn detail_eco_par_ligne_ramenee_a_l_unite() {
    // STOF : « TaxeEcoMob » du détail = éco de la ligne entière (1,20 pour 4 coussins à 0,30).
    // Lignes 5 × 10 € + 5 × 1,20 = HT 56 € : ramenée à 0,30 par unité, trace `eco_par_ligne`.
    let m = monde().await;
    let app = &m.app;
    let eco = |id: i64, v: &'static str| {
        let pool = app.pool().clone();
        async move {
            sqlx::query(
                "update ligne_document set quantite = 4, prix_unitaire_ht = 2.5,
                        ecomob_ht = $2::numeric where document_id = $1",
            )
            .bind(id)
            .bind(v)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    let ecos = |id: i64| {
        let pool = app.pool().clone();
        async move {
            sqlx::query_as::<_, (Option<gmflow_core::montant::Decimal>, serde_json::Value)>(
                "select ecomob_ht, ajustements from ligne_document where document_id = $1
                 order by rang limit 1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    for (numero, lu, attendu, trace) in [
        ("VE1", "1.2", "0.3", true),
        // Déjà par unité (5 × 4 × 0,30 = 6) : gardée.
        ("VE2", "0.3", "0.3", false),
    ] {
        let pdf = facture(&m, &[m.boite_a], m.sa, numero).await;
        sqlx::query("update document set montant_ht = 56 where id = $1")
            .bind(pdf)
            .execute(app.pool())
            .await
            .unwrap();
        let xlsx = tableur_lu(&m, &[m.boite_a], numero, 5).await;
        eco(xlsx, lu).await;
        gmflow_core::detail::rattacher(app.pool(), xlsx)
            .await
            .unwrap();
        let (e, aj) = ecos(pdf).await;
        assert_eq!(e, Some(attendu.parse().unwrap()), "{numero}");
        if trace {
            assert_eq!(
                aj,
                json!([{ "regle": "eco_par_ligne", "champ": "ecomob_ht", "avant": "1.2", "apres": "0.3" }])
            );
        } else {
            assert_eq!(aj, json!([]));
        }
        gmflow_core::depot::evaluer(app.pool(), pdf).await.unwrap();
        let controles: serde_json::Value =
            sqlx::query_scalar("select controles from document where id = $1")
                .bind(pdf)
                .fetch_one(app.pool())
                .await
                .unwrap();
        assert!(
            !controles.to_string().contains("\"lignes\""),
            "{numero} : {controles}"
        );
    }
}

#[tokio::test]
async fn detail_excel_avant_le_pdf() {
    let m = monde().await;
    let app = &m.app;
    // L'Excel arrive seul : c'est une facture (à contrôler).
    let xlsx = tableur_lu(&m, &[m.boite_a], "F-77", 3).await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), xlsx)
            .await
            .unwrap(),
        None
    );
    gmflow_core::depot::evaluer(app.pool(), xlsx).await.unwrap();
    assert!(statut(app, xlsx).await.is_some());
    // Le PDF arrive : il devient la facture, l'Excel son détail.
    let pdf = facture_lue(&m, &[m.boite_a], m.sa, "F-77").await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), pdf)
            .await
            .unwrap(),
        Some(pdf)
    );
    gmflow_core::depot::evaluer(app.pool(), pdf).await.unwrap();
    assert_ne!(statut(app, pdf).await.as_deref(), Some("doublon"));
    assert_eq!(
        etat_et_detail(app, xlsx).await,
        ("ignore".into(), Some(pdf))
    );
    assert_eq!(nb_lignes(app, pdf).await, 3);

    // Un Excel déjà validé reste la facture : le PDF qui suit est son doublon.
    let xlsx2 = tableur_lu(&m, &[m.boite_a], "F-78", 3).await;
    gmflow_core::depot::evaluer(app.pool(), xlsx2)
        .await
        .unwrap();
    sqlx::query("update document set valide_le = now() where id = $1")
        .bind(xlsx2)
        .execute(app.pool())
        .await
        .unwrap();
    let pdf2 = facture_lue(&m, &[m.boite_a], m.sa, "F-78").await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), pdf2)
            .await
            .unwrap(),
        None
    );
    gmflow_core::depot::evaluer(app.pool(), pdf2).await.unwrap();
    assert_eq!(statut(app, pdf2).await.as_deref(), Some("doublon"));
    assert_eq!(etat_et_detail(app, xlsx2).await, ("lu".into(), None));

    // Excel d'une autre société : jamais le détail d'une facture de Frouard.
    let pdf3 = facture(&m, &[m.boite_a], m.sa, "F-79").await;
    let autre = tableur_lu(&m, &[m.boite_b], "F-79", 3).await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), autre)
            .await
            .unwrap(),
        None
    );
    assert_eq!(nb_lignes(app, pdf3).await, 0);
}

#[tokio::test]
async fn reglage_factures_excel_du_fournisseur() {
    let m = monde().await;
    let app = &m.app;
    let admin = Some(m.c_admin.as_str());
    let r = app
        .requete(
            "PATCH",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(json!({ "factures_excel": "inconnu" })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    let r = app
        .requete(
            "PATCH",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(json!({ "factures_excel": "pdf_puis_excel" })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["factures_excel"], "pdf_puis_excel");
    // PDF sans son détail : attendu, sur la fiche et pour l'export Phénix.
    let pdf = facture(&m, &[m.boite_a], m.sa, "F-90").await;
    lignes(&m, pdf, 2).await;
    let r = app
        .requete("GET", &format!("/api/documents/{pdf}"), None, admin)
        .await;
    assert_eq!(r.json["detail_attendu"], true);
    let r = app
        .requete(
            "GET",
            &format!("/api/documents/{pdf}/export-phenix"),
            None,
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["detail_attendu"], true);
    // Le détail arrive : plus rien d'attendu.
    let xlsx = tableur_lu(&m, &[m.boite_a], "F-90", 4).await;
    gmflow_core::detail::rattacher(app.pool(), xlsx)
        .await
        .unwrap();
    let r = app
        .requete("GET", &format!("/api/documents/{pdf}"), None, admin)
        .await;
    assert_eq!(r.json["detail_attendu"], false);
    assert_eq!(r.json["detail"]["id"], xlsx);
    // « Excel seul » : le tableur reste toujours la facture.
    let r = app
        .requete(
            "PATCH",
            &format!("/api/admin/fournisseurs/{}", m.fournisseur),
            Some(json!({ "factures_excel": "excel_seul" })),
            admin,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let pdf2 = facture(&m, &[m.boite_a], m.sa, "F-91").await;
    let xlsx2 = tableur_lu(&m, &[m.boite_a], "F-91", 4).await;
    assert_eq!(
        gmflow_core::detail::rattacher(app.pool(), xlsx2)
            .await
            .unwrap(),
        None
    );
    assert_eq!(etat_et_detail(app, xlsx2).await.0, "lu");
    assert_eq!(nb_lignes(app, pdf2).await, 0);
}
