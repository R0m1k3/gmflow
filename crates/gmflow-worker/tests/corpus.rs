//! Corpus de rejeu : de vrais fichiers (hors dépôt) passés dans la vraie chaîne de lecture,
//! comparés champ par champ à ce qui est attendu. Voir `docs/corpus.md`.
//!
//! ```text
//! GMFLOW_CORPUS=/root/dev/gmflow-corpus \
//!   cargo test -p gmflow-worker --all-features --test corpus -- --ignored --nocapture
//! ```
//!
//! - `GMFLOW_CORPUS_FILTRE=JJA` : seulement les dossiers dont le chemin contient ce texte ;
//! - `GMFLOW_CORPUS_ACCEPTER=1` : la lecture d'aujourd'hui devient l'attendu des pièces non
//!   validées (jamais celui d'une pièce validée par un humain) ;
//! - `GMFLOW_CORPUS_JETON=<jeton Claude>` : mode réel, les réponses de Claude qui manquent sont
//!   demandées au vrai CLI et enregistrées dans `<pièce>/claude/`.

mod commun;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use commun::Banc;
use gmflow_core::{fixtures, parametre};
use gmflow_worker::lecture;
use serde_json::{Value, json};

/// Champs comparés (les mêmes que `outils/diag.py tirer`). `societe_id` dépend de la base.
const ENTETE: &[&str] = &[
    "type",
    "numero",
    "date_document",
    "date_echeance",
    "numero_commande",
    "numeros_bl",
    "montant_ht",
    "montant_tva",
    "montant_ttc",
    "remise_ht",
    "remise_taux",
    "annexes_ht",
    "fournisseur_nom",
    "fournisseur_siret",
    "fournisseur_tva",
];
const LIGNE: &[&str] = &[
    "reference",
    "gencod",
    "designation",
    "quantite",
    "unite",
    "colis",
    "pcb",
    "prix_unitaire_ht",
    "montant_ht",
    "remise_taux",
    "taux_tva",
    "deee_ht",
    "ecomob_ht",
    "pv_conseille",
    "enfants",
];

/// Deux valeurs JSON égales pour le corpus : vide = absent, nombres à 0,0005 près (un nombre
/// peut être écrit en texte), textes sans espaces de bord.
fn egal(a: &Value, b: &Value) -> bool {
    fn vide(v: &Value) -> bool {
        match v {
            Value::Null => true,
            Value::String(s) => s.trim().is_empty(),
            Value::Array(t) => t.is_empty(),
            _ => false,
        }
    }
    fn nombre(v: &Value) -> Option<f64> {
        match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
    if vide(a) || vide(b) {
        return vide(a) && vide(b);
    }
    if let (Value::Number(_), _) | (_, Value::Number(_)) = (a, b) {
        return matches!((nombre(a), nombre(b)), (Some(x), Some(y)) if (x - y).abs() < 0.0005);
    }
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.trim() == y.trim(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| egal(x, y))
        }
        _ => a == b,
    }
}

fn court(v: &Value) -> String {
    let s = match v {
        Value::Null => "(vide)".to_string(),
        Value::String(s) => s.clone(),
        autre => autre.to_string(),
    };
    s.chars().take(60).collect()
}

#[derive(Default)]
struct Compte {
    compares: usize,
    justes: usize,
}

impl Compte {
    fn noter(&mut self, juste: bool) {
        self.compares += 1;
        self.justes += juste as usize;
    }
    fn taux(&self) -> String {
        if self.compares == 0 {
            return "-".into();
        }
        format!(
            "{}/{} ({:.1} %)",
            self.justes,
            self.compares,
            100.0 * self.justes as f64 / self.compares as f64
        )
    }
}

#[derive(Default)]
struct Bilan {
    pieces: usize,
    pieces_justes: usize,
    instantanes: usize,
    lignes: Compte,
    champs: BTreeMap<String, Compte>,
}

/// Les dossiers de pièces : ceux qui contiennent un `attendu.json`, ou un seul fichier à lire.
fn pieces(racine: &Path, filtre: Option<&str>) -> Vec<PathBuf> {
    let mut trouvees = Vec::new();
    let Ok(fournisseurs) = std::fs::read_dir(racine) else {
        return trouvees;
    };
    for f in fournisseurs.flatten().filter(|f| f.path().is_dir()) {
        let Ok(dossiers) = std::fs::read_dir(f.path()) else {
            continue;
        };
        for d in dossiers.flatten().filter(|d| d.path().is_dir()) {
            let chemin = d.path();
            if filtre.is_none_or(|x| chemin.display().to_string().contains(x)) {
                trouvees.push(chemin);
            }
        }
    }
    trouvees.sort();
    trouvees
}

