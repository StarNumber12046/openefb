//! The pictures of the pilot and of the aircraft.
//!
//! The original connector lets the pilot choose a picture for the background
//! of the application, and it shows the picture of the aircraft of the flight
//! of the pilot.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the picture of the
//! background at the line 28824 and the picture of the aircraft at the line
//! 8312.

use std::sync::RwLock;
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::Client;
use serde_json::Value;

use super::AppState;

/// The largest picture of the background.
const MAX_BACKGROUND_BYTES: usize = 12_582_912;

/// The timeout of one request to the service of the pictures.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// The time that the original keeps a picture that it found.
const FOUND_CACHE_DURATION: Duration = Duration::from_secs(24 * 60 * 60);

/// The time that the original keeps the answer that a picture does not exist.
const MISSING_CACHE_DURATION: Duration = Duration::from_secs(15 * 60);

/// The greatest number of pictures that the cache of the original keeps.
const MAX_CACHE_ENTRIES: usize = 256;

/// One picture in the cache of the connector.
struct CacheEntry {
    /// The bytes of the answer.
    bytes: Vec<u8>,
    /// The moment at which the answer expires.
    expires_at: SystemTime,
}

/// The service of the pictures of the aircraft.
///
/// The original keeps the pictures of the aircraft in a cache of its own and
/// asks the service of efbX for a picture that the cache does not hold.
pub(crate) struct AircraftImageService {
    client: Client,
    url: RwLock<Option<String>>,
    cache: RwLock<Vec<(String, CacheEntry)>>,
}

impl AircraftImageService {
    /// Builds the service of the pictures.
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(REQUEST_TIMEOUT).build()?;
        Ok(Self {
            client,
            url: RwLock::new(super::vendor::service_address(
                super::vendor::AIRCRAFT_IMAGE_VARIABLE,
                super::vendor::AIRCRAFT_IMAGE,
            )),
            cache: RwLock::new(Vec::new()),
        })
    }

    /// Selects the address of the service of the pictures.
    pub(crate) fn set_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.url.write() {
            *configured = url;
        }
    }

    /// The answer that the cache holds for an aircraft.
    fn cached(&self, registration: &str) -> Option<Vec<u8>> {
        let entries = self.cache.read().ok()?;
        let (_, entry) = entries.iter().find(|(key, _)| key == registration)?;
        if entry.expires_at <= SystemTime::now() {
            return None;
        }
        Some(entry.bytes.clone())
    }

    /// The answer that the cache holds for an aircraft, even when it expired.
    fn stale(&self, registration: &str) -> Option<Vec<u8>> {
        let entries = self.cache.read().ok()?;
        let (_, entry) = entries.iter().find(|(key, _)| key == registration)?;
        Some(entry.bytes.clone())
    }

    /// Keeps the answer of the service for an aircraft.
    fn remember(&self, registration: &str, bytes: Vec<u8>, found: bool) {
        let Ok(mut entries) = self.cache.write() else {
            return;
        };
        let now = SystemTime::now();
        entries.retain(|(_, entry)| entry.expires_at > now);
        while entries.len() >= MAX_CACHE_ENTRIES {
            entries.remove(0);
        }
        entries.retain(|(key, _)| key != registration);
        let duration = if found {
            FOUND_CACHE_DURATION
        } else {
            MISSING_CACHE_DURATION
        };
        entries.push((
            registration.to_owned(),
            CacheEntry {
                bytes,
                expires_at: now + duration,
            },
        ));
    }

    /// The number of the answers and of the bytes that the cache holds.
    ///
    /// The original publishes the same numbers in the section of the answers
    /// of the services of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> (usize, u64) {
        let Ok(entries) = self.cache.read() else {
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

/// Answers `POST /efbx/image/upload`.
///
/// The original keeps the picture of the background in the file `img/bg.json`
/// of the data of the account.
pub(crate) async fn upload(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/image/upload");
    }

    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let file_name = request
        .headers()
        .get("x-file-name")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("background")
        .to_owned();

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BACKGROUND_BYTES + 1).await {
        Ok(bytes) => bytes,
        Err(_) => return upload_error(StatusCode::BAD_REQUEST, "image_too_large"),
    };
    if bytes.len() > MAX_BACKGROUND_BYTES {
        return upload_error(StatusCode::BAD_REQUEST, "image_too_large");
    }

    let uploaded = if content_type
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        match extract_multipart_file(&bytes, &content_type) {
            Ok(uploaded) => uploaded,
            Err(reason) => return upload_error(StatusCode::BAD_REQUEST, reason),
        }
    } else if content_type.to_ascii_lowercase().starts_with("image/") {
        UploadedFile {
            file_name,
            bytes: bytes.to_vec(),
        }
    } else {
        return upload_error(StatusCode::BAD_REQUEST, "unsupported_upload_content_type");
    };

    if uploaded.bytes.is_empty() {
        return upload_error(StatusCode::BAD_REQUEST, "missing_image_data");
    }
    let mime_type = detect_image_mime_type(&uploaded.bytes);
    if mime_type.is_empty() {
        return upload_error(StatusCode::BAD_REQUEST, "unsupported_image_type");
    }

    let Some(root) = state.app_data.root() else {
        return upload_error(StatusCode::INTERNAL_SERVER_ERROR, "image_upload_failed");
    };
    let folder = root.join("img");
    let path = folder.join("bg.json");
    if let Err(error) = std::fs::create_dir_all(&folder) {
        tracing::warn!(%error, "the folder of the background could not be created");
        return upload_error(StatusCode::INTERNAL_SERVER_ERROR, "image_upload_failed");
    }

    let base64 = BASE64.encode(&uploaded.bytes);
    let file_name = file_name_of(&uploaded.file_name);
    let payload = serde_json::json!({
        "success": true,
        "backgroundImg": "custom",
        "fileName": file_name,
        "mimeType": mime_type,
        "sizeBytes": uploaded.bytes.len(),
        "base64": base64,
        "dataUrl": format!("data:{mime_type};base64,{base64}"),
        "savedAtUtc": crate::utc::format_utc(Some(SystemTime::now())).unwrap_or_default(),
    });
    let text = match serde_json::to_string_pretty(&payload) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(%error, "the background could not be written");
            return upload_error(StatusCode::INTERNAL_SERVER_ERROR, "image_upload_failed");
        }
    };
    if let Err(error) = std::fs::write(&path, text.as_bytes()) {
        tracing::warn!(%error, "the background could not be written");
        return upload_error(StatusCode::INTERNAL_SERVER_ERROR, "image_upload_failed");
    }

    json_response(
        StatusCode::OK,
        serde_json::json!({
            "success": true,
            "backgroundImg": "custom",
            "savedPath": path.to_string_lossy(),
            "fileName": file_name,
            "mimeType": mime_type,
            "sizeBytes": uploaded.bytes.len(),
        }),
    )
}

