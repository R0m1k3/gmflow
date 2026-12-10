//! Module Facturation : factures émises par les sociétés (libres, RTMP, rachat TTM).
//!
//! - [`calcul`] : montants exacts (arrondi par ligne puis par taux de TVA) ;
//! - [`cii`] : XML Factur-X (CII, profil EN 16931) ;
//! - [`pdf`] : PDF/A-3 Factur-X fabriqué par Typst, XML joint ;
//! - [`rtmp`] : contrats de facturation mensuelle (RTMP), CA d'Apiflow, préparation du mois ;
//!
//! Tout ce module est réservé aux administrateurs (voir `docs/facturation.md`).

pub mod base;
pub mod calcul;
pub mod cii;
pub mod modele;
pub mod numero;
pub mod pdf;
pub mod rtmp;
