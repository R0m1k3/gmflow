//! Appel de lecture à Claude : prompt, schéma JSON de la réponse et contrôle de la réponse.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::societe::SocieteRef;
use crate::montant::{self, Decimal, centimes, dec};

pub const TYPES: &[&str] = &["facture", "avoir", "bl", "relance", "devis", "autre"];

/// Longueur maximale du texte d'un document envoyé à Claude.
pub const TEXTE_MAX: usize = 20_000;

/// Lignes articles gardées par document (les suivantes sont ignorées).
pub const LIGNES_MAX: usize = 200;

/// Clé de `document.confiance` : la lecture n'a pas tout pris (texte ou tableur coupé, plus de
/// `LIGNES_MAX` lignes), des lignes articles peuvent manquer. Les totaux d'un BL ne sont alors
/// pas calculés depuis ses lignes, ni les lignes comparées entre facture et BL.
pub const LIGNES_TRONQUEES: &str = "lignes_tronquees";

pub const PROMPT_SYSTEME: &str = "Tu lis des documents reçus par mail par des magasins : factures, \
avoirs, bons de livraison (BL), relances, devis. Tu réponds uniquement avec la sortie structurée \
demandée, selon le schéma. Seuls les factures, avoirs et bons de livraison nous intéressent : \
un relevé, une commande, un devis, une relance, un catalogue, un tarif ou tout autre document est de type « autre » \
(« devis » ou « relance » s'ils le sont clairement). Tu n'inventes rien : un champ absent ou illisible vaut null. Les dates \
sont au format AAAA-MM-JJ, les montants en euros avec un point décimal. La confiance de chaque \
champ va de 0 (deviné) à 1 (lu sans ambiguïté).";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Fournisseur {
    pub nom: Option<String>,
    pub siret: Option<String>,
    pub tva: Option<String>,
    /// Enseigne ou maison mère vue en en-tête ou en logo (« U10 »). Absent des anciennes
    /// réponses : null.
    #[serde(default)]
    pub groupe: Option<String>,
    /// Société, marque, département ou division qui a réellement vendu ou livré, quand le
    /// document la distingue du groupe (« Dép. : L3C »).
    #[serde(default)]
    pub entite: Option<String>,
}

/// Ligne article d'un BL ou d'une facture.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Ligne {
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(default)]
    pub quantite: Option<Decimal>,
    #[serde(default)]
    pub unite: Option<String>,
    #[serde(default)]
    pub prix_unitaire_ht: Option<Decimal>,
    #[serde(default)]
    pub montant_ht: Option<Decimal>,
    /// Code-barres EAN / GTIN de l'article (8, 12, 13 ou 14 chiffres).
    #[serde(default)]
    pub gencod: Option<String>,
    /// Nombre de colis (cartons) livrés.
    #[serde(default)]
    pub colis: Option<Decimal>,
    /// Unités par colis (PCB, colisage).
    #[serde(default)]
    pub pcb: Option<Decimal>,
    /// Remise de la ligne en % (« 5 » pour 5 %).
    #[serde(default)]
    pub remise_taux: Option<Decimal>,
    /// Taux de TVA de la ligne en % quand le document le précise.
    #[serde(default)]
    pub taux_tva: Option<Decimal>,
    /// Éco-participation DEEE (équipements électriques) HT, par unité.
    #[serde(default)]
    pub deee_ht: Option<Decimal>,
    /// Éco-mobilier (Ecomaison, éco-participation meubles) HT, par unité.
    #[serde(default)]
    pub ecomob_ht: Option<Decimal>,
    /// Prix de vente conseillé TTC imprimé par le fournisseur.
    #[serde(default)]
    pub pv_conseille: Option<Decimal>,
    /// Ce que le code a changé à la valeur lue (colonne `ligne_document.ajustements`).
    #[serde(default, skip_serializing_if = "Trace::est_vide")]
    pub ajustements: Trace,
    /// Articles « filles » de la ligne donnés par le fournisseur (JJA : feuille « détail gencod
    /// fille ») : composants d'un lot ou gencods d'un assortiment (colonne
    /// `ligne_document.enfants`). Vide pour les autres.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enfants: Vec<Enfant>,
}

/// Article « fille » d'une ligne, tel que le fournisseur le donne. Avec un prix d'achat, c'est un
/// composant de lot ; sans prix, un autre gencod du même article (assortiment).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Enfant {
    #[serde(default)]
    pub gencod: Option<String>,
    #[serde(default)]
    pub designation: Option<String>,
    #[serde(default)]
    pub prix_achat_ht: Option<Decimal>,
    #[serde(default)]
    pub pv_conseille: Option<Decimal>,
}

/// Une valeur lue que le code a remplacée : la règle, le champ, la valeur lue et la valeur
/// retenue. La première entrée d'un champ donne ce que le document (ou Claude) disait.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Ajustement {
    pub regle: String,
    pub champ: String,
    pub avant: Option<Decimal>,
    pub apres: Option<Decimal>,
}

/// Règles des ajustements (`Ajustement::regle`), expliquées dans `docs/trace-valeurs.md`.
pub mod regle {
    /// Quantité imprimée en colis : quantité = colis × conditionnement.
    pub const COLIS_X_PCB: &str = "colis_x_pcb";
    /// Quantité non entière ou égale au montant : quantité = montant ÷ prix unitaire.
    pub const MONTANT_SUR_PRIX: &str = "montant_sur_prix";
    /// Colis ou conditionnement non entier : oublié.
    pub const NON_ENTIER: &str = "non_entier";
    /// Colis × conditionnement ne donne pas la quantité facturée : la quantité fait foi.
    pub const QUANTITE_FAIT_FOI: &str = "quantite_fait_foi";
    /// La colonne lue comme montant était le prix : montant = prix × quantité.
    pub const PRIX_X_QUANTITE: &str = "prix_x_quantite";
    /// Montant absent du document : calculé (quantité × prix unitaire).
    pub const MONTANT_CALCULE: &str = "montant_calcule";
    /// Valeur impossible pour sa colonne (trop grande, code pris pour un montant) : oubliée.
    pub const HORS_LIMITES: &str = "hors_limites";
    /// Éco-participation du détail Excel donnée pour la ligne entière (somme des lignes +
    /// éco = HT de la facture) : ramenée à l'unité (÷ quantité).
    pub const ECO_PAR_LIGNE: &str = "eco_par_ligne";
    /// Prix unitaire lu qui n'est imprimé nulle part et ne donne pas le montant de la ligne :
    /// remplacé par le prix imprimé (montant ÷ quantité).
    pub const PRIX_IMPRIME: &str = "prix_imprime";
    /// Éco-participation unitaire lue avec plus de 2 décimales (total ÷ quantité) alors que le
    /// document imprime l'éco unitaire : le prix imprimé est pris tel quel.
    pub const ECO_IMPRIMEE: &str = "eco_imprimee";
    /// Quantité en poids (kg) alors que le document imprime sous la ligne le nombre d'unités et
    /// leur prix (« 10 pelotes à 0,70 € ») : ces valeurs imprimées sont prises.
    pub const UNITES_IMPRIMEES: &str = "unites_imprimees";
    /// Article sans quantité lue (gratuit : prix 0,00) alors que le document en imprime une.
    pub const QUANTITE_IMPRIMEE: &str = "quantite_imprimee";
    /// Taxe par unité imprimée sous l'article (« Taxe: Taxe sucre 0,0204€ … 0,96 », LIDIS) :
    /// ajoutée au prix unitaire et au montant de la ligne (le prix d'achat la comprend).
    pub const TAXE_UNITAIRE: &str = "taxe_unitaire";
    /// Taux de TVA donné par un code sur la ligne (« 1 », « 2 ») que le tableau « Ventilation /
    /// code TVA » traduit : le taux du code, retrouvé sur les bases et la TVA de la pièce.
    pub const TVA_PAR_CODE: &str = "tva_par_code";
    /// Gencod lu à la clé de contrôle fausse : remplacé par le gencod valide imprimé qui n'en
    /// diffère que d'un ou deux chiffres (valeurs notées en nombre).
    pub const GENCOD_IMPRIME: &str = "gencod_imprime";
}

/// Les ajustements d'une ligne. Deux lignes qui ne diffèrent que par leur trace sont égales
/// (les comparaisons de lignes portent sur ce qui est lu).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Trace(pub Vec<Ajustement>);

impl Trace {
    pub fn est_vide(&self) -> bool {
        self.0.is_empty()
    }
}

impl PartialEq for Trace {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Ligne {
    /// Note un ajustement (rien si la valeur n'a pas changé).
    pub fn noter(
        &mut self,
        regle: &str,
        champ: &str,
        avant: Option<Decimal>,
        apres: Option<Decimal>,
    ) {
        if avant != apres {
            self.ajustements.0.push(Ajustement {
                regle: regle.into(),
                champ: champ.into(),
                avant,
                apres,
            });
        }
    }

    /// Ligne qui ne nomme aucun article (ni référence, ni désignation, ni gencod) : rien à
    /// garder, même si des nombres y sont lus (récapitulatif douanier en fin de facture
    /// Pyramid : « 4911990000 UK 374 … 702.25 » lu comme une ligne sans article).
    pub fn vide(&self) -> bool {
        let rien = |s: &Option<String>| s.as_deref().is_none_or(|v| v.trim().is_empty());
        rien(&self.reference) && rien(&self.designation) && rien(&self.gencod)
    }
}

/// Lignes utiles, au plus `LIGNES_MAX`.
pub fn lignes_utiles(lignes: Vec<Ligne>) -> Vec<Ligne> {
    lignes
        .into_iter()
        .filter(|l| !l.vide())
        .take(LIGNES_MAX)
        .collect()
}

/// Éco-participation par unité plausible : jamais 1 000 € ou plus (au-delà, c'est un code lu
/// à sa place, comme le « Code produit éco-mobilier » 2020… des tableurs JJA).
pub const ECO_UNITAIRE_MAX: Decimal = dec!(1000);

fn eco_unitaire(v: Decimal) -> Option<Decimal> {
    montant::prix(v).filter(|x| x.abs() < ECO_UNITAIRE_MAX)
}

/// Taux de TVA d'une ligne qui ne le précise pas.
pub const TVA_PAR_DEFAUT: Decimal = dec!(20);

impl Ligne {
    /// Arrondit chaque nombre à la précision de sa colonne (`ligne_document`) ; un nombre qui
    /// n'y tient pas est oublié. À faire une fois, à l'entrée (réponse de Claude, tableur).
    pub fn normaliser(&mut self) {
        // « ---->8621295 » (LUANCE) : composant d'un présentoir, sa référence sans la flèche.
        if let Some(r) = self.reference.as_deref().and_then(reference_sans_fleche) {
            self.reference = Some(r);
        }
        let b = |v: &mut Option<Decimal>, f: fn(Decimal) -> Option<Decimal>| {
            *v = v.and_then(f);
        };
        let avant = [
            self.quantite,
            self.prix_unitaire_ht,
            self.montant_ht,
            self.colis,
            self.pcb,
            self.deee_ht,
            self.ecomob_ht,
        ];
        b(&mut self.quantite, montant::quantite);
        b(&mut self.prix_unitaire_ht, montant::prix);
        b(&mut self.montant_ht, montant::montant);
        b(&mut self.colis, montant::quantite);
        b(&mut self.pcb, montant::quantite);
        b(&mut self.remise_taux, montant::taux_ligne);
        b(&mut self.taux_tva, montant::taux);
        b(&mut self.deee_ht, eco_unitaire);
        b(&mut self.ecomob_ht, eco_unitaire);
        b(&mut self.pv_conseille, montant::prix);
        for (champ, lu, garde) in [
            ("quantite", avant[0], self.quantite),
            ("prix_unitaire_ht", avant[1], self.prix_unitaire_ht),
            ("montant_ht", avant[2], self.montant_ht),
            ("colis", avant[3], self.colis),
            ("pcb", avant[4], self.pcb),
            ("deee_ht", avant[5], self.deee_ht),
            ("ecomob_ht", avant[6], self.ecomob_ht),
        ] {
            if lu.is_some() && garde.is_none() {
                self.noter(regle::HORS_LIMITES, champ, lu, None);
            }
        }
        self.recaler_quantite_en_colis();
        self.recaler_quantite_entiere();
        self.accorder_colis();
    }

