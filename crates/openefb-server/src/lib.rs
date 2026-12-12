use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::middleware;
use axum::response::Json;
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tokio::sync::oneshot;
use tracing::{error, info};

mod account_session;
mod app_archive;
mod app_catalogue;
mod connector_api;
mod device_identity;
mod endpoint_policy;
mod oauth;
mod static_files;

pub use account_session::{
    AccountSessionConfig, AccountSessionService, AuthenticatedSession, SessionError,
};
pub use app_archive::ArchiveKeyError;
pub use app_catalogue::AppCatalogueEntry;
pub use connector_api::ApiAccountError;
pub use oauth::OAuthConfig;

pub const CONNECTOR_PORT: u16 = 35810;
pub const CONNECTOR_LOOPBACK_ORIGIN: &str = "http://127.0.0.1:35810";

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub app_name: &'static str,
    pub app_version: &'static str,
    /// Root of the installed `efbFiles` tree. It remains external to this
    /// repository because the frontend payload is proprietary.
    pub frontend_root: Option<std::path::PathBuf>,
}

pub struct ServerHandle {
    pub local_addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    archives: Arc<app_archive::AppArchiveStore>,
    api_access: Arc<connector_api::ConnectorApiAccess>,
    app_catalogue: Arc<app_catalogue::AppCatalogue>,
    oauth: Arc<oauth::OAuthService>,
}

impl ServerHandle {
    /// Binds the verified account used when signing frontend API requests.
    pub fn bind_account(&self, account: &str) -> Result<(), ApiAccountError> {
        self.api_access.bind_account(account)
    }

    /// Applies a restored efbX account session to the running server.
    ///
    /// The account is bound for the lifetime of the process, the session AES
    /// key unlocks the encrypted application archives and the authenticated
    /// catalogue decides which application documents receive an
    /// application-scoped token.
    pub fn apply_session(
        &self,
        session: &AuthenticatedSession,
        catalogue: &[AppCatalogueEntry],
    ) -> Result<(), SessionApplyError> {
        self.bind_account(&session.user_id)
            .map_err(SessionApplyError::Account)?;
        if let Some(key) = session.aes_key_base64.as_deref() {
            self.set_archive_key_base64(key)
                .map_err(SessionApplyError::Archive)?;
        }
        self.set_app_catalogue(catalogue);
        Ok(())
    }

    /// Replaces the authenticated installed-app catalogue. The catalogue
    /// determines which disk-backed application HTML documents receive an
    /// application-scoped API token.
    pub fn set_app_catalogue(&self, entries: &[AppCatalogueEntry]) {
        self.app_catalogue.replace(entries);
    }

    /// Removes the authenticated installed-app catalogue.
    pub fn clear_app_catalogue(&self) {
        self.app_catalogue.clear();
    }

    /// Selects the root containing the original per-account `Users`
    /// directories. VATSIM OAuth credentials are stored below this root.
    pub fn set_oauth_user_data_root(&self, root: Option<std::path::PathBuf>) {
        self.oauth.set_user_data_root(root);
    }

    /// Installs the Base64-encoded AES key returned by the authenticated
    /// efbX session. Existing decoded archives are discarded when the key
    /// changes.
    pub fn set_archive_key_base64(&self, encoded_key: &str) -> Result<(), ArchiveKeyError> {
        self.archives.set_key_base64(encoded_key)
    }

    /// Removes the authenticated archive key and discards decoded archives.
    pub fn clear_archive_key(&self) {
        self.archives.clear_key();
    }

    /// Signals the Axum server to stop accepting new connections and waits for
    /// the server thread to finish its graceful shutdown.
    pub fn shutdown(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }

        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                error!("OpenEFB server thread panicked during shutdown");
            }
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The failures that can occur while applying an account session.
#[derive(Debug)]
pub enum SessionApplyError {
    Account(ApiAccountError),
    Archive(ArchiveKeyError),
}

impl std::fmt::Display for SessionApplyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionApplyError::Account(error) => write!(formatter, "{error}"),
            SessionApplyError::Archive(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for SessionApplyError {}

pub fn spawn_server(config: ServerConfig) -> Result<ServerHandle, std::io::Error> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let listener = runtime.block_on(tokio::net::TcpListener::bind(config.bind_addr))?;
    let local_addr = listener.local_addr()?;
    let archives = Arc::new(app_archive::AppArchiveStore::new(
        config.frontend_root.clone(),
    ));
    let api_access = Arc::new(connector_api::ConnectorApiAccess::new()?);
    let app_catalogue = Arc::new(app_catalogue::AppCatalogue::default());
    let oauth = Arc::new(
        oauth::OAuthService::new(OAuthConfig::default())
            .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let app = router(
        config,
        Arc::clone(&archives),
        Arc::clone(&api_access),
        Arc::clone(&app_catalogue),
        Arc::clone(&oauth),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let thread = std::thread::Builder::new()
        .name("openefb-server".to_owned())
        .spawn(move || {
            let result = runtime.block_on(async move {
                axum::serve(
                    listener,
                    app.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                    info!("OpenEFB server received shutdown signal");
                })
                .await
            });

            if let Err(error) = result {
                error!(%error, "OpenEFB server stopped with an error");
            }
        })?;

    Ok(ServerHandle {
        local_addr,
        shutdown: Some(shutdown_tx),
        thread: Some(thread),
        archives,
        api_access,
        app_catalogue,
        oauth,
    })
}

fn router(
    config: ServerConfig,
    archives: Arc<app_archive::AppArchiveStore>,
    api_access: Arc<connector_api::ConnectorApiAccess>,
    app_catalogue: Arc<app_catalogue::AppCatalogue>,
    oauth: Arc<oauth::OAuthService>,
) -> Router {
    let state = AppState {
        app_name: config.app_name,
        app_version: config.app_version,
        local_origin: format!("http://127.0.0.1:{CONNECTOR_PORT}"),
        frontend_root: config.frontend_root,
        archives,
        api_access: Arc::clone(&api_access),
        app_catalogue,
        oauth,
    };

    Router::new()
        .route("/openefb/health", get(health))
        .route("/openefb/status", get(status))
        .route("/oauth/login", get(oauth::login))
        .route("/oauth/callback", get(oauth::callback))
        .route("/oauth/close", get(oauth::close))
        .fallback(static_files::serve_frontend)
        .layer(middleware::from_fn_with_state(
            Arc::clone(&api_access),
            connector_api::guard,
        ))
        .with_state(state)
}

#[derive(Clone)]
struct AppState {
    app_name: &'static str,
    app_version: &'static str,
    local_origin: String,
    frontend_root: Option<std::path::PathBuf>,
    archives: Arc<app_archive::AppArchiveStore>,
    api_access: Arc<connector_api::ConnectorApiAccess>,
    app_catalogue: Arc<app_catalogue::AppCatalogue>,
    oauth: Arc<oauth::OAuthService>,
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "version": openefb_core::APP_VERSION,
    }))
}

async fn status(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "app": state.app_name,
        "version": state.app_version,
        "localOrigin": state.local_origin,
        "connectorPort": CONNECTOR_PORT,
        "loopbackOrigin": CONNECTOR_LOOPBACK_ORIGIN,
        "archiveKeyConfigured": state.archives.has_key(),
        "accountBound": state.api_access.signed_in_account().is_some(),
    }))
}
