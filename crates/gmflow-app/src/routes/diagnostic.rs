//! API de diagnostic en lecture seule (`/api/diagnostic/...`, chantier « fiabilité ») : ce que
//! l'application sait d'une pièce (lu, corrigé, lié, exporté), pour comprendre une erreur de
//! lecture, de fournisseur, de lien ou de trame sans capture d'écran, et pour copier de vraies
//! pièces dans le corpus de rejeu.
//!
//! Accès : une clé créée par un administrateur (Réglages > Avancé), envoyée en
//! `Authorization: Bearer …`. La clé est montrée une seule fois, gardée sous forme d'empreinte,
//! valable `DUREE_JOURS` jours et révocable. Sans clé valable : 401. Chaque appel est noté
//! (`diagnostic_appel`).
//!
//! Limites, voulues : que des `GET` ; ni le courrier ni les réponses, seulement les pièces et
//! les fournisseurs ; aucun secret (mots de passe des boîtes, clés, jetons ne sont dans aucune
//! des tables lues) ; les IBAN sont masqués dans tout ce qui est rendu en JSON (le fichier
//! d'origine, lui, est rendu tel quel).

use std::time::Instant;

use axum::Json;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use gmflow_core::journal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::acces::{Acces, AccesAdmin, Role};
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;
use crate::freinage::AdresseClient;

/// Durée de vie d'une clé.
pub const DUREE_JOURS: i64 = 30;
/// Préfixe des clés, pour les reconnaître (et les repérer dans un dépôt par erreur).
const PREFIXE: &str = "gmd_";
/// Mauvaises clés tolérées par adresse avant de faire attendre.
const ESSAIS_LIBRES: u32 = 10;

fn empreinte(cle: &str) -> Vec<u8> {
    Sha256::digest(cle.as_bytes()).to_vec()
}

/// Accès par une clé de diagnostic valable : lecture de toutes les sociétés, au nom de
/// l'administrateur qui a créé la clé.
pub struct AccesDiagnostic(pub Acces);

impl FromRequestParts<Etat> for AccesDiagnostic {
    type Rejection = ErreurApi;

    async fn from_request_parts(parts: &mut Parts, etat: &Etat) -> Result<Self, Self::Rejection> {
        let AdresseClient(adresse) = AdresseClient::from_request_parts(parts, etat)
            .await
            .unwrap_or_else(|e| match e {});
        let frein = format!("diagnostic:{}", crate::freinage::cle_reseau(&adresse));
        if etat.freinage.attente(&[&frein], Instant::now()).is_some() {
            return Err(ErreurApi::TropDEssais);
        }
        let donnee = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|c| c.starts_with(PREFIXE));
        let Some(donnee) = donnee else {
            return Err(ErreurApi::NonConnecte);
        };
        // L'empreinte d'un aléa de 256 bits : la chercher par égalité ne dit rien de la clé.
        let cle = sqlx::query!(
            r#"select c.id, u.id as utilisateur_id, u.identifiant
               from cle_diagnostic c join utilisateur u on u.id = c.cree_par
               where c.empreinte = $1 and c.revoquee_le is null and c.expire_le > now()
                 and u.actif and u.role = 'admin'"#,
            empreinte(donnee)
        )
        .fetch_optional(&etat.pool)
        .await?;
        let Some(cle) = cle else {
            etat.freinage.echec(&frein, ESSAIS_LIBRES, Instant::now());
            return Err(ErreurApi::NonConnecte);
        };
        let mut tx = etat.pool.begin().await?;
        sqlx::query!(
            "update cle_diagnostic set dernier_usage = now(), appels = appels + 1 where id = $1",
            cle.id
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query!(
            "insert into diagnostic_appel (cle_id, chemin, adresse) values ($1, $2, $3)",
            cle.id,
            parts.uri.path(),
            adresse
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AccesDiagnostic(Acces {
            utilisateur_id: cle.utilisateur_id,
            identifiant: cle.identifiant,
            role: Role::Admin,
            societe_id: None,
        }))
    }
}

/// Masque les IBAN dans toutes les chaînes d'une valeur JSON (texte extrait, réponse de
/// Claude, journal…) ; une clé nommée `iban` est masquée entière.
fn masquer(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let std::borrow::Cow::Owned(m) = gmflow_core::iban::masquer_dans(s) {
                *s = m;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(masquer),
        Value::Object(o) => {
            for (cle, x) in o.iter_mut() {
                match x {
                    Value::String(s) if cle == "iban" => *s = gmflow_core::iban::masque(s),
                    _ => masquer(x),
                }
            }
        }
        _ => {}
    }
}

