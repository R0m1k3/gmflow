//! Lots d'un BL ou d'une facture, pour la trame BO Phénix (`docs/export-phenix.md`).
//!
//! Une ligne est un lot quand le fournisseur en donne les composants (JJA : feuille « détail
//! gencod fille », filles avec prix d'achat), ou quand sa désignation le laisse penser
//! (`articles_magasin::semble_lot`). Selon le magasin :
//! - lot connu avec ses composants : il existe, rien à créer ;
//! - lot inconnu du magasin : on propose son délotage (les composants du fournisseur, sinon des
//!   composants calculés), et l'utilisateur décide de le créer ou non ;
//! - connu du magasin sans composants : le magasin le vend comme un seul article, rien n'est
//!   demandé ; le délotage reste possible (« Déloter » dans le bloc Lots) ;
//! - lot de produits identiques (le fournisseur donne un détail sans composants distincts) :
//!   pas de délotage, Phénix le refuse.
//!
//! Les composants sont classés du plus petit au plus grand (prix d'achat croissant) : T1, T2…
//!
//! Une décision vaut pour l'article chez ce fournisseur (table `article_memoire`) : elle est
//! reprise sur les pièces suivantes et après une relecture, prix des composants recalés sur le
//! prix du lot de la pièce.

use serde::{Deserialize, Serialize};

use crate::articles_magasin::semble_lot;
use crate::export_phenix::{LigneBl, prix_achat_net};
use crate::montant::{self, Decimal};

/// Décision de l'utilisateur sur un lot (table `lot_decision`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DecisionLot {
    /// Créer le lot dans la trame (mère et composants), ou le laisser en un seul article.
    pub creer: bool,
    /// Composants saisis ou corrigés ; absents : ceux proposés.
    #[serde(default)]
    pub enfants: Option<Vec<EnfantLot>>,
}

/// Composant d'un lot à créer, dans l'ordre des tailles (T1 = le plus petit).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EnfantLot {
    #[serde(default)]
    pub gencod: Option<String>,
    /// Désignation donnée par le fournisseur (« MALLE S ») ; la trame écrit celle du lot + « Tn ».
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub prix_achat_ht: Option<Decimal>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub pv_conseille: Option<Decimal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum EtatLot {
    /// Connu du magasin avec ses composants : rien à créer.
    Existe,
    /// Inconnu du magasin : à créer.
    Nouveau,
    /// Connu du magasin mais sans composants : délotage à créer.
    SansComposants,
    /// Lot de produits identiques : pas de délotage.
    Identique,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum OrigineEnfants {
    /// Donnés par le fournisseur (JJA).
    Fournisseur,
    /// Calculés par GMFlow : nombre lu dans la désignation, prix répartis par taille.
    Propose,
    /// Saisis ou corrigés par l'utilisateur.
    Saisi,
}

/// Un lot de la pièce.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Lot {
    /// Ligne du document (`ligne_document.id`).
    pub ligne_id: i64,
    pub rang: i32,
    pub reference: Option<String>,
    pub designation: Option<String>,
    pub gencod: Option<String>,
    /// Quantité commandée en unités (sur la ligne du lot).
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quantite: Option<Decimal>,
    /// Prix d'achat HT du lot.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub prix_achat_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub pv_conseille: Option<Decimal>,
    pub etat: EtatLot,
    pub origine: Option<OrigineEnfants>,
    /// Composants à créer, T1 en premier (vide pour un lot qui existe ou identique, ou quand
    /// le nombre de composants n'a pas pu être lu).
    pub enfants: Vec<EnfantLot>,
    /// Décision de l'utilisateur : créer (vrai), ne pas créer (faux), pas encore décidé.
    pub creer: Option<bool>,
    /// Composants du lot au magasin, quand il existe.
    pub composants_magasin: usize,
    /// La décision vient d'une pièce précédente du même fournisseur (ou d'avant une relecture).
    pub retenue: bool,
}

impl Lot {
    /// Lot qui attend une décision avant que la trame puisse être téléchargée : seul un lot
    /// inconnu du magasin ; connu sans composants, il reste un seul article tant qu'on ne
    /// demande pas son délotage.
    pub fn a_decider(&self) -> bool {
        self.etat == EtatLot::Nouveau && self.creer.is_none()
    }

    /// Lot dont la trame crée la mère et les composants.
    pub fn a_creer(&self) -> bool {
        matches!(self.etat, EtatLot::Nouveau | EtatLot::SansComposants)
            && self.creer == Some(true)
            && self.enfants.len() >= 2
    }
}

/// Clé d'un article pour reconnaître le même article sur deux lignes : gencod, sinon référence.
pub fn cle_article(l: &LigneBl) -> Option<String> {
    let g = l
        .gencod
        .as_deref()
        .map(|g| g.split_whitespace().collect::<String>())
        .filter(|g| !g.is_empty());
    g.map(|g| format!("g:{g}")).or_else(|| {
        l.reference
            .as_deref()
            .map(|r| r.trim().to_uppercase())
            .filter(|r| !r.is_empty())
            .map(|r| format!("r:{r}"))
    })
}

