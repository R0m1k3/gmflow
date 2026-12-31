//! Rapprochement des BL et des factures : vue par fournisseur et par période (BL sans
//! facture, factures sans BL, écarts), détail d'un document (lignes, liens, candidats), liens
//! manuels et « pas de correspondance attendue ». Un responsable ne voit et ne modifie que sa
//! structure.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use gmflow_core::controles::SEUIL_ECART;
use gmflow_core::montant::Decimal;
use gmflow_core::rapprochement::{self as rap, ErreurLien};
use gmflow_core::{file, journal};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::documents::{controler_modifiable, controler_visible};
use super::mails::date;
use crate::acces::{Acces, AccesAdmin};
use crate::erreur::{ErreurApi, Resultat};
use crate::etat::Etat;
#[cfg(feature = "ts")]
use gmflow_core::vocabulaire as v;

time::serde::format_description!(date_iso, Date, "[year]-[month]-[day]");

/// Documents examinés au plus par la vue (les plus récents).
const DOCUMENTS_MAX: i64 = 5000;
/// Éléments rendus au plus par liste.
const LISTE_MAX: usize = 300;

#[derive(Deserialize, Default)]
pub struct Filtres {
    pub(crate) societe: Option<i64>,
    pub(crate) fournisseur: Option<i64>,
    pub(crate) du: Option<String>,
    pub(crate) au: Option<String>,
}

#[derive(Serialize, Clone, sqlx::FromRow)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DocRap {
    id: i64,
    #[cfg_attr(feature = "ts", ts(as = "v::TypeDocument"))]
    r#type: String,
    numero: Option<String>,
    #[serde(with = "date_iso::option")]
    #[cfg_attr(feature = "ts", ts(type = "string | null"))]
    date_document: Option<time::Date>,
    numero_commande: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ht: Option<Decimal>,
    /// Remise HT déduite sur la facture : explique l'écart avec les BL.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    remise_ht: Option<Decimal>,
    /// Éco-participation, port… compris dans le HT de la facture, jamais sur un BL.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    annexes_ht: Option<Decimal>,
    fournisseur_id: Option<i64>,
    fournisseur: Option<String>,
    societe: Option<String>,
    nom_fichier: String,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BlLie {
    lien_id: i64,
    #[cfg_attr(feature = "ts", ts(as = "v::MethodeRapprochement"))]
    methode: String,
    #[serde(flatten)]
    bl: DocRap,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Rapproche {
    facture: DocRap,
    bls: Vec<BlLie>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    ecart_montant: Option<Decimal>,
    /// Éco-participations déjà comprises dans le montant des BL (HT calculé depuis les lignes).
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    eco_bl: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "Vec<gmflow_core::rapprochement::EcartLigne>"))]
    ecarts: Value,
}

#[derive(Serialize, Default)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ResumeFournisseur {
    fournisseur_id: Option<i64>,
    fournisseur: Option<String>,
    bls: i64,
    factures: i64,
    bl_sans_facture: i64,
    factures_sans_bl: i64,
    factures_avec_ecart: i64,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct VueRapprochement {
    pub(crate) resume: Vec<ResumeFournisseur>,
    pub(crate) bl_sans_facture: Vec<DocRap>,
    pub(crate) factures_sans_bl: Vec<DocRap>,
    pub(crate) avec_ecart: Vec<Rapproche>,
    pub(crate) sans_ecart: Vec<Rapproche>,
    /// Plus de `DOCUMENTS_MAX` documents : seuls les plus récents sont examinés.
    pub(crate) tronque: bool,
    /// BL lus avant le lot 4, sans lignes (à relire pour comparer les quantités).
    pub(crate) bl_sans_lignes: i64,
}

struct Lien {
    id: i64,
    facture_id: i64,
    bl_id: i64,
    methode: String,
    ecart_montant: Option<Decimal>,
    eco_bl: Option<Decimal>,
    ecarts: Value,
}

