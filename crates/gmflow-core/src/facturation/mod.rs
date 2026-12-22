//! Module Facturation : factures émises par les sociétés (libres, RTMP, rachat TTM).
//!
//! - [`calcul`] : montants exacts (arrondi par ligne puis par taux de TVA) ;
//! - [`cii`] : XML Factur-X (CII, profil EN 16931) ;
//! - [`envoi`] : envoi au client, dépôt Dext/Yooz, paiement ;
//! - [`palettes`] : palettes rachetées par BMB (prix, facture d'un enlèvement) ;
//! - [`pdf`] : PDF/A-3 Factur-X fabriqué par Typst, XML joint ;
//! - [`rtmp`] : contrats de facturation mensuelle (RTMP), CA d'Apiflow, préparation du mois ;
//! - [`ttm`] : rachat TTM (appels à facture lus ou saisis, facture de rachat, solde mensuel) ;
//!
//! Tout ce module est réservé aux administrateurs (voir `docs/facturation.md`).

pub mod base;
pub mod calcul;
pub mod cii;
pub mod envoi;
pub mod modele;
pub mod numero;
pub mod palettes;
pub mod pdf;
pub mod rtmp;
pub mod ttm;
