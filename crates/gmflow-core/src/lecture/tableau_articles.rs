//! Lignes d'articles d'un tableur (xlsx, xls, ods, csv) lues dans les cellules par le code, en
//! nombres exacts et sans plafond de lignes. Claude ne lit plus que l'en-tête du document (type,
//! numéro, date, fournisseur, totaux) sur un extrait court : le haut de la feuille et la zone
//! des totaux.
//!
//! Le tableau est repéré par sa ligne d'en-tête (intitulés connus : `SYNONYMES`). Si elle n'est
//! pas reconnue avec assez de certitude, le worker demande une fois à Claude la correspondance
//! colonnes → champs (`prompt_correspondance`), la valide (`appliquer`) et la garde sur la fiche
//! fournisseur, sous l'empreinte des intitulés (`empreinte`).

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

use calamine::{Data, Reader, SheetVisible, open_workbook_auto_from_rs};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::extraction::Ligne;
use super::tableur;
use crate::montant::{self, Decimal};

/// Clé de `document.confiance` : d'où viennent les lignes (« cellules » : lues par le code).
pub const LIGNES_SOURCE: &str = "lignes_source";
/// Clé de `document.resultat` : correspondance donnée par Claude, à garder sur la fiche
/// fournisseur une fois le document rattaché.
pub const COLONNES_APPRISES: &str = "colonnes_tableur";

/// Lignes du haut d'une feuille où chercher l'en-tête.
const ENTETE_CHERCHEE: usize = 60;
/// Lignes non vides montrées à Claude pour qu'il désigne les colonnes.
pub const LIGNES_POUR_CLAUDE: usize = 15;
/// Lignes gardées avant l'en-tête et après le tableau dans l'extrait donné à Claude.
const EXTRAIT_HAUT: usize = 40;
const EXTRAIT_BAS: usize = 40;
/// Longueur maximale de l'extrait (le prompt le coupe de toute façon à `TEXTE_MAX`).
const EXTRAIT_MAX: usize = 12_000;

/// Valeur d'une cellule.
#[derive(Debug, Clone, PartialEq)]
pub enum Valeur {
    Vide,
    Texte(String),
    Nombre(Decimal),
    /// Cellule en erreur (`#REF!`, `#N/A`…) : valeur absente, signalée.
    Erreur(String),
}

impl Valeur {
    fn depuis(d: &Data) -> Self {
        match d {
            Data::Empty => Valeur::Vide,
            Data::String(s) => texte_ou_erreur(s),
            // Conversion en décimal à l'entrée, bruit des formules effacé (14,900000000000002).
            Data::Float(f) => match montant::depuis_f64(*f) {
                Some(d) => Valeur::Nombre(arrondi(d)),
                None => Valeur::Texte(f.to_string()),
            },
            Data::Int(i) => Valeur::Nombre(Decimal::from(*i)),
            Data::Bool(b) => Valeur::Texte(b.to_string()),
            Data::DateTime(dt) => Valeur::Texte(tableur::date_excel(dt.as_f64())),
            Data::DateTimeIso(s) | Data::DurationIso(s) => texte_ou_erreur(s),
            Data::Error(e) => Valeur::Erreur(e.to_string()),
        }
    }

    /// Texte affiché (extrait pour Claude, texte du document).
    pub fn texte(&self) -> String {
        match self {
            Valeur::Vide => String::new(),
            Valeur::Texte(s) => s.replace(['\n', '\r', ';'], " "),
            Valeur::Nombre(f) => nombre_affiche(*f),
            Valeur::Erreur(e) => e.clone(),
        }
    }

    fn est_vide(&self) -> bool {
        matches!(self, Valeur::Vide)
    }

    /// Nombre de la cellule : nombre du tableur, ou texte « 1 234,56 », « 12,5 € », « 20 % ».
    fn nombre(&self) -> Option<Decimal> {
        match self {
            Valeur::Nombre(f) => Some(*f),
            Valeur::Texte(s) => nombre_texte(s).map(|(v, _)| v),
            _ => None,
        }
    }
}

const ERREURS: &[&str] = &[
    "#REF!", "#N/A", "#VALUE!", "#DIV/0!", "#NAME?", "#NUM!", "#NULL!", "#DATA!",
];

fn texte_ou_erreur(s: &str) -> Valeur {
    let t = s.trim();
    if t.is_empty() {
        Valeur::Vide
    } else if ERREURS.contains(&t.to_uppercase().as_str()) {
        Valeur::Erreur(t.to_uppercase())
    } else {
        Valeur::Texte(t.to_string())
    }
}

fn nombre_affiche(f: Decimal) -> String {
    let mut n = arrondi(f).normalize();
    if n.is_zero() {
        n.set_sign_positive(true);
    }
    n.to_string()
}

/// Arrondi à 6 décimales : efface le bruit des formules (14,900000000000002).
fn arrondi(f: Decimal) -> Decimal {
    montant::arrondi(f, 6)
}

/// Nombre écrit en texte : « 1 234,56 », « 1.234,56 », « 1,234.56 », « 12,5 € », « -3 »,
/// « (12,00) », « 12,00- », « 20 % ». Vrai en second : suivi de « % ».
pub fn nombre_texte(s: &str) -> Option<(Decimal, bool)> {
    let mut t: String = s
        .trim()
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\'' | '€'))
        .collect();
    for suffixe in ["EUR", "eur", "HT", "ht"] {
        if let Some(r) = t.strip_suffix(suffixe) {
            t = r.to_string();
        }
    }
    let pourcent = t.ends_with('%');
    let t = t.trim_end_matches('%');
    let (negatif, t) = if let Some(r) = t.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        (true, r)
    } else if let Some(r) = t.strip_suffix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else {
        (false, t.strip_prefix('+').unwrap_or(t))
    };
    if t.is_empty()
        || !t
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
        || !t.chars().any(|c| c.is_ascii_digit())
    {
        return None;
    }
    // Le dernier séparateur est la virgule décimale, les autres séparent les milliers.
    let v: Decimal = match t.rfind(['.', ',']) {
        None => montant::depuis_texte(t)?,
        Some(pos) => {
            let entier: String = t[..pos].chars().filter(char::is_ascii_digit).collect();
            let dec = &t[pos + 1..];
            if dec.contains(['.', ',']) {
                return None;
            }
            let e = if entier.is_empty() { "0" } else { &entier };
            montant::depuis_texte(&format!("{e}.{dec}"))?
        }
    };
    Some((if negatif { -v } else { v }, pourcent))
}

/// Une feuille : nom et lignes de cellules.
#[derive(Debug, Clone, PartialEq)]
pub struct Grille {
    pub nom: String,
    pub lignes: Vec<Vec<Valeur>>,
}

impl Grille {
    fn cellule(&self, l: usize, c: usize) -> &Valeur {
        self.lignes
            .get(l)
            .and_then(|r| r.get(c))
            .unwrap_or(&Valeur::Vide)
    }

    fn largeur(&self) -> usize {
        self.lignes.iter().map(Vec::len).max().unwrap_or(0)
    }

    fn ligne_texte(&self, l: usize) -> String {
        let Some(r) = self.lignes.get(l) else {
            return String::new();
        };
        let fin = r.iter().rposition(|v| !v.est_vide()).map_or(0, |i| i + 1);
        r[..fin]
            .iter()
            .map(Valeur::texte)
            .collect::<Vec<_>>()
            .join(";")
    }

    fn ligne_vide(&self, l: usize) -> bool {
        self.lignes
            .get(l)
            .is_none_or(|r| r.iter().all(Valeur::est_vide))
    }

    /// Première ligne qui n'est plus livrée : le titre des reliquats (`titre_reliquats`), sinon
    /// la fin de la feuille.
    fn fin_livree(&self) -> usize {
        (0..self.lignes.len())
            .find(|l| titre_reliquats(&self.ligne_texte(*l)))
            .unwrap_or(self.lignes.len())
    }
}

/// Feuilles visibles d'un classeur (les feuilles masquées sont ignorées), ou rien s'il ne
/// s'ouvre pas.
pub fn grilles_classeur(octets: &[u8]) -> Option<Vec<Grille>> {
    let mut classeur = open_workbook_auto_from_rs(Cursor::new(octets.to_vec())).ok()?;
    let visibles: Vec<String> = classeur
        .sheets_metadata()
        .iter()
        .filter(|s| s.visible == SheetVisible::Visible)
        .map(|s| s.name.clone())
        .collect();
    let mut v = Vec::new();
    for nom in visibles {
        let Ok(plage) = classeur.worksheet_range(&nom) else {
            continue;
        };
        let lignes = plage
            .rows()
            .map(|r| r.iter().map(Valeur::depuis).collect())
            .collect();
        v.push(Grille { nom, lignes });
    }
    Some(v)
}

/// Un CSV en une grille (encodage et séparateur devinés).
pub fn grille_csv(octets: &[u8]) -> Grille {
    let texte = tableur::decoder_csv(octets);
    let sep = tableur::separateur_csv(&texte);
    Grille {
        nom: "CSV".into(),
        lignes: texte
            .lines()
            .map(|l| {
                tableur::decouper_csv(l, sep)
                    .iter()
                    .map(|c| texte_ou_erreur(c))
                    .collect()
            })
            .collect(),
    }
}

/// Champs d'une ligne d'article (noms de `extraction::Ligne`).
pub const CHAMPS: &[&str] = &[
    "reference",
    "gencod",
    "designation",
    "quantite",
    "unite",
    "colis",
    "pcb",
    "prix_unitaire_ht",
    "montant_ht",
    "remise_taux",
    "taux_tva",
    "deee_ht",
    "ecomob_ht",
    "pv_conseille",
];

