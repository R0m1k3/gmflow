//! Export des BL vers BO Phénix : quantités, prix, lots, fichiers ; recherche des articles
//! au magasin avec une fausse API.

use std::collections::HashMap;
use std::io::Cursor;

use calamine::{Data, Reader, Xlsx};
use gmflow_core::articles_magasin::{self, ArticleMagasin, Composant, Recherche, Source};
use gmflow_core::export_phenix::{
    self, COLONNES_MATRICE, COLONNES_TRAME, Cellule, Colonnes, LigneBl, Rangee,
};
use gmflow_core::montant::{Decimal, dec};
use serde_json::{Value, json};

fn val<'a>(r: &'a Rangee, col: &str) -> Option<&'a Cellule> {
    r.iter().find(|(c, _)| *c == col).map(|(_, v)| v)
}

fn num(r: &Rangee, col: &str) -> Option<Decimal> {
    match val(r, col) {
        Some(Cellule::Nombre(x)) => Some(*x),
        _ => None,
    }
}

fn txt<'a>(r: &'a Rangee, col: &str) -> Option<&'a str> {
    match val(r, col) {
        Some(Cellule::Texte(t)) => Some(t),
        _ => None,
    }
}

fn composant(codein: &str, quantite: Decimal, pa: Decimal, pv: Decimal) -> Composant {
    Composant {
        no_id: format!("n{codein}"),
        codein: Some(codein.into()),
        libelle: Some(format!("ARTICLE {codein}")),
        gencod: Some(format!("326231308{codein}")),
        reference: Some(format!("REF-{codein}")),
        quantite,
        pa: Some(pa),
        pv: Some(pv),
        eco_ht: Some(dec!(0.04)),
        famille: Some("310902".into()),
        ..Default::default()
    }
}

/// Ligne de lot : 1 lot = 1 S + 1 M + 2 L.
fn ligne_lot(prix: Option<Decimal>) -> LigneBl {
    LigneBl {
        rang: 0,
        reference: Some("03/3484".into()),
        designation: Some("BOITE PAULOWNIA LOT DE 3".into()),
        colis: Some(dec!(2.0)),
        pcb: Some(dec!(6.0)),
        prix_unitaire_ht: prix,
        ecomob_ht: Some(dec!(0.19)),
        magasin: Some(ArticleMagasin {
            par: "reference".into(),
            no_id: "132319".into(),
            codein: Some("440088".into()),
            libelle: Some("BOITE PAULOWNIA TRADI LOT DE 3".into()),
            gencod: None,
            composants: vec![
                composant("440110", dec!(1.0), dec!(2.0), dec!(4.99)),
                composant("440111", dec!(1.0), dec!(3.0), dec!(6.99)),
                composant("440112", dec!(2.0), dec!(2.0), dec!(5.99)),
            ],
        }),
        ..Default::default()
    }
}

#[test]
fn quantite_en_unites_colis_fois_pcb() {
    let l = LigneBl {
        quantite: Some(dec!(3.0)),
        colis: Some(dec!(3.0)),
        pcb: Some(dec!(12.0)),
        ..Default::default()
    };
    assert_eq!(export_phenix::unites(&l), Some(dec!(36.0)));
    let l = LigneBl {
        quantite: Some(dec!(5.0)),
        ..Default::default()
    };
    assert_eq!(export_phenix::unites(&l), Some(dec!(5.0)));
}

#[test]
fn prix_par_colis_ramene_a_l_unite() {
    // 3 colis de 12 à 24 € le colis, remise 10 % : montant 64,80 = 24 × 3 × 0,9.
    let l = LigneBl {
        colis: Some(dec!(3.0)),
        pcb: Some(dec!(12.0)),
        prix_unitaire_ht: Some(dec!(24.0)),
        remise_taux: Some(dec!(10.0)),
        montant_ht: Some(dec!(64.8)),
        ..Default::default()
    };
    assert_eq!(
        export_phenix::prix_achat(&l),
        (Some(dec!(2.0)), Some(dec!(10.0)))
    );
    // Même BL avec un prix unitaire : 36 × 2 × 0,9 = 64,80.
    let l = LigneBl {
        prix_unitaire_ht: Some(dec!(2.0)),
        ..l
    };
    assert_eq!(
        export_phenix::prix_achat(&l),
        (Some(dec!(2.0)), Some(dec!(10.0)))
    );
    // Sans prix unitaire : montant net / quantité, sans remise en plus.
    let l = LigneBl {
        quantite: Some(dec!(4.0)),
        montant_ht: Some(dec!(10.0)),
        remise_taux: Some(dec!(5.0)),
        ..Default::default()
    };
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(2.5)), None));
}

