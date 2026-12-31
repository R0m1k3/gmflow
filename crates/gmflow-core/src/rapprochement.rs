//! Rapprochement des bons de livraison et des factures (lot 4).
//!
//! Une facture et un BL du même fournisseur (et de la même structure quand les deux sont
//! connues) sont reliés quand la facture cite le n° du BL, quand le BL cite le n° de la
//! facture, ou quand ils portent le même n° de commande. Une facture peut regrouper plusieurs
//! BL ; un BL n'est relié automatiquement qu'à une facture. Les écarts de montant et de
//! quantités sont signalés, jamais bloquants. Les liens posés par un humain ne sont jamais
//! défaits par le calcul, et un lien automatique défait par un humain n'est pas recréé.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};

use crate::lecture::extraction::{Ligne, eco_lignes};

use crate::controles::SEUIL_ECART;
use crate::montant::{self, Decimal, centimes, dec};

/// Quantité en dessous de laquelle deux quantités sont égales (lecture au millième).
const EPSILON_QTE: Decimal = dec!(0.0005);
/// Écart de prix unitaire toléré : 1 centime, ou 0,1 % du prix.
const ECART_PRIX: Decimal = dec!(0.01);
const ECART_PRIX_RELATIF: Decimal = dec!(0.001);
/// Montant sous lequel une éco-participation ou un montant annexe est nul.
const DEMI_CENTIME: Decimal = dec!(0.005);

/// Jours au plus entre un BL et une facture de la même période.
const JOURS_PERIODE: i64 = 60;
/// Part de la facture sous laquelle l'écart avec le BL laisse les montants « proches ».
const MONTANT_PROCHE: Decimal = dec!(0.05);

/// Clé de verrou consultatif (avec l'id du fournisseur) : un calcul à la fois par fournisseur.
const VERROU: i32 = 0x0052_4150;
/// Texte d'un BL parcouru pour y chercher le n° d'une facture.
const TEXTE_CITATION: i32 = 30_000;

/// Majuscules, lettres et chiffres seulement : « cmd-077 / A » -> « CMD077A ».
pub fn normaliser(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .collect()
}

/// Clé d'un n° de BL : sans séparateurs, sans le préfixe « BL » ni les zéros de tête
/// (« BL.0261200737 » = « 261200737 »), comme pour Logiflow. Rien pour un n° vide.
pub fn cle_bl(numero: &str) -> Option<String> {
    let c = crate::logiflow::bl_comparable(numero);
    (!c.is_empty()).then_some(c)
}

/// Ce qu'il reste d'un n° de BL écrit avec un préfixe de site (« 00005/001450944 », facture
/// CMP) ou avec le n° de commande à la suite (« AM2600088812-0215999 », BL JJA) : la partie
/// après le dernier « / », la partie avant le premier « - ». Seulement si elle a au moins
/// 6 caractères dont un chiffre.
fn parties_bl(numero: &str) -> Vec<String> {
    let n = numero.trim();
    [
        n.rsplit_once('/').map(|(_, fin)| fin),
        n.split_once('-').map(|(debut, _)| debut),
    ]
    .into_iter()
    .flatten()
    .filter_map(cle_bl)
    .filter(|c| c.len() >= 6 && c.chars().any(|x| x.is_ascii_digit()))
    .collect()
}

/// Toutes les clés sous lesquelles un n° de BL peut être écrit ailleurs : sa clé (`cle_bl`),
/// puis celle sans préfixe de site ou sans n° de commande à la suite (« 00005/001451638 »
/// donne aussi « 1451638 »). Sert à retrouver un BL dans Logiflow quel que soit le côté qui
/// porte le préfixe.
pub fn cles_bl(numero: &str) -> Vec<String> {
    let mut v: Vec<String> = cle_bl(numero).into_iter().collect();
    for c in parties_bl(numero) {
        if !v.contains(&c) {
            v.push(c);
        }
    }
    v
}

/// Deux n° de BL désignent-ils le même bon ? Même clé (`cle_bl`), ou l'un est l'autre écrit
/// avec un préfixe de site ou avec le n° de commande à la suite. Deux n° qui ne partagent que
/// leur début (« AM26-0001 » et « AM26-0002 ») restent différents.
pub fn meme_bl(a: &str, b: &str) -> bool {
    let (Some(ca), Some(cb)) = (cle_bl(a), cle_bl(b)) else {
        return false;
    };
    ca == cb || parties_bl(a).contains(&cb) || parties_bl(b).contains(&ca)
}

/// Un BL de ce montant peut-il encore aller sur cette facture ? Le lier doit réduire l'écart :
/// la facture (HT, remise comprise) n'est pas déjà couverte par les BL liés, et ce qui reste à
/// couvrir après lui est plus petit qu'avant (« 1 148 € à couvrir » : un BL de 484,80 € oui ; une
/// facture déjà couverte : aucun). Vrai quand un des montants manque.
pub fn montant_a_lier(
    facture_ht: Option<Decimal>,
    remise_ht: Option<Decimal>,
    deja_lies: Decimal,
    bl_ht: Option<Decimal>,
) -> bool {
    let (Some(f), Some(b)) = (facture_ht, bl_ht) else {
        return true;
    };
    if b <= Decimal::ZERO {
        return true;
    }
    let reste = f + remise_ht.unwrap_or_default().max(Decimal::ZERO) - deja_lies;
    reste > SEUIL_ECART && (reste - b).abs() < reste
}

/// Facture face à un BL sans n° commun : ses montants, ce que ses BL liés couvrent déjà, sa date.
#[derive(Debug, Clone, Copy, Default)]
pub struct FactureACouvrir {
    pub ht: Option<Decimal>,
    pub remise_ht: Option<Decimal>,
    pub annexes_ht: Option<Decimal>,
    pub deja_lies: Decimal,
    pub date: Option<time::Date>,
}

/// Jours entre deux pièces, si leurs dates sont connues.
pub fn jours_entre(a: Option<time::Date>, b: Option<time::Date>) -> Option<i64> {
    Some((a? - b?).whole_days().abs())
}

/// Un BL d'août n'est pas celui d'une facture de décembre. Vrai quand une date manque.
pub fn meme_periode(a: Option<time::Date>, b: Option<time::Date>) -> bool {
    jours_entre(a, b).is_none_or(|j| j <= JOURS_PERIODE)
}

/// Un BL et une facture que le montant et la date rapprochent. L'ordre est celui des
/// propositions : montant égal d'abord, puis dates les plus proches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Concordance {
    /// Montant seulement proche (5 % au plus), pas égal.
    pub approche: bool,
    pub jours: i64,
}

