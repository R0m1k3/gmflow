//! Survol arithmétique hors ligne des trames : pour chaque pièce tirée de l'API de diagnostic
//! (`pieces/ID`, un fichier `ID.json` par pièce), la trame est calculée avant et après les
//! corrections d'après le texte (`lecture::verif_texte`), et chaque rangée est comparée au
//! montant de sa ligne (Qté × PrixAchat contre le montant lu, remise de ligne comprise).
//!
//! ```text
//! GMFLOW_SURVOL=/dossier/des/pieces GMFLOW_SURVOL_SORTIE=/chemin/survol.json \
//!   cargo test -p gmflow-core --all-features --test survol -- --ignored --nocapture
//! ```
//!
//! Les pièces sont des données réelles : elles restent hors du dépôt.

use gmflow_core::export_phenix::{self, Cellule, Colonnes, LigneBl};
use gmflow_core::lecture::extraction::Ligne;
use gmflow_core::lecture::verif_texte::{self, Totaux};
use gmflow_core::montant::{self, Decimal, dec};
use serde_json::{Value, json};

fn d(v: &Value) -> Option<Decimal> {
    montant::depuis_json(v)
}

fn texte(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn ligne(v: &Value) -> Ligne {
    Ligne {
        reference: texte(&v["reference"]),
        designation: texte(&v["designation"]),
        gencod: texte(&v["gencod"]),
        unite: texte(&v["unite"]),
        quantite: d(&v["quantite"]),
        prix_unitaire_ht: d(&v["prix_unitaire_ht"]),
        montant_ht: d(&v["montant_ht"]),
        colis: d(&v["colis"]),
        pcb: d(&v["pcb"]),
        remise_taux: d(&v["remise_taux"]),
        taux_tva: d(&v["taux_tva"]),
        deee_ht: d(&v["deee_ht"]),
        ecomob_ht: d(&v["ecomob_ht"]),
        pv_conseille: d(&v["pv_conseille"]),
        ..Default::default()
    }
}

fn en_bl(l: &Ligne, rang: usize) -> LigneBl {
    LigneBl {
        rang: rang as i32,
        reference: l.reference.clone(),
        designation: l.designation.clone(),
        gencod: l.gencod.clone(),
        quantite: l.quantite,
        prix_unitaire_ht: l.prix_unitaire_ht,
        montant_ht: l.montant_ht,
        colis: l.colis,
        pcb: l.pcb,
        remise_taux: l.remise_taux,
        taux_tva: l.taux_tva,
        deee_ht: l.deee_ht,
        ecomob_ht: l.ecomob_ht,
        pv_conseille: l.pv_conseille,
        ..Default::default()
    }
}

fn nombre(r: &[(&'static str, Cellule)], col: &str) -> Option<Decimal> {
    r.iter().find_map(|(c, v)| match v {
        Cellule::Nombre(x) if *c == col => Some(*x),
        _ => None,
    })
}

/// Bilan d'une trame : rangées, rangées dont Qté × PrixAchat ne donne pas le montant de leur
/// ligne, somme Qté × PrixAchat.
fn bilan(lignes: &[Ligne]) -> Value {
    let bl: Vec<LigneBl> = lignes
        .iter()
        .enumerate()
        .map(|(i, l)| en_bl(l, i))
        .collect();
    let t = export_phenix::trame(&bl, Some("X001"), Colonnes::LesDeux);
    let (mut somme, mut en_ecart, mut sans_prix) = (Decimal::ZERO, 0, 0);
    let mut exemples = Vec::new();
    for (r, l) in t.rangees.iter().zip(lignes) {
        let (q, pa) = (nombre(r, "Qté à commander"), nombre(r, "PrixAchat"));
        let (Some(q), Some(pa)) = (q, pa) else {
            sans_prix += 1;
            continue;
        };
        somme += q * pa;
        // Rangée fusionnée (même article sur plusieurs lignes) : pas comparée ligne à ligne.
        let (Some(m), true) = (l.montant_ht, t.rangees.len() == lignes.len()) else {
            continue;
        };
        let net = Decimal::ONE
            - l.remise_taux
                .filter(|x| *x > Decimal::ZERO && *x < dec!(100))
                .unwrap_or_default()
                / dec!(100);
        let tol = (m.abs() * dec!(0.005)).max(dec!(0.05));
        if (q * pa - m).abs() > tol && (q * pa * net - m).abs() > tol {
            en_ecart += 1;
            if exemples.len() < 3 {
                exemples.push(json!({
                    "ref": l.reference, "q": q, "pa": pa, "montant": m
                }));
            }
        }
    }
    json!({
        "rangees": t.rangees.len(), "en_ecart": en_ecart, "sans_prix": sans_prix,
        "somme_trame": somme.round_dp(2).to_string(), "exemples": exemples,
    })
}

#[test]
#[ignore]
fn survol_hors_ligne() {
    let (Ok(dossier), Ok(sortie)) = (
        std::env::var("GMFLOW_SURVOL"),
        std::env::var("GMFLOW_SURVOL_SORTIE"),
    ) else {
        return;
    };
    let mut fichiers: Vec<_> = std::fs::read_dir(&dossier)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    fichiers.sort();
    let mut res = Vec::new();
    for f in fichiers {
        let Ok(p) = serde_json::from_slice::<Value>(&std::fs::read(&f).unwrap()) else {
            continue;
        };
        let doc = &p["document"];
        let avant: Vec<Ligne> = p["lignes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(ligne)
            .collect();
        if avant.is_empty() {
            continue;
        }
        let mut apres = avant.clone();
        let totaux = Totaux {
            ht: d(&doc["montant_ht"]),
            remise_ht: d(&doc["remise_ht"]),
            remise_taux: d(&doc["remise_taux"]),
            annexes_ht: d(&doc["annexes_ht"]),
            tva: d(&doc["montant_tva"]),
        };
        let a_retirer = verif_texte::corriger_sur_place(
            &mut apres,
            doc["texte"].as_str().unwrap_or_default(),
            totaux,
        );
        let regles: Vec<String> = apres
            .iter()
            .flat_map(|l| l.ajustements.0.iter().map(|a| a.regle.clone()))
            .collect();
        let mut garde = apres
            .iter()
            .zip(&a_retirer)
            .filter(|(_, r)| !**r)
            .map(|(l, _)| l.clone());
        let apres: Vec<Ligne> = garde.by_ref().collect();
        res.push(json!({
            "id": doc["id"], "type": doc["type"], "fournisseur": doc["fournisseur_nom"],
            "numero": doc["numero"], "ht": doc["montant_ht"],
            "regles": regles, "retirees": a_retirer.iter().filter(|r| **r).count(),
            "avant": bilan(&avant), "apres": bilan(&apres),
        }));
    }
    std::fs::write(sortie, serde_json::to_vec_pretty(&res).unwrap()).unwrap();
    println!("{} pièces", res.len());
}