/// Answers `GET /efbx/aircraft/image`.
///
/// The original asks the service of efbX for the picture of the aircraft and
/// keeps the answer in a cache of its own.
pub(crate) async fn aircraft_image(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/aircraft/image");
    }

    let raw = query_parameter(request.uri().query().unwrap_or_default(), "registration")
        .unwrap_or_default();
    let registration: String = raw
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '_' && *character != '-')
        .collect();
    if registration.is_empty()
        || registration.len() > 12
        || !registration
            .chars()
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "source": "efbx",
                "error": "invalid_registration",
                "detail": "registration must contain between 1 and 12 letters or numbers",
            }),
        );
    }

    let service = &state.aircraft_images;
    if let Some(bytes) = service.cached(&registration) {
        return image_response(bytes);
    }

    let Some(url) = service
        .url
        .read()
        .ok()
        .and_then(|url| url.clone())
        .filter(|url| !url.trim().is_empty())
    else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({
                "success": false,
                "source": "efbx",
                "regNo": registration,
                "error": "aircraft_image_service_unavailable",
            }),
        );
    };

    let response = service
        .client
        .post(url)
        .form(&[("dataReg", registration.as_str())])
        .send()
        .await;
    let Ok(response) = response else {
        if let Some(bytes) = service.stale(&registration) {
            return image_response(bytes);
        }
        return json_response(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({
                "success": false,
                "source": "efbx",
                "regNo": registration,
                "error": "aircraft_image_service_unavailable",
            }),
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        if let Some(bytes) = service.stale(&registration) {
            return image_response(bytes);
        }
        return json_response(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({
                "success": false,
                "source": "efbx",
                "regNo": registration,
                "error": "aircraft_image_service_unavailable",
            }),
        );
    }
    let Ok(upstream) = serde_json::from_str::<Value>(&body) else {
        if let Some(bytes) = service.stale(&registration) {
            return image_response(bytes);
        }
        return json_response(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({
                "success": false,
                "source": "efbx",
                "regNo": registration,
                "error": "aircraft_image_service_unavailable",
            }),
        );
    };

    let payload = if upstream.get("success").and_then(Value::as_bool) == Some(true) {
        let image = upstream
            .get("image_src")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                upstream
                    .get("thumbnail_large")
                    .and_then(|thumbnail| thumbnail.get("src"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_default();
        if !is_allowed_image_url(image) {
            if let Some(bytes) = service.stale(&registration) {
                return image_response(bytes);
            }
            return json_response(
                StatusCode::BAD_GATEWAY,
                serde_json::json!({
                    "success": false,
                    "source": "efbx",
                    "regNo": registration,
                    "error": "aircraft_image_service_unavailable",
                }),
            );
        }
        let photographer = upstream
            .get("photographer")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let photographer: String = photographer.chars().take(200).collect();
        serde_json::json!({
            "success": true,
            "source": "planespotters",
            "regNo": registration,
            "thumbnail_large": { "src": image },
            "image_src": image,
            "photographer": photographer,
        })
    } else {
        let reason = upstream
            .get("error")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("No aircraft image was found.")
            .to_owned();
        let reason: String = reason.chars().take(300).collect();
        serde_json::json!({
            "success": false,
            "source": "planespotters",
            "regNo": registration,
            "error": reason,
        })
    };
    let found = upstream.get("success").and_then(Value::as_bool) == Some(true);
    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    service.remember(&registration, bytes.clone(), found);
    image_response(bytes)
}

/// A picture that the pilot chose.
struct UploadedFile {
    /// The name of the file.
    file_name: String,
    /// The bytes of the file.
    bytes: Vec<u8>,
}

/// Reads the first file of a body of a form with many parts.
///
/// The original reads the first part of the form that holds a file.
fn extract_multipart_file(bytes: &[u8], content_type: &str) -> Result<UploadedFile, &'static str> {
    let boundary = content_type
        .split(';')
        .filter_map(|part| part.trim().strip_prefix("boundary="))
        .map(|value| value.trim_matches('"').to_owned())
        .find(|value| !value.is_empty())
        .ok_or("missing_multipart_boundary")?;
    let separator = format!("--{boundary}");
    let separator = separator.as_bytes();
    let header_end = b"\r\n\r\n";
    let next_boundary = format!("\r\n--{boundary}");

    let mut position = 0_usize;
    while let Some(start) = find_bytes(bytes, separator, position) {
        let part_start = start + separator.len();
        if bytes.get(part_start) == Some(&b'-') && bytes.get(part_start + 1) == Some(&b'-') {
            break;
        }
        let part_start = match bytes.get(part_start..part_start + 2) {
            Some([13, 10]) => part_start + 2,
            _ => part_start,
        };
        let Some(headers_end) = find_bytes(bytes, header_end, part_start) else {
            break;
        };
        let headers = String::from_utf8_lossy(&bytes[part_start..headers_end]).into_owned();
        let content_start = headers_end + header_end.len();
        let content_end =
            find_bytes(bytes, next_boundary.as_bytes(), content_start).unwrap_or(bytes.len());
        if content_end > content_start && is_file_part(&headers) {
            return Ok(UploadedFile {
                file_name: file_name_of_headers(&headers),
                bytes: bytes[content_start..content_end].to_vec(),
            });
        }
        position = content_end + next_boundary.len();
    }
    Err("missing_image_file")
}

/// Whether the headers of a part of a form hold a file.
fn is_file_part(headers: &str) -> bool {
    headers.lines().any(|line| {
        line.to_ascii_lowercase()
            .starts_with("content-disposition:")
    }) && headers.to_ascii_lowercase().contains("filename=")
}

/// The name of the file of a part of a form.
fn file_name_of_headers(headers: &str) -> String {
    for line in headers.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("filename=") {
            continue;
        }
        let Some(start) = line.find("filename=") else {
            continue;
        };
        let value = line[start + "filename=".len()..].trim();
        let value = value.trim_matches('"');
        return file_name_of(value);
    }
    String::new()
}

