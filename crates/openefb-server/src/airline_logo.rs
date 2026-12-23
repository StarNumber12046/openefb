//! The logos of the airlines.
//!
//! `GET /efbx/airlines/logo` publishes the logo of an airline, so that the
//! frontend of efbX may show it next to the flight of the pilot. The original
//! asks the service of efbX for the logo and keeps it in a cache of its own.
//!
//! The original also publishes a second picture of the logo in silver, so that
//! the frontend may show the logo on a dark background. The port draws that
//! picture for the pictures that it may read, and it skips the logos that are
//! written in SVG, because the port has no renderer of SVG.

use std::sync::RwLock;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::Client;
use serde_json::{json, Value};

use super::AppState;

/// The time that the original keeps a logo that it found.
const FOUND_CACHE_DURATION: Duration = Duration::from_secs(24 * 60 * 60);

/// The time that the original keeps the answer that a logo does not exist.
const MISSING_CACHE_DURATION: Duration = Duration::from_secs(15 * 60);

/// The timeout of one request to the service of the logos.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// One logo in the cache of the connector.
struct CacheEntry {
    /// The bytes of the answer of the service.
    bytes: Vec<u8>,
    /// The moment at which the answer expires.
    expires_at: SystemTime,
}

/// The cache of the logos of the airlines.
///
/// The original keeps the cache in a static dictionary.
#[derive(Default)]
pub(crate) struct AirlineLogoCache {
    entries: RwLock<Vec<(String, CacheEntry)>>,
}

impl AirlineLogoCache {
    /// The answer that the cache holds for an airline.
    fn get(&self, icao: &str) -> Option<Vec<u8>> {
        let entries = self.entries.read().ok()?;
        let (_, entry) = entries.iter().find(|(key, _)| key == icao)?;
        if entry.expires_at <= SystemTime::now() {
            return None;
        }
        Some(entry.bytes.clone())
    }

    /// The answer that the cache holds, even when it expired.
    fn stale(&self, icao: &str) -> Option<Vec<u8>> {
        let entries = self.entries.read().ok()?;
        let (_, entry) = entries.iter().find(|(key, _)| key == icao)?;
        Some(entry.bytes.clone())
    }

    /// Keeps the answer of the service for an airline.
    fn put(&self, icao: &str, bytes: Vec<u8>, found: bool) {
        let Ok(mut entries) = self.entries.write() else {
            return;
        };
        let duration = if found {
            FOUND_CACHE_DURATION
        } else {
            MISSING_CACHE_DURATION
        };
        let entry = CacheEntry {
            bytes,
            expires_at: SystemTime::now() + duration,
        };
        entries.retain(|(key, _)| key != icao);
        entries.push((icao.to_owned(), entry));
    }

    /// The number of the answers and of the bytes that the cache holds.
    ///
    /// The original publishes the same numbers in the section of the answers
    /// of the services of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> (usize, u64) {
        let Ok(entries) = self.entries.read() else {
            return (0, 0);
        };
        (
            entries.len(),
            entries
                .iter()
                .map(|(_, entry)| entry.bytes.len() as u64)
                .sum::<u64>(),
        )
    }
}

/// The service of the logos of the airlines.
///
/// The original names the address of the service in its own code, and the
/// port keeps it, so that the port works against the service of efbX. The
/// environment or the caller may replace the address, so that the port may
/// work against another backend later.
pub(crate) struct AirlineLogoService {
    client: Client,
    url: RwLock<String>,
    cache: AirlineLogoCache,
}

impl AirlineLogoService {
    /// Builds the service of the logos.
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(REQUEST_TIMEOUT).build()?;
        Ok(Self {
            client,
            url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::AIRLINE_LOGO_VARIABLE,
                    super::vendor::AIRLINE_LOGO,
                )
                .unwrap_or_default(),
            ),
            cache: AirlineLogoCache::default(),
        })
    }

    /// The address of the service of the logos.
    fn url(&self) -> String {
        self.url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::AIRLINE_LOGO.to_owned())
    }

    /// Selects the address of the service of the logos.
    pub(crate) fn set_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.url.write() {
            *configured = url.unwrap_or_else(|| super::vendor::AIRLINE_LOGO.to_owned());
        }
    }

    /// The cache of the logos.
    pub(crate) fn cache(&self) -> &AirlineLogoCache {
        &self.cache
    }
}

/// Answers `GET /efbx/airlines/logo`.
///
/// The original asks the service of the logos of efbX for the airline of the
/// identifier of the query, keeps the answer in its cache and publishes it.
pub(crate) async fn logo(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/airlines/logo");
    }

    let icao = query_parameter(request.uri().query().unwrap_or_default(), "icao")
        .map(|value| value.trim().to_uppercase())
        .unwrap_or_default();

    if icao.is_empty()
        || icao.len() != 3
        || !icao
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "found": false,
                "error": "invalid_icao",
                "detail": "icao must contain exactly three letters or numbers",
            }),
        );
    }

    let service = &state.airline_logo;
    if let Some(bytes) = service.cache().get(&icao) {
        return logo_response(bytes);
    }

    let url = format!(
        "{}?icao={}",
        service.url(),
        super::escape_data_string(&icao)
    );
    let response = service.client.get(url).send().await;
    let Ok(response) = response else {
        return logo_failure(service, &icao);
    };
    let status = response.status();
    let bytes = response.bytes().await.unwrap_or_default();
    if !status.is_success() {
        tracing::warn!(%status, icao = %icao, "the service of the logos of the airlines refused the request");
        return logo_failure(service, &icao);
    }

    let Ok(mut payload) = serde_json::from_slice::<Value>(&bytes) else {
        tracing::warn!(icao = %icao, "the service of the logos of the airlines answered an invalid document");
        return logo_failure(service, &icao);
    };
    if !payload
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        tracing::warn!(icao = %icao, "the service of the logos of the airlines reported an unsuccessful answer");
        return logo_failure(service, &icao);
    }
    let found = payload
        .get("found")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // The original publishes the bytes of the service when it found no logo
    // and it writes the document again when it drew the logo in silver.
    let bytes = if found {
        add_silver_logo(&mut payload);
        serde_json::to_vec(&payload).unwrap_or_else(|_| bytes.to_vec())
    } else {
        bytes.to_vec()
    };
    service.cache().put(&icao, bytes.clone(), found);
    logo_response(bytes)
}

