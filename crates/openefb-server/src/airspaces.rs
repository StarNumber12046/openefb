//! The airspaces of the map of efbX.
//!
//! The original connector downloads the airspaces of five countries as packs
//! of GeoJSON, filters the features that only the profile of the map needs,
//! encrypts every pack and keeps it below `%APPDATA%\efbX\cache\airspaces`.
//! It publishes the list of the packs, the pack itself and an analytical
//! query that reports the airspaces of a point, of a route or of the flight of
//! the pilot.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:3118` — `AirspacePacks`, the five packs of the original.
//! - `WebServer.cs:34888` — `GetAirspacePackCacheDirectory`,
//!   `GetAirspacePackCachePath` and `IsAirspacePackCacheUsable`, the cache of
//!   the packs.
//! - `WebServer.cs:34971` — `GetCurrentAiracCycle`, the cycle of the data.
//! - `WebServer.cs:36125` — `DownloadAndBuildAirspacePackCacheAsync`, the
//!   download of a pack.
//! - `WebServer.cs:36266` — `WriteAirspacePackList`, the list of the packs.
//! - `WebServer.cs:36326` — `HandleAirspacePackRequestAsync`, the pack itself.
//! - `WebServer.cs:36557` — `HandleAirspaceQueryAsync`, the query.
//! - `WebServer.cs:36715` — `TryBuildAirspaceQuerySamples`, the samples of the
//!   query.
//! - `WebServer.cs:37209` — `FilterAirspacePack` and
//!   `ShouldSuppressAirspaceFeature`, the filter of the features.
//! - `WebServer.cs:37400` — `EncryptAirspaceFileAsync`, the encryption of the
//!   cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use std::time::SystemTime;

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use axum::extract::State;
use base64::Engine;
use reqwest::Client;
use serde_json::{json, Map, Value};

use super::AppState;

/// The definition of a pack of the airspaces.
#[derive(Clone, Copy)]
pub(crate) struct AirspacePack {
    /// The identifier of the pack.
    pub id: &'static str,
    /// The name of the file of the pack in the service of the tiles.
    pub file_name: &'static str,
    /// The name of the country of the pack.
    pub name: &'static str,
}

/// The five packs of the airspaces that the original downloads.
pub(crate) const AIRSPACE_PACKS: [AirspacePack; 5] = [
    AirspacePack {
        id: "gb_asp",
        file_name: "gb_asp.geojson",
        name: "United Kingdom",
    },
    AirspacePack {
        id: "fr_asp",
        file_name: "fr_asp.geojson",
        name: "France",
    },
    AirspacePack {
        id: "de_asp",
        file_name: "de_asp.geojson",
        name: "Germany",
    },
    AirspacePack {
        id: "au_asp",
        file_name: "au_asp.geojson",
        name: "Australia",
    },
    AirspacePack {
        id: "us_asp",
        file_name: "us_asp.geojson",
        name: "United States",
    },
];

/// The version of the filter of the packs.
///
/// The original writes the version of the filter of every pack in the state of
/// the AIRAC, and it downloads the pack again when the version changed.
const FILTER_VERSION: i64 = 1;

/// The magic of the encrypted cache of a pack.
const CACHE_MAGIC: &[u8; 4] = b"EFBX";

/// The version of the encrypted cache of a pack.
const CACHE_VERSION: u8 = 1;

/// The largest body that the query of the airspaces accepts.
const MAX_QUERY_BODY_BYTES: usize = 262_144;

/// The largest number of samples that the query of the airspaces accepts.
const MAX_QUERY_SAMPLES: usize = 20_000;

/// The timeout of the download of a pack.
const DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// The cache of the packs of the airspaces.
///
/// The original keeps the packs and the state of the AIRAC below
/// `%APPDATA%\efbX\cache`.
#[derive(Debug, Clone)]
pub struct AirspaceCache {
    /// The folder of the packs.
    pub directory: PathBuf,
    /// The state of the cycle of the AIRAC.
    pub cycle_state: PathBuf,
}

impl AirspaceCache {
    /// The cache of the current account.
    pub fn in_app_data(app_data_root: &Path) -> Self {
        let cache = app_data_root.join("cache");
        Self {
            directory: cache.join("airspaces"),
            cycle_state: cache.join("airac_cycle.json"),
        }
    }
}

/// The state of a pack of the airspaces.
#[derive(Clone, Debug, Default)]
struct PackState {
    /// The cycle of the AIRAC that the pack holds.
    airac_cycle: String,
    /// The version of the filter that the pack holds.
    filter_version: i64,
    /// Whether the pack was filtered and written to the cache.
    ready: bool,
    /// The reason of the last failure of the pack.
    error: Option<String>,
}

/// The state of the service of the airspaces.
#[derive(Clone, Debug, Default)]
struct ServiceState {
    /// The cycle of the AIRAC that the service publishes.
    airac_cycle: String,
    /// The state of every pack.
    packs: HashMap<String, PackState>,
}

/// The service of the airspaces of the map.
pub(crate) struct AirspaceService {
    client: Client,
    cache: RwLock<Option<AirspaceCache>>,
    state: RwLock<ServiceState>,
    refreshing: AtomicBool,
    /// The flag that asks for another refresh of the packs.
    ///
    /// The original downloads the packs when it starts and when it knows the
    /// key that encrypts them, so a request may arrive while a download runs.
    pending: std::sync::Mutex<bool>,
    /// The gate that owns the query of the airspaces.
    ///
    /// The original lets only one query run at a time, because every query
    /// reads the whole cache of the packs.
    gate: tokio::sync::Mutex<()>,
    /// The key that encrypts the packs of the airspaces.
    ///
    /// The original reads the key from the answer of the validation of the
    /// session.
    aes_key: RwLock<Option<String>>,
    /// The address of the service of the tiles.
    tiles: RwLock<Option<String>>,
    /// The runtime of the server, which owns the download of the packs.
    runtime: RwLock<Option<tokio::runtime::Handle>>,
}

impl AirspaceService {
    /// Builds the service of the airspaces.
    pub(crate) fn new() -> Self {
        let client = Client::builder()
            .timeout(DOWNLOAD_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            client,
            cache: RwLock::new(None),
            state: RwLock::new(ServiceState::default()),
            refreshing: AtomicBool::new(false),
            pending: std::sync::Mutex::new(false),
            gate: tokio::sync::Mutex::new(()),
            aes_key: RwLock::new(None),
            tiles: RwLock::new(super::vendor::service_address(
                super::vendor::TILES_VARIABLE,
                super::vendor::TILES,
            )),
            runtime: RwLock::new(None),
        }
    }

    /// Selects the runtime that owns the download of the packs.
    pub(crate) fn set_runtime(&self, runtime: tokio::runtime::Handle) {
        if let Ok(mut configured) = self.runtime.write() {
            *configured = Some(runtime);
        }
    }