    /// Article vendu au poids, à la longueur, à la surface ou au volume (unité kg, m, L, m²…,
    /// ou « à la coupe », « au mètre », « au kg » dans la désignation) : seule sorte d'article
    /// dont la quantité peut ne pas être un nombre entier.
    pub fn vendu_a_la_mesure(&self) -> bool {
        const UNITES: &[&str] = &[
            "kg",
            "kgs",
            "kgm",
            "kilo",
            "kilos",
            "kilogramme",
            "kilogrammes",
            "g",
            "gr",
            "grm",
            "gramme",
            "grammes",
            "t",
            "tonne",
            "tonnes",
            "m",
            "mtr",
            "metre",
            "metres",
            "ml",
            "mlt",
            "cm",
            "mm",
            "m2",
            "mtk",
            "m3",
            "mtq",
            "l",
            "lt",
            "ltr",
            "litre",
            "litres",
            "cl",
        ];
        const MOTS: &[&str] = &[
            "a la coupe",
            "au metre",
            "au kg",
            "au kilo",
            "au poids",
            "au litre",
            "en vrac",
            "le metre",
            "le kg",
            "par metre",
            "par kg",
            "metre lineaire",
            "/kg",
        ];
        let simple = |s: &str| {
            s.to_lowercase()
                .replace(['é', 'è', 'ê'], "e")
                .replace('à', "a")
                .replace('²', "2")
                .replace('³', "3")
                .replace('.', "")
        };
        let unite = self.unite.as_deref().map(simple).unwrap_or_default();
        let designation = self.designation.as_deref().map(simple).unwrap_or_default();
        UNITES.contains(&unite.trim())
            || MOTS
                .iter()
                .any(|m| designation.contains(m) || unite.contains(m))
    }

    /// Quantité d'un article vendu à la pièce qui n'est pas un nombre entier, ou qui est le
    /// montant de la ligne recopié (quantité = montant, prix unitaire ≠ 1) : la colonne lue
    /// n'est pas la quantité. Si montant ÷ prix unitaire (moins la remise de la ligne) tombe sur
    /// un nombre entier, c'est la quantité ; sinon elle reste et la lecture est signalée
    /// ([`anomalies`]). Colis et PCB non entiers sont oubliés. Rend vrai si la ligne a changé.
    pub fn recaler_quantite_entiere(&mut self) -> bool {
        if self.vendu_a_la_mesure() {
            return false;
        }
        let mut change = false;
        let (colis, pcb) = (self.colis, self.pcb);
        for v in [&mut self.colis, &mut self.pcb] {
            if v.is_some_and(|x| !x.fract().is_zero()) {
                *v = None;
                change = true;
            }
        }
        self.noter(regle::NON_ENTIER, "colis", colis, self.colis);
        self.noter(regle::NON_ENTIER, "pcb", pcb, self.pcb);
        let (Some(q), Some(pu), Some(m)) = (
            self.quantite,
            self.prix_unitaire_ht.filter(|p| *p > Decimal::ZERO),
            self.montant_ht.filter(|m| *m > Decimal::ZERO),
        ) else {
            return change;
        };
        if q.fract().is_zero() && (q != m || pu == Decimal::ONE) {
            return change;
        }
        let remise = self
            .remise_taux
            .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
            .unwrap_or_default();
        for net in [Decimal::ONE - remise / Decimal::ONE_HUNDRED, Decimal::ONE] {
            let entier = (m / (pu * net)).round();
            // Écart permis : l'arrondi du prix unitaire imprimé (½ centime par article).
            let tolerance = dec!(0.02) + entier * dec!(0.005);
            if entier >= Decimal::ONE
                && entier != q
                && (entier * pu * net - m).abs() <= tolerance
                && let Some(e) = montant::quantite(entier)
            {
                self.quantite = Some(e);
                self.noter(regle::MONTANT_SUR_PRIX, "quantite", Some(q), Some(e));
                return true;
            }
        }
        change
    }

    /// Quantité impossible pour un article vendu à la pièce : pas un nombre entier.
    pub fn quantite_impossible(&self) -> bool {
        self.quantite.is_some_and(|q| !q.fract().is_zero()) && !self.vendu_a_la_mesure()
    }

    /// Vrai si `qte` × prix unitaire (moins la remise de la ligne) donne le montant de la ligne,
    /// à l'arrondi près ; faux sans prix ou sans montant.
    pub fn colle_au_montant(&self, qte: Decimal) -> bool {
        let (Some(pu), Some(m)) = (
            self.prix_unitaire_ht.filter(|p| *p > Decimal::ZERO),
            self.montant_ht.filter(|m| *m > Decimal::ZERO),
        ) else {
            return false;
        };
        let net = Decimal::ONE
            - self
                .remise_taux
                .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
                .unwrap_or_default()
                / Decimal::ONE_HUNDRED;
        let tolerance = (m * dec!(0.005)).max(dec!(0.02));
        (qte * pu * net - m).abs() <= tolerance
    }

    /// Colis mal lu (BO0214 : 12 facturés à 2,95 € = 35,40 €, mais colis 4 × PCB 12 = 48) :
    /// quand la quantité donne le montant de la ligne et pas colis × PCB, la quantité fait foi ;
    /// colis devient quantité ÷ PCB si la division tombe juste, sinon il est oublié. Rend vrai
    /// si la ligne a changé.
    pub fn accorder_colis(&mut self) -> bool {
        let (Some(q), Some(c), Some(p)) = (self.quantite, self.colis, self.pcb) else {
            return false;
        };
        if q <= Decimal::ZERO
            || p <= Decimal::ZERO
            || c * p == q
            || !self.colle_au_montant(q)
            || self.colle_au_montant(c * p)
        {
            return false;
        }
        let colis = q / p;
        self.colis = colis.fract().is_zero().then_some(colis);
        self.noter(regle::QUANTITE_FAIT_FOI, "colis", Some(c), self.colis);
        true
    }

