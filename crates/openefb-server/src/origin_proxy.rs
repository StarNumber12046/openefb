//! The routes that relay the services of efbX and of its partners.
//!
//! The original connector answers five routes that carry the data of the
//! services of efbX to the frontend:
//!
//! - `GET /efbx/charts` answers the list of the charts of the account and the
//!   files of the charts.
//! - `GET /efbx/tiles/*` carries the archives of the tiles of the map.
//! - `GET /efbx/sigwx/*` carries the tiles of the significant weather of
//!   SimBrief.
//! - `POST /efbx/weather/metar` relays the weather of the airports.
//! - `GET /efbx/weather/precipitation/*` carries the tiles of the rain.
//!
//! The services live in the backend of efbX and in the services of its
//! partners, so their addresses are configurable and the port has no address
//! of its own: a missing address answers the failure of the original, as if
//! the service could not be reached.
//!
//! The source is the decompiled `WebServer.cs` and `ChartFileCache.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::AppState;

/// The time that the client of the services waits for an answer.
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(90);

/// The largest body of the weather route.
const MAX_METAR_BODY: usize = 8192;

/// The largest number of the stations of the weather route.
const MAX_METAR_STATIONS: usize = 100;

/// The number of the files of the charts that the cache keeps.
const CHART_CACHE_ITEMS: usize = 15;

/// The number of the bytes of the files of the charts that the cache keeps.
const CHART_CACHE_BYTES: u64 = 134_217_728;

/// The largest file of the charts that the cache keeps.
const CHART_CACHE_FILE_BYTES: u64 = 16_777_216;

/// The archives of the navigation data that the original removed.
const REMOVED_NAVIGATION_ARCHIVES: [&str; 3] = [
    "airspaces/airways.pmtiles",
    "airspaces/waypoints_2608.pmtiles",
    "airspaces/navaids_2608.pmtiles",
];

/// The endpoints of the charts that the original accepts.
const CHART_ENDPOINTS: [&str; 7] = [
    "listCharts",
    "airportCharts",
    "chartFile",
    "file",
    "manualChapters",
    "manualPages",
    "manualFile",
];

/// A file of the charts that the cache keeps.
#[derive(Clone)]
struct ChartEntry {
    /// The bytes of the file.
    data: Vec<u8>,
    /// The type of the file.
    content_type: String,
    /// The disposition of the file.
    disposition: Option<String>,
}

/// The cache of the files of the charts.
///
/// The original keeps at most fifteen files and 128 mebibytes of them, and it
/// refuses the files that are larger than 16 mebibytes.
#[derive(Default)]
struct ChartCache {
    /// The files, by their key.
    entries: HashMap<String, ChartEntry>,
    /// The number of the bytes of the files.
    bytes: u64,
}

impl ChartCache {
    /// The number of the files and of the bytes that the cache holds.
    ///
    /// The original names this method `GetSnapshotAsync` and publishes the
    /// same numbers in the section of the files of the charts of its
    /// diagnostics of the memory.
    fn snapshot(&self) -> ChartCacheSnapshot {
        ChartCacheSnapshot {
            count: self.entries.len(),
            bytes: self.bytes,
            maximum_count: CHART_CACHE_ITEMS,
            maximum_bytes: CHART_CACHE_BYTES,
        }
    }

    /// Reads a file of the cache.
    fn get(&mut self, key: &str) -> Option<ChartEntry> {
        let entry = self.entries.get(key)?;
        Some(ChartEntry {
            data: entry.data.clone(),
            content_type: entry.content_type.clone(),
            disposition: entry.disposition.clone(),
        })
    }