    /// Selects the folder of the cache of the packs.
    pub(crate) fn set_cache(&self, cache: Option<AirspaceCache>) {
        if let Ok(mut configured) = self.cache.write() {
            *configured = cache;
        }
        self.refresh_state();
    }

    /// Selects the key that encrypts the packs.
    pub(crate) fn set_aes_key_base64(&self, key: Option<String>) {
        if let Ok(mut configured) = self.aes_key.write() {
            *configured = key.filter(|value| !value.trim().is_empty());
        }
    }

    /// Selects the address of the service of the tiles.
    pub(crate) fn set_tiles_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.tiles.write() {
            *configured = origin.map(|value| {
                if value.ends_with('/') {
                    value
                } else {
                    format!("{value}/")
                }
            });
        }
    }

    /// The address of the service of the tiles.
    fn tiles_origin(&self) -> Option<String> {
        self.tiles.read().ok().and_then(|origin| origin.clone())
    }

    /// The key that encrypts the packs.
    fn aes_key(&self) -> Option<String> {
        self.aes_key
            .read()
            .ok()
            .and_then(|key| key.clone())
            .filter(|key| !key.trim().is_empty())
    }

    /// The folder of the cache of the packs.
    fn cache_directory(&self) -> Option<PathBuf> {
        self.cache
            .read()
            .ok()
            .and_then(|cache| cache.as_ref().map(|cache| cache.directory.clone()))
    }

    /// The path of the cache of a pack.
    fn pack_path(&self, pack_id: &str) -> Option<PathBuf> {
        self.cache_directory()
            .map(|directory| directory.join(format!("{pack_id}.dat")))
    }

    /// The state of the service of the airspaces.
    fn state(&self) -> ServiceState {
        self.state
            .read()
            .map(|state| state.clone())
            .unwrap_or_default()
    }

    /// Reads the state of the packs from the state of the AIRAC.
    ///
    /// The original reads the state of the packs from the file of the cycle of
    /// the AIRAC, the same file that holds the state of the airports and of
    /// the runways.
    fn refresh_state(&self) {
        let Some(cache) = self.cache.read().ok().and_then(|cache| cache.clone()) else {
            return;
        };
        let document = super::airports::read_airac_cycle_state(&cache.cycle_state);
        let mut packs = HashMap::new();
        for pack in AIRSPACE_PACKS {
            let entry = document
                .as_ref()
                .and_then(|document| document.get("airspacePacks"))
                .and_then(|packs| packs.get(pack.id))
                .and_then(|cycle| cycle.as_str())
                .unwrap_or_default()
                .to_owned();
            let filter_version = document
                .as_ref()
                .and_then(|document| document.get("airspacePackFilterVersions"))
                .and_then(|versions| versions.get(pack.id))
                .and_then(|version| version.as_i64())
                .unwrap_or_default();
            packs.insert(
                pack.id.to_owned(),
                PackState {
                    airac_cycle: entry,
                    filter_version,
                    ready: self.cache_usable(pack.id),
                    error: None,
                },
            );
        }
        let airac_cycle = document
            .as_ref()
            .and_then(|document| document.get("airspaces"))
            .and_then(|cycle| cycle.as_str())
            .unwrap_or_default()
            .to_owned();
        if let Ok(mut state) = self.state.write() {
            state.packs = packs;
            state.airac_cycle = airac_cycle;
        }
    }

    /// The cycle of the AIRAC that the service publishes.
    ///
    /// The original publishes the cycle of the last update of the packs.
    fn airac_cycle(&self) -> String {
        self.state().airac_cycle
    }

    /// Whether the cache of a pack may be used.
    fn cache_usable(&self, pack_id: &str) -> bool {
        self.pack_path(pack_id)
            .is_some_and(|path| cache_header_is_valid(&path))
    }

    /// Whether a pack may be served.
    ///
    /// The original serves a pack as soon as its cache is readable and the
    /// pack was filtered, even when the cycle of the AIRAC changed. The
    /// download of the new cycle runs in the background.
    fn pack_ready(&self, pack: &AirspacePack) -> bool {
        self.state()
            .packs
            .get(pack.id)
            .is_some_and(|pack_state| pack_state.ready)
            && self.cache_usable(pack.id)
    }

    /// The list of the packs of the airspaces.
    pub(crate) fn list(&self) -> Value {
        let state = self.state();
        let cycle = self.airac_cycle();
        let packs: Vec<Value> = AIRSPACE_PACKS
            .iter()
            .map(|pack| {
                let pack_state = state.packs.get(pack.id);
                let ready = self.pack_ready(pack);
                let cache_bytes = if ready {
                    self.pack_path(pack.id)
                        .and_then(|path| std::fs::metadata(path).ok())
                        .map(|metadata| metadata.len())
                        .unwrap_or_default()
                } else {
                    0
                };
                json!({
                    "id": pack.id,
                    "name": pack.name,
                    "fileName": pack.file_name,
                    "url": format!("/efbx/airspaces/{}", pack.id),
                    "ready": ready,
                    "airacCycle": pack_state
                        .map(|pack_state| pack_state.airac_cycle.clone())
                        .unwrap_or_default(),
                    "filterVersion": pack_state
                        .map(|pack_state| pack_state.filter_version)
                        .unwrap_or_default(),
                    "cacheBytes": cache_bytes,
                    "error": pack_state.and_then(|pack_state| pack_state.error.clone()),
                })
            })
            .collect();
        let ready = packs
            .iter()
            .any(|pack| pack.get("ready").and_then(Value::as_bool).unwrap_or(false));
        json!({
            "ready": ready,
            "refreshing": self.refreshing.load(Ordering::Acquire),
            "airacCycle": cycle,
            "packs": packs,
        })
    }

    /// Reads the GeoJSON of a pack from the cache.
    fn read_pack(&self, pack_id: &str) -> Result<String, String> {
        let path = self
            .pack_path(pack_id)
            .ok_or_else(|| "The cache of the airspaces is not configured.".to_owned())?;
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let key = self
            .aes_key()
            .ok_or_else(|| "The key of the airspaces is not known.".to_owned())?;
        decrypt_cache(&bytes, &key)
    }

    /// The features of the packs that the cache holds.
    fn scan_packs(&self) -> Vec<Value> {
        let mut features = Vec::new();
        for pack in AIRSPACE_PACKS {
            if !self.cache_usable(pack.id) {
                continue;
            }
            let Ok(text) = self.read_pack(pack.id) else {
                continue;
            };
            let Ok(document) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(items) = document.get("features").and_then(Value::as_array) else {
                continue;
            };
            for feature in items {
                if !should_suppress_feature(feature) {
                    features.push(feature.clone());
                }
            }
        }
        features
    }

    /// Downloads the packs that the cache lacks.
    ///
    /// The original downloads the packs in the background when it starts and
    /// when the cycle of the AIRAC changed.
    pub(crate) fn start_refresh(self: &std::sync::Arc<Self>) {
        {
            let Ok(mut pending) = self.pending.lock() else {
                return;
            };
            *pending = true;
            if self.refreshing.load(Ordering::Acquire) {
                // The download that runs now serves the request as well.
                return;
            }
            self.refreshing.store(true, Ordering::Release);
        }
        let Some(runtime) = self.runtime.read().ok().and_then(|runtime| runtime.clone()) else {
            self.refreshing.store(false, Ordering::Release);
            return;
        };
        let service = std::sync::Arc::clone(self);
        runtime.spawn(async move {
            loop {
                if let Ok(mut pending) = service.pending.lock() {
                    *pending = false;
                }
                service.refresh().await;
                let again = service
                    .pending
                    .lock()
                    .map(|pending| *pending)
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
            service.refreshing.store(false, Ordering::Release);
            // A request that arrived while the flag was cleared starts the
            // download again.
            let pending = service
                .pending
                .lock()
                .map(|pending| *pending)
                .unwrap_or(false);
            if pending {
                service.start_refresh();
            }
        });
    }

    /// Downloads the packs that the cache lacks.
    async fn refresh(&self) {
        let Some(key) = self.aes_key() else {
            return;
        };
        let Some(origin) = self.tiles_origin() else {
            return;
        };
        // The original computes the cycle of the AIRAC when it updates the
        // packs and publishes it after the update.
        let cycle = super::airports::current_airac_cycle(SystemTime::now());
        let state = self.state();
        for pack in AIRSPACE_PACKS {
            let pack_state = state.packs.get(pack.id);
            let needs_download = !self.cache_usable(pack.id)
                || pack_state
                    .map(|pack_state| pack_state.airac_cycle != cycle)
                    .unwrap_or(true)
                || pack_state
                    .map(|pack_state| pack_state.filter_version != FILTER_VERSION)
                    .unwrap_or(true);
            if !needs_download {
                continue;
            }
            let result = self.download_pack(&pack, &origin, &cycle, &key).await;
            if let Ok(mut state) = self.state.write() {
                let entry = state.packs.entry(pack.id.to_owned()).or_default();
                match result {
                    Ok(()) => {
                        entry.airac_cycle = cycle.clone();
                        entry.filter_version = FILTER_VERSION;
                        entry.ready = true;
                        entry.error = None;
                    }
                    Err(error) => {
                        entry.error = Some(error);
                    }
                }
            }
        }
        if let Ok(mut state) = self.state.write() {
            state.airac_cycle = cycle.clone();
        }
        self.write_cycle_state(&cycle);
    }

    /// Writes the state of the packs in the state of the AIRAC.
    fn write_cycle_state(&self, cycle: &str) {
        let Some(cache) = self.cache.read().ok().and_then(|cache| cache.clone()) else {
            return;
        };
        let state = self.state();
        let mut packs = Map::new();
        let mut versions = Map::new();
        for pack in AIRSPACE_PACKS {
            let pack_state = state.packs.get(pack.id);
            packs.insert(
                pack.id.to_owned(),
                Value::String(
                    pack_state
                        .map(|pack_state| pack_state.airac_cycle.clone())
                        .unwrap_or_default(),
                ),
            );
            versions.insert(
                pack.id.to_owned(),
                json!(pack_state
                    .map(|pack_state| pack_state.filter_version)
                    .unwrap_or_default()),
            );
        }
        let mut document = super::airports::read_airac_cycle_state(&cache.cycle_state)
            .unwrap_or_else(|| {
                json!({
                    "runways": "",
                    "airports": "",
                    "airspaces": "",
                })
            });
        if let Some(object) = document.as_object_mut() {
            object.insert("airspaces".to_owned(), Value::String(cycle.to_owned()));
            object.insert("airspacePacks".to_owned(), Value::Object(packs));
            object.insert(
                "airspacePackFilterVersions".to_owned(),
                Value::Object(versions),
            );
        }
        let _ = super::airports::write_airac_cycle_state(&cache.cycle_state, &document);
    }

    /// Downloads a pack, filters it and encrypts it in the cache.
    async fn download_pack(
        &self,
        pack: &AirspacePack,
        origin: &str,
        cycle: &str,
        key: &str,
    ) -> Result<(), String> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default();
        let url = format!(
            "{origin}airspaces/{}?airac={cycle}&ts={stamp}",
            super::escape_data_string(pack.file_name)
        );
        let response = self
            .client
            .get(&url)
            .header("Cache-Control", "no-cache, no-store, must-revalidate")
            .header("Pragma", "no-cache")
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            return Err(format!(
                "The pack {} answered the status {}.",
                pack.id,
                response.status()
            ));
        }
        let body = response.bytes().await.map_err(|error| error.to_string())?;
        let document: Value = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
        if document.get("features").and_then(Value::as_array).is_none() {
            return Err(format!("The pack {} holds no features.", pack.id));
        }
        let filtered = filter_pack(&document);
        let text = serde_json::to_string(&filtered).map_err(|error| error.to_string())?;
        let encrypted = encrypt_cache(text.as_bytes(), key)?;
        let Some(directory) = self.cache_directory() else {
            return Err("The cache of the airspaces is not configured.".to_owned());
        };
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let path = directory.join(format!("{}.dat", pack.id));
        let temporary = directory.join(format!("{}.dat.tmp", pack.id));
        std::fs::write(&temporary, &encrypted).map_err(|error| error.to_string())?;
        std::fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Answers `GET /efbx/airspaces`, `GET /efbx/airspaces/list` and
