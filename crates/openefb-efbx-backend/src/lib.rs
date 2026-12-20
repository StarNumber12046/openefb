//! The efbx.io backend crate.
//!
//! This crate is a standalone HTTP server that acts as a 1:1 replacement of
//! the efbx.io subdomain backend API. The client app switches to it by
//! replacing the endpoint addresses with the address of this server; every
//! route keeps the path, the method, the status codes and the payload shape
//! of the service it replaces.
//!
//! | Service | Replaced by |
//! |---------|-------------|
//! | `api2.efbx.io` | `/auth/*`, `/version/*`, `/apps/*`, `/stream/*`, `/billing/*`, `/developer/*`, `/discord/*`, `/raven/*`, `/user/*`, `/get/*`, `/flight/*`, `/windy/*`, `/social/*`, `/charts/*`, `/weather/*` |
//! | `efbx.io` | `/php/*`, `/data/*` |
//! | `tiles.efbx.io` | `/pmtiles3/*`, `/airspaces/*` |
//! | `weather.efbx.io` | `/v1/aviation` |
//! | `repo.efbx.io` | `/download.php` |
//! | `vatsim-history.efbx.io` | `/history/v1/*` |
//! | `account.efbx.io` | `/account/*` |
//!
//! Other integrations stay untouched: SimBrief, VATSIM, Open-Meteo,
//! OpenFreeMap, Fenix, GSX and the simulator itself are addressed by the
//! connector, not by this crate.
//!
//! Charts are intentionally the last family to be implemented. The route
//! exists so that the client app can already point at this backend, but it
//! reports that the charts are not available yet.

use axum::{
    body::Body,
    extract::{RawQuery, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::Response,
    routing::get,
    Router,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tracing::{error, info};

pub mod account_portal;
pub mod apps;
pub mod auth;
pub mod billing;
pub mod charts;
pub mod developer;
pub mod discord;
pub mod discord_screenshots;
pub mod flappybird;
pub mod flight_connections;
pub mod images;
pub mod navigraph;
pub mod raven;
pub mod repository;
pub mod root;
pub mod social;

pub use store::{APP_STORE_FILE_NAME, CATALOGUE_FILE_NAME};
pub mod store;
pub mod tiles;
pub mod user_profile;
pub mod vat_sim_history;
pub mod weather;
pub mod windy;

/// The port that the efbx.io backend listens on by default.
///
/// The connector keeps port `35810`, so the backend uses the next port by
/// default. The address is configurable in any case.
pub const DEFAULT_PORT: u16 = 35811;

/// The configuration of the efbx.io backend server.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// The socket address to bind to.
    pub bind_addr: SocketAddr,
    /// The directory that holds the documents of the backend.
    pub data_root: std::path::PathBuf,
    /// The address that the backend writes into the answers that carry an
    /// absolute address, for example the address of the code of the
    /// application of the mobile phone.
    ///
    /// The address is empty by default, and the backend then uses the
    /// address of the request that it answers.
    pub public_base: String,
    /// The address of the connector that the portal of the account asks for
    /// the identity of the installation.
    ///
    /// The original portal of the account reads the identity of the
    /// installation from the connector that runs on the machine of the pilot,
    /// and it binds the account to it. The portal of the local backend does
    /// the same, so that the client app accepts the session that the backend
    /// answers.
    pub connector_origin: String,
    /// The Base64 AES key that the backend hands to the accounts.
    ///
    /// The original sends the key of the encrypted application archives in
    /// the answer of the validation of the session. The client app needs the
    /// key of the archives that are already installed, so the backend hands
    /// out the key that the operator names here. Without a key, the backend
    /// generates one for every account, and the client app can only read the
    /// archives that it installs itself.
    pub aes_code: Option<String>,
    /// Whether the backend adopts the session of an installation that it does
    /// not know yet.
    ///
    /// The original refuses a session that it does not know. The backend
    /// adopts one, so that the session that the installed efbX keeps keeps
    /// working when the client app switches to the backend. The opt-out keeps
    /// the refusal of the original.
    pub adopt_sessions: bool,
    /// The origin of the original efbX backend used to refresh session
    /// tokens.
    ///
    /// When the backend holds a refresh token for an account, it uses this
    /// origin to call `auth/refreshTokens.php` and keep the access code
    /// current without requiring the pilot to sign in again.
    pub auth_origin: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
            data_root: default_data_root(),
            public_base: default_public_base(),
            connector_origin: default_connector_origin(),
            aes_code: default_aes_code(),
            adopt_sessions: default_adopt_sessions(),
            auth_origin: default_auth_origin(),
        }
    }
}

