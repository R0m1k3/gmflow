//! Contrôle de la trame BO Phénix avant son téléchargement (`docs/export-phenix.md`, section
//! « Contrôle de la trame »). Deux contrôles :
//!
//! - **arithmétique**, gratuit et immédiat ([`arithmetique`]) : Σ quantité × prix d'achat de la
//!   trame comparé au HT de la pièce (remise, annexes, éco-participations comprises), quantité ×
//!   prix lus = montant de chaque ligne, un nombre de rangées égal au nombre d'articles. Un total
//!   qui ne tombe pas juste est un écart **grave** ;
//! - **relecture par Claude** (worker, `controle_trame` du worker) : le texte de la pièce et la
//!   trame, comparés ligne à ligne. Son résultat est gardé dans `controle_trame` avec
//!   l'[`empreinte`] de la trame contrôlée : une trame modifiée depuis est à contrôler de nouveau.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

use crate::controles;
use crate::export_phenix::{COLONNES_TRAME, Cellule, Export, LigneBl, Rangee, prix_achat, unites};
use crate::lots;
use crate::montant::{self, Decimal, dec};
use rust_decimal::prelude::ToPrimitive;

const ZERO: Decimal = Decimal::ZERO;
/// Écart toléré sur un montant de ligne : quelques centimes ou 0,5 %.
const TOLERANCE_LIGNE: Decimal = dec!(0.02);
const TOLERANCE_LIGNE_RELATIVE: Decimal = dec!(0.005);
/// Écarts de ligne listés au plus (au-delà, le total dit le reste).
const ECARTS_MAX: usize = 40;
/// Écart de total (part du HT) au-delà duquel la trame est dite fausse.
const ECART_GRAVE: Decimal = dec!(0.015);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "GraviteEcart"))]
pub enum Gravite {
    /// La trame est fausse (total, quantité, prix, article manquant) : confirmation pour la
    /// télécharger.
    Grave,
    /// Un doute ou un détail à regarder.
    ARegarder,
}

/// Un écart entre la trame et la pièce.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, rename = "EcartTrame"))]
pub struct Ecart {
    pub gravite: Gravite,
    /// N° de rangée de la trame (colonne « NUMERO LIGNE »), si l'écart en concerne une.
    #[serde(default)]
    pub rangee: Option<i64>,
    #[serde(default)]
    pub article: Option<String>,
    /// Colonne de la trame en cause (« PrixAchat », « Qté à commander »…).
    #[serde(default)]
    pub colonne: Option<String>,
    #[serde(default)]
    pub valeur_trame: Option<String>,
    /// Valeur imprimée sur la pièce, en face de celle de la trame.
    #[serde(default)]
    pub valeur_imprimee: Option<String>,
    /// Explication ou preuve (citation de la pièce).
    #[serde(default)]
    pub message: String,
}

/// Totaux de la pièce (ou de ses BL) auxquels la trame est comparée.
#[derive(Debug, Clone, Default)]
pub struct Totaux {
    pub ht: Option<Decimal>,
    pub remise_ht: Option<Decimal>,
    pub remise_taux: Option<Decimal>,
    pub annexes_ht: Option<Decimal>,
    /// Pièce lue en partie : pas de contrôle du total.
    pub tronque: bool,
}

/// Résultat du contrôle arithmétique.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ControleArithmetique")
)]
pub struct Arithmetique {
    /// Le total de la trame a été comparé à celui de la pièce.
    pub total_controle: bool,
    /// Σ quantité × prix d'achat (+ éco-participations) de la trame.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_trame: Option<Decimal>,
    /// HT de la pièce auquel il est comparé.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_pieces: Option<Decimal>,
    /// Le total de la trame ne fait ni le HT de la pièce ni la somme de ses lignes.
    pub total_ecart: bool,
    /// Pourquoi le total n'a pas été contrôlé (BL sans prix, HT non lu…).
    pub note: Option<String>,
    pub rangees: usize,
    pub ecarts: Vec<Ecart>,
}