/// Un BL qui ne porte ni n° ni commande (Puckator) se reconnaît à son montant et à sa date : il
/// couvre, exactement ou presque, ce qui reste de la facture (remise et frais annexes admis),
/// dans la même période. Sert à proposer le lien, jamais à le poser seul.
pub fn concordance(
    f: &FactureACouvrir,
    bl_ht: Option<Decimal>,
    bl_date: Option<time::Date>,
) -> Option<Concordance> {
    let bl_ht = bl_ht.filter(|b| *b > Decimal::ZERO)?;
    let reste = f.ht? - f.deja_lies;
    let jours = jours_entre(f.date, bl_date).filter(|j| *j <= JOURS_PERIODE)?;
    let ecart = reste - bl_ht;
    let egal = ecart.abs() <= SEUIL_ECART || ecart_explique(ecart, f.remise_ht, f.annexes_ht, None);
    (egal || ecart.abs() <= reste * MONTANT_PROCHE).then_some(Concordance {
        approche: !egal,
        jours,
    })
}

/// Le texte cite-t-il ce numéro, comme mot entier (les séparateurs `-/._` à l'intérieur d'un
/// mot sont ignorés) ? Ne comptent pas : un numéro de moins de 4 caractères, un numéro sans
/// chiffre (« AVOIR ») et un numéro tout en chiffres de moins de 5 chiffres (une année comme
/// « 2026 » se trouve dans n'importe quel BL).
pub fn cite(texte: &str, numero: &str) -> bool {
    let n = normaliser(numero);
    let longueur = n.chars().count();
    let chiffres = n.chars().filter(char::is_ascii_digit).count();
    if longueur < 4 || chiffres == 0 || (chiffres == longueur && longueur < 5) {
        return false;
    }
    let mut mot = String::new();
    let mut prec_sep = false;
    for c in texte.chars().chain(std::iter::once(' ')) {
        if c.is_alphanumeric() {
            mot.extend(c.to_uppercase());
            prec_sep = false;
        } else if matches!(c, '-' | '/' | '.' | '_') && !mot.is_empty() && !prec_sep {
            prec_sep = true;
        } else {
            if mot == n {
                return true;
            }
            mot.clear();
            prec_sep = false;
        }
    }
    false
}

/// Méthode de rapprochement automatique d'une facture et d'un BL, la plus sûre d'abord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Methode {
    NumeroBl,
    FactureCitee,
    Commande,
}

impl Methode {
    pub fn code(self) -> &'static str {
        match self {
            Methode::NumeroBl => "numero_bl",
            Methode::FactureCitee => "facture_citee",
            Methode::Commande => "commande",
        }
    }
}

/// Ce qu'il faut d'une facture pour la rapprocher.
#[derive(Debug, Default, Clone)]
pub struct FactureRef {
    pub numero: Option<String>,
    pub numero_commande: Option<String>,
    pub numeros_bl: Vec<String>,
}

/// Ce qu'il faut d'un BL pour le rapprocher.
#[derive(Debug, Default, Clone)]
pub struct BlRef {
    pub numero: Option<String>,
    pub numero_commande: Option<String>,
    pub texte: Option<String>,
}

fn non_vide(s: &Option<String>) -> Option<String> {
    s.as_deref().map(normaliser).filter(|n| !n.is_empty())
}

/// Méthode qui relie cette facture et ce BL, s'il y en a une.
pub fn correspondance(f: &FactureRef, b: &BlRef) -> Option<Methode> {
    if let Some(n) = b.numero.as_deref()
        && f.numeros_bl.iter().any(|x| meme_bl(x, n))
    {
        return Some(Methode::NumeroBl);
    }
    if let (Some(texte), Some(numero)) = (&b.texte, &f.numero)
        && cite(texte, numero)
    {
        return Some(Methode::FactureCitee);
    }
    if let (Some(a), Some(c)) = (non_vide(&f.numero_commande), non_vide(&b.numero_commande))
        && a == c
    {
        return Some(Methode::Commande);
    }
    // Le BL porte un autre n° de commande que la facture (celui du fournisseur, quand la
    // facture donne notre référence) mais cite celui de la facture dans son texte.
    if let (Some(texte), Some(commande)) = (&b.texte, &f.numero_commande)
        && commande.trim().chars().count() >= 8
        && cite(texte, commande)
    {
        return Some(Methode::Commande);
    }
    None
}

/// Écart sur un article entre la facture et ses BL : quantité (manquant au BL, livré sans être
/// facturé) ou prix unitaire différent. Enregistré dans `rapprochement.ecarts` : ceux d'avant la
/// comparaison des prix n'ont ni `genre`, ni prix, ni `montant_ht` (champs facultatifs côté front).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EcartLigne {
    /// `manquant` (facturé, moins livré), `en_trop` (livré, moins facturé) ou `prix`.
    #[cfg_attr(
        feature = "ts",
        ts(as = "Option<crate::vocabulaire::GenreEcart>", optional)
    )]
    pub genre: &'static str,
    pub reference: Option<String>,
    pub designation: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub qte_bl: Decimal,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub qte_facture: Decimal,
    /// Prix unitaires HT lus de chaque côté (ou montant / quantité).
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>", optional = nullable))]
    pub prix_facture: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>", optional = nullable))]
    pub prix_bl: Option<Decimal>,
    /// Part de l'écart HT due à cet article : facturé − livré (positif si la facture dépasse).
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>", optional = nullable))]
    pub montant_ht: Option<Decimal>,
}

/// Article d'un côté : lignes de même gencod (sinon référence, sinon désignation) regroupées.
struct Article<'a> {
    gencod: Option<String>,
    reference: Option<String>,
    designation: Option<String>,
    qte: Decimal,
    /// Montant HT cumulé, quand chaque ligne en donne un (prix × quantité, ou montant lu).
    montant: Option<Decimal>,
    ligne: &'a Ligne,
}

/// Ce qui retrouve un article de l'autre côté, du plus sûr au moins sûr.
#[derive(Clone, Copy)]
enum Cle {
    Gencod,
    Reference,
    Designation,
}

impl Article<'_> {
    fn cle(&self, c: Cle) -> &Option<String> {
        match c {
            Cle::Gencod => &self.gencod,
            Cle::Reference => &self.reference,
            Cle::Designation => &self.designation,
        }
    }

    fn prix(&self) -> Option<Decimal> {
        self.montant
            .filter(|_| self.qte.abs() > EPSILON_QTE)
            .map(|m| m / self.qte)
    }
}

fn montant_ligne(l: &Ligne) -> Option<Decimal> {
    l.montant_ht
        .or_else(|| Some(l.prix_unitaire_ht? * l.quantite?))
}

/// Gencod comparable : clé GS1 juste, zéros de tête retirés (GTIN-14 « 0… » = EAN-13).
fn cle_gencod(l: &Ligne) -> Option<String> {
    let g: String = l.gencod.as_deref()?.split_whitespace().collect();
    crate::lecture::xml::gencod_valide(&g).then(|| g.trim_start_matches('0').to_string())
}

