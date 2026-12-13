use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::Method;
use axum::middleware;
use axum::response::{Json, Response};
use axum::routing::get;
use axum::Router;
use serde_json::json;
use tokio::sync::oneshot;
use tracing::{error, info};

mod account_session;
mod app_archive;
mod app_catalogue;
mod connector_api;
mod connector_http;
mod device_identity;
mod endpoint_policy;
mod frontend_api;
mod installed_aircraft;
mod nav_api;
mod nav_pack;
mod oauth;
mod settings_file;
mod sim_api;
mod sim_bridge;
mod sim_diagnostics;
mod sim_probe;
mod sim_state;
mod static_files;
mod utc;

pub use account_session::{
    default_app_data_root, AccountSessionConfig, AccountSessionService, AuthenticatedSession,
    SessionError,
};
pub use app_archive::ArchiveKeyError;
pub use app_catalogue::AppCatalogueEntry;
pub use connector_api::ApiAccountError;
pub use oauth::OAuthConfig;
pub use sim_state::{AccountStatus, Location, PayloadStation, SimState};

pub const CONNECTOR_PORT: u16 = 35810;
pub const CONNECTOR_LOOPBACK_ORIGIN: &str = "http://127.0.0.1:35810";

/// The path of the settings file of the connector.
///
/// The original reads `%APPDATA%\efbX\Settings.json`.
fn settings_file_path() -> std::path::PathBuf {
    account_session::default_app_data_root().join("Settings.json")
}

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
    app_data: frontend_api::AppDataPaths,
    device_identity: Arc<std::sync::RwLock<Option<String>>>,
    session_authenticated: Arc<AtomicBool>,
    sim_state: Arc<sim_state::SimStateStore>,
    account_status: Arc<std::sync::RwLock<sim_state::AccountStatus>>,
    nav_packs: Arc<nav_pack::NavPackStore>,
    simulator: Option<sim_bridge::SimulatorHandle>,
    simulator_lifecycle: Arc<openefb_simconnect::lifecycle::Lifecycle>,
    installed_aircraft: Arc<installed_aircraft::InstalledAircraftStore>,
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
        self.set_device_identity(&session.device_identity);
        // The original private store requires a signed-in account with a
        // non-empty access code.
        self.session_authenticated
            .store(!session.access_token.trim().is_empty(), Ordering::Release);
        // The simulator status reports the subscription of the account.
        if let Ok(mut status) = self.account_status.write() {
            status.is_premium = session.premium;
            status.is_founder = session.founder;
        }
        Ok(())
    }

    /// Publishes the latest snapshot of the simulator.
    ///
    /// The original keeps the telemetry of the aircraft in the static
    /// `Location` class. The simulator adapter of the Rust connector
    /// publishes the same values here.
    pub fn publish_sim_state(&self, state: SimState) {
        self.sim_state.publish(state);
    }

    /// Removes the published snapshot of the simulator.
    pub fn clear_sim_state(&self) {
        self.sim_state.clear();
    }

    /// The published snapshot of the simulator.
    pub fn sim_state(&self) -> SimState {
        self.sim_state.snapshot()
    }

    /// Starts the connection to Microsoft Flight Simulator.
    ///
    /// The original connector opens the SimConnect session as soon as it
    /// starts and reconnects whenever the simulator appears. The Rust port
    /// does the same in a background thread.
    pub fn start_simulator(&mut self) -> Result<(), String> {
        if self.simulator.is_some() {
            return Ok(());
        }
        #[cfg(windows)]
        {
            let transport = openefb_simconnect::native::NativeTransport::load()
                .map_err(|error| error.to_string())?;
            self.simulator = Some(sim_bridge::start(
                transport,
                Arc::clone(&self.sim_state),
                Arc::clone(&self.simulator_lifecycle),
            ));
            Ok(())
        }
        #[cfg(not(windows))]
        {
            Err("the SimConnect adapter is only available on Windows".to_owned())
        }
    }

    /// Stops the connection to Microsoft Flight Simulator.
    pub fn stop_simulator(&mut self) {
        if let Some(mut simulator) = self.simulator.take() {
            simulator.stop();
        }
    }

    /// The health of the SimConnect session.
    ///
    /// The original reports the same snapshot in its diagnostics.
    pub fn simulator_health(&self) -> Option<openefb_simconnect::HealthSnapshot> {
        Some(self.simulator_lifecycle.health_snapshot(
            sim_bridge::is_simulator_process_running(),
            std::time::SystemTime::now(),
        ))
    }

    /// Applies the account facts that the simulator status reports.
    pub fn set_account_status(&self, status: sim_state::AccountStatus) {
        if let Ok(mut configured) = self.account_status.write() {
            *configured = status;
        }
    }

    /// Applies the user group that the version check reported.
    pub fn set_user_group(&self, user_group: i64) {
        if let Ok(mut configured) = self.account_status.write() {
            configured.user_group = user_group;
        }
    }

    /// Selects the folder that holds the installed navigation packages.
    ///
    /// The original keeps the downloaded navigation pack in
    /// `%LOCALAPPDATA%\efbX\navdata` and serves the PMTiles archives inside
    /// it from `/efbx/navdata`.
    pub fn set_navigation_pack_folder(&self, folder: Option<std::path::PathBuf>) {
        self.nav_packs.set_folder(folder);
    }

    /// The installed aircraft that were found by the last scan.
    ///
    /// The original scans the package folders of every simulator when it
    /// starts and answers `/aircraft/installed` from that cache.
    pub fn installed_aircraft(&self) -> installed_aircraft::InstalledAircraftSnapshot {
        self.installed_aircraft.snapshot()
    }

    /// Scans the package folders of every simulator again.
    ///
    /// The original refreshes the cache when `/aircraft/installed/rescan` is
    /// called and when it scans the simulator content at startup.
    pub fn rescan_installed_aircraft(&self) -> installed_aircraft::InstalledAircraftSnapshot {
        self.installed_aircraft.rescan()
    }

    /// Scans the package folders of every simulator in the background.
    ///
    /// The original scans the simulator content when it starts, so the
    /// frontend can ask for the installed aircraft without waiting for the
    /// scan to finish.
    pub fn start_installed_aircraft_scan(&self) {
        let store = Arc::clone(&self.installed_aircraft);
        std::thread::spawn(move || {
            let snapshot = store.rescan();
            tracing::info!(
                success = snapshot.success,
                reason = %snapshot.reason,
                count = snapshot.count,
                "The installed aircraft were scanned"
            );
        });
    }

    /// Selects the settings file that holds the simulator directories.
    ///
    /// The original reads `%APPDATA%\efbX\Settings.json`, so the port uses
    /// the same file. The seam exists for the tests.
    pub fn set_installed_aircraft_settings_path(&self, settings_path: std::path::PathBuf) {
        self.installed_aircraft.set_settings_path(settings_path);
    }

    /// Selects the original `%APPDATA%\efbX` directory.
    ///
    /// The directory holds the shared settings file, the privacy consent and
    /// the private application data of every account. The settings file is
    /// repaired immediately, exactly like the original connector does when
    /// it starts.
    pub fn set_app_data_root(&self, root: Option<std::path::PathBuf>) {
        self.app_data.set_root(root.clone());
        if let Some(root) = root {
            settings_file::SettingsFile::ensure_healthy_on_startup(&root.join("Settings.json"));
        }
    }

    /// Publishes the installation-bound device identity of this session.
    pub fn set_device_identity(&self, identity: &str) {
        if let Ok(mut configured) = self.device_identity.write() {
            *configured = Some(identity.trim().to_ascii_lowercase());
        }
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
    let app_data = frontend_api::AppDataPaths::default();
    let device_identity = Arc::new(std::sync::RwLock::new(None));
    let session_authenticated = Arc::new(AtomicBool::new(false));
    let sim_data = Arc::new(frontend_api::SimDataStore::default());
    let sim_state = Arc::new(sim_state::SimStateStore::default());
    let account_status = Arc::new(std::sync::RwLock::new(sim_state::AccountStatus::default()));
    let nav_packs = Arc::new(nav_pack::default_store(config.frontend_root.clone()));
    // The original keeps the lifecycle of the connector in the process, so it
    // exists even before the native session was opened. The diagnostics
    // routes report it.
    let simulator_lifecycle = Arc::new(openefb_simconnect::lifecycle::Lifecycle::new());
    let simulator_control = Arc::new(std::sync::RwLock::new(Some(
        sim_bridge::SimulatorControl::new(Arc::clone(&simulator_lifecycle)),
    )));
    let installed_aircraft = Arc::new(installed_aircraft::InstalledAircraftStore::new(
        settings_file_path(),
    ));
    let state = AppState {
        app_name: config.app_name,
        app_version: config.app_version,
        local_origin: format!("http://localhost:{CONNECTOR_PORT}"),
        frontend_root: config.frontend_root,
        archives: Arc::clone(&archives),
        api_access: Arc::clone(&api_access),
        app_catalogue: Arc::clone(&app_catalogue),
        oauth: Arc::clone(&oauth),
        app_data: app_data.clone(),
        device_identity: Arc::clone(&device_identity),
        session_authenticated: Arc::clone(&session_authenticated),
        sim_data,
        sim_state: Arc::clone(&sim_state),
        account_status: Arc::clone(&account_status),
        nav_packs: Arc::clone(&nav_packs),
        simulator_control: Arc::clone(&simulator_control),
        installed_aircraft: Arc::clone(&installed_aircraft),
    };
    let app = router(state, Arc::clone(&api_access));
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
        app_data,
        device_identity,
        session_authenticated,
        sim_state,
        account_status,
        nav_packs,
        simulator: None,
        simulator_lifecycle,
        installed_aircraft,
    })
}

