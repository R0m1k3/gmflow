//! Envoi des factures émises : au client depuis la boîte mail de la société émettrice, dépôt dans
//! le Dext/Yooz des sociétés, essai, paiement. Seule la demande et le suivi sont ici (base de
//! données, texte du message) ; le SMTP part du worker (`gmflow-worker::envoi_facture`).
//!
//! Règles : un envoi ne part jamais seul (chaque demande vient d'un clic confirmé), le message est
//! figé à la demande, une demande déjà envoyée ou en cours refuse de partir deux fois sans un
//! « renvoyer » explicite, une relance ne reprend que les envois en erreur.

use anyhow::Context;
use lettre::Message;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use time::Date;

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

use super::base::{ErreurFacturation, journaliser};
use super::calcul;
use crate::montant::Decimal;

/// Variables des modèles d'objet et de texte, avec leur sens (affiché dans l'interface).
pub const VARIABLES: &[(&str, &str)] = &[
    ("numero", "numéro de la facture ou de l'avoir"),
    ("mois", "mois de la période facturée (novembre 2026)"),
    ("montant", "total TTC (5 742,44 €)"),
    ("client", "raison sociale du client"),
    ("societe", "raison sociale de l'émetteur"),
    ("date", "date de la facture (01/12/2026)"),
    ("echeance", "date d'échéance"),
    ("type", "« facture » ou « avoir »"),
];

/// Un envoi resté en cours plus longtemps a été interrompu (worker arrêté) : on ne sait pas s'il
/// est parti.
pub const BLOQUE_MINUTES: i32 = 15;

/// Plus de factures que cela dans un envoi groupé : refusé.
pub const GROUPE_MAX: usize = 100;

pub const MODELE_CORPS_DEFAUT: &str = "Bonjour,\n\nVeuillez trouver ci-joint votre {type} n° {numero} du {date}, d'un montant de {montant} TTC.\n\nCordialement,\n{societe}";

/// Erreurs de l'envoi, traduites par la couche HTTP en codes stables.
#[derive(Debug, thiserror::Error)]
pub enum ErreurEnvoi {
    #[error(transparent)]
    Facturation(#[from] ErreurFacturation),
    /// Déjà envoyé (ou en cours) par ce canal : il faut cocher « renvoyer ».
    #[error("{0}")]
    DejaEnvoye(String),
    /// Pas de destinataire ou pas d'adresse de dépôt.
    #[error("{0}")]
    SansAdresse(String),
    /// Pas de boîte d'envoi, ou sans SMTP.
    #[error("{0}")]
    SmtpAbsent(String),
}

impl From<sqlx::Error> for ErreurEnvoi {
    fn from(e: sqlx::Error) -> Self {
        Self::Facturation(e.into())
    }
}

impl From<anyhow::Error> for ErreurEnvoi {
    fn from(e: anyhow::Error) -> Self {
        Self::Facturation(e.into())
    }
}

// --- Modèles de message ---------------------------------------------------------------------

/// Valeurs substituées dans un modèle.
#[derive(Debug, Clone)]
pub struct Variables {
    pub numero: String,
    pub mois: String,
    pub montant: String,
    pub client: String,
    pub societe: String,
    pub date: String,
    pub echeance: String,
    pub genre: &'static str,
}

const MOIS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

/// « novembre 2026 ».
pub fn mois_lisible(d: Date) -> String {
    format!(
        "{} {}",
        MOIS[usize::from(u8::from(d.month())) - 1],
        d.year()
    )
}

/// « 01/12/2026 ».
pub fn date_fr(d: Date) -> String {
    format!("{:02}/{:02}/{}", d.day(), u8::from(d.month()), d.year())
}

fn montant_fr(v: Decimal) -> String {
    format!("{} €", calcul::fr(v, 2))
}

impl Variables {
    fn valeur(&self, nom: &str) -> Option<&str> {
        Some(match nom {
            "numero" => &self.numero,
            "mois" => &self.mois,
            "montant" => &self.montant,
            "client" => &self.client,
            "societe" => &self.societe,
            "date" => &self.date,
            "echeance" => &self.echeance,
            "type" => self.genre,
            _ => return None,
        })
    }

