//! Export d'un BL vers le logiciel du magasin (BO Phénix) :
//! - la **matrice d'intégration** (commande : CODEIN, GENCOD, REFERENCE, QTECDE, PA, REMISE ;
//!   le fournisseur se choisit dans Phénix à l'import) ;
//! - la **trame d'import** des fiches produits (le plus d'informations possible, code
//!   fournisseur BO renseigné).
//!
//! Tout vient du BL (prix, quantités, TVA, éco-participations). La matrice (commande) reprend
//! toutes les lignes telles quelles, un lot compris. La trame (fiches produits) reprend aussi
//! tous les articles de la pièce, connus du magasin ou non (un article sur deux lignes : une
//! rangée), et pour chaque lot que l'utilisateur a décidé de créer (`crate::lots`) : la ligne
//! mère puis ses composants T1, T2… (« NUMERO DE LOT » = n° de ligne de la mère), sur un fond de
//! couleur propre à chaque lot.

use rust_xlsxwriter::{Color, Format, Workbook, XlsxError};
use serde::Serialize;

use std::collections::{HashMap, HashSet};

use crate::articles_magasin::ArticleMagasin;
use crate::lecture::extraction::Enfant;
use crate::lots::{self, DecisionLot};
use crate::montant::{self, Decimal, dec};

/// En-têtes de la matrice, à l'identique du modèle (« REMISE » suivi d'une espace).
pub const COLONNES_MATRICE: [&str; 6] =
    ["CODEIN", "GENCOD", "REFERENCE", "QTECDE", "PA", "REMISE "];

/// En-têtes de l'onglet « TRAME MODELE » du modèle BO Phénix, dans son ordre.
pub const COLONNES_TRAME: [&str; 105] = [
    "NUMERO LIGNE",
    "NUMERO DE LOT",
    "NUM LOT VENTE",
    "Codein",
    "Fournisseur",
    "Ref Fournisseur",
    "Gencod",
    "LIBELLE",
    "Colisage",
    "LibTicket",
    "PrixAchat",
    "Prix de Vente",
    "CodeFamille",
    "Qté à commander",
    "PV_Conseille",
    "TauxTva",
    "DEEE HT",
    "Ecomob HT",
    "DEEE TTC",
    "Ecomob TTC",
    "Garantie légale",
    "Unite de Vente",
    "NBR UNITE VENTE",
    "Décl. Caisse",
    "Texte Caisse",
    "Gamme",
    "Saison",
    "Marque",
    "StockMini",
    "InterditAchat",
    "InterditVente",
    "Preference",
    "SUSPENDU (REF)",
    "Décimal en caisse",
    "CodePub",
    "LIBELLE PUB",
    "DATE DEBUT PUB",
    "DATE FIN PUB",
    "PVPUB",
    "Remise 1",
    "Remise 2",
    "Remise 3",
    "PromoDeb",
    "PromoFin",
    "NBUV_ACHAT",
    "QTE LOT VENTE",
    "% LOT VENTE",
    "Ticket restaurant",
    "Interdit publicité",
    "OnWeb",
    "ZoneResponsable",
    "NOMENDOUANIERE",
    "NOMENDOUANIERECOM",
    "CODEECOMOB",
    "CODE ECOTAXE",
    "COMMENTAIRE",
    "COMMENTAIRE2",
    "COMMENTAIRE4",
    "Libelle2",
    "POIDS",
    "Libre1",
    "Libre2",
    "Libre3",
    "Libre4",
    "Libre5",
    "Libre6",
    "Libre7",
    "Libre8",
    "Libre9",
    "Libre10",
    "Libre11",
    "OnDivers1",
    "OnDivers2",
    "OnDivers3",
    "OnDivers4",
    "OnDivers6",
    "OnDivers8",
    "OnDivers10",
    "OnDivers11",
    "OnDivers12",
    "OnDivers14",
    "OnDivers16",
    "OnDivers17",
    "OnDivers18",
    "OnDivers19",
    "OnDivers20",
    "Artchamp1",
    "Artchamp2",
    "Artchamp3",
    "Artchamp4",
    "Artchamp5",
    "Artchamp6",
    "Artchamp7",
    "Artchamp8",
    "Artchamp9",
    "Artchamp11",
    "Artchamp12",
    "Artchamp13",
    "Artchamp14",
    "Artchamp15",
    "Artchamp16",
    "Artchamp17",
    "Artchamp18",
    "Artchamp19",
    "Artchamp20",
];

/// Colonnes d'identification remplies depuis le BL, réglées par fournisseur (fiche, sinon son
/// groupe ; les deux par défaut) : certains fournisseurs impriment une référence ou un gencod
/// que le magasin ne veut pas reprendre.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "snake_case")]
pub enum Colonnes {
    #[default]
    LesDeux,
    Reference,
    Gencod,
}

impl Colonnes {
    /// Valeur de `fournisseur.colonnes_export` (`ref`, `gencod`, null = les deux).
    pub fn depuis(v: Option<&str>) -> Self {
        match v {
            Some("ref") => Self::Reference,
            Some("gencod") => Self::Gencod,
            _ => Self::LesDeux,
        }
    }

    fn reference(self) -> bool {
        self != Self::Gencod
    }

    fn gencod(self) -> bool {
        self != Self::Reference
    }
}

/// Réglages de la trame venant de la fiche fournisseur (sinon de son groupe).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReglagesTrame {
    pub colonnes: Colonnes,
    /// `fournisseur.tva_trame` : « TauxTva » rempli avec le taux lu sur la pièce (vide sinon,
    /// le magasin saisit la TVA).
    pub tva: bool,
}

impl From<Colonnes> for ReglagesTrame {
    fn from(colonnes: Colonnes) -> Self {
        Self {
            colonnes,
            tva: false,
        }
    }
}

/// Ligne de BL telle que lue, avec l'article retrouvé au magasin.
#[derive(Debug, Clone, Default)]
pub struct LigneBl {
    /// `ligne_document.id`.
    pub id: i64,
    pub rang: i32,
    pub reference: Option<String>,
    pub designation: Option<String>,
    pub quantite: Option<Decimal>,
    pub prix_unitaire_ht: Option<Decimal>,
    pub montant_ht: Option<Decimal>,
    pub gencod: Option<String>,
    pub colis: Option<Decimal>,
    pub pcb: Option<Decimal>,
    pub remise_taux: Option<Decimal>,
    pub taux_tva: Option<Decimal>,
    pub deee_ht: Option<Decimal>,
    pub ecomob_ht: Option<Decimal>,
    pub pv_conseille: Option<Decimal>,
    pub magasin: Option<ArticleMagasin>,
    /// Filles données par le fournisseur (composants d'un lot, assortiment).
    pub enfants: Vec<Enfant>,
    /// Décision de l'utilisateur sur le lot de cette ligne, ou sur le même article d'une autre
    /// pièce du fournisseur (`article_memoire`).
    pub decision: Option<DecisionLot>,
    /// `decision` vient de `article_memoire`, pas de cette ligne.
    pub decision_retenue: bool,
    /// Ligne de BL réunie à sa ligne de facture : quantité, prix et règles viennent de la facture.
    pub facturee: Option<Facturee>,
}

