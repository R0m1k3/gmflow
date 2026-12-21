//! Export des BL vers BO Phénix : quantités, prix, lots, fichiers ; recherche des articles
//! au magasin avec une fausse API.

use std::collections::HashMap;
use std::io::Cursor;

use calamine::{Data, Reader, Xlsx};
use gmflow_core::articles_magasin::{self, ArticleMagasin, Composant, Recherche, Source};
use gmflow_core::export_phenix::{
    self, COLONNES_MATRICE, COLONNES_TRAME, Cellule, Colonnes, LigneBl, Ouverte, PieceTrame,
    Rangee, ReglagesTrame,
};
use gmflow_core::lecture::extraction::Enfant;
use gmflow_core::lots::{self, DecisionLot, EnfantLot, EtatLot, OrigineEnfants};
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
fn matrice_garde_la_ligne_du_lot() {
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
    assert_eq!(e.rangees.len(), 2);
    let l = &e.rangees[0];
    assert_eq!(txt(l, "CODEIN"), None);
    assert_eq!(txt(l, "REFERENCE"), Some("03/3484"));
    // 2 colis × 6 lots.
    assert_eq!(num(l, "QTECDE"), Some(dec!(12.0)));
    assert_eq!(num(l, "PA"), Some(dec!(18.0)));
    let s = &e.rangees[1];
    assert_eq!(txt(s, "GENCOD"), Some("3532156987418"));
    assert_eq!(txt(s, "CODEIN"), None);
    assert_eq!(num(s, "QTECDE"), Some(dec!(4.0)));
    assert_eq!(num(s, "PA"), Some(dec!(5.2)));
    assert_eq!(num(s, "REMISE "), Some(dec!(5.0)));
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
}

/// La trame reprend toute la pièce, connue du magasin ou non : le lot qui existe avec ses
/// composants (sa ligne seule), le nouvel article et l'article connu (sans Codein).
#[test]
fn trame_complete_connus_compris() {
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
    let connu = LigneBl {
        rang: 2,
        reference: Some("AB123".into()),
        designation: Some("SEAU".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        magasin: Some(article("565000")),
        ..Default::default()
    };
    let lignes = [ligne_lot(Some(dec!(18.0))), nouveau, connu];
    let e = export_phenix::trame(&lignes, Some("R0041"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 3);
    for (i, r) in e.rangees.iter().enumerate() {
        assert_eq!(num(r, "NUMERO LIGNE"), Some(Decimal::from(i + 1)));
        assert_eq!(txt(r, "Codein"), None);
        assert_eq!(num(r, "NUMERO DE LOT"), None);
    }
    assert_eq!(txt(&e.rangees[2], "LIBELLE"), Some("SEAU"));
    assert_eq!(num(&e.rangees[2], "Qté à commander"), Some(dec!(4.0)));
    let n = &e.rangees[1];
    assert_eq!(num(n, "NUMERO DE LOT"), None);
    assert_eq!(txt(n, "Codein"), None);
    assert_eq!(txt(n, "Fournisseur"), Some("R0041"));
    assert_eq!(num(n, "PrixAchat"), Some(dec!(7.5)));
    assert_eq!(num(n, "Prix de Vente"), None);
    assert_eq!(num(n, "TauxTva"), None);
    assert_eq!(num(n, "DEEE HT"), Some(dec!(0.1)));
    assert_eq!(num(n, "Ecomob HT"), Some(dec!(0.0)));
    assert_eq!(num(n, "PV_Conseille"), Some(dec!(19.99)));
    assert_eq!(num(n, "Colisage"), Some(dec!(6.0)));
    assert_eq!(num(n, "Qté à commander"), Some(dec!(6.0)));
    assert_eq!(e.fonds, vec![None, None, None]);
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
    let l = lots::analyser(&lignes);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].etat, EtatLot::Existe);
    assert!(!l[0].a_decider());
    // Sans code BO Phénix : alerte générale.
    let e = export_phenix::trame(&lignes, None, Colonnes::LesDeux);
    assert!(e.alertes.iter().any(|a| a.rang.is_none()));
}

fn article(codein: &str) -> ArticleMagasin {
    ArticleMagasin {
        par: "gencod".into(),
        no_id: format!("n{codein}"),
        codein: Some(codein.into()),
        libelle: Some(format!("ARTICLE {codein}")),
        gencod: None,
        composants: Vec::new(),
    }
}

fn fille(gencod: &str, designation: &str, pa: Option<Decimal>, pv: Option<Decimal>) -> Enfant {
    Enfant {
        gencod: Some(gencod.into()),
        designation: Some(designation.into()),
        prix_achat_ht: pa,
        pv_conseille: pv,
    }
}

/// Lot JJA : le BL donne ses composants (dans le désordre, la ligne du lot répétée, un
/// composant en double).
fn malle(decision: Option<bool>) -> LigneBl {
    LigneBl {
        id: 41,
        rang: 0,
        reference: Some("222968A".into()),
        designation: Some("MALLE PU BONIE TAUPE X3".into()),
        gencod: Some("3560231320164".into()),
        quantite: Some(dec!(1)),
        pcb: Some(dec!(1)),
        prix_unitaire_ht: Some(dec!(60)),
        ecomob_ht: Some(dec!(2.31)),
        pv_conseille: Some(dec!(129.97)),
        enfants: vec![
            fille(
                "3560231320164",
                "MALLE PU BONIE TAUPE X3",
                Some(dec!(60)),
                Some(dec!(129.97)),
            ),
            fille(
                "3560231341237",
                "MALLE L",
                Some(dec!(27.69)),
                Some(dec!(59.99)),
            ),
            fille(
                "3560231341213",
                "MALLE S",
                Some(dec!(13.84)),
                Some(dec!(29.99)),
            ),
            fille(
                "3560231341220",
                "MALLE M",
                Some(dec!(18.46)),
                Some(dec!(39.99)),
            ),
            fille(
                "3560231341220",
                "MALLE M",
                Some(dec!(18.46)),
                Some(dec!(39.99)),
            ),
        ],
        decision: decision.map(|creer| DecisionLot {
            creer,
            enfants: None,
        }),
        ..Default::default()
    }
}

