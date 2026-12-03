//! Rattachement d'un document lu à sa fiche fournisseur, et ce que la lecture apprend de ses
//! pièces validées (exemple positif, champs souvent corrigés : `gmflow_core::apprentissage`).

use gmflow_core::claude::{self, Appel};
use gmflow_core::fournisseurs::{self, Candidat, Identification, Indices};
use gmflow_core::{apprentissage, journal, reglages};
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::Contexte;

const PROMPT_SYSTEME: &str = "Tu rapproches le fournisseur d'un document des fiches d'un \
référentiel. Tu réponds uniquement avec la sortie structurée demandée. fournisseur_id est l'id \
de la fiche qui désigne la même entreprise (même société, autre écriture du nom : sigle, \
forme juridique, ville ajoutée, nom collé ou nom de domaine comme « lafoirfouille.fr » pour \
« La Foir'Fouille »), ou null si aucune ne correspond (sinon une nouvelle fiche est créée). \
Deux sociétés différentes d'un même groupe ont des SIREN différents : si les SIRET ou TVA \
connus diffèrent, ce n'est pas la même fiche. Dans le doute, null.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": { "fournisseur_id": { "type": ["integer", "null"] } },
        "required": ["fournisseur_id"],
        "additionalProperties": false
    })
}

/// Fiche probable du fournisseur avant lecture : par le domaine de l'expéditeur, sinon par un
/// SIREN ou un n° de TVA connu présent dans le texte, sinon par l'adresse exacte de l'expéditeur
/// (adresse gmail d'un petit fournisseur) déjà rattachée à un seul fournisseur par des pièces
/// validées.
pub async fn pre_identifier(
    pool: &PgPool,
    expediteur: &str,
    texte: Option<&str>,
) -> sqlx::Result<Option<i64>> {
    let exclus = fournisseurs::domaines_exclus(pool).await?;
    if let Some(d) = fournisseurs::domaine_utile(expediteur, &exclus)
        && let Some(id) = fournisseurs::par_domaine(pool, &d).await?
    {
        return Ok(Some(id));
    }
    if let Some(t) = texte
        && let Some(id) = fournisseurs::dans_texte(pool, t).await?
    {
        return Ok(Some(id));
    }
    par_expediteur(pool, expediteur, &exclus).await
}

/// Fournisseur des pièces validées reçues de cette adresse exacte, s'il n'y en a qu'un. Jamais
/// pour une adresse d'une boîte surveillée (mail transféré par un magasin).
async fn par_expediteur(
    pool: &PgPool,
    expediteur: &str,
    exclus: &[String],
) -> sqlx::Result<Option<i64>> {
    let adresse = expediteur.trim().to_lowercase();
    if !adresse.contains('@') || fournisseurs::domaine(&adresse).is_none_or(|d| exclus.contains(&d))
    {
        return Ok(None);
    }
    let ids = sqlx::query_scalar!(
        r#"select distinct d.fournisseur_id as "id!" from document d
           join mail m on m.id = d.mail_id
           join fournisseur f on f.id = d.fournisseur_id
           where lower(m.expediteur) = $1 and d.verifie_le is not null
             and d.etat = 'lu' and f.fusionne_dans is null
           limit 2"#,
        adresse
    )
    .fetch_all(pool)
    .await?;
    Ok(match ids.as_slice() {
        [id] => Some(*id),
        _ => None,
    })
}

