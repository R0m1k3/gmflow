//! PDF Factur-X des factures émises : fabriqué par Typst, relu par le lecteur de GMFlow.

use gmflow_core::facturation::cii;
use gmflow_core::facturation::modele::*;
use gmflow_core::facturation::pdf;
use gmflow_core::lecture::{pdf as lecture_pdf, xml};
use gmflow_core::montant::dec;
use time::macros::date;

pub fn ms_consultants() -> Partie {
    Partie {
        raison_sociale: "MS CONSULTANTS".into(),
        forme_juridique: Some("Société par actions simplifiée (SAS)".into()),
        capital: Some(dec!(4000)),
        rcs: Some("Nancy 429 844 004".into()),
        adresse: "23, rue de Vigneul\n54460 Liverdun".into(),
        siret: Some("42984400400037".into()),
        tva: Some("FR 00 429 844 004".into()),
        telephone: Some("06 74 09 47 86".into()),
        iban: Some("FR76 3000 4000 0100 0000 0000 000".into()),
        bic: Some("BNPAFRPP".into()),
        ..Partie::default()
    }
}

pub fn nancy_diffusion() -> Partie {
    Partie {
        raison_sociale: "NANCY DIFFUSION".into(),
        adresse: "23, rue de Vigneul\n54460 Liverdun".into(),
        siret: Some("984 518 001 00024".into()),
        tva: Some("FR45984518001".into()),
        code_client: Some("CU2412-00001".into()),
        ..Partie::default()
    }
}

pub fn rtmp_novembre(numero: Option<&str>) -> FactureAImprimer {
    FactureAImprimer {
        numero: numero.map(str::to_string),
        avoir: false,
        date_facture: date!(2026 - 12 - 01),
        date_echeance: Some(date!(2026 - 12 - 01)),
        conditions: "À réception".into(),
        categorie: Categorie::Service,
        autoliquidation: false,
        mentions: None,
        avoir_de: None,
        emetteur: ms_consultants(),
        client: nancy_diffusion(),
        lignes: vec![LigneFacture {
            designation: "RTMP - Rémunération au titre du mandat de présidence".into(),
            detail: Some("Selon protocole d'accord en date du 09 février 2024\n\nPériode du 1er au 30 Novembre 2026\nCA Novembre 2026 : 398 781,00 € TTC\nCalcul : (398 781,00 x 1.2) / 100 = 4 785,37".into()),
            quantite: dec!(1),
            unite: None,
            prix_unitaire_ht: dec!(4785.37),
            taux_tva: dec!(20),
        }],
    }
}

pub fn rachat_frouard(numero: Option<&str>) -> FactureAImprimer {
    FactureAImprimer {
        numero: numero.map(str::to_string),
        avoir: false,
        date_facture: date!(2026 - 12 - 10),
        date_echeance: Some(date!(2026 - 12 - 10)),
        conditions: "À réception".into(),
        categorie: Categorie::Livraison,
        autoliquidation: true,
        mentions: Some("Appel à facture TTM 07-26110119 du 30/11/2026.".into()),
        avoir_de: None,
        emetteur: Partie {
            raison_sociale: "FROUARD DISTRIBUTION".into(),
            forme_juridique: Some("Société par actions simplifiée (SAS)".into()),
            capital: Some(dec!(50000)),
            rcs: Some("Nancy 478 693 518".into()),
            adresse: "13, rue du Saule Gaillard\n54390 Frouard".into(),
            siret: Some("478 693 518 00050".into()),
            tva: Some("FR 28 478 693 518".into()),
            telephone: Some("03 83 67 42 90".into()),
            courriel: Some("contact@ffest.fr".into()),
            site_web: Some("www.lafoirfouille.fr".into()),
            ..Partie::default()
        },
        client: Partie {
            raison_sociale: "TTM ENVIRONNEMENT".into(),
            adresse: "297, chemin de l'écluse - ZI pré à Varois\n54670 Custines".into(),
            siret: Some("45127481500013".into()),
            tva: Some("FR16451274815".into()),
            code_client: Some("CU2410-00002".into()),
            ..Partie::default()
        },
        lignes: vec![LigneFacture {
            designation: "Carton".into(),
            detail: Some("Rachat de carton - appel à facture 07-26110119 du 30/11/2026".into()),
            quantite: dec!(3.52),
            unite: Some("T".into()),
            prix_unitaire_ht: dec!(38),
            taux_tva: dec!(0),
        }],
    }
}

