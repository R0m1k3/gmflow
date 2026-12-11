//! PDF Factur-X : Typst (embarqué) compose le PDF/A-3 depuis le gabarit `facture.typ`, avec le XML CII
//! en pièce jointe ; `lopdf` y ajoute ensuite les métadonnées XMP Factur-X.
//!
//! Ni navigateur ni service : tout tourne dans le processus de l'app. Les polices (Source Sans 3,
//! licence OFL) sont dans le binaire. C'est du calcul : l'appelant passe par `spawn_blocking`.

use std::collections::HashMap;
use std::sync::LazyLock;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use time::Date;
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, PdfStandard, PdfStandards};

use super::calcul::{self, Totaux};
use super::cii::{self, MENTION_ESCOMPTE, MENTION_INDEMNITE, MENTION_PENALITES};
use super::modele::{FactureAImprimer, MENTION_AUTOLIQUIDATION, Partie};

/// Gabarit versionné avec le code.
const GABARIT: &str = include_str!("facture.typ");

static POLICES: LazyLock<(LazyHash<FontBook>, Vec<Font>)> = LazyLock::new(|| {
    const FICHIERS: [&[u8]; 4] = [
        include_bytes!("../../assets/polices/SourceSans3-Regular.otf"),
        include_bytes!("../../assets/polices/SourceSans3-It.otf"),
        include_bytes!("../../assets/polices/SourceSans3-Semibold.otf"),
        include_bytes!("../../assets/polices/SourceSans3-Bold.otf"),
    ];
    let polices: Vec<Font> = FICHIERS
        .iter()
        .flat_map(|f| Font::iter(Bytes::new(*f)))
        .collect();
    (LazyHash::new(FontBook::from_fonts(&polices)), polices)
});

static BIBLIOTHEQUE: LazyLock<LazyHash<Library>> =
    LazyLock::new(|| LazyHash::new(<Library as LibraryExt>::default()));

struct Monde {
    principal: FileId,
    source: Source,
    fichiers: HashMap<String, Bytes>,
}

fn identifiant(chemin: &str) -> FileId {
    RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new(chemin).expect("chemin virtuel valide"),
    )
    .intern()
}

impl World for Monde {
    fn library(&self) -> &LazyHash<Library> {
        &BIBLIOTHEQUE
    }
    fn book(&self) -> &LazyHash<FontBook> {
        &POLICES.0
    }
    fn main(&self) -> FileId {
        self.principal
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.principal {
            Ok(self.source.clone())
        } else {
            Err(FileError::NotFound(id.vpath().get_without_slash().into()))
        }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let nom = id.vpath().get_without_slash();
        self.fichiers
            .get(nom)
            .cloned()
            .ok_or_else(|| FileError::NotFound(nom.into()))
    }
    fn font(&self, index: usize) -> Option<Font> {
        POLICES.1.get(index).cloned()
    }
    fn today(&self, _decalage: Option<typst::foundations::Duration>) -> Option<Datetime> {
        None
    }
}

fn fr_date(d: Date) -> String {
    format!("{:02}/{:02}/{:04}", d.day(), u8::from(d.month()), d.year())
}

fn ou_none(s: &Option<String>) -> Value {
    match s.as_deref().map(str::trim) {
        Some(v) if !v.is_empty() => Value::String(v.to_string()),
        _ => Value::Null,
    }
}

fn partie_json(p: &Partie) -> Value {
    json!({
        "nom": p.raison_sociale,
        "adresse": p.adresse.trim(),
        "siret": ou_none(&p.siret),
        "tva": ou_none(&p.tva),
        "telephone": ou_none(&p.telephone),
        "courriel": ou_none(&p.courriel),
        "site_web": ou_none(&p.site_web),
    })
}

/// « Société par actions simplifiée (SAS) - Capital de 4 000 € - RCS Nancy 429 844 004 »
fn pied_legal(e: &Partie) -> Vec<String> {
    let mut l1 = vec![e.raison_sociale.clone()];
    if let Some(f) = e.forme_juridique.as_deref().filter(|f| !f.is_empty()) {
        l1[0] = format!("{} - {f}", e.raison_sociale);
    }
    if let Some(c) = e.capital {
        l1.push(format!(
            "Capital de {} €",
            calcul::fr(c, if c.fract().is_zero() { 0 } else { 2 })
        ));
    }
    if let Some(r) = e.rcs.as_deref().filter(|r| !r.is_empty()) {
        l1.push(format!("RCS {r}"));
    }
    let mut l2 = Vec::new();
    if let Some(s) = e.siret.as_deref().filter(|s| !s.is_empty()) {
        l2.push(format!("SIRET : {s}"));
    }
    if let Some(t) = e.tva.as_deref().filter(|t| !t.is_empty()) {
        l2.push(format!("N° TVA intracommunautaire : {t}"));
    }
    let mut v = vec![l1.join(" - ")];
    if !l2.is_empty() {
        v.push(l2.join(" - "));
    }
    v
}

