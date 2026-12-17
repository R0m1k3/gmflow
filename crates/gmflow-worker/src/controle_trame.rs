//! Relecture de la trame BO Phénix par Claude : la pièce d'origine (son texte, sinon son PDF) et la
//! trame (CSV des colonnes remplies) lui sont données, il rend les écarts en sortie structurée
//! (`gmflow_core::controle_trame`). Poussée après la lecture et la recherche au magasin d'un BL ou
//! d'une facture, et quand la trame change (décision de lot, relecture, détail Excel : l'API
//! demande le contrôle dès que l'empreinte de la trame n'est plus celle contrôlée).
//!
//! Une panne de Claude (indisponible, quota, réponse non conforme) ne fait pas échouer la tâche :
//! l'erreur est notée sur le contrôle et la planification le reprend (`reprendre`).

use gmflow_core::claude::{self, Appel, DossierTemp};
use gmflow_core::controle_trame::{self as ct, ResultatClaude};
use gmflow_core::lecture::extraction::debut_et_fin;
use gmflow_core::trame_piece::{self, TramePiece};
use gmflow_core::{file, reglages, stockage};
use sqlx::PgPool;

use crate::Contexte;

/// Texte d'une pièce pour le prompt : le texte extrait à la lecture, coupé s'il est très long.
async fn texte_de(pool: &PgPool, id: i64) -> sqlx::Result<Option<String>> {
    let t = sqlx::query_scalar!("select texte from document where id = $1", id)
        .fetch_one(pool)
        .await?;
    Ok(t.filter(|t| !t.trim().is_empty())
        .map(|t| debut_et_fin(&ct::compacter(&t), ct::TEXTE_MAX)))
}

/// PDF d'origine d'une pièce sans texte extrait (scan non lu par l'OCR), dans un dossier jetable.
async fn pdf_de(ctx: &Contexte, id: i64) -> anyhow::Result<Option<DossierTemp>> {
    let Some(e) = sqlx::query!(
        r#"select p.nom, coalesce(s.rang, p.rang) as "rang!", p.page_debut, p.page_fin,
                  m.chemin_eml
           from document d join piece_jointe p on p.id = d.piece_jointe_id
           left join piece_jointe s on s.id = p.source_id
           join mail m on m.id = d.mail_id
           where d.id = $1"#,
        id
    )
    .fetch_optional(&ctx.pool)
    .await?
    else {
        return Ok(None);
    };
    if !e.nom.to_lowercase().ends_with(".pdf") {
        return Ok(None);
    }
    let brut =
        tokio::fs::read(stockage::chemin_absolu(&ctx.config.fichiers, &e.chemin_eml)).await?;
    let pages = e.page_debut.zip(e.page_fin);
    let contenu = tokio::task::spawn_blocking(move || {
        gmflow_core::lecture::decoupage::contenu_piece(&brut, e.rang, pages)
    })
    .await??;
    let dossier = DossierTemp::creer("gmflow-controle")?;
    tokio::fs::write(dossier.0.join("document.pdf"), contenu).await?;
    Ok(Some(dossier))
}

/// Prompt : en-tête de la pièce, ses textes, la trame.
pub fn prompt(p: &TramePiece, textes: &[(Option<String>, String)], pdf: bool) -> String {
    let mut s = format!(
        "Pièce : {} {} du fournisseur {}.\n",
        p.piece,
        p.numero.as_deref().unwrap_or("sans numéro"),
        p.fournisseur.as_deref().unwrap_or("inconnu"),
    );
    s.push_str(match p.colonnes {
        gmflow_core::export_phenix::Colonnes::LesDeux => {
            "Colonnes d'identification : référence et gencod.\n"
        }
        gmflow_core::export_phenix::Colonnes::Reference => {
            "Colonnes d'identification : référence seulement (la colonne Gencod reste vide exprès).\n"
        }
        gmflow_core::export_phenix::Colonnes::Gencod => {
            "Colonnes d'identification : gencod seulement (la colonne Ref Fournisseur reste vide exprès).\n"
        }
    });
    if p.tva {
        s.push_str(
            "Colonne TauxTva : remplie avec le taux de TVA imprimé sur chaque ligne de la pièce.\n",
        );
    }
    if let Some(ht) = p.totaux.ht {
        s.push_str(&format!(
            "Total HT lu sur la pièce : {} (à titre indicatif, vérifie-le sur le texte).\n",
            gmflow_core::montant::euros(ht)
        ));
    }
    if pdf {
        s.push_str(
            "\nLe texte de la pièce n'a pas pu être extrait : elle est dans le fichier \
             document.pdf du dossier courant, lis-le avec l'outil Read (toutes les pages, \
             jusqu'au pied de la dernière).\n",
        );
    }
    for (numero, t) in textes {
        match (p.commune.is_some(), numero) {
            (true, Some(n)) => s.push_str(&format!("\nTexte du BL {n} :\n<<<\n{t}\n>>>\n")),
            (true, None) => s.push_str(&format!("\nTexte d'un BL :\n<<<\n{t}\n>>>\n")),
            _ => s.push_str(&format!("\nTexte de la pièce :\n<<<\n{t}\n>>>\n")),
        }
    }
    s.push_str(&format!(
        "\nTrame ({} rangées, CSV « ; », colonnes remplies) :\n<<<\n{}\n>>>\n",
        p.trame.rangees.len(),
        ct::csv(&p.trame)
    ));
    s
}

