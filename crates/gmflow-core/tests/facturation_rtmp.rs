//! RTMP : calcul de novembre, CA d'Apiflow (simulé), contrats, préparation du mois, rappel.

use std::sync::Mutex;

use gmflow_core::articles_magasin::Source;
use gmflow_core::facturation::base::{self, ErreurFacturation};
use gmflow_core::facturation::numero;
use gmflow_core::facturation::rtmp::{self, Demande, EntreeContrat};
use gmflow_core::montant::{Decimal, dec};
use gmflow_core::test_utils::{BaseTest, dossier_fichiers};
use serde_json::{Value, json};
use sqlx::PgPool;
use time::macros::date;

/// Apiflow simulé : renvoie la réponse prévue et garde les demandes reçues.
struct Faux {
    reponse: Result<Value, String>,
    demandes: Mutex<Vec<Vec<(String, String)>>>,
}

impl Faux {
    fn nouveau(reponse: Result<Value, String>) -> Self {
        Faux {
            reponse,
            demandes: Mutex::new(Vec::new()),
        }
    }
}

impl Source for Faux {
    async fn obtenir(&self, chemin: &str, params: &[(&str, &str)]) -> Result<Value, String> {
        assert_eq!(chemin, "/performance/ca");
        self.demandes.lock().unwrap().push(
            params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        self.reponse.clone()
    }
}

/// Réponse d'Apiflow : valeurs en texte, comme le vrai serveur.
fn reponse(site: &str, periode: &str, net: &str, brut: &str) -> Value {
    json!({ "groupBy": "mois", "site": site, "ca": [{
        "periode": periode, "site": site, "nb_ventes": "61922",
        "ca_ht": "1.00", "ca_ttc": net, "ca_ht_brut": "1.00", "ca_ttc_brut": brut,
        "retours_ht": "0", "retours_ttc": "0", "marge": "0", "taux_marge": "0" }] })
}

#[test]
fn calcul_de_novembre() {
    let c = rtmp::calculer(dec!(398781.00), dec!(1.2), dec!(20));
    assert_eq!(
        (c.ht, c.tva, c.ttc),
        (dec!(4785.37), dec!(957.07), dec!(5742.44))
    );
}

#[test]
fn mois_et_libelles() {
    assert_eq!(
        rtmp::mois_ecoule(date!(2026 - 12 - 10)),
        date!(2026 - 11 - 01)
    );
    assert_eq!(
        rtmp::mois_ecoule(date!(2027 - 01 - 01)),
        date!(2026 - 12 - 01)
    );
    assert_eq!(
        rtmp::dernier_jour(date!(2028 - 02 - 01)),
        date!(2028 - 02 - 29)
    );
    assert_eq!(
        rtmp::mois_en_lettres(date!(2026 - 11 - 01)),
        "novembre 2026"
    );
    assert_eq!(rtmp::lire_mois("2026-11").unwrap(), date!(2026 - 11 - 01));
    assert!(rtmp::lire_mois("novembre").is_err());
}

#[tokio::test]
async fn ca_d_apiflow_net_brut_et_erreurs() {
    let m = date!(2026 - 11 - 01);
    let faux = Faux::nouveau(Ok(reponse("579", "2026-11", "396101.4400", "401481.3100")));
    assert_eq!(
        rtmp::ca_apiflow(&faux, "579", m, "ca_ttc").await.unwrap(),
        dec!(396101.44)
    );
    assert_eq!(
        rtmp::ca_apiflow(&faux, "579", m, "ca_ttc_brut")
            .await
            .unwrap(),
        dec!(401481.31)
    );
    // La demande part avec le mois entier et le site.
    let d = faux.demandes.lock().unwrap()[0].clone();
    assert!(d.contains(&("site".into(), "579".into())));
    assert!(d.contains(&("groupBy".into(), "mois".into())));
    assert!(d.contains(&("dateDebut".into(), "2026-11-01".into())));
    assert!(d.contains(&("dateFin".into(), "2026-11-30".into())));
    // Un autre site, un autre mois ou rien : une erreur, jamais zéro.
    let e = rtmp::ca_apiflow(&faux, "292", m, "ca_ttc")
        .await
        .unwrap_err();
    assert!(e.contains("292"), "{e}");
    let e = rtmp::ca_apiflow(&faux, "579", date!(2026 - 10 - 01), "ca_ttc")
        .await
        .unwrap_err();
    assert!(e.contains("octobre 2026"), "{e}");
    let panne = Faux::nouveau(Err("le serveur ne répond pas".into()));
    assert_eq!(
        rtmp::ca_apiflow(&panne, "579", m, "ca_ttc")
            .await
            .unwrap_err(),
        "le serveur ne répond pas"
    );
    let bizarre = Faux::nouveau(Ok(
        json!({ "ca": [{ "periode": "2026-11", "site": "579", "ca_ttc": "abc" }] }),
    ));
    assert!(
        rtmp::ca_apiflow(&bizarre, "579", m, "ca_ttc")
            .await
            .is_err()
    );
}

// ---------- Base ----------

async fn societe(
    pool: &PgPool,
    nom: &str,
    site: Option<&str>,
    dernier: i32,
    emettrice: bool,
) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice, holding, code_site,
                              forme_juridique, capital, rcs)
         values ($1, '47869351800050', 'FR28478693518', '23, rue de Vigneul' || chr(10) || '54460 Liverdun',
                 $2, $2, $3, 'Société par actions simplifiée (SAS)', 4000, 'Nancy 429 844 004')
         returning id",
    )
    .bind(nom)
    .bind(emettrice)
    .bind(site)
    .fetch_one(pool)
    .await
    .unwrap();
    if emettrice {
        numero::regler_dernier(pool, id, 2026, dernier)
            .await
            .unwrap();
    }
    id
}

