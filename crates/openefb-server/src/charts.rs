//! The charts of the connector.
//!
//! The original connector answers two routes that work on the charts of the
//! account:
//!
//! - `POST /efbx/charts/pdf-geometry` reads a chart and reports the straight
//!   lines of one of its pages.
//! - `POST /efbx/charts/theme` reads a chart and answers it again in the
//!   colours of the night.
//!
//! The port reads the charts with the pure-Rust `lopdf` crate and follows the
//! contract of the original, including the gates that keep the converter from
//! working on too many charts at once.
//!
//! The source is the decompiled `ChartPdfGeometry.cs` and `ChartPdfTheme.cs`
//! of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use super::chart_geometry;
use super::chart_theme;
use super::AppState;

/// The largest body the geometry route accepts.
const MAX_GEOMETRY_BODY: usize = 26_214_400;

/// The largest body the theme route accepts.
const MAX_THEME_BODY: usize = 16_777_216;

/// The number of charts the geometry route keeps.
const GEOMETRY_CACHE_ENTRIES: usize = 16;

/// The number of bytes the geometry route keeps.
const GEOMETRY_CACHE_BYTES: usize = 33_554_432;

/// The number of charts the theme route keeps.
const THEME_CACHE_ENTRIES: usize = 32;

/// The number of bytes the theme route keeps.
const THEME_CACHE_BYTES: usize = 67_108_864;

/// The time that a chart of the theme route stays in the cache.
const THEME_CACHE_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// The time that the geometry route waits for the reader of the charts.
const GEOMETRY_GATE_WAIT: Duration = Duration::from_secs(30);

/// The time that the theme route waits for the converter of the charts.
const THEME_GATE_WAIT: Duration = Duration::from_secs(5);

/// The time that the routes wait for the chart of a request.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The time that the theme route waits for the conversion of a chart.
const CONVERSION_TIMEOUT: Duration = Duration::from_secs(30);

/// The gate that lets one chart be read at a time.
fn geometry_gate() -> &'static Semaphore {
    static GATE: OnceLock<Semaphore> = OnceLock::new();
    GATE.get_or_init(|| Semaphore::new(1))
}

/// The gate that lets two charts be converted at a time.
fn theme_gate() -> &'static Semaphore {
    static GATE: OnceLock<Semaphore> = OnceLock::new();
    GATE.get_or_init(|| Semaphore::new(2))
}

/// The gate that lets one chart be converted at a time.
///
/// The original keeps the gate of the converter apart from the gate of the
/// route, so that a request that waits for the converter does not hold a
/// place of the route.
fn conversion_gate() -> &'static Semaphore {
    static GATE: OnceLock<Semaphore> = OnceLock::new();
    GATE.get_or_init(|| Semaphore::new(1))
}

/// The answers of the geometry route that the original keeps.
#[derive(Default)]
struct GeometryCache {
    /// The answers of the charts.
    entries: HashMap<String, Vec<u8>>,
    /// The order in which the answers arrived.
    order: VecDeque<String>,
    /// The number of bytes of the answers.
    bytes: usize,
}

impl GeometryCache {
    /// The answer of the chart, when the cache holds it.
    fn get(&self, key: &str) -> Option<Vec<u8>> {
        self.entries.get(key).cloned()
    }

    /// Keeps the answer of the chart and drops the oldest answers.
    fn insert(&mut self, key: String, answer: Vec<u8>) {
        while !self.order.is_empty()
            && (self.entries.len() >= GEOMETRY_CACHE_ENTRIES
                || self.bytes + answer.len() > GEOMETRY_CACHE_BYTES)
        {
            if let Some(oldest) = self.order.pop_front() {
                if let Some(removed) = self.entries.remove(&oldest) {
                    self.bytes -= removed.len();
                }
            }
        }
        if answer.len() > GEOMETRY_CACHE_BYTES {
            return;
        }
        self.bytes += answer.len();
        self.order.push_back(key.clone());
        self.entries.insert(key, answer);
    }
}