/// Intitulés de colonne reconnus, normalisés (`normaliser`), par champ.
const SYNONYMES: &[(&str, &[&str])] = &[
    (
        "reference",
        &[
            "ref",
            "reference",
            "ref article",
            "reference article",
            "ref fournisseur",
            "reference fournisseur",
            "ref fourn",
            "ref fou",
            "code article",
            "code produit",
            "ref produit",
            "reference produit",
            "n article",
            "no article",
            "num article",
            "sku",
            "code",
            "article code",
            "ref frs",
            "ref interne",
            // Tableurs en anglais.
            "item",
            "item no",
            "item code",
            "item number",
            "product code",
            "part no",
        ],
    ),
    (
        "gencod",
        &[
            "gencod",
            "gencode",
            "ean",
            "ean13",
            "ean 13",
            "code ean",
            "code ean13",
            "code barre",
            "code barres",
            "codebarre",
            "codebarres",
            "gtin",
            "upc",
            "ean ucv",
            "ean uvc",
            "gencod uvc",
            "ean article",
            "barcode",
            "ean product",
            "ean unit",
            "product ean",
        ],
    ),
    (
        "designation",
        &[
            "designation",
            "libelle",
            "description",
            "produit",
            "nom produit",
            "intitule",
            "libelle article",
            "designation article",
            "nom article",
            "libelle produit",
            "designation produit",
            "article",
            "item description",
            "product description",
        ],
    ),
    (
        "quantite",
        &[
            "quantite",
            "qte",
            "qty",
            "qt",
            "quantite livree",
            "qte livree",
            "qte liv",
            "quantite expediee",
            "qte expediee",
            "qte uvc",
            "quantite uvc",
            "nb unites",
            "unites",
            "nombre",
            "quantite facturee",
            "qte facturee",
            "nb pieces",
            "nombre de pieces",
            "nombre pieces",
            "qte pieces",
            "qte fact",
            "quantites",
            "nb uvc",
            "uvc",
            "qte totale",
            "quantity",
            "quantity shipped",
            "qty shipped",
            "shipped qty",
            "quantity delivered",
            "qty delivered",
            "delivered qty",
        ],
    ),
    (
        "unite",
        &[
            "unite",
            "u",
            "unite de vente",
            "uv",
            "conditionnement unite",
        ],
    ),
    (
        "colis",
        &[
            "colis",
            "nb colis",
            "nombre de colis",
            "qte colis",
            "cartons",
            "nb cartons",
            "carton",
            "nb col",
            "nbre colis",
            "quantite colis",
            "col",
        ],
    ),
    (
        "pcb",
        &[
            "pcb",
            "colisage",
            "par",
            "uvc par colis",
            "unites par colis",
            "qte par colis",
            "spcb",
            "conditionnement",
            "cond",
            "uvc colis",
            "par colis",
            "colis de",
        ],
    ),
    (
        "prix_unitaire_ht",
        &[
            "pu",
            "pu ht",
            "prix unitaire",
            "prix unitaire ht",
            "prix ht",
            "prix",
            "p u",
            "p u ht",
            "prix net",
            "pu net",
            "prix brut",
            "pu brut",
            "tarif",
            "prix achat",
            "pa",
            "pa ht",
            "prix u ht",
            "prix unit",
            "prix unit ht",
            "pu net ht",
            "prix unitaire net",
            "prix unitaire brut",
            "prix achat ht",
            "pab",
            "pan",
            "price",
            "unit price",
            "net price",
            "unit cost",
            // METALTEX : « puht.tarif » (brut), « puht.net » (après remise).
            "puht",
            "puht net",
            "pu ht net",
            "prix ht net",
        ],
    ),
    (
        "montant_ht",
        &[
            "montant",
            "montant ht",
            "total ht",
            "total",
            "montant net",
            "montant net ht",
            "total ligne",
            "valeur",
            "montant ligne",
            "total net ht",
            "mt ht",
            "mt",
            "net ht",
            "total net",
            "montant total",
            "montant total ht",
            "valeur ht",
            "amount",
            "net amount",
            "line amount",
            "total amount",
            // METALTEX : « mtht.net ».
            "mtht",
            "mtht net",
            "mt ht net",
            "montant ht net",
        ],
    ),
    (
        "remise_taux",
        &[
            "remise",
            "rem",
            "taux remise",
            "taux de remise",
            "remise ligne",
            "tx remise",
            "remise 1",
            "rem 1",
            "remise taux",
        ],
    ),
    (
        "taux_tva",
        &["tva", "taux tva", "tx tva", "taux de tva", "t v a"],
    ),
    (
        "deee_ht",
        &[
            "deee",
            "d3e",
            "eco deee",
            "deee ht",
            "eco part deee",
            "ecotaxe",
            "eco contribution",
            "eco taxe",
            "eco participation deee",
            "ecotaxe deee",
            "eco contribution deee",
            // STOF : « TaxeDEEE » (montant de la ligne, ramené à l'unité avec le détail).
            "taxedeee",
            "taxe deee",
            "taxe d3e",
        ],
    ),
    (
        "ecomob_ht",
        &[
            "eco mobilier",
            "ecomobilier",
            "ecomob",
            "ecomob ht",
            "eco maison",
            "ecomaison",
            "eco part",
            "eco participation",
            "eco mob",
            "dea",
            "eco part mobilier",
            "eco participation mobilier",
            "eco mobilier ht",
            "ecopart",
            // STOF : « TaxeEcoMob » (montant de la ligne, ramené à l'unité avec le détail).
            "taxeecomob",
            "taxe ecomob",
            "taxe eco mobilier",
            "taxe ecomobilier",
        ],
    ),
    (
        "pv_conseille",
        &[
            "pv",
            "pvc",
            "pvp",
            "pv ttc",
            "pvc ttc",
            "prix de vente",
            "prix de vente conseille",
            "pv conseille",
            "prix public",
            "prix vente",
            "prix de vente ttc",
        ],
    ),
];

/// Minuscules, sans accents ni ponctuation, espaces simples : « Qté. livrée » → « qte livree ».
pub fn normaliser(s: &str) -> String {
    let mut sortie = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        let r = match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' => "a",
            'é' | 'è' | 'ê' | 'ë' => "e",
            'î' | 'ï' | 'í' => "i",
            'ô' | 'ö' | 'ó' | 'õ' => "o",
            'ù' | 'û' | 'ü' | 'ú' => "u",
            'ç' => "c",
            'œ' => "oe",
            'æ' => "ae",
            '°' => " ",
            c if c.is_alphanumeric() => {
                sortie.push(c);
                continue;
            }
            _ => " ",
        };
        sortie.push_str(r);
    }
    sortie.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contient_mot(h: &str, mot: &str) -> bool {
    h == mot
        || h.starts_with(&format!("{mot} "))
        || h.ends_with(&format!(" {mot}"))
        || h.contains(&format!(" {mot} "))
}

/// Champ le plus probable d'un intitulé, avec un score (0 : aucun).
fn champ_intitule(h: &str) -> Option<(&'static str, i32)> {
    if h.is_empty() || h.len() > 50 || h.chars().all(|c| c.is_ascii_digit() || c == ' ') {
        return None;
    }
    let mut meilleur: Option<(&'static str, i32)> = None;
    for (champ, syns) in SYNONYMES {
        // Intitulés qui ressemblent à un champ mais n'en sont pas.
        let exclu = match *champ {
            "taux_tva" => ["montant", "total", "code", "mt", "base"]
                .iter()
                .any(|m| contient_mot(h, m)),
            // « Montant_DEEE », « Montant Ecomobilier » (tableur pivot JJA) : une
            // éco-participation, pas le montant de la ligne.
            "montant_ht" | "prix_unitaire_ht" => [
                "tva",
                "ttc",
                "vente",
                "public",
                "conseille",
                "deee",
                "d3e",
                "ecomobilier",
                "ecomob",
                "mobilier",
                "ecotaxe",
                "eco",
            ]
            .iter()
            .any(|m| contient_mot(h, m)),
            // « Code produit éco-mobilier » : un code, pas un montant ; « ECOMOB TTC » : on
            // garde le HT.
            "deee_ht" | "ecomob_ht" => ["code", "ttc", "numero"].iter().any(|m| contient_mot(h, m)),
            // « Code produit éco-mobilier », « Code douanier » : pas la référence de l'article.
            "reference" => [
                "ean",
                "gencod",
                "barre",
                "barres",
                "client",
                "commande",
                "bl",
                "eco",
                "mobilier",
                "ecomobilier",
                "douanier",
                "douane",
                "deee",
            ]
            .iter()
            .any(|m| contient_mot(h, m)),
            "quantite" => ["colis", "carton", "cartons", "par"]
                .iter()
                .any(|m| contient_mot(h, m)),
            _ => false,
        } || (matches!(*champ, "quantite" | "colis" | "pcb")
            // « Poids Colis » (CMP) : un poids en kg, pas un nombre de colis.
            && ["poids", "kg", "kilos", "volume", "m3", "dimension", "dimensions"]
                .iter()
                .any(|m| contient_mot(h, m)));
        if exclu {
            continue;
        }
        for syn in *syns {
            let score = if h == *syn {
                1000 + syn.len() as i32
            } else if syn.len() >= 2 && contient_mot(h, syn) {
                100 + 10 * syn.len() as i32 - (h.len() as i32 - syn.len() as i32)
            } else {
                continue;
            };
            let mut score = score;
            // « Ecotaxe unitaire » passe avant « Ecotaxe » (montant de la ligne, CMP) : l'éco
            // d'une ligne est gardée par unité.
            if matches!(*champ, "deee_ht" | "ecomob_ht")
                && ["unitaire", "unit", "unite", "pu", "u"]
                    .iter()
                    .any(|m| contient_mot(h, m))
            {
                score += 1000;
            }
            // Prix ou montant brut et net côte à côte (« puht.tarif », « puht.net ») : la
            // facture se paie au net, après la remise de la ligne.
            if matches!(*champ, "prix_unitaire_ht" | "montant_ht") {
                if contient_mot(h, "net") {
                    score += 50;
                }
                if ["brut", "tarif", "catalogue"]
                    .iter()
                    .any(|m| contient_mot(h, m))
                {
                    score -= 50;
                }
            }
            if *champ == "quantite" {
                if contient_mot(h, "livree")
                    || contient_mot(h, "liv")
                    || contient_mot(h, "expediee")
                {
                    score += 50;
                }
                if ["commandee", "cde", "cdee", "commande"]
                    .iter()
                    .any(|m| contient_mot(h, m))
                {
                    score -= 60;
                }
            }
            if meilleur.is_none_or(|(_, s)| score > s) {
                meilleur = Some((champ, score));
            }
        }
    }
    meilleur
}

/// Correspondance colonnes → champs d'un tableau.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Correspondance {
    /// Index (dans la grille) de la ligne d'en-tête.
    pub ligne_entete: usize,
    /// Colonne (index à partir de 0) de chaque champ trouvé.
    pub colonnes: BTreeMap<String, usize>,
}

impl Correspondance {
    fn col(&self, champ: &str) -> Option<usize> {
        self.colonnes.get(champ).copied()
    }

    fn a(&self, champ: &str) -> bool {
        self.colonnes.contains_key(champ)
    }
}