fn avec_ecart(ecart: Option<Decimal>, eco_bl: Option<Decimal>, ecarts: &Value, f: &DocRap) -> bool {
    ecart.is_some_and(|e| {
        e.abs() > SEUIL_ECART && !rap::ecart_explique(e, f.remise_ht, f.annexes_ht, eco_bl)
    }) || ecarts.as_array().is_some_and(|a| !a.is_empty())
}

/// Vue d'ensemble du rapprochement sur une période.
pub async fn vue(
    acces: Acces,
    State(etat): State<Etat>,
    Query(f): Query<Filtres>,
) -> Resultat<Json<VueRapprochement>> {
    let (du, au) = (date(&f.du)?, date(&f.au)?);
    let docs = sqlx::query_as!(
        DocRap,
        r#"select d.id, d.type as "type!", d.numero, d.date_document, d.numero_commande,
                  d.montant_ht,
                  d.remise_ht, d.annexes_ht,
                  d.fournisseur_id, fo.nom as "fournisseur?",
                  s.raison_sociale as "societe?", p.nom as nom_fichier
           from document d
           join mail m on m.id = d.mail_id
           join piece_jointe p on p.id = d.piece_jointe_id
           left join fournisseur fo on fo.id = d.fournisseur_id
           left join societe s on s.id = d.societe_id
           where d.etat = 'lu' and d.type in ('facture', 'bl') and not d.rapprochement_ignore
             and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = m.id and ($1::bigint is null or b.societe_id = $1))
             and ($1::bigint is null or d.societe_id is null or d.societe_id = $1)
             and ($2::bigint is null or d.societe_id = $2
                  or (d.societe_id is null
                      and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                                  where mb.mail_id = m.id and b.societe_id = $2)))
             and ($3::bigint is null or d.fournisseur_id = $3)
             and ($4::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) >= $4)
             and ($5::date is null or coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) <= $5)
           order by coalesce(d.date_document, (m.date_mail at time zone 'Europe/Paris')::date) desc, d.id desc
           limit $6"#,
        acces.societe_filtre(),
        f.societe,
        f.fournisseur,
        du,
        au,
        DOCUMENTS_MAX + 1
    )
    .fetch_all(&etat.pool)
    .await?;
    let tronque = docs.len() as i64 > DOCUMENTS_MAX;
    let docs: Vec<DocRap> = docs.into_iter().take(DOCUMENTS_MAX as usize).collect();
    let ids: Vec<i64> = docs.iter().map(|d| d.id).collect();
    let liens: Vec<Lien> = sqlx::query_as!(
        Lien,
        "select id, facture_id, bl_id, methode, ecart_montant,
                eco_bl, ecarts
         from rapprochement where not rejete and (facture_id = any($1) or bl_id = any($1))
         order by facture_id, bl_id",
        &ids
    )
    .fetch_all(&etat.pool)
    .await?;
    let par_id: HashMap<i64, &DocRap> = docs.iter().map(|d| (d.id, d)).collect();
    let mut lies_bl: HashMap<i64, usize> = HashMap::new();
    let mut par_facture: BTreeMap<i64, Vec<&Lien>> = BTreeMap::new();
    for l in &liens {
        *lies_bl.entry(l.bl_id).or_default() += 1;
        par_facture.entry(l.facture_id).or_default().push(l);
    }
    // Résumé par fournisseur, dans l'ordre des noms.
    let mut resume: BTreeMap<(String, Option<i64>), ResumeFournisseur> = BTreeMap::new();
    let mut bl_sans_facture = Vec::new();
    let mut factures_sans_bl = Vec::new();
    let (mut avec, mut sans) = (Vec::new(), Vec::new());
    for d in &docs {
        let cle = (
            d.fournisseur.clone().unwrap_or_default().to_lowercase(),
            d.fournisseur_id,
        );
        let r = resume.entry(cle).or_insert_with(|| ResumeFournisseur {
            fournisseur_id: d.fournisseur_id,
            fournisseur: d.fournisseur.clone(),
            ..Default::default()
        });
        if d.r#type == "bl" {
            r.bls += 1;
            if !lies_bl.contains_key(&d.id) {
                r.bl_sans_facture += 1;
                bl_sans_facture.push(d.clone());
            }
            continue;
        }
        r.factures += 1;
        let Some(ls) = par_facture.get(&d.id) else {
            r.factures_sans_bl += 1;
            factures_sans_bl.push(d.clone());
            continue;
        };
        let (ecart, eco_bl, ecarts) = (ls[0].ecart_montant, ls[0].eco_bl, ls[0].ecarts.clone());
        let bls = ls
            .iter()
            .map(|l| BlLie {
                lien_id: l.id,
                methode: l.methode.clone(),
                // BL hors période ou hors filtre : rendu avec le minimum.
                bl: par_id
                    .get(&l.bl_id)
                    .map(|b| (*b).clone())
                    .unwrap_or(DocRap {
                        id: l.bl_id,
                        r#type: "bl".into(),
                        numero: None,
                        date_document: None,
                        numero_commande: None,
                        montant_ht: None,
                        remise_ht: None,
                        annexes_ht: None,
                        fournisseur_id: d.fournisseur_id,
                        fournisseur: d.fournisseur.clone(),
                        societe: None,
                        nom_fichier: String::new(),
                    }),
            })
            .collect();
        let element = Rapproche {
            facture: d.clone(),
            bls,
            ecart_montant: ecart,
            eco_bl,
            ecarts,
        };
        if avec_ecart(ecart, eco_bl, &element.ecarts, &element.facture) {
            r.factures_avec_ecart += 1;
            avec.push(element);
        } else {
            sans.push(element);
        }
    }
    let bl_sans_lignes = sqlx::query_scalar!(
        r#"select count(*) as "n!" from document d
           where d.type = 'bl' and d.etat = 'lu' and not d.lignes_lues
             and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = d.mail_id and ($1::bigint is null or b.societe_id = $1))
             and ($1::bigint is null or d.societe_id is null or d.societe_id = $1)
             and ($2::bigint is null or d.societe_id = $2
                  or (d.societe_id is null
                      and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                                  where mb.mail_id = d.mail_id and b.societe_id = $2)))"#,
        acces.societe_filtre(),
        f.societe
    )
    .fetch_one(&etat.pool)
    .await?;
    bl_sans_facture.truncate(LISTE_MAX);
    factures_sans_bl.truncate(LISTE_MAX);
    avec.truncate(LISTE_MAX);
    sans.truncate(LISTE_MAX);
    Ok(Json(VueRapprochement {
        resume: resume.into_values().collect(),
        bl_sans_facture,
        factures_sans_bl,
        avec_ecart: avec,
        sans_ecart: sans,
        tronque,
        bl_sans_lignes,
    }))
}