/// The cache of the answers of the geometry route.
fn geometry_cache() -> &'static Mutex<GeometryCache> {
    static CACHE: OnceLock<Mutex<GeometryCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(GeometryCache::default()))
}

/// An answer of the theme route.
struct ThemeEntry {
    /// The chart of the night.
    bytes: Vec<u8>,
    /// The time that the answer arrived.
    created: Instant,
    /// The time that the answer was last used.
    used: Instant,
}

/// The answers of the theme route that the original keeps.
#[derive(Default)]
struct ThemeCache {
    /// The answers of the charts.
    entries: HashMap<String, ThemeEntry>,
    /// The number of bytes of the answers.
    bytes: usize,
}

impl ThemeCache {
    /// The answer of the chart, when the cache holds it.
    ///
    /// The original drops the answers that are older than half an hour.
    fn get(&mut self, key: &str) -> Option<Vec<u8>> {
        let now = Instant::now();
        let expired: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| now.duration_since(entry.created) > THEME_CACHE_LIFETIME)
            .map(|(key, _)| key.clone())
            .collect();
        for key in expired {
            self.remove(&key);
        }
        let entry = self.entries.get_mut(key)?;
        entry.used = now;
        Some(entry.bytes.clone())
    }

    /// Keeps the answer of the chart and drops the answers that are not used.
    fn insert(&mut self, key: String, answer: Vec<u8>) {
        if answer.len() > THEME_CACHE_BYTES {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= THEME_CACHE_ENTRIES
                || self.bytes + answer.len() > THEME_CACHE_BYTES)
        {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(oldest) => self.remove(&oldest),
                None => break,
            }
        }
        let now = Instant::now();
        self.bytes += answer.len();
        self.entries.insert(
            key,
            ThemeEntry {
                bytes: answer,
                created: now,
                used: now,
            },
        );
    }

    /// Drops the answer of the chart.
    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.bytes -= entry.bytes.len();
        }
    }
}

/// The cache of the answers of the theme route.
fn theme_cache() -> &'static Mutex<ThemeCache> {
    static CACHE: OnceLock<Mutex<ThemeCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ThemeCache::default()))
}

/// The response of `POST /efbx/charts/pdf-geometry`.
pub(crate) async fn pdf_geometry(method: Method, request: Request) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/charts/pdf-geometry");
    }

    let Some(page) = page_number(request.uri().query()) else {
        return geometry_error(
            StatusCode::BAD_REQUEST,
            "A positive PDF page number is required.",
        );
    };

    let body = match read_body(request, MAX_GEOMETRY_BODY).await {
        Ok(body) => body,
        Err(ReadError::TooLarge) => {
            return geometry_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "PDF exceeds the 25 MB limit.",
            )
        }
        Err(ReadError::TimedOut) => {
            return geometry_error(StatusCode::REQUEST_TIMEOUT, "PDF upload timed out.")
        }
    };

    if !looks_like_pdf(&body) {
        return geometry_error(StatusCode::BAD_REQUEST, "A PDF request body is required.");
    }

    let key = format!("{}:{page}", digest_hex(&body));

    let permit = match tokio::time::timeout(GEOMETRY_GATE_WAIT, geometry_gate().acquire()).await {
        Ok(Ok(permit)) => permit,
        _ => {
            return geometry_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Chart parser is busy; reopen the chart to retry.",
            )
        }
    };

    let cached = geometry_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key));
    let answer = match cached {
        Some(answer) => answer,
        None => {
            let chart = body.clone();
            let result =
                tokio::task::spawn_blocking(move || chart_geometry::extract(&chart, page)).await;
            let geometry = match result {
                Ok(Ok(geometry)) => geometry,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the geometry of the chart could not be extracted");
                    return geometry_error(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "The connector could not extract this PDF page.",
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "the reader of the charts stopped unexpectedly");
                    return geometry_error(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "The connector could not extract this PDF page.",
                    );
                }
            };
            let answer = serde_json::to_vec(&json!({
                "ok": true,
                "source": "connector-pdfpig-v1",
                "fingerprint": key,
                "page": page,
                "width": geometry.width,
                "height": geometry.height,
                "segments": geometry.segments,
            }))
            .unwrap_or_else(|_| b"{}".to_vec());
            if let Ok(mut cache) = geometry_cache().lock() {
                cache.insert(key.clone(), answer.clone());
            }
            answer
        }
    };
    drop(permit);

    geometry_answer(answer)
}