impl Arithmetique {
    pub fn grave(&self) -> bool {
        self.ecarts.iter().any(|e| e.gravite == Gravite::Grave)
    }
}

fn cellule<'a>(r: &'a Rangee, col: &str) -> Option<&'a Cellule> {
    r.iter().find(|(c, _)| *c == col).map(|(_, v)| v)
}

fn nombre(r: &Rangee, col: &str) -> Option<Decimal> {
    match cellule(r, col)? {
        Cellule::Nombre(n) => Some(*n),
        Cellule::Texte(t) => montant::depuis_texte(t),
    }
}

fn tolerance_ligne(m: Decimal) -> Decimal {
    TOLERANCE_LIGNE.max(m.abs() * TOLERANCE_LIGNE_RELATIVE)
}

fn net(l: &LigneBl) -> Decimal {
    Decimal::ONE
        - l.remise_taux
            .filter(|r| *r > ZERO && *r < Decimal::ONE_HUNDRED)
            .unwrap_or_default()
            / Decimal::ONE_HUNDRED
}

fn eur(v: Decimal) -> String {
    montant::montant_fr(v)
}

fn nb(v: Decimal) -> String {
    v.normalize().to_string()
}

/// Rangées « mères » (hors composants d'un lot, qui portent « NUMERO DE LOT »).
fn meres(e: &Export) -> Vec<&Rangee> {
    e.rangees
        .iter()
        .filter(|r| cellule(r, "NUMERO DE LOT").is_none())
        .collect()
}