/// Champs reconnus d'une ligne prise pour en-tête (chaque champ et chaque colonne une fois).
fn reconnaitre(grille: &Grille, l: usize) -> BTreeMap<String, usize> {
    let Some(r) = grille.lignes.get(l) else {
        return BTreeMap::new();
    };
    let mut candidats: Vec<(i32, usize, &'static str, String)> = r
        .iter()
        .enumerate()
        .filter_map(|(c, v)| match v {
            Valeur::Texte(t) => {
                let h = normaliser(t);
                champ_intitule(&h).map(|(ch, s)| (s, c, ch, h))
            }
            _ => None,
        })
        .collect();
    // Une colonne de remise de la ligne : le prix unitaire gardé est le brut, la remise
    // s'applique dessus (export Phénix, contrôles). Sans elle, le net (`champ_intitule`).
    if candidats.iter().any(|x| x.2 == "remise_taux") {
        for x in candidats.iter_mut().filter(|x| x.2 == "prix_unitaire_ht") {
            if contient_mot(&x.3, "net") {
                x.0 -= 100;
            } else if ["brut", "tarif", "catalogue"]
                .iter()
                .any(|m| contient_mot(&x.3, m))
            {
                x.0 += 100;
            }
        }
    }
    // Partie « UVM » (unité de vente magasin, DISTRIFIL : colonnes sur fond vert « Désignation
    // unitaire », « Qté livrée en UVM », « Prix unitaire net en UVM ») : c'est elle que le
    // magasin vend, elle passe avant la partie produit (demande de Michael, 18 décembre 2026).
    // Son prix est déjà net : la remise de la ligne n'est alors pas reprise.
    let uvm = |h: &str| contient_mot(h, "uvm");
    if candidats
        .iter()
        .any(|x| x.2 == "prix_unitaire_ht" && uvm(&x.3))
    {
        candidats.retain(|x| x.2 != "remise_taux");
    }
    if candidats.iter().any(|x| uvm(&x.3)) {
        for x in candidats.iter_mut() {
            let unitaire = x.2 == "designation" && contient_mot(&x.3, "unitaire");
            if uvm(&x.3) && matches!(x.2, "quantite" | "prix_unitaire_ht") || unitaire {
                x.0 += 2000;
            }
        }
    }
    let mut candidats: Vec<(i32, usize, &'static str)> = candidats
        .into_iter()
        .map(|(s, c, ch, _)| (s, c, ch))
        .collect();
    candidats.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut colonnes = BTreeMap::new();
    let mut prises = Vec::new();
    for (_, c, ch) in candidats {
        if colonnes.contains_key(ch) || prises.contains(&c) {
            continue;
        }
        colonnes.insert(ch.to_string(), c);
        prises.push(c);
    }
    colonnes
}

/// Une correspondance est utilisable : un champ qui nomme l'article et un qui le compte.
fn suffisante(c: &BTreeMap<String, usize>) -> bool {
    let nomme = ["reference", "designation", "gencod"]
        .iter()
        .any(|k| c.contains_key(*k));
    let compte = ["quantite", "colis"].iter().any(|k| c.contains_key(*k));
    nomme && compte
}

/// Ligne d'en-tête reconnue par les intitulés, si elle l'est avec assez de certitude (au moins
/// trois champs, dont un qui nomme l'article et un qui le compte).
pub fn reperer(grille: &Grille) -> Option<Correspondance> {
    let mut meilleure: Option<Correspondance> = None;
    for l in 0..grille.fin_livree().min(ENTETE_CHERCHEE) {
        let colonnes = reconnaitre(grille, l);
        if colonnes.len() >= 3
            && suffisante(&colonnes)
            && meilleure
                .as_ref()
                .is_none_or(|m| colonnes.len() > m.colonnes.len())
        {
            meilleure = Some(Correspondance {
                ligne_entete: l,
                colonnes,
            });
        }
    }
    if let Some(m) = meilleure.as_mut() {
        reference_sans_intitule(grille, m);
        intitules_decales(grille, m);
    }
    meilleure
}

/// Intitulés décalés d'une colonne sur les données (GLAMA « Détail des articles » : « Code » en
/// A, « Désignation » en B fusionnée sur B-E ; en B le code article « COSGLOSSBUNNY01 », en C,
/// sans intitulé, « COSGLOSSBUNNY01 - GLOSS PORTE-CLES… » ; en A rien, ou un extrait du gencod
/// « 0107 ») : quand la colonne « désignation » porte presque toujours un code d'un seul mot, que
/// la colonne d'après, sans intitulé ni champ, porte un texte plus long, et qu'au moins une fois
/// sur deux ce texte commence par le code (ou par son début : « COSVAO106SP » → « COSVAO106 -
/// VERNIS… »), la première est la référence et la seconde la désignation.
fn intitules_decales(grille: &Grille, c: &mut Correspondance) {
    let Some(&d) = c.colonnes.get("designation") else {
        return;
    };
    // Sans intitulé, ou celui de la désignation répété (cellule fusionnée).
    let entete = |k: usize| grille.cellule(c.ligne_entete, k).texte().trim().to_string();
    if c.colonnes.values().any(|k| *k == d + 1)
        || !(entete(d + 1).is_empty() || entete(d + 1) == entete(d))
    {
        return;
    }
    let donnees: Vec<usize> = (c.ligne_entete + 1..grille.lignes.len())
        .filter(|l| !grille.ligne_vide(*l))
        .take(50)
        .collect();
    let (mut avec, mut codes, mut prolongees) = (0, 0, 0);
    for l in &donnees {
        let code = grille.cellule(*l, d).texte();
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        avec += 1;
        let suite = grille.cellule(*l, d + 1).texte();
        let suite = suite.trim();
        // Premier mot de la désignation : le code, ou son début (« COSVAO106SP » →
        // « COSVAO106 - VERNIS… »).
        let mot = suite.split_whitespace().next().unwrap_or("");
        if !code.contains(char::is_whitespace) && suite.len() > code.len() && suite.contains(' ') {
            codes += 1;
        }
        if suite.len() > code.len()
            && (suite.starts_with(code) || (mot.chars().count() >= 3 && code.starts_with(mot)))
        {
            prolongees += 1;
        }
    }
    if avec >= 2 && codes * 10 >= avec * 8 && prolongees * 2 >= avec {
        c.colonnes.insert("reference".into(), d);
        c.colonnes.insert("designation".into(), d + 1);
    }
}

/// Code article sans intitulé (DISTRIFIL : première colonne vide dans l'en-tête, « PE1547.178 »
/// dessous) : pris pour la référence quand aucune colonne ne l'est, que la colonne est libre et
/// que presque toutes les lignes articles y ont un code (sans espace, avec un chiffre).
fn reference_sans_intitule(grille: &Grille, c: &mut Correspondance) {
    if c.a("reference") || c.colonnes.values().any(|v| *v == 0) {
        return;
    }
    let vide = match grille.cellule(c.ligne_entete, 0) {
        Valeur::Vide => true,
        Valeur::Texte(t) => t.trim().is_empty(),
        _ => false,
    };
    if !vide {
        return;
    }
    let Some(q) = c.col("quantite").or(c.col("colis")) else {
        return;
    };
    let lignes: Vec<&Valeur> = (c.ligne_entete + 1..grille.lignes.len())
        .filter(|l| grille.cellule(*l, q).nombre().is_some())
        .map(|l| grille.cellule(l, 0))
        .collect();
    let code = |v: &&Valeur| match v {
        Valeur::Texte(t) => {
            let t = t.trim();
            (3..=25).contains(&t.chars().count())
                && !t.contains(char::is_whitespace)
                && t.chars().any(|ch| ch.is_ascii_digit())
        }
        _ => false,
    };
    let n = lignes.iter().filter(|v| code(v)).count();
    if !lignes.is_empty() && n * 10 >= lignes.len() * 9 {
        c.colonnes.insert("reference".into(), 0);
    }
}

/// Empreinte des intitulés d'une ligne (normalisés, à leur place) : clé d'une correspondance
/// apprise. Rien pour une ligne de moins de deux intitulés.
pub fn empreinte(grille: &Grille, l: usize) -> Option<String> {
    let r = grille.lignes.get(l)?;
    let fin = r.iter().rposition(|v| !v.est_vide())? + 1;
    let intitules: Vec<String> = r[..fin]
        .iter()
        .map(|v| match v {
            Valeur::Texte(t) => normaliser(t),
            Valeur::Vide => String::new(),
            _ => "#".into(),
        })
        .collect();
    if intitules
        .iter()
        .filter(|i| !i.is_empty() && i.as_str() != "#")
        .count()
        < 2
    {
        return None;
    }
    let h = Sha256::digest(intitules.join("|").as_bytes());
    Some(hex::encode(&h[..12]))
}

/// Empreintes des lignes du haut de chaque feuille, pour chercher des correspondances apprises.
pub fn empreintes(grilles: &[Grille]) -> Vec<String> {
    let mut v = Vec::new();
    for g in grilles {
        for l in 0..g.lignes.len().min(ENTETE_CHERCHEE) {
            if let Some(e) = empreinte(g, l)
                && !v.contains(&e)
            {
                v.push(e);
            }
        }
    }
    v
}

/// Correspondance apprise (clé : empreinte de l'en-tête) : seules les colonnes comptent, la
/// ligne d'en-tête est celle qui a cette empreinte dans la feuille.
pub type Apprises = HashMap<String, BTreeMap<String, usize>>;

/// Intitulés de début de ligne qui ne sont pas des articles : totaux, reports, taxes, port.
const HORS_ARTICLES: &[&str] = &[
    "total",
    "totaux",
    "sous total",
    "s total",
    "montant total",
    "net a payer",
    "report",
    "a reporter",
    "base ht",
    "base tva",
    "montant tva",
    "tva",
    "total ttc",
    "net ht",
    "net ttc",
    "frais de port",
    "port",
    "frais de transport",
    "transport",
    "remise globale",
    "remise sur facture",
    "escompte",
    "acompte",
    "reste a payer",
    "montant ht",
    "total ht",
    "montant ttc",
];

/// Titres de la partie d'un bon qui liste les articles pas encore livrés (reliquats).
const TITRES_RELIQUATS: &[&str] = &[
    "back order",
    "back orders",
    "backorder",
    "backorders",
    "on back order",
    "on backorder",
    "items on back order",
    "items on backorder",
    "reliquat",
    "reliquats",
    "en reliquat",
    "articles en reliquat",
    "produits en reliquat",
    "reste a livrer",
    "restant a livrer",
    "articles restant a livrer",
];

/// La ligne (cellules séparées par « ; ») est-elle le titre des reliquats (« ON BACK ORDER »,
/// Puckator) ? Les articles d'après ne sont ni livrés ni facturés. Le titre seul : une phrase
/// qui parle d'un reliquat ne compte pas.
fn titre_reliquats(ligne: &str) -> bool {
    TITRES_RELIQUATS.contains(&normaliser(ligne).as_str())
}

/// Texte gardé d'un tableur (`texte_complet`) coupé au titre des reliquats : ce qui est livré, ce
/// qui ne l'est pas. Rien sans reliquats.
pub fn separer_reliquats(texte: &str) -> Option<(&str, &str)> {
    let mut debut = 0;
    for l in texte.split_inclusive('\n') {
        if titre_reliquats(l) {
            return Some(texte.split_at(debut));
        }
        debut += l.len();
    }
    None
}

fn hors_article(t: &str) -> bool {
    let n = normaliser(t);
    HORS_ARTICLES
        .iter()
        .any(|h| n == *h || n.starts_with(&format!("{h} ")))
}

/// Taux (remise, TVA) : 0,2 pour 20 % (cellule au format pourcentage) devient 20.
fn taux(v: &Valeur) -> Option<Decimal> {
    let (x, pourcent) = match v {
        Valeur::Nombre(f) => (*f, false),
        Valeur::Texte(s) => nombre_texte(s)?,
        _ => return None,
    };
    if !pourcent && x > Decimal::ZERO && x < Decimal::ONE {
        Some(arrondi(x * Decimal::ONE_HUNDRED))
    } else {
        Some(arrondi(x))
    }
}

fn code(v: &Valeur) -> Option<String> {
    match v {
        Valeur::Nombre(f) => Some(nombre_affiche(*f)),
        Valeur::Texte(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn gencod(v: &Valeur) -> Option<String> {
    let s: String = code(v)?.chars().filter(|c| !c.is_whitespace()).collect();
    (s.chars().all(|c| c.is_ascii_digit()) && matches!(s.len(), 8 | 12 | 13 | 14)).then_some(s)
}

fn lettre_colonne(mut c: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s
}

/// Lignes d'articles d'une feuille selon une correspondance. Rend aussi les anomalies (cellules
/// en erreur) et les index (dans la grille) des lignes prises.
fn extraire(grille: &Grille, c: &Correspondance) -> (Vec<Ligne>, Vec<String>, Vec<usize>) {
    let (mut lignes, mut anomalies, mut rangs) = (Vec::new(), Vec::new(), Vec::new());
    let cols_nombres: Vec<usize> = c
        .colonnes
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "reference" | "designation" | "unite" | "gencod"))
        .map(|(_, v)| *v)
        .collect();
    for l in c.ligne_entete + 1..grille.fin_livree() {
        if grille.ligne_vide(l) {
            continue;
        }
        let cell = |champ: &str| c.col(champ).map_or(&Valeur::Vide, |k| grille.cellule(l, k));
        // Libellés de la ligne (hors colonnes de nombres) : total, report, port…
        let r = &grille.lignes[l];
        if r.iter().enumerate().any(|(k, v)| {
            !cols_nombres.contains(&k) && matches!(v, Valeur::Texte(t) if hors_article(t))
        }) {
            continue;
        }
        let reference = code(cell("reference"));
        let designation = code(cell("designation"));
        let gencod_lu = gencod(cell("gencod"));
        if reference.is_none() && designation.is_none() && gencod_lu.is_none() {
            continue;
        }
        let quantite = cell("quantite").nombre();
        let colis = cell("colis").nombre();
        let montant = cell("montant_ht").nombre();
        if quantite.is_none() && colis.is_none() && montant.is_none() {
            // Titre de section, note, en-tête répété : pas un article.
            continue;
        }
        for (champ, k) in &c.colonnes {
            if let Valeur::Erreur(e) = grille.cellule(l, *k) {
                anomalies.push(format!(
                    "cellule {}{} ({champ}) en erreur « {e} » dans la feuille {}",
                    lettre_colonne(*k),
                    l + 1,
                    grille.nom
                ));
            }
        }
        let n = |champ: &str| cell(champ).nombre().map(arrondi);
        let mut ligne = Ligne {
            reference,
            designation,
            quantite: quantite.map(arrondi),
            unite: code(cell("unite")),
            prix_unitaire_ht: n("prix_unitaire_ht"),
            montant_ht: montant.map(arrondi),
            gencod: gencod_lu,
            colis: colis.map(arrondi),
            pcb: n("pcb"),
            remise_taux: taux(cell("remise_taux")),
            taux_tva: taux(cell("taux_tva")),
            deee_ht: n("deee_ht"),
            ecomob_ht: n("ecomob_ht"),
            pv_conseille: n("pv_conseille"),
            ajustements: Default::default(),
            enfants: Vec::new(),
        };
        ligne.normaliser();
        lignes.push(ligne);
        rangs.push(l);
    }
    (lignes, anomalies, rangs)
}

/// Contrôle d'une correspondance (venue des intitulés, apprise ou donnée par Claude) : colonnes
/// existantes et distinctes, au moins une ligne, quantités (et prix) numériques sur un
/// échantillon des lignes qui nomment un article.
pub fn valider(grille: &Grille, c: &Correspondance) -> bool {
    let largeur = grille.largeur();
    if c.ligne_entete >= grille.lignes.len()
        || c.colonnes.values().any(|k| *k >= largeur)
        || c.colonnes.keys().any(|k| !CHAMPS.contains(&k.as_str()))
        || !suffisante(&c.colonnes)
    {
        return false;
    }
    let mut vues: Vec<usize> = c.colonnes.values().copied().collect();
    vues.sort_unstable();
    vues.dedup();
    if vues.len() != c.colonnes.len() {
        return false;
    }
    // Échantillon : les 30 premières lignes qui nomment un article.
    let nomme = |l: usize| {
        ["reference", "designation", "gencod"].iter().any(|k| {
            c.col(k).is_some_and(|col| {
                matches!(grille.cellule(l, col), Valeur::Texte(_) | Valeur::Nombre(_))
            })
        })
    };
    let echantillon: Vec<usize> = (c.ligne_entete + 1..grille.fin_livree())
        .filter(|l| nomme(*l))
        .filter(|l| {
            !grille.lignes[*l]
                .iter()
                .any(|v| matches!(v, Valeur::Texte(t) if hors_article(t)))
        })
        .take(30)
        .collect();
    if echantillon.is_empty() {
        return false;
    }
    let part_numerique = |champ: &str| -> Option<f64> {
        let col = c.col(champ)?;
        let pleines: Vec<&Valeur> = echantillon
            .iter()
            .map(|l| grille.cellule(*l, col))
            .filter(|v| !matches!(v, Valeur::Vide | Valeur::Erreur(_)))
            .collect();
        if pleines.is_empty() {
            return Some(0.0);
        }
        Some(pleines.iter().filter(|v| v.nombre().is_some()).count() as f64 / pleines.len() as f64)
    };
    let compte = if c.a("quantite") { "quantite" } else { "colis" };
    if part_numerique(compte).is_none_or(|p| p < 0.7) {
        return false;
    }
    for champ in ["prix_unitaire_ht", "montant_ht"] {
        if part_numerique(champ).is_some_and(|p| p < 0.7) {
            return false;
        }
    }
    !extraire(grille, c).0.is_empty()
}

/// D'où vient la correspondance des colonnes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origine {
    /// Intitulés reconnus par le code.
    Entete,
    /// Correspondance gardée sur une fiche fournisseur.
    Apprise,
    /// Donnée par Claude pour ce document.
    Claude,
}

impl Origine {
    pub fn code(self) -> &'static str {
        match self {
            Origine::Entete => "entete",
            Origine::Apprise => "apprise",
            Origine::Claude => "claude",
        }
    }
}

/// Tableau d'articles lu dans les cellules.
#[derive(Debug, Clone, PartialEq)]
pub struct TableauLu {
    pub lignes: Vec<Ligne>,
    /// Cellules en erreur dans les colonnes lues.
    pub anomalies: Vec<String>,
    /// Extrait court pour Claude : haut de chaque feuille, en-tête, quelques lignes, zone des
    /// totaux.
    pub extrait: String,
    pub origine: Origine,
    /// Correspondance donnée par Claude, à garder (empreinte, colonnes).
    pub a_garder: Option<(String, BTreeMap<String, usize>)>,
}

impl TableauLu {
    /// Marques de `document.confiance` : lignes lues dans les cellules, origine des colonnes.
    pub fn confiance(&self) -> Value {
        json!({
            LIGNES_SOURCE: "cellules",
            "colonnes_source": self.origine.code(),
            "cellules_en_erreur": self.anomalies.len(),
        })
    }

    /// Consigne ajoutée au prompt de lecture : les lignes sont déjà lues.
    pub fn consigne(&self) -> String {
        format!(
            "\nCe document est un tableur. Ses {} lignes articles ont été lues dans les cellules \
             par le code : le contenu ci-dessus n'en est qu'un extrait (haut de la feuille, \
             en-tête du tableau, premières lignes, zone des totaux). Ne recopie pas les lignes : \
             donne lignes = []. Lis seulement le reste (type, numéro, date, fournisseur, société, \
             numéros de BL, totaux imprimés ; null pour un total absent, sans le calculer).\n",
            self.lignes.len()
        )
    }
}

/// Ce qu'une lecture chiffre : un point par ligne qui a sa quantité, un par ligne qui a son prix
/// ou son montant. Sert à départager deux correspondances de la même feuille.
pub fn chiffrage(lignes: &[Ligne]) -> usize {
    lignes
        .iter()
        .map(|l| {
            usize::from(l.quantite.is_some())
                + usize::from(l.prix_unitaire_ht.is_some() || l.montant_ht.is_some())
        })
        .sum()
}

/// Correspondance trouvée pour une feuille : celle gardée sur une fiche fournisseur, sauf si
/// les intitulés reconnus chiffrent mieux les lignes (une correspondance apprise trop pauvre,
/// sans quantité ni prix, ne masque pas des colonnes maintenant reconnues).
fn correspondance(grille: &Grille, apprises: &Apprises) -> Option<(Correspondance, Origine)> {
    let apprise = (0..grille.fin_livree().min(ENTETE_CHERCHEE)).find_map(|l| {
        let cols = empreinte(grille, l).and_then(|e| apprises.get(&e))?;
        let c = Correspondance {
            ligne_entete: l,
            colonnes: cols.clone(),
        };
        valider(grille, &c).then_some(c)
    });
    let entete = reperer(grille).filter(|c| valider(grille, c));
    match (apprise, entete) {
        (Some(a), Some(e)) => {
            if chiffrage(&extraire(grille, &e).0) > chiffrage(&extraire(grille, &a).0) {
                Some((e, Origine::Entete))
            } else {
                Some((a, Origine::Apprise))
            }
        }
        (Some(a), None) => Some((a, Origine::Apprise)),
        (None, Some(e)) => Some((e, Origine::Entete)),
        (None, None) => None,
    }
}

/// Lit les tableaux d'articles des feuilles (correspondances apprises d'abord, puis intitulés).
/// Rien si aucune feuille n'a de tableau reconnu : Claude peut alors désigner les colonnes
/// (`feuille_a_faire_designer`, `avec_correspondance`), sinon la voie texte reprend.
pub fn lire(grilles: &[Grille], apprises: &Apprises) -> Option<TableauLu> {
    let trouvees: Vec<(usize, Correspondance, Origine)> = grilles
        .iter()
        .enumerate()
        .filter_map(|(i, g)| correspondance(g, apprises).map(|(c, o)| (i, c, o)))
        .collect();
    if trouvees.is_empty() {
        return None;
    }
    let origine = if trouvees.iter().any(|(_, _, o)| *o == Origine::Apprise) {
        Origine::Apprise
    } else {
        Origine::Entete
    };
    Some(assembler(grilles, &trouvees, origine, None))
}

/// Clés d'un article pour reconnaître une feuille qui en reprend une autre : sa référence et
/// son gencod (« - » ou un seul caractère ne comptent pas).
fn cles_article(l: &Ligne) -> impl Iterator<Item = (bool, String)> + '_ {
    [(true, l.reference.as_deref()), (false, l.gencod.as_deref())]
        .into_iter()
        .filter_map(|(r, x)| {
            let x: String = x?
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_uppercase();
            (x.chars().count() >= 2).then_some((r, x))
        })
}

