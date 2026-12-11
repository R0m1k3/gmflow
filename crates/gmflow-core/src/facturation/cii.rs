//! XML Factur-X (CII, profil EN 16931), joint au PDF/A-3 de la facture.

use quick_xml::escape::escape;
use time::Date;

use crate::montant::Decimal;

use super::calcul::Totaux;
use super::modele::{FactureAImprimer, MENTION_AUTOLIQUIDATION, Partie};

pub const NOM_FICHIER: &str = "factur-x.xml";
const PROFIL: &str = "urn:cen.eu:en16931:2017";

/// Mention de pénalités (code de note PMD) et d'indemnité de recouvrement (PMT) : B2B, d'office.
pub const MENTION_PENALITES: &str = "En cas de retard de paiement, des pénalités de retard sont exigibles au taux de trois fois le taux d'intérêt légal.";
pub const MENTION_INDEMNITE: &str =
    "Indemnité forfaitaire pour frais de recouvrement en cas de retard de paiement : 40 €.";
pub const MENTION_ESCOMPTE: &str = "Pas d'escompte pour paiement anticipé.";

/// Code d'unité UN/ECE (recommandation 20) d'une unité écrite à la main.
pub fn code_unite(unite: Option<&str>) -> &'static str {
    match unite.map(|u| u.trim().to_lowercase()).as_deref() {
        Some("t" | "tonne" | "tonnes" | "tne") => "TNE",
        Some("kg" | "kilo" | "kilos") => "KGM",
        Some("g") => "GRM",
        Some("m") => "MTR",
        Some("m2" | "m²") => "MTK",
        Some("m3" | "m³") => "MTQ",
        Some("l" | "litre" | "litres") => "LTR",
        Some("h" | "heure" | "heures") => "HUR",
        Some("j" | "jour" | "jours") => "DAY",
        Some("mois") => "MON",
        _ => "C62",
    }
}

pub fn date_102(d: Date) -> String {
    format!("{:04}{:02}{:02}", d.year(), u8::from(d.month()), d.day())
}

/// Rue(s) puis « code postal ville » : la dernière ligne est lue comme code postal et ville.
pub fn decouper_adresse(adresse: &str) -> (Vec<String>, Option<String>, Option<String>) {
    let mut lignes: Vec<String> = adresse
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let mut cp = None;
    let mut ville = None;
    if let Some(derniere) = lignes.last()
        && let Some((a, b)) = derniere.split_once(' ')
        && a.len() == 5
        && a.chars().all(|c| c.is_ascii_digit())
    {
        cp = Some(a.to_string());
        ville = Some(b.trim().to_string());
        lignes.pop();
    }
    (lignes, cp, ville)
}

fn montant(v: Decimal) -> String {
    format!("{:.2}", crate::montant::centimes(v))
}

fn prix(v: Decimal) -> String {
    let v = crate::montant::arrondi(v, 4).normalize();
    format!("{:.*}", v.scale().max(2) as usize, v)
}

fn quantite(v: Decimal) -> String {
    let v = crate::montant::arrondi(v, 3).normalize();
    format!("{:.*}", v.scale() as usize, v)
}

fn taux(v: Decimal) -> String {
    format!("{:.2}", crate::montant::arrondi(v, 2))
}