#[test]
fn prix_des_composants_reequilibres() {
    let c = ligne_lot(None).magasin.unwrap().composants;
    // Prix du magasin : 2 + 3 + 2 × 2 = 9 ; le BL dit 9 → inchangés.
    assert_eq!(
        export_phenix::prix_composants(Some(dec!(9.0)), &c),
        vec![Some(dec!(2.0)), Some(dec!(3.0)), Some(dec!(2.0))]
    );
    // Le BL dit 18 : tout double, le total redonne le prix du lot.
    let p = export_phenix::prix_composants(Some(dec!(18.0)), &c);
    assert_eq!(p, vec![Some(dec!(4.0)), Some(dec!(6.0)), Some(dec!(4.0))]);
    let total: Decimal = p.iter().zip(&c).map(|(p, c)| p.unwrap() * c.quantite).sum();
    assert_eq!(total, dec!(18));
    // Sans prix d'achat au magasin : au prorata des prix de vente.
    let sans_pa: Vec<Composant> = c
        .iter()
        .map(|x| Composant {
            pa: None,
            ..x.clone()
        })
        .collect();
    let p = export_phenix::prix_composants(Some(dec!(23.96)), &sans_pa);
    let total: Decimal = p
        .iter()
        .zip(&sans_pa)
        .map(|(p, c)| p.unwrap() * c.quantite)
        .sum();
    // Le reste d'arrondi va sur un composant en quantité 1 : le total retombe juste.
    assert_eq!(total, dec!(23.96), "{p:?}");
    // Trois composants égaux pour 10 € : 3,3333 + 3,3333 + 3,3334.
    let egaux: Vec<Composant> = (0..3)
        .map(|i| composant(&format!("44012{i}"), Decimal::ONE, dec!(1), dec!(1)))
        .collect();
    let p = export_phenix::prix_composants(Some(dec!(10)), &egaux);
    assert_eq!(
        p,
        vec![Some(dec!(3.3333)), Some(dec!(3.3333)), Some(dec!(3.3334))]
    );
    let total: Decimal = p.iter().map(|p| p.unwrap()).sum();
    assert_eq!(total, dec!(10));
    // En f64, trois tiers arrondis au dix-millième ne refont pas le prix du lot.
    let tiers = ((std::hint::black_box(10.0_f64) / 3.0) * 10_000.0).round() / 10_000.0;
    assert!(tiers * 3.0 != 10.0);
    // Sans prix du lot : ceux du magasin.
    assert_eq!(
        export_phenix::prix_composants(None, &c),
        vec![Some(dec!(2.0)), Some(dec!(3.0)), Some(dec!(2.0))]
    );
}

