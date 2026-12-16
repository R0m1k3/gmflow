//! Contrôle de la trame : arithmétique (cas MAPADIS 1560, cas justes), empreinte, CSV compact,
//! lecture de la réponse de Claude. Le survol des vraies pièces (`GMFLOW_SURVOL`) est ignoré par
//! défaut.

use gmflow_core::controle_trame::{
    self, Arithmetique, Gravite, ResultatClaude, Totaux, arithmetique, csv, empreinte,
};
use gmflow_core::export_phenix::{self, Cellule, Colonnes, LigneBl};
use gmflow_core::montant::{self, Decimal, dec};
use serde_json::{Value, json};

/// Ligne d'un BL ou d'une facture : réf., quantité, prix unitaire, montant.
fn ligne(rang: i32, reference: &str, q: Decimal, pu: Decimal, montant: Decimal) -> LigneBl {
    LigneBl {
        rang,
        reference: Some(reference.into()),
        designation: Some(format!("ARTICLE {reference}")),
        quantite: Some(q),
        prix_unitaire_ht: Some(pu),
        montant_ht: Some(montant),
        ..Default::default()
    }
}

fn controle(lignes: &[LigneBl], ht: Option<Decimal>) -> Arithmetique {
    let t = export_phenix::trame(lignes, Some("M009"), Colonnes::LesDeux);
    let totaux = Totaux {
        ht,
        ..Default::default()
    };
    arithmetique(&t, lignes, &totaux)
}

/// Facture MAPADIS 1560 (LE NAPPAGE, HT 557,70 €) telle que lue : le prix unitaire 0,770 a été
/// divisé par la quantité (0,0257 au lieu de 0,770), le montant de ligne 23,10 est resté juste.
fn mapadis() -> Vec<LigneBl> {
    vec![
        ligne(0, "73873", dec!(30), dec!(0.0257), dec!(23.10)),
        ligne(1, "73796", dec!(26), dec!(0.0334), dec!(22.57)),
        ligne(2, "73816", dec!(26), dec!(0.0334), dec!(22.57)),
    ]
}

#[test]
fn total_de_la_trame_fait_le_ht_de_la_piece() {
    let l = vec![
        ligne(0, "A1", dec!(10), dec!(1.50), dec!(15.00)),
        ligne(1, "A2", dec!(4), dec!(2.25), dec!(9.00)),
    ];
    let a = controle(&l, Some(dec!(24.00)));
    assert!(a.total_controle);
    assert_eq!(a.total_trame, Some(dec!(24.00)));
    assert!(a.ecarts.is_empty(), "{:?}", a.ecarts);
    assert!(!a.grave());
}

#[test]
fn total_faux_est_grave() {
    // MAPADIS : Σ trame bien plus petite que le HT de la facture.
    let l = mapadis();
    let ht = dec!(68.24); // Σ des trois montants imprimés
    let a = controle(&l, Some(ht));
    assert!(a.total_controle);
    let t = a.total_trame.expect("total de la trame");
    assert!(t < dec!(10), "total trame {t}");
    assert_eq!(t, dec!(2.51));
    assert!(a.grave(), "{:?}", a.ecarts);
    let e = &a.ecarts[0];
    assert_eq!(e.gravite, Gravite::Grave);
    assert!(e.message.contains("ne fait pas le HT"), "{}", e.message);
    // Chaque rangée donne aussi un écart de ligne (prix d'achat ≠ montant imprimé).
    assert!(
        a.ecarts
            .iter()
            .any(|e| e.gravite == Gravite::ARegarder && e.colonne.as_deref() == Some("PrixAchat")),
        "{:?}",
        a.ecarts
    );
}