/// The response of `POST /efbx/charts/theme`.
pub(crate) async fn theme(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/charts/theme");
    }

    // The original only converts a chart for an account that is signed in.
    if state.social_access_token().is_none() {
        return theme_error(StatusCode::UNAUTHORIZED, "Signed-in user unavailable");
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or("").trim().to_owned());
    if content_type.as_deref() != Some("application/pdf") {
        return theme_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected application/pdf",
        );
    }

    let ground = request
        .uri()
        .query()
        .and_then(|query| {
            query.split('&').find_map(|entry| {
                let (name, value) = entry.split_once('=')?;
                name.eq_ignore_ascii_case("ground").then_some(value == "1")
            })
        })
        .unwrap_or(false);

    // The original takes a place of the converter before it reads the chart.
    let permit = match tokio::time::timeout(THEME_GATE_WAIT, theme_gate().acquire()).await {
        Ok(Ok(permit)) => permit,
        _ => {
            return theme_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Chart converter busy; use original viewer",
            )
        }
    };

    let body = match read_body(request, MAX_THEME_BODY).await {
        Ok(body) => body,
        Err(ReadError::TooLarge) => {
            return theme_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Chart exceeds conversion size limit",
            )
        }
        Err(ReadError::TimedOut) => {
            return theme_error(
                StatusCode::GATEWAY_TIMEOUT,
                "Chart conversion timed out; use original viewer",
            )
        }
    };

    let normalised = match chart_theme::normalise_pdf_input(&body) {
        Ok(normalised) => normalised,
        Err(error) => return theme_failure(error),
    };
    let key = format!(
        "{}:{}:{}",
        chart_theme::RULES_VERSION,
        ground,
        digest_hex(&normalised)
    );

    let cached = theme_cache()
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(&key));
    let (answer, hit) = match cached {
        Some(answer) => (answer, true),
        None => {
            // The original keeps the gate of the converter apart from the gate
            // of the route.
            let conversion =
                match tokio::time::timeout(CONVERSION_TIMEOUT, conversion_gate().acquire()).await {
                    Ok(Ok(permit)) => permit,
                    _ => {
                        drop(permit);
                        return theme_error(
                            StatusCode::GATEWAY_TIMEOUT,
                            "Chart conversion timed out; use original viewer",
                        );
                    }
                };
            let chart = normalised.clone();
            let result = tokio::time::timeout(
                CONVERSION_TIMEOUT,
                tokio::task::spawn_blocking(move || chart_theme::convert_night(&chart, ground)),
            )
            .await;
            drop(conversion);
            let answer = match result {
                Ok(Ok(Ok(answer))) => answer,
                Ok(Ok(Err(error))) => return theme_failure(error),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the converter of the charts stopped unexpectedly");
                    return theme_error(
                        StatusCode::GATEWAY_TIMEOUT,
                        "Chart conversion timed out; use original viewer",
                    );
                }
                Err(_) => {
                    return theme_error(
                        StatusCode::GATEWAY_TIMEOUT,
                        "Chart conversion timed out; use original viewer",
                    )
                }
            };
            if let Ok(mut cache) = theme_cache().lock() {
                cache.insert(key.clone(), answer.clone());
            }
            (answer, false)
        }
    };
    drop(permit);

    let mut response = Response::new(Body::from(answer));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/pdf"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        "x-efbx-chart-theme",
        HeaderValue::from_static("night-vector-v1"),
    );
    response.headers_mut().insert(
        "x-efbx-chart-cache",
        HeaderValue::from_static(if hit { "Hit" } else { "Miss" }),
    );
    response
}

/// The failures of the reading of the body of a request.
enum ReadError {
    /// The body is larger than the route accepts.
    TooLarge,
    /// The body took too long to arrive.
    TimedOut,
}