/// Contrôle la trame de la pièce `document_id`, si elle est prête et pas déjà contrôlée.
pub async fn executer(ctx: &Contexte, document_id: i64, forcer: bool) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let Some(p) = trame_piece::trame_de_la_piece(pool, document_id).await? else {
        return Ok(());
    };
    if !p.trame_prete || p.trame.rangees.is_empty() {
        return Ok(());
    }
    let cle = p.controle_id;
    let empreinte = ct::empreinte(&p.trame);
    if let Some(l) = ct::lire(pool, cle).await?
        && l.empreinte.as_deref() == Some(empreinte.as_str())
        && !forcer
    {
        return Ok(());
    }
    // Demande notée (la tâche peut venir de la lecture, sans passage par l'API) puis verrou.
    ct::demander(pool, cle, &empreinte, forcer).await?;
    if !ct::commencer(pool, cle).await? {
        return Ok(());
    }
    match controler(ctx, &p, &empreinte, forcer).await {
        Ok(()) => Ok(()),
        Err(e) => {
            tracing::warn!(document = cle, erreur = ?e, "contrôle de la trame impossible");
            ct::echouer(pool, cle, &format!("{e:#}")).await?;
            Ok(())
        }
    }
}

async fn controler(
    ctx: &Contexte,
    p: &TramePiece,
    empreinte: &str,
    forcer: bool,
) -> anyhow::Result<()> {
    let pool = &ctx.pool;
    let cle = p.controle_id;
    let r = reglages::lire(pool).await?;
    // Demande d'un humain (« Vérifier de nouveau ») : le quota du jour ne compte pas.
    if let Some(i) = gmflow_core::attente::lecture_indisponible(pool, &r, forcer).await? {
        ct::echouer(pool, cle, &i.message).await?;
        return Ok(());
    }
    let Some(acces) = claude::acces(pool, &ctx.chiffreur).await? else {
        ct::echouer(pool, cle, "Claude n’est pas connecté").await?;
        return Ok(());
    };
    // Textes des pièces ; une pièce sans texte : son PDF (une seule pièce à la fois).
    let mut textes = Vec::new();
    let mut manque = Vec::new();
    for (id, numero) in &p.sources {
        match texte_de(pool, *id).await? {
            Some(t) => textes.push((numero.clone(), t)),
            None => manque.push(*id),
        }
    }
    let mut dossier = None;
    if !manque.is_empty() {
        if manque.len() == 1 && textes.is_empty() {
            dossier = pdf_de(ctx, manque[0]).await?;
        }
        if dossier.is_none() {
            ct::echouer(pool, cle, "pièce sans texte lisible : rien à comparer").await?;
            return Ok(());
        }
    }
    let prompt = prompt(p, &textes, dossier.is_some());
    let reglage = r.pour(reglages::CONTROLE_TRAME).clone();
    let schema = ct::schema().to_string();
    let mut args: Vec<&str> = vec![
        "--json-schema",
        &schema,
        "--system-prompt",
        ct::PROMPT_SYSTEME,
        "--strict-mcp-config",
        "--disable-slash-commands",
    ];
    if dossier.is_some() {
        // Read limité au dossier jetable de la pièce, comme la lecture.
        args.extend([
            "--tools",
            "Read",
            "--allowedTools",
            "Read(./**)",
            "--permission-mode",
            "dontAsk",
            "--settings",
            crate::lecture::REGLAGES_LECTURE,
        ]);
    } else {
        args.extend(["--tools", ""]);
    }
    let mut a = Appel::avec_acces(reglages::CONTROLE_TRAME, &reglage.modele, &prompt, &acces);
    a.effort = Some(&reglage.effort);
    a.args_en_plus = &args;
    a.dossier = dossier.as_ref().map(|d| d.0.as_path());
    a.delai = claude::DELAI_LECTURE;
    a.document_id = Some(cle);
    let sortie = match claude::lancer(pool, &ctx.config.claude_bin, &a).await {
        Ok(s) => s,
        Err(e) => {
            let m = crate::lecture::message_echec(pool, &e).await;
            ct::echouer(pool, cle, &m).await?;
            return Ok(());
        }
    };
    crate::lecture::noter_utilisation(pool).await;
    let structuree = claude::sortie_structuree(&sortie.json).unwrap_or(serde_json::Value::Null);
    let resultat = match ResultatClaude::depuis_reponse(&structuree) {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!(document = cle, erreur = %e, "réponse du contrôle de la trame non conforme");
            ct::echouer(pool, cle, "la réponse de Claude n’a pas pu être lue").await?;
            return Ok(());
        }
    };
    let conso = claude::consommation(Some(&sortie.json));
    ct::enregistrer(
        pool,
        cle,
        empreinte,
        &resultat,
        &reglage.modele,
        conso.cout_usd,
        conso.tokens_entree,
        conso.tokens_sortie,
    )
    .await?;
    tracing::info!(
        document = cle,
        ecarts = resultat.ecarts.len(),
        conformes = resultat.lignes_conformes,
        cout_usd = ?conso.cout_usd,
        "trame contrôlée par Claude"
    );
    Ok(())
}

/// Pousse le contrôle de la trame d'une pièce (après sa lecture et la recherche au magasin).
pub async fn demander(pool: &PgPool, document_id: i64) -> anyhow::Result<()> {
    file::pousser_controle_trame(pool, document_id, false).await
}

/// Contrôles demandés qui n'ont pas abouti (Claude indisponible, tâche perdue) : poussés de
/// nouveau, au plus `TENTATIVES_MAX` fois. Rend leur nombre.
pub async fn reprendre(pool: &PgPool) -> anyhow::Result<usize> {
    let a_faire = ct::a_reprendre(pool).await?;
    for (id, _) in &a_faire {
        file::pousser_controle_trame(pool, *id, false).await?;
    }
    Ok(a_faire.len())
}
