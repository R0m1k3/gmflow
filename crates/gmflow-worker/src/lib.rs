//! Worker GMFlow : relève IMAP, test des boîtes, lecture des pièces jointes, fiches
//! fournisseurs, dépôts Dext/Yooz et alertes, séances setup-token et test du jeton Claude.

pub mod controle_trame;
pub mod decoupage;
pub mod envoi;
pub mod envoi_facture;
pub mod fournisseur;
mod garde;
pub mod lecture;
pub mod logiflow;
pub mod orchestre;
pub mod planif;
pub mod portail;
pub mod purge;
pub mod redaction;
pub mod relance;
pub mod relances;
pub mod releve;
pub mod reponse;
pub mod rtmp;
pub mod sante;
pub mod serveur_api;
pub mod setup_token;
pub mod tableau;
pub mod test_boite;
pub mod test_jeton;
pub mod tri;

use std::sync::Arc;
use std::time::Duration;

use apalis::prelude::*;
use gmflow_core::config::Config;
use gmflow_core::crypto::Chiffreur;
use gmflow_core::file::{
    self, TacheBoite, TacheClaude, TacheEnvoi, TacheLecture, TacheRedaction, TacheTri,
};
use gmflow_core::imap::Transport;
use sqlx::PgPool;

pub use setup_token::DelaisSeance;

#[derive(Clone)]
pub struct Contexte {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub chiffreur: Chiffreur,
    pub transport: Transport,
    pub delais: DelaisSeance,
    /// Tâches en cours et finies de chaque file (pour relancer une file sans rien doubler).
    pub suivi: Arc<relance::Suivi>,
    /// Pause de base avant la relance d'une file (× numéro de relance, 12 fois au plus).
    pub relance_base: Duration,
}

impl Contexte {
    pub fn new(pool: PgPool, config: Config, transport: Transport, delais: DelaisSeance) -> Self {
        Self {
            pool,
            chiffreur: Chiffreur::new(&config.cle),
            config: Arc::new(config),
            transport,
            delais,
            suivi: Arc::default(),
            relance_base: Duration::from_secs(5),
        }
    }
}

async fn tache_boite(
    tache: TacheBoite,
    ctx: Data<Contexte>,
    id: TaskId,
) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_BOITES, &id, async {
            match tache {
                TacheBoite::Releve { boite_id } => {
                    releve::relever(&ctx, boite_id).await?;
                }
                TacheBoite::TestBoite { boite_id } => test_boite::tester(&ctx, boite_id).await?,
                TacheBoite::Essai { essai_id } => test_boite::essayer(&ctx, essai_id).await?,
            }
            Ok(())
        })
        .await
}

async fn tache_claude(
    tache: TacheClaude,
    ctx: Data<Contexte>,
    id: TaskId,
) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_CLAUDE, &id, async {
            match tache {
                TacheClaude::SeanceSetupToken { seance_id } => {
                    setup_token::executer(&ctx, seance_id).await?
                }
                TacheClaude::TestJeton => test_jeton::tester(&ctx).await?,
                TacheClaude::ControlerTrame {
                    document_id,
                    forcer,
                } => controle_trame::executer(&ctx, document_id, forcer).await?,
            }
            Ok(())
        })
        .await
}

async fn tache_lecture(
    tache: TacheLecture,
    ctx: Data<Contexte>,
    id: TaskId,
) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_LECTURE, &id, async {
            match tache {
                TacheLecture::LireDocument {
                    document_id,
                    forcer,
                    approfondie,
                    hors_quota,
                } => lecture::lire(&ctx, document_id, forcer, approfondie, hors_quota).await?,
            }
            Ok(())
        })
        .await
}

