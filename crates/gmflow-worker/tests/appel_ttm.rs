//! Appel à facture de TTM Environnement reçu par mail : reconnu par son titre, lu avec son propre
//! schéma, rangé dans les appels TTM ; jamais traité comme une facture (ni fournisseur créé, ni
//! contrôles de dépôt, ni dépôt Dext/Yooz). Le même appel reçu deux fois ne donne qu'une fiche.

mod commun;

use commun::{Banc, WorkersTest, lire_tout, mail};
use gmflow_core::fixtures;
use gmflow_core::parametre;
use serde_json::{Value, json};

/// Faux Claude : rend toujours la lecture de l'appel modèle (07-26110119).
fn faux_claude() -> (gmflow_core::claude::DossierTemp, String) {
    let dossier = gmflow_core::claude::DossierTemp::creer("faux-claude-appel-ttm").unwrap();
    let sortie = json!({
        "numero": "07-26110119", "date": "2026-11-30", "compte": "401FRODIS",
        "periode_debut": null, "periode_fin": null, "conditions": "Virement à 45 jours fin de mois",
        "lignes": [{"date": "2026-11-17", "matiere": "CARTON", "quantite": 3.52, "unite": "T",
                    "prix_tonne": 38.0, "montant_ht": 133.76}],
        "montant_ht": 133.76, "montant_tva": 0, "montant_ttc": 133.76,
        "emetteur": {"nom": "TTM Environnement 54", "adresse": "297, Chemin de l'Ecluse\n54670 CUSTINES",
                     "tva": "FR16451274815", "siret": "45127481500013"},
        "destinataire": {"nom": "FROUARD DISTRIBUTION", "tva": "FR28478693518"}
    });
    let r =
        json!({ "type": "result", "is_error": false, "result": "", "structured_output": sortie });
    let reponse = dossier.0.join("reponse.json");
    std::fs::write(&reponse, r.to_string()).unwrap();
    let chemin = dossier.0.join("claude");
    std::fs::write(&chemin, format!("#!/bin/sh\ncat '{}'\n", reponse.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&chemin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = chemin.display().to_string();
    (dossier, bin)
}

fn pdf_appel() -> Vec<u8> {
    fixtures::pdf_texte(&[
        "APPEL DE FACTURE",
        "COMPTE FOURNIS NUMERO PIECE DATE",
        "401FRODIS 07-26110119 30/11/2026",
        "TTM Environnement 54 297, Chemin de l'Ecluse 54670 CUSTINES N° TVA: FR16451274815",
        "FROUARD DISTRIBUTION FRODIS - FOIRFOUILLE N° TVA : FR28478693518",
        "17/11/2026 CARTON 3,520 T 0,00 38,000 133,76",
        "Net à facturer (EUR) 133,76 Virement à 45 jours fin de mois",
    ])
}

#[tokio::test]
async fn appel_lu_range_et_jamais_traite_comme_une_facture() {
    let (_faux, bin) = faux_claude();
    let mut b = Banc::new().await;
    let mut config = (*b.ctx.config).clone();
    config.claude_bin = bin;
    b.ctx.config = std::sync::Arc::new(config);
    let societe: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, emettrice) values ('FROUARD DISTRIBUTION', '47869351800050', 'FR28478693518', true) returning id",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    parametre::enregistrer_jeton_claude(b.pool(), &b.ctx.chiffreur, "sk-ant-oat01-test_appel")
        .await
        .unwrap();
    let pdf = pdf_appel();
    let m1 = mail(
        &b,
        societe,
        &fixtures::eml(
            "appel1@test",
            "Appel de facture 07-26110119",
            &[("AA-07-26110119.pdf", "application/pdf", &pdf)],
            false,
        ),
    )
    .await;
    // Le même appel renvoyé par TTM avec une page de plus : autre fichier, même n° de pièce.
    let pdf2 = fixtures::pdf_texte(&[
        "APPEL DE FACTURE",
        "COMPTE FOURNIS NUMERO PIECE DATE",
        "401FRODIS 07-26110119 30/11/2026",
        "FROUARD DISTRIBUTION FRODIS N° TVA : FR28478693518",
        "17/11/2026 CARTON 3,520 T 38,000 133,76",
        "Rappel",
    ]);
    let m2 = mail(
        &b,
        societe,
        &fixtures::eml(
            "appel2@test",
            "Appel de facture 07-26110119 (rappel)",
            &[("appel.pdf", "application/pdf", &pdf2)],
            false,
        ),
    )
    .await;
    let w = WorkersTest::demarrer(b.ctx.clone());
    lire_tout(&b, &[m1, m2]).await;
    w.arreter();

    type DocLu = (i64, String, Option<String>, Option<i64>, Option<String>);
    let docs: Vec<DocLu> =
        sqlx::query_as("select id, etat, type, societe_id, numero from document order by id")
            .fetch_all(b.pool())
            .await
            .unwrap();
    assert_eq!(docs.len(), 2);

    for d in &docs {
        assert_eq!(d.1, "ignore", "{docs:?}");
        assert_eq!(d.2.as_deref(), Some("appel_facture"));
        // Société reconnue par le n° de TVA imprimé.
        assert_eq!(d.3, Some(societe));
        assert_eq!(d.4.as_deref(), Some("07-26110119"));
    }
    let appels: Vec<(String, Option<i64>, String, Option<String>)> =
        sqlx::query_as("select numero, societe_id, source, pdf_chemin from appel_ttm")
            .fetch_all(b.pool())
            .await
            .unwrap();
    assert_eq!(
        appels.len(),
        1,
        "un seul appel pour deux mails : {appels:?}"
    );
    assert_eq!(appels[0].1, Some(societe));
    assert_eq!(appels[0].2, "mail");
    let chemin = appels[0].3.clone().expect("copie du PDF gardée");
    assert!(b.ctx.config.fichiers.join(chemin).exists());
    let lignes: Vec<(String, Option<gmflow_core::montant::Decimal>)> =
        sqlx::query_as("select matiere, quantite from appel_ttm_ligne")
            .fetch_all(b.pool())
            .await
            .unwrap();
    assert_eq!(lignes.len(), 1);
    assert_eq!(lignes[0].0, "CARTON");
    // Aucune trace d'une facture reçue : ni fournisseur, ni dépôt, ni lien de rapprochement.
    for (requete, attendu) in [
        ("select count(*) from fournisseur", 0),
        ("select count(*) from envoi_depot", 0),
        ("select count(*) from rapprochement", 0),
        (
            "select count(*) from document where statut_depot is not null",
            0,
        ),
    ] {
        let n: i64 = sqlx::query_scalar(requete)
            .fetch_one(b.pool())
            .await
            .unwrap();
        assert_eq!(n, attendu, "{requete}");
    }
    // Le second document dit que l'appel était déjà connu.
    let messages: Vec<Option<String>> =
        sqlx::query_scalar("select message from document order by id")
            .fetch_all(b.pool())
            .await
            .unwrap();
    // Les deux lectures vont en parallèle : l'ordre dépend de la course, pas le résultat.
    let a_range = messages
        .iter()
        .flatten()
        .filter(|m| m.contains("rangé dans"))
        .count();
    let deja = messages
        .iter()
        .flatten()
        .filter(|m| m.contains("déjà enregistré"))
        .count();
    assert_eq!((a_range, deja), (1, 1), "{messages:?}");
    let _: Value = json!(null);
}