fn chiffres(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

struct Xml {
    sortie: String,
    niveau: usize,
}

impl Xml {
    fn ouvrir(&mut self, nom: &str) {
        self.indent();
        self.sortie.push_str(&format!("<{nom}>\n"));
        self.niveau += 1;
    }
    fn ouvrir_attr(&mut self, nom: &str, attrs: &str) {
        self.indent();
        self.sortie.push_str(&format!("<{nom} {attrs}>\n"));
        self.niveau += 1;
    }
    fn fermer(&mut self, nom: &str) {
        self.niveau -= 1;
        self.indent();
        self.sortie.push_str(&format!("</{nom}>\n"));
    }
    fn texte(&mut self, nom: &str, v: &str) {
        self.indent();
        self.sortie
            .push_str(&format!("<{nom}>{}</{nom}>\n", escape(v)));
    }
    fn texte_attr(&mut self, nom: &str, attrs: &str, v: &str) {
        self.indent();
        self.sortie
            .push_str(&format!("<{nom} {attrs}>{}</{nom}>\n", escape(v)));
    }
    fn vide(&mut self, nom: &str) {
        self.indent();
        self.sortie.push_str(&format!("<{nom}/>\n"));
    }
    fn indent(&mut self) {
        for _ in 0..self.niveau {
            self.sortie.push_str("  ");
        }
    }
}

fn partie(x: &mut Xml, balise: &str, p: &Partie) {
    x.ouvrir(balise);
    x.texte("ram:Name", &p.raison_sociale);
    if let Some(s) = p.siret.as_deref().map(chiffres).filter(|s| !s.is_empty()) {
        x.ouvrir("ram:SpecifiedLegalOrganization");
        x.texte_attr("ram:ID", "schemeID=\"0002\"", &s);
        x.fermer("ram:SpecifiedLegalOrganization");
    }
    let (rues, cp, ville) = decouper_adresse(&p.adresse);
    x.ouvrir("ram:PostalTradeAddress");
    if let Some(c) = &cp {
        x.texte("ram:PostcodeCode", c);
    }
    if let Some(r) = rues.first() {
        x.texte("ram:LineOne", r);
    }
    if let Some(r) = rues.get(1) {
        x.texte("ram:LineTwo", r);
    }
    if let Some(v) = &ville {
        x.texte("ram:CityName", v);
    }
    x.texte("ram:CountryID", "FR");
    x.fermer("ram:PostalTradeAddress");
    if let Some(c) = p.courriel.as_deref().filter(|c| c.contains('@')) {
        x.ouvrir("ram:URIUniversalCommunication");
        x.texte_attr("ram:URIID", "schemeID=\"EM\"", c);
        x.fermer("ram:URIUniversalCommunication");
    }
    if let Some(t) = p.tva.as_deref().map(chiffres).filter(|t| !t.is_empty()) {
        x.ouvrir("ram:SpecifiedTaxRegistration");
        x.texte_attr("ram:ID", "schemeID=\"VA\"", &t);
        x.fermer("ram:SpecifiedTaxRegistration");
    }
    x.fermer(balise);
}

fn note(x: &mut Xml, code: &str, texte: &str) {
    x.ouvrir("ram:IncludedNote");
    x.texte("ram:Content", texte);
    x.texte("ram:SubjectCode", code);
    x.fermer("ram:IncludedNote");
}

/// Catégorie de TVA EN 16931 d'un taux : `AE` (autoliquidation), `S` (taux normal ou réduit),
/// `Z` (taux nul).
fn categorie(t: Decimal, autoliquidation: bool) -> &'static str {
    if t.is_zero() {
        if autoliquidation { "AE" } else { "Z" }
    } else {
        "S"
    }
}