/// Ce que la ligne de la FACTURE apporte à une ligne de BL réunie à elle (trame BL + facture) :
/// les règles carton / présentoir / colis sont appliquées sur la ligne de la facture, qui a les
/// prix, puis reprises telles quelles sur la ligne réunie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facturee {
    pub unites: Option<Decimal>,
    pub prix_achat: Option<Decimal>,
    pub remise: Option<Decimal>,
    pub carton: Carton,
    pub presentoir: Option<Decimal>,
    /// Colisage de la trame : celui du BL, sinon celui de la facture.
    pub colisage: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cellule {
    Texte(String),
    Nombre(Decimal),
}

/// Ligne d'un fichier : (colonne, valeur), les colonnes absentes restent vides.
pub type Rangee = Vec<(&'static str, Cellule)>;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "AlerteExport"))]
pub struct Alerte {
    /// Rang de la ligne du BL (0 = première), absent pour une alerte générale.
    pub rang: Option<i32>,
    /// Désignation (ou référence) de la ligne, pour la retrouver.
    pub article: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct Export {
    pub rangees: Vec<Rangee>,
    pub alertes: Vec<Alerte>,
    /// Couleur de fond (RVB) de chaque rangée ; absente ou `None` : pas de fond.
    pub fonds: Vec<Option<u32>>,
}

/// Fonds des lots créés dans la trame, en alternance (vert, jaune, bleu pâles).
pub const FONDS_LOTS: [u32; 3] = [0xD8F3DC, 0xFFF3BF, 0xDCEBFA];

fn arrondi(x: Decimal, decimales: u32) -> Decimal {
    montant::arrondi(x, decimales)
}

const ZERO: Decimal = Decimal::ZERO;
/// Écart (en unités) au-delà duquel la quantité imprimée et colis × PCB diffèrent.
const ECART_QUANTITE: Decimal = dec!(0.001);

fn texte(v: Option<&str>) -> Option<Cellule> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Cellule::Texte(s.to_string()))
}

/// Désignation de la trame : toujours en majuscules (accents gardés : « Sèche » → « SÈCHE »).
fn majuscules(v: Option<&str>) -> Option<Cellule> {
    texte(v.map(str::to_uppercase).as_deref())
}

fn nombre(v: Option<Decimal>) -> Option<Cellule> {
    v.map(Cellule::Nombre)
}

fn pousser(r: &mut Rangee, col: &'static str, c: Option<Cellule>) {
    if let Some(c) = c {
        r.push((col, c));
    }
}

/// Quantité livrée en unités : colis × PCB quand le BL donne les deux, sinon la quantité.
pub fn unites(l: &LigneBl) -> Option<Decimal> {
    if let Some(f) = &l.facturee {
        return f.unites;
    }
    let u = unites_facturees(l)?;
    Some(match presentoir(l) {
        Some(n) => arrondi(u * n, montant::DEC_QUANTITE),
        None => u,
    })
}

/// Articles facturés au présentoir mais vendus à l'unité par le magasin (gencod du fournisseur) :
/// le « x N » de la désignation est le nombre d'unités du présentoir.
/// PYRAGRIC P052189 « CLAC'DOIGT® LE TIGRE® PRESENTOIR X 50 BOITES » (facture 126120084 : 60
/// présentoirs à 11,50 € = 3 000 boîtes à 0,23 €).
const VENDUS_AU_PRESENTOIR: &[&str] = &["3219030001896"];

/// Nombre d'unités du présentoir (le « x N » de la désignation) pour un article de
/// [`VENDUS_AU_PRESENTOIR`] ; `None` pour tout autre article, ou sans « x N » lisible.
pub fn presentoir(l: &LigneBl) -> Option<Decimal> {
    if let Some(f) = &l.facturee {
        return f.presentoir;
    }
    let g = l.gencod.as_deref().map(str::trim)?;
    if !VENDUS_AU_PRESENTOIR.contains(&g) {
        return None;
    }
    let d = DIMENSION.replace_all(l.designation.as_deref()?, " ");
    FOIS.captures_iter(&d)
        .filter_map(|c| c.iter().skip(1).flatten().next())
        .filter_map(|n| n.as_str().parse::<Decimal>().ok())
        .find(|n| *n > Decimal::ONE)
}

static DIMENSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)\d+(?:[.,]\d+)?\s?x\s?\d+(?:[.,]\d+)?").expect("motif de dimension")
});
static FOIS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)(?:^|[^\p{L}\d.,])(?:x\s?(\d{1,3})|(\d{1,3})\s?x)(?:$|[^\p{L}\d])")
        .expect("motif « x N »")
});

/// Quantité facturée en unités du fournisseur (avant la règle des présentoirs).
fn unites_facturees(l: &LigneBl) -> Option<Decimal> {
    match (l.colis, l.pcb) {
        (Some(c), Some(p)) if c > ZERO && p > ZERO => Some(arrondi(c * p, montant::DEC_QUANTITE)),
        (_, Some(p)) if carton(l) == Carton::Sur => {
            l.quantite.map(|q| arrondi(q * p, montant::DEC_QUANTITE))
        }
        _ => l.quantite.filter(|q| *q > ZERO),
    }
}

/// Carton annoncé par la désignation (« Monster 500 ml x 12 », facture MYCANDYSHOP : Qté 1,
/// P.U. 18,24 = prix des 12 canettes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Carton {
    /// Pas ce cas.
    #[default]
    Non,
    /// Quantité inférieure au « x N » : elle compte des cartons de N unités, et le prix
    /// unitaire imprimé est celui du carton.
    Sur,
    /// Quantité de N ou plus : cartons ou unités, on ne peut pas le savoir (alerte).
    Douteux,
}