async fn tache_envoi(
    tache: TacheEnvoi,
    ctx: Data<Contexte>,
    id: TaskId,
) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_ENVOI, &id, async {
            match tache {
                TacheEnvoi::Deposer {
                    document_id,
                    forcer,
                    auteur_id,
                } => envoi::deposer(&ctx, document_id, forcer, auteur_id).await?,
                TacheEnvoi::DeposerPrevu {
                    prevu_id,
                    document_id,
                    forcer,
                    auteur_id,
                } => envoi::deposer_prevu(&ctx, prevu_id, document_id, forcer, auteur_id).await?,
                TacheEnvoi::TestExpedition { destinataire } => {
                    envoi::tester_expedition(&ctx, &destinataire).await?
                }
                TacheEnvoi::TestServeurApi => serveur_api::tester(&ctx).await?,
                TacheEnvoi::SynchroMagasin => serveur_api::synchroniser(&ctx).await?,
                TacheEnvoi::TestLogiflow => logiflow::tester(&ctx).await?,
                TacheEnvoi::SuiviLogiflow => logiflow::suivre(&ctx).await?,
                TacheEnvoi::RapprocherLogiflow { document_id } => {
                    logiflow::rapprocher(&ctx, document_id).await?
                }
                TacheEnvoi::VerifierArticlesBl { document_id } => {
                    serveur_api::verifier_bl(&ctx, document_id).await?
                }
                TacheEnvoi::Alertes => {
                    reponse::interrompus(&ctx.pool).await?;
                    envoi_facture::interrompus(&ctx.pool).await?;
                    envoi::alertes(&ctx).await?
                }
                TacheEnvoi::EnvoyerReponse {
                    brouillon_id,
                    auteur_id,
                } => reponse::envoyer(&ctx, brouillon_id, auteur_id).await?,
                TacheEnvoi::EnvoyerFacture {
                    envoi_id,
                    auteur_id,
                } => envoi_facture::envoyer(&ctx, envoi_id, auteur_id).await?,
            }
            Ok(())
        })
        .await
}

async fn tache_tri(tache: TacheTri, ctx: Data<Contexte>, id: TaskId) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_TRI, &id, async {
            match tache {
                TacheTri::TrierMail { mail_id } => tri::trier(&ctx, mail_id).await?,
            }
            Ok(())
        })
        .await
}

async fn tache_redaction(
    tache: TacheRedaction,
    ctx: Data<Contexte>,
    id: TaskId,
) -> Result<(), BoxDynError> {
    let c = &*ctx;
    c.suivi
        .executer(file::FILE_REDACTION, &id, async {
            match tache {
                TacheRedaction::GenererBrouillon { brouillon_id } => {
                    redaction::generer(&ctx, brouillon_id).await?
                }
            }
            Ok(())
        })
        .await
}

/// Une file sous le `Monitor` : nom neuf et reprise (pause, rangement des tâches de
/// l'incarnation précédente) à chaque relance.
macro_rules! enregistrer {
    ($monitor:expr, $ctx:expr, $file:expr, $stockage:path, $concurrence:expr, $tache:expr) => {{
        let ctx = $ctx.clone();
        $monitor.register(move |relance| {
            let (pool, suivi, base) = (ctx.pool.clone(), ctx.suivi.clone(), ctx.relance_base);
            let backend = $stockage(&ctx.pool).with_pubsub().before_start(move |_| {
                let (pool, suivi) = (pool.clone(), suivi.clone());
                async move {
                    relance::reprendre(&pool, &suivi, $file, relance, base).await?;
                    Ok(())
                }
            });
            WorkerBuilder::new(relance::nom_worker($file, relance))
                .backend(backend)
                .data(ctx.clone())
                .concurrency($concurrence)
                .parallelize(tokio::spawn)
                .build($tache)
        })
    }};
}