/// Données du gabarit : tout est déjà formaté.
fn donnees(f: &FactureAImprimer, totaux: &Totaux, avec_xml: bool) -> Value {
    let numero_affiche = f.numero.clone().unwrap_or_else(|| "Brouillon".into());
    let nature = if f.avoir { "Avoir" } else { "Facture" };
    let lignes: Vec<Value> = f
        .lignes
        .iter()
        .zip(&totaux.lignes)
        .map(|(l, total)| {
            let quantite = match l.unite.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                Some(u) => format!("{}\u{a0}{u}", calcul::fr_quantite(l.quantite)),
                None => calcul::fr_quantite(l.quantite),
            };
            json!({
                "designation": l.designation,
                "detail": ou_none(&l.detail),
                "taux": calcul::fr_taux(l.taux_tva),
                "prix": calcul::fr_prix(l.prix_unitaire_ht),
                "quantite": quantite,
                "total": calcul::fr(*total, 2),
            })
        })
        .collect();
    let par_taux: Vec<Value> = totaux
        .par_taux
        .iter()
        .map(|t| json!({"taux": calcul::fr_taux(t.taux), "tva": calcul::fr(t.tva, 2)}))
        .collect();
    let mut mentions_legales = vec![
        MENTION_PENALITES.to_string(),
        MENTION_INDEMNITE.to_string(),
        MENTION_ESCOMPTE.to_string(),
    ];
    if f.client.tva.is_none() {
        mentions_legales.push("N° de TVA du client non renseigné.".into());
    }
    json!({
        "titre": format!("{nature} {numero_affiche}"),
        "nature_titre": nature,
        "numero_affiche": numero_affiche,
        "brouillon": f.numero.is_none(),
        "date_iso": {"annee": f.date_facture.year(), "mois": u8::from(f.date_facture.month()), "jour": f.date_facture.day()},
        "date_facture": fr_date(f.date_facture),
        "date_echeance": f.date_echeance.map(fr_date).unwrap_or_else(|| "À réception".into()),
        "code_client": ou_none(&f.client.code_client),
        "reference_avoir": f.avoir_de.as_ref().map(|(n, d)| format!("Avoir sur la facture {n} du {}", fr_date(*d))),
        "emetteur": partie_json(&f.emetteur),
        "client": partie_json(&f.client),
        "categorie": f.categorie.libelle(),
        "lignes": lignes,
        "par_taux": par_taux,
        "total_ht": calcul::fr(totaux.ht, 2),
        "total_ttc": calcul::fr(totaux.ttc, 2),
        "libelle_ttc": if totaux.ttc.is_zero() { "Total TTC" } else if f.avoir { "Total TTC à rembourser" } else { "Total TTC à payer" },
        "conditions": f.conditions,
        "iban": ou_none(&f.emetteur.iban),
        "bic": ou_none(&f.emetteur.bic),
        "autoliquidation": f.autoliquidation,
        "mention_autoliquidation": MENTION_AUTOLIQUIDATION,
        "mentions": ou_none(&f.mentions),
        "mentions_legales": mentions_legales,
        "pied_legal": pied_legal(&f.emetteur),
        "avec_xml": avec_xml,
    })
}

/// Résultat de la fabrication : le PDF et, pour une facture émise, le XML qu'il contient.
pub struct PdfFabrique {
    pub pdf: Vec<u8>,
    pub xml: Option<String>,
}

/// Fabrique le PDF d'une facture. Avec un numéro : PDF/A-3 Factur-X (XML CII joint, métadonnées XMP).
/// Sans numéro : aperçu de brouillon avec filigrane, sans XML.
pub fn fabriquer(f: &FactureAImprimer) -> Result<PdfFabrique> {
    fabriquer_avec_annexe(f, None)
}

/// Pages d'une annexe PDF jointe à la facture au plus (l'appel à facture de TTM tient sur une page).
const ANNEXE_PAGES_MAX: usize = 5;
/// Résolution du rendu de l'annexe (points par pouce) : lisible à l'écran et à l'impression.
const ANNEXE_DPI: &str = "150";
/// Nom, dans le PDF/A-3, de l'original de l'annexe (pièce jointe en plus du XML Factur-X).
const ANNEXE_NOM_JOINT: &str = "appel-a-facture.pdf";

