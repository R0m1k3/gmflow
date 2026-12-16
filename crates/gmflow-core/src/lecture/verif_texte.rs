//! Lignes relues contre le texte imprimé de la pièce, sans Claude : ce que Claude a lu et que le
//! document contredit est remplacé par ce qu'il imprime, jamais par une valeur déduite d'autre
//! chose que lui. Chaque changement est noté dans la trace de la ligne (`Ligne::ajustements`).
//!
//! - [`prix_imprime`] : prix unitaire lu qui n'est imprimé nulle part et ne donne pas le montant
//!   de la ligne (MAPADIS : « 0,770 » lu 0,0257 = 0,770 ÷ 30) → montant ÷ quantité, si ce prix
//!   est imprimé.
//! - [`eco_imprimee`] : éco-participation unitaire à 3 ou 4 décimales (total ÷ quantité) alors
//!   que la pièce imprime « ECO MAISON : 6 0.01 0.08 » → 0,01 (TENDANCE).
//! - [`unites_imprimees`] : quantité en kg et, sous la ligne, « 10 pelotes à 0,70 € » (Gründl)
//!   → 10 pelotes à 0,70 €, si 10 × 0,70 donne le montant de la ligne.
//! - [`quantite_imprimee`] : article gratuit sans quantité lue (« 10,00 pc. 0,00 0,00 »).
//! - [`recapitulatif`] : facture ou BL qui imprime un récapitulatif (par gamme et par prix, sans
//!   référence) puis le détail article par article : les lignes du récapitulatif sont retirées
//!   quand le détail seul fait le HT (GLAMA : lignes doublées, trame à 2 × le HT).
//! - [`sans_valeur`] : rangée d'information (« INFO CLIENT ») ni quantité, ni prix, ni montant.

use std::sync::LazyLock;

use regex::Regex;

use super::extraction::{Ligne, eco_lignes, nombres, regle};
use crate::controles::lignes_font_le_ht;
use crate::montant::{self, Decimal};
use rust_decimal_macros::dec;

fn positif(v: Option<Decimal>) -> Option<Decimal> {
    v.filter(|x| *x > Decimal::ZERO)
}

fn nombre(s: &str) -> Option<Decimal> {
    montant::depuis_texte(&s.replace(',', "."))
}

fn net(l: &Ligne) -> Decimal {
    Decimal::ONE
        - l.remise_taux
            .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
            .unwrap_or_default()
            / Decimal::ONE_HUNDRED
}

/// Écart permis entre un montant lu et quantité × prix : l'arrondi du prix imprimé.
fn tolerance(m: Decimal) -> Decimal {
    (m * dec!(0.005)).max(dec!(0.02))
}

fn imprime(v: Decimal, n: &[Decimal]) -> bool {
    n.iter().any(|x| (x - v).abs() < dec!(0.0005))
}

/// Totaux de la pièce, pour savoir si les montants de ses lignes sont les bons.
#[derive(Debug, Clone, Copy, Default)]
pub struct Totaux {
    pub ht: Option<Decimal>,
    pub remise_ht: Option<Decimal>,
    pub remise_taux: Option<Decimal>,
    pub annexes_ht: Option<Decimal>,
}