#[derive(Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LigneVue {
    rang: i32,
    reference: Option<String>,
    designation: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    quantite: Option<Decimal>,
    unite: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    prix_unitaire_ht: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    montant_ht: Option<Decimal>,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LienVue {
    id: i64,
    #[cfg_attr(feature = "ts", ts(as = "v::MethodeRapprochement"))]
    methode: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    ecart_montant: Option<Decimal>,
    /// Éco-participations déjà comprises dans le montant des BL (HT calculé depuis les lignes).
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    eco_bl: Option<Decimal>,
    #[cfg_attr(feature = "ts", ts(as = "Vec<gmflow_core::rapprochement::EcartLigne>"))]
    ecarts: Value,
    auteur: Option<String>,
    autre: DocRap,
    /// Autre pièce = BL : sa livraison retrouvée dans Logiflow (`logiflow_livraison`), ou rien.
    #[cfg_attr(feature = "ts", ts(as = "Option<super::formes::LivraisonLogiflow>"))]
    logiflow: Option<Value>,
}

/// Facture : n° de BL cité sans BL reçu, ou n° de commande, cherché dans Logiflow.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct NumeroLogiflow {
    numero: String,
    #[cfg_attr(feature = "ts", ts(as = "v::OrigineNumeroLogiflow"))]
    origine: String,
    #[cfg_attr(feature = "ts", ts(as = "super::formes::LivraisonLogiflow"))]
    livraison: Value,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct DetailRapprochement {
    lignes: Vec<LigneVue>,
    lignes_lues: bool,
    numeros_bl: Vec<String>,
    ignore: bool,
    liens: Vec<LienVue>,
    /// Facture : n° cherchés dans Logiflow hors BL liés (vérification régulière du worker).
    logiflow: Vec<NumeroLogiflow>,
    /// Documents du même fournisseur qu'on peut relier à la main, le plus probable d'abord.
    candidats: Vec<Candidat>,
}