/// Le fichier à lire d'un dossier de pièce : celui que nomme `attendu.json`, sinon le seul
/// fichier qui n'est pas un `.json`.
fn fichier_de(dossier: &Path, attendu: Option<&Value>) -> Option<PathBuf> {
    if let Some(nom) = attendu.and_then(|a| a["fichier"].as_str()) {
        return Some(dossier.join(nom));
    }
    let mut fichiers: Vec<PathBuf> = std::fs::read_dir(dossier)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_none_or(|e| e != "json" && e != "md"))
        .collect();
    fichiers.sort();
    (fichiers.len() == 1).then(|| fichiers.remove(0))
}

fn mime(chemin: &Path) -> &'static str {
    match chemin
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "pdf" => "application/pdf",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "csv" => "text/csv",
        "xml" => "application/xml",
        _ => "application/octet-stream",
    }
}

/// Un « Claude » qui rejoue les réponses enregistrées de la pièce (`claude/<empreinte des
/// arguments>.json`). En mode réel, une réponse absente est demandée au vrai CLI puis gardée.
/// L'environnement de l'enfant est vidé par `claude::executer` : tout est écrit dans le script.
fn claude_de_rejeu(dossier_piece: &Path, script: &Path, reel: bool) {
    let reponses = dossier_piece.join("claude");
    let vrai = if reel {
        std::env::var("GMFLOW_CORPUS_CLAUDE").unwrap_or_else(|_| "claude".into())
    } else {
        String::new()
    };
    let contenu = format!(
        "#!/bin/sh\nd='{d}'\ncle=$(printf '%s\\n' \"$@\" | sha256sum | cut -c1-24)\n\
         if [ -f \"$d/$cle.json\" ]; then cat \"$d/$cle.json\"; exit 0; fi\n\
         if [ -n '{vrai}' ]; then\n  mkdir -p \"$d\"\n  '{vrai}' \"$@\" > \"$d/$cle.tmp\"; code=$?\n  \
         cat \"$d/$cle.tmp\"\n  \
         if [ $code = 0 ]; then mv \"$d/$cle.tmp\" \"$d/$cle.json\"; else rm -f \"$d/$cle.tmp\"; fi\n  \
         exit $code\nfi\n\
         if [ -f \"$d/defaut.json\" ]; then cat \"$d/defaut.json\"; exit 0; fi\n\
         mkdir -p \"$d\"; printf '%s\\n' \"$@\" > \"$d/manque-$cle.txt\"\n\
         echo \"corpus : pas de réponse de Claude enregistrée ($cle)\" >&2\nexit 3\n",
        d = reponses.display(),
    );
    std::fs::write(script, contenu).unwrap();
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Passe le fichier dans la chaîne de lecture d'une base neuve ; rend ce qui a été lu, dans la
/// forme d'`attendu.json` (une pièce : celle dont le n° est attendu, sinon la première).
async fn lire(dossier: &Path, fichier: &Path, numero: Option<&str>, reel: bool) -> Value {
    let mut b = Banc::new().await;
    let script = b.fichiers.0.join("claude-rejeu");
    claude_de_rejeu(dossier, &script, reel);
    let mut config = (*b.ctx.config).clone();
    config.claude_bin = script.display().to_string();
    b.ctx.config = std::sync::Arc::new(config);
    let jeton = std::env::var("GMFLOW_CORPUS_JETON")
        .ok()
        .filter(|_| reel)
        .unwrap_or_else(|| "sk-ant-oat01-corpus".into());
    parametre::enregistrer_jeton_claude(b.pool(), &b.ctx.chiffreur, &jeton)
        .await
        .unwrap();
    let societe = b.societe("Magasin du corpus").await;
    let nom = fichier.file_name().unwrap().to_string_lossy().to_string();
    let contenu = std::fs::read(fichier).unwrap();
    let brut = fixtures::eml(
        "corpus@test",
        "Document",
        &[(&nom, mime(fichier), &contenu)],
        false,
    );
    let m = commun::mail(&b, societe, &brut).await;

    let mut erreurs = Vec::new();
    for _ in 0..6 {
        lecture::pompe(b.pool()).await.unwrap();
        let a_lire: Vec<i64> = sqlx::query_scalar(
            "select id from document where mail_id = $1 and etat = 'a_lire' order by id",
        )
        .bind(m)
        .fetch_all(b.pool())
        .await
        .unwrap();
        if a_lire.is_empty() {
            break;
        }
        for id in a_lire {
            if let Err(e) = lecture::lire(&b.ctx, id, false, false, true).await {
                erreurs.push(e.to_string());
            }
        }
    }

    let documents: Vec<Value> = sqlx::query_scalar(
        "select to_jsonb(d) || jsonb_build_object('lignes', coalesce(
            (select jsonb_agg(to_jsonb(l) order by l.rang) from ligne_document l
              where l.document_id = d.id), '[]'::jsonb))
         from document d where d.mail_id = $1 and d.detail_de is null order by d.id",
    )
    .bind(m)
    .fetch_all(b.pool())
    .await
    .unwrap();
    b.fermer().await;

    let choisi = documents
        .iter()
        .find(|d| numero.is_some() && d["numero"].as_str() == numero)
        .or_else(|| documents.iter().find(|d| d["etat"] != "ignore"))
        .or(documents.first());
    let Some(d) = choisi else {
        return json!({ "erreur": "aucune pièce créée", "erreurs": erreurs });
    };
    let entete: serde_json::Map<String, Value> = ENTETE
        .iter()
        .map(|k| (k.to_string(), d[*k].clone()))
        .collect();
    let lignes: Vec<Value> = d["lignes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            let mut o: serde_json::Map<String, Value> = LIGNE
                .iter()
                .map(|k| (k.to_string(), l[*k].clone()))
                .collect();
            o.insert("rang".into(), l["rang"].clone());
            Value::Object(o)
        })
        .collect();
    json!({
        "etat": d["etat"],
        "message": d["message"],
        "pieces": documents.len(),
        "erreurs": erreurs,
        "entete": entete,
        "lignes": lignes,
    })
}