    /// Quantité imprimée en colis à côté d'un conditionnement (« Cond. 10 | Quantité 2 »,
    /// facture LIDIS) : si quantité × prix unitaire ne donne pas le montant de la ligne mais
    /// quantité × conditionnement × prix unitaire le donne, la quantité lue est un nombre de
    /// colis ; la quantité devient colis × conditionnement.
    fn recaler_quantite_en_colis(&mut self) {
        let (Some(q), Some(p), Some(pu), Some(m)) = (
            self.quantite,
            self.pcb,
            self.prix_unitaire_ht,
            self.montant_ht,
        ) else {
            return;
        };
        if q <= Decimal::ZERO || p <= Decimal::ONE || pu <= Decimal::ZERO || m <= Decimal::ZERO {
            return;
        }
        if self.colis.is_some_and(|c| c != q) {
            return;
        }
        let net = Decimal::ONE
            - self
                .remise_taux
                .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
                .unwrap_or_default()
                / Decimal::ONE_HUNDRED;
        let tolerance = (m * dec!(0.005)).max(dec!(0.02));
        let colle = |qte: Decimal| (qte * pu * net - m).abs() <= tolerance;
        if !colle(q)
            && colle(q * p)
            && let Some(total) = montant::quantite(q * p)
        {
            let colis = self.colis;
            self.colis = Some(q);
            self.quantite = Some(total);
            self.noter(regle::COLIS_X_PCB, "quantite", Some(q), Some(total));
            self.noter(regle::COLIS_X_PCB, "colis", colis, Some(q));
        }
    }
}

impl Extraction {
    /// Arrondit les montants et les lignes à la précision des colonnes de `document` et de
    /// `ligne_document` (voir [`Ligne::normaliser`]).
    pub fn normaliser(&mut self) {
        for m in [
            &mut self.montant_ht,
            &mut self.montant_tva,
            &mut self.montant_ttc,
            &mut self.remise_ht,
            &mut self.annexes_ht,
        ] {
            *m = m.and_then(montant::montant);
        }
        self.remise_taux = self.remise_taux.and_then(montant::taux);
        self.lignes.iter_mut().for_each(Ligne::normaliser);
    }
}

/// Quantité d'une ligne : la quantité lue, sinon colis × PCB.
fn quantite_ligne(l: &Ligne) -> Option<Decimal> {
    l.quantite.or(match (l.colis, l.pcb) {
        (Some(c), Some(p)) => Some(c * p),
        _ => None,
    })
}

/// Référence précédée d'une flèche (« ---->8621295 », « -> 123 ») : la référence seule.
pub fn reference_sans_fleche(r: &str) -> Option<String> {
    let t = r.trim_start();
    let reste = t.trim_start_matches(['-', '=', '>', ' ']);
    (t.starts_with('-') || t.starts_with('='))
        .then_some(reste)
        .filter(|x| t.len() > x.len() && t[..t.len() - x.len()].contains('>') && !x.is_empty())
        .map(str::to_string)
}

/// Lignes d'un avoir imprimées en négatif (somme des montants < 0) : montants, quantités et
/// prix remis en positif, comme les totaux de l'avoir. Rend vrai si elles ont changé.
pub fn lignes_d_avoir_en_positif(lignes: &mut [Ligne]) -> bool {
    let somme: Decimal = lignes.iter().filter_map(|l| l.montant_ht).sum();
    if somme >= Decimal::ZERO {
        return false;
    }
    for l in lignes.iter_mut() {
        l.montant_ht = l.montant_ht.map(|m| -m);
        for v in [&mut l.quantite, &mut l.prix_unitaire_ht, &mut l.colis] {
            *v = v.map(|x| x.abs());
        }
    }
    true
}

/// Montant d'une ligne qui n'en imprime pas : quantité × prix unitaire, moins sa remise.
fn montant_calcule(l: &Ligne) -> Option<Decimal> {
    let (q, pu) = (quantite_ligne(l)?, l.prix_unitaire_ht?);
    let remise = l
        .remise_taux
        .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
        .unwrap_or_default();
    montant::montant(q * pu * (Decimal::ONE - remise / Decimal::ONE_HUNDRED))
}

/// Pièce avec son total HT dont des lignes n'impriment pas leur montant (JJA : articles sans
/// montant ; CMP : détail Excel sans colonne de montant) : chacune prend quantité × prix
/// unitaire, si les lignes ainsi complétées font le HT (`controles::lignes_font_le_ht`). Une
/// ligne sans montant alors que les autres font déjà le HT (composant d'un présentoir LUANCE,
/// compris dans le prix du présentoir) reste sans montant. Trace `montant_calcule`. Rend le
/// nombre de lignes complétées.
pub fn completer_montants_lignes(
    lignes: &mut [Ligne],
    ht: Option<Decimal>,
    remise_ht: Option<Decimal>,
    remise_taux: Option<Decimal>,
    annexes_ht: Option<Decimal>,
) -> usize {
    let Some(ht) = ht else {
        return 0;
    };
    let calcules: Vec<(usize, Decimal)> = lignes
        .iter()
        .enumerate()
        .filter(|(_, l)| l.montant_ht.is_none())
        .filter_map(|(i, l)| montant_calcule(l).map(|m| (i, m)))
        .collect();
    if calcules.is_empty() {
        return 0;
    }
    let lus: Decimal = lignes.iter().filter_map(|l| l.montant_ht).sum();
    let eco = eco_lignes(lignes);
    let font = |somme| {
        crate::controles::lignes_font_le_ht(somme, eco, ht, remise_ht, remise_taux, annexes_ht)
    };
    let complete = lus + calcules.iter().map(|(_, m)| *m).sum::<Decimal>();
    // Il faut que toutes les lignes aient alors un montant et que l'écart se comble.
    let toutes = lignes.iter().filter(|l| l.montant_ht.is_none()).count() == calcules.len();
    if !toutes || !font(complete) || (lus != Decimal::ZERO && font(lus)) {
        return 0;
    }
    for (i, m) in &calcules {
        let l = &mut lignes[*i];
        l.montant_ht = Some(*m);
        l.noter(regle::MONTANT_CALCULE, "montant_ht", None, l.montant_ht);
    }
    calcules.len()
}

/// Montants de ligne qui sont en fait le prix unitaire (une colonne « net » ou « majoré » prise
/// pour le montant, facture Le Nappage) : si la somme des montants lus ne donne pas le HT de la
/// pièce mais que Σ prix unitaire × quantité (moins la remise de la ligne) le donne, chaque
/// montant devient prix × quantité ; une ligne sans prix unitaire prend son « montant » comme
/// prix. HT comparé tel quel, sans les annexes, et remise de pied rajoutée (lignes avant
/// remise). Rien si une ligne n'a ni quantité ni prix. Rend vrai si les lignes ont changé.
pub fn recaler_montants_lignes(
    lignes: &mut [Ligne],
    ht: Option<Decimal>,
    remise_ht: Option<Decimal>,
    annexes_ht: Option<Decimal>,
) -> bool {
    let Some(ht) = ht.filter(|h| *h > Decimal::ZERO) else {
        return false;
    };
    if lignes.is_empty() {
        return false;
    }
    let annexes = annexes_ht.unwrap_or_default();
    let remise = remise_ht.unwrap_or_default();
    let cibles = [ht, ht - annexes, ht + remise, ht + remise - annexes];
    let colle = |total: Decimal| {
        let tolerance = (ht * dec!(0.005)).max(dec!(0.05));
        cibles.iter().any(|c| (total - c).abs() <= tolerance)
    };
    let net = |l: &Ligne| {
        Decimal::ONE
            - l.remise_taux
                .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
                .unwrap_or_default()
                / Decimal::ONE_HUNDRED
    };
    let mut recalcules = Vec::with_capacity(lignes.len());
    for l in lignes.iter() {
        let (Some(q), Some(pu)) = (
            quantite_ligne(l).filter(|q| *q > Decimal::ZERO),
            l.prix_unitaire_ht
                .or(l.montant_ht)
                .filter(|p| *p > Decimal::ZERO),
        ) else {
            return false;
        };
        recalcules.push((pu, centimes(q * pu * net(l))));
    }
    let lus = lignes.iter().map(|l| l.montant_ht).sum::<Option<Decimal>>();
    if lus.is_some_and(colle) || !colle(recalcules.iter().map(|(_, m)| *m).sum()) {
        return false;
    }
    for (l, (pu, m)) in lignes.iter_mut().zip(recalcules) {
        let (prix, lu) = (l.prix_unitaire_ht, l.montant_ht);
        l.prix_unitaire_ht = Some(pu);
        l.montant_ht = montant::montant(m);
        l.noter(
            regle::PRIX_X_QUANTITE,
            "prix_unitaire_ht",
            prix,
            l.prix_unitaire_ht,
        );
        l.noter(regle::PRIX_X_QUANTITE, "montant_ht", lu, l.montant_ht);
    }
    true
}

/// Éco-participations HT d'une ligne (DEEE et éco-mobilier par unité × quantité).
fn eco_ligne(l: &Ligne) -> Decimal {
    quantite_ligne(l).unwrap_or_default()
        * (l.deee_ht.unwrap_or_default() + l.ecomob_ht.unwrap_or_default())
}

/// Éco-participations HT des lignes, celles que `completer_montants_bl` ajoute au HT calculé.
pub fn eco_lignes(lignes: &[Ligne]) -> Decimal {
    centimes(lignes.iter().map(eco_ligne).sum())
}

/// BL qui n'imprime pas ses totaux (tableur : quantité et prix unitaire seulement) : complète
/// le montant des lignes (quantité × prix unitaire, moins la remise de la ligne ; colis × PCB
/// sans quantité), puis le HT, la TVA et le TTC qui manquent. HT = lignes + éco-participations
/// (DEEE, éco-mobilier par unité) ; TVA au taux de la ligne, 20 % sinon. Rien si une ligne
/// reste sans montant (un total partiel tromperait). Rend les montants calculés (« ht »,
/// « tva », « ttc »).
pub fn completer_montants_bl(
    lignes: &mut [Ligne],
    ht: &mut Option<Decimal>,
    tva: &mut Option<Decimal>,
    ttc: &mut Option<Decimal>,
) -> Vec<&'static str> {
    for l in lignes.iter_mut().filter(|l| l.montant_ht.is_none()) {
        if let (Some(q), Some(pu)) = (quantite_ligne(l), l.prix_unitaire_ht) {
            let remise = l
                .remise_taux
                .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
                .unwrap_or_default();
            l.montant_ht =
                montant::montant(q * pu * (Decimal::ONE - remise / Decimal::ONE_HUNDRED));
            l.noter(regle::MONTANT_CALCULE, "montant_ht", None, l.montant_ht);
        }
    }
    if lignes.is_empty()
        || (ht.is_some() && tva.is_some() && ttc.is_some())
        || lignes.iter().any(|l| l.montant_ht.is_none())
    {
        return Vec::new();
    }
    let (mut ht_lignes, mut tva_lignes) = (Decimal::ZERO, Decimal::ZERO);
    for l in lignes.iter() {
        let base = l.montant_ht.unwrap_or_default() + eco_ligne(l);
        ht_lignes += base;
        tva_lignes += base * l.taux_tva.unwrap_or(TVA_PAR_DEFAUT) / Decimal::ONE_HUNDRED;
    }
    let calcules: Vec<&'static str> = [
        ("ht", ht.is_none()),
        ("tva", tva.is_none()),
        ("ttc", ttc.is_none()),
    ]
    .into_iter()
    .filter_map(|(c, manque)| manque.then_some(c))
    .collect();
    let h = *ht.get_or_insert(centimes(ht_lignes));
    let t = *tva.get_or_insert_with(|| {
        // HT imprimé mais pas la TVA : taux moyen des lignes appliqué au HT imprimé.
        if ht_lignes.abs() > dec!(0.005) {
            centimes(h * tva_lignes / ht_lignes)
        } else {
            centimes(h * TVA_PAR_DEFAUT / Decimal::ONE_HUNDRED)
        }
    });
    ttc.get_or_insert(centimes(h + t));
    calcules
}

/// Facture ou avoir qui n'imprime pas tous ses totaux (tableur : total HT et taux de TVA par
/// ligne, sans TVA ni TTC) : complète ce qui manque, sans rien inventer.
/// - deux montants sur trois : le troisième est leur somme ou leur différence ;
/// - HT seul : TVA au taux des lignes, si chaque ligne chiffrée donne son taux et que les
///   lignes font bien le HT (ou qu'elles ont toutes le même taux), puis TTC = HT + TVA ;
/// - aucun total : HT = somme des lignes (toutes chiffrées, taux connus), comme ci-dessus.
///
/// Rien dans les autres cas (pas de taux par défaut pour une facture). Rend les montants
/// calculés (« ht », « tva », « ttc »).
pub fn completer_montants_facture(
    lignes: &mut [Ligne],
    ht: &mut Option<Decimal>,
    tva: &mut Option<Decimal>,
    ttc: &mut Option<Decimal>,
) -> Vec<&'static str> {
    match (*ht, *tva, *ttc) {
        (Some(_), Some(_), Some(_)) => return Vec::new(),
        (Some(h), Some(t), None) => {
            *ttc = Some(centimes(h + t));
            return vec!["ttc"];
        }
        (Some(h), None, Some(c)) => {
            *tva = Some(centimes(c - h));
            return vec!["tva"];
        }
        (None, Some(t), Some(c)) => {
            *ht = Some(centimes(c - t));
            return vec!["ht"];
        }
        // Le TTC ou la TVA seuls ne disent pas le HT.
        (None, _, _) if tva.is_some() || ttc.is_some() => return Vec::new(),
        _ => {}
    }
    // Reste : HT seul, ou aucun total. Il faut les lignes, toutes chiffrées, avec leur taux.
    for l in lignes.iter_mut().filter(|l| l.montant_ht.is_none()) {
        if let (Some(q), Some(pu)) = (quantite_ligne(l), l.prix_unitaire_ht) {
            let remise = l
                .remise_taux
                .filter(|r| *r > Decimal::ZERO && *r < Decimal::ONE_HUNDRED)
                .unwrap_or_default();
            l.montant_ht =
                montant::montant(q * pu * (Decimal::ONE - remise / Decimal::ONE_HUNDRED));
            l.noter(regle::MONTANT_CALCULE, "montant_ht", None, l.montant_ht);
        }
    }
    if lignes.is_empty() || lignes.iter().any(|l| l.montant_ht.is_none()) {
        return Vec::new();
    }
    let (mut ht_lignes, mut tva_lignes) = (Decimal::ZERO, Decimal::ZERO);
    let mut taux_vus: Vec<Decimal> = Vec::new();
    for l in lignes.iter() {
        let base = l.montant_ht.unwrap_or_default() + eco_ligne(l);
        if base.is_zero() {
            continue;
        }
        // Un taux absent ou impossible : pas de calcul.
        let Some(t) = l
            .taux_tva
            .filter(|t| *t >= Decimal::ZERO && *t <= crate::controles::TAUX_TVA_MAX)
        else {
            return Vec::new();
        };
        if !taux_vus.contains(&t) {
            taux_vus.push(t);
        }
        ht_lignes += base;
        tva_lignes += base * t / Decimal::ONE_HUNDRED;
    }
    if taux_vus.is_empty() {
        return Vec::new();
    }
    let calcules: Vec<&'static str> = if ht.is_none() {
        vec!["ht", "tva", "ttc"]
    } else {
        vec!["tva", "ttc"]
    };
    let h = ht.unwrap_or(centimes(ht_lignes));
    let tolerance =
        crate::controles::SEUIL_ECART.max(h.abs() * crate::controles::SEUIL_ECART_RELATIF);
    let lignes_font_le_ht = (ht_lignes.abs() - h.abs()).abs() <= tolerance;
    let t = if let [taux] = taux_vus.as_slice() {
        // Un seul taux : il vaut pour tout le HT, même si un port s'ajoute aux lignes.
        centimes(h * taux / Decimal::ONE_HUNDRED)
    } else if lignes_font_le_ht && !ht_lignes.is_zero() {
        centimes(h * tva_lignes / ht_lignes)
    } else {
        return Vec::new();
    };
    *ht = Some(h);
    *tva = Some(t);
    *ttc = Some(centimes(h + t));
    calcules
}

