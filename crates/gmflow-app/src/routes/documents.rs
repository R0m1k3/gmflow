//! Documents lus dans les pièces jointes : liste, fiche, vérification (type et société),
//! corrections, validation et dépôt des factures, bilan de justesse. Un responsable ne voit
//! que les documents des mails reçus par une boîte de sa structure, et ne valide que ceux de sa
//! structure.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use gmflow_core::lecture::extraction::TYPES;
use gmflow_core::montant::{self, Decimal};
use gmflow_core::{depot, file, fournisseurs, journal, parametre};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::mails::{Page, date, decalage, mail_visible, motif};
use crate::acces::{Acces, AccesAdmin};
use crate::erreur::{ErreurApi, Refus, Resultat};
use crate::etat::Etat;
#[cfg(feature = "ts")]
use gmflow_core::vocabulaire as v;

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

#[derive(Deserialize)]
pub struct Filtres {
    societe: Option<i64>,
    r#type: Option<String>,
    etat: Option<String>,
    voie: Option<String>,
    du: Option<String>,
    au: Option<String>,
    q: Option<String>,
    /// `oui` : vérifiés seulement ; `non` : à vérifier seulement.
    verifie: Option<String>,
    statut_depot: Option<String>,
    fournisseur: Option<i64>,
    page: Option<i64>,
    /// Colonne de tri (`TRI_DOCUMENTS`) et sens (`asc`, `desc`).
    tri: Option<String>,
    sens: Option<String>,
    /// BL lus sans facture rapprochée (ni écartés du rapprochement), reçus il y a au moins
    /// ce nombre de jours (`0` : tous).
    sans_facture: Option<i32>,
    /// Factures dont l'échéance tombe dans ce nombre de jours ou moins (dépassée comprise).
    echeance: Option<i32>,
}

/// Colonnes triables de la liste des documents ; la première est le tri par défaut.
pub const TRI_DOCUMENTS: &[super::tri::Colonne] = &[
    ("recu", false),
    ("date", false),
    ("echeance", true),
    ("fournisseur", true),
    ("numero", true),
    ("montant", false),
];

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LigneDocument {
    id: i64,
    mail_id: i64,
    nom_fichier: String,
    #[cfg_attr(feature = "ts", ts(as = "v::EtatDocument"))]
    etat: String,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Voie>"))]
    voie: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::TypeDocument>"))]
    r#type: Option<String>,
    societe: Option<String>,
    fournisseur_nom: Option<String>,
    numero: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_document: Option<time::Date>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_echeance: Option<time::Date>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ttc: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    remise_ht: Option<Decimal>,
    /// Articles en écart avec les BL liés (manquant, en trop, prix changé).
    articles_ecart: i64,
    /// Facture : BL liés.
    bl_lies: i64,
    /// Facture : n° cherchés dans Logiflow (BL liés, BL cités non reçus, sinon n° de commande).
    logiflow_attendus: i64,
    /// Facture : parmi eux, ceux retrouvés dans Logiflow (une seule livraison) ; tous quand la
    /// commande l'est ; null si Logiflow n'est pas réglé.
    logiflow_trouves: Option<i64>,
    message: Option<String>,
    verifie: bool,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_mail: Option<time::OffsetDateTime>,
    fournisseur_id: Option<i64>,
    fournisseur: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutDepot>"))]
    statut_depot: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Vec<gmflow_core::controles::Echec>"))]
    controles: Value,
    /// Notes internes (`routes/notes.rs`) et début de la plus récente (survol de la pastille).
    notes: i64,
    derniere_note: Option<String>,
}

