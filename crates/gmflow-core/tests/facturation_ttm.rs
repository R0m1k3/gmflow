//! Rachat TTM : appel à facture déposé et rangé, contrôles, facture de rachat (autoliquidation,
//! 45 jours fin de mois, appel joint en page 2), doublon, déjà facturé hors GMFlow, solde mensuel.

use std::path::Path;

use gmflow_core::facturation::base::{self, ErreurFacturation};
use gmflow_core::facturation::modele::*;
use gmflow_core::facturation::ttm::{self, EntreeAppel, EntreeLigneAppel, Filtres, Rangement};
use gmflow_core::facturation::{numero, pdf};
use gmflow_core::lecture::{pdf as lecture_pdf, xml};
use gmflow_core::montant::dec;
use gmflow_core::test_utils::{BaseTest, dossier_fichiers};
use serde_json::{Value, json};
use time::macros::date;

/// L'appel réel (hors dépôt) quand il est disponible sur la machine.
fn appel_reel() -> Option<Vec<u8>> {
    let chemin = std::env::var("GMFLOW_APPEL_TTM").unwrap_or_else(|_| {
        "/root/maxxing/projects/dev-perso/topics/gmflow/attachments/2026-12/AA-07-26110119.pdf"
            .into()
    });
    std::fs::read(chemin).ok()
}

/// Un PDF quelconque pour jouer l'appel quand le vrai n'est pas là : un aperçu de facture.
fn pdf_factice() -> Vec<u8> {
    let f = FactureAImprimer {
        numero: None,
        avoir: false,
        date_facture: date!(2026 - 11 - 30),
        date_echeance: None,
        conditions: "À réception".into(),
        categorie: Categorie::Livraison,
        autoliquidation: false,
        mentions: None,
        avoir_de: None,
        emetteur: Partie {
            raison_sociale: "TTM ENVIRONNEMENT".into(),
            adresse: "Custines".into(),
            ..Partie::default()
        },
        client: Partie {
            raison_sociale: "FROUARD DISTRIBUTION".into(),
            adresse: "Frouard".into(),
            ..Partie::default()
        },
        lignes: vec![LigneFacture {
            designation: "CARTON".into(),
            detail: None,
            quantite: dec!(3.52),
            unite: Some("T".into()),
            prix_unitaire_ht: dec!(38),
            taux_tva: dec!(0),
        }],
    };
    pdf::fabriquer(&f).unwrap().pdf
}

fn facture_a_joindre(numero: Option<&str>) -> FactureAImprimer {
    FactureAImprimer {
        numero: numero.map(str::to_string),
        avoir: false,
        date_facture: date!(2026 - 12 - 10),
        date_echeance: Some(date!(2027 - 01 - 31)),
        conditions: ttm::CONDITIONS_DEFAUT.into(),
        categorie: Categorie::Livraison,
        autoliquidation: true,
        mentions: Some("Votre appel de facture n° 07-26110119 du 30/11/2026.".into()),
        avoir_de: None,
        emetteur: Partie {
            raison_sociale: "FROUARD DISTRIBUTION".into(),
            forme_juridique: Some("Société par actions simplifiée (SAS)".into()),
            capital: Some(dec!(50000)),
            rcs: Some("Nancy 478 693 518".into()),
            adresse: "13, rue du Saule Gaillard\n54390 Frouard".into(),
            siret: Some("478 693 518 00050".into()),
            tva: Some("FR 28 478 693 518".into()),
            ..Partie::default()
        },
        client: Partie {
            raison_sociale: "TTM ENVIRONNEMENT".into(),
            adresse: "297, chemin de l'écluse\n54670 Custines".into(),
            siret: Some("45127481500013".into()),
            tva: Some("FR16451274815".into()),
            ..Partie::default()
        },
        lignes: vec![LigneFacture {
            designation: "CARTON".into(),
            detail: Some("Enlèvement du 17/11/2026".into()),
            quantite: dec!(3.52),
            unite: Some("T".into()),
            prix_unitaire_ht: dec!(38),
            taux_tva: dec!(0),
        }],
    }
}

fn nombre_de_pages(pdf: &[u8]) -> usize {
    lopdf::Document::load_mem(pdf).unwrap().get_pages().len()
}