/// `GET /efbx/airspaces/status`.
///
/// The original answers the same list of the packs for the three routes.
pub(crate) async fn list(
    State(state): State<AppState>,
    method: axum::http::Method,
) -> axum::response::Response {
    if method != axum::http::Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/airspaces");
    }
    let mut response = json_response(&state.airspaces.list());
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// Answers `GET /efbx/airspaces/{the pack}`.
///
/// The original serves the pack as a document of GeoJSON, and it serves only
/// the features of the box of the query when the request names one.
pub(crate) async fn pack(
    State(state): State<AppState>,
    method: axum::http::Method,
    request: axum::extract::Request,
    pack_id: String,
) -> axum::response::Response {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::Response;

    if method != axum::http::Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/airspaces");
    }

    let Some(pack) = AIRSPACE_PACKS
        .iter()
        .find(|pack| pack.id.eq_ignore_ascii_case(pack_id.trim()))
    else {
        let mut response = Response::new(axum::body::Body::from(
            r#"{"error":"airspace_pack_not_found"}"#,
        ));
        *response.status_mut() = StatusCode::NOT_FOUND;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        return response;
    };

    let service = &state.airspaces;
    if !service.pack_ready(pack) {
        let details = service
            .state()
            .packs
            .get(pack.id)
            .and_then(|pack_state| pack_state.error.clone());
        let body = json!({
            "error": "airspace_pack_not_ready",
            "pack": pack.id,
            "details": details,
        });
        let mut response = Response::new(axum::body::Body::from(body.to_string()));
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        return response;
    }

    let bounds = request.uri().query().and_then(|query| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| name.eq_ignore_ascii_case("bbox"))
            .map(|(_, value)| value.to_owned())
    });

    let Ok(text) = service.read_pack(pack.id) else {
        let body = json!({
            "error": "airspace_pack_not_ready",
            "pack": pack.id,
            "details": Value::Null,
        });
        let mut response = Response::new(axum::body::Body::from(body.to_string()));
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        return response;
    };

    let body = match bounds {
        Some(box_text) => {
            let Some(bounds) = parse_bounds(&box_text) else {
                let mut response = Response::new(axum::body::Body::from(
                    r#"{"error":"invalid_airspace_bbox"}"#,
                ));
                *response.status_mut() = StatusCode::BAD_REQUEST;
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json; charset=utf-8"),
                );
                return response;
            };
            match filter_by_bounds(&text, bounds) {
                Ok(body) => body,
                Err(_) => {
                    let mut response = Response::new(axum::body::Body::from(
                        r#"{"error":"airspace_pack_not_ready","pack":"","details":null}"#,
                    ));
                    *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
                    response.headers_mut().insert(
                        header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json; charset=utf-8"),
                    );
                    return response;
                }
            }
        }
        None => text,
    };

    let mut response = Response::new(axum::body::Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/geo+json; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// Answers `POST /efbx/airspaces/query`.
///
/// The original reads the airspaces of a point, of a route or of the flight of
/// the pilot out of the cache of the packs.
pub(crate) async fn query(
    State(state): State<AppState>,
    method: axum::http::Method,
    request: axum::extract::Request,
) -> axum::response::Response {
    use axum::http::StatusCode;

    if method != axum::http::Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/airspaces/query");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_QUERY_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return query_error(StatusCode::PAYLOAD_TOO_LARGE, "airspace_query_too_large"),
    };
    if body.len() > MAX_QUERY_BODY_BYTES {
        return query_error(StatusCode::PAYLOAD_TOO_LARGE, "airspace_query_too_large");
    }

    let Ok(document) = serde_json::from_slice::<Value>(&body) else {
        return query_error(StatusCode::BAD_REQUEST, "invalid_airspace_query");
    };
    let mode = document
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let (samples, error) = build_samples(&document, &mode);
    let Some(samples) = samples else {
        return query_error(StatusCode::BAD_REQUEST, &error);
    };

    let service = &state.airspaces;
    let _guard = service.gate.lock().await;

    let features = service.scan_packs();
    let sample_bounds = bounds_of_samples(&samples);
    let mut matches: Vec<Value> = Vec::new();
    let mut best: Option<(Value, f64, f64, f64, f64)> = None;
    let altitude = document
        .get("altitudeFeet")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite());

    for feature in &features {
        let Some(bounds) = feature_bounds(feature) else {
            continue;
        };
        if !sample_bounds.intersects(&bounds) {
            continue;
        }
        if mode == "alert" {
            let (lower, upper) = feature_limits(feature);
            let Some(altitude) = altitude else {
                continue;
            };
            if altitude < lower - 100.0 || altitude > upper + 100.0 {
                continue;
            }
            if point_inside(feature, samples[0].longitude, samples[0].latitude) {
                continue;
            }
            for sample in samples.iter().skip(1) {
                if !bounds.intersects(&Bounds {
                    min_longitude: sample.longitude,
                    min_latitude: sample.latitude,
                    max_longitude: sample.longitude,
                    max_latitude: sample.latitude,
                }) {
                    continue;
                }
                if !point_inside(feature, sample.longitude, sample.latitude) {
                    continue;
                }
                let better = best
                    .as_ref()
                    .is_none_or(|(_, _, _, _, seconds)| sample.seconds < *seconds);
                if better {
                    best = Some((
                        feature.clone(),
                        sample.distance_nm,
                        sample.seconds,
                        lower,
                        upper,
                    ));
                }
                break;
            }
            continue;
        }
        for sample in &samples {
            if sample.longitude < bounds.min_longitude
                || sample.longitude > bounds.max_longitude
                || sample.latitude < bounds.min_latitude
                || sample.latitude > bounds.max_latitude
            {
                continue;
            }
            if point_inside(feature, sample.longitude, sample.latitude) {
                matches.push(feature.clone());
                break;
            }
        }
    }

    if mode == "alert" {
        let alert = best.map(|(feature, distance, seconds, lower, upper)| {
            json!({
                "feature": feature,
                "distanceNm": distance,
                "secondsToEntry": seconds,
                "lowerFeet": lower,
                "upperFeet": upper,
            })
        });
        return query_ok(json!({ "success": true, "alert": alert }));
    }

    query_ok(json!({
        "success": true,
        "geoJson": {
            "type": "FeatureCollection",
            "features": matches,
        },
        "matchedFeatureCount": matches.len(),
    }))
}