fn vide(v: &Option<String>) -> Option<String> {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub async fn lister(
    acces: Acces,
    State(etat): State<Etat>,
    Query(f): Query<Filtres>,
) -> Resultat<Json<Page<LigneDocument>>> {
    let (du, au) = (date(&f.du)?, date(&f.au)?);
    // Recherche (C19) : les documents trouvés sont lus à part (`d.id in (… union all …)`), table
    // par table, pour que chaque `ilike` se serve de son index trigramme (migration 0029) ; un
    // `or` entre `d` et `m` après la jointure obligerait à tout lire.
    let q = motif(&f.q);
    let (page, decalage) = decalage(f.page);
    let tri = super::tri::lire(&f.tri, &f.sens, TRI_DOCUMENTS)?;
    // `non` : la même définition que la file à valider et les badges du menu
    // (`a_traiter::compter`) : pièce lue, ni envoyée, ni en échec, ni doublon.
    let verifie = match f.verifie.as_deref() {
        Some("oui") => Some(true),
        _ => None,
    };
    let a_valider = f.verifie.as_deref() == Some("non");
    let (t, e, v) = (vide(&f.r#type), vide(&f.etat), vide(&f.voie));
    let sd = vide(&f.statut_depot);
    // Par défaut, les pièces ignorées (logos, signatures) ne sont pas listées.
    let sans_ignores = e.is_none();
    // Compté en première page seulement (C19) : les pages suivantes se lisent avec une ligne
    // de plus (`Page::lue`).
    let total = if page > 1 {
        None
    } else {
        Some(sqlx::query_scalar!(
        r#"select count(*) as "n!" from document d join mail m on m.id = d.mail_id
           where exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = m.id and ($1::bigint is null or b.societe_id = $1))
             and ($2::bigint is null or d.societe_id = $2)
             and ($3::text is null or d.type = $3)
             and ($4::text is null or d.etat = $4)
             and (not $5 or d.etat <> 'ignore')
             and ($6::text is null or d.voie = $6)
             and ($7::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) >= $7)
             and ($8::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) <= $8)
             and ($9::text is null
                  or d.id in (select x.id from document x where x.fournisseur_nom ilike $9 or x.numero ilike $9
                              union all
                              select x.id from document x join mail mx on mx.id = x.mail_id where mx.objet ilike $9))
             and ($10::bool is null or (d.verifie_le is not null) = $10)
             and ($11::text is null or d.statut_depot = $11)
             and ($12::bigint is null or d.fournisseur_id = $12)
             and (not $13 or (d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl')
                  and ((d.verifie_le is null
                        and coalesce(d.statut_depot, '') not in ('en_envoi', 'depose', 'erreur', 'doublon'))
                       or (d.verifie_le is not null and d.valide_le is null
                           and d.statut_depot in ('a_verifier', 'pret')))))
             and ($14::int is null
                  or (d.type = 'bl' and d.etat = 'lu' and not d.rapprochement_ignore
                      and coalesce(m.date_mail, m.recu_le) <= now() - make_interval(days => $14::int)
                      and not exists (select 1 from rapprochement r where r.bl_id = d.id and not r.rejete)))
             and ($15::int is null
                  or (d.type = 'facture' and d.date_echeance <= (now() at time zone 'Europe/Paris')::date + $15::int))"#,
        acces.societe_filtre(),
        f.societe,
        t,
        e,
        sans_ignores,
        v,
        du,
        au,
        q,
        verifie,
        sd,
        f.fournisseur,
        a_valider,
        f.sans_facture,
        f.echeance
    )
    .fetch_one(&etat.pool)
    .await?)
    };
    let logiflow_configure = parametre::lire(&etat.pool, gmflow_core::logiflow::CLE)
        .await?
        .is_some();
    let elements = sqlx::query_as!(
        LigneDocument,
        r#"select d.id, d.mail_id, p.nom as nom_fichier, d.etat, d.voie, d.type,
                  s.raison_sociale as "societe?", d.fournisseur_nom, d.numero, d.date_document,
                  d.date_echeance,
                  d.montant_ht, d.montant_ttc, d.remise_ht,
                  (select count(*) from rapprochement r cross join jsonb_array_elements(r.ecarts) e
                   where not r.rejete and (r.facture_id = d.id or r.bl_id = d.id)) as "articles_ecart!",
                  (select count(*) from rapprochement r
                   where not r.rejete and r.facture_id = d.id) as "bl_lies!",
                  lfx.attendus as "logiflow_attendus!",
                  case when $20 then
                    case when lfx.commande_trouvee then lfx.attendus
                         else lfx.trouves end end as logiflow_trouves,
                  d.message,
                  d.verifie_le is not null as "verifie!", m.date_mail,
                  d.fournisseur_id, fo.nom as "fournisseur?", d.statut_depot, d.controles,
                  (select count(*) from note_interne n where n.document_id = d.id) as "notes!",
                  (select left(n.texte, 140) from note_interne n where n.document_id = d.id
                   order by n.cree_le desc, n.id desc limit 1) as derniere_note
           from document d
           join mail m on m.id = d.mail_id
           join piece_jointe p on p.id = d.piece_jointe_id
           left join societe s on s.id = d.societe_id
           left join fournisseur fo on fo.id = d.fournisseur_id
           cross join lateral (
               select coalesce(nullif(x.lies + x.cites, 0), x.commandes) as attendus,
                      x.lies_trouves + x.cites_trouves as trouves, x.commande_trouvee
               from (select
                   (select count(*) from rapprochement r
                    where not r.rejete and r.facture_id = d.id) as lies,
                   (select count(*) from rapprochement r
                    join logiflow_livraison l on l.bl_id = r.bl_id and l.etat = 'trouve'
                    where not r.rejete and r.facture_id = d.id) as lies_trouves,
                   (select count(*) from logiflow_facture f
                    where f.facture_id = d.id and f.origine = 'bl') as cites,
                   (select count(*) from logiflow_facture f
                    where f.facture_id = d.id and f.origine = 'bl' and f.etat = 'trouve') as cites_trouves,
                   (select count(*) from logiflow_facture f
                    where f.facture_id = d.id and f.origine = 'commande') as commandes,
                   exists (select 1 from logiflow_facture f
                           where f.facture_id = d.id and f.origine = 'commande'
                             and f.etat = 'trouve') as commande_trouvee
               ) x
           ) lfx
           where exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = m.id and ($1::bigint is null or b.societe_id = $1))
             and ($2::bigint is null or d.societe_id = $2)
             and ($3::text is null or d.type = $3)
             and ($4::text is null or d.etat = $4)
             and (not $5 or d.etat <> 'ignore')
             and ($6::text is null or d.voie = $6)
             and ($7::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) >= $7)
             and ($8::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) <= $8)
             and ($9::text is null
                  or d.id in (select x.id from document x where x.fournisseur_nom ilike $9 or x.numero ilike $9
                              union all
                              select x.id from document x join mail mx on mx.id = x.mail_id where mx.objet ilike $9))
             and ($10::bool is null or (d.verifie_le is not null) = $10)
             and ($11::text is null or d.statut_depot = $11)
             and ($12::bigint is null or d.fournisseur_id = $12)
             and (not $13 or (d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl')
                  and ((d.verifie_le is null
                        and coalesce(d.statut_depot, '') not in ('en_envoi', 'depose', 'erreur', 'doublon'))
                       or (d.verifie_le is not null and d.valide_le is null
                           and d.statut_depot in ('a_verifier', 'pret')))))
             and ($18::int is null
                  or (d.type = 'bl' and d.etat = 'lu' and not d.rapprochement_ignore
                      and coalesce(m.date_mail, m.recu_le) <= now() - make_interval(days => $18::int)
                      and not exists (select 1 from rapprochement r where r.bl_id = d.id and not r.rejete)))
             and ($19::int is null
                  or (d.type = 'facture' and d.date_echeance <= (now() at time zone 'Europe/Paris')::date + $19::int))
           order by case when $16 = 'recu' and $17 then m.date_mail end asc nulls last,
                    case when $16 = 'recu' and not $17 then m.date_mail end desc nulls last,
                    case when $16 = 'date' and $17 then d.date_document end asc nulls last,
                    case when $16 = 'date' and not $17 then d.date_document end desc nulls last,
                    case when $16 = 'echeance' and $17 then d.date_echeance end asc nulls last,
                    case when $16 = 'echeance' and not $17 then d.date_echeance end desc nulls last,
                    case when $16 = 'fournisseur' and $17 then lower(coalesce(fo.nom, d.fournisseur_nom)) end asc nulls last,
                    case when $16 = 'fournisseur' and not $17 then lower(coalesce(fo.nom, d.fournisseur_nom)) end desc nulls last,
                    case when $16 = 'numero' and $17 then d.numero end asc nulls last,
                    case when $16 = 'numero' and not $17 then d.numero end desc nulls last,
                    case when $16 = 'montant' and $17 then d.montant_ttc end asc nulls last,
                    case when $16 = 'montant' and not $17 then d.montant_ttc end desc nulls last,
                    m.date_mail desc nulls last, d.id desc
           limit $14 offset $15"#,
        acces.societe_filtre(),
        f.societe,
        t,
        e,
        sans_ignores,
        v,
        du,
        au,
        q,
        verifie,
        sd,
        f.fournisseur,
        a_valider,
        super::mails::LIMITE_LUE,
        decalage,
        tri.cle,
        tri.croissant,
        f.sans_facture,
        f.echeance,
        logiflow_configure
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(Page::lue(total, page, elements)))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FicheBase {
    id: i64,
    mail_id: i64,
    mail_objet: String,
    mail_expediteur: String,
    piece_id: i64,
    nom_fichier: String,
    type_mime: String,
    #[cfg_attr(feature = "ts", ts(as = "v::EtatDocument"))]
    etat: String,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Voie>"))]
    voie: Option<String>,
    message: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::TypeDocument>"))]
    r#type: Option<String>,
    societe_id: Option<i64>,
    societe: Option<String>,
    fournisseur_nom: Option<String>,
    fournisseur_siret: Option<String>,
    fournisseur_tva: Option<String>,
    numero: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_document: Option<time::Date>,
    numero_commande: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_echeance: Option<time::Date>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_tva: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ttc: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    remise_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    remise_taux: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    annexes_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "super::formes::Confiance"))]
    confiance: Value,
    texte: Option<String>,
    modele: Option<String>,
    effort: Option<String>,
    copie_de: Option<i64>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    lu_le: Option<time::OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    verifie_le: Option<time::OffsetDateTime>,
    verifie_par: Option<String>,
    type_corrige: bool,
    societe_corrigee: bool,
    fournisseur_id: Option<i64>,
    fournisseur: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutFournisseur>"))]
    fournisseur_statut: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutDepot>"))]
    statut_depot: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Vec<gmflow_core::controles::Echec>"))]
    controles: Value,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    valide_le: Option<time::OffsetDateTime>,
    valide_par: Option<String>,
    #[cfg_attr(
        feature = "ts",
        ts(type = "Record<string, { avant: unknown; apres: unknown }>")
    )]
    corrections: Value,
    societe_adresse_depot: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::OutilDepot>"))]
    societe_outil_depot: Option<String>,
    /// Réception du mail d'origine (date du mail, à défaut date de relève).
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    recu_le: time::OffsetDateTime,
    /// Envoi en échec relancé il y a moins de 30 min, pas encore repris par le worker.
    envoi_relance: bool,
    /// Écartée par un humain : quand, par qui, motif (`retour::noter_ecartement`).
    #[cfg_attr(feature = "ts", ts(as = "Option<super::formes::Ecartement>"))]
    ecartement: Option<Value>,
    /// Lignes articles corrigées à la main (`routes::lignes`) : une relecture les remplacerait.
    lignes_corrigees: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EnvoiVue {
    id: i64,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    quand: time::OffsetDateTime,
    adresse: String,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::OutilDepot>"))]
    outil: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "v::EtatEnvoi"))]
    etat: String,
    message: Option<String>,
    auteur: Option<String>,
}