#[test]
fn matrice_remplace_le_lot_par_ses_composants() {
    let simple = LigneBl {
        rang: 1,
        reference: Some("AB123".into()),
        gencod: Some("3532156987418".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        remise_taux: Some(dec!(5.0)),
        ..Default::default()
    };
    let e = export_phenix::matrice(&[ligne_lot(Some(dec!(18.0))), simple], Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 4);
    let l = &e.rangees[2];
    assert_eq!(txt(l, "CODEIN"), Some("440112"));
    assert_eq!(txt(l, "REFERENCE"), Some("REF-440112"));
    // 2 colis × 6 lots × 2 par lot.
    assert_eq!(num(l, "QTECDE"), Some(dec!(24.0)));
    assert_eq!(num(l, "PA"), Some(dec!(4.0)));
    let s = &e.rangees[3];
    assert_eq!(txt(s, "GENCOD"), Some("3532156987418"));
    assert_eq!(txt(s, "CODEIN"), None);
    assert_eq!(num(s, "QTECDE"), Some(dec!(4.0)));
    assert_eq!(num(s, "PA"), Some(dec!(5.2)));
    assert_eq!(num(s, "REMISE "), Some(dec!(5.0)));
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
}

#[test]
fn trame_lot_de_vente_et_nouveau_produit() {
    let nouveau = LigneBl {
        rang: 1,
        reference: Some("XZ9".into()),
        designation: Some("LAMPE LED".into()),
        gencod: Some("3700000000013".into()),
        quantite: Some(dec!(6.0)),
        pcb: Some(dec!(6.0)),
        prix_unitaire_ht: Some(dec!(7.5)),
        taux_tva: Some(dec!(5.5)),
        deee_ht: Some(dec!(0.1)),
        pv_conseille: Some(dec!(19.99)),
        ..Default::default()
    };
    let e = export_phenix::trame(
        &[ligne_lot(Some(dec!(18.0))), nouveau],
        Some("R0041"),
        Colonnes::LesDeux,
    );
    assert_eq!(e.rangees.len(), 5);
    let mere = &e.rangees[0];
    assert_eq!(num(mere, "NUMERO LIGNE"), None);
    assert_eq!(txt(mere, "Codein"), Some("440088"));
    assert_eq!(txt(mere, "Fournisseur"), Some("R0041"));
    assert_eq!(num(mere, "NUM LOT VENTE"), None);
    // Quantité du lot (2 colis × 6) sur la ligne mère, pas sur ses composants.
    assert_eq!(num(mere, "Qté à commander"), Some(dec!(12.0)));
    let c = &e.rangees[3];
    assert_eq!(num(c, "NUMERO LIGNE"), None);
    assert_eq!(num(c, "NUM LOT VENTE"), Some(dec!(1.0)));
    assert_eq!(num(c, "QTE LOT VENTE"), Some(dec!(2.0)));
    assert_eq!(num(c, "Qté à commander"), None);
    assert_eq!(num(c, "PrixAchat"), Some(dec!(4.0)));
    assert_eq!(num(c, "Prix de Vente"), Some(dec!(5.99)));
    assert_eq!(txt(c, "CodeFamille"), Some("310902"));
    // Le BL donne de l'Ecomob pour le lot : celui du magasin pour chaque composant.
    assert_eq!(num(c, "Ecomob HT"), Some(dec!(0.04)));
    // Pas de DEEE sur le BL : 0, jamais vide.
    assert_eq!(num(c, "DEEE HT"), Some(dec!(0.0)));
    assert_eq!(num(c, "TauxTva"), None);
    let n = &e.rangees[4];
    assert_eq!(num(n, "NUMERO LIGNE"), None);
    assert_eq!(txt(n, "Codein"), None);
    assert_eq!(num(n, "PrixAchat"), Some(dec!(7.5)));
    assert_eq!(num(n, "Prix de Vente"), None);
    assert_eq!(num(n, "TauxTva"), None);
    assert_eq!(num(n, "DEEE HT"), Some(dec!(0.1)));
    assert_eq!(num(n, "Ecomob HT"), Some(dec!(0.0)));
    assert_eq!(num(n, "PV_Conseille"), Some(dec!(19.99)));
    assert_eq!(num(n, "Colisage"), Some(dec!(6.0)));
    assert_eq!(num(n, "Qté à commander"), Some(dec!(6.0)));
    // Pas un lot : pas cherché au magasin, donc pas d'alerte « inconnu ».
    assert!(
        e.alertes.iter().all(|a| a.rang != Some(1)),
        "{:?}",
        e.alertes
    );
    // Lot présumé absent du magasin : alerte.
    let inconnu = LigneBl {
        rang: 2,
        designation: Some("BOUGIES PARFUMEES X4".into()),
        ..Default::default()
    };
    let e = export_phenix::trame(&[inconnu], Some("R0041"), Colonnes::LesDeux);
    assert!(
        e.alertes
            .iter()
            .any(|a| a.rang == Some(2) && a.message.contains("lot présumé inconnu"))
    );
    // Sans code BO Phénix : alerte générale.
    let e = export_phenix::trame(&[ligne_lot(Some(dec!(18.0)))], None, Colonnes::LesDeux);
    assert!(e.alertes.iter().any(|a| a.rang.is_none()));
}

fn lire(octets: Vec<u8>) -> (Vec<String>, Vec<Vec<Data>>) {
    let mut x: Xlsx<_> = Xlsx::new(Cursor::new(octets)).unwrap();
    let noms = x.sheet_names().to_vec();
    let r = x.worksheet_range(&noms[0]).unwrap();
    (noms, r.rows().map(|l| l.to_vec()).collect())
}

#[test]
fn fichiers_aux_en_tetes_du_modele() {
    let e = export_phenix::matrice(&[ligne_lot(Some(dec!(18.0)))], Colonnes::LesDeux);
    let (onglets, lignes) = lire(export_phenix::xlsx_matrice(&e).unwrap());
    assert_eq!(onglets, vec!["Feuil1"]);
    let entetes: Vec<String> = lignes[0].iter().map(|c| c.to_string()).collect();
    assert_eq!(entetes, COLONNES_MATRICE);
    assert_eq!(entetes[5], "REMISE ");
    assert_eq!(lignes.len(), 4);
    assert_eq!(lignes[1][1], Data::String("326231308440110".into()));
    assert_eq!(lignes[1][3], Data::Float(12.0));

    let e = export_phenix::trame(
        &[ligne_lot(Some(dec!(18.0)))],
        Some("R0041"),
        Colonnes::LesDeux,
    );
    let (onglets, lignes) = lire(export_phenix::xlsx_trame(&e).unwrap());
    assert_eq!(onglets[0], "TRAME MODELE");
    assert_eq!(lignes[0].len(), COLONNES_TRAME.len());
    let col = |n: &str| COLONNES_TRAME.iter().position(|c| *c == n).unwrap();
    assert_eq!(lignes[2][col("NUM LOT VENTE")], Data::Float(1.0));
    assert_eq!(lignes[2][col("Fournisseur")], Data::String("R0041".into()));
}

// ---------- Recherche au magasin ----------

/// Fausse API : réponse par (chemin, paramètres triés) ; journal des appels.
struct Fausse {
    reponses: HashMap<String, Value>,
    appels: std::sync::Mutex<Vec<String>>,
}

fn cle(chemin: &str, params: &[(&str, &str)]) -> String {
    let mut p: Vec<String> = params.iter().map(|(k, v)| format!("{k}={v}")).collect();
    p.sort();
    format!("{chemin}?{}", p.join("&"))
}

impl Source for Fausse {
    async fn obtenir(&self, chemin: &str, params: &[(&str, &str)]) -> Result<Value, String> {
        let k = cle(chemin, params);
        self.appels.lock().unwrap().push(k.clone());
        Ok(self
            .reponses
            .get(&k)
            .cloned()
            .unwrap_or(json!({ "articles": [], "lots": [] })))
    }
}

fn fausse() -> Fausse {
    let mut r = HashMap::new();
    // Par gencod : préférentiel exact.
    r.insert(
        cle("/articles", &[("ean", "3262313080538"), ("limit", "20")]),
        json!({ "articles": [{ "no_id": "132341", "codein": "440110", "libelle1": "BOITE S", "gtin": "3262313080538" }] }),
    );
    // Par référence : le lot, sans GTIN ; un Apiflow sans filtre `ref` renverrait aussi
    // d'autres articles, écartés par la fiche.
    r.insert(
        cle(
            "/articles",
            &[("codefou", "R0041"), ("limit", "20"), ("ref", "03/3484")],
        ),
        json!({ "articles": [
            { "no_id": "999", "codein": "AUTRE", "libelle1": "SANS RAPPORT", "ref_fou_principale": "ZZ", "codefou_principal": "R0041" },
            { "no_id": "132319", "codein": "440088", "libelle1": "BOITE PAULOWNIA TRADI LOT DE 3", "gtin": null }
        ] }),
    );
    r.insert(
        cle("/articles/999", &[]),
        json!({ "fournisseurs": [{ "codefou": "R0041", "reference": "ZZ" }] }),
    );
    r.insert(
        cle("/articles/132319", &[]),
        json!({ "fournisseurs": [{ "codefou": "R0041", "reference": "03/3484 " }] }),
    );
    r.insert(
        cle("/appro/article/132319", &[]),
        json!({ "lots": [
            { "art_lot_noid": "132341", "codein": "440110", "libelle1": "BOITE S", "quantite": "1.000", "pourc_marge": null },
            { "art_lot_noid": "132343", "codein": "440112", "libelle1": "BOITE L", "quantite": "2.000", "pourc_marge": "40" }
        ] }),
    );
    for (id, codein, pa, eco) in [
        ("132341", "440110", "2.1100", "0.0400"),
        ("132343", "440112", "3.4000", null_eco()),
    ] {
        r.insert(
            cle(&format!("/articles/{id}/referentiel"), &[]),
            json!({
                "article": { "codein": codein, "libelle1": format!("BOITE {codein}"), "lib_ticket": "BOITE",
                             "eco_ht": eco, "pv_conseille": "4.9900", "nom_code": "310902" },
                "gtins": [{ "gtin": format!("326{codein}"), "preferentiel": 1 }],
                "prix": { "achat": pa, "vente_par_site": [{ "site": "000", "pv": "4.9900" }] },
                "fournisseurs": [
                    { "codefou": "X0001", "ref_fou": "AUTRE", "preference": 1 },
                    { "codefou": "R0041", "ref_fou": format!("03/3484-{codein}"), "preference": 2 }
                ]
            }),
        );
    }
    Fausse {
        reponses: r,
        appels: Default::default(),
    }
}

fn null_eco() -> &'static str {
    "0"
}