/// Prix unitaire lu qui ne donne pas le montant de la ligne (MAPADIS : « 0,770 » lu 0,0257 =
/// 0,770 ÷ 30 ; AUXENCE : « 52,000 » lu 152 dans un texte qui colle la quantité au prix) :
/// remplacé par montant ÷ quantité quand les montants des lignes font le HT de la pièce ou que ce
/// prix est imprimé. Une ligne qui a une remise lue et dont le prix lu est imprimé (prix brut)
/// n'est pas touchée. Rend le nombre de lignes changées.
pub fn prix_imprime(lignes: &mut [Ligne], texte: &str, totaux: Totaux) -> usize {
    let n = nombres(texte);
    let somme: Decimal = lignes.iter().filter_map(|l| l.montant_ht).sum();
    let montants_justes = totaux.ht.is_some_and(|ht| {
        lignes_font_le_ht(
            somme,
            eco_lignes(lignes),
            ht,
            totaux.remise_ht,
            totaux.remise_taux,
            totaux.annexes_ht,
        )
    });
    let mut changees = 0;
    for l in lignes.iter_mut() {
        let (Some(q), Some(pu), Some(m)) = (
            positif(l.quantite),
            positif(l.prix_unitaire_ht),
            positif(l.montant_ht),
        ) else {
            continue;
        };
        let t = tolerance(m);
        // Le prix lu donne le montant, ou une remise de ligne lue (donc imprimée) explique
        // l'écart d'un prix brut imprimé : rien à corriger.
        let remise = l.remise_taux.is_some_and(|r| r > Decimal::ZERO);
        if (q * pu * net(l) - m).abs() <= t
            || (q * pu - m).abs() <= t
            || (remise && imprime(pu, &n))
        {
            continue;
        }
        let Some(p) = montant::prix(m / q) else {
            continue;
        };
        if (q * p - m).abs() <= t && (montants_justes || imprime(p, &n)) {
            let avant = l.prix_unitaire_ht;
            l.prix_unitaire_ht = Some(p);
            l.noter(regle::PRIX_IMPRIME, "prix_unitaire_ht", avant, Some(p));
            changees += 1;
        }
    }
    changees
}

/// « ECO MAISON : 6 0.01 0.08 » : quantité, éco unitaire, éco de la ligne.
static ECO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\beco[^\n\d]*?\s(\d+)\s+(\d+[.,]\d{2})\s+(\d+[.,]\d{2})\s*$")
        .expect("motif éco")
});

/// Éco-participation unitaire lue à plus de 2 décimales (total ÷ quantité) alors que la pièce
/// imprime une ligne « éco : quantité, éco unitaire, total » où quantité × éco unitaire donne le
/// total à l'arrondi près et où l'éco unitaire est à moins d'un demi-centime de la valeur lue :
/// l'éco imprimée est prise. Rien si deux éco imprimées différentes conviennent. Rend le nombre
/// de valeurs changées.
pub fn eco_imprimee(lignes: &mut [Ligne], texte: &str) -> usize {
    let imprimees: Vec<(Decimal, Decimal, Decimal)> = texte
        .lines()
        .filter_map(|t| ECO.captures(t))
        .filter_map(|c| Some((nombre(&c[1])?, nombre(&c[2])?, nombre(&c[3])?)))
        .filter(|(q, u, t)| (q * u - t).abs() <= q * dec!(0.005) + dec!(0.005))
        .collect();
    if imprimees.is_empty() {
        return 0;
    }
    let mut changees = 0;
    for l in lignes.iter_mut() {
        let Some(q) = positif(l.quantite) else {
            continue;
        };
        for champ in ["deee_ht", "ecomob_ht"] {
            let v = if champ == "deee_ht" {
                l.deee_ht
            } else {
                l.ecomob_ht
            };
            let Some(e) = positif(v) else {
                continue;
            };
            if (e * dec!(100)).fract().is_zero() {
                continue;
            }
            let mut candidates: Vec<Decimal> = imprimees
                .iter()
                .filter(|(n, u, _)| *n == q && (*u - e).abs() <= dec!(0.005))
                .map(|(_, u, _)| *u)
                .collect();
            candidates.sort();
            candidates.dedup();
            if let [u] = candidates[..] {
                if champ == "deee_ht" {
                    l.deee_ht = Some(u);
                } else {
                    l.ecomob_ht = Some(u);
                }
                l.noter(regle::ECO_IMPRIMEE, champ, Some(e), Some(u));
                changees += 1;
            }
        }
    }
    changees
}

/// Lignes du texte qui commencent par la référence (après un éventuel numéro de position) :
/// index de la première, dont la référence est suivie d'un espace.
fn ligne_de(reference: &str, lignes: &[&str]) -> Option<usize> {
    let motif = Regex::new(&format!(
        r"^\s*(?:\d{{1,4}}\s+)?{}(?:\s|$)",
        regex::escape(reference)
    ))
    .ok()?;
    lignes.iter().position(|t| motif.is_match(t))
}

