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
//! - [`taxes_unitaires`] : taxe par unité imprimée sous l'article (« Taxe: Taxe sucre 0,0204€ »,
//!   LIDIS) → ajoutée au prix unitaire et au montant de la ligne, retirée des montants annexes.
//! - [`tva_par_code`] : taux de TVA donné par un code (« 1 », « 2 ») que le tableau
//!   « Ventilation / code TVA » traduit → le taux du code, retrouvé sur la TVA de la pièce.
//! - [`gencod_imprime`] : gencod lu dont la clé de contrôle est fausse (CODICO : 3574380615615
//!   lu pour 3574380608615) → le seul gencod valide du texte qui n'en diffère que d'un ou deux
//!   chiffres et qu'aucune autre ligne ne porte.
//! - [`reference_de_la_designation`] : référence lue qui n'est qu'un extrait du gencod (GLAMA :
//!   « Code » 0107 de 3700003501074) alors que la désignation commence par le code article
//!   (« COSGLOSSBUNNY01 - GLOSS… ») → ce code.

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
    /// TVA de la pièce : sert à retrouver le taux de chaque code TVA ([`tva_par_code`]).
    pub tva: Option<Decimal>,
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
    gencod_imprime(lignes, texte);
    reference_de_la_designation(lignes);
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
    let mut n = gencod_imprime(lignes, texte);
    n += reference_de_la_designation(lignes);
    n += prix_imprime(lignes, texte, totaux);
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

static CHIFFRES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());

/// Gencod lu dont la clé de contrôle est fausse (chiffres mal recopiés) : remplacé par le seul
/// gencod valide imprimé dans le texte, de même longueur, qui n'en diffère que d'un ou deux
/// chiffres et qu'aucune autre ligne ne porte (CODICO : 3574380615615 lu pour 3574380608615,
/// imprimé). Sans candidat unique, le gencod reste tel quel. Rend le nombre de lignes changées.
pub fn gencod_imprime(lignes: &mut [Ligne], texte: &str) -> usize {
    use crate::lecture::xml::{est_gencod, gencod_valide};
    let net = |g: &str| g.split_whitespace().collect::<String>();
    let mut imprimes: Vec<&str> = Vec::new();
    for m in CHIFFRES.find_iter(texte) {
        let g = m.as_str();
        if gencod_valide(g) && !imprimes.contains(&g) {
            imprimes.push(g);
        }
    }
    let mut pris: Vec<String> = lignes
        .iter()
        .filter_map(|l| l.gencod.as_deref().map(net))
        .filter(|g| gencod_valide(g))
        .collect();
    let mut n = 0;
    for l in lignes.iter_mut() {
        let Some(lu) = l.gencod.as_deref().map(net) else {
            continue;
        };
        if !est_gencod(&lu) || gencod_valide(&lu) {
            continue;
        }
        let proches: Vec<&str> = imprimes
            .iter()
            .copied()
            .filter(|c| c.len() == lu.len() && !pris.iter().any(|p| p == c))
            .filter(|c| {
                let d = c.bytes().zip(lu.bytes()).filter(|(a, b)| a != b).count();
                (1..=2).contains(&d)
            })
            .collect();
        if let [c] = proches[..] {
            l.noter(
                regle::GENCOD_IMPRIME,
                "gencod",
                lu.parse::<Decimal>().ok(),
                c.parse::<Decimal>().ok(),
            );
            l.gencod = Some(c.to_string());
            pris.push(c.to_string());
            n += 1;
        }
    }
    n
}

static CODE_EN_TETE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*([A-Za-z0-9][A-Za-z0-9._/-]{2,})\s+-\s+\S").unwrap());