#[test]
fn appel_joint_en_page_deux_et_factur_x_intact() {
    let annexe = appel_reel().unwrap_or_else(pdf_factice);
    let seule = pdf::fabriquer(&facture_a_joindre(Some("FA2612-0054"))).unwrap();
    let jointe =
        pdf::fabriquer_avec_annexe(&facture_a_joindre(Some("FA2612-0054")), Some(&annexe)).unwrap();
    assert_eq!(nombre_de_pages(&seule.pdf), 1);
    assert_eq!(nombre_de_pages(&jointe.pdf), 2);
    if let Ok(dossier) = std::env::var("GMFLOW_EXEMPLES") {
        std::fs::create_dir_all(&dossier).unwrap();
        std::fs::write(
            format!("{dossier}/FA2612-0054-rachat-avec-appel.pdf"),
            &jointe.pdf,
        )
        .unwrap();
    }
    // Le XML Factur-X est toujours dans le PDF et se relit comme avant.
    let xml_joint = lecture_pdf::xml_facturx(&jointe.pdf).expect("XML Factur-X joint");
    assert_eq!(xml_joint, jointe.xml.unwrap().into_bytes());
    let d = xml::lire(&xml_joint).unwrap();
    assert_eq!(d.numero.as_deref(), Some("FA2612-0054"));
    assert_eq!(d.montant_ht, Some(dec!(133.76)));
    assert_eq!(d.montant_ttc, Some(dec!(133.76)));
    // PDF/A-3b : l'identification se trouve dans le flux XMP.
    let doc = lopdf::Document::load_mem(&jointe.pdf).unwrap();
    let meta = doc
        .catalog()
        .unwrap()
        .get(b"Metadata")
        .unwrap()
        .as_reference()
        .unwrap();
    let flux = doc.get_object(meta).unwrap().as_stream().unwrap();
    let xmp = String::from_utf8(
        flux.decompressed_content()
            .unwrap_or_else(|_| flux.content.clone()),
    )
    .unwrap();
    assert!(
        xmp.contains("pdfaid:part") && xmp.contains("ConformanceLevel"),
        "{xmp}"
    );
    // Le texte de l'appel est lisible en page 2 quand c'est le vrai PDF.
    if appel_reel().is_some() {
        let texte = lecture_pdf::texte(&jointe.pdf).unwrap();
        let compact: String = texte.split_whitespace().collect();
        assert!(compact.contains("07-26110119"), "{texte}");
    }
}

#[test]
fn annexe_illisible_refusee() {
    let r =
        pdf::fabriquer_avec_annexe(&facture_a_joindre(Some("FA2612-0054")), Some(b"pas un pdf"));
    assert!(r.is_err());
}

struct Monde {
    base: BaseTest,
    racine: gmflow_core::claude::DossierTemp,
    user: i64,
    societe: i64,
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
        "insert into societe (raison_sociale, siret, tva, adresse_emission, emettrice, forme_juridique, capital, rcs)
         values ('FROUARD DISTRIBUTION', '47869351800050', 'FR28478693518',
                 '13, rue du Saule Gaillard' || chr(10) || '54390 Frouard', true,
                 'Société par actions simplifiée (SAS)', 50000, 'Nancy 478 693 518') returning id",
    )
    .fetch_one(&base.pool)
    .await
    .unwrap();
    numero::regler_dernier(&base.pool, societe, 2026, 53)
        .await
        .unwrap();
    Monde {
        base,
        racine: dossier_fichiers(),
        user,
        societe,
    }
}

impl Monde {
    fn racine(&self) -> &Path {
        &self.racine.0
    }

    /// Un appel « lu » : le PDF est déposé (mail fabriqué, document), puis la lecture est jouée à la
    /// main (type, résultat), comme le fait la chaîne de lecture, et l'appel rangé.
    async fn appel_lu(&self, resultat: Value, societe: Option<i64>) -> (i64, Rangement) {
        let pdf = appel_reel().unwrap_or_else(pdf_factice);
        let depot = ttm::deposer_pdf(&self.base.pool, self.racine(), self.user, "appel.pdf", pdf)
            .await
            .unwrap();
        assert!(!depot.deja);
        sqlx::query(
            "update document set etat = 'ignore', type = 'appel_facture', resultat = $2, societe_id = $3 where id = $1",
        )
        .bind(depot.document_id)
        .bind(&resultat)
        .bind(societe)
        .execute(&self.base.pool)
        .await
        .unwrap();
        let r = ttm::ranger_document(&self.base.pool, self.racine(), depot.document_id)
            .await
            .unwrap();
        (depot.document_id, r)
    }
}