/// Bloc de prompt appris des pièces validées du fournisseur probable (et de son groupe) : la
/// dernière pièce validée du type probable (même fiche d'abord, sinon une autre marque du
/// groupe), puis les champs souvent corrigés sur ses dernières pièces validées. Seules les
/// pièces rangées dans une société d'une boîte qui a reçu ce document sont regardées : les
/// fiches fournisseurs sont communes, les pièces non.
pub async fn exemples(
    pool: &PgPool,
    document_id: i64,
    fournisseur_id: i64,
    texte: Option<&str>,
) -> sqlx::Result<String> {
    let Some(doc) = sqlx::query!(
        r#"select p.nom, m.objet,
                  array(select distinct b.societe_id from mail_boite_vue mb
                        join boite_mail b on b.id = mb.boite_id
                        where mb.mail_id = d.mail_id) as "societes!"
           from document d join piece_jointe p on p.id = d.piece_jointe_id
           join mail m on m.id = d.mail_id where d.id = $1"#,
        document_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(String::new());
    };
    if doc.societes.is_empty() {
        return Ok(String::new());
    }
    let type_probable = apprentissage::type_probable(texte, &doc.nom, &doc.objet);
    let mut s = String::new();
    // Pièces de la même famille (fiche, son groupe, les marques du groupe), même société.
    let ex = sqlx::query!(
        r#"with racine as (select coalesce(groupe_id, id) as id from fournisseur where id = $1)
           select d.id, d.type as "type!", d.numero, d.date_document::text as date,
                  d.date_echeance::text as echeance, d.numero_commande,
                  d.montant_ht as ht, d.montant_tva as tva,
                  d.montant_ttc as ttc, d.remise_ht,
                  d.remise_taux, d.annexes_ht,
                  d.fournisseur_nom, d.fournisseur_siret, d.fournisseur_tva,
                  d.fournisseur_groupe, d.fournisseur_entite, d.numeros_bl,
                  d.fournisseur_id = $1 as "meme_fiche!"
           from document d, racine r
           where d.fournisseur_id in (select id from fournisseur where id = r.id or groupe_id = r.id)
             and d.verifie_le is not null and d.etat = 'lu' and d.id <> $2
             and d.type in ('facture', 'avoir', 'bl')
             and ($3::text is null or d.type = $3)
             and d.societe_id = any($4)
           order by (d.fournisseur_id = $1) desc, d.verifie_le desc
           limit 1"#,
        fournisseur_id,
        document_id,
        type_probable,
        &doc.societes
    )
    .fetch_optional(pool)
    .await?;
    if let Some(e) = ex {
        let lignes = sqlx::query!(
            r#"select reference, designation, quantite, unite,
                      prix_unitaire_ht as pu, montant_ht as montant, gencod,
                      colis, pcb,
                      remise_taux, taux_tva
               from ligne_document where document_id = $1 order by rang limit $2"#,
            e.id,
            apprentissage::EXEMPLE_LIGNES as i64
        )
        .fetch_all(pool)
        .await?;
        let entete = json!({
            "numero": e.numero, "date": e.date, "echeance": e.echeance,
            "numero_commande": e.numero_commande, "montant_ht": e.ht, "montant_tva": e.tva,
            "montant_ttc": e.ttc, "remise_ht": e.remise_ht, "remise_taux": e.remise_taux,
            "annexes_ht": e.annexes_ht, "numeros_bl": e.numeros_bl,
            "fournisseur": {
                "nom": e.fournisseur_nom, "siret": e.fournisseur_siret, "tva": e.fournisseur_tva,
                "groupe": e.fournisseur_groupe, "entite": e.fournisseur_entite
            }
        });
        let piece = apprentissage::PieceValidee {
            r#type: e.r#type,
            entete: entete.as_object().cloned().unwrap_or_default(),
            lignes: lignes
                .into_iter()
                .filter_map(|l| {
                    json!({
                        "reference": l.reference, "designation": l.designation,
                        "quantite": l.quantite, "unite": l.unite, "prix_unitaire_ht": l.pu,
                        "montant_ht": l.montant, "gencod": l.gencod, "colis": l.colis,
                        "pcb": l.pcb, "remise_taux": l.remise_taux, "taux_tva": l.taux_tva
                    })
                    .as_object()
                    .cloned()
                })
                .collect(),
        };
        if let Some(b) = apprentissage::bloc_exemple(&piece, e.meme_fiche) {
            s.push_str(&b);
        }
    }
    let corrections = sqlx::query_scalar!(
        r#"with racine as (select coalesce(groupe_id, id) as id from fournisseur where id = $1)
           select d.corrections from document d, racine r
           where d.fournisseur_id in (select id from fournisseur where id = r.id or groupe_id = r.id)
             and d.verifie_le is not null and d.etat = 'lu' and d.id <> $2
             and d.societe_id = any($3)
           order by d.verifie_le desc
           limit $4"#,
        fournisseur_id,
        document_id,
        &doc.societes,
        apprentissage::CORRECTIONS_SUR
    )
    .fetch_all(pool)
    .await?;
    s.push_str(&apprentissage::bloc_corrections(&corrections));
    Ok(s)
}