#[tokio::test]
async fn recherche_par_gencod_puis_reference_avec_detail_du_lot() {
    let s = fausse();
    let codes = vec!["R0041".to_string()];
    let mut cache = HashMap::new();

    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("3262 3130 80538".into()),
            reference: Some("03/3484-S".into()),
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap()
    .expect("trouvé par gencod");
    assert_eq!(a.par, "gencod");
    assert_eq!(a.codein.as_deref(), Some("440110"));
    assert!(a.composants.is_empty());

    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: None,
            reference: Some("03/3484".into()),
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap()
    .expect("trouvé par référence");
    assert_eq!(a.par, "reference");
    assert_eq!(a.codein.as_deref(), Some("440088"));
    assert_eq!(a.composants.len(), 2);
    let l = &a.composants[1];
    assert_eq!(l.codein.as_deref(), Some("440112"));
    assert_eq!(l.quantite, dec!(2.0));
    assert_eq!(l.pa, Some(dec!(3.4)));
    assert_eq!(l.pv, Some(dec!(4.99)));
    assert_eq!(l.eco_ht, None);
    assert_eq!(l.pourc_marge, Some(dec!(40.0)));
    assert_eq!(l.gencod.as_deref(), Some("326440112"));
    // Référence chez notre fournisseur, pas celle du fournisseur préféré.
    assert_eq!(l.reference.as_deref(), Some("03/3484-440112"));
    assert_eq!(a.composants[0].eco_ht, Some(dec!(0.04)));

    // Inconnu : rien.
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("1234567890123".into()),
            reference: Some("INCONNUE".into()),
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap();
    assert!(a.is_none());
}