/// XML CII de la facture. `numero` est celui attribué à l'émission.
pub fn produire(f: &FactureAImprimer, numero: &str, totaux: &Totaux) -> String {
    let mut x = Xml {
        sortie: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"),
        niveau: 0,
    };
    x.ouvrir_attr(
        "rsm:CrossIndustryInvoice",
        "xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\" \
         xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\" \
         xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\" \
         xmlns:qdt=\"urn:un:unece:uncefact:data:standard:QualifiedDataType:100\"",
    );
    x.ouvrir("rsm:ExchangedDocumentContext");
    x.ouvrir("ram:GuidelineSpecifiedDocumentContextParameter");
    x.texte("ram:ID", PROFIL);
    x.fermer("ram:GuidelineSpecifiedDocumentContextParameter");
    x.fermer("rsm:ExchangedDocumentContext");

    x.ouvrir("rsm:ExchangedDocument");
    x.texte("ram:ID", numero);
    x.texte("ram:TypeCode", if f.avoir { "381" } else { "380" });
    x.ouvrir("ram:IssueDateTime");
    x.texte_attr(
        "udt:DateTimeString",
        "format=\"102\"",
        &date_102(f.date_facture),
    );
    x.fermer("ram:IssueDateTime");
    note(&mut x, "PMD", MENTION_PENALITES);
    note(&mut x, "PMT", MENTION_INDEMNITE);
    note(&mut x, "AAB", MENTION_ESCOMPTE);
    if let Some(m) = f.mentions.as_deref().filter(|m| !m.trim().is_empty()) {
        note(&mut x, "AAI", m.trim());
    }
    x.fermer("rsm:ExchangedDocument");

    x.ouvrir("rsm:SupplyChainTradeTransaction");
    for (i, (l, total)) in f.lignes.iter().zip(&totaux.lignes).enumerate() {
        x.ouvrir("ram:IncludedSupplyChainTradeLineItem");
        x.ouvrir("ram:AssociatedDocumentLineDocument");
        x.texte("ram:LineID", &(i + 1).to_string());
        if let Some(d) = l.detail.as_deref().filter(|d| !d.trim().is_empty()) {
            x.ouvrir("ram:IncludedNote");
            x.texte("ram:Content", d.trim());
            x.fermer("ram:IncludedNote");
        }
        x.fermer("ram:AssociatedDocumentLineDocument");
        x.ouvrir("ram:SpecifiedTradeProduct");
        x.texte("ram:Name", &l.designation);
        x.fermer("ram:SpecifiedTradeProduct");
        x.ouvrir("ram:SpecifiedLineTradeAgreement");
        x.ouvrir("ram:NetPriceProductTradePrice");
        x.texte("ram:ChargeAmount", &prix(l.prix_unitaire_ht));
        x.fermer("ram:NetPriceProductTradePrice");
        x.fermer("ram:SpecifiedLineTradeAgreement");
        x.ouvrir("ram:SpecifiedLineTradeDelivery");
        x.texte_attr(
            "ram:BilledQuantity",
            &format!("unitCode=\"{}\"", code_unite(l.unite.as_deref())),
            &quantite(l.quantite),
        );
        x.fermer("ram:SpecifiedLineTradeDelivery");
        x.ouvrir("ram:SpecifiedLineTradeSettlement");
        x.ouvrir("ram:ApplicableTradeTax");
        x.texte("ram:TypeCode", "VAT");
        x.texte("ram:CategoryCode", categorie(l.taux_tva, f.autoliquidation));
        x.texte("ram:RateApplicablePercent", &taux(l.taux_tva));
        x.fermer("ram:ApplicableTradeTax");
        x.ouvrir("ram:SpecifiedTradeSettlementLineMonetarySummation");
        x.texte("ram:LineTotalAmount", &montant(*total));
        x.fermer("ram:SpecifiedTradeSettlementLineMonetarySummation");
        x.fermer("ram:SpecifiedLineTradeSettlement");
        x.fermer("ram:IncludedSupplyChainTradeLineItem");
    }

    x.ouvrir("ram:ApplicableHeaderTradeAgreement");
    partie(&mut x, "ram:SellerTradeParty", &f.emetteur);
    partie(&mut x, "ram:BuyerTradeParty", &f.client);
    x.fermer("ram:ApplicableHeaderTradeAgreement");
    x.vide("ram:ApplicableHeaderTradeDelivery");

    x.ouvrir("ram:ApplicableHeaderTradeSettlement");
    x.texte("ram:InvoiceCurrencyCode", "EUR");
    if let Some(iban) = f
        .emetteur
        .iban
        .as_deref()
        .map(chiffres)
        .filter(|i| !i.is_empty())
    {
        x.ouvrir("ram:SpecifiedTradeSettlementPaymentMeans");
        x.texte("ram:TypeCode", "58");
        x.ouvrir("ram:PayeePartyCreditorFinancialAccount");
        x.texte("ram:IBANID", &iban);
        x.fermer("ram:PayeePartyCreditorFinancialAccount");
        if let Some(bic) = f
            .emetteur
            .bic
            .as_deref()
            .map(chiffres)
            .filter(|b| !b.is_empty())
        {
            x.ouvrir("ram:PayeeSpecifiedCreditorFinancialInstitution");
            x.texte("ram:BICID", &bic);
            x.fermer("ram:PayeeSpecifiedCreditorFinancialInstitution");
        }
        x.fermer("ram:SpecifiedTradeSettlementPaymentMeans");
    }
    for t in &totaux.par_taux {
        let cat = categorie(t.taux, f.autoliquidation);
        x.ouvrir("ram:ApplicableTradeTax");
        x.texte("ram:CalculatedAmount", &montant(t.tva));
        x.texte("ram:TypeCode", "VAT");
        if cat == "AE" {
            x.texte("ram:ExemptionReason", MENTION_AUTOLIQUIDATION);
        }
        x.texte("ram:BasisAmount", &montant(t.base_ht));
        x.texte("ram:CategoryCode", cat);
        if cat == "AE" {
            x.texte("ram:ExemptionReasonCode", "VATEX-EU-AE");
        }
        x.texte("ram:RateApplicablePercent", &taux(t.taux));
        x.fermer("ram:ApplicableTradeTax");
    }
    x.ouvrir("ram:SpecifiedTradePaymentTerms");
    x.texte("ram:Description", &f.conditions);
    if let Some(e) = f.date_echeance {
        x.ouvrir("ram:DueDateDateTime");
        x.texte_attr("udt:DateTimeString", "format=\"102\"", &date_102(e));
        x.fermer("ram:DueDateDateTime");
    }
    x.fermer("ram:SpecifiedTradePaymentTerms");
    x.ouvrir("ram:SpecifiedTradeSettlementHeaderMonetarySummation");
    x.texte("ram:LineTotalAmount", &montant(totaux.ht));
    x.texte("ram:TaxBasisTotalAmount", &montant(totaux.ht));
    x.texte_attr(
        "ram:TaxTotalAmount",
        "currencyID=\"EUR\"",
        &montant(totaux.tva),
    );
    x.texte("ram:GrandTotalAmount", &montant(totaux.ttc));
    x.texte("ram:DuePayableAmount", &montant(totaux.ttc));
    x.fermer("ram:SpecifiedTradeSettlementHeaderMonetarySummation");
    if let Some((n, d)) = &f.avoir_de {
        x.ouvrir("ram:InvoiceReferencedDocument");
        x.texte("ram:IssuerAssignedID", n);
        x.ouvrir("ram:FormattedIssueDateTime");
        x.texte_attr("qdt:DateTimeString", "format=\"102\"", &date_102(*d));
        x.fermer("ram:FormattedIssueDateTime");
        x.fermer("ram:InvoiceReferencedDocument");
    }
    x.fermer("ram:ApplicableHeaderTradeSettlement");
    x.fermer("rsm:SupplyChainTradeTransaction");
    x.fermer("rsm:CrossIndustryInvoice");
    x.sortie
}