    /// Keeps a file of the cache.
    fn remember(&mut self, key: &str, entry: ChartEntry) {
        let size = entry.data.len() as u64;
        if size > CHART_CACHE_FILE_BYTES {
            return;
        }
        if let Some(previous) = self.entries.remove(key) {
            self.bytes = self.bytes.saturating_sub(previous.data.len() as u64);
        }
        self.entries.insert(key.to_owned(), entry);
        self.bytes += size;
        while self.entries.len() > CHART_CACHE_ITEMS || self.bytes > CHART_CACHE_BYTES {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.data.len())
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(removed.data.len() as u64);
            }
        }
    }
}

/// The number of the files and of the bytes that the cache of the charts
/// holds.
///
/// The original publishes the same numbers in the section of the files of the
/// charts of its diagnostics of the memory.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChartCacheSnapshot {
    /// The number of the files.
    pub count: usize,
    /// The number of the bytes of the files.
    pub bytes: u64,
    /// The number of the files that the cache keeps.
    pub maximum_count: usize,
    /// The number of the bytes that the cache keeps.
    pub maximum_bytes: u64,
}

/// The relays of the services of efbX and of its partners.
///
/// The addresses of the services are configurable, because the services of
/// efbX are to be replaced. A missing address disables the relay that needs
/// it.
pub(crate) struct OriginProxy {
    /// The client of the services.
    client: Client,
    /// The address of the service of the charts.
    charts: RwLock<Option<String>>,
    /// The address of the service of the archives of the tiles.
    tiles: RwLock<Option<String>>,
    /// The address of the service of the tiles of the significant weather.
    sigwx: RwLock<Option<String>>,
    /// The address of the service of the weather.
    weather: RwLock<Option<String>>,
    /// The address of the service of the tiles of the rain.
    weather_tiles: RwLock<Option<String>>,
    /// The address of the service of the social network of efbX.
    social: RwLock<Option<String>>,
    /// The cache of the files of the charts.
    chart_cache: Mutex<ChartCache>,
}

impl std::fmt::Debug for OriginProxy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OriginProxy")
            .field("charts", &self.charts())
            .field("tiles", &self.tiles())
            .field("sigwx", &self.sigwx())
            .field("weather", &self.weather())
            .field("weather_tiles", &self.weather_tiles())
            .field("social", &self.social())
            .finish()
    }
}