#[test]
fn codes_bo_multiples() {
    assert_eq!(
        articles_magasin::codes(Some("J009, J012")),
        vec!["J009", "J012"]
    );
    assert!(articles_magasin::codes(None).is_empty());
}

/// Contre le vrai serveur : `GMFLOW_TEST_APIFLOW=https://api.ffnancy.fr` et
/// `GMFLOW_TEST_APIFLOW_CLE`, puis `cargo test -- --ignored vrai_serveur`.
#[tokio::test]
#[ignore]
async fn vrai_serveur() {
    let (Ok(adresse), Ok(cle)) = (
        std::env::var("GMFLOW_TEST_APIFLOW"),
        std::env::var("GMFLOW_TEST_APIFLOW_CLE"),
    ) else {
        return;
    };
    let s = articles_magasin::Http::new(&adresse, Some(cle));
    let codes = vec!["R0041".to_string()];
    let mut cache = HashMap::new();
    for (g, r) in [(Some("3262313080538"), None), (None, Some("03/3484"))] {
        let a = articles_magasin::chercher(
            &s,
            &Recherche {
                gencod: g.map(Into::into),
                reference: r.map(Into::into),
            },
            &codes,
            &mut cache,
        )
        .await
        .unwrap();
        println!(
            "{g:?} {r:?} => {}",
            serde_json::to_string_pretty(&a).unwrap()
        );
    }
}