/// Clés d'un article pour retrouver une décision d'une pièce à l'autre : gencod et référence
/// (le BL peut n'avoir que l'un, la facture que l'autre).
pub fn cles_article(l: &LigneBl) -> Vec<String> {
    cles(l.gencod.as_deref(), l.reference.as_deref())
}

/// Clés d'un article d'après son gencod et sa référence (voir [`cles_article`]).
pub fn cles(gencod: Option<&str>, reference: Option<&str>) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(g) = gencod
        .map(|g| g.split_whitespace().collect::<String>())
        .filter(|g| !g.is_empty())
    {
        v.push(format!("g:{g}"));
    }
    if let Some(r) = reference
        .map(|r| r.trim().to_uppercase())
        .filter(|r| !r.is_empty())
    {
        v.push(format!("r:{r}"));
    }
    v
}

/// Composants retenus d'une autre pièce : prix d'achat (et PV conseillé) répartis sur ceux du
/// lot de cette pièce, dans les mêmes proportions. Sans prix complets, laissés tels quels.
fn recaler(enfants: &mut [EnfantLot], prix_lot: Option<Decimal>, pv_lot: Option<Decimal>) {
    fn sur(
        enfants: &mut [EnfantLot],
        total: Option<Decimal>,
        champ: fn(&mut EnfantLot) -> &mut Option<Decimal>,
    ) {
        let Some(t) = total.filter(|t| *t > Decimal::ZERO) else {
            return;
        };
        let poids: Option<Vec<Decimal>> = enfants
            .iter_mut()
            .map(|e| (*champ(e)).filter(|p| *p > Decimal::ZERO))
            .collect();
        let Some(poids) = poids else { return };
        if poids.iter().copied().sum::<Decimal>() == t {
            return;
        }
        if let Some(parts) = montant::repartir(t, &poids, 2) {
            for (e, p) in enfants.iter_mut().zip(parts) {
                *champ(e) = Some(p);
            }
        }
    }
    sur(enfants, prix_lot, |e| &mut e.prix_achat_ht);
    sur(enfants, pv_lot, |e| &mut e.pv_conseille);
}

/// Composants donnés par le fournisseur : filles avec un prix d'achat, d'un autre gencod que le
/// lot, une seule fois chacune, du moins cher au plus cher.
fn enfants_fournisseur(l: &LigneBl) -> Vec<EnfantLot> {
    let mut v: Vec<EnfantLot> = Vec::new();
    for e in &l.enfants {
        let Some(pa) = e.prix_achat_ht.filter(|p| *p > Decimal::ZERO) else {
            continue;
        };
        if e.gencod.is_some() && e.gencod == l.gencod {
            continue;
        }
        if e.gencod.is_some() && v.iter().any(|x| x.gencod == e.gencod) {
            continue;
        }
        v.push(EnfantLot {
            gencod: e.gencod.clone(),
            designation: e.designation.clone(),
            prix_achat_ht: Some(pa),
            pv_conseille: e.pv_conseille.filter(|p| *p > Decimal::ZERO),
        });
    }
    // Tri stable : à prix égal, l'ordre du fournisseur.
    v.sort_by_key(|e| e.prix_achat_ht);
    v
}

/// Nombre d'articles d'un lot lu dans sa désignation : « LOT DE 3 », « X3 », « 3X », « SET 3P »,
/// « (x6) ». Au moins 2, au plus 24.
pub fn nombre_dans(designation: &str) -> Option<usize> {
    use regex::Regex;
    use std::sync::LazyLock;
    static DIMENSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\d+(?:[.,]\d+)?\s?x\s?\d+(?:[.,]\d+)?").expect("motif de dimension")
    });
    static NOMBRE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\blots?\s+(?:de\s+)?(\d{1,2})\b|\bsets?\s+(?:de\s+)?(\d{1,2})\b|(?:^|[^\p{L}\d.,])x\s?(\d{1,2})(?:$|[^\p{L}\d])|(?:^|[^\p{L}\d.,])(\d{1,2})\s?x(?:$|[^\p{L}\d])|\b(\d{1,2})\s?(?:p|pcs)\b",
        )
        .expect("motif du nombre d'un lot")
    });
    let d = DIMENSION.replace_all(designation, " ");
    let c = NOMBRE.captures(&d)?;
    let n: usize = c.iter().skip(1).flatten().next()?.as_str().parse().ok()?;
    (2..=24).contains(&n).then_some(n)
}