/// Rend les pages d'un PDF en PNG avec `pdftoppm` (poppler-utils, déjà dans l'image pour l'OCR ;
/// `GMFLOW_PDFTOPPM` pour un autre chemin). Typst ne sait pas inclure un PDF dans un PDF/A (la norme
/// l'interdit quand les polices de l'annexe ne sont pas embarquées, comme celles de WinDev) : l'annexe
/// est donc dessinée comme une image.
fn pages_annexe(annexe: &[u8]) -> Result<Vec<Vec<u8>>> {
    let dossier = std::env::temp_dir().join(format!("gmflow-annexe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dossier)?;
    let sortie = (|| -> Result<Vec<Vec<u8>>> {
        let source = dossier.join("annexe.pdf");
        std::fs::write(&source, annexe)?;
        let outil = std::env::var("GMFLOW_PDFTOPPM").unwrap_or_else(|_| "pdftoppm".into());
        let r = std::process::Command::new(&outil)
            .args([
                "-png",
                "-r",
                ANNEXE_DPI,
                "-f",
                "1",
                "-l",
                &ANNEXE_PAGES_MAX.to_string(),
            ])
            .arg(&source)
            .arg(dossier.join("page"))
            .output()
            .with_context(|| {
                format!("{outil} introuvable (poppler-utils) : l'appel ne peut pas être joint")
            })?;
        if !r.status.success() {
            return Err(anyhow!(
                "rendu de l'annexe PDF impossible : {}",
                String::from_utf8_lossy(&r.stderr).trim()
            ));
        }
        let mut noms: Vec<_> = std::fs::read_dir(&dossier)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "png"))
            .collect();
        noms.sort();
        let pages = noms
            .iter()
            .map(std::fs::read)
            .collect::<std::io::Result<Vec<_>>>()?;
        if pages.is_empty() {
            return Err(anyhow!("annexe PDF sans page"));
        }
        Ok(pages)
    })();
    let _ = std::fs::remove_dir_all(&dossier);
    sortie
}

/// Comme [`fabriquer`], avec en pages suivantes les pages d'un PDF joint (l'appel à facture de TTM
/// pour un rachat : « Merci de joindre ce document à votre facture »). Les pages sont des images de
/// l'original ; l'original lui-même est aussi joint au PDF/A-3 (relation `supplement`), à côté du XML
/// Factur-X, qui reste la seule facture électronique du fichier.
pub fn fabriquer_avec_annexe(f: &FactureAImprimer, annexe: Option<&[u8]>) -> Result<PdfFabrique> {
    let totaux = calcul::totaux(&f.lignes);
    let xml = f.numero.as_deref().map(|n| cii::produire(f, n, &totaux));
    let donnees = donnees(f, &totaux, xml.is_some());
    let mut source = GABARIT.to_string();
    if xml.is_some() {
        source.push_str(
            "\n#pdf.attach(\"factur-x.xml\", relationship: \"alternative\", mime-type: \"text/xml\", description: \"Facture électronique Factur-X (EN 16931)\")\n",
        );
    }
    let pages_png = match annexe {
        Some(a) => pages_annexe(a).context("annexe PDF")?,
        None => Vec::new(),
    };
    for i in 0..pages_png.len() {
        source.push_str(&format!(
            "\n#page(margin: 0pt, footer: none, background: none)[#image(\"annexe-{i}.png\", width: 100%, height: 100%, fit: \"contain\")]\n"
        ));
    }
    if annexe.is_some() {
        source.push_str(&format!(
            "\n#pdf.attach(\"{ANNEXE_NOM_JOINT}\", relationship: \"supplement\", mime-type: \"application/pdf\", description: \"Appel à facture joint\")\n"
        ));
    }
    let mut fichiers = HashMap::new();
    if let Some(a) = annexe {
        fichiers.insert(ANNEXE_NOM_JOINT.to_string(), Bytes::new(a.to_vec()));
    }
    for (i, png) in pages_png.into_iter().enumerate() {
        fichiers.insert(format!("annexe-{i}.png"), Bytes::new(png));
    }
    fichiers.insert(
        "donnees.json".to_string(),
        Bytes::new(serde_json::to_vec(&donnees)?),
    );
    if let Some(x) = &xml {
        fichiers.insert(
            cii::NOM_FICHIER.to_string(),
            Bytes::new(x.clone().into_bytes()),
        );
    }
    let principal = identifiant("facture.typ");
    let monde = Monde {
        principal,
        source: Source::new(principal, source),
        fichiers,
    };
    let resultat = typst::compile::<PagedDocument>(&monde);
    let document = resultat.output.map_err(|erreurs| {
        let texte: Vec<String> = erreurs.iter().map(|e| e.message.to_string()).collect();
        anyhow!("gabarit de facture : {}", texte.join(" ; "))
    })?;
    let options = PdfOptions {
        standards: if xml.is_some() {
            PdfStandards::new(&[PdfStandard::A_3b]).map_err(|e| anyhow!("norme PDF/A-3 : {e:?}"))?
        } else {
            PdfStandards::default()
        },
        ..PdfOptions::default()
    };
    let pdf = typst_pdf::pdf(&document, &options)
        .map_err(|erreurs| {
            let texte: Vec<String> = erreurs.iter().map(|e| e.message.to_string()).collect();
            anyhow!("export PDF : {}", texte.join(" ; "))
        })
        .context("fabrication du PDF")?;
    let pdf = if xml.is_some() {
        ajouter_xmp_facturx(&pdf).context("métadonnées XMP Factur-X")?
    } else {
        pdf
    };
    Ok(PdfFabrique { pdf, xml })
}