fn router(state: AppState, api_access: Arc<connector_api::ConnectorApiAccess>) -> Router {
    Router::new()
        .route("/openefb/health", get(health))
        .route("/openefb/status", get(status))
        .fallback(dispatch)
        .layer(middleware::from_fn(connector_http::preflight))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&api_access),
            connector_api::guard,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&api_access),
            connector_http::cors,
        ))
        .with_state(state)
}

/// Dispatches a request the way the original connector does.
///
/// The original connector is a raw `HttpListener` that dispatches on
/// `context.Request.Url.LocalPath.ToLower()`, so every API route matches
/// without regard to case.
///
/// It also sends `POST` requests through a dedicated switch. A `POST` to a
/// path that the original does not know is reported as an unknown endpoint
/// instead of being served from the frontend tree.
async fn dispatch(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_ascii_lowercase();

    match path.as_str() {
        "/oauth/login" => oauth::login(State(state)).await,
        "/oauth/callback" => oauth::callback(State(state), request.uri().clone()).await,
        "/oauth/close" => oauth::close().await,
        "/efbx/settings/get" => frontend_api::settings_get(State(state), method).await,
        "/efbx/settings/store" => frontend_api::settings_store(State(state), method, request).await,
        "/efbx/simdata/getdata" => frontend_api::sim_data_get(State(state), method).await,
        "/efbx/simdata/storedata" => {
            frontend_api::sim_data_store(State(state), method, request).await
        }
        "/efbx/simdata" => sim_api::sim_data(State(state), method).await,
        "/simdata/status" => sim_api::sim_status(State(state), method).await,
        "/efbx/simconnect/health" => sim_diagnostics::health(State(state), method).await,
        "/efbx/simconnect/reconnect" => {
            sim_diagnostics::reconnect(
                State(state),
                method,
                request.headers().clone(),
                connect_info,
            )
            .await
        }
        "/efbx/admin/macent" => frontend_api::device_identity(State(state), method).await,
        "/efbx/private-store" => frontend_api::private_store(State(state), method, request).await,
        "/aircraft/installed" => {
            installed_aircraft::installed(State(state), method, request.uri().query(), false).await
        }
        "/aircraft/installed/rescan" => {
            installed_aircraft::installed(State(state), method, request.uri().query(), true).await
        }
        _ if method == Method::POST => {
            if endpoint_policy::is_registered("POST", &path) {
                frontend_api::not_implemented_post_endpoint(&path)
            } else {
                frontend_api::unknown_post_endpoint(&path)
            }
        }
        "/efbx/navigation/search" => nav_api::navigation_search().await,
        _ if path.starts_with("/efbx/navdata/") => nav_api::nav_asset(State(state), request).await,
        _ => static_files::serve_frontend(State(state), request).await,
    }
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
    app_data: frontend_api::AppDataPaths,
    device_identity: Arc<std::sync::RwLock<Option<String>>>,
    session_authenticated: Arc<AtomicBool>,
    sim_data: Arc<frontend_api::SimDataStore>,
    sim_state: Arc<sim_state::SimStateStore>,
    account_status: Arc<std::sync::RwLock<sim_state::AccountStatus>>,
    nav_packs: Arc<nav_pack::NavPackStore>,
    simulator_control: Arc<std::sync::RwLock<Option<sim_bridge::SimulatorControl>>>,
    installed_aircraft: Arc<installed_aircraft::InstalledAircraftStore>,
}