/// Contrôle arithmétique de la trame `e` construite à partir de `lignes` (celles de la pièce, ou
/// de ses BL mis bout à bout).
pub fn arithmetique(e: &Export, lignes: &[LigneBl], totaux: &Totaux) -> Arithmetique {
    let mut a = Arithmetique {
        rangees: e.rangees.len(),
        ..Default::default()
    };

    // Une rangée mère par article distinct (la trame les reprend dans l'ordre des lignes).
    let mut vus = HashSet::new();
    let premieres: Vec<&LigneBl> = lignes
        .iter()
        .filter(|l| match lots::cle_article(l) {
            Some(k) => vus.insert(k),
            None => true,
        })
        .collect();
    let meres = meres(e);
    let comptes_justes = premieres.len() == meres.len();
    if !comptes_justes {
        let (n, m) = (premieres.len(), meres.len());
        a.ecarts.push(Ecart {
            gravite: if m < n {
                Gravite::Grave
            } else {
                Gravite::ARegarder
            },
            rangee: None,
            article: None,
            colonne: None,
            valeur_trame: Some(format!("{m} rangée{}", if m > 1 { "s" } else { "" })),
            valeur_imprimee: Some(format!("{n} article{}", if n > 1 { "s" } else { "" })),
            message: format!(
                "la trame a {m} rangée{} pour {n} article{} distinct{} sur la pièce",
                if m > 1 { "s" } else { "" },
                if n > 1 { "s" } else { "" },
                if n > 1 { "s" } else { "" },
            ),
        });
    }

    // Total de la trame : Σ quantité × prix d'achat des rangées qui ont les deux ; les
    // éco-participations (par unité) s'y ajoutent à part.
    let mut brut = ZERO;
    let mut eco = ZERO;
    let mut avec_prix = 0usize;
    for r in &e.rangees {
        let (Some(q), Some(p)) = (nombre(r, "Qté à commander"), nombre(r, "PrixAchat")) else {
            continue;
        };
        brut += q * p;
        eco += q
            * (nombre(r, "DEEE HT").unwrap_or_default()
                + nombre(r, "Ecomob HT").unwrap_or_default());
        avec_prix += 1;
    }
    // Remises de ligne : le prix d'achat de la trame est brut, le montant de la ligne net.
    let remises: Decimal = lignes
        .iter()
        .map(|l| {
            let (Some(u), (Some(p), Some(r))) = (unites(l), prix_achat(l)) else {
                return ZERO;
            };
            u * p * r / Decimal::ONE_HUNDRED
        })
        .sum();

    // HT de la pièce : le sien, sinon la somme de ses lignes quand chacune a un montant.
    let somme_lignes = if !lignes.is_empty() && !totaux.tronque {
        lignes.iter().map(|l| l.montant_ht).sum::<Option<Decimal>>()
    } else {
        None
    };
    let ht = totaux.ht.or(somme_lignes);
    a.total_trame = (avec_prix > 0).then(|| montant::centimes(brut + eco));
    a.total_pieces = ht.map(montant::centimes);
    if totaux.tronque {
        a.note = Some("pièce lue en partie : total non contrôlé".into());
    } else if avec_prix == 0 {
        a.note =
            Some("aucun prix d'achat dans la trame (BL sans prix ?) : total non contrôlé".into());
    } else if ht.is_none() {
        a.note = Some("total HT de la pièce non lu : total non contrôlé".into());
    } else if let Some(ht) = ht {
        a.total_controle = true;
        // La somme des lignes se compose comme celle d'une facture (remise de ligne ou non,
        // remise de pied, annexes, éco-participations) : mêmes variantes que le contrôle des
        // factures lues.
        let somme_ok = |ht: Decimal, annexes: Option<Decimal>, remise: Option<Decimal>, taux| {
            [brut, brut - remises]
                .iter()
                .any(|somme| controles::lignes_font_le_ht(*somme, eco, ht, remise, taux, annexes))
        };
        // Le total de la trame fait le HT de la pièce ; sinon la somme des montants de ses lignes
        // (le HT lu peut porter une convention du fournisseur, par exemple +1 % chez JJA : ce
        // n'est pas un défaut de la trame, la lecture le signale déjà).
        let ok = somme_ok(ht, totaux.annexes_ht, totaux.remise_ht, totaux.remise_taux)
            || somme_lignes.is_some_and(|sl| somme_ok(sl, None, None, None));
        if !ok {
            a.total_ecart = true;
            let t = montant::centimes(brut + eco);
            // Écart au plus proche des deux totaux (HT lu, somme des lignes lues). Au-delà de
            // 1,5 % la trame est fausse (quantité ou prix) ; en deçà, c'est le plus souvent un
            // frais du fournisseur que la lecture n'a pas rangé dans les annexes (LIDIS « F.I.V.P »,
            // JJA +1 %) : à regarder, sans bloquer.
            let ecart = [Some(ht), somme_lignes]
                .into_iter()
                .flatten()
                .map(|r| (t - r).abs())
                .min()
                .unwrap_or_default();
            let grave = ecart > ht.abs() * ECART_GRAVE;
            a.ecarts.insert(
                0,
                Ecart {
                    gravite: if grave {
                        Gravite::Grave
                    } else {
                        Gravite::ARegarder
                    },
                    rangee: None,
                    article: None,
                    colonne: Some("PrixAchat × Qté à commander".into()),
                    valeur_trame: Some(eur(t)),
                    valeur_imprimee: Some(eur(ht)),
                    message: format!(
                        "le total de la trame ({}) ne fait pas le HT de la pièce ({})",
                        eur(t),
                        eur(ht)
                    ),
                },
            );
        }
    }

    // Par ligne : la quantité × le prix lus font le montant imprimé, et la rangée de la trame
    // aussi.
    let mut par_cle: HashMap<String, (Decimal, bool)> = HashMap::new();
    for l in lignes {
        if let Some(k) = lots::cle_article(l) {
            let v = par_cle.entry(k).or_insert((ZERO, true));
            match l.montant_ht {
                Some(m) => v.0 += m,
                None => v.1 = false,
            }
        }
    }
    let mut a_ecarts = Vec::new();
    for (i, l) in premieres.iter().enumerate() {
        let numero = if comptes_justes {
            nombre(meres[i], "NUMERO LIGNE").and_then(|n| n.to_i64())
        } else {
            None
        };
        let article = l
            .designation
            .clone()
            .or_else(|| l.reference.clone())
            .filter(|x| !x.trim().is_empty());
        // Lecture : quantité × prix = montant de la ligne.
        if let (Some(q), Some(pu), Some(m)) = (l.quantite, l.prix_unitaire_ht, l.montant_ht)
            && m > ZERO
            && q > ZERO
            && pu > ZERO
        {
            let candidats = [Some(q), l.colis, unites(l)];
            let juste = candidats.iter().flatten().any(|c| {
                [Decimal::ONE, net(l)]
                    .iter()
                    .any(|n| (*c * pu * *n - m).abs() <= tolerance_ligne(m))
            });
            if !juste {
                a_ecarts.push(Ecart {
                    gravite: Gravite::ARegarder,
                    rangee: numero,
                    article: article.clone(),
                    colonne: Some("Qté à commander".into()),
                    valeur_trame: Some(format!("{} × {}", nb(q), nb(pu))),
                    valeur_imprimee: Some(eur(m)),
                    message: format!(
                        "quantité × prix lus ({} × {} = {}) ne font pas le montant de la ligne ({})",
                        nb(q),
                        nb(pu),
                        eur(q * pu),
                        eur(m)
                    ),
                });
            }
        }
        // Trame : quantité × prix d'achat de la rangée = montant imprimé de l'article.
        if comptes_justes
            && let (Some(q), Some(p)) = (
                nombre(meres[i], "Qté à commander"),
                nombre(meres[i], "PrixAchat"),
            )
            && let Some(&(m, complet)) = lots::cle_article(l)
                .and_then(|k| par_cle.get(&k).copied())
                .as_ref()
            && complet
            && m > ZERO
        {
            let brute = q * p;
            let nette = brute * net(l);
            if (brute - m).abs() > tolerance_ligne(m) && (nette - m).abs() > tolerance_ligne(m) {
                a_ecarts.push(Ecart {
                    gravite: Gravite::ARegarder,
                    rangee: numero,
                    article,
                    colonne: Some("PrixAchat".into()),
                    valeur_trame: Some(format!(
                        "{} × {} = {}",
                        nb(q),
                        nb(p),
                        eur(montant::centimes(brute))
                    )),
                    valeur_imprimee: Some(eur(m)),
                    message: format!(
                        "la rangée donne {} × {} = {} pour une ligne imprimée à {}",
                        nb(q),
                        nb(p),
                        eur(montant::centimes(brute)),
                        eur(m)
                    ),
                });
            }
        }
    }
    a_ecarts.truncate(ECARTS_MAX);
    a.ecarts.extend(a_ecarts);
    a
}