/// Lance les six files apalis sous un `Monitor` : `boites` (4 tâches à la fois), `claude`
/// (1), `lecture` (2), `envoi` (1 : un dépôt n'en croise jamais un autre), `tri` (2) et
/// `redaction` (1), jusqu'à ce que `arret` passe à vrai (jamais en production). Une file qui
/// s'arrête sur une erreur est relancée sans limite (voir [`relance`]). LISTEN/NOTIFY : une
/// tâche poussée par l'app est prise tout de suite, sans attendre le tour de scrutation.
pub async fn lancer_files(
    ctx: Contexte,
    arret: tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let suivi = ctx.suivi.clone();
    let arret_relance = arret.clone();
    let monitor = Monitor::new().should_restart(move |w, e| {
        relance::relancer_apres(&suivi, &arret_relance, w.name(), w.is_shutting_down(), e)
    });
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_BOITES,
        file::stockage_boites,
        4,
        tache_boite
    );
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_CLAUDE,
        file::stockage_claude,
        1,
        tache_claude
    );
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_LECTURE,
        file::stockage_lecture,
        2,
        tache_lecture
    );
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_ENVOI,
        file::stockage_envoi,
        1,
        tache_envoi
    );
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_TRI,
        file::stockage_tri,
        2,
        tache_tri
    );
    let monitor = enregistrer!(
        monitor,
        ctx,
        file::FILE_REDACTION,
        file::stockage_redaction,
        1,
        tache_redaction
    );
    let mut arret = arret;
    monitor
        .run_with_signal(async move {
            let _ = arret.wait_for(|v| *v).await;
            Ok(())
        })
        .await
        .map_err(|e| anyhow::anyhow!("files arrêtées : {e}"))
}