impl Extraction {
    /// Complète les totaux d'une facture ou d'un avoir (`completer_montants_facture`) et note
    /// ceux qui ont été calculés. Vrai si quelque chose a été complété.
    pub fn completer_montants(&mut self) -> bool {
        if !matches!(self.r#type.as_str(), "facture" | "avoir") || self.lignes_tronquees {
            return false;
        }
        let calcules = completer_montants_facture(
            &mut self.lignes,
            &mut self.montant_ht,
            &mut self.montant_tva,
            &mut self.montant_ttc,
        );
        for c in &calcules {
            if !self.montants_calcules.iter().any(|x| x == c) {
                self.montants_calcules.push(c.to_string());
            }
        }
        !calcules.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Confiance {
    pub r#type: f64,
    pub societe: f64,
    pub fournisseur: f64,
    pub numero: f64,
    pub date: f64,
    pub montants: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Extraction {
    pub r#type: String,
    pub societe_id: Option<i64>,
    pub fournisseur: Fournisseur,
    pub numero: Option<String>,
    pub date: Option<String>,
    pub numero_commande: Option<String>,
    /// Date d'échéance du paiement (facture), AAAA-MM-JJ. Absente des anciennes réponses.
    #[serde(default)]
    pub echeance: Option<String>,
    pub montant_ht: Option<Decimal>,
    pub montant_tva: Option<Decimal>,
    pub montant_ttc: Option<Decimal>,
    /// Total HT des remises déduites sur le document, en positif (déjà retiré du HT).
    #[serde(default)]
    pub remise_ht: Option<Decimal>,
    /// Taux de la remise en %, quand il est imprimé.
    #[serde(default)]
    pub remise_taux: Option<Decimal>,
    /// Total HT des montants annexes compris dans le HT (éco-participation, port…).
    #[serde(default)]
    pub annexes_ht: Option<Decimal>,
    /// IBAN (et BIC) du fournisseur à payer imprimés sur une facture (`crate::iban`).
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
    pub confiance: Confiance,
    /// Lignes articles (obligatoires pour un BL, si lisibles pour une facture).
    #[serde(default)]
    pub lignes: Vec<Ligne>,
    /// Numéros des bons de livraison cités par une facture.
    #[serde(default)]
    pub numeros_bl: Vec<String>,
    /// Transcription d'un scan (absente pour un document déjà en texte).
    #[serde(default)]
    pub texte: Option<String>,
    /// Date lue mais impossible ou mal formée (« 2026-11-31 ») : `date` est alors vide.
    #[serde(skip)]
    pub date_illisible: Option<String>,
    /// Lignes coupées à `LIGNES_MAX` (Claude en rend au plus autant).
    #[serde(skip)]
    pub lignes_tronquees: bool,
    /// Montants calculés par le code, absents de la pièce (« ht », « tva », « ttc » :
    /// `Extraction::completer_montants`).
    #[serde(skip)]
    pub montants_calcules: Vec<String>,
}

fn chaine_ou_null() -> Value {
    json!({ "type": ["string", "null"] })
}

fn nombre_ou_null() -> Value {
    json!({ "type": ["number", "null"] })
}

fn confiance() -> Value {
    json!({ "type": "number", "minimum": 0, "maximum": 1 })
}

/// Montants annexes (éco-participation, port…) : souvent imprimés sous le « Total HT » et la
/// « TVA » mais compris dans le TTC. La compta (Dext, Yooz) les veut dans le HT et la TVA.
const MONTANTS_ANNEXES: &str = "montant_ht, montant_tva et montant_ttc décrivent le document \
     entier : HT + TVA = TTC. Quand des montants s'ajoutent après le « Total HT » imprimé \
     (éco-participation, Éco-mobilier, Ecomaison, DEEE, éco-contribution, frais de port, \
     emballage…), avec ou sans leur propre ligne de TVA (« TVA ecomaison »…), ajoute-les : \
     montant_ht = total HT imprimé + ces montants HT, montant_tva = toute la TVA du document, \
     y compris celle de ces montants. Exemple : Total HT 1 677,74, TVA 335,55, Ecomaison 12,47, \
     TVA Ecomaison 2,49, Total TTC 2 028,25 donne montant_ht 1690.21, montant_tva 338.04, \
     montant_ttc 2028.25.\n";

/// Échéance du paiement, recopiée dans Logiflow avec la facture.
const ECHEANCE: &str = "echeance = la date d'échéance du paiement imprimée (« Échéance », « Date \
     d'échéance », « À payer avant le », « Date limite de paiement »), AAAA-MM-JJ ; null si \
     seule une condition est donnée (« 30 jours fin de mois ») ou pour un BL.\n";

/// IBAN du fournisseur (alerte « IBAN changé », `crate::iban`).
const IBAN: &str = "iban = l'IBAN du compte du fournisseur à payer, imprimé sur la facture \
     (RIB, coordonnées bancaires, « IBAN »), recopié caractère par caractère, sans espaces ; bic = \
     son BIC s'il est imprimé. Jamais celui d'une structure destinataire listée plus haut, ni celui \
     d'un organisme d'affacturage ou d'un tiers que le document ne désigne pas comme le \
     bénéficiaire du paiement ; null si absent ou illisible. N'en invente jamais un.\n";

/// Remises : le HT reste le net imprimé, la remise est notée à part pour expliquer l'écart
/// avec les bons de livraison (valorisés avant remise).
const REMISES: &str = "remise_ht = le total HT des remises déduites sur le document (remise \
     globale, remise commerciale, remise de pied, rabais, ristourne, escompte), en nombre \
     positif, null s'il n'y en a pas ; remise_taux = son pourcentage s'il est imprimé (20 pour \
     « remise globale 20 % »), null sinon. annexes_ht = le total HT des montants annexes compris \
     dans montant_ht (éco-participation, Éco-mobilier, Ecomaison, DEEE, éco-contribution, frais \
     de port, emballage), qu'ils soient imprimés avant ou après le « Total HT », null s'il n'y en \
     a pas. Les montants restent nets : montant_ht est le total HT après remise, annexes \
     comprises. Exemple : Marchandise HT 1 400,80, Ecomaison 40,65, Remise globale 20 % -280,16, \
     Total HT net 1 161,29 donne montant_ht 1161.29, remise_ht 280.16, remise_taux 20, \
     annexes_ht 40.65.\n";

/// Signe des avoirs : toujours en positif, le type dit que c'est un avoir.
pub const AVOIRS_POSITIFS: &str = "Pour un avoir, tous les montants (montant_ht, montant_tva, \
     montant_ttc, remise_ht, annexes_ht et ceux des lignes) sont donnés en positif, sans signe \
     moins, même s'ils sont imprimés en négatif : le type « avoir » suffit à dire qu'ils sont \
     à rendre.\n";

/// Détail des lignes, surtout pour les BL (fiches produits et commande dans le logiciel du magasin).
pub const DETAIL_LIGNES: &str = "Pour chaque ligne, recopie aussi ce que le document imprime, \
     null sinon : gencod = le code-barres EAN/GTIN de l'article (8, 12, 13 ou 14 chiffres, \
     colonne EAN, Gencod, Code barre ; jamais la référence fournisseur) ; colis = le nombre de \
     colis ou cartons livrés ; pcb = le nombre d'unités par colis (PCB, colisage, « par », \
     « x 6 », Cond., Cond', conditionnement) ; quantite = la quantité en unités : quand le \
     document imprime un conditionnement et, à côté, une quantité qui est un nombre de colis \
     (quantité × prix unitaire ne donne pas le montant de la ligne, quantité × conditionnement \
     × prix unitaire le donne), colis = ce nombre et quantite = colis × conditionnement ; la \
     quantité est un nombre entier d'articles (jamais le montant de la ligne ni le prix), sauf \
     pour un article vendu au poids, à la longueur ou au volume (kg, m, L), dont l'unité est \
     alors recopiée dans unite ; vérifie que quantite × prix_unitaire_ht donne le montant de la \
     ligne (moins sa remise) ; prix_unitaire_ht = le \
     prix unitaire brut HT avant remise, tel qu'imprimé ; remise_taux = la remise de la ligne en % \
     (5 pour 5 %) ; taux_tva = le taux de TVA de la ligne en % s'il est précisé ; deee_ht = \
     l'éco-participation DEEE (équipements électriques et électroniques, éco-contribution DEEE) \
     HT par unité ; ecomob_ht = l'éco-mobilier (Ecomaison, éco-participation mobilier) HT par \
     unité ; une éco-participation sans précision va dans ecomob_ht pour un meuble ou de la \
     décoration, dans deee_ht pour un appareil électrique ; si seul le montant TTC est donné, \
     divise-le par 1,2 ; pv_conseille = le prix de vente conseillé TTC.\n";

/// Schéma JSON de la réponse. `avec_texte` : demande aussi la transcription (scans).
pub fn schema(avec_texte: bool) -> Value {
    let mut proprietes = json!({
        "type": { "type": "string", "enum": TYPES },
        "societe_id": { "type": ["integer", "null"] },
        "fournisseur": {
            "type": "object",
            "properties": {
                "nom": chaine_ou_null(), "siret": chaine_ou_null(), "tva": chaine_ou_null(),
                "groupe": chaine_ou_null(), "entite": chaine_ou_null()
            },
            "required": ["nom", "siret", "tva", "groupe", "entite"],
            "additionalProperties": false
        },
        "numero": chaine_ou_null(),
        "date": chaine_ou_null(),
        "numero_commande": chaine_ou_null(),
        "echeance": chaine_ou_null(),
        "montant_ht": nombre_ou_null(),
        "montant_tva": nombre_ou_null(),
        "montant_ttc": nombre_ou_null(),
        "remise_ht": nombre_ou_null(),
        "remise_taux": nombre_ou_null(),
        "annexes_ht": nombre_ou_null(),
        "iban": chaine_ou_null(),
        "bic": chaine_ou_null(),
        "lignes": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "reference": chaine_ou_null(), "designation": chaine_ou_null(),
                    "quantite": nombre_ou_null(), "unite": chaine_ou_null(),
                    "prix_unitaire_ht": nombre_ou_null(), "montant_ht": nombre_ou_null(),
                    "gencod": chaine_ou_null(), "colis": nombre_ou_null(), "pcb": nombre_ou_null(),
                    "remise_taux": nombre_ou_null(), "taux_tva": nombre_ou_null(),
                    "deee_ht": nombre_ou_null(), "ecomob_ht": nombre_ou_null(),
                    "pv_conseille": nombre_ou_null()
                },
                "required": ["reference", "designation", "quantite", "unite", "prix_unitaire_ht",
                             "montant_ht", "gencod", "colis", "pcb", "remise_taux", "taux_tva",
                             "deee_ht", "ecomob_ht", "pv_conseille"],
                "additionalProperties": false
            }
        },
        "numeros_bl": { "type": "array", "items": { "type": "string" } },
        "confiance": {
            "type": "object",
            "properties": {
                "type": confiance(), "societe": confiance(), "fournisseur": confiance(),
                "numero": confiance(), "date": confiance(), "montants": confiance()
            },
            "required": ["type", "societe", "fournisseur", "numero", "date", "montants"],
            "additionalProperties": false
        }
    });
    let mut requis = vec![
        "type",
        "societe_id",
        "fournisseur",
        "numero",
        "date",
        "numero_commande",
        "echeance",
        "montant_ht",
        "montant_tva",
        "montant_ttc",
        "remise_ht",
        "remise_taux",
        "annexes_ht",
        "iban",
        "bic",
        "lignes",
        "numeros_bl",
        "confiance",
    ];
    if avec_texte {
        proprietes["texte"] = json!({ "type": "string" });
        requis.push("texte");
    }
    json!({
        "type": "object",
        "properties": proprietes,
        "required": requis,
        "additionalProperties": false
    })
}