/// Boîte qui a reçu le mail d'origine (visible par cet accès).
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BoiteReception {
    boite_id: i64,
    libelle: String,
    /// Adresse de la boîte (identifiant IMAP).
    adresse: String,
    societe_id: i64,
    societe: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FicheDocument {
    #[serde(flatten)]
    document: FicheBase,
    envois: Vec<EnvoiVue>,
    /// Boîtes de réception du mail d'origine, par libellé.
    boites: Vec<BoiteReception>,
    /// Document pas encore lu (`a_lire`, `en_cours`) : pourquoi il attend.
    attente: Option<gmflow_core::attente::Attente>,
    /// Dernier report de la facture dans Logiflow : `{quand, ok, message, livraisons}`.
    #[cfg_attr(feature = "ts", ts(as = "Option<super::formes::ResultatLogiflow>"))]
    logiflow: Option<Value>,
    /// Logiflow est configuré (Réglages) : la fiche d'une facture envoyée propose « Relancer ».
    logiflow_configure: bool,
    /// Facture envoyée il y a moins de 10 min, résultat Logiflow pas encore là : la fiche attend.
    logiflow_attendu: bool,
    /// Vérification Logiflow demandée ou en cours, pas encore finie (bouton « Vérifier »).
    logiflow_verification: bool,
    /// BL : livraison Logiflow retrouvée (`logiflow_livraison`), ou rien.
    #[cfg_attr(feature = "ts", ts(as = "Option<super::formes::LivraisonLogiflow>"))]
    logiflow_livraison: Option<Value>,
    /// PDF de plusieurs pièces découpé (`lecture::decoupage`) : documents des parties, dans
    /// l'ordre des pages. Vide sinon. Ce document-ci n'est alors que l'origine, ignorée.
    parties: Vec<PartieVue>,
    /// Corrections à la main des champs de la fiche, de la plus ancienne à la plus récente :
    /// qui a changé quoi et quand (journal `correction`). La fiche dit d'où vient chaque
    /// valeur (lue, corrigée par X le …, calculée).
    historique: Vec<CorrectionChamp>,
    /// Facture PDF : son détail Excel/CSV (`gmflow_core::detail`), dont viennent ses lignes.
    detail: Option<PieceLiee>,
    /// Tableur mis de côté : la facture PDF dont il est le détail.
    detail_de: Option<PieceLiee>,
    /// Fournisseur « PDF puis détail Excel », détail pas encore reçu.
    detail_attendu: bool,
}

/// Document lié (détail Excel d'une facture, ou facture d'un détail).
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PieceLiee {
    id: i64,
    numero: Option<String>,
    nom_fichier: String,
    /// Réception du mail qui l'a apporté.
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    recu_le: time::OffsetDateTime,
}

#[derive(Serialize, Debug)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CorrectionChamp {
    /// Nom du champ en base (`numero`, `montant_ttc`, `fournisseur_id`…).
    champ: String,
    #[cfg_attr(feature = "ts", ts(type = "unknown"))]
    avant: Value,
    #[cfg_attr(feature = "ts", ts(type = "unknown"))]
    apres: Value,
    /// Identifiant de l'auteur (`null` : compte supprimé).
    par: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    quand: time::OffsetDateTime,
}