#[test]
fn lot_jja_cree_dans_la_trame() {
    // Pas encore décidé : à décider, la mère seule dans la trame avec une alerte.
    let l = lots::analyser(&[malle(None)]);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].etat, EtatLot::Nouveau);
    assert_eq!(l[0].origine, Some(OrigineEnfants::Fournisseur));
    assert!(l[0].a_decider());
    // T1 = le plus petit (prix d'achat croissant) ; 13,84 + 18,46 + 27,69 = 59,99 : le
    // centime manquant va sur le plus grand.
    let pa: Vec<_> = l[0].enfants.iter().map(|e| e.prix_achat_ht).collect();
    assert_eq!(
        pa,
        [Some(dec!(13.84)), Some(dec!(18.46)), Some(dec!(27.70))]
    );
    let e = export_phenix::trame(&[malle(None)], Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 1);
    assert!(
        e.alertes
            .iter()
            .any(|a| a.message.contains("lot à décider"))
    );

    // Créé : la mère puis T1, T2, T3, sur le même fond.
    let e = export_phenix::trame(&[malle(Some(true))], Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 4);
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
    let m = &e.rangees[0];
    assert_eq!(num(m, "NUMERO LIGNE"), Some(dec!(1)));
    assert_eq!(num(m, "NUMERO DE LOT"), None);
    assert_eq!(num(m, "Qté à commander"), Some(dec!(1)));
    assert_eq!(num(m, "PrixAchat"), Some(dec!(60)));
    assert_eq!(num(m, "Ecomob HT"), Some(dec!(2.31)));
    let t1 = &e.rangees[1];
    assert_eq!(num(t1, "NUMERO LIGNE"), Some(dec!(2)));
    assert_eq!(num(t1, "NUMERO DE LOT"), Some(dec!(1)));
    assert_eq!(txt(t1, "Ref Fournisseur"), Some("222968A/1"));
    assert_eq!(txt(t1, "LIBELLE"), Some("MALLE PU BONIE TAUPE T1"));
    assert_eq!(txt(t1, "Gencod"), Some("3560231341213"));
    assert_eq!(txt(t1, "Fournisseur"), Some("J009"));
    assert_eq!(num(t1, "Colisage"), Some(dec!(1)));
    assert_eq!(num(t1, "PrixAchat"), Some(dec!(13.84)));
    assert_eq!(num(t1, "PV_Conseille"), Some(dec!(29.99)));
    // Ni quantité (elle est sur la mère) ni éco-participation (Phénix la calcule).
    assert_eq!(num(t1, "Qté à commander"), None);
    assert_eq!(num(t1, "DEEE HT"), None);
    assert_eq!(num(t1, "Ecomob HT"), None);
    let t3 = &e.rangees[3];
    assert_eq!(txt(t3, "Ref Fournisseur"), Some("222968A/3"));
    assert_eq!(txt(t3, "LIBELLE"), Some("MALLE PU BONIE TAUPE T3"));
    assert_eq!(num(t3, "PrixAchat"), Some(dec!(27.70)));
    let f = Some(export_phenix::FONDS_LOTS[0]);
    assert_eq!(e.fonds, vec![f; 4]);

    // Ne pas créer : la mère seule, comme un article.
    let e = export_phenix::trame(&[malle(Some(false))], Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 1);
    assert_eq!(e.fonds, vec![None]);
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
}

/// Deux lots créés à la suite : deux fonds différents ; les lignes qui suivent sans fond.
#[test]
fn chaque_lot_cree_sur_son_fond() {
    let mut b = malle(Some(true));
    b.id = 42;
    b.rang = 1;
    b.reference = Some("222968B".into());
    b.gencod = Some("3560231320119".into());
    b.enfants = vec![
        fille("3560231341244", "MALLE S", Some(dec!(13.84)), None),
        fille("3560231341251", "MALLE M", Some(dec!(18.46)), None),
        fille("3560231341268", "MALLE L", Some(dec!(27.69)), None),
    ];
    let seau = LigneBl {
        rang: 2,
        reference: Some("AB123".into()),
        designation: Some("SEAU".into()),
        quantite: Some(dec!(4.0)),
        prix_unitaire_ht: Some(dec!(5.2)),
        ..Default::default()
    };
    let e = export_phenix::trame(
        &[malle(Some(true)), b, seau],
        Some("J009"),
        Colonnes::LesDeux,
    );
    assert_eq!(e.rangees.len(), 9);
    let [a, b, ..] = export_phenix::FONDS_LOTS;
    assert_eq!(e.fonds[..4], [Some(a); 4]);
    assert_eq!(e.fonds[4..8], [Some(b); 4]);
    assert_eq!(e.fonds[8], None);
    // Le second lot : sa mère est la 5e ligne.
    assert_eq!(num(&e.rangees[5], "NUMERO DE LOT"), Some(dec!(5)));
    assert_eq!(num(&e.rangees[8], "NUMERO LIGNE"), Some(dec!(9)));
}

/// Fournisseur sans détail : GMFlow propose les composants (nombre lu dans la désignation,
/// prix répartis selon la taille, T1 le plus petit) ; l'utilisateur peut les corriger.
#[test]
fn lot_sans_detail_proposition_puis_saisie() {
    let mut l = LigneBl {
        id: 7,
        rang: 0,
        reference: Some("PAN-3".into()),
        designation: Some("LOT DE 3 PANIERS JACINTHE".into()),
        quantite: Some(dec!(2)),
        prix_unitaire_ht: Some(dec!(12)),
        pv_conseille: Some(dec!(29.99)),
        ..Default::default()
    };
    let p = lots::analyser(std::slice::from_ref(&l));
    assert_eq!(p[0].etat, EtatLot::Nouveau);
    assert_eq!(p[0].origine, Some(OrigineEnfants::Propose));
    let pa: Vec<_> = p[0]
        .enfants
        .iter()
        .map(|e| e.prix_achat_ht.unwrap())
        .collect();
    assert_eq!(pa, [dec!(2), dec!(4), dec!(6)]);
    let pv: Vec<_> = p[0]
        .enfants
        .iter()
        .map(|e| e.pv_conseille.unwrap())
        .collect();
    assert_eq!(pv, [dec!(5), dec!(10), dec!(14.99)]);
    // Corrigé par l'utilisateur : deux composants seulement, ses prix.
    l.decision = Some(DecisionLot {
        creer: true,
        enfants: Some(vec![
            EnfantLot {
                gencod: Some("3700000000013".into()),
                prix_achat_ht: Some(dec!(5)),
                ..Default::default()
            },
            EnfantLot {
                prix_achat_ht: Some(dec!(7)),
                ..Default::default()
            },
        ]),
    });
    let p = lots::analyser(std::slice::from_ref(&l));
    assert_eq!(p[0].origine, Some(OrigineEnfants::Saisi));
    let e = export_phenix::trame(&[l], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 3);
    assert_eq!(txt(&e.rangees[1], "Gencod"), Some("3700000000013"));
    assert_eq!(txt(&e.rangees[2], "Gencod"), None);
    assert_eq!(
        txt(&e.rangees[2], "LIBELLE"),
        Some("LOT DE 3 PANIERS JACINTHE T2")
    );
    assert_eq!(num(&e.rangees[2], "PrixAchat"), Some(dec!(7)));
}

#[test]
fn nombre_d_articles_dans_la_designation() {
    for (d, n) in [
        ("LOT DE 3 PANIERS", Some(3)),
        ("Lot 2 bougies", Some(2)),
        ("BOUGIES PARFUMEES X4", Some(4)),
        ("Verre x 6", Some(6)),
        ("Assiette 4X", Some(4)),
        ("Torchons (x3)", Some(3)),
        ("SET DE 3 BOITES METAL", Some(3)),
        ("SET BOITE 3P RECT NR STEMY", Some(3)),
        ("CAGETTE BOIS YLIAS NAT X6", Some(6)),
        ("PANIER 30X40 LOT DE 2", Some(2)),
        ("set table bambou", None),
        ("LOT DE 1", None),
    ] {
        assert_eq!(lots::nombre_dans(d), n, "{d}");
    }
}