/// Whether the backend adopts the sessions that it does not know.
///
/// The environment may turn the adoption off, because the refusal of the
/// unknown sessions is the behavior of the original backend.
pub fn default_adopt_sessions() -> bool {
    !matches!(
        std::env::var("OPENEFB_EFBX_ADOPT_SESSIONS")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// The default key of the archives that the accounts receive.
///
/// The environment may name the key, because the archives of the installed
/// efbX are encrypted with the key of the account of the pilot.
pub fn default_aes_code() -> Option<String> {
    std::env::var("OPENEFB_EFBX_AES_CODE")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The name of the file of the data root that holds the key of the archives.
pub const ARCHIVE_KEY_FILE_NAME: &str = "aes-code.txt";

/// Reads the key of the archives from the data root of the backend.
///
/// The operator may write the key into a file of the data root, so that the
/// key does not live in the environment of every terminal.
fn archive_key_file(data_root: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(data_root.join(ARCHIVE_KEY_FILE_NAME)).ok()?;
    let key = text.trim().to_owned();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// The default address of the connector that the portal of the account asks.
///
/// The environment may name the address, because the connector may listen on
/// another port.
pub fn default_connector_origin() -> String {
    std::env::var("OPENEFB_EFBX_CONNECTOR_ORIGIN")
        .unwrap_or_else(|_| "http://localhost:35810".to_owned())
}

/// The default address that the backend writes into its answers.
///
/// The environment may name the address, because the code of the application
/// of the mobile phone is read by a phone that may not reach the machine of
/// the connector.
pub fn default_public_base() -> String {
    std::env::var("OPENEFB_EFBX_PUBLIC_BASE").unwrap_or_default()
}

/// The default directory of the documents of the backend.
pub fn default_data_root() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("openefb")
        .join("efbx-backend")
}

/// The default origin of the original efbX backend used to refresh session
/// tokens.
pub fn default_auth_origin() -> String {
    std::env::var("OPENEFB_AUTH_ORIGIN").unwrap_or_else(|_| "https://api2.efbx.io".to_owned())
}

/// A handle to a running efbx.io backend server.
pub struct ServerHandle {
    /// The address that the server listens on.
    pub local_addr: SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    #[allow(dead_code)]
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The shared state of the backend.
#[derive(Clone)]
pub struct AppState {
    /// The documents of the backend.
    pub store: Arc<store::Store>,
    /// The address that the backend writes into the answers that carry an
    /// absolute address.
    pub public_base: String,
    /// The address of the connector that the portal of the account asks for
    /// the identity of the installation.
    pub connector_origin: String,
    /// The Base64 AES key that the backend hands to the accounts.
    pub aes_code: Option<String>,
    /// Whether the backend adopts the session of an installation that it does
    /// not know yet.
    pub adopt_sessions: bool,
    /// The origin of the original efbX backend used to refresh session
    /// tokens.
    pub auth_origin: String,
}

impl std::fmt::Debug for AppState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AppState")
            .field("root", &self.store.root())
            .field("public_base", &self.public_base)
            .field("connector_origin", &self.connector_origin)
            .field("aes_code", &self.aes_code.as_ref().map(|_| "[configured]"))
            .field("adopt_sessions", &self.adopt_sessions)
            .finish()
    }
}

impl AppState {
    /// The documents of the backend.
    pub fn store(&self) -> &store::Store {
        &self.store
    }

    /// The address that the backend writes into the answers that carry an
    /// absolute address.
    ///
    /// The address of the request is the fallback, so that the backend works
    /// without a configured address.
    pub fn public_base(&self, headers: &axum::http::HeaderMap) -> String {
        if !self.public_base.trim().is_empty() {
            return self.public_base.trim().trim_end_matches('/').to_owned();
        }
        let host = headers
            .get(axum::http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|host| !host.is_empty())
            .unwrap_or("127.0.0.1");
        format!("http://{host}")
    }
}

impl ServerHandle {
    /// Starts the efbx.io backend server on the configured bind address.
    ///
    /// The server runs on a thread of its own with a runtime of its own, so
    /// that the program that starts it keeps its own runtime for its own
    /// work.
    pub async fn start(config: ServerConfig) -> Result<Self, std::io::Error> {
        let store = Arc::new(store::Store::open(config.data_root.clone())?);
        // The key of the archives may live in the data root of the backend, so
        // that the operator configures it without the environment.
        let aes_code = config
            .aes_code
            .clone()
            .or_else(|| archive_key_file(&config.data_root));
        let app = build_router(Arc::new(AppState {
            store: Arc::clone(&store),
            public_base: config.public_base.clone(),
            connector_origin: config.connector_origin.clone(),
            aes_code,
            adopt_sessions: config.adopt_sessions,
            auth_origin: config.auth_origin.clone(),
        }));

        // Start a background task that periodically refreshes session tokens
        // so the backend keeps access codes current without requiring the
        // pilot to sign in again.
        let store_for_refresh = Arc::clone(&store);
        let auth_origin_for_refresh = config.auth_origin.clone();
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    error!(%error, "the refresh runtime could not be built");
                    return;
                }
            };
            runtime.block_on(async {
                refresh_tokens_periodically(store_for_refresh, auth_origin_for_refresh).await;
            });
        });

        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
        let (address_tx, address_rx) =
            tokio::sync::oneshot::channel::<Result<SocketAddr, std::io::Error>>();
        let bind_addr = config.bind_addr;

        let thread = std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    error!(%error, "the runtime of the efbx.io backend could not be built");
                    let _ = address_tx.send(Err(error));
                    return;
                }
            };
            runtime.block_on(async {
                // The listener belongs to the runtime that serves it, so the
                // backend binds it inside its own runtime.
                let listener = match tokio::net::TcpListener::bind(bind_addr).await {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = address_tx.send(Err(error));
                        return;
                    }
                };
                let local_addr = match listener.local_addr() {
                    Ok(local_addr) => local_addr,
                    Err(error) => {
                        let _ = address_tx.send(Err(error));
                        return;
                    }
                };
                if address_tx.send(Ok(local_addr)).is_err() {
                    return;
                }

                if let Err(error) = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.await;
                    })
                    .await
                {
                    error!(%error, "the efbx.io backend stopped with a failure");
                }
            });
        });

        let local_addr = match address_rx.await {
            Ok(Ok(local_addr)) => local_addr,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err(std::io::Error::other(
                    "the efbx.io backend stopped before it listened",
                ))
            }
        };

        info!("the efbx.io backend listens on {}", local_addr);

        Ok(Self {
            local_addr,
            shutdown: Some(shutdown_tx),
            thread: Some(thread),
        })
    }

    /// Stops the server gracefully.
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Builds the router that serves every route of the efbx.io API.
fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        // Diagnostics of the backend itself.
        .route("/health", get(health))
        .route("/status", get(status))
        // `account.efbx.io` and `windy.efbx.io` – the root of the services.
        .route("/", get(root::page))
        .route("/", axum::routing::post(root::mobile_qr))
        // `api2.efbx.io` – the session of the account.
        .route("/auth/validate.php", get(auth::validate))
        .route(
            "/auth/refreshTokens.php",
            axum::routing::post(auth::refresh_tokens),
        )
        .route("/version/checkVersion.php", get(version_check))
        .route(
            "/version/checkVersion.php",
            axum::routing::post(version_check),
        )
        // `efbx.io` – the catalogue of the applications.
        .route("/php/getUserApps.php", get(apps::get_user_apps))
        .route("/php/getAppStoreData.php", get(apps::get_app_store_data))
        .route(
            "/php/updateUserApp.php",
            axum::routing::post(apps::update_user_app),
        )
        .route(
            "/php/simbriefDeviceAuth.php",
            axum::routing::post(navigraph::device_auth),
        )
        .route(
            "/php/refreshAccessToken.php",
            axum::routing::post(navigraph::refresh_access_token),
        )
        .route(
            "/php/flappybirdStoreScore.php",
            axum::routing::post(flappybird::store_score),
        )
        .route("/data/index.php", get(developer::data_index))
        .route("/data/users.php", get(developer::data_users))
        // `api2.efbx.io` – the records of the installations.
        .route(
            "/apps/addUserApp.php",
            axum::routing::post(apps::add_user_app),
        )
        .route(
            "/apps/removeUserApp.php",
            axum::routing::post(apps::remove_user_app),
        )
        .route(
            "/stream/update.php",
            axum::routing::post(apps::stream_update),
        )
        // `api2.efbx.io` – the billing of the account.
        .route("/billing/summary-paddle.php", get(billing::summary))
        .route(
            "/billing/create-paddle-portal.php",
            axum::routing::post(billing::create_portal),
        )
        .route(
            "/billing/create-paddle-transaction.php",
            axum::routing::post(billing::create_transaction),
        )
        .route(
            "/billing/preview-paddle-upgrade.php",
            axum::routing::post(billing::preview_upgrade),
        )
        .route(
            "/billing/admin-action-paddle.php",
            axum::routing::post(billing::admin_action),
        )
        // `api2.efbx.io` – the tools of the developers.
        .route("/developer/keys.php", get(developer::keys))
        .route(
            "/developer/keys.php",
            axum::routing::post(developer::set_key),
        )
        .route(
            "/developer/keys.php",
            axum::routing::delete(developer::delete_key),
        )
        .route(
            "/developer/admin-approval.php",
            axum::routing::post(developer::admin_approval),
        )
        // `api2.efbx.io` – the link of Discord.
        .route("/discord/status.php", get(discord::status))
        .route(
            "/discord/screenshotDestinations.php",
            get(discord::screenshot_destinations),
        )
        .route(
            "/discord/connect.php",
            axum::routing::post(discord::connect),
        )
        .route(
            "/discord/disconnect.php",
            axum::routing::post(discord::disconnect),
        )
        .route(
            "/discord/openDiscordLaunch.php",
            axum::routing::post(discord::open),
        )
        .route(
            "/discord/prepareScreenshotPost.php",
            axum::routing::post(discord::prepare_screenshot_post),
        )
        // `api2.efbx.io` – the link of Raven.
        .route("/raven/link.php", axum::routing::post(raven::link))
        // `api2.efbx.io` – the name and the picture of the account.
        .route(
            "/user/updateProfileImage.php",
            axum::routing::post(user_profile::update_profile_image),
        )
        .route(
            "/user/updateUsername.php",
            axum::routing::post(user_profile::update_username),
        )
        // `api2.efbx.io` – the logos and the pictures.
        .route("/get/airlineLogo.php", get(images::airline_logo))
        .route("/get/planespottersImage.php", get(images::aircraft_image))
        // `api2.efbx.io` – the game of the bird that flies.
        .route(
            "/get/flappybirdLeaderboard.php",
            get(flappybird::leaderboard),
        )
        // `api2.efbx.io` – the connections of the flights.
        .route(
            "/flight/connections.php",
            get(flight_connections::connections),
        )
        // `api2.efbx.io` – the map of the wind.
        .route(
            "/windy/embed-ticket.php",
            axum::routing::post(windy::embed_ticket),
        )
        // `api2.efbx.io` – the social network.
        .route("/social/friends.php", get(social::friends))
        .route("/social/requests.php", get(social::requests))
        .route("/social/blocked.php", get(social::blocked))
        .route("/social/privacy.php", get(social::privacy))
        .route("/social/summary.php", get(social::summary))
        .route("/social/realtimeToken.php", get(social::realtime_token))
        .route("/social/presence.php", get(social::presence))
        .route("/social/presenceTrack.php", get(social::presence_track))
        .route(
            "/social/sharedScreenshots.php",
            get(social::shared_screenshots),
        )
        .route(
            "/social/sharedScreenshotUrl.php",
            get(social::shared_screenshot_url),
        )
        .route("/social/search.php", get(social::search))
        .route(
            "/social/sendRequest.php",
            axum::routing::post(social::send_request),
        )
        .route(
            "/social/respondRequest.php",
            axum::routing::post(social::respond_request),
        )
        .route(
            "/social/removeFriend.php",
            axum::routing::post(social::remove_friend),
        )
        .route(
            "/social/blockUser.php",
            axum::routing::post(social::block_user),
        )
        .route(
            "/social/unblockUser.php",
            axum::routing::post(social::unblock_user),
        )
        .route(
            "/social/revokeScreenshotShare.php",
            axum::routing::post(social::revoke_screenshot),
        )
        .route(
            "/social/prepareScreenshotShare.php",
            axum::routing::post(social::prepare_screenshot_share),
        )
        .route(
            "/social/completeScreenshotShare.php",
            axum::routing::post(social::complete_screenshot_share),
        )
        // `api2.efbx.io` – the charts of the account. Deferred.
        .route("/charts/getCharts.php", get(charts::get_charts))
        // `api2.efbx.io` – the tiles of the rain.
        .route("/weather/tile.php", get(tiles::weather_tile))
        // `tiles.efbx.io` – the archives of the map.
        .route("/pmtiles3/{archive}", get(tiles::tile_archive))
        .route("/airspaces/{file}", get(tiles::airspace_archive))
        // `repo.efbx.io` and `tiles.efbx.io` – the pictures of the background.
        .route("/bgs/{file}", get(images::background))
        // `weather.efbx.io` – the weather of the airports.
        .route("/v1/aviation", get(weather::aviation))
        // `repo.efbx.io` – the packages of the applications.
        .route("/download.php", get(repository::download))
        // `api2.efbx.io` – the installer of the update.
        .route("/update/{file}", get(repository::updater))
        // `discord-screenshots.efbx.io` – the pictures of Discord.
        .route(
            "/reserve",
            axum::routing::post(discord_screenshots::reserve),
        )
        .route("/upload", axum::routing::post(discord_screenshots::upload))
        // `vatsim-history.efbx.io` – the history of VATSIM.
        .route("/history/v1/manifest.json", get(vat_sim_history::manifest))
        .route("/history/v1/chunks/{name}", get(vat_sim_history::chunk))
        // `account.efbx.io` – the portal of the account.
        .route("/account/", get(account_portal::portal))
        .route(
            "/account/register",
            axum::routing::post(account_portal::register),
        )
        .fallback(not_found)
        .with_state(state)
}