/// An answer of the query of the airspaces.
fn query_ok(value: Value) -> axum::response::Response {
    json_response(&value)
}

/// A JSON response with the content type of the original connector.
fn json_response(value: &Value) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    use axum::response::Response;

    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(axum::body::Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

/// An answer of the query of the airspaces that names a failure.
fn query_error(status: axum::http::StatusCode, error: &str) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    use axum::response::Response;

    let mut response = Response::new(axum::body::Body::from(
        json!({ "success": false, "error": error }).to_string(),
    ));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

/// The box of the query of the airspaces.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    min_longitude: f64,
    min_latitude: f64,
    max_longitude: f64,
    max_latitude: f64,
}

impl Bounds {
    /// Whether the box meets another box.
    fn intersects(&self, other: &Bounds) -> bool {
        self.min_longitude <= other.max_longitude
            && self.max_longitude >= other.min_longitude
            && self.min_latitude <= other.max_latitude
            && self.max_latitude >= other.min_latitude
    }
}

/// A sample of the query of the airspaces.
#[derive(Clone, Copy, Debug)]
struct Sample {
    longitude: f64,
    latitude: f64,
    distance_nm: f64,
    seconds: f64,
}

/// Reads the samples of the query.
///
/// The original reads the samples of a point, of a route, of the flight of the
/// pilot and of the alert of the flight of the pilot.
fn build_samples(document: &Value, mode: &str) -> (Option<Vec<Sample>>, String) {
    match mode {
        "point" => {
            let Some((longitude, latitude)) = read_coordinate(document.get("point")) else {
                return (None, "invalid_airspace_query".to_owned());
            };
            (
                Some(vec![Sample {
                    longitude,
                    latitude,
                    distance_nm: 0.0,
                    seconds: 0.0,
                }]),
                String::new(),
            )
        }
        "route" => {
            let Some(points) = document.get("points").and_then(Value::as_array) else {
                return (None, "invalid_airspace_query".to_owned());
            };
            if points.len() < 2 || points.len() > 500 {
                return (None, "invalid_airspace_query".to_owned());
            }
            let step = document
                .get("sampleStepNm")
                .and_then(Value::as_f64)
                .map(|value| value.clamp(0.1, 10.0))
                .unwrap_or(0.5);
            let mut samples = Vec::new();
            let mut distance_so_far = 0.0;
            for index in 1..points.len() {
                let Some((start_longitude, start_latitude)) =
                    read_coordinate(points.get(index - 1))
                else {
                    return (None, "invalid_airspace_query".to_owned());
                };
                let Some((end_longitude, end_latitude)) = read_coordinate(points.get(index)) else {
                    return (None, "invalid_airspace_query".to_owned());
                };
                let leg =
                    haversine_nm(start_longitude, start_latitude, end_longitude, end_latitude);
                let divisions = ((leg / step).ceil() as usize).max(1);
                let first = if index == 1 { 0 } else { 1 };
                for division in first..=divisions {
                    let fraction = division as f64 / divisions as f64;
                    let mut delta_longitude = end_longitude - start_longitude;
                    if delta_longitude > 180.0 {
                        delta_longitude -= 360.0;
                    }
                    if delta_longitude < -180.0 {
                        delta_longitude += 360.0;
                    }
                    samples.push(Sample {
                        longitude: normalize_longitude(
                            start_longitude + delta_longitude * fraction,
                        ),
                        latitude: start_latitude + (end_latitude - start_latitude) * fraction,
                        distance_nm: distance_so_far + leg * fraction,
                        seconds: 0.0,
                    });
                    if samples.len() > MAX_QUERY_SAMPLES {
                        return (None, "airspace_query_has_too_many_samples".to_owned());
                    }
                }
                distance_so_far += leg;
            }
            if samples.is_empty() {
                return (None, "invalid_airspace_query".to_owned());
            }
            (Some(samples), String::new())
        }
        "live" | "alert" => {
            let Some((longitude, latitude)) = read_coordinate(document.get("start")) else {
                return (None, "invalid_airspace_query".to_owned());
            };
            let Some(heading) = document
                .get("heading")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
            else {
                return (None, "invalid_airspace_query".to_owned());
            };
            let (distance_nm, seconds, step) = if mode == "alert" {
                let speed = document
                    .get("groundSpeedKts")
                    .and_then(Value::as_f64)
                    .unwrap_or_default()
                    .max(0.0);
                let seconds = document
                    .get("maxSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(60.0)
                    .clamp(5.0, 120.0);
                let sample_seconds = document
                    .get("sampleSeconds")
                    .and_then(Value::as_f64)
                    .unwrap_or(2.0)
                    .clamp(1.0, 10.0);
                let distance_nm = speed * seconds / 3600.0;
                let step = (distance_nm * sample_seconds / seconds.max(1.0)).max(0.01);
                (distance_nm, seconds, step)
            } else {
                let distance_nm = document
                    .get("distanceNm")
                    .and_then(Value::as_f64)
                    .unwrap_or(50.0)
                    .clamp(1.0, 500.0);
                let step = document
                    .get("sampleStepNm")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.25)
                    .clamp(0.05, 5.0);
                (distance_nm, 0.0, step)
            };
            let divisions = ((distance_nm / step).ceil() as usize).max(1);
            let mut samples = Vec::new();
            for index in 0..=divisions {
                let fraction = index as f64 / divisions as f64;
                let (sample_longitude, sample_latitude) =
                    project_coordinate(longitude, latitude, heading, distance_nm * fraction);
                samples.push(Sample {
                    longitude: sample_longitude,
                    latitude: sample_latitude,
                    distance_nm: distance_nm * fraction,
                    seconds: seconds * fraction,
                });
            }
            (Some(samples), String::new())
        }
        _ => (None, "unsupported_airspace_query_mode".to_owned()),
    }
}

