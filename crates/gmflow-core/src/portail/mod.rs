//! Portails fournisseurs : sites où un fournisseur dépose ses factures, avoirs et BL au lieu de
//! les envoyer par mail. Une boîte `boite_mail` avec `portail` non nul est relevée par le
//! connecteur du portail ; chaque pièce entre dans GMFlow comme un mail reçu avec la pièce jointe
//! (voir `docs/portails.md`). Ses `dossiers` sont les codes magasin relevés.

pub mod easyrea;

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};

/// Portails connus (valeurs de `boite_mail.portail`).
pub const PORTAILS: &[&str] = &["easyrea"];

/// Nom affiché d'un portail.
pub fn nom(portail: &str) -> &'static str {
    match portail {
        "easyrea" => "EasyRé@",
        _ => "Portail",
    }
}

/// Fournisseur d'un mail fabriqué par la relève d'un portail (expéditeur fixe du portail) : ses
/// pièces viennent toutes de lui, quoi qu'on lise dedans.
pub fn fournisseur_de(expediteur: &str) -> Option<&'static str> {
    expediteur
        .trim()
        .eq_ignore_ascii_case("portail@easyrea.com")
        .then_some("JJA")
}

/// Serveur affiché pour une boîte portail (colonne `serveur`, obligatoire).
pub fn serveur(portail: &str) -> &'static str {
    match portail {
        "easyrea" => "easyrea.com",
        _ => "portail",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErreurPortail {
    /// Identifiant ou mot de passe refusé.
    Refus(String),
    Autre(String),
}

impl std::fmt::Display for ErreurPortail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refus(m) | Self::Autre(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ErreurPortail {}

/// Un magasin du compte (`code` = `26662-1`, comme dans `boite_mail.dossiers`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Magasin {
    pub code: String,
    pub nom: String,
    pub ville: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Genre {
    Facture,
    Avoir,
    Bl,
}

impl Genre {
    pub fn libelle(self) -> &'static str {
        match self {
            Self::Facture => "Facture",
            Self::Avoir => "Avoir",
            Self::Bl => "BL",
        }
    }
}

/// Une pièce trouvée sur le portail (pas encore téléchargée).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PiecePortail {
    pub magasin: String,
    pub genre: Genre,
    /// Numéro de facture ou d'avoir ; pour un BL, ses numéros séparés par `,`.
    pub numero: String,
    pub date: Option<time::Date>,
    pub nom_fichier: String,
    /// Données propres au portail pour le téléchargement (BL : numéro de commande).
    pub cle: String,
}

impl PiecePortail {
    pub fn type_mime(&self) -> &'static str {
        if self.nom_fichier.ends_with(".xlsx") {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        } else {
            "application/pdf"
        }
    }
}

fn propre(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Message-ID du mail d'une pièce : une pièce n'entre qu'une fois.
pub fn message_id(portail: &str, p: &PiecePortail) -> String {
    format!(
        "<{}.{}.{}@portail.gmflow>",
        propre(portail),
        propre(&p.magasin),
        propre(&p.numero)
    )
}

/// Mail (EML) d'une pièce du portail, la pièce en pièce jointe.
pub fn eml(portail: &str, expediteur: &str, p: &PiecePortail, contenu: Vec<u8>) -> Vec<u8> {
    let de = Mailbox::new(
        Some(format!("{expediteur} ({})", nom(portail))),
        "portail@easyrea.com".parse().expect("adresse fixe valide"),
    );
    let a: Mailbox = "gmflow@portail.invalid"
        .parse()
        .expect("adresse fixe valide");
    let objet = format!("{} {}", p.genre.libelle(), p.numero);
    let texte = format!(
        "{} {} relevé(e) sur {} (magasin {}).",
        p.genre.libelle(),
        p.numero,
        nom(portail),
        p.magasin
    );
    let ct = ContentType::parse(p.type_mime()).expect("type fixe valide");
    let b = lettre::Message::builder()
        .from(de)
        .to(a)
        .subject(objet)
        .message_id(Some(message_id(portail, p)));
    // Date du mail = jour de la relève (comme un mail reçu) : la date de la pièce est lue dans
    // la pièce ; celle d'un BL (date de commande) déclencherait trop tôt « BL sans facture ».
    let m = b
        .multipart(
            MultiPart::mixed()
                .singlepart(SinglePart::plain(texte))
                .singlepart(Attachment::new(p.nom_fichier.clone()).body(contenu, ct)),
        )
        .expect("mail valide");
    m.formatted()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece() -> PiecePortail {
        PiecePortail {
            magasin: "26662-1".into(),
            genre: Genre::Facture,
            numero: "JJASA26FAC0154971".into(),
            date: Some(time::macros::date!(2026 - 11 - 23)),
            nom_fichier: "Facture JJASA26FAC0154971.pdf".into(),
            cle: "JJASA26FAC0154971".into(),
        }
    }

    #[test]
    fn message_id_stable() {
        assert_eq!(
            message_id("easyrea", &piece()),
            "<easyrea.26662-1.JJASA26FAC0154971@portail.gmflow>"
        );
        let mut bl = piece();
        bl.numero = "FX1-1,FX2-1".into();
        assert_eq!(
            message_id("easyrea", &bl),
            "<easyrea.26662-1.FX1-1_FX2-1@portail.gmflow>"
        );
    }

    #[test]
    fn eml_lisible_avec_la_piece() {
        let brut = eml("easyrea", "JJA", &piece(), b"%PDF-1.7 essai".to_vec());
        let d = crate::eml::decouper(&brut).unwrap();
        assert_eq!(
            d.message_id,
            "easyrea.26662-1.JJASA26FAC0154971@portail.gmflow"
        );
        assert_eq!(d.objet, "Facture JJASA26FAC0154971");
        assert_eq!(d.expediteur, "portail@easyrea.com");
        assert_eq!(d.pieces.len(), 1);
        assert_eq!(d.pieces[0].nom, "Facture JJASA26FAC0154971.pdf");
        assert_eq!(d.pieces[0].type_mime, "application/pdf");
        let jour = d.date.unwrap();
        assert!(
            (time::OffsetDateTime::now_utc() - jour)
                .whole_minutes()
                .abs()
                < 5
        );
    }
}