/// Quantité livrée ou facturée en unités : colis × PCB quand la ligne donne les deux (comme
/// l'export Phénix), sinon la quantité. La quantité lue reste quand elle seule donne le montant
/// de la ligne (colis mal lu).
fn quantite(l: &Ligne) -> Option<Decimal> {
    match (l.colis, l.pcb) {
        (Some(c), Some(p))
            if c > Decimal::ZERO
                && p > Decimal::ZERO
                && !l.quantite.is_some_and(|q| {
                    q != c * p && l.colle_au_montant(q) && !l.colle_au_montant(c * p)
                }) =>
        {
            Some(c * p)
        }
        _ => l.quantite,
    }
}

/// Articles d'un côté, dans l'ordre d'apparition.
fn articles(lignes: &[Ligne]) -> Vec<Article<'_>> {
    let mut v: Vec<Article> = Vec::new();
    for l in lignes {
        let Some(q) = quantite(l) else { continue };
        let (g, r, d) = (
            cle_gencod(l),
            non_vide(&l.reference),
            non_vide(&l.designation),
        );
        if g.is_none() && r.is_none() && d.is_none() {
            continue;
        }
        let m = montant_ligne(l);
        let meme = |a: &&mut Article| match (&g, &a.gencod, &r, &a.reference) {
            (Some(x), Some(y), _, _) => x == y,
            (_, _, Some(x), Some(y)) => x == y,
            (_, _, None, None) => d.is_some() && d == a.designation,
            _ => false,
        };
        match v.iter_mut().find(meme) {
            Some(a) => {
                a.qte += q;
                a.montant = a.montant.zip(m).map(|(x, y)| x + y);
            }
            None => v.push(Article {
                gencod: g,
                reference: r,
                designation: d,
                qte: q,
                montant: m,
                ligne: l,
            }),
        }
    }
    v
}

/// Même prix, ou prix de la facture net de la remise (`taux` %) : pas un changement de prix.
fn meme_prix(pf: Decimal, pb: Decimal, taux: Option<Decimal>) -> bool {
    let proche =
        |a: Decimal, b: Decimal| (a - b).abs() <= ECART_PRIX.max(b.abs() * ECART_PRIX_RELATIF);
    proche(pf, pb)
        || taux.is_some_and(|t| {
            let k = Decimal::ONE - t / Decimal::ONE_HUNDRED;
            proche(pf, pb * k) || proche(pf * k, pb)
        })
}

/// Écarts entre les lignes d'une facture et celles de ses BL : articles manquants ou en trop,
/// prix unitaires différents (hors remise de `remise_taux` %). Un article est retrouvé par son
/// gencod, sinon sa référence, sinon sa désignation (référence fournisseur d'un côté, pas de
/// l'autre) ; une ligne en colis compte colis × PCB unités. Vide
/// si l'un des deux côtés n'a pas de lignes avec quantité (rien à comparer).
pub fn comparer(facture: &[Ligne], bls: &[Ligne], remise_taux: Option<Decimal>) -> Vec<EcartLigne> {
    let (f, b) = (articles(facture), articles(bls));
    if f.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut pris = vec![false; b.len()];
    let mut ecarts = Vec::new();
    let mut ajouter = |fa: Option<&Article>, ba: Option<&Article>| {
        let (qf, qb) = (
            fa.map_or(Decimal::ZERO, |a| a.qte),
            ba.map_or(Decimal::ZERO, |a| a.qte),
        );
        let (pf, pb) = (fa.and_then(Article::prix), ba.and_then(Article::prix));
        let genre = if qf - qb > EPSILON_QTE {
            "manquant"
        } else if qb - qf > EPSILON_QTE {
            "en_trop"
        } else if let (Some(x), Some(y)) = (pf, pb)
            && !meme_prix(x, y, remise_taux)
        {
            "prix"
        } else {
            return;
        };
        // Part de l'écart : chaque côté à son prix, à défaut au prix de l'autre.
        let montant = match (pf.or(pb), pb.or(pf)) {
            (Some(x), Some(y)) => Some(centimes(qf * x - qb * y)),
            _ => None,
        };
        let l = fa.or(ba).map(|a| a.ligne);
        ecarts.push(EcartLigne {
            genre,
            reference: l.and_then(|l| l.reference.clone()),
            designation: l.and_then(|l| l.designation.clone()),
            qte_bl: qb,
            qte_facture: qf,
            prix_facture: pf.map(|p| montant::arrondi(p, montant::DEC_PRIX)),
            prix_bl: pb.map(|p| montant::arrondi(p, montant::DEC_PRIX)),
            montant_ht: montant,
        });
    };
    for fa in &f {
        let trouve = |cle: Cle| {
            (0..b.len())
                .find(|&i| !pris[i] && fa.cle(cle).is_some() && fa.cle(cle) == b[i].cle(cle))
        };
        match trouve(Cle::Gencod)
            .or_else(|| trouve(Cle::Reference))
            .or_else(|| trouve(Cle::Designation))
        {
            Some(i) => {
                pris[i] = true;
                ajouter(Some(fa), Some(&b[i]));
            }
            None => ajouter(Some(fa), None),
        }
    }
    for (i, ba) in b.iter().enumerate() {
        if !pris[i] {
            ajouter(None, Some(ba));
        }
    }
    ecarts
}

/// Somme des montants des lignes, si toutes en ont un.
fn somme_lignes(lignes: &[Ligne]) -> Option<Decimal> {
    if lignes.is_empty() {
        return None;
    }
    lignes.iter().map(|l| l.montant_ht).sum()
}

/// Montant HT d'un BL : son total, sinon la somme de ses lignes.
pub fn montant_bl(lignes: &[Ligne], total_ht: Option<Decimal>) -> Option<Decimal> {
    total_ht.or_else(|| somme_lignes(lignes))
}

/// Montants annexes de la facture absents des BL : les annexes (éco-participation, port) moins
/// les éco-participations déjà comprises dans le montant des BL (HT calculé depuis les lignes,
/// voir `actualiser_ecarts`), jamais négatif.
pub fn annexes_hors_bl(annexes: Option<Decimal>, eco_bl: Option<Decimal>) -> Decimal {
    let a = annexes.unwrap_or_default() - eco_bl.unwrap_or_default().max(Decimal::ZERO);
    if a > DEMI_CENTIME {
        centimes(a)
    } else {
        Decimal::ZERO
    }
}