/// La ligne n'a pas de colis lu, son PCB vaut le « x N » de sa désignation et quantité × prix
/// unitaire donne le montant de la ligne (remise déduite) : la quantité imprimée peut être un
/// nombre de cartons. Elle l'est sûrement quand elle est inférieure à N.
pub fn carton(l: &LigneBl) -> Carton {
    if let Some(f) = &l.facturee {
        return f.carton;
    }
    if presentoir(l).is_some() {
        return Carton::Non;
    }
    let (None, Some(p), Some(q), Some(pu), Some(m), Some(d)) = (
        l.colis,
        l.pcb,
        l.quantite,
        l.prix_unitaire_ht,
        l.montant_ht,
        l.designation.as_deref(),
    ) else {
        return Carton::Non;
    };
    if p <= Decimal::ONE || q <= ZERO || pu <= ZERO || m <= ZERO {
        return Carton::Non;
    }
    let d = DIMENSION.replace_all(d, " ");
    let annonce = FOIS.captures_iter(&d).any(|c| {
        c.iter()
            .skip(1)
            .flatten()
            .filter_map(|n| n.as_str().parse::<Decimal>().ok())
            .any(|n| n == p)
    });
    if !annonce {
        return Carton::Non;
    }
    let net = Decimal::ONE
        - l.remise_taux
            .filter(|r| *r > ZERO && *r < Decimal::ONE_HUNDRED)
            .unwrap_or_default()
            / Decimal::ONE_HUNDRED;
    let tolerance = (m * dec!(0.005)).max(dec!(0.02));
    if (q * pu * net - m).abs() > tolerance {
        return Carton::Non;
    }
    if q < p { Carton::Sur } else { Carton::Douteux }
}

/// Le montant de la ligne est quantité × prix unitaire sans que la remise y soit retranchée
/// (DISTRIFIL « 15 × 1,5975 = 23,96 » avec 25 %, L3C) : le prix imprimé est déjà net, ou la
/// remise lue n'en est pas une ; l'appliquer encore une fois retirerait deux fois la remise.
fn prix_deja_net(l: &LigneBl, remise: Decimal) -> bool {
    let (Some(q), Some(pu), Some(m)) = (
        l.quantite.filter(|q| *q > ZERO),
        l.prix_unitaire_ht.filter(|p| *p > ZERO),
        l.montant_ht.filter(|m| *m > ZERO),
    ) else {
        return false;
    };
    let tolerance = (m * dec!(0.005)).max(dec!(0.02));
    let net = Decimal::ONE - remise / Decimal::ONE_HUNDRED;
    (q * pu - m).abs() <= tolerance && (q * pu * net - m).abs() > tolerance
}

/// Prix d'achat brut HT par unité et remise de la ligne (%). Un prix imprimé par colis est
/// ramené à l'unité (le montant de la ligne dit lequel des deux colle). Sans prix unitaire,
/// le montant divisé par la quantité (déjà net : pas de remise en plus).
pub fn prix_achat(l: &LigneBl) -> (Option<Decimal>, Option<Decimal>) {
    if let Some(f) = &l.facturee {
        return (f.prix_achat, f.remise);
    }
    let remise = l
        .remise_taux
        .filter(|r| *r > ZERO && *r < Decimal::ONE_HUNDRED)
        .filter(|r| !prix_deja_net(l, *r));
    let u = unites(l);
    match l.prix_unitaire_ht.filter(|p| *p > ZERO) {
        Some(pu) if presentoir(l).is_some() => {
            let n = presentoir(l).unwrap_or(Decimal::ONE);
            (Some(arrondi(pu / n, montant::DEC_PRIX)), remise)
        }
        Some(pu) if carton(l) == Carton::Sur => {
            let p = l.pcb.unwrap_or(Decimal::ONE);
            (Some(arrondi(pu / p, montant::DEC_PRIX)), remise)
        }
        Some(pu) => {
            if let (Some(c), Some(p), Some(m), Some(u)) = (l.colis, l.pcb, l.montant_ht, u)
                && p > Decimal::ONE
                && c > ZERO
            {
                let net = Decimal::ONE - remise.unwrap_or_default() / Decimal::ONE_HUNDRED;
                let ecart_unite = (pu * u * net - m).abs();
                let ecart_colis = (pu * c * net - m).abs();
                if ecart_colis < ecart_unite {
                    return (Some(arrondi(pu / p, montant::DEC_PRIX)), remise);
                }
            }
            (Some(pu), remise)
        }
        None => match (l.montant_ht, u) {
            (Some(m), Some(u)) if m > ZERO => (Some(arrondi(m / u, montant::DEC_PRIX)), None),
            _ => (None, None),
        },
    }
}

/// Prix d'achat net HT par unité, remise de ligne déduite : celui de la trame (la matrice garde
/// le brut et la remise à part, colonne « REMISE »). DISTRIFIL : 2,13 remisé de 25 % = 1,5975.
pub fn prix_achat_net(l: &LigneBl) -> Option<Decimal> {
    let (pa, remise) = prix_achat(l);
    let pa = pa?;
    Some(
        match remise.filter(|r| *r > ZERO && *r < Decimal::ONE_HUNDRED) {
            Some(r) => arrondi(
                pa * (Decimal::ONE - r / Decimal::ONE_HUNDRED),
                montant::DEC_PRIX,
            ),
            None => pa,
        },
    )
}

fn alerte(a: &mut Vec<Alerte>, l: &LigneBl, m: impl Into<String>) {
    a.push(Alerte {
        rang: Some(l.rang),
        article: l
            .designation
            .clone()
            .or_else(|| l.reference.clone())
            .filter(|x| !x.trim().is_empty()),
        message: m.into(),
    });
}

/// Gencod du BL repris dans les fichiers : seulement si sa clé de contrôle GS1 est juste.
fn gencod_bl(l: &LigneBl) -> Option<&str> {
    l.gencod
        .as_deref()
        .filter(|g| crate::lecture::xml::gencod_valide(g))
}