/// Corrections d'un document, champ par champ, depuis le journal.
pub(crate) async fn historique_corrections(etat: &Etat, id: i64) -> Resultat<Vec<CorrectionChamp>> {
    Ok(sqlx::query_as!(
        CorrectionChamp,
        r#"select c.key as "champ!", c.value->'avant' as "avant!", c.value->'apres' as "apres!",
                  u.identifiant as "par?", j.quand
           from journal j
           cross join lateral jsonb_each(j.details) c
           left join utilisateur u on u.id = j.auteur_id
           where j.objet_type = 'document' and j.objet_id = $1::bigint::text
             and j.action = 'correction' and jsonb_typeof(c.value) = 'object'
           order by j.quand, j.id, c.key"#,
        id
    )
    .fetch_all(&etat.pool)
    .await?)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PartieVue {
    id: i64,
    page_debut: Option<i32>,
    page_fin: Option<i32>,
}

async fn mail_du_document(etat: &Etat, id: i64) -> Resultat<i64> {
    sqlx::query_scalar!("select mail_id from document where id = $1", id)
        .fetch_optional(&etat.pool)
        .await?
        .ok_or(ErreurApi::Absent)
}

/// 404 si le document n'existe pas ou n'est pas visible par cet accès.
pub(crate) async fn controler_visible(etat: &Etat, acces: &Acces, id: i64) -> Resultat<()> {
    let mail_id = mail_du_document(etat, id).await?;
    if !mail_visible(etat, acces, mail_id).await? {
        return Err(ErreurApi::Absent);
    }
    Ok(())
}

pub async fn fiche(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<FicheDocument>> {
    controler_visible(&etat, &acces, id).await?;
    let d = sqlx::query_as!(
        FicheBase,
        r#"select d.id, d.mail_id, m.objet as mail_objet, m.expediteur as mail_expediteur,
                  p.id as piece_id, p.nom as nom_fichier, p.type_mime, d.etat, d.voie, d.message,
                  d.type, d.societe_id, s.raison_sociale as "societe?", d.fournisseur_nom,
                  d.fournisseur_siret, d.fournisseur_tva, d.numero, d.date_document,
                  d.numero_commande, d.date_echeance, d.montant_ht, d.montant_tva, d.montant_ttc,
                  d.remise_ht, d.remise_taux, d.annexes_ht, d.confiance, d.texte, d.modele, d.effort, d.copie_de, d.lu_le, d.verifie_le,
                  u.identifiant as "verifie_par?", d.type_corrige, d.societe_corrigee,
                  d.fournisseur_id, fo.nom as "fournisseur?", fo.statut as "fournisseur_statut?",
                  d.statut_depot, d.controles, d.valide_le, uv.identifiant as "valide_par?",
                  d.corrections, s.adresse_depot as "societe_adresse_depot?",
                  s.outil_depot as "societe_outil_depot?",
                  coalesce(m.date_mail, m.recu_le) as "recu_le!",
                  coalesce(d.statut_depot = 'erreur'
                           and d.valide_le > (select max(e.quand) from envoi_depot e
                                              where e.document_id = d.id)
                           and d.valide_le > now() - interval '30 minutes', false) as "envoi_relance!",
                  d.ecartement - 'avant' as ecartement,
                  (select count(*) from ligne_document l
                   where l.document_id = d.id and l.corrigee_le is not null) as "lignes_corrigees!"
           from document d
           join mail m on m.id = d.mail_id
           join piece_jointe p on p.id = d.piece_jointe_id
           left join societe s on s.id = d.societe_id
           left join utilisateur u on u.id = d.verifie_par
           left join utilisateur uv on uv.id = d.valide_par
           left join fournisseur fo on fo.id = d.fournisseur_id
           where d.id = $1"#,
        id
    )
    .fetch_one(&etat.pool)
    .await?;
    let envois = sqlx::query_as!(
        EnvoiVue,
        r#"select e.id, e.quand, e.adresse, e.outil, e.etat, e.message, u.identifiant as "auteur?"
           from envoi_depot e left join utilisateur u on u.id = e.auteur_id
           where e.document_id = $1 order by e.quand desc"#,
        id
    )
    .fetch_all(&etat.pool)
    .await?;
    let boites = sqlx::query_as!(
        BoiteReception,
        r#"select distinct b.id as boite_id, b.libelle, b.identifiant as adresse, b.societe_id,
                  s.raison_sociale as societe
           from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
           join societe s on s.id = b.societe_id
           where mb.mail_id = $1 and ($2::bigint is null or b.societe_id = $2)
           order by b.libelle, b.id"#,
        d.mail_id,
        acces.societe_filtre()
    )
    .fetch_all(&etat.pool)
    .await?;
    let attente = if d.etat == "a_lire" || d.etat == "en_cours" {
        gmflow_core::attente::expliquer(&etat.pool, id)
            .await
            .map_err(ErreurApi::Interne)?
    } else {
        None
    };
    let logiflow = sqlx::query_scalar!(
        r#"select jsonb_build_object('quand', quand, 'ok', ok, 'message', message,
                                     'livraisons', livraisons) as "v!"
           from logiflow_rapprochement where document_id = $1"#,
        id
    )
    .fetch_optional(&etat.pool)
    .await?;
    let logiflow_configure = parametre::lire(&etat.pool, gmflow_core::logiflow::CLE)
        .await?
        .is_some();
    // BL : sa livraison retrouvée dans Logiflow par la vérification régulière.
    let logiflow_livraison = sqlx::query_scalar!(
        r#"select jsonb_build_object('vu_le', vu_le, 'etat', etat, 'possibles', possibles,
                                     'livraison_id', livraison_id, 'magasin', magasin,
                                     'fournisseur', fournisseur, 'bl', bl, 'livree_le', livree_le,
                                     'montant_bl', montant_bl, 'facture', facture,
                                     'facture_ht', facture_ht,
                                     'facture_ttc', facture_ttc, 'echeance', echeance,
                                     'rapprochee', rapprochee) as "v!"
           from logiflow_livraison where bl_id = $1"#,
        id
    )
    .fetch_optional(&etat.pool)
    .await?;
    let logiflow_attendu = logiflow_configure
        && logiflow.is_none()
        && d.r#type.as_deref() == Some("facture")
        && d.statut_depot.as_deref() == Some("depose")
        && sqlx::query_scalar!(
            r#"select exists (select 1 from envoi_depot where document_id = $1 and etat = 'envoye'
                              and quand > now() - interval '10 minutes') as "e!""#,
            id
        )
        .fetch_one(&etat.pool)
        .await?;
    let parties = sqlx::query_as!(
        PartieVue,
        "select d.id, p.page_debut, p.page_fin
         from piece_jointe p join document d on d.piece_jointe_id = p.id
         where p.source_id = $1 order by p.page_debut, p.id",
        d.piece_id
    )
    .fetch_all(&etat.pool)
    .await?;
    let detail = sqlx::query_as!(
        PieceLiee,
        r#"select t.id, t.numero, p.nom as nom_fichier, coalesce(m.date_mail, m.recu_le) as "recu_le!"
           from document t join piece_jointe p on p.id = t.piece_jointe_id
           join mail m on m.id = t.mail_id
           where t.id = coalesce((select (confiance->>'lignes_detail')::bigint from document
                                  where id = $1 and confiance ? 'lignes_detail'),
                                 (select min(x.id) from document x where x.detail_de = $1))
             and t.detail_de = $1"#,
        id
    )
    .fetch_optional(&etat.pool)
    .await?;
    let detail_de = sqlx::query_as!(
        PieceLiee,
        r#"select f.id, f.numero, p.nom as nom_fichier, coalesce(m.date_mail, m.recu_le) as "recu_le!"
           from document t join document f on f.id = t.detail_de
           join piece_jointe p on p.id = f.piece_jointe_id
           join mail m on m.id = f.mail_id
           where t.id = $1"#,
        id
    )
    .fetch_optional(&etat.pool)
    .await?;
    let detail_attendu =
        detail.is_none() && gmflow_core::detail::detail_attendu(&etat.pool, id).await?;
    Ok(Json(FicheDocument {
        document: d,
        envois,
        boites,
        attente,
        logiflow,
        logiflow_configure,
        logiflow_attendu,
        logiflow_verification: logiflow_configure
            && super::admin_logiflow::suivi_en_cours(&etat.pool).await?,
        logiflow_livraison,
        parties,
        historique: historique_corrections(&etat, id).await?,
        detail,
        detail_de,
        detail_attendu,
    }))
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct Verification {
    #[cfg_attr(feature = "ts", ts(as = "v::TypeDocument"))]
    r#type: String,
    societe_id: Option<i64>,
}

