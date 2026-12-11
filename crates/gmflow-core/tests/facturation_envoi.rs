//! Envoi des factures émises : modèles de message, demandes (une par canal, jamais deux fois sans
//! « renvoyer »), relance, envois interrompus, paiement.

use gmflow_core::facturation::base::{self, EntreeFacture, EntreeLigne, ErreurFacturation};
use gmflow_core::facturation::envoi::{
    self, Canaux, ErreurEnvoi, Surcharge, Variables, controler_modele, rendre,
};
use gmflow_core::facturation::numero;
use gmflow_core::montant::dec;
use gmflow_core::test_utils::{BaseTest, dossier_fichiers};
use time::macros::date;

fn variables() -> Variables {
    Variables {
        numero: "FA2612-0002".into(),
        mois: "novembre 2026".into(),
        montant: "5 742,44 €".into(),
        client: "NANCY DIFFUSION".into(),
        societe: "MS CONSULTANTS".into(),
        date: "01/12/2026".into(),
        echeance: "31/12/2026".into(),
        genre: "facture",
    }
}

#[test]
fn modele_remplace_les_variables_et_refuse_les_fautes_de_frappe() {
    let v = variables();
    assert_eq!(
        rendre("RTMP {mois} - {numero} ({montant})", &v).unwrap(),
        "RTMP novembre 2026 - FA2612-0002 (5 742,44 €)"
    );
    // Accolades qui ne sont pas une variable : laissées telles quelles.
    assert_eq!(
        rendre("{ } {1} {Numero} fin{", &v).unwrap(),
        "{ } {1} {Numero} fin{"
    );
    let e = rendre("Facture {numro}", &v).unwrap_err();
    assert!(e.contains("{numro}") && e.contains("{numero}"), "{e}");
    assert!(controler_modele("{client} {type}").is_ok());
    assert!(controler_modele("{inconnu}").is_err());
}

#[test]
fn mail_avec_copie_et_pdf_joint() {
    let c = envoi::construire(
        "factures@frouard.test",
        Some("FROUARD DISTRIBUTION"),
        &["compta@ttm.test".into(), "autre@ttm.test".into()],
        &["moi@frouard.test".into()],
        "Facture FA2612-0054\nInjection: oui",
        "Bonjour",
        Some(("FA2612-0054.pdf", b"%PDF-1.7 test".to_vec())),
        &[],
    )
    .unwrap();
    let brut = String::from_utf8_lossy(&c.brut).into_owned();
    assert!(
        brut.contains("To: compta@ttm.test, autre@ttm.test"),
        "{brut}"
    );
    assert!(brut.contains("Cc: moi@frouard.test"));
    assert!(brut.contains("FA2612-0054.pdf"));
    assert!(brut.contains("application/pdf"));
    // Un saut de ligne dans l'objet ne crée pas d'en-tête.
    assert!(!brut.contains("\r\nInjection:"));
    assert!(c.message_id.starts_with('<') && c.message_id.contains("@frouard.test"));
    assert!(envoi::construire("a@b.test", None, &[], &[], "x", "y", None, &[]).is_err());
}

struct Monde {
    base: BaseTest,
    racine: gmflow_core::claude::DossierTemp,
    user: i64,
    societe: i64,
    client: i64,
}

async fn monde() -> Monde {
    let base = BaseTest::nouvelle().await;
    let user: i64 = sqlx::query_scalar(
        "insert into utilisateur (identifiant, hash_mdp, role) values ('admin', 'x', 'admin') returning id",
    )
    .fetch_one(&base.pool)
    .await
    .unwrap();
    let societe: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice, adresse_depot, outil_depot)
         values ('FROUARD DISTRIBUTION', '47869351800050', 'FR28478693518', '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard',
                 true, 'ventes@dext.test', 'dext') returning id",
    )
    .fetch_one(&base.pool)
    .await
    .unwrap();
    numero::regler_dernier(&base.pool, societe, 2026, 53)
        .await
        .unwrap();
    let client: i64 = sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, siret, tva, courriels, copie)
         values ('TTM ENVIRONNEMENT', '297, chemin de l''écluse' || chr(10) || '54670 Custines', '45127481500013',
                 'FR16451274815', '{compta@ttm.test}', '{moi@frouard.test}') returning id",
    )
    .fetch_one(&base.pool)
    .await
    .unwrap();
    Monde {
        base,
        racine: dossier_fichiers(),
        user,
        societe,
        client,
    }
}