/// Contrôles communs aux deux fichiers.
fn controler(l: &LigneBl, colonnes: Colonnes, a: &mut Vec<Alerte>) {
    match (unites(l), l.quantite, l.colis, l.pcb) {
        (None, ..) => alerte(a, l, "quantité absente"),
        // Colis ou PCB mal lu : le stock serait multiplié (12 unités, 12 colis lus → 72).
        (Some(u), Some(q), Some(c), Some(p))
            if c > ZERO && p > ZERO && (u - q).abs() > ECART_QUANTITE =>
        {
            let (q, c, p, u) = (q.normalize(), c.normalize(), p.normalize(), u.normalize());
            alerte(
                a,
                l,
                format!(
                    "quantité imprimée {q} mais colis × PCB = {c} × {p} = {u} : {u} exportés, \
                     vérifier le colisage"
                ),
            )
        }
        _ => {}
    }
    if colonnes.gencod()
        && let Some(g) = l.gencod.as_deref().filter(|g| !g.trim().is_empty())
        && gencod_bl(l).is_none()
    {
        alerte(
            a,
            l,
            format!("gencod « {g} » invalide (clé de contrôle fausse) : laissé vide"),
        );
    }
    if prix_achat(l).0.is_none() {
        let de = if l.facturee.is_some() {
            "de la facture"
        } else {
            "du BL"
        };
        alerte(a, l, format!("prix d'achat absent {de}"));
    }
    if carton(l) == Carton::Douteux
        && let (Some(q), Some(p)) = (l.quantite, l.pcb)
    {
        let (q, p) = (q.normalize(), p.normalize());
        alerte(
            a,
            l,
            format!(
                "« x {p} » dans la désignation : quantité {q} et prix exportés tels qu'imprimés ; \
                 si ce sont {q} cartons de {p}, quantité = {q} × {p} et prix d'achat ÷ {p}"
            ),
        );
    }
}

/// Aucune ligne de la pièce n'a de prix d'achat (BL qui n'imprime pas ses prix).
pub fn sans_aucun_prix(lignes: &[LigneBl]) -> bool {
    !lignes.is_empty() && lignes.iter().all(|l| prix_achat(l).0.is_none())
}

/// Matrice d'intégration (commande) : une rangée par ligne du BL, telle quelle (un lot reste
/// une ligne), sans code article.
pub fn matrice(lignes: &[LigneBl], colonnes: Colonnes) -> Export {
    let mut e = Export::default();
    for l in lignes {
        controler(l, colonnes, &mut e.alertes);
        let u = unites(l);
        let (pa, remise) = prix_achat(l);
        // Gencod et référence du BL seulement (selon le réglage du fournisseur).
        let gencod = gencod_bl(l).filter(|_| colonnes.gencod());
        let reference = l.reference.as_deref().filter(|_| colonnes.reference());
        if gencod.is_none() && reference.is_none() {
            alerte(
                &mut e.alertes,
                l,
                match colonnes {
                    Colonnes::LesDeux => "ni gencod ni référence sur le BL : à saisir dans Phénix",
                    Colonnes::Reference => "pas de référence sur le BL : à saisir dans Phénix",
                    Colonnes::Gencod => "pas de gencod sur le BL : à saisir dans Phénix",
                },
            );
        }
        let mut r = Rangee::new();
        pousser(&mut r, "GENCOD", texte(gencod));
        pousser(&mut r, "REFERENCE", texte(reference));
        pousser(&mut r, "QTECDE", nombre(u));
        pousser(&mut r, "PA", nombre(pa));
        pousser(&mut r, "REMISE ", nombre(remise));
        e.rangees.push(r);
    }
    e
}

/// Éco-participation de la trame : 0 quand le BL n'en donne pas (colonne jamais vide).
fn eco(v: Option<Decimal>) -> Option<Cellule> {
    nombre(Some(v.filter(|x| *x > ZERO).unwrap_or_default()))
}