/// Les lignes d'une feuille reprennent-elles celles des feuilles déjà lues ? Oui quand au moins
/// la moitié de ses articles (même référence ou même gencod) y sont déjà : c'est un détail ou
/// un récapitulatif, pas une livraison de plus.
fn reprend_des_articles_lus(lus: &[Ligne], feuille: &[Ligne]) -> bool {
    let deja: std::collections::HashSet<(bool, String)> =
        lus.iter().flat_map(cles_article).collect();
    if deja.is_empty() {
        return false;
    }
    let (mut avec_cle, mut repris) = (0, 0);
    for l in feuille {
        let mut cles = cles_article(l).peekable();
        if cles.peek().is_none() {
            continue;
        }
        avec_cle += 1;
        if cles.any(|k| deja.contains(&k)) {
            repris += 1;
        }
    }
    avec_cle > 0 && repris * 2 >= avec_cle
}

/// Rattache à chaque article déjà lu ses « filles » d'une feuille de détail : les lignes de même
/// référence dont le gencod diffère du sien (sa propre ligne, répétée, est ignorée ; une fille en
/// double n'est gardée qu'une fois). Prix d'achat et PV conseillé de la fille comme le détail les
/// donne (« - » : pas de prix, c'est un assortiment). Les filles d'un article présent plusieurs
/// fois sur le bon vont sur chacune de ses lignes.
fn attacher_enfants(lus: &mut [Ligne], detail: &[Ligne]) {
    let cle = |r: Option<&str>| r.map(normaliser).filter(|r| !r.is_empty());
    for d in detail {
        let (Some(r), Some(g)) = (cle(d.reference.as_deref()), d.gencod.as_deref()) else {
            continue;
        };
        for m in lus
            .iter_mut()
            .filter(|m| cle(m.reference.as_deref()).as_deref() == Some(r.as_str()))
        {
            if m.gencod.as_deref() == Some(g)
                || m.enfants.iter().any(|e| e.gencod.as_deref() == Some(g))
            {
                continue;
            }
            m.enfants.push(super::extraction::Enfant {
                gencod: Some(g.to_string()),
                designation: d.designation.clone(),
                prix_achat_ht: d.prix_unitaire_ht,
                pv_conseille: d.pv_conseille,
            });
        }
    }
}

