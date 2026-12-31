//! Tableurs : lignes d'articles lues dans les cellules par le code, Claude pour l'en-tête du
//! document seulement ; correspondance des colonnes demandée une fois puis gardée.

mod commun;

use commun::{Banc, mail};
use gmflow_core::fixtures::{self, SIRET_A};
use gmflow_core::montant::{Decimal, dec};
use gmflow_core::parametre;
use gmflow_worker::lecture;
use serde_json::{Value, json};

/// Faux Claude : journalise chaque appel, rend `colonnes` à la question des colonnes et
/// `lecture` sinon.
struct FauxClaude {
    dossier: gmflow_core::claude::DossierTemp,
}

impl FauxClaude {
    fn new(lecture: &str, colonnes: &str) -> Self {
        let dossier = gmflow_core::claude::DossierTemp::creer("faux-claude-tab").unwrap();
        std::fs::write(dossier.0.join("lecture.json"), lecture).unwrap();
        std::fs::write(dossier.0.join("colonnes.json"), colonnes).unwrap();
        let d = dossier.0.display();
        let script = format!(
            "#!/bin/sh\n{{ printf '%s\\n' \"$*\"; echo ===; }} >> '{d}/journal'\n\
             case \"$*\" in *'cellule par le numéro de sa colonne'*) cat '{d}/colonnes.json' ;; \
             *) cat '{d}/lecture.json' ;; esac\n"
        );
        let chemin = dossier.0.join("claude");
        std::fs::write(&chemin, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&chemin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self { dossier }
    }

    fn appels(&self) -> Vec<String> {
        std::fs::read_to_string(self.dossier.0.join("journal"))
            .unwrap_or_default()
            .split("===\n")
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    }
}

fn reponse(sortie: &Value) -> String {
    json!({ "type": "result", "is_error": false, "result": "", "structured_output": sortie })
        .to_string()
}

/// En-tête d'un BL lu par Claude : aucune ligne (le code les lit), totaux absents.
fn bl_sans_lignes() -> String {
    reponse(&json!({
        "type": "bl", "societe_id": null,
        "fournisseur": { "nom": "Durand", "siret": null, "tva": "FR96552100554" },
        "numero": "BL-77", "date": "2026-11-12", "numero_commande": null,
        "montant_ht": null, "montant_tva": null, "montant_ttc": null,
        "lignes": [],
        "confiance": { "type": 0.95, "societe": 0.5, "fournisseur": 0.9, "numero": 1, "date": 1, "montants": 0.9 }
    }))
}

async fn banc(faux: &FauxClaude) -> Banc {
    let mut b = Banc::new().await;
    let mut config = (*b.ctx.config).clone();
    config.claude_bin = faux.dossier.0.join("claude").display().to_string();
    b.ctx.config = std::sync::Arc::new(config);
    parametre::enregistrer_jeton_claude(b.pool(), &b.ctx.chiffreur, "sk-ant-oat01-test_tab")
        .await
        .unwrap();
    b
}

async fn societe(b: &Banc) -> i64 {
    sqlx::query_scalar(
        "insert into societe (raison_sociale, siret) values ('Magasin Frouard', $1) returning id",
    )
    .bind(SIRET_A)
    .fetch_one(b.pool())
    .await
    .unwrap()
}

/// Lit le seul document du mail (pompe puis lecture directe) ; rend son id.
async fn lire_le_document(b: &Banc, m: i64) -> i64 {
    lecture::pompe(b.pool()).await.unwrap();
    let id: i64 = sqlx::query_scalar("select id from document where mail_id = $1")
        .bind(m)
        .fetch_one(b.pool())
        .await
        .unwrap();
    lecture::lire(&b.ctx, id, false, false, false)
        .await
        .unwrap();
    id
}

fn xlsx(lignes: &[Vec<String>]) -> Vec<u8> {
    let l: Vec<Vec<&str>> = lignes
        .iter()
        .map(|l| l.iter().map(String::as_str).collect())
        .collect();
    let l: Vec<&[&str]> = l.iter().map(Vec::as_slice).collect();
    fixtures::xlsx(&l)
}

fn v(cellules: &[&str]) -> Vec<String> {
    cellules.iter().map(|c| c.to_string()).collect()
}

#[derive(Debug, sqlx::FromRow)]
struct Doc {
    etat: String,
    numero: Option<String>,
    montant_ht: Option<Decimal>,
    confiance: Value,
    message: Option<String>,
}

async fn doc(b: &Banc, id: i64) -> Doc {
    sqlx::query_as(
        "select etat, numero, montant_ht, confiance, message
         from document where id = $1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap()
}

async fn nb_lignes(b: &Banc, id: i64) -> i64 {
    b.compter(&format!(
        "select count(*) from ligne_document where document_id = {id}"
    ))
    .await
}

#[tokio::test]
async fn six_cents_lignes_lues_dans_les_cellules_sans_coupure() {
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    // En-tête décalé (logo, adresse, n° de BL au-dessus), 600 lignes, ligne de total exclue.
    let mut l = vec![
        v(&["DURAND SAS"]),
        v(&["Bon de livraison n° BL-77 du 12/11/2026"]),
        v(&[]),
        v(&[
            "Réf.",
            "Désignation",
            "EAN",
            "Qté livrée",
            "P.U. HT",
            "Montant HT",
        ]),
    ];
    for i in 0..600 {
        l.push(v(&[
            &format!("R{i:03}"),
            &format!("Article numéro {i}"),
            "3760123456789",
            "2",
            "1.25",
            "2.5",
        ]));
    }
    l.push(v(&["", "Total HT", "", "1200", "", "1500"]));
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab1@test",
            "BL",
            &[(
                "bl.xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                &xlsx(&l),
            )],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let d = doc(&b, id).await;
    assert_eq!(
        (d.etat.as_str(), d.numero.as_deref()),
        ("lu", Some("BL-77"))
    );
    assert_eq!(nb_lignes(&b, id).await, 600);
    assert_eq!(d.confiance["lignes_source"], "cellules");
    assert_eq!(d.confiance["colonnes_source"], "entete");
    assert!(d.confiance.get("lignes_tronquees").is_none());
    // Totaux calculés depuis les lignes (BL sans totaux) : 600 × 2,50.
    assert_eq!(d.montant_ht, Some(dec!(1500)));
    assert_eq!(d.message, None);
    let ligne: (
        Option<String>,
        Option<Decimal>,
        Option<Decimal>,
        Option<String>,
    ) = sqlx::query_as(
        "select reference, quantite, prix_unitaire_ht, gencod from ligne_document
         where document_id = $1 and rang = 599",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(
        ligne,
        (
            Some("R599".into()),
            Some(dec!(2)),
            Some(dec!(1.25)),
            Some("3760123456789".into())
        )
    );
    let appels = faux.appels();
    assert_eq!(appels.len(), 1, "un seul appel : l'en-tête du document");
    // Extrait court : en-tête et totaux, pas les lignes du milieu.
    assert!(appels[0].contains("BL-77") && appels[0].contains("Total HT"));
    assert!(
        !appels[0].contains("Article numéro 300"),
        "lignes recopiées dans le prompt"
    );
    assert!(appels[0].contains("lignes = []"));
    b.fermer().await;
}

#[tokio::test]
async fn correspondance_demandee_une_fois_puis_reutilisee() {
    let colonnes = reponse(&json!({
        "ligne_entete": 1,
        "colonnes": {
            "reference": 0, "gencod": null, "designation": 1, "quantite": 2, "unite": null,
            "colis": null, "pcb": null, "prix_unitaire_ht": 3, "montant_ht": null,
            "remise_taux": null, "taux_tva": null, "deee_ht": null, "ecomob_ht": null,
            "pv_conseille": null
        }
    }));
    let faux = FauxClaude::new(&bl_sans_lignes(), &colonnes);
    let b = banc(&faux).await;
    let a = societe(&b).await;
    // Intitulés maison, non reconnus par le code.
    let gabarit = |n: usize| {
        let mut l = vec![v(&["Envoi DURAND"]), v(&["Art", "Lib", "Nb", "Val"])];
        for i in 0..n {
            l.push(v(&[&format!("X{i}"), &format!("Vase {i}"), "3", "4.5"]));
        }
        xlsx(&l)
    };
    let m1 = mail(
        &b,
        a,
        &fixtures::eml("tab2@test", "BL", &[("bl.xlsx", "", &gabarit(5))], false),
    )
    .await;
    let id1 = lire_le_document(&b, m1).await;
    let d1 = doc(&b, id1).await;
    assert_eq!(d1.etat, "lu");
    assert_eq!(nb_lignes(&b, id1).await, 5);
    assert_eq!(d1.confiance["colonnes_source"], "claude");
    assert_eq!(faux.appels().len(), 2, "colonnes puis en-tête");
    // Gardée sur la fiche fournisseur, sous l'empreinte des intitulés.
    let garde: Value = sqlx::query_scalar(
        "select f.colonnes_tableur from fournisseur f join document d on d.fournisseur_id = f.id
         where d.id = $1",
    )
    .bind(id1)
    .fetch_one(b.pool())
    .await
    .unwrap();
    let cles: Vec<&String> = garde.as_object().unwrap().keys().collect();
    assert_eq!(cles.len(), 1, "{garde}");
    assert_eq!(garde[cles[0]]["quantite"], 2);

    // Même gabarit, autre BL : aucune question sur les colonnes.
    let m2 = mail(
        &b,
        a,
        &fixtures::eml("tab3@test", "BL", &[("bl2.xlsx", "", &gabarit(8))], false),
    )
    .await;
    let id2 = lire_le_document(&b, m2).await;
    assert_eq!(nb_lignes(&b, id2).await, 8);
    assert_eq!(doc(&b, id2).await.confiance["colonnes_source"], "apprise");
    let appels = faux.appels();
    assert_eq!(appels.len(), 3, "seulement l'en-tête du second BL");
    assert_eq!(
        b.compter("select count(*) from appel_claude where tache = 'colonnes_tableur'")
            .await,
        1
    );
    // Mesure (L18) : l'appel est rattaché au premier BL, dont il a lu l'en-tête.
    assert_eq!(
        b.compter(&format!(
            "select count(*) from appel_claude where tache = 'colonnes_tableur' and document_id = {id1}"
        ))
        .await,
        1
    );
    b.fermer().await;
}

#[tokio::test]
async fn entete_introuvable_la_voie_texte_reprend() {
    // Claude ne trouve pas de tableau : lecture du texte comme avant, lignes de Claude.
    let colonnes = reponse(&json!({
        "ligne_entete": null,
        "colonnes": {
            "reference": null, "gencod": null, "designation": null, "quantite": null,
            "unite": null, "colis": null, "pcb": null, "prix_unitaire_ht": null,
            "montant_ht": null, "remise_taux": null, "taux_tva": null, "deee_ht": null,
            "ecomob_ht": null, "pv_conseille": null
        }
    }));
    let mut lecture: Value = serde_json::from_str(&bl_sans_lignes()).unwrap();
    lecture["structured_output"]["lignes"] = json!([{
        "reference": "Z1", "designation": "Lampe", "quantite": 1, "unite": null,
        "prix_unitaire_ht": 10, "montant_ht": 10, "gencod": null, "colis": null, "pcb": null,
        "remise_taux": null, "taux_tva": null, "deee_ht": null, "ecomob_ht": null,
        "pv_conseille": null
    }]);
    let faux = FauxClaude::new(&lecture.to_string(), &colonnes);
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let l = vec![
        v(&["Notre envoi", "du 12/11"]),
        v(&["Z1 Lampe", "un", "à dix euros", "x"]),
        v(&["voir pièce", "jointe", "merci", "y"]),
    ];
    let m = mail(
        &b,
        a,
        &fixtures::eml("tab4@test", "BL", &[("bl.xlsx", "", &xlsx(&l))], false),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let d = doc(&b, id).await;
    assert_eq!(d.etat, "lu");
    assert!(
        d.confiance.get("lignes_source").is_none(),
        "{}",
        d.confiance
    );
    assert_eq!(nb_lignes(&b, id).await, 1);
    let appels = faux.appels();
    assert_eq!(appels.len(), 2);
    assert!(!appels[1].contains("lignes = []"));
    b.fermer().await;
}

/// En-tête d'une facture lu par Claude : HT imprimé, ni TVA ni TTC sur la pièce.
fn facture_ht_seul() -> String {
    reponse(&json!({
        "type": "facture", "societe_id": null,
        "fournisseur": { "nom": "SUD TRADING", "siret": null, "tva": "FR96552100554" },
        "numero": "261106204", "date": "2026-11-27", "numero_commande": null,
        "montant_ht": 484.8, "montant_tva": null, "montant_ttc": null,
        "lignes": [],
        "confiance": { "type": 0.95, "societe": 0.5, "fournisseur": 0.9, "numero": 1, "date": 1, "montants": 0.9 }
    }))
}

/// Facture tableur comme celle de SUD TRADING : « Montant HT » en tête, un taux de TVA par
/// ligne, ni TVA ni TTC imprimés.
fn facture_sud_trading() -> Vec<u8> {
    xlsx(&[
        v(&["SUD TRADING SAS-34400 VILLETELLE"]),
        v(&[]),
        v(&["Pièce Concernée", "", "Date", "Montant HT", "Client"]),
        v(&["Facture.261106204", "", "27/11/2026", "484.8", "0000026427"]),
        v(&[]),
        v(&[
            "Ref",
            "Désignation",
            "Code Barres",
            "Qte",
            "P.U Net",
            "Mt HT",
            "Tva",
            "Poids (kg)",
            "Code douanier",
        ]),
        v(&[
            "CD10850",
            "DISPLAY FOULARDS 9MODS/ 54PCS",
            "3609810145924",
            "54",
            "2.6",
            "140.4",
            "20",
            "1.89",
            "6214 30 00 00",
        ]),
        v(&[
            "CD10661",
            "DISPLAY EVENTAILS LEOPARD 4MODS /24PCS",
            "3609810133235",
            "48",
            "2.4",
            "115.2",
            "20",
            "1.92",
            "4823908580",
        ]),
        v(&[
            "CD10564",
            "DISPLAY EVENTAILS PAILLETTES 2MODS /36PCS",
            "3609810132924",
            "72",
            "1.6",
            "115.2",
            "20",
            "3.24",
            "4823908580",
        ]),
        v(&[
            "CD11004ASS",
            "ASSORTIMENT TOILES DOREE/PAILLETTES",
            "3609810150607",
            "12",
            "4.5",
            "54",
            "20",
            "3.552",
            "4911990000",
        ]),
        v(&[
            "CD11005ASS",
            "ASSORTIMENT TOILES LAQUEES A PAILLETTES",
            "3609810150614",
            "12",
            "5",
            "60",
            "20",
            "3.552",
            "4911990000",
        ]),
        v(&[
            "B0020",
            "CADEAU CLIENT CHOCOLAT 2026 2027",
            "3186730008008",
            "0",
            "0",
            "0",
            "20",
            "1.17",
            "220421421",
        ]),
    ])
}

type Totaux = (
    Option<Decimal>,
    Option<Decimal>,
    Option<Decimal>,
    Value,
    Option<String>,
);

async fn totaux(b: &Banc, id: i64) -> Totaux {
    sqlx::query_as(
        "select montant_ht, montant_tva, montant_ttc, confiance, message from document where id = $1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap()
}

#[tokio::test]
async fn facture_sans_tva_ni_ttc_calcules_depuis_les_lignes() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-fac@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    assert_eq!(nb_lignes(&b, id).await, 6);
    let (ht, tva, ttc, confiance, message) = totaux(&b, id).await;
    // 484,80 HT à 20 % : TVA 96,96, TTC 581,76, signalés comme calculés.
    assert_eq!(
        (ht, tva, ttc),
        (Some(dec!(484.80)), Some(dec!(96.96)), Some(dec!(581.76)))
    );
    assert_eq!(confiance["montants_calcules"], json!(["tva", "ttc"]));
    assert_eq!(message, None, "plus de « montant TTC manque »");
    assert_eq!(
        faux.appels().len(),
        1,
        "pas de nouvel essai pour un TTC que la pièce n'imprime pas"
    );

    // Facture lue avant ce calcul (TVA et TTC vides, message d'alerte) : rattrapée au
    // démarrage du worker, sans Claude.
    sqlx::query(
        "update document set montant_tva = null, montant_ttc = null,
            confiance = confiance - 'montants_calcules',
            message = 'Lecture à vérifier : le montant TTC manque.'
         where id = $1",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(
        lecture::completer_factures_sans_totaux(b.pool())
            .await
            .unwrap(),
        1
    );
    let (ht, tva, ttc, confiance, message) = totaux(&b, id).await;
    assert_eq!(
        (ht, tva, ttc),
        (Some(dec!(484.80)), Some(dec!(96.96)), Some(dec!(581.76)))
    );
    assert_eq!(confiance["montants_calcules"], json!(["tva", "ttc"]));
    assert_eq!(message, None);
    assert_eq!(faux.appels().len(), 1);
    // Rien à refaire au démarrage suivant.
    assert_eq!(
        lecture::completer_factures_sans_totaux(b.pool())
            .await
            .unwrap(),
        0
    );
    b.fermer().await;
}

#[tokio::test]
async fn lignes_relues_contre_le_texte_imprime_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-texte@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let (ligne, ref_ligne): (i64, Option<String>) = sqlx::query_as(
        "select id, reference from ligne_document where document_id = $1 order by rang limit 1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    // Éco unitaire lue à 4 décimales (total ÷ quantité) alors que le texte imprime 0.01.
    sqlx::query(
        "update ligne_document set quantite = 6, ecomob_ht = 0.0141, deee_ht = null where id = $1",
    )
    .bind(ligne)
    .execute(b.pool())
    .await
    .unwrap();
    sqlx::query(
        "update document set texte = coalesce(texte, '') || E'\nECO MAISON :   6   0.01   0.08\n'
         where id = $1",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(
        lecture::corriger_lignes_selon_texte(b.pool())
            .await
            .unwrap(),
        1
    );
    let eco: Decimal = sqlx::query_scalar("select ecomob_ht from ligne_document where id = $1")
        .bind(ligne)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(eco, dec!(0.01));
    let trace: Value = sqlx::query_scalar("select ajustements from ligne_document where id = $1")
        .bind(ligne)
        .fetch_one(b.pool())
        .await
        .unwrap();
    // (la quantité forcée à 6 fait aussi corriger le prix : la trace garde les deux règles)
    assert!(
        trace
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["regle"] == "eco_imprimee" && a["champ"] == "ecomob_ht")
    );
    // Rien à refaire au démarrage suivant ; une ligne corrigée à la main n'est jamais touchée.
    assert_eq!(
        lecture::corriger_lignes_selon_texte(b.pool())
            .await
            .unwrap(),
        0
    );
    sqlx::query("update ligne_document set ecomob_ht = 0.0141, corrigee_le = now() where id = $1")
        .bind(ligne)
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(
        lecture::corriger_lignes_selon_texte(b.pool())
            .await
            .unwrap(),
        0
    );
    let _ = ref_ligne;
}

#[tokio::test]
async fn taxe_sucre_et_tva_par_code_reprises_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-taxe@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    // Une seule ligne, lue comme LIDIS avant 0.25.1 : taxe sucre dans les annexes, sans taux.
    let ligne: i64 = sqlx::query_scalar(
        "select id from ligne_document where document_id = $1 order by rang limit 1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    sqlx::query("delete from ligne_document where document_id = $1 and id <> $2")
        .bind(id)
        .bind(ligne)
        .execute(b.pool())
        .await
        .unwrap();
    sqlx::query(
        "update ligne_document set reference = '0518280', quantite = 48,
                prix_unitaire_ht = 0.519, montant_ht = 24.91, taux_tva = null,
                deee_ht = null, ecomob_ht = null
         where id = $1",
    )
    .bind(ligne)
    .execute(b.pool())
    .await
    .unwrap();
    sqlx::query(
        "update document set texte = $2, montant_ht = 30.82, montant_tva = 1.69,
                annexes_ht = 5.91, verifie_le = null
         where id = $1",
    )
    .bind(id)
    .bind(
        "PET 50CL CRISTALINE JUS Pomme Peche Poi0518280 1 24,91 0,519  0,519224\n\n\
         EAN : 3254382055845\n\nTaxe: Taxe sucre 0,0204€ 1 0,96 0,020\n\n\
         VENTILATION / CODE TVA\n5,50 % TAUX 20,00\n",
    )
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(lecture::corriger_taxes_et_tva(b.pool()).await.unwrap(), 1);
    let (pu, mt, taux): (Decimal, Decimal, Option<Decimal>) = sqlx::query_as(
        "select prix_unitaire_ht, montant_ht, taux_tva from ligne_document where id = $1",
    )
    .bind(ligne)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!((pu, mt, taux), (dec!(0.5394), dec!(25.87), Some(dec!(5.5))));
    let annexes: Option<Decimal> =
        sqlx::query_scalar("select annexes_ht from document where id = $1")
            .bind(id)
            .fetch_one(b.pool())
            .await
            .unwrap();
    assert_eq!(annexes, Some(dec!(4.95)));
    // Rien à refaire au démarrage suivant.
    assert_eq!(lecture::corriger_taxes_et_tva(b.pool()).await.unwrap(), 0);
}

#[tokio::test]
async fn quantite_lue_comme_montant_recalee_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-qte@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    // Ligne lue avant le contrôle des quantités : montant de la ligne pris pour la quantité.
    let (rang, juste): (i32, Decimal) = sqlx::query_as(
        "select rang, quantite from ligne_document
         where document_id = $1 and quantite > 1 and prix_unitaire_ht <> 1
           and montant_ht is not null order by rang limit 1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    sqlx::query(
        "update ligne_document set quantite = montant_ht where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(lecture::recaler_quantites_lues(b.pool()).await.unwrap(), 1);
    let q: Decimal = sqlx::query_scalar(
        "select quantite from ligne_document where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(q, juste);
    // La valeur d'avant et la règle restent sur la ligne.
    let trace: Value = sqlx::query_scalar(
        "select ajustements from ligne_document where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(trace[0]["regle"], "montant_sur_prix");
    assert_eq!(trace[0]["champ"], "quantite");
    // Rien à refaire au démarrage suivant.
    assert_eq!(lecture::recaler_quantites_lues(b.pool()).await.unwrap(), 0);
    // Colis mal lu (7 × PCB = 7 fois la quantité, qui seule donne le montant) : colis 1.
    sqlx::query(
        "update ligne_document set colis = 7, pcb = $3 where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .bind(juste)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(lecture::recaler_quantites_lues(b.pool()).await.unwrap(), 1);
    let (q, colis): (Decimal, Option<Decimal>) = sqlx::query_as(
        "select quantite, colis from ligne_document where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!((q, colis), (juste, Some(Decimal::ONE)));
    assert_eq!(lecture::recaler_quantites_lues(b.pool()).await.unwrap(), 0);
    // Chaque recalage est noté au journal, avec la valeur d'avant.
    let traces: i64 = sqlx::query_scalar(
        "select count(*) from journal where action = 'rattrapage'
           and details->>'regle' = 'quantités recalées'",
    )
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(traces, 2);
    // Une ligne corrigée à la main n'est jamais recalée, même si sa quantité semble fausse.
    sqlx::query(
        "update ligne_document set colis = 7, corrigee_le = now()
         where document_id = $1 and rang = $2",
    )
    .bind(id)
    .bind(rang)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(lecture::recaler_quantites_lues(b.pool()).await.unwrap(), 0);
    let colis: Option<Decimal> =
        sqlx::query_scalar("select colis from ligne_document where document_id = $1 and rang = $2")
            .bind(id)
            .bind(rang)
            .fetch_one(b.pool())
            .await
            .unwrap();
    assert_eq!(colis, Some(Decimal::from(7)));
    b.fermer().await;
}

/// BL Polyflame : en-tête de l'expédition en ligne 1, intitulés des articles en anglais en
/// ligne 3, décimales écrites « ,25 ».
fn bl_polyflame() -> Vec<u8> {
    xlsx(&[
        v(&[
            "Grpd PT no",
            "DC",
            "Debtor",
            "Name",
            "Delivery name",
            "Delivery city",
            "Deliv Country",
            "Shipment date",
            "Delivery Service",
            "Nb colis",
            "Weight",
            "Forwarder",
        ]),
        v(&[
            "1136888",
            "RFR3",
            "413728",
            "FRODIS LA FOIR FOUILLE-FROUARD DISTR.",
            "FOIRFOUILLE FROUARD",
            "FROUARD",
            "30/11/26",
            "STD",
            "74-MAZET",
            "52",
            "267",
            "3",
        ]),
        v(&[
            "",
            "",
            "PT",
            "SO",
            "Line",
            "Item",
            "Description",
            "Quantity",
            "Price",
            "Nb cart",
            "EAN Product",
            "EAN Inner",
        ]),
        v(&[
            "",
            "",
            "1054366",
            "798491",
            "1",
            "40009708",
            "PROF TRANSPARENT REFIL ROUND FLINT DL-25",
            "25",
            ",25",
            ",025",
            "3661075377229",
            "3661075377236",
        ]),
        v(&[
            "",
            "",
            "1054366",
            "798491",
            "2",
            "40804530",
            "PROF ZEN TRANSPARENT FR - 4PCS",
            "12",
            ",79",
            ",1666666667",
            "3661075208318",
            "3661075208325",
        ]),
        v(&[
            "",
            "",
            "1054366",
            "798491",
            "7",
            "41430337",
            "TEKMEE REAL 45W 3 PORT WALL CHARGER DL10",
            "12",
            "7,95",
            ",1666666667",
            "3661075372354",
            "3661075412784",
        ]),
        v(&[
            "",
            "",
            "1054366",
            "798491",
            "16",
            "40519092",
            "GOLDORAK 20 PCS CIGARETTE PACK DL-12",
            "12",
            "0",
            ",1",
            "3661075343484",
            "3661075343491",
        ]),
    ])
}

#[tokio::test]
async fn bl_en_anglais_chiffre_meme_avec_une_correspondance_apprise_pauvre() {
    use gmflow_core::lecture::tableau_articles as ta;
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    // Une fiche garde, pour la première ligne de ce gabarit, une correspondance sans quantité
    // ni prix (désignation + nombre de cartons) : elle ne doit pas masquer les intitulés.
    let fichier = bl_polyflame();
    let grilles = ta::grilles_classeur(&fichier).unwrap();
    let empreinte = ta::empreinte(&grilles[0], 0).unwrap();
    sqlx::query("insert into fournisseur (nom, nom_normalise, colonnes_tableur) values ('Polyflame', 'polyflame', $1)")
        .bind(json!({ empreinte: { "designation": 6, "colis": 9 } }))
        .execute(b.pool())
        .await
        .unwrap();
    let m = mail(
        &b,
        a,
        &fixtures::eml("tab-pf@test", "BL", &[("bl.xlsx", "", &fichier)], false),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    assert_eq!(nb_lignes(&b, id).await, 4);
    let ligne: (
        Option<String>,
        Option<Decimal>,
        Option<Decimal>,
        Option<String>,
    ) = sqlx::query_as(
        "select reference, quantite, prix_unitaire_ht, gencod from ligne_document
         where document_id = $1 and rang = 0",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(
        ligne,
        (
            Some("40009708".into()),
            Some(dec!(25)),
            Some(dec!(0.25)),
            Some("3661075377229".into())
        )
    );
    let (ht, tva, ttc, confiance, _) = totaux(&b, id).await;
    // 25 × 0,25 + 12 × 0,79 + 12 × 7,95 + 12 × 0 = 111,13 ; TVA 20 %.
    assert_eq!(
        (ht, tva, ttc),
        (Some(dec!(111.13)), Some(dec!(22.23)), Some(dec!(133.36)))
    );
    assert_eq!(confiance["colonnes_source"], "entete");
    assert_eq!(confiance["montants_calcules"], json!(["ht", "tva", "ttc"]));
    assert_eq!(faux.appels().len(), 1, "aucune question sur les colonnes");
    b.fermer().await;
}

#[tokio::test]
async fn tableur_lu_avec_une_feuille_de_detail_relu_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-detail@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let n: i64 = sqlx::query_scalar("select count(*) from ligne_document where document_id = $1")
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(lecture::relire_tableurs_mal_lus(b.pool()).await.unwrap(), 0);
    // Lu avant 0.7.3 : la feuille « détail gencod fille » ajoutait un article déjà lu, sans prix.
    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite)
         select document_id, 1000, reference, designation || ' SPECIFIQUE', quantite
         from ligne_document where document_id = $1 and reference is not null
         order by rang limit 1",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(lecture::relire_tableurs_mal_lus(b.pool()).await.unwrap(), 1);
    assert_eq!(lire_le_document(&b, m).await, id);
    let apres: i64 =
        sqlx::query_scalar("select count(*) from ligne_document where document_id = $1")
            .bind(id)
            .fetch_one(b.pool())
            .await
            .unwrap();
    assert_eq!(apres, n);
    // Une seule fois.
    assert_eq!(lecture::relire_tableurs_mal_lus(b.pool()).await.unwrap(), 0);
    b.fermer().await;
}

/// Lu avant 0.14.0 : la feuille de détail était ignorée. Une pièce avec un lot présumé et sans
/// composant est relue une fois au démarrage.
#[tokio::test]
async fn tableur_avec_un_lot_relu_une_fois_pour_ses_composants() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-lot@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    // Pas de lot : rien à relire.
    assert_eq!(
        lecture::relire_tableurs_sans_enfants(b.pool())
            .await
            .unwrap(),
        0
    );
    sqlx::query(
        "update ligne_document set designation = 'LOT DE 3 PANIERS'
         where id = (select min(id) from ligne_document where document_id = $1)",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(
        lecture::relire_tableurs_sans_enfants(b.pool())
            .await
            .unwrap(),
        1
    );
    assert_eq!(lire_le_document(&b, m).await, id);
    // Une seule fois, même si la pièce n'a toujours pas de composant.
    sqlx::query(
        "update ligne_document set designation = 'LOT DE 3 PANIERS'
         where id = (select min(id) from ligne_document where document_id = $1)",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(
        lecture::relire_tableurs_sans_enfants(b.pool())
            .await
            .unwrap(),
        0
    );
    b.fermer().await;
}

#[tokio::test]
async fn code_eco_mobilier_pris_pour_un_montant_relu_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-ecomob@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    assert_eq!(
        lecture::relire_codes_eco_mobilier(b.pool()).await.unwrap(),
        0
    );
    // Lu avant 0.10.1 : « Code produit éco-mobilier » pris pour l'éco-mobilier HT.
    let code = "update ligne_document set ecomob_ht = 2020123456
                where id = (select min(id) from ligne_document where document_id = $1)";
    sqlx::query(code).bind(id).execute(b.pool()).await.unwrap();
    assert_eq!(
        lecture::relire_codes_eco_mobilier(b.pool()).await.unwrap(),
        1
    );
    assert_eq!(lire_le_document(&b, m).await, id);
    let codes = "select count(*) from ligne_document where document_id = $1 and ecomob_ht >= 1000";
    let n: i64 = sqlx::query_scalar(codes)
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    // Une seule relecture ; ensuite (ou sur une pièce validée) le code est seulement effacé.
    sqlx::query(code).bind(id).execute(b.pool()).await.unwrap();
    assert_eq!(
        lecture::relire_codes_eco_mobilier(b.pool()).await.unwrap(),
        0
    );
    let n: i64 = sqlx::query_scalar(codes)
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    b.fermer().await;
}

/// Quantité imprimée en colis (2 colis de 10 à 1,50 € = 30 €) : la quantité devient 20, et la
/// valeur lue (2) reste sur la ligne avec la règle appliquée.
#[tokio::test]
async fn quantite_recalee_gardee_dans_la_trace() {
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let l = vec![
        v(&[
            "Référence",
            "Désignation",
            "Cond.",
            "Quantité",
            "Prix unitaire HT",
            "Montant HT",
        ]),
        v(&["Z1", "Lampe", "10", "2", "1.5", "30"]),
        v(&["Z2", "Vase", "1", "3", "2", "6"]),
    ];
    let m = mail(
        &b,
        a,
        &fixtures::eml("tab-trace@test", "BL", &[("bl.xlsx", "", &xlsx(&l))], false),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let lignes: Vec<(String, Decimal, Value)> = sqlx::query_as(
        "select reference, quantite, ajustements from ligne_document
         where document_id = $1 order by rang",
    )
    .bind(id)
    .fetch_all(b.pool())
    .await
    .unwrap();
    assert_eq!(lignes.len(), 2);
    assert_eq!(lignes[0].1, Decimal::from(20));
    let trace = lignes[0].2.as_array().unwrap();
    assert!(trace.iter().any(|t| t["regle"] == "colis_x_pcb"
        && t["champ"] == "quantite"
        && t["avant"].to_string().contains('2')
        && t["apres"].to_string().contains("20")));
    assert_eq!(lignes[1].2, json!([]), "ligne lue juste : aucune trace");
    b.fermer().await;
}

/// Tableur « pivot » de JJA : « Nb_pieces » est la quantité, « Montant_DEEE » et
/// « Montant_Ecomobilier » sont des éco-participations, pas le montant de la ligne.
#[tokio::test]
async fn tableur_pivot_quantite_et_eco_participations() {
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let l = vec![
        v(&[
            "NUMERO_BL",
            "Reference",
            "Gencode",
            "Libelle",
            "Colisage",
            "Nb_Colis",
            "Nb_pieces",
            "Prix_unitaire",
            "Montant_Ecomobilier",
            "Montant_DEEE",
        ]),
        v(&[
            "BL-77",
            "219655A",
            "3560231349349",
            "Toile",
            "4",
            "1",
            "4",
            "6.5",
            "0.37",
            "0",
        ]),
        v(&[
            "BL-77",
            "218912",
            "3560231185251",
            "Soliflore",
            "12",
            "2",
            "24",
            "2.25",
            "0",
            "0.04",
        ]),
    ];
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-pivot@test",
            "BL",
            &[("pivot.xlsx", "", &xlsx(&l))],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    type LignePivot = (
        Decimal,
        Decimal,
        Option<Decimal>,
        Option<Decimal>,
        Option<Decimal>,
    );
    let lignes: Vec<LignePivot> = sqlx::query_as(
        "select quantite, prix_unitaire_ht, montant_ht, ecomob_ht, deee_ht
             from ligne_document where document_id = $1 order by rang",
    )
    .bind(id)
    .fetch_all(b.pool())
    .await
    .unwrap();
    assert_eq!(lignes.len(), 2);
    assert_eq!(lignes[0].0, Decimal::from(4));
    assert_eq!(lignes[0].2, Some(Decimal::from(26)));
    assert_eq!(lignes[0].3, Some(Decimal::new(37, 2)));
    assert_eq!(lignes[1].0, Decimal::from(24));
    assert_eq!(lignes[1].2, Some(Decimal::from(54)));
    assert_eq!(lignes[1].4, Some(Decimal::new(4, 2)));
    b.fermer().await;
}

/// Le même BL reçu en deux fichiers (l'un chiffré, l'autre sans prix) : un seul reste, l'autre
/// est écarté comme double et peut être remis à contrôler.
#[tokio::test]
async fn bl_recu_en_double_un_seul_garde() {
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let chiffre = vec![
        v(&[
            "Référence",
            "Désignation",
            "Quantité",
            "Prix unitaire HT",
            "Montant HT",
        ]),
        v(&["Z1", "Lampe", "2", "5", "10"]),
    ];
    let sans_prix = vec![
        v(&["Référence", "Désignation", "Quantité"]),
        v(&["Z1", "Lampe", "2"]),
    ];
    let m1 = mail(
        &b,
        a,
        &fixtures::eml(
            "dbl-1@test",
            "BL",
            &[("a.xlsx", "", &xlsx(&sans_prix))],
            false,
        ),
    )
    .await;
    let premier = lire_le_document(&b, m1).await;
    let m2 = mail(
        &b,
        a,
        &fixtures::eml(
            "dbl-2@test",
            "BL",
            &[("b.xlsx", "", &xlsx(&chiffre))],
            false,
        ),
    )
    .await;
    let second = lire_le_document(&b, m2).await;
    let etat = |id: i64| {
        let pool = b.pool().clone();
        async move {
            sqlx::query_as::<_, (String, Option<Value>)>(
                "select etat, ecartement from document where id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // Le fichier chiffré est gardé, même arrivé en second.
    assert_eq!(etat(second).await.0, "lu");
    let (e, ecartement) = etat(premier).await;
    assert_eq!(e, "ignore");
    let ecartement = ecartement.unwrap();
    assert_eq!(ecartement["motif"], "doublon");
    assert_eq!(ecartement["double_de"], second);
    assert_eq!(ecartement["avant"]["etat"], "lu");
    b.fermer().await;
}

/// Tableur lu avant 0.13.1 avec l'écotaxe de la ligne prise par unité (éco plus chère que
/// l'article) : relu une fois au démarrage. Une ligne qui ne nomme aucun article est effacée.
#[tokio::test]
async fn colonnes_mal_prises_relues_et_lignes_sans_article_effacees() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-colonnes@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    assert_eq!(
        lecture::relire_tableurs_colonnes(b.pool()).await.unwrap(),
        0
    );
    let eco = "update ligne_document set deee_ht = prix_unitaire_ht * 5
               where id = (select min(id) from ligne_document where document_id = $1)";
    sqlx::query(eco).bind(id).execute(b.pool()).await.unwrap();
    assert_eq!(
        lecture::relire_tableurs_colonnes(b.pool()).await.unwrap(),
        1
    );
    assert_eq!(lire_le_document(&b, m).await, id);
    let aberrantes = "select count(*) from ligne_document where document_id = $1
                      and prix_unitaire_ht > 0 and deee_ht >= prix_unitaire_ht";
    let n: i64 = sqlx::query_scalar(aberrantes)
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(n, 0);
    // Une seule relecture.
    sqlx::query(eco).bind(id).execute(b.pool()).await.unwrap();
    assert_eq!(
        lecture::relire_tableurs_colonnes(b.pool()).await.unwrap(),
        0
    );

    let compte = "select count(*) from ligne_document where document_id = $1";
    let avant: i64 = sqlx::query_scalar(compte)
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    sqlx::query(
        "insert into ligne_document (document_id, rang, quantite, montant_ht)
         values ($1, 999, 374, 702.25)",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    assert_eq!(
        lecture::effacer_lignes_sans_article(b.pool())
            .await
            .unwrap(),
        1
    );
    let apres: i64 = sqlx::query_scalar(compte)
        .bind(id)
        .fetch_one(b.pool())
        .await
        .unwrap();
    assert_eq!(apres, avant);
    assert_eq!(
        lecture::effacer_lignes_sans_article(b.pool())
            .await
            .unwrap(),
        0
    );
    b.fermer().await;
}

/// Rattrapage des lignes (0.13.2) : flèche devant la référence retirée, montant absent
/// recalculé quand le HT s'explique, avoir aux lignes négatives remis en positif.
#[tokio::test]
async fn lignes_rattrapees_au_demarrage() {
    let faux = FauxClaude::new(&facture_ht_seul(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let m = mail(
        &b,
        a,
        &fixtures::eml(
            "tab-rattrapage@test",
            "Facture",
            &[("facture.xlsx", "", &facture_sud_trading())],
            false,
        ),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    let premiere: i64 =
        sqlx::query_scalar("select min(id) from ligne_document where document_id = $1")
            .bind(id)
            .fetch_one(b.pool())
            .await
            .unwrap();
    let (montant, ht): (Option<Decimal>, Option<Decimal>) = sqlx::query_as(
        "select l.montant_ht, d.montant_ht from ligne_document l join document d
         on d.id = l.document_id where l.id = $1",
    )
    .bind(premiere)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert!(montant.is_some() && ht.is_some());
    sqlx::query(
        "update ligne_document set montant_ht = null,
                reference = '---->' || coalesce(reference, 'X')
         where id = $1",
    )
    .bind(premiere)
    .execute(b.pool())
    .await
    .unwrap();
    assert!(lecture::rattraper_lignes(b.pool()).await.unwrap() >= 1);
    let (m2, r): (Option<Decimal>, Option<String>) =
        sqlx::query_as("select montant_ht, reference from ligne_document where id = $1")
            .bind(premiere)
            .fetch_one(b.pool())
            .await
            .unwrap();
    assert_eq!(m2, montant, "montant recalculé : quantité × prix");
    assert!(!r.unwrap_or_default().contains('>'));
    // Avoir aux lignes négatives.
    sqlx::query("update document set type = 'avoir', montant_ht = -montant_ht where id = $1")
        .bind(id)
        .execute(b.pool())
        .await
        .unwrap();
    sqlx::query("update ligne_document set montant_ht = -montant_ht where document_id = $1")
        .bind(id)
        .execute(b.pool())
        .await
        .unwrap();
    assert!(lecture::rattraper_lignes(b.pool()).await.unwrap() >= 1);
    let (neg, ht2): (i64, Decimal) = sqlx::query_as(
        "select (select count(*) from ligne_document where document_id = $1 and montant_ht < 0),
                montant_ht from document where id = $1",
    )
    .bind(id)
    .fetch_one(b.pool())
    .await
    .unwrap();
    assert_eq!(neg, 0);
    assert!(ht2 > Decimal::ZERO);
    assert_eq!(lecture::rattraper_lignes(b.pool()).await.unwrap(), 0);
    b.fermer().await;
}

/// Reliquats (« ON BACK ORDER ») sous les articles livrés : hors des lignes et du montant du BL ;
/// un BL lu avant 0.27.3 est relu une fois au démarrage.
#[tokio::test]
async fn reliquats_hors_du_bl_et_bl_deja_lu_relu_au_demarrage() {
    let faux = FauxClaude::new(&bl_sans_lignes(), "{}");
    let b = banc(&faux).await;
    let a = societe(&b).await;
    let fichier = xlsx(&[
        v(&["DELIVERY NOTE"]),
        v(&[
            "Product Code",
            "Description",
            "Quantity",
            "Unit Price",
            "Barcode",
        ]),
        v(&["AA10", "Ours", "24", "€1.50", "4006381333931"]),
        v(&["AA11", "Panier", "10", "€2.00", "5901234123457"]),
        v(&["ON BACK ORDER"]),
        v(&[
            "Product Code",
            "Due Date",
            "Quantity",
            "Unit Price",
            "Barcode",
        ]),
        v(&["AA12", "24/02/2027", "24", "€4.00", "4012345678901"]),
    ]);
    let m = mail(
        &b,
        a,
        &fixtures::eml("tab-rel@test", "BL", &[("bl.xlsx", "", &fichier)], false),
    )
    .await;
    let id = lire_le_document(&b, m).await;
    assert_eq!(nb_lignes(&b, id).await, 2);
    // 24 × 1,50 + 10 × 2,00.
    assert_eq!(totaux(&b, id).await.0, Some(dec!(56.00)));
    // Rien à relire : ses lignes sont déjà les seules livrées.
    assert_eq!(
        lecture::relire_tableurs_reliquats(b.pool()).await.unwrap(),
        0
    );

    sqlx::query(
        "insert into ligne_document (document_id, rang, reference, designation, quantite,
             prix_unitaire_ht, montant_ht)
         values ($1, 2, 'AA12', '24/02/2027', 24, 4, 96)",
    )
    .bind(id)
    .execute(b.pool())
    .await
    .unwrap();
    sqlx::query("update document set montant_ht = 152 where id = $1")
        .bind(id)
        .execute(b.pool())
        .await
        .unwrap();
    assert_eq!(
        lecture::relire_tableurs_reliquats(b.pool()).await.unwrap(),
        1
    );
    assert_eq!(lire_le_document(&b, m).await, id);
    assert_eq!(nb_lignes(&b, id).await, 2);
    assert_eq!(totaux(&b, id).await.0, Some(dec!(56.00)));
    // Une seule fois.
    assert_eq!(
        lecture::relire_tableurs_reliquats(b.pool()).await.unwrap(),
        0
    );
    b.fermer().await;
}
