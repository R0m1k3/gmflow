//! Envoi d'une facture émise de bout en bout : mail au client depuis la boîte de l'émetteur (PDF
//! joint, copie dans les envoyés, statut « envoyée »), échec puis relance, dépôt Dext, essai.

mod commun;

use std::time::Duration;

use commun::{Banc, WorkersTest, attendre};
use gmflow_core::expedition;
use gmflow_core::facturation::base::{self, EntreeFacture, EntreeLigne};
use gmflow_core::facturation::envoi::{self, Canaux};
use gmflow_core::facturation::numero;
use gmflow_core::file::{self, TacheEnvoi};
use gmflow_core::montant::dec;
use gmflow_core::parametre;
use gmflow_core::test_utils::{self, SmtpTest};
use time::macros::date;

struct Cas {
    b: Banc,
    smtp: SmtpTest,
    user: i64,
    facture: i64,
    envoyes: String,
}

async fn cas() -> Cas {
    let b = Banc::new().await;
    let smtp = SmtpTest::demarrer().await;
    let envoyes = test_utils::dossier_unique();
    test_utils::creer_dossier("a@test.local", &envoyes).await;
    let user: i64 = sqlx::query_scalar(
        "insert into utilisateur (identifiant, hash_mdp, role) values ('admin', 'x', 'admin') returning id",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    let societe: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice, adresse_depot, outil_depot)
         values ('FROUARD DISTRIBUTION', '47869351800050', 'FR28478693518',
                 '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard', true, 'ventes@dext.test', 'dext')
         returning id",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    numero::regler_dernier(b.pool(), societe, 2026, 53)
        .await
        .unwrap();
    let boite = b.boite_ok(societe, "a@test.local", &["INBOX"]).await;
    sqlx::query(
        "update boite_mail set smtp_serveur = '127.0.0.1', smtp_port = $2, smtp_securite = 'clair',
            dossier_envoyes = $3 where id = $1",
    )
    .bind(boite)
    .bind(i32::from(smtp.port))
    .bind(&envoyes)
    .execute(b.pool())
    .await
    .unwrap();
    parametre::ecrire(
        b.pool(),
        expedition::CLE,
        &serde_json::to_value(smtp.expedition()).unwrap(),
    )
    .await
    .unwrap();
    let client: i64 = sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, siret, tva, courriels, copie)
         values ('TTM ENVIRONNEMENT', '297, chemin' || chr(10) || '54670 Custines', '45127481500013',
                 'FR16451274815', '{compta@ttm.test}', '{moi@frouard.test}') returning id",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    let id = base::creer_brouillon(
        b.pool(),
        user,
        EntreeFacture {
            societe_id: societe,
            client_id: client,
            nature: Some("rachat".into()),
            categorie: None,
            date_facture: date!(2026 - 12 - 01),
            date_echeance: None,
            conditions: None,
            periode_debut: None,
            periode_fin: None,
            autoliquidation: false,
            mentions: None,
            lignes: vec![EntreeLigne {
                designation: "Carton".into(),
                detail: None,
                quantite: dec!(1),
                unite: None,
                prix_unitaire_ht: dec!(100),
                taux_tva: dec!(20),
            }],
        },
    )
    .await
    .unwrap();
    base::emettre(b.pool(), &b.ctx.config.fichiers, user, id)
        .await
        .unwrap();
    Cas {
        b,
        smtp,
        user,
        facture: id,
        envoyes,
    }
}

impl Cas {
    async fn demander(&self, canaux: Canaux) -> Vec<i64> {
        let v = envoi::demander(self.b.pool(), self.user, self.facture, canaux, true, None)
            .await
            .unwrap();
        for e in &v {
            file::pousser_envoi(
                self.b.pool(),
                TacheEnvoi::EnvoyerFacture {
                    envoi_id: e.id,
                    auteur_id: Some(self.user),
                },
            )
            .await
            .unwrap();
        }
        v.into_iter().map(|e| e.id).collect()
    }

    async fn attendre_etat(&self, id: i64, etat: &str) {
        let pool = self.b.pool().clone();
        let etat = etat.to_string();
        let ok = attendre(Duration::from_secs(30), || {
            let (pool, etat) = (pool.clone(), etat.clone());
            async move {
                sqlx::query_scalar::<_, String>("select etat from envoi_facture where id = $1")
                    .bind(id)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
                    == etat
            }
        })
        .await;
        assert!(ok, "envoi {id} jamais passé à « {etat} »");
    }

