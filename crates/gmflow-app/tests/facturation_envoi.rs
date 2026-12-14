//! API d'envoi des factures émises : réservée aux administrateurs (chaque route), jamais sans
//! confirmation, puis un parcours (demande, tâche poussée, groupé, relance, paiement).

mod commun;

use axum::http::StatusCode;
use commun::Appli;
use serde_json::{Value, json};

const MDP: &str = "un mot de passe solide";

/// Chaque route d'envoi. Le test `toutes_les_routes_sont_listees` relit
/// `routes/facturation_envoi.rs` : une route ajoutée sans être ici fait échouer le test.
const ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/facturation/boites"),
    ("GET", "/api/facturation/envois"),
    ("POST", "/api/facturation/envois"),
    ("POST", "/api/facturation/envois/1/relancer"),
    ("POST", "/api/facturation/clients/1/essai"),
    ("GET", "/api/facturation/factures/1/envoi"),
    ("POST", "/api/facturation/factures/1/envoi"),
    ("POST", "/api/facturation/factures/1/envoi/essai"),
    ("POST", "/api/facturation/factures/1/paiement"),
    ("DELETE", "/api/facturation/factures/1/paiement"),
];

#[test]
fn toutes_les_routes_sont_listees() {
    let source = include_str!("../src/routes/facturation_envoi.rs");
    let mut chemins = Vec::new();
    for morceau in source.split(".route(").skip(1) {
        let debut = morceau
            .trim_start()
            .trim_start_matches(['\n', ' '])
            .trim_start_matches('"');
        let fin = debut.find('"').unwrap();
        chemins.push(debut[..fin].to_string());
    }
    assert!(chemins.len() >= 7, "{chemins:?}");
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
    // Mutation sans l'en-tête X-GMFlow : refusée même pour l'administrateur.
    let r = app
        .requete_brute(
            "POST",
            "/api/facturation/factures/1/envoi",
            Some(json!({"confirme": true, "client": true})),
            Some(&c_admin),
            false,
        )
        .await;
    assert_eq!(r.code, StatusCode::FORBIDDEN);
    app.fermer().await;
}

async fn tout_prets(app: &Appli) -> (String, i64, i64, i64) {
    app.utilisateur("admin", MDP, "admin", None).await;
    let c = app.connecter("admin", MDP).await;
    let soc = app.societe("FROUARD DISTRIBUTION").await;
    sqlx::query(
        "update societe set siret = '47869351800050', tva = 'FR28478693518', emettrice = true,
             adresse_emission = '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard' where id = $1",
    )
    .bind(soc)
    .execute(app.pool())
    .await
    .unwrap();
    let cl: i64 = sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, siret, tva)
         values ('TTM ENVIRONNEMENT', '297, chemin' || chr(10) || '54670 Custines', '45127481500013', 'FR16451274815')
         returning id",
    )
    .fetch_one(app.pool())
    .await
    .unwrap();
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/societes/{soc}/compteur"),
            Some(json!({"annee": 2026, "dernier": 53})),
            Some(&c),
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let mut ids = Vec::new();
    for _ in 0..2 {
        let r = app
            .requete(
                "POST",
                "/api/facturation/factures",
                Some(json!({
                    "societe_id": soc, "client_id": cl, "date_facture": "2026-12-01",
                    "lignes": [{"designation": "Carton", "quantite": 1, "prix_unitaire_ht": 100, "taux_tva": 20}]
                })),
                Some(&c),
            )
            .await;
        assert_eq!(r.code, StatusCode::OK, "{}", r.json);
        let id = r.json["id"].as_i64().unwrap();
        let r = app
            .requete(
                "POST",
                &format!("/api/facturation/factures/{id}/emettre"),
                Some(json!({})),
                Some(&c),
            )
            .await;
        assert_eq!(r.code, StatusCode::OK, "{}", r.json);
        ids.push(id);
    }
    (c, soc, cl, ids[0] * 1000 + ids[1])
}