/// Document proposé à relier.
#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Candidat {
    /// Son montant et sa date le désignent (`rap::concordance`) : jours qui le séparent du
    /// document ouvert. Rien sinon.
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    jours_ecart: Option<i64>,
    /// Avec `jours_ecart` : montant seulement proche, pas égal.
    montant_approche: bool,
    #[serde(flatten)]
    doc: DocRap,
}

/// Lignes et rapprochement d'un document.
pub async fn detail(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<Json<DetailRapprochement>> {
    controler_visible(&etat, &acces, id).await?;
    let d = sqlx::query!(
        "select type, fournisseur_id, lignes_lues, numeros_bl, rapprochement_ignore,
                numero, numero_commande, montant_ht, remise_ht, annexes_ht
         from document where id = $1",
        id
    )
    .fetch_one(&etat.pool)
    .await?;
    let lignes = sqlx::query_as!(
        LigneVue,
        "select rang, reference, designation, quantite, unite,
                prix_unitaire_ht, montant_ht
         from ligne_document where document_id = $1 order by rang",
        id
    )
    .fetch_all(&etat.pool)
    .await?;
    let lignes_liens = sqlx::query!(
        r#"select r.id, r.methode, r.ecart_montant,
                  r.eco_bl, r.ecarts,
                  u.identifiant as "auteur?",
                  case when r.facture_id = $1 then r.bl_id else r.facture_id end as "autre!"
           from rapprochement r left join utilisateur u on u.id = r.auteur_id
           where (r.facture_id = $1 or r.bl_id = $1) and not r.rejete
           order by r.id"#,
        id
    )
    .fetch_all(&etat.pool)
    .await?;
    let autres: Vec<i64> = lignes_liens.iter().map(|l| l.autre).collect();
    let docs = documents(&etat, &acces, &autres).await?;
    // BL liés : leur livraison Logiflow (vérification régulière du worker).
    let livraisons: HashMap<i64, Value> = sqlx::query!(
        r#"select bl_id,
                  jsonb_build_object('vu_le', vu_le, 'etat', etat, 'possibles', possibles,
                                     'livraison_id', livraison_id, 'magasin', magasin,
                                     'fournisseur', fournisseur, 'bl', bl, 'livree_le', livree_le,
                                     'montant_bl', montant_bl, 'facture', facture,
                                     'facture_ht', facture_ht,
                                     'facture_ttc', facture_ttc, 'echeance', echeance,
                                     'rapprochee', rapprochee) as "v!"
           from logiflow_livraison where bl_id = any($1)"#,
        &autres
    )
    .fetch_all(&etat.pool)
    .await?
    .into_iter()
    .map(|r| (r.bl_id, r.v))
    .collect();
    let logiflow = sqlx::query!(
        r#"select numero, origine,
                  jsonb_build_object('vu_le', vu_le, 'etat', etat, 'possibles', possibles,
                                     'livraison_id', livraison_id, 'magasin', magasin,
                                     'fournisseur', fournisseur, 'bl', bl, 'livree_le', livree_le,
                                     'montant_bl', montant_bl, 'facture', facture,
                                     'facture_ht', facture_ht,
                                     'facture_ttc', facture_ttc, 'echeance', echeance,
                                     'rapprochee', rapprochee) as "v!"
           from logiflow_facture where facture_id = $1
           order by origine, numero"#,
        id
    )
    .fetch_all(&etat.pool)
    .await?
    .into_iter()
    .map(|r| NumeroLogiflow {
        numero: r.numero,
        origine: r.origine,
        livraison: r.v,
    })
    .collect();
    let liens: Vec<LienVue> = lignes_liens
        .into_iter()
        .filter_map(|l| {
            docs.iter().find(|d| d.id == l.autre).map(|autre| LienVue {
                logiflow: livraisons.get(&autre.id).cloned(),
                id: l.id,
                methode: l.methode,
                ecart_montant: l.ecart_montant,
                eco_bl: l.eco_bl,
                ecarts: l.ecarts,
                auteur: l.auteur,
                autre: autre.clone(),
            })
        })
        .collect();
    let oppose = match d.r#type.as_deref() {
        Some("facture") => Some("bl"),
        Some("bl") => Some("facture"),
        _ => None,
    };
    let candidats = match (oppose, d.fournisseur_id) {
        (Some(t), Some(f)) => {
            sqlx::query_as!(
                DocRap,
                r#"select d.id, d.type as "type!", d.numero, d.date_document, d.numero_commande,
                          d.montant_ht,
                  d.remise_ht, d.annexes_ht,
                  d.fournisseur_id,
                          fo.nom as "fournisseur?", s.raison_sociale as "societe?",
                          p.nom as nom_fichier
                   from document d
                   join piece_jointe p on p.id = d.piece_jointe_id
                   left join fournisseur fo on fo.id = d.fournisseur_id
                   left join societe s on s.id = d.societe_id
                   where d.etat = 'lu' and d.type = $1 and d.fournisseur_id = $2 and d.id <> $3
                     and not d.rapprochement_ignore
                     and not exists (select 1 from rapprochement r where not r.rejete
                                     and ((r.facture_id = $3 and r.bl_id = d.id)
                                          or (r.bl_id = $3 and r.facture_id = d.id)))
                     -- Un BL déjà lié à une autre facture n'est plus à lier.
                     and ($1 <> 'bl' or not exists (select 1 from rapprochement r
                                                    where not r.rejete and r.bl_id = d.id))
                     and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                                 where mb.mail_id = d.mail_id and ($4::bigint is null or b.societe_id = $4))
                     -- Même société que le document ouvert (boîtes de leurs mails).
                     and exists (select 1 from document x
                                 join mail_boite_vue m1 on m1.mail_id = x.mail_id
                                 join boite_mail b1 on b1.id = m1.boite_id
                                 join mail_boite_vue m2 on m2.mail_id = d.mail_id
                                 join boite_mail b2 on b2.id = m2.boite_id
                                 where x.id = $3 and b2.societe_id = b1.societe_id)
                   -- Sans date lue (BL Puckator), celle du mail.
                   order by coalesce(d.date_document,
                                     (select (coalesce(m.date_mail, m.recu_le) at time zone 'Europe/Paris')::date
                                      from mail m where m.id = d.mail_id)) desc, d.id desc
                   limit 50"#,
                t,
                f,
                id,
                acces.societe_filtre()
            )
            .fetch_all(&etat.pool)
            .await?
        }
        _ => Vec::new(),
    };
    let candidats = match d.fournisseur_id {
        Some(f) if !candidats.is_empty() => {
            let ouvert = Ouvert {
                id,
                type_doc: d.r#type.as_deref().unwrap_or(""),
                numero: d.numero.as_deref(),
                commande: d.numero_commande.as_deref(),
                numeros_bl: &d.numeros_bl,
                ht: d.montant_ht,
                remise_ht: d.remise_ht,
                annexes_ht: d.annexes_ht,
                lies: &liens,
            };
            filtrer_candidats(&etat, f, &ouvert, candidats).await?
        }
        _ => Vec::new(),
    };
    Ok(Json(DetailRapprochement {
        lignes,
        lignes_lues: d.lignes_lues,
        numeros_bl: d.numeros_bl,
        ignore: d.rapprochement_ignore,
        liens,
        logiflow,
        candidats,
    }))
}