/// Écart expliqué par la facture elle-même : sa remise (absente des BL valorisés avant remise)
/// et ses montants annexes absents des BL (`annexes_hors_bl`). Vrai quand, une fois ces
/// montants retirés, l'écart tombe sous le seuil, que les BL soient avant ou après remise.
pub fn ecart_explique(
    ecart: Decimal,
    remise: Option<Decimal>,
    annexes: Option<Decimal>,
    eco_bl: Option<Decimal>,
) -> bool {
    let (r, a) = (remise.unwrap_or_default(), annexes_hors_bl(annexes, eco_bl));
    if r <= Decimal::ZERO && a <= Decimal::ZERO {
        return false;
    }
    (ecart + r - a).abs() <= SEUIL_ECART || (ecart - a).abs() <= SEUIL_ECART
}

/// HT de la facture moins la somme des BL, si tous les montants sont connus.
pub fn ecart_montant(facture_ht: Option<Decimal>, bls: &[Option<Decimal>]) -> Option<Decimal> {
    if bls.is_empty() {
        return None;
    }
    let total: Option<Decimal> = bls.iter().copied().sum();
    Some(centimes(facture_ht? - total?))
}

/// Contrôle d'un BL (non bloquant) : la somme des lignes doit faire le total HT, quand les
/// deux existent.
pub fn controle_bl(lignes: &[Ligne], total_ht: Option<Decimal>) -> Vec<Value> {
    match (somme_lignes(lignes), total_ht) {
        (Some(s), Some(t)) if (s - t).abs() > SEUIL_ECART => vec![json!({
            "code": "lignes",
            "message": format!(
                "la somme des lignes ({} €) ne fait pas le total HT ({} €)",
                montant::euros(s),
                montant::euros(t)
            ),
        })],
        _ => Vec::new(),
    }
}

/// Contrôle d'un BL lu en partie seulement (`extraction::LIGNES_TRONQUEES`), à la place de la
/// somme des lignes.
pub fn controle_lignes_tronquees() -> Value {
    json!({
        "code": "lignes_tronquees",
        "message": "BL trop long pour être lu en entier : des lignes articles manquent \
                    (totaux non calculés, pas de comparaison avec la facture, export Phénix \
                    incomplet)",
    })
}

/// Lignes de plusieurs documents.
pub async fn lignes(c: &mut PgConnection, ids: &[i64]) -> sqlx::Result<HashMap<i64, Vec<Ligne>>> {
    let r = sqlx::query!(
        "select document_id, reference, designation, quantite, unite,
                prix_unitaire_ht as prix, montant_ht as montant, gencod, colis, pcb,
                deee_ht, ecomob_ht
         from ligne_document where document_id = any($1) order by document_id, rang",
        ids
    )
    .fetch_all(&mut *c)
    .await?;
    let mut m: HashMap<i64, Vec<Ligne>> = HashMap::new();
    for l in r {
        m.entry(l.document_id).or_default().push(Ligne {
            reference: l.reference,
            designation: l.designation,
            quantite: l.quantite,
            unite: l.unite,
            prix_unitaire_ht: l.prix,
            montant_ht: l.montant,
            gencod: l.gencod,
            colis: l.colis,
            pcb: l.pcb,
            deee_ht: l.deee_ht,
            ecomob_ht: l.ecomob_ht,
            ..Default::default()
        });
    }
    Ok(m)
}

/// Remplace les lignes d'un document.
pub async fn ecrire_lignes(
    c: &mut PgConnection,
    document_id: i64,
    lignes: &[Ligne],
) -> sqlx::Result<()> {
    sqlx::query!(
        "delete from ligne_document where document_id = $1",
        document_id
    )
    .execute(&mut *c)
    .await?;
    if lignes.is_empty() {
        return Ok(());
    }
    let rangs: Vec<i32> = (0..lignes.len() as i32).collect();
    let refs: Vec<Option<String>> = lignes.iter().map(|l| l.reference.clone()).collect();
    let des: Vec<Option<String>> = lignes.iter().map(|l| l.designation.clone()).collect();
    let qte: Vec<Option<Decimal>> = lignes.iter().map(|l| l.quantite).collect();
    let unites: Vec<Option<String>> = lignes.iter().map(|l| l.unite.clone()).collect();
    let prix: Vec<Option<Decimal>> = lignes.iter().map(|l| l.prix_unitaire_ht).collect();
    let montants: Vec<Option<Decimal>> = lignes.iter().map(|l| l.montant_ht).collect();
    let gencods: Vec<Option<String>> = lignes
        .iter()
        .map(|l| {
            l.gencod
                .as_deref()
                .map(|g| g.split_whitespace().collect::<String>())
                .filter(|g| !g.is_empty())
        })
        .collect();
    let nombres = |f: fn(&Ligne) -> Option<Decimal>| lignes.iter().map(f).collect::<Vec<_>>();
    let (colis, pcb, remises, tva) = (
        nombres(|l| l.colis),
        nombres(|l| l.pcb),
        nombres(|l| l.remise_taux),
        nombres(|l| l.taux_tva),
    );
    let (deee, ecomob, pvc) = (
        nombres(|l| l.deee_ht),
        nombres(|l| l.ecomob_ht),
        nombres(|l| l.pv_conseille),
    );
    let ajustements: Vec<serde_json::Value> = lignes
        .iter()
        .map(|l| serde_json::to_value(&l.ajustements).unwrap_or_else(|_| serde_json::json!([])))
        .collect();
    let enfants: Vec<serde_json::Value> = lignes
        .iter()
        .map(|l| serde_json::to_value(&l.enfants).unwrap_or_else(|_| serde_json::json!([])))
        .collect();
    sqlx::query!(
        r#"insert into ligne_document (document_id, rang, reference, designation, quantite, unite,
                                       prix_unitaire_ht, montant_ht, gencod, colis, pcb,
                                       remise_taux, taux_tva, deee_ht, ecomob_ht, pv_conseille,
                                       ajustements, enfants)
           select $1, r, re, de, q::numeric(14, 3), u, p::numeric(14, 4), m::numeric(14, 2), g,
                  c::numeric(14, 3), pc::numeric(14, 3), rt::numeric(8, 4), tv::numeric(6, 3),
                  dh::numeric(14, 4), eh::numeric(14, 4), pv::numeric(14, 4), aj, en
           from unnest($2::int[], $3::text[], $4::text[], $5::numeric[], $6::text[], $7::numeric[],
                       $8::numeric[], $9::text[], $10::numeric[], $11::numeric[], $12::numeric[],
                       $13::numeric[], $14::numeric[], $15::numeric[], $16::numeric[],
                       $17::jsonb[], $18::jsonb[])
                as t(r, re, de, q, u, p, m, g, c, pc, rt, tv, dh, eh, pv, aj, en)"#,
        document_id,
        &rangs,
        &refs as &[Option<String>],
        &des as &[Option<String>],
        &qte as &[Option<Decimal>],
        &unites as &[Option<String>],
        &prix as &[Option<Decimal>],
        &montants as &[Option<Decimal>],
        &gencods as &[Option<String>],
        &colis as &[Option<Decimal>],
        &pcb as &[Option<Decimal>],
        &remises as &[Option<Decimal>],
        &tva as &[Option<Decimal>],
        &deee as &[Option<Decimal>],
        &ecomob as &[Option<Decimal>],
        &pvc as &[Option<Decimal>],
        &ajustements,
        &enfants
    )
    .execute(&mut *c)
    .await?;
    Ok(())
}