/// Colonnes remplies de la trame (au moins une rangée), dans l'ordre du modèle.
fn colonnes_remplies(e: &Export) -> Vec<&'static str> {
    COLONNES_TRAME
        .iter()
        .copied()
        .filter(|c| e.rangees.iter().any(|r| cellule(r, c).is_some()))
        .collect()
}

fn valeur(c: &Cellule) -> String {
    match c {
        Cellule::Texte(t) => t.replace(['\n', '\r', ';'], " "),
        Cellule::Nombre(n) => nb(*n),
    }
}

/// La trame en CSV compact (séparateur « ; »), colonnes remplies seulement : ce que Claude
/// compare à la pièce.
pub fn csv(e: &Export) -> String {
    let cols = colonnes_remplies(e);
    let mut s = cols.join(";");
    for r in &e.rangees {
        s.push('\n');
        let v: Vec<String> = cols
            .iter()
            .map(|c| cellule(r, c).map(valeur).unwrap_or_default())
            .collect();
        s.push_str(&v.join(";"));
    }
    s
}

/// Empreinte de la trame : change dès qu'une cellule change (une trame contrôlée puis modifiée
/// est à contrôler de nouveau).
pub fn empreinte(e: &Export) -> String {
    let mut h = Sha256::new();
    h.update(csv(e).as_bytes());
    hex::encode(&h.finalize()[..16])
}