/// Réponse de Claude à une question de rattachement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Avis {
    Choisi(i64),
    /// Claude a répondu « aucune » ou n'a pas tranché.
    Aucun,
    /// Claude n'a pas pu répondre (quota, accès absent, appel en échec) : à redemander.
    Indisponible,
}

impl Avis {
    fn choisi(self) -> Option<i64> {
        match self {
            Avis::Choisi(id) => Some(id),
            _ => None,
        }
    }
}

/// Nombre de passages sans réponse de Claude après lesquels on n'attend plus : la fiche est
/// créée « à confirmer », comme avant.
const ESSAIS_SANS_CLAUDE: i64 = 5;

/// Claude choisit parmi les candidates.
async fn choisir(
    ctx: &Contexte,
    document_id: i64,
    ind: &Indices,
    expediteur: &str,
    candidats: &[Candidat],
) -> anyhow::Result<Avis> {
    let mut prompt = format!(
        "Fournisseur du document : nom {} ; SIRET {} ; TVA {} ; expéditeur du mail : {}\n\nFiches existantes :\n",
        ind.nom.as_deref().unwrap_or("?"),
        ind.siret.as_deref().unwrap_or("?"),
        ind.tva.as_deref().unwrap_or("?"),
        expediteur
    );
    for c in candidats {
        prompt.push_str(&format!(
            "- {} : {} ; SIRET {} ; TVA {} ; domaines {}\n",
            c.id,
            c.nom,
            c.siret.as_deref().unwrap_or("?"),
            c.tva.as_deref().unwrap_or("?"),
            if c.domaines.is_empty() {
                "?".to_string()
            } else {
                c.domaines.join(", ")
            }
        ));
    }
    let ids: Vec<i64> = candidats.iter().map(|c| c.id).collect();
    demander(ctx, document_id, PROMPT_SYSTEME, &prompt, &ids).await
}

/// Pose la question à Claude (sortie structurée `fournisseur_id`) : l'id choisi s'il est
/// parmi `ids` ; `Aucun` s'il hésite, `Indisponible` s'il n'a pas pu répondre.
async fn demander(
    ctx: &Contexte,
    document_id: i64,
    systeme: &str,
    prompt: &str,
    ids: &[i64],
) -> anyhow::Result<Avis> {
    let pool = &ctx.pool;
    let r = reglages::lire(pool).await?;
    if crate::lecture::claude_indisponible(pool, &r)
        .await?
        .is_some()
    {
        return Ok(Avis::Indisponible);
    }
    let Some(acces) = gmflow_core::claude::acces(pool, &ctx.chiffreur).await? else {
        return Ok(Avis::Indisponible);
    };
    let reglage = r.pour(reglages::IDENTIFICATION_FOURNISSEUR).clone();
    let schema = schema().to_string();
    let args = [
        "--json-schema",
        &schema,
        "--system-prompt",
        systeme,
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--tools",
        "",
    ];
    let mut a = Appel::avec_acces(
        reglages::IDENTIFICATION_FOURNISSEUR,
        &reglage.modele,
        prompt,
        &acces,
    );
    a.effort = Some(&reglage.effort);
    a.args_en_plus = &args;
    a.document_id = Some(document_id);
    let sortie = match claude::lancer(pool, &ctx.config.claude_bin, &a).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(document = document_id, erreur = %e, "identification du fournisseur par Claude impossible");
            return Ok(Avis::Indisponible);
        }
    };
    let valeur = match sortie.json.get("structured_output") {
        Some(v) if v.is_object() => v.clone(),
        _ => sortie
            .json
            .get("result")
            .and_then(Value::as_str)
            .and_then(|r| serde_json::from_str(r.trim()).ok())
            .unwrap_or(Value::Null),
    };
    let choisi = valeur.get("fournisseur_id").and_then(Value::as_i64);
    Ok(choisi
        .filter(|id| ids.contains(id))
        .map_or(Avis::Aucun, Avis::Choisi))
}