fn rendre(mut v: Value) -> Response {
    masquer(&mut v);
    ([(header::CACHE_CONTROL, "private, no-store")], Json(v)).into_response()
}

/// `GET /api/diagnostic/resume` : vue d'ensemble (pièces par état, liens par méthode, pièces
/// signalées, et par fournisseur : pièces lues, validées, corrigées, avec un message).
pub async fn resume(_a: AccesDiagnostic, State(etat): State<Etat>) -> Resultat<Response> {
    let v: Value = sqlx::query_scalar(
        r#"select jsonb_build_object(
             'pieces', (select coalesce(jsonb_agg(x), '[]'::jsonb) from (
                 select type, etat, statut_depot, voie, count(*) as n from document
                 group by 1, 2, 3, 4 order by n desc) x),
             'liens', (select coalesce(jsonb_agg(x), '[]'::jsonb) from (
                 select methode, rejete, count(*) as n from rapprochement
                 group by 1, 2 order by n desc) x),
             'pieces_signalees', (select count(distinct document_id) from note_interne
                                  where signalement),
             'fournisseurs', (select coalesce(jsonb_agg(x), '[]'::jsonb) from (
                 select f.id, f.nom, f.statut, f.code_gestion, f.groupe_id,
                        count(*) as pieces,
                        count(*) filter (where d.verifie_le is not null) as validees,
                        count(*) filter (where coalesce(d.corrections, '{}'::jsonb) <> '{}'::jsonb)
                          as entete_corrige,
                        count(*) filter (where exists (
                            select 1 from ligne_document l
                            where l.document_id = d.id and l.corrigee_le is not null))
                          as lignes_corrigees,
                        count(*) filter (where d.message is not null) as avec_message,
                        count(*) filter (where d.statut_depot = 'a_verifier') as a_verifier
                 from document d join fournisseur f on f.id = d.fournisseur_id
                 where d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl')
                 group by f.id order by pieces desc, f.id limit 300) x),
             'sans_fournisseur', (select count(*) from document
                                  where etat = 'lu' and fournisseur_id is null
                                    and type in ('facture', 'avoir', 'bl')))"#,
    )
    .fetch_one(&etat.pool)
    .await?;
    Ok(rendre(json!({
        "version": gmflow_core::version::texte(),
        "resume": v,
    })))
}

#[derive(Deserialize)]
pub struct FiltrePieces {
    fournisseur: Option<i64>,
    r#type: Option<String>,
    etat: Option<String>,
    /// `true` : en-tête ou lignes corrigés à la main.
    corrigee: Option<bool>,
    /// `true` : au moins une note « Signaler un problème ».
    signalee: Option<bool>,
    /// `true` : validée par un humain (sert d'attendu au corpus).
    validee: Option<bool>,
    /// Morceau du numéro de la pièce.
    numero: Option<String>,
    /// Pagination : pièces d'id strictement inférieur (la liste va de la plus récente à la
    /// plus ancienne).
    avant: Option<i64>,
    limite: Option<i64>,
}