#[test]
fn hors_lot_ni_codein_ni_donnees_du_magasin() {
    // Article retrouvé au magasin, mais le BL n'imprime pas son gencod : rien du magasin.
    let l = LigneBl {
        rang: 0,
        reference: Some("AB123".into()),
        designation: Some("SEAU".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        magasin: Some(ArticleMagasin {
            par: "reference".into(),
            no_id: "1".into(),
            codein: Some("565000".into()),
            libelle: Some("SEAU 10 L".into()),
            gencod: Some("3532156987418".into()),
            composants: Vec::new(),
        }),
        ..Default::default()
    };
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    let r = &m.rangees[0];
    assert_eq!(txt(r, "CODEIN"), None);
    assert_eq!(txt(r, "GENCOD"), None);
    assert_eq!(txt(r, "REFERENCE"), Some("AB123"));
    assert!(m.alertes.is_empty(), "{:?}", m.alertes);
    let t = export_phenix::trame(&[l], Some("R0041"), Colonnes::LesDeux);
    let r = &t.rangees[0];
    assert_eq!(txt(r, "Codein"), None);
    assert_eq!(txt(r, "Gencod"), None);
    assert_eq!(txt(r, "LIBELLE"), Some("SEAU"));
}

#[test]
fn lots_presumes_selon_la_designation() {
    for d in [
        "BOITE PAULOWNIA LOT DE 3",
        "Lot 2 bougies",
        "BOUGIES PARFUMEES X4",
        "Verre x 6",
        "Assiette 4X",
        "Torchons (x3)",
        "SET 2x COUSSINS",
        "SET DE 3 BOITES METAL",
        "set table bambou",
    ] {
        assert!(articles_magasin::semble_lot(Some(d)), "{d}");
    }
    for d in [
        "Porte Billets Mariage Félicitations",
        "CADRE 30x40",
        "Tapis 60 X 90 cm",
        "LAMPE LED",
        "Lotion mains",
        "Box Xmas",
        "Pilotis",
        "SETTER LED",
        "BOUGIE SET",
    ] {
        assert!(!articles_magasin::semble_lot(Some(d)), "{d}");
    }
    assert!(!articles_magasin::semble_lot(None));
}

/// Une ligne « SET … » trouvée au magasin sans composants est un produit unique : traitée
/// comme les autres (rien du magasin, pas d'alerte) ; sans aucune éco-participation, DEEE et
/// Ecomob à 0.
#[test]
fn set_produit_unique_comme_les_autres() {
    let l = LigneBl {
        rang: 0,
        reference: Some("ST-12".into()),
        designation: Some("SET DE TABLE BAMBOU".into()),
        gencod: Some("3700000000020".into()),
        quantite: Some(dec!(12.0)),
        prix_unitaire_ht: Some(dec!(1.2)),
        magasin: Some(ArticleMagasin {
            par: "gencod".into(),
            no_id: "9001".into(),
            codein: Some("550001".into()),
            libelle: Some("SET DE TABLE BAMBOU".into()),
            gencod: Some("3700000000020".into()),
            composants: Vec::new(),
        }),
        ..Default::default()
    };
    let t = export_phenix::trame(std::slice::from_ref(&l), Some("R0041"), Colonnes::LesDeux);
    assert_eq!(t.rangees.len(), 1);
    let r = &t.rangees[0];
    assert_eq!(txt(r, "Codein"), None);
    assert_eq!(num(r, "PrixAchat"), Some(dec!(1.2)));
    assert_eq!(
        (num(r, "DEEE HT"), num(r, "Ecomob HT")),
        (Some(dec!(0.0)), Some(dec!(0.0)))
    );
    assert!(t.alertes.is_empty(), "{:?}", t.alertes);
}

/// Colonnes réglées sur la fiche fournisseur : référence seule ou gencod seul.
#[test]
fn colonnes_reference_ou_gencod_selon_le_fournisseur() {
    let l = LigneBl {
        rang: 0,
        reference: Some("AB123".into()),
        designation: Some("LAMPE LED".into()),
        gencod: Some("3532156987418".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        ..Default::default()
    };
    let un = std::slice::from_ref(&l);
    let m = export_phenix::matrice(un, Colonnes::Reference);
    assert_eq!(txt(&m.rangees[0], "REFERENCE"), Some("AB123"));
    assert_eq!(txt(&m.rangees[0], "GENCOD"), None);
    let t = export_phenix::trame(un, Some("R0041"), Colonnes::Gencod);
    assert_eq!(txt(&t.rangees[0], "Ref Fournisseur"), None);
    assert_eq!(txt(&t.rangees[0], "Gencod"), Some("3532156987418"));
    let t = export_phenix::trame(un, Some("R0041"), Colonnes::LesDeux);
    assert_eq!(txt(&t.rangees[0], "Ref Fournisseur"), Some("AB123"));
    assert_eq!(txt(&t.rangees[0], "Gencod"), Some("3532156987418"));
    // Gencod seul demandé mais absent du BL : alerte.
    let sans = LigneBl {
        gencod: None,
        ..l.clone()
    };
    let m = export_phenix::matrice(&[sans], Colonnes::Gencod);
    assert_eq!(txt(&m.rangees[0], "REFERENCE"), None);
    assert!(
        m.alertes
            .iter()
            .any(|a| a.message.contains("pas de gencod"))
    );
    // Composants d'un lot : codes du magasin quel que soit le réglage.
    let m = export_phenix::matrice(&[ligne_lot(Some(dec!(18.0)))], Colonnes::Gencod);
    assert_eq!(txt(&m.rangees[2], "REFERENCE"), Some("REF-440112"));
    assert_eq!(Colonnes::depuis(Some("ref")), Colonnes::Reference);
    assert_eq!(Colonnes::depuis(None), Colonnes::LesDeux);
}

#[test]
fn gencod_a_la_cle_fausse_laisse_vide_et_signale() {
    let l = LigneBl {
        rang: 0,
        reference: Some("AB123".into()),
        designation: Some("SEAU".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        gencod: Some("3532156987412".into()),
        ..Default::default()
    };
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    assert_eq!(txt(&m.rangees[0], "GENCOD"), None);
    assert_eq!(txt(&m.rangees[0], "REFERENCE"), Some("AB123"));
    assert_eq!(m.alertes.len(), 1, "{:?}", m.alertes);
    assert!(m.alertes[0].message.contains("« 3532156987412 » invalide"));
    let t = export_phenix::trame(std::slice::from_ref(&l), Some("R0041"), Colonnes::LesDeux);
    assert_eq!(txt(&t.rangees[0], "Gencod"), None);
    // Gencod non repris pour ce fournisseur : pas d'alerte.
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::Reference);
    assert!(m.alertes.is_empty(), "{:?}", m.alertes);
}

#[test]
fn quantite_differente_de_colis_fois_pcb_signalee() {
    // 12 unités livrées, mais 12 lu aussi comme nombre de colis de 6 : 72 exportés, alerte.
    let l = LigneBl {
        rang: 0,
        designation: Some("BOL".into()),
        reference: Some("B1".into()),
        quantite: Some(dec!(12.0)),
        colis: Some(dec!(12.0)),
        pcb: Some(dec!(6.0)),
        prix_unitaire_ht: Some(dec!(1.0)),
        ..Default::default()
    };
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    assert_eq!(num(&m.rangees[0], "QTECDE"), Some(dec!(72.0)));
    assert_eq!(m.alertes.len(), 1, "{:?}", m.alertes);
    assert!(
        m.alertes[0]
            .message
            .contains("quantité imprimée 12 mais colis × PCB = 12 × 6 = 72"),
        "{}",
        m.alertes[0].message
    );
    // Quantité égale à colis × PCB : rien.
    let l = LigneBl {
        quantite: Some(dec!(72.0)),
        ..l
    };
    assert!(
        export_phenix::matrice(&[l], Colonnes::LesDeux)
            .alertes
            .is_empty()
    );
}

#[test]
fn trame_designations_en_majuscules() {
    // Désignation du BL en minuscules : la trame l'écrit en majuscules, accents gardés ; la
    // matrice n'a pas de désignation.
    let l = LigneBl {
        rang: 0,
        reference: Some("AB124".into()),
        designation: Some("Sèche-linge pliant bambou".into()),
        quantite: Some(dec!(2.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        ..Default::default()
    };
    let t = export_phenix::trame(&[l], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(
        txt(&t.rangees[0], "LIBELLE"),
        Some("SÈCHE-LINGE PLIANT BAMBOU")
    );
    // Lot : la ligne mère et ses composants aussi.
    let mut lot = ligne_lot(Some(dec!(30.0)));
    lot.designation = Some("Boite paulownia lot de 3".into());
    if let Some(m) = lot.magasin.as_mut() {
        m.composants[0].libelle = Some("Boite paulownia S".into());
    }
    let t = export_phenix::trame(&[lot], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(
        txt(&t.rangees[0], "LIBELLE"),
        Some("BOITE PAULOWNIA LOT DE 3")
    );
    assert_eq!(txt(&t.rangees[1], "LIBELLE"), Some("BOITE PAULOWNIA S"));
}

#[test]
fn trame_commune_de_plusieurs_bl() {
    // Deux BL d'une même facture : un seul fichier, BL après BL ; le lot du second garde son
    // n° de ligne mère dans le fichier commun.
    let seau = LigneBl {
        rang: 0,
        reference: Some("AB123".into()),
        designation: Some("Seau".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        ..Default::default()
    };
    let sans_quantite = LigneBl {
        rang: 1,
        reference: Some("AB124".into()),
        designation: Some("Pelle".into()),
        prix_unitaire_ht: Some(dec!(3.0)),
        ..Default::default()
    };
    let pieces = [
        export_phenix::PieceTrame {
            numero: Some("BL 1".into()),
            lignes: vec![seau.clone(), sans_quantite.clone()],
        },
        export_phenix::PieceTrame {
            numero: Some("1136888".into()),
            lignes: vec![ligne_lot(Some(dec!(30.0))), sans_quantite],
        },
    ];
    let t = export_phenix::trame_commune(&pieces, Some(0), Some("R0041"), Colonnes::LesDeux);
    let seule = export_phenix::trame(&pieces[1].lignes, Some("R0041"), Colonnes::LesDeux);
    assert_eq!(t.rangees.len(), 2 + seule.rangees.len());
    assert_eq!(txt(&t.rangees[0], "LIBELLE"), Some("SEAU"));
    assert_eq!(txt(&t.rangees[1], "LIBELLE"), Some("PELLE"));
    // Ligne mère du lot = 3e ligne du fichier commun.
    assert_eq!(num(&t.rangees[3], "NUM LOT VENTE"), Some(dec!(3)));
    assert!(
        t.rangees
            .iter()
            .all(|r| txt(r, "Fournisseur") == Some("R0041"))
    );
    // Alerte de la pièce ouverte : son rang ; celle de l'autre BL : le n° du BL dans le message.
    let a: Vec<_> = t
        .alertes
        .iter()
        .filter(|a| a.message.contains("quantité absente"))
        .collect();
    assert_eq!(a.len(), 2, "{:?}", t.alertes);
    assert_eq!(a[0].rang, Some(1));
    assert_eq!(a[1].rang, None);
    assert_eq!(
        a[1].message,
        "BL 1136888, ligne 2 (Pelle) : quantité absente"
    );
}