/// The name of a file, without the folders that it may name.
fn file_name_of(name: &str) -> String {
    let name = name.trim();
    let name = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_owned();
    name
}

/// Finds a piece of bytes in another piece of bytes.
fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| position + from)
}

/// The kind of a picture, as the original reads it from the first bytes.
fn detect_image_mime_type(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 216 && bytes[2] == 0xFF {
        return "image/jpeg";
    }
    if bytes.len() >= 8
        && bytes[0] == 137
        && bytes[1] == 80
        && bytes[2] == 78
        && bytes[3] == 71
        && bytes[4] == 13
        && bytes[5] == 10
        && bytes[6] == 26
        && bytes[7] == 10
    {
        return "image/png";
    }
    if bytes.len() >= 12
        && bytes[0] == 82
        && bytes[1] == 73
        && bytes[2] == 70
        && bytes[3] == 70
        && bytes[8] == 87
        && bytes[9] == 69
        && bytes[10] == 66
        && bytes[11] == 80
    {
        return "image/webp";
    }
    if bytes.len() >= 6
        && bytes[0] == 71
        && bytes[1] == 73
        && bytes[2] == 70
        && bytes[3] == 56
        && (bytes[4] == 55 || bytes[4] == 57)
        && bytes[5] == 97
    {
        return "image/gif";
    }
    ""
}

/// Whether the original accepts the address of the picture of an aircraft.
fn is_allowed_image_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    let host = match url.host_str() {
        Some(host) => host.to_ascii_lowercase(),
        None => return false,
    };
    host == "planespotters.net"
        || host.ends_with(".planespotters.net")
        || host == "plnspttrs.net"
        || host.ends_with(".plnspttrs.net")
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

/// The answer of the original for a picture that it cannot keep.
fn upload_error(status: StatusCode, reason: &str) -> Response {
    json_response(
        status,
        serde_json::json!({
            "success": false,
            "error": reason,
        }),
    )
}

/// The answer of the original for the picture of an aircraft.
fn image_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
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

/// A JSON response of the routes.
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