/// `GET /api/diagnostic/pieces` : liste filtrable, de la plus récente à la plus ancienne.
pub async fn pieces(
    _a: AccesDiagnostic,
    State(etat): State<Etat>,
    Query(f): Query<FiltrePieces>,
) -> Resultat<Response> {
    let limite = f.limite.unwrap_or(50).clamp(1, 200);
    let v: Value = sqlx::query_scalar(
        r#"select coalesce(jsonb_agg(x order by x.id desc), '[]'::jsonb) from (
             select d.id, d.type, d.etat, d.voie, d.statut_depot, d.numero, d.date_document,
                    d.fournisseur_id, coalesce(fo.nom, d.fournisseur_nom) as fournisseur,
                    d.societe_id, d.montant_ht, d.montant_ttc, d.message, d.lu_le,
                    d.verifie_le, d.modele, d.detail_de,
                    (select count(*) from ligne_document l where l.document_id = d.id) as lignes,
                    (select count(*) from ligne_document l
                     where l.document_id = d.id and l.corrigee_le is not null) as lignes_corrigees,
                    (select coalesce(jsonb_agg(k), '[]'::jsonb)
                     from jsonb_object_keys(coalesce(d.corrections, '{}'::jsonb)) k)
                      as champs_corriges,
                    exists (select 1 from note_interne n
                            where n.document_id = d.id and n.signalement) as signalee
             from document d left join fournisseur fo on fo.id = d.fournisseur_id
             where ($1::bigint is null or d.fournisseur_id = $1
                    or fo.groupe_id = $1)
               and ($2::text is null or d.type = $2)
               and ($3::text is null or d.etat = $3)
               and ($4::boolean is null or $4 = (
                     coalesce(d.corrections, '{}'::jsonb) <> '{}'::jsonb
                     or exists (select 1 from ligne_document l
                                where l.document_id = d.id and l.corrigee_le is not null)))
               and ($5::boolean is null or $5 = exists (
                     select 1 from note_interne n
                     where n.document_id = d.id and n.signalement))
               and ($6::boolean is null or $6 = (d.verifie_le is not null))
               and ($7::text is null or d.numero ilike '%' || $7 || '%')
               and ($8::bigint is null or d.id < $8)
             order by d.id desc limit $9) x"#,
    )
    .bind(f.fournisseur)
    .bind(f.r#type)
    .bind(f.etat)
    .bind(f.corrigee)
    .bind(f.signalee)
    .bind(f.validee)
    .bind(f.numero.map(|n| n.replace(['%', '_'], "")))
    .bind(f.avant)
    .bind(limite)
    .fetch_one(&etat.pool)
    .await?;
    Ok(rendre(json!({ "pieces": v, "limite": limite })))
}

/// `GET /api/diagnostic/pieces/{id}` : tout ce que l'application sait de la pièce.
pub async fn piece(
    _a: AccesDiagnostic,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let v: Option<Value> = sqlx::query_scalar(
        r#"select jsonb_build_object(
             -- En-tête : valeurs retenues, valeurs lues d'origine (`corrections.avant`),
             -- confiance, contrôles, message, réponse brute de Claude, texte extrait.
             'document', to_jsonb(d) - 'sha256' || jsonb_build_object('sha256', encode(d.sha256, 'hex')),
             'mail', (select jsonb_build_object(
                         'id', m.id, 'expediteur', m.expediteur, 'objet', m.objet,
                         'date_mail', m.date_mail, 'recu_le', m.recu_le,
                         'boites', (select coalesce(jsonb_agg(jsonb_build_object(
                                        'boite', b.libelle, 'societe_id', b.societe_id,
                                        'portail', b.portail)), '[]'::jsonb)
                                    from mail_boite mb join boite_mail b on b.id = mb.boite_id
                                    where mb.mail_id = m.id))
                      from mail m where m.id = d.mail_id),
             'fichier', (select jsonb_build_object(
                            'piece_jointe_id', p.id, 'nom', p.nom, 'type_mime', p.type_mime,
                            'taille', p.taille, 'page_debut', p.page_debut,
                            'page_fin', p.page_fin, 'decoupe_de', p.source_id)
                         from piece_jointe p where p.id = d.piece_jointe_id),
             'societe', (select jsonb_build_object('id', s.id, 'raison_sociale', s.raison_sociale)
                         from societe s where s.id = d.societe_id),
             'fournisseur', (select to_jsonb(f) - 'notes' - 'colonnes_tableur'
                             from fournisseur f where f.id = d.fournisseur_id),
             'lignes', (select coalesce(jsonb_agg(to_jsonb(l) order by l.rang), '[]'::jsonb)
                        from ligne_document l where l.document_id = d.id),
             'liens', (select coalesce(jsonb_agg(jsonb_build_object(
                           'id', r.id, 'methode', r.methode, 'rejete', r.rejete,
                           'ecart_montant', r.ecart_montant, 'ecarts', r.ecarts,
                           'eco_bl', r.eco_bl, 'cree_le', r.cree_le, 'manuel', r.auteur_id is not null,
                           'facture', jsonb_build_object('id', fa.id, 'numero', fa.numero,
                               'montant_ht', fa.montant_ht, 'date', fa.date_document,
                               'numeros_bl', fa.numeros_bl, 'commande', fa.numero_commande),
                           'bl', jsonb_build_object('id', bl.id, 'numero', bl.numero,
                               'montant_ht', bl.montant_ht, 'date', bl.date_document,
                               'commande', bl.numero_commande)) order by r.id), '[]'::jsonb)
                       from rapprochement r
                       join document fa on fa.id = r.facture_id
                       join document bl on bl.id = r.bl_id
                       where r.facture_id = d.id or r.bl_id = d.id),
             -- Autres pièces du même fournisseur (ou de son groupe) et de l'autre sorte, non
             -- liées à celle-ci : de quoi voir pourquoi un lien attendu ne s'est pas fait.
             'candidats', (select coalesce(jsonb_agg(c), '[]'::jsonb) from (
                 select o.id, o.type, o.numero, o.date_document, o.montant_ht, o.societe_id,
                        o.numero_commande, o.numeros_bl, o.etat, o.fournisseur_id
                 from document o left join fournisseur fo on fo.id = o.fournisseur_id
                 left join fournisseur fd on fd.id = d.fournisseur_id
                 where o.id <> d.id and o.etat = 'lu' and d.type in ('facture', 'avoir', 'bl')
                   and ((d.type = 'bl') <> (o.type = 'bl')) and o.type in ('facture', 'avoir', 'bl')
                   and coalesce(fo.groupe_id, fo.id) = coalesce(fd.groupe_id, fd.id)
                   and not exists (select 1 from rapprochement r where not r.rejete
                                   and ((r.facture_id = d.id and r.bl_id = o.id)
                                     or (r.bl_id = d.id and r.facture_id = o.id)))
                 order by abs(coalesce(o.date_document, current_date)
                              - coalesce(d.date_document, current_date)), o.id desc
                 limit 30) c),
             'doubles', (select coalesce(jsonb_agg(jsonb_build_object(
                             'id', o.id, 'etat', o.etat, 'statut_depot', o.statut_depot,
                             'montant_ttc', o.montant_ttc, 'date', o.date_document)), '[]'::jsonb)
                         from document o
                         where o.id <> d.id and o.fournisseur_id = d.fournisseur_id
                           and o.type = d.type and o.numero = d.numero and d.numero is not null),
             'notes', (select coalesce(jsonb_agg(jsonb_build_object(
                           'texte', n.texte, 'auteur', n.auteur_nom, 'cree_le', n.cree_le,
                           'signalement', n.signalement) order by n.cree_le), '[]'::jsonb)
                       from note_interne n where n.document_id = d.id),
             'appels_claude', (select coalesce(jsonb_agg(to_jsonb(a) order by a.quand), '[]'::jsonb)
                               from appel_claude a where a.document_id = d.id),
             'tranches', (select coalesce(jsonb_agg(to_jsonb(t) order by t.rang), '[]'::jsonb)
                          from lecture_tranche t where t.document_id = d.id),
             'envois', (select coalesce(jsonb_agg(to_jsonb(e)), '[]'::jsonb)
                        from envoi_depot e where e.document_id = d.id),
             'journal', (select coalesce(jsonb_agg(x order by x.quand), '[]'::jsonb) from (
                 select j.quand, j.action, j.details, u.identifiant as auteur
                 from journal j left join utilisateur u on u.id = j.auteur_id
                 where j.objet_type = 'document' and j.objet_id = d.id::text
                 order by j.quand desc limit 200) x))
           from document d where d.id = $1"#,
    )
    .bind(id)
    .fetch_optional(&etat.pool)
    .await?;
    Ok(rendre(v.ok_or(ErreurApi::Absent)?))
}