/// Le fournisseur détaille ses articles (une ligne a des filles) mais pas ce lot présumé : lot
/// de produits identiques, pas de délotage (Phénix le refuse), aucune décision attendue.
/// Filles sans prix : un assortiment, pas un lot.
#[test]
fn lot_identique_et_assortiment() {
    let pack = LigneBl {
        id: 1,
        rang: 0,
        reference: Some("116301".into()),
        designation: Some("BGE LED NAMI CP X2 BLC".into()),
        gencod: Some("3560238586099".into()),
        quantite: Some(dec!(48)),
        prix_unitaire_ht: Some(dec!(0.5)),
        ..Default::default()
    };
    let assortiment = LigneBl {
        id: 2,
        rang: 1,
        reference: Some("209777".into()),
        designation: Some("BTE RONDES NOEL ASS".into()),
        gencod: Some("3560231165802".into()),
        quantite: Some(dec!(24)),
        prix_unitaire_ht: Some(dec!(1.65)),
        enfants: vec![
            fille("3560231323417", "ROUGE", None, None),
            fille("3560231323424", "PAIN D'EPICE", None, None),
        ],
        ..Default::default()
    };
    let lignes = [pack, assortiment];
    let l = lots::analyser(&lignes);
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].etat, EtatLot::Identique);
    assert!(!l[0].a_decider());
    let e = export_phenix::trame(&lignes, Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 2);
    assert!(e.fonds.iter().all(Option::is_none));
    assert!(e.alertes.is_empty(), "{:?}", e.alertes);
}

/// Lot connu du magasin mais sans composants : le magasin le vend comme un seul article, rien
/// n'est demandé (décision de Michael, 16 décembre 2026) ; délotage possible, la mère garde
/// alors son code article.
#[test]
fn lot_connu_sans_composants() {
    let mut l = malle(None);
    l.magasin = Some(article("504686"));
    let p = lots::analyser(std::slice::from_ref(&l));
    assert_eq!(p[0].etat, EtatLot::SansComposants);
    assert!(!p[0].a_decider());
    // Rien décidé : une seule rangée, sans alerte de lot.
    let e = export_phenix::trame(std::slice::from_ref(&l), Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 1);
    assert_eq!(txt(&e.rangees[0], "Codein"), None);
    assert!(
        !e.alertes
            .iter()
            .any(|a| a.message.contains("lot à décider")),
        "{:?}",
        e.alertes
    );
    l.decision = Some(DecisionLot {
        creer: true,
        enfants: None,
    });
    let e = export_phenix::trame(&[l], Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 4);
    assert_eq!(txt(&e.rangees[0], "Codein"), Some("504686"));
    assert_eq!(txt(&e.rangees[1], "Codein"), None);
}

/// Un article présent deux fois sur le BL (deux lignes de commande) : créé une fois, avec la
/// quantité des deux lignes ; la matrice garde les deux lignes.
#[test]
fn article_en_double_cree_une_fois() {
    let pouf = LigneBl {
        rang: 0,
        reference: Some("214294A".into()),
        designation: Some("POUF XL COMP COTL MUZI BLC".into()),
        gencod: Some("3560231319533".into()),
        quantite: Some(dec!(4)),
        pcb: Some(dec!(1)),
        prix_unitaire_ht: Some(dec!(25)),
        ..Default::default()
    };
    let lignes = [pouf.clone(), LigneBl { rang: 1, ..pouf }];
    let e = export_phenix::trame(&lignes, Some("J009"), Colonnes::LesDeux);
    assert_eq!(e.rangees.len(), 1);
    assert_eq!(num(&e.rangees[0], "Qté à commander"), Some(dec!(8)));
    assert_eq!(
        export_phenix::matrice(&lignes, Colonnes::LesDeux)
            .rangees
            .len(),
        2
    );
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
    assert_eq!(lignes.len(), 2);
    assert_eq!(lignes[1][2], Data::String("03/3484".into()));
    assert_eq!(lignes[1][3], Data::Float(12.0));

    let e = export_phenix::trame(&[malle(Some(true))], Some("J009"), Colonnes::LesDeux);
    let octets = export_phenix::xlsx_trame(&e).unwrap();
    let (onglets, lignes) = lire(octets);
    assert_eq!(onglets[0], "TRAME MODELE");
    assert_eq!(lignes[0].len(), COLONNES_TRAME.len());
    assert_eq!(lignes.len(), 5);
    let col = |n: &str| COLONNES_TRAME.iter().position(|c| *c == n).unwrap();
    assert_eq!(lignes[1][col("NUMERO LIGNE")], Data::Float(1.0));
    assert_eq!(lignes[2][col("NUMERO DE LOT")], Data::Float(1.0));
    assert_eq!(lignes[2][col("Fournisseur")], Data::String("J009".into()));
    assert_eq!(
        lignes[2][col("Ref Fournisseur")],
        Data::String("222968A/1".into())
    );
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
            designation: None,
            lot: true,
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
            designation: None,
            lot: true,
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
    // Pas un lot : ses composants ne sont pas demandés.
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: None,
            reference: Some("03/3484".into()),
            designation: None,
            lot: false,
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap()
    .expect("trouvé par référence");
    assert!(a.composants.is_empty());

    // Inconnu : rien.
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("1234567890123".into()),
            reference: Some("INCONNUE".into()),
            designation: None,
            lot: true,
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap();
    assert!(a.is_none());
}