/// Lot suivi de son détail sur le bon (TENDANCE : « 8816104 SET DE 4 PANIERS … 4 × 20 = 80 »
/// puis 881610401 … 881610404 à 7, 6, 4 et 3, montant vide) : les lignes de détail sont les
/// composants du lot, pas des articles commandés en plus. Une ligne est du détail quand sa
/// référence prolonge celle de la ligne de lot qui la précède, que son montant n'est pas imprimé
/// et que, toutes ensemble, quantité × prix redonnent le montant du lot. Elles passent dans les
/// filles du lot (une fois chacune, avec leur prix) et sortent des lignes.
fn detail_des_lots(lignes: &mut Vec<Ligne>) {
    let cle = |l: &Ligne| {
        l.reference
            .as_deref()
            .map(normaliser)
            .filter(|r| r.len() >= 4)
    };
    let mut i = 0;
    while i < lignes.len() {
        let lot = &lignes[i];
        let (Some(r), Some(m), Some(q)) = (cle(lot), lot.montant_ht, lot.quantite) else {
            i += 1;
            continue;
        };
        if m <= Decimal::ZERO || q <= Decimal::ZERO {
            i += 1;
            continue;
        }
        let mut fin = i + 1;
        let mut somme = Decimal::ZERO;
        while let Some(d) = lignes.get(fin) {
            let prolonge = cle(d).is_some_and(|rd| rd.len() > r.len() && rd.starts_with(&r));
            let (Some(qd), Some(pu)) = (d.quantite, d.prix_unitaire_ht) else {
                break;
            };
            if !prolonge || d.montant_ht.is_some() || qd <= Decimal::ZERO || qd % q != Decimal::ZERO
            {
                break;
            }
            somme += qd * pu;
            fin += 1;
        }
        let tolerance = (m * Decimal::new(5, 3)).max(Decimal::new(5, 2));
        if fin == i + 1 || (somme - m).abs() > tolerance {
            i += 1;
            continue;
        }
        let detail: Vec<Ligne> = lignes.drain(i + 1..fin).collect();
        let lot = &mut lignes[i];
        for d in detail {
            if d.gencod.is_some() && lot.enfants.iter().any(|e| e.gencod == d.gencod) {
                continue;
            }
            lot.enfants.push(super::extraction::Enfant {
                gencod: d.gencod,
                designation: d.designation,
                prix_achat_ht: d.prix_unitaire_ht,
                pv_conseille: d.pv_conseille.filter(|p| *p > Decimal::ZERO),
            });
        }
        i += 1;
    }
}

fn assembler(
    grilles: &[Grille],
    trouvees: &[(usize, Correspondance, Origine)],
    origine: Origine,
    a_garder: Option<(String, BTreeMap<String, usize>)>,
) -> TableauLu {
    let (mut lignes, mut anomalies) = (Vec::new(), Vec::new());
    let mut extrait = String::new();
    for (i, g) in grilles.iter().enumerate() {
        extrait.push_str(&format!("## Feuille {}\n", g.nom));
        match trouvees.iter().find(|(k, _, _)| *k == i) {
            Some((_, c, _)) => {
                let (l, a, rangs) = extraire(g, c);
                if reprend_des_articles_lus(&lignes, &l) {
                    // Détail d'articles déjà lus (JJA « détail gencod fille » : chaque article
                    // du bon, puis ses gencods « filles ») : pas des lignes en plus, mais les
                    // filles de chaque article (composants d'un lot, assortiment).
                    attacher_enfants(&mut lignes, &l);
                    extrait.push_str("(détail des articles des feuilles précédentes : filles rattachées à leur article)\n");
                    continue;
                }
                extrait.push_str(&extrait_feuille(g, c.ligne_entete, &rangs));
                let mut l = l;
                detail_des_lots(&mut l);
                lignes.extend(l);
                anomalies.extend(a);
            }
            None => {
                // Feuille sans tableau d'articles (conditions, récapitulatif) : son début.
                for l in (0..g.lignes.len()).filter(|l| !g.ligne_vide(*l)).take(20) {
                    extrait.push_str(&g.ligne_texte(l));
                    extrait.push('\n');
                }
            }
        }
    }
    let extrait = super::extraction::debut_et_fin(&extrait, EXTRAIT_MAX);
    TableauLu {
        lignes,
        anomalies,
        extrait,
        origine,
        a_garder,
    }
}

fn extrait_feuille(g: &Grille, entete: usize, rangs: &[usize]) -> String {
    let mut s = String::new();
    let pousser = |s: &mut String, l: usize| {
        if !g.ligne_vide(l) {
            s.push_str(&g.ligne_texte(l));
            s.push('\n');
        }
    };
    let debut = entete.saturating_sub(EXTRAIT_HAUT);
    if debut > 0 {
        s.push_str("[... lignes du haut coupées ...]\n");
    }
    for l in debut..=entete {
        pousser(&mut s, l);
    }
    for &l in rangs.iter().take(3) {
        pousser(&mut s, l);
    }
    let derniere = rangs.last().copied().unwrap_or(entete);
    // Lignes non prises au milieu du tableau (sous-totaux, titres) : gardées, elles peuvent
    // porter des montants utiles ; les lignes d'articles, non.
    let milieu: Vec<usize> = (entete + 1..derniere)
        .filter(|l| !rangs.contains(l) && !g.ligne_vide(*l))
        .collect();
    s.push_str(&format!(
        "[... {} lignes articles lues par le code, non recopiées ici ...]\n",
        rangs.len().saturating_sub(3)
    ));
    for l in milieu.into_iter().take(10) {
        pousser(&mut s, l);
    }
    for l in (derniere + 1..g.fin_livree()).take(EXTRAIT_BAS) {
        pousser(&mut s, l);
    }
    s
}

/// Feuille à faire désigner par Claude quand aucune n'a de tableau reconnu : celle qui a le
/// plus de lignes d'au moins trois cellules.
pub fn feuille_a_faire_designer(grilles: &[Grille]) -> Option<usize> {
    grilles
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let n = g
                .lignes
                .iter()
                .filter(|r| r.iter().filter(|v| !v.est_vide()).count() >= 3)
                .count();
            (i, n)
        })
        .filter(|(_, n)| *n >= 2)
        .max_by_key(|(i, n)| (*n, std::cmp::Reverse(*i)))
        .map(|(i, _)| i)
}

/// Les `LIGNES_POUR_CLAUDE` premières lignes non vides d'une feuille, avec leur index.
fn lignes_montrees(g: &Grille) -> Vec<usize> {
    (0..g.lignes.len())
        .filter(|l| !g.ligne_vide(*l))
        .take(LIGNES_POUR_CLAUDE)
        .collect()
}

/// Prompt de la correspondance des colonnes : les premières lignes non vides de la feuille,
/// chaque cellule précédée de sa colonne.
pub fn prompt_correspondance(g: &Grille) -> String {
    let mut p = String::from(
        "Voici les premières lignes non vides d'une feuille de tableur reçue d'un fournisseur \
         (bon de livraison, facture ou avoir). Chaque ligne commence par son numéro, chaque \
         cellule par le numéro de sa colonne entre crochets.\n\n",
    );
    for l in lignes_montrees(g) {
        let r = &g.lignes[l];
        let cellules: Vec<String> = r
            .iter()
            .enumerate()
            .take(40)
            .filter(|(_, v)| !v.est_vide())
            .map(|(c, v)| {
                let t: String = v.texte().chars().take(40).collect();
                format!("[{c}] {t}")
            })
            .collect();
        p.push_str(&format!("ligne {l} : {}\n", cellules.join(" | ")));
    }
    p.push_str(
        "\nDonne ligne_entete = le numéro de la ligne d'en-tête du tableau des articles (celle \
         des intitulés de colonnes), null s'il n'y a pas de tableau d'articles. Pour chaque champ, \
         le numéro de la colonne qui le contient, null si aucune : reference = référence \
         fournisseur de l'article ; gencod = code-barres EAN/GTIN ; designation = libellé ; \
         quantite = quantité livrée ou facturée en unités ; unite ; colis = nombre de colis ou \
         cartons ; pcb = unités par colis ; prix_unitaire_ht = prix unitaire HT ; montant_ht = \
         montant HT de la ligne ; remise_taux = remise de la ligne en % ; taux_tva = taux de \
         TVA ; deee_ht = éco-participation DEEE par unité ; ecomob_ht = éco-mobilier par unité ; \
         pv_conseille = prix de vente conseillé TTC. Une colonne ne sert qu'à un champ.\n",
    );
    p
}

/// Schéma JSON de la réponse de correspondance.
pub fn schema_correspondance() -> Value {
    let colonne = json!({ "type": ["integer", "null"], "minimum": 0 });
    let proprietes: serde_json::Map<String, Value> = CHAMPS
        .iter()
        .map(|c| (c.to_string(), colonne.clone()))
        .collect();
    json!({
        "type": "object",
        "properties": {
            "ligne_entete": { "type": ["integer", "null"], "minimum": 0 },
            "colonnes": {
                "type": "object",
                "properties": proprietes,
                "required": CHAMPS,
                "additionalProperties": false
            }
        },
        "required": ["ligne_entete", "colonnes"],
        "additionalProperties": false
    })
}