/// Vérification humaine : le type et la société sont confirmés ou corrigés. Une correction
/// reste comptée même si le document est vérifié de nouveau.
pub async fn verifier(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(v): Json<Verification>,
) -> Resultat<StatusCode> {
    controler_visible(&etat, &acces, id).await?;
    if !TYPES.contains(&v.r#type.as_str()) {
        return Err(ErreurApi::Donnees(format!("type inconnu : {}", v.r#type)));
    }
    if let Some(s) = v.societe_id {
        let visible = sqlx::query_scalar!(
            r#"select exists (select 1 from societe where id = $1 and ($2::bigint is null or id = $2)) as "ok!""#,
            s,
            acces.societe_filtre()
        )
        .fetch_one(&etat.pool)
        .await?;
        if !visible {
            return Err(ErreurApi::Donnees("structure inconnue".into()));
        }
    }
    let mut tx = etat.pool.begin().await?;
    let avant = sqlx::query!(
        "select etat, type, societe_id, corrections from document where id = $1 for update",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if avant.etat != "lu" {
        return Err(ErreurApi::Conflit(
            "seul un document lu peut être vérifié".into(),
        ));
    }
    let type_change = avant.r#type.as_deref() != Some(v.r#type.as_str());
    let societe_change = avant.societe_id != v.societe_id;
    let mut changements = Vec::new();
    if type_change {
        changements.push(("type", json!(avant.r#type), json!(v.r#type)));
    }
    if societe_change {
        changements.push(("societe_id", json!(avant.societe_id), json!(v.societe_id)));
    }
    let corrections = fusionner_corrections(&avant.corrections, &changements);
    sqlx::query!(
        "update document set type = $2, societe_id = $3, verifie_le = now(), verifie_par = $4,
            type_corrige = type_corrige or $5, societe_corrigee = societe_corrigee or $6,
            corrections = $7, corrige_le = case when $5 or $6 then now() else corrige_le end
         where id = $1",
        id,
        v.r#type,
        v.societe_id,
        acces.utilisateur_id,
        type_change,
        societe_change,
        corrections
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        if type_change || societe_change {
            "correction"
        } else {
            "verification"
        },
        "document",
        Some(id.to_string()),
        json!({
            "type": { "avant": avant.r#type, "apres": v.r#type },
            "societe_id": { "avant": avant.societe_id, "apres": v.societe_id }
        }),
    )
    .await?;
    tx.commit().await?;
    depot::evaluer_et_deposer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    gmflow_core::rapprochement::recalculer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct Relecture {
    /// « Relire en détail » : modèle plus fort et fichier d'origine joint dès le premier appel.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>", optional))]
    approfondie: bool,
}

/// Relecture forcée (administrateur) : nouvel appel, même si un document identique est lu.
/// Sert aussi de « Lire maintenant » pour un document en attente : la tâche passe devant toute
/// la file de lecture et le quota du jour ne compte pas.
pub async fn relire(
    AccesAdmin(acces): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    corps: Option<Json<Relecture>>,
) -> Resultat<StatusCode> {
    let r = corps.map(|Json(r)| r).unwrap_or_default();
    let n = sqlx::query!(
        "update document set etat = 'a_lire', planifie_le = now(), message = null,
            verifie_le = null, verifie_par = null, type_corrige = false, societe_corrigee = false
         where id = $1 and etat <> 'en_cours' and coalesce(statut_depot, '') <> 'en_envoi'",
        id
    )
    .execute(&etat.pool)
    .await?
    .rows_affected();
    if n == 0 {
        mail_du_document(&etat, id).await?;
        return Err(ErreurApi::Conflit("lecture ou dépôt en cours".into()));
    }
    if r.approfondie {
        file::pousser_relecture_approfondie(&etat.pool, id).await
    } else {
        file::pousser_lecture_maintenant(&etat.pool, id).await
    }
    .map_err(ErreurApi::Interne)?;
    journal::ecrire(
        &etat.pool,
        Some(acces.utilisateur_id),
        "relecture",
        "document",
        Some(id.to_string()),
        json!({ "approfondie": r.approfondie }),
    )
    .await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Compte {
    cle: Option<String>,
    n: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BilanLecture {
    par_etat: Vec<Compte>,
    par_voie: Vec<Compte>,
    par_type: Vec<Compte>,
    verifies: i64,
    type_justes: i64,
    societe_justes: i64,
    semaines: Vec<SemaineBilan>,
}

/// Documents vérifiés ou validés par un humain une semaine donnée (lundi), et combien sans
/// aucune correction.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SemaineBilan {
    semaine: String,
    valides: i64,
    sans_correction: i64,
}

/// Bilan des documents visibles : volumes, et justesse du type et de la société sur les
/// documents vérifiés (critère du lot : plus de 95 % sur 50 documents).
pub async fn bilan(acces: Acces, State(etat): State<Etat>) -> Resultat<Json<BilanLecture>> {
    let s = acces.societe_filtre();
    let compter = |colonne: &'static str| {
        let pool = etat.pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, i64)>(sqlx::AssertSqlSafe(format!(
                "select d.{colonne}, count(*) from document d
                 where exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                               where mb.mail_id = d.mail_id and ($1::bigint is null or b.societe_id = $1))
                 group by 1 order by 2 desc"
            )))
            .bind(s)
            .fetch_all(&pool)
            .await
            .map(|v| v.into_iter().map(|(cle, n)| Compte { cle, n }).collect::<Vec<_>>())
        }
    };
    let par_etat = compter("etat").await?;
    let par_voie = compter("voie").await?;
    let par_type = compter("type").await?;
    let j = sqlx::query!(
        r#"select count(*) as "verifies!",
                  count(*) filter (where not type_corrige) as "type_justes!",
                  count(*) filter (where not societe_corrigee) as "societe_justes!"
           from document d
           where verifie_le is not null
             and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = d.mail_id and ($1::bigint is null or b.societe_id = $1))"#,
        s
    )
    .fetch_one(&etat.pool)
    .await?;
    let semaines = sqlx::query_as!(
        SemaineBilan,
        r#"select to_char(date_trunc('week', coalesce(d.verifie_le, d.valide_le) at time zone 'Europe/Paris'), 'YYYY-MM-DD') as "semaine!",
                  count(*) as "valides!",
                  count(*) filter (where d.corrige_le is null and not d.type_corrige
                                     and not d.societe_corrigee) as "sans_correction!"
           from document d
           where coalesce(d.verifie_le, d.valide_le) > now() - interval '8 weeks'
             and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = d.mail_id and ($1::bigint is null or b.societe_id = $1))
           group by 1 order by 1"#,
        s
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(BilanLecture {
        semaines,
        par_etat,
        par_voie,
        par_type,
        verifies: j.verifies,
        type_justes: j.type_justes,
        societe_justes: j.societe_justes,
    }))
}

/// Un responsable ne corrige ni ne valide que les documents de sa structure (ou sans
/// structure reconnue). 404 si le document n'est pas visible.
pub(crate) async fn controler_modifiable(etat: &Etat, acces: &Acces, id: i64) -> Resultat<()> {
    controler_visible(etat, acces, id).await?;
    if let Some(s) = acces.societe_filtre() {
        let societe = sqlx::query_scalar!("select societe_id from document where id = $1", id)
            .fetch_one(&etat.pool)
            .await?;
        if societe.is_some_and(|x| x != s) {
            return Err(ErreurApi::Interdit);
        }
    }
    Ok(())
}

/// Ajoute des corrections à l'historique du document. Une valeur déjà corrigée garde sa
/// valeur lue d'origine ; une correction annulée (retour à la valeur lue) disparaît.
fn fusionner_corrections(anciennes: &Value, changements: &[(&str, Value, Value)]) -> Value {
    let mut c = anciennes.as_object().cloned().unwrap_or_default();
    for (champ, avant, apres) in changements {
        let origine = c
            .get(*champ)
            .map(|v| v["avant"].clone())
            .unwrap_or_else(|| avant.clone());
        if &origine == apres {
            c.remove(*champ);
        } else {
            c.insert(
                champ.to_string(),
                json!({ "avant": origine, "apres": apres }),
            );
        }
    }
    Value::Object(c)
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct CorrectionDocument {
    #[cfg_attr(feature = "ts", ts(as = "v::TypeDocument"))]
    r#type: String,
    societe_id: Option<i64>,
    fournisseur_id: Option<i64>,
    numero: Option<String>,
    date_document: Option<String>,
    numero_commande: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    montant_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    montant_tva: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    montant_ttc: Option<Decimal>,
    /// Absente : l'échéance lue est gardée ; `null` : effacée.
    #[serde(default, deserialize_with = "present")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    date_echeance: Option<Option<String>>,
}

/// Champ présent (même `null`) : `Some`.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn texte_net(v: &Option<String>) -> Option<String> {
    vide(v)
}

fn centimes(v: Option<Decimal>) -> Option<Decimal> {
    v.map(montant::centimes)
}

/// Montant saisi, arrondi au centime ; trop grand pour la colonne : refusé.
fn montant_saisi(nom: &str, v: Option<Decimal>) -> Resultat<Option<Decimal>> {
    match v {
        Some(x) => montant::montant(x)
            .map(Some)
            .ok_or_else(|| ErreurApi::Donnees(format!("{nom} trop grand"))),
        None => Ok(None),
    }
}

/// Correction dont les entrées ont été contrôlées (type, structure permise, fournisseur,
/// date), prête à appliquer.
pub(crate) struct CorrectionNette {
    r#type: String,
    societe_id: Option<i64>,
    fournisseur_id: Option<i64>,
    numero: Option<String>,
    date_document: Option<time::Date>,
    numero_commande: Option<String>,
    ht: Option<Decimal>,
    tva: Option<Decimal>,
    ttc: Option<Decimal>,
    /// `None` : échéance inchangée.
    echeance: Option<Option<time::Date>>,
}

async fn nettoyer_correction(
    etat: &Etat,
    acces: &Acces,
    c: CorrectionDocument,
) -> Resultat<CorrectionNette> {
    if !TYPES.contains(&c.r#type.as_str()) {
        return Err(ErreurApi::Donnees(format!("type inconnu : {}", c.r#type)));
    }
    if let Some(s) = c.societe_id {
        let permise = sqlx::query_scalar!(
            r#"select exists (select 1 from societe where id = $1 and ($2::bigint is null or id = $2)) as "ok!""#,
            s,
            acces.societe_filtre()
        )
        .fetch_one(&etat.pool)
        .await?;
        if !permise {
            return Err(ErreurApi::Donnees("structure inconnue".into()));
        }
    }
    if let Some(f) = c.fournisseur_id {
        let existe = sqlx::query_scalar!(
            r#"select exists (select 1 from fournisseur where id = $1 and fusionne_dans is null) as "ok!""#,
            f
        )
        .fetch_one(&etat.pool)
        .await?;
        if !existe {
            return Err(ErreurApi::Donnees("fournisseur inconnu".into()));
        }
    }
    Ok(CorrectionNette {
        date_document: date(&c.date_document)?,
        numero: texte_net(&c.numero),
        numero_commande: texte_net(&c.numero_commande),
        ht: montant_saisi("montant HT", c.montant_ht)?,
        tva: montant_saisi("montant de TVA", c.montant_tva)?,
        ttc: montant_saisi("montant TTC", c.montant_ttc)?,
        echeance: match &c.date_echeance {
            Some(e) => Some(date(e)?),
            None => None,
        },
        r#type: c.r#type,
        societe_id: c.societe_id,
        fournisseur_id: c.fournisseur_id,
    })
}

/// Applique une correction dans la transaction (document verrouillé) : champs, historique des
/// corrections, vérification par cet utilisateur, journal.
async fn appliquer_correction(
    tx: &mut sqlx::PgConnection,
    acces: &Acces,
    id: i64,
    c: &CorrectionNette,
) -> Resultat<()> {
    let a = sqlx::query!(
        r#"select etat, statut_depot, type, societe_id, fournisseur_id, numero, date_document,
                  numero_commande, montant_ht as ht, montant_tva as tva, montant_ttc as ttc,
                  corrections, date_echeance, fournisseur_nom
           from document where id = $1 for update"#,
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if a.etat != "lu" {
        return Err(ErreurApi::Conflit(
            "seul un document lu peut être corrigé".into(),
        ));
    }
    if matches!(a.statut_depot.as_deref(), Some("en_envoi" | "depose")) {
        return Err(ErreurApi::Conflit(
            "document déjà déposé ou en cours d'envoi".into(),
        ));
    }
    let mut changements: Vec<(&str, Value, Value)> = Vec::new();
    let mut noter = |champ: &'static str, avant: Value, apres: Value| {
        if avant != apres {
            changements.push((champ, avant, apres));
        }
    };
    noter("type", json!(a.r#type), json!(c.r#type));
    noter("societe_id", json!(a.societe_id), json!(c.societe_id));
    noter(
        "fournisseur_id",
        json!(a.fournisseur_id),
        json!(c.fournisseur_id),
    );
    noter("numero", json!(a.numero), json!(c.numero));
    noter(
        "date_document",
        json!(a.date_document.map(|d| d.to_string())),
        json!(c.date_document.map(|d| d.to_string())),
    );
    noter(
        "numero_commande",
        json!(a.numero_commande),
        json!(c.numero_commande),
    );
    noter("montant_ht", json!(centimes(a.ht)), json!(c.ht));
    noter("montant_tva", json!(centimes(a.tva)), json!(c.tva));
    noter("montant_ttc", json!(centimes(a.ttc)), json!(c.ttc));
    let echeance = c.echeance.unwrap_or(a.date_echeance);
    noter(
        "date_echeance",
        json!(a.date_echeance.map(|d| d.to_string())),
        json!(echeance.map(|d| d.to_string())),
    );
    let corrections = fusionner_corrections(&a.corrections, &changements);
    let type_change = changements.iter().any(|(c, _, _)| *c == "type");
    let societe_change = changements.iter().any(|(c, _, _)| *c == "societe_id");
    sqlx::query!(
        "update document set type = $2, societe_id = $3, fournisseur_id = $4, numero = $5,
            date_document = $6, numero_commande = $7,
            montant_ht = $8::numeric(14, 2), montant_tva = $9::numeric(14, 2),
            montant_ttc = $10::numeric(14, 2),
            corrections = $11, corrige_le = case when $12 then now() else corrige_le end,
            verifie_le = now(), verifie_par = $13,
            type_corrige = type_corrige or $14, societe_corrigee = societe_corrigee or $15,
            date_echeance = $16
         where id = $1",
        id,
        c.r#type,
        c.societe_id,
        c.fournisseur_id,
        c.numero,
        c.date_document,
        c.numero_commande,
        c.ht,
        c.tva,
        c.ttc,
        corrections,
        !changements.is_empty(),
        acces.utilisateur_id,
        type_change,
        societe_change,
        echeance
    )
    .execute(&mut *tx)
    .await?;
    // Fournisseur choisi à la main : le nom lu sur la pièce devient un autre nom de la fiche,
    // les prochaines pièces à ce nom y vont seules (sauf fiche de groupe, que ses marques
    // départagent). Seul l'admin modifie les fiches.
    if let (Some(f), Some(lu)) = (c.fournisseur_id, a.fournisseur_nom.as_deref())
        && a.fournisseur_id != Some(f)
        && acces.est_admin()
    {
        fournisseurs::retenir_nom_choisi(&mut *tx, f, lu).await?;
    }
    let details: serde_json::Map<String, Value> = changements
        .iter()
        .map(|(c, av, ap)| (c.to_string(), json!({ "avant": av, "apres": ap })))
        .collect();
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        if changements.is_empty() {
            "verification"
        } else {
            "correction"
        },
        "document",
        Some(id.to_string()),
        Value::Object(details),
    )
    .await?;
    Ok(())
}

/// Correction des champs lus (type, structure, fournisseur, numéro, date, montants), puis
/// nouveaux contrôles. Vaut vérification du document.
pub async fn corriger(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(c): Json<CorrectionDocument>,
) -> Resultat<StatusCode> {
    controler_modifiable(&etat, &acces, id).await?;
    let c = nettoyer_correction(&etat, &acces, c).await?;
    let mut tx = etat.pool.begin().await?;
    appliquer_correction(&mut tx, &acces, id, &c).await?;
    tx.commit().await?;
    depot::evaluer_et_deposer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    gmflow_core::rapprochement::recalculer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ReponseStatutDepot {
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutDepot>"))]
    statut_depot: Option<String>,
}

/// Relance les contrôles d'un document (après une modification de fiche, par exemple).
pub async fn controler(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<ReponseStatutDepot>> {
    controler_visible(&etat, &acces, id).await?;
    let statut_depot = depot::evaluer_et_deposer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    Ok(Json(ReponseStatutDepot { statut_depot }))
}

#[derive(Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct DemandeDepot {
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>", optional))]
    forcer: bool,
}

/// Validation humaine et dépôt d'une facture. Une validation passe outre les contrôles en
/// échec, jamais un doublon (sauf administrateur, avec `forcer`). Un dépôt en erreur ne se
/// relance que par un administrateur.
pub async fn deposer(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(dm): Json<DemandeDepot>,
) -> Resultat<StatusCode> {
    controler_modifiable(&etat, &acces, id).await?;
    if dm.forcer && !acces.est_admin() {
        return Err(ErreurApi::Interdit);
    }
    if gmflow_core::parametre::lire(&etat.pool, gmflow_core::expedition::CLE)
        .await?
        .is_none()
    {
        return Err(refus(
            Refus::Expedition,
            "adresse d'expédition non configurée",
        ));
    }
    let statut = depot::evaluer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    let controles = sqlx::query_scalar!("select controles from document where id = $1", id)
        .fetch_one(&etat.pool)
        .await?;
    let sans_adresse = controles
        .as_array()
        .is_some_and(|v| v.iter().any(|c| c["code"] == "depot"));
    match statut.as_deref() {
        None => {
            return Err(ErreurApi::Conflit(
                "seuls les factures et avoirs lus se déposent".into(),
            ));
        }
        Some("en_envoi" | "depose") => {
            return Err(ErreurApi::Conflit(
                "document déjà déposé ou en cours d'envoi".into(),
            ));
        }
        Some("erreur") if !acces.est_admin() => {
            return Err(ErreurApi::Conflit(
                "dépôt en erreur : seul un administrateur peut redéposer".into(),
            ));
        }
        Some("doublon") if !dm.forcer => {
            return Err(ErreurApi::Conflit(
                "doublon d'une facture déjà reçue : dépôt bloqué".into(),
            ));
        }
        _ if sans_adresse => {
            return Err(refus(
                Refus::SansAdresse,
                "la structure n'a pas d'adresse de dépôt",
            ));
        }
        _ => {}
    }
    let mut tx = etat.pool.begin().await?;
    sqlx::query!(
        "update document set valide_le = now(), valide_par = $2 where id = $1",
        id,
        acces.utilisateur_id
    )
    .execute(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "validation",
        "document",
        Some(id.to_string()),
        json!({ "statut": statut, "forcer": dm.forcer, "controles": controles }),
    )
    .await?;
    tx.commit().await?;
    file::pousser_envoi(
        &etat.pool,
        file::TacheEnvoi::Deposer {
            document_id: id,
            forcer: dm.forcer,
            auteur_id: Some(acces.utilisateur_id),
        },
    )
    .await
    .map_err(ErreurApi::Interne)?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct DemandeValidation {
    /// Champs corrigés (mêmes champs que `PUT /api/documents/{id}`) ; absent : rien à corriger.
    #[serde(default)]
    corrections: Option<CorrectionDocument>,
    /// Administrateur seulement : envoyer un doublon quand même.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(as = "Option<bool>", optional))]
    forcer: bool,
    /// Validation par lot (`routes::lot`), jamais lue du corps : envois regroupés sous ce lot,
    /// et seulement une pièce sans alerte.
    #[serde(skip)]
    pub(crate) lot: Option<uuid::Uuid>,
    #[serde(skip)]
    pub(crate) sans_alerte: bool,
}

impl DemandeValidation {
    /// Validation d'une pièce d'un lot : sans correction, sans forçage, sans alerte.
    pub(crate) fn pour_lot(lot: uuid::Uuid) -> Self {
        Self {
            lot: Some(lot),
            sans_alerte: true,
            ..Default::default()
        }
    }
}

/// Société choisie dans l'interface, pour donner le document suivant de la même file.
#[derive(Deserialize, Default)]
pub struct ContexteFile {
    societe: Option<i64>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Validation {
    pub(crate) id: i64,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutDepot>"))]
    pub(crate) statut_depot: Option<String>,
    /// L'envoi à Dext/Yooz a été demandé (facture ou avoir).
    pub(crate) envoi: bool,
    /// Document suivant de la file « À valider » (même ordre que `GET /api/a-traiter`).
    suivant: Option<i64>,
    /// Envoi demandé : il part après ce délai, sauf « Annuler » (`POST /api/documents/annuler-envoi`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub(crate) annulation: Option<super::retour::Annulable>,
}

fn refus(code: Refus, message: &str) -> ErreurApi {
    ErreurApi::ConflitCode {
        code,
        message: message.into(),
    }
}

/// « Valider » en un appel : corrections éventuelles, vérification, puis pour une facture ou un
/// avoir, contrôles, doublon et demande d'envoi à Dext/Yooz, le tout dans une transaction (rien
/// n'est gardé si l'envoi est refusé) ; ses BL liés, lus, sont validés avec elle. Un BL (ou un
/// autre type) est seulement vérifié. Rend le document suivant de la file.
pub async fn valider(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Query(f): Query<ContexteFile>,
    Json(dv): Json<DemandeValidation>,
) -> Resultat<Json<Validation>> {
    controler_modifiable(&etat, &acces, id).await?;
    if dv.forcer && !acces.est_admin() {
        return Err(ErreurApi::Interdit);
    }
    let correction = match dv.corrections {
        Some(c) => Some(nettoyer_correction(&etat, &acces, c).await?),
        None => None,
    };
    let place = super::a_traiter::place_dans_file(&etat, id).await?;
    let mut tx = etat.pool.begin().await?;
    let a = sqlx::query!(
        "select etat, statut_depot from document where id = $1 for update",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if a.etat != "lu" {
        return Err(refus(Refus::Etat, "seul un document lu peut être validé"));
    }
    if matches!(a.statut_depot.as_deref(), Some("en_envoi" | "depose")) {
        return Err(refus(
            Refus::DejaEnvoye,
            "document déjà envoyé ou en cours d'envoi",
        ));
    }
    // État d'avant la validation, remis par « Annuler » ; lot : pièce sans alerte seulement.
    let avant = gmflow_core::envoi_prevu::photo_avant(&mut tx, id).await?;
    if dv.sans_alerte
        && let Some(r) = super::lot::raison_hors_lot(&mut tx, id).await?
    {
        return Err(refus(Refus::Alertes, &r));
    }
    match &correction {
        Some(c) => appliquer_correction(&mut tx, &acces, id, c).await?,
        None => {
            sqlx::query!(
                "update document set verifie_le = now(), verifie_par = $2 where id = $1",
                id,
                acces.utilisateur_id
            )
            .execute(&mut *tx)
            .await?;
            journal::ecrire(
                &mut *tx,
                Some(acces.utilisateur_id),
                "verification",
                "document",
                Some(id.to_string()),
                json!({}),
            )
            .await?;
        }
    }
    let statut = depot::evaluer_dans(&mut tx, id)
        .await
        .map_err(ErreurApi::Interne)?;
    if dv.sans_alerte && statut.as_deref() != Some("pret") {
        return Err(refus(Refus::Alertes, "alertes à lire"));
    }
    let type_doc = sqlx::query_scalar!("select type from document where id = $1", id)
        .fetch_one(&mut *tx)
        .await?;
    let envoi = type_doc
        .as_deref()
        .is_some_and(|t| depot::TYPES_DEPOSES.contains(&t));
    if envoi {
        if gmflow_core::parametre::lire(&mut *tx, gmflow_core::expedition::CLE)
            .await?
            .is_none()
        {
            return Err(refus(
                Refus::Expedition,
                "adresse d'envoi vers Dext/Yooz non configurée (Réglages)",
            ));
        }
        let controles = sqlx::query_scalar!("select controles from document where id = $1", id)
            .fetch_one(&mut *tx)
            .await?;
        let sans_adresse = controles
            .as_array()
            .is_some_and(|v| v.iter().any(|c| c["code"] == "depot"));
        match statut.as_deref() {
            Some("erreur") if !acces.est_admin() => {
                return Err(refus(
                    Refus::ErreurEnvoi,
                    "envoi précédent en échec : seul un administrateur peut renvoyer",
                ));
            }
            Some("doublon") if !dv.forcer => {
                let message = controles
                    .as_array()
                    .and_then(|v| v.iter().find(|c| c["code"] == "doublon"))
                    .and_then(|c| c["message"].as_str())
                    .unwrap_or("Facture déjà reçue");
                return Err(refus(Refus::Doublon, message));
            }
            _ if sans_adresse => {
                return Err(refus(
                    Refus::SansAdresse,
                    "la société n'a pas d'adresse d'envoi vers Dext ou Yooz",
                ));
            }
            _ => {}
        }
        sqlx::query!(
            "update document set valide_le = now(), valide_par = $2 where id = $1",
            id,
            acces.utilisateur_id
        )
        .execute(&mut *tx)
        .await?;
        journal::ecrire(
            &mut *tx,
            Some(acces.utilisateur_id),
            "validation",
            "document",
            Some(id.to_string()),
            json!({ "statut": statut, "forcer": dv.forcer, "controles": controles, "par": "valider" }),
        )
        .await?;
    }
    // Envoi après le délai d'annulation (`envoi_prevu`), noté dans la transaction.
    let lot = dv.lot.unwrap_or_else(uuid::Uuid::new_v4);
    let prevu = if envoi {
        Some(
            gmflow_core::envoi_prevu::prevoir(
                &mut tx,
                id,
                lot,
                Some(acces.utilisateur_id),
                dv.forcer,
                &avant,
                gmflow_core::envoi_prevu::DELAI_ANNULATION_S,
            )
            .await?,
        )
    } else {
        None
    };
    tx.commit().await?;
    // La file d'envoi n'est pas dans la transaction (apalis) : poussée juste après. Si elle
    // échouait, le planificateur repousse la tâche (`envoi_prevu::relancer_en_retard`).
    if let Some(p) = &prevu {
        gmflow_core::envoi_prevu::pousser(&etat.pool, p.id)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    // Validation humaine : le SIRET et la TVA lus sur la pièce sont appris à sa fiche (le
    // worker ne les apprend plus d'un rattachement par le nom ou par Claude).
    gmflow_core::fournisseurs::apprendre_de_la_piece_validee(&etat.pool, id).await?;
    gmflow_core::rapprochement::recalculer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    // Facture validée : ses BL liés le sont avec elle (liens à jour, après le recalcul).
    if let Some(p) = &prevu {
        gmflow_core::envoi_prevu::valider_bl_lies(&etat.pool, id, p.id, acces.utilisateur_id)
            .await?;
    }
    // Facture validée sans envoi : son report dans Logiflow est refait avec les valeurs validées
    // (avec un envoi, il l'est après le dépôt).
    if prevu.is_none()
        && parametre::lire(&etat.pool, gmflow_core::logiflow::CLE)
            .await?
            .is_some()
        && sqlx::query_scalar!(
            r#"select coalesce(type = 'facture', false) as "f!" from document where id = $1"#,
            id
        )
        .fetch_one(&etat.pool)
        .await?
    {
        file::pousser_envoi(
            &etat.pool,
            file::TacheEnvoi::RapprocherLogiflow { document_id: id },
        )
        .await
        .map_err(ErreurApi::Interne)?;
    }
    let suivant = super::a_traiter::suivant(&etat, &acces, f.societe, id, place).await?;
    Ok(Json(Validation {
        id,
        statut_depot: statut,
        envoi,
        suivant,
        annulation: prevu.map(|_| super::retour::Annulable::pour(lot)),
    }))
}

/// « Écarter » : un document lu (doublon compris) ou illisible passe en « Écarté » (`ignore` :
/// jamais envoyé, absent de toutes les listes sauf l'onglet « Écartées »). Le document quitte la
/// file « À traiter ». Un envoi en échec ne s'écarte que par un administrateur (il est peut-être
/// arrivé chez Dext/Yooz).
pub async fn ecarter(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Query(f): Query<ContexteFile>,
    corps: Option<Json<super::retour::Motif>>,
) -> Resultat<Json<Validation>> {
    controler_modifiable(&etat, &acces, id).await?;
    let motif = corps.map(|Json(m)| m).unwrap_or_default().nettoyer()?;
    let place = super::a_traiter::place_dans_file(&etat, id).await?;
    let mut tx = etat.pool.begin().await?;
    let a = sqlx::query!(
        "select etat, statut_depot from document where id = $1 for update",
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if matches!(a.statut_depot.as_deref(), Some("en_envoi" | "depose")) {
        return Err(refus(
            Refus::DejaEnvoye,
            "document déjà envoyé ou en cours d'envoi",
        ));
    }
    if a.statut_depot.as_deref() == Some("erreur") && !acces.est_admin() {
        return Err(refus(
            Refus::ErreurEnvoi,
            "envoi en échec : seul un administrateur peut l'écarter",
        ));
    }
    // De quoi « Remettre à contrôler » : état d'avant et motif.
    super::retour::noter_ecartement(&mut tx, &acces, id, &motif).await?;
    let action = if a.etat == "erreur" || a.etat == "lu" {
        // Doublon compris : écarté comme les autres, il quitte toutes les listes (seul l'onglet
        // « Écartées » le montre) ; « Remettre à contrôler » lui rend son statut `doublon`.
        sqlx::query!(
            "update document set etat = 'ignore', verifie_le = now(), verifie_par = $2,
                statut_depot = null, controles = '[]'
             where id = $1",
            id,
            acces.utilisateur_id
        )
        .execute(&mut *tx)
        .await?;
        if a.statut_depot.as_deref() == Some("doublon") {
            "doublon_ecarte"
        } else if a.etat == "erreur" {
            "illisible_ecarte"
        } else {
            "document_ecarte"
        }
    } else {
        return Err(refus(
            Refus::Etat,
            "seul un document lu ou illisible peut être écarté",
        ));
    };
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        action,
        "document",
        Some(id.to_string()),
        json!({ "etat": a.etat, "statut_depot": a.statut_depot,
                "motif": motif.motif, "texte": motif.texte }),
    )
    .await?;
    tx.commit().await?;
    // Un BL ou une facture écartés ne comptent plus dans le rapprochement.
    gmflow_core::rapprochement::recalculer(&etat.pool, id)
        .await
        .map_err(ErreurApi::Interne)?;
    // L'autre exemplaire d'une facture écartée (marqué doublon) reprend sa place.
    if action == "document_ecarte" {
        gmflow_core::depot::liberer_doublons(&etat.pool, id)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    let statut_depot = sqlx::query_scalar!("select statut_depot from document where id = $1", id)
        .fetch_one(&etat.pool)
        .await?;
    let suivant = super::a_traiter::suivant(&etat, &acces, f.societe, id, place).await?;
    Ok(Json(Validation {
        id,
        statut_depot,
        envoi: false,
        suivant,
        annulation: None,
    }))
}