    /// Valeurs d'exemple (essai d'un client qui n'a encore rien reçu).
    pub fn exemple(client: &str, societe: &str) -> Self {
        Self {
            numero: "FA2612-0000".into(),
            mois: "décembre 2026".into(),
            montant: "1 234,56 €".into(),
            client: client.into(),
            societe: societe.into(),
            date: "01/12/2026".into(),
            echeance: "31/12/2026".into(),
            genre: "facture",
        }
    }
}

/// `{nom}` remplacé par sa valeur ; un nom inconnu (mot en minuscules entre accolades) est refusé,
/// pour qu'une faute de frappe ne parte pas chez le client. D'autres accolades restent telles quelles.
pub fn rendre(modele: &str, v: &Variables) -> Result<String, String> {
    let mut sortie = String::with_capacity(modele.len() + 32);
    let mut reste = modele;
    while let Some(debut) = reste.find('{') {
        sortie.push_str(&reste[..debut]);
        let apres = &reste[debut + 1..];
        let nom_fin = apres
            .find(|c: char| !(c.is_ascii_lowercase() || c == '_'))
            .unwrap_or(apres.len());
        if nom_fin > 0 && apres[nom_fin..].starts_with('}') {
            let nom = &apres[..nom_fin];
            let Some(val) = v.valeur(nom) else {
                return Err(format!(
                    "variable inconnue {{{nom}}} (permises : {})",
                    VARIABLES
                        .iter()
                        .map(|(n, _)| format!("{{{n}}}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            };
            sortie.push_str(val);
            reste = &apres[nom_fin + 1..];
        } else {
            sortie.push('{');
            reste = apres;
        }
    }
    sortie.push_str(reste);
    Ok(sortie)
}

/// Vérifie un modèle (enregistré sur le client) sans rien envoyer.
pub fn controler_modele(modele: &str) -> Result<(), String> {
    rendre(modele, &Variables::exemple("", "")).map(|_| ())
}

fn objet_defaut(genre: &str) -> &'static str {
    if genre == "avoir" {
        "Avoir {numero} - {societe}"
    } else {
        "Facture {numero} - {societe}"
    }
}

// --- Construction du mail ---------------------------------------------------------------------

pub struct Construit {
    pub message: Message,
    /// Message-ID avec chevrons.
    pub message_id: String,
    /// Message RFC 5322 (copie dans le dossier des envoyés).
    pub brut: Vec<u8>,
}

/// Mail au client : texte, puis le PDF Factur-X en pièce jointe (et `en_plus`, les appels TTM). `de` est l'adresse de la boîte.
#[allow(clippy::too_many_arguments)]
pub fn construire(
    de: &str,
    nom: Option<&str>,
    a: &[String],
    copie: &[String],
    objet: &str,
    corps: &str,
    piece: Option<(&str, Vec<u8>)>,
    en_plus: &[(String, Vec<u8>)],
) -> anyhow::Result<Construit> {
    let de_boite = Mailbox::new(
        nom.map(str::to_string).filter(|n| !n.trim().is_empty()),
        de.parse()
            .map_err(|_| anyhow::anyhow!("adresse d'expédition « {de} » invalide"))?,
    );
    if a.is_empty() {
        anyhow::bail!("aucun destinataire");
    }
    let domaine = de_boite.email.domain().to_string();
    let message_id = format!("<{}@{domaine}>", uuid::Uuid::new_v4());
    let mut b = Message::builder()
        .from(de_boite)
        .subject(objet.replace(['\r', '\n'], " ").trim())
        .message_id(Some(message_id.clone()))
        .date_now();
    for d in a {
        b = b.to(d
            .parse()
            .map_err(|_| anyhow::anyhow!("adresse « {d} » invalide"))?);
    }
    for d in copie {
        b = b.cc(d
            .parse()
            .map_err(|_| anyhow::anyhow!("adresse en copie « {d} » invalide"))?);
    }
    let texte = SinglePart::plain(corps.to_string());
    let message = match piece {
        None => b.singlepart(texte)?,
        Some((nom_pj, contenu)) => {
            let pdf = || ContentType::parse("application/pdf").unwrap();
            let mut m = MultiPart::mixed()
                .singlepart(texte)
                .singlepart(Attachment::new(nom_pj.to_string()).body(contenu, pdf()));
            // Pièces en plus (appels TTM d'une facture de rachat), après le PDF de la facture.
            for (nom, contenu) in en_plus {
                m = m.singlepart(Attachment::new(nom.clone()).body(contenu.clone(), pdf()));
            }
            b.multipart(m)?
        }
    };
    let brut = message.formatted();
    Ok(Construit {
        message,
        message_id,
        brut,
    })
}

// --- Boîte d'envoi ------------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BoiteEnvoi {
    pub id: i64,
    pub libelle: String,
    pub identifiant: String,
    pub smtp_serveur: Option<String>,
    pub smtp_port: Option<i32>,
    pub smtp_securite: Option<String>,
    pub dossier_envoyes: Option<String>,
}

impl BoiteEnvoi {
    pub fn smtp_ok(&self) -> bool {
        self.smtp_serveur
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            && self.smtp_port.is_some()
            && self.smtp_securite.is_some()
    }
}

/// Boîte qui envoie les factures d'une société : celle réglée sur la société, sinon sa première
/// boîte active avec SMTP.
pub async fn boite_d_envoi(pool: &PgPool, societe_id: i64) -> sqlx::Result<Option<BoiteEnvoi>> {
    sqlx::query_as!(
        BoiteEnvoi,
        "select b.id, b.libelle, b.identifiant, b.smtp_serveur, b.smtp_port, b.smtp_securite,
                b.dossier_envoyes
         from societe s
         join boite_mail b on b.societe_id = s.id
         where s.id = $1
           and (b.id = s.boite_envoi_id
                or (s.boite_envoi_id is null and b.active and coalesce(b.smtp_serveur, '') <> ''))
         order by (b.id = s.boite_envoi_id) desc, b.id
         limit 1",
        societe_id
    )
    .fetch_optional(pool)
    .await
}

// --- Aperçu d'une demande ---------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "EnvoiFactureLigne")
)]
pub struct EnvoiLigne {
    pub id: i64,
    pub facture_id: Option<i64>,
    pub facture_numero: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "crate::vocabulaire::CanalEnvoiFacture"))]
    pub canal: String,
    #[cfg_attr(feature = "ts", ts(as = "crate::vocabulaire::EtatEnvoiFacture"))]
    pub etat: String,
    pub client: String,
    pub societe: String,
    pub destinataires: Vec<String>,
    pub copie: Vec<String>,
    pub objet: Option<String>,
    pub adresse_depot: Option<String>,
    pub outil_depot: Option<String>,
    pub message: Option<String>,
    pub par: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub demande_le: time::OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub termine_le: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "MessageEnvoiFacture")
)]
pub struct MessageApercu {
    pub destinataires: Vec<String>,
    pub copie: Vec<String>,
    pub objet: String,
    pub corps: String,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "BoiteEnvoiFacture")
)]
pub struct BoiteApercu {
    pub id: i64,
    pub libelle: String,
    pub adresse: String,
    pub smtp_ok: bool,
    pub dossier_envoyes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "DepotEnvoiFacture")
)]
pub struct DepotApercu {
    /// Société qui reçoit la facture dans son Dext/Yooz.
    pub societe: String,
    pub adresse: String,
    pub outil: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "ApercuEnvoiFacture")
)]
pub struct Apercu {
    pub facture_id: i64,
    pub numero: Option<String>,
    pub statut: String,
    pub client: String,
    pub societe: String,
    /// Le message du client tel qu'il partirait (modèle du client rendu avec les variables).
    pub message: MessageApercu,
    pub boite: Option<BoiteApercu>,
    pub depot_vente: Option<DepotApercu>,
    pub depot_achat: Option<DepotApercu>,
    /// Nature RTMP : le dépôt dans l'outil de la société cliente est coché d'office.
    pub depot_achat_propose: bool,
    /// Ce qui empêche l'envoi au client (aucun destinataire, pas de boîte...).
    pub blocages: Vec<String>,
    /// Pièces jointes en plus du PDF de la facture (appels TTM), par nom de fichier.
    pub pieces_jointes: Vec<String>,
    /// À savoir avant d'envoyer (appel sans PDF, rachat sans appel) : ne bloque pas.
    pub avertissements: Vec<String>,
    /// Adresse proposée pour l'essai (première adresse d'alerte des administrateurs).
    pub essai_a: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    pub payee_le: Option<Date>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub montant_paye: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_ttc: Decimal,
    pub envois: Vec<EnvoiLigne>,
}