const PROMPT_MARQUE: &str = "Une même société facture pour plusieurs marques, chacune avec sa \
fiche fournisseur. Tu lis le texte d'une facture ou d'un bon de livraison de cette société et tu \
dis de quelle marque il s'agit (logo, en-tête, mention « marque », gamme, adresse ou site de la \
marque). Tu réponds uniquement avec la sortie structurée demandée : fournisseur_id est l'id de \
la marque, ou null si le document en concerne plusieurs ou si rien ne permet de trancher.";

/// Fiche de la marque d'un document dont le fournisseur est (ou fait partie d') un groupe
/// qui a déjà des marques : sans Claude, l'entité lue, la mention « Dép. : X » ou la seule
/// marque nommée dans le texte ; sinon une entité lue ou mentionnée inconnue devient une
/// nouvelle marque « à confirmer » ; sinon celle que Claude désigne. Rien si la fiche n'est
/// pas un groupe ou si rien ne tranche (le document reste sur sa fiche). Le booléen dit si le
/// groupe a gagné une marque.
async fn vers_marque(
    ctx: &Contexte,
    document_id: i64,
    groupe: i64,
    texte: &str,
    entite_lue: Option<&str>,
) -> anyhow::Result<Option<(i64, &'static str, bool)>> {
    let pool = &ctx.pool;
    let marques = fournisseurs::marques(pool, groupe).await?;
    if marques.is_empty() {
        return Ok(None);
    }
    if let Some(m) = fournisseurs::marque_du_document(&marques, texte, entite_lue) {
        return Ok(Some((m.id, "marque nommée", false)));
    }
    let nom_groupe = sqlx::query_scalar!("select nom from fournisseur where id = $1", groupe)
        .fetch_one(pool)
        .await?;
    let entite = entite_lue
        .map(fournisseurs::nom_propre)
        .or_else(|| fournisseurs::mention_entite(texte))
        .filter(|e| fournisseurs::entite_distincte(&nom_groupe, e));
    if let Some(e) = entite {
        let verrou = fournisseurs::verrouiller(pool).await?;
        let (id, nouvelle) = fournisseurs::marque_lue(pool, groupe, &e).await?;
        verrou.commit().await?;
        return Ok(Some((id, "entité nommée", nouvelle)));
    }
    let mut prompt = String::from("Marques de la société :\n");
    for m in &marques {
        prompt.push_str(&format!("- {} : {}", m.id, m.nom));
        if !m.noms_documents.is_empty() {
            prompt.push_str(&format!(" (aussi écrit {})", m.noms_documents.join(", ")));
        }
        prompt.push('\n');
    }
    prompt.push_str("\nTexte du document :\n");
    prompt.push_str(&gmflow_core::lecture::extraction::debut_et_fin(texte, 6000));
    let ids: Vec<i64> = marques.iter().map(|m| m.id).collect();
    Ok(demander(ctx, document_id, PROMPT_MARQUE, &prompt, &ids)
        .await?
        .choisi()
        .map(|id| (id, "marque par claude", false)))
}

/// Le groupe vient de gagner une marque : ses documents déjà reçus vont à leur marque (sans
/// Claude), puis contrôles et rapprochements des fiches touchées sont recalculés.
async fn rattraper(pool: &PgPool, groupe: i64) -> anyhow::Result<()> {
    let (deplaces, _) = fournisseurs::repartir(pool, groupe).await?;
    if deplaces.is_empty() {
        return Ok(());
    }
    journal::ecrire(
        pool,
        None,
        "repartition",
        "fournisseur",
        Some(groupe.to_string()),
        json!({ "documents": deplaces.len(), "automatique": true }),
    )
    .await?;
    let mut touchees: Vec<i64> = deplaces.iter().map(|(_, m)| *m).collect();
    touchees.push(groupe);
    touchees.sort_unstable();
    touchees.dedup();
    for f in touchees {
        gmflow_core::depot::reevaluer(pool, None, Some(f)).await?;
        gmflow_core::rapprochement::recalculer_fournisseur(pool, f).await?;
    }
    Ok(())
}

