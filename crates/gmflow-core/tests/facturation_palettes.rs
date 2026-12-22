//! Palettes BMB : prix, brouillon d'un enlèvement, quantités relues, émission. Prix fictifs.

use gmflow_core::facturation::base::{self, ErreurFacturation};
use gmflow_core::facturation::numero;
use gmflow_core::facturation::palettes::{self, EntreeEnlevement, EntreeTarifsPalettes};
use gmflow_core::montant::dec;
use gmflow_core::test_utils::{BaseTest, dossier_fichiers};
use sqlx::PgPool;
use time::{Date, Duration};

async fn societe(pool: &PgPool, nom: &str, emettrice: bool) -> i64 {
    sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice)
         values ($1, '47869351800050', 'FR28478693518', '1, rue du Test' || chr(10) || '54000 Nancy', $2)
         returning id",
    )
    .bind(nom)
    .bind(emettrice)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn client(pool: &PgPool, nom: &str) -> i64 {
    sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse)
         values ($1, '2, rue du Test' || chr(10) || '57000 Metz') returning id",
    )
    .bind(nom)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn enlevement(societe_id: i64, jour: Date, europe: i32, perdue: i32) -> EntreeEnlevement {
    EntreeEnlevement {
        societe_id,
        date_enlevement: jour,
        europe,
        perdue,
    }
}

fn refuse(r: Result<i64, ErreurFacturation>, morceau: &str) {
    match r {
        Err(ErreurFacturation::Donnees(m)) => assert!(m.contains(morceau), "{m}"),
        r => panic!("refus « {morceau} » attendu : {r:?}"),
    }
}

#[tokio::test]
async fn enlevement_de_bout_en_bout() {
    let base = BaseTest::nouvelle().await;
    let p = &base.pool;
    let user: i64 = sqlx::query_scalar(
        "insert into utilisateur (identifiant, hash_mdp, role) values ('admin', 'x', 'admin') returning id",
    )
    .fetch_one(p)
    .await
    .unwrap();
    let s = societe(p, "MAGASIN A", true).await;
    let autre = societe(p, "MAGASIN B", true).await;

    // Au départ : ni prix, ni client ; rien n'est inventé.
    let e = palettes::ecran(p, Some(s)).await.unwrap();
    let jour = e.aujourdhui;
    assert!(e.client.is_none() && e.tarifs.europe.is_none() && e.tarifs.perdue.is_none());
    refuse(
        palettes::creer_facture(p, user, enlevement(s, jour, 1, 1)).await,
        "client BMB introuvable",
    );
    // « BMBX » n'est pas BMB.
    client(p, "BMBX Transports").await;
    assert!(palettes::ecran(p, None).await.unwrap().client.is_none());
    let bmb = client(p, "BMB Palette").await;
    refuse(
        palettes::creer_facture(p, user, enlevement(s, jour, 1, 1)).await,
        "prix des palettes",
    );

    // Prix : positifs seulement, tout ou rien.
    let prix = |europe, perdue| EntreeTarifsPalettes { europe, perdue };
    assert!(
        palettes::enregistrer_tarifs(p, user, prix(dec!(4), dec!(0)))
            .await
            .is_err()
    );
    assert!(palettes::tarifs(p).await.unwrap().europe.is_none());
    let t = palettes::enregistrer_tarifs(p, user, prix(dec!(4.25), dec!(1.1)))
        .await
        .unwrap();
    assert_eq!((t.europe, t.perdue), (Some(dec!(4.25)), Some(dec!(1.1))));

    // Saisies refusées.
    refuse(
        palettes::creer_facture(p, user, enlevement(s, jour, 0, 0)).await,
        "au moins une palette",
    );
    refuse(
        palettes::creer_facture(p, user, enlevement(s, jour, -1, 5)).await,
        "nombre de palettes",
    );
    refuse(
        palettes::creer_facture(p, user, enlevement(s, jour + Duration::days(1), 1, 1)).await,
        "futur",
    );

    // Brouillon : une ligne par type, TVA 20 %, livraison, payable à réception, date sur les lignes.
    let veille = jour - Duration::days(1);
    let id = palettes::creer_facture(p, user, enlevement(s, veille, 10, 7))
        .await
        .unwrap();
    let f = base::fiche(p, id).await.unwrap();
    assert_eq!(
        (f.client_id, f.nature.as_str(), f.categorie.as_str()),
        (bmb, "palettes", "livraison")
    );
    assert_eq!((f.date_facture, f.date_echeance), (jour, Some(jour)));
    assert_eq!(f.lignes.len(), 2);
    assert_eq!(f.lignes[0].designation, "PALEURO - Palette Europe");
    assert!(
        f.lignes[1]
            .detail
            .as_deref()
            .unwrap()
            .starts_with("Enlèvement du ")
    );
    // 10 × 4,25 + 7 × 1,10 = 50,20 HT ; TVA 10,04 ; TTC 60,24.
    assert_eq!(
        (f.total_ht, f.total_tva, f.total_ttc),
        (dec!(50.20), dec!(10.04), dec!(60.24))
    );
    assert!(!f.autoliquidation);

    // Un seul type compté : une seule ligne.
    let seul = palettes::creer_facture(p, user, enlevement(autre, jour, 0, 3))
        .await
        .unwrap();
    assert_eq!(base::fiche(p, seul).await.unwrap().lignes.len(), 1);

    // Un nouveau prix ne touche pas le brouillon déjà créé.
    palettes::enregistrer_tarifs(p, user, prix(dec!(5), dec!(2)))
        .await
        .unwrap();
    assert_eq!(base::fiche(p, id).await.unwrap().total_ttc, dec!(60.24));

    // Émission par le chemin commun, puis la liste de la société seule.
    numero::regler_dernier(p, s, jour.year(), 39).await.unwrap();
    let dossier = dossier_fichiers();
    let emise = base::emettre(p, &dossier.0, user, id).await.unwrap();
    assert!(emise.numero.as_deref().unwrap().ends_with("-0040"));
    let e = palettes::ecran(p, Some(s)).await.unwrap();
    assert_eq!(e.factures.len(), 1);
    let l = &e.factures[0];
    assert_eq!((l.europe, l.perdue), (dec!(10), dec!(7)));
    assert_eq!(
        (l.date_enlevement, l.statut.as_str()),
        (Some(veille), "emise")
    );
    assert_eq!(palettes::ecran(p, None).await.unwrap().factures.len(), 2);

    // Les réglages d'envoi des appels TTM ne s'appliquent pas : ni pièce en plus, ni avertissement.
    let a = gmflow_core::facturation::envoi::apercu(p, id)
        .await
        .unwrap();
    assert!(a.pieces_jointes.is_empty() && a.avertissements.is_empty());
    base.fermer().await;
}