/// Trame d'import BO Phénix (création des fiches produits). `fournisseur` : code BO Phénix.
/// Tous les articles de la pièce, connus du magasin ou non (une fois chacun, quantités de ses
/// lignes additionnées), et pour chaque lot à créer (`lots::Lot::a_creer`) : sa ligne mère, puis ses
/// composants T1, T2… (réf. de la mère + « /n », libellé sans « X4 » + « Tn », gencod du fournisseur,
/// colisage 1, prix d'achat et PV conseillé ; ni quantité ni éco-participation, que Phénix
/// calcule), « NUMERO DE LOT » = n° de ligne de la mère, sur un fond propre au lot. Toutes les
/// lignes sont numérotées (« NUMERO LIGNE »).
pub fn trame(
    lignes: &[LigneBl],
    fournisseur: Option<&str>,
    reglages: impl Into<ReglagesTrame>,
) -> Export {
    let ReglagesTrame { colonnes, tva } = reglages.into();
    let mut e = Export::default();
    if fournisseur.is_none() {
        e.alertes.push(Alerte {
            rang: None,
            article: None,
            message: "code BO Phénix absent de la fiche fournisseur : colonne Fournisseur vide"
                .into(),
        });
    }
    let fou = || texte(fournisseur);
    let lots = lots::analyser(lignes);
    let mut quantites: HashMap<String, Decimal> = HashMap::new();
    for l in lignes {
        if let (Some(k), Some(u)) = (lots::cle_article(l), unites(l)) {
            *quantites.entry(k).or_default() += u;
        }
    }
    let mut vus = HashSet::new();
    let (mut numero, mut n_lots) = (0, 0);
    for l in lignes {
        let cle = lots::cle_article(l);
        if let Some(k) = &cle
            && !vus.insert(k.clone())
        {
            continue;
        }
        let lot = lots.iter().find(|x| x.rang == l.rang);
        let a_creer = lot.filter(|x| x.a_creer());
        if a_creer.is_none() {
            // Connu du magasin ou non : la ligne est reprise telle quelle (trame complète).
            if let Some(x) = lot {
                if x.a_decider() {
                    alerte(
                        &mut e.alertes,
                        l,
                        "lot à décider (bloc Lots) : créer le lot ou le laisser en un seul article",
                    );
                } else if x.creer == Some(true) {
                    alerte(
                        &mut e.alertes,
                        l,
                        "lot à créer sans composants : indiquer ses composants (bloc Lots)",
                    );
                }
            }
        }
        controler(l, colonnes, &mut e.alertes);
        let pa = prix_achat_net(l);
        numero += 1;
        let mere = numero;
        let fond = a_creer.map(|_| {
            n_lots += 1;
            FONDS_LOTS[(n_lots - 1) % FONDS_LOTS.len()]
        });
        let mut r = Rangee::new();
        pousser(&mut r, "NUMERO LIGNE", nombre(Some(Decimal::from(mere))));
        // Code article d'une mère connue du magasin (lot sans composants à créer), pour la
        // retrouver ; jamais pour un simple article.
        pousser(
            &mut r,
            "Codein",
            texte(
                a_creer
                    .and(l.magasin.as_ref())
                    .and_then(|a| a.codein.as_deref()),
            ),
        );
        pousser(&mut r, "Fournisseur", fou());
        pousser(
            &mut r,
            "Ref Fournisseur",
            texte(l.reference.as_deref().filter(|_| colonnes.reference())),
        );
        pousser(
            &mut r,
            "Gencod",
            texte(gencod_bl(l).filter(|_| colonnes.gencod())),
        );
        pousser(&mut r, "LIBELLE", majuscules(l.designation.as_deref()));
        let colisage = match &l.facturee {
            Some(f) => f.colisage,
            None => l.pcb,
        };
        pousser(&mut r, "Colisage", nombre(colisage.filter(|p| *p > ZERO)));
        let q = cle
            .as_ref()
            .and_then(|k| quantites.get(k).copied())
            .or_else(|| unites(l));
        pousser(&mut r, "Qté à commander", nombre(q));
        pousser(&mut r, "PV_Conseille", nombre(l.pv_conseille));
        pousser(&mut r, "PrixAchat", nombre(pa));
        let taux = taux_tva(l);
        if tva {
            pousser(&mut r, "TauxTva", nombre(taux));
            if taux.is_none() {
                alerte(
                    &mut e.alertes,
                    l,
                    "taux de TVA absent de la pièce : colonne TauxTva vide, à saisir dans Phénix",
                );
            }
        }
        pousser(&mut r, "DEEE HT", eco(l.deee_ht));
        pousser(&mut r, "Ecomob HT", eco(l.ecomob_ht));
        e.rangees.push(r);
        e.fonds.push(fond);
        let Some(x) = a_creer else {
            continue;
        };
        let libelle = l
            .designation
            .as_deref()
            .map(|d| sans_multiple(&d.trim().to_uppercase()))
            .unwrap_or_default();
        let reference = l
            .reference
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        for (k, c) in x.enfants.iter().enumerate() {
            let t = k + 1;
            numero += 1;
            let mut r = Rangee::new();
            pousser(&mut r, "NUMERO LIGNE", nombre(Some(Decimal::from(numero))));
            pousser(&mut r, "NUMERO DE LOT", nombre(Some(Decimal::from(mere))));
            pousser(&mut r, "Fournisseur", fou());
            pousser(
                &mut r,
                "Ref Fournisseur",
                texte(reference.map(|re| format!("{re}/{t}")).as_deref()),
            );
            let g = c.gencod.as_deref().map(str::trim).filter(|g| !g.is_empty());
            match g {
                Some(g) if crate::lecture::xml::gencod_valide(g) => {
                    pousser(&mut r, "Gencod", texte(Some(g)));
                }
                Some(g) => alerte(
                    &mut e.alertes,
                    l,
                    format!(
                        "composant T{t} : gencod « {g} » invalide (clé de contrôle fausse), laissé vide"
                    ),
                ),
                None => {}
            }
            pousser(
                &mut r,
                "LIBELLE",
                texte(Some(format!("{libelle} T{t}").trim())),
            );
            pousser(&mut r, "Colisage", nombre(Some(Decimal::ONE)));
            pousser(&mut r, "PrixAchat", nombre(c.prix_achat_ht));
            pousser(&mut r, "PV_Conseille", nombre(c.pv_conseille));
            if tva {
                // Le taux de la mère : un composant est vendu au même taux que son lot.
                pousser(&mut r, "TauxTva", nombre(taux_tva(l)));
            }
            if c.prix_achat_ht.is_none() {
                alerte(
                    &mut e.alertes,
                    l,
                    format!("composant T{t} sans prix d'achat"),
                );
            }
            e.rangees.push(r);
            e.fonds.push(fond);
        }
    }
    e
}

/// Taux de TVA (en %, « 20 », « 5,5 ») lu sur la ligne ; un taux hors des taux possibles
/// (0 à 100 %) n'est pas repris.
fn taux_tva(l: &LigneBl) -> Option<Decimal> {
    l.taux_tva
        .filter(|t| *t >= ZERO && *t <= dec!(100))
        .map(|t| t.normalize())
}

/// Éco-participations (DEEE, Ecomob) d'une ligne de facture réunie à celle de son BL : un
/// seul côté, jamais les deux additionnés. La facture garde ses montants ; quand elle n'imprime
/// qu'une « ECO-PART. » sans dire laquelle (JJA 116301, bougies LED : lue en Ecomob) et que le
/// BL la range dans l'autre colonne (DEEE), le BL dit laquelle. Sans éco sur la facture : celles
/// du BL.
fn eco_reunie(f: &LigneBl, b: &LigneBl) -> (Option<Decimal>, Option<Decimal>) {
    let p = |v: Option<Decimal>| v.filter(|x| *x > ZERO);
    let (fd, fe, bd, be) = (p(f.deee_ht), p(f.ecomob_ht), p(b.deee_ht), p(b.ecomob_ht));
    match (fd, fe, bd, be) {
        (None, None, _, _) => (b.deee_ht, b.ecomob_ht),
        (None, Some(e), Some(_), None) => (Some(e), None),
        (Some(d), None, None, Some(_)) => (None, Some(d)),
        _ => (f.deee_ht, f.ecomob_ht),
    }
}

/// Pièce d'une trame commune : son n° et ses lignes (un BL, ou la facture qui les réunit).
#[derive(Debug, Clone, Default)]
pub struct PieceTrame {
    pub numero: Option<String>,
    pub lignes: Vec<LigneBl>,
}

/// Pièce ouverte par l'utilisateur : ses alertes gardent leur rang de ligne, celles des autres
/// pièces disent de laquelle elles viennent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ouverte {
    /// Le BL d'index donné parmi les BL de la trame.
    Bl(usize),
    Facture,
    Aucune,
}

/// D'où vient une ligne de la trame réunie.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Origine {
    /// BL et rang de sa ligne (la première des lignes de BL réunies).
    pub bl: Option<(usize, i32)>,
    /// Rang de la ligne de la facture.
    pub facture: Option<i32>,
}

/// Lignes de la trame après réunion des BL et de la facture, avec leur origine et les alertes
/// propres à la réunion (index de la ligne réunie, message).
#[derive(Debug, Clone, Default)]
pub struct Reunion {
    pub lignes: Vec<LigneBl>,
    pub origines: Vec<Origine>,
    pub notes: Vec<(usize, String)>,
}

/// Gencod qui identifie l'article : clé de contrôle juste. Un gencod mal lu (CODICO :
/// 3574380615615 pour 3574380608615) n'apparie ni ne sépare deux lignes.
fn cle_gencod(l: &LigneBl) -> Option<String> {
    let g: String = l
        .gencod
        .as_deref()?
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    if !crate::lecture::xml::gencod_valide(&g) {
        return None;
    }
    let g = g.trim_start_matches('0');
    (g.len() >= 6).then(|| g.to_string())
}

