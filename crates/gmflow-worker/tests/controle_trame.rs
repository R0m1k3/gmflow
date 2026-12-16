//! Contrôle de la trame par Claude de bout en bout, avec le faux Claude (`faux-claude.sh`) :
//! prompt (texte de la pièce + CSV de la trame), résultat gardé avec l'empreinte, trame modifiée =
//! contrôle refait, pas de second appel pour une trame inchangée, coût noté, panne reprise.

mod commun;

use commun::{Banc, mail};
use gmflow_core::controle_trame::{self as ct, ResultatClaude};
use gmflow_core::{file, fixtures, parametre, reglages};
use gmflow_worker::controle_trame;

/// BL lu de deux lignes (texte extrait gardé), fournisseur au code BO « R0041 ».
async fn bl(b: &Banc, designation: &str) -> i64 {
    let societe = b.societe("Frouard").await;
    let pdf = fixtures::pdf_texte(&["BL 7", "Total HT 24,00"]);
    let eml = fixtures::eml(
        "ctrl-trame-1@test",
        "BL 7",
        &[("bl.pdf", "application/pdf", &pdf)],
        false,
    );
    mail(b, societe, &eml).await;
    let fournisseur: i64 = sqlx::query_scalar(
        "insert into fournisseur (nom, nom_normalise, statut, code_gestion)
         values ('Revimport', 'revimport', 'valide', 'R0041') returning id",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    let id: i64 = sqlx::query_scalar(
        "insert into document (piece_jointe_id, mail_id, sha256, etat, voie, type, societe_id,
             fournisseur_id, numero, lignes_lues, lu_le, montant_ht, texte)
         select id, mail_id, sha256, 'lu', 'pdf_texte', 'bl', $1, $2, 'BL/7', true, now(), 24,
                'BL 7 REVIMPORT\n73873 SERVIETTES 10 1,50 15,00\n73796 NAPPE 4 2,25 9,00\nTotal HT 24,00'
         from piece_jointe limit 1 returning id",
    )
    .bind(societe)
    .bind(fournisseur)
    .fetch_one(b.pool())
    .await
    .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, montant_ht)
         values ($1, 0, '73873', $2, 10, 1.5, 15), ($1, 1, '73796', 'NAPPE', 4, 2.25, 9)",
    )
    .bind(id)
    .bind(designation)
    .execute(b.pool())
    .await
    .unwrap();
    parametre::enregistrer_jeton_claude(b.pool(), &b.ctx.chiffreur, "sk-ant-oat01-jeton_ct")
        .await
        .unwrap();
    id
}

async fn appels(b: &Banc) -> i64 {
    b.compter("select count(*) from appel_claude where tache = 'controle_trame' and succes")
        .await
}