// ---------------------------------------------------------------------------------------------
// Relecture par Claude
// ---------------------------------------------------------------------------------------------

/// Texte de la pièce au plus long envoyé à Claude (après [`compacter`]).
pub const TEXTE_MAX: usize = 80_000;

/// Texte d'une pièce sans le remplissage de la mise en page (suites d'espaces, lignes vides) :
/// les colonnes restent séparées par deux espaces. Divise par deux le coût d'un PDF en tableau.
pub fn compacter(t: &str) -> String {
    let mut s = String::with_capacity(t.len() / 2);
    for l in t.lines() {
        let l = l.trim();
        if l.is_empty() {
            continue;
        }
        let mut blancs = 0;
        for c in l.chars() {
            if c == ' ' || c == '\t' {
                blancs += 1;
                if blancs <= 2 {
                    s.push(' ');
                }
            } else {
                blancs = 0;
                s.push(c);
            }
        }
        s.push('\n');
    }
    s
}

/// Tâche Claude (réglage modèle / effort ; comptée dans le quota de lecture du jour).
pub const TACHE: &str = "controle_trame";

pub const PROMPT_SYSTEME: &str = "Tu contrôles une trame d'import d'articles (tableau de la boîte \
de réception d'un magasin) contre la pièce d'origine : un bon de livraison ou une facture de \
fournisseur. La trame est un CSV (séparateur « ; », une rangée par article, colonnes remplies \
seulement). Tu ne modifies rien : tu dis ce qui ne correspond pas à la pièce.\n\
\n\
Règles de la trame :\n\
- une rangée par article distinct de la pièce, dans l'ordre de la pièce (un article sur deux \
lignes = une rangée, quantités additionnées) ; tous les articles y sont, connus du magasin ou non ;\n\
- « Qté à commander » = la quantité en unités de vente imprimée sur la pièce (colis × PCB quand \
la pièce donne les deux) ; jamais inventée ; entière, sauf article vendu à la coupe ou au poids ;\n\
- « PrixAchat » = prix d'achat HT brut par unité (avant remise de ligne) : prix imprimé ramené à \
l'unité quand il est imprimé au colis, au carton ou au présentoir ; quantité × PrixAchat × (1 - \
remise de ligne) = montant HT imprimé de la ligne ;\n\
- « DEEE HT » et « Ecomob HT » = éco-participation par unité (0 quand la pièce n'en imprime pas) ;\n\
- « TauxTva », quand il est rempli = le taux de TVA de la ligne imprimé sur la pièce, en % (20, \
5,5) ; vide s'il n'y est pas ;\n\
- « Ref Fournisseur » et « Gencod » = ceux imprimés (gencod vide s'il est invalide) ; « LIBELLE » \
= la désignation en majuscules ;\n\
- un lot créé est suivi de ses composants (colonne « NUMERO DE LOT » = n° de rangée de la mère, \
références « /1 », libellés « T1 »…) : ni quantité ni éco-participation sur un composant, c'est \
normal ; ne les compare pas à la pièce ligne à ligne, seul le prix du lot compte.\n\
\n\
Pour chaque rangée, compare avec la ligne de la pièce : référence, gencod, quantité, prix \
d'achat, éco-participation, taux de TVA s'il est rempli. Cherche aussi les articles de la pièce absents de la trame, les \
rangées qui ne correspondent à aucun article (lignes d'information, de port, de total, \
d'adresse), et compare le total (Σ quantité × PrixAchat + éco-participations) au total HT imprimé \
(remises de pied et frais annexes pris en compte).\n\
\n\
Gravité : « grave » = une valeur fausse qui fausserait le stock ou les coûts (quantité, prix \
d'achat, éco-participation, taux de TVA, gencod ou référence d'un autre article, article manquant ou en trop, \
total qui ne tombe pas) ; « a_regarder » = un libellé différent, un doute de lecture, une \
ambiguïté. Au plus 15 écarts : quand la même erreur se répète sur de nombreuses rangées (un \
prix divisé par la quantité partout, par exemple), donne les 5 premières rangées touchées, puis un \
écart de résumé (rangee à null) qui dit combien de rangées sont touchées. Pas de remarque sur le style, la casse, les accents ou l'ordre. Cite en « preuve » le \
texte de la pièce qui fait foi. Ne signale que les vrais écarts : en cas de doute sur la pièce \
elle-même, utilise « ambiguites ». Réponds uniquement avec la sortie structurée demandée ; \
« lignes_conformes » est le nombre de rangées sans écart.";