/// La pièce attend son fournisseur : le nombre de passages sans réponse de Claude est noté
/// dans `confiance.fournisseur_en_attente`, et au journal la première fois.
async fn mettre_en_attente(pool: &PgPool, document_id: i64, essais: i64) -> anyhow::Result<()> {
    sqlx::query!(
        "update document set confiance = coalesce(confiance, '{}'::jsonb)
            || jsonb_build_object('fournisseur_en_attente', $2::bigint)
         where id = $1",
        document_id,
        essais
    )
    .execute(pool)
    .await?;
    if essais == 1 {
        journal::ecrire(
            pool,
            None,
            "fournisseur_en_attente",
            "document",
            Some(document_id.to_string()),
            json!({ "motif": "Claude indisponible, plusieurs fiches possibles" }),
        )
        .await?;
    }
    Ok(())
}

/// Pièces qui attendent leur fournisseur (Claude n'avait pas pu départager les fiches
/// possibles) : la question est reposée, puis contrôles et rapprochement sont refaits. Rien
/// tant que Claude est indisponible. Rend le nombre de pièces rattachées.
pub async fn reprendre_en_attente(ctx: &Contexte) -> anyhow::Result<usize> {
    let pool = &ctx.pool;
    let ids = sqlx::query_scalar!(
        "select id from document
         where etat = 'lu' and fournisseur_id is null and confiance ? 'fournisseur_en_attente'
         order by id limit 20"
    )
    .fetch_all(pool)
    .await?;
    if ids.is_empty() {
        return Ok(0);
    }
    let r = reglages::lire(pool).await?;
    if crate::lecture::claude_indisponible(pool, &r)
        .await?
        .is_some()
    {
        return Ok(0);
    }
    let mut n = 0;
    for id in ids {
        rattacher(ctx, id).await?;
        let rattache = sqlx::query_scalar!(
            r#"select fournisseur_id is not null as "ok!" from document where id = $1"#,
            id
        )
        .fetch_optional(pool)
        .await?
        .unwrap_or(false);
        if !rattache {
            continue;
        }
        n += 1;
        if let Err(e) = gmflow_core::depot::evaluer_et_deposer(pool, id).await {
            tracing::warn!(document = id, erreur = ?e, "contrôles avant dépôt impossibles");
        }
        if let Err(e) = gmflow_core::rapprochement::recalculer(pool, id).await {
            tracing::warn!(document = id, erreur = ?e, "rapprochement impossible");
        }
    }
    Ok(n)
}

/// Rattache un document lu à une fiche fournisseur (trouvée, choisie par Claude ou créée « à
/// confirmer »). Groupe et entité lus et distincts (« U10 », « Dép. : L3C ») : le document va
/// à la fiche de l'entité dans la fiche du groupe, créées au besoin « à confirmer ».
/// Pièces d'un portail fournisseur rangées ailleurs que chez le fournisseur du portail (fiche
/// « easyrea.com » créée d'après le nom de domaine) : rattachées de nouveau, sauf fournisseur
/// choisi à la main ou pièce validée. Rattrapage du démarrage ; rend leur nombre.
pub async fn rattacher_pieces_de_portail(ctx: &Contexte) -> anyhow::Result<usize> {
    let pieces: Vec<(i64, String)> = sqlx::query_as(
        "select d.id, m.expediteur from document d
         join mail m on m.id = d.mail_id
         left join fournisseur f on f.id = d.fournisseur_id
         where d.etat = 'lu' and d.verifie_le is null and not (d.corrections ? 'fournisseur_id')
           and lower(m.expediteur) = 'portail@easyrea.com'
         order by d.id",
    )
    .fetch_all(&ctx.pool)
    .await?;
    let mut n = 0;
    for (id, expediteur) in pieces {
        let Some(nom) = gmflow_core::portail::fournisseur_de(&expediteur) else {
            continue;
        };
        let deja: bool = sqlx::query_scalar(
            "select exists (select 1 from document d
                            join fournisseur f on f.id = d.fournisseur_id
                            left join fournisseur g on g.id = f.groupe_id
                            where d.id = $1 and $2 in (f.nom_normalise, g.nom_normalise))",
        )
        .bind(id)
        .bind(fournisseurs::normaliser(nom))
        .fetch_one(&ctx.pool)
        .await?;
        if deja {
            continue;
        }
        rattacher(ctx, id).await?;
        gmflow_core::rapprochement::recalculer(&ctx.pool, id).await?;
        n += 1;
    }
    Ok(n)
}