/// Libellé d'un composant de lot : celui du lot sans sa marque de quantité (« X4 », « X 4 »),
/// puisque le composant est vendu seul (« BOITE X4 MAGNETBOX » → « BOITE MAGNETBOX »). Les
/// dimensions (« 150X40 ») ne sont pas touchées.
pub fn sans_multiple(libelle: &str) -> String {
    let mots: Vec<&str> = libelle.split_whitespace().collect();
    let nombre = |m: &str| !m.is_empty() && m.chars().all(|c| c.is_ascii_digit());
    let mut garde = Vec::with_capacity(mots.len());
    let mut i = 0;
    while i < mots.len() {
        let m = mots[i];
        if let Some(n) = m.strip_prefix(['X', 'x']) {
            if nombre(n) {
                i += 1;
                continue;
            }
            if n.is_empty() && mots.get(i + 1).is_some_and(|s| nombre(s)) {
                i += 2;
                continue;
            }
        }
        garde.push(m);
        i += 1;
    }
    if garde.is_empty() {
        return libelle.trim().to_string();
    }
    garde.join(" ")
}

fn cle_ref(l: &LigneBl) -> Option<String> {
    let r: String = l
        .reference
        .as_deref()?
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect();
    (!r.is_empty()).then_some(r)
}

fn cle_designation(l: &LigneBl) -> Option<String> {
    let d: String = l
        .designation
        .as_deref()?
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    (d.len() >= 4).then_some(d)
}

/// Deux lignes de gencods différents ne sont pas le même article, même de référence égale.
fn compatibles(a: &LigneBl, b: &LigneBl) -> bool {
    match (cle_gencod(a), cle_gencod(b)) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    }
}

/// Ligne réunie : identité du BL (gencod, référence, désignation, lot décidé), quantité, prix et
/// règles de la ligne de la facture. `None` si la facture n'a pas de prix d'achat à apporter.
/// Deuxième valeur : l'écart de quantité entre les BL et la facture, à signaler.
fn fusionner(f: &LigneBl, bl: &[&LigneBl]) -> Option<(LigneBl, Option<String>)> {
    let b0 = bl[0];
    let plein = |s: &Option<String>| s.as_deref().is_some_and(|x| !x.trim().is_empty());
    let gencod = bl
        .iter()
        .find_map(|b| b.gencod.clone().filter(|g| !g.trim().is_empty()))
        .or_else(|| f.gencod.clone().filter(|g| !g.trim().is_empty()));
    // Les règles s'appliquent sur la ligne de la facture, avec le gencod et le colisage du BL.
    let mut regle = LigneBl {
        gencod: gencod.clone(),
        pcb: f.pcb.filter(|p| *p > ZERO).or(b0.pcb.filter(|p| *p > ZERO)),
        ..f.clone()
    };
    regle.facturee = None;
    if carton(&regle) == Carton::Non && b0.designation.is_some() {
        let essai = LigneBl {
            designation: b0.designation.clone(),
            ..regle.clone()
        };
        if carton(&essai) != Carton::Non {
            regle = essai;
        }
    }
    let (pa, remise) = prix_achat(&regle);
    pa?;
    let u_facture = unites(&regle);
    let regle_carton = carton(&regle);
    let colisage = b0.pcb.filter(|p| *p > ZERO).or(f.pcb.filter(|p| *p > ZERO));
    let ecart = u_facture.and_then(|uf| {
        // Quantité des BL dans la convention de la facture, ou en cartons (quantité × PCB).
        let s1: Option<Decimal> = bl.iter().map(|b| unites(b)).sum();
        let s2: Option<Decimal> = bl
            .iter()
            .map(|b| {
                b.quantite.filter(|q| *q > ZERO).map(|q| {
                    q * b
                        .pcb
                        .or(regle.pcb)
                        .filter(|p| *p > ZERO)
                        .unwrap_or(Decimal::ONE)
                })
            })
            .sum();
        let proche = |s: Option<Decimal>| s.is_some_and(|s| (s - uf).abs() <= ECART_QUANTITE);
        if proche(s1) || proche(s2) {
            return None;
        }
        // Dans l'unité de la facture : en cartons de N, le BL s'exprime aussi en unités.
        let s = if regle_carton == Carton::Sur {
            s2?
        } else {
            s1?
        };
        Some(format!(
            "quantité du BL ({}) différente de celle de la facture ({})",
            s.normalize(),
            uf.normalize()
        ))
    });
    let eco = eco_reunie(f, b0);
    let reunie = LigneBl {
        id: b0.id,
        rang: b0.rang,
        reference: if plein(&b0.reference) {
            b0.reference.clone()
        } else {
            f.reference.clone()
        },
        designation: if plein(&b0.designation) {
            b0.designation.clone()
        } else {
            f.designation.clone()
        },
        quantite: f.quantite,
        prix_unitaire_ht: f.prix_unitaire_ht,
        montant_ht: f.montant_ht,
        gencod,
        colis: f.colis,
        pcb: regle.pcb,
        remise_taux: f.remise_taux,
        taux_tva: f.taux_tva.or(b0.taux_tva),
        deee_ht: eco.0,
        ecomob_ht: eco.1,
        pv_conseille: b0.pv_conseille.or(f.pv_conseille),
        magasin: b0.magasin.clone().or_else(|| f.magasin.clone()),
        enfants: b0.enfants.clone(),
        decision: b0.decision.clone(),
        decision_retenue: b0.decision_retenue,
        facturee: Some(Facturee {
            unites: u_facture,
            prix_achat: pa,
            remise,
            carton: carton(&regle),
            presentoir: presentoir(&regle),
            colisage,
        }),
    };
    Some((reunie, ecart))
}