pub fn schema() -> Value {
    let texte = json!({"type": ["string", "null"]});
    let entier = json!({"type": ["integer", "null"]});
    let nombre = json!({"type": ["number", "null"]});
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["lignes_conformes", "ecarts", "articles_manquants", "rangees_en_trop",
                     "ambiguites", "total", "resume"],
        "properties": {
            "lignes_conformes": {"type": "integer"},
            "ecarts": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["gravite", "rangee", "article", "colonne", "valeur_trame",
                                 "valeur_imprimee", "preuve"],
                    "properties": {
                        "gravite": {"type": "string", "enum": ["grave", "a_regarder"]},
                        "rangee": entier,
                        "article": texte,
                        "colonne": texte,
                        "valeur_trame": texte,
                        "valeur_imprimee": texte,
                        "preuve": {"type": "string"}
                    }
                }
            },
            "articles_manquants": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["designation", "reference", "preuve"],
                    "properties": {
                        "designation": texte, "reference": texte, "preuve": {"type": "string"}
                    }
                }
            },
            "rangees_en_trop": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["rangee", "article", "raison"],
                    "properties": {
                        "rangee": entier, "article": texte, "raison": {"type": "string"}
                    }
                }
            },
            "ambiguites": {"type": "array", "items": {"type": "string"}},
            "total": {
                "type": "object",
                "additionalProperties": false,
                "required": ["trame", "imprime", "coherent"],
                "properties": {
                    "trame": nombre,
                    "imprime": nombre,
                    "coherent": {"type": ["boolean", "null"]}
                }
            },
            "resume": {"type": "string"}
        }
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ArticleManquantTrame")
)]
pub struct ArticleManquant {
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub preuve: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "RangeeEnTropTrame")
)]
pub struct RangeeEnTrop {
    #[serde(default)]
    pub rangee: Option<i64>,
    #[serde(default)]
    pub article: Option<String>,
    #[serde(default)]
    pub raison: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "TotalTrameClaude")
)]
pub struct TotalClaude {
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub trame: Option<f64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub imprime: Option<f64>,
    #[serde(default)]
    pub coherent: Option<bool>,
}

/// Réponse de Claude (stockée telle quelle dans `controle_trame.resultat`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ResultatControleClaude")
)]
pub struct ResultatClaude {
    #[serde(default)]
    pub lignes_conformes: i64,
    #[serde(default)]
    pub ecarts: Vec<EcartClaude>,
    #[serde(default)]
    pub articles_manquants: Vec<ArticleManquant>,
    #[serde(default)]
    pub rangees_en_trop: Vec<RangeeEnTrop>,
    #[serde(default)]
    pub ambiguites: Vec<String>,
    #[serde(default)]
    pub total: TotalClaude,
    #[serde(default)]
    pub resume: String,
}

/// Écart rendu par Claude (la preuve est le message).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "EcartClaudeTrame")
)]
pub struct EcartClaude {
    pub gravite: Gravite,
    #[serde(default)]
    pub rangee: Option<i64>,
    #[serde(default)]
    pub article: Option<String>,
    #[serde(default)]
    pub colonne: Option<String>,
    #[serde(default)]
    pub valeur_trame: Option<String>,
    #[serde(default)]
    pub valeur_imprimee: Option<String>,
    #[serde(default)]
    pub preuve: String,
}