/// « 10 pelotes à 0,70 € » sous une ligne : nombre d'unités, unité, prix de l'unité.
static UNITES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(\d+)\s+(\p{L}+)\s+(?:à|a|x|à\s+la\s+pièce\s+)\s*(\d+[.,]\d+)\s*(?:€|eur)")
        .expect("motif unités")
});

/// Ligne dont la quantité est un poids alors que le document imprime juste dessous le nombre
/// d'unités et leur prix (« 10 pelotes à 0,70 € », Gründl : « 0,50 kg 14,00 7,00 ») : quantité,
/// unité et prix de ces unités sont pris si N × prix donne le montant de la ligne. Rend le
/// nombre de lignes changées.
pub fn unites_imprimees(lignes: &mut [Ligne], texte: &str) -> usize {
    let rangs: Vec<&str> = texte.lines().collect();
    let mut changees = 0;
    for l in lignes.iter_mut() {
        let (Some(q), Some(m), Some(r)) = (
            positif(l.quantite),
            positif(l.montant_ht),
            l.reference
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty()),
        ) else {
            continue;
        };
        // Seulement un poids ou une mesure : une quantité entière en unités reste telle quelle.
        if !(l.vendu_a_la_mesure() || !q.fract().is_zero() || mesure_imprimee(&rangs, r)) {
            continue;
        }
        let Some(i) = ligne_de(r, &rangs) else {
            continue;
        };
        for t in rangs.iter().skip(i + 1).take(4) {
            // Rangée d'un autre article : ses unités ne sont pas celles de cette ligne.
            if RANGEE.is_match(t) {
                break;
            }
            let Some(c) = UNITES.captures(t) else {
                continue;
            };
            let (Some(n), Some(p)) = (nombre(&c[1]), nombre(&c[3])) else {
                continue;
            };
            if n > Decimal::ZERO
                && p > Decimal::ZERO
                && n.fract().is_zero()
                && (n * p - m).abs() <= tolerance(m)
                && let (Some(nq), Some(np)) = (montant::quantite(n), montant::prix(p))
            {
                let (avant_q, avant_p) = (l.quantite, l.prix_unitaire_ht);
                l.quantite = Some(nq);
                l.prix_unitaire_ht = Some(np);
                l.unite = Some(c[2].to_lowercase());
                l.noter(regle::UNITES_IMPRIMEES, "quantite", avant_q, Some(nq));
                l.noter(
                    regle::UNITES_IMPRIMEES,
                    "prix_unitaire_ht",
                    avant_p,
                    Some(np),
                );
                changees += 1;
                break;
            }
        }
    }
    changees
}

/// Rangée d'article imprimée : position, référence puis quantité, prix et montant en fin de ligne.
static RANGEE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*\d{1,4}\s+\S+\s.*\d+[.,]\d{2}\s+\d+[.,]\d{2}\s*$").expect("motif rangée")
});

/// La ligne du texte qui porte la référence imprime-t-elle une quantité en kg, g, m ou L ?
fn mesure_imprimee(rangs: &[&str], reference: &str) -> bool {
    static MESURE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\d\s?(?:kg|g|m|ml|l|cl)\b").expect("motif mesure"));
    ligne_de(reference, rangs).is_some_and(|i| MESURE.is_match(rangs[i]))
}

/// Article gratuit : « 43  1000-AF-253   10,00 pc.   0,00   0,00 ».
fn gratuit(reference: &str) -> Option<Regex> {
    Regex::new(&format!(
        r"(?i)^\s*(?:\d{{1,4}}\s+)?{}\s+(\d+(?:[.,]\d+)?)\s*\p{{L}}{{1,6}}\.?\s+0(?:[.,]0+)?\s+0(?:[.,]0+)?\s*$",
        regex::escape(reference)
    ))
    .ok()
}