/// Réunit les lignes des BL et celles de leur facture : articles appariés par gencod, sinon
/// référence, sinon désignation (normalisés) ; un article présent d'un seul côté est repris
/// quand même, avec une alerte. L'ordre est celui des BL, puis les lignes de la facture seules.
pub fn reunir(bls: &[PieceTrame], facture: &PieceTrame) -> Reunion {
    let b: Vec<(usize, &LigneBl)> = bls
        .iter()
        .enumerate()
        .flat_map(|(p, piece)| piece.lignes.iter().map(move |l| (p, l)))
        .collect();
    let f: Vec<&LigneBl> = facture.lignes.iter().collect();
    let mut groupe: Vec<Vec<usize>> = vec![Vec::new(); f.len()];
    let mut pris = vec![false; b.len()];
    type Cle = fn(&LigneBl) -> Option<String>;
    for cle in [cle_gencod, cle_ref, cle_designation] as [Cle; 3] {
        let mut fs: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, l) in f.iter().enumerate() {
            if let (true, Some(c)) = (groupe[i].is_empty(), cle(l)) {
                match fs.iter_mut().find(|(k, _)| *k == c) {
                    Some((_, v)) => v.push(i),
                    None => fs.push((c, vec![i])),
                }
            }
        }
        for (c, liste) in fs {
            let candidats: Vec<usize> = (0..b.len())
                .filter(|j| !pris[*j] && cle(b[*j].1).as_ref() == Some(&c))
                .collect();
            if liste.len() == 1 {
                let i = liste[0];
                for j in candidats {
                    if compatibles(f[i], b[j].1) {
                        groupe[i].push(j);
                        pris[j] = true;
                    }
                }
            } else {
                for (n, &j) in candidats.iter().enumerate() {
                    let i = liste[n.min(liste.len() - 1)];
                    if compatibles(f[i], b[j].1) {
                        groupe[i].push(j);
                        pris[j] = true;
                    }
                }
            }
        }
    }
    let mut f_de_b: HashMap<usize, usize> = HashMap::new();
    for (i, g) in groupe.iter().enumerate() {
        for &j in g {
            f_de_b.insert(j, i);
        }
    }
    let nb = if bls.len() > 1 { "des BL" } else { "du BL" };
    let mut r = Reunion::default();
    let mut f_repris = vec![false; f.len()];
    let ajouter = |r: &mut Reunion, mut l: LigneBl, o: Origine, notes: Vec<String>| {
        let idx = r.lignes.len();
        l.rang = idx as i32;
        r.lignes.push(l);
        r.origines.push(o);
        for n in notes {
            r.notes.push((idx, n));
        }
    };
    for (j, &(p, l)) in b.iter().enumerate() {
        let origine = Origine {
            bl: Some((p, l.rang)),
            facture: None,
        };
        let Some(&i) = f_de_b.get(&j) else {
            ajouter(
                &mut r,
                l.clone(),
                origine,
                vec!["absent de la facture".into()],
            );
            continue;
        };
        if groupe[i][0] != j {
            continue;
        }
        f_repris[i] = true;
        let lignes_bl: Vec<&LigneBl> = groupe[i].iter().map(|&k| b[k].1).collect();
        let origine = Origine {
            facture: Some(f[i].rang),
            ..origine
        };
        match fusionner(f[i], &lignes_bl) {
            Some((l, ecart)) => ajouter(&mut r, l, origine, ecart.into_iter().collect()),
            None => ajouter(
                &mut r,
                l.clone(),
                origine,
                vec!["prix d'achat absent de la facture".into()],
            ),
        }
    }
    for (i, l) in f.iter().enumerate() {
        if !f_repris[i] {
            ajouter(
                &mut r,
                (*l).clone(),
                Origine {
                    bl: None,
                    facture: Some(l.rang),
                },
                vec![format!("absent {nb}")],
            );
        }
    }
    r
}

/// Libellé d'une pièce dans une alerte : « BL 1136888 », « BL sans n° », « facture G048629 ».
fn libelle_piece(numero: Option<&str>, facture: bool) -> String {
    let n = numero.map(str::trim).filter(|n| !n.is_empty());
    match (n, facture) {
        (None, false) => "BL sans n°".to_string(),
        (None, true) => "facture sans n°".to_string(),
        (Some(n), false) if n.to_uppercase().starts_with("BL") => n.to_string(),
        (Some(n), false) => format!("BL {n}"),
        (Some(n), true) => format!("facture {n}"),
    }
}

/// Trame des BL d'une même facture : un seul fichier, les lignes BL après BL. Les alertes d'une
/// ligne disent de quel BL elle vient, sauf celles de la pièce ouverte (`courant`, son index), qui
/// gardent leur rang comme dans [`trame`].
pub fn trame_commune(
    pieces: &[PieceTrame],
    courant: Option<usize>,
    fournisseur: Option<&str>,
    reglages: impl Into<ReglagesTrame>,
) -> Export {
    let mut r = Reunion::default();
    for (p, piece) in pieces.iter().enumerate() {
        for l in &piece.lignes {
            r.origines.push(Origine {
                bl: Some((p, l.rang)),
                facture: None,
            });
            r.lignes.push(LigneBl {
                rang: r.lignes.len() as i32,
                ..l.clone()
            });
        }
    }
    let ouverte = courant.map_or(Ouverte::Aucune, Ouverte::Bl);
    exporter(r, pieces, None, ouverte, fournisseur, reglages.into())
}

/// Trame réunissant les BL liés à une facture et cette facture (voir [`reunir`]) : gencod,
/// colisage et désignation du BL ; quantité, prix d'achat, remise et éco-participation de la
/// facture, avec ses règles carton / présentoir / colis. Que l'on parte d'un BL ou de la facture
/// (`ouverte`), le fichier est le même ; les alertes de la pièce ouverte gardent leur rang.
pub fn trame_reunie(
    bls: &[PieceTrame],
    facture: &PieceTrame,
    ouverte: Ouverte,
    fournisseur: Option<&str>,
    reglages: impl Into<ReglagesTrame>,
) -> Export {
    exporter(
        reunir(bls, facture),
        bls,
        Some(facture),
        ouverte,
        fournisseur,
        reglages.into(),
    )
}

fn exporter(
    r: Reunion,
    bls: &[PieceTrame],
    facture: Option<&PieceTrame>,
    ouverte: Ouverte,
    fournisseur: Option<&str>,
    reglages: ReglagesTrame,
) -> Export {
    let mut e = trame(&r.lignes, fournisseur, reglages);
    for (idx, message) in &r.notes {
        alerte(&mut e.alertes, &r.lignes[*idx], message.clone());
    }
    for a in &mut e.alertes {
        let Some(&o) = a.rang.and_then(|g| r.origines.get(g as usize)) else {
            continue;
        };
        // Rang dans la pièce ouverte, sinon pièce d'où vient la ligne.
        let (rang, piece) = match ouverte {
            Ouverte::Bl(c) if o.bl.is_some_and(|(p, _)| p == c) => (o.bl.map(|x| x.1), None),
            Ouverte::Facture if o.facture.is_some() => (o.facture, None),
            _ => match (o.bl, o.facture) {
                (Some((p, rang)), _) => (
                    Some(rang),
                    Some(libelle_piece(bls[p].numero.as_deref(), false)),
                ),
                (None, Some(rang)) => (
                    Some(rang),
                    Some(libelle_piece(
                        facture.and_then(|f| f.numero.as_deref()),
                        true,
                    )),
                ),
                (None, None) => (a.rang, None),
            },
        };
        match piece {
            None => a.rang = rang,
            Some(piece) => {
                let article = a
                    .article
                    .take()
                    .map(|x| format!(" ({x})"))
                    .unwrap_or_default();
                a.message = format!(
                    "{piece}, ligne {}{article} : {}",
                    rang.unwrap_or_default() + 1,
                    a.message
                );
                a.rang = None;
            }
        }
    }
    e
}