impl ResultatClaude {
    /// Réponse structurée de Claude, lue avec tolérance (champs absents = vides).
    pub fn depuis_reponse(v: &Value) -> Result<Self, String> {
        if !v.is_object() {
            return Err("réponse non structurée".into());
        }
        let r: Self = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        if v.get("ecarts").is_none() && v.get("lignes_conformes").is_none() {
            return Err("réponse sans écarts ni lignes conformes".into());
        }
        Ok(r)
    }

    /// Écarts à afficher : ceux de Claude, puis les articles manquants et les rangées en trop
    /// (graves), puis le total s'il ne tombe pas.
    pub fn ecarts(&self) -> Vec<Ecart> {
        let mut v: Vec<Ecart> = self
            .ecarts
            .iter()
            .map(|e| Ecart {
                gravite: e.gravite,
                rangee: e.rangee,
                article: e.article.clone(),
                colonne: e.colonne.clone(),
                valeur_trame: e.valeur_trame.clone(),
                valeur_imprimee: e.valeur_imprimee.clone(),
                message: e.preuve.clone(),
            })
            .collect();
        for m in &self.articles_manquants {
            v.push(Ecart {
                gravite: Gravite::Grave,
                rangee: None,
                article: m.designation.clone().or_else(|| m.reference.clone()),
                colonne: None,
                valeur_trame: Some("absent de la trame".into()),
                valeur_imprimee: m.reference.clone().or_else(|| m.designation.clone()),
                message: m.preuve.clone(),
            });
        }
        for t in &self.rangees_en_trop {
            v.push(Ecart {
                gravite: Gravite::Grave,
                rangee: t.rangee,
                article: t.article.clone(),
                colonne: None,
                valeur_trame: Some("rangée de la trame".into()),
                valeur_imprimee: Some("absent de la pièce".into()),
                message: t.raison.clone(),
            });
        }
        if self.total.coherent == Some(false) {
            let f = |x: Option<f64>| {
                x.and_then(montant::depuis_f64)
                    .map(eur)
                    .unwrap_or_else(|| "?".into())
            };
            v.push(Ecart {
                gravite: Gravite::Grave,
                rangee: None,
                article: None,
                colonne: Some("total".into()),
                valeur_trame: Some(f(self.total.trame)),
                valeur_imprimee: Some(f(self.total.imprime)),
                message: "le total de la trame ne fait pas le total de la pièce".into(),
            });
        }
        v
    }

    pub fn grave(&self) -> bool {
        self.ecarts().iter().any(|e| e.gravite == Gravite::Grave)
    }
}

// ---------------------------------------------------------------------------------------------
// Table `controle_trame`
// ---------------------------------------------------------------------------------------------

/// Ligne de `controle_trame`.
#[derive(Debug, Clone)]
pub struct Controle {
    pub empreinte: Option<String>,
    pub demande_empreinte: Option<String>,
    pub resultat: Option<Value>,
    pub modele: Option<String>,
    pub cout_usd: Option<f64>,
    pub verifie_le: Option<time::OffsetDateTime>,
    pub en_cours: bool,
    pub erreur: Option<String>,
}