impl OriginProxy {
    /// Builds the relays of the services.
    ///
    /// The original names the addresses of the services of efbX and of its
    /// partners in its own code, and the port keeps them, so that the port
    /// works against the services of efbX. The environment or the caller may
    /// replace every address, so that the port may work against another
    /// backend later. A missing address disables the relay that needs it.
    pub(crate) fn new() -> Self {
        let client = Client::builder()
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            client,
            charts: RwLock::new(super::vendor::service_address(
                super::vendor::CHARTS_VARIABLE,
                super::vendor::CHARTS,
            )),
            tiles: RwLock::new(super::vendor::service_address(
                super::vendor::TILES_VARIABLE,
                super::vendor::TILES,
            )),
            sigwx: RwLock::new(super::vendor::service_address(
                super::vendor::SIGWX_VARIABLE,
                super::vendor::SIGWX,
            )),
            weather: RwLock::new(super::vendor::service_address(
                super::vendor::WEATHER_VARIABLE,
                super::vendor::WEATHER,
            )),
            weather_tiles: RwLock::new(super::vendor::service_address(
                super::vendor::WEATHER_TILES_VARIABLE,
                super::vendor::WEATHER_TILES,
            )),
            social: RwLock::new(super::vendor::service_address(
                super::vendor::SOCIAL_VARIABLE,
                super::vendor::SOCIAL,
            )),
            chart_cache: Mutex::new(ChartCache::default()),
        }
    }

    /// Selects the address of the service of the charts.
    pub(crate) fn set_charts_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.charts.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the archives of the tiles.
    pub(crate) fn set_tiles_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.tiles.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the tiles of the significant
    /// weather.
    pub(crate) fn set_sigwx_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.sigwx.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the weather.
    pub(crate) fn set_weather_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.weather.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the tiles of the rain.
    pub(crate) fn set_weather_tiles_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.weather_tiles.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// Selects the address of the service of the social network of efbX.
    ///
    /// The original asks the backend of efbX for the share of a screenshot
    /// with the friends of the pilot. The address is configurable, because
    /// the backend of efbX is to be replaced.
    pub(crate) fn set_social_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.social.write() {
            *configured = origin.map(with_trailing_slash);
        }
    }

    /// The address of the service of the charts.
    fn charts(&self) -> Option<String> {
        self.charts.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the service of the archives of the tiles.
    fn tiles(&self) -> Option<String> {
        self.tiles.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the service of the tiles of the significant weather.
    fn sigwx(&self) -> Option<String> {
        self.sigwx.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the service of the weather.
    fn weather(&self) -> Option<String> {
        self.weather.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the service of the tiles of the rain.
    fn weather_tiles(&self) -> Option<String> {
        self.weather_tiles
            .read()
            .ok()
            .and_then(|origin| origin.clone())
    }

    /// The address of the service of the social network of efbX.
    pub(crate) fn social(&self) -> Option<String> {
        self.social.read().ok().and_then(|origin| origin.clone())
    }

    /// The client of the services.
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    /// The number of the files and of the bytes that the cache of the charts
    /// holds.
    ///
    /// The original names this method `GetSnapshotAsync` and publishes the
    /// same numbers in the section of the files of the charts of its
    /// diagnostics of the memory.
    pub(crate) fn chart_cache_snapshot(&self) -> ChartCacheSnapshot {
        self.chart_cache
            .lock()
            .map(|cache| cache.snapshot())
            .unwrap_or(ChartCacheSnapshot {
                count: 0,
                bytes: 0,
                maximum_count: CHART_CACHE_ITEMS,
                maximum_bytes: CHART_CACHE_BYTES,
            })
    }
}

/// The response of `GET /efbx/charts`.
///
/// The original asks the backend of efbX for the list of the charts of the
/// account and for the files of the charts. It keeps the files of the charts
/// in a cache, so that the frontend may read them again without asking the
/// service.
pub(crate) async fn charts(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/charts");
    }

    // The original needs a signed-in user before it asks for the charts.
    let Some(token) = state.social_access_token() else {
        return chart_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Signed-in user unavailable",
        );
    };

    let query = request.uri().query().unwrap_or_default().to_owned();
    let endpoint = query_value(&query, "endpoint").unwrap_or_default();
    if !CHART_ENDPOINTS.contains(&endpoint.as_str()) {
        return chart_error(StatusCode::BAD_REQUEST, "invalid", "Invalid endpoint");
    }

    let Some(origin) = state.origin_proxy().charts() else {
        return chart_error(
            StatusCode::BAD_GATEWAY,
            "error",
            "Unable to reach chart service",
        );
    };
    let url = format!("{origin}getCharts.php{}", with_query(&query));
    let accept = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();

    // The original keeps the files of the charts, but not the lists.
    let cached = matches!(endpoint.as_str(), "chartFile" | "file" | "manualFile");
    let key = if cached {
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        hasher.update(b"\n");
        hasher.update(url.as_bytes());
        hasher.update(b"\n");
        hasher.update(accept.as_bytes());
        hex(&hasher.finalize())
    } else {
        String::new()
    };

    if cached {
        if let Ok(mut cache) = state.origin_proxy().chart_cache.lock() {
            if let Some(entry) = cache.get(&key) {
                return chart_file(&entry, true);
            }
        }
    }

    let mut outgoing = state.origin_proxy().client.get(&url);
    outgoing = outgoing.bearer_auth(&token);
    outgoing = outgoing.header("Origin", state.local_origin.clone());
    if !accept.trim().is_empty() {
        outgoing = outgoing.header(header::ACCEPT, accept.clone());
    }

    let response = match outgoing.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return chart_error(
                StatusCode::GATEWAY_TIMEOUT,
                "error",
                "Chart service timed out",
            );
        }
        Err(_) => {
            return chart_error(
                StatusCode::BAD_GATEWAY,
                "error",
                "Unable to reach chart service",
            );
        }
    };

    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();
    let disposition = response
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes.to_vec(),
        Err(error) if error.is_timeout() => {
            return chart_error(
                StatusCode::GATEWAY_TIMEOUT,
                "error",
                "Chart service timed out",
            );
        }
        Err(_) => {
            return chart_error(
                StatusCode::BAD_GATEWAY,
                "error",
                "Unable to reach chart service",
            );
        }
    };

    let entry = ChartEntry {
        data: bytes,
        content_type,
        disposition,
    };
    if cached {
        if let Ok(mut cache) = state.origin_proxy().chart_cache.lock() {
            cache.remember(&key, entry.clone());
        }
    }

    let mut answer = chart_file(&entry, false);
    *answer.status_mut() = status;
    answer
}