fn lu_modele() -> Value {
    json!({
        "numero": "07-26110119", "date": "2026-11-30", "compte": "401FRODIS",
        "periode_debut": null, "periode_fin": null, "conditions": "Virement à 45 jours fin de mois",
        "lignes": [{"date": "2026-11-17", "matiere": "CARTON", "quantite": 3.52, "unite": "T",
                    "prix_tonne": 38.0, "montant_ht": 133.76}],
        "montant_ht": 133.76, "montant_tva": 0, "montant_ttc": 133.76,
        "emetteur": {"nom": "TTM Environnement 54",
                     "adresse": "297, Chemin de l'Ecluse\nZI Pré à Varois\n54670 CUSTINES",
                     "tva": "FR16451274815", "siret": "45127481500013"},
        "destinataire": {"nom": "FROUARD DISTRIBUTION", "tva": "FR28478693518"}
    })
}

#[tokio::test]
async fn deposer_lire_ranger_puis_facturer() {
    let m = monde().await;
    let (doc, r) = m.appel_lu(lu_modele(), Some(m.societe)).await;
    let Rangement::Cree(id) = r else {
        panic!("{r:?}")
    };
    let message: String = sqlx::query_scalar("select message from document where id = $1")
        .bind(doc)
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
    assert!(message.contains("07-26110119"), "{message}");

    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(f.resume.etat, "pret", "{:?}", f.alertes);
    assert_eq!(f.resume.source, "pdf");
    assert_eq!(f.resume.total_ht, Some(dec!(133.76)));
    assert!(f.resume.avec_pdf);
    assert_eq!(f.lignes.len(), 1);
    assert_eq!(f.lignes[0].quantite, Some(dec!(3.520)));
    let (pdf_appel, nom) = ttm::pdf_de(&m.base.pool, m.racine(), id).await.unwrap();
    assert!(pdf_appel.starts_with(b"%PDF"));
    assert_eq!(nom, "appel-07-26110119.pdf");

    // Brouillon de la facture de rachat : TTM créé depuis l'appel, autoliquidation, 45 jours fin de mois.
    let fid = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10))
        .await
        .unwrap();
    let b = base::fiche(&m.base.pool, fid).await.unwrap();
    assert_eq!(b.nature, "rachat");
    assert_eq!(b.client, "TTM Environnement 54");
    assert!(b.autoliquidation);
    assert_eq!(b.date_echeance, Some(date!(2027 - 01 - 31)));
    assert_eq!(b.conditions, "Virement à 45 jours fin de mois");
    assert_eq!(b.categorie, "livraison");
    assert_eq!(
        b.mentions.as_deref(),
        Some("Votre appel de facture n° 07-26110119 du 30/11/2026.")
    );
    assert_eq!(
        (b.total_ht, b.total_tva, b.total_ttc),
        (dec!(133.76), dec!(0), dec!(133.76))
    );
    assert_eq!(b.lignes[0].unite.as_deref(), Some("T"));
    assert_eq!(
        b.lignes[0].detail.as_deref(),
        Some("Enlèvement du 17/11/2026")
    );
    assert_eq!(
        ttm::fiche(&m.base.pool, id).await.unwrap().resume.etat,
        "brouillon"
    );

    // Une seule facture par appel.
    let encore = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10)).await;
    assert!(
        matches!(encore, Err(ErreurFacturation::Etat(_))),
        "{encore:?}"
    );
    // Appel figé tant que son brouillon existe.
    let e = EntreeAppel {
        numero: "07-26110119".into(),
        societe_id: Some(m.societe),
        date_appel: None,
        compte: None,
        periode_debut: None,
        periode_fin: None,
        conditions: None,
        total_ht: None,
        note: None,
        lignes: vec![],
    };
    assert!(matches!(
        ttm::modifier(&m.base.pool, m.user, id, e).await,
        Err(ErreurFacturation::Etat(_))
    ));

    // Émission : l'appel est la page 2 du PDF figé, le Factur-X reste lisible.
    let emise = base::emettre(&m.base.pool, m.racine(), m.user, fid)
        .await
        .unwrap();
    assert_eq!(emise.numero.as_deref(), Some("FA2612-0054"));
    let (pdf_facture, _) = base::pdf_de(&m.base.pool, m.racine(), fid).await.unwrap();
    assert_eq!(nombre_de_pages(&pdf_facture), 2);
    let d = xml::lire(&lecture_pdf::xml_facturx(&pdf_facture).unwrap()).unwrap();
    assert_eq!(d.montant_ht, Some(dec!(133.76)));
    assert_eq!(
        ttm::fiche(&m.base.pool, id).await.unwrap().resume.etat,
        "facturee"
    );

    // Un avoir qui annule la facture rouvre l'appel : une nouvelle facture est possible.
    let av = base::creer_avoir(&m.base.pool, m.user, fid).await.unwrap();
    base::emettre(&m.base.pool, m.racine(), m.user, av)
        .await
        .unwrap();
    let apres = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(apres.resume.etat, "pret");
    ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 11))
        .await
        .unwrap();
}

