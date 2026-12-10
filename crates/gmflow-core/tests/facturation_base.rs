//! Module Facturation en base : numérotation, émission, factures figées, avoirs, PDF relu.

use std::collections::BTreeSet;
use std::path::Path;

use gmflow_core::facturation::base::{
    self, EntreeFacture, EntreeLigne, ErreurFacturation, Filtres,
};
use gmflow_core::facturation::numero;
use gmflow_core::lecture::{pdf as lecture_pdf, xml};
use gmflow_core::montant::{Decimal, dec};
use gmflow_core::test_utils::{BaseTest, dossier_fichiers};
use sqlx::PgPool;
use time::macros::date;

async fn utilisateur(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "insert into utilisateur (identifiant, hash_mdp, role) values ('admin', 'x', 'admin') returning id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Société émettrice complète ; `dernier` règle le compteur de 2026 (suite de Dolibarr).
async fn societe(pool: &PgPool, nom: &str, dernier: Option<i32>) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice, forme_juridique, capital, rcs)
         values ($1, '47869351800050', 'FR28478693518', '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard',
                 true, 'Société par actions simplifiée (SAS)', 50000, 'Nancy 478 693 518')
         returning id",
    )
    .bind(nom)
    .fetch_one(pool)
    .await
    .unwrap();
    if let Some(d) = dernier {
        numero::regler_dernier(pool, id, 2026, d).await.unwrap();
    }
    id
}

async fn client(pool: &PgPool, nom: &str) -> i64 {
    sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, siret, tva)
         values ($1, '297, chemin de l''écluse' || chr(10) || '54670 Custines', '45127481500013', 'FR16451274815')
         returning id",
    )
    .bind(nom)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn entree(societe_id: i64, client_id: i64, date: time::Date, pu: Decimal) -> EntreeFacture {
    EntreeFacture {
        societe_id,
        client_id,
        nature: None,
        categorie: None,
        date_facture: date,
        date_echeance: None,
        conditions: None,
        periode_debut: None,
        periode_fin: None,
        autoliquidation: false,
        mentions: None,
        lignes: vec![EntreeLigne {
            designation: "Prestation".into(),
            detail: Some("Détail\nsur deux lignes".into()),
            quantite: dec!(1),
            unite: None,
            prix_unitaire_ht: pu,
            taux_tva: dec!(20),
        }],
    }
}

struct Monde {
    base: BaseTest,
    racine: gmflow_core::claude::DossierTemp,
    user: i64,
    societe: i64,
    client: i64,
}

async fn monde(dernier: Option<i32>) -> Monde {
    let base = BaseTest::nouvelle().await;
    let user = utilisateur(&base.pool).await;
    let societe = societe(&base.pool, "FROUARD DISTRIBUTION", dernier).await;
    let client = client(&base.pool, "TTM ENVIRONNEMENT").await;
    Monde {
        base,
        racine: dossier_fichiers(),
        user,
        societe,
        client,
    }
}

impl Monde {
    fn racine(&self) -> &Path {
        &self.racine.0
    }
    async fn brouillon(&self, date: time::Date, pu: Decimal) -> i64 {
        base::creer_brouillon(
            &self.base.pool,
            self.user,
            entree(self.societe, self.client, date, pu),
        )
        .await
        .unwrap()
    }
    async fn emettre(&self, id: i64) -> Result<base::Fiche, ErreurFacturation> {
        base::emettre(&self.base.pool, self.racine(), self.user, id).await
    }
}

#[tokio::test]
async fn numeros_sans_trou_ni_doublon_sous_emissions_simultanees() {
    let m = monde(Some(39)).await;
    let mut ids = Vec::new();
    for _ in 0..16 {
        ids.push(m.brouillon(date!(2026 - 12 - 10), dec!(100)).await);
    }
    let mut taches = Vec::new();
    for id in ids {
        let pool = m.base.pool.clone();
        let racine = m.racine().to_path_buf();
        let user = m.user;
        taches.push(tokio::spawn(async move {
            base::emettre(&pool, &racine, user, id).await
        }));
    }
    let mut numeros = BTreeSet::new();
    for t in taches {
        let f = t.await.unwrap().unwrap();
        assert!(numeros.insert(f.numero.clone().unwrap()), "doublon");
    }
    let attendus: BTreeSet<String> = (40..56).map(|n| format!("FA2612-{n:04}")).collect();
    assert_eq!(numeros, attendus);
    m.base.fermer().await;
}