async fn client_societe(pool: &PgPool, societe_id: i64, nom: &str) -> i64 {
    sqlx::query_scalar(
        "insert into client_facture (raison_sociale, adresse, siret, tva, societe_id)
         values ($1, '297, chemin de l''écluse' || chr(10) || '54670 Custines', '45127481500013', 'FR16451274815', $2)
         returning id",
    )
    .bind(nom)
    .bind(societe_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

struct Monde {
    base: BaseTest,
    user: i64,
    ms: i64,
    nancy: i64,
    client_nancy: i64,
    client_frouard: i64,
}

async fn monde() -> Monde {
    let base = BaseTest::nouvelle().await;
    let user: i64 = sqlx::query_scalar(
        "insert into utilisateur (identifiant, hash_mdp, role) values ('admin', 'x', 'admin') returning id",
    )
    .fetch_one(&base.pool)
    .await
    .unwrap();
    let ms = societe(&base.pool, "MS CONSULTANTS", None, 2, true).await;
    let nancy = societe(&base.pool, "NANCY DIFFUSION", Some("579"), 39, false).await;
    let frouard = societe(&base.pool, "FROUARD DISTRIBUTION", Some("292"), 53, false).await;
    let client_nancy = client_societe(&base.pool, nancy, "NANCY DIFFUSION").await;
    let client_frouard = client_societe(&base.pool, frouard, "FROUARD DISTRIBUTION").await;
    Monde {
        base,
        user,
        ms,
        nancy,
        client_nancy,
        client_frouard,
    }
}

fn contrat(societe_id: i64, client_id: i64) -> EntreeContrat {
    EntreeContrat {
        societe_id,
        client_id,
        designation: None,
        reference: None,
        base: None,
        taux: dec!(1.2),
        taux_tva: dec!(20),
        code_site: None,
        echeance_jours: None,
        actif: None,
    }
}

impl Monde {
    async fn contrats(&self) -> (i64, i64) {
        let p = &self.base.pool;
        let a = rtmp::creer_contrat(p, self.user, contrat(self.ms, self.client_nancy))
            .await
            .unwrap();
        let b = rtmp::creer_contrat(p, self.user, contrat(self.ms, self.client_frouard))
            .await
            .unwrap();
        (a, b)
    }
}

#[tokio::test]
async fn contrats_controles() {
    let m = monde().await;
    let p = &m.base.pool;
    let (a, _) = m.contrats().await;
    let c = rtmp::contrat(p, a).await.unwrap();
    assert_eq!(c.societe, "MS CONSULTANTS");
    assert_eq!(c.client, "NANCY DIFFUSION");
    assert_eq!(
        (c.taux, c.taux_tva, c.echeance_jours),
        (dec!(1.2), dec!(20), 0)
    );
    assert_eq!(c.base, "ca_ttc");
    // Le site vient de la société cliente tant que le contrat n'en règle pas un.
    assert_eq!(c.site_effectif.as_deref(), Some("579"));
    assert!(c.designation.starts_with("RTMP - "));
    // Doublon actif, société non émettrice, taux et base hors limites : refusés.
    for e in [
        contrat(m.ms, m.client_nancy),
        contrat(m.nancy, m.client_frouard),
        EntreeContrat {
            taux: dec!(0),
            ..contrat(m.ms, m.client_frouard)
        },
        EntreeContrat {
            taux: dec!(101),
            ..contrat(m.ms, m.client_frouard)
        },
        EntreeContrat {
            taux_tva: dec!(-1),
            ..contrat(m.ms, m.client_frouard)
        },
        EntreeContrat {
            base: Some("autre".into()),
            ..contrat(m.ms, m.client_frouard)
        },
        EntreeContrat {
            code_site: Some("57 9;".into()),
            ..contrat(m.ms, m.client_frouard)
        },
        EntreeContrat {
            echeance_jours: Some(400),
            ..contrat(m.ms, m.client_frouard)
        },
    ] {
        let r = rtmp::creer_contrat(p, m.user, e).await;
        assert!(matches!(r, Err(ErreurFacturation::Donnees(_))), "{r:?}");
    }
    // Modification : site du contrat, base brute.
    let mut e = contrat(m.ms, m.client_nancy);
    e.code_site = Some("999".into());
    e.base = Some("ca_ttc_brut".into());
    rtmp::modifier_contrat(p, m.user, a, e).await.unwrap();
    let c = rtmp::contrat(p, a).await.unwrap();
    assert_eq!(
        (c.site_effectif.as_deref(), c.base.as_str()),
        (Some("999"), "ca_ttc_brut")
    );
    assert!(matches!(
        rtmp::modifier_contrat(p, m.user, 9999, contrat(m.ms, m.client_nancy)).await,
        Err(ErreurFacturation::Absente)
    ));
    m.base.fermer().await;
}

#[tokio::test]
async fn preparer_le_mois_cree_deux_brouillons_une_seule_fois() {
    let m = monde().await;
    let p = &m.base.pool;
    let (a, b) = m.contrats().await;
    let mois = date!(2026 - 11 - 01);
    let jour = date!(2026 - 12 - 10);

    // Écran du mois : Apiflow simulé (un site, l'autre sans CA : message, pas de zéro).
    let faux = Faux::nouveau(Ok(reponse("579", "2026-11", "398781.0000", "401481.3100")));
    let etat = rtmp::etat_du_mois(p, Some(&faux), mois).await.unwrap();
    assert_eq!(etat.mois, "2026-11");
    assert_eq!(etat.libelle, "novembre 2026");
    assert_eq!(etat.lignes.len(), 2);
    let l = &etat.lignes[0];
    assert_eq!(l.contrat.client, "FROUARD DISTRIBUTION");
    assert!(l.ca.valeur.is_none() && l.ca.erreur.as_deref().unwrap().contains("292"));
    let l = &etat.lignes[1];
    assert_eq!(l.ca.valeur, Some(dec!(398781.00)));
    let c = l.calcul.as_ref().unwrap();
    assert_eq!(
        (c.ht, c.tva, c.ttc),
        (dec!(4785.37), dec!(957.07), dec!(5742.44))
    );
    // Sans serveur du magasin : message, saisie possible.
    let sans = rtmp::etat_du_mois::<Faux>(p, None, mois).await.unwrap();
    assert!(
        sans.lignes
            .iter()
            .all(|l| l.ca.valeur.is_none() && l.ca.erreur.is_some())
    );

    // CA nul, négatif ou contrat inconnu : tout refusé, rien créé.
    for demandes in [
        vec![Demande {
            contrat_id: a,
            ca_ttc: dec!(0),
            ca_apiflow: None,
        }],
        vec![Demande {
            contrat_id: a,
            ca_ttc: dec!(-5),
            ca_apiflow: None,
        }],
        vec![Demande {
            contrat_id: 9999,
            ca_ttc: dec!(10),
            ca_apiflow: None,
        }],
        vec![
            Demande {
                contrat_id: a,
                ca_ttc: dec!(10),
                ca_apiflow: None,
            },
            Demande {
                contrat_id: a,
                ca_ttc: dec!(10),
                ca_apiflow: None,
            },
        ],
        vec![],
    ] {
        assert!(
            rtmp::preparer(p, m.user, mois, jour, demandes)
                .await
                .is_err()
        );
    }
    let n: i64 = sqlx::query_scalar("select count(*) from facture_emise")
        .fetch_one(p)
        .await
        .unwrap();
    assert_eq!(n, 0);

    // Un clic : deux brouillons, l'un au CA d'Apiflow, l'autre corrigé à la main.
    let ids = rtmp::preparer(
        p,
        m.user,
        mois,
        jour,
        vec![
            Demande {
                contrat_id: a,
                ca_ttc: dec!(398781.00),
                ca_apiflow: Some(dec!(398781.00)),
            },
            Demande {
                contrat_id: b,
                ca_ttc: dec!(402000.50),
                ca_apiflow: Some(dec!(401000.00)),
            },
        ],
    )
    .await
    .unwrap();
    assert_eq!(ids.len(), 2);
    let f = base::fiche(p, ids[0]).await.unwrap();
    assert_eq!(f.nature, "rtmp");
    assert_eq!(f.statut, "brouillon");
    assert!(f.numero.is_none());
    assert_eq!(
        (f.total_ht, f.total_tva, f.total_ttc),
        (dec!(4785.37), dec!(957.07), dec!(5742.44))
    );
    assert_eq!(
        (f.date_facture, f.periode_debut, f.periode_fin),
        (jour, Some(mois), Some(date!(2026 - 11 - 30)))
    );
    assert_eq!(f.conditions, "À réception");
    assert_eq!(f.lignes.len(), 1);
    assert_eq!(
        f.lignes[0].designation,
        "RTMP - Rémunération au titre du mandat de présidence"
    );
    let detail = f.lignes[0].detail.clone().unwrap();
    for attendu in [
        "Protocole d'accord du 09 février 2024",
        "Période du 1er au 30 novembre 2026",
        "CA TTC du mois : 398\u{a0}781,00\u{a0}€",
        "Calcul : 398\u{a0}781,00\u{a0}€ × 1,2\u{a0}% = 4\u{a0}785,37\u{a0}€ HT",
    ] {
        assert!(detail.contains(attendu), "{attendu} absent de {detail}");
    }
    let s = rtmp::source_ca(p, ids[0]).await.unwrap().unwrap();
    assert_eq!(
        (s.ca_source.as_str(), s.ca_ttc, s.site.as_deref()),
        ("apiflow", dec!(398781.00), Some("579"))
    );
    let s = rtmp::source_ca(p, ids[1]).await.unwrap().unwrap();
    assert_eq!(
        (s.ca_source.as_str(), s.ca_apiflow),
        ("saisi", Some(dec!(401000.00)))
    );
    // 402 000,50 × 1,2 % = 4 824,006 -> 4 824,01 HT.
    let f2 = base::fiche(p, ids[1]).await.unwrap();
    assert_eq!(f2.total_ht, dec!(4824.01));

    // Déjà facturé : le contrôle de l'écran et le refus de la création.
    let etat = rtmp::etat_du_mois(p, Some(&faux), mois).await.unwrap();
    assert!(
        etat.lignes
            .iter()
            .all(|l| l.deja.as_ref().is_some_and(|d| d.numero.is_none()))
    );
    let r = rtmp::preparer(
        p,
        m.user,
        mois,
        jour,
        vec![Demande {
            contrat_id: a,
            ca_ttc: dec!(1000),
            ca_apiflow: None,
        }],
    )
    .await;
    assert!(
        matches!(r, Err(ErreurFacturation::Etat(ref t)) if t.contains("déjà")),
        "{r:?}"
    );
    // Un autre mois reste possible.
    assert_eq!(
        rtmp::preparer(
            p,
            m.user,
            date!(2026 - 10 - 01),
            jour,
            vec![Demande {
                contrat_id: a,
                ca_ttc: dec!(1000),
                ca_apiflow: None
            }]
        )
        .await
        .unwrap()
        .len(),
        1
    );

    // Émission du brouillon (numéro de la suite de MS CONSULTANTS), puis doublon toujours refusé.
    let racine = dossier_fichiers();
    let fiche = base::emettre(p, &racine.0, m.user, ids[0]).await.unwrap();
    assert_eq!(fiche.numero.as_deref(), Some("FA2612-0003"));
    let r = rtmp::preparer(
        p,
        m.user,
        mois,
        jour,
        vec![Demande {
            contrat_id: a,
            ca_ttc: dec!(1000),
            ca_apiflow: None,
        }],
    )
    .await;
    assert!(
        matches!(r, Err(ErreurFacturation::Etat(ref t)) if t.contains("FA2612-0003")),
        "{r:?}"
    );
    // Contrat désactivé : refusé.
    let mut e = contrat(m.ms, m.client_frouard);
    e.actif = Some(false);
    rtmp::modifier_contrat(p, m.user, b, e).await.unwrap();
    let r = rtmp::preparer(
        p,
        m.user,
        date!(2026 - 09 - 01),
        jour,
        vec![Demande {
            contrat_id: b,
            ca_ttc: dec!(1000),
            ca_apiflow: None,
        }],
    )
    .await;
    assert!(matches!(r, Err(ErreurFacturation::Donnees(_))), "{r:?}");
    m.base.fermer().await;
}

#[tokio::test]
async fn deux_preparations_simultanees_ne_font_qu_une_facture() {
    let m = monde().await;
    let (a, _) = m.contrats().await;
    let mois = date!(2026 - 11 - 01);
    let mut taches = Vec::new();
    for _ in 0..6 {
        let (pool, user) = (m.base.pool.clone(), m.user);
        taches.push(tokio::spawn(async move {
            rtmp::preparer(
                &pool,
                user,
                mois,
                date!(2026 - 12 - 10),
                vec![Demande {
                    contrat_id: a,
                    ca_ttc: Decimal::from(1000),
                    ca_apiflow: None,
                }],
            )
            .await
        }));
    }
    let mut ok = 0;
    for t in taches {
        if t.await.unwrap().is_ok() {
            ok += 1;
        }
    }
    assert_eq!(ok, 1);
    let n: i64 = sqlx::query_scalar("select count(*) from facture_emise")
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    m.base.fermer().await;
}

#[tokio::test]
async fn rappel_du_premier_du_mois() {
    let m = monde().await;
    let p = &m.base.pool;
    // Sans contrat : rien à rappeler.
    assert!(
        rtmp::rappel_du(p, date!(2026 - 12 - 01))
            .await
            .unwrap()
            .is_none()
    );
    let (a, b) = m.contrats().await;
    let (mois, clients) = rtmp::rappel_du(p, date!(2026 - 12 - 01))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mois, date!(2026 - 11 - 01));
    assert_eq!(clients, ["FROUARD DISTRIBUTION", "NANCY DIFFUSION"]);
    // Un contrat facturé sort de la liste ; l'autre reste.
    rtmp::preparer(
        p,
        m.user,
        mois,
        date!(2026 - 12 - 01),
        vec![Demande {
            contrat_id: a,
            ca_ttc: dec!(1000),
            ca_apiflow: None,
        }],
    )
    .await
    .unwrap();
    let (_, clients) = rtmp::rappel_du(p, date!(2026 - 12 - 05))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(clients, ["FROUARD DISTRIBUTION"]);
    assert_eq!(
        rtmp::rappel_visible(p, date!(2026 - 12 - 05))
            .await
            .unwrap()
            .unwrap()
            .libelle,
        "novembre 2026"
    );
    // Une fois le rappel parti, plus de nouveau courriel pour ce mois ; le mois suivant le relance.
    rtmp::noter_rappel(p, mois).await.unwrap();
    assert!(
        rtmp::rappel_du(p, date!(2026 - 12 - 06))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        rtmp::rappel_du(p, date!(2027 - 01 - 01))
            .await
            .unwrap()
            .is_some()
    );
    // Tout facturé : plus de rappel (la page non plus).
    rtmp::preparer(
        p,
        m.user,
        mois,
        date!(2026 - 12 - 01),
        vec![Demande {
            contrat_id: b,
            ca_ttc: dec!(1000),
            ca_apiflow: None,
        }],
    )
    .await
    .unwrap();
    assert!(
        rtmp::rappel_visible(p, date!(2026 - 12 - 07))
            .await
            .unwrap()
            .is_none()
    );
    m.base.fermer().await;
}