/// Reads the body of a request.
async fn read_body(request: Request, limit: usize) -> Result<Vec<u8>, ReadError> {
    match tokio::time::timeout(
        READ_TIMEOUT,
        axum::body::to_bytes(request.into_body(), limit),
    )
    .await
    {
        Ok(Ok(body)) => Ok(body.to_vec()),
        Ok(Err(_)) => Err(ReadError::TooLarge),
        Err(_) => Err(ReadError::TimedOut),
    }
}

/// The page that the query of the request names.
fn page_number(query: Option<&str>) -> Option<u32> {
    let query = query?;
    let value = query.split('&').find_map(|entry| {
        let (name, value) = entry.split_once('=')?;
        name.eq_ignore_ascii_case("page").then_some(value)
    })?;
    let page = value.trim().parse::<i64>().ok()?;
    if page < 1 {
        return None;
    }
    u32::try_from(page).ok()
}

/// Tells whether the body holds a chart.
fn looks_like_pdf(body: &[u8]) -> bool {
    let head = &body[..body.len().min(1024)];
    head.windows(5).any(|window| window == b"%PDF-")
}

/// The upper case hexadecimal text of the digest of the data.
fn digest_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02X}"));
    }
    text
}

/// The answer of the geometry route.
fn geometry_answer(answer: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(answer));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The failure of the geometry route.
fn geometry_error(status: StatusCode, message: &str) -> Response {
    let mut response = json_response(status, json!({ "ok": false, "error": message }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The failure of the theme route.
fn theme_error(status: StatusCode, message: &str) -> Response {
    let mut response = json_response(status, json!({ "error": message }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The failure of the conversion of a chart.
fn theme_failure(error: chart_theme::ThemeError) -> Response {
    let mut response = json_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({
            "error": "Chart vector conversion failed",
            "exceptionType": error.exception_type(),
            "detail": error.detail(),
            "innerException": Value::Null,
        }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A JSON response of the routes of the charts.
fn json_response(status: StatusCode, value: serde_json::Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{
        digest_hex, looks_like_pdf, page_number, GeometryCache, ThemeCache, GEOMETRY_CACHE_ENTRIES,
    };

    #[test]
    fn reads_the_page_of_the_query() {
        assert_eq!(page_number(Some("page=3")), Some(3));
        assert_eq!(page_number(Some("ground=1&page=2")), Some(2));
        assert_eq!(page_number(Some("page=0")), None);
        assert_eq!(page_number(Some("page=-1")), None);
        assert_eq!(page_number(Some("page=two")), None);
        assert_eq!(page_number(None), None);
    }

    #[test]
    fn tells_the_charts_of_the_other_documents() {
        assert!(looks_like_pdf(b"%PDF-1.7\n"));
        assert!(looks_like_pdf(b"junk\n%PDF-1.7\n"));
        assert!(!looks_like_pdf(b"not a chart"));
    }

    #[test]
    fn writes_the_digest_as_the_original() {
        assert_eq!(
            digest_hex(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn drops_the_oldest_answers_of_the_geometry() {
        let mut cache = GeometryCache::default();
        for index in 0..GEOMETRY_CACHE_ENTRIES {
            cache.insert(format!("key-{index}"), vec![0; 16]);
        }
        assert_eq!(cache.entries.len(), GEOMETRY_CACHE_ENTRIES);
        cache.insert("key-new".to_owned(), vec![0; 16]);
        assert_eq!(cache.entries.len(), GEOMETRY_CACHE_ENTRIES);
        assert!(!cache.entries.contains_key("key-0"));
        assert!(cache.entries.contains_key("key-new"));
    }

    #[test]
    fn drops_the_answers_that_the_theme_route_does_not_use() {
        let mut cache = ThemeCache::default();
        cache.insert("key".to_owned(), vec![0; 16]);
        assert!(cache.get("key").is_some());
        assert!(cache.get("other").is_none());
        assert_eq!(cache.bytes, 16);
    }
}