    async fn statut(&self) -> String {
        sqlx::query_scalar("select statut from facture_emise where id = $1")
            .bind(self.facture)
            .fetch_one(self.b.pool())
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn mail_au_client_copie_dans_les_envoyes_puis_echec_et_relance() {
    let c = cas().await;
    let w = WorkersTest::demarrer(c.b.ctx.clone());
    let id = c
        .demander(Canaux {
            client: true,
            ..Canaux::default()
        })
        .await[0];
    c.attendre_etat(id, "envoye").await;
    let recus = c.smtp.recus();
    assert_eq!(recus.len(), 1);
    assert!(recus[0].contains("compta@ttm.test"), "{}", recus[0]);
    assert!(recus[0].contains("moi@frouard.test"));
    assert!(recus[0].contains("Subject: Facture FA2612-0054 - FROUARD DISTRIBUTION"));
    assert!(recus[0].contains("application/pdf") && recus[0].contains("FA2612-0054.pdf"));
    assert_eq!(c.smtp.connexions(), ["a@test.local"]);
    assert_eq!(c.statut().await, "envoyee");
    // Copie dans les envoyés de la boîte, marquée lue.
    let pool = c.b.pool().clone();
    let envoyes = c.envoyes.clone();
    let copie = attendre(Duration::from_secs(10), || {
        let envoyes = envoyes.clone();
        async move { test_utils::drapeaux("a@test.local", &envoyes).await.len() == 1 }
    })
    .await;
    assert!(copie, "copie absente des envoyés");
    let journal: Vec<String> = sqlx::query_scalar(
        "select action from facture_emise_journal where facture_id = $1 order by id",
    )
    .bind(c.facture)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        journal.contains(&"facture_envoyee".to_string()),
        "{journal:?}"
    );

    // Échec SMTP : en erreur avec le message, facture inchangée, jamais renvoyé seul.
    c.smtp
        .refuser
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let id2 = c
        .demander(Canaux {
            client: true,
            ..Canaux::default()
        })
        .await[0];
    c.attendre_etat(id2, "erreur").await;
    let message: String = sqlx::query_scalar("select message from envoi_facture where id = $1")
        .bind(id2)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(message.contains("envoi SMTP"), "{message}");
    assert_eq!(c.smtp.recus().len(), 1);
    // Relance après réparation : part, une seule fois de plus.
    c.smtp
        .refuser
        .store(false, std::sync::atomic::Ordering::SeqCst);
    envoi::relancer(&pool, c.user, id2).await.unwrap();
    file::pousser_envoi(
        &pool,
        TacheEnvoi::EnvoyerFacture {
            envoi_id: id2,
            auteur_id: Some(c.user),
        },
    )
    .await
    .unwrap();
    c.attendre_etat(id2, "envoye").await;
    assert_eq!(c.smtp.recus().len(), 2);
    w.arreter();
    test_utils::supprimer_dossier("a@test.local", &c.envoyes).await;
    c.b.fermer().await;
}

#[tokio::test]
async fn depot_dext_et_essai() {
    let c = cas().await;
    let w = WorkersTest::demarrer(c.b.ctx.clone());
    let id = c
        .demander(Canaux {
            depot_vente: true,
            ..Canaux::default()
        })
        .await[0];
    c.attendre_etat(id, "envoye").await;
    let recus = c.smtp.recus();
    assert_eq!(recus.len(), 1);
    assert!(recus[0].contains("ventes@dext.test"), "{}", recus[0]);
    assert!(recus[0].contains("Facture de vente TTM ENVIRONNEMENT FA2612-0054"));
    assert!(recus[0].contains("FA2612-0054.pdf"));
    // Un dépôt ne change pas le statut (seul le mail au client passe la facture à « envoyée »).
    assert_eq!(c.statut().await, "emise");

    // Essai : à l'adresse donnée, avec le PDF, préfixé ; la facture reste « émise ».
    let essai = envoi::demander_essai(
        c.b.pool(),
        c.user,
        sqlx::query_scalar("select client_id from facture_emise where id = $1")
            .bind(c.facture)
            .fetch_one(c.b.pool())
            .await
            .unwrap(),
        sqlx::query_scalar("select societe_id from facture_emise where id = $1")
            .bind(c.facture)
            .fetch_one(c.b.pool())
            .await
            .unwrap(),
        Some(c.facture),
        "admin@frouard.test",
    )
    .await
    .unwrap();
    file::pousser_envoi(
        c.b.pool(),
        TacheEnvoi::EnvoyerFacture {
            envoi_id: essai,
            auteur_id: Some(c.user),
        },
    )
    .await
    .unwrap();
    c.attendre_etat(essai, "envoye").await;
    let recus = c.smtp.recus();
    assert_eq!(recus.len(), 2);
    assert!(recus[1].contains("admin@frouard.test") && !recus[1].contains("compta@ttm.test"));
    assert!(recus[1].contains("[ESSAI]"));
    assert_eq!(c.statut().await, "emise");
    w.arreter();
    test_utils::supprimer_dossier("a@test.local", &c.envoyes).await;
    c.b.fermer().await;
}

/// Facture de rachat tirée d'un appel TTM : le mail au client et l'essai joignent le PDF d'origine
/// de l'appel en pièce séparée (« Appel TTM n°.pdf »), le dépôt Dext/Yooz la facture seule.
#[tokio::test]
async fn mail_de_rachat_joint_le_pdf_de_l_appel() {
    let c = cas().await;
    let racine = c.b.ctx.config.fichiers.clone();
    std::fs::create_dir_all(racine.join("appels-ttm")).unwrap();
    let pdf = b"%PDF-1.7 appel d'origine".to_vec();
    std::fs::write(racine.join("appels-ttm/test.pdf"), &pdf).unwrap();
    sqlx::query(
        "insert into appel_ttm (numero, societe_id, source, statut, facture_id, pdf_chemin, pdf_sha256)
         select '07-26110119', societe_id, 'mail', 'ouvert', id, 'appels-ttm/test.pdf', encode(sha256($2::bytea), 'hex')
         from facture_emise where id = $1",
    )
    .bind(c.facture)
    .bind(&pdf)
    .execute(c.b.pool())
    .await
    .unwrap();
    let apercu = envoi::apercu(c.b.pool(), c.facture).await.unwrap();
    assert_eq!(apercu.pieces_jointes, ["Appel TTM 07-26110119.pdf"]);
    assert!(apercu.avertissements.is_empty());

    let w = WorkersTest::demarrer(c.b.ctx.clone());
    let ids = c
        .demander(Canaux {
            client: true,
            depot_vente: true,
            ..Canaux::default()
        })
        .await;
    for id in ids {
        c.attendre_etat(id, "envoye").await;
    }
    let recus = c.smtp.recus();
    assert_eq!(recus.len(), 2);
    let client = recus
        .iter()
        .find(|m| m.contains("compta@ttm.test"))
        .unwrap();
    assert_eq!(
        client.matches("Content-Disposition: attachment").count(),
        2,
        "{client}"
    );
    assert!(client.contains("FA2612-0054.pdf") && client.contains("Appel TTM 07-26110119.pdf"));
    let depot = recus
        .iter()
        .find(|m| m.contains("ventes@dext.test"))
        .unwrap();
    assert_eq!(
        depot.matches("Content-Disposition: attachment").count(),
        1,
        "{depot}"
    );
    assert!(!depot.contains("Appel TTM"));
    // Le journal de la facture garde les noms des pièces parties.
    let pieces: serde_json::Value = sqlx::query_scalar(
        "select detail->'pieces' from facture_emise_journal
         where facture_id = $1 and action = 'facture_envoyee'",
    )
    .bind(c.facture)
    .fetch_one(c.b.pool())
    .await
    .unwrap();
    assert_eq!(
        pieces,
        serde_json::json!(["FA2612-0054.pdf", "Appel TTM 07-26110119.pdf"])
    );

    // Essai : mêmes pièces jointes que le vrai message.
    let (client_id, societe_id): (i64, i64) =
        sqlx::query_as("select client_id, societe_id from facture_emise where id = $1")
            .bind(c.facture)
            .fetch_one(c.b.pool())
            .await
            .unwrap();
    let essai = envoi::demander_essai(
        c.b.pool(),
        c.user,
        client_id,
        societe_id,
        Some(c.facture),
        "admin@frouard.test",
    )
    .await
    .unwrap();
    file::pousser_envoi(
        c.b.pool(),
        TacheEnvoi::EnvoyerFacture {
            envoi_id: essai,
            auteur_id: Some(c.user),
        },
    )
    .await
    .unwrap();
    c.attendre_etat(essai, "envoye").await;
    let recus = c.smtp.recus();
    let essai_mail = recus.iter().find(|m| m.contains("[ESSAI]")).unwrap();
    assert!(
        essai_mail.contains("Appel TTM 07-26110119.pdf"),
        "{essai_mail}"
    );

    // Relance d'un envoi en erreur : repart avec l'appel.
    c.smtp
        .refuser
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let id2 = c
        .demander(Canaux {
            client: true,
            ..Canaux::default()
        })
        .await[0];
    c.attendre_etat(id2, "erreur").await;
    c.smtp
        .refuser
        .store(false, std::sync::atomic::Ordering::SeqCst);
    envoi::relancer(c.b.pool(), c.user, id2).await.unwrap();
    file::pousser_envoi(
        c.b.pool(),
        TacheEnvoi::EnvoyerFacture {
            envoi_id: id2,
            auteur_id: Some(c.user),
        },
    )
    .await
    .unwrap();
    c.attendre_etat(id2, "envoye").await;
    let recus = c.smtp.recus();
    assert!(recus.last().unwrap().contains("Appel TTM 07-26110119.pdf"));
    w.arreter();
    test_utils::supprimer_dossier("a@test.local", &c.envoyes).await;
    c.b.fermer().await;
}

/// Rachat saisi à la main (appel sans PDF) : pas de pièce jointe en plus, et l'aperçu le signale.
#[tokio::test]
async fn rachat_sans_pdf_d_appel_le_signale() {
    let c = cas().await;
    let apercu = envoi::apercu(c.b.pool(), c.facture).await.unwrap();
    assert!(apercu.pieces_jointes.is_empty());
    assert_eq!(
        apercu.avertissements.len(),
        1,
        "{:?}",
        apercu.avertissements
    );
    assert!(apercu.avertissements[0].contains("sans appel"));
    test_utils::supprimer_dossier("a@test.local", &c.envoyes).await;
    c.b.fermer().await;
}