/// Référence lue qui n'est qu'un extrait du gencod (GLAMA : colonne « Code » 0107 pour le gencod
/// 3700003501074, la colonne « Réf. » vide) alors que la désignation commence par le code
/// article suivi d'un tiret (« COSGLOSSBUNNY01 - GLOSS PORTE-CLES… ») : ce code devient la
/// référence. Le code doit contenir une lettre. Rend le nombre de lignes changées.
pub fn reference_de_la_designation(lignes: &mut [Ligne]) -> usize {
    let mut n = 0;
    for l in lignes.iter_mut() {
        let (Some(r), Some(g), Some(d)) = (
            l.reference.as_deref().map(str::trim),
            l.gencod.as_deref(),
            l.designation.as_deref(),
        ) else {
            continue;
        };
        let g: String = g.chars().filter(char::is_ascii_digit).collect();
        if r.is_empty() || !r.chars().all(|c| c.is_ascii_digit()) || r.len() >= g.len() {
            continue;
        }
        if !g.contains(r) {
            continue;
        }
        let Some(code) = CODE_EN_TETE.captures(d).map(|c| c[1].to_string()) else {
            continue;
        };
        if !code.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        l.reference = Some(code);
        n += 1;
    }
    n
}

/// Rangée du texte où figure la référence, ni précédée ni suivie d'un chiffre.
fn rangee_de(reference: &str, rangs: &[&str]) -> Option<usize> {
    let motif = Regex::new(&format!(r"(?:^|\D){}(?:\D|$)", regex::escape(reference))).ok()?;
    rangs.iter().position(|t| motif.is_match(t))
}

/// Seule rangée du texte où le motif se trouve (aucune s'il est sur plusieurs).
fn seule_rangee(motif: &Regex, rangs: &[&str]) -> Option<(usize, Option<u32>)> {
    let mut trouvees = rangs.iter().enumerate().filter_map(|(i, t)| {
        motif
            .captures(t)
            .map(|c| (i, c.get(1).and_then(|m| m.as_str().parse().ok())))
    });
    let premiere = trouvees.next()?;
    trouvees.next().is_none().then_some(premiere)
}

/// Rangée de l'article d'une référence et, s'il est imprimé, son code TVA. Dans l'ordre :
/// - « … Poi0518280 1 24,91 » (texte extrait : référence collée à la désignation, puis code TVA
///   et montant) ;
/// - « … FRAISE x120521218 1 9,22 » : même chose, la désignation finissant par un chiffre ;
/// - « 0518280 PET 50CL … 24,91 1 » (texte mis en page : code en fin de rangée) ;
/// - « 6585 1 12,50 » : référence coupée par un saut de page, seule sa fin (4 chiffres au
///   moins) en tête de rangée.
fn rangee_article(reference: &str, rangs: &[&str]) -> Option<(usize, Option<u32>)> {
    let r = regex::escape(reference);
    let montant = r"\s+(\d{1,2})\s+\d[\d ]*[.,]\d{2}(?:\s|$)";
    let motif = |m: String| Regex::new(&m).ok();
    if let Some(t) = motif(format!(r"(?:^|\D){r}{montant}")).and_then(|m| seule_rangee(&m, rangs)) {
        return Some(t);
    }
    if reference.chars().count() >= 5
        && let Some(t) = motif(format!(r"{r}{montant}")).and_then(|m| seule_rangee(&m, rangs))
    {
        return Some(t);
    }
    if let Some(i) = rangee_de(reference, rangs) {
        static FIN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\d[.,]\d{2}\s+(\d{1,2})\s*$").expect("motif code en fin de rangée")
        });
        let code = FIN.captures(rangs[i]).and_then(|c| c[1].parse().ok());
        return Some((i, code));
    }
    let car: Vec<char> = reference.chars().collect();
    if car.len() > 4 && car.iter().all(char::is_ascii_digit) {
        for debut in 1..=car.len() - 4 {
            let fin: String = car[debut..].iter().collect();
            if let Some(t) =
                motif(format!(r"^\s*{fin}{montant}")).and_then(|m| seule_rangee(&m, rangs))
            {
                return Some(t);
            }
        }
    }
    None
}