/// The answer of the service of the charts with the bytes of a file.
fn chart_file(entry: &ChartEntry, cache_hit: bool) -> Response {
    let mut response = Response::new(Body::from(entry.data.clone()));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&entry.content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response.headers_mut().insert(
        "X-efbX-Chart-File-Cache",
        HeaderValue::from_static(if cache_hit { "Hit" } else { "Miss" }),
    );
    if let Some(disposition) = entry.disposition.as_ref() {
        if let Ok(value) = HeaderValue::from_str(disposition) {
            response
                .headers_mut()
                .insert(header::CONTENT_DISPOSITION, value);
        }
    }
    response
}

/// The failure of the service of the charts.
fn chart_error(status: StatusCode, state: &str, error: &str) -> Response {
    json_response(status, json!({ "status": state, "error": error }))
}

/// The response of `GET /efbx/tiles/*`.
///
/// The original carries the archives of the tiles of the map. It refuses the
/// paths that leave the folder of the archives and the archives of the
/// navigation data that it removed.
pub(crate) async fn tiles(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        let mut response = json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "Method not allowed" }),
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let path = request.uri().path();
    let Some(relative) = path.strip_prefix("/efbx/tiles/") else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid tile archive path" }),
        );
    };
    if !is_tile_archive_path(relative) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid tile archive path" }),
        );
    }
    if REMOVED_NAVIGATION_ARCHIVES
        .iter()
        .any(|archive| archive.eq_ignore_ascii_case(relative))
    {
        return json_response(
            StatusCode::GONE,
            json!({ "error": "Trial navigation archive has been removed." }),
        );
    }

    let Some(origin) = state.origin_proxy().tiles() else {
        return tile_unavailable();
    };

    let Some(separator) = relative.find('/') else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid tile archive path" }),
        );
    };
    let folder = &relative[..separator];
    let archive = &relative[separator + 1..];
    let query = request.uri().query().unwrap_or_default();
    let url = format!(
        "{origin}{folder}/{}{}",
        super::escape_data_string(archive),
        with_query(query)
    );

    let mut outgoing = state.origin_proxy().client.get(&url);
    outgoing = outgoing.header(header::ACCEPT_ENCODING, "identity");
    for name in [
        header::RANGE,
        header::IF_RANGE,
        header::IF_NONE_MATCH,
        header::IF_MODIFIED_SINCE,
    ] {
        if let Some(value) = request.headers().get(&name) {
            outgoing = outgoing.header(name.clone(), value.clone());
        }
    }

    let response = match outgoing.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => return tile_unavailable(),
        Err(_) => return tile_unavailable(),
    };

    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = response.status();
    answer.headers_mut().insert(
        "Access-Control-Expose-Headers",
        HeaderValue::from_static(
            "Accept-Ranges, Content-Range, Content-Length, ETag, Last-Modified",
        ),
    );
    for name in [
        header::ACCEPT_RANGES,
        header::CONTENT_RANGE,
        header::ETAG,
        header::LAST_MODIFIED,
        header::CACHE_CONTROL,
        header::EXPIRES,
        header::CONTENT_ENCODING,
        header::VARY,
    ] {
        if let Some(value) = response.headers().get(&name) {
            answer.headers_mut().insert(name.clone(), value.clone());
        }
    }
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();
    answer.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );

    let status = response.status();
    if method == Method::HEAD
        || status == StatusCode::NOT_MODIFIED
        || status == StatusCode::NO_CONTENT
    {
        return answer;
    }

    match response.bytes().await {
        Ok(bytes) => {
            *answer.body_mut() = Body::from(bytes);
            answer
        }
        Err(_) => tile_unavailable(),
    }
}