/// Compare et rend les écarts en phrases ; alimente le bilan du fournisseur.
fn comparer(attendu: &Value, lu: &Value, bilan: &mut Bilan) -> Vec<String> {
    let mut ecarts = Vec::new();
    if let Some(e) = lu["erreur"].as_str() {
        ecarts.push(e.to_string());
        return ecarts;
    }
    for k in ENTETE {
        let (a, l) = (&attendu["entete"][*k], &lu["entete"][*k]);
        let juste = egal(a, l);
        bilan.champs.entry(k.to_string()).or_default().noter(juste);
        if !juste {
            ecarts.push(format!("{k} : attendu {}, lu {}", court(a), court(l)));
        }
    }
    let vide = Vec::new();
    let la = attendu["lignes"].as_array().unwrap_or(&vide);
    let ll = lu["lignes"].as_array().unwrap_or(&vide);
    if la.len() != ll.len() {
        ecarts.push(format!(
            "lignes : {} attendues, {} lues",
            la.len(),
            ll.len()
        ));
    }
    for (i, a) in la.iter().enumerate() {
        let Some(l) = ll.get(i) else {
            bilan.lignes.noter(false);
            continue;
        };
        let mut ligne_juste = true;
        for k in LIGNE {
            let juste = egal(&a[*k], &l[*k]);
            bilan
                .champs
                .entry(format!("ligne.{k}"))
                .or_default()
                .noter(juste);
            if !juste {
                ligne_juste = false;
                if ecarts.len() < 12 {
                    ecarts.push(format!(
                        "ligne {} {k} : attendu {}, lu {}",
                        i + 1,
                        court(&a[*k]),
                        court(&l[*k])
                    ));
                }
            }
        }
        bilan.lignes.noter(ligne_juste);
    }
    ecarts
}