/// Ligne lue sans quantité, sans prix et sans montant (un article gratuit : brochure, échantillon)
/// alors que le texte imprime « quantité, unité, 0,00, 0,00 » sur la ligne de sa référence :
/// la quantité imprimée est prise (prix 0). Rend le nombre de lignes changées.
pub fn quantite_imprimee(lignes: &mut [Ligne], texte: &str) -> usize {
    let rangs: Vec<&str> = texte.lines().collect();
    let mut changees = 0;
    for l in lignes.iter_mut() {
        let nulle = |v: Option<Decimal>| v.is_none_or(|x| x.is_zero());
        if !(nulle(l.quantite) && nulle(l.prix_unitaire_ht) && nulle(l.montant_ht)) {
            continue;
        }
        let Some(r) = l
            .reference
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
        else {
            continue;
        };
        let Some(motif) = gratuit(r) else {
            continue;
        };
        let q = rangs
            .iter()
            .find_map(|t| motif.captures(t))
            .and_then(|c| nombre(&c[1]))
            .filter(|q| *q > Decimal::ZERO && q.fract().is_zero())
            .and_then(montant::quantite);
        if let Some(q) = q {
            let avant = l.quantite;
            l.quantite = Some(q);
            l.prix_unitaire_ht.get_or_insert(Decimal::ZERO);
            l.montant_ht.get_or_insert(Decimal::ZERO);
            l.noter(regle::QUANTITE_IMPRIMEE, "quantite", avant, Some(q));
            changees += 1;
        }
    }
    changees
}

/// Rangée d'information sans article ni valeur (« 11111 INFO CLIENT » suivie de la liste des
/// articles non livrés) : ni quantité, ni prix, ni montant, ni gencod, ni colis.
pub fn sans_valeur(l: &Ligne) -> bool {
    let nul = |v: Option<Decimal>| v.is_none_or(|x| x.is_zero());
    nul(l.quantite)
        && nul(l.prix_unitaire_ht)
        && nul(l.montant_ht)
        && nul(l.colis)
        && l.gencod.as_deref().is_none_or(|g| g.trim().is_empty())
}

/// Lignes sans référence ni gencod d'un récapitulatif imprimé avant le détail : rend, ligne par
/// ligne, vrai pour celles à retirer. Seulement si les lignes avec référence ou gencod font le HT
/// de la pièce alors que toutes les lignes ne le font pas, et si les autres (au moins 5) pèsent
/// à peu près un HT (à 10 % près) : elles répètent le détail, elles n'en sont pas une partie.
pub fn recapitulatif(lignes: &[Ligne], totaux: Totaux) -> Vec<bool> {
    let aucune = vec![false; lignes.len()];
    let Some(ht) = totaux.ht.filter(|h| *h > Decimal::ZERO) else {
        return aucune;
    };
    let sans_ref = |l: &Ligne| {
        let vide = |s: &Option<String>| s.as_deref().is_none_or(|v| v.trim().is_empty());
        vide(&l.reference) && vide(&l.gencod)
    };
    let somme = |f: &dyn Fn(&Ligne) -> bool| -> Decimal {
        lignes
            .iter()
            .filter(|l| f(l))
            .filter_map(|l| l.montant_ht)
            .sum()
    };
    let font = |s: Decimal, l: &[Ligne]| {
        lignes_font_le_ht(
            s,
            eco_lignes(l),
            ht,
            totaux.remise_ht,
            totaux.remise_taux,
            totaux.annexes_ht,
        )
    };
    let (n_sans, avec_ref): (Vec<&Ligne>, Vec<&Ligne>) = lignes.iter().partition(|l| sans_ref(l));
    if n_sans.len() < 5 || avec_ref.is_empty() {
        return aucune;
    }
    let (s_sans, s_avec) = (somme(&sans_ref), somme(&|l| !sans_ref(l)));
    let detail: Vec<Ligne> = avec_ref.into_iter().cloned().collect();
    let tout: Decimal = lignes.iter().filter_map(|l| l.montant_ht).sum();
    if font(tout, lignes)
        || !font(s_avec, &detail)
        || s_sans < ht * dec!(0.9)
        || s_sans > ht * dec!(1.1)
    {
        return aucune;
    }
    lignes.iter().map(sans_ref).collect()
}