/// Composants proposés quand le fournisseur ne les donne pas : `n` tailles, prix d'achat et PV
/// conseillé du lot répartis selon la taille (poids 1, 2, 3… : T1 le plus petit), au centime ;
/// le reste d'arrondi va sur le plus grand.
pub fn proposer(n: usize, prix_lot: Option<Decimal>, pv_lot: Option<Decimal>) -> Vec<EnfantLot> {
    let poids: Vec<Decimal> = (1..=n).map(Decimal::from).collect();
    let parts = |total: Option<Decimal>| -> Vec<Option<Decimal>> {
        total
            .filter(|t| *t > Decimal::ZERO)
            .and_then(|t| montant::repartir(t, &poids, 2))
            .map_or_else(|| vec![None; n], |v| v.into_iter().map(Some).collect())
    };
    parts(prix_lot)
        .into_iter()
        .zip(parts(pv_lot))
        .map(|(pa, pv)| EnfantLot {
            prix_achat_ht: pa,
            pv_conseille: pv,
            ..Default::default()
        })
        .collect()
}

/// Ramène le total des prix d'achat des composants du fournisseur sur le prix du lot (JJA :
/// 13,84 + 18,46 + 27,69 = 59,99 pour un lot à 60) : l'écart d'arrondi va sur le plus grand.
/// Un écart de plus de 5 % n'est pas un arrondi : les prix restent tels quels.
fn caler_sur_le_lot(enfants: &mut [EnfantLot], prix_lot: Option<Decimal>) {
    let (Some(p), Some(dernier)) = (prix_lot.filter(|p| *p > Decimal::ZERO), enfants.last()) else {
        return;
    };
    if dernier.prix_achat_ht.is_none() {
        return;
    }
    let somme: Decimal = enfants.iter().filter_map(|e| e.prix_achat_ht).sum();
    let ecart = p - somme;
    if ecart.is_zero() || ecart.abs() > p * Decimal::new(5, 2) {
        return;
    }
    if let Some(e) = enfants.last_mut() {
        e.prix_achat_ht = e.prix_achat_ht.map(|x| montant::arrondi(x + ecart, 4));
    }
}

/// Les lots des lignes, dans l'ordre. Un article présent sur plusieurs lignes n'est compté
/// qu'une fois (sa première ligne). `detail_fournisseur` : le fournisseur donne le détail de
/// ses articles (une ligne au moins a des filles) ; un lot présumé sans composant y est alors
/// un lot de produits identiques.
pub fn analyser(lignes: &[LigneBl]) -> Vec<Lot> {
    let detail_fournisseur = lignes.iter().any(|l| !l.enfants.is_empty());
    let mut vus = std::collections::HashSet::new();
    let mut lots = Vec::new();
    for l in lignes {
        if let Some(k) = cle_article(l)
            && !vus.insert(k)
        {
            continue;
        }
        if let Some(lot) = lot_de(l, detail_fournisseur) {
            lots.push(lot);
        }
    }
    lots
}

fn lot_de(l: &LigneBl, detail_fournisseur: bool) -> Option<Lot> {
    let fournis = enfants_fournisseur(l);
    // Un carton d'unités identiques (« x 24 » = PCB, quantité en cartons) ou un présentoir
    // d'unités vendues une à une n'est pas un lot.
    if fournis.is_empty()
        && (!semble_lot(l.designation.as_deref())
            || crate::export_phenix::carton(l) == crate::export_phenix::Carton::Sur
            || crate::export_phenix::presentoir(l).is_some())
    {
        return None;
    }
    let pa = prix_achat_net(l);
    let composants_magasin = l.magasin.as_ref().map_or(0, |a| a.composants.len());
    let mut lot = Lot {
        ligne_id: l.id,
        rang: l.rang,
        reference: l.reference.clone(),
        designation: l.designation.clone(),
        gencod: l.gencod.clone(),
        quantite: crate::export_phenix::unites(l),
        prix_achat_ht: pa,
        pv_conseille: l.pv_conseille,
        etat: EtatLot::Nouveau,
        origine: None,
        enfants: Vec::new(),
        creer: None,
        composants_magasin,
        retenue: l.decision_retenue,
    };
    if composants_magasin > 0 {
        lot.etat = EtatLot::Existe;
        return Some(lot);
    }
    let a_detail = fournis.len() >= 2;
    if !a_detail && (fournis.len() == 1 || detail_fournisseur) {
        // Le fournisseur détaille ses articles mais pas celui-ci en composants distincts.
        lot.etat = EtatLot::Identique;
        return Some(lot);
    }
    lot.etat = if l.magasin.is_some() {
        EtatLot::SansComposants
    } else {
        EtatLot::Nouveau
    };
    if let Some(d) = &l.decision {
        lot.creer = Some(d.creer);
        if let Some(mut e) = d.enfants.clone().filter(|e| !e.is_empty()) {
            if l.decision_retenue {
                recaler(&mut e, pa, l.pv_conseille);
            }
            lot.enfants = e;
            lot.origine = Some(OrigineEnfants::Saisi);
            return Some(lot);
        }
    }
    if a_detail {
        let mut e = fournis;
        caler_sur_le_lot(&mut e, pa);
        lot.enfants = e;
        lot.origine = Some(OrigineEnfants::Fournisseur);
    } else if let Some(n) = l.designation.as_deref().and_then(nombre_dans) {
        lot.enfants = proposer(n, pa, l.pv_conseille);
        lot.origine = Some(OrigineEnfants::Propose);
    }
    Some(lot)
}