#[tokio::test]
#[ignore = "corpus hors dépôt : GMFLOW_CORPUS=<dossier>"]
async fn rejouer_le_corpus() {
    let Ok(racine) = std::env::var("GMFLOW_CORPUS") else {
        eprintln!("GMFLOW_CORPUS absente : rien à rejouer.");
        return;
    };
    let racine = PathBuf::from(racine);
    let filtre = std::env::var("GMFLOW_CORPUS_FILTRE").ok();
    let accepter = std::env::var("GMFLOW_CORPUS_ACCEPTER").is_ok();
    let reel = std::env::var("GMFLOW_CORPUS_JETON").is_ok();

    let mut bilans: BTreeMap<String, Bilan> = BTreeMap::new();
    let mut detail = String::new();
    let mut en_ecart = 0;
    let dossiers = pieces(&racine, filtre.as_deref());
    assert!(
        !dossiers.is_empty(),
        "aucune pièce dans {}",
        racine.display()
    );
    for dossier in &dossiers {
        let fournisseur = dossier
            .parent()
            .and_then(|p| p.file_name())
            .unwrap()
            .to_string_lossy()
            .to_string();
        let nom = dossier.file_name().unwrap().to_string_lossy().to_string();
        let chemin_attendu = dossier.join("attendu.json");
        let attendu: Option<Value> = std::fs::read(&chemin_attendu)
            .ok()
            .map(|c| serde_json::from_slice(&c).expect("attendu.json illisible"));
        let Some(fichier) = fichier_de(dossier, attendu.as_ref()) else {
            let _ = writeln!(detail, "- {fournisseur}/{nom} : pas de fichier à lire");
            en_ecart += 1;
            continue;
        };
        let numero = attendu
            .as_ref()
            .and_then(|a| a["entete"]["numero"].as_str());
        let lu = lire(dossier, &fichier, numero, reel).await;
        std::fs::write(
            dossier.join("lu.json"),
            serde_json::to_vec_pretty(&lu).unwrap(),
        )
        .unwrap();
        let bilan = bilans.entry(fournisseur.clone()).or_default();
        bilan.pieces += 1;
        let validee = attendu
            .as_ref()
            .is_some_and(|a| a["validee"].as_bool() == Some(true));
        let instantane = |lu: &Value| {
            json!({
                "validee": false,
                "fichier": fichier.file_name().unwrap().to_string_lossy(),
                "fournisseur": fournisseur,
                "entete": lu["entete"],
                "lignes": lu["lignes"],
            })
        };
        let Some(attendu) = attendu else {
            // Première passe : la lecture d'aujourd'hui sert de repère (elle montre les
            // régressions, pas la justesse tant qu'un humain ne l'a pas relue).
            std::fs::write(
                &chemin_attendu,
                serde_json::to_vec_pretty(&instantane(&lu)).unwrap(),
            )
            .unwrap();
            bilan.instantanes += 1;
            let _ = writeln!(
                detail,
                "- {fournisseur}/{nom} : repère créé ({} lignes, état {})",
                lu["lignes"].as_array().map_or(0, Vec::len),
                court(&lu["etat"])
            );
            continue;
        };
        let ecarts = comparer(&attendu, &lu, bilan);
        if ecarts.is_empty() {
            bilan.pieces_justes += 1;
            continue;
        }
        if accepter && !validee {
            std::fs::write(
                &chemin_attendu,
                serde_json::to_vec_pretty(&instantane(&lu)).unwrap(),
            )
            .unwrap();
            let _ = writeln!(
                detail,
                "- {fournisseur}/{nom} : repère remplacé ({} écarts)",
                ecarts.len()
            );
            continue;
        }
        en_ecart += 1;
        let _ = writeln!(
            detail,
            "- {fournisseur}/{nom}{} :",
            if validee { " (validée)" } else { "" }
        );
        for e in &ecarts {
            let _ = writeln!(detail, "  - {e}");
        }
    }

    let mut rapport = String::from("# Corpus de rejeu\n\n");
    let _ = writeln!(
        rapport,
        "| Fournisseur | Pièces | Sans écart | Repères créés | Lignes justes |\n|---|---|---|---|---|"
    );
    let mut champs: BTreeMap<String, Compte> = BTreeMap::new();
    for (f, b) in &bilans {
        let _ = writeln!(
            rapport,
            "| {f} | {} | {} | {} | {} |",
            b.pieces,
            b.pieces_justes,
            b.instantanes,
            b.lignes.taux()
        );
        for (k, c) in &b.champs {
            let t = champs.entry(k.clone()).or_default();
            t.compares += c.compares;
            t.justes += c.justes;
        }
    }
    let faux: Vec<_> = champs
        .iter()
        .filter(|(_, c)| c.justes < c.compares)
        .collect();
    if !faux.is_empty() {
        rapport.push_str("\n## Champs en écart\n\n");
        for (k, c) in faux {
            let _ = writeln!(rapport, "- {k} : {}", c.taux());
        }
    }
    if !detail.is_empty() {
        rapport.push_str("\n## Détail\n\n");
        rapport.push_str(&detail);
    }
    std::fs::write(racine.join("rapport.md"), &rapport).unwrap();
    println!("{rapport}");
    assert_eq!(
        en_ecart, 0,
        "{en_ecart} pièce(s) en écart : voir rapport.md"
    );
}

#[test]
fn egalite_du_corpus() {
    assert!(egal(&json!(null), &json!("")));
    assert!(egal(&json!(12), &json!("12.000")));
    assert!(egal(&json!(1.5), &json!(1.5004)));
    assert!(!egal(&json!(12), &json!(48)));
    assert!(!egal(&json!(null), &json!(0)));
    assert!(egal(&json!(" BL 12 "), &json!("BL 12")));
    assert!(egal(&json!([]), &json!(null)));
    assert!(!egal(&json!(["A"]), &json!(["A", "B"])));
}