impl Monde {
    /// Boîte de la société avec SMTP, comme `Administration > Boîtes`.
    async fn boite(&self, smtp: bool) -> i64 {
        sqlx::query_scalar(
            "insert into boite_mail (societe_id, libelle, serveur, identifiant, mot_de_passe_chiffre, active,
                 smtp_serveur, smtp_port, smtp_securite, dossier_envoyes)
             values ($1, 'Factures', 'imap.test', 'factures@frouard.test', '\\x00', true,
                 case when $2 then 'smtp.test' end, case when $2 then 587 end,
                 case when $2 then 'starttls' end, 'Sent') returning id",
        )
        .bind(self.societe)
        .bind(smtp)
        .fetch_one(&self.base.pool)
        .await
        .unwrap()
    }

    async fn emise(&self) -> i64 {
        let id = base::creer_brouillon(
            &self.base.pool,
            self.user,
            EntreeFacture {
                societe_id: self.societe,
                client_id: self.client,
                nature: Some("rachat".into()),
                categorie: None,
                date_facture: date!(2026 - 12 - 01),
                date_echeance: None,
                conditions: None,
                periode_debut: Some(date!(2026 - 11 - 01)),
                periode_fin: Some(date!(2026 - 11 - 30)),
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
        base::emettre(&self.base.pool, &self.racine.0, self.user, id)
            .await
            .unwrap();
        id
    }
}

fn client_seul() -> Canaux {
    Canaux {
        client: true,
        ..Canaux::default()
    }
}

#[tokio::test]
async fn demande_d_envoi_au_client_avec_modele_et_garde_fous() {
    let m = monde().await;
    let pool = &m.base.pool;
    let f = m.emise().await;

    // Sans boîte avec SMTP : refus clair, rien n'est écrit.
    let r = envoi::demander(pool, m.user, f, client_seul(), false, None).await;
    assert!(matches!(r, Err(ErreurEnvoi::SmtpAbsent(_))), "{r:?}");
    m.boite(false).await;
    let r = envoi::demander(pool, m.user, f, client_seul(), false, None).await;
    assert!(matches!(r, Err(ErreurEnvoi::SmtpAbsent(_))), "{r:?}");
    let boite = m.boite(true).await;

    // Un brouillon ne part pas.
    sqlx::query("update client_facture set modele_objet = 'RTMP {mois} - {numero}', modele_corps = 'Montant {montant}' where id = $1")
        .bind(m.client)
        .execute(pool)
        .await
        .unwrap();
    let a = envoi::apercu(pool, f).await.unwrap();
    assert_eq!(a.message.objet, "RTMP novembre 2026 - FA2612-0054");
    assert_eq!(a.message.corps, "Montant 120,00 €");
    assert_eq!(a.message.destinataires, ["compta@ttm.test"]);
    assert_eq!(a.boite.as_ref().unwrap().id, boite);
    assert!(a.blocages.is_empty(), "{:?}", a.blocages);
    assert_eq!(a.depot_vente.as_ref().unwrap().adresse, "ventes@dext.test");
    assert!(a.depot_achat.is_none());

    // Demande : message figé (le modèle du client change ensuite sans effet), un seul envoi.
    let crees = envoi::demander(pool, m.user, f, client_seul(), false, None)
        .await
        .unwrap();
    assert_eq!(crees.len(), 1);
    sqlx::query("update client_facture set modele_objet = 'autre' where id = $1")
        .bind(m.client)
        .execute(pool)
        .await
        .unwrap();
    let (objet, etat, bid): (String, String, i64) =
        sqlx::query_as("select objet, etat, boite_id from envoi_facture where id = $1")
            .bind(crees[0].id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        (objet.as_str(), etat.as_str(), bid),
        ("RTMP novembre 2026 - FA2612-0054", "attente", boite)
    );

    // Deuxième clic : refusé tant qu'il est en attente ou envoyé ; accepté avec « renvoyer ».
    let r = envoi::demander(pool, m.user, f, client_seul(), false, None).await;
    assert!(matches!(r, Err(ErreurEnvoi::DejaEnvoye(_))), "{r:?}");
    envoi::demander(pool, m.user, f, client_seul(), true, None)
        .await
        .unwrap();

    // Message modifié dans la confirmation ; adresse invalide refusée.
    let r = envoi::demander(
        pool,
        m.user,
        f,
        client_seul(),
        true,
        Some(Surcharge {
            destinataires: Some(vec!["pas une adresse".into()]),
            ..Surcharge::default()
        }),
    )
    .await;
    assert!(
        matches!(
            r,
            Err(ErreurEnvoi::Facturation(ErreurFacturation::Donnees(_)))
        ),
        "{r:?}"
    );
    let ok = envoi::demander(
        pool,
        m.user,
        f,
        client_seul(),
        true,
        Some(Surcharge {
            destinataires: Some(vec!["a@ttm.test".into(), "b@ttm.test".into()]),
            objet: Some("Sur mesure".into()),
            ..Surcharge::default()
        }),
    )
    .await
    .unwrap();
    let (a_qui, objet): (Vec<String>, String) =
        sqlx::query_as("select destinataires, objet from envoi_facture where id = $1")
            .bind(ok[0].id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((a_qui.len(), objet.as_str()), (2, "Sur mesure"));

    // Rien de coché : refus. Journal de la facture : une ligne par demande.
    assert!(
        envoi::demander(pool, m.user, f, Canaux::default(), false, None)
            .await
            .is_err()
    );
    let n: i64 = sqlx::query_scalar(
        "select count(*) from facture_emise_journal where facture_id = $1 and action = 'facture_envoi_demande'",
    )
    .bind(f)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(n, 3);
    m.base.fermer().await;
}

#[tokio::test]
async fn depots_dext_vente_et_achat() {
    let m = monde().await;
    let pool = &m.base.pool;
    let f = m.emise().await;
    let vente = Canaux {
        depot_vente: true,
        ..Canaux::default()
    };
    let achat = Canaux {
        depot_achat: true,
        ..Canaux::default()
    };
    // Le client n'est pas une de nos sociétés : pas d'achat.
    let r = envoi::demander(pool, m.user, f, achat, false, None).await;
    assert!(matches!(r, Err(ErreurEnvoi::SansAdresse(_))), "{r:?}");
    // Vente : adresse de l'émetteur copiée sur la demande.
    let v = envoi::demander(pool, m.user, f, vente, false, None)
        .await
        .unwrap();
    let (adresse, outil): (String, String) =
        sqlx::query_as("select adresse_depot, outil_depot from envoi_facture where id = $1")
            .bind(v[0].id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        (adresse.as_str(), outil.as_str()),
        ("ventes@dext.test", "dext")
    );
    // Client = société à nous avec son Dext : achat possible (RTMP).
    let holding: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, adresse_depot, outil_depot) values ('NANCY DIFFUSION', 'achats@yooz.test', 'yooz') returning id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("update client_facture set societe_id = $1 where id = $2")
        .bind(holding)
        .bind(m.client)
        .execute(pool)
        .await
        .unwrap();
    let a = envoi::apercu(pool, f).await.unwrap();
    assert_eq!(a.depot_achat.as_ref().unwrap().adresse, "achats@yooz.test");
    assert!(
        !a.depot_achat_propose,
        "proposé d'office pour la nature rtmp seulement"
    );
    let d = envoi::demander(pool, m.user, f, achat, false, None)
        .await
        .unwrap();
    assert_eq!(d[0].canal, "depot_achat");
    m.base.fermer().await;
}

#[tokio::test]
async fn relance_interruption_et_paiement() {
    let m = monde().await;
    let pool = &m.base.pool;
    m.boite(true).await;
    let f = m.emise().await;
    let id = envoi::demander(pool, m.user, f, client_seul(), false, None)
        .await
        .unwrap()[0]
        .id;
    // Un envoi en attente ne se relance pas.
    assert!(envoi::relancer(pool, m.user, id).await.is_err());

    // Réservation unique : la deuxième tâche ne trouve rien.
    assert!(envoi::reserver(pool, id).await.unwrap().is_some());
    assert!(envoi::reserver(pool, id).await.unwrap().is_none());
    // Interrompu : seulement au bout de 15 minutes, jamais renvoyé seul.
    assert_eq!(envoi::interrompus(pool).await.unwrap(), 0);
    sqlx::query("update envoi_facture set pris_le = now() - interval '20 minutes' where id = $1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(envoi::interrompus(pool).await.unwrap(), 1);
    let (etat, message): (String, String) =
        sqlx::query_as("select etat, message from envoi_facture where id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(etat, "erreur");
    assert!(message.contains("état inconnu"));
    // Relance : repasse à l'attente, message effacé.
    envoi::relancer(pool, m.user, id).await.unwrap();
    let etat: String = sqlx::query_scalar("select etat from envoi_facture where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(etat, "attente");
    // Tâche jamais prise : erreur « non parti », relançable.
    sqlx::query(
        "update envoi_facture set demande_le = now() - interval '20 minutes' where id = $1",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(envoi::interrompus(pool).await.unwrap(), 1);

    // Paiement : montant par défaut = TTC ; date avant la facture ou dans le futur refusée.
    assert!(matches!(
        envoi::marquer_payee(pool, m.user, f, date!(2026 - 11 - 30), None).await,
        Err(ErreurFacturation::Donnees(_))
    ));
    assert!(matches!(
        envoi::marquer_payee(pool, m.user, f, date!(2099 - 01 - 01), None).await,
        Err(ErreurFacturation::Donnees(_))
    ));
    envoi::marquer_payee(pool, m.user, f, date!(2026 - 12 - 05), None)
        .await
        .unwrap();
    let (statut, paye): (String, gmflow_core::montant::Decimal) =
        sqlx::query_as("select statut, montant_paye from facture_emise where id = $1")
            .bind(f)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((statut.as_str(), paye), ("payee", dec!(120.00)));
    // Une facture payée se renvoie encore (copie), mais ne se repaie pas ; le paiement s'annule.
    assert!(matches!(
        envoi::marquer_payee(pool, m.user, f, date!(2026 - 12 - 06), None).await,
        Err(ErreurFacturation::Etat(_))
    ));
    envoi::annuler_paiement(pool, m.user, f).await.unwrap();
    let statut: String = sqlx::query_scalar("select statut from facture_emise where id = $1")
        .bind(f)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(statut, "emise");
    // Le trigger de la base garde la facture figée malgré le suivi.
    let r = sqlx::query("update facture_emise set total_ttc = 1 where id = $1")
        .bind(f)
        .execute(pool)
        .await;
    assert!(r.is_err());
    // Un brouillon ne se paie pas.
    let b = base::creer_brouillon(
        pool,
        m.user,
        EntreeFacture {
            societe_id: m.societe,
            client_id: m.client,
            nature: None,
            categorie: None,
            date_facture: date!(2026 - 12 - 02),
            date_echeance: None,
            conditions: None,
            periode_debut: None,
            periode_fin: None,
            autoliquidation: false,
            mentions: None,
            lignes: vec![],
        },
    )
    .await
    .unwrap();
    assert!(
        envoi::marquer_payee(pool, m.user, b, date!(2026 - 12 - 05), None)
            .await
            .is_err()
    );
    assert!(
        envoi::demander(pool, m.user, b, client_seul(), false, None)
            .await
            .is_err()
    );
    m.base.fermer().await;
}

#[test]
fn mail_de_rachat_avec_l_appel_en_piece_jointe() {
    let c = envoi::construire(
        "factures@frouard.test",
        None,
        &["compta@ttm.test".into()],
        &[],
        "Facture FA2612-0054",
        "Bonjour",
        Some(("FA2612-0054.pdf", b"%PDF-1.7 facture".to_vec())),
        &[(
            "Appel TTM 07-26110119.pdf".into(),
            b"%PDF-1.7 appel".to_vec(),
        )],
    )
    .unwrap();
    let brut = String::from_utf8_lossy(&c.brut).into_owned();
    assert_eq!(
        brut.matches("Content-Disposition: attachment").count(),
        2,
        "{brut}"
    );
    assert!(brut.contains("FA2612-0054.pdf"));
    assert!(brut.contains("Appel TTM 07-26110119.pdf"));
}