/// The failure of the service of the archives of the tiles.
fn tile_unavailable() -> Response {
    let mut response = json_response(
        StatusCode::BAD_GATEWAY,
        json!({ "error": "Tile server unavailable" }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The response of `GET /efbx/sigwx/*`.
///
/// The original carries the tiles of the significant weather of SimBrief.
pub(crate) async fn sigwx(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let path = request.uri().path();
    let Some(tile) = parse_sigwx_tile(path) else {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return response;
    };

    let Some(origin) = state.origin_proxy().sigwx() else {
        return sigwx_unavailable(StatusCode::BAD_GATEWAY);
    };
    let url = format!(
        "{origin}{}/{}/{}_{}.png",
        tile.key, tile.zoom, tile.x, tile.y
    );

    let outgoing = state
        .origin_proxy()
        .client
        .get(&url)
        .header(header::ACCEPT, "image/png,image/*;q=0.8,*/*;q=0.5")
        .header(header::USER_AGENT, "efbX SIGWX tile proxy");
    let response = match outgoing.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return sigwx_unavailable(StatusCode::GATEWAY_TIMEOUT);
        }
        Err(_) => return sigwx_unavailable(StatusCode::BAD_GATEWAY),
    };

    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("image/png")
        .to_owned();
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = status;
    answer.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("image/png")),
    );
    answer.headers_mut().insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    if status.is_success() {
        answer.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=21600, immutable"),
        );
    } else {
        answer
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }

    if method == Method::HEAD {
        return answer;
    }

    match response.bytes().await {
        Ok(bytes) => {
            *answer.body_mut() = Body::from(bytes);
            answer
        }
        Err(_) => sigwx_unavailable(StatusCode::BAD_GATEWAY),
    }
}

/// The failure of the service of the tiles of the significant weather.
fn sigwx_unavailable(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The response of `POST /efbx/weather/metar`.
///
/// The original relays the weather of the airports to the service of the
/// weather of efbX. It reads the stations of the body of the request and
/// forwards the answer of the service unchanged.
pub(crate) async fn metar(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/weather/metar");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_METAR_BODY).await {
        Ok(body) => body,
        Err(_) => return weather_error(StatusCode::PAYLOAD_TOO_LARGE, "weather_request_too_large"),
    };
    if body.len() > MAX_METAR_BODY {
        return weather_error(StatusCode::PAYLOAD_TOO_LARGE, "weather_request_too_large");
    }

    let text = String::from_utf8_lossy(&body);
    let requested = form_value(&text, "dataICAO").unwrap_or_default();
    let stations = requested
        .split(',')
        .map(str::trim)
        .filter(|station| !station.is_empty())
        .map(|station| station.to_uppercase())
        .collect::<Vec<_>>();
    let mut unique = Vec::new();
    for station in stations {
        if !unique.contains(&station) {
            unique.push(station);
        }
    }
    if unique.is_empty()
        || unique.len() > MAX_METAR_STATIONS
        || unique.iter().any(|station| !is_weather_station(station))
    {
        return weather_error(StatusCode::BAD_REQUEST, "invalid_weather_stations");
    }

    let Some(origin) = state.origin_proxy().weather() else {
        return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_error");
    };
    let url = format!(
        "{origin}aviation?ids={}",
        super::escape_data_string(&unique.join(","))
    );

    let response = match state
        .origin_proxy()
        .client
        .get(&url)
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "efbX connector weather relay")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return weather_error(StatusCode::GATEWAY_TIMEOUT, "weather_upstream_error");
        }
        Err(_) => return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_error"),
    };

    if !response.status().is_success() {
        return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_error");
    }
    let text = match response.text().await {
        Ok(text) => text,
        Err(_) => {
            return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_invalid_response")
        }
    };
    let document: Value = match serde_json::from_str(&text) {
        Ok(document) => document,
        Err(_) => {
            return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_invalid_response");
        }
    };
    if !document.is_object() {
        return weather_error(StatusCode::BAD_GATEWAY, "weather_upstream_invalid_response");
    }

    let mut answer = Response::new(Body::from(text));
    *answer.status_mut() = StatusCode::OK;
    answer.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    answer
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer.headers_mut().insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    answer
}