fn classeur(onglet: &str, colonnes: &[&str], e: &Export) -> Result<Vec<u8>, XlsxError> {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name(onglet)?;
    for (i, c) in colonnes.iter().enumerate() {
        ws.write_string(0, i as u16, *c)?;
    }
    for (n, r) in e.rangees.iter().enumerate() {
        let ligne = n as u32 + 1;
        // Rangée colorée : toutes ses cellules, vides comprises, sur le même fond.
        let fond = e
            .fonds
            .get(n)
            .copied()
            .flatten()
            .map(|c| Format::new().set_background_color(Color::RGB(c)));
        if let Some(f) = &fond {
            for i in 0..colonnes.len() {
                ws.write_blank(ligne, i as u16, f)?;
            }
        }
        for (col, v) in r {
            let Some(i) = colonnes.iter().position(|c| c == col) else {
                continue;
            };
            let i = i as u16;
            match (v, &fond) {
                (Cellule::Texte(t), None) => ws.write_string(ligne, i, t)?,
                (Cellule::Texte(t), Some(f)) => ws.write_string_with_format(ligne, i, t, f)?,
                // Flottant au dernier moment : la cellule Excel est un nombre.
                (Cellule::Nombre(x), None) => ws.write_number(ligne, i, montant::vers_f64(*x))?,
                (Cellule::Nombre(x), Some(f)) => {
                    ws.write_number_with_format(ligne, i, montant::vers_f64(*x), f)?
                }
            };
        }
    }
    wb.save_to_buffer()
}

/// Fichier de la matrice (onglet « Feuil1 », comme le modèle).
pub fn xlsx_matrice(e: &Export) -> Result<Vec<u8>, XlsxError> {
    classeur("Feuil1", &COLONNES_MATRICE, e)
}

/// Fichier de la trame (onglet « TRAME MODELE » en premier, comme l'exige l'import).
pub fn xlsx_trame(e: &Export) -> Result<Vec<u8>, XlsxError> {
    classeur("TRAME MODELE", &COLONNES_TRAME, e)
}

/// Lignes d'un document pour l'export.
pub async fn lignes(pool: &sqlx::PgPool, document_id: i64) -> sqlx::Result<Vec<LigneBl>> {
    let r = sqlx::query!(
        r#"select l.id, l.rang, l.reference, l.designation, l.quantite,
                  l.prix_unitaire_ht as prix, l.montant_ht as montant, l.gencod, l.colis, l.pcb,
                  l.remise_taux as remise, l.taux_tva as tva, l.deee_ht as deee,
                  l.ecomob_ht as ecomob, l.pv_conseille as pvc, l.magasin, l.enfants,
                  d.creer as "creer?", d.enfants as decision_enfants
           from ligne_document l left join lot_decision d on d.ligne_id = l.id
           where l.document_id = $1 order by l.rang"#,
        document_id
    )
    .fetch_all(pool)
    .await?;
    let mut lignes: Vec<LigneBl> = r
        .into_iter()
        .map(|l| LigneBl {
            id: l.id,
            rang: l.rang,
            reference: l.reference,
            designation: l.designation,
            quantite: l.quantite,
            prix_unitaire_ht: l.prix,
            montant_ht: l.montant,
            gencod: l.gencod,
            colis: l.colis,
            pcb: l.pcb,
            remise_taux: l.remise,
            taux_tva: l.tva,
            deee_ht: l.deee,
            ecomob_ht: l.ecomob,
            pv_conseille: l.pvc,
            magasin: l.magasin.and_then(|v| serde_json::from_value(v).ok()),
            enfants: serde_json::from_value(l.enfants).unwrap_or_default(),
            decision: l.creer.map(|creer| DecisionLot {
                creer,
                enfants: l
                    .decision_enfants
                    .and_then(|v| serde_json::from_value(v).ok()),
            }),
            decision_retenue: false,
            facturee: None,
        })
        .collect();
    reprendre_decisions(pool, document_id, &mut lignes).await?;
    Ok(lignes)
}

/// Lignes sans décision sur leur lot : celle prise sur le même article dans une autre pièce du
/// fournisseur (`article_memoire`, par gencod ou par référence ; la plus récente si les deux
/// clés n'ont pas la même).
async fn reprendre_decisions(
    pool: &sqlx::PgPool,
    document_id: i64,
    lignes: &mut [LigneBl],
) -> sqlx::Result<()> {
    let cles: Vec<String> = lignes
        .iter()
        .filter(|l| l.decision.is_none())
        .flat_map(lots::cles_article)
        .collect();
    if cles.is_empty() {
        return Ok(());
    }
    let r = sqlx::query!(
        r#"select m.cle, m.lot_creer, m.lot_enfants, m.decide_le
           from document d join article_memoire m on m.fournisseur_id = d.fournisseur_id
           where d.id = $1 and m.cle = any($2)"#,
        document_id,
        &cles
    )
    .fetch_all(pool)
    .await?;
    let memoire: HashMap<String, (time::OffsetDateTime, DecisionLot)> = r
        .into_iter()
        .map(|m| {
            (
                m.cle,
                (
                    m.decide_le,
                    DecisionLot {
                        creer: m.lot_creer,
                        enfants: m.lot_enfants.and_then(|v| serde_json::from_value(v).ok()),
                    },
                ),
            )
        })
        .collect();
    for l in lignes.iter_mut().filter(|l| l.decision.is_none()) {
        if let Some((_, d)) = lots::cles_article(l)
            .iter()
            .filter_map(|k| memoire.get(k))
            .max_by_key(|(le, _)| *le)
        {
            l.decision = Some(d.clone());
            l.decision_retenue = true;
        }
    }
    Ok(())
}