struct Entete {
    societe_id: i64,
    societe: String,
    client_id: i64,
    client: String,
    client_societe_id: Option<i64>,
    genre: &'static str,
    nature: String,
    statut: String,
    numero: Option<String>,
    date_facture: Date,
    date_echeance: Option<Date>,
    periode_debut: Option<Date>,
    total_ttc: Decimal,
    payee_le: Option<Date>,
    montant_paye: Option<Decimal>,
    courriels: Vec<String>,
    copie: Vec<String>,
    modele_objet: Option<String>,
    modele_corps: Option<String>,
}

impl Entete {
    fn variables(&self) -> Variables {
        Variables {
            numero: self.numero.clone().unwrap_or_default(),
            mois: mois_lisible(self.periode_debut.unwrap_or(self.date_facture)),
            montant: montant_fr(self.total_ttc),
            client: self.client.clone(),
            societe: self.societe.clone(),
            date: date_fr(self.date_facture),
            echeance: date_fr(self.date_echeance.unwrap_or(self.date_facture)),
            genre: self.genre,
        }
    }

    /// Message du client rendu avec le modèle du client (ou le modèle par défaut).
    fn message(&self) -> Result<MessageApercu, ErreurEnvoi> {
        let v = self.variables();
        let objet = rendre(
            self.modele_objet
                .as_deref()
                .unwrap_or_else(|| objet_defaut(self.genre)),
            &v,
        )
        .map_err(|m| ErreurFacturation::Donnees(format!("objet du modèle : {m}")))?;
        let corps = rendre(
            self.modele_corps.as_deref().unwrap_or(MODELE_CORPS_DEFAUT),
            &v,
        )
        .map_err(|m| ErreurFacturation::Donnees(format!("texte du modèle : {m}")))?;
        Ok(MessageApercu {
            destinataires: self.courriels.clone(),
            copie: self.copie.clone(),
            objet,
            corps,
        })
    }
}