pub async fn rattacher(ctx: &Contexte, document_id: i64) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let Some(d) = sqlx::query!(
        r#"select d.fournisseur_nom, d.fournisseur_siret, d.fournisseur_tva, d.societe_id,
                  d.fournisseur_groupe, d.fournisseur_entite,
                  d.corrections ? 'fournisseur_id' as "fixe!", m.expediteur, m.objet,
                  coalesce((d.confiance->>'fournisseur_en_attente')::bigint, 0) as "essais!",
                  coalesce(d.texte, '') as "texte!"
           from document d join mail m on m.id = d.mail_id
           where d.id = $1 and d.etat = 'lu'"#,
        document_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(());
    };
    if d.fixe {
        return Ok(());
    }
    let exclus = fournisseurs::domaines_exclus(pool).await?;
    let mut ind = Indices {
        nom: d.fournisseur_nom.clone(),
        siret: d.fournisseur_siret.clone(),
        tva: d.fournisseur_tva.clone(),
        domaine: fournisseurs::domaine_utile(&d.expediteur, &exclus),
    };
    ind.sans_identifiants_de(&fournisseurs::sirens_societes(pool).await?);
    // Pièce relevée sur un portail fournisseur : le fournisseur est celui du portail, pas le
    // nom de domaine du portail ni ce que la feuille laisse deviner.
    let du_portail = gmflow_core::portail::fournisseur_de(&d.expediteur);
    if let Some(nom) = du_portail {
        ind.nom = Some(nom.into());
        ind.domaine = None;
    }
    let texte = format!(
        "{}\n{}\n{}",
        d.fournisseur_nom.as_deref().unwrap_or(""),
        d.objet,
        d.texte
    );
    // Entité non lue par Claude : la mention « Dép. : X » du texte (facture U10 de Homea,
    // même si U10 n'a encore aucune marque) ; groupe non lu : le fournisseur lu.
    let entite = d
        .fournisseur_entite
        .clone()
        .or_else(|| fournisseurs::mention_marque(&d.texte));
    let nom_groupe = d
        .fournisseur_groupe
        .as_deref()
        .or(d.fournisseur_nom.as_deref());
    // (fiche du document, comment, groupe qui a gagné une marque)
    let (id, comment, nouvelle_marque) = if let Some((g, e)) =
        fournisseurs::groupe_et_entite(nom_groupe, entite.as_deref())
            .filter(|_| du_portail.is_none())
    {
        // Les identifiants lus sont ceux du groupe (U10 facture pour L3C) : appris au groupe.
        let ind_groupe = Indices {
            nom: Some(g),
            ..ind.clone()
        };
        let verrou = fournisseurs::verrouiller(pool).await?;
        let (groupe, par_identifiant) = fournisseurs::groupe_lu(pool, &ind_groupe, &e).await?;
        if par_identifiant {
            fournisseurs::apprendre(pool, groupe, &ind_groupe, true).await?;
        } else {
            fournisseurs::apprendre(pool, groupe, &ind_groupe.sans_identifiants(), false).await?;
        }
        let (marque, nouvelle) = fournisseurs::marque_lue(pool, groupe, &e).await?;
        verrou.commit().await?;
        (marque, "groupe et entité lus", nouvelle.then_some(groupe))
    } else {
        // (fiche, comment, avec le domaine) ; les identifiants appris vont au groupe.
        let (id, comment, apprendre) = match fournisseurs::identifier(pool, &ind).await? {
            Identification::Trouve { id, par } => (Some(id), par, Some(par == "identifiant")),
            Identification::Candidats(c) => {
                match choisir(ctx, document_id, &ind, &d.expediteur, &c).await? {
                    Avis::Choisi(id) => (Some(id), "claude", Some(false)),
                    // Claude n'a pas pu répondre : pas de fiche créée au hasard (ce serait
                    // un doublon d'une des candidates), la pièce attend son fournisseur
                    // et la question est reposée plus tard (`reprendre_en_attente`).
                    Avis::Indisponible if d.essais < ESSAIS_SANS_CLAUDE => {
                        mettre_en_attente(pool, document_id, d.essais + 1).await?;
                        return Ok(());
                    }
                    Avis::Aucun | Avis::Indisponible => (
                        fournisseurs::creer_si_absent(pool, &ind).await?,
                        "nouvelle fiche",
                        None,
                    ),
                }
            }
            Identification::Aucun => (
                fournisseurs::creer_si_absent(pool, &ind).await?,
                "nouvelle fiche",
                None,
            ),
        };
        let Some(trouvee) = id else {
            return Ok(());
        };
        let groupe =
            sqlx::query_scalar!("select groupe_id from fournisseur where id = $1", trouvee)
                .fetch_one(pool)
                .await?
                .unwrap_or(trouvee);
        // SIRET, TVA et domaine ne s'apprennent que d'un rattachement par identifiant ;
        // sinon ils viendront de la validation de la pièce par un humain.
        match apprendre {
            Some(true) => fournisseurs::apprendre(pool, groupe, &ind, true).await?,
            Some(false) => {
                fournisseurs::apprendre(pool, groupe, &ind.sans_identifiants(), false).await?
            }
            None => {}
        }
        match vers_marque(
            ctx,
            document_id,
            groupe,
            &texte,
            d.fournisseur_entite.as_deref(),
        )
        .await?
        {
            Some((m, par, nouvelle)) => (m, par, nouvelle.then_some(groupe)),
            None => (trouvee, comment, None),
        }
    };
    let defaut = sqlx::query_scalar!(
        "select societe_defaut_id from fournisseur where id = $1",
        id
    )
    .fetch_one(pool)
    .await?;
    let societe_regle = d.societe_id.is_none() && defaut.is_some();
    let maj = sqlx::query!(
        "update document set fournisseur_id = $2,
            societe_id = case when $3 then $4 else societe_id end,
            confiance = (case when $3 then confiance || '{\"societe\": 0.9, \"societe_par_regle\": true}'::jsonb
                              else confiance end) - 'fournisseur_en_attente'
         where id = $1",
        document_id,
        id,
        societe_regle,
        defaut
    )
    .execute(pool)
    .await?;
    if maj.rows_affected() == 0 {
        // Document effacé pendant le rattachement (la réinitialisation vide aussi les
        // fournisseurs) : la fiche, la marque ou le groupe créés pour lui ne restent pas seuls.
        let groupe = sqlx::query_scalar!("select groupe_id from fournisseur where id = $1", id)
            .fetch_optional(pool)
            .await?
            .flatten();
        for f in std::iter::once(id).chain(groupe) {
            sqlx::query!(
                "delete from fournisseur f where f.id = $1
                 and not exists (select 1 from document d where d.fournisseur_id = f.id)
                 and not exists (select 1 from fournisseur g where g.groupe_id = f.id)",
                f
            )
            .execute(pool)
            .await?;
        }
        return Ok(());
    }
    journal::ecrire(
        pool,
        None,
        "rattachement_fournisseur",
        "document",
        Some(document_id.to_string()),
        json!({ "fournisseur_id": id, "par": comment, "societe_par_regle": societe_regle }),
    )
    .await?;
    if let Some(g) = nouvelle_marque {
        rattraper(pool, g).await?;
    }
    Ok(())
}
