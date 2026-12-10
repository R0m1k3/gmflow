//! Montants d'une facture émise : arrondi au centime ligne par ligne, puis par taux de TVA.
//!
//! TTC = HT arrondi + TVA arrondie (jamais la TVA calculée sur un HT non arrondi) : 398 781 × 1,2 %
//! donne 4 785,37 HT, 957,07 de TVA et 5 742,44 TTC.

use std::collections::BTreeMap;

use crate::montant::{Decimal, centimes};

use super::modele::LigneFacture;

/// Total d'une ligne : quantité × prix unitaire, arrondi au centime.
pub fn total_ligne(l: &LigneFacture) -> Decimal {
    centimes(l.quantite * l.prix_unitaire_ht)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TotalTaux {
    pub taux: Decimal,
    pub base_ht: Decimal,
    pub tva: Decimal,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Totaux {
    pub lignes: Vec<Decimal>,
    /// Un total par taux de TVA, du plus petit au plus grand.
    pub par_taux: Vec<TotalTaux>,
    pub ht: Decimal,
    pub tva: Decimal,
    pub ttc: Decimal,
}

pub fn totaux(lignes: &[LigneFacture]) -> Totaux {
    let totaux_lignes: Vec<Decimal> = lignes.iter().map(total_ligne).collect();
    let mut bases: BTreeMap<Decimal, Decimal> = BTreeMap::new();
    for (l, t) in lignes.iter().zip(&totaux_lignes) {
        *bases.entry(l.taux_tva.normalize()).or_default() += *t;
    }
    let par_taux: Vec<TotalTaux> = bases
        .into_iter()
        .map(|(taux, base_ht)| TotalTaux {
            taux,
            base_ht,
            tva: centimes(base_ht * taux / Decimal::ONE_HUNDRED),
        })
        .collect();
    let ht: Decimal = par_taux.iter().map(|t| t.base_ht).sum();
    let tva: Decimal = par_taux.iter().map(|t| t.tva).sum();
    Totaux {
        lignes: totaux_lignes,
        par_taux,
        ht,
        tva,
        ttc: ht + tva,
    }
}

/// « 4 785,37 » : espace insécable entre les milliers, virgule décimale.
pub fn fr(v: Decimal, decimales: u32) -> String {
    let v = crate::montant::arrondi(v, decimales);
    let texte = format!("{:.*}", decimales as usize, v.abs());
    let (entier, dec) = texte.split_once('.').unwrap_or((&texte, ""));
    let mut groupes = String::new();
    for (i, c) in entier.chars().enumerate() {
        if i > 0 && (entier.len() - i) % 3 == 0 {
            groupes.push('\u{a0}');
        }
        groupes.push(c);
    }
    let signe = if v.is_sign_negative() && !v.is_zero() {
        "-"
    } else {
        ""
    };
    if dec.is_empty() {
        format!("{signe}{groupes}")
    } else {
        format!("{signe}{groupes},{dec}")
    }
}

/// Quantité : trois décimales au plus, sans zéros inutiles (« 3,52 », « 12 »).
pub fn fr_quantite(v: Decimal) -> String {
    let v = crate::montant::arrondi(v, 3).normalize();
    fr(v, v.scale())
}

/// Taux de TVA : « 20 % », « 5,5 % ».
pub fn fr_taux(v: Decimal) -> String {
    let v = v.normalize();
    format!("{}\u{a0}%", fr(v, v.scale()))
}

/// Prix unitaire : deux décimales, plus si le prix en a (« 38,00 », « 0,0125 »).
pub fn fr_prix(v: Decimal) -> String {
    let v = crate::montant::arrondi(v, 4).normalize();
    fr(v, v.scale().max(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montant::dec;

    fn ligne(q: Decimal, pu: Decimal, taux: Decimal) -> LigneFacture {
        LigneFacture {
            designation: "x".into(),
            detail: None,
            quantite: q,
            unite: None,
            prix_unitaire_ht: pu,
            taux_tva: taux,
        }
    }

    #[test]
    fn rtmp_de_novembre_ttc_sur_ht_arrondi() {
        let t = totaux(&[ligne(dec!(1), dec!(4785.37), dec!(20))]);
        assert_eq!(t.ht, dec!(4785.37));
        assert_eq!(t.tva, dec!(957.07));
        assert_eq!(t.ttc, dec!(5742.44));
    }

    #[test]
    fn arrondi_par_ligne_puis_par_taux() {
        // 3 × 0,335 = 1,005 -> 1,01 par ligne ; la TVA se calcule sur la somme des lignes arrondies.
        let t = totaux(&[
            ligne(dec!(3), dec!(0.335), dec!(20)),
            ligne(dec!(3), dec!(0.335), dec!(20)),
            ligne(dec!(2), dec!(10), dec!(5.5)),
        ]);
        assert_eq!(t.lignes, vec![dec!(1.01), dec!(1.01), dec!(20.00)]);
        assert_eq!(t.par_taux.len(), 2);
        assert_eq!(t.par_taux[0].taux, dec!(5.5));
        assert_eq!(t.par_taux[0].tva, dec!(1.10));
        assert_eq!(t.par_taux[1].base_ht, dec!(2.02));
        assert_eq!(t.par_taux[1].tva, dec!(0.40));
        assert_eq!(t.ht, dec!(22.02));
        assert_eq!(t.ttc, dec!(23.52));
    }

    #[test]
    fn rachat_carton_sans_tva() {
        let t = totaux(&[ligne(dec!(3.52), dec!(38), dec!(0))]);
        assert_eq!(t.ht, dec!(133.76));
        assert_eq!(t.tva, dec!(0));
        assert_eq!(t.ttc, dec!(133.76));
    }

    #[test]
    fn formats_francais() {
        assert_eq!(fr(dec!(5742.44), 2), "5\u{a0}742,44");
        assert_eq!(fr(dec!(1234567.8), 2), "1\u{a0}234\u{a0}567,80");
        assert_eq!(fr(dec!(-12.5), 2), "-12,50");
        assert_eq!(fr_quantite(dec!(3.520)), "3,52");
        assert_eq!(fr_quantite(dec!(12)), "12");
        assert_eq!(fr_taux(dec!(20.000)), "20\u{a0}%");
        assert_eq!(fr_taux(dec!(5.5)), "5,5\u{a0}%");
        assert_eq!(fr_prix(dec!(38)), "38,00");
        assert_eq!(fr_prix(dec!(0.0125)), "0,0125");
    }
}