/// `GET /api/diagnostic/pieces/{id}/fichier` : le fichier d'origine (PDF, tableur, XML), tel
/// qu'il a été reçu ; pour un PDF découpé, les pages de cette pièce.
pub async fn fichier(
    AccesDiagnostic(acces): AccesDiagnostic,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let piece: Option<i64> =
        sqlx::query_scalar("select piece_jointe_id from document where id = $1")
            .bind(id)
            .fetch_optional(&etat.pool)
            .await?;
    let (p, octets) =
        super::fichiers::charger(&etat, &acces, piece.ok_or(ErreurApi::Absent)?).await?;
    let type_mime = if p.type_mime.is_ascii() && !p.type_mime.is_empty() && p.type_mime.len() < 100
    {
        p.type_mime
    } else {
        "application/octet-stream".into()
    };
    Ok((
        [
            (header::CONTENT_TYPE, type_mime),
            (
                header::CONTENT_DISPOSITION,
                super::fichiers::disposition(&p.nom),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (
                header::CONTENT_SECURITY_POLICY,
                super::fichiers::CSP_TELECHARGEMENT.to_string(),
            ),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        octets,
    )
        .into_response())
}

/// `GET /api/diagnostic/pieces/{id}/export` : état de l'export Phénix (recherche au magasin,
/// alertes de la matrice et de la trame).
pub async fn export(
    AccesDiagnostic(acces): AccesDiagnostic,
    etat: State<Etat>,
    id: Path<i64>,
) -> Resultat<Response> {
    let Json(e) = super::export_phenix::etat(acces, etat, id).await?;
    Ok(rendre(
        serde_json::to_value(e).map_err(|e| ErreurApi::Interne(e.into()))?,
    ))
}

/// `GET /api/diagnostic/pieces/{id}/export/matrice` : le fichier xlsx, comme le bouton.
pub async fn export_matrice(
    AccesDiagnostic(acces): AccesDiagnostic,
    etat: State<Etat>,
    id: Path<i64>,
) -> Resultat<Response> {
    super::export_phenix::matrice(acces, etat, id).await
}

/// `GET /api/diagnostic/pieces/{id}/export/trame` : le fichier xlsx, comme le bouton.
pub async fn export_trame(
    AccesDiagnostic(acces): AccesDiagnostic,
    etat: State<Etat>,
    id: Path<i64>,
) -> Resultat<Response> {
    // Lecture de diagnostic : la trame est rendue telle quelle, écart grave ou non.
    let confirme = super::export_phenix::ConfirmeTrame { confirme: true };
    super::export_phenix::trame(acces, etat, id, axum::extract::Query(confirme)).await
}

/// `GET /api/diagnostic/fournisseurs` : les fiches actives, leurs noms, domaines, codes du
/// magasin et nombre de pièces, plus les paires de fiches qui se ressemblent.
pub async fn fournisseurs(_a: AccesDiagnostic, State(etat): State<Etat>) -> Resultat<Response> {
    let v: Value = sqlx::query_scalar(
        r#"select coalesce(jsonb_agg(x order by x.id), '[]'::jsonb) from (
             select f.id, f.nom, f.statut, f.siret, f.tva, f.domaines, f.noms_documents,
                    f.code_gestion, f.groupe_id, f.prefixes_codes, f.factures_excel,
                    f.societe_defaut_id, f.cree_le,
                    (select count(*) from document d where d.fournisseur_id = f.id) as pieces
             from fournisseur f where f.fusionne_dans is null) x"#,
    )
    .fetch_one(&etat.pool)
    .await?;
    let doublons = gmflow_core::fournisseurs::doublons_probables(&etat.pool).await?;
    Ok(rendre(json!({
        "fournisseurs": v,
        "doublons_probables": doublons,
    })))
}

/// `GET /api/diagnostic/fournisseurs/{id}` : la fiche, ses marques, les fiches fusionnées
/// dedans, la ligne du magasin pour son code, et comment ses dernières pièces lui ont été
/// rattachées (journal `rattachement_fournisseur`).
pub async fn fournisseur(
    _a: AccesDiagnostic,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Response> {
    let v: Option<Value> = sqlx::query_scalar(
        r#"select jsonb_build_object(
             'fiche', to_jsonb(f),
             'groupe', (select jsonb_build_object('id', g.id, 'nom', g.nom,
                                                  'code_gestion', g.code_gestion)
                        from fournisseur g where g.id = f.groupe_id),
             'marques', (select coalesce(jsonb_agg(jsonb_build_object(
                             'id', m.id, 'nom', m.nom, 'statut', m.statut,
                             'code_gestion', m.code_gestion, 'noms_documents', m.noms_documents,
                             'prefixes_codes', m.prefixes_codes) order by m.nom), '[]'::jsonb)
                         from fournisseur m where m.groupe_id = f.id and m.fusionne_dans is null),
             'fusionnees', (select coalesce(jsonb_agg(jsonb_build_object(
                                'id', x.id, 'nom', x.nom, 'siret', x.siret,
                                'domaines', x.domaines)), '[]'::jsonb)
                            from fournisseur x where x.fusionne_dans = f.id),
             'magasin', (select to_jsonb(fm) from fournisseur_magasin fm
                         where upper(fm.code) = upper(f.code_gestion)),
             'pieces', (select coalesce(jsonb_agg(x), '[]'::jsonb) from (
                 select type, etat, count(*) as n from document
                 where fournisseur_id = f.id group by 1, 2 order by n desc) x),
             'rattachements', (select coalesce(jsonb_agg(x), '[]'::jsonb) from (
                 select j.quand, j.objet_id as document_id, j.details->>'par' as par
                 from journal j
                 where j.action = 'rattachement_fournisseur'
                   and j.details->>'fournisseur_id' = f.id::text
                 order by j.quand desc limit 100) x))
           from fournisseur f where f.id = $1"#,
    )
    .bind(id)
    .fetch_optional(&etat.pool)
    .await?;
    Ok(rendre(v.ok_or(ErreurApi::Absent)?))
}

// ---------------------------------------------------------------------------------------------
// Gestion des clés (administrateur, session) : Réglages > Avancé.

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct CleDiagnostic {
    id: i64,
    /// Quatre derniers caractères de la clé.
    fin: String,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    cree_le: OffsetDateTime,
    cree_par: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    expire_le: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    revoquee_le: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    dernier_usage: Option<OffsetDateTime>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    appels: i64,
    /// Ni révoquée ni expirée.
    valable: bool,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AppelDiagnostic {
    #[serde(with = "time::serde::rfc3339")]
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    quand: OffsetDateTime,
    chemin: String,
    adresse: String,
    /// Fin de la clé utilisée.
    cle: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct EtatDiagnostic {
    cles: Vec<CleDiagnostic>,
    /// Les 30 derniers appels.
    appels: Vec<AppelDiagnostic>,
    /// Durée de vie d'une nouvelle clé, en jours.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    duree_jours: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NouvelleCle {
    /// La clé en clair : montrée cette seule fois.
    cle: String,
    etat: EtatDiagnostic,
}

async fn etat_des_cles(etat: &Etat) -> Resultat<EtatDiagnostic> {
    let cles = sqlx::query_as!(
        CleDiagnostic,
        r#"select c.id, c.fin, c.cree_le, u.identifiant as "cree_par?", c.expire_le,
                  c.revoquee_le, c.dernier_usage, c.appels,
                  (c.revoquee_le is null and c.expire_le > now()) as "valable!"
           from cle_diagnostic c left join utilisateur u on u.id = c.cree_par
           order by c.id desc limit 20"#
    )
    .fetch_all(&etat.pool)
    .await?;
    let appels = sqlx::query_as!(
        AppelDiagnostic,
        r#"select a.quand, a.chemin, a.adresse, c.fin as cle
           from diagnostic_appel a join cle_diagnostic c on c.id = a.cle_id
           order by a.id desc limit 30"#
    )
    .fetch_all(&etat.pool)
    .await?;
    Ok(EtatDiagnostic {
        cles,
        appels,
        duree_jours: DUREE_JOURS,
    })
}

/// `GET /api/admin/diagnostic` : les clés et les derniers appels.
pub async fn lister_cles(
    _a: AccesAdmin,
    State(etat): State<Etat>,
) -> Resultat<Json<EtatDiagnostic>> {
    Ok(Json(etat_des_cles(&etat).await?))
}

/// `POST /api/admin/diagnostic/cles` : crée une clé valable `DUREE_JOURS` jours et la rend en
/// clair, une seule fois.
pub async fn creer_cle(
    AccesAdmin(acces): AccesAdmin,
    State(etat): State<Etat>,
) -> Resultat<(StatusCode, Json<NouvelleCle>)> {
    let cle = format!("{PREFIXE}{}", hex::encode(rand::random::<[u8; 32]>()));
    let fin = cle[cle.len() - 4..].to_string();
    let mut tx = etat.pool.begin().await?;
    let id = sqlx::query_scalar!(
        "insert into cle_diagnostic (empreinte, fin, cree_par, expire_le)
         values ($1, $2, $3, now() + make_interval(days => $4)) returning id",
        empreinte(&cle),
        fin,
        acces.utilisateur_id,
        DUREE_JOURS as i32
    )
    .fetch_one(&mut *tx)
    .await?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "cle_diagnostic_creee",
        "cle_diagnostic",
        Some(id.to_string()),
        json!({ "fin": fin, "jours": DUREE_JOURS }),
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(NouvelleCle {
            cle,
            etat: etat_des_cles(&etat).await?,
        }),
    ))
}

/// `DELETE /api/admin/diagnostic/cles/{id}` : révoque la clé, tout de suite.
pub async fn revoquer_cle(
    AccesAdmin(acces): AccesAdmin,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<EtatDiagnostic>> {
    let mut tx = etat.pool.begin().await?;
    let fin = sqlx::query_scalar!(
        "update cle_diagnostic set revoquee_le = now()
         where id = $1 and revoquee_le is null returning fin",
        id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ErreurApi::Absent)?;
    journal::ecrire(
        &mut *tx,
        Some(acces.utilisateur_id),
        "cle_diagnostic_revoquee",
        "cle_diagnostic",
        Some(id.to_string()),
        json!({ "fin": fin }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(etat_des_cles(&etat).await?))
}