impl AppState {
    /// Whether a verified efbX account session is available.
    fn session_is_authenticated(&self) -> bool {
        self.session_authenticated.load(Ordering::Acquire)
    }

    /// The account facts that the simulator status reports.
    fn account_status(&self) -> sim_state::AccountStatus {
        self.account_status
            .read()
            .map(|status| *status)
            .unwrap_or_default()
    }

    /// The shared control of the SimConnect session, if the connector runs.
    fn simulator_control(&self) -> Option<sim_bridge::SimulatorControl> {
        self.simulator_control
            .read()
            .ok()
            .and_then(|control| control.clone())
    }

    /// The cache of the installed aircraft.
    fn installed_aircraft(&self) -> Arc<installed_aircraft::InstalledAircraftStore> {
        Arc::clone(&self.installed_aircraft)
    }
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "version": openefb_core::APP_VERSION,
    }))
}

async fn status(State(state): State<AppState>) -> Json<serde_json::Value> {
    let snapshot = state.sim_state.snapshot();
    Json(json!({
        "app": state.app_name,
        "version": state.app_version,
        "localOrigin": state.local_origin,
        "connectorPort": CONNECTOR_PORT,
        "loopbackOrigin": CONNECTOR_LOOPBACK_ORIGIN,
        "archiveKeyConfigured": state.archives.has_key(),
        "accountBound": state.api_access.signed_in_account().is_some(),
        "sessionAuthenticated": state.session_is_authenticated(),
        "appDataRoot": state.app_data.root().map(|root| root.display().to_string()),
        "simulatorConnected": snapshot.connected,
        "simulatorRunning": snapshot.running,
    }))
}