/// Recalcule les écarts de tous les liens d'une facture, et les éco-participations comprises
/// dans le montant des BL (`eco_bl`) : celles des BL dont le HT a été calculé depuis les lignes
/// (`extraction::completer_montants_bl` les y ajoute), que la facture compte aussi dans ses
/// annexes.
pub async fn actualiser_ecarts(c: &mut PgConnection, facture_id: i64) -> sqlx::Result<()> {
    eco_des_bl_selon_facture(c, facture_id).await?;
    let bls = sqlx::query!(
        r#"select b.id, b.montant_ht as ht,
                  coalesce(b.confiance->'montants_calcules' ? 'ht', false) as "ht_calcule!",
                  coalesce((b.confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from rapprochement r
           join document b on b.id = r.bl_id
           where r.facture_id = $1 and not r.rejete order by b.id"#,
        facture_id
    )
    .fetch_all(&mut *c)
    .await?;
    if bls.is_empty() {
        return Ok(());
    }
    let f = sqlx::query!(
        r#"select montant_ht as ht, remise_taux as taux,
                  coalesce((confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
           from document where id = $1"#,
        facture_id
    )
    .fetch_one(&mut *c)
    .await?;
    let ht_facture = f.ht;
    let mut ids: Vec<i64> = bls.iter().map(|b| b.id).collect();
    ids.push(facture_id);
    let mut l = lignes(c, &ids).await?;
    let lf = l.remove(&facture_id).unwrap_or_default();
    let mut lb: Vec<Ligne> = Vec::new();
    let mut montants = Vec::new();
    let mut eco = Decimal::ZERO;
    for b in &bls {
        let lignes_bl = l.remove(&b.id).unwrap_or_default();
        // Lignes incomplètes : leur somme n'est pas le montant du BL.
        montants.push(montant_bl(if b.tronque { &[] } else { &lignes_bl }, b.ht));
        if b.ht_calcule && b.ht.is_some() {
            eco += eco_lignes(&lignes_bl);
        }
        lb.extend(lignes_bl);
    }
    let eco_bl = (eco > DEMI_CENTIME).then(|| centimes(eco));
    let ecart = ecart_montant(ht_facture, &montants);
    // Des lignes manquent d'un côté : les comparer fabriquerait des articles « en trop » ou
    // « manquants ».
    let tronque = f.tronque || bls.iter().any(|b| b.tronque);
    let ecarts = if tronque {
        json!([])
    } else {
        json!(comparer(&lf, &lb, f.taux))
    };
    sqlx::query!(
        "update rapprochement set ecart_montant = $2::numeric(14, 2), ecarts = $3,
                eco_bl = $4::numeric(14, 2)
         where facture_id = $1 and not rejete",
        facture_id,
        ecart,
        ecarts,
        eco_bl
    )
    .execute(&mut *c)
    .await?;
    Ok(())
}

/// Clé d'article commune à une ligne de facture et une ligne de BL : gencod, sinon référence.
fn cles_eco(l: &Ligne) -> [Option<String>; 2] {
    [cle_gencod(l), non_vide(&l.reference)]
}

/// Éco-participation d'une ligne (DEEE + éco-mobilier) par unité.
fn eco_unite(l: &Ligne) -> Decimal {
    l.deee_ht.unwrap_or_default() + l.ecomob_ht.unwrap_or_default()
}

/// Lignes du BL dont l'éco-participation est celle de la ligne entière, pas de l'unité : la
/// facture donne, pour le même article, une éco par unité qui, fois la quantité, fait l'éco du
/// BL (METALTEX : « Eco Mobilier HT » 0,48 pour 12 crochets au BL, 0,04 l'unité à la facture).
/// Rend leurs index.
pub fn eco_bl_par_ligne(facture: &[Ligne], bl: &[Ligne]) -> Vec<usize> {
    let proche = |a: Decimal, b: Decimal| (a - b).abs() <= dec!(0.005);
    bl.iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let (e, q) = (eco_unite(b), b.quantite?);
            if e <= Decimal::ZERO || q <= Decimal::ONE {
                return None;
            }
            let kb = cles_eco(b);
            let f = facture.iter().find(|f| {
                cles_eco(f)
                    .iter()
                    .zip(&kb)
                    .any(|(x, y)| x.is_some() && x == y)
            })?;
            let ef = eco_unite(f);
            (ef > Decimal::ZERO && proche(ef * q, e) && !proche(ef, e)).then_some(i)
        })
        .collect()
}

/// BL aux totaux calculés liés à la facture : une éco-participation donnée pour la ligne
/// entière (`eco_bl_par_ligne`) est ramenée à l'unité (trace `eco_par_ligne`), le HT, la TVA et
/// le TTC calculés du BL perdent le surplus qu'elle y ajoutait.
async fn eco_des_bl_selon_facture(c: &mut PgConnection, facture_id: i64) -> sqlx::Result<()> {
    let bls: Vec<i64> = sqlx::query_scalar(
        "select b.id from rapprochement r join document b on b.id = r.bl_id
         where r.facture_id = $1 and not r.rejete and b.montant_ht is not null
           and coalesce(b.confiance->'montants_calcules' ? 'ht', false)",
    )
    .bind(facture_id)
    .fetch_all(&mut *c)
    .await?;
    if bls.is_empty() {
        return Ok(());
    }
    let lf = lignes(c, &[facture_id])
        .await?
        .remove(&facture_id)
        .unwrap_or_default();
    if lf.iter().all(|l| eco_unite(l) <= Decimal::ZERO) {
        return Ok(());
    }
    for bl in bls {
        let rangs: Vec<(i64, Option<Decimal>, Option<Decimal>)> = sqlx::query_as(
            "select id, quantite, taux_tva from ligne_document
             where document_id = $1 order by rang",
        )
        .bind(bl)
        .fetch_all(&mut *c)
        .await?;
        let lb = lignes(c, &[bl]).await?.remove(&bl).unwrap_or_default();
        if lb.len() != rangs.len() {
            continue;
        }
        let (mut moins_ht, mut moins_tva) = (Decimal::ZERO, Decimal::ZERO);
        for i in eco_bl_par_ligne(&lf, &lb) {
            let (id, Some(q), taux) = rangs[i] else {
                continue;
            };
            let surplus = eco_unite(&lb[i]) * (q - Decimal::ONE);
            moins_ht += surplus;
            moins_tva += surplus * taux.unwrap_or(crate::lecture::extraction::TVA_PAR_DEFAUT)
                / Decimal::ONE_HUNDRED;
            sqlx::query(
                r#"update ligne_document
                      set deee_ht = round(deee_ht / quantite, 4),
                          ecomob_ht = round(ecomob_ht / quantite, 4),
                          ajustements = ajustements
                              || case when coalesce(deee_ht, 0) <> 0 then jsonb_build_array(
                                     jsonb_build_object('regle', $2::text, 'champ', 'deee_ht',
                                         'avant', trim_scale(deee_ht)::text,
                                         'apres', trim_scale(round(deee_ht / quantite, 4))::text))
                                 else '[]'::jsonb end
                              || case when coalesce(ecomob_ht, 0) <> 0 then jsonb_build_array(
                                     jsonb_build_object('regle', $2::text, 'champ', 'ecomob_ht',
                                         'avant', trim_scale(ecomob_ht)::text,
                                         'apres', trim_scale(round(ecomob_ht / quantite, 4))::text))
                                 else '[]'::jsonb end
                    where id = $1 and quantite > 0"#,
            )
            .bind(id)
            .bind(crate::lecture::extraction::regle::ECO_PAR_LIGNE)
            .execute(&mut *c)
            .await?;
        }
        if moins_ht > Decimal::ZERO {
            sqlx::query(
                "update document
                    set montant_ht = montant_ht - $2::numeric(14, 2),
                        montant_tva = case when confiance->'montants_calcules' ? 'tva'
                                           then montant_tva - $3::numeric(14, 2)
                                           else montant_tva end,
                        montant_ttc = case when confiance->'montants_calcules' ? 'ttc'
                                           then montant_ttc - $2::numeric(14, 2)
                                                - $3::numeric(14, 2)
                                           else montant_ttc end
                  where id = $1",
            )
            .bind(bl)
            .bind(centimes(moins_ht))
            .bind(centimes(moins_tva))
            .execute(&mut *c)
            .await?;
        }
    }
    Ok(())
}

/// Recalcule les liens automatiques d'un document (facture ou BL), et les écarts des factures
/// concernées. Sans effet visible sur un document qui n'est ni une facture ni un BL lus.
pub async fn recalculer(pool: &PgPool, document_id: i64) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let Some(d) = sqlx::query!(
        r#"select etat, type, fournisseur_id, societe_id, mail_id, numero, numero_commande, numeros_bl,
                rapprochement_ignore, montant_ht as ht, left(texte, $2) as texte,
                coalesce(confiance->'montants_calcules' ? 'ht', false) as "ht_calcule!",
                coalesce((confiance->>'lignes_tronquees')::boolean, false) as "tronque!"
         from document where id = $1"#,
        document_id,
        TEXTE_CITATION
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(());
    };
    if let Some(f) = d.fournisseur_id {
        sqlx::query("select pg_advisory_xact_lock($1, ($2::bigint % 2147483647)::int)")
            .bind(VERROU)
            .bind(f)
            .execute(&mut *tx)
            .await?;
    }
    // Factures dont les écarts changent : celles liées au document avant le calcul.
    let mut factures: Vec<i64> = sqlx::query_scalar!(
        "select distinct facture_id from rapprochement where facture_id = $1 or bl_id = $1",
        document_id
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query!(
        "delete from rapprochement
         where (facture_id = $1 or bl_id = $1) and methode <> 'manuel' and not rejete",
        document_id
    )
    .execute(&mut *tx)
    .await?;
    let lu = d.etat == "lu" && !d.rapprochement_ignore;
    let type_doc = d.r#type.as_deref().unwrap_or("");
    if type_doc == "bl" && d.etat == "lu" {
        let l = lignes(&mut tx, &[document_id]).await?;
        // HT calculé depuis les lignes (éco-participations comprises) : rien à contrôler.
        let total = d.ht.filter(|_| !d.ht_calcule);
        let c = if d.tronque {
            vec![controle_lignes_tronquees()]
        } else {
            controle_bl(l.get(&document_id).map_or(&[][..], |v| v), total)
        };
        sqlx::query!(
            "update document set controles = $2 where id = $1",
            document_id,
            json!(c)
        )
        .execute(&mut *tx)
        .await?;
    }
    if let (true, Some(fournisseur)) = (lu, d.fournisseur_id) {
        match type_doc {
            "facture" => {
                let f = FactureRef {
                    numero: d.numero.clone(),
                    numero_commande: d.numero_commande.clone(),
                    numeros_bl: d.numeros_bl.clone(),
                };
                let bls = sqlx::query!(
                    "select b.id, b.numero, b.numero_commande, left(b.texte, $4) as texte
                     from document b
                     where b.type = 'bl' and b.etat = 'lu' and not b.rapprochement_ignore
                       and b.fournisseur_id = $2 and b.id <> $1
                       and (b.societe_id is null or $3::bigint is null or b.societe_id = $3)
                       and exists (select 1 from mail_boite_vue m1
                                   join boite_mail b1 on b1.id = m1.boite_id
                                   join mail_boite_vue m2 on m2.mail_id = b.mail_id
                                   join boite_mail b2 on b2.id = m2.boite_id
                                   where m1.mail_id = $5 and b2.societe_id = b1.societe_id)
                       and not exists (select 1 from rapprochement r where r.bl_id = b.id
                                       and (r.facture_id = $1 or not r.rejete))
                     order by b.id",
                    document_id,
                    fournisseur,
                    d.societe_id,
                    TEXTE_CITATION,
                    d.mail_id
                )
                .fetch_all(&mut *tx)
                .await?;
                // Un BL reçu deux fois (même n°) ne se lie qu'une fois : l'autre exemplaire
                // compterait double dans la somme des BL.
                let mut lies = numeros_bl_lies(&mut tx, fournisseur).await?;
                for b in bls {
                    let cle = b.numero.as_deref().and_then(cle_bl);
                    if cle.as_ref().is_some_and(|c| lies.contains(c)) {
                        continue;
                    }
                    let bl = BlRef {
                        numero: b.numero,
                        numero_commande: b.numero_commande,
                        texte: b.texte,
                    };
                    if let Some(m) = correspondance(&f, &bl) {
                        inserer(&mut tx, document_id, b.id, m).await?;
                        lies.extend(cle);
                    }
                }
                factures.push(document_id);
            }
            "bl" => {
                let deja = sqlx::query_scalar!(
                    r#"select exists (select 1 from rapprochement where bl_id = $1 and not rejete) as "ok!""#,
                    document_id
                )
                .fetch_one(&mut *tx)
                .await?;
                // Un autre exemplaire de ce BL (même n°) déjà lié : celui-ci ne se lie pas.
                let equivalent_lie = match d.numero.as_deref().and_then(cle_bl) {
                    Some(c) => numeros_bl_lies(&mut tx, fournisseur).await?.contains(&c),
                    None => false,
                };
                if !deja && !equivalent_lie {
                    let bl = BlRef {
                        numero: d.numero.clone(),
                        numero_commande: d.numero_commande.clone(),
                        texte: d.texte.clone(),
                    };
                    let candidates = sqlx::query!(
                        "select f.id, f.numero, f.numero_commande, f.numeros_bl from document f
                         where f.type = 'facture' and f.etat = 'lu' and not f.rapprochement_ignore
                           and f.fournisseur_id = $2 and f.id <> $1
                           and (f.societe_id is null or $3::bigint is null or f.societe_id = $3)
                           and exists (select 1 from mail_boite_vue m1
                                       join boite_mail b1 on b1.id = m1.boite_id
                                       join mail_boite_vue m2 on m2.mail_id = f.mail_id
                                       join boite_mail b2 on b2.id = m2.boite_id
                                       where m1.mail_id = $4 and b2.societe_id = b1.societe_id)
                           and not exists (select 1 from rapprochement r
                                           where r.facture_id = f.id and r.bl_id = $1)
                         order by f.id desc",
                        document_id,
                        fournisseur,
                        d.societe_id,
                        d.mail_id
                    )
                    .fetch_all(&mut *tx)
                    .await?;
                    let meilleure = candidates
                        .into_iter()
                        .filter_map(|f| {
                            let fr = FactureRef {
                                numero: f.numero,
                                numero_commande: f.numero_commande,
                                numeros_bl: f.numeros_bl,
                            };
                            correspondance(&fr, &bl).map(|m| (m, f.id))
                        })
                        // La méthode la plus sûre, puis la facture la plus récente.
                        .min_by_key(|(m, id)| (*m, std::cmp::Reverse(*id)));
                    if let Some((m, f)) = meilleure {
                        inserer(&mut tx, f, document_id, m).await?;
                        factures.push(f);
                    }
                }
            }
            _ => {}
        }
    }
    factures.sort_unstable();
    factures.dedup();
    for f in factures {
        actualiser_ecarts(&mut tx, f).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Au démarrage du worker : les factures pas encore contrôlées qui citent des n° de BL sont
/// rapprochées de nouveau (n° « BL.261200737 » reconnu pour « 261200737 » depuis la 0.7.1).
/// Rend le nombre de factures revues.
pub async fn relier_bl_cites(pool: &PgPool) -> anyhow::Result<usize> {
    let ids = sqlx::query_scalar!(
        "select id from document
         where type = 'facture' and etat = 'lu' and not rapprochement_ignore
           and cardinality(numeros_bl) > 0 and verifie_le is null
           and coalesce(statut_depot, '') not in ('en_envoi', 'depose')
         order by id"
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        recalculer(pool, *id).await?;
    }
    Ok(ids.len())
}

/// Factures lues qui n'ont aucun BL lié : rapprochées de nouveau (rattrapage du démarrage,
/// après une règle de liaison élargie ou des doubles de BL rangés). Une facture sans lien n'a
/// rien à perdre à être recalculée, même validée. Rend le nombre de factures liées.
pub async fn relier_factures_sans_bl(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.type = 'facture' and d.etat = 'lu' and not d.rapprochement_ignore
           and d.fournisseur_id is not null
           and not exists (select 1 from rapprochement r where r.facture_id = d.id)
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    let mut liees = 0;
    for id in &ids {
        recalculer(pool, *id).await?;
        let lie: bool = sqlx::query_scalar(
            "select exists (select 1 from rapprochement where facture_id = $1 and not rejete)",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        liees += lie as usize;
    }
    Ok(liees)
}

/// Clés (`cle_bl`) des n° des BL de ce fournisseur déjà liés à une facture.
pub async fn numeros_bl_lies(
    c: &mut PgConnection,
    fournisseur_id: i64,
) -> sqlx::Result<std::collections::HashSet<String>> {
    let numeros = sqlx::query_scalar!(
        r#"select distinct b.numero as "numero!" from rapprochement r
           join document b on b.id = r.bl_id
           where not r.rejete and b.fournisseur_id = $1 and b.numero is not null"#,
        fournisseur_id
    )
    .fetch_all(&mut *c)
    .await?;
    Ok(numeros.iter().filter_map(|n| cle_bl(n)).collect())
}

async fn inserer(c: &mut PgConnection, facture: i64, bl: i64, m: Methode) -> sqlx::Result<()> {
    sqlx::query!(
        "insert into rapprochement (facture_id, bl_id, methode) values ($1, $2, $3)
         on conflict (facture_id, bl_id) do nothing",
        facture,
        bl,
        m.code()
    )
    .execute(&mut *c)
    .await?;
    Ok(())
}

/// Recalcule tous les documents d'un fournisseur (après une fusion de fiches, par exemple) :
/// les factures d'abord, puis les BL restés seuls.
pub async fn recalculer_fournisseur(pool: &PgPool, fournisseur_id: i64) -> anyhow::Result<usize> {
    let ids = sqlx::query_scalar!(
        "select id from document where fournisseur_id = $1 and etat = 'lu' and type in ('facture', 'bl')
         order by (type = 'bl'), id",
        fournisseur_id
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        recalculer(pool, *id).await?;
    }
    Ok(ids.len())
}

/// Les deux documents sont arrivés dans une boîte d'une même société : une facture et un BL de
/// sociétés différentes ne se rapprochent jamais (les mails d'une boîte sont ceux de sa société).
pub async fn meme_societe<'e>(db: impl sqlx::PgExecutor<'e>, a: i64, b: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from document da, document db, mail_boite_vue m1, boite_mail b1,
                                 mail_boite_vue m2, boite_mail b2
                          where da.id = $1 and db.id = $2 and m1.mail_id = da.mail_id
                            and b1.id = m1.boite_id and m2.mail_id = db.mail_id
                            and b2.id = m2.boite_id and b2.societe_id = b1.societe_id) as "ok!""#,
        a,
        b
    )
    .fetch_one(db)
    .await
}

/// Au démarrage (une fois) : les liens automatiques posés entre documents de sociétés
/// différentes, avant que la société des boîtes ne compte, sont recalculés. Rend le nombre de
/// factures revues.
pub async fn separer_societes(pool: &PgPool) -> anyhow::Result<usize> {
    const CLE: &str = "rapprochement_societes";
    if crate::parametre::lire(pool, CLE).await?.is_some() {
        return Ok(0);
    }
    let liens = sqlx::query!(
        r#"select r.facture_id, r.bl_id from rapprochement r
           join document f on f.id = r.facture_id
           join document b on b.id = r.bl_id
           where r.methode <> 'manuel' and not r.rejete
             and not exists (select 1 from mail_boite_vue m1
                             join boite_mail b1 on b1.id = m1.boite_id
                             join mail_boite_vue m2 on m2.mail_id = b.mail_id
                             join boite_mail b2 on b2.id = m2.boite_id
                             where m1.mail_id = f.mail_id and b2.societe_id = b1.societe_id)"#
    )
    .fetch_all(pool)
    .await?;
    let mut factures: Vec<i64> = liens.iter().map(|l| l.facture_id).collect();
    let mut bls: Vec<i64> = liens.iter().map(|l| l.bl_id).collect();
    factures.sort_unstable();
    factures.dedup();
    bls.sort_unstable();
    bls.dedup();
    // Les factures d'abord (leurs liens faux disparaissent), puis les BL libérés retrouvent la
    // facture de leur société.
    for id in factures.iter().chain(&bls) {
        recalculer(pool, *id).await?;
    }
    crate::parametre::ecrire(pool, CLE, &serde_json::json!(1)).await?;
    Ok(factures.len())
}

/// Erreurs de rapprochement manuel.
#[derive(Debug, thiserror::Error)]
pub enum ErreurLien {
    #[error("le premier document doit être une facture et le second un BL, lus tous les deux")]
    Types,
    #[error("lien introuvable")]
    Absent,
    #[error("la facture et le BL ne sont pas arrivés dans les boîtes de la même société")]
    Societe,
    #[error(transparent)]
    Base(#[from] sqlx::Error),
}

/// Lien posé par un humain entre une facture et un BL. Un lien automatique du BL vers une
/// autre facture est défait (et ne sera pas recréé).
pub async fn lier(
    pool: &PgPool,
    facture_id: i64,
    bl_id: i64,
    auteur_id: i64,
) -> Result<Vec<i64>, ErreurLien> {
    let mut tx = pool.begin().await?;
    let ok = sqlx::query_scalar!(
        r#"select (select type = 'facture' and etat = 'lu' from document where id = $1)
              and (select type = 'bl' and etat = 'lu' from document where id = $2) as "ok""#,
        facture_id,
        bl_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if ok != Some(true) {
        return Err(ErreurLien::Types);
    }
    if !meme_societe(&mut *tx, facture_id, bl_id).await? {
        return Err(ErreurLien::Societe);
    }
    let autres: Vec<i64> = sqlx::query_scalar!(
        "update rapprochement set rejete = true
         where bl_id = $1 and facture_id <> $2 and methode <> 'manuel' and not rejete
         returning facture_id",
        bl_id,
        facture_id
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query!(
        "insert into rapprochement (facture_id, bl_id, methode, auteur_id) values ($1, $2, 'manuel', $3)
         on conflict (facture_id, bl_id) do update
           set methode = 'manuel', rejete = false, auteur_id = $3, cree_le = now()",
        facture_id,
        bl_id,
        auteur_id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update document set rapprochement_ignore = false where id in ($1, $2)",
        facture_id,
        bl_id
    )
    .execute(&mut *tx)
    .await?;
    for f in autres.iter().chain(std::iter::once(&facture_id)) {
        actualiser_ecarts(&mut tx, *f).await?;
    }
    tx.commit().await?;
    Ok(autres)
}

/// Défait un lien : supprimé s'il était manuel, marqué rejeté s'il était automatique. Rend
/// (facture, BL).
pub async fn delier(pool: &PgPool, id: i64) -> Result<(i64, i64), ErreurLien> {
    let mut tx = pool.begin().await?;
    let Some(r) = sqlx::query!(
        "select facture_id, bl_id, methode from rapprochement where id = $1 and not rejete for update",
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Err(ErreurLien::Absent);
    };
    if r.methode == "manuel" {
        sqlx::query!("delete from rapprochement where id = $1", id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query!(
            "update rapprochement set rejete = true, ecart_montant = null, ecarts = '[]' where id = $1",
            id
        )
        .execute(&mut *tx)
        .await?;
    }
    actualiser_ecarts(&mut tx, r.facture_id).await?;
    tx.commit().await?;
    Ok((r.facture_id, r.bl_id))
}

/// « Pas de correspondance attendue » : le document sort du rapprochement automatique (ses
/// liens automatiques sont retirés), ou y revient.
pub async fn ignorer(pool: &PgPool, document_id: i64, ignore: bool) -> anyhow::Result<()> {
    sqlx::query!(
        "update document set rapprochement_ignore = $2 where id = $1",
        document_id,
        ignore
    )
    .execute(pool)
    .await?;
    recalculer(pool, document_id).await
}

/// Complète en base les montants absents des lignes d'un document
/// (`extraction::completer_montants_lignes`, sur son HT, sa remise et ses annexes) ; une ligne
/// corrigée à la main n'est jamais touchée. Rend le nombre de lignes complétées.
pub async fn completer_montants_lignes(
    c: &mut PgConnection,
    document_id: i64,
) -> sqlx::Result<usize> {
    type Totaux = (
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
    );
    let Some((ht, remise_ht, remise_taux, annexes_ht)) = sqlx::query_as::<_, Totaux>(
        "select montant_ht, remise_ht, remise_taux, annexes_ht from document where id = $1",
    )
    .bind(document_id)
    .fetch_optional(&mut *c)
    .await?
    else {
        return Ok(0);
    };
    type Rang = (
        i64,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
        bool,
    );
    let rangs: Vec<Rang> = sqlx::query_as(
        "select id, quantite, prix_unitaire_ht, montant_ht, colis, pcb, remise_taux, deee_ht,
                ecomob_ht, corrigee_le is not null
         from ligne_document where document_id = $1 order by rang",
    )
    .bind(document_id)
    .fetch_all(&mut *c)
    .await?;
    let mut lignes: Vec<Ligne> = rangs
        .iter()
        .map(|r| Ligne {
            quantite: r.1,
            prix_unitaire_ht: r.2,
            // Une ligne corrigée à la main garde ce qui y a été saisi : prise comme chiffrée.
            montant_ht: if r.9 {
                r.3.or(Some(Decimal::ZERO))
            } else {
                r.3
            },
            colis: r.4,
            pcb: r.5,
            remise_taux: r.6,
            deee_ht: r.7,
            ecomob_ht: r.8,
            ..Default::default()
        })
        .collect();
    let n = crate::lecture::extraction::completer_montants_lignes(
        &mut lignes,
        ht,
        remise_ht,
        remise_taux,
        annexes_ht,
    );
    if n == 0 {
        return Ok(0);
    }
    for (r, l) in rangs.iter().zip(&lignes) {
        if r.3.is_none() && !r.9 && l.montant_ht.is_some() {
            sqlx::query(
                "update ligne_document set montant_ht = $2, ajustements = ajustements || $3
                 where id = $1",
            )
            .bind(r.0)
            .bind(l.montant_ht)
            .bind(serde_json::to_value(&l.ajustements).unwrap_or_else(|_| serde_json::json!([])))
            .execute(&mut *c)
            .await?;
        }
    }
    Ok(n)
}