async fn entete(pool: &PgPool, facture_id: i64) -> Result<Entete, ErreurEnvoi> {
    let r = sqlx::query!(
        r#"select f.societe_id, s.raison_sociale as societe, f.client_id, c.raison_sociale as client,
                  c.societe_id as client_societe_id, f.type, f.nature, f.statut, f.numero,
                  f.date_facture, f.date_echeance, f.periode_debut, f.total_ttc, f.payee_le,
                  f.montant_paye, c.courriels, c.copie, c.modele_objet, c.modele_corps
           from facture_emise f
           join societe s on s.id = f.societe_id
           join client_facture c on c.id = f.client_id
           where f.id = $1"#,
        facture_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    Ok(Entete {
        societe_id: r.societe_id,
        societe: r.societe,
        client_id: r.client_id,
        client: r.client,
        client_societe_id: r.client_societe_id,
        genre: if r.r#type == "avoir" {
            "avoir"
        } else {
            "facture"
        },
        nature: r.nature,
        statut: r.statut,
        numero: r.numero,
        date_facture: r.date_facture,
        date_echeance: r.date_echeance,
        periode_debut: r.periode_debut,
        total_ttc: r.total_ttc,
        payee_le: r.payee_le,
        montant_paye: r.montant_paye,
        courriels: r.courriels,
        copie: r.copie,
        modele_objet: r.modele_objet,
        modele_corps: r.modele_corps,
    })
}

#[derive(Debug, Clone)]
struct Depot {
    societe: String,
    adresse: String,
    outil: Option<String>,
}

async fn depot_de(pool: &PgPool, societe_id: i64) -> sqlx::Result<Option<Depot>> {
    Ok(sqlx::query!(
        "select raison_sociale, adresse_depot, outil_depot from societe where id = $1",
        societe_id
    )
    .fetch_optional(pool)
    .await?
    .and_then(|r| {
        r.adresse_depot
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .map(|adresse| Depot {
                societe: r.raison_sociale,
                adresse,
                outil: r.outil_depot,
            })
    }))
}

/// L'état d'envoi d'une facture : message proposé, boîte, dépôts possibles, historique.
pub async fn apercu(pool: &PgPool, facture_id: i64) -> Result<Apercu, ErreurEnvoi> {
    let e = entete(pool, facture_id).await?;
    let message = e.message()?;
    let boite = boite_d_envoi(pool, e.societe_id).await?;
    let mut blocages = Vec::new();
    if message.destinataires.is_empty() {
        blocages.push("le client n'a aucun destinataire (fiche du client, section Envoi)".into());
    }
    match &boite {
        None => blocages.push(format!(
            "{} n'a pas de boîte mail avec SMTP pour envoyer ses factures",
            e.societe
        )),
        Some(b) if !b.smtp_ok() => blocages.push(format!(
            "le SMTP de la boîte « {} » n'est pas configuré (Administration > Boîtes)",
            b.libelle
        )),
        _ => {}
    }
    let (pieces_jointes, avertissements) = super::ttm::pieces_annoncees(pool, facture_id).await?;
    let depot_vente = depot_de(pool, e.societe_id).await?;
    let depot_achat = match e.client_societe_id {
        Some(s) => depot_de(pool, s).await?,
        None => None,
    };
    let apercu_depot = |d: Depot| DepotApercu {
        societe: d.societe,
        adresse: d.adresse,
        outil: d.outil,
    };
    Ok(Apercu {
        facture_id,
        numero: e.numero.clone(),
        statut: e.statut.clone(),
        client: e.client.clone(),
        societe: e.societe.clone(),
        message,
        boite: boite.map(|b| BoiteApercu {
            smtp_ok: b.smtp_ok(),
            id: b.id,
            libelle: b.libelle,
            adresse: b.identifiant,
            dossier_envoyes: b.dossier_envoyes,
        }),
        depot_vente: depot_vente.map(apercu_depot),
        depot_achat_propose: e.nature == "rtmp" && depot_achat.is_some(),
        depot_achat: depot_achat.map(apercu_depot),
        blocages,
        pieces_jointes,
        avertissements,
        essai_a: crate::expedition::destinataires_alertes(pool)
            .await?
            .into_iter()
            .next(),
        payee_le: e.payee_le,
        montant_paye: e.montant_paye,
        total_ttc: e.total_ttc,
        envois: envois(pool, Some(facture_id), None, None, 200).await?,
    })
}