const ESPACE_FX: &str = "urn:factur-x:pdfa:CrossIndustryDocument:invoice:1p0#";

/// Schéma d'extension PDF/A déclarant les propriétés Factur-X (exigé pour un PDF/A-3 Factur-X).
fn schema_facturx() -> String {
    let propriete = |nom: &str, description: &str| {
        format!(
            "<rdf:li rdf:parseType=\"Resource\"><pdfaProperty:name>{nom}</pdfaProperty:name>\
             <pdfaProperty:valueType>Text</pdfaProperty:valueType>\
             <pdfaProperty:category>external</pdfaProperty:category>\
             <pdfaProperty:description>{description}</pdfaProperty:description></rdf:li>"
        )
    };
    format!(
        "<rdf:li rdf:parseType=\"Resource\"><pdfaSchema:schema>Factur-X PDFA Extension Schema</pdfaSchema:schema>\
         <pdfaSchema:namespaceURI>{ESPACE_FX}</pdfaSchema:namespaceURI><pdfaSchema:prefix>fx</pdfaSchema:prefix>\
         <pdfaSchema:property><rdf:Seq>{}{}{}{}</rdf:Seq></pdfaSchema:property></rdf:li>",
        propriete("DocumentFileName", "name of the embedded XML invoice file"),
        propriete("DocumentType", "INVOICE"),
        propriete("Version", "The actual version of the Factur-X XML schema"),
        propriete(
            "ConformanceLevel",
            "The conformance level of the embedded Factur-X data"
        ),
    )
}

/// Ajoute au flux XMP écrit par Typst les propriétés Factur-X (type, nom du fichier, version, profil)
/// et leur déclaration PDF/A. Les lecteurs Factur-X (Mustang, veraPDF, les plateformes agréées) s'en
/// servent pour reconnaître le profil sans ouvrir le XML.
fn ajouter_xmp_facturx(pdf: &[u8]) -> Result<Vec<u8>> {
    let mut doc = lopdf::Document::load_mem(pdf).context("lecture du PDF fabriqué")?;
    let reference = doc
        .catalog()
        .context("catalogue")?
        .get(b"Metadata")
        .context("pas de métadonnées XMP")?
        .as_reference()
        .context("métadonnées XMP")?;
    let flux = doc
        .get_object_mut(reference)
        .context("objet XMP")?
        .as_stream_mut()
        .context("flux XMP")?;
    let brut = if flux.dict.has(b"Filter") {
        flux.decompressed_content().context("flux XMP compressé")?
    } else {
        flux.content.clone()
    };
    let mut xmp = String::from_utf8(brut).context("XMP en UTF-8")?;
    let fin_schemas = "</rdf:Bag></pdfaExtension:schemas>";
    let fin_rdf = "</rdf:RDF>";
    if !xmp.contains(fin_schemas) || !xmp.contains(fin_rdf) {
        return Err(anyhow!("forme inattendue du XMP de Typst"));
    }
    xmp = xmp.replacen(
        fin_schemas,
        &format!("{}{fin_schemas}", schema_facturx()),
        1,
    );
    let proprietes = format!(
        "<rdf:Description rdf:about=\"\" xmlns:fx=\"{ESPACE_FX}\"><fx:DocumentType>INVOICE</fx:DocumentType>\
         <fx:DocumentFileName>{}</fx:DocumentFileName><fx:Version>1.0</fx:Version>\
         <fx:ConformanceLevel>EN 16931</fx:ConformanceLevel></rdf:Description>",
        cii::NOM_FICHIER
    );
    xmp = xmp.replacen(fin_rdf, &format!("{proprietes}{fin_rdf}"), 1);
    flux.dict.remove(b"Filter");
    flux.dict.remove(b"DecodeParms");
    flux.set_content(xmp.into_bytes());
    let mut sortie = Vec::new();
    doc.save_to(&mut sortie).context("écriture du PDF")?;
    Ok(sortie)
}