#[test]
fn remise_de_pied_et_annexes_expliquent_l_ecart() {
    let l = vec![
        ligne(0, "A1", dec!(10), dec!(10.00), dec!(100.00)),
        ligne(1, "A2", dec!(5), dec!(20.00), dec!(100.00)),
    ];
    let t = export_phenix::trame(&l, None, Colonnes::LesDeux);
    // Remise de pied de 10 € et port de 5 € : HT 195.
    let totaux = Totaux {
        ht: Some(dec!(195.00)),
        remise_ht: Some(dec!(10.00)),
        annexes_ht: Some(dec!(5.00)),
        ..Default::default()
    };
    let a = arithmetique(&t, &l, &totaux);
    assert!(a.total_controle && !a.grave(), "{:?}", a.ecarts);
    // Sans remise ni port connus, un HT à plus de 1,5 % de la trame est un écart grave, la somme
    // des lignes lues étant elle aussi à 200 €.
    let mut l2 = l.clone();
    l2[0].montant_ht = None;
    let a = arithmetique(
        &t,
        &l2,
        &Totaux {
            ht: Some(dec!(100.00)),
            ..Default::default()
        },
    );
    assert!(a.grave(), "{:?}", a.ecarts);
    // Un petit écart (frais du fournisseur non rangés en annexes) : à regarder, pas grave.
    let a = arithmetique(
        &t,
        &l2,
        &Totaux {
            ht: Some(dec!(203.00)),
            ..Default::default()
        },
    );
    assert!(!a.grave(), "{:?}", a.ecarts);
    assert!(a.ecarts.iter().any(|e| e.gravite == Gravite::ARegarder));
}

#[test]
fn remise_de_ligne_deduite() {
    // Prix brut 10 €, remise de ligne 20 % : montant net 80 € pour 10 unités.
    let mut l = ligne(0, "R1", dec!(10), dec!(10.00), dec!(80.00));
    l.remise_taux = Some(dec!(20));
    let a = controle(&[l], Some(dec!(80.00)));
    assert!(!a.grave(), "{:?}", a.ecarts);
    assert!(a.ecarts.is_empty(), "{:?}", a.ecarts);
}

#[test]
fn eco_participation_comprise_dans_le_ht() {
    let mut l = ligne(0, "E1", dec!(10), dec!(5.00), dec!(50.00));
    l.ecomob_ht = Some(dec!(0.10));
    // 10 × 5 + 10 × 0,10 = 51.
    let a = controle(&[l], Some(dec!(51.00)));
    assert!(!a.grave(), "{:?}", a.ecarts);
}

#[test]
fn bl_sans_prix_total_non_controle() {
    let mut l = ligne(0, "B1", dec!(10), dec!(1), dec!(10));
    l.prix_unitaire_ht = None;
    l.montant_ht = None;
    let a = controle(&[l], None);
    assert!(!a.total_controle);
    assert!(
        a.note
            .as_deref()
            .is_some_and(|n| n.contains("non contrôlé"))
    );
    assert!(!a.grave());
}

#[test]
fn ht_non_lu_est_dit() {
    let l = vec![LigneBl {
        montant_ht: None,
        ..ligne(0, "B1", dec!(10), dec!(1), dec!(10))
    }];
    let a = controle(&l, None);
    assert!(!a.total_controle);
    assert!(a.note.as_deref().is_some_and(|n| n.contains("HT")));
}

#[test]
fn quantite_fois_prix_lus_ne_font_pas_le_montant() {
    // Quantité 12 × 1,61 = 19,32 mais montant lu 193,20 : lecture douteuse (à regarder).
    let l = vec![ligne(0, "Q1", dec!(12), dec!(1.61), dec!(193.20))];
    let a = controle(&l, Some(dec!(193.20)));
    assert!(
        a.ecarts
            .iter()
            .any(|e| e.gravite == Gravite::ARegarder && e.message.contains("quantité × prix lus")),
        "{:?}",
        a.ecarts
    );
}

#[test]
fn article_sur_deux_lignes_une_rangee() {
    let l = vec![
        ligne(0, "D1", dec!(3), dec!(2.00), dec!(6.00)),
        ligne(1, "D1", dec!(2), dec!(2.00), dec!(4.00)),
    ];
    let a = controle(&l, Some(dec!(10.00)));
    assert_eq!(a.rangees, 1);
    assert!(a.ecarts.is_empty(), "{:?}", a.ecarts);
}