#[tokio::test]
async fn trame_controlee_une_fois_puis_refaite_quand_elle_change() {
    let b = Banc::new().await;
    let id = bl(&b, "SERVIETTES").await;

    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    let l = ct::lire(b.pool(), id)
        .await
        .unwrap()
        .expect("contrôle gardé");
    assert!(l.erreur.is_none(), "{:?}", l.erreur);
    let r = ResultatClaude::depuis_reponse(l.resultat.as_ref().unwrap()).unwrap();
    assert_eq!(r.lignes_conformes, 2);
    assert!(r.ecarts.is_empty() && !r.grave());
    assert_eq!(l.modele.as_deref(), Some("sonnet"));
    assert_eq!(l.cout_usd, Some(0.0123));
    let (e1, tokens): (Option<String>, Option<i32>) = sqlx::query_as(
        "select empreinte, tokens_entree from controle_trame where document_id = $1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(tokens, Some(4100));
    assert_eq!(appels(&b).await, 1);
    // L'appel est au journal, rattaché à la pièce, avec son coût.
    let (cout, doc): (Option<f64>, Option<i64>) = sqlx::query_as(
        "select cout_usd::float8, document_id from appel_claude where tache = 'controle_trame'",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!((cout, doc), (Some(0.0123), Some(id)));

    // Trame inchangée : pas de second appel.
    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    assert_eq!(appels(&b).await, 1);

    // Une quantité change (relecture, décision…) : l'empreinte change, le contrôle est refait.
    sqlx::query("update ligne_document set quantite = 12 where document_id = $1 and rang = 0")
        .bind(id)
        .execute(b.pool())
        .await
        .unwrap();
    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    assert_eq!(appels(&b).await, 2);
    let e2: Option<String> =
        sqlx::query_scalar("select empreinte from controle_trame where document_id = $1")
            .bind(id)
            .fetch_one(b.pool())
            .await
            .unwrap();
    assert_ne!(e1, e2);

    // « Vérifier de nouveau » : refait même si rien n'a changé.
    controle_trame::executer(&b.ctx, id, true).await.unwrap();
    assert_eq!(appels(&b).await, 3);
    b.fermer().await;
}

#[tokio::test]
async fn ecart_grave_de_claude_garde_et_lisible() {
    let b = Banc::new().await;
    // Le faux Claude rend un écart grave quand le prompt contient « FAUX_ECART ».
    let id = bl(&b, "SERVIETTES FAUX_ECART").await;
    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    let l = ct::lire(b.pool(), id).await.unwrap().unwrap();
    let r = ResultatClaude::depuis_reponse(l.resultat.as_ref().unwrap()).unwrap();
    assert!(r.grave());
    assert_eq!(r.lignes_conformes, 1);
    let e = &r.ecarts()[0];
    assert_eq!(e.colonne.as_deref(), Some("PrixAchat"));
    assert_eq!(e.valeur_imprimee.as_deref(), Some("0.770"));
    b.fermer().await;
}

#[tokio::test]
async fn claude_indisponible_note_l_erreur_puis_reprise() {
    let b = Banc::new().await;
    let id = bl(&b, "SERVIETTES").await;
    // Quota du jour à zéro : le contrôle attend, l'erreur est notée sur la pièce.
    let mut r = reglages::lire(b.pool()).await.unwrap();
    r.quota_lecture_jour = 0;
    reglages::ecrire(b.pool(), &r).await.unwrap();
    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    let l = ct::lire(b.pool(), id).await.unwrap().unwrap();
    assert!(l.empreinte.is_none());
    assert!(
        l.erreur
            .as_deref()
            .is_some_and(|e| e.contains("Limite du jour")),
        "{:?}",
        l.erreur
    );
    assert_eq!(appels(&b).await, 0);

    // La planification ne reprend le contrôle qu'après 10 minutes.
    assert_eq!(controle_trame::reprendre(b.pool()).await.unwrap(), 0);
    sqlx::query("update controle_trame set demande_le = now() - interval '11 minutes'")
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(controle_trame::reprendre(b.pool()).await.unwrap(), 1);
    assert_eq!(controle_trame::reprendre(b.pool()).await.unwrap(), 0);
    let n = b
        .compter("select count(*) from apalis.jobs where job_type = 'claude'")
        .await;
    assert_eq!(n, 1);

    // Humain (« Vérifier de nouveau ») : le quota ne compte pas.
    controle_trame::executer(&b.ctx, id, true).await.unwrap();
    assert_eq!(appels(&b).await, 1);
    let _ = file::FILE_CLAUDE;
    b.fermer().await;
}

#[tokio::test]
async fn pas_de_controle_tant_qu_un_lot_attend_sa_decision() {
    let b = Banc::new().await;
    let id = bl(&b, "BOITE LOT DE 3").await;
    controle_trame::executer(&b.ctx, id, false).await.unwrap();
    assert_eq!(appels(&b).await, 0, "trame pas prête : lot à décider");
    assert!(ct::lire(b.pool(), id).await.unwrap().is_none());
    b.fermer().await;
}

#[tokio::test]
async fn prompt_porte_le_texte_et_la_trame() {
    let b = Banc::new().await;
    let id = bl(&b, "SERVIETTES").await;
    let p = gmflow_core::trame_piece::trame_de_la_piece(b.pool(), id)
        .await
        .unwrap()
        .unwrap();
    assert!(p.trame_prete && p.controle_id == id);
    let prompt = controle_trame::prompt(&p, &[(None, "TEXTE DE LA PIECE 73873".into())], false);
    assert!(
        prompt.contains("BL BL/7 du fournisseur Revimport"),
        "{prompt}"
    );
    assert!(prompt.contains("Total HT lu sur la pièce : 24.00"));
    assert!(prompt.contains("TEXTE DE LA PIECE 73873"));
    assert!(prompt.contains("Trame (2 rangées"));
    assert!(
        prompt.contains("NUMERO LIGNE;Fournisseur;Ref Fournisseur;LIBELLE"),
        "{prompt}"
    );
    assert!(prompt.contains("1;R0041;73873;SERVIETTES;"));
    // Sans texte extrait : le PDF est annoncé.
    let prompt = controle_trame::prompt(&p, &[], true);
    assert!(prompt.contains("document.pdf"));
    b.fermer().await;
}
