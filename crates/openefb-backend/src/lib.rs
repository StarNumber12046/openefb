//! The OpenEFB cloud service.
//!
//! A self-hostable replacement for the efbX cloud. It serves the same
//! wire-compatible routes the Connector calls (`auth/validate.php`,
//! `version/checkVersion.php`, `php/getUserApps.php` and so on) against local
//! accounts, so OpenEFB users no longer depend on efbX accounts.
//!
//! The Instance operator supplies one efbX account for on-demand ingestion of
//! efbX-hosted assets; that account is never seen by OpenEFB users.

mod auth;
mod catalogue;
mod db;
mod assets;
mod ingestion;
mod routes;
mod version;

use axum::Router;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;

/// The configuration of the backend.
#[derive(Debug, Clone)]
pub struct Config {
    /// The address the HTTP server binds to.
    pub bind_address: SocketAddr,
    /// The path to the SQLite database file.
    pub database_path: PathBuf,
    /// The path to the operator credential file, if any.
    pub operator_credential: Option<PathBuf>,
    /// The efbX validate URL used by the operator for ingestion.
    pub operator_validate_url: String,
    /// The efbX refresh URL used by the operator for ingestion.
    pub operator_refresh_url: String,
}

/// The shared state of the backend, held by every route handler.
///
/// The SQLite connection is guarded by a mutex because rusqlite is
/// synchronous; each handler runs its database work on a blocking thread.
#[derive(Clone)]
pub struct State {
    pub db: Arc<Mutex<rusqlite::Connection>>,
    pub ingestion: Arc<ingestion::IngestionService>,
    pub config: Config,
}

impl State {
    /// Opens the database and runs migrations.
    pub fn new(config: Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(parent) = config.database_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = rusqlite::Connection::open(&config.database_path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db::migrate(&db)?;
        let db = Arc::new(Mutex::new(db));
        Ok(Self {
            db: db.clone(),
            ingestion: Arc::new(ingestion::IngestionService::new(db.clone())),
            config,
        })
    }
}

/// Builds the Axum application with all routes.
pub fn app(state: State) -> Router {
    routes::routes(state)
}

/// Runs the HTTP server until it is shut down.
pub async fn run(config: Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let state = State::new(config.clone())?;
    let listener = tokio::net::TcpListener::bind(config.bind_address).await?;
    info!(
        address = %config.bind_address,
        "openefb-backend listening"
    );
    axum::serve(listener, app(state)).await?;
    Ok(())
}

// Temporary check: verify State is Send + Sync for axum's with_state().
fn _assert_state_send_sync() {
    fn _assert_send_sync<T: Send + Sync>() {}
    _assert_send_sync::<State>();
}