#[tokio::test]
async fn parcours_envoi_groupe_relance_et_paiement() {
    let app = Appli::new().await;
    let (c, soc, cl, ids) = tout_prets(&app).await;
    let (f1, f2) = (ids / 1000, ids % 1000);
    let c = Some(c.as_str());
    let envoi = |id: i64| format!("/api/facturation/factures/{id}/envoi");

    // Sans confirmation : refus, rien d'écrit.
    let r = app
        .requete("POST", &envoi(f1), Some(json!({"client": true})), c)
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["champ"], "confirme");
    // Aperçu : bloqué tant que le client n'a ni destinataire ni boîte.
    let r = app.requete("GET", &envoi(f1), None, c).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["blocages"].as_array().unwrap().len(), 2);
    assert_eq!(
        r.json["message"]["objet"],
        "Facture FA2612-0054 - FROUARD DISTRIBUTION"
    );
    let r = app
        .requete(
            "POST",
            &envoi(f1),
            Some(json!({"confirme": true, "client": true})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    assert_eq!(r.json["code"], "sans_adresse");

    // Client réglé (destinataire, modèle fautif refusé), boîte avec SMTP.
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/clients/{cl}"),
            Some(json!({
                "raison_sociale": "TTM ENVIRONNEMENT", "courriels": ["compta@ttm.test"],
                "modele_objet": "Facture {numro}"
            })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["champ"], "modele_objet");
    let r = app
        .requete(
            "PUT",
            &format!("/api/facturation/clients/{cl}"),
            Some(json!({
                "raison_sociale": "TTM ENVIRONNEMENT", "courriels": ["compta@ttm.test"],
                "modele_objet": "Facture {numero} du {mois}", "adresse": "x"
            })),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let r = app
        .requete(
            "POST",
            &envoi(f1),
            Some(json!({"confirme": true, "client": true})),
            c,
        )
        .await;
    assert_eq!(r.json["code"], "smtp_absent", "{}", r.json);
    sqlx::query(
        "insert into boite_mail (societe_id, libelle, serveur, identifiant, mot_de_passe_chiffre, active,
             smtp_serveur, smtp_port, smtp_securite) values ($1, 'Factures', 'imap.test', 'f@frouard.test', '\\x00',
             true, 'smtp.test', 587, 'starttls')",
    )
    .bind(soc)
    .execute(app.pool())
    .await
    .unwrap();
    let r = app.requete("GET", "/api/facturation/boites", None, c).await;
    assert_eq!(r.json[0]["smtp_ok"], true);

    // Demande confirmée : 202, ligne en attente, tâche dans la file `envoi`.
    let r = app
        .requete(
            "POST",
            &envoi(f1),
            Some(json!({"confirme": true, "client": true, "objet": "Sur mesure"})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{}", r.json);
    let envoi_id = r.json["envois"][0]["id"].as_i64().unwrap();
    assert_eq!(
        app.compter(
            "select count(*) from envoi_facture where etat = 'attente' and objet = 'Sur mesure'"
        )
        .await,
        1
    );
    assert_eq!(
        app.compter("select count(*) from apalis.jobs where job_type = 'envoi'")
            .await,
        1
    );
    // Deuxième clic refusé (déjà demandé) ; renvoyer explicite accepté.
    let r = app
        .requete(
            "POST",
            &envoi(f1),
            Some(json!({"confirme": true, "client": true})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT);
    assert_eq!(r.json["code"], "deja_envoye");

    // Dépôt sans adresse d'expédition : code propre.
    let r = app
        .requete(
            "POST",
            &envoi(f1),
            Some(json!({"confirme": true, "depot_vente": true})),
            c,
        )
        .await;
    assert_eq!(r.json["code"], "expedition", "{}", r.json);

    // Groupé : f1 déjà demandé (refusé pour lui), f2 part, une facture inconnue est notée.
    let r = app
        .requete(
            "POST",
            "/api/facturation/envois",
            Some(json!({"client": true, "facture_ids": [f1, f2]})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST, "{}", r.json);
    let r = app
        .requete(
            "POST",
            "/api/facturation/envois",
            Some(json!({"confirme": true, "client": true, "facture_ids": [f1, f2, 99999]})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{}", r.json);
    let res: &Vec<Value> = r.json["resultats"].as_array().unwrap();
    assert!(
        res[0]["erreur"].as_str().unwrap().contains("déjà"),
        "{res:?}"
    );
    assert!(res[1]["erreur"].is_null() && res[1]["envois"].as_array().unwrap().len() == 1);
    assert!(res[2]["erreur"].is_string());

    // Relance : seulement un envoi en erreur, avec confirmation.
    let relancer = format!("/api/facturation/envois/{envoi_id}/relancer");
    let r = app
        .requete("POST", &relancer, Some(json!({"confirme": true})), c)
        .await;
    assert_eq!(r.code, StatusCode::CONFLICT, "{}", r.json);
    sqlx::query(
        "update envoi_facture set etat = 'erreur', message = 'envoi SMTP : refus' where id = $1",
    )
    .bind(envoi_id)
    .execute(app.pool())
    .await
    .unwrap();
    let r = app
        .requete("GET", "/api/facturation/envois?etat=erreur", None, c)
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    assert_eq!(r.json[0]["message"], "envoi SMTP : refus");
    // Journal filtré par société émettrice (choix du haut de l'écran).
    let autre = app.societe("SAS NANCY DIFFUSION").await;
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/envois?etat=erreur&societe_id={autre}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 0, "{}", r.json);
    let r = app
        .requete(
            "GET",
            &format!("/api/facturation/envois?etat=erreur&societe_id={soc}"),
            None,
            c,
        )
        .await;
    assert_eq!(r.json.as_array().unwrap().len(), 1);
    let r = app.requete("POST", &relancer, Some(json!({})), c).await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    let r = app
        .requete("POST", &relancer, Some(json!({"confirme": true})), c)
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{}", r.json);

    // Essai d'un client : vers l'adresse donnée seulement, jamais le client.
    let r = app
        .requete(
            "POST",
            &format!("/api/facturation/clients/{cl}/essai"),
            Some(json!({"a": "admin@frouard.test", "societe_id": soc})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::ACCEPTED, "{}", r.json);
    let (a_qui, objet): (Vec<String>, String) =
        sqlx::query_as("select destinataires, objet from envoi_facture where canal = 'essai'")
            .fetch_one(app.pool())
            .await
            .unwrap();
    assert_eq!(a_qui, ["admin@frouard.test"]);
    assert!(objet.starts_with("[ESSAI] "));

    // Paiement : posé puis annulé.
    let pay = format!("/api/facturation/factures/{f2}/paiement");
    let r = app
        .requete(
            "POST",
            &pay,
            Some(json!({"date": "2026-12-05", "montant": 100})),
            c,
        )
        .await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let r = app
        .requete("GET", &format!("/api/facturation/factures/{f2}"), None, c)
        .await;
    assert_eq!(r.json["statut"], "payee");
    let r = app.requete("GET", &envoi(f2), None, c).await;
    assert_eq!(r.json["payee_le"], "2026-12-05");
    let r = app.requete("DELETE", &pay, None, c).await;
    assert_eq!(r.code, StatusCode::OK, "{}", r.json);
    let r = app
        .requete("POST", &pay, Some(json!({"date": "2026-11-01"})), c)
        .await;
    assert_eq!(r.code, StatusCode::BAD_REQUEST);
    app.fermer().await;
}