#[tokio::test]
async fn meme_appel_deux_fois_jamais_deux_fiches() {
    let m = monde().await;
    let (_, r) = m.appel_lu(lu_modele(), Some(m.societe)).await;
    assert!(matches!(r, Rangement::Cree(_)));
    // Le même appel arrive par un autre PDF (autre contenu) : doublon par n° de pièce.
    let mut autre = pdf_factice();
    autre.extend_from_slice(b"\n%autre exemplaire\n");
    let depot = ttm::deposer_pdf(&m.base.pool, m.racine(), m.user, "appel2.pdf", autre)
        .await
        .unwrap();
    sqlx::query(
        "update document set etat = 'ignore', type = 'appel_facture', resultat = $2 where id = $1",
    )
    .bind(depot.document_id)
    .bind(lu_modele())
    .execute(&m.base.pool)
    .await
    .unwrap();
    let r = ttm::ranger_document(&m.base.pool, m.racine(), depot.document_id)
        .await
        .unwrap();
    assert!(matches!(r, Rangement::Doublon(_)), "{r:?}");
    let n: i64 = sqlx::query_scalar("select count(*) from appel_ttm")
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // Le même fichier déposé deux fois : un seul document.
    let pdf = appel_reel().unwrap_or_else(pdf_factice);
    let d1 = ttm::deposer_pdf(&m.base.pool, m.racine(), m.user, "a.pdf", pdf.clone())
        .await
        .unwrap();
    assert!(d1.deja);
    // Saisie à la main d'un n° déjà connu (même écrit autrement) : refusée.
    let e = EntreeAppel {
        numero: " 07 26110119 ".into(),
        societe_id: Some(m.societe),
        date_appel: Some(date!(2026 - 11 - 30)),
        compte: None,
        periode_debut: None,
        periode_fin: None,
        conditions: None,
        total_ht: None,
        note: None,
        lignes: vec![],
    };
    let r = ttm::creer(&m.base.pool, m.user, "formulaire", e).await;
    assert!(matches!(r, Err(ErreurFacturation::Etat(_))), "{r:?}");
    // Un fichier qui n'est pas un PDF est refusé.
    let r = ttm::deposer_pdf(&m.base.pool, m.racine(), m.user, "x.pdf", b"hello".to_vec()).await;
    assert!(matches!(r, Err(ErreurFacturation::Donnees(_))));
}

