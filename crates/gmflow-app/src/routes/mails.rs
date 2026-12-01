use axum::Json;
use axum::extract::{Path, Query, State};
use gmflow_core::journal;
use gmflow_core::montant::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::acces::Acces;
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;
#[cfg(feature = "ts")]
use gmflow_core::vocabulaire as v;

pub const PAR_PAGE: i64 = 50;

/// Une page d'une liste. `total` n'est compté qu'en première page (`null` ensuite : le client
/// garde celui de la première) ; `suivante` dit s'il reste des éléments après cette page (lu
/// avec une ligne de plus que la page, sans compter).
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Page<T> {
    pub total: Option<i64>,
    pub page: i64,
    pub elements: Vec<T>,
    pub suivante: bool,
}

impl<T> Page<T> {
    /// Page d'une liste comptée à chaque fois (journal, appels, à répondre).
    pub fn comptee(total: i64, page: i64, elements: Vec<T>) -> Self {
        Self {
            suivante: page * PAR_PAGE < total,
            total: Some(total),
            page,
            elements,
        }
    }

    /// Page lue avec `PAR_PAGE + 1` lignes (`LIMITE_LUE`) : la ligne de trop dit qu'il y a
    /// une suite, puis est retirée.
    pub fn lue(total: Option<i64>, page: i64, mut elements: Vec<T>) -> Self {
        let suivante = elements.len() as i64 > PAR_PAGE;
        elements.truncate(PAR_PAGE as usize);
        Self {
            total,
            page,
            elements,
            suivante,
        }
    }
}

/// Lignes lues pour une page : une de plus que la page, pour savoir s'il y a une suite.
pub const LIMITE_LUE: i64 = PAR_PAGE + 1;