/// Rangée (et code TVA) de chaque ligne, par sa référence d'au moins 4 caractères.
fn rangees_des_lignes(lignes: &[Ligne], rangs: &[&str]) -> Vec<Option<(usize, Option<u32>)>> {
    lignes
        .iter()
        .map(|l| {
            let r = l.reference.as_deref().map(str::trim)?;
            (r.chars().count() >= 4)
                .then(|| rangee_article(r, rangs))
                .flatten()
        })
        .collect()
}

/// « Taxe: Taxe sucre 0,0204€ 1 0,96 0,020 » (ou, mis en page, « … 0,0204€ 0,020 0,96 1 ») :
/// taxe par unité, puis le reste de la rangée (montant de la taxe pour la ligne).
static TAXE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*taxe\s*:\s*.*?(\d+[.,]\d+)\s*€(.*)$").expect("motif taxe")
});

/// Taxe par unité imprimée sous l'article (LIDIS : « Taxe: Taxe sucre 0,0204€ … 0,96 » sous
/// « PET 50CL CRISTALINE … 0518280 … 24,91 », 48 bouteilles) : ajoutée au prix unitaire
/// (0,519 + 0,0204) et au montant de la ligne (24,91 + 0,96), car le prix d'achat la comprend.
/// La taxe n'est prise que si son montant imprimé vaut quantité × taxe unitaire et que la ligne
/// a encore le montant imprimé sur sa rangée (jamais deux fois). Rend le total HT des taxes
/// ajoutées, à retirer des montants annexes de la pièce.
pub fn taxes_unitaires(lignes: &mut [Ligne], texte: &str) -> Decimal {
    let rangs: Vec<&str> = texte.lines().collect();
    // Taxes absentes, ou déjà lues comme des lignes à part : rien.
    let taxe_en_ligne = |l: &Ligne| {
        l.designation
            .as_deref()
            .is_some_and(|d| d.trim_start().to_lowercase().starts_with("taxe"))
    };
    if !rangs.iter().any(|t| TAXE.is_match(t)) || lignes.iter().any(taxe_en_ligne) {
        return Decimal::ZERO;
    }
    let ou: Vec<Option<usize>> = rangees_des_lignes(lignes, &rangs)
        .into_iter()
        .map(|x| x.map(|(i, _)| i))
        .collect();
    let mut total = Decimal::ZERO;
    for (i, l) in lignes.iter_mut().enumerate() {
        let (Some(r), Some(q), Some(pu), Some(m)) = (
            ou[i],
            positif(l.quantite),
            positif(l.prix_unitaire_ht),
            positif(l.montant_ht),
        ) else {
            continue;
        };
        if !imprime(m, &nombres(rangs[r])) {
            continue;
        }
        // Rangées qui suivent l'article (EAN, taxe), jusqu'à l'article suivant.
        let fin = ou
            .iter()
            .flatten()
            .filter(|x| **x > r)
            .min()
            .copied()
            .unwrap_or(rangs.len())
            .min(r + 6);
        let mut taxes: Vec<(Decimal, Decimal)> = Vec::new();
        for t in &rangs[r + 1..fin] {
            let Some(c) = TAXE.captures(t) else {
                continue;
            };
            let Some(u) = positif(nombre(&c[1])) else {
                continue;
            };
            let attendu = q * u;
            let montant = c[2]
                .split_whitespace()
                .filter(|x| x.split_once([',', '.']).is_some_and(|(_, d)| d.len() == 2))
                .filter_map(nombre)
                .find(|x| (*x - attendu).abs() <= q * dec!(0.0005) + dec!(0.01));
            if let Some(mt) = montant {
                taxes.push((u, mt));
            }
        }
        if taxes.is_empty() {
            continue;
        }
        let u: Decimal = taxes.iter().map(|(u, _)| *u).sum();
        let mt: Decimal = taxes.iter().map(|(_, m)| *m).sum();
        let (pu2, m2) = (pu + u, m + mt);
        l.prix_unitaire_ht = Some(pu2);
        l.noter(
            regle::TAXE_UNITAIRE,
            "prix_unitaire_ht",
            Some(pu),
            Some(pu2),
        );
        l.montant_ht = Some(m2);
        l.noter(regle::TAXE_UNITAIRE, "montant_ht", Some(m), Some(m2));
        total += mt;
    }
    total
}

