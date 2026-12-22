//! Relances de paiement : la facture échue jointe à une relance est écartée et son mail passe
//! dans « À répondre » ; une facture seulement envoyée en retard reste à contrôler.

mod commun;

use commun::{Banc, WorkersTest, lire_tout, mail};
use gmflow_core::fixtures::{self, SIRET_A};
use gmflow_core::parametre;
use gmflow_worker::relances::{self, Verdict};
use serde_json::json;

/// Le banc avec un faux Claude qui répond toujours `relance`, et journalise ses appels.
async fn banc(relance: bool) -> (Banc, gmflow_core::claude::DossierTemp) {
    let dossier = gmflow_core::claude::DossierTemp::creer("faux-claude-relance").unwrap();
    let reponse = json!({ "type": "result", "is_error": false, "result": "",
        "structured_output": { "relance": relance, "raison": "réclame le règlement" } });
    let chemin = dossier.0.join("claude");
    std::fs::write(
        &chemin,
        format!(
            "#!/bin/sh\necho appel >> '{}'\ncat <<'FIN'\n{reponse}\nFIN\n",
            dossier.0.join("journal").display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&chemin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut b = Banc::new().await;
    let mut config = (*b.ctx.config).clone();
    config.claude_bin = chemin.display().to_string();
    b.ctx.config = std::sync::Arc::new(config);
    (b, dossier)
}

fn appels(d: &gmflow_core::claude::DossierTemp) -> usize {
    std::fs::read_to_string(d.0.join("journal")).map_or(0, |s| s.lines().count())
}

async fn jeton(b: &Banc) {
    parametre::enregistrer_jeton_claude(b.pool(), &b.ctx.chiffreur, "sk-ant-oat01-test_relance")
        .await
        .unwrap();
}

/// Facture XML du 1er septembre 2026, échue le 1er octobre ; les mails du banc sont du 12 novembre.
fn facture_echue(numero: &str) -> Vec<u8> {
    fixtures::xml_cii_du(numero, SIRET_A, false, "20260901")
        .replace(
            "<ram:SpecifiedTradeSettlementHeaderMonetarySummation>",
            "<ram:SpecifiedTradePaymentTerms><ram:DueDateDateTime><udt:DateTimeString format=\"102\">20261001</udt:DateTimeString></ram:DueDateDateTime></ram:SpecifiedTradePaymentTerms><ram:SpecifiedTradeSettlementHeaderMonetarySummation>",
        )
        .into_bytes()
}

async fn societe(b: &Banc) -> i64 {
    sqlx::query_scalar(
        "insert into societe (raison_sociale, siret) values ('Magasin A', $1) returning id",
    )
    .bind(SIRET_A)
    .fetch_one(b.pool())
    .await
    .unwrap()
}

/// Reçoit et lit un mail avec une facture échue ; rend le mail et la pièce.
async fn recevoir(b: &Banc, s: i64, id: &str, objet: &str, facture: &[u8]) -> (i64, i64) {
    let m = mail(
        b,
        s,
        &fixtures::eml(id, objet, &[("f.xml", "application/xml", facture)], false),
    )
    .await;
    let w = WorkersTest::demarrer(b.ctx.clone());
    lire_tout(b, &[m]).await;
    w.arreter();
    let d = sqlx::query_scalar("select id from document where mail_id = $1")
        .bind(m)
        .fetch_one(b.pool())
        .await
        .unwrap();
    (m, d)
}

async fn piece(b: &Banc, id: i64) -> (String, Option<String>, Option<String>) {
    sqlx::query_as("select etat, statut_depot, ecartement->>'motif' from document where id = $1")
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap()
}

async fn courrier(b: &Banc, id: i64) -> (Option<String>, Option<String>, Option<String>) {
    sqlx::query_as("select statut_reponse, priorite, resume from mail where id = $1")
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap()
}

#[tokio::test]
async fn facture_jointe_a_une_relance_ecartee_et_mail_a_repondre() {
    let (b, claude) = banc(false).await;
    let s = societe(&b).await;
    let (m, d) = recevoir(
        &b,
        s,
        "r1@test",
        "Relance de paiement",
        &facture_echue("F-1"),
    )
    .await;
    assert_eq!(
        piece(&b, d).await,
        ("ignore".into(), None, Some("relance".into()))
    );
    let (statut, priorite, resume) = courrier(&b, m).await;
    assert_eq!(statut.as_deref(), Some("a_repondre"));
    assert_eq!(priorite.as_deref(), Some("haute"));
    let resume = resume.unwrap();
    assert!(
        resume.contains("F-1") && resume.contains("échue le 01/10/2026"),
        "{resume}"
    );
    assert!(resume.contains("jamais reçue"), "{resume}");
    assert_eq!(appels(&claude), 0, "l'objet suffit");

    // Un tri qui finit après ne sort pas le mail de « À répondre ».
    gmflow_worker::tri::appliquer(b.pool(), m, "document_seul", "claude", None, None, None)
        .await
        .unwrap();
    assert_eq!(courrier(&b, m).await.0.as_deref(), Some("a_repondre"));

    // Le même fichier renvoyé dans un mail ordinaire (« voici la facture ») se juge à part.
    jeton(&b).await;
    let (m2, d2) = recevoir(&b, s, "r2@test", "Votre facture", &facture_echue("F-1")).await;
    assert_eq!(piece(&b, d2).await.0, "lu");
    assert_eq!(courrier(&b, m2).await.0, None);
    assert_eq!(appels(&claude), 1);
    b.fermer().await;
}

#[tokio::test]
async fn echeance_passee_sans_signe_claude_tranche() {
    for relance in [true, false] {
        let (b, claude) = banc(relance).await;
        jeton(&b).await;
        let s = societe(&b).await;
        let (m, d) = recevoir(&b, s, "c1@test", "Votre facture", &facture_echue("F-2")).await;
        assert_eq!(appels(&claude), 1);
        let (etat, _, motif) = piece(&b, d).await;
        let statut = courrier(&b, m).await.0;
        if relance {
            assert_eq!(
                (etat.as_str(), motif.as_deref()),
                ("ignore", Some("relance"))
            );
            assert_eq!(statut.as_deref(), Some("a_repondre"));
        } else {
            assert_eq!((etat.as_str(), motif), ("lu", None));
            assert_eq!(statut, None);
            // La question n'est pas reposée.
            assert_eq!(relances::reprendre(&b.ctx).await.unwrap(), (0, 0));
            assert_eq!(appels(&claude), 1);
        }
        b.fermer().await;
    }
}

#[tokio::test]
async fn claude_absent_la_facture_attend_puis_est_reprise() {
    let (b, _claude) = banc(true).await;
    let s = societe(&b).await;
    sqlx::query("update societe set depot_auto = true")
        .execute(b.pool())
        .await
        .unwrap();
    let (m, d) = recevoir(&b, s, "a1@test", "Votre facture", &facture_echue("F-3")).await;
    assert_eq!(piece(&b, d).await.0, "lu");
    assert_eq!(
        b.compter("select count(*) from document where relance ? 'attente'")
            .await,
        1
    );
    jeton(&b).await;
    assert_eq!(relances::reprendre(&b.ctx).await.unwrap().0, 1);
    assert_eq!(piece(&b, d).await.2.as_deref(), Some("relance"));
    assert_eq!(courrier(&b, m).await.0.as_deref(), Some("a_repondre"));
    b.fermer().await;
}

#[tokio::test]
async fn pieces_deja_lues_reprises_sauf_decision_humaine() {
    let (b, _claude) = banc(false).await;
    let s = societe(&b).await;
    let (m, d) = recevoir(
        &b,
        s,
        "p1@test",
        "Retard de paiement",
        &facture_echue("F-4"),
    )
    .await;
    // Comme avant la 0.27.0 : à contrôler, mail classé par une règle.
    sqlx::query("update document set etat = 'lu', statut_depot = 'pret', verifie_le = null, ecartement = null, relance = null")
        .execute(b.pool())
        .await
        .unwrap();
    sqlx::query("update mail set categorie = 'document_seul', categorie_par = 'regle', statut_reponse = null, date_mail = now()")
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(relances::reprendre(&b.ctx).await.unwrap().0, 1);
    assert_eq!(piece(&b, d).await.0, "ignore");
    assert_eq!(courrier(&b, m).await.0.as_deref(), Some("a_repondre"));
    // Classé sans suite : il ne revient pas.
    sqlx::query("update mail set statut_reponse = 'sans_suite'")
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(relances::reprendre(&b.ctx).await.unwrap(), (0, 0));
    assert_eq!(courrier(&b, m).await.0.as_deref(), Some("sans_suite"));
    // Remise à contrôler à la main : plus jamais écartée.
    sqlx::query("update document set etat = 'lu', statut_depot = 'pret', verifie_le = null, ecartement = null, relance = $1")
        .bind(gmflow_core::relances::conclusion(false, "humain", "remise à contrôler"))
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(
        relances::verifier(&b.ctx, d).await.unwrap(),
        Verdict::Facture
    );
    assert_eq!(piece(&b, d).await.0, "lu");
    b.fermer().await;
}

#[tokio::test]
async fn lettre_de_relance_seule_ou_avec_sa_facture() {
    let (b, claude) = banc(false).await;
    let s = societe(&b).await;
    // Facture lue avant la lettre du même mail : gardée faute de signe, puis revue.
    let (m, d) = recevoir(&b, s, "l1@test", "Votre compte", &facture_echue("F-5")).await;
    assert_eq!(piece(&b, d).await.0, "lu");
    sqlx::query("insert into piece_jointe (mail_id, rang, nom, type_mime, taille, sha256) values ($1, 9, 'l.pdf', 'application/pdf', 1, '\\x01')")
        .bind(m)
        .execute(b.pool())
        .await
        .unwrap();
    sqlx::query("insert into document (mail_id, piece_jointe_id, sha256, etat, type) select mail_id, id, sha256, 'ignore', 'relance' from piece_jointe where nom = 'l.pdf'")
        .execute(b.pool())
        .await
        .unwrap();
    relances::apres_lettre(&b.ctx, m).await.unwrap();
    assert_eq!(piece(&b, d).await.2.as_deref(), Some("relance"));
    assert_eq!(courrier(&b, m).await.0.as_deref(), Some("a_repondre"));
    assert_eq!(appels(&claude), 0);
    b.fermer().await;
}