/// Facture JJA JJASA26FAC0170716 : le gencod du « Lot de 4 boîtes Bonie PU kaki » mène à
/// l'ancienne fiche (réf. « 222970B. », sans composants) ; le lot a été recréé au magasin sous
/// un autre article sans gencod (réf. 222970B), avec ses 4 composants. Le filtre `ref` n'est
/// pas appliqué par le serveur : le lot est retrouvé par son libellé chez le fournisseur.
#[tokio::test]
async fn lot_recree_sous_un_autre_article_que_celui_du_gencod() {
    let mut r = HashMap::new();
    r.insert(
        cle("/articles", &[("ean", "3560231319915"), ("limit", "20")]),
        json!({ "articles": [{ "no_id": "190399", "codein": "498206", "libelle1": "BOITE PU BONIE KAKI X4",
                               "gtin": "3560231319915", "ref_fou_principale": "222970B.", "codefou_principal": "J009" }] }),
    );
    r.insert(cle("/appro/article/190399", &[]), json!({ "lots": [] }));
    // Serveur sans filtre `ref` : n'importe quels articles, écartés par leur fiche.
    r.insert(
        cle("/articles", &[("codefou", "J009"), ("limit", "20"), ("ref", "222970B")]),
        json!({ "articles": [{ "no_id": "999", "codein": "AUTRE", "libelle1": "SANS RAPPORT", "ref_fou_principale": "ZZ", "codefou_principal": "J009" }] }),
    );
    r.insert(
        cle("/articles/999", &[]),
        json!({ "fournisseurs": [{ "codefou": "J009", "reference": "ZZ" }] }),
    );
    r.insert(
        cle(
            "/articles",
            &[("codefou", "J009"), ("limit", "20"), ("search", "Lot de 4 boîtes Bonie PU kaki")],
        ),
        json!({ "articles": [
            { "no_id": "195311", "codein": "503118", "libelle1": "Lot de 4 boîtes Bonie PU kaki", "gtin": null,
              "ref_fou_principale": "222970B", "codefou_principal": "J009" },
            { "no_id": "195310", "codein": "503117", "libelle1": "Lot de 4 boîtes Bonie PU taupe", "gtin": null,
              "ref_fou_principale": "222970A", "codefou_principal": "J009" }
        ] }),
    );
    let composants_bonie: Vec<Value> = ["S", "M", "L", "XL"]
        .iter()
        .enumerate()
        .map(|(i, t)| {
            json!({
                "art_lot_noid": format!("19533{}", 8 + i), "codein": format!("50314{}", 5 + i),
                "libelle1": format!("BOITE PU BONIE KAKI {t}"), "quantite": "1.000"
            })
        })
        .collect();
    r.insert(
        cle("/appro/article/195311", &[]),
        json!({ "lots": composants_bonie }),
    );
    let s = Fausse {
        reponses: r,
        appels: Default::default(),
    };
    let codes = vec!["J009".to_string()];
    let mut cache = HashMap::new();
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("3560231319915".into()),
            reference: Some("222970B".into()),
            designation: Some("Lot de 4  boîtes Bonie PU kaki".into()),
            lot: true,
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap()
    .expect("trouvé");
    assert_eq!(a.codein.as_deref(), Some("503118"));
    assert_eq!(a.par, "designation");
    assert_eq!(a.composants.len(), 4);

    // Pas présumé lot : l'article du gencod reste, sans autre recherche.
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("3560231319915".into()),
            reference: Some("222970B".into()),
            designation: Some("BOITE PU BONIE KAKI".into()),
            lot: false,
        },
        &codes,
        &mut cache,
    )
    .await
    .unwrap()
    .expect("trouvé");
    assert_eq!(a.codein.as_deref(), Some("498206"));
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
                designation: None,
                lot: true,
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
    // Connu du magasin : dans la trame quand même, sans Codein.
    let t = export_phenix::trame(&[l], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(t.rangees.len(), 1);
    assert_eq!(txt(&t.rangees[0], "Codein"), None);
    assert_eq!(txt(&t.rangees[0], "Ref Fournisseur"), Some("AB123"));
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

/// Une ligne « SET … » trouvée au magasin sans composants : rien à décider ; « ne pas créer »
/// (décision d'avant) : une seule rangée dans la trame, sans composants.
#[test]
fn set_connu_sans_composants_a_decider() {
    let mut l = LigneBl {
        id: 3,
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
    let p = lots::analyser(std::slice::from_ref(&l));
    assert_eq!(p[0].etat, EtatLot::SansComposants);
    assert!(p[0].enfants.is_empty());
    assert!(!p[0].a_decider());
    l.decision = Some(DecisionLot {
        creer: false,
        enfants: None,
    });
    assert!(!lots::analyser(std::slice::from_ref(&l))[0].a_decider());
    let t = export_phenix::trame(&[l], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(t.rangees.len(), 1);
    assert_eq!(txt(&t.rangees[0], "LIBELLE"), Some("SET DE TABLE BAMBOU"));
    assert_eq!(t.fonds, vec![None]);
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
    // Composants d'un lot : libellé du lot en majuscules, sans « X3 », + « Tn ».
    let mut lot = malle(Some(true));
    lot.designation = Some("Malle pu bonie taupe x3".into());
    let t = export_phenix::trame(&[lot], Some("R0041"), Colonnes::LesDeux);
    assert_eq!(
        txt(&t.rangees[0], "LIBELLE"),
        Some("MALLE PU BONIE TAUPE X3")
    );
    assert_eq!(
        txt(&t.rangees[1], "LIBELLE"),
        Some("MALLE PU BONIE TAUPE T1")
    );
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
            lignes: vec![
                malle(Some(true)),
                LigneBl {
                    reference: Some("AB125".into()),
                    designation: Some("Pelle".into()),
                    ..sans_quantite
                },
            ],
        },
    ];
    let t = export_phenix::trame_commune(&pieces, Some(0), Some("R0041"), Colonnes::LesDeux);
    let seule = export_phenix::trame(&pieces[1].lignes, Some("R0041"), Colonnes::LesDeux);
    assert_eq!(t.rangees.len(), 2 + seule.rangees.len());
    assert_eq!(txt(&t.rangees[0], "LIBELLE"), Some("SEAU"));
    assert_eq!(txt(&t.rangees[1], "LIBELLE"), Some("PELLE"));
    // Ligne mère du lot = 3e ligne du fichier commun.
    assert_eq!(num(&t.rangees[2], "NUMERO LIGNE"), Some(dec!(3)));
    assert_eq!(num(&t.rangees[3], "NUMERO DE LOT"), Some(dec!(3)));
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

/// Essai sur un vrai tableur (hors CI) : lit le fichier, crée tous ses lots et écrit la trame.
/// `GMFLOW_ESSAI_TABLEUR=<bl.xlsx> GMFLOW_ESSAI_TRAME=<sortie.xlsx> cargo test -p gmflow-core
/// --test export_phenix trame_d_un_vrai_tableur -- --ignored --nocapture`
#[test]
#[ignore]
fn trame_d_un_vrai_tableur() {
    use gmflow_core::lecture::tableau_articles;
    let entree = std::env::var("GMFLOW_ESSAI_TABLEUR").expect("GMFLOW_ESSAI_TABLEUR");
    let sortie = std::env::var("GMFLOW_ESSAI_TRAME").expect("GMFLOW_ESSAI_TRAME");
    let octets = std::fs::read(entree).unwrap();
    let grilles = tableau_articles::grilles_classeur(&octets).unwrap();
    let lu = tableau_articles::lire(&grilles, &Default::default()).unwrap();
    let lignes: Vec<LigneBl> = lu
        .lignes
        .into_iter()
        .enumerate()
        .map(|(i, l)| LigneBl {
            id: i as i64,
            rang: i as i32,
            reference: l.reference,
            designation: l.designation,
            quantite: l.quantite,
            prix_unitaire_ht: l.prix_unitaire_ht,
            montant_ht: l.montant_ht,
            gencod: l.gencod,
            colis: l.colis,
            pcb: l.pcb,
            remise_taux: l.remise_taux,
            taux_tva: l.taux_tva,
            deee_ht: l.deee_ht,
            ecomob_ht: l.ecomob_ht,
            pv_conseille: l.pv_conseille,
            enfants: l.enfants,
            decision: Some(DecisionLot {
                creer: true,
                enfants: None,
            }),
            ..Default::default()
        })
        .collect();
    for l in lots::analyser(&lignes) {
        println!(
            "{:?} {:?} {:?} {:?}",
            l.etat,
            l.designation,
            l.origine,
            l.enfants
                .iter()
                .map(|e| (e.prix_achat_ht, e.pv_conseille))
                .collect::<Vec<_>>()
        );
    }
    let e = export_phenix::trame(&lignes, Some("J009"), Colonnes::LesDeux);
    for a in &e.alertes {
        println!("alerte {:?} {}", a.article, a.message);
    }
    std::fs::write(sortie, export_phenix::xlsx_trame(&e).unwrap()).unwrap();
}

/// Ligne de facture MYCANDYSHOP G047293 : « x 12 » dans la désignation, Qté 1, prix du carton.
fn canettes(designation: &str, q: Decimal, pcb: Decimal, pu: Decimal) -> LigneBl {
    LigneBl {
        rang: 1,
        reference: Some("RT-BOI153".into()),
        designation: Some(designation.into()),
        quantite: Some(q),
        pcb: Some(pcb),
        prix_unitaire_ht: Some(pu),
        montant_ht: Some(q * pu),
        ..Default::default()
    }
}

#[test]
fn carton_de_la_designation_ramene_a_l_unite() {
    let l = canettes(
        "Monster Monarch Juiced 500 ml x 12",
        dec!(1),
        dec!(12),
        dec!(18.24),
    );
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Sur);
    assert_eq!(export_phenix::unites(&l), Some(dec!(12)));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(1.52)), None));
    let l = canettes(
        "Monster Ultra Sunrise 473 ml x 24",
        dec!(2),
        dec!(24),
        dec!(86.16),
    );
    assert_eq!(export_phenix::unites(&l), Some(dec!(48)));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(3.59)), None));
    // Pas un lot : ni proposé, ni à décider ; matrice et trame sans alerte.
    assert!(lots::analyser(std::slice::from_ref(&l)).is_empty());
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    assert!(m.alertes.is_empty(), "{:?}", m.alertes);
    assert_eq!(
        val(&m.rangees[0], "QTECDE"),
        Some(&Cellule::Nombre(dec!(48)))
    );
    assert_eq!(val(&m.rangees[0], "PA"), Some(&Cellule::Nombre(dec!(3.59))));
    let t = export_phenix::trame(std::slice::from_ref(&l), Some("M030"), Colonnes::LesDeux);
    assert!(t.alertes.is_empty(), "{:?}", t.alertes);
    assert_eq!(
        val(&t.rangees[0], "PrixAchat"),
        Some(&Cellule::Nombre(dec!(3.59)))
    );
    assert_eq!(
        val(&t.rangees[0], "Qté à commander"),
        Some(&Cellule::Nombre(dec!(48)))
    );
}