/// Taux de TVA français qu'un code peut désigner.
const TAUX_CONNUS: [Decimal; 4] = [dec!(2.1), dec!(5.5), dec!(10), dec!(20)];

/// Pièce qui donne, sur chaque ligne, un code TVA (« 1 », « 2 ») et, en pied, le tableau
/// « Ventilation / code TVA » (LIDIS : code 1 = 5,50 %, code 2 = 20,00 %) : chaque ligne sans
/// taux prend le taux de son code. Le tableau étant souvent illisible dans le texte extrait, le
/// taux de chaque code est retrouvé par le calcul : l'unique attribution de taux imprimés sur la
/// pièce telle que Σ (montants des lignes du code × taux) donne la TVA de la pièce (à la TVA des
/// montants annexes près). Rien si une ligne à montant n'a pas de code ou si deux attributions
/// conviennent. Rend le nombre de lignes changées.
pub fn tva_par_code(lignes: &mut [Ligne], texte: &str, totaux: Totaux) -> usize {
    static VENTILATION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)code\s*(?:de\s*)?tva").expect("motif ventilation"));
    let Some(tva) = totaux.tva.filter(|t| *t > Decimal::ZERO) else {
        return 0;
    };
    if !VENTILATION.is_match(texte) || lignes.iter().all(|l| l.taux_tva.is_some()) {
        return 0;
    }
    let rangs: Vec<&str> = texte.lines().collect();
    let codes: Vec<Option<u32>> = rangees_des_lignes(lignes, &rangs)
        .into_iter()
        .map(|x| x.and_then(|(_, c)| c))
        .collect();
    // Lignes dont le code n'est pas retrouvé : leur montant élargit la marge (au plus 10 % du
    // total des lignes, sinon rien).
    let inconnu: Decimal = lignes
        .iter()
        .zip(&codes)
        .filter(|(_, c)| c.is_none())
        .filter_map(|(l, _)| l.montant_ht)
        .map(|m| m.abs())
        .sum();
    let tout: Decimal = lignes
        .iter()
        .filter_map(|l| l.montant_ht)
        .map(|m| m.abs())
        .sum();
    if inconnu > tout * dec!(0.1) {
        return 0;
    }
    let mut bases: Vec<(u32, Decimal)> = Vec::new();
    for (l, c) in lignes.iter().zip(&codes) {
        let Some(c) = c else { continue };
        let m = l.montant_ht.unwrap_or_default()
            + l.quantite.unwrap_or_default()
                * (l.deee_ht.unwrap_or_default() + l.ecomob_ht.unwrap_or_default());
        match bases.iter_mut().find(|(k, _)| k == c) {
            Some((_, b)) => *b += m,
            None => bases.push((*c, m)),
        }
    }
    if bases.is_empty() || bases.len() > TAUX_CONNUS.len() {
        return 0;
    }
    let n = nombres(texte);
    let taux: Vec<Decimal> = TAUX_CONNUS
        .into_iter()
        .filter(|t| imprime(*t, &n))
        .collect();
    let marge = dec!(0.02)
        + tva * dec!(0.005)
        + (totaux.annexes_ht.unwrap_or_default().abs() + inconnu) * dec!(0.2);
    // Attributions injectives code → taux, gardées si elles donnent la TVA de la pièce.
    let mut bonnes: Vec<Vec<Decimal>> = Vec::new();
    let mut choix: Vec<Decimal> = Vec::new();
    fn essayer(
        bases: &[(u32, Decimal)],
        taux: &[Decimal],
        choix: &mut Vec<Decimal>,
        tva: Decimal,
        marge: Decimal,
        bonnes: &mut Vec<Vec<Decimal>>,
    ) {
        if choix.len() == bases.len() {
            let calc: Decimal = bases
                .iter()
                .zip(choix.iter())
                .map(|((_, b), t)| b * t / Decimal::ONE_HUNDRED)
                .sum();
            if (calc - tva).abs() <= marge {
                bonnes.push(choix.clone());
            }
            return;
        }
        for t in taux {
            if !choix.contains(t) {
                choix.push(*t);
                essayer(bases, taux, choix, tva, marge, bonnes);
                choix.pop();
            }
        }
    }
    essayer(&bases, &taux, &mut choix, tva, marge, &mut bonnes);
    let [retenue] = &bonnes[..] else {
        return 0;
    };
    let mut changees = 0;
    for (l, c) in lignes.iter_mut().zip(&codes) {
        let Some(c) = c else { continue };
        if l.taux_tva.is_some() {
            continue;
        }
        let Some(i) = bases.iter().position(|(k, _)| k == c) else {
            continue;
        };
        l.taux_tva = Some(retenue[i]);
        l.noter(regle::TVA_PAR_CODE, "taux_tva", None, l.taux_tva);
        changees += 1;
    }
    changees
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

    /// CODICO FH1261201256 : texte du PDF où le « 6 » de la référence se colle au prix.
    const CODICO: &str = "3574380608462  10,80 24,00SET DE 12 GRANDES CUILLERES REUTILISABLES EN PS \nBLANC H17,5CM\n  0,450 0,4506VAR001BC\n\n\
        3574380608615  10,80 24,00SET DE 12 GRANDES CUILLERES REUTILISABLES EN PS \nTRANSPARENT H17,5CM\n  0,450 0,4506VAR001TP\n";

    fn g(gencod: &str) -> Ligne {
        Ligne {
            gencod: Some(gencod.into()),
            ..l(dec!(24), dec!(0.45), dec!(10.80))
        }
    }

    #[test]
    fn gencod_a_la_cle_fausse_remplace_par_le_gencod_imprime_proche() {
        let mut v = vec![g("3574380608462"), g("3574380615615")];
        assert_eq!(gencod_imprime(&mut v, CODICO), 1);
        assert_eq!(v[1].gencod.as_deref(), Some("3574380608615"));
        assert_eq!(v[1].ajustements.0[0].regle, regle::GENCOD_IMPRIME);
        assert_eq!(v[0].gencod.as_deref(), Some("3574380608462"));
        assert!(v[0].ajustements.est_vide());
    }

    #[test]
    fn gencod_a_la_cle_fausse_garde_sans_candidat_unique() {
        // Trop loin de tout gencod imprimé : laissé tel quel.
        let mut v = vec![g("3574380999995")];
        assert_eq!(gencod_imprime(&mut v, CODICO), 0);
        assert_eq!(v[0].gencod.as_deref(), Some("3574380999995"));
        // Le seul candidat est déjà porté par une autre ligne : rien.
        let mut v = vec![g("3574380608615"), g("3574380615615")];
        assert_eq!(gencod_imprime(&mut v, CODICO), 0);
        assert_eq!(v[1].gencod.as_deref(), Some("3574380615615"));
    }

    #[test]
    fn reference_extrait_du_gencod_remplacee_par_le_code_de_la_designation() {
        let ligne = |r: &str, d: &str| Ligne {
            reference: Some(r.into()),
            designation: Some(d.into()),
            gencod: Some("3700003501074".into()),
            ..Default::default()
        };
        let mut v = vec![
            ligne("0107", "COSGLOSSBUNNY01 - GLOSS PORTE-CLES BAG BUNNY 01"),
            // Désignation sans code en tête : rien.
            ligne("0107", "BANDEAU DROIT CLASSIQUE ADULTE NOIR P2"),
            // Vraie référence (pas un extrait du gencod) : rien.
            ligne("BSM204", "BSM204 - peigne à queue métal noir"),
            ligne("9999", "COSGLOSSBUNNY01 - GLOSS"),
        ];
        assert_eq!(reference_de_la_designation(&mut v), 1);
        assert_eq!(v[0].reference.as_deref(), Some("COSGLOSSBUNNY01"));
        assert_eq!(v[1].reference.as_deref(), Some("0107"));
        assert_eq!(v[3].reference.as_deref(), Some("9999"));
    }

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

    /// Texte extrait d'une facture LIDIS (26039829) : référence collée à la désignation, code
    /// TVA juste après, taxe sucre sous l'article, tableau de ventilation éclaté.
    const LIDIS: &str = "PET 50CL CRISTALINE JUS Pomme Peche Poi0518280 1 24,91 0,519  0,519224\n\
        \n\
        EAN : 3254382055845\n\
        \n\
        Taxe: Taxe sucre 0,0204€ 1 0,96 0,020\n\
        \n\
        PEZ PRINCESSES + 1 RECHARGE0289559 2 35,98 1,499  1,499212\n\
        \n\
        EAN : 9044400825673\n\
        \n\
        BOITE 33CL SLIM ICE TEA PECHE0524113 1 11,98 0,499  0,499124\n\
        \n\
        EAN : 3168930159896\n\
        \n\
        Taxe: Taxe sucre 0,0134€ 1 0,31 0,013\n\
        \n\
        VENTILATION / CODE TVA\n\
        \n\
        5,50 % TAUX\n\
        \n\
          35,98\n\
        38,16 20,00\n\
        5,50\n\
         T\n\
        \n\
        2\n\
        1";

    fn lidis() -> Vec<Ligne> {
        let a = |r: &str, q, pu, m| Ligne {
            reference: Some(r.into()),
            designation: Some("ARTICLE".into()),
            quantite: Some(q),
            prix_unitaire_ht: Some(pu),
            montant_ht: Some(m),
            ..Default::default()
        };
        vec![
            a("0518280", dec!(48), dec!(0.519), dec!(24.91)),
            a("0289559", dec!(24), dec!(1.499), dec!(35.98)),
            a("0524113", dec!(24), dec!(0.499), dec!(11.98)),
        ]
    }

    #[test]
    fn taxe_sucre_ajoutee_au_prix_et_au_montant() {
        let mut v = lidis();
        assert_eq!(taxes_unitaires(&mut v, LIDIS), dec!(1.27));
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.5394)));
        assert_eq!(v[0].montant_ht, Some(dec!(25.87)));
        assert_eq!(v[1].prix_unitaire_ht, Some(dec!(1.499)));
        assert_eq!(v[1].montant_ht, Some(dec!(35.98)));
        assert_eq!(v[2].prix_unitaire_ht, Some(dec!(0.5124)));
        assert_eq!(v[2].montant_ht, Some(dec!(12.29)));
        assert!(
            v[0].ajustements
                .0
                .iter()
                .all(|a| a.regle == regle::TAXE_UNITAIRE)
        );
        // Jamais deux fois : le montant de la ligne n'est plus celui de sa rangée.
        assert_eq!(taxes_unitaires(&mut v, LIDIS), Decimal::ZERO);
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.5394)));
    }

    #[test]
    fn taxe_deja_lue_en_ligne_pas_ajoutee() {
        let mut v = lidis();
        v.push(Ligne {
            designation: Some("Taxe sucre".into()),
            montant_ht: Some(dec!(0.96)),
            ..Default::default()
        });
        assert_eq!(taxes_unitaires(&mut v, LIDIS), Decimal::ZERO);
        assert_eq!(v[0].montant_ht, Some(dec!(24.91)));
    }

    #[test]
    fn taux_de_tva_traduit_depuis_le_code() {
        let mut v = lidis();
        taxes_unitaires(&mut v, LIDIS);
        // 38,16 × 5,5 % + 35,98 × 20 % = 9,29
        let t = Totaux {
            tva: Some(dec!(9.29)),
            ..Default::default()
        };
        assert_eq!(tva_par_code(&mut v, LIDIS, t), 3);
        assert_eq!(v[0].taux_tva, Some(dec!(5.5)));
        assert_eq!(v[1].taux_tva, Some(dec!(20)));
        assert_eq!(v[2].taux_tva, Some(dec!(5.5)));
        assert_eq!(tva_par_code(&mut v, LIDIS, t), 0);
    }

    #[test]
    fn taux_par_code_texte_mis_en_page() {
        let texte = " 0518280 PET 50CL CRISTALINE JUS Pomme Peche Poi    24   2   0,519   0,519   24,91 1\n\
            \x20          Taxe: Taxe sucre 0,0204€       0,020     0,96 1\n\
            \x200289559 PEZ PRINCESSES + 1 RECHARGE      12   2   1,499   1,499   35,98 2\n\
            \x200524113 BOITE 33CL SLIM ICE TEA PECHE    24   1   0,499   0,499   11,98 1\n\
            \x20          Taxe: Taxe sucre 0,0134€       0,013     0,31 1\n\
            VENTILATION / CODE TVA   35,98 2  20,00  7,20   38,16 1  5,50  2,09";
        let mut v = lidis();
        assert_eq!(taxes_unitaires(&mut v, texte), dec!(1.27));
        let t = Totaux {
            tva: Some(dec!(9.29)),
            ..Default::default()
        };
        assert_eq!(tva_par_code(&mut v, texte, t), 3);
        assert_eq!(v[1].taux_tva, Some(dec!(20)));
        assert_eq!(v[2].taux_tva, Some(dec!(5.5)));
    }

    #[test]
    fn taux_par_code_rien_si_la_tva_ne_colle_pas_ou_sans_tableau() {
        let mut v = lidis();
        let t = Totaux {
            tva: Some(dec!(30)),
            ..Default::default()
        };
        assert_eq!(tva_par_code(&mut v, LIDIS, t), 0);
        let sans = LIDIS.replace("VENTILATION / CODE TVA", "VENTILATION");
        let t = Totaux {
            tva: Some(dec!(9.22)),
            ..Default::default()
        };
        assert_eq!(tva_par_code(&mut v, &sans, t), 0);
        assert!(v.iter().all(|l| l.taux_tva.is_none()));
    }

    #[test]
    fn reference_collee_a_un_chiffre_ou_coupee_par_la_page() {
        // « … FRAISE x12 » collé à 0521218 ; 0196585 coupé en fin de page (« 6585 »).
        let texte = "PET 50CL VOLVIC JUICY FRAISE x120521218 1 9,22 0,768  0,768112\n\
            \n\
            EAN : 3057640458828\n\
            \n\
            Taxe: Taxe sucre 0,0204€ 1 0,24 0,020\n\
            \n\
            Client : 24324 FOIR\n\
            6585 2 12,50 1,250  1,250110\n\
            \n\
            VENTILATION / CODE TVA 5,50 20,00";
        let a = |r: &str, q, pu, m| Ligne {
            reference: Some(r.into()),
            quantite: Some(q),
            prix_unitaire_ht: Some(pu),
            montant_ht: Some(m),
            ..Default::default()
        };
        let mut v = vec![
            a("0521218", dec!(12), dec!(0.768), dec!(9.22)),
            a("0196585", dec!(10), dec!(1.25), dec!(12.50)),
        ];
        assert_eq!(taxes_unitaires(&mut v, texte), dec!(0.24));
        assert_eq!(v[0].prix_unitaire_ht, Some(dec!(0.7884)));
        // 9,46 × 5,5 % + 12,50 × 20 % = 3,02
        let t = Totaux {
            tva: Some(dec!(3.02)),
            ..Default::default()
        };
        assert_eq!(tva_par_code(&mut v, texte, t), 2);
        assert_eq!(v[0].taux_tva, Some(dec!(5.5)));
        assert_eq!(v[1].taux_tva, Some(dec!(20)));
    }
}
