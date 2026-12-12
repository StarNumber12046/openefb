use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::response::Json;
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tokio::sync::oneshot;
use tracing::{error, info};

mod app_archive;
mod static_files;

pub use app_archive::ArchiveKeyError;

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
}

impl ServerHandle {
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

pub fn spawn_server(config: ServerConfig) -> Result<ServerHandle, std::io::Error> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let listener = runtime.block_on(tokio::net::TcpListener::bind(config.bind_addr))?;
    let local_addr = listener.local_addr()?;
    let archives = Arc::new(app_archive::AppArchiveStore::new(
        config.frontend_root.clone(),
    ));
    let app = router(config, Arc::clone(&archives));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let thread = std::thread::Builder::new()
        .name("openefb-server".to_owned())
        .spawn(move || {
            let result = runtime.block_on(async move {
                axum::serve(listener, app)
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
    })
}

fn router(config: ServerConfig, archives: Arc<app_archive::AppArchiveStore>) -> Router {
    let state = AppState {
        app_name: config.app_name,
        app_version: config.app_version,
        local_origin: format!("http://127.0.0.1:{CONNECTOR_PORT}"),
        frontend_root: config.frontend_root,
        archives,
    };

    Router::new()
        .route("/openefb/health", get(health))
        .route("/openefb/status", get(status))
        .fallback(static_files::serve_frontend)
        .with_state(state)
}

#[derive(Clone)]
struct AppState {
    app_name: &'static str,
    app_version: &'static str,
    local_origin: String,
    frontend_root: Option<std::path::PathBuf>,
    archives: Arc<app_archive::AppArchiveStore>,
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
    }))
}