#[test]
fn carton_douteux_exporte_tel_quel_avec_alerte() {
    // CMP 000857798 : 4 miroirs à 15 € = 60 €, « X4 » et PCB 4 : déjà des unités ?
    let l = canettes(
        "MIROIR DECO ROND ET OVALE VERSA DORE X4 M4",
        dec!(4),
        dec!(4),
        dec!(15),
    );
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Douteux);
    assert_eq!(export_phenix::unites(&l), Some(dec!(4)));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(15)), None));
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    assert_eq!(m.alertes.len(), 1, "{:?}", m.alertes);
    assert!(m.alertes[0].message.contains("cartons de 4"));
}

#[test]
fn pas_de_carton_sans_x_n_egal_au_pcb() {
    // PCB d'une colonne, rien dans la désignation : la quantité reste en unités.
    let l = canettes("LAMPE LED", dec!(1), dec!(12), dec!(18.24));
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Non);
    assert_eq!(export_phenix::unites(&l), Some(dec!(1)));
    // « x 6 » mais PCB 12 : pas le même nombre.
    let l = canettes("Verre x 6", dec!(1), dec!(12), dec!(18.24));
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Non);
    // Colis lu : la règle existante s'applique.
    let l = LigneBl {
        colis: Some(dec!(1)),
        ..canettes(
            "Coca Cola Vanilla 330ml x 24",
            dec!(1),
            dec!(24),
            dec!(18.96),
        )
    };
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Non);
    // Quantité × prix ne donne pas le montant : pas ce cas.
    let l = LigneBl {
        montant_ht: Some(dec!(455.04)),
        ..canettes(
            "Coca Cola Vanilla 330ml x 24",
            dec!(1),
            dec!(24),
            dec!(18.96),
        )
    };
    assert_eq!(export_phenix::carton(&l), export_phenix::Carton::Non);
}

/// Facture PYRAGRIC 126120084 : 10 cartons de présentoirs de 50 boîtes, 11,50 € le présentoir,
/// 690 € ; le magasin vend la boîte (0,23 €).
fn clac_doigt(gencod: &str) -> LigneBl {
    LigneBl {
        rang: 0,
        reference: Some("P052189".into()),
        designation: Some("CLAC'DOIGT® LE TIGRE® PRESENTOIR X 50 BOITES".into()),
        gencod: Some(gencod.into()),
        quantite: Some(dec!(60)),
        colis: Some(dec!(10)),
        prix_unitaire_ht: Some(dec!(11.5)),
        montant_ht: Some(dec!(690)),
        taux_tva: Some(dec!(20)),
        ..Default::default()
    }
}

#[test]
fn presentoir_pyragric_exporte_a_la_boite() {
    let l = clac_doigt("3219030001896");
    assert_eq!(export_phenix::presentoir(&l), Some(dec!(50)));
    assert_eq!(export_phenix::unites(&l), Some(dec!(3000)));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(0.23)), None));
    // Pas un lot.
    assert!(lots::analyser(std::slice::from_ref(&l)).is_empty());
    let t = export_phenix::trame(std::slice::from_ref(&l), Some("P021"), Colonnes::LesDeux);
    assert!(t.alertes.is_empty(), "{:?}", t.alertes);
    assert_eq!(num(&t.rangees[0], "Qté à commander"), Some(dec!(3000)));
    assert_eq!(num(&t.rangees[0], "PrixAchat"), Some(dec!(0.23)));
    assert_eq!(val(&t.rangees[0], "TauxTva"), None);
    let m = export_phenix::matrice(std::slice::from_ref(&l), Colonnes::LesDeux);
    assert!(m.alertes.is_empty(), "{:?}", m.alertes);
    assert_eq!(num(&m.rangees[0], "QTECDE"), Some(dec!(3000)));
    assert_eq!(num(&m.rangees[0], "PA"), Some(dec!(0.23)));
}

#[test]
fn presentoir_seulement_pour_l_article_de_la_regle() {
    // Même désignation, autre gencod : exporté tel qu'imprimé.
    let l = clac_doigt("3017620422003");
    assert_eq!(export_phenix::presentoir(&l), None);
    assert_eq!(export_phenix::unites(&l), Some(dec!(60)));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(11.5)), None));
}

fn ligne_remisee(remise: Decimal, montant: Decimal) -> LigneBl {
    LigneBl {
        rang: 0,
        reference: Some("212719".into()),
        designation: Some("Range-chaussures Duna".into()),
        quantite: Some(dec!(3)),
        prix_unitaire_ht: Some(dec!(13.5)),
        montant_ht: Some(montant),
        remise_taux: Some(remise),
        ..Default::default()
    }
}

#[test]
fn remise_deja_dans_le_prix_jamais_appliquee_deux_fois() {
    // JJA : « 20,00 % » est la TVA, le montant est 3 × 13,50 : pas de remise de 20 %.
    let l = ligne_remisee(dec!(20), dec!(40.5));
    assert_eq!(export_phenix::prix_achat(&l), (Some(dec!(13.5)), None));
    // Remise réellement retranchée du montant : gardée.
    let l = ligne_remisee(dec!(20), dec!(32.4));
    assert_eq!(
        export_phenix::prix_achat(&l),
        (Some(dec!(13.5)), Some(dec!(20)))
    );
    // Montant absent : on ne sait pas, la remise lue est gardée.
    let mut l = ligne_remisee(dec!(20), dec!(40.5));
    l.montant_ht = None;
    assert_eq!(
        export_phenix::prix_achat(&l),
        (Some(dec!(13.5)), Some(dec!(20)))
    );
}

/// Contre le vrai serveur (comme `vrai_serveur`) : le lot Bonie kaki de la facture JJA
/// JJASA26FAC0170716 est retrouvé avec ses composants.
#[tokio::test]
#[ignore]
async fn vrai_serveur_lot_bonie() {
    let (Ok(adresse), Ok(cle)) = (
        std::env::var("GMFLOW_TEST_APIFLOW"),
        std::env::var("GMFLOW_TEST_APIFLOW_CLE"),
    ) else {
        return;
    };
    let s = articles_magasin::Http::new(&adresse, Some(cle));
    let a = articles_magasin::chercher(
        &s,
        &Recherche {
            gencod: Some("3560231319915".into()),
            reference: Some("222970B".into()),
            designation: Some("Lot de 4 boîtes Bonie PU kaki".into()),
            lot: true,
        },
        &["J009".to_string(), "J012".to_string()],
        &mut HashMap::new(),
    )
    .await
    .unwrap()
    .expect("trouvé");
    println!("{} {:?} {} composants", a.par, a.codein, a.composants.len());
    assert_eq!(a.composants.len(), 4);
}