/// Historique des envois : ceux d'une facture, ou les derniers (filtre d'état éventuel).
pub async fn envois(
    pool: &PgPool,
    facture_id: Option<i64>,
    etat: Option<&str>,
    societe_id: Option<i64>,
    limite: i64,
) -> sqlx::Result<Vec<EnvoiLigne>> {
    let lignes = sqlx::query!(
        r#"select e.id, e.facture_id, f.numero as "facture_numero?", e.canal, e.etat,
                  c.raison_sociale as client, s.raison_sociale as societe, e.destinataires, e.copie,
                  e.objet, e.adresse_depot, e.outil_depot, e.message, u.identifiant as "par?",
                  e.demande_le, e.termine_le
           from envoi_facture e
           left join facture_emise f on f.id = e.facture_id
           join client_facture c on c.id = e.client_id
           join societe s on s.id = e.societe_id
           left join utilisateur u on u.id = e.auteur_id
           where ($1::bigint is null or e.facture_id = $1)
             and ($2::text is null or e.etat = $2)
             and ($4::bigint is null or e.societe_id = $4)
           order by e.id desc
           limit $3"#,
        facture_id,
        etat,
        limite,
        societe_id
    )
    .fetch_all(pool)
    .await?;
    Ok(lignes
        .into_iter()
        .map(|r| EnvoiLigne {
            id: r.id,
            facture_id: r.facture_id,
            facture_numero: r.facture_numero,
            canal: r.canal,
            etat: r.etat,
            client: r.client,
            societe: r.societe,
            destinataires: r.destinataires,
            copie: r.copie,
            objet: r.objet,
            adresse_depot: r.adresse_depot,
            outil_depot: r.outil_depot,
            message: r.message,
            par: r.par,
            demande_le: r.demande_le,
            termine_le: r.termine_le,
        })
        .collect())
}

// --- Demande d'envoi ----------------------------------------------------------------------------

/// Canaux demandés dans une confirmation.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Canaux {
    #[serde(default)]
    pub client: bool,
    #[serde(default)]
    pub depot_vente: bool,
    #[serde(default)]
    pub depot_achat: bool,
}

/// Message modifié dans la confirmation (sinon : modèle du client).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Surcharge {
    pub destinataires: Option<Vec<String>>,
    pub copie: Option<Vec<String>>,
    pub objet: Option<String>,
    pub corps: Option<String>,
}

fn adresses_valides(liste: Vec<String>, nom: &str) -> Result<Vec<String>, ErreurEnvoi> {
    let v: Vec<String> = liste
        .into_iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    if let Some(mauvaise) = v.iter().find(|a| !crate::expedition::adresse_valide(a)) {
        return Err(
            ErreurFacturation::Donnees(format!("{nom} : adresse « {mauvaise} » invalide")).into(),
        );
    }
    Ok(v)
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export, rename = "EnvoiFactureCree")
)]
pub struct EnvoiCree {
    pub id: i64,
    #[cfg_attr(feature = "ts", ts(as = "crate::vocabulaire::CanalEnvoiFacture"))]
    pub canal: String,
}

/// Un envoi à écrire : son canal et ce qui part.
struct ACreer {
    canal: &'static str,
    message: Option<MessageApercu>,
    depot: Option<Depot>,
    boite: Option<i64>,
}