/// Reads a coordinate of the query.
fn read_coordinate(token: Option<&Value>) -> Option<(f64, f64)> {
    let array = token?.as_array()?;
    if array.len() < 2 {
        return None;
    }
    let longitude = array.first()?.as_f64()?;
    let latitude = array.get(1)?.as_f64()?;
    if !longitude.is_finite() || !latitude.is_finite() {
        return None;
    }
    if !(-180.0..=180.0).contains(&longitude) || !(-90.0..=90.0).contains(&latitude) {
        return None;
    }
    Some((longitude, latitude))
}

/// The distance between two places, in nautical miles.
fn haversine_nm(
    start_longitude: f64,
    start_latitude: f64,
    end_longitude: f64,
    end_latitude: f64,
) -> f64 {
    let latitude1 = start_latitude.to_radians();
    let latitude2 = end_latitude.to_radians();
    let delta_latitude = (end_latitude - start_latitude).to_radians();
    let delta_longitude = (end_longitude - start_longitude).to_radians();
    let a = (delta_latitude / 2.0).sin().powi(2)
        + latitude1.cos() * latitude2.cos() * (delta_longitude / 2.0).sin().powi(2);
    6880.13 * a.sqrt().atan2((1.0 - a).max(0.0).sqrt())
}

/// Projects a place along a heading.
fn project_coordinate(
    longitude: f64,
    latitude: f64,
    heading_degrees: f64,
    distance_nm: f64,
) -> (f64, f64) {
    let angular_distance = distance_nm / 3440.065;
    let bearing = heading_degrees.to_radians();
    let latitude_radians = latitude.to_radians();
    let longitude_radians = longitude.to_radians();
    let projected_latitude = (latitude_radians.sin() * angular_distance.cos()
        + latitude_radians.cos() * angular_distance.sin() * bearing.cos())
    .asin();
    let projected_longitude = longitude_radians
        + (bearing.sin() * angular_distance.sin() * latitude_radians.cos())
            .atan2(angular_distance.cos() - latitude_radians.sin() * projected_latitude.sin());
    (
        normalize_longitude(projected_longitude.to_degrees()),
        projected_latitude.to_degrees(),
    )
}

/// Brings a longitude into the range of -180 to 180.
fn normalize_longitude(longitude: f64) -> f64 {
    (longitude + 540.0) % 360.0 - 180.0
}

/// The box of the samples of the query.
fn bounds_of_samples(samples: &[Sample]) -> Bounds {
    let mut bounds = Bounds {
        min_longitude: f64::INFINITY,
        min_latitude: f64::INFINITY,
        max_longitude: f64::NEG_INFINITY,
        max_latitude: f64::NEG_INFINITY,
    };
    for sample in samples {
        bounds.min_longitude = bounds.min_longitude.min(sample.longitude);
        bounds.min_latitude = bounds.min_latitude.min(sample.latitude);
        bounds.max_longitude = bounds.max_longitude.max(sample.longitude);
        bounds.max_latitude = bounds.max_latitude.max(sample.latitude);
    }
    bounds
}