/// Correspondance lue dans la réponse de Claude (sortie structurée), si elle désigne une des
/// lignes montrées.
pub fn depuis_reponse(g: &Grille, valeur: &Value) -> Option<Correspondance> {
    let ligne_entete = usize::try_from(valeur.get("ligne_entete")?.as_u64()?).ok()?;
    if !lignes_montrees(g).contains(&ligne_entete) {
        return None;
    }
    let cols = valeur.get("colonnes")?.as_object()?;
    let colonnes = CHAMPS
        .iter()
        .filter_map(|c| {
            let k = cols.get(*c)?.as_u64()?;
            Some((c.to_string(), usize::try_from(k).ok()?))
        })
        .collect();
    Some(Correspondance {
        ligne_entete,
        colonnes,
    })
}

/// Lecture avec la correspondance donnée par Claude pour la feuille `i`, si elle est valide
/// (les autres feuilles reconnues par leurs intitulés sont lues aussi).
pub fn avec_correspondance(
    grilles: &[Grille],
    i: usize,
    c: Correspondance,
    apprises: &Apprises,
) -> Option<TableauLu> {
    let g = grilles.get(i)?;
    if !valider(g, &c) {
        return None;
    }
    let cle = empreinte(g, c.ligne_entete)?;
    let a_garder = Some((cle, c.colonnes.clone()));
    let mut trouvees: Vec<(usize, Correspondance, Origine)> = grilles
        .iter()
        .enumerate()
        .filter(|(k, _)| *k != i)
        .filter_map(|(k, g)| correspondance(g, apprises).map(|(c, o)| (k, c, o)))
        .collect();
    trouvees.push((i, c, Origine::Claude));
    trouvees.sort_by_key(|(k, _, _)| *k);
    Some(assembler(grilles, &trouvees, Origine::Claude, a_garder))
}