pub async fn lancer(config: Config) -> anyhow::Result<()> {
    let pool = gmflow_core::db::connecter(&config.database_url).await?;
    gmflow_core::db::initialiser(&pool).await?;
    let ctx = Contexte::new(
        pool,
        config,
        Transport::depuis_env(),
        DelaisSeance::default(),
    );
    if gmflow_core::reglages::passer_quota_a_1000(&ctx.pool).await? {
        tracing::info!("quota de lecture relevé de 100 à 1000 appels par jour");
    }
    setup_token::fermer_seances_ouvertes(&ctx.pool).await?;
    envoi::envois_interrompus(&ctx.pool).await?;
    reponse::interrompus(&ctx.pool).await?;
    match lecture::completer_bl_sans_totaux(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            bl = n,
            "totaux des BL sans montants calculés depuis les lignes"
        ),
        Err(e) => tracing::warn!(erreur = %e, "calcul des totaux des BL sans montants"),
    }
    match gmflow_core::detail::rattacher_existants(&ctx.pool).await {
        Ok(f) if f.is_empty() => {}
        Ok(f) => {
            for id in &f {
                lecture::apres_detail(&ctx.pool, *id, false).await;
            }
            tracing::info!(
                factures = f.len(),
                "détails Excel rattachés à leur facture PDF"
            );
        }
        Err(e) => tracing::warn!(erreur = %e, "rattachement des détails Excel"),
    }
    match decoupage::revoir_decoupages(&ctx).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            fichiers = n,
            "PDF découpés à tort remis en un seul morceau : relus"
        ),
        Err(e) => tracing::warn!(erreur = %e, "revue des PDF découpés"),
    }
    match lecture::relire_tableurs_mal_lus(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "tableurs lus avec une feuille de détail : relus"
        ),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs mal lus"),
    }
    match lecture::revoir_pages_sans_articles(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "lectures complètes malgré des pages sans article"
        ),
        Err(e) => tracing::warn!(erreur = %e, "revue des pages sans article"),
    }
    match lecture::relire_textes_a_caractere_nul(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "pièces au texte à caractère nul : relues"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des textes à caractère nul"),
    }
    match lecture::relire_totaux_manques(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "factures longues lues sans total : relues"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des factures sans total"),
    }
    match lecture::relire_details_incomplets(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "détails Excel incomplets : relus"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des détails Excel"),
    }
    match lecture::relire_tableurs_sans_quantite(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "tableurs lus sans quantité : relus"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs sans quantité"),
    }
    match lecture::relire_tableurs_sans_enfants(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "tableurs lus sans les composants des lots : relus"
        ),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs sans composants"),
    }
    match lecture::relire_codes_eco_mobilier(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "tableurs lus avec le code éco-mobilier pris pour un montant : relus"
        ),
        Err(e) => tracing::warn!(erreur = %e, "relecture des codes éco-mobilier"),
    }
    match lecture::relire_tableurs_colonnes(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "tableurs aux colonnes mal prises : relus"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs aux colonnes mal prises"),
    }
    match lecture::relire_tableurs_prix_net(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "tableurs lus au prix brut : relus"),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs au prix brut"),
    }
    match gmflow_core::articles_magasin::reprendre_recherches_partielles(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "pièces cherchées au magasin avant 0.15.0 : toutes leurs lignes cherchées"
        ),
        Err(e) => tracing::warn!(erreur = %e, "reprise des recherches au magasin"),
    }
    match lecture::effacer_lignes_sans_article(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "lignes sans article effacées"),
        Err(e) => tracing::warn!(erreur = %e, "effacement des lignes sans article"),
    }
    match lecture::rattraper_lignes(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "lignes rattrapées (flèches, avoirs, montants)"),
        Err(e) => tracing::warn!(erreur = %e, "rattrapage des lignes"),
    }
    match lecture::recaler_quantites_lues(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "quantités lues recalées sur montant ÷ prix"),
        Err(e) => tracing::warn!(erreur = %e, "recalage des quantités lues"),
    }
    match lecture::corriger_lignes_selon_texte(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "lignes relues contre le texte imprimé : corrigées"
        ),
        Err(e) => tracing::warn!(erreur = %e, "correction des lignes d'après le texte"),
    }
    match lecture::corriger_taxes_et_tva(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "taxes par unité et taux de TVA par code repris"),
        Err(e) => tracing::warn!(erreur = %e, "taxes par unité et TVA par code"),
    }
    match lecture::corriger_gencods_et_references(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "gencods et références repris d'après le texte"),
        Err(e) => tracing::warn!(erreur = %e, "gencods et références d'après le texte"),
    }
    match lecture::relire_tableurs_lots_decales(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            documents = n,
            "tableurs relus : détail des lots, intitulés décalés"
        ),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs (lots, intitulés décalés)"),
    }
    match lecture::relire_tableurs_reliquats(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            documents = n,
            "tableurs aux reliquats lus comme livrés : relus"
        ),
        Err(e) => tracing::warn!(erreur = %e, "relecture des tableurs aux reliquats"),
    }
    match gmflow_core::rapprochement::relier_bl_cites(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            factures = n,
            "factures qui citent des BL rapprochées de nouveau"
        ),
        Err(e) => tracing::warn!(erreur = %e, "rapprochement des BL cités"),
    }
    match fournisseur::rattacher_pieces_de_portail(&ctx).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            pieces = n,
            "pièces de portail rattachées à leur fournisseur"
        ),
        Err(e) => tracing::warn!(erreur = %e, "rattachement des pièces de portail"),
    }
    match gmflow_core::doubles_bl::ranger_tout(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(pieces = n, "BL reçus en double écartés"),
        Err(e) => tracing::warn!(erreur = %e, "rangement des BL en double"),
    }
    match gmflow_core::rapprochement::relier_factures_sans_bl(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(factures = n, "factures sans BL rapprochées de nouveau"),
        Err(e) => tracing::warn!(erreur = %e, "rapprochement des factures sans BL"),
    }
    match lecture::completer_factures_sans_totaux(&ctx.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            factures = n,
            "TVA et TTC des factures sans totaux calculés depuis les lignes"
        ),
        Err(e) => tracing::warn!(erreur = %e, "calcul des totaux des factures sans TVA ni TTC"),
    }
    tokio::spawn(planif::boucle(ctx.clone()));
    tokio::spawn(sante::serveur(ctx.pool.clone()));
    // Worker bloqué durablement : il s'arrête de lui-même, Docker le relance.
    sante::surveiller(ctx.config.database_url.clone());
    tokio::spawn(orchestre::boucle(ctx.clone()));
    if let Err(e) = gmflow_core::version::noter_worker(&ctx.pool).await {
        tracing::warn!(erreur = %e, "version du worker non notée");
    }
    tracing::info!(
        transport = ?ctx.transport,
        version = %gmflow_core::version::texte(),
        "GMFlow worker démarré"
    );
    let (_garde, arret) = tokio::sync::watch::channel(false);
    lancer_files(ctx, arret).await
}