/// The box of a feature of the airspaces.
fn feature_bounds(feature: &Value) -> Option<Bounds> {
    let coordinates = feature.get("geometry")?.get("coordinates")?;
    let mut bounds = Bounds {
        min_longitude: f64::INFINITY,
        min_latitude: f64::INFINITY,
        max_longitude: f64::NEG_INFINITY,
        max_latitude: f64::NEG_INFINITY,
    };
    let mut found = false;
    visit_coordinates(coordinates, &mut bounds, &mut found);
    if !found {
        return None;
    }
    Some(bounds)
}

/// Walks the coordinates of a geometry.
fn visit_coordinates(token: &Value, bounds: &mut Bounds, found: &mut bool) {
    let Some(array) = token.as_array() else {
        return;
    };
    if array.len() >= 2 {
        let first = array[0].as_f64();
        let second = array[1].as_f64();
        if let (Some(longitude), Some(latitude)) = (first, second) {
            bounds.min_longitude = bounds.min_longitude.min(longitude);
            bounds.min_latitude = bounds.min_latitude.min(latitude);
            bounds.max_longitude = bounds.max_longitude.max(longitude);
            bounds.max_latitude = bounds.max_latitude.max(latitude);
            *found = true;
            return;
        }
    }
    for item in array {
        visit_coordinates(item, bounds, found);
    }
}

/// Whether a place lies inside an airspace.
fn point_inside(feature: &Value, longitude: f64, latitude: f64) -> bool {
    let Some(geometry) = feature.get("geometry") else {
        return false;
    };
    let kind = geometry
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Some(coordinates) = geometry.get("coordinates").and_then(Value::as_array) else {
        return false;
    };
    if kind.eq_ignore_ascii_case("Polygon") {
        return point_inside_polygon(coordinates, longitude, latitude);
    }
    if kind.eq_ignore_ascii_case("MultiPolygon") {
        return coordinates
            .iter()
            .filter_map(|polygon| polygon.as_array())
            .any(|polygon| point_inside_polygon(polygon, longitude, latitude));
    }
    false
}

/// Whether a place lies inside a polygon.
fn point_inside_polygon(polygon: &[Value], longitude: f64, latitude: f64) -> bool {
    let Some(outer) = polygon.first().and_then(Value::as_array) else {
        return false;
    };
    if !point_inside_ring(outer, longitude, latitude) {
        return false;
    }
    for hole in polygon.iter().skip(1) {
        if let Some(hole) = hole.as_array() {
            if point_inside_ring(hole, longitude, latitude) {
                return false;
            }
        }
    }
    true
}

/// Whether a place lies inside a ring.
fn point_inside_ring(ring: &[Value], longitude: f64, latitude: f64) -> bool {
    let mut inside = false;
    let mut index = 0usize;
    let mut previous = ring.len().saturating_sub(1);
    while index < ring.len() {
        let Some((xi, yi)) = read_coordinate(ring.get(index)) else {
            index += 1;
            continue;
        };
        let Some((xj, yj)) = read_coordinate(ring.get(previous)) else {
            index += 1;
            continue;
        };
        if (yi > latitude) != (yj > latitude)
            && longitude < (xj - xi) * (latitude - yi) / (yj - yi) + xi
        {
            inside = !inside;
        }
        previous = index;
        index += 1;
    }
    inside
}

/// The lower and the upper limit of an airspace, in feet.
fn feature_limits(feature: &Value) -> (f64, f64) {
    let properties = feature.get("properties");
    let lower = first_property(
        properties,
        &[
            "lowerLimit",
            "lower_limit",
            "lower",
            "lower_alt",
            "lowerAlt",
            "lowerAltitude",
            "base",
            "floor",
            "bottom",
        ],
    );
    let upper = first_property(
        properties,
        &[
            "upperLimit",
            "upper_limit",
            "upper",
            "upper_alt",
            "upperAlt",
            "upperAltitude",
            "top",
            "ceiling",
        ],
    );
    let lower_feet = super::sim_state::round_to_even(parse_limit_feet(lower, 0.0).max(0.0), 0);
    let upper_feet = super::sim_state::round_to_even(
        parse_limit_feet(upper, 10_000.0).max(lower_feet + 100.0),
        0,
    );
    (lower_feet, upper_feet)
}

/// The first property of a list of names.
fn first_property<'a>(properties: Option<&'a Value>, names: &[&str]) -> Option<&'a Value> {
    let object = properties?.as_object()?;
    for name in names {
        for (key, value) in object {
            if key.eq_ignore_ascii_case(name) && !value.is_null() {
                return Some(value);
            }
        }
    }
    None
}

/// Reads a limit of an airspace, in feet.
fn parse_limit_feet(limit: Option<&Value>, fallback: f64) -> f64 {
    let Some(limit) = limit else {
        return fallback;
    };
    if let Some(number) = limit.as_f64() {
        return number;
    }
    if let Some(text) = limit.as_str() {
        let text = text.trim();
        if text.eq_ignore_ascii_case("SFC")
            || text.eq_ignore_ascii_case("SURFACE")
            || text.eq_ignore_ascii_case("GND")
            || text.eq_ignore_ascii_case("GROUND")
            || text.eq_ignore_ascii_case("AGL")
        {
            return 0.0;
        }
        if text.eq_ignore_ascii_case("UNL") || text.eq_ignore_ascii_case("UNLIMITED") {
            return 60_000.0;
        }
        if let Some(flight_level) = flight_level_of(text) {
            return flight_level * 100.0;
        }
        if let Some(metres) = metres_of(text) {
            return metres * 3.28084;
        }
        if let Some(number) = number_of(text) {
            return number;
        }
        return fallback;
    }
    let Some(object) = limit.as_object() else {
        return fallback;
    };
    let value = first_property(
        Some(limit),
        &[
            "value",
            "altitude",
            "alt",
            "flightLevel",
            "fl",
            "height",
            "feet",
            "ft",
        ],
    );
    let unit = first_property(Some(limit), &["unit", "units", "uom"]);
    let datum = first_property(
        Some(limit),
        &["referenceDatum", "reference", "datum", "referenceDatumType"],
    );
    if let Some(datum) = datum.and_then(Value::as_str) {
        let datum = datum.trim();
        if datum.eq_ignore_ascii_case("SFC")
            || datum.eq_ignore_ascii_case("SURFACE")
            || datum.eq_ignore_ascii_case("GND")
            || datum.eq_ignore_ascii_case("GROUND")
            || datum.eq_ignore_ascii_case("AGL")
            || datum == "0"
        {
            return 0.0;
        }
    }
    let Some(value) = value else {
        return fallback;
    };
    if let Some(text) = value.as_str() {
        return parse_limit_feet(Some(&Value::String(text.to_owned())), fallback);
    }
    let Some(number) = value.as_f64() else {
        return fallback;
    };
    let unit_text = unit
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let is_flight_level = object
        .get("isFlightLevel")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if unit_text.contains("FL")
        || unit_text.contains("FLIGHT")
        || unit_text == "F"
        || unit_text == "6"
        || is_flight_level
    {
        return number * 100.0;
    }
    if unit_text.contains("METER")
        || unit_text.contains("METRE")
        || unit_text == "M"
        || unit_text == "2"
    {
        return number * 3.28084;
    }
    number
}