/// The response of `GET /efbx/weather/precipitation/*`.
///
/// The original carries the tiles of the rain of the backend of efbX.
pub(crate) async fn precipitation(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let path = request.uri().path();
    let Some(tile) = parse_precipitation_tile(path) else {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    };

    // The original needs a signed-in user before it asks for the tiles.
    let Some(token) = state.social_access_token() else {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    };

    let Some(origin) = state.origin_proxy().weather_tiles() else {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::BAD_GATEWAY;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    };
    let url = format!("{origin}tile.php?z={}&x={}&y={}", tile.zoom, tile.x, tile.y);

    let mut outgoing = state.origin_proxy().client.get(&url).bearer_auth(&token);
    if let Some(value) = request.headers().get(header::IF_NONE_MATCH) {
        outgoing = outgoing.header(header::IF_NONE_MATCH, value.clone());
    }
    let response = match outgoing.send().await {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            let mut answer = Response::new(Body::empty());
            *answer.status_mut() = StatusCode::GATEWAY_TIMEOUT;
            return answer;
        }
        Err(_) => {
            let mut answer = Response::new(Body::empty());
            *answer.status_mut() = StatusCode::BAD_GATEWAY;
            return answer;
        }
    };

    let status = response.status();
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = status;
    answer.headers_mut().insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    let cache_control = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if status.is_success() {
                "public, max-age=600".to_owned()
            } else {
                "no-store".to_owned()
            }
        });
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_str(&cache_control)
            .unwrap_or_else(|_| HeaderValue::from_static("no-store")),
    );
    for name in [header::ETAG, header::LAST_MODIFIED] {
        if let Some(value) = response.headers().get(&name) {
            answer.headers_mut().insert(name.clone(), value.clone());
        }
    }
    if let Some(value) = response.headers().get("X-EFBX-Weather-Cache") {
        answer
            .headers_mut()
            .insert("X-EFBX-Weather-Cache", value.clone());
    }

    if status == StatusCode::NOT_MODIFIED || !status.is_success() {
        return answer;
    }

    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("image/png")
        .to_owned();
    answer.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| HeaderValue::from_static("image/png")),
    );
    if method == Method::HEAD {
        return answer;
    }

    match response.bytes().await {
        Ok(bytes) => {
            *answer.body_mut() = Body::from(bytes);
            answer
        }
        Err(_) => {
            let mut answer = Response::new(Body::empty());
            *answer.status_mut() = StatusCode::BAD_GATEWAY;
            answer
        }
    }
}