/// Décision prise sur une pièce précédente (`article_memoire`) : le lot n'est plus à décider, et
/// les composants saisis alors sont recalés sur le prix du lot de cette pièce.
#[test]
fn decision_retenue_recalee_sur_le_prix_du_lot() {
    let l = LigneBl {
        id: 8,
        rang: 0,
        reference: Some("TAM-3".into()),
        designation: Some("LOT 3 CTX TABLE TAM TAM".into()),
        quantite: Some(dec!(6)),
        prix_unitaire_ht: Some(dec!(6.60)),
        decision: Some(DecisionLot {
            creer: true,
            enfants: Some(vec![
                EnfantLot {
                    prix_achat_ht: Some(dec!(1.00)),
                    ..Default::default()
                },
                EnfantLot {
                    prix_achat_ht: Some(dec!(2.00)),
                    ..Default::default()
                },
                EnfantLot {
                    prix_achat_ht: Some(dec!(3.00)),
                    ..Default::default()
                },
            ]),
        }),
        decision_retenue: true,
        ..Default::default()
    };
    let p = lots::analyser(std::slice::from_ref(&l));
    assert_eq!(p[0].etat, EtatLot::Nouveau);
    assert!(!p[0].a_decider());
    assert!(p[0].retenue);
    let pa: Vec<_> = p[0].enfants.iter().map(|e| e.prix_achat_ht).collect();
    assert_eq!(
        pa,
        vec![Some(dec!(1.10)), Some(dec!(2.20)), Some(dec!(3.30))]
    );
    // Saisie sur cette pièce même : gardée telle quelle.
    let mut m = l.clone();
    m.decision_retenue = false;
    let pa: Vec<_> = lots::analyser(&[m])[0]
        .enfants
        .iter()
        .map(|e| e.prix_achat_ht)
        .collect();
    assert_eq!(
        pa,
        vec![Some(dec!(1.00)), Some(dec!(2.00)), Some(dec!(3.00))]
    );
}

/// Clés d'un article : gencod (sans espaces) puis référence (majuscules).
#[test]
fn cles_d_un_article() {
    assert_eq!(
        lots::cles(Some(" 5056 784917015 "), Some(" rt-boi667 ")),
        vec!["g:5056784917015".to_string(), "r:RT-BOI667".to_string()]
    );
    assert_eq!(lots::cles(None, Some("RT-BOI667")), vec!["r:RT-BOI667"]);
    assert!(lots::cles(Some(" "), None).is_empty());
}

// ---- Trame BL + facture réunis (MyCandyShop : le BL n'a pas de prix, la facture pas de gencod) ----

fn bl_candy(rang: i32, reference: &str, designation: &str, gencod: &str, pcb: Decimal) -> LigneBl {
    LigneBl {
        id: 100 + i64::from(rang),
        rang,
        reference: Some(reference.into()),
        designation: Some(designation.into()),
        gencod: Some(gencod.into()),
        quantite: Some(dec!(1)),
        pcb: Some(pcb),
        ..Default::default()
    }
}

fn facture_candy(
    rang: i32,
    reference: &str,
    designation: &str,
    pcb: Decimal,
    pu: Decimal,
) -> LigneBl {
    LigneBl {
        id: 200 + i64::from(rang),
        rang,
        reference: Some(reference.into()),
        designation: Some(designation.into()),
        quantite: Some(dec!(1)),
        pcb: Some(pcb),
        prix_unitaire_ht: Some(pu),
        montant_ht: Some(pu),
        taux_tva: Some(dec!(5.5)),
        ..Default::default()
    }
}

fn candy() -> (PieceTrame, PieceTrame) {
    let bl = PieceTrame {
        numero: Some("LI048372".into()),
        lignes: vec![
            bl_candy(
                0,
                "RT-BOI667",
                "Monster Nitro Blue Flash 500 ml x 12",
                "5056784917015",
                dec!(12),
            ),
            bl_candy(
                1,
                "RT-BOI654",
                "Pepsi Raspberry Ripple Zero Sugar 330ml x 24",
                "4062139009329",
                dec!(24),
            ),
            // Gencod du BL avec zéros en tête, absent de la facture : apparié par la référence.
            bl_candy(
                2,
                "RT-BOI674",
                "Monster Java Dubai Chocolate 443 ml x 12",
                "070847901471",
                dec!(12),
            ),
        ],
    };
    let facture = PieceTrame {
        numero: Some("G048629".into()),
        lignes: vec![
            facture_candy(
                0,
                "RT-BOI667",
                "Monster Nitro Blue Flash 500 ml x 12",
                dec!(12),
                dec!(19.32),
            ),
            facture_candy(
                1,
                "RT-BOI654",
                "Pepsi Raspberry Ripple Zero Sugar 330ml x 24",
                dec!(24),
                dec!(19.2),
            ),
            facture_candy(
                2,
                "RT-BOI674",
                "Monster Java Dubai Chocolate 443 ml x 12",
                dec!(12),
                dec!(58.68),
            ),
        ],
    };
    (bl, facture)
}

fn rangee_de<'a>(e: &'a export_phenix::Export, libelle: &str) -> &'a Rangee {
    e.rangees
        .iter()
        .find(|r| txt(r, "LIBELLE").is_some_and(|l| l.contains(libelle)))
        .unwrap_or_else(|| panic!("pas de rangée {libelle}"))
}

#[test]
fn bl_et_facture_reunis_donnent_le_carton_en_unites_avec_le_gencod_du_bl() {
    let (bl, facture) = candy();
    // Seule, la trame du BL est fausse : Qté 1 sans prix.
    let seule = export_phenix::trame(&bl.lignes, Some("R0041"), Colonnes::LesDeux);
    assert_eq!(num(&seule.rangees[0], "Qté à commander"), Some(dec!(1)));
    assert_eq!(num(&seule.rangees[0], "PrixAchat"), None);
    // Réunis, depuis le BL comme depuis la facture : 12 × 1,61 avec le gencod du BL.
    let depuis_bl = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Bl(0),
        Some("R0041"),
        Colonnes::LesDeux,
    );
    let depuis_facture = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Facture,
        Some("R0041"),
        Colonnes::LesDeux,
    );
    assert_eq!(depuis_bl.rangees, depuis_facture.rangees);
    assert_eq!(depuis_bl.rangees.len(), 3);
    let r = rangee_de(&depuis_bl, "MONSTER NITRO");
    assert_eq!(num(r, "Qté à commander"), Some(dec!(12)));
    assert_eq!(num(r, "PrixAchat"), Some(dec!(1.61)));
    assert_eq!(txt(r, "Gencod"), Some("5056784917015"));
    assert_eq!(txt(r, "Ref Fournisseur"), Some("RT-BOI667"));
    assert_eq!(num(r, "Colisage"), Some(dec!(12)));
    let r = rangee_de(&depuis_bl, "PEPSI");
    assert_eq!(num(r, "Qté à commander"), Some(dec!(24)));
    assert_eq!(num(r, "PrixAchat"), Some(dec!(0.8)));
    // Gencod du BL sans clé GS1 valide ou non, l'appariement s'est fait par la référence.
    let r = rangee_de(&depuis_bl, "JAVA");
    assert_eq!(num(r, "Qté à commander"), Some(dec!(12)));
    assert_eq!(num(r, "PrixAchat"), Some(dec!(4.89)));
    // Aucune alerte de prix ni de quantité : les deux pièces sont d'accord.
    assert!(
        !depuis_bl
            .alertes
            .iter()
            .any(|a| a.message.contains("prix") || a.message.contains("quantité")),
        "{:?}",
        depuis_bl.alertes
    );
}