/// The version check of the account.
///
/// The original sends the request as a POST with the device identity in the
/// query and the access token as a bearer token.
async fn version_check(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    apps::version_check(state, headers, query).await
}

/// The health of the backend.
async fn health() -> Response {
    json_response(StatusCode::OK, json!({ "status": "ok" }))
}

/// The status of the backend.
async fn status(State(state): State<Arc<AppState>>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "status": "ok",
            "accounts": state.store().account_count(),
            "appStoreEntries": state.store().app_store_entries(),
        }),
    )
}

/// The answer of a path that the backend does not know.
async fn not_found(method: Method, uri: axum::http::Uri) -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        json!({
            "success": false,
            "error": "unknown_endpoint",
            "method": method.as_str(),
            "path": uri.path(),
        }),
    )
}

/// A JSON answer with the content type of the services of efbX.
pub(crate) fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A JSON answer that the services of efbX mark as private.
pub(crate) fn no_store_json(status: StatusCode, value: Value) -> Response {
    let mut response = json_response(status, value);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// A text answer with the content type of the services of efbX.
pub(crate) fn text_response(status: StatusCode, text: &str) -> Response {
    let mut response = Response::new(Body::from(text.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

/// Periodically refreshes session tokens for all accounts that have a
/// refresh token, so the backend keeps access codes current without
/// requiring the pilot to sign in again.
///
/// Every 30 minutes, it calls `refreshTokens.php` on the original efbX
/// backend for each account that has a stored refresh token, and updates
/// the account's access code with the new one.
async fn refresh_tokens_periodically(store: Arc<store::Store>, auth_origin: String) {
    let client = match Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            error!(%error, "the refresh HTTP client could not be built");
            return;
        }
    };

    loop {
        tokio::time::sleep(tokio::time::Duration::from_secs(30 * 60)).await;
        store.refresh_all_access_codes(&client, &auth_origin).await;
    }
}

/// Reads the access token of the bearer header of a request.
pub(crate) fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))?;
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_owned())
    }
}