/// The failure of the service of the weather.
fn weather_error(status: StatusCode, error: &str) -> Response {
    let mut response = json_response(status, json!({ "error": error }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A tile of the significant weather.
struct SigwxTile {
    /// The key of the product of the significant weather.
    key: String,
    /// The level of the zoom of the tile.
    zoom: u32,
    /// The column of the tile.
    x: u64,
    /// The line of the tile.
    y: u64,
}

/// Reads the path of a tile of the significant weather.
///
/// The original accepts the path `/efbx/sigwx/<key>/<zoom>/<x>_<y>.png`, with
/// a key of six digits, a zoom of at most twelve and a tile that lies in the
/// square of the zoom.
fn parse_sigwx_tile(path: &str) -> Option<SigwxTile> {
    let relative = path.strip_prefix("/efbx/sigwx/")?;
    let mut parts = relative.split('/');
    let key = parts.next()?;
    if key.len() != 6 || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let zoom = parts.next()?;
    if zoom.is_empty() || zoom.len() > 2 || !zoom.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let zoom: u32 = zoom.parse().ok()?;
    if zoom > 12 {
        return None;
    }
    let coordinates = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let file = coordinates.strip_suffix(".png")?;
    let (x, y) = file.split_once('_')?;
    if x.is_empty()
        || y.is_empty()
        || !x.bytes().all(|byte| byte.is_ascii_digit())
        || !y.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let x: u64 = x.parse().ok()?;
    let y: u64 = y.parse().ok()?;
    let per_axis = 1_u64 << zoom;
    if x >= per_axis || y >= per_axis {
        return None;
    }
    Some(SigwxTile {
        key: key.to_owned(),
        zoom,
        x,
        y,
    })
}

/// A tile of the rain.
struct PrecipitationTile {
    /// The level of the zoom of the tile.
    zoom: u32,
    /// The column of the tile.
    x: u64,
    /// The line of the tile.
    y: u64,
}

/// Reads the path of a tile of the rain.
///
/// The original accepts the path
/// `/efbx/weather/precipitation/<zoom>/<x>/<y>.png`, with a zoom of at most
/// nine and a tile that lies in the square of the zoom.
fn parse_precipitation_tile(path: &str) -> Option<PrecipitationTile> {
    let relative = path.strip_prefix("/efbx/weather/precipitation/")?;
    let mut parts = relative.split('/');
    let zoom = parts.next()?;
    if zoom.is_empty() || zoom.len() > 2 || !zoom.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let zoom: u32 = zoom.parse().ok()?;
    if zoom > 9 {
        return None;
    }
    let x = parts.next()?;
    let y = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let file = y.strip_suffix(".png")?;
    if x.is_empty()
        || file.is_empty()
        || !x.bytes().all(|byte| byte.is_ascii_digit())
        || !file.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let x: u64 = x.parse().ok()?;
    let y: u64 = file.parse().ok()?;
    let per_axis = 1_u64 << zoom;
    if x >= per_axis || y >= per_axis {
        return None;
    }
    Some(PrecipitationTile { zoom, x, y })
}

/// Whether the path names an archive of the tiles.
///
/// The original accepts the folders `pmtiles3` and `airspaces`, and a file
/// whose name begins with a letter, a digit or an underline.
fn is_tile_archive_path(relative: &str) -> bool {
    if relative.contains("..") {
        return false;
    }
    let Some(separator) = relative.find('/') else {
        return false;
    };
    let folder = &relative[..separator];
    if folder != "pmtiles3" && folder != "airspaces" {
        return false;
    }
    let file = &relative[separator + 1..];
    let Some(stem) = file.strip_suffix(".pmtiles") else {
        return false;
    };
    let mut characters = stem.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_alphanumeric() || first == '_') {
        return false;
    }
    characters.all(|character| character.is_ascii_alphanumeric() || "_.- ".contains(character))
}

/// Whether the name of a station is the name that the original accepts.
fn is_weather_station(station: &str) -> bool {
    station.len() == 4
        && station
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// Reads the value of a field of a query.
///
/// The original reads the query with the name of the field in the case that
/// the browser sends it.
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|field| {
        let (key, value) = field.split_once('=')?;
        if super::percent_decode(key).eq_ignore_ascii_case(name) {
            Some(super::percent_decode(value))
        } else {
            None
        }
    })
}

/// Reads the value of a field of a form.
///
/// The original reads the name of the field in the case that the browser sends
/// it, and it keeps the last value of a repeated name.
fn form_value(body: &str, name: &str) -> Option<String> {
    let mut found = None;
    for field in body.split('&') {
        let (key, value) = match field.split_once('=') {
            Some((key, value)) => (key, value),
            None => (field, ""),
        };
        if super::percent_decode(key).eq_ignore_ascii_case(name) {
            found = Some(super::percent_decode(value));
        }
    }
    found
}

/// The address of a service with a slash at its end.
fn with_trailing_slash(origin: String) -> String {
    if origin.ends_with('/') {
        origin
    } else {
        format!("{origin}/")
    }
}

/// The query of a request with the mark that starts it.
///
/// The original copies the query of the request to the address of the
/// service, and a request without a query has no mark.
fn with_query(query: &str) -> String {
    if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    }
}

