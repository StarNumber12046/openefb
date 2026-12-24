//! The OpenEFB cloud service.
//!
//! A self-hostable replacement for the efbX cloud. It serves the same
//! wire-compatible routes the Connector calls (`auth/validate.php`,
//! `version/checkVersion.php`, `php/getUserApps.php` and so on) against local
//! accounts, so OpenEFB users no longer depend on efbX accounts.
//!
//! The Instance operator supplies one efbX account for on-demand ingestion of
//! efbX-hosted assets; that account is never seen by OpenEFB users.

mod assets;
mod auth;
mod aviation_weather;
mod catalogue;
mod db;
mod discord_oauth;
mod ingestion;
mod local_apps;
mod navigraph;
mod presence;
mod routes;
mod social;
mod version;
mod windy;

pub use discord_oauth::{DiscordConfig, REQUIRED_GUILD_ID};
pub use local_apps::default_dir as default_local_apps_dir;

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
    /// Directory holding unpacked local app folders for premium packages.
    pub local_apps: PathBuf,
    /// Navigraph OAuth client ID for SimBrief device authorization.
    pub navigraph_client_id: Option<String>,
    /// Navigraph OAuth client secret for SimBrief device authorization.
    pub navigraph_client_secret: Option<String>,
    /// Windy Map Forecast API key delivered to signed-in WindyPLUS users.
    pub windy_api_key: Option<String>,
    /// The Discord OAuth2 application used for sign-in.
    pub discord: discord_oauth::DiscordConfig,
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
    pub presence: Arc<tokio::sync::RwLock<std::collections::HashMap<i64, serde_json::Value>>>,
    /// Short-lived one-use tickets for browser clients of the local social
    /// realtime WebSocket.
    pub social_realtime_tickets:
        Arc<tokio::sync::Mutex<std::collections::HashMap<String, (i64, std::time::Instant)>>>,
    pub navigraph_pending:
        Arc<tokio::sync::Mutex<std::collections::HashMap<String, (String, String)>>>,
    pub discord: Arc<discord_oauth::DiscordOAuth>,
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
            discord: Arc::new(discord_oauth::DiscordOAuth::new(config.discord.clone())),
            config,
            presence: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            social_realtime_tickets: Arc::new(tokio::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            navigraph_pending: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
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
    if let Some(path) = config.operator_credential.as_deref() {
        if path.is_file() {
            state.ingestion.set_credential_file(path).await?;
            info!(path = %path.display(), "loaded operator credential");
        } else {
            tracing::warn!(
                path = %path.display(),
                "operator credential file not found; upstream proxying is disabled"
            );
        }
    }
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