#[tokio::test]
async fn compteur_annuel_et_reprise_du_dernier_numero() {
    let m = monde(Some(39)).await;
    // Le mois est celui de la date de facture ; le rang continue d'un mois à l'autre.
    let a = m.brouillon(date!(2026 - 11 - 30), dec!(10)).await;
    let b = m.brouillon(date!(2026 - 12 - 31), dec!(10)).await;
    let c = m.brouillon(date!(2027 - 01 - 02), dec!(10)).await;
    assert_eq!(m.emettre(a).await.unwrap().numero.unwrap(), "FA2611-0040");
    assert_eq!(m.emettre(b).await.unwrap().numero.unwrap(), "FA2612-0041");
    // Le 1er janvier, le compteur repart à 0001.
    assert_eq!(m.emettre(c).await.unwrap().numero.unwrap(), "FA2701-0001");

    // Reprise : on ne peut pas redescendre sous ce que GMFlow a déjà émis...
    let r = numero::regler_dernier(&m.base.pool, m.societe, 2026, 40).await;
    assert!(matches!(r, Err(ErreurFacturation::Donnees(_))), "{r:?}");
    // ... mais on peut monter, et la suite repart de là.
    numero::regler_dernier(&m.base.pool, m.societe, 2026, 60)
        .await
        .unwrap();
    let d = m.brouillon(date!(2026 - 12 - 31), dec!(10)).await;
    assert_eq!(m.emettre(d).await.unwrap().numero.unwrap(), "FA2612-0061");
    m.base.fermer().await;
}

#[tokio::test]
async fn societes_a_suites_separees_et_compteur_obligatoire() {
    let m = monde(None).await;
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(10)).await;
    // Sans dernier numéro réglé, pas d'émission (la suite recouperait celle de Dolibarr).
    assert!(matches!(
        m.emettre(id).await,
        Err(ErreurFacturation::CompteurAbsent)
    ));
    let autre = societe(&m.base.pool, "NANCY DIFFUSION", Some(0)).await;
    numero::regler_dernier(&m.base.pool, m.societe, 2026, 53)
        .await
        .unwrap();
    assert_eq!(m.emettre(id).await.unwrap().numero.unwrap(), "FA2612-0054");
    let f2 = base::creer_brouillon(
        &m.base.pool,
        m.user,
        entree(autre, m.client, date!(2026 - 12 - 01), dec!(10)),
    )
    .await
    .unwrap();
    assert_eq!(m.emettre(f2).await.unwrap().numero.unwrap(), "FA2612-0001");
    m.base.fermer().await;
}

#[tokio::test]
async fn arrondis_rtmp_de_novembre_et_pdf_relu() {
    let m = monde(Some(2)).await;
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(4785.37)).await;
    let brouillon = base::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(brouillon.total_ttc, dec!(5742.44));
    assert!(brouillon.numero.is_none() && brouillon.modifiable);
    // Aperçu d'un brouillon : PDF sans XML.
    let (apercu, _) = base::pdf_de(&m.base.pool, m.racine(), id).await.unwrap();
    assert!(lecture_pdf::xml_facturx(&apercu).is_none());

    let f = m.emettre(id).await.unwrap();
    assert_eq!(f.numero.as_deref(), Some("FA2612-0003"));
    assert_eq!(
        (f.total_ht, f.total_tva, f.total_ttc),
        (dec!(4785.37), dec!(957.07), dec!(5742.44))
    );
    assert_eq!(f.statut, "emise");
    assert!(!f.modifiable);
    let (pdf, nom) = base::pdf_de(&m.base.pool, m.racine(), id).await.unwrap();
    assert_eq!(nom, "FA2612-0003.pdf");
    let d = xml::lire(&lecture_pdf::xml_facturx(&pdf).unwrap()).unwrap();
    assert_eq!(d.numero.as_deref(), Some("FA2612-0003"));
    assert_eq!(d.montant_ttc, Some(dec!(5742.44)));
    assert_eq!(d.montant_tva, Some(dec!(957.07)));
    assert_eq!(d.date.as_deref(), Some("2026-12-01"));
    // L'empreinte du fichier est celle de la base ; un fichier modifié est refusé.
    let sha: String = sqlx::query_scalar("select pdf_sha256 from facture_emise where id = $1")
        .bind(id)
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
    assert_eq!(sha.len(), 64);
    std::fs::write(
        m.racine()
            .join("factures")
            .join(m.societe.to_string())
            .join("FA2612-0003.pdf"),
        b"autre",
    )
    .unwrap();
    assert!(base::pdf_de(&m.base.pool, m.racine(), id).await.is_err());
    // Le journal garde la création et l'émission.
    let actions: Vec<String> = base::fiche(&m.base.pool, id)
        .await
        .unwrap()
        .journal
        .into_iter()
        .map(|j| j.action)
        .collect();
    assert_eq!(actions, ["facture_creation", "facture_emission"]);
    m.base.fermer().await;
}

