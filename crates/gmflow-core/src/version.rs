//! Version de GMFlow : numéro du `Cargo.toml` de l'espace de travail (versionnage sémantique,
//! voir `docs/versions.md`) et commit court posé à la construction de l'image (`GMFLOW_COMMIT`).
//! Le worker note la sienne dans `parametre` au démarrage : l'app montre les deux, ce qui dit
//! si les deux conteneurs tournent bien sur la même version.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::parametre;

/// Numéro de version (ex. `0.1.0`).
pub const NUMERO: &str = env!("CARGO_PKG_VERSION");
/// Commit court de la construction, absent hors image.
pub const COMMIT: Option<&str> = option_env!("GMFLOW_COMMIT");

/// Version affichée : `0.1.0 (33e2a69)`, ou `0.1.0` sans commit connu.
pub fn texte() -> String {
    match COMMIT.filter(|c| !c.is_empty()) {
        Some(c) => format!("{NUMERO} ({c})"),
        None => NUMERO.to_string(),
    }
}

/// Le worker note sa version au démarrage.
pub async fn noter_worker(pool: &PgPool) -> sqlx::Result<()> {
    parametre::ecrire(pool, parametre::VERSION_WORKER, &json!(texte())).await
}

/// Version notée par le worker, si un worker a déjà démarré.
pub async fn worker(pool: &PgPool) -> sqlx::Result<Option<String>> {
    Ok(parametre::lire(pool, parametre::VERSION_WORKER)
        .await?
        .and_then(|v| match v {
            Value::String(s) => Some(s),
            _ => None,
        }))
}