/// Texte complet des feuilles (toutes les lignes) : texte gardé du document et contrôle des
/// montants lus par Claude.
pub fn texte_complet(grilles: &[Grille]) -> String {
    let mut s = String::new();
    for g in grilles {
        s.push_str(&format!("## Feuille {}\n", g.nom));
        for l in 0..g.lignes.len() {
            if !g.ligne_vide(l) {
                s.push_str(&g.ligne_texte(l));
                s.push('\n');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::montant::dec;

    fn t(s: &str) -> Valeur {
        texte_ou_erreur(s)
    }

    fn grille(lignes: Vec<Vec<Valeur>>) -> Grille {
        Grille {
            nom: "BL".into(),
            lignes,
        }
    }

    fn n(x: Decimal) -> Valeur {
        Valeur::Nombre(x)
    }

    /// Bon de livraison suivi de ses reliquats, sous un second en-tête aux colonnes décalées.
    fn bl_avec_reliquats(titre: &str) -> Grille {
        grille(vec![
            vec![t("DELIVERY NOTE")],
            [
                "Product Code",
                "Description",
                "In Box/pallet",
                "Quantity",
                "Unit Price",
                "Barcode",
            ]
            .map(t)
            .to_vec(),
            ["AA10", "Ours", "1", "24", "€1.50", "4006381333931"]
                .map(t)
                .to_vec(),
            ["AA11", "Panier", "1, 4", "10", "€2.00", "5901234123457"]
                .map(t)
                .to_vec(),
            vec![t(titre)],
            [
                "Product Code",
                "Due Date",
                "Description",
                "Quantity",
                "Unit Price",
                "Barcode",
            ]
            .map(t)
            .to_vec(),
            [
                "AA12",
                "24/02/2027",
                "Canard",
                "24",
                "€4.00",
                "4012345678901",
            ]
            .map(t)
            .to_vec(),
            ["AA13", "TBC", "Fraise", "12", "€3.00", "9780201379624"]
                .map(t)
                .to_vec(),
        ])
    }

    #[test]
    fn reliquats_d_un_bl_jamais_lus_comme_livres() {
        for titre in [
            "ON BACK ORDER",
            "Back orders :",
            "Reliquats",
            "RESTE À LIVRER",
        ] {
            let lu = lire(&[bl_avec_reliquats(titre)], &Apprises::new()).unwrap();
            let refs: Vec<_> = lu.lignes.iter().map(|l| l.reference.as_deref()).collect();
            assert_eq!(refs, [Some("AA10"), Some("AA11")], "{titre}");
            assert!(!lu.extrait.contains("AA12"), "{titre} : {}", lu.extrait);
        }
    }

    /// Une phrase qui parle de reliquat n'est pas un titre : les articles d'après sont livrés.
    #[test]
    fn note_sur_un_reliquat_ne_coupe_pas_le_tableau() {
        let mut g = bl_avec_reliquats("Le reliquat de la commande 12 est joint à ce bon");
        g.lignes.remove(5);
        let lu = lire(&[g], &Apprises::new()).unwrap();
        assert_eq!(lu.lignes.len(), 4);
    }

    /// BL TENDANCE 26000043849 : le lot puis son détail, références prolongées et montant vide.
    #[test]
    fn detail_d_un_lot_tendance_dans_ses_composants() {
        let r = |rf: &str, des: &str, gencod: &str, q: Decimal, pu: Decimal, m: Valeur| {
            vec![t(rf), t(des), t(gencod), n(dec!(0)), n(q), n(pu), m]
        };
        let bon = grille(vec![
            vec![
                t("REF FOURNISSEUR"),
                t("DESIGNATION"),
                t("GENCOD"),
                t("PVP"),
                t("QTE"),
                t("PU HT"),
                t("Montant à la ligne HT"),
            ],
            r(
                "8816104",
                "SET DE 4 PANIERS",
                "3664323143546",
                dec!(4),
                dec!(20),
                n(dec!(80)),
            ),
            r(
                "881610401",
                "PANIER GM",
                "3664323143553",
                dec!(4),
                dec!(7),
                t(""),
            ),
            r(
                "881610402",
                "PANIER MM",
                "3664323143560",
                dec!(4),
                dec!(6),
                t(""),
            ),
            r(
                "881610403",
                "PANIER PM",
                "3664323143577",
                dec!(4),
                dec!(4),
                t(""),
            ),
            r(
                "881610404",
                "PANIER TPM",
                "3664323143584",
                dec!(4),
                dec!(3),
                t(""),
            ),
            r(
                "91014108",
                "CROCHET METAL",
                "3664323168587",
                dec!(6),
                dec!(1.1),
                n(dec!(6.6)),
            ),
            r(
                "D1452",
                "DISPLAY 9 CAILLEBOTIS",
                "3664323193503",
                dec!(1),
                dec!(76.5),
                n(dec!(76.5)),
            ),
            r(
                "D145201",
                "CAILLEBOTIS",
                "3664323193510",
                dec!(9),
                dec!(8.4989),
                t(""),
            ),
            r(
                "D1452BOX",
                "BOX CAILLEBOTIS",
                "3664323193527",
                dec!(1),
                dec!(0.01),
                t(""),
            ),
            // Référence prolongée mais montant imprimé : un autre article.
            r(
                "D1410",
                "BROSSE WC",
                "3700462490889",
                dec!(20),
                dec!(0.9),
                n(dec!(18)),
            ),
            r(
                "D141002",
                "BROSSE WC BIS",
                "3700462490896",
                dec!(20),
                dec!(0.9),
                n(dec!(18)),
            ),
        ]);
        let lu = lire(&[bon], &Apprises::new()).unwrap();
        let refs: Vec<_> = lu
            .lignes
            .iter()
            .map(|l| l.reference.as_deref().unwrap())
            .collect();
        assert_eq!(refs, ["8816104", "91014108", "D1452", "D1410", "D141002"]);
        let paniers: Vec<_> = lu.lignes[0]
            .enfants
            .iter()
            .map(|e| (e.gencod.as_deref().unwrap(), e.prix_achat_ht))
            .collect();
        assert_eq!(
            paniers,
            [
                ("3664323143553", Some(dec!(7))),
                ("3664323143560", Some(dec!(6))),
                ("3664323143577", Some(dec!(4))),
                ("3664323143584", Some(dec!(3))),
            ]
        );
        assert_eq!(lu.lignes[2].enfants.len(), 2);
        assert!(lu.lignes[1].enfants.is_empty() && lu.lignes[3].enfants.is_empty());
    }

    #[test]
    fn detail_qui_ne_refait_pas_le_lot_garde_en_lignes() {
        let bon = grille(vec![
            vec![
                t("REF"),
                t("DESIGNATION"),
                t("QTE"),
                t("PU HT"),
                t("MONTANT HT"),
            ],
            vec![t("8816104"), t("SET"), n(dec!(4)), n(dec!(20)), n(dec!(80))],
            vec![t("881610401"), t("PANIER"), n(dec!(4)), n(dec!(9)), t("")],
        ]);
        let lu = lire(&[bon], &Apprises::new()).unwrap();
        assert_eq!(lu.lignes.len(), 2);
        assert!(lu.lignes[0].enfants.is_empty());
    }

    /// Lot JJA : le détail donne chaque composant avec son prix d'achat et son PV conseillé ;
    /// la ligne du lot y est répétée (deux fois parfois) et n'est pas une fille.
    #[test]
    fn composants_d_un_lot_jja_rattaches() {
        let entete = |pa: &str| {
            vec![
                t("Référence JJA"),
                t("Désignation"),
                t("Gencod"),
                t("Quantité (en pièces)"),
                t(pa),
                t("PVP"),
            ]
        };
        let bon = Grille {
            nom: "Bon expédition".into(),
            lignes: vec![
                entete("PA HT"),
                vec![
                    t("222968A"),
                    t("MALLE PU BONIE TAUPE X3"),
                    t("3560231320164"),
                    n(dec!(1)),
                    n(dec!(60)),
                    n(dec!(129.97)),
                ],
                vec![
                    t("111534"),
                    t("BOITE FROMAGE PS+BAM"),
                    t("3560238519936"),
                    n(dec!(12)),
                    n(dec!(2.25)),
                    n(dec!(4.99)),
                ],
                vec![
                    t("209777"),
                    t("BTE RONDES NOEL ASS"),
                    t("3560231165802"),
                    n(dec!(24)),
                    n(dec!(1.65)),
                    n(dec!(3.99)),
                ],
            ],
        };
        let fille = |g: &str, d: &str, pa: Decimal, pv: Decimal| {
            vec![t("222968A"), t(d), t(g), n(dec!(1)), n(pa), n(pv)]
        };
        let detail = Grille {
            nom: "détail gencod fille".into(),
            lignes: vec![
                vec![t("DETAIL GENCOD FILLES")],
                entete("PA HT"),
                fille(
                    "3560231320164",
                    "MALLE PU BONIE TAUPE X3",
                    dec!(60),
                    dec!(129.97),
                ),
                fille(
                    "3560231320164",
                    "MALLE PU BONIE TAUPE X3",
                    dec!(60),
                    dec!(129.97),
                ),
                fille("3560231341237", "MALLE L", dec!(27.69), dec!(59.99)),
                fille("3560231341213", "MALLE S", dec!(13.84), dec!(29.99)),
                fille("3560231341220", "MALLE M", dec!(18.46), dec!(39.99)),
                fille("3560231341220", "MALLE M", dec!(18.46), dec!(39.99)),
                vec![
                    t("111534"),
                    t("BOITE FROMAGE PS+BAM"),
                    t("3560238519936"),
                    n(dec!(12)),
                    n(dec!(2.25)),
                    n(dec!(4.99)),
                ],
                vec![
                    t("209777"),
                    t("BTE RONDES NOEL ASS"),
                    t("3560231165802"),
                    n(dec!(24)),
                    n(dec!(1.65)),
                    n(dec!(3.99)),
                ],
                vec![
                    t("209777"),
                    t("ROUGE"),
                    t("3560231323417"),
                    n(dec!(24)),
                    t("-"),
                    t(""),
                ],
                vec![
                    t("209777"),
                    t("PAIN D'EPICE"),
                    t("3560231323424"),
                    n(dec!(24)),
                    t("-"),
                    t(""),
                ],
            ],
        };
        let lu = lire(&[bon, detail], &Apprises::new()).unwrap();
        assert_eq!(lu.lignes.len(), 3);
        // Assortiment : les gencods filles sans prix.
        let a = &lu.lignes[2].enfants;
        assert_eq!(a.len(), 2);
        assert!(a.iter().all(|e| e.prix_achat_ht.is_none()));
        let e = &lu.lignes[0].enfants;
        let vu: Vec<_> = e
            .iter()
            .map(|e| {
                (
                    e.designation.as_deref().unwrap(),
                    e.prix_achat_ht,
                    e.pv_conseille,
                )
            })
            .collect();
        assert_eq!(
            vu,
            [
                ("MALLE L", Some(dec!(27.69)), Some(dec!(59.99))),
                ("MALLE S", Some(dec!(13.84)), Some(dec!(29.99))),
                ("MALLE M", Some(dec!(18.46)), Some(dec!(39.99))),
            ]
        );
        assert!(lu.lignes[1].enfants.is_empty());
    }

    /// BL EasyRé@ (JJA) : feuille « Bon expédition », puis « détail gencod fille » qui reprend
    /// chaque article avec ses gencods « filles » sans prix (« - ») : seules les lignes du bon.
    #[test]
    fn feuille_de_detail_des_articles_ignoree() {
        let bon = Grille {
            nom: "Bon expédition".into(),
            lignes: vec![
                vec![
                    t("Référence JJA"),
                    t("Gencod"),
                    t("Désignation"),
                    t("Quantité (en pièces)"),
                    t("PA HT"),
                    t("Montant total HT"),
                ],
                vec![
                    t("111000"),
                    t("3560238513941"),
                    t("POELE 20 ALU FORGE CARACTERE"),
                    n(dec!(6.0)),
                    n(dec!(5.5)),
                    n(dec!(33.0)),
                ],
                vec![
                    t("111001"),
                    t("3560238513958"),
                    t("POELE 24 ALU FORGE CARACTERE"),
                    n(dec!(6.0)),
                    n(dec!(6.5)),
                    n(dec!(39.0)),
                ],
                vec![
                    t("111534"),
                    t("3560238519936"),
                    t("BOITE FROMAGE PS+BAM"),
                    n(dec!(12.0)),
                    n(dec!(2.25)),
                    n(dec!(27.0)),
                ],
            ],
        };
        let detail = Grille {
            nom: "détail gencod fille".into(),
            lignes: vec![
                vec![t("DETAIL GENCOD FILLES")],
                vec![
                    t("Référence JJA"),
                    t("Désignation"),
                    t("Gencod"),
                    t("Quantité (en pièces)"),
                    t("PA HT"),
                ],
                vec![
                    t("111001"),
                    t("POELE 24 ALU FORGE CARACTERE"),
                    t("3560238513958"),
                    n(dec!(6.0)),
                    n(dec!(6.5)),
                ],
                vec![
                    t("111001"),
                    t("POELE 24 CARACTERE SPECIFIQUE CUSTOMERS RAVATE"),
                    t("3560238714317"),
                    n(dec!(6.0)),
                    t("-"),
                ],
                vec![
                    t("111000"),
                    t("POELE 20 ALU FORGE CARACTERE"),
                    t("3560238513941"),
                    n(dec!(6.0)),
                    n(dec!(5.5)),
                ],
                vec![
                    t("111000"),
                    t("POELE 20 CARACTERE SPECIFIQUE CUSTOMERS RAVATE"),
                    t("3560238714232"),
                    n(dec!(6.0)),
                    t("-"),
                ],
                vec![
                    t("111534"),
                    t("BOITE FROMAGE PS+BAM"),
                    t("3560238519936"),
                    n(dec!(12.0)),
                    n(dec!(2.25)),
                ],
            ],
        };
        let lu = lire(&[bon.clone(), detail], &Apprises::new()).unwrap();
        assert_eq!(lu.lignes.len(), 3);
        assert!(lu.lignes.iter().all(|l| l.prix_unitaire_ht.is_some()));
        // Trop de prix « - » : la feuille n'est pas reconnue comme un tableau, rien n'est
        // rattaché (voir `composants_d_un_lot_jja_rattaches` pour un détail reconnu).
        assert!(lu.lignes.iter().all(|l| l.enfants.is_empty()));
        // Deux feuilles d'articles différents : les deux sont lues.
        let autre = Grille {
            nom: "Suite".into(),
            lignes: vec![
                vec![
                    t("Référence JJA"),
                    t("Gencod"),
                    t("Désignation"),
                    t("Quantité (en pièces)"),
                    t("PA HT"),
                    t("Montant total HT"),
                ],
                vec![
                    t("200001"),
                    t("3560238500002"),
                    t("VASE"),
                    n(dec!(2.0)),
                    n(dec!(4.0)),
                    n(dec!(8.0)),
                ],
                vec![
                    t("111000"),
                    t("3560238513941"),
                    t("POELE 20 ALU FORGE CARACTERE"),
                    n(dec!(6.0)),
                    n(dec!(5.5)),
                    n(dec!(33.0)),
                ],
                vec![
                    t("200003"),
                    t("3560238500026"),
                    t("BOL"),
                    n(dec!(4.0)),
                    n(dec!(1.0)),
                    n(dec!(4.0)),
                ],
            ],
        };
        assert_eq!(
            lire(&[bon, autre], &Apprises::new()).unwrap().lignes.len(),
            6
        );
    }

    #[test]
    fn nombres_en_texte() {
        assert_eq!(nombre_texte("1 234,56"), Some((dec!(1234.56), false)));
        assert_eq!(nombre_texte("1.234,56 €"), Some((dec!(1234.56), false)));
        assert_eq!(nombre_texte("1,234.56"), Some((dec!(1234.56), false)));
        assert_eq!(nombre_texte("20 %"), Some((dec!(20.0), true)));
        assert_eq!(nombre_texte("(12,00)"), Some((dec!(-12.0), false)));
        assert_eq!(nombre_texte("12,00-"), Some((dec!(-12.0), false)));
        assert_eq!(nombre_texte("A12"), None);
        assert_eq!(nombre_texte("2026-11-12"), None);
        assert_eq!(nombre_texte("-"), None);
    }

    /// Détail Excel CMP : « Code douanier » avant « Réf de base », « Poids Colis » (kg),
    /// « Ecotaxe unitaire » et « Ecotaxe » (de la ligne).
    #[test]
    fn tableur_cmp_poids_douane_ecotaxe() {
        let g = grille(vec![
            vec![
                t("Produit"),
                t("Libellé produit"),
                t("Code douanier"),
                t("Réf de base"),
                t("GENCOD"),
                t("Poids Colis"),
                t("PCB"),
                t("Qté facturée"),
                t("Prix unitaire"),
                t("Ecotaxe unitaire"),
                t("Ecotaxe"),
            ],
            vec![
                t("AN6100"),
                t("JEU INTERACTIF FLEUR POUR CHAT M24"),
                t("3926909790"),
                t("AN6100"),
                t("3664944735311"),
                n(dec!(4.0)),
                n(dec!(24)),
                n(dec!(24)),
                n(dec!(1.75)),
                n(dec!(0.02)),
                n(dec!(0.48)),
            ],
        ]);
        let lu = lire(&[g], &Apprises::new()).unwrap();
        let l = &lu.lignes[0];
        assert_eq!(l.reference.as_deref(), Some("AN6100"));
        assert_eq!(l.quantite, Some(dec!(24)));
        assert_eq!(
            l.colis, None,
            "le poids du colis n'est pas un nombre de colis"
        );
        assert_eq!(l.deee_ht, Some(dec!(0.02)), "écotaxe par unité");
    }

    #[test]
    fn intitules_reconnus() {
        assert_eq!(normaliser(" Qté. livrée "), "qte livree");
        assert_eq!(champ_intitule("qte livree").unwrap().0, "quantite");
        assert_eq!(champ_intitule("p u ht").unwrap().0, "prix_unitaire_ht");
        assert_eq!(champ_intitule("montant tva"), None);
        assert_eq!(champ_intitule("taux tva").unwrap().0, "taux_tva");
        assert_eq!(champ_intitule("code ean").unwrap().0, "gencod");
        assert_eq!(champ_intitule("nb colis").unwrap().0, "colis");
        // Tableur « pivot » de JJA : Nb_pieces, Montant_DEEE, Montant_Ecomobilier.
        assert_eq!(
            champ_intitule(&normaliser("Nb_pieces")).unwrap().0,
            "quantite"
        );
        assert_eq!(
            champ_intitule(&normaliser("Montant_DEEE")).unwrap().0,
            "deee_ht"
        );
        assert_eq!(
            champ_intitule(&normaliser("Montant_Ecomobilier"))
                .unwrap()
                .0,
            "ecomob_ht"
        );
        assert_eq!(champ_intitule(&normaliser("Nb_Colis")).unwrap().0, "colis");
        assert_eq!(champ_intitule(&normaliser("Colisage")).unwrap().0, "pcb");
        assert_eq!(
            champ_intitule("prix de vente conseille").unwrap().0,
            "pv_conseille"
        );
        let g = grille(vec![vec![
            t("Réf."),
            t("Libellé"),
            t("Qté cdée"),
            t("Qté livrée"),
            t("P.U. HT"),
        ]]);
        let c = reconnaitre(&g, 0);
        assert_eq!(c.get("quantite"), Some(&3));
        assert_eq!(c.get("prix_unitaire_ht"), Some(&4));
    }

    /// Détail Excel METALTEX (FAC2612MTX0297) : « puht.tarif » (brut), « puht.net » (après la
    /// remise de la ligne), « mtht.net ». La facture se paie au net : le prix brut pris à sa
    /// place faisait sonner « prix changé » contre le BL (1,44 facturé, 0,92 au BL).
    #[test]
    fn prix_net_metaltex() {
        let g = grille(vec![
            vec![
                t("fac.num"),
                t("bl.num"),
                t("cde.client"),
                t("référence"),
                t("désignation"),
                t("ean13"),
                t("ref.douane"),
                t("SPCB"),
                t("qte"),
                t("puht.tarif"),
                t("puht.net"),
                t("mtht.net"),
                t("ecomob"),
            ],
            vec![
                t("FAC2612MTX0297"),
                t("LIV2612MTX0328"),
                t("WEA.2100000000611"),
                t("11160714080"),
                t("Passoire plast tamis fin Ø7cm"),
                t("8002521116071"),
                t("3924100090"),
                n(dec!(5)),
                n(dec!(5)),
                n(dec!(1.44)),
                n(dec!(0.92)),
                n(dec!(4.6)),
                t(""),
            ],
        ]);
        let c = reperer(&g).unwrap();
        assert_eq!(c.col("prix_unitaire_ht"), Some(10));
        assert_eq!(c.col("montant_ht"), Some(11));
        assert_eq!(c.col("reference"), Some(3));
        let lu = lire(std::slice::from_ref(&g), &Apprises::new()).unwrap();
        assert_eq!(lu.lignes[0].prix_unitaire_ht, Some(dec!(0.92)));
        assert_eq!(lu.lignes[0].montant_ht, Some(dec!(4.6)));
        assert_eq!(lu.lignes[0].quantite, Some(dec!(5)));

        // Prix brut, remise et prix net : le brut reste, la remise s'applique dessus.
        let g = grille(vec![vec![
            t("Réf."),
            t("Qté"),
            t("Prix brut"),
            t("Remise %"),
            t("Prix net"),
            t("Montant net HT"),
        ]]);
        let c = reconnaitre(&g, 0);
        assert_eq!(c.get("prix_unitaire_ht"), Some(&2));
        assert_eq!(c.get("remise_taux"), Some(&3));
        assert_eq!(c.get("montant_ht"), Some(&5));
        // Sans remise : le net.
        let g = grille(vec![vec![
            t("Réf."),
            t("Qté"),
            t("Prix brut"),
            t("Prix net"),
        ]]);
        assert_eq!(reconnaitre(&g, 0).get("prix_unitaire_ht"), Some(&3));
    }

    /// BL JJA : « Code produit éco-mobilier » est un code (2020…), pas l'éco-mobilier HT.
    #[test]
    fn code_eco_mobilier_pas_un_montant() {
        assert_ne!(
            champ_intitule(&normaliser("Code produit éco-mobilier")).map(|c| c.0),
            Some("ecomob_ht")
        );
        assert_eq!(champ_intitule(&normaliser("ECOMOB TTC ")), None);
        let g = grille(vec![vec![
            t("Référence JJA"),
            t("Désignation"),
            t("Quantité\n(en pièces)"),
            t("PA HT"),
            t("DEEE HT"),
            t("ECOMOB HT "),
            t("DEEE TTC"),
            t("ECOMOB TTC "),
            t("Code produit éco-mobilier"),
        ]]);
        let c = reconnaitre(&g, 0);
        assert_eq!(c.get("deee_ht"), Some(&4));
        assert_eq!(c.get("ecomob_ht"), Some(&5));
    }

    #[test]
    fn erreurs_pourcentages_et_totaux() {
        let g = grille(vec![
            vec![t("Fournisseur Durand"), Valeur::Vide],
            vec![
                t("Code"),
                t("Désignation"),
                t("Qté"),
                t("PU HT"),
                t("Remise"),
                t("TVA"),
            ],
            vec![
                t("A1"),
                t("Vase"),
                Valeur::Nombre(dec!(2.0)),
                Valeur::Nombre(dec!(10.5)),
                Valeur::Nombre(dec!(0.1)),
                Valeur::Nombre(dec!(0.2)),
            ],
            vec![Valeur::Vide, t("ARTS DE LA TABLE")],
            vec![
                t("A2"),
                t("Bol"),
                Valeur::Nombre(dec!(3.0)),
                Valeur::Erreur("#REF!".into()),
                t("5 %"),
                t("20"),
            ],
            vec![
                Valeur::Vide,
                t("Sous-total rayon"),
                Valeur::Nombre(dec!(5.0)),
            ],
            vec![
                t("Total HT"),
                Valeur::Vide,
                Valeur::Vide,
                Valeur::Nombre(dec!(36.0)),
            ],
        ]);
        let lu = lire(std::slice::from_ref(&g), &Apprises::new()).unwrap();
        assert_eq!(lu.origine, Origine::Entete);
        assert_eq!(lu.lignes.len(), 2);
        assert_eq!(lu.lignes[0].remise_taux, Some(dec!(10.0)));
        assert_eq!(lu.lignes[0].taux_tva, Some(dec!(20.0)));
        assert_eq!(lu.lignes[1].prix_unitaire_ht, None);
        assert_eq!(lu.lignes[1].remise_taux, Some(dec!(5.0)));
        assert_eq!(lu.anomalies.len(), 1);
        assert!(lu.anomalies[0].contains("D5"), "{:?}", lu.anomalies);
        assert!(lu.extrait.contains("Total HT"), "{}", lu.extrait);
    }

    #[test]
    fn sans_entete_reconnue_rien() {
        let g = grille(vec![
            vec![t("X1"), t("Colonne bizarre"), t("Truc")],
            vec![t("A1"), t("Vase"), Valeur::Nombre(dec!(2.0))],
        ]);
        assert!(lire(std::slice::from_ref(&g), &Apprises::new()).is_none());
        assert_eq!(feuille_a_faire_designer(std::slice::from_ref(&g)), Some(0));
        let c = Correspondance {
            ligne_entete: 0,
            colonnes: [
                ("reference".to_string(), 0),
                ("designation".into(), 1),
                ("quantite".into(), 2),
            ]
            .into_iter()
            .collect(),
        };
        let lu =
            avec_correspondance(std::slice::from_ref(&g), 0, c.clone(), &Apprises::new()).unwrap();
        assert_eq!(lu.lignes.len(), 1);
        let (cle, cols) = lu.a_garder.unwrap();
        // La correspondance apprise sert ensuite sans Claude.
        let apprises: Apprises = [(cle, cols)].into_iter().collect();
        let lu = lire(std::slice::from_ref(&g), &apprises).unwrap();
        assert_eq!(lu.origine, Origine::Apprise);
        // Une correspondance qui prend du texte pour une quantité est refusée.
        let mauvaise = Correspondance {
            ligne_entete: 0,
            colonnes: [("reference".to_string(), 0), ("quantite".into(), 1)]
                .into_iter()
                .collect(),
        };
        assert!(!valider(&g, &mauvaise));
    }

    /// BL en anglais (Polyflame) : en-tête de l'expédition en ligne 1, en-tête des articles en
    /// ligne 3 (Item, Description, Quantity, Price, EAN Product, EAN Inner), prix « ,25 ».
    #[test]
    fn entete_anglais_polyflame() {
        let csv = "Grpd PT no;DC;Debtor;Name;Delivery name;Shipment date;Nb colis\n\
1136888;RFR3;413728;FRODIS;FOIRFOUILLE FROUARD;30/11/26;52\n\
;;PT;SO;Line;Item;Description;Quantity;Price;Nb cart;EAN Product;EAN Inner\n\
;;1054366;798491;1;40009708;PROF TRANSPARENT REFIL ROUND FLINT DL-25;25;,25;,025;3661075377229;3661075377236\n\
;;1054366;798491;2;40804530;PROF ZEN TRANSPARENT FR - 4PCS;12;,79;,1666666667;3661075208318;3661075208325\n";
        let g = grille_csv(csv.as_bytes());
        let c = reperer(&g).expect("en-tête reconnu");
        assert_eq!(c.ligne_entete, 2);
        assert_eq!(c.col("reference"), Some(5));
        assert_eq!(c.col("quantite"), Some(7));
        assert_eq!(c.col("prix_unitaire_ht"), Some(8));
        assert_eq!(c.col("gencod"), Some(10));
        let lu = lire(&[g], &Apprises::new()).expect("lignes lues");
        assert_eq!(lu.lignes.len(), 2);
        assert_eq!(lu.lignes[0].quantite, Some(Decimal::from(25)));
        assert_eq!(lu.lignes[0].prix_unitaire_ht, Some(Decimal::new(25, 2)));
    }

    #[test]
    fn schema_et_reponse() {
        let g = grille(vec![
            vec![t("a"), t("b")],
            vec![t("A1"), Valeur::Nombre(dec!(2.0))],
        ]);
        let s = schema_correspondance();
        assert_eq!(
            s["properties"]["colonnes"]["required"]
                .as_array()
                .unwrap()
                .len(),
            CHAMPS.len()
        );
        let r = json!({ "ligne_entete": 0, "colonnes": { "reference": 0, "quantite": 1, "designation": null } });
        let c = depuis_reponse(&g, &r).unwrap();
        assert_eq!(c.colonnes.len(), 2);
        assert!(depuis_reponse(&g, &json!({ "ligne_entete": 7, "colonnes": {} })).is_none());
        assert!(prompt_correspondance(&g).contains("ligne 1 : [0] A1 | [1] 2"));
    }

    #[test]
    fn distrifil_partie_uvm_prise_avant_la_partie_produit() {
        // BL DISTRIFIL en Excel : la partie sur fond vert (UVM) est celle de la trame.
        let csv = ";Désignation produit;EAN;Quantité livrée;Prix brut produit;Remise;Prix net produit;Total ligne;Désignation unitaire;Qté livrée en UVM;Prix unitaire net en UVM\n\
            BS.45313;Bouton : 20mm : x4 : Corozo;4008039453138;2;2.00;0.2;1.60;3.20;Carte 4 boutons 20 mm;8;0.40\n\
            PE1547.178;Pelote de fil à tricoter : 100g : x1;3660579880136;15;2.13;0.25;1.5975;23.9625;Pelote de fil à tricoter Holy;15;1.5975\n";
        let g = grille_csv(csv.as_bytes());
        let c = reperer(&g).expect("en-tête reconnu");
        assert_eq!(c.col("designation"), Some(8));
        assert_eq!(c.col("quantite"), Some(9));
        assert_eq!(c.col("prix_unitaire_ht"), Some(10));
        assert_eq!(c.col("remise_taux"), None);
        assert_eq!(c.col("montant_ht"), Some(7));
        let lu = lire(&[g], &Apprises::new()).expect("tableau lu");
        let l = &lu.lignes[0];
        assert_eq!(l.designation.as_deref(), Some("Carte 4 boutons 20 mm"));
        assert_eq!(l.quantite, Some(dec!(8)));
        assert_eq!(l.prix_unitaire_ht, Some(dec!(0.40)));
        assert_eq!(l.montant_ht, Some(dec!(3.20)));
        assert_eq!(l.gencod.as_deref(), Some("4008039453138"));
        // Code article en première colonne, sans intitulé.
        assert_eq!(l.reference.as_deref(), Some("BS.45313"));
    }
}