/// Contexte du mail envoyé avec le document : le strict utile.
pub struct ContexteMail<'a> {
    pub expediteur: &'a str,
    pub objet: &'a str,
    pub corps: &'a str,
    pub nom_fichier: &'a str,
}

pub enum Contenu<'a> {
    /// Texte lu par le code (PDF texte, tableur).
    Texte(&'a str),
    /// Fichier à lire par Claude (scan, image), dans le dossier de travail.
    Fichier { nom: &'a str, pages: usize },
}

fn tronquer(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Texte d'au plus `max` caractères : le début et la fin du document (les totaux sont en bas
/// de la dernière page), le milieu (lignes articles) est coupé s'il le faut.
pub fn debut_et_fin(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let fin = max / 3;
    let debut = max - fin;
    let coupe_fin = s.char_indices().nth(n - fin).map_or(s.len(), |(i, _)| i);
    format!(
        "{}\n[... {} caractères du milieu coupés ...]\n{}",
        tronquer(s, debut),
        n - max,
        &s[coupe_fin..]
    )
}

pub fn prompt(mail: &ContexteMail<'_>, societes: &[SocieteRef], contenu: &Contenu<'_>) -> String {
    let mut p = String::new();
    p.push_str("Structures destinataires possibles (societe_id) :\n");
    for s in societes {
        p.push_str(&format!(
            "- {} : {}{} ; SIRET {} ; TVA {} ; adresses : {}\n",
            s.id,
            s.raison_sociale,
            if s.autres_noms.is_empty() {
                String::new()
            } else {
                format!(" (aussi appelée : {})", s.autres_noms.join(" | "))
            },
            s.siret.as_deref().unwrap_or("?"),
            s.tva.as_deref().unwrap_or("?"),
            if s.adresses.is_empty() {
                "?".to_string()
            } else {
                s.adresses.join(" | ")
            }
        ));
    }
    p.push_str(
        "societe_id = la structure destinataire du document (acheteur, client, adresse de \
         livraison), null si aucune ne correspond. Le fournisseur est l'émetteur du document.\n",
    );
    p.push_str(
        "fournisseur.siret = le SIRET (14 chiffres) de l'émetteur, ou à défaut son SIREN (9 \
         chiffres, souvent après « RCS <ville> » ou « SIREN ») ; fournisseur.tva = son n° de TVA \
         intracommunautaire. Cherche-les partout : en-tête, pied de page, mentions légales, \
         conditions de vente, dernière page. Ils servent à reconnaître ce fournisseur sur ses \
         documents suivants : recopie-les chiffre par chiffre, sans espaces. Jamais ceux d'une \
         structure destinataire listée plus haut ; null si l'émetteur n'en donne pas.\n",
    );
    p.push_str(
        "fournisseur.groupe = l'enseigne ou la maison mère de l'émetteur vue en en-tête ou en \
         logo, null sinon. fournisseur.entite = la société, la marque, le département ou la \
         division qui a réellement vendu ou livré, quand le document la distingue du groupe \
         (« Dép. : X », « Département X », « Division X », « Marque : X », « expédié par X » \
         si X n'est pas le groupe) ; null sinon. Exemple : un BL avec le logo « U10 » et le bloc \
         « Dép. : L3C / EXPEDIE PAR : U10 THIZY, 124 Av. des Granges 69240 THIZY LES BOURGS » \
         donne groupe « U10 » et entite « L3C ». Recopie les noms tels qu'écrits, sans forme \
         juridique ni ville.\n",
    );
    p.push_str(&format!(
        "lignes = les lignes articles (référence, désignation, quantité, unité, prix unitaire HT, \
         montant HT de la ligne) : toutes pour un bon de livraison, et pour une facture ou un avoir \
         quand elles sont lisibles ; au plus {LIGNES_MAX} lignes, sans les lignes de total ni de \
         port ; liste vide sinon. numeros_bl = les numéros de bons de livraison cités par une \
         facture (liste vide sinon).\n"
    ));
    p.push_str(DETAIL_LIGNES);
    p.push_str(MONTANTS_ANNEXES);
    p.push_str(REMISES);
    p.push_str(AVOIRS_POSITIFS);
    p.push_str(ECHEANCE);
    p.push_str(IBAN);
    p.push('\n');
    p.push_str(&format!(
        "Mail qui accompagne le document :\nDe : {}\nObjet : {}\n{}\n\nFichier : {}\n\n",
        mail.expediteur,
        mail.objet,
        tronquer(mail.corps.trim(), 1000),
        mail.nom_fichier
    ));
    match contenu {
        Contenu::Texte(t) => {
            p.push_str(
                "Les totaux (total HT, TVA, TTC ou net à payer) sont en général en bas de la \
                 dernière page, parfois dans un tableau récapitulatif dont les chiffres sont \
                 séparés de leurs libellés (Base hors taxe, Taux TVA, Montant TVA, Total HT, Total \
                 TVA, Total à payer) ; sur une facture de plusieurs pages, ignore les « report » \
                 et « à reporter » intermédiaires.\n",
            );
            p.push_str("Contenu du document (texte extrait) :\n<<<\n");
            p.push_str(&debut_et_fin(t, TEXTE_MAX));
            p.push_str("\n>>>\n");
        }
        Contenu::Fichier { nom, pages } => {
            let pages = if *pages > 1 {
                format!(" {}", lire_les_pages(*pages).trim_end())
            } else {
                String::new()
            };
            p.push_str(&format!(
                "Le document est le fichier {nom} du dossier courant : lis-le avec l'outil Read.{pages} \
                 Donne aussi dans « texte » sa transcription fidèle (texte brut, lignes de tableau \
                 séparées par des retours à la ligne).\n"
            ));
        }
    }
    p
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ErreurExtraction {
    #[error("réponse sans sortie structurée")]
    Absente,
    #[error("sortie non conforme au schéma : {0}")]
    Schema(String),
}

fn sans_cloture(s: &str) -> &str {
    let s = s.trim();
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .unwrap_or(s);
    s.strip_suffix("```").unwrap_or(s).trim()
}

/// Réponse JSON de Claude CLI -> extraction contrôlée. La sortie structurée est dans
/// `structured_output` ; à défaut, `result` peut contenir le JSON en texte.
pub fn depuis_reponse(
    reponse: &Value,
    societes: &[SocieteRef],
) -> Result<Extraction, ErreurExtraction> {
    let valeur = match reponse.get("structured_output") {
        Some(v) if v.is_object() => v.clone(),
        _ => {
            let r = reponse
                .get("result")
                .and_then(Value::as_str)
                .ok_or(ErreurExtraction::Absente)?;
            serde_json::from_str(sans_cloture(r)).map_err(|_| ErreurExtraction::Absente)?
        }
    };
    let mut e: Extraction =
        serde_json::from_value(valeur).map_err(|err| ErreurExtraction::Schema(err.to_string()))?;
    controler(&e, societes)?;
    e.normaliser();
    // Une date impossible ne fait pas échouer la lecture : le champ reste vide, et
    // `anomalies` le signale (nouvel essai pour une facture ou un avoir).
    if let Some(d) = e.date.take() {
        if date(&d).is_some() {
            e.date = Some(d);
        } else {
            e.date_illisible = Some(d);
        }
    }
    // Claude s'arrête à LIGNES_MAX lignes (consigne) : autant de lignes, c'est sans doute coupé.
    e.lignes_tronquees = e.lignes.iter().filter(|l| !l.vide()).count() >= LIGNES_MAX;
    e.lignes = lignes_utiles(std::mem::take(&mut e.lignes));
    e.numeros_bl = numeros_utiles(std::mem::take(&mut e.numeros_bl));
    // Une échéance mal formée ne fait pas échouer la lecture : elle est oubliée.
    if e.echeance.as_deref().is_some_and(|d| date(d).is_none()) {
        e.echeance = None;
    }
    Ok(e)
}

fn controler(e: &Extraction, societes: &[SocieteRef]) -> Result<(), ErreurExtraction> {
    let err = |m: String| Err(ErreurExtraction::Schema(m));
    if !TYPES.contains(&e.r#type.as_str()) {
        return err(format!("type inconnu « {} »", e.r#type));
    }
    if let Some(id) = e.societe_id
        && !societes.iter().any(|s| s.id == id)
    {
        return err(format!("societe_id {id} hors de la liste"));
    }
    let c = &e.confiance;
    for v in [
        c.r#type,
        c.societe,
        c.fournisseur,
        c.numero,
        c.date,
        c.montants,
    ] {
        if !(0.0..=1.0).contains(&v) {
            return err(format!("confiance {v} hors de 0..1"));
        }
    }
    Ok(())
}

/// AAAA-MM-JJ -> date.
pub fn date(s: &str) -> Option<time::Date> {
    time::Date::parse(
        s.trim(),
        time::macros::format_description!("[year]-[month]-[day]"),
    )
    .ok()
}

fn espace(c: char) -> bool {
    // Espaces fines (U+2009, U+2008…) : séparateur de milliers de certains logiciels de
    // facturation (« 2 436,41 » chez IDVPC).
    matches!(
        c,
        ' ' | '\t' | '\u{a0}' | '\u{202f}' | '\u{2009}' | '\u{2008}' | '\u{2007}' | '\u{200a}'
    )
}

/// Lectures possibles d'un nombre sans espace : le dernier « . » ou « , » est la virgule
/// décimale, les autres séparent les milliers ; suivi de 3 chiffres, il peut aussi séparer les
/// milliers (« 1.535 »).
fn lectures(s: &str) -> Vec<Decimal> {
    let s: String = s.chars().filter(|c| *c != '\'').collect();
    let Some(pos) = s.rfind(['.', ',']) else {
        return montant::depuis_texte(&s).into_iter().collect();
    };
    let entier: String = s[..pos].chars().filter(char::is_ascii_digit).collect();
    let dec = &s[pos + 1..];
    let mut v = Vec::new();
    let e = if entier.is_empty() { "0" } else { &entier };
    if let Some(x) = montant::depuis_texte(&format!("{e}.{dec}")) {
        v.push(x);
    }
    if dec.len() == 3
        && let Some(x) = montant::depuis_texte(&format!("{entier}{dec}"))
    {
        v.push(x);
    }
    v
}

/// Nombres imprimés dans un texte, sous toutes leurs lectures possibles : « 1 535,40 »,
/// « 1.535,40 », « 1,535.40 », « 1535.4 », « 1'535.40 ». Des groupes de 3 chiffres séparés
/// par des espaces (« 12 345 678,90 ») sont aussi lus d'un seul tenant.
pub fn nombres(texte: &str) -> Vec<Decimal> {
    // Morceaux de chiffres et de séparateurs ; vrai : séparé du précédent par des espaces seuls.
    let mut morceaux: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    let (mut colle, mut apres_morceau) = (false, false);
    for c in texte.chars().chain(std::iter::once('\n')) {
        if c.is_ascii_digit() || (!cur.is_empty() && matches!(c, '.' | ',' | '\'')) {
            if cur.is_empty() {
                colle = apres_morceau;
            }
            cur.push(c);
            continue;
        }
        if !cur.is_empty() {
            morceaux.push((cur.trim_end_matches(['.', ',', '\'']).to_string(), colle));
            cur.clear();
            apres_morceau = espace(c);
        } else if !espace(c) {
            apres_morceau = false;
        }
    }
    let chiffres_en_tete = |m: &str| m.chars().take_while(char::is_ascii_digit).count();
    let mut v = Vec::new();
    for (i, (m, _)) in morceaux.iter().enumerate() {
        v.extend(lectures(m));
        if !(1..=3).contains(&m.len()) || chiffres_en_tete(m) != m.len() {
            continue;
        }
        let mut s = m.clone();
        for (suite, colle) in &morceaux[i + 1..] {
            if !colle || chiffres_en_tete(suite) != 3 {
                break;
            }
            s.push_str(suite);
            v.extend(lectures(&s));
            if suite.len() > 3 {
                break;
            }
        }
    }
    v
}

/// Le montant (au centime, signe ignoré) est-il l'un des nombres du texte ?
fn figure(m: Decimal, nombres: &[Decimal]) -> bool {
    nombres.iter().any(|n| (n - m.abs()).abs() < dec!(0.005))
}

/// Ce qui manque ou ne tient pas debout dans une lecture de facture, d'avoir ou de BL (vide si
/// rien). `texte` : texte lu par le code dans le fichier, pour vérifier que le montant TTC y
/// figure bien. Une anomalie déclenche un nouvel essai avec un modèle plus fort.
pub fn anomalies(e: &Extraction, texte: Option<&str>) -> Vec<String> {
    anomalies_selon(e, texte, false)
}

/// Comme `anomalies`, `ocr` vrai quand le texte vient (au moins en partie) de l'OCR : les
/// petits chiffres y sont souvent mal lus, un montant absent du texte n'est alors pas signalé
/// si HT + TVA = TTC (Claude lit le fichier lui-même).
pub fn anomalies_selon(e: &Extraction, texte: Option<&str>, ocr: bool) -> Vec<String> {
    let mut a = Vec::new();
    match e.r#type.as_str() {
        "facture" | "avoir" => {
            if e.numero.as_deref().is_none_or(|n| n.trim().is_empty()) {
                a.push("le numéro du document manque".to_string());
            }
            match (&e.date, &e.date_illisible) {
                (None, Some(d)) => a.push(format!("la date lue « {d} » n'existe pas")),
                (None, None) => a.push("la date du document manque".to_string()),
                _ => {}
            }
            match (e.montant_ht, e.montant_tva, e.montant_ttc) {
                (_, _, None) => a.push("le montant TTC manque".to_string()),
                (Some(ht), Some(tva), Some(ttc))
                    if (ht + tva - ttc).abs() > crate::controles::SEUIL_ECART =>
                {
                    a.push(format!(
                        "HT + TVA ({} + {}) ne donne pas le TTC ({})",
                        montant::euros(ht),
                        montant::euros(tva),
                        montant::euros(ttc)
                    ))
                }
                _ => {}
            }
            if let Some(t) = texte {
                verifier_dans_le_texte(e, &nombres(t), ocr, &mut a);
            }
            a.extend(crate::iban::anomalie(e.iban.as_deref()));
        }
        "bl" if e.lignes.is_empty() => {
            a.push("aucune ligne article lue sur le bon de livraison".to_string());
        }
        _ => {}
    }
    if matches!(e.r#type.as_str(), "facture" | "avoir" | "bl") {
        a.extend(quantites_impossibles(&e.lignes));
    }
    a
}

/// Lignes d'articles vendus à la pièce dont la quantité lue n'est pas un nombre entier (le
/// montant ou le prix pris pour la quantité) : une anomalie pour toutes, avec les premières.
fn quantites_impossibles(lignes: &[Ligne]) -> Option<String> {
    let fausses: Vec<String> = lignes
        .iter()
        .filter(|l| l.quantite_impossible())
        .map(|l| {
            format!(
                "{} pour « {} »",
                l.quantite.unwrap_or_default().normalize(),
                l.designation
                    .as_deref()
                    .or(l.reference.as_deref())
                    .unwrap_or("?")
            )
        })
        .collect();
    let n = fausses.len();
    (n > 0).then(|| {
        let exemples = fausses.into_iter().take(3).collect::<Vec<_>>().join(", ");
        let reste = if n > 3 {
            format!(" et {} autres", n - 3)
        } else {
            String::new()
        };
        format!(
            "quantités non entières pour des articles vendus à la pièce ({exemples}{reste}) : \
             la colonne lue n'est sans doute pas la quantité"
        )
    })
}

/// HT, TVA et TTC lus doivent être des nombres du texte. Le HT peut comprendre des montants
/// annexes ajoutés au total HT imprimé (HT − annexes imprimé), et le HT ou la TVA se déduire des
/// deux autres montants quand ceux-ci sont dans le texte et que HT + TVA = TTC (plusieurs taux,
/// TVA des annexes) : seul un montant qui ne vient de nulle part est signalé. Texte de l'OCR :
/// des montants cohérents (HT + TVA = TTC) suffisent.
fn verifier_dans_le_texte(e: &Extraction, n: &[Decimal], ocr: bool, a: &mut Vec<String>) {
    let vu = |m: Option<Decimal>| m.is_some_and(|m| figure(m, n));
    // Un montant calculé (absent de la pièce) n'est pas à chercher dans le texte.
    let calcule = |nom: &str| e.montants_calcules.iter().any(|c| c == nom);
    let (ht, tva, ttc) = (e.montant_ht, e.montant_tva, e.montant_ttc);
    let coherent = matches!((ht, tva, ttc), (Some(h), Some(t), Some(c))
        if (h + t - c).abs() <= crate::controles::SEUIL_ECART);
    if ocr && coherent {
        return;
    }
    let ttc_vu = vu(ttc) || calcule("ttc");
    let ht_vu = vu(ht)
        || calcule("ht")
        || ht
            .zip(e.annexes_ht)
            .is_some_and(|(h, x)| vu(Some(h - x.abs())))
        || (coherent && ttc_vu && vu(tva));
    let tva_vu = vu(tva) || calcule("tva") || (coherent && ttc_vu && ht_vu);
    for (nom, m, ok) in [
        ("TTC", ttc, ttc_vu),
        ("HT", ht, ht_vu),
        ("de TVA", tva, tva_vu),
    ] {
        if let (Some(m), false) = (m, ok) {
            a.push(format!(
                "le montant {nom} {} n'apparaît pas dans le texte du document",
                montant::euros(m)
            ));
        }
    }
}

/// Consigne ajoutée au prompt du nouvel essai : ce que la première lecture a manqué, et le
/// fichier d'origine quand il est joint (PDF texte relu sur pièce).
pub fn consigne_nouvel_essai(
    anomalies: &[String],
    fichier: Option<&str>,
    pages: Option<usize>,
) -> String {
    let mut s = String::from(
        "\nUne première lecture de ce document a été jugée incomplète ou incohérente :\n",
    );
    for a in anomalies {
        s.push_str(&format!("- {a}\n"));
    }
    s.push_str(
        "Relis tout le document avec attention, en particulier le pied de la dernière page \
         (total HT, TVA, net à payer TTC). Recopie les montants tels qu'ils sont imprimés ; \
         null seulement si le document ne les donne vraiment pas.\n",
    );
    s.push_str(MONTANTS_ANNEXES);
    s.push_str(REMISES);
    s.push_str(AVOIRS_POSITIFS);
    s.push_str(ECHEANCE);
    if let Some(f) = fichier {
        s.push_str(&format!(
            "Le fichier d'origine est aussi le fichier {f} du dossier courant : lis-le avec \
             l'outil Read, le texte extrait ci-dessus peut mélanger les colonnes.\n"
        ));
    }
    if let Some(n) = pages.filter(|n| *n > 1) {
        s.push_str(&lire_les_pages(n));
    }
    s
}

/// Consigne de lecture d'un fichier de `n` pages avec l'outil Read : les totaux sont en bas de
/// la dernière page, et Read ne lit pas plus de 10 pages d'un PDF à la fois.
pub fn lire_les_pages(n: usize) -> String {
    if n <= 10 {
        return format!(
            "Le fichier a {n} pages : lis-les toutes, jusqu'au pied de la dernière (totaux).\n"
        );
    }
    let debut_fin = n.saturating_sub(2).max(1);
    format!(
        "Le fichier a {n} pages. L'outil Read lit au plus 10 pages d'un PDF à la fois : passe-lui \
         le paramètre pages. Lis d'abord les pages 1-2 (en-tête, numéro, date, émetteur), puis \
         les pages {debut_fin}-{n} (le récapitulatif des totaux est en bas de la dernière page, \
         souvent un tableau Base hors taxe / Taux TVA / Montant TVA / Total HT / Total TVA / Total \
         à payer), puis les autres par lots de 10 si tu as besoin des lignes.\n"
    )
}

/// Numéros non vides et distincts (au plus 50).
pub fn numeros_utiles(numeros: Vec<String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for n in numeros {
        let n = n.trim().to_string();
        if !n.is_empty() && !v.contains(&n) && v.len() < 50 {
            v.push(n);
        }
    }
    v
}

#[cfg(test)]
mod tests_montants_bl {
    use super::*;

    fn chiffree(q: Decimal, pu: Decimal, m: Option<Decimal>) -> Ligne {
        Ligne {
            montant_ht: m,
            ..ligne(q, Some(pu))
        }
    }

    /// JJA 1709 : lignes sans montant ; avec quantité × prix, les lignes + annexes font le HT.
    #[test]
    fn montants_absents_completes_si_le_ht_s_explique() {
        let mut l = vec![
            chiffree(dec!(2), dec!(10), Some(dec!(20))),
            chiffree(dec!(3), dec!(4), None),
        ];
        let n = completer_montants_lignes(&mut l, Some(dec!(37)), None, None, Some(dec!(5)));
        assert_eq!(n, 1);
        assert_eq!(l[1].montant_ht, Some(dec!(12)));
        assert_eq!(l[1].ajustements.0[0].regle, regle::MONTANT_CALCULE);
        // HT inexpliqué : rien.
        let mut l = vec![
            chiffree(dec!(2), dec!(10), Some(dec!(20))),
            chiffree(dec!(3), dec!(4), None),
        ];
        assert_eq!(
            completer_montants_lignes(&mut l, Some(dec!(90)), None, None, None),
            0
        );
        assert_eq!(l[1].montant_ht, None);
    }

    /// LUANCE : présentoir 2 × 105,30 = 210,60, puis son composant 180 × 1,17 sans montant ;
    /// les lignes font déjà le HT : le composant reste sans montant.
    #[test]
    fn composant_de_presentoir_sans_montant() {
        let mut l = vec![
            chiffree(dec!(2), dec!(105.3), Some(dec!(210.6))),
            chiffree(dec!(180), dec!(1.17), None),
        ];
        assert_eq!(
            completer_montants_lignes(&mut l, Some(dec!(210.6)), None, None, None),
            0
        );
        assert_eq!(l[1].montant_ht, None);
        assert_eq!(
            reference_sans_fleche("---->8621295").as_deref(),
            Some("8621295")
        );
        assert_eq!(reference_sans_fleche("-> A12").as_deref(), Some("A12"));
        assert_eq!(reference_sans_fleche("-12"), None);
        assert_eq!(reference_sans_fleche("AB-12"), None);
    }

    /// Avoir U10 : lignes à -14,00 et -5,40 avec 0,19 d'éco : remises en positif.
    #[test]
    fn avoir_aux_lignes_negatives() {
        let mut l = vec![
            chiffree(dec!(5), dec!(2.8), Some(dec!(-14))),
            chiffree(dec!(1), dec!(5.4), Some(dec!(-5.4))),
        ];
        assert!(lignes_d_avoir_en_positif(&mut l));
        assert_eq!(l[0].montant_ht, Some(dec!(14)));
        assert!(!lignes_d_avoir_en_positif(&mut l));
    }

    /// Récapitulatif douanier (Pyramid) : des nombres sans article ne font pas une ligne.
    #[test]
    fn ligne_sans_article_ecartee() {
        let mut sans = ligne(dec!(374), None);
        sans.designation = None;
        sans.montant_ht = Some(dec!(702.25));
        let mut gencod = sans.clone();
        gencod.gencod = Some("5063457087050".into());
        let gardees = lignes_utiles(vec![sans, gencod, ligne(dec!(1), Some(dec!(2)))]);
        assert_eq!(gardees.len(), 2);
    }

    fn ligne(q: Decimal, pu: Option<Decimal>) -> Ligne {
        Ligne {
            reference: None,
            designation: Some("Article".into()),
            quantite: Some(q),
            unite: None,
            prix_unitaire_ht: pu,
            montant_ht: None,
            gencod: None,
            colis: None,
            pcb: None,
            remise_taux: None,
            taux_tva: None,
            deee_ht: None,
            ecomob_ht: None,
            pv_conseille: None,
            ajustements: Default::default(),
            enfants: Vec::new(),
        }
    }

    #[test]
    fn bl_sans_totaux() {
        // Lignes du BL LL1261103672 : PARURE 4 × 14,90 ; RIDEAU 6 × 4,50 + éco 0,11 ;
        // COUSSIN 6 × 2,20 + éco 0,30.
        let mut l = vec![
            ligne(dec!(4.0), Some(dec!(14.9))),
            ligne(dec!(6.0), Some(dec!(4.5))),
            ligne(dec!(6.0), Some(dec!(2.2))),
        ];
        l[1].deee_ht = Some(dec!(0.11));
        l[2].ecomob_ht = Some(dec!(0.3));
        let (mut ht, mut tva, mut ttc) = (None, None, None);
        assert_eq!(
            completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc),
            ["ht", "tva", "ttc"]
        );
        assert_eq!(l[0].montant_ht, Some(dec!(59.6)));
        assert_eq!(l[1].montant_ht, Some(dec!(27.0)));
        // 59,60 + 27,00 + 0,66 + 13,20 + 1,80
        assert_eq!(ht, Some(dec!(102.26)));
        assert_eq!(tva, Some(dec!(20.45)));
        assert_eq!(ttc, Some(dec!(122.71)));
    }

    #[test]
    fn remise_taux_et_ht_imprime() {
        let mut l = vec![
            ligne(dec!(10.0), Some(dec!(10.0))),
            ligne(dec!(2.0), Some(dec!(50.0))),
        ];
        l[0].remise_taux = Some(dec!(10.0));
        l[1].taux_tva = Some(dec!(5.5));
        let (mut ht, mut tva, mut ttc) = (None, None, None);
        assert_eq!(
            completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc).len(),
            3
        );
        assert_eq!(ht, Some(dec!(190.0)));
        assert_eq!(tva, Some(dec!(23.5))); // 90 × 20 % + 100 × 5,5 %
        assert_eq!(ttc, Some(dec!(213.5)));
        // HT imprimé : gardé, seuls TVA et TTC sont calculés.
        let (mut ht, mut tva, mut ttc) = (Some(dec!(100.0)), None, None);
        let mut l = vec![ligne(dec!(1.0), Some(dec!(100.0)))];
        assert_eq!(
            completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc),
            ["tva", "ttc"]
        );
        assert_eq!(
            (ht, tva, ttc),
            (Some(dec!(100.0)), Some(dec!(20.0)), Some(dec!(120.0)))
        );
    }

    #[test]
    fn centimes_exacts_sur_les_demis() {
        // 3 × 3,335 = 10,005 : 10,01 au centime ; en f64, 10.004999… donnait 10,00.
        assert_eq!(
            ((std::hint::black_box(3.0_f64) * 3.335) * 100.0).round() / 100.0,
            10.0
        );
        // 0,1 + 0,2 sur trois lignes, TVA 20 % d'un HT en ,x5.
        let mut l = vec![
            ligne(dec!(3), Some(dec!(3.335))),
            ligne(dec!(1), Some(dec!(0.1))),
            ligne(dec!(1), Some(dec!(0.2))),
        ];
        let (mut ht, mut tva, mut ttc) = (None, None, None);
        completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc);
        assert_eq!(l[0].montant_ht, Some(dec!(10.01)));
        assert_eq!(ht, Some(dec!(10.31)));
        // 10,31 × 20 % = 2,062 → 2,06 ; TTC = HT + TVA exactement.
        assert_eq!(tva, Some(dec!(2.06)));
        assert_eq!(ttc, Some(dec!(12.37)));
        // HT imprimé en ,x25 : 20 % de 10,125 = 2,025 → 2,03.
        let mut l = vec![ligne(dec!(1), Some(dec!(10.125)))];
        let (mut ht, mut tva, mut ttc) = (Some(dec!(10.125)), None, None);
        completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc);
        assert_eq!(tva, Some(dec!(2.03)));
    }

    #[test]
    fn montants_de_ligne_pris_pour_le_prix_recalcules() {
        // Le Nappage : PU 0,770 × 30 et 0,868 × 26 ; montant lu = le prix, HT = 45,67.
        let mut l = vec![ligne(dec!(30), None), ligne(dec!(26), Some(dec!(0.868)))];
        l[0].montant_ht = Some(dec!(0.770));
        l[1].montant_ht = Some(dec!(0.868));
        assert!(recaler_montants_lignes(
            &mut l,
            Some(dec!(45.67)),
            None,
            None
        ));
        assert_eq!(l[0].prix_unitaire_ht, Some(dec!(0.770)));
        assert_eq!(l[0].montant_ht, Some(dec!(23.10)));
        assert_eq!(l[1].montant_ht, Some(dec!(22.57)));
        // Montants déjà justes : rien ne change.
        assert!(!recaler_montants_lignes(
            &mut l,
            Some(dec!(45.67)),
            None,
            None
        ));
        // Prix au colis (2 colis de 13 à 11,284) : Σ prix × quantité ne colle pas, rien ne change.
        let mut l = vec![ligne(dec!(26), Some(dec!(11.284)))];
        l[0].montant_ht = Some(dec!(22.57));
        assert!(!recaler_montants_lignes(
            &mut l,
            Some(dec!(22.57)),
            None,
            None
        ));
        assert_eq!(l[0].montant_ht, Some(dec!(22.57)));
        // HT net d'une remise de pied et annexes comprises : 23,10 − 2,31 + 1,00.
        let mut l = vec![ligne(dec!(30), Some(dec!(0.770)))];
        l[0].montant_ht = Some(dec!(0.770));
        assert!(recaler_montants_lignes(
            &mut l,
            Some(dec!(21.79)),
            Some(dec!(2.31)),
            Some(dec!(1.00))
        ));
        assert_eq!(l[0].montant_ht, Some(dec!(23.10)));
    }

    #[test]
    fn code_eco_mobilier_oublie() {
        let mut l = ligne(dec!(6), Some(dec!(1)));
        l.ecomob_ht = Some(dec!(2020123456));
        l.deee_ht = Some(dec!(0.08));
        l.normaliser();
        assert_eq!(l.ecomob_ht, None);
        assert_eq!(l.deee_ht, Some(dec!(0.08)));
    }

    #[test]
    fn quantite_en_colis_recalee_sur_le_conditionnement() {
        // Facture LIDIS : Cond' 10, Quantité 2 (cartons), PU 1,250, montant 25,00.
        let mut l = ligne(dec!(2), Some(dec!(1.25)));
        l.pcb = Some(dec!(10));
        l.montant_ht = Some(dec!(25.00));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(20)));
        assert_eq!(l.colis, Some(dec!(2)));
        // Déjà en unités : rien ne change.
        let mut l = ligne(dec!(20), Some(dec!(1.25)));
        l.pcb = Some(dec!(10));
        l.montant_ht = Some(dec!(25.00));
        l.normaliser();
        assert_eq!((l.quantite, l.colis), (Some(dec!(20)), None));
        // Prix au colis : quantité × prix colle déjà, rien ne change.
        let mut l = ligne(dec!(2), Some(dec!(12.5)));
        l.pcb = Some(dec!(10));
        l.montant_ht = Some(dec!(25.00));
        l.normaliser();
        assert_eq!((l.quantite, l.colis), (Some(dec!(2)), None));
        // Remise de ligne prise en compte : 2 × 10 × 1,25 × 0,9 = 22,50.
        let mut l = ligne(dec!(2), Some(dec!(1.25)));
        l.pcb = Some(dec!(10));
        l.remise_taux = Some(dec!(10));
        l.montant_ht = Some(dec!(22.50));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(20)));
        // Colis lu différent de la quantité : on ne devine pas.
        let mut l = ligne(dec!(2), Some(dec!(1.25)));
        l.pcb = Some(dec!(10));
        l.colis = Some(dec!(3));
        l.montant_ht = Some(dec!(25.00));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(2)));
    }

    #[test]
    fn quantite_non_entiere_recalee_sur_montant_et_prix() {
        // Montant de la ligne lu comme quantité : 59,04 au lieu de 24 × 2,46.
        let mut l = ligne(dec!(59.04), Some(dec!(2.46)));
        l.montant_ht = Some(dec!(59.04));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(24)));
        // Montant entier recopié en quantité : 48 au lieu de 12 × 4,00.
        let mut l = ligne(dec!(48), Some(dec!(4)));
        l.montant_ht = Some(dec!(48));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(12)));
        // Remise de ligne : 24 × 2,46 × 0,9 = 53,14.
        let mut l = ligne(dec!(53.14), Some(dec!(2.46)));
        l.remise_taux = Some(dec!(10));
        l.montant_ht = Some(dec!(53.14));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(24)));
        // Juste : rien ne change (prix à 1 €, quantité = montant).
        let mut l = ligne(dec!(12), Some(dec!(1)));
        l.montant_ht = Some(dec!(12));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(12)));
        // Vendu au mètre ou au kg : quantité décimale gardée.
        let mut l = ligne(dec!(2.5), Some(dec!(4)));
        l.unite = Some("M".into());
        l.montant_ht = Some(dec!(10));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(2.5)));
        assert!(!l.quantite_impossible());
        let mut l = ligne(dec!(1.25), Some(dec!(8)));
        l.designation = Some("Tissu coton vendu à la coupe".into());
        l.montant_ht = Some(dec!(10));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(1.25)));
        // Sans quantité entière possible : gardée, mais signalée.
        let mut l = ligne(dec!(59.04), Some(dec!(2.47)));
        l.montant_ht = Some(dec!(59.04));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(59.04)));
        assert!(l.quantite_impossible());
        // Colis et PCB non entiers oubliés.
        let mut l = ligne(dec!(24), Some(dec!(2.46)));
        l.colis = Some(dec!(24));
        l.pcb = Some(dec!(2.46));
        l.normaliser();
        assert_eq!((l.colis, l.pcb), (Some(dec!(24)), None));
    }

    #[test]
    fn colis_accorde_a_la_quantite() {
        // BO0214 : 12 × 2,95 = 35,40, colis 4 × PCB 12 = 48 faux → colis 1.
        let mut l = ligne(dec!(12), Some(dec!(2.95)));
        l.montant_ht = Some(dec!(35.40));
        l.colis = Some(dec!(4));
        l.pcb = Some(dec!(12));
        l.normaliser();
        assert_eq!(
            (l.quantite, l.colis, l.pcb),
            (Some(dec!(12)), Some(dec!(1)), Some(dec!(12)))
        );
        // Division qui ne tombe pas juste : colis oublié.
        let mut l = ligne(dec!(10), Some(dec!(2)));
        l.montant_ht = Some(dec!(20));
        l.colis = Some(dec!(4));
        l.pcb = Some(dec!(12));
        assert!(l.accorder_colis());
        assert_eq!(l.colis, None);
        // Sans montant, rien ne départage : rien ne change.
        let mut l = ligne(dec!(12), Some(dec!(2.95)));
        l.colis = Some(dec!(4));
        l.pcb = Some(dec!(12));
        assert!(!l.accorder_colis());
    }

    #[test]
    fn quantite_non_entiere_signalee() {
        let mut l = vec![ligne(dec!(3), None), ligne(dec!(59.04), None)];
        let a = quantites_impossibles(&l).unwrap();
        assert!(a.contains("(59.04 pour « Article »)"), "{a}");
        l[1].unite = Some("kg".into());
        assert_eq!(quantites_impossibles(&l), None);
    }

    #[test]
    fn normaliser_a_la_precision_des_colonnes() {
        let mut l = ligne(dec!(1.23456), Some(dec!(1.234567)));
        l.montant_ht = Some(dec!(1000000000000));
        l.taux_tva = Some(dec!(5.5));
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(1.235)));
        assert_eq!(l.prix_unitaire_ht, Some(dec!(1.2346)));
        // Hors de numeric(14, 2) : oublié plutôt que de faire échouer l'écriture.
        assert_eq!(l.montant_ht, None);
        assert_eq!(l.taux_tva, Some(dec!(5.5)));
    }

    #[test]
    fn rien_si_une_ligne_sans_prix_ou_tout_imprime() {
        let mut l = vec![ligne(dec!(4.0), Some(dec!(14.9))), ligne(dec!(6.0), None)];
        let (mut ht, mut tva, mut ttc) = (None, None, None);
        assert!(completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc).is_empty());
        assert_eq!((ht, tva, ttc), (None, None, None));
        let mut l = vec![ligne(dec!(1.0), Some(dec!(10.0)))];
        let (mut ht, mut tva, mut ttc) = (Some(dec!(11.0)), Some(dec!(2.2)), Some(dec!(13.2)));
        assert!(completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc).is_empty());
        assert_eq!(ht, Some(dec!(11.0)));
        assert!(completer_montants_bl(&mut [], &mut None, &mut None, &mut None).is_empty());
    }
    /// Ligne de facture : quantité, prix, taux de TVA.
    fn ligne_tva(q: Decimal, pu: Decimal, taux: Option<Decimal>) -> Ligne {
        Ligne {
            taux_tva: taux,
            ..ligne(q, Some(pu))
        }
    }

    fn completer_facture(
        l: &mut [Ligne],
        ht: Option<Decimal>,
        tva: Option<Decimal>,
        ttc: Option<Decimal>,
    ) -> (
        Vec<&'static str>,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
    ) {
        let (mut ht, mut tva, mut ttc) = (ht, tva, ttc);
        let c = completer_montants_facture(l, &mut ht, &mut tva, &mut ttc);
        (c, ht, tva, ttc)
    }

    #[test]
    fn facture_sans_tva_ni_ttc() {
        // Facture SUD TRADING 261106204 : HT 484,80 imprimé, 20 % sur chaque ligne.
        let vingt = Some(dec!(20));
        let mut l = vec![
            ligne_tva(dec!(54), dec!(2.6), vingt),
            ligne_tva(dec!(48), dec!(2.4), vingt),
            ligne_tva(dec!(72), dec!(1.6), vingt),
            ligne_tva(dec!(12), dec!(4.5), vingt),
            ligne_tva(dec!(12), dec!(5), vingt),
            ligne_tva(dec!(0), dec!(0), vingt),
        ];
        assert_eq!(
            completer_facture(&mut l, Some(dec!(484.8)), None, None),
            (
                vec!["tva", "ttc"],
                Some(dec!(484.8)),
                Some(dec!(96.96)),
                Some(dec!(581.76))
            )
        );
        // Aucun total imprimé : le HT vient des lignes.
        assert_eq!(
            completer_facture(&mut l, None, None, None),
            (
                vec!["ht", "tva", "ttc"],
                Some(dec!(484.80)),
                Some(dec!(96.96)),
                Some(dec!(581.76))
            )
        );
        // Un seul taux : il vaut pour tout le HT imprimé, port compris (500 ≠ lignes).
        assert_eq!(
            completer_facture(&mut l, Some(dec!(500)), None, None),
            (
                vec!["tva", "ttc"],
                Some(dec!(500)),
                Some(dec!(100.00)),
                Some(dec!(600.00))
            )
        );
    }

    #[test]
    fn facture_deux_montants_sur_trois() {
        assert_eq!(
            completer_facture(&mut [], Some(dec!(100)), Some(dec!(20)), None),
            (
                vec!["ttc"],
                Some(dec!(100)),
                Some(dec!(20)),
                Some(dec!(120))
            )
        );
        assert_eq!(
            completer_facture(&mut [], Some(dec!(100)), None, Some(dec!(105.5))),
            (
                vec!["tva"],
                Some(dec!(100)),
                Some(dec!(5.5)),
                Some(dec!(105.5))
            )
        );
        assert_eq!(
            completer_facture(&mut [], None, Some(dec!(20)), Some(dec!(120))),
            (vec!["ht"], Some(dec!(100)), Some(dec!(20)), Some(dec!(120)))
        );
        // Rien à faire, ou rien à déduire.
        let rien = |ht, tva, ttc| completer_facture(&mut [], ht, tva, ttc).0.is_empty();
        assert!(rien(Some(dec!(100)), Some(dec!(20)), Some(dec!(120))));
        assert!(rien(Some(dec!(100)), None, None));
        assert!(rien(None, None, Some(dec!(120))));
        assert!(rien(None, None, None));
    }

    #[test]
    fn facture_taux_melanges_ou_inconnus() {
        // Deux taux et des lignes qui font le HT : TVA ligne à ligne.
        let mut l = vec![
            ligne_tva(dec!(10), dec!(10), Some(dec!(20))),
            ligne_tva(dec!(10), dec!(10), Some(dec!(5.5))),
        ];
        assert_eq!(
            completer_facture(&mut l, Some(dec!(200)), None, None),
            (
                vec!["tva", "ttc"],
                Some(dec!(200)),
                Some(dec!(25.50)),
                Some(dec!(225.50))
            )
        );
        // Deux taux mais un HT que les lignes n'expliquent pas : pas de calcul.
        assert!(
            completer_facture(&mut l, Some(dec!(230)), None, None)
                .0
                .is_empty()
        );
        // Un taux inconnu sur une ligne chiffrée : pas de taux par défaut pour une facture.
        let mut l = vec![
            ligne_tva(dec!(10), dec!(10), Some(dec!(20))),
            ligne_tva(dec!(1), dec!(5), None),
        ];
        assert!(
            completer_facture(&mut l, Some(dec!(105)), None, None)
                .0
                .is_empty()
        );
        // Une ligne sans prix : pas de calcul non plus.
        let mut l = vec![ligne(dec!(3), None)];
        assert!(
            completer_facture(&mut l, Some(dec!(105)), None, None)
                .0
                .is_empty()
        );
        // Avoir en négatif : la TVA suit le signe du HT.
        let mut l = vec![ligne_tva(dec!(2), dec!(50), Some(dec!(20)))];
        assert_eq!(
            completer_facture(&mut l, Some(dec!(-100)), None, None),
            (
                vec!["tva", "ttc"],
                Some(dec!(-100)),
                Some(dec!(-20.00)),
                Some(dec!(-120.00))
            )
        );
    }
}