#[test]
fn nombre_de_rangees_manquantes_est_grave() {
    let l = vec![
        ligne(0, "X1", dec!(1), dec!(1), dec!(1)),
        ligne(1, "X2", dec!(1), dec!(1), dec!(1)),
    ];
    let mut t = export_phenix::trame(&l, None, Colonnes::LesDeux);
    t.rangees.pop();
    let a = arithmetique(&t, &l, &Totaux::default());
    assert!(a.grave());
    assert!(
        a.ecarts
            .iter()
            .any(|e| e.message.contains("1 rangée pour 2 articles")),
        "{:?}",
        a.ecarts
    );
}

#[test]
fn empreinte_suit_la_trame() {
    let l = vec![ligne(0, "E1", dec!(1), dec!(1), dec!(1))];
    let t = export_phenix::trame(&l, Some("M009"), Colonnes::LesDeux);
    let e = empreinte(&t);
    assert_eq!(e, empreinte(&t.clone()));
    let mut t2 = t.clone();
    for (c, v) in &mut t2.rangees[0] {
        if *c == "Qté à commander" {
            *v = Cellule::Nombre(dec!(2));
        }
    }
    assert_ne!(e, empreinte(&t2));
}

#[test]
fn csv_compact_colonnes_remplies() {
    let l = vec![ligne(0, "C1", dec!(2), dec!(1.5), dec!(3))];
    let t = export_phenix::trame(&l, Some("M009"), Colonnes::LesDeux);
    let c = csv(&t);
    let mut lignes = c.lines();
    let entete = lignes.next().unwrap();
    assert!(entete.starts_with("NUMERO LIGNE;Fournisseur;Ref Fournisseur"));
    assert!(!entete.contains("Gencod"), "colonne vide : {entete}");
    assert!(lignes.next().unwrap().starts_with("1;M009;C1;"));
}

#[test]
fn reponse_de_claude_lue() {
    let v = json!({
        "lignes_conformes": 18,
        "ecarts": [{"gravite": "grave", "rangee": 3, "article": "SERV", "colonne": "PrixAchat",
                    "valeur_trame": "0.0334", "valeur_imprimee": "0.868", "preuve": "0,868"}],
        "articles_manquants": [{"designation": "NAPPE", "reference": "71446", "preuve": "ligne 17"}],
        "rangees_en_trop": [],
        "ambiguites": ["gencod coupé"],
        "total": {"trame": 36.16, "imprime": 557.70, "coherent": false},
        "resume": "prix faux"
    });
    let r = ResultatClaude::depuis_reponse(&v).unwrap();
    assert_eq!(r.lignes_conformes, 18);
    let e = r.ecarts();
    // écart + article manquant + total
    assert_eq!(e.len(), 3);
    assert!(r.grave());
    assert_eq!(e[2].valeur_imprimee.as_deref(), Some("557,70\u{a0}€"));
    assert!(ResultatClaude::depuis_reponse(&json!("texte")).is_err());
    assert!(ResultatClaude::depuis_reponse(&json!({"resume": "x"})).is_err());
    let propre = json!({"lignes_conformes": 5, "ecarts": [], "articles_manquants": [],
        "rangees_en_trop": [], "ambiguites": [], "total": {"trame": 1.0, "imprime": 1.0, "coherent": true},
        "resume": "ok"});
    assert!(!ResultatClaude::depuis_reponse(&propre).unwrap().grave());
    let _ = controle_trame::schema();
}

// --- Survol des vraies pièces -------------------------------------------------------------

fn dec_json(v: &Value) -> Option<Decimal> {
    if v.is_null() {
        None
    } else {
        montant::depuis_json(v)
    }
}