/// The flight level of a text, like `FL180`.
///
/// The original searches the text for the first flight level, so the text may
/// name it in the middle of a longer description.
fn flight_level_of(text: &str) -> Option<f64> {
    let upper = text.to_ascii_uppercase();
    let start = upper.find("FL")?;
    let rest = &upper[start + 2..];
    let digits: String = rest
        .chars()
        .skip_while(|character| character.is_whitespace())
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse::<f64>().ok()
}

/// The number of metres of a text, like `1200M`.
///
/// The original searches the text for the first number that a unit of metres
/// follows.
fn metres_of(text: &str) -> Option<f64> {
    let upper = text.to_ascii_uppercase();
    let units = ["METRES", "METERS", "METRE", "METER", "M"];
    let mut index = 0usize;
    while index < upper.len() {
        let start = upper[index..]
            .find(|character: char| character.is_ascii_digit() || character == '-')?;
        let number_start = index + start;
        let rest = &upper[number_start..];
        let end = rest
            .find(|character: char| !(character.is_ascii_digit() || character == '.'))
            .unwrap_or(rest.len());
        let number: Option<f64> = rest[..end].parse().ok();
        let after = rest[end..].trim_start();
        if let Some(number) = number {
            if units.iter().any(|unit| {
                after.starts_with(unit)
                    && !after[unit.len()..].starts_with(|character: char| character.is_alphabetic())
            }) {
                return Some(number);
            }
        }
        index = number_start + end.max(1);
    }
    None
}

/// The number of a text.
fn number_of(text: &str) -> Option<f64> {
    let start = text.find(|character: char| character.is_ascii_digit() || character == '-')?;
    let rest = &text[start..];
    let end = rest
        .find(|character: char| !(character.is_ascii_digit() || character == '.'))
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok()
}

/// Removes the features that only the profile of the map needs.
///
/// The original removes the flight information regions, the flight
/// information sectors and the airspaces of the class E of the United States.
fn filter_pack(document: &Value) -> Value {
    let mut filtered = document.clone();
    if let Some(object) = filtered.as_object_mut() {
        if let Some(Value::Array(features)) = object.get_mut("features") {
            features.retain(|feature| !should_suppress_feature(feature));
        }
    }
    filtered
}

/// Whether a feature belongs to the clutter that the original removes.
fn should_suppress_feature(feature: &Value) -> bool {
    let Some(properties) = feature.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let kind = read_first_property(
        properties,
        &["type", "TYPE", "airspaceType", "airspace_type", "category"],
    )
    .map(value_to_text)
    .unwrap_or_default()
    .trim()
    .to_owned();
    let numeric_kind = kind.parse::<i64>().ok();
    // The original replaces every run of the characters that are neither
    // letters nor digits with one underscore.
    let mut normalised = String::with_capacity(kind.len());
    let mut pending = false;
    for character in kind.to_ascii_uppercase().chars() {
        if character.is_ascii_uppercase() || character.is_ascii_digit() {
            if pending {
                normalised.push('_');
                pending = false;
            }
            normalised.push(character);
        } else {
            pending = true;
        }
    }
    let normalised = normalised.trim_matches('_');
    let is_fir = numeric_kind == Some(10)
        || normalised == "FIR"
        || normalised == "FLIGHT_INFORMATION_REGION_FIR";
    let is_fis = numeric_kind == Some(33) || normalised == "FIS" || normalised == "FIS_SECTOR";

    let country = read_first_property(
        properties,
        &[
            "country",
            "countryCode",
            "country_code",
            "isoCountry",
            "iso_country",
        ],
    )
    .map(value_to_text)
    .unwrap_or_default()
    .trim()
    .to_ascii_uppercase();
    let class_text = read_first_property(
        properties,
        &["icaoClass", "ICAOClass", "icao_class", "class", "Class"],
    )
    .map(value_to_text)
    .unwrap_or_default()
    .trim()
    .to_owned();
    let is_class_e =
        class_text.eq_ignore_ascii_case("E") || class_text.parse::<i64>().ok() == Some(4);
    let is_us_class_e = (country == "US" || country == "USA") && is_class_e;
    is_fir || is_fis || is_us_class_e
}

/// The text of a value of a property.
///
/// The original reads every property through `Convert.ToString`, so a number
/// and a boolean become text as well.
fn value_to_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(value) => {
            if *value {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// The first property of a list of names, without regard to the case.
fn read_first_property<'a>(
    properties: &'a Map<String, Value>,
    names: &[&str],
) -> Option<&'a Value> {
    for name in names {
        for (key, value) in properties {
            if key.eq_ignore_ascii_case(name) && !value.is_null() {
                return Some(value);
            }
        }
    }
    None
}

/// Reads the box of the query of a pack.
fn parse_bounds(text: &str) -> Option<Bounds> {
    let parts: Vec<&str> = text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() != 4 {
        return None;
    }
    let min_longitude = parts[0].parse::<f64>().ok()?;
    let min_latitude = parts[1].parse::<f64>().ok()?;
    let max_longitude = parts[2].parse::<f64>().ok()?;
    let max_latitude = parts[3].parse::<f64>().ok()?;
    if !min_longitude.is_finite()
        || !min_latitude.is_finite()
        || !max_longitude.is_finite()
        || !max_latitude.is_finite()
    {
        return None;
    }
    if min_longitude < -180.0
        || max_longitude > 180.0
        || min_latitude < -90.0
        || max_latitude > 90.0
        || min_longitude > max_longitude
        || min_latitude > max_latitude
    {
        return None;
    }
    Some(Bounds {
        min_longitude,
        min_latitude,
        max_longitude,
        max_latitude,
    })
}

/// Keeps only the features of a pack that meet a box.
fn filter_by_bounds(text: &str, bounds: Bounds) -> Result<String, String> {
    let mut document: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if let Some(object) = document.as_object_mut() {
        if let Some(Value::Array(features)) = object.get_mut("features") {
            features.retain(|feature| {
                feature_bounds(feature).is_some_and(|feature| bounds.intersects(&feature))
            });
        }
    }
    serde_json::to_string(&document).map_err(|error| error.to_string())
}

/// Whether the header of the cache of a pack is valid.
fn cache_header_is_valid(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes.len() >= 37 && &bytes[..4] == CACHE_MAGIC && bytes[4] == CACHE_VERSION
}