#[tokio::test]
async fn rien_n_est_invente_facture_bloquee() {
    let m = monde().await;
    let mut lu = lu_modele();
    lu["lignes"][0]["quantite"] = Value::Null;
    lu["lignes"][0]["montant_ht"] = Value::Null;
    let (_, r) = m.appel_lu(lu, None).await;
    let Rangement::Cree(id) = r else { panic!() };
    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(f.resume.etat, "a_verifier");
    let codes: Vec<&str> = f.alertes.iter().map(|a| a.code).collect();
    assert!(
        codes.contains(&"poids_absent") && codes.contains(&"societe_inconnue"),
        "{codes:?}"
    );
    let r = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10)).await;
    assert!(matches!(r, Err(ErreurFacturation::Donnees(_))), "{r:?}");
    // Compléter l'appel (société, tonnage) le rend facturable.
    let e = EntreeAppel {
        numero: "07-26110119".into(),
        societe_id: Some(m.societe),
        date_appel: Some(date!(2026 - 11 - 30)),
        compte: Some("401FRODIS".into()),
        periode_debut: None,
        periode_fin: None,
        conditions: None,
        total_ht: None,
        note: None,
        lignes: vec![EntreeLigneAppel {
            date_ligne: Some(date!(2026 - 11 - 17)),
            matiere: "CARTON".into(),
            quantite: Some(dec!(3.52)),
            unite: None,
            prix_tonne: Some(dec!(38)),
            montant_ht: None,
        }],
    };
    ttm::modifier(&m.base.pool, m.user, id, e).await.unwrap();
    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(f.resume.etat, "pret", "{:?}", f.alertes);
    assert_eq!(f.resume.total_ht, Some(dec!(133.76)));
    assert_eq!(f.lignes[0].unite, "T");
}

#[tokio::test]
async fn ecart_au_tarif_en_avertissement() {
    let m = monde().await;
    ttm::enregistrer_tarif(
        &m.base.pool,
        m.user,
        ttm::EntreeTarif {
            matiere: "carton".into(),
            prix_tonne: dec!(40),
            debut: None,
            fin: None,
        },
    )
    .await
    .unwrap();
    let (_, r) = m.appel_lu(lu_modele(), Some(m.societe)).await;
    let Rangement::Cree(id) = r else { panic!() };
    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    // Un avertissement ne bloque pas.
    assert_eq!(f.resume.etat, "pret");
    assert_eq!((f.resume.bloquantes, f.resume.avertissements), (0, 1));
    assert_eq!(f.alertes[0].code, "ecart_tarif");
    assert_eq!(ttm::lister_tarifs(&m.base.pool).await.unwrap().len(), 1);
}

#[tokio::test]
async fn deja_facture_hors_gmflow_et_solde_du_mois() {
    let m = monde().await;
    let (_, r) = m.appel_lu(lu_modele(), Some(m.societe)).await;
    let Rangement::Cree(id) = r else { panic!() };
    ttm::changer_statut(
        &m.base.pool,
        m.user,
        id,
        "deja_facture",
        Some("FA2612-0053".into()),
    )
    .await
    .unwrap();
    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(f.resume.etat, "deja_facture");
    assert_eq!(f.resume.facture_externe.as_deref(), Some("FA2612-0053"));
    // Jamais refacturé.
    let r = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10)).await;
    assert!(matches!(r, Err(ErreurFacturation::Etat(_))));
    // Collecte de novembre : facture reçue de TTM (153,84 HT) et son avoir (-4,00).
    for (type_doc, ht, numero) in [
        ("facture", dec!(153.84), "FV 07-26101131"),
        ("avoir", dec!(4), "AV 1"),
    ] {
        let mail: i64 = sqlx::query_scalar(
            "insert into mail (message_id, empreinte_contenu, expediteur, destinataires, objet, corps_texte, chemin_eml, sha256, taille)
             values ($1, '\\x00', 'ttm@x', '{}', 'x', '', 'x', '\\x00', 1) returning id",
        )
        .bind(format!("<{numero}>"))
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
        let pj: i64 = sqlx::query_scalar(
            "insert into piece_jointe (mail_id, rang, nom, type_mime, taille, sha256) values ($1, 1, 'f.pdf', 'application/pdf', 1, '\\x00') returning id",
        )
        .bind(mail)
        .fetch_one(&m.base.pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into document (piece_jointe_id, mail_id, sha256, etat, type, societe_id, numero, date_document,
                                   montant_ht, fournisseur_nom, fournisseur_tva)
             values ($1, $2, '\\x00', 'lu', $3, $4, $5, '2026-11-20', $6, 'TTM Environnement 54', 'FR16451274815')",
        )
        .bind(pj)
        .bind(mail)
        .bind(type_doc)
        .bind(m.societe)
        .bind(numero)
        .bind(ht)
        .execute(&m.base.pool)
        .await
        .unwrap();
    }
    let s = ttm::solde(&m.base.pool, 2026).await.unwrap();
    assert_eq!(s.len(), 1, "{s:?}");
    assert_eq!(s[0].mois, "2026-11");
    assert_eq!(s[0].collecte_ht, dec!(149.84));
    assert_eq!(s[0].rachat_ht, dec!(133.76));
    assert_eq!(s[0].solde_ht, dec!(-16.08));
    assert_eq!(s[0].appels, vec![id]);
    // Rouvert, l'appel sort du solde et attend sa facture.
    ttm::changer_statut(&m.base.pool, m.user, id, "ouvert", None)
        .await
        .unwrap();
    let s = ttm::solde(&m.base.pool, 2026).await.unwrap();
    assert_eq!((s[0].rachat_ht, s[0].appels_a_facturer), (dec!(0), 1));
    // Liste filtrée.
    let l = ttm::lister(
        &m.base.pool,
        &Filtres {
            etat: Some("a_facturer".into()),
            ..Default::default()
        },
        50,
    )
    .await
    .unwrap();
    assert_eq!(l.len(), 1);
    let l = ttm::lister(
        &m.base.pool,
        &Filtres {
            mois: Some("2026-10".into()),
            ..Default::default()
        },
        50,
    )
    .await
    .unwrap();
    assert!(l.is_empty());
}