fn chaine(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn ligne_depuis_json(l: &Value) -> LigneBl {
    LigneBl {
        id: l["id"].as_i64().unwrap_or_default(),
        rang: l["rang"].as_i64().unwrap_or_default() as i32,
        reference: chaine(&l["reference"]),
        designation: chaine(&l["designation"]),
        quantite: dec_json(&l["quantite"]),
        prix_unitaire_ht: dec_json(&l["prix_unitaire_ht"]),
        montant_ht: dec_json(&l["montant_ht"]),
        gencod: chaine(&l["gencod"]),
        colis: dec_json(&l["colis"]),
        pcb: dec_json(&l["pcb"]),
        remise_taux: dec_json(&l["remise_taux"]),
        taux_tva: dec_json(&l["taux_tva"]),
        deee_ht: dec_json(&l["deee_ht"]),
        ecomob_ht: dec_json(&l["ecomob_ht"]),
        pv_conseille: dec_json(&l["pv_conseille"]),
        enfants: serde_json::from_value(l["enfants"].clone()).unwrap_or_default(),
        ..Default::default()
    }
}

/// Survol : `GMFLOW_SURVOL=/root/dev/gmflow-diag/_survol cargo test -p gmflow-core --test
/// controle_trame -- --ignored --nocapture survol_des_pieces`
#[test]
#[ignore = "données réelles (GMFLOW_SURVOL)"]
fn survol_des_pieces() {
    let Ok(dossier) = std::env::var("GMFLOW_SURVOL") else {
        return;
    };
    let exports: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(format!("{dossier}/exports.json")).unwrap())
            .unwrap();
    let (mut n, mut graves, mut notes) = (0, 0, 0);
    for e in &exports {
        let id = e["piece"]["id"].as_i64().unwrap();
        let Ok(s) = std::fs::read_to_string(format!("{dossier}/piece-{id}.json")) else {
            continue;
        };
        let p: Value = serde_json::from_str(&s).unwrap();
        let lignes: Vec<LigneBl> = p["lignes"]
            .as_array()
            .map(|l| l.iter().map(ligne_depuis_json).collect())
            .unwrap_or_default();
        if lignes.is_empty() {
            continue;
        }
        let d = &p["document"];
        let colonnes = match e["export"]["colonnes"].as_str() {
            Some("ref") => Colonnes::Reference,
            Some("gencod") => Colonnes::Gencod,
            _ => Colonnes::LesDeux,
        };
        let tronque = d["confiance"]["lignes_tronquees"]
            .as_bool()
            .unwrap_or(false);
        let totaux = Totaux {
            ht: dec_json(&d["montant_ht"]),
            remise_ht: dec_json(&d["remise_ht"]),
            remise_taux: dec_json(&d["remise_taux"]),
            annexes_ht: dec_json(&d["annexes_ht"]),
            tronque,
        };
        let t = export_phenix::trame(&lignes, Some("X"), colonnes);
        let a = arithmetique(&t, &lignes, &totaux);
        n += 1;
        let marque = if a.grave() {
            graves += 1;
            "GRAVE"
        } else if a.total_controle {
            "ok   "
        } else {
            notes += 1;
            "sans total"
        };
        let ecarts: Vec<String> = a
            .ecarts
            .iter()
            .take(3)
            .map(|x| format!("[{:?}] {}", x.gravite, x.message))
            .collect();
        println!(
            "{marque:10} #{id} {:>8} {} {:?} trame={:?} ht={:?} ecarts={} {}",
            e["piece"]["type"].as_str().unwrap_or(""),
            e["piece"]["fournisseur"].as_str().unwrap_or(""),
            e["piece"]["numero"].as_str().unwrap_or(""),
            a.total_trame,
            a.total_pieces,
            a.ecarts.len(),
            ecarts.join(" | ")
        );
    }
    println!("{n} pièces, {graves} graves, {notes} sans total contrôlé");
}

/// Écrit le prompt système et le schéma du contrôle dans `GMFLOW_ESSAI` (essai du vrai CLI).
#[test]
#[ignore = "écrit des fichiers (GMFLOW_ESSAI)"]
fn ecrire_prompt_et_schema_pour_l_essai() {
    let Ok(d) = std::env::var("GMFLOW_ESSAI") else {
        return;
    };
    std::fs::write(format!("{d}/systeme.txt"), controle_trame::PROMPT_SYSTEME).unwrap();
    std::fs::write(
        format!("{d}/schema.json"),
        controle_trame::schema().to_string(),
    )
    .unwrap();
}