/// Encrypts the cache of a pack.
///
/// The original writes the magic `EFBX`, the version of the format, the
/// vector of the cipher and then the text of the GeoJSON with AES in the mode
/// of the blocks and the padding of PKCS7.
fn encrypt_cache(text: &[u8], key_base64: &str) -> Result<Vec<u8>, String> {
    let key = base64::engine::general_purpose::STANDARD
        .decode(key_base64.trim())
        .map_err(|_| "The key of the airspaces is not valid.".to_owned())?;
    if key.len() != 32 {
        return Err("The key of the airspaces is not valid.".to_owned());
    }
    let mut iv = [0u8; 16];
    getrandom::fill(&mut iv).map_err(|_| "The vector of the cipher is not ready.".to_owned())?;
    let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
        .map_err(|_| "The key or the vector of the cipher is not valid.".to_owned())?;
    // The padding of PKCS7 adds at most one block of sixteen bytes.
    let mut buffer = vec![0_u8; text.len() + 16];
    buffer[..text.len()].copy_from_slice(text);
    let encrypted = encryptor
        .encrypt_padded_mut::<Pkcs7>(&mut buffer, text.len())
        .map_err(|_| "The cache of the airspaces could not be encrypted.".to_owned())?;
    let mut bytes = Vec::with_capacity(5 + iv.len() + encrypted.len());
    bytes.extend_from_slice(CACHE_MAGIC);
    bytes.push(CACHE_VERSION);
    bytes.extend_from_slice(&iv);
    bytes.extend_from_slice(encrypted);
    Ok(bytes)
}

/// Decrypts the cache of a pack.
fn decrypt_cache(bytes: &[u8], key_base64: &str) -> Result<String, String> {
    if bytes.len() < 37 {
        return Err("The cache of the airspaces is too small.".to_owned());
    }
    if &bytes[..4] != CACHE_MAGIC || bytes[4] != CACHE_VERSION {
        return Err("The cache of the airspaces has an invalid header.".to_owned());
    }
    let key = base64::engine::general_purpose::STANDARD
        .decode(key_base64.trim())
        .map_err(|_| "The key of the airspaces is not valid.".to_owned())?;
    let (iv, body) = bytes[5..].split_at(16);
    let mut buffer = body.to_vec();
    let decryptor = cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, iv)
        .map_err(|_| "The key or the vector of the cipher is not valid.".to_owned())?;
    let plaintext = decryptor
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_| "The cache of the airspaces could not be decrypted.".to_owned())?;
    String::from_utf8(plaintext.to_vec())
        .map_err(|_| "The cache of the airspaces is not text.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        build_samples, feature_limits, filter_pack, haversine_nm, parse_bounds, parse_limit_feet,
        point_inside, should_suppress_feature,
    };
    use serde_json::json;

    #[test]
    fn reads_the_samples_of_a_point() {
        let (samples, error) =
            build_samples(&json!({ "mode": "point", "point": [1.0, 2.0] }), "point");
        assert!(error.is_empty());
        let samples = samples.expect("the samples of the point");
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].longitude, 1.0);
        assert_eq!(samples[0].latitude, 2.0);
    }

    #[test]
    fn refuses_the_samples_of_a_point_that_lies_outside() {
        let (samples, error) =
            build_samples(&json!({ "mode": "point", "point": [200.0, 2.0] }), "point");
        assert!(samples.is_none());
        assert_eq!(error, "invalid_airspace_query");
    }

    #[test]
    fn reads_the_samples_of_a_route() {
        let (samples, error) = build_samples(
            &json!({ "mode": "route", "points": [[0.0, 0.0], [0.0, 1.0]] }),
            "route",
        );
        assert!(error.is_empty());
        let samples = samples.expect("the samples of the route");
        assert!(samples.len() > 2);
    }

    #[test]
    fn refuses_the_mode_that_it_does_not_know() {
        let (samples, error) = build_samples(&json!({ "mode": "other" }), "other");
        assert!(samples.is_none());
        assert_eq!(error, "unsupported_airspace_query_mode");
    }

    #[test]
    fn reads_the_distance_between_two_places() {
        let distance = haversine_nm(0.0, 0.0, 0.0, 1.0);
        assert!((distance - 60.0).abs() < 0.5);
    }

    #[test]
    fn reads_the_box_of_a_query() {
        let bounds = parse_bounds("1,2,3,4").expect("the box");
        assert_eq!(bounds.min_longitude, 1.0);
        assert_eq!(bounds.max_latitude, 4.0);
        assert!(parse_bounds("1,2,3").is_none());
        assert!(parse_bounds("1,2,3,200").is_none());
    }

    #[test]
    fn finds_the_point_inside_a_polygon() {
        let feature = json!({
            "type": "Feature",
            "geometry": {
                "type": "Polygon",
                "coordinates": [[[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0], [0.0, 0.0]]],
            },
            "properties": {},
        });
        assert!(point_inside(&feature, 5.0, 5.0));
        assert!(!point_inside(&feature, 20.0, 5.0));
    }

    #[test]
    fn removes_the_clutter_of_the_map() {
        let fir = json!({
            "type": "Feature",
            "properties": { "type": "FIR" },
            "geometry": { "type": "Polygon", "coordinates": [] },
        });
        assert!(should_suppress_feature(&fir));
        let class_e = json!({
            "type": "Feature",
            "properties": { "country": "US", "icaoClass": "E" },
            "geometry": { "type": "Polygon", "coordinates": [] },
        });
        assert!(should_suppress_feature(&class_e));
        let airport = json!({
            "type": "Feature",
            "properties": { "type": "CTR" },
            "geometry": { "type": "Polygon", "coordinates": [] },
        });
        assert!(!should_suppress_feature(&airport));
    }

    #[test]
    fn filters_the_features_of_a_pack() {
        let document = json!({
            "type": "FeatureCollection",
            "features": [
                { "type": "Feature", "properties": { "type": "FIR" }, "geometry": null },
                { "type": "Feature", "properties": { "type": "CTR" }, "geometry": null },
            ],
        });
        let filtered = filter_pack(&document);
        assert_eq!(filtered["features"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn reads_the_limits_of_an_airspace() {
        let feature = json!({
            "properties": { "lowerLimit": "SFC", "upperLimit": "FL180" },
        });
        let (lower, upper) = feature_limits(&feature);
        assert_eq!(lower, 0.0);
        assert_eq!(upper, 18_000.0);
    }

    #[test]
    fn reads_the_limit_of_an_airspace_in_feet() {
        assert_eq!(parse_limit_feet(Some(&json!(1200.0)), 0.0), 1200.0);
        assert_eq!(parse_limit_feet(Some(&json!("FL180")), 0.0), 18_000.0);
        assert_eq!(parse_limit_feet(Some(&json!("1200M")), 0.0), 3937.008);
        assert_eq!(parse_limit_feet(Some(&json!("UNL")), 0.0), 60_000.0);
        assert_eq!(parse_limit_feet(None, 42.0), 42.0);
    }
}