#[test]
fn article_absent_d_une_des_deux_pieces_repris_avec_alerte() {
    let (mut bl, mut facture) = candy();
    // Pepsi seulement sur le BL ; un nouvel article seulement sur la facture.
    facture.lignes.remove(1);
    facture.lignes.push(facture_candy(
        5,
        "RT-NEW1",
        "Fanta Fruit Punch 320 ml x 12",
        dec!(12),
        dec!(14.95),
    ));
    bl.lignes[1].prix_unitaire_ht = None;
    let e = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Bl(0),
        None,
        Colonnes::LesDeux,
    );
    // Toutes les lignes : 3 du BL + 1 de la facture.
    assert_eq!(e.rangees.len(), 4);
    let pepsi = rangee_de(&e, "PEPSI");
    assert_eq!(num(pepsi, "PrixAchat"), None);
    let fanta = rangee_de(&e, "FANTA");
    assert_eq!(num(fanta, "Qté à commander"), Some(dec!(12)));
    assert_eq!(num(fanta, "PrixAchat"), Some(dec!(1.2458)));
    // Alerte du BL ouvert : son rang ; celle de la facture : n° de la facture dans le message.
    let a = e
        .alertes
        .iter()
        .find(|a| a.message == "absent de la facture")
        .expect("alerte");
    assert_eq!(a.rang, Some(1));
    let a = e
        .alertes
        .iter()
        .find(|a| a.message.ends_with(" : absent du BL") || a.message == "absent du BL")
        .expect("alerte");
    assert_eq!(a.rang, None);
    assert!(
        a.message
            .starts_with("facture G048629, ligne 6 (Fanta Fruit Punch 320 ml x 12) : "),
        "{}",
        a.message
    );
    // Ouverte depuis la facture : c'est l'inverse.
    let e = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Facture,
        None,
        Colonnes::LesDeux,
    );
    let a = e
        .alertes
        .iter()
        .find(|a| a.message.ends_with(" : absent du BL") || a.message == "absent du BL")
        .expect("alerte");
    assert_eq!(a.rang, Some(5));
    let a = e
        .alertes
        .iter()
        .find(|a| a.message.ends_with("absent de la facture"))
        .expect("alerte");
    assert!(
        a.message.starts_with("BL LI048372, ligne 2 (Pepsi"),
        "{}",
        a.message
    );
}

#[test]
fn quantites_du_bl_et_de_la_facture_en_desaccord_signalees() {
    let (bl, mut facture) = candy();
    // La facture compte 2 cartons de Monster (2 × 38,64), le BL en livre 1.
    facture.lignes[0].quantite = Some(dec!(2));
    facture.lignes[0].prix_unitaire_ht = Some(dec!(19.32));
    facture.lignes[0].montant_ht = Some(dec!(38.64));
    let e = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Bl(0),
        None,
        Colonnes::LesDeux,
    );
    let r = rangee_de(&e, "MONSTER NITRO");
    assert_eq!(num(r, "Qté à commander"), Some(dec!(24)));
    let a = e
        .alertes
        .iter()
        .find(|a| a.message.contains("différente"))
        .expect("alerte de quantité");
    assert_eq!(a.rang, Some(0));
    assert_eq!(
        a.message,
        "quantité du BL (12) différente de celle de la facture (24)"
    );
    // Les autres lignes, d'accord, ne signalent rien.
    assert_eq!(
        e.alertes
            .iter()
            .filter(|a| a.message.contains("différente"))
            .count(),
        1
    );
}

#[test]
fn presentoir_pyragric_applique_sur_la_facture_avec_le_gencod_du_bl() {
    // Le gencod n'est imprimé que sur le BL : la règle du présentoir s'applique quand même.
    let bl = PieceTrame {
        numero: Some("BL9".into()),
        lignes: vec![LigneBl {
            id: 1,
            rang: 0,
            reference: Some("P052189".into()),
            designation: Some("CLAC'DOIGT LE TIGRE PRESENTOIR X 50 BOITES".into()),
            gencod: Some("3219030001896".into()),
            quantite: Some(dec!(60)),
            ..Default::default()
        }],
    };
    let facture = PieceTrame {
        numero: Some("126120084".into()),
        lignes: vec![LigneBl {
            id: 2,
            rang: 0,
            reference: Some("P052189".into()),
            designation: Some("CLAC'DOIGT LE TIGRE PRESENTOIR X 50 BOITES".into()),
            quantite: Some(dec!(60)),
            prix_unitaire_ht: Some(dec!(11.5)),
            montant_ht: Some(dec!(690)),
            ..Default::default()
        }],
    };
    let e = export_phenix::trame_reunie(
        std::slice::from_ref(&bl),
        &facture,
        Ouverte::Bl(0),
        None,
        Colonnes::LesDeux,
    );
    assert_eq!(num(&e.rangees[0], "Qté à commander"), Some(dec!(3000)));
    assert_eq!(num(&e.rangees[0], "PrixAchat"), Some(dec!(0.23)));
    assert!(
        !e.alertes.iter().any(|a| a.message.contains("différente")),
        "{:?}",
        e.alertes
    );
}

#[test]
fn bl_sans_prix_et_sans_facture_reconnu() {
    let (bl, facture) = candy();
    assert!(export_phenix::sans_aucun_prix(&bl.lignes));
    assert!(!export_phenix::sans_aucun_prix(&facture.lignes));
    assert!(!export_phenix::sans_aucun_prix(&[]));
    // Un seul prix suffit : ce n'est plus « BL sans prix ».
    let mut un_prix = bl.lignes.clone();
    un_prix[0].prix_unitaire_ht = Some(dec!(1));
    assert!(!export_phenix::sans_aucun_prix(&un_prix));
}

#[test]
fn lot_du_bl_garde_sa_ligne_apres_reunion() {
    // Le lot est décidé sur la ligne du BL (son id) : la ligne réunie la garde.
    let mut malle_bl = malle(Some(true));
    malle_bl.id = 42;
    let mut ligne_facture = malle_bl.clone();
    ligne_facture.id = 77;
    ligne_facture.decision = None;
    ligne_facture.enfants = vec![];
    ligne_facture.gencod = None;
    let r = export_phenix::reunir(
        &[PieceTrame {
            numero: None,
            lignes: vec![malle_bl.clone()],
        }],
        &PieceTrame {
            numero: None,
            lignes: vec![ligne_facture],
        },
    );
    assert_eq!(r.lignes.len(), 1);
    assert_eq!(r.lignes[0].id, 42);
    assert!(r.lignes[0].decision.is_some());
    assert!(!r.lignes[0].enfants.is_empty());
}

