//! Lecture des pièces jointes : pompe (création des documents, mise en file) et tâche
//! `LireDocument` (aiguillage, lecture par le code, puis un seul appel à Claude si besoin).

use gmflow_core::attente::{self, VOIES_CLAUDE};
use gmflow_core::claude::{self, Appel, DossierTemp, ErreurClaude};
use gmflow_core::lecture::extraction::{self, Contenu, ContexteMail, ErreurExtraction, Extraction};
use gmflow_core::lecture::societe::{self, SocieteRef};
use gmflow_core::lecture::{self as lect, Aiguillage, Voie};
use gmflow_core::montant::Decimal;

use crate::garde::Borner;
use gmflow_core::{eml, file, journal, parametre, reglages, stockage};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::Contexte;

mod appel;
mod tranches;

/// Documents mis en file par tour de pompe.
const PAR_TOUR: i64 = 200;
/// Texte conservé en base.
const TEXTE_CONSERVE: usize = 200_000;

/// Claude peut-il lire maintenant (jeton présent, pas de refus en cours, quota du jour non
/// atteint) ? Sinon, pourquoi (phrase gardée dans `document.message`).
pub(crate) async fn claude_indisponible(
    pool: &PgPool,
    r: &reglages::Reglages,
) -> anyhow::Result<Option<String>> {
    Ok(attente::lecture_indisponible(pool, r, false)
        .await?
        .map(|i| i.message))
}

/// Crée les documents des pièces jointes nouvelles, remet en file les documents bloqués, puis
/// pousse les documents à lire, les plus récents d'abord. Un document qui a déjà une tâche en
/// file n'est pas repoussé ; un mail de moins de 24 h passe devant l'arriéré (priorité apalis).
/// Rend le nombre de tâches poussées.
pub async fn pompe(pool: &PgPool) -> anyhow::Result<usize> {
    sqlx::query!(
        "insert into document (piece_jointe_id, mail_id, sha256)
         select p.id, p.mail_id, p.sha256 from piece_jointe p
         where not exists (select 1 from document d where d.piece_jointe_id = p.id)
         on conflict (piece_jointe_id) do nothing"
    )
    .execute(pool)
    .await?;
    sqlx::query!(
        "update document set etat = 'a_lire', pris_le = null, planifie_le = null
         where etat = 'en_cours' and pris_le < now() - interval '30 minutes'"
    )
    .execute(pool)
    .await?;
    let r = reglages::lire(pool).await?;
    if !r.lecture_auto {
        return Ok(0);
    }
    // Sans Claude disponible, seuls les documents pas encore aiguillés ou lisibles par le code
    // partent : les autres attendraient pour rien.
    let sans_claude = claude_indisponible(pool, &r).await?.is_some();
    let voies: Vec<String> = VOIES_CLAUDE.iter().map(|v| v.to_string()).collect();
    let en_file = file::documents_en_file(pool).await?;
    let choisis = sqlx::query!(
        r#"with choisis as (
             select d.id, coalesce(m.date_mail, m.recu_le) as recu from document d
             join mail m on m.id = d.mail_id
             where d.etat = 'a_lire'
               and (d.planifie_le is null or d.planifie_le < now() - interval '30 minutes')
               and not ($1 and d.voie is not null and d.voie = any($2))
               and d.id <> all($4)
             order by m.date_mail desc nulls last, d.id desc
             limit $3
             for update of d skip locked
           ), maj as (
             update document set planifie_le = now() where id in (select id from choisis)
           )
           select id as "id!", coalesce(recu > now() - interval '24 hours', false) as "recent!"
           from choisis order by recu desc nulls last, id desc"#,
        sans_claude,
        &voies,
        PAR_TOUR,
        &en_file
    )
    .fetch_all(pool)
    .await?;
    for c in &choisis {
        let priorite = if c.recent {
            file::PRIORITE_RECENT
        } else {
            file::PRIORITE_ARRIERE
        };
        file::pousser_lecture_auto(pool, c.id, priorite).await?;
    }
    Ok(choisis.len())
}

/// La pompe après une relève : une erreur n'arrête pas la relève.
pub async fn pompe_apres_releve(pool: &PgPool) {
    if let Err(e) = pompe(pool).await {
        tracing::warn!(erreur = ?e, "mise en file des lectures impossible");
    }
}