pub fn decalage(page: Option<i64>) -> (i64, i64) {
    let p = page.unwrap_or(1).max(1);
    (p, (p - 1) * PAR_PAGE)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SocieteVisible {
    id: i64,
    raison_sociale: String,
}

pub async fn societes(
    acces: Acces,
    State(etat): State<Etat>,
) -> Resultat<Json<Vec<SocieteVisible>>> {
    let v = sqlx::query_as!(
        SocieteVisible,
        "select id, raison_sociale from societe where ($1::bigint is null or id = $1) order by raison_sociale",
        acces.societe_filtre()
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(v))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BoiteVisible {
    id: i64,
    libelle: String,
    societe_id: i64,
}

pub async fn boites(acces: Acces, State(etat): State<Etat>) -> Resultat<Json<Vec<BoiteVisible>>> {
    let v = sqlx::query_as!(
        BoiteVisible,
        "select id, libelle, societe_id from boite_mail where ($1::bigint is null or societe_id = $1) order by libelle",
        acces.societe_filtre()
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Filtres {
    societe: Option<i64>,
    boite: Option<i64>,
    du: Option<String>,
    au: Option<String>,
    q: Option<String>,
    /// Une catégorie, `hors_publicite` (toutes sauf les publicités) ou `non_trie`.
    categorie: Option<String>,
    page: Option<i64>,
    /// Colonne de tri (`TRI_MAILS`) et sens (`asc`, `desc`).
    tri: Option<String>,
    sens: Option<String>,
}

/// Colonnes triables de la liste des mails ; la première est le tri par défaut.
pub const TRI_MAILS: &[super::tri::Colonne] =
    &[("date", false), ("expediteur", true), ("objet", true)];

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LigneMail {
    id: i64,
    expediteur: String,
    objet: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_mail: Option<time::OffsetDateTime>,
    nb_pieces: i64,
    boites: Vec<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Categorie>"))]
    categorie: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutReponse>"))]
    statut_reponse: Option<String>,
}

pub fn filtre_categorie(v: &Option<String>) -> Resultat<Option<String>> {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(c)
            if c == "hors_publicite"
                || c == "non_trie"
                || gmflow_core::tri::CATEGORIES.contains(&c) =>
        {
            Ok(Some(c.to_string()))
        }
        Some(c) => Err(ErreurApi::Donnees(format!("catégorie inconnue : {c}"))),
    }
}

pub fn date(v: &Option<String>) -> Resultat<Option<time::Date>> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => time::Date::parse(s, &format)
            .map(Some)
            .map_err(|_| ErreurApi::Donnees(format!("date invalide : {s} (AAAA-MM-JJ)"))),
    }
}

/// Motif ILIKE : les caractères spéciaux de la saisie sont échappés.
pub fn motif(q: &Option<String>) -> Option<String> {
    let q = q.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
    let echappe = q
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    Some(format!("%{echappe}%"))
}

pub async fn lister(
    acces: Acces,
    State(etat): State<Etat>,
    Query(f): Query<Filtres>,
) -> Resultat<Json<Page<LigneMail>>> {
    let (du, au) = (date(&f.du)?, date(&f.au)?);
    let q = motif(&f.q);
    let (page, decalage) = decalage(f.page);
    let acces_societe = acces.societe_filtre();
    let categorie = filtre_categorie(&f.categorie)?;
    let tri = super::tri::lire(&f.tri, &f.sens, TRI_MAILS)?;

    let total = if page > 1 {
        None
    } else {
        Some(sqlx::query_scalar!(
        r#"select count(*) as "n!" from mail m
           where exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = m.id
                           and ($1::bigint is null or b.societe_id = $1)
                           and ($2::bigint is null or b.societe_id = $2)
                           and ($3::bigint is null or b.id = $3)
                           and b.portail is null)
             and ($4::date is null or coalesce(m.date_mail, m.recu_le) >= ($4::date::timestamp at time zone 'Europe/Paris'))
             and ($5::date is null or coalesce(m.date_mail, m.recu_le) < (($5::date + 1)::timestamp at time zone 'Europe/Paris'))
             and ($6::text is null or m.expediteur ilike $6 or m.objet ilike $6)
             and ($7::text is null
                  or ($7 = 'hors_publicite' and m.categorie is distinct from 'publicite')
                  or ($7 = 'non_trie' and m.categorie is null)
                  or m.categorie = $7)"#,
        acces_societe,
        f.societe,
        f.boite,
        du,
        au,
        q,
        categorie
    )
    .fetch_one(&etat.pool)
    .await?)
    };

    let elements = sqlx::query_as!(
        LigneMail,
        r#"select m.id, m.expediteur, m.objet, m.date_mail,
               (select count(*) from piece_jointe p where p.mail_id = m.id and p.source_id is null) as "nb_pieces!",
               array(select distinct b.libelle from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                     where mb.mail_id = m.id and ($1::bigint is null or b.societe_id = $1)
                     order by b.libelle) as "boites!",
               m.categorie, m.statut_reponse
           from mail m
           where exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = m.id
                           and ($1::bigint is null or b.societe_id = $1)
                           and ($2::bigint is null or b.societe_id = $2)
                           and ($3::bigint is null or b.id = $3)
                           and b.portail is null)
             and ($4::date is null or coalesce(m.date_mail, m.recu_le) >= ($4::date::timestamp at time zone 'Europe/Paris'))
             and ($5::date is null or coalesce(m.date_mail, m.recu_le) < (($5::date + 1)::timestamp at time zone 'Europe/Paris'))
             and ($6::text is null or m.expediteur ilike $6 or m.objet ilike $6)
             and ($9::text is null
                  or ($9 = 'hors_publicite' and m.categorie is distinct from 'publicite')
                  or ($9 = 'non_trie' and m.categorie is null)
                  or m.categorie = $9)
           order by case when $10 = 'date' and $11 then coalesce(m.date_mail, m.recu_le) end asc,
                    case when $10 = 'expediteur' and $11 then lower(m.expediteur) end asc,
                    case when $10 = 'expediteur' and not $11 then lower(m.expediteur) end desc,
                    case when $10 = 'objet' and $11 then lower(m.objet) end asc,
                    case when $10 = 'objet' and not $11 then lower(m.objet) end desc,
                    coalesce(m.date_mail, m.recu_le) desc, m.id desc
           limit $7 offset $8"#,
        acces_societe,
        f.societe,
        f.boite,
        du,
        au,
        q,
        LIMITE_LUE,
        decalage,
        categorie,
        tri.cle,
        tri.croissant
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(Page::lue(total, page, elements)))
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PieceVue {
    id: i64,
    nom: String,
    type_mime: String,
    taille: i64,
    document_id: Option<i64>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::EtatDocument>"))]
    document_etat: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::TypeDocument>"))]
    document_type: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Voie>"))]
    document_voie: Option<String>,
    /// Résumé du document lu (pour la liste des pièces, sans ouvrir chaque fiche).
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutDepot>"))]
    document_statut_depot: Option<String>,
    document_verifie: Option<bool>,
    document_numero: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    document_montant_ttc: Option<Decimal>,
    document_fournisseur_id: Option<i64>,
    /// Fiche fournisseur, à défaut nom lu.
    document_fournisseur: Option<String>,
    document_societe_id: Option<i64>,
    document_societe: Option<String>,
    /// Outil de la société du document : `dext` ou `yooz`.
    #[cfg_attr(feature = "ts", ts(as = "Option<v::OutilDepot>"))]
    document_outil: Option<String>,
    /// Dernier envoi réussi à Dext/Yooz.
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    document_envoye_le: Option<time::OffsetDateTime>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BoiteDuMail {
    boite_id: i64,
    libelle: String,
    dossier: String,
    /// Adresse de la boîte (identifiant IMAP) : « Envoyer depuis compta@… ».
    adresse: String,
    societe_id: i64,
    societe: String,
    /// Serveur SMTP configuré : la boîte peut envoyer des réponses.
    smtp: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct FicheMail {
    id: i64,
    message_id: String,
    expediteur: String,
    destinataires: Vec<String>,
    objet: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_mail: Option<time::OffsetDateTime>,
    corps_texte: String,
    /// Le mail a un corps HTML d'origine, affiché par `GET /api/mails/{id}/html`.
    html: bool,
    /// Fiche fournisseur reconnue par le domaine de l'expéditeur (nom affiché, encadré du fil).
    fournisseur_id: Option<i64>,
    fournisseur: Option<String>,
    pieces: Vec<PieceVue>,
    boites: Vec<BoiteDuMail>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Categorie>"))]
    categorie: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::CategoriePar>"))]
    categorie_par: Option<String>,
    resume: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::Priorite>"))]
    priorite: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::StatutReponse>"))]
    statut_reponse: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<v::TriEtat>"))]
    tri_etat: Option<String>,
    tri_message: Option<String>,
    brouillons: Vec<super::reponses::BrouillonVue>,
}

/// Vrai si le mail a au moins une ligne `mail_boite` visible par cet accès.
pub async fn mail_visible(etat: &Etat, acces: &Acces, mail_id: i64) -> Resultat<bool> {
    Ok(sqlx::query_scalar!(
        r#"select exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                          where mb.mail_id = $1 and ($2::bigint is null or b.societe_id = $2)) as "ok!""#,
        mail_id,
        acces.societe_filtre()
    )
    .fetch_one(&etat.pool)
    .await?)
}

pub async fn fiche(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<FicheMail>> {
    if !mail_visible(&etat, &acces, id).await? {
        return Err(ErreurApi::Absent);
    }
    let m = sqlx::query!(
        "select id, message_id, expediteur, destinataires, objet, date_mail, corps_texte, categorie,
                categorie_par, resume, priorite, statut_reponse, tri_etat, tri_message, chemin_eml
         from mail where id = $1",
        id
    )
    .fetch_one(&etat.pool)
    .await?;
    let chemin = gmflow_core::stockage::chemin_absolu(&etat.config.fichiers, &m.chemin_eml);
    // Un .eml illisible ou absent n'empêche pas la fiche : le texte reste affiché.
    let html = tokio::task::spawn_blocking(move || {
        std::fs::read(&chemin).is_ok_and(|brut| gmflow_core::eml::a_corps_html(&brut))
    })
    .await
    .unwrap_or(false);
    let fournisseur = sqlx::query!(
        "select f.id, f.nom from fournisseur f
         where f.fusionne_dans is null and lower(split_part($1, '@', 2)) = any(f.domaines)
         order by f.id limit 1",
        m.expediteur
    )
    .fetch_optional(&etat.pool)
    .await?;
    let pieces = sqlx::query_as!(
        PieceVue,
        r#"select p.id, p.nom, p.type_mime, p.taille, d.id as "document_id?",
                  d.etat as "document_etat?", d.type as "document_type?", d.voie as "document_voie?",
                  d.statut_depot as "document_statut_depot?",
                  (d.verifie_le is not null) as "document_verifie?",
                  d.numero as "document_numero?",
                  d.montant_ttc as "document_montant_ttc?",
                  d.fournisseur_id as "document_fournisseur_id?",
                  coalesce(fo.nom, d.fournisseur_nom) as "document_fournisseur?",
                  d.societe_id as "document_societe_id?",
                  s.raison_sociale as "document_societe?",
                  s.outil_depot as "document_outil?",
                  (select max(e.quand) from envoi_depot e
                   where e.document_id = d.id and e.etat = 'envoye') as "document_envoye_le?"
           from piece_jointe p
           left join piece_jointe ps on ps.id = p.source_id
           left join document d on d.piece_jointe_id = p.id
           left join fournisseur fo on fo.id = d.fournisseur_id
           left join societe s on s.id = d.societe_id
           where p.mail_id = $1
           order by coalesce(ps.rang, p.rang), p.page_debut nulls first"#,
        id
    )
    .fetch_all(&etat.pool)
    .await?;
    let boites = sqlx::query_as!(
        BoiteDuMail,
        r#"select distinct b.id as boite_id, b.libelle, mb.dossier as "dossier!", b.identifiant as adresse,
                  b.societe_id, s.raison_sociale as societe,
                  (b.smtp_serveur is not null) as "smtp!"
           from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
           join societe s on s.id = b.societe_id
           where mb.mail_id = $1 and ($2::bigint is null or b.societe_id = $2)
           order by b.libelle, mb.dossier"#,
        id,
        acces.societe_filtre()
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(Json(FicheMail {
        id: m.id,
        message_id: m.message_id,
        expediteur: m.expediteur,
        destinataires: m.destinataires,
        objet: m.objet,
        date_mail: m.date_mail,
        corps_texte: m.corps_texte,
        html,
        fournisseur_id: fournisseur.as_ref().map(|f| f.id),
        fournisseur: fournisseur.map(|f| f.nom),
        pieces,
        boites,
        categorie: m.categorie,
        categorie_par: m.categorie_par,
        resume: m.resume,
        priorite: m.priorite,
        statut_reponse: m.statut_reponse,
        tri_etat: m.tri_etat,
        tri_message: m.tri_message,
        brouillons: super::reponses::brouillons_du_mail(&etat, &acces, id).await?,
    }))
}

/// CSP du corps HTML : aucun script, aucun formulaire, aucune requête. Les images intégrées
/// (`cid:`, devenues `data:`) s'affichent ; les images et polices distantes sont bloquées par
/// défaut (pixel espion : l'expéditeur saurait que le mail est ouvert, C23).
pub const CSP_HTML: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:; form-action 'none'; frame-ancestors 'self'; sandbox allow-same-origin allow-popups allow-popups-to-escape-sandbox";
/// CSP du corps HTML quand l'utilisateur affiche les images distantes (`?images=1`).
pub const CSP_HTML_IMAGES: &str = "default-src 'none'; img-src data: https: http:; style-src 'unsafe-inline'; font-src data: https:; form-action 'none'; frame-ancestors 'self'; sandbox allow-same-origin allow-popups allow-popups-to-escape-sandbox";

#[derive(Deserialize)]
pub struct OptionsHtml {
    /// `1` : images distantes autorisées (« Afficher » sous le bandeau de la fiche).
    #[serde(default)]
    images: Option<u8>,
}

/// `GET /api/mails/{id}/html[?images=1]` : corps HTML d'origine du mail, pour l'`iframe` de
/// la fiche ; images distantes bloquées sauf `images=1`.
pub async fn html(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Query(o): Query<OptionsHtml>,
) -> Resultat<axum::response::Response> {
    use axum::http::header;
    use axum::response::IntoResponse;
    if !mail_visible(&etat, &acces, id).await? {
        return Err(ErreurApi::Absent);
    }
    let rel = sqlx::query_scalar!("select chemin_eml from mail where id = $1", id)
        .fetch_one(&etat.pool)
        .await?;
    let chemin = gmflow_core::stockage::chemin_absolu(&etat.config.fichiers, &rel);
    let page = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        let brut = std::fs::read(&chemin)?;
        Ok(gmflow_core::eml::corps_html(&brut)?)
    })
    .await
    .map_err(|e| ErreurApi::Interne(e.into()))??
    .ok_or(ErreurApi::Absent)?;
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                if o.images == Some(1) {
                    CSP_HTML_IMAGES
                } else {
                    CSP_HTML
                },
            ),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CACHE_CONTROL, "private, no-store"),
            // `<link rel=dns-prefetch>` n'est pas couvert par la CSP : l'expéditeur verrait
            // la résolution de son nom de domaine (C23).
            (header::X_DNS_PREFETCH_CONTROL, "off"),
        ],
        page,
    )
        .into_response())
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct HorsSociete {
    /// Société pour laquelle le mail ne compte pas ; absente : toutes les sociétés dont une
    /// boîte l'a reçu (« ne concerne aucune de nos sociétés »). Un responsable : la sienne.
    #[serde(default)]
    societe_id: Option<i64>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ResultatHorsSociete {
    societes: Vec<i64>,
    /// Documents écartés (masquer) ou rendus (annuler).
    documents: usize,
}

/// Sociétés visées : celle du responsable, celle demandée, ou toutes celles des boîtes du mail.
async fn societes_visees(
    etat: &Etat,
    acces: &Acces,
    mail_id: i64,
    demandee: Option<i64>,
) -> Resultat<Vec<i64>> {
    let toutes = sqlx::query_scalar!(
        r#"select distinct b.societe_id as "id!" from mail_boite mb join boite_mail b on b.id = mb.boite_id
           where mb.mail_id = $1"#,
        mail_id
    )
    .fetch_all(&etat.pool)
    .await?;
    let v: Vec<i64> = match (acces.societe_filtre(), demandee) {
        (Some(s), _) => vec![s],
        (None, Some(s)) => vec![s],
        (None, None) => toutes.clone(),
    };
    if v.is_empty() || v.iter().any(|s| !toutes.contains(s)) {
        return Err(ErreurApi::Absent);
    }
    Ok(v)
}

/// `POST /api/mails/{id}/hors-societe` : « Ce mail ne concerne pas cette société ». Il
/// disparaît de ses listes ; ses pièces lues ou illisibles qui ne sont pas parties (rangées
/// dans cette société ou dans aucune) sont écartées : jamais envoyées à Dext ou Yooz.
pub async fn masquer(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(h): Json<HorsSociete>,
) -> Resultat<Json<ResultatHorsSociete>> {
    if !mail_visible(&etat, &acces, id).await? {
        return Err(ErreurApi::Absent);
    }
    let societes = societes_visees(&etat, &acces, id, h.societe_id).await?;
    let mut tx = etat.pool.begin().await?;
    let docs = sqlx::query!(
        "select id, etat, statut_depot from document
         where mail_id = $1 and (societe_id is null or societe_id = any($2))
           and etat in ('lu', 'erreur')
           and coalesce(statut_depot, '') not in ('en_envoi', 'depose')
         for update",
        id,
        &societes
    )
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<i64> = docs.iter().map(|d| d.id).collect();
    let avant = serde_json::Value::Array(
        docs.iter()
            .map(|d| json!({ "id": d.id, "etat": d.etat, "statut_depot": d.statut_depot }))
            .collect(),
    );
    sqlx::query!(
        "update document set etat = 'ignore', verifie_le = now(), verifie_par = $2,
            statut_depot = null, controles = '[]'
         where id = any($1)",
        &ids,
        acces.utilisateur_id
    )
    .execute(&mut *tx)
    .await?;
    for s in &societes {
        sqlx::query!(
            "insert into mail_hors_societe (mail_id, societe_id, par, documents)
             values ($1, $2, $3, $4)
             on conflict (mail_id, societe_id) do update set documents = mail_hors_societe.documents || $4",
            id,
            s,
            acces.utilisateur_id,
            avant
        )
        .execute(&mut *tx)
        .await?;
    }
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "mail_hors_societe",
        "mail",
        Some(id.to_string()),
        json!({ "societes": societes, "documents": ids }),
    )
    .await?;
    tx.commit().await?;
    for d in &ids {
        gmflow_core::rapprochement::recalculer(&etat.pool, *d)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    Ok(Json(ResultatHorsSociete {
        societes,
        documents: ids.len(),
    }))
}

/// `DELETE /api/mails/{id}/hors-societe` (même corps) : « Annuler ». Le mail revient dans les
/// listes, ses documents écartés à ce moment reprennent leur état et repassent les contrôles.
pub async fn demasquer(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(h): Json<HorsSociete>,
) -> Resultat<Json<ResultatHorsSociete>> {
    let societes = societes_visees(&etat, &acces, id, h.societe_id).await?;
    let mut tx = etat.pool.begin().await?;
    let lignes = sqlx::query_scalar!(
        "delete from mail_hors_societe where mail_id = $1 and societe_id = any($2) returning documents",
        id,
        &societes
    )
    .fetch_all(&mut *tx)
    .await?;
    if lignes.is_empty() {
        return Err(ErreurApi::Absent);
    }
    let mut rendus = Vec::new();
    for l in lignes {
        for d in l.as_array().into_iter().flatten() {
            let (Some(doc), Some(e)) = (d["id"].as_i64(), d["etat"].as_str()) else {
                continue;
            };
            if rendus.contains(&doc) {
                continue;
            }
            let n = sqlx::query!(
                "update document set etat = $2, statut_depot = $3, verifie_le = null, verifie_par = null
                 where id = $1 and etat = 'ignore'",
                doc,
                e,
                d["statut_depot"].as_str()
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if n > 0 {
                rendus.push(doc);
            }
        }
    }
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "mail_hors_societe_annule",
        "mail",
        Some(id.to_string()),
        json!({ "societes": societes, "documents": rendus }),
    )
    .await?;
    tx.commit().await?;
    for d in &rendus {
        gmflow_core::depot::evaluer_et_deposer(&etat.pool, *d)
            .await
            .map_err(ErreurApi::Interne)?;
        gmflow_core::rapprochement::recalculer(&etat.pool, *d)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    Ok(Json(ResultatHorsSociete {
        societes,
        documents: rendus.len(),
    }))
}