/// Demande l'envoi d'une facture émise par les canaux cochés : une ligne `envoi_facture` par
/// canal, à l'état `attente`, que l'appelant pousse ensuite dans la file `envoi`. Toute la demande
/// passe ou échoue ensemble. `renvoyer` : accepte un canal déjà envoyé.
pub async fn demander(
    pool: &PgPool,
    par: i64,
    facture_id: i64,
    canaux: Canaux,
    renvoyer: bool,
    surcharge: Option<Surcharge>,
) -> Result<Vec<EnvoiCree>, ErreurEnvoi> {
    if !(canaux.client || canaux.depot_vente || canaux.depot_achat) {
        return Err(ErreurFacturation::Donnees("aucun envoi demandé".into()).into());
    }
    let mut tx = pool.begin().await?;
    // Verrou : deux clics simultanés sur la même facture passent l'un après l'autre.
    sqlx::query!(
        "select id from facture_emise where id = $1 for update",
        facture_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let e = entete(pool, facture_id).await?;
    if !matches!(e.statut.as_str(), "emise" | "envoyee" | "payee") {
        return Err(ErreurFacturation::Etat(
            "seule une facture émise (et non annulée) s'envoie".into(),
        )
        .into());
    }
    let mut a_creer: Vec<ACreer> = Vec::new();
    if canaux.client {
        let mut m = e.message()?;
        if let Some(s) = surcharge {
            if let Some(d) = s.destinataires {
                m.destinataires = adresses_valides(d, "destinataires")?;
            }
            if let Some(c) = s.copie {
                m.copie = adresses_valides(c, "copie")?;
            }
            if let Some(o) = s.objet.filter(|o| !o.trim().is_empty()) {
                m.objet = o.trim().to_string();
            }
            if let Some(c) = s.corps.filter(|c| !c.trim().is_empty()) {
                m.corps = c;
            }
        }
        if m.destinataires.is_empty() {
            return Err(ErreurEnvoi::SansAdresse(format!(
                "{} n'a aucun destinataire : ajoutez-en un sur la fiche du client",
                e.client
            )));
        }
        let boite = boite_d_envoi(pool, e.societe_id).await?;
        let Some(boite) = boite.filter(BoiteEnvoi::smtp_ok) else {
            return Err(ErreurEnvoi::SmtpAbsent(format!(
                "{} n'a pas de boîte mail avec SMTP pour envoyer ses factures (Administration > Boîtes)",
                e.societe
            )));
        };
        a_creer.push(ACreer {
            canal: "client",
            message: Some(m),
            depot: None,
            boite: Some(boite.id),
        });
    }
    if canaux.depot_vente {
        let d = depot_de(pool, e.societe_id).await?.ok_or_else(|| {
            ErreurEnvoi::SansAdresse(format!(
                "{} n'a pas d'adresse Dext/Yooz (Réglages > Sociétés)",
                e.societe
            ))
        })?;
        a_creer.push(ACreer {
            canal: "depot_vente",
            message: None,
            depot: Some(d),
            boite: None,
        });
    }
    if canaux.depot_achat {
        let societe = e.client_societe_id.ok_or_else(|| {
            ErreurEnvoi::SansAdresse(format!(
                "{} n'est pas une de nos sociétés : pas de dépôt en facture d'achat",
                e.client
            ))
        })?;
        let d = depot_de(pool, societe).await?.ok_or_else(|| {
            ErreurEnvoi::SansAdresse(format!(
                "{} n'a pas d'adresse Dext/Yooz (Réglages > Sociétés)",
                e.client
            ))
        })?;
        a_creer.push(ACreer {
            canal: "depot_achat",
            message: None,
            depot: Some(d),
            boite: None,
        });
    }
    let mut crees = Vec::new();
    for ACreer {
        canal,
        message,
        depot,
        boite,
    } in a_creer
    {
        if !renvoyer {
            let deja = sqlx::query!(
                r#"select etat, demande_le from envoi_facture
                   where facture_id = $1 and canal = $2 and etat <> 'erreur'
                   order by id desc limit 1"#,
                facture_id,
                canal
            )
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(d) = deja {
                return Err(ErreurEnvoi::DejaEnvoye(format!(
                    "déjà {} par ce canal (demandé le {}) : cochez « renvoyer » pour le refaire",
                    if d.etat == "envoye" {
                        "envoyé"
                    } else {
                        "demandé"
                    },
                    date_fr(d.demande_le.date())
                )));
            }
        }
        let (a_qui, en_copie) = message
            .as_ref()
            .map(|m| (m.destinataires.clone(), m.copie.clone()))
            .unwrap_or_default();
        let id = sqlx::query_scalar!(
            "insert into envoi_facture (facture_id, client_id, societe_id, canal, boite_id, destinataires,
                 copie, objet, corps, adresse_depot, outil_depot, auteur_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) returning id",
            facture_id,
            e.client_id,
            e.societe_id,
            canal,
            boite,
            &a_qui,
            &en_copie,
            message.as_ref().map(|m| m.objet.clone()),
            message.as_ref().map(|m| m.corps.clone()),
            depot.as_ref().map(|d| d.adresse.clone()),
            depot.as_ref().and_then(|d| d.outil.clone()),
            par
        )
        .fetch_one(&mut *tx)
        .await?;
        journaliser(
            &mut tx,
            facture_id,
            "facture_envoi_demande",
            Some(par),
            json!({
                "envoi_id": id, "canal": canal, "renvoi": renvoyer,
                "a": message.as_ref().map(|m| &m.destinataires),
                "depot": depot.as_ref().map(|d| &d.adresse)
            }),
        )
        .await?;
        crees.push(EnvoiCree {
            id,
            canal: canal.into(),
        });
    }
    tx.commit().await?;
    Ok(crees)
}