/// Document ouvert, vu par `filtrer_candidats`.
struct Ouvert<'a> {
    id: i64,
    type_doc: &'a str,
    numero: Option<&'a str>,
    commande: Option<&'a str>,
    numeros_bl: &'a [String],
    ht: Option<Decimal>,
    remise_ht: Option<Decimal>,
    annexes_ht: Option<Decimal>,
    lies: &'a [LienVue],
}

/// Candidats vraiment possibles : jamais un BL dont un autre exemplaire (même n°) est déjà lié,
/// ni un BL qui dépasse ce que la facture laisse à couvrir (`rap::montant_a_lier`). Un BL cité
/// par la facture passe toujours, en tête ; puis ceux que le montant et la date désignent
/// (`rap::concordance`) ; puis les autres, par date. Sans n° commun (BL cité, commande), une
/// pièce d'une autre période n'est pas proposée (`rap::meme_periode`).
async fn filtrer_candidats(
    etat: &Etat,
    fournisseur_id: i64,
    o: &Ouvert<'_>,
    candidats: Vec<DocRap>,
) -> Resultat<Vec<Candidat>> {
    let mut c = etat.pool.acquire().await?;
    let deja = rap::numeros_bl_lies(&mut c, fournisseur_id).await?;
    // Date de chaque pièce : la date lue, sinon celle de son mail.
    let mut ids: Vec<i64> = candidats.iter().map(|x| x.id).collect();
    ids.push(o.id);
    let dates: HashMap<i64, time::Date> = sqlx::query!(
        r#"select d.id,
                  coalesce(d.date_document,
                           (coalesce(m.date_mail, m.recu_le) at time zone 'Europe/Paris')::date) as jour
           from document d join mail m on m.id = d.mail_id
           where d.id = any($1)"#,
        &ids
    )
    .fetch_all(&mut *c)
    .await?
    .into_iter()
    .filter_map(|r| Some((r.id, r.jour?)))
    .collect();
    let date = |id: i64| dates.get(&id).copied();
    let commande = o.commande.map(rap::normaliser).filter(|x| !x.is_empty());
    let candidats: Vec<(bool, DocRap)> = candidats
        .into_iter()
        .map(|x| {
            let sienne = x.numero_commande.as_deref().map(rap::normaliser);
            (commande.is_some() && commande == sienne, x)
        })
        .collect();
    let mut garde: Vec<Propose> = match o.type_doc {
        "facture" => {
            let cites: Vec<String> = o.numeros_bl.iter().filter_map(|n| rap::cle_bl(n)).collect();
            let facture = rap::FactureACouvrir {
                ht: o.ht,
                remise_ht: o.remise_ht,
                annexes_ht: o.annexes_ht,
                deja_lies: o.lies.iter().filter_map(|l| l.autre.montant_ht).sum(),
                date: date(o.id),
            };
            candidats
                .into_iter()
                .filter_map(|(meme_commande, b)| {
                    let cle = b.numero.as_deref().and_then(rap::cle_bl);
                    if cle.as_ref().is_some_and(|k| deja.contains(k)) {
                        return None;
                    }
                    let cite = cle.is_some_and(|k| cites.contains(&k));
                    let bl = (b.montant_ht, date(b.id));
                    candidat(cite, meme_commande, &facture, bl, b)
                })
                .collect()
        }
        "bl" => {
            // BL déjà lié, ou autre exemplaire déjà lié : plus rien à lier.
            let cle = o.numero.and_then(rap::cle_bl);
            if !o.lies.is_empty() || cle.as_ref().is_some_and(|k| deja.contains(k)) {
                return Ok(Vec::new());
            }
            let factures: HashMap<i64, (Vec<String>, Decimal)> = sqlx::query!(
                r#"select f.id, f.numeros_bl,
                          coalesce(sum(b.montant_ht) filter (where r.id is not null), 0) as "lies!"
                   from document f
                   left join rapprochement r on r.facture_id = f.id and not r.rejete
                   left join document b on b.id = r.bl_id
                   where f.id = any($1)
                   group by f.id"#,
                &ids
            )
            .fetch_all(&mut *c)
            .await?
            .into_iter()
            .map(|r| (r.id, (r.numeros_bl, r.lies)))
            .collect();
            candidats
                .into_iter()
                .filter_map(|(meme_commande, f)| {
                    let (numeros, deja_lies) = factures.get(&f.id).cloned().unwrap_or_default();
                    let cite = cle.as_ref().is_some_and(|k| {
                        numeros.iter().any(|n| rap::cle_bl(n).as_ref() == Some(k))
                    });
                    let facture = rap::FactureACouvrir {
                        ht: f.montant_ht,
                        remise_ht: f.remise_ht,
                        annexes_ht: f.annexes_ht,
                        deja_lies,
                        date: date(f.id),
                    };
                    candidat(cite, meme_commande, &facture, (o.ht, date(o.id)), f)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    // Tri stable : à égalité, l'ordre d'origine (date décroissante).
    garde.sort_by_key(|p| (!p.cite, p.accord.is_none(), p.accord));
    Ok(garde
        .into_iter()
        .map(|p| Candidat {
            jours_ecart: p.accord.map(|a| a.jours),
            montant_approche: p.accord.is_some_and(|a| a.approche),
            doc: p.doc,
        })
        .collect())
}

/// Candidat retenu, avec ce qui le classe.
struct Propose {
    cite: bool,
    accord: Option<rap::Concordance>,
    doc: DocRap,
}

/// `doc` est l'autre pièce du couple facture / BL (montant et date du BL) : à proposer ou non.
fn candidat(
    cite: bool,
    meme_commande: bool,
    facture: &rap::FactureACouvrir,
    (bl_ht, bl_date): (Option<Decimal>, Option<time::Date>),
    doc: DocRap,
) -> Option<Propose> {
    let accord = rap::concordance(facture, bl_ht, bl_date);
    let possible = cite
        || accord.is_some()
        || ((meme_commande || rap::meme_periode(facture.date, bl_date))
            && rap::montant_a_lier(facture.ht, facture.remise_ht, facture.deja_lies, bl_ht));
    possible.then_some(Propose { cite, accord, doc })
}

/// Documents visibles parmi `ids`.
async fn documents(etat: &Etat, acces: &Acces, ids: &[i64]) -> Resultat<Vec<DocRap>> {
    Ok(sqlx::query_as!(
        DocRap,
        r#"select d.id, d.type as "type!", d.numero, d.date_document, d.numero_commande,
                  d.montant_ht,
                  d.remise_ht, d.annexes_ht,
                  d.fournisseur_id, fo.nom as "fournisseur?",
                  s.raison_sociale as "societe?", p.nom as nom_fichier
           from document d
           join piece_jointe p on p.id = d.piece_jointe_id
           left join fournisseur fo on fo.id = d.fournisseur_id
           left join societe s on s.id = d.societe_id
           where d.id = any($1)
             and exists (select 1 from mail_boite_vue mb join boite_mail b on b.id = mb.boite_id
                         where mb.mail_id = d.mail_id and ($2::bigint is null or b.societe_id = $2))"#,
        ids,
        acces.societe_filtre()
    )
    .fetch_all(&etat.pool)
    .await?)
}

fn erreur_lien(e: ErreurLien) -> ErreurApi {
    match e {
        ErreurLien::Types | ErreurLien::Societe => ErreurApi::Donnees(e.to_string()),
        ErreurLien::Absent => ErreurApi::Absent,
        ErreurLien::Base(e) => ErreurApi::Interne(e.into()),
    }
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct NouveauLien {
    facture_id: i64,
    bl_id: i64,
}

/// Lien manuel entre une facture et un BL (les deux modifiables par l'utilisateur).
pub async fn lier(
    acces: Acces,
    State(etat): State<Etat>,
    Json(l): Json<NouveauLien>,
) -> Resultat<StatusCode> {
    controler_modifiable(&etat, &acces, l.facture_id).await?;
    controler_modifiable(&etat, &acces, l.bl_id).await?;
    let defaits = rap::lier(&etat.pool, l.facture_id, l.bl_id, acces.utilisateur_id)
        .await
        .map_err(erreur_lien)?;
    journal::ecrire(
        &etat.pool,
        Some(acces.utilisateur_id),
        "rapprochement",
        "document",
        Some(l.facture_id.to_string()),
        json!({ "bl_id": l.bl_id, "liens_defaits_vers": defaits }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Défait un lien. Un lien automatique défait n'est pas recréé ; le BL libéré peut être
/// rapproché d'une autre facture.
pub async fn delier(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
) -> Resultat<StatusCode> {
    let r = sqlx::query!(
        "select facture_id, bl_id from rapprochement where id = $1 and not rejete",
        id
    )
    .fetch_optional(&etat.pool)
    .await?
    .ok_or(ErreurApi::Absent)?;
    controler_modifiable(&etat, &acces, r.facture_id).await?;
    controler_modifiable(&etat, &acces, r.bl_id).await?;
    let (facture, bl) = rap::delier(&etat.pool, id).await.map_err(erreur_lien)?;
    rap::recalculer(&etat.pool, bl).await?;
    journal::ecrire(
        &etat.pool,
        Some(acces.utilisateur_id),
        "rapprochement_defait",
        "document",
        Some(facture.to_string()),
        json!({ "bl_id": bl }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, optional_fields = nullable))]
pub struct Ignore {
    ignore: bool,
}

/// « Pas de correspondance attendue » pour un BL ou une facture.
pub async fn ignorer(
    acces: Acces,
    State(etat): State<Etat>,
    Path(id): Path<i64>,
    Json(i): Json<Ignore>,
) -> Resultat<StatusCode> {
    controler_modifiable(&etat, &acces, id).await?;
    rap::ignorer(&etat.pool, id, i.ignore).await?;
    journal::ecrire(
        &etat.pool,
        Some(acces.utilisateur_id),
        if i.ignore {
            "rapprochement_ignore"
        } else {
            "rapprochement_repris"
        },
        "document",
        Some(id.to_string()),
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Relectures {
    n: usize,
}

/// Relit les BL lus avant le lot 4, sans lignes (administrateur). Le quota du jour s'applique :
/// au-delà, les BL attendent le lendemain.
pub async fn relire_bl(
    AccesAdmin(acces): AccesAdmin,
    State(etat): State<Etat>,
) -> Resultat<Json<Relectures>> {
    let ids = sqlx::query_scalar!(
        "update document set etat = 'a_lire', planifie_le = now(), message = null
         where type = 'bl' and etat = 'lu' and not lignes_lues
         returning id"
    )
    .fetch_all(&etat.pool)
    .await?;
    for id in &ids {
        file::pousser_lecture(&etat.pool, *id, true)
            .await
            .map_err(ErreurApi::Interne)?;
    }
    journal::ecrire(
        &etat.pool,
        Some(acces.utilisateur_id),
        "relecture_bl",
        "document",
        None,
        json!({ "documents": ids.len() }),
    )
    .await?;
    Ok(Json(Relectures { n: ids.len() }))
}