fn ecrire_exemple(nom: &str, pdf: &[u8]) {
    if let Ok(dossier) = std::env::var("GMFLOW_EXEMPLES") {
        std::fs::create_dir_all(&dossier).unwrap();
        std::fs::write(format!("{dossier}/{nom}"), pdf).unwrap();
    }
}

#[test]
fn rtmp_relue_par_le_lecteur_factur_x() {
    let f = pdf::fabriquer(&rtmp_novembre(Some("FA2612-0003"))).unwrap();
    ecrire_exemple("FA2612-0003-RTMP-novembre.pdf", &f.pdf);
    assert!(f.pdf.starts_with(b"%PDF-"));
    let xml_joint = lecture_pdf::xml_facturx(&f.pdf).expect("XML Factur-X joint");
    assert_eq!(xml_joint, f.xml.unwrap().into_bytes());
    let d = xml::lire(&xml_joint).expect("XML CII lu");
    assert_eq!(d.type_doc, "facture");
    assert_eq!(d.numero.as_deref(), Some("FA2612-0003"));
    assert_eq!(d.date.as_deref(), Some("2026-12-01"));
    assert_eq!(d.echeance.as_deref(), Some("2026-12-01"));
    assert_eq!(d.montant_ht, Some(dec!(4785.37)));
    assert_eq!(d.montant_tva, Some(dec!(957.07)));
    assert_eq!(d.montant_ttc, Some(dec!(5742.44)));
    assert_eq!(d.vendeur.nom.as_deref(), Some("MS CONSULTANTS"));
    assert_eq!(d.vendeur.siret.as_deref(), Some("42984400400037"));
    assert_eq!(d.vendeur.tva.as_deref(), Some("FR00429844004"));
    assert_eq!(d.acheteur.nom.as_deref(), Some("NANCY DIFFUSION"));
    assert_eq!(d.devise.as_deref(), Some("EUR"));
    assert_eq!(d.lignes.len(), 1);
    assert_eq!(d.lignes[0].taux_tva, Some(dec!(20)));
    // Le texte du PDF porte aussi le numéro et les totaux.
    let texte = lecture_pdf::texte(&f.pdf).unwrap();
    let compact: String = texte.split_whitespace().collect();
    assert!(compact.contains("FA2612-0003"), "{texte}");
    assert!(compact.contains("5742,44"), "{texte}");
}

#[test]
fn rachat_autoliquidation_relu() {
    let f = pdf::fabriquer(&rachat_frouard(Some("FA2612-0054"))).unwrap();
    ecrire_exemple("FA2612-0054-rachat-carton-FROUARD.pdf", &f.pdf);
    let xml_joint = lecture_pdf::xml_facturx(&f.pdf).unwrap();
    let texte_xml = String::from_utf8(xml_joint.clone()).unwrap();
    assert!(texte_xml.contains("<ram:CategoryCode>AE</ram:CategoryCode>"));
    assert!(texte_xml.contains("unitCode=\"TNE\""));
    assert!(texte_xml.contains("283-2 sexies"));
    let d = xml::lire(&xml_joint).unwrap();
    assert_eq!(d.montant_ht, Some(dec!(133.76)));
    assert_eq!(d.montant_tva, Some(dec!(0)));
    assert_eq!(d.montant_ttc, Some(dec!(133.76)));
    assert_eq!(d.lignes[0].quantite, Some(dec!(3.52)));
    assert_eq!(d.lignes[0].unite.as_deref(), Some("TNE"));
    let texte = lecture_pdf::texte(&f.pdf).unwrap();
    assert!(texte.contains("Autoliquidation"), "{texte}");
}

#[test]
fn brouillon_sans_xml_ni_numero() {
    let f = pdf::fabriquer(&rtmp_novembre(None)).unwrap();
    assert!(f.xml.is_none());
    assert!(lecture_pdf::xml_facturx(&f.pdf).is_none());
    ecrire_exemple("brouillon-RTMP.pdf", &f.pdf);
}

#[test]
fn avoir_cite_la_facture_corrigee() {
    let mut a = rtmp_novembre(Some("AV2612-0004"));
    a.avoir = true;
    a.avoir_de = Some(("FA2612-0003".into(), date!(2026 - 12 - 01)));
    let f = pdf::fabriquer(&a).unwrap();
    ecrire_exemple("AV2612-0004-avoir.pdf", &f.pdf);
    let d = xml::lire(&lecture_pdf::xml_facturx(&f.pdf).unwrap()).unwrap();
    assert_eq!(d.type_doc, "avoir");
    assert_eq!(d.numero.as_deref(), Some("AV2612-0004"));
    assert!(cii::NOM_FICHIER.ends_with(".xml"));
}