#[tokio::test]
async fn facture_emise_non_modifiable() {
    let m = monde(Some(0)).await;
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(10)).await;
    m.emettre(id).await.unwrap();
    let e = entree(m.societe, m.client, date!(2026 - 12 - 01), dec!(99));
    assert!(matches!(
        base::modifier_brouillon(&m.base.pool, m.user, id, e).await,
        Err(ErreurFacturation::Etat(_))
    ));
    assert!(matches!(
        base::supprimer_brouillon(&m.base.pool, m.user, id).await,
        Err(ErreurFacturation::Etat(_))
    ));
    assert!(matches!(
        m.emettre(id).await,
        Err(ErreurFacturation::Etat(_))
    ));
    // La base refuse aussi, même par SQL direct : lignes, montants, numéro, suppression.
    let p = &m.base.pool;
    for sql in [
        "update facture_emise_ligne set prix_unitaire_ht = 1 where facture_id = $1",
        "delete from facture_emise_ligne where facture_id = $1",
        "insert into facture_emise_ligne (facture_id, rang, designation) values ($1, 9, 'x')",
        "update facture_emise set total_ttc = 1 where id = $1",
        "update facture_emise set numero = 'FA2612-0099' where id = $1",
        "update facture_emise set date_facture = '2026-01-01' where id = $1",
        "delete from facture_emise where id = $1",
    ] {
        assert!(sqlx::query(sql).bind(id).execute(p).await.is_err(), "{sql}");
    }
    // Le suivi (statut) reste possible.
    sqlx::query("update facture_emise set statut = 'envoyee' where id = $1")
        .bind(id)
        .execute(p)
        .await
        .unwrap();
    m.base.fermer().await;
}

#[tokio::test]
async fn avoir_dans_la_meme_suite() {
    let m = monde(Some(39)).await;
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(100)).await;
    // Un avoir ne se crée pas sur un brouillon.
    assert!(matches!(
        base::creer_avoir(&m.base.pool, m.user, id).await,
        Err(ErreurFacturation::Etat(_))
    ));
    let f = m.emettre(id).await.unwrap();
    assert_eq!(f.numero.as_deref(), Some("FA2612-0040"));
    let a = base::creer_avoir(&m.base.pool, m.user, id).await.unwrap();
    // Un seul brouillon d'avoir à la fois.
    assert!(matches!(
        base::creer_avoir(&m.base.pool, m.user, id).await,
        Err(ErreurFacturation::Etat(_))
    ));
    let brouillon = base::fiche(&m.base.pool, a).await.unwrap();
    assert_eq!(brouillon.r#type, "avoir");
    assert_eq!(brouillon.avoir_de, Some(id));
    assert_eq!(brouillon.total_ttc, dec!(120.00));
    let avoir = m.emettre(a).await.unwrap();
    // Même compteur, préfixe d'avoir.
    assert_eq!(avoir.numero.as_deref(), Some("AV2612-0041"));
    assert_eq!(avoir.avoir_de_numero.as_deref(), Some("FA2612-0040"));
    // La facture, couverte en totalité, est annulée ; elle garde son numéro et son PDF.
    let origine = base::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(origine.statut, "annulee");
    assert_eq!(origine.avoirs.len(), 1);
    // Le PDF de l'avoir est un Factur-X de type avoir qui cite la facture.
    let (pdf, _) = base::pdf_de(&m.base.pool, m.racine(), a).await.unwrap();
    let d = xml::lire(&lecture_pdf::xml_facturx(&pdf).unwrap()).unwrap();
    assert_eq!(d.type_doc, "avoir");
    // On ne crédite pas deux fois.
    assert!(base::creer_avoir(&m.base.pool, m.user, id).await.is_err());
    m.base.fermer().await;
}

#[tokio::test]
async fn avoir_partiel_et_plafond() {
    let m = monde(Some(0)).await;
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(100)).await;
    m.emettre(id).await.unwrap();
    // Avoir partiel : 40 € HT sur 100 €.
    let a1 = base::creer_avoir(&m.base.pool, m.user, id).await.unwrap();
    base::modifier_brouillon(
        &m.base.pool,
        m.user,
        a1,
        EntreeFacture {
            lignes: vec![EntreeLigne {
                prix_unitaire_ht: dec!(40),
                ..entree(m.societe, m.client, date!(2026 - 12 - 02), dec!(40))
                    .lignes
                    .remove(0)
            }],
            ..entree(m.societe, m.client, date!(2026 - 12 - 02), dec!(40))
        },
    )
    .await
    .unwrap();
    m.emettre(a1).await.unwrap();
    assert_eq!(base::fiche(&m.base.pool, id).await.unwrap().statut, "emise");
    // Second avoir de 100 € : dépasse le reste à créditer (120 - 48 = 72 TTC).
    let a2 = base::creer_avoir(&m.base.pool, m.user, id).await.unwrap();
    let e = m.emettre(a2).await;
    assert!(
        matches!(e, Err(ErreurFacturation::Donnees(ref t)) if t.contains("dépasse")),
        "{e:?}"
    );
    // Le refus n'a pas consommé de numéro.
    let dernier: i32 = sqlx::query_scalar(
        "select dernier from compteur_facture where societe_id = $1 and annee = 2026",
    )
    .bind(m.societe)
    .fetch_one(&m.base.pool)
    .await
    .unwrap();
    assert_eq!(dernier, 2);
    m.base.fermer().await;
}