pub async fn societes(pool: &PgPool) -> sqlx::Result<Vec<SocieteRef>> {
    let lignes = sqlx::query!(
        "select id, raison_sociale, autres_noms, siret, tva, adresses from societe where not archivee order by id"
    )
    .fetch_all(pool)
    .await?;
    Ok(lignes
        .into_iter()
        .map(|l| SocieteRef {
            id: l.id,
            raison_sociale: l.raison_sociale,
            autres_noms: l.autres_noms,
            siret: l.siret,
            tva: l.tva,
            adresses: l
                .adresses
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect())
}

/// Résultat d'une lecture, prêt à enregistrer.
#[derive(Debug, Default)]
struct Lu {
    etat: &'static str,
    voie: Option<&'static str>,
    message: Option<String>,
    type_doc: Option<String>,
    societe_id: Option<i64>,
    fournisseur: extraction::Fournisseur,
    numero: Option<String>,
    date: Option<time::Date>,
    echeance: Option<time::Date>,
    commande: Option<String>,
    ht: Option<Decimal>,
    tva: Option<Decimal>,
    ttc: Option<Decimal>,
    remise_ht: Option<Decimal>,
    remise_taux: Option<Decimal>,
    annexes_ht: Option<Decimal>,
    confiance: Value,
    /// Lignes articles et n° de BL cités ; `lignes_lues` : les lignes ont été demandées.
    lignes: Vec<extraction::Ligne>,
    numeros_bl: Vec<String>,
    lignes_lues: bool,
    /// La lecture n'a pas tout pris : des lignes peuvent manquer (`extraction::LIGNES_TRONQUEES`).
    lignes_tronquees: bool,
    texte: Option<String>,
    resultat: Option<Value>,
    modele: Option<String>,
    effort: Option<String>,
}

fn tronquer(s: String, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => s[..i].to_string(),
        None => s,
    }
    .replace('\0', "")
}

/// Avoir : montants toujours positifs (certains fournisseurs les impriment en négatif), ses
/// lignes comprises quand elles sont en négatif (U10 : « -14,00 » pour 5 × 2,80), pour que la
/// somme des lignes et les éco-participations (toujours positives) redonnent le HT.
fn avoir_en_positif(lu: &mut Lu) {
    if lu.type_doc.as_deref() == Some("avoir") {
        for m in [&mut lu.ht, &mut lu.tva, &mut lu.ttc] {
            *m = m.map(|m| m.abs());
        }
        extraction::lignes_d_avoir_en_positif(&mut lu.lignes);
    }
}

async fn enregistrer(pool: &PgPool, id: i64, mut lu: Lu) -> anyhow::Result<()> {
    avoir_en_positif(&mut lu);
    if lu.lignes_tronquees
        && let Some(c) = lu.confiance.as_object_mut()
    {
        c.insert(extraction::LIGNES_TRONQUEES.into(), json!(true));
    }
    // Lignes relues contre le texte imprimé (prix, éco, unités imprimées, articles gratuits,
    // rangées d'information) : ce que le document imprime l'emporte sur ce que Claude a lu.
    if lu.etat == "lu"
        && lu.lignes_lues
        && matches!(lu.type_doc.as_deref(), Some("facture" | "avoir" | "bl"))
        && let Some(t) = lu.texte.as_deref()
    {
        let totaux = lect::verif_texte::Totaux {
            ht: lu.ht,
            remise_ht: lu.remise_ht,
            remise_taux: lu.remise_taux,
            annexes_ht: lu.annexes_ht,
            tva: lu.tva,
        };
        lect::verif_texte::corriger(&mut lu.lignes, t, totaux);
        // Taxes par unité (taxe sucre) dans le prix d'achat, taux de TVA donnés par un code.
        let taxes = lect::verif_texte::taxes_unitaires(&mut lu.lignes, t);
        if taxes > Decimal::ZERO {
            lu.annexes_ht = lu.annexes_ht.map(|a| (a - taxes).max(Decimal::ZERO));
        }
        lect::verif_texte::tva_par_code(
            &mut lu.lignes,
            t,
            lect::verif_texte::Totaux {
                annexes_ht: lu.annexes_ht,
                ..totaux
            },
        );
    }
    // Montants de ligne qui sont en fait le prix unitaire : recalculés sur le HT de la pièce.
    if lu.etat == "lu" && !lu.lignes_tronquees {
        extraction::recaler_montants_lignes(&mut lu.lignes, lu.ht, lu.remise_ht, lu.annexes_ht);
        // Lignes sans montant imprimé : quantité × prix, si le HT s'en trouve expliqué.
        extraction::completer_montants_lignes(
            &mut lu.lignes,
            lu.ht,
            lu.remise_ht,
            lu.remise_taux,
            lu.annexes_ht,
        );
    }
    // BL sans totaux imprimés : calculés depuis les lignes, et signalés comme tels. Pas
    // depuis des lignes incomplètes : le total serait faux.
    if lu.etat == "lu" && lu.type_doc.as_deref() == Some("bl") && !lu.lignes_tronquees {
        let calcules =
            extraction::completer_montants_bl(&mut lu.lignes, &mut lu.ht, &mut lu.tva, &mut lu.ttc);
        if let (false, Some(c)) = (calcules.is_empty(), lu.confiance.as_object_mut()) {
            c.insert("montants_calcules".into(), json!(calcules));
        }
    }
    let mut tx = pool.begin().await?;
    gmflow_core::rapprochement::ecrire_lignes(&mut tx, id, &lu.lignes).await?;
    sqlx::query!(
        "update document set numeros_bl = $2, lignes_lues = $3, magasin_verifie_le = null,
                             magasin_erreur = null, date_echeance = $4, essais_lecture = 0
         where id = $1",
        id,
        &lu.numeros_bl,
        lu.lignes_lues,
        lu.echeance
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "update document set etat = $2, voie = $3, message = $4, type = $5, societe_id = $6,
            fournisseur_nom = $7, fournisseur_siret = $8, fournisseur_tva = $9, numero = $10,
            date_document = $11, numero_commande = $12,
            montant_ht = $13::numeric(14, 2), montant_tva = $14::numeric(14, 2),
            montant_ttc = $15::numeric(14, 2), confiance = $16, texte = $17,
            resultat = $18, modele = $19, effort = $20, fournisseur_groupe = $21,
            fournisseur_entite = $22, remise_ht = $23::numeric(14, 2),
            remise_taux = $24::numeric(6, 3),
            annexes_ht = $25::numeric(14, 2), copie_de = null, pris_le = null,
            ecartement = null,
            lu_le = case when $2 in ('lu', 'ignore', 'erreur') then now() else lu_le end
         where id = $1",
        id,
        lu.etat,
        lu.voie,
        lu.message,
        lu.type_doc,
        lu.societe_id,
        lu.fournisseur.nom,
        lu.fournisseur.siret,
        lu.fournisseur.tva,
        lu.numero,
        lu.date,
        lu.commande,
        lu.ht,
        lu.tva,
        lu.ttc,
        lu.confiance,
        lu.texte.map(|t| tronquer(t, TEXTE_CONSERVE)),
        lu.resultat,
        lu.modele,
        lu.effort,
        lu.fournisseur.groupe,
        lu.fournisseur.entite,
        lu.remise_ht.filter(|r| *r > Decimal::ZERO),
        lu.remise_taux
            .filter(|t| *t > Decimal::ZERO && *t < Decimal::ONE_HUNDRED),
        lu.annexes_ht.filter(|a| *a > Decimal::ZERO)
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// BL lus sans totaux avant leur calcul (`extraction::completer_montants_bl`) : complétés au
/// démarrage du worker depuis leurs lignes enregistrées, sans Claude, puis rapprochés de
/// nouveau. Ceux dont une ligne n'a pas de prix restent tels quels. Rend le nombre complété.
pub async fn completer_bl_sans_totaux(pool: &PgPool) -> anyhow::Result<usize> {
    let docs = sqlx::query!(
        r#"select d.id, d.montant_ht as ht, d.montant_tva as tva,
                  d.montant_ttc as ttc
           from document d
           where d.etat = 'lu' and d.type = 'bl'
             and (d.montant_ht is null or d.montant_tva is null or d.montant_ttc is null)
             and not coalesce((d.confiance->>'lignes_tronquees')::boolean, false)
             and exists (select 1 from ligne_document l where l.document_id = d.id)
             and not exists (select 1 from ligne_document l where l.document_id = d.id
                             and l.montant_ht is null and l.prix_unitaire_ht is null)"#
    )
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for d in docs {
        let (rangs, mut l) = lignes_pour_totaux(pool, d.id).await?;
        let (mut ht, mut tva, mut ttc) = (d.ht, d.tva, d.ttc);
        let calcules = extraction::completer_montants_bl(&mut l, &mut ht, &mut tva, &mut ttc);
        if calcules.is_empty() {
            continue;
        }
        let mut tx = pool.begin().await?;
        ecrire_montants_calcules(&mut tx, d.id, &rangs, &l).await?;
        sqlx::query!(
            r#"update document set montant_ht = $2::numeric(14, 2),
                   montant_tva = $3::numeric(14, 2), montant_ttc = $4::numeric(14, 2),
                   confiance = coalesce(confiance, '{}'::jsonb) || jsonb_build_object('montants_calcules', $5::jsonb)
               where id = $1"#,
            d.id,
            ht,
            tva,
            ttc,
            json!(calcules)
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        gmflow_core::rapprochement::recalculer(pool, d.id).await?;
        n += 1;
    }
    Ok(n)
}

/// Lignes enregistrées d'un document, pour le calcul de ses totaux : rang et montant d'avant
/// (absent : à écrire s'il est calculé), et la ligne elle-même.
async fn lignes_pour_totaux(
    pool: &PgPool,
    id: i64,
) -> sqlx::Result<(Vec<(i32, bool)>, Vec<extraction::Ligne>)> {
    let lignes = sqlx::query!(
        r#"select rang, quantite, prix_unitaire_ht as prix,
                  montant_ht as montant, colis, pcb,
                  remise_taux as remise, taux_tva,
                  deee_ht as deee, ecomob_ht as ecomob
           from ligne_document where document_id = $1 order by rang"#,
        id
    )
    .fetch_all(pool)
    .await?;
    let rangs = lignes
        .iter()
        .map(|r| (r.rang, r.montant.is_none()))
        .collect();
    let l = lignes
        .into_iter()
        .map(|r| extraction::Ligne {
            reference: None,
            designation: None,
            quantite: r.quantite,
            unite: None,
            prix_unitaire_ht: r.prix,
            montant_ht: r.montant,
            gencod: None,
            colis: r.colis,
            pcb: r.pcb,
            remise_taux: r.remise,
            taux_tva: r.taux_tva,
            deee_ht: r.deee,
            ecomob_ht: r.ecomob,
            pv_conseille: None,
            ajustements: Default::default(),
            enfants: Vec::new(),
        })
        .collect();
    Ok((rangs, l))
}

/// Écrit le montant calculé des lignes qui n'en avaient pas.
async fn ecrire_montants_calcules(
    tx: &mut sqlx::PgConnection,
    id: i64,
    rangs: &[(i32, bool)],
    lignes: &[extraction::Ligne],
) -> sqlx::Result<()> {
    for ((rang, sans_montant), ligne) in rangs.iter().zip(lignes) {
        if *sans_montant && ligne.montant_ht.is_some() {
            sqlx::query!(
                "update ligne_document set montant_ht = $3::numeric(14, 2),
                        ajustements = ajustements || $4
                 where document_id = $1 and rang = $2",
                id,
                rang,
                ligne.montant_ht,
                serde_json::to_value(&ligne.ajustements).unwrap_or_else(|_| json!([]))
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

/// Factures et avoirs lus sans TVA ou sans TTC avant leur calcul
/// (`extraction::completer_montants_facture`) : complétés au démarrage du worker depuis leurs
/// lignes enregistrées, sans Claude, puis contrôlés et rapprochés de nouveau. Seulement les
/// pièces pas encore validées ni parties. Rend le nombre complété.
pub async fn completer_factures_sans_totaux(pool: &PgPool) -> anyhow::Result<usize> {
    let docs = sqlx::query!(
        r#"select d.id, d.montant_ht as ht, d.montant_tva as tva,
                  d.montant_ttc as ttc, d.message
           from document d
           where d.etat = 'lu' and d.type in ('facture', 'avoir')
             and (d.montant_tva is null or d.montant_ttc is null)
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and not coalesce((d.confiance->>'lignes_tronquees')::boolean, false)"#
    )
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for d in docs {
        let (rangs, mut l) = lignes_pour_totaux(pool, d.id).await?;
        let (mut ht, mut tva, mut ttc) = (d.ht, d.tva, d.ttc);
        let calcules = extraction::completer_montants_facture(&mut l, &mut ht, &mut tva, &mut ttc);
        if calcules.is_empty() {
            continue;
        }
        let mut tx = pool.begin().await?;
        ecrire_montants_calcules(&mut tx, d.id, &rangs, &l).await?;
        sqlx::query!(
            r#"update document set montant_ht = $2::numeric(14, 2),
                   montant_tva = $3::numeric(14, 2), montant_ttc = $4::numeric(14, 2),
                   message = $6,
                   confiance = coalesce(confiance, '{}'::jsonb) || jsonb_build_object('montants_calcules', $5::jsonb)
               where id = $1"#,
            d.id,
            ht,
            tva,
            ttc,
            json!(calcules),
            sans_ttc_manquant(d.message)
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if let Err(e) = gmflow_core::depot::evaluer(pool, d.id).await {
            tracing::warn!(document = d.id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
        gmflow_core::rapprochement::recalculer(pool, d.id).await?;
        n += 1;
    }
    Ok(n)
}

/// Tableurs lus avant deux corrections de la lecture (0.7.3) : une feuille qui reprend les
/// articles d'une autre (JJA « détail gencod fille ») ajoutait des lignes en double, dont des
/// gencods « filles » sans prix ; « Code produit éco-mobilier » était pris pour la référence
/// (« - »). Ces pièces, pas encore validées ni parties et sans ligne corrigée à la main, sont
/// relues une fois (sans Claude quand les intitulés sont reconnus). Rend leur nombre.
pub async fn relire_tableurs_mal_lus(pool: &PgPool) -> anyhow::Result<usize> {
    let ids = sqlx::query_scalar!(
        r#"select d.id from document d
           where d.etat = 'lu' and d.voie = 'tableur' and d.type in ('facture', 'avoir', 'bl')
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and not exists (select 1 from ligne_document l
                             where l.document_id = d.id and l.corrigee_le is not null)
             and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                             and j.objet_type = 'document' and j.objet_id = d.id::text)
             and (exists (select 1 from ligne_document l
                          where l.document_id = d.id and l.reference is not null
                            and l.reference !~ '[[:alnum:]]')
                  or exists (select 1 from ligne_document a join ligne_document b
                               on b.document_id = a.document_id and b.rang > a.rang
                              and upper(b.reference) = upper(a.reference)
                             where a.document_id = d.id
                               and (a.prix_unitaire_ht is null) <> (b.prix_unitaire_ht is null)))
           order by d.id"#
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query!(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1 and etat = 'lu'",
            id
        )
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": "feuille de détail ou référence éco-mobilier (0.7.3)" }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Tableurs lus avant 0.14.0 : la feuille de détail (JJA « détail gencod fille ») était ignorée,
/// les composants de leurs lots manquent ; « PVP » (PV conseillé) n'était pas lu. Les pièces avec
/// un lot présumé, pas encore validées ni parties et sans ligne corrigée à la main, sont relues
/// une fois. Rend leur nombre.
pub async fn relire_tableurs_sans_enfants(pool: &PgPool) -> anyhow::Result<usize> {
    let lignes: Vec<(i64, Option<String>)> = sqlx::query_as(
        "select d.id, l.designation from document d
         join ligne_document l on l.document_id = d.id
         where d.etat = 'lu' and d.voie = 'tableur' and d.type in ('facture', 'bl')
           and d.verifie_le is null
           and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
           and not exists (select 1 from ligne_document c
                           where c.document_id = d.id and c.corrigee_le is not null)
           and not exists (select 1 from ligne_document c
                           where c.document_id = d.id and c.enfants <> '[]'::jsonb)
           and not exists (select 1 from journal j where j.action = 'relecture_enfants'
                           and j.objet_type = 'document' and j.objet_id = d.id::text)
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    let mut ids: Vec<i64> = lignes
        .into_iter()
        .filter(|(_, d)| gmflow_core::articles_magasin::semble_lot(d.as_deref()))
        .map(|(id, _)| id)
        .collect();
    ids.dedup();
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1 and etat = 'lu'",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_enfants",
            "document",
            Some(id.to_string()),
            json!({ "motif": "composants des lots et PV conseillé (0.14.0)" }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Tableurs lus avant 0.12.1 sans leur quantité (tableur « pivot » de JJA : « Nb_pieces » non
/// reconnu, « Montant_DEEE » pris pour le montant de la ligne) : des lignes ont un nombre de
/// colis et un conditionnement mais pas de quantité. Ces pièces, pas encore validées et sans
/// ligne corrigée à la main, sont relues une fois. Rend leur nombre.
pub async fn relire_tableurs_sans_quantite(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.etat = 'lu' and d.voie = 'tableur' and d.type in ('facture', 'avoir', 'bl')
           and d.verifie_le is null
           and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
           and not exists (select 1 from ligne_document l
                           where l.document_id = d.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_sans_quantite'
                           and j.objet_type = 'document' and j.objet_id = d.id::text)
           and exists (select 1 from ligne_document l
                       where l.document_id = d.id and l.quantite is null
                         and l.colis is not null and l.pcb is not null)
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1 and etat = 'lu'",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_sans_quantite",
            "document",
            Some(id.to_string()),
            json!({ "motif": "lignes sans quantité (0.12.1)" }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Factures longues lues par parties avant 0.12.1 sans aucun total : l'appel d'en-tête lisait
/// les deux dernières pages, des conditions générales de vente, et pas la page des totaux
/// (U10 FH1261102677 : totaux page 4 sur 8). Ces pièces, pas encore contrôlées et sans ligne
/// corrigée à la main, sont relues une fois. Rend leur nombre.
pub async fn relire_totaux_manques(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.etat = 'lu' and d.type in ('facture', 'avoir')
           and d.montant_ht is null and d.montant_ttc is null
           and jsonb_array_length(coalesce(d.confiance->'tranches'->'pages_non_lues', '[]')) > 0
           and d.verifie_le is null
           and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
           and not exists (select 1 from ligne_document l
                           where l.document_id = d.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_totaux_manques'
                           and j.objet_type = 'document' and j.objet_id = d.id::text)
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1 and etat = 'lu'",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_totaux_manques",
            "document",
            Some(id.to_string()),
            json!({ "motif": "totaux après des pages de conditions de vente (0.13.0)" }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Motif de la passe en cours : un détail déjà relu par une passe précédente (0.12.1) l'est
/// encore une fois (0.13.0 : colonnes « TaxeEcoMob », « TaxeDEEE » de STOF).
const MOTIF_RELECTURE_DETAIL: &str = "lignes du détail Excel qui ne font pas le HT (0.13.0)";

/// Factures dont les lignes viennent d'un détail Excel et ne font pas le HT (détail lu avant
/// que les colonnes d'éco-participation soient reconnues : facture STOF) : ses détails (csv et
/// xlsx : celui qui est recopié est choisi après) sont relus une fois, leurs lignes repassent
/// dans la facture. Rend le nombre de détails relus.
pub async fn relire_details_incomplets(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select x.id
         from document x join document f on f.id = x.detail_de
         where x.voie = 'tableur' and f.etat = 'lu' and f.verifie_le is null
           and coalesce(f.statut_depot, '') not in ('en_envoi', 'depose')
           and f.controles @> '[{\"code\": \"lignes\"}]'
           and not exists (select 1 from ligne_document l
                           where l.document_id = f.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_detail'
                           and j.objet_type = 'document' and j.objet_id = x.id::text
                           and j.details->>'motif' = $1)
         order by x.id",
    )
    .bind(MOTIF_RELECTURE_DETAIL)
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_detail",
            "document",
            Some(id.to_string()),
            json!({ "motif": MOTIF_RELECTURE_DETAIL }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Tableurs lus avant 0.10.1 : « Code produit éco-mobilier » (2020…) était pris pour
/// l'éco-mobilier HT (repris tel quel dans la trame Phénix). Les pièces pas encore validées ni
/// parties et sans ligne corrigée à la main sont relues une fois ; sur les autres, ces codes
/// sont effacés. Rend le nombre de pièces relues.
pub async fn relire_codes_eco_mobilier(pool: &PgPool) -> anyhow::Result<usize> {
    let max = extraction::ECO_UNITAIRE_MAX;
    let ids = sqlx::query_scalar!(
        r#"select d.id from document d
           where d.etat = 'lu' and d.voie = 'tableur' and d.type in ('facture', 'avoir', 'bl')
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and not exists (select 1 from ligne_document l
                             where l.document_id = d.id and l.corrigee_le is not null)
             and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                             and j.objet_type = 'document' and j.objet_id = d.id::text
                             and j.details->>'motif' = 'code éco-mobilier (0.10.1)')
             and exists (select 1 from ligne_document l
                         where l.document_id = d.id
                           and (abs(l.ecomob_ht) >= $1 or abs(l.deee_ht) >= $1))
           order by d.id"#,
        max
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query!(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1 and etat = 'lu'",
            id
        )
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": "code éco-mobilier (0.10.1)" }),
        )
        .await?;
    }
    // Pièces validées ou parties : le code ne vaut pas un montant. Une ligne corrigée à la main
    // n'est jamais touchée (la valeur saisie fait foi).
    let effacees = sqlx::query_scalar!(
        "update ligne_document set
           ecomob_ht = case when abs(ecomob_ht) >= $1 then null else ecomob_ht end,
           deee_ht = case when abs(deee_ht) >= $1 then null else deee_ht end
         where (abs(ecomob_ht) >= $1 or abs(deee_ht) >= $1) and corrigee_le is null
         returning document_id",
        max
    )
    .fetch_all(pool)
    .await?;
    if !effacees.is_empty() {
        let mut pieces = effacees.clone();
        pieces.sort_unstable();
        pieces.dedup();
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "code éco-mobilier effacé", "lignes": effacees.len(), "documents": pieces }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Motif de la relecture des tableurs au prix brut pris pour le net (0.16.3).
const MOTIF_PRIX_NET: &str = "prix net et montant net de la ligne (0.16.3)";

/// Tableurs lus avant 0.16.3 avec un prix net à côté du brut (METALTEX : « puht.tarif »,
/// « puht.net », « mtht.net ») : le brut était pris et le montant recalculé dessus, la facture
/// sonnait « prix changé » contre ses BL. Relus une fois aux mêmes conditions que
/// `relire_tableurs_colonnes` (le détail Excel d'une facture même envoyée aussi). Rend leur
/// nombre.
pub async fn relire_tableurs_prix_net(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        r#"select x.id
         from document x join document f on f.id = coalesce(x.detail_de, x.id)
         where x.voie = 'tableur' and x.type in ('facture', 'avoir', 'bl')
           and (x.etat = 'lu' or (x.detail_de is not null and x.etat = 'ignore'))
           and f.etat = 'lu'
           and (x.detail_de is not null
                or (f.verifie_le is null
                    and coalesce(f.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')))
           and not exists (select 1 from ligne_document l
                           where l.document_id = f.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                           and j.objet_type = 'document' and j.objet_id = x.id::text
                           and j.details->>'motif' = $1)
           and left(x.texte, 4000) ~* '(pu|puht|prix)[^;\n]{0,4}net'
           and exists (select 1 from ligne_document l
                       where l.document_id = x.id
                         and l.ajustements @> '[{"regle": "montant_calcule"}]')
         order by x.id"#,
    )
    .bind(MOTIF_PRIX_NET)
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": MOTIF_PRIX_NET }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Motif de la relecture des tableurs aux colonnes mal prises (0.13.1).
const MOTIF_COLONNES_TABLEUR: &str = "poids, écotaxe de la ligne, code douanier (0.13.1)";

/// Tableurs lus avec une colonne mal prise (avant 0.13.1) : « Code douanier » pris pour la
/// référence (plusieurs articles de gencods différents sous la même référence), « Ecotaxe »
/// de la ligne au lieu de « Ecotaxe unitaire » (éco plus chère que l'article), « Poids Colis »
/// pris pour les colis. Le tableur est relu une fois s'il n'est ni validé ni parti, le détail
/// Excel d'une facture même envoyée (ses lignes seules changent), jamais s'il y a une ligne
/// corrigée à la main. Rend leur nombre.
pub async fn relire_tableurs_colonnes(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select x.id
         from document x join document f on f.id = coalesce(x.detail_de, x.id)
         where x.voie = 'tableur' and x.type in ('facture', 'avoir', 'bl')
           and (x.etat = 'lu' or (x.detail_de is not null and x.etat = 'ignore'))
           and f.etat = 'lu'
           -- Le détail d'une facture déjà envoyée est relu aussi : seules ses lignes changent.
           and (x.detail_de is not null
                or (f.verifie_le is null
                    and coalesce(f.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')))
           and not exists (select 1 from ligne_document l
                           where l.document_id = f.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                           and j.objet_type = 'document' and j.objet_id = x.id::text
                           and j.details->>'motif' = $1)
           and (exists (select 1 from ligne_document l
                        where l.document_id = x.id and l.prix_unitaire_ht > 0
                          and coalesce(l.deee_ht, 0) + coalesce(l.ecomob_ht, 0)
                              >= l.prix_unitaire_ht)
                or exists (select 1 from ligne_document a join ligne_document b
                             on b.document_id = a.document_id and b.id <> a.id
                            and b.reference = a.reference and b.gencod <> a.gencod
                           where a.document_id = x.id))
         order by x.id",
    )
    .bind(MOTIF_COLONNES_TABLEUR)
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": MOTIF_COLONNES_TABLEUR }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Lignes qui ne nomment aucun article (ni référence, ni désignation, ni gencod), lues avant
/// 0.13.1 : récapitulatif douanier en fin de facture Pyramid pris pour deux lignes. Effacées
/// partout (jamais une ligne corrigée à la main), puis les pièces pas encore validées sont
/// contrôlées et rapprochées de nouveau. Rend le nombre de pièces changées.
pub async fn effacer_lignes_sans_article(pool: &PgPool) -> anyhow::Result<usize> {
    let effacees: Vec<(i64, i64)> = sqlx::query_as(
        "delete from ligne_document
         where corrigee_le is null
           and coalesce(btrim(reference), '') = '' and coalesce(btrim(designation), '') = ''
           and coalesce(btrim(gencod), '') = ''
         returning document_id, id",
    )
    .fetch_all(pool)
    .await?;
    if effacees.is_empty() {
        return Ok(0);
    }
    let mut docs: Vec<i64> = effacees.iter().map(|(d, _)| *d).collect();
    docs.sort_unstable();
    docs.dedup();
    journal::ecrire(
        pool,
        None,
        "rattrapage",
        "document",
        None,
        json!({ "regle": "lignes sans article effacées", "lignes": effacees.len(), "documents": docs }),
    )
    .await?;
    let a_revoir: Vec<i64> = sqlx::query_scalar(
        "select id from document where id = any($1) and etat = 'lu' and verifie_le is null
           and coalesce(statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    for id in &a_revoir {
        if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
            tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
        gmflow_core::rapprochement::recalculer(pool, *id).await?;
    }
    Ok(docs.len())
}

/// Ligne d'une pièce déjà lue, pour `corriger_lignes_selon_texte`.
#[derive(sqlx::FromRow)]
struct LigneStockee {
    id: i64,
    document_id: i64,
    reference: Option<String>,
    designation: Option<String>,
    gencod: Option<String>,
    unite: Option<String>,
    quantite: Option<Decimal>,
    prix_unitaire_ht: Option<Decimal>,
    montant_ht: Option<Decimal>,
    colis: Option<Decimal>,
    remise_taux: Option<Decimal>,
    deee_ht: Option<Decimal>,
    ecomob_ht: Option<Decimal>,
}

#[derive(sqlx::FromRow)]
struct PieceATexte {
    id: i64,
    texte: String,
    montant_ht: Option<Decimal>,
    remise_ht: Option<Decimal>,
    remise_taux: Option<Decimal>,
    annexes_ht: Option<Decimal>,
}

/// Pièces lues avant 0.24.1 dont des lignes contredisent le texte imprimé (`verif_texte`) : prix
/// unitaire que ni le montant ni le texte ne confirment, éco-participation à 3 ou 4 décimales
/// alors que l'éco unitaire est imprimée, poids lu alors que « N pelotes à P € » est imprimé,
/// article gratuit sans quantité, rangée d'information sans valeur. Corrigées au démarrage du
/// worker sans Claude, sur le texte gardé de la pièce ; seulement les pièces pas encore validées
/// ni parties, jamais une ligne corrigée à la main. Chaque changement est noté dans la trace de
/// la ligne et au journal (`rattrapage`) ; les pièces sont ensuite contrôlées et rapprochées de
/// nouveau. Rend le nombre de pièces changées.
pub async fn corriger_lignes_selon_texte(pool: &PgPool) -> anyhow::Result<usize> {
    let docs: Vec<PieceATexte> = sqlx::query_as(
        r#"select d.id, d.texte, d.montant_ht, d.remise_ht, d.remise_taux, d.annexes_ht
           from document d
           where d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl') and d.texte is not null
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and (d.montant_ht > 0 and (select sum(l.montant_ht) from ligne_document l
                      where l.document_id = d.id) > d.montant_ht * 1.8 or exists (
               select 1 from ligne_document l
               where l.document_id = d.id and l.corrigee_le is null
                 and (
                   (l.quantite > 0 and l.prix_unitaire_ht > 0 and l.montant_ht > 0
                    and abs(l.quantite * l.prix_unitaire_ht * (1 - coalesce(l.remise_taux, 0) / 100)
                            - l.montant_ht) > greatest(0.02, l.montant_ht * 0.005)
                    and abs(l.quantite * l.prix_unitaire_ht - l.montant_ht)
                            > greatest(0.02, l.montant_ht * 0.005))
                   or l.ecomob_ht * 100 <> trunc(l.ecomob_ht * 100)
                   or l.deee_ht * 100 <> trunc(l.deee_ht * 100)
                   or l.quantite <> trunc(l.quantite)
                   or l.quantite = trunc(l.quantite) and l.unite is not null
                   or (coalesce(l.quantite, 0) = 0 and coalesce(l.prix_unitaire_ht, 0) = 0
                       and coalesce(l.montant_ht, 0) = 0 and coalesce(l.colis, 0) = 0
                       and coalesce(btrim(l.gencod), '') = ''))))
           order by d.id"#,
    )
    .fetch_all(pool)
    .await?;
    let mut changees: Vec<i64> = Vec::new();
    let mut detail: Vec<serde_json::Value> = Vec::new();
    for PieceATexte {
        id: doc,
        texte,
        montant_ht: ht,
        remise_ht,
        remise_taux,
        annexes_ht,
    } in docs
    {
        let rows: Vec<LigneStockee> = sqlx::query_as(
            r#"select id, document_id, reference, designation, gencod, unite, quantite,
                      prix_unitaire_ht, montant_ht, colis, remise_taux, deee_ht, ecomob_ht
               from ligne_document where document_id = $1 and corrigee_le is null
               order by rang"#,
        )
        .bind(doc)
        .fetch_all(pool)
        .await?;
        let mut lignes: Vec<extraction::Ligne> = rows
            .iter()
            .map(|r| extraction::Ligne {
                reference: r.reference.clone(),
                designation: r.designation.clone(),
                gencod: r.gencod.clone(),
                unite: r.unite.clone(),
                quantite: r.quantite,
                prix_unitaire_ht: r.prix_unitaire_ht,
                montant_ht: r.montant_ht,
                colis: r.colis,
                remise_taux: r.remise_taux,
                deee_ht: r.deee_ht,
                ecomob_ht: r.ecomob_ht,
                ..Default::default()
            })
            .collect();
        let a_retirer = lect::verif_texte::corriger_sur_place(
            &mut lignes,
            &texte,
            lect::verif_texte::Totaux {
                ht,
                remise_ht,
                remise_taux,
                annexes_ht,
                tva: None,
            },
        );
        let mut touchee = false;
        let mut retirees: Vec<i64> = Vec::new();
        for ((r, l), retirer) in rows.iter().zip(&lignes).zip(a_retirer) {
            if retirer {
                retirees.push(r.id);
            } else if !l.ajustements.est_vide() {
                sqlx::query(
                    "update ligne_document set quantite = $2, prix_unitaire_ht = $3, unite = $4,
                            deee_ht = $5, ecomob_ht = $6, montant_ht = $7,
                            ajustements = ajustements || $8
                     where id = $1",
                )
                .bind(r.id)
                .bind(l.quantite)
                .bind(l.prix_unitaire_ht)
                .bind(&l.unite)
                .bind(l.deee_ht)
                .bind(l.ecomob_ht)
                .bind(l.montant_ht)
                .bind(serde_json::to_value(&l.ajustements)?)
                .execute(pool)
                .await?;
                detail.push(json!({
                    "document": r.document_id, "ligne": r.id,
                    "regles": l.ajustements.0.iter().map(|a| a.regle.as_str()).collect::<Vec<_>>(),
                }));
                touchee = true;
            }
        }
        if !retirees.is_empty() {
            sqlx::query("delete from ligne_document where id = any($1)")
                .bind(&retirees)
                .execute(pool)
                .await?;
            detail.push(json!({ "document": doc, "lignes_retirees": retirees }));
            touchee = true;
        }
        if touchee {
            changees.push(doc);
        }
    }
    if !changees.is_empty() {
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "lignes relues contre le texte imprimé", "documents": changees,
                    "detail": detail.iter().take(200).collect::<Vec<_>>() }),
        )
        .await?;
        for id in &changees {
            if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
                tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
            }
            gmflow_core::rapprochement::recalculer(pool, *id).await?;
        }
    }
    Ok(changees.len())
}

#[derive(sqlx::FromRow)]
struct LigneTaxeTva {
    id: i64,
    reference: Option<String>,
    designation: Option<String>,
    quantite: Option<Decimal>,
    prix_unitaire_ht: Option<Decimal>,
    montant_ht: Option<Decimal>,
    taux_tva: Option<Decimal>,
    deee_ht: Option<Decimal>,
    ecomob_ht: Option<Decimal>,
}

/// Pièces lues avant 0.25.1 qui impriment une taxe par unité sous l'article (taxe sucre, LIDIS)
/// ou un code TVA par ligne traduit par le tableau « Ventilation / code TVA » : la taxe passe
/// dans le prix d'achat et le montant de la ligne (et sort des montants annexes), le taux du code
/// est noté sur la ligne (`verif_texte::taxes_unitaires`, `tva_par_code`). Au démarrage du
/// worker, sans Claude, sur le texte gardé ; pièces pas encore validées ni parties, jamais une
/// ligne corrigée à la main (la pièce entière est alors laissée). Rend le nombre de pièces
/// changées.
pub async fn corriger_taxes_et_tva(pool: &PgPool) -> anyhow::Result<usize> {
    let docs: Vec<(i64, String, Option<Decimal>, Option<Decimal>)> = sqlx::query_as(
        r#"select d.id, d.texte, d.annexes_ht, d.montant_tva
           from document d
           where d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl') and d.texte is not null
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and not exists (select 1 from ligne_document l
                             where l.document_id = d.id and l.corrigee_le is not null)
             and (d.texte ~* '(^|\n)\s*taxe\s*:'
                  or (d.texte ~* 'code\s*(de\s*)?tva'
                      and exists (select 1 from ligne_document l
                                  where l.document_id = d.id and l.taux_tva is null)))
           order by d.id"#,
    )
    .fetch_all(pool)
    .await?;
    let mut changees: Vec<i64> = Vec::new();
    for (doc, texte, annexes, tva) in docs {
        let rows: Vec<LigneTaxeTva> = sqlx::query_as(
            r#"select id, reference, designation, quantite, prix_unitaire_ht, montant_ht,
                      taux_tva, deee_ht, ecomob_ht
               from ligne_document where document_id = $1 order by rang"#,
        )
        .bind(doc)
        .fetch_all(pool)
        .await?;
        let mut lignes: Vec<extraction::Ligne> = rows
            .iter()
            .map(|r| extraction::Ligne {
                reference: r.reference.clone(),
                designation: r.designation.clone(),
                quantite: r.quantite,
                prix_unitaire_ht: r.prix_unitaire_ht,
                montant_ht: r.montant_ht,
                taux_tva: r.taux_tva,
                deee_ht: r.deee_ht,
                ecomob_ht: r.ecomob_ht,
                ..Default::default()
            })
            .collect();
        let taxes = lect::verif_texte::taxes_unitaires(&mut lignes, &texte);
        let annexes = if taxes > Decimal::ZERO {
            annexes.map(|a| (a - taxes).max(Decimal::ZERO))
        } else {
            annexes
        };
        lect::verif_texte::tva_par_code(
            &mut lignes,
            &texte,
            lect::verif_texte::Totaux {
                annexes_ht: annexes,
                tva,
                ..Default::default()
            },
        );
        if lignes.iter().all(|l| l.ajustements.est_vide()) {
            continue;
        }
        let mut tx = pool.begin().await?;
        for (r, l) in rows.iter().zip(&lignes) {
            if l.ajustements.est_vide() {
                continue;
            }
            sqlx::query(
                "update ligne_document set prix_unitaire_ht = $2, montant_ht = $3, taux_tva = $4,
                        ajustements = ajustements || $5
                 where id = $1",
            )
            .bind(r.id)
            .bind(l.prix_unitaire_ht)
            .bind(l.montant_ht)
            .bind(l.taux_tva)
            .bind(serde_json::to_value(&l.ajustements)?)
            .execute(&mut *tx)
            .await?;
        }
        if taxes > Decimal::ZERO {
            sqlx::query("update document set annexes_ht = $2::numeric(14, 2) where id = $1")
                .bind(doc)
                .bind(annexes.filter(|a| *a > Decimal::ZERO))
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        changees.push(doc);
    }
    if !changees.is_empty() {
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "taxes par unité dans le prix, taux de TVA par code",
                    "documents": changees }),
        )
        .await?;
        for id in &changees {
            if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
                tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
            }
            gmflow_core::rapprochement::recalculer(pool, *id).await?;
        }
    }
    Ok(changees.len())
}

/// Ligne lue pour `corriger_gencods_et_references` : id, référence, désignation, gencod,
/// corrigée à la main.
type LigneCode = (i64, Option<String>, Option<String>, Option<String>, bool);

/// Pièces lues avant 0.25.3 sur le texte d'un PDF : gencod à la clé fausse que le texte imprime
/// à un ou deux chiffres près (CODICO), référence qui n'est qu'un extrait du gencod alors que la
/// désignation commence par le code article (GLAMA) — `verif_texte::gencod_imprime`,
/// `reference_de_la_designation`. Seuls la référence et le gencod changent (ni montant, ni
/// dépôt) : pièces validées comprises, jamais une ligne corrigée à la main. Rend le nombre de
/// pièces changées.
pub async fn corriger_gencods_et_references(pool: &PgPool) -> anyhow::Result<usize> {
    let docs: Vec<(i64, String)> = sqlx::query_as(
        r#"select d.id, d.texte
           from document d
           where d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl') and d.texte is not null
             and d.voie <> 'tableur'
             and exists (select 1 from ligne_document l
                         where l.document_id = d.id and l.corrigee_le is null
                           and ((btrim(l.reference) ~ '^[0-9]{1,6}$'
                                 and position(btrim(l.reference) in l.gencod) > 0
                                 and l.designation ~ '^\s*[A-Za-z0-9][A-Za-z0-9._/-]{2,}\s+-\s')
                                -- EAN-13 à la clé fausse.
                                or (l.gencod ~ '^[0-9]{13}$'
                                    and (10 - (select sum(substr(l.gencod, i, 1)::int
                                                          * case when i % 2 = 0 then 3 else 1 end)
                                               from generate_series(1, 12) i) % 10) % 10
                                        <> substr(l.gencod, 13, 1)::int)))
           order by d.id"#,
    )
    .fetch_all(pool)
    .await?;
    let mut changees: Vec<i64> = Vec::new();
    for (doc, texte) in docs {
        let rows: Vec<LigneCode> = sqlx::query_as(
            "select id, reference, designation, gencod, corrigee_le is not null
                 from ligne_document where document_id = $1 order by rang",
        )
        .bind(doc)
        .fetch_all(pool)
        .await?;
        let mut lignes: Vec<extraction::Ligne> = rows
            .iter()
            .map(|(_, r, d, g, _)| extraction::Ligne {
                reference: r.clone(),
                designation: d.clone(),
                gencod: g.clone(),
                ..Default::default()
            })
            .collect();
        let n = lect::verif_texte::gencod_imprime(&mut lignes, &texte)
            + lect::verif_texte::reference_de_la_designation(&mut lignes);
        if n == 0 {
            continue;
        }
        let mut change = false;
        let mut tx = pool.begin().await?;
        for ((id, r, _, g, corrigee), l) in rows.iter().zip(&lignes) {
            if *corrigee || (l.reference == *r && l.gencod == *g) {
                continue;
            }
            sqlx::query(
                "update ligne_document set reference = $2, gencod = $3,
                        ajustements = ajustements || $4
                 where id = $1",
            )
            .bind(id)
            .bind(&l.reference)
            .bind(&l.gencod)
            .bind(serde_json::to_value(&l.ajustements)?)
            .execute(&mut *tx)
            .await?;
            change = true;
        }
        tx.commit().await?;
        if change {
            changees.push(doc);
        }
    }
    if !changees.is_empty() {
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "gencod imprimé, référence en tête de la désignation",
                    "documents": changees }),
        )
        .await?;
        for id in &changees {
            gmflow_core::rapprochement::recalculer(pool, *id).await?;
        }
    }
    Ok(changees.len())
}

/// Motif de la relecture des tableurs aux reliquats lus comme livrés (0.27.3).
const MOTIF_RELIQUATS: &str = "reliquats lus comme livrés (0.27.3)";

/// Tableurs lus avant 0.27.3 dont les reliquats (« ON BACK ORDER », Puckator) comptaient comme des
/// articles livrés : une ligne gardée ne se trouve que dans la partie non livrée. Relus une fois,
/// aux mêmes conditions que `relire_tableurs_prix_net`. Rend leur nombre.
pub async fn relire_tableurs_reliquats(pool: &PgPool) -> anyhow::Result<usize> {
    let pieces: Vec<(i64, String, Vec<String>)> = sqlx::query_as(
        r#"select x.id, x.texte,
                array(select btrim(coalesce(l.gencod, l.reference)) from ligne_document l
                      where l.document_id = x.id
                        and length(btrim(coalesce(l.gencod, l.reference))) >= 4)
         from document x join document f on f.id = coalesce(x.detail_de, x.id)
         where x.voie = 'tableur' and x.type in ('facture', 'avoir', 'bl')
           and (x.etat = 'lu' or (x.detail_de is not null and x.etat = 'ignore'))
           and f.etat = 'lu'
           and (x.detail_de is not null
                or (f.verifie_le is null
                    and coalesce(f.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')))
           and not exists (select 1 from ligne_document l
                           where l.document_id = f.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                           and j.objet_type = 'document' and j.objet_id = x.id::text
                           and j.details->>'motif' = $1)
           and x.texte ~* '(back ?order|reliquat|livrer)'
         order by x.id"#,
    )
    .bind(MOTIF_RELIQUATS)
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for (id, texte, codes) in pieces {
        let Some((livre, reliquats)) =
            gmflow_core::lecture::tableau_articles::separer_reliquats(&texte)
        else {
            continue;
        };
        if !codes
            .iter()
            .any(|c| reliquats.contains(c.as_str()) && !livre.contains(c.as_str()))
        {
            continue;
        }
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": MOTIF_RELIQUATS }),
        )
        .await?;
        n += 1;
    }
    Ok(n)
}

/// Motif de la relecture des tableurs au détail de lot en lignes ou aux intitulés décalés (0.25.3).
const MOTIF_LOTS_DECALES: &str = "détail des lots, intitulés décalés (0.25.3)";

/// Tableurs lus avant 0.25.3 : détail d'un lot lu en articles de plus (TENDANCE : référence qui
/// prolonge celle de la ligne d'avant, montant calculé), ou référence vide et code article pris
/// pour la désignation (GLAMA « Détail des articles », intitulés décalés). Relus une fois, sans
/// Claude, aux mêmes conditions que `relire_tableurs_prix_net`. Rend leur nombre.
pub async fn relire_tableurs_lots_decales(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        r#"select x.id
         from document x join document f on f.id = coalesce(x.detail_de, x.id)
         where x.voie = 'tableur' and x.type in ('facture', 'avoir', 'bl')
           and (x.etat = 'lu' or (x.detail_de is not null and x.etat = 'ignore'))
           and f.etat = 'lu'
           and (x.detail_de is not null
                or (f.verifie_le is null
                    and coalesce(f.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')))
           and not exists (select 1 from ligne_document l
                           where l.document_id = f.id and l.corrigee_le is not null)
           and not exists (select 1 from journal j where j.action = 'relecture_tableur'
                           and j.objet_type = 'document' and j.objet_id = x.id::text
                           and j.details->>'motif' = $1)
           and (exists (select 1 from ligne_document a join ligne_document b
                          on b.document_id = a.document_id and b.rang = a.rang + 1
                        where a.document_id = x.id and length(btrim(a.reference)) >= 4
                          and btrim(b.reference) like btrim(a.reference) || '_%'
                          and b.ajustements @> '[{"regle": "montant_calcule"}]')
                or (select count(*) filter (where coalesce(btrim(l.reference), '') = ''
                                              and btrim(l.designation) !~ '\s')
                           * 2 > count(*)
                    from ligne_document l where l.document_id = x.id))
         order by x.id"#,
    )
    .bind(MOTIF_LOTS_DECALES)
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_tableur",
            "document",
            Some(id.to_string()),
            json!({ "motif": MOTIF_LOTS_DECALES }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Lignes lues avant 0.13.2, rattrapées au démarrage (jamais une ligne corrigée à la main) :
/// - référence d'un composant de présentoir précédée d'une flèche (« ---->8621295 ») ;
/// - avoir aux lignes en négatif : lignes (et totaux) remis en positif ;
/// - lignes sans montant d'une pièce dont le HT s'explique par quantité × prix
///   (`rapprochement::completer_montants_lignes`).
///
/// Les pièces pas encore validées sont contrôlées et rapprochées de nouveau. Chaque règle est
/// notée au journal (`rattrapage`). Rend le nombre de pièces changées.
pub async fn rattraper_lignes(pool: &PgPool) -> anyhow::Result<usize> {
    let mut docs: Vec<i64> = Vec::new();
    // Flèches : la référence seule.
    let fleches: Vec<(i64, i64, String)> = sqlx::query_as(
        r#"select id, document_id, reference from ligne_document
           where corrigee_le is null and reference ~ '^\s*[-=][-= ]*>'"#,
    )
    .fetch_all(pool)
    .await?;
    let mut changees = Vec::new();
    for (id, doc, r) in &fleches {
        if let Some(nette) = extraction::reference_sans_fleche(r) {
            sqlx::query("update ligne_document set reference = $2 where id = $1")
                .bind(id)
                .bind(&nette)
                .execute(pool)
                .await?;
            changees.push(*doc);
        }
    }
    if !changees.is_empty() {
        changees.sort_unstable();
        changees.dedup();
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "référence sans flèche", "documents": changees }),
        )
        .await?;
        docs.extend(&changees);
    }
    // Avoirs aux lignes en négatif.
    let avoirs: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.type = 'avoir' and d.etat = 'lu'
           and (select sum(l.montant_ht) from ligne_document l where l.document_id = d.id) < 0
           and not exists (select 1 from ligne_document l
                           where l.document_id = d.id and l.corrigee_le is not null)",
    )
    .fetch_all(pool)
    .await?;
    for id in &avoirs {
        sqlx::query(
            "update ligne_document set montant_ht = -montant_ht, quantite = abs(quantite),
                    prix_unitaire_ht = abs(prix_unitaire_ht), colis = abs(colis)
             where document_id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
        sqlx::query(
            "update document set montant_ht = abs(montant_ht), montant_tva = abs(montant_tva),
                    montant_ttc = abs(montant_ttc)
             where id = $1",
        )
        .bind(id)
        .execute(pool)
        .await?;
    }
    if !avoirs.is_empty() {
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "avoir en positif", "documents": avoirs }),
        )
        .await?;
        docs.extend(&avoirs);
    }
    // Lignes sans montant.
    let a_completer: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.etat in ('lu', 'ignore') and d.montant_ht is not null
           and exists (select 1 from ligne_document l where l.document_id = d.id
                       and l.montant_ht is null and l.corrigee_le is null
                       and l.prix_unitaire_ht is not null
                       and (l.quantite is not null or (l.colis is not null and l.pcb is not null)))
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    let mut completes = Vec::new();
    {
        let mut c = pool.acquire().await?;
        for id in &a_completer {
            if gmflow_core::rapprochement::completer_montants_lignes(&mut c, *id).await? > 0 {
                completes.push(*id);
            }
        }
    }
    if !completes.is_empty() {
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "montants de ligne calculés", "documents": completes }),
        )
        .await?;
        docs.extend(&completes);
    }
    docs.sort_unstable();
    docs.dedup();
    let a_revoir: Vec<i64> = sqlx::query_scalar(
        "select id from document where id = any($1) and etat = 'lu' and verifie_le is null
           and coalesce(statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    for id in &a_revoir {
        if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
            tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
        gmflow_core::rapprochement::recalculer(pool, *id).await?;
    }
    Ok(docs.len())
}

/// Lignes lues avant le contrôle des quantités (`Ligne::recaler_quantite_entiere`) : article
/// vendu à la pièce avec une quantité non entière, ou égale au montant de la ligne (colonne du
/// montant prise pour la quantité), colis ou PCB non entiers, colis × PCB qui ne donne pas la
/// quantité (`Ligne::accorder_colis`). Recalées au démarrage du worker
/// sans Claude, puis les pièces sont contrôlées et rapprochées de nouveau. Seulement les pièces
/// pas encore validées ni parties, et jamais une ligne corrigée à la main ; chaque changement
/// est noté au journal (`rattrapage`). Rend le nombre de pièces changées.
pub async fn recaler_quantites_lues(pool: &PgPool) -> anyhow::Result<usize> {
    let lignes = sqlx::query!(
        r#"select l.id, l.document_id, l.reference, l.designation, l.quantite, l.unite,
                  l.prix_unitaire_ht as prix, l.montant_ht as montant, l.colis, l.pcb,
                  l.remise_taux as remise
           from ligne_document l join document d on d.id = l.document_id
           where d.etat = 'lu' and d.type in ('facture', 'avoir', 'bl')
             and d.verifie_le is null
             and coalesce(d.statut_depot, 'a_verifier') in ('a_verifier', 'pret', 'doublon')
             and l.corrigee_le is null
             and (l.quantite <> trunc(l.quantite) or l.quantite = l.montant_ht
                  or l.colis <> trunc(l.colis) or l.pcb <> trunc(l.pcb)
                  or l.colis * l.pcb <> l.quantite)
           order by l.document_id, l.rang"#
    )
    .fetch_all(pool)
    .await?;
    let mut docs = Vec::new();
    let mut changes: Vec<serde_json::Value> = Vec::new();
    for r in lignes {
        let avant = (r.quantite, r.colis, r.pcb);
        let mut l = extraction::Ligne {
            reference: r.reference,
            designation: r.designation,
            quantite: r.quantite,
            unite: r.unite,
            prix_unitaire_ht: r.prix,
            montant_ht: r.montant,
            colis: r.colis,
            pcb: r.pcb,
            remise_taux: r.remise,
            ..Default::default()
        };
        let recalee = l.recaler_quantite_entiere();
        if !(l.accorder_colis() || recalee) {
            continue;
        }
        sqlx::query!(
            "update ligne_document set quantite = $2, colis = $3, pcb = $4,
                    ajustements = ajustements || $5
             where id = $1",
            r.id,
            l.quantite,
            l.colis,
            l.pcb,
            serde_json::to_value(&l.ajustements)?
        )
        .execute(pool)
        .await?;
        changes.push(json!({
            "document": r.document_id, "ligne": r.id,
            "avant": { "quantite": avant.0, "colis": avant.1, "pcb": avant.2 },
            "apres": { "quantite": l.quantite, "colis": l.colis, "pcb": l.pcb },
        }));
        if docs.last() != Some(&r.document_id) {
            docs.push(r.document_id);
        }
    }
    // Trace de ce que le rattrapage a changé (au plus 200 lignes détaillées).
    if !changes.is_empty() {
        let n = changes.len();
        changes.truncate(200);
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            None,
            json!({ "regle": "quantités recalées", "lignes": n, "detail": changes }),
        )
        .await?;
    }
    for id in &docs {
        if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
            tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
        gmflow_core::rapprochement::recalculer(pool, *id).await?;
    }
    Ok(docs.len())
}

/// Lectures par tranches marquées « incomplètes » pour des pages sans aucun article alors que
/// les lignes lues font le total HT (avant 0.12.1 : conditions de vente, récapitulatif en fin de
/// facture). La mention « lecture incomplète » est retirée. Rend le nombre de pièces revues.
pub async fn revoir_pages_sans_articles(pool: &PgPool) -> anyhow::Result<usize> {
    let docs: Vec<(i64, Option<String>)> = sqlx::query_as(
        r#"select id, message from document
           where etat = 'lu' and confiance->'tranches'->>'complet' = 'false'
             and confiance->'tranches'->'verifie' ? 'somme_ht'
             and not exists (select 1 from jsonb_array_elements_text(confiance->'tranches'->'raisons') r
                             where r.value !~ '^pages? [0-9 àet,]+ non lues?$')"#,
    )
    .fetch_all(pool)
    .await?;
    for (id, message) in &docs {
        let message = message.clone().and_then(|m| {
            let debut = "Lecture à vérifier : ";
            let reste = m.strip_prefix(debut)?;
            let gardees: Vec<&str> = reste
                .trim_end_matches('.')
                .split(" ; ")
                .filter(|a| !a.starts_with("lecture incomplète") && !a.contains(" non lue"))
                .collect();
            (!gardees.is_empty()).then(|| format!("{debut}{}.", gardees.join(" ; ")))
        });
        sqlx::query(
            "update document set message = $2,
                    confiance = jsonb_set(jsonb_set(confiance, '{tranches,complet}', 'true'),
                                          '{tranches,raisons}', '[]')
             where id = $1",
        )
        .bind(id)
        .bind(&message)
        .execute(pool)
        .await?;
        journal::ecrire(
            pool,
            None,
            "rattrapage",
            "document",
            Some(id.to_string()),
            json!({ "regle": "pages sans article : lecture complète" }),
        )
        .await?;
        if let Err(e) = gmflow_core::depot::evaluer(pool, *id).await {
            tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
    }
    Ok(docs.len())
}

/// Pièces en erreur parce que leur texte contenait un caractère nul (Claude CLI ne se lançait
/// pas, avant 0.12.1) : relues une fois. Rend leur nombre.
pub async fn relire_textes_a_caractere_nul(pool: &PgPool) -> anyhow::Result<usize> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "select d.id from document d
         where d.etat = 'erreur'
           and exists (select 1 from appel_claude a where a.document_id = d.id
                       and a.message like '%nul byte%')
           and not exists (select 1 from journal j where j.action = 'relecture_caractere_nul'
                           and j.objet_type = 'document' and j.objet_id = d.id::text)
         order by d.id",
    )
    .fetch_all(pool)
    .await?;
    for id in &ids {
        sqlx::query(
            "update document set etat = 'a_lire', planifie_le = now(), message = null,
                    essais_lecture = 0
             where id = $1 and etat = 'erreur'",
        )
        .bind(id)
        .execute(pool)
        .await?;
        file::pousser_lecture(pool, *id, true).await?;
        journal::ecrire(
            pool,
            None,
            "relecture_caractere_nul",
            "document",
            Some(id.to_string()),
            json!({ "motif": "texte avec un caractère nul (0.12.1)" }),
        )
        .await?;
    }
    Ok(ids.len())
}

/// Message de lecture sans le « montant TTC manque », une fois le TTC calculé.
fn sans_ttc_manquant(message: Option<String>) -> Option<String> {
    const DEBUT: &str = "Lecture à vérifier : ";
    let m = message?;
    let Some(reste) = m.strip_prefix(DEBUT) else {
        return Some(m);
    };
    let gardees: Vec<&str> = reste
        .trim_end_matches('.')
        .split(" ; ")
        .filter(|a| *a != "le montant TTC manque")
        .collect();
    if gardees.is_empty() {
        None
    } else {
        Some(format!("{DEBUT}{}.", gardees.join(" ; ")))
    }
}

/// Document remis en attente (Claude indisponible) : la voie est gardée pour que la pompe
/// ne le renvoie pas avant que Claude soit de nouveau disponible.
async fn remettre(pool: &PgPool, id: i64, voie: Voie, message: &str) -> anyhow::Result<()> {
    sqlx::query!(
        "update document set etat = 'a_lire', voie = $2, message = $3, pris_le = null where id = $1",
        id,
        voie.code(),
        message
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Essais de suite en échec technique (délai dépassé, panne) avant que le document passe en
/// erreur, au lieu d'être relancé toutes les 30 minutes sans fin.
pub const ESSAIS_PANNE_MAX: i32 = 3;

/// Appel de lecture en échec technique. Refus (limite d'usage, jeton refusé) : le document
/// attend la reprise, sans compter d'essai. Délai dépassé ou panne : un essai de plus ; au
/// `ESSAIS_PANNE_MAX`e, erreur avec une phrase lisible (le détail part au journal).
async fn apres_panne(
    pool: &PgPool,
    id: i64,
    voie: Voie,
    e: &ErreurClaude,
) -> anyhow::Result<Lecture> {
    if claude::refus(e).is_none() {
        let n = sqlx::query_scalar!(
            "update document set essais_lecture = essais_lecture + 1 where id = $1
             returning essais_lecture",
            id
        )
        .fetch_one(pool)
        .await?;
        if n >= ESSAIS_PANNE_MAX {
            tracing::warn!(document = id, essais = n, erreur = %e, "lecture abandonnée après des pannes");
            return Ok(Lecture::Echec(Lu {
                etat: "erreur",
                voie: Some(voie.code()),
                message: Some(message_abandon(n, e)),
                confiance: json!({}),
                ..Default::default()
            }));
        }
    }
    remettre(pool, id, voie, &message_echec(pool, e).await).await?;
    Ok(Lecture::Reportee)
}

/// Phrase d'un document abandonné après `n` pannes.
fn message_abandon(n: i32, e: &ErreurClaude) -> String {
    let cause = match e {
        ErreurClaude::Delai(_) => "Claude n’a pas répondu à temps (délai dépassé)",
        _ => "Claude était en panne ou injoignable",
    };
    format!("Lecture abandonnée après {n} essais : {cause}. Relancez la lecture pour réessayer.")
}

/// Reprend le résultat d'un document au contenu identique déjà lu. Rend vrai si c'est fait.
async fn reprendre_identique(pool: &PgPool, id: i64, sha: &[u8]) -> anyhow::Result<bool> {
    let Some(source) = sqlx::query_scalar!(
        "select id from document where sha256 = $1 and id <> $2 and etat in ('lu', 'ignore')
           and copie_de is null order by lu_le limit 1",
        sha,
        id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "update document d set (etat, voie, message, type, societe_id, fournisseur_nom,
            fournisseur_siret, fournisseur_tva, numero, date_document, numero_commande, montant_ht,
            montant_tva, montant_ttc, confiance, texte, resultat, modele, effort, numeros_bl,
            lignes_lues, fournisseur_groupe, fournisseur_entite, remise_ht, remise_taux,
            annexes_ht, magasin_verifie_le, magasin_erreur, date_echeance) =
          (select s.etat, s.voie, s.message, s.type, s.societe_id, s.fournisseur_nom,
            s.fournisseur_siret, s.fournisseur_tva, s.numero, s.date_document, s.numero_commande,
            s.montant_ht, s.montant_tva, s.montant_ttc, s.confiance, s.texte, s.resultat, s.modele,
            s.effort, s.numeros_bl, s.lignes_lues, s.fournisseur_groupe, s.fournisseur_entite,
            s.remise_ht, s.remise_taux, s.annexes_ht, s.magasin_verifie_le, s.magasin_erreur,
            s.date_echeance
            from document s where s.id = $2),
          copie_de = $2, pris_le = null, lu_le = now(), essais_lecture = 0, ecartement = null
         where d.id = $1",
        id,
        source
    )
    .execute(&mut *tx)
    .await?;
    // Original écarté comme rappel dans son mail : cette copie se juge sur le sien.
    sqlx::query(
        "update document d set etat = 'lu' from document s
         where d.id = $1 and s.id = $2 and s.etat = 'ignore' and s.ecartement->>'motif' = 'relance'",
    )
    .bind(id)
    .bind(source)
    .execute(&mut *tx)
    .await?;
    sqlx::query!("delete from ligne_document where document_id = $1", id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "insert into ligne_document (document_id, rang, reference, designation, quantite, unite,
                                     prix_unitaire_ht, montant_ht, gencod, colis, pcb, remise_taux,
                                     taux_tva, deee_ht, ecomob_ht, pv_conseille, magasin,
                                     corrigee_le, corrigee_par, ajustements, enfants)
         select $1, rang, reference, designation, quantite, unite, prix_unitaire_ht, montant_ht,
                gencod, colis, pcb, remise_taux, taux_tva, deee_ht, ecomob_ht, pv_conseille, magasin,
                corrigee_le, corrigee_par, ajustements, enfants
         from ligne_document where document_id = $2",
        id,
        source
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

fn confiance_xml(societe_trouvee: bool) -> Value {
    json!({
        "type": 1.0, "societe": if societe_trouvee { 1.0 } else { 0.0 }, "fournisseur": 1.0,
        "numero": 1.0, "date": 1.0, "montants": 1.0
    })
}

fn lu_depuis_xml(
    voie: Voie,
    d: lect::xml::DonneesXml,
    texte: Option<String>,
    soc: &[SocieteRef],
) -> Lu {
    let societe_id = societe::pour_acheteur(&d.acheteur, soc)
        .or_else(|| texte.as_deref().and_then(|t| societe::dans_texte(t, soc)));
    Lu {
        etat: "lu",
        voie: Some(voie.code()),
        type_doc: Some(d.type_doc.clone()),
        societe_id,
        fournisseur: extraction::Fournisseur {
            nom: d.vendeur.nom.clone(),
            siret: d.vendeur.siret.clone(),
            tva: d.vendeur.tva.clone(),
            ..Default::default()
        },
        numero: d.numero.clone(),
        date: d.date.as_deref().and_then(extraction::date),
        echeance: d.echeance.as_deref().and_then(extraction::date),
        commande: d.numero_commande.clone(),
        ht: d.montant_ht,
        tva: d.montant_tva,
        ttc: d.montant_ttc,
        remise_ht: d.remise_ht.map(|m| m.abs()),
        annexes_ht: d.annexes_ht.map(|m| m.abs()),
        confiance: confiance_xml(societe_id.is_some()),
        lignes: d.lignes.clone(),
        numeros_bl: d.numeros_bl.clone(),
        lignes_lues: true,
        lignes_tronquees: d.lignes_tronquees,
        texte,
        resultat: serde_json::to_value(&d).ok(),
        ..Default::default()
    }
}

/// Vrai si le document s'intitule « Liste de colisage » ou « Packing list » (titre dans le haut
/// de la première page ou de la première feuille).
fn liste_de_colisage(texte: &str) -> bool {
    let debut: String = texte.chars().take(600).collect::<String>().to_lowercase();
    debut.contains("liste de colisage") || debut.contains("packing list")
}

fn lu_depuis_extraction(
    voie: Voie,
    e: Extraction,
    societe_code: Option<i64>,
    texte_code: Option<String>,
    reglage: &reglages::Reglage,
) -> Lu {
    let mut confiance = serde_json::to_value(&e.confiance).unwrap_or_default();
    if societe_code.is_some() {
        confiance["societe"] = json!(1.0);
    }
    if !e.montants_calcules.is_empty() {
        confiance["montants_calcules"] = json!(e.montants_calcules);
    }
    // Les lignes sont gardées dans leur table, pas en double dans le résultat brut.
    let resultat = serde_json::to_value(&e).ok().map(|mut v| {
        v["lignes"] = json!(e.lignes.len());
        v
    });
    // Seuls les factures, avoirs et BL servent : relance, devis, autre sont ignorés.
    let garde = matches!(e.r#type.as_str(), "facture" | "avoir" | "bl");
    // Liste de colisage (« packing list » du logisticien, sans aucun prix) : le double du bon
    // de livraison, qui arrive à côté. La garder ferait un second BL pour la même livraison.
    let colisage = e.r#type == "bl"
        && texte_code.as_deref().is_some_and(liste_de_colisage)
        && e.lignes
            .iter()
            .all(|l| l.prix_unitaire_ht.is_none() && l.montant_ht.is_none());
    let garde = garde && !colisage;
    Lu {
        etat: if garde { "lu" } else { "ignore" },
        message: if colisage {
            Some(
                "liste de colisage (sans prix) : c'est le double du bon de livraison, elle n'est pas gardée"
                    .into(),
            )
        } else {
            (!garde).then(|| {
                format!(
                    "document de type « {} » : seuls les factures, avoirs et bons de livraison sont gardés",
                    e.r#type
                )
            })
        },
        voie: Some(voie.code()),
        type_doc: Some(e.r#type.clone()),
        societe_id: societe_code.or(e.societe_id),
        numero: e.numero,
        date: e.date.as_deref().and_then(extraction::date),
        echeance: e.echeance.as_deref().and_then(extraction::date),
        commande: e.numero_commande,
        ht: e.montant_ht,
        tva: e.montant_tva,
        ttc: e.montant_ttc,
        remise_ht: e.remise_ht.map(|m| m.abs()),
        remise_taux: e.remise_taux.map(|m| m.abs()),
        annexes_ht: e.annexes_ht.map(|m| m.abs()),
        fournisseur: e.fournisseur,
        confiance,
        lignes_tronquees: e.lignes_tronquees,
        lignes: e.lignes,
        numeros_bl: e.numeros_bl,
        lignes_lues: true,
        texte: texte_code.or(e.texte),
        resultat,
        modele: Some(reglage.modele.clone()),
        effort: Some(reglage.effort.clone()),
    }
}

/// Lecture gardée malgré des anomalies : elles sont notées dans le message du document.
fn avec_anomalies(mut lu: Lu, anomalies: Vec<String>) -> Lu {
    if lu.etat == "lu" && !anomalies.is_empty() {
        lu.message = Some(format!("Lecture à vérifier : {}.", anomalies.join(" ; ")));
    }
    lu
}

/// Réglages du CLI pour une lecture avec fichier : l'outil Read refuse tout chemin hors du
/// dossier de travail, quel que soit le mode de permission.
pub const REGLAGES_LECTURE: &str =
    r#"{"permissions":{"blockReadsOutsideWorkingDirectories":true}}"#;

/// Un appel de lecture. `Ok(Err(..))` : réponse reçue mais non conforme.
#[allow(clippy::too_many_arguments)]
async fn appel_lecture(
    ctx: &Contexte,
    document_id: i64,
    tache: &str,
    reglage: &reglages::Reglage,
    prompt: &str,
    avec_fichier: Option<&std::path::Path>,
    transcription: bool,
    acces: &claude::Acces,
) -> Result<Result<Extraction, ErreurExtraction>, ErreurClaude> {
    let schema = extraction::schema(transcription).to_string();
    let mut args: Vec<&str> = vec![
        "--json-schema",
        &schema,
        "--system-prompt",
        extraction::PROMPT_SYSTEME,
        "--strict-mcp-config",
        "--disable-slash-commands",
    ];
    if avec_fichier.is_some() {
        // Read limité au dossier jetable de la pièce (dossier de travail du CLI) : une pièce
        // piégée ne fait pas lire au modèle les fichiers du worker (`/proc/…/environ`, clés).
        // `dontAsk` refuse tout ce qui n'est pas autorisé au lieu de demander.
        args.extend([
            "--tools",
            "Read",
            "--allowedTools",
            "Read(./**)",
            "--permission-mode",
            "dontAsk",
            "--settings",
            REGLAGES_LECTURE,
        ]);
    } else {
        args.extend(["--tools", ""]);
    }
    let mut a = Appel::avec_acces(tache, &reglage.modele, prompt, acces);
    a.effort = Some(&reglage.effort);
    a.args_en_plus = &args;
    a.dossier = avec_fichier;
    a.delai = claude::DELAI_LECTURE;
    a.document_id = Some(document_id);
    let sortie = claude::lancer(&ctx.pool, &ctx.config.claude_bin, &a).await?;
    let societes = societes(&ctx.pool).await.unwrap_or_default();
    Ok(extraction::depuis_reponse(&sortie.json, &societes))
}

pub(crate) async fn noter_utilisation(pool: &PgPool) {
    let quand = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    let _ = sqlx::query!(
        "update parametre set valeur = jsonb_set(valeur, '{utilise_le}', to_jsonb($1::text))
         where cle = $2 and jsonb_typeof(valeur) = 'object'",
        quand,
        parametre::CLAUDE_ETAT
    )
    .execute(pool)
    .await;
}

pub async fn lire(
    ctx: &Contexte,
    document_id: i64,
    forcer: bool,
    approfondie: bool,
    hors_quota: bool,
) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let Some(doc) = sqlx::query_as!(
        Entree,
        r#"update document d set etat = 'en_cours', pris_le = now()
         from piece_jointe p left join piece_jointe s on s.id = p.source_id, mail m
         where d.id = $1 and d.etat = 'a_lire' and p.id = d.piece_jointe_id and m.id = d.mail_id
         returning d.sha256, p.id as piece_id, d.mail_id, p.nom, p.type_mime,
                   coalesce(s.rang, p.rang) as "rang!", p.page_debut, p.page_fin, m.chemin_eml,
                   m.expediteur, m.objet, m.corps_texte as corps"#,
        document_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(());
    };
    let resultat = lire_pris(ctx, document_id, forcer, approfondie, hors_quota, doc).await;
    if resultat.is_ok() {
        apres_lecture(ctx, document_id).await;
    }
    if let Err(e) = &resultat {
        // Erreur imprévue (fichier absent, base) : le document est marqué en erreur, pas bloqué.
        let _ = sqlx::query!(
            "update document set etat = 'erreur', message = $2, pris_le = null, lu_le = now()
             where id = $1 and etat = 'en_cours'",
            document_id,
            format!("{e:#}")
        )
        .execute(pool)
        .await;
    }
    resultat
}

/// Après une lecture : fiche fournisseur, contrôles et statut de dépôt, puis rapprochement
/// des BL et des factures. Une erreur ici ne remet pas la lecture en cause : elle est
/// journalisée, et la fiche du document permet de relancer les contrôles.
pub async fn apres_lecture(ctx: &Contexte, document_id: i64) {
    // Appel à facture TTM : rangé dans Facturation, ni fournisseur, ni contrôles de dépôt, ni rapprochement.
    if let Ok(Some(t)) = sqlx::query_scalar!("select type from document where id = $1", document_id)
        .fetch_optional(&ctx.pool)
        .await
        && t.as_deref() == Some(gmflow_core::facturation::ttm::TYPE_DOCUMENT)
    {
        appel::ranger(ctx, document_id).await;
        return;
    }
    let etat = sqlx::query_scalar!("select etat from document where id = $1", document_id)
        .fetch_optional(&ctx.pool)
        .await;
    if !matches!(etat, Ok(Some(ref e)) if e == "lu") {
        // Relu en erreur ou ignoré : ses liens automatiques tombent.
        if let Err(e) = gmflow_core::rapprochement::recalculer(&ctx.pool, document_id).await {
            tracing::warn!(document = document_id, erreur = ?e, "rapprochement impossible");
        }
        // Lettre de relance : le mail demande une réponse, ses factures sont des rappels.
        let lettre = sqlx::query_scalar::<_, i64>(
            "select mail_id from document where id = $1 and etat = 'ignore' and type = 'relance'",
        )
        .bind(document_id)
        .fetch_optional(&ctx.pool)
        .await;
        if let Ok(Some(mail)) = lettre
            && let Err(e) = crate::relances::apres_lettre(ctx, mail).await
        {
            tracing::warn!(document = document_id, erreur = ?e, "relance non signalée");
        }
        return;
    }
    if let Err(e) = noter_iban(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "IBAN du document non noté");
    }
    if let Err(e) = crate::fournisseur::rattacher(ctx, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "rattachement au fournisseur impossible");
    }
    if let Err(e) = crate::tableau::garder_correspondance(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "correspondance des colonnes non gardée");
    }
    // Facture passée d'échéance jointe à une relance : un rappel, pas une facture à traiter.
    // Avant les contrôles : elle ne doit jamais partir en dépôt automatique.
    match crate::relances::verifier(ctx, document_id).await {
        Ok(crate::relances::Verdict::Relance) => {
            if let Err(e) = gmflow_core::rapprochement::recalculer(&ctx.pool, document_id).await {
                tracing::warn!(document = document_id, erreur = ?e, "rapprochement impossible");
            }
            return;
        }
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(document = document_id, erreur = ?e, "vérification de relance impossible")
        }
    }
    // Tableur au même n° qu'une facture PDF : il en devient le détail (ses lignes passent dans
    // la facture). La facture PDF est alors recontrôlée et rapprochée de nouveau.
    match gmflow_core::detail::rattacher(&ctx.pool, document_id).await {
        Ok(Some(f)) if f != document_id => apres_detail(&ctx.pool, f, true).await,
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(document = document_id, erreur = ?e, "rattachement du détail Excel impossible")
        }
    }
    if let Err(e) = gmflow_core::depot::evaluer_et_deposer(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "contrôles avant dépôt impossibles");
    }
    // BL reçu en plusieurs exemplaires : un seul reste, avant de chercher sa facture.
    if let Err(e) = gmflow_core::doubles_bl::ranger(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "doubles de BL non rangés");
    }
    if let Err(e) = gmflow_core::rapprochement::recalculer(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "rapprochement impossible");
    }
    if let Err(e) = crate::serveur_api::demander_verification_bl(&ctx.pool, document_id).await {
        tracing::warn!(document = document_id, erreur = ?e, "recherche des articles au magasin impossible");
    }
}

/// Facture dont les lignes viennent de changer (détail Excel rattaché) : contrôles (avec ou
/// sans dépôt automatique), rapprochement, recherche des articles au magasin.
pub async fn apres_detail(pool: &PgPool, facture: i64, deposer: bool) {
    let r = if deposer {
        gmflow_core::depot::evaluer_et_deposer(pool, facture).await
    } else {
        gmflow_core::depot::evaluer(pool, facture).await
    };
    if let Err(e) = r {
        tracing::warn!(document = facture, erreur = ?e, "contrôles avant dépôt impossibles");
    }
    if let Err(e) = gmflow_core::rapprochement::recalculer(pool, facture).await {
        tracing::warn!(document = facture, erreur = ?e, "rapprochement impossible");
    }
    if let Err(e) = crate::serveur_api::demander_verification_bl(pool, facture).await {
        tracing::warn!(document = facture, erreur = ?e, "recherche des articles au magasin impossible");
    }
}

/// IBAN et BIC lus (clé vérifiée), avant les contrôles.
async fn noter_iban(pool: &PgPool, document_id: i64) -> anyhow::Result<()> {
    let mut conn = pool.acquire().await?;
    gmflow_core::iban::noter_lecture(&mut conn, document_id).await?;
    Ok(())
}

/// Ce que la lecture a appris du fournisseur probable (exemple de pièce validée, champs souvent
/// corrigés) et format habituel de ses BL, à ajouter au prompt.
async fn exemples_pour(pool: &PgPool, id: i64, expediteur: &str, texte: Option<&str>) -> String {
    match crate::fournisseur::pre_identifier(pool, expediteur, texte).await {
        Ok(Some(f)) => {
            let mut s = crate::fournisseur::exemples(pool, id, f, texte)
                .await
                .unwrap_or_default();
            if let Ok(Some(format)) =
                sqlx::query_scalar!("select format_bl from fournisseur where id = $1", f)
                    .fetch_one(pool)
                    .await
                && !format.trim().is_empty()
            {
                s.push_str(&format!(
                    "\nFormat habituel des bons de livraison de ce fournisseur : {}\n",
                    format.trim()
                ));
            }
            s
        }
        _ => String::new(),
    }
}

struct Entree {
    sha256: Vec<u8>,
    piece_id: i64,
    mail_id: i64,
    nom: String,
    type_mime: String,
    /// Rang de la pièce dans le mail (celui de la pièce d'origine pour une partie découpée).
    rang: i32,
    /// Pages de la pièce d'origine, pour une partie découpée (`lecture::decoupage`).
    page_debut: Option<i32>,
    page_fin: Option<i32>,
    chemin_eml: String,
    expediteur: String,
    objet: String,
    corps: String,
}

async fn lire_pris(
    ctx: &Contexte,
    id: i64,
    forcer: bool,
    approfondie: bool,
    hors_quota: bool,
    e: Entree,
) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    if !forcer && reprendre_identique(pool, id, &e.sha256).await? {
        return Ok(());
    }
    let brut =
        tokio::fs::read(stockage::chemin_absolu(&ctx.config.fichiers, &e.chemin_eml)).await?;
    let (contenu, aiguillage) = {
        let (nom, mime, rang) = (e.nom.clone(), e.type_mime.clone(), e.rang);
        let pages = e.page_debut.zip(e.page_fin);
        tokio::task::spawn_blocking(move || -> anyhow::Result<(Vec<u8>, Aiguillage)> {
            let contenu = lect::decoupage::contenu_piece(&brut, rang, pages)?;
            let liste = eml::liste_diffusion(&brut);
            let a = lect::aiguiller(&nom, &mime, &contenu, liste);
            Ok((contenu, a))
        })
        .bornee() // C9 : analyse trop longue = pièce trop volumineuse (`garde`).
        .await?
    };
    let soc = societes(pool).await?;
    // OCR local des pages sans couche texte (scan, PDF mi-texte mi-scan) : son texte sert de
    // texte du document, le PDF reste joint à Claude. Sans OCR exploitable : comme avant.
    let voie_ocr = match &aiguillage {
        Aiguillage::Scan {
            extension: "pdf", ..
        } => Some(Voie::Scan),
        Aiguillage::Texte {
            voie: Voie::PdfTexte,
            ..
        } => Some(Voie::PdfTexte),
        _ => None,
    };
    let mut ocr = match voie_ocr {
        Some(v) => lect::ocr::completer(&lect::ocr::Outils::default(), &contenu)
            .await
            .map(|t| (v, t)),
        None => None,
    };
    // PDF de plusieurs pièces (pas déjà une partie) : découpé, chaque partie est lue à part et
    // ce document-ci devient l'origine, ignorée.
    let mut decoupe = None;
    if let Some(voie) = voie_ocr
        && e.page_debut.is_none()
    {
        let textes = match &ocr {
            Some((_, t)) => Some(t.textes_pages.clone()),
            None => {
                let c = contenu.clone();
                tokio::task::spawn_blocking(move || lect::pdf::texte_par_page(&c)).await?
            }
        };
        let origine = crate::decoupage::Origine {
            document_id: id,
            piece_id: e.piece_id,
            mail_id: e.mail_id,
            rang: e.rang,
            nom: &e.nom,
            contenu: &contenu,
            textes,
            hors_quota,
        };
        if let Some(plages) = crate::decoupage::decouper(ctx, origine).await? {
            decoupe = Some(Lu {
                etat: "ignore",
                voie: Some(voie.code()),
                message: Some(crate::decoupage::message(&plages)),
                confiance: json!({ "decoupage": plages }),
                texte: ocr.as_ref().map(|(_, t)| t.texte.clone()),
                ..Default::default()
            });
        }
    }
    // Très gros PDF (texte ou OCR) : lu en plusieurs parties (`tranches`).
    let mut par_tranches = match decoupe {
        None => {
            tranches::essayer(
                ctx,
                id,
                &e,
                &contenu,
                &aiguillage,
                ocr.as_ref(),
                &soc,
                forcer,
                approfondie,
                hors_quota,
            )
            .await?
        }
        Some(_) => None,
    };
    // Appel à facture de TTM (module Facturation) : sa propre lecture, hors factures et BL. Le
    // texte est celui de la couche texte du PDF, ou celui que l'OCR local en a tiré.
    let texte_appel = match (&aiguillage, &ocr) {
        (
            Aiguillage::Texte {
                voie: Voie::PdfTexte,
                texte,
                ..
            },
            None,
        ) => Some((Voie::PdfTexte, texte.clone())),
        // PDF avec OCR (couche texte complétée, ou scan) : le texte de l'OCR.
        (
            Aiguillage::Texte { .. }
            | Aiguillage::Scan {
                extension: "pdf", ..
            },
            Some((voie, t)),
        ) => Some((*voie, t.texte.clone())),
        _ => None,
    }
    .filter(|(_, t)| {
        decoupe.is_none() && par_tranches.is_none() && appel::a_lire(t, &e.expediteur)
    });
    let lu = match aiguillage {
        _ if decoupe.is_some() => decoupe.take().unwrap_or_default(),
        _ if par_tranches.is_some() => match par_tranches.take().flatten() {
            Some(lu) => lu,
            None => return Ok(()),
        },
        _ if texte_appel.is_some() => {
            let (voie, texte) = texte_appel.unwrap_or((Voie::PdfTexte, String::new()));
            match appel::lire(ctx, id, voie, &texte, &soc, hors_quota).await? {
                Some(lu) => lu,
                None => return Ok(()),
            }
        }
        _ if ocr.is_some() => {
            let Some((voie, t)) = ocr.take() else {
                unreachable!("OCR vérifié")
            };
            match lire_avec_ocr(
                ctx,
                id,
                voie,
                &e,
                &contenu,
                t,
                &soc,
                approfondie,
                hors_quota,
            )
            .await?
            {
                Some(lu) => lu,
                None => return Ok(()),
            }
        }
        // Fichier hors des bornes (C9) : visible comme illisible, avec la raison.
        Aiguillage::TropVolumineux(d) => Lu {
            etat: "erreur",
            message: Some(d.message()),
            confiance: json!({ "trop_volumineux": d.code() }),
            ..Default::default()
        },
        Aiguillage::Ignore(raison) => Lu {
            etat: "ignore",
            message: Some(raison),
            confiance: json!({}),
            ..Default::default()
        },
        Aiguillage::Structure {
            voie,
            donnees,
            texte,
        } => lu_depuis_xml(voie, *donnees, texte, &soc),
        Aiguillage::Texte {
            voie,
            texte,
            tronque,
        } => {
            // Tableur : lignes d'articles lues dans les cellules, Claude ne lit que l'en-tête
            // sur un extrait (sinon, voie texte inchangée).
            let tableau = match voie {
                Voie::Tableur => {
                    crate::tableau::preparer(
                        ctx,
                        id,
                        &e.expediteur,
                        &e.nom,
                        &e.type_mime,
                        &contenu,
                        hors_quota,
                    )
                    .await?
                }
                _ => None,
            };
            let (tableau, texte) = match tableau {
                Some((t, complet)) => (Some(t), complet),
                None => (None, texte),
            };
            let societe_code = societe::dans_texte(&texte, &soc);
            let mail = ContexteMail {
                expediteur: &e.expediteur,
                objet: &e.objet,
                corps: &e.corps,
                nom_fichier: &e.nom,
            };
            let lu_pour_claude = tableau
                .as_ref()
                .map_or(texte.as_str(), |t| t.extrait.as_str());
            let mut prompt = extraction::prompt(&mail, &soc, &Contenu::Texte(lu_pour_claude));
            prompt.push_str(&exemples_pour(pool, id, &e.expediteur, Some(&texte)).await);
            if let Some(t) = &tableau {
                prompt.push_str(&t.consigne());
            }
            let src = Source {
                dossier: None,
                texte: Some(&texte),
                ocr: false,
                pdf: (voie == Voie::PdfTexte).then_some(contenu.as_slice()),
                pages: None,
                approfondie,
                hors_quota,
                lignes_code: tableau.as_ref().map(|t| t.lignes.as_slice()),
            };
            match lire_par_claude(ctx, id, voie, reglages::EXTRACTION_TEXTE, &prompt, src).await? {
                Lecture::Faite(ex, reglage, mut an) => {
                    let mut lu =
                        lu_depuis_extraction(voie, ex, societe_code, Some(texte), &reglage);
                    match &tableau {
                        Some(t) => marquer_tableau(&mut lu, t, &mut an),
                        None => lu.lignes_tronquees |= tronque,
                    }
                    avec_anomalies(lu, an)
                }
                Lecture::Reportee => return Ok(()),
                Lecture::Echec(lu) => lu,
            }
        }
        Aiguillage::Scan { extension, pages } => {
            let dossier = DossierTemp::creer("gmflow-lecture")?;
            let nom_fichier = format!("document.{extension}");
            tokio::fs::write(dossier.0.join(&nom_fichier), &contenu).await?;
            let mail = ContexteMail {
                expediteur: &e.expediteur,
                objet: &e.objet,
                corps: &e.corps,
                nom_fichier: &e.nom,
            };
            let mut prompt = extraction::prompt(
                &mail,
                &soc,
                &Contenu::Fichier {
                    nom: &nom_fichier,
                    pages,
                },
            );
            prompt.push_str(&exemples_pour(pool, id, &e.expediteur, None).await);
            match lire_par_claude(
                ctx,
                id,
                Voie::Scan,
                reglages::OCR_SCAN,
                &prompt,
                Source {
                    dossier: Some(&dossier.0),
                    texte: None,
                    ocr: false,
                    pdf: None,
                    pages: Some(pages),
                    approfondie,
                    hors_quota,
                    lignes_code: None,
                },
            )
            .await?
            {
                Lecture::Faite(ex, reglage, an) => {
                    let societe_code = ex
                        .texte
                        .as_deref()
                        .and_then(|t| societe::dans_texte(t, &soc));
                    let lu = lu_depuis_extraction(Voie::Scan, ex, societe_code, None, &reglage);
                    avec_anomalies(lu, an)
                }
                Lecture::Reportee => return Ok(()),
                Lecture::Echec(lu) => lu,
            }
        }
    };
    let details =
        json!({ "etat": lu.etat, "voie": lu.voie, "type": lu.type_doc, "message": lu.message });
    enregistrer(pool, id, lu).await?;
    journal::ecrire(
        pool,
        None,
        "lecture",
        "document",
        Some(id.to_string()),
        details,
    )
    .await?;
    Ok(())
}

/// Lecture d'un PDF dont les pages sans couche texte ont été lues par l'OCR local : le texte
/// complet va dans le prompt (et sert au contrôle des montants), le PDF est joint et fait foi ;
/// pas de transcription demandée. Rien si la lecture est reportée (Claude indisponible).
#[allow(clippy::too_many_arguments)]
async fn lire_avec_ocr(
    ctx: &Contexte,
    id: i64,
    voie: Voie,
    e: &Entree,
    contenu: &[u8],
    t: lect::ocr::TexteOcr,
    soc: &[SocieteRef],
    approfondie: bool,
    hors_quota: bool,
) -> anyhow::Result<Option<Lu>> {
    let dossier = DossierTemp::creer("gmflow-lecture")?;
    tokio::fs::write(dossier.0.join("document.pdf"), contenu).await?;
    let societe_code = societe::dans_texte(&t.texte, soc);
    let mail = ContexteMail {
        expediteur: &e.expediteur,
        objet: &e.objet,
        corps: &e.corps,
        nom_fichier: &e.nom,
    };
    let mut prompt = extraction::prompt(&mail, soc, &Contenu::Texte(&t.texte));
    prompt.push_str(&exemples_pour(&ctx.pool, id, &e.expediteur, Some(&t.texte)).await);
    prompt.push_str(&t.consigne("document.pdf"));
    let tache = if voie == Voie::Scan {
        reglages::OCR_SCAN
    } else {
        reglages::EXTRACTION_TEXTE
    };
    let src = Source {
        dossier: Some(&dossier.0),
        texte: Some(&t.texte),
        ocr: !t.pages_ocr.is_empty(),
        pdf: None,
        pages: Some(t.pages),
        approfondie,
        hors_quota,
        lignes_code: None,
    };
    Ok(
        match lire_par_claude(ctx, id, voie, tache, &prompt, src).await? {
            Lecture::Faite(ex, reglage, an) => {
                let mut lu =
                    lu_depuis_extraction(voie, ex, societe_code, Some(t.texte.clone()), &reglage);
                if let (Some(c), Some(m)) =
                    (lu.confiance.as_object_mut(), t.confiance().as_object())
                {
                    c.extend(m.clone());
                }
                Some(avec_anomalies(lu, an))
            }
            Lecture::Reportee => None,
            Lecture::Echec(lu) => Some(lu),
        },
    )
}

/// Phrase gardée sur un document remis en attente après un appel en échec : l'explication du
/// refus notée par `claude::lancer` (heure de reprise comprise), sinon la panne.
pub(crate) async fn message_echec(pool: &PgPool, e: &ErreurClaude) -> String {
    if claude::refus(e).is_some()
        && let Ok(Some(i)) = attente::refus_actif(pool).await
    {
        return i.message;
    }
    format!("Claude n’a pas répondu ({e}) : nouvel essai dans 30 minutes")
}

enum Lecture {
    /// Lecture faite ; les anomalies restantes (vide si aucune) vont dans le message.
    Faite(Extraction, reglages::Reglage, Vec<String>),
    /// Claude indisponible : le document attend (état `a_lire`).
    Reportee,
    /// Réponse non conforme même après le nouvel essai.
    Echec(Lu),
}

/// Ce que l'appel de lecture a sous la main, en plus du prompt.
struct Source<'a> {
    /// Dossier du fichier à lire par Claude (scans), transcription demandée.
    dossier: Option<&'a std::path::Path>,
    /// Texte lu par le code, pour vérifier les montants.
    texte: Option<&'a str>,
    /// Ce texte vient (au moins en partie) de l'OCR : contrôle des montants plus souple.
    ocr: bool,
    /// PDF d'origine d'un PDF texte, joint au nouvel essai.
    pdf: Option<&'a [u8]>,
    /// Pages du fichier à lire (scans) ; celles du PDF joint sont comptées au nouvel essai.
    pages: Option<usize>,
    /// Relecture en détail demandée par un humain : pas de premier essai au réglage de la tâche.
    approfondie: bool,
    /// Demande d'un humain sur ce document : le quota du jour ne compte pas.
    hors_quota: bool,
    /// Lignes d'articles lues par le code (tableur) : elles remplacent celles de Claude avant
    /// le contrôle de la lecture.
    lignes_code: Option<&'a [extraction::Ligne]>,
}

/// Lecture d'un tableur dont les lignes sont lues dans les cellules : les lignes du code
/// remplacent celles (en principe absentes) de Claude.
fn avec_lignes_code(mut ex: Extraction, lignes: Option<&[extraction::Ligne]>) -> Extraction {
    if let Some(l) = lignes {
        ex.lignes = l.to_vec();
        ex.lignes_tronquees = false;
    }
    ex
}

/// Marques d'un tableur lu dans les cellules : `confiance` (origine des lignes et des
/// colonnes), correspondance de Claude à garder sur la fiche fournisseur (`resultat`), cellules
/// en erreur ajoutées aux anomalies.
fn marquer_tableau(
    lu: &mut Lu,
    t: &gmflow_core::lecture::tableau_articles::TableauLu,
    anomalies: &mut Vec<String>,
) {
    use gmflow_core::lecture::tableau_articles as ta;
    if let (Some(c), Some(m)) = (lu.confiance.as_object_mut(), t.confiance().as_object()) {
        c.extend(m.clone());
    }
    if let (Some((empreinte, colonnes)), Some(r)) = (&t.a_garder, lu.resultat.as_mut()) {
        r[ta::COLONNES_APPRISES] = json!({ "empreinte": empreinte, "colonnes": colonnes });
    }
    anomalies.extend(t.anomalies.iter().take(10).cloned());
    if t.anomalies.len() > 10 {
        anomalies.push(format!(
            "{} autres cellules en erreur",
            t.anomalies.len() - 10
        ));
    }
}

/// Lecture par Claude en deux temps au plus : le réglage de la tâche, puis le nouvel essai
/// (modèle plus fort) si la réponse est non conforme ou incomplète (`extraction::anomalies` :
/// TTC absent, HT + TVA ≠ TTC, TTC absent du texte, BL sans lignes). Le nouvel essai d'un PDF
/// texte reçoit aussi le fichier ; on garde la lecture qui a le moins d'anomalies.
/// Lecture gardée : les totaux qu'une facture n'imprime pas sont calculés depuis ses lignes
/// (`Extraction::completer_montants`), et ses anomalies revues en conséquence.
fn faite(
    mut ex: Extraction,
    reglage: reglages::Reglage,
    mut an: Vec<String>,
    texte: Option<&str>,
    ocr: bool,
) -> Lecture {
    if ex.completer_montants() {
        an = extraction::anomalies_selon(&ex, texte, ocr);
    }
    Lecture::Faite(ex, reglage, an)
}

async fn lire_par_claude(
    ctx: &Contexte,
    id: i64,
    voie: Voie,
    tache: &str,
    prompt: &str,
    src: Source<'_>,
) -> anyhow::Result<Lecture> {
    let pool = &ctx.pool;
    let r = reglages::lire(pool).await?;
    if let Some(i) = attente::lecture_indisponible(pool, &r, src.hors_quota).await? {
        remettre(pool, id, voie, &i.message).await?;
        return Ok(Lecture::Reportee);
    }
    let Some(acces) = claude::acces(pool, &ctx.chiffreur).await? else {
        remettre(
            pool,
            id,
            voie,
            &attente::lecture_indisponible(pool, &r, true)
                .await?
                .map(|i| i.message)
                .unwrap_or_else(|| "Claude n’est pas connecté".into()),
        )
        .await?;
        return Ok(Lecture::Reportee);
    };
    // Transcription demandée seulement quand le code n'a aucun texte (scan sans OCR).
    let transcription = src.dossier.is_some() && src.texte.is_none();

    // Premier essai (sauf relecture en détail : directement le nouvel essai).
    let reglage = r.pour(tache).clone();
    let premiere = if src.approfondie {
        None
    } else {
        match appel_lecture(
            ctx,
            id,
            tache,
            &reglage,
            prompt,
            src.dossier,
            transcription,
            &acces,
        )
        .await
        {
            Ok(Ok(ex)) => {
                noter_utilisation(pool).await;
                let mut ex = avec_lignes_code(ex, src.lignes_code);
                // Tableur lu dans les cellules : ce que la pièce n'imprime pas (TVA, TTC) ne
                // viendra pas d'un nouvel essai, on le calcule tout de suite.
                if src.lignes_code.is_some() {
                    ex.completer_montants();
                }
                let an = extraction::anomalies_selon(&ex, src.texte, src.ocr);
                if an.is_empty() {
                    return Ok(faite(ex, reglage, an, src.texte, src.ocr));
                }
                tracing::info!(document = id, anomalies = ?an, "lecture incomplète, nouvel essai");
                Some((ex, reglage, an))
            }
            Ok(Err(e)) => {
                tracing::warn!(document = id, erreur = %e, "réponse de lecture non conforme");
                None
            }
            Err(ErreurClaude::JsonInvalide) => {
                tracing::warn!(document = id, "réponse de lecture : JSON invalide");
                None
            }
            Err(e) => {
                // Panne, délai, jeton refusé : nouvel essai par la pompe dans 30 minutes (au
                // plus ESSAIS_PANNE_MAX fois de suite pour une panne).
                return apres_panne(pool, id, voie, &e).await;
            }
        }
    };

    // Nouvel essai : réglage plus fort, ce qui manquait, et le PDF d'un PDF texte.
    if let Some(i) = attente::lecture_indisponible(pool, &r, src.hors_quota).await? {
        if let Some((ex, reglage, an)) = premiere {
            return Ok(faite(ex, reglage, an, src.texte, src.ocr));
        }
        remettre(pool, id, voie, &i.message).await?;
        return Ok(Lecture::Reportee);
    }
    let mut _garde = None;
    let (dossier, fichier) = match (src.dossier, src.pdf) {
        (Some(d), _) => (Some(d.to_path_buf()), None),
        (None, Some(pdf)) => {
            let d = DossierTemp::creer("gmflow-lecture")?;
            tokio::fs::write(d.0.join("document.pdf"), pdf).await?;
            let chemin = d.0.clone();
            _garde = Some(d);
            (Some(chemin), Some("document.pdf"))
        }
        (None, None) => (None, None),
    };
    let pages = match src.pdf {
        Some(pdf) => Some(lect::pdf::pages(pdf)),
        None => src.pages,
    };
    let mut prompt2 = prompt.to_string();
    match &premiere {
        Some((_, _, an)) => {
            prompt2.push_str(&extraction::consigne_nouvel_essai(an, fichier, pages))
        }
        None if src.approfondie => prompt2.push_str(&extraction::consigne_nouvel_essai(
            &[
                "un humain a demandé cette relecture : la lecture précédente était incomplète \
               ou fausse (montants, numéro, date ou lignes)"
                    .to_string(),
            ],
            fichier,
            pages,
        )),
        None => {
            if let Some(f) = fichier {
                prompt2.push_str(&extraction::consigne_nouvel_essai(&[], Some(f), pages));
            }
        }
    }
    let reglage2 = r.pour(reglages::NOUVEL_ESSAI).clone();
    let seconde = appel_lecture(
        ctx,
        id,
        reglages::NOUVEL_ESSAI,
        &reglage2,
        &prompt2,
        dossier.as_deref(),
        transcription,
        &acces,
    )
    .await;
    let derniere_erreur = match seconde {
        Ok(Ok(ex)) => {
            noter_utilisation(pool).await;
            let ex = avec_lignes_code(ex, src.lignes_code);
            let an = extraction::anomalies_selon(&ex, src.texte, src.ocr);
            if let Some((ex1, reglage1, an1)) = premiere
                && an1.len() < an.len()
            {
                return Ok(faite(ex1, reglage1, an1, src.texte, src.ocr));
            }
            return Ok(faite(ex, reglage2, an, src.texte, src.ocr));
        }
        Ok(Err(e)) => {
            tracing::warn!(document = id, erreur = %e, "réponse de lecture non conforme au nouvel essai");
            e.to_string()
        }
        Err(e) => {
            tracing::warn!(document = id, erreur = %e, "nouvel essai de lecture impossible");
            if premiere.is_none() && !matches!(e, ErreurClaude::JsonInvalide) {
                return apres_panne(pool, id, voie, &e).await;
            }
            e.to_string()
        }
    };
    if let Some((ex, reglage, an)) = premiere {
        return Ok(faite(ex, reglage, an, src.texte, src.ocr));
    }
    // Le détail technique va au journal ; la file À traiter montre une phrase lisible.
    tracing::warn!(document = id, erreur = %derniere_erreur, "lecture abandonnée après deux essais");
    Ok(Lecture::Echec(Lu {
        etat: "erreur",
        voie: Some(voie.code()),
        message: Some("Claude n’a pas réussi à le lire, même au second essai.".into()),
        confiance: json!({}),
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gmflow_core::montant::dec;

    #[test]
    fn avoir_toujours_en_positif() {
        let mut lu = Lu {
            type_doc: Some("avoir".into()),
            ht: Some(dec!(-10.0)),
            tva: Some(dec!(-2.0)),
            ttc: Some(dec!(-12.0)),
            ..Default::default()
        };
        avoir_en_positif(&mut lu);
        assert_eq!(
            (lu.ht, lu.tva, lu.ttc),
            (Some(dec!(10.0)), Some(dec!(2.0)), Some(dec!(12.0)))
        );
        // Une facture garde son signe (facture négative : à voir par un humain).
        let mut lu = Lu {
            type_doc: Some("facture".into()),
            ttc: Some(dec!(-12.0)),
            ..Default::default()
        };
        avoir_en_positif(&mut lu);
        assert_eq!(lu.ttc, Some(dec!(-12.0)));
    }

    #[test]
    fn phrase_d_abandon_lisible() {
        assert_eq!(
            message_abandon(3, &ErreurClaude::Delai(300)),
            "Lecture abandonnée après 3 essais : Claude n’a pas répondu à temps (délai dépassé). \
             Relancez la lecture pour réessayer."
        );
    }
}