/// The answer of the service that the original publishes when it fails.
///
/// The original publishes the answer that it kept when the service failed, and
/// it reports the failure of the service when it kept nothing.
fn logo_failure(service: &AirlineLogoService, icao: &str) -> Response {
    if let Some(bytes) = service.cache().stale(icao) {
        return logo_response(bytes);
    }
    json_response(
        StatusCode::BAD_GATEWAY,
        json!({
            "success": false,
            "found": false,
            "icao": icao,
            "error": "airline_logo_service_unavailable",
        }),
    )
}

/// The answer of the route.
///
/// The original publishes the bytes of the service of the logos and never
/// lets the clients keep them.
fn logo_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// Adds the picture of the logo in silver.
///
/// The original draws the logo in a picture of 420 by 104 pixels and replaces
/// the colour of every pixel that is not transparent with a silver gradient
/// that depends on the place of the pixel in the picture.
fn add_silver_logo(payload: &mut Value) {
    let Some(found) = payload.get("found").and_then(Value::as_bool) else {
        return;
    };
    if !found {
        return;
    }
    let mime_type = payload
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let base64 = payload
        .get("base64")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if base64.is_empty() {
        return;
    }
    let Ok(bytes) = BASE64.decode(base64) else {
        return;
    };
    if mime_type == "image/svg+xml" {
        // The original rasterizes the logos of SVG before it draws them in
        // silver. The port has no renderer of SVG, so it publishes the logo
        // without the picture in silver.
        return;
    }
    let Some(silver) = silver_logo(&bytes) else {
        return;
    };
    if let Some(object) = payload.as_object_mut() {
        object.insert(
            "silverBase64".to_owned(),
            Value::String(BASE64.encode(silver)),
        );
        object.insert(
            "silverMimeType".to_owned(),
            Value::String("image/png".to_owned()),
        );
    }
}

/// Draws the logo in silver.
///
/// The picture of the original holds 420 by 104 pixels. The logo keeps its
/// proportions and it lies in the middle of the picture.
fn silver_logo(bytes: &[u8]) -> Option<Vec<u8>> {
    let source = image::load_from_memory(bytes).ok()?.to_rgba8();
    if source.width() == 0 || source.height() == 0 {
        return None;
    }
    let scale = (400.0 / f64::from(source.width()))
        .min(84.0 / f64::from(source.height()))
        .min(f64::MAX);
    let width = ((f64::from(source.width()) * scale).round() as u32).max(1);
    let height = ((f64::from(source.height()) * scale).round() as u32).max(1);
    let offset_x = (420 - width) / 2;
    let offset_y = (104 - height) / 2;

    let mut output = image::RgbaImage::new(420, 104);
    for y in 0..height {
        for x in 0..width {
            let pixel = source.get_pixel(x, y);
            let alpha = pixel.0[3];
            if alpha == 0 {
                continue;
            }
            let position = (f64::from(x + offset_x) + f64::from(y + offset_y))
                / f64::from(420_u32 + 104_u32 - 2);
            let (red, green, blue) = silver_color(position);
            output.put_pixel(
                x + offset_x,
                y + offset_y,
                image::Rgba([red, green, blue, alpha]),
            );
        }
    }

    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(output)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .ok()?;
    Some(bytes)
}

/// The colour of the silver at a place of the picture.
///
/// The original uses six stops of a gradient of the silver.
fn silver_color(position: f64) -> (u8, u8, u8) {
    const STOPS: [(f64, (u8, u8, u8)); 6] = [
        (0.0, (102, 108, 115)),
        (0.23, (201, 205, 209)),
        (0.42, (255, 255, 255)),
        (0.61, (147, 153, 159)),
        (0.79, (231, 234, 237)),
        (1.0, (116, 122, 129)),
    ];
    let mut index = 0;
    while index < STOPS.len() - 2 && position > STOPS[index + 1].0 {
        index += 1;
    }
    let (start_position, start_color) = STOPS[index];
    let (end_position, end_color) = STOPS[index + 1];
    let range = (end_position - start_position).max(1e-6);
    let blend = ((position - start_position) / range).clamp(0.0, 1.0);
    let mix = |start: u8, end: u8| {
        (f64::from(start) + (f64::from(end) - f64::from(start)) * blend).round() as u8
    };
    (
        mix(start_color.0, end_color.0),
        mix(start_color.1, end_color.1),
        mix(start_color.2, end_color.2),
    )
}

/// Reads the value of a parameter of a query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}

/// A JSON response of the route.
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
    use super::silver_color;

    #[test]
    fn paints_the_silver_of_the_original() {
        assert_eq!(silver_color(0.0), (102, 108, 115));
        assert_eq!(silver_color(0.42), (255, 255, 255));
        assert_eq!(silver_color(1.0), (116, 122, 129));
        let middle = silver_color(0.5);
        assert!(middle.0 >= 147, "the silver is bright");
    }
}