#[test]
fn gencod_mal_lu_de_la_facture_n_empeche_pas_la_reunion() {
    // CODICO BL 0428870 / FH1261201256 : la facture lit « VAR001TP » (le 6 collé au prix) et un
    // gencod à la clé fausse ; la ligne est la même que celle du BL, apariée sur la désignation.
    let designation = "SET DE 12 GRANDES CUILLERES REUTILISABLES EN PS TRANSPARENT H17,5CM";
    let bl = LigneBl {
        id: 1,
        rang: 0,
        reference: Some("6VAR001TP".into()),
        designation: Some(designation.into()),
        gencod: Some("3574380608615".into()),
        quantite: Some(dec!(24)),
        pcb: Some(dec!(24)),
        prix_unitaire_ht: Some(dec!(0.45)),
        ..Default::default()
    };
    let facture = LigneBl {
        id: 2,
        reference: Some("VAR001TP".into()),
        gencod: Some("3574380615615".into()),
        pcb: None,
        ..bl.clone()
    };
    let r = export_phenix::reunir(
        &[PieceTrame {
            numero: None,
            lignes: vec![bl],
        }],
        &PieceTrame {
            numero: None,
            lignes: vec![facture],
        },
    );
    assert_eq!(r.lignes.len(), 1);
    assert_eq!(r.lignes[0].gencod.as_deref(), Some("3574380608615"));
    assert_eq!(r.lignes[0].reference.as_deref(), Some("6VAR001TP"));
    assert_eq!(r.lignes[0].pcb, Some(dec!(24)));
}

fn article_tva(rang: i32, designation: &str, taux: Option<Decimal>) -> LigneBl {
    LigneBl {
        rang,
        reference: Some(format!("R{rang}")),
        designation: Some(designation.into()),
        quantite: Some(dec!(2)),
        prix_unitaire_ht: Some(dec!(3.50)),
        taux_tva: taux,
        ..Default::default()
    }
}

#[test]
fn tva_dans_la_trame_seulement_si_le_fournisseur_le_demande() {
    let lignes = [
        article_tva(0, "BOUGIE", Some(dec!(20.00))),
        article_tva(1, "LIVRE", Some(dec!(5.5))),
        article_tva(2, "SANS TAUX", None),
        article_tva(3, "TAUX ABERRANT", Some(dec!(120))),
    ];
    // Par défaut : TauxTva vide, aucune alerte de TVA (le magasin la saisit).
    let e = export_phenix::trame(&lignes, Some("X001"), Colonnes::LesDeux);
    assert!(e.rangees.iter().all(|r| val(r, "TauxTva").is_none()));
    assert!(!e.alertes.iter().any(|a| a.message.contains("TVA")));

    let reglages = ReglagesTrame {
        colonnes: Colonnes::LesDeux,
        tva: true,
    };
    let e = export_phenix::trame(&lignes, Some("X001"), reglages);
    assert_eq!(num(&e.rangees[0], "TauxTva"), Some(dec!(20)));
    assert_eq!(num(&e.rangees[1], "TauxTva"), Some(dec!(5.5)));
    // Jamais inventé : case vide et alerte quand la pièce n'en donne pas (ou un taux impossible).
    assert_eq!(val(&e.rangees[2], "TauxTva"), None);
    assert_eq!(val(&e.rangees[3], "TauxTva"), None);
    let alertes: Vec<_> = e
        .alertes
        .iter()
        .filter(|a| a.message.contains("TauxTva"))
        .map(|a| a.rang)
        .collect();
    assert_eq!(alertes, [Some(2), Some(3)]);

    // Le fichier : la colonne TauxTva porte le nombre.
    let (_, rangees) = lire(export_phenix::xlsx_trame(&e).unwrap());
    let i = rangees[0]
        .iter()
        .position(|h| *h == Data::String("TauxTva".into()))
        .unwrap();
    assert_eq!(rangees[1][i], Data::Float(20.0));
    assert_eq!(rangees[2][i], Data::Float(5.5));
}

#[test]
fn tva_des_composants_d_un_lot_cree() {
    let mut l = malle(Some(true));
    l.taux_tva = Some(dec!(20));
    let reglages = ReglagesTrame {
        colonnes: Colonnes::LesDeux,
        tva: true,
    };
    let e = export_phenix::trame(&[l], Some("J009"), reglages);
    assert!(e.rangees.len() > 1);
    assert!(
        e.rangees
            .iter()
            .all(|r| num(r, "TauxTva") == Some(dec!(20)))
    );
}

#[test]
fn tva_de_la_facture_dans_la_trame_reunie() {
    let bl = PieceTrame {
        numero: Some("BL1".into()),
        lignes: vec![LigneBl {
            gencod: Some("3700000000013".into()),
            ..article_tva(0, "BOUGIE", None)
        }],
    };
    let facture = PieceTrame {
        numero: Some("F1".into()),
        lignes: vec![LigneBl {
            gencod: Some("3700000000013".into()),
            ..article_tva(0, "BOUGIE", Some(dec!(20)))
        }],
    };
    let reglages = ReglagesTrame {
        colonnes: Colonnes::LesDeux,
        tva: true,
    };
    let e = export_phenix::trame_reunie(&[bl], &facture, Ouverte::Bl(0), Some("X001"), reglages);
    assert_eq!(e.rangees.len(), 1);
    assert_eq!(num(&e.rangees[0], "TauxTva"), Some(dec!(20)));
}

#[test]
fn eco_de_la_facture_rangee_comme_celle_du_bl_jamais_les_deux() {
    // JJA 116301 (bougies LED) : le BL donne la DEEE, la facture une « ECO-PART. » lue en
    // Ecomob. La trame réunie n'a que la DEEE, au montant de la facture.
    let bl = PieceTrame {
        numero: Some("BL1".into()),
        lignes: vec![LigneBl {
            gencod: Some("3560238586099".into()),
            deee_ht: Some(dec!(0.08)),
            ecomob_ht: Some(dec!(0)),
            ..article_tva(0, "BGE LED NAMI", None)
        }],
    };
    let facture = PieceTrame {
        numero: Some("F1".into()),
        lignes: vec![LigneBl {
            gencod: Some("3560238586099".into()),
            ecomob_ht: Some(dec!(0.0802)),
            ..article_tva(0, "BGE LED NAMI", None)
        }],
    };
    let reglages = ReglagesTrame {
        colonnes: Colonnes::LesDeux,
        tva: false,
    };
    let e = export_phenix::trame_reunie(&[bl], &facture, Ouverte::Bl(0), Some("J009"), reglages);
    assert_eq!(e.rangees.len(), 1);
    assert_eq!(num(&e.rangees[0], "DEEE HT"), Some(dec!(0.0802)));
    assert_eq!(num(&e.rangees[0], "Ecomob HT").unwrap_or_default(), dec!(0));
}

#[test]
fn libelle_de_composant_sans_marque_de_quantite() {
    use gmflow_core::export_phenix::sans_multiple;
    assert_eq!(
        sans_multiple("BOITE X4 MAGNETBOX KAKI RAYA"),
        "BOITE MAGNETBOX KAKI RAYA"
    );
    assert_eq!(
        sans_multiple("MALLE PU BONIE TAUPE X3"),
        "MALLE PU BONIE TAUPE"
    );
    assert_eq!(
        sans_multiple("LOT CROCHET MTL X 4 NOXY"),
        "LOT CROCHET MTL NOXY"
    );
    assert_eq!(
        sans_multiple("MIROIR PD LED 150X40 BLACKLI"),
        "MIROIR PD LED 150X40 BLACKLI"
    );
    assert_eq!(sans_multiple("COFFRET XL ROUGE"), "COFFRET XL ROUGE");
    assert_eq!(sans_multiple("X4"), "X4");
}