#[tokio::test]
async fn saisie_a_la_main_comme_un_appel_lu() {
    let m = monde().await;
    let e = EntreeAppel {
        numero: "07-26030012".into(),
        societe_id: Some(m.societe),
        date_appel: Some(date!(2026 - 03 - 31)),
        compte: Some("401FRODIS".into()),
        periode_debut: Some(date!(2026 - 03 - 01)),
        periode_fin: Some(date!(2026 - 03 - 31)),
        conditions: None,
        total_ht: None,
        note: Some("rattrapage".into()),
        lignes: vec![
            EntreeLigneAppel {
                date_ligne: None,
                matiere: "CARTON".into(),
                quantite: Some(dec!(2.1)),
                unite: None,
                prix_tonne: Some(dec!(38)),
                montant_ht: None,
            },
            EntreeLigneAppel {
                date_ligne: None,
                matiere: "PLASTIQUE".into(),
                quantite: Some(dec!(0.4)),
                unite: Some("T".into()),
                prix_tonne: Some(dec!(120)),
                montant_ht: None,
            },
        ],
    };
    let id = ttm::creer(&m.base.pool, m.user, "formulaire", e)
        .await
        .unwrap();
    // Sans client TTM ni appel lu qui donne son identité : la facture dit quoi faire.
    let r = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10)).await;
    assert!(
        matches!(&r, Err(ErreurFacturation::Donnees(m)) if m.contains("client TTM")),
        "{r:?}"
    );
    sqlx::query(
        "insert into client_facture (raison_sociale, adresse, siret, tva)
         values ('TTM ENVIRONNEMENT', '297, chemin de l''écluse' || chr(10) || '54670 Custines', '45127481500013', 'FR16451274815')",
    )
    .execute(&m.base.pool)
    .await
    .unwrap();
    let f = ttm::fiche(&m.base.pool, id).await.unwrap();
    assert_eq!(f.resume.source, "formulaire");
    assert!(!f.resume.avec_pdf);
    assert_eq!(f.resume.total_ht, Some(dec!(127.80)));
    assert_eq!(f.resume.etat, "pret");
    assert!(ttm::pdf_de(&m.base.pool, m.racine(), id).await.is_err());
    // Facture sans appel joint : une seule page.
    let fid = ttm::creer_facture(&m.base.pool, m.user, id, date!(2026 - 12 - 10))
        .await
        .unwrap();
    let b = base::fiche(&m.base.pool, fid).await.unwrap();
    assert_eq!(b.lignes.len(), 2);
    assert_eq!(
        b.lignes[0].detail.as_deref(),
        Some("Appel de facture n° 07-26030012")
    );
    assert_eq!(b.periode_debut, Some(date!(2026 - 03 - 01)));
    assert_eq!(b.total_ht, dec!(127.80));
    let (pdf_facture, _) = base::pdf_de(&m.base.pool, m.racine(), fid).await.unwrap();
    assert_eq!(nombre_de_pages(&pdf_facture), 1);
}