#[tokio::test]
async fn echec_d_emission_ne_consomme_aucun_numero() {
    let m = monde(Some(10)).await;
    // Émission refusée (société sans adresse) : numéro non consommé.
    let id = m.brouillon(date!(2026 - 12 - 01), dec!(10)).await;
    sqlx::query("update societe set adresse_emission = null where id = $1")
        .bind(m.societe)
        .execute(&m.base.pool)
        .await
        .unwrap();
    let e = m.emettre(id).await;
    assert!(
        matches!(e, Err(ErreurFacturation::Donnees(ref t)) if t.contains("adresse")),
        "{e:?}"
    );
    sqlx::query(
        "update societe set adresse_emission = '1 rue X' || chr(10) || '54000 Nancy' where id = $1",
    )
    .bind(m.societe)
    .execute(&m.base.pool)
    .await
    .unwrap();
    // Écriture du fichier impossible (la « racine » est un fichier) : transaction annulée, le
    // compteur revient en arrière, la facture reste un brouillon.
    let fichier = m.racine().join("pas-un-dossier");
    std::fs::write(&fichier, b"x").unwrap();
    let e = base::emettre(&m.base.pool, &fichier, m.user, id).await;
    assert!(matches!(e, Err(ErreurFacturation::Interne(_))), "{e:?}");
    assert_eq!(
        base::fiche(&m.base.pool, id).await.unwrap().statut,
        "brouillon"
    );
    assert_eq!(m.emettre(id).await.unwrap().numero.unwrap(), "FA2612-0011");
    m.base.fermer().await;
}

#[tokio::test]
async fn autoliquidation_et_controles() {
    let m = monde(Some(0)).await;
    let mut e = entree(m.societe, m.client, date!(2026 - 12 - 10), dec!(38));
    e.autoliquidation = true;
    e.categorie = Some("livraison".into());
    e.lignes[0].taux_tva = dec!(0);
    e.lignes[0].quantite = dec!(3.52);
    e.lignes[0].unite = Some("T".into());
    let id = base::creer_brouillon(&m.base.pool, m.user, e.clone())
        .await
        .unwrap();
    let f = m.emettre(id).await.unwrap();
    assert_eq!(
        (f.total_ht, f.total_tva, f.total_ttc),
        (dec!(133.76), dec!(0), dec!(133.76))
    );
    let (pdf, _) = base::pdf_de(&m.base.pool, m.racine(), id).await.unwrap();
    let texte = lecture_pdf::texte(&pdf).unwrap();
    assert!(texte.contains("Autoliquidation"));

    // Autoliquidation avec une ligne à 20 % : refusée à l'émission.
    let mut e2 = e.clone();
    e2.lignes[0].taux_tva = dec!(20);
    let id2 = base::creer_brouillon(&m.base.pool, m.user, e2)
        .await
        .unwrap();
    assert!(matches!(
        m.emettre(id2).await,
        Err(ErreurFacturation::Donnees(_))
    ));
    // Entrées invalides.
    let mut mauvaise = e.clone();
    mauvaise.lignes[0].quantite = dec!(0);
    assert!(
        base::creer_brouillon(&m.base.pool, m.user, mauvaise)
            .await
            .is_err()
    );
    let mut mauvaise = e.clone();
    mauvaise.date_echeance = Some(date!(2026 - 12 - 01));
    assert!(
        base::creer_brouillon(&m.base.pool, m.user, mauvaise)
            .await
            .is_err()
    );
    // Société non émettrice.
    sqlx::query("update societe set emettrice = false where id = $1")
        .bind(m.societe)
        .execute(&m.base.pool)
        .await
        .unwrap();
    assert!(
        base::creer_brouillon(&m.base.pool, m.user, e)
            .await
            .is_err()
    );
    // Liste et filtres.
    let v = base::lister(
        &m.base.pool,
        &Filtres {
            mois: Some("2026-12".into()),
            ..Default::default()
        },
        50,
    )
    .await
    .unwrap();
    assert_eq!(v.len(), 2);
    let v = base::lister(
        &m.base.pool,
        &Filtres {
            statut: Some("emise".into()),
            ..Default::default()
        },
        50,
    )
    .await
    .unwrap();
    assert_eq!(v.len(), 1);
    m.base.fermer().await;
}