pub async fn lire(pool: &PgPool, document_id: i64) -> sqlx::Result<Option<Controle>> {
    let r = sqlx::query!(
        r#"select empreinte, demande_empreinte, resultat, modele, cout_usd::float8 as cout_usd,
                  verifie_le, erreur,
                  (commence_le is not null and commence_le > now() - interval '10 minutes')
                      as "en_cours!"
           from controle_trame where document_id = $1"#,
        document_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(r.map(|r| Controle {
        empreinte: r.empreinte,
        demande_empreinte: r.demande_empreinte,
        resultat: r.resultat,
        modele: r.modele,
        cout_usd: r.cout_usd,
        verifie_le: r.verifie_le,
        en_cours: r.en_cours,
        erreur: r.erreur,
    }))
}

/// Note qu'un contrôle de la trame d'empreinte `empreinte` est demandé. Vrai si la demande est
/// nouvelle (à pousser dans la file) : une trame déjà contrôlée, ou déjà demandée, ne l'est pas
/// de nouveau ; `forcer` : « Vérifier de nouveau ».
pub async fn demander(
    pool: &PgPool,
    document_id: i64,
    empreinte: &str,
    forcer: bool,
) -> sqlx::Result<bool> {
    let r = sqlx::query!(
        "insert into controle_trame (document_id, demande_empreinte, demande_le)
         values ($1, $2, now())
         on conflict (document_id) do update
         set demande_empreinte = $2, demande_le = now(), tentatives = 0, erreur = null
         where $3 or (controle_trame.empreinte is distinct from $2
                      and controle_trame.demande_empreinte is distinct from $2)",
        document_id,
        empreinte,
        forcer
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

/// Le contrôle commence (verrou léger : un seul travail à la fois par pièce).
pub async fn commencer(pool: &PgPool, document_id: i64) -> sqlx::Result<bool> {
    let r = sqlx::query!(
        "update controle_trame set commence_le = now(), tentatives = tentatives + 1
         where document_id = $1
           and (commence_le is null or commence_le < now() - interval '10 minutes')",
        document_id
    )
    .execute(pool)
    .await?;
    Ok(r.rows_affected() == 1)
}

#[allow(clippy::too_many_arguments)]
pub async fn enregistrer(
    pool: &PgPool,
    document_id: i64,
    empreinte: &str,
    resultat: &ResultatClaude,
    modele: &str,
    cout_usd: Option<f64>,
    tokens_entree: Option<i32>,
    tokens_sortie: Option<i32>,
) -> sqlx::Result<()> {
    sqlx::query!(
        "update controle_trame
         set empreinte = $2, resultat = $3, modele = $4, cout_usd = $5::float8::numeric,
             tokens_entree = $6, tokens_sortie = $7, verifie_le = now(),
             commence_le = null, erreur = null
         where document_id = $1",
        document_id,
        empreinte,
        serde_json::to_value(resultat).unwrap_or_default(),
        modele,
        cout_usd,
        tokens_entree,
        tokens_sortie
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Le contrôle n'a pas pu se faire (Claude indisponible, réponse non conforme) : noté sur la
/// pièce, repris plus tard par la planification (`a_reprendre`).
pub async fn echouer(pool: &PgPool, document_id: i64, message: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "update controle_trame set commence_le = null, erreur = $2 where document_id = $1",
        document_id,
        message
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Pièces dont le contrôle demandé n'a pas abouti (erreur ou perdu) : à reprendre, au plus
/// `TENTATIVES_MAX` fois, au plus tôt 10 minutes après la demande.
pub const TENTATIVES_MAX: i32 = 5;

pub async fn a_reprendre(pool: &PgPool) -> sqlx::Result<Vec<(i64, String)>> {
    let r = sqlx::query!(
        r#"update controle_trame set demande_le = now()
           where document_id in (
               select document_id from controle_trame
               where demande_empreinte is not null
                 and empreinte is distinct from demande_empreinte
                 and tentatives < $1
                 and (commence_le is null or commence_le < now() - interval '10 minutes')
                 and demande_le < now() - interval '10 minutes'
               order by demande_le limit 20)
           returning document_id, demande_empreinte as "demande!""#,
        TENTATIVES_MAX
    )
    .fetch_all(pool)
    .await?;
    Ok(r.into_iter().map(|x| (x.document_id, x.demande)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_compacte_sans_perdre_les_colonnes() {
        let t = "REF        DESIGNATION      QTE\n\n\n73873    SERV 40X40         30\n   \n";
        assert_eq!(
            compacter(t),
            "REF  DESIGNATION  QTE\n73873  SERV 40X40  30\n"
        );
    }

    #[test]
    fn schema_est_un_objet_ferme() {
        let s = schema();
        assert_eq!(s["additionalProperties"], false);
        assert!(s["required"].as_array().is_some_and(|r| r.len() == 7));
    }
}