/// Les quatre corrections d'après le texte, sur place. Rend, ligne par ligne, si la ligne est
/// maintenant une rangée d'information à retirer ([`sans_valeur`]).
pub fn corriger_sur_place(lignes: &mut [Ligne], texte: &str, totaux: Totaux) -> Vec<bool> {
    prix_imprime(lignes, texte, totaux);
    eco_imprimee(lignes, texte);
    unites_imprimees(lignes, texte);
    quantite_imprimee(lignes, texte);
    let recap = recapitulatif(lignes, totaux);
    lignes
        .iter()
        .zip(recap)
        .map(|(l, r)| r || sans_valeur(l))
        .collect()
}

/// Toutes les corrections d'après le texte, puis retrait des rangées d'information. Rend le
/// nombre de lignes changées ou retirées.
pub fn corriger(lignes: &mut Vec<Ligne>, texte: &str, totaux: Totaux) -> usize {
    let mut n = prix_imprime(lignes, texte, totaux);
    n += eco_imprimee(lignes, texte);
    n += unites_imprimees(lignes, texte);
    n += quantite_imprimee(lignes, texte);
    let avant = lignes.len();
    let recap = recapitulatif(lignes, totaux);
    let mut i = 0;
    lignes.retain(|l| {
        i += 1;
        !(recap[i - 1] || sans_valeur(l))
    });
    n + (avant - lignes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn l(q: Decimal, pu: Decimal, m: Decimal) -> Ligne {
        Ligne {
            reference: Some("73873".into()),
            designation: Some("SERV 40X40".into()),
            quantite: Some(q),
            prix_unitaire_ht: Some(pu),
            montant_ht: Some(m),
            ..Default::default()
        }
    }

    const MAPADIS: &str = "73873     30X20 SERV 40X40 3P POMME DE PIN LN     600    0,770     1    335389 073873 5    30   0,770   0,770    2     23,10\n\
        73796     13X20 SERV 33X33 3P COUPES LN     260    0,868     2    335389 073796 7    26   0,868   0,868    2     22,57";

    #[test]
    fn prix_pris_pour_une_division_remplace_par_le_prix_imprime() {
        let mut v = vec![l(dec!(30), dec!(0.0257), dec!(23.10))];
        assert_eq!(prix_imprime(&mut v, MAPADIS, Totaux::default()), 1);
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.77)));
        assert_eq!(v[0].ajustements.0[0].regle, regle::PRIX_IMPRIME);
        assert_eq!(v[0].ajustements.0[0].avant, Some(dec!(0.0257)));
    }

    #[test]
    fn prix_lu_juste_ou_confirme_par_le_texte_jamais_touche() {
        // quantité × prix = montant
        let mut v = vec![l(dec!(30), dec!(0.77), dec!(23.10))];
        assert_eq!(prix_imprime(&mut v, MAPADIS, Totaux::default()), 0);
        // prix imprimé (brut avant remise lue) même s'il ne donne pas le montant
        let mut brut = l(dec!(30), dec!(0.868), dec!(23.10));
        brut.remise_taux = Some(dec!(5));
        let mut v = vec![brut];
        assert_eq!(prix_imprime(&mut v, MAPADIS, Totaux::default()), 0);
        // le prix déduit n'est pas imprimé : rien n'est inventé
        let mut v = vec![l(dec!(30), dec!(0.0257), dec!(23.40))];
        assert_eq!(prix_imprime(&mut v, MAPADIS, Totaux::default()), 0);
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.0257)));
    }

    #[test]
    fn prix_net_d_une_remise_de_ligne_respecte() {
        let mut ligne = l(dec!(10), dec!(1.01), dec!(7.47));
        ligne.remise_taux = Some(dec!(26));
        let mut v = vec![ligne];
        assert_eq!(
            prix_imprime(
                &mut v,
                "10   1,010 €   26,0%   0,747 €   7,474 €",
                Totaux::default()
            ),
            0
        );
    }

    #[test]
    fn prix_colle_a_la_quantite_par_l_extraction_du_texte() {
        // AUXENCE : le texte extrait colle la quantité « 1 » au prix (« 152,000   52,001 ») ;
        // lu 152 pour un prix imprimé 52,000 et un montant 52,00.
        let t = " UCDISPLAY 20 PORTES 20 PR3700536100799 152,000   52,001PR-CCO-140\n UCDISPLAY 16 PORTES 16 PR3700536107231 146,400   46,401PR-POP-228\n";
        let mut v = vec![l(dec!(1), dec!(152), dec!(52))];
        assert_eq!(prix_imprime(&mut v, t, Totaux::default()), 0);
        // Les montants des lignes font le HT (52,00 + 46,40 = 98,40) : le prix est corrigé.
        let mut v = vec![
            l(dec!(1), dec!(152), dec!(52)),
            l(dec!(1), dec!(146.4), dec!(46.4)),
        ];
        let totaux = Totaux {
            ht: Some(dec!(98.4)),
            ..Default::default()
        };
        assert_eq!(prix_imprime(&mut v, t, totaux), 2);
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(52)));
        assert_eq!(v[1].prix_unitaire_ht, Some(dec!(46.4)));
    }

    const TENDANCE: &str = "               ECO MAISON :                                  6            0.01         0.08\n\
        3101102        FLEXIBLE DE DOUCHE        6            2.05        12.30\n\
        4101143        ABATTANT WC MDF           4            7.25        29.00\n\
               ECO MAISON :                                  4            0.12         0.49\n";

    #[test]
    fn eco_unitaire_imprimee_prise_telle_quelle() {
        let mut a = l(dec!(6), dec!(2.05), dec!(12.30));
        a.ecomob_ht = Some(dec!(0.0141));
        let mut b = l(dec!(4), dec!(7.25), dec!(29));
        b.ecomob_ht = Some(dec!(0.122));
        let mut c = l(dec!(12), dec!(1), dec!(12));
        c.ecomob_ht = Some(dec!(0.05));
        let mut v = vec![a, b, c];
        assert_eq!(eco_imprimee(&mut v, TENDANCE), 2);
        assert_eq!(v[0].ecomob_ht, Some(dec!(0.01)));
        assert_eq!(v[1].ecomob_ht, Some(dec!(0.12)));
        assert_eq!(v[2].ecomob_ht, Some(dec!(0.05)));
        assert_eq!(v[0].ajustements.0[0].regle, regle::ECO_IMPRIMEE);
    }

    #[test]
    fn eco_loin_de_l_imprimee_laissee() {
        let mut a = l(dec!(6), dec!(2.05), dec!(12.30));
        a.ecomob_ht = Some(dec!(0.0333));
        let mut v = vec![a];
        assert_eq!(eco_imprimee(&mut v, TENDANCE), 0);
    }

    const GRUNDL: &str = " 1    11111\n      INFO CLIENT\n      Folgende Artikel sind nicht verfügbar:\n\
        2     760-03                                  0,50 kg                       14,00               7,00\n      Lisa Premium uni\n      10 pelotes à 0,70 €\n\
        3     760-33                                  1,00 kg                       14,00              14,00\n      Lisa Premium uni\n      20 pelotes à 0,70 €\n\
        4     760-34                                  1,00 kg                       14,00              14,00\n      Lisa Premium uni\n\
        43      1000-AF-253                       10,00 pc.            0,00                    0,00\n      Instructions\n";

    fn grundl(r: &str, q: Decimal, pu: Decimal, m: Decimal) -> Ligne {
        Ligne {
            reference: Some(r.into()),
            quantite: Some(q),
            prix_unitaire_ht: Some(pu),
            montant_ht: Some(m),
            unite: Some("C62".into()),
            ..Default::default()
        }
    }

    #[test]
    fn pelotes_imprimees_remplacent_le_poids() {
        let mut v = vec![
            grundl("760-03", dec!(0.5), dec!(14), dec!(7)),
            grundl("760-33", dec!(1), dec!(14), dec!(14)),
        ];
        assert_eq!(unites_imprimees(&mut v, GRUNDL), 2);
        assert_eq!(v[0].quantite, Some(dec!(10)));
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.7)));
        assert_eq!(v[0].montant_ht, Some(dec!(7)));
        assert_eq!(v[0].unite.as_deref(), Some("pelotes"));
        // 20 × 0,70 = 14 : le « 1,00 kg » n'est une mesure que si le texte le dit, ici oui
        assert_eq!(v[1].quantite, Some(dec!(20)));
    }

    #[test]
    fn poids_garde_sans_unites_imprimees() {
        let mut v = vec![grundl("760-34", dec!(1), dec!(14), dec!(14))];
        assert_eq!(unites_imprimees(&mut v, GRUNDL), 0);
        assert_eq!(v[0].quantite, Some(dec!(1)));
        // total qui ne colle pas : rien n'est pris
        let mut v = vec![grundl("760-03", dec!(0.5), dec!(14), dec!(8))];
        assert_eq!(unites_imprimees(&mut v, GRUNDL), 0);
    }

    #[test]
    fn article_gratuit_garde_sa_quantite_imprimee_et_info_client_part() {
        let info = Ligne {
            reference: Some("11111".into()),
            designation: Some("INFO CLIENT".into()),
            quantite: Some(Decimal::ZERO),
            prix_unitaire_ht: Some(Decimal::ZERO),
            montant_ht: Some(Decimal::ZERO),
            ..Default::default()
        };
        let gratuit = Ligne {
            reference: Some("1000-AF-253".into()),
            designation: Some("Instructions".into()),
            gencod: Some("4036014314679".into()),
            quantite: Some(Decimal::ZERO),
            prix_unitaire_ht: Some(Decimal::ZERO),
            montant_ht: Some(Decimal::ZERO),
            ..Default::default()
        };
        let mut v = vec![info, grundl("760-03", dec!(1), dec!(14), dec!(14)), gratuit];
        assert_eq!(quantite_imprimee(&mut v, GRUNDL), 1);
        assert_eq!(v[2].quantite, Some(dec!(10)));
        assert_eq!(corriger(&mut v, GRUNDL, Totaux::default()), 1);
        // « INFO CLIENT » retirée, l'article gratuit gardé avec 10 à 0
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].quantite, Some(dec!(10)));
        assert_eq!(v[1].prix_unitaire_ht, Some(Decimal::ZERO));
    }

    #[test]
    fn recapitulatif_doublant_le_detail_retire() {
        let sans = |n: usize| -> Vec<Ligne> {
            (0..n)
                .map(|i| Ligne {
                    designation: Some(format!("GAMME {i}")),
                    quantite: Some(dec!(1)),
                    prix_unitaire_ht: Some(dec!(10)),
                    montant_ht: Some(dec!(10)),
                    ..Default::default()
                })
                .collect()
        };
        let avec = |n: usize| -> Vec<Ligne> {
            (0..n)
                .map(|i| Ligne {
                    reference: Some(format!("REF{i}")),
                    quantite: Some(dec!(1)),
                    prix_unitaire_ht: Some(dec!(10)),
                    montant_ht: Some(dec!(10)),
                    ..Default::default()
                })
                .collect()
        };
        let mut v = sans(6);
        v.extend(avec(6));
        let totaux = Totaux {
            ht: Some(dec!(60)),
            ..Default::default()
        };
        let r = recapitulatif(&v, totaux);
        assert_eq!(r.iter().filter(|x| **x).count(), 6);
        assert!(r[..6].iter().all(|x| *x));
        // Les lignes sans référence font une partie du HT, pas un double : gardées.
        let mut v = sans(6);
        v.extend(avec(6));
        let totaux = Totaux {
            ht: Some(dec!(120)),
            ..Default::default()
        };
        assert!(recapitulatif(&v, totaux).iter().all(|x| !*x));
        // Le HT est déjà celui de toutes les lignes : rien.
        let totaux = Totaux {
            ht: Some(dec!(120)),
            ..Default::default()
        };
        let mut v = sans(6);
        v.extend(avec(6));
        assert!(recapitulatif(&v, totaux).iter().all(|x| !*x));
    }

    #[test]
    fn ligne_de_service_avec_montant_seul_gardee() {
        let s = Ligne {
            designation: Some("Honoraires".into()),
            montant_ht: Some(dec!(348)),
            ..Default::default()
        };
        assert!(!sans_valeur(&s));
    }
}