/// Reads the value of a field of a query.
///
/// The original reads the query with the name of the field in the case that
/// the browser sends it.
pub(crate) fn query_value(query: Option<&str>, name: &str) -> Option<String> {
    query?.split('&').find_map(|field| {
        let (key, value) = field.split_once('=')?;
        if percent_decode(key).eq_ignore_ascii_case(name) {
            Some(percent_decode(value))
        } else {
            None
        }
    })
}

/// Reads the value of a field of a form.
///
/// The original reads the name of the field in the case that the browser sends
/// it, and it keeps the last value of a repeated name.
pub(crate) fn form_value(body: &str, name: &str) -> Option<String> {
    let mut found = None;
    for field in body.split('&') {
        let (key, value) = match field.split_once('=') {
            Some((key, value)) => (key, value),
            None => (field, ""),
        };
        if percent_decode(key).eq_ignore_ascii_case(name) {
            found = Some(percent_decode(value));
        }
    }
    found
}

/// Decodes the percent escapes of a value.
pub(crate) fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The largest body that a route of the backend accepts.
pub(crate) const MAX_BODY: usize = 1024 * 1024;

/// Reads the body of a request and parses it as JSON.
///
/// An empty body is an empty document, because the original accepts a request
/// without a body.
pub(crate) async fn read_json_body(request: axum::extract::Request) -> Result<Value, Response> {
    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Err(json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_json" }),
            ))
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    if text.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    match serde_json::from_str(&text) {
        Ok(value) => Ok(value),
        Err(_) => Err(json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_json" }),
        )),
    }
}