/// Demande un message d'essai vers `a` (un administrateur) depuis la boîte de la société : le
/// message et le PDF réels de `facture_id`, ou un exemple sans pièce jointe.
pub async fn demander_essai(
    pool: &PgPool,
    par: i64,
    client_id: i64,
    societe_id: i64,
    facture_id: Option<i64>,
    a: &str,
) -> Result<i64, ErreurEnvoi> {
    let a = adresses_valides(vec![a.to_string()], "adresse d'essai")?;
    let [a] = <[String; 1]>::try_from(a)
        .map_err(|_| ErreurFacturation::Donnees("adresse d'essai obligatoire".into()))?;
    let c = sqlx::query!(
        "select raison_sociale, modele_objet, modele_corps from client_facture where id = $1",
        client_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let societe = sqlx::query_scalar!(
        "select raison_sociale from societe where id = $1",
        societe_id
    )
    .fetch_optional(pool)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    let boite = boite_d_envoi(pool, societe_id)
        .await?
        .filter(BoiteEnvoi::smtp_ok)
        .ok_or_else(|| {
            ErreurEnvoi::SmtpAbsent(format!(
                "{societe} n'a pas de boîte mail avec SMTP pour envoyer ses factures (Administration > Boîtes)"
            ))
        })?;
    let facture = match facture_id {
        Some(f) => {
            let e = entete(pool, f).await?;
            if e.client_id != client_id || e.societe_id != societe_id {
                return Err(ErreurFacturation::Donnees("facture d'un autre client".into()).into());
            }
            if !matches!(e.statut.as_str(), "emise" | "envoyee" | "payee") {
                return Err(ErreurFacturation::Etat("facture non émise".into()).into());
            }
            Some((f, e))
        }
        None => None,
    };
    let (v, genre) = match &facture {
        Some((_, e)) => (e.variables(), e.genre),
        None => (Variables::exemple(&c.raison_sociale, &societe), "facture"),
    };
    let objet = rendre(
        c.modele_objet
            .as_deref()
            .unwrap_or_else(|| objet_defaut(genre)),
        &v,
    )
    .map_err(|m| ErreurFacturation::Donnees(format!("objet du modèle : {m}")))?;
    let corps = rendre(c.modele_corps.as_deref().unwrap_or(MODELE_CORPS_DEFAUT), &v)
        .map_err(|m| ErreurFacturation::Donnees(format!("texte du modèle : {m}")))?;
    let corps = format!(
        "[ESSAI : ce message n'a pas été envoyé au client {}.]\n\n{corps}",
        c.raison_sociale
    );
    let mut tx = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "insert into envoi_facture (facture_id, client_id, societe_id, canal, boite_id, destinataires,
             objet, corps, auteur_id)
         values ($1, $2, $3, 'essai', $4, $5, $6, $7, $8) returning id",
        facture.as_ref().map(|(f, _)| *f),
        client_id,
        societe_id,
        boite.id,
        std::slice::from_ref(&a),
        format!("[ESSAI] {objet}"),
        corps,
        par
    )
    .fetch_one(&mut *tx)
    .await?;
    if let Some((f, _)) = &facture {
        journaliser(
            &mut tx,
            *f,
            "facture_essai_demande",
            Some(par),
            json!({"envoi_id": id, "a": a}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// Remet un envoi en erreur à l'état `attente` (le clic « Relancer », après confirmation).
/// Rend son id pour que l'appelant le pousse dans la file.
pub async fn relancer(pool: &PgPool, par: i64, envoi_id: i64) -> Result<i64, ErreurEnvoi> {
    let mut tx = pool.begin().await?;
    let e = sqlx::query!(
        "select e.facture_id, e.etat, f.statut as \"statut?\" from envoi_facture e
         left join facture_emise f on f.id = e.facture_id
         where e.id = $1 for update of e",
        envoi_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if e.etat != "erreur" {
        return Err(ErreurFacturation::Etat("seul un envoi en échec se relance".into()).into());
    }
    if e.statut.as_deref() == Some("annulee") {
        return Err(ErreurFacturation::Etat("facture annulée".into()).into());
    }
    sqlx::query!(
        "update envoi_facture set etat = 'attente', message = null, pris_le = null, termine_le = null,
             demande_le = now(), auteur_id = $2
         where id = $1",
        envoi_id,
        par
    )
    .execute(&mut *tx)
    .await?;
    if let Some(f) = e.facture_id {
        journaliser(
            &mut tx,
            f,
            "facture_envoi_relance",
            Some(par),
            json!({"envoi_id": envoi_id}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(envoi_id)
}

/// Un envoi dont la tâche n'a pas pu être poussée dans la file : en erreur, relançable.
pub async fn noter_file_indisponible(
    pool: &PgPool,
    envoi_id: i64,
    message: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        "update envoi_facture set etat = 'erreur', message = $2, termine_le = now()
         where id = $1 and etat = 'attente'",
        envoi_id,
        format!("file d'envoi indisponible : {message}")
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Envois restés en cours (worker arrêté) ou jamais pris : en erreur avec un message, jamais
/// renvoyés automatiquement. Rend leur nombre.
pub async fn interrompus(pool: &PgPool) -> anyhow::Result<u64> {
    let a = sqlx::query!(
        "update envoi_facture set etat = 'erreur', termine_le = now(),
             message = 'envoi interrompu : état inconnu, vérifiez le dossier des envoyés ou le mail du client avant de relancer'
         where etat = 'en_cours' and pris_le < now() - make_interval(mins => $1)",
        BLOQUE_MINUTES
    )
    .execute(pool)
    .await?
    .rows_affected();
    let b = sqlx::query!(
        "update envoi_facture set etat = 'erreur', termine_le = now(),
             message = 'envoi non parti : la file d''envoi ne l''a pas pris, il peut être relancé'
         where etat = 'attente' and demande_le < now() - make_interval(mins => $1)",
        BLOQUE_MINUTES
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(a + b)
}

// --- Paiement -----------------------------------------------------------------------------------

/// Pose le statut « payée » (date et montant reçus). Une facture émise ou envoyée seulement ; un
/// avoir ne se paie pas ; le montant est celui du TTC si rien n'est donné.
pub async fn marquer_payee(
    pool: &PgPool,
    par: i64,
    facture_id: i64,
    date: Date,
    montant: Option<Decimal>,
) -> Result<(), ErreurFacturation> {
    let mut tx = pool.begin().await?;
    let f = sqlx::query!(
        r#"select statut, type as "type", date_facture, total_ttc from facture_emise
           where id = $1 for update"#,
        facture_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if f.r#type != "facture" {
        return Err(ErreurFacturation::Etat("un avoir ne se paie pas".into()));
    }
    if !matches!(f.statut.as_str(), "emise" | "envoyee") {
        return Err(ErreurFacturation::Etat(
            if f.statut == "payee" {
                "déjà payée (annulez le paiement pour le corriger)"
            } else {
                "seule une facture émise et non annulée se marque payée"
            }
            .into(),
        ));
    }
    if date < f.date_facture {
        return Err(ErreurFacturation::Donnees(
            "la date de paiement précède la date de facture".into(),
        ));
    }
    if date > time::OffsetDateTime::now_utc().date() + time::Duration::days(1) {
        return Err(ErreurFacturation::Donnees(
            "la date de paiement est dans le futur".into(),
        ));
    }
    let montant = montant.unwrap_or(f.total_ttc).round_dp(2);
    if montant <= Decimal::ZERO {
        return Err(ErreurFacturation::Donnees(
            "le montant payé doit être positif".into(),
        ));
    }
    sqlx::query!(
        "update facture_emise set statut = 'payee', payee_le = $2, montant_paye = $3, modifie_le = now()
         where id = $1",
        facture_id,
        date,
        montant
    )
    .execute(&mut *tx)
    .await?;
    journaliser(
        &mut tx,
        facture_id,
        "facture_payee",
        Some(par),
        json!({"date": date.to_string(), "montant": montant, "total_ttc": f.total_ttc}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Annule un paiement posé par erreur : la facture redevient « envoyée » si elle l'a été, sinon « émise ».
pub async fn annuler_paiement(
    pool: &PgPool,
    par: i64,
    facture_id: i64,
) -> Result<(), ErreurFacturation> {
    let mut tx = pool.begin().await?;
    let statut = sqlx::query_scalar!(
        "select statut from facture_emise where id = $1 for update",
        facture_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurFacturation::Absente)?;
    if statut != "payee" {
        return Err(ErreurFacturation::Etat("la facture n'est pas payée".into()));
    }
    let envoyee = sqlx::query_scalar!(
        r#"select exists (select 1 from envoi_facture
                          where facture_id = $1 and canal = 'client' and etat = 'envoye') as "oui!""#,
        facture_id
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "update facture_emise set statut = $2, payee_le = null, montant_paye = null, modifie_le = now()
         where id = $1",
        facture_id,
        if envoyee { "envoyee" } else { "emise" }
    )
    .execute(&mut *tx)
    .await?;
    journaliser(
        &mut tx,
        facture_id,
        "facture_paiement_annule",
        Some(par),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Ligne d'envoi chargée par le worker, avec ce qu'il faut pour écrire le mail.
pub struct ALEnvoyer {
    pub id: i64,
    pub facture_id: Option<i64>,
    pub canal: String,
    pub societe_id: i64,
    pub societe: String,
    pub boite_id: Option<i64>,
    pub destinataires: Vec<String>,
    pub copie: Vec<String>,
    pub objet: Option<String>,
    pub corps: Option<String>,
    pub adresse_depot: Option<String>,
    pub outil_depot: Option<String>,
    pub client: String,
    pub numero: Option<String>,
    pub genre: Option<String>,
    pub date_facture: Option<Date>,
    pub total_ttc: Option<Decimal>,
}

/// Réserve un envoi (`attente` -> `en_cours`) : une seule tâche passe ce point pour une demande.
pub async fn reserver(pool: &PgPool, envoi_id: i64) -> anyhow::Result<Option<ALEnvoyer>> {
    let r = sqlx::query_as!(
        ALEnvoyer,
        r#"with pris as (
             update envoi_facture set etat = 'en_cours', pris_le = now()
             where id = $1 and etat = 'attente' returning *
           )
           select p.id, p.facture_id, p.canal, p.societe_id, s.raison_sociale as societe, p.boite_id,
                  p.destinataires, p.copie, p.objet, p.corps, p.adresse_depot, p.outil_depot,
                  c.raison_sociale as client, f.numero as "numero?", f.type as "genre?",
                  f.date_facture as "date_facture?", f.total_ttc as "total_ttc?"
           from pris p
           join societe s on s.id = p.societe_id
           join client_facture c on c.id = p.client_id
           left join facture_emise f on f.id = p.facture_id"#,
        envoi_id
    )
    .fetch_optional(pool)
    .await
    .context("réservation de l'envoi")?;
    Ok(r)
}