#[cfg(test)]
mod tests_pages {
    use super::*;

    #[test]
    fn pages_lues() {
        let c = lire_les_pages(30);
        assert!(c.contains("pages 28-30"), "{c}");
        assert!(lire_les_pages(4).contains("4 pages"));
        let c = consigne_nouvel_essai(&["x".into()], Some("document.pdf"), Some(30));
        assert!(c.contains("document.pdf") && c.contains("pages 28-30"));
        assert!(!consigne_nouvel_essai(&[], None, Some(1)).contains("pages"));
    }
    #[test]
    fn ajustements_notes_avec_la_valeur_lue() {
        // Quantité imprimée en colis (2 colis de 10 à 1,50 € = 30 €) : 2 devient 20.
        let mut l = Ligne {
            quantite: Some(dec!(2)),
            pcb: Some(dec!(10)),
            prix_unitaire_ht: Some(dec!(1.5)),
            montant_ht: Some(dec!(30)),
            ..Default::default()
        };
        l.normaliser();
        assert_eq!(l.quantite, Some(dec!(20)));
        let a = &l.ajustements.0;
        assert!(a.iter().any(|a| a.regle == regle::COLIS_X_PCB
            && a.champ == "quantite"
            && a.avant == Some(dec!(2))
            && a.apres == Some(dec!(20))));

        // Code pris pour une éco-participation : oublié, la valeur lue reste dans la trace.
        let mut l = Ligne {
            quantite: Some(dec!(1)),
            ecomob_ht: Some(dec!(2020123456)),
            ..Default::default()
        };
        l.normaliser();
        assert_eq!(l.ecomob_ht, None);
        assert_eq!(l.ajustements.0[0].regle, regle::HORS_LIMITES);
        assert_eq!(l.ajustements.0[0].avant, Some(dec!(2020123456)));

        // Ligne lue juste : aucune trace, et rien dans le JSON.
        let mut l = Ligne {
            quantite: Some(dec!(3)),
            prix_unitaire_ht: Some(dec!(2)),
            montant_ht: Some(dec!(6)),
            ..Default::default()
        };
        l.normaliser();
        assert!(l.ajustements.est_vide());
        assert!(
            serde_json::to_value(&l)
                .unwrap()
                .get("ajustements")
                .is_none()
        );
    }

    #[test]
    fn montants_recales_notes_ligne_par_ligne() {
        // La colonne « montant » était le prix : 3 × 2 + 2 × 5 = 16 = HT.
        let mut lignes = vec![
            Ligne {
                quantite: Some(dec!(3)),
                montant_ht: Some(dec!(2)),
                ..Default::default()
            },
            Ligne {
                quantite: Some(dec!(2)),
                montant_ht: Some(dec!(5)),
                ..Default::default()
            },
        ];
        assert!(recaler_montants_lignes(
            &mut lignes,
            Some(dec!(16)),
            None,
            None
        ));
        let a = &lignes[0].ajustements.0;
        assert!(a.iter().any(|a| a.regle == regle::PRIX_X_QUANTITE
            && a.champ == "montant_ht"
            && a.avant == Some(dec!(2))
            && a.apres == Some(dec!(6))));
    }

    #[test]
    fn milliers_separes_par_une_espace_fine() {
        let n = nombres("NET A PAYER : 2\u{2009}436,41 EUR");
        assert!(n.contains(&dec!(2436.41)));
    }
}