/// Reads a positive number from a value of a query or of a body.
///
/// The original refuses a value that is not a positive whole number.
pub(crate) fn positive_number(value: Option<&str>) -> Option<i64> {
    let text = value?.trim();
    let number = text.parse::<i64>().ok()?;
    if number > 0 {
        Some(number)
    } else {
        None
    }
}

/// Reads the text of a number of a document of JSON.
///
/// The original reads the identifier of the account and the score as objects
/// and writes them as text, so that a number and a text of a number are the
/// same.
pub(crate) fn integer_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{bearer_token, form_value, percent_decode, positive_number, query_value};
    use axum::http::HeaderMap;

    #[test]
    fn reads_the_bearer_token_of_a_request() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            "Bearer token-42".parse().expect("the header"),
        );
        assert_eq!(bearer_token(&headers).as_deref(), Some("token-42"));

        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            "Basic dXNlcjpwYXNz".parse().expect("the header"),
        );
        assert_eq!(bearer_token(&headers), None);
    }

    #[test]
    fn reads_the_fields_of_a_query_and_of_a_form() {
        assert_eq!(
            query_value(Some("endpoint=listCharts&icao=EGLL"), "endpoint"),
            Some("listCharts".to_owned())
        );
        assert_eq!(
            form_value("dataICAO=EGLL%2CKBOS&other=1", "dataICAO"),
            Some("EGLL,KBOS".to_owned())
        );
        // The original keeps the last value of a repeated name.
        assert_eq!(
            form_value("dataICAO=EGLL&dataICAO=KBOS", "dataICAO"),
            Some("KBOS".to_owned())
        );
    }

    #[test]
    fn decodes_the_percent_escapes() {
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("a%2Fb"), "a/b");
    }

    #[test]
    fn accepts_only_positive_numbers() {
        assert_eq!(positive_number(Some("42")), Some(42));
        assert_eq!(positive_number(Some("0")), None);
        assert_eq!(positive_number(Some("-1")), None);
        assert_eq!(positive_number(Some("abc")), None);
        assert_eq!(positive_number(None), None);
    }
}