/// The hexadecimal text of a digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// A JSON answer with the content type of the original connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{
        form_value, is_tile_archive_path, parse_precipitation_tile, parse_sigwx_tile, query_value,
        with_trailing_slash,
    };

    #[test]
    fn accepts_the_archives_of_the_tiles_that_the_original_accepts() {
        assert!(is_tile_archive_path("pmtiles3/airport.pmtiles"));
        assert!(is_tile_archive_path("airspaces/airways.pmtiles"));
        assert!(is_tile_archive_path("airspaces/my archive.pmtiles"));
        assert!(!is_tile_archive_path("pmtiles3/airport.pmtiles.txt"));
        assert!(!is_tile_archive_path("other/airport.pmtiles"));
        assert!(!is_tile_archive_path("pmtiles3/../secret.pmtiles"));
        assert!(!is_tile_archive_path("pmtiles3/.hidden.pmtiles"));
        assert!(!is_tile_archive_path("pmtiles3"));
    }

    #[test]
    fn reads_the_tiles_of_the_significant_weather() {
        let tile = parse_sigwx_tile("/efbx/sigwx/250725/3/4_5.png").expect("the tile");
        assert_eq!(tile.key, "250725");
        assert_eq!(tile.zoom, 3);
        assert_eq!(tile.x, 4);
        assert_eq!(tile.y, 5);
        // The original refuses the tiles that lie outside of the square of the
        // zoom.
        assert!(parse_sigwx_tile("/efbx/sigwx/250725/3/8_5.png").is_none());
        assert!(parse_sigwx_tile("/efbx/sigwx/250725/13/4_5.png").is_none());
        assert!(parse_sigwx_tile("/efbx/sigwx/25072/3/4_5.png").is_none());
        assert!(parse_sigwx_tile("/efbx/sigwx/250725/3/4_5.jpg").is_none());
    }

    #[test]
    fn reads_the_tiles_of_the_rain() {
        let tile =
            parse_precipitation_tile("/efbx/weather/precipitation/2/1/3.png").expect("the tile");
        assert_eq!(tile.zoom, 2);
        assert_eq!(tile.x, 1);
        assert_eq!(tile.y, 3);
        assert!(parse_precipitation_tile("/efbx/weather/precipitation/10/1/3.png").is_none());
        assert!(parse_precipitation_tile("/efbx/weather/precipitation/2/4/3.png").is_none());
    }

    #[test]
    fn reads_the_fields_of_a_query_and_of_a_form() {
        assert_eq!(
            query_value("endpoint=listCharts&icao=EGLL", "endpoint"),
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
    fn names_the_address_of_a_service() {
        assert_eq!(
            with_trailing_slash("https://example.test/service".to_owned()),
            "https://example.test/service/"
        );
        assert_eq!(
            with_trailing_slash("https://example.test/service/".to_owned()),
            "https://example.test/service/"
        );
    }
}
