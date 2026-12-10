//! Données d'une facture à fabriquer (PDF et XML), indépendantes de la base.

use serde::{Deserialize, Serialize};
use time::Date;

use crate::montant::Decimal;

/// Une partie à la facture (émetteur ou client).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Partie {
    pub raison_sociale: String,
    pub forme_juridique: Option<String>,
    pub capital: Option<Decimal>,
    pub rcs: Option<String>,
    /// Adresse sur plusieurs lignes ; la dernière est « code postal ville ».
    pub adresse: String,
    pub siret: Option<String>,
    pub tva: Option<String>,
    pub telephone: Option<String>,
    pub courriel: Option<String>,
    pub site_web: Option<String>,
    pub iban: Option<String>,
    pub bic: Option<String>,
    pub code_client: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LigneFacture {
    pub designation: String,
    /// Texte sous la désignation (plusieurs lignes possibles).
    pub detail: Option<String>,
    pub quantite: Decimal,
    /// Unité de la quantité (« T », « kg »…), vide pour une pièce.
    pub unite: Option<String>,
    pub prix_unitaire_ht: Decimal,
    pub taux_tva: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Categorie {
    Service,
    Livraison,
    Mixte,
}

impl Categorie {
    pub fn depuis(s: &str) -> Option<Self> {
        match s {
            "service" => Some(Self::Service),
            "livraison" => Some(Self::Livraison),
            "mixte" => Some(Self::Mixte),
            _ => None,
        }
    }

    pub fn libelle(self) -> &'static str {
        match self {
            Self::Service => "Prestation de services",
            Self::Livraison => "Livraison de marchandises",
            Self::Mixte => "Livraison de marchandises et prestation de services",
        }
    }
}

/// Tout ce qu'il faut pour fabriquer la facture.
#[derive(Debug, Clone)]
pub struct FactureAImprimer {
    /// `None` : brouillon (filigrane, pas de XML figé).
    pub numero: Option<String>,
    pub avoir: bool,
    pub date_facture: Date,
    pub date_echeance: Option<Date>,
    /// Texte des conditions de règlement (« À réception »).
    pub conditions: String,
    pub categorie: Categorie,
    pub autoliquidation: bool,
    /// Mentions libres de la facture (en plus des mentions légales).
    pub mentions: Option<String>,
    /// Numéro et date de la facture corrigée, pour un avoir.
    pub avoir_de: Option<(String, Date)>,
    pub emetteur: Partie,
    pub client: Partie,
    pub lignes: Vec<LigneFacture>,
}

pub const MENTION_AUTOLIQUIDATION: &str = "Autoliquidation - art. 283-2 sexies du CGI";
