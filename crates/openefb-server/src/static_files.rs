use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, EXPIRES, PRAGMA, RANGE,
    REFERRER_POLICY, SET_COOKIE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::fs::File;
use tokio::io::SeekFrom;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
use tracing::warn;

use super::{
    app_archive::ArchiveLookup, app_catalogue::AppCatalogue, connector_api::ConnectorApiAccess,
    AppState,
};

const ACCEPT_RANGES: HeaderName = HeaderName::from_static("accept-ranges");
const CACHE_MODE: HeaderName = HeaderName::from_static("x-efbx-cache-mode");
const ETAG: HeaderName = HeaderName::from_static("etag");
const IF_NONE_MATCH: HeaderName = HeaderName::from_static("if-none-match");

/// Whether the connector serves the assets of its own frontend with the
/// headers of a cache.
///
/// The original answers every script and stylesheet with `no-store`, so the
/// client app reads them again on every start. The assets of the local
/// frontend only change when the archives of the applications change, and the
/// digest of an archive names that change, so the connector may keep them in
/// the cache of the client app. The environment may turn the caching off, so
/// that the port answers with the headers of the original.
fn asset_caching_enabled() -> bool {
    !matches!(
        std::env::var("OPENEFB_CACHE_ASSETS")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// Whether the request already carries the asset that the etag names.
fn etag_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(value) = headers
        .get(IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    value.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*" || candidate.trim_start_matches("W/") == etag.trim_start_matches("W/")
    })
}

/// The etag of a file of the frontend.
///
/// The etag names the length and the moment of the last change of the file,
/// so a changed file replaces the cache of the client app.
fn file_etag(metadata: &std::fs::Metadata) -> String {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|moment| moment.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("W/\"{}-{modified:x}\"", metadata.len())
}

/// The answer that the asset is already in the cache of the client app.
fn not_modified(etag: &str, request_path: &str, app_asset: bool) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_MODIFIED;
    apply_asset_cache_headers(response.headers_mut(), request_path, app_asset, Some(etag));
    response
}

/// Writes the cache headers of an asset.
///
/// The scripts and the stylesheets of the frontend carry the headers of a
/// cache, because the client app reads them again on every start otherwise.
/// The etag of the answer names the content, so a changed archive or file
/// replaces the cache.
fn apply_asset_cache_headers(
    headers: &mut HeaderMap,
    request_path: &str,
    app_asset: bool,
    etag: Option<&str>,
) {
    if !asset_caching_enabled() {
        apply_cache_headers(headers, cache_policy(request_path, app_asset));
        return;
    }

    match cache_policy(request_path, app_asset) {
        CachePolicy::Dynamic => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            headers.insert(
                CACHE_MODE,
                HeaderValue::from_static("dynamic-asset-cached-24h"),
            );
        }
        policy => apply_cache_headers(headers, policy),
    }

    if let Some(etag) = etag {
        if let Ok(value) = HeaderValue::from_str(etag) {
            headers.insert(ETAG, value);
        }
    }
}

const PLACEHOLDER_HTML: &str = r#"<!doctype html><html><body style="margin:0;background:#12151d;color:#e5fff6;font-family:sans-serif;display:grid;place-items:center;height:100vh"><div>OpenEFB local server is running</div></body></html>"#;

#[derive(Debug, Clone, Copy)]
enum CachePolicy {
    Dynamic,
    Index,
    StaticImage,
    AppAsset,
    Static,
}

#[derive(Debug, Clone, Copy)]
enum ByteRange {
    Full,
    Partial { start: u64, end: u64 },
    Invalid,
}

enum ResolveOutcome {
    File(PathBuf),
    NotFound,
    Unsafe,
}

/// Serves the unchanged frontend tree from disk. Plain ZIP `app.bin` archives
/// and loose local app folders work without a session key; encrypted `app.bin`
/// modules are layered on top once the authenticated session key is available.
pub async fn serve_frontend(State(state): State<AppState>, request: Request) -> Response {
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }

    let Some(frontend_root) = state.frontend_root.as_ref() else {
        if matches!(request.uri().path(), "/" | "/index.html") {
            return placeholder(method);
        }
        return StatusCode::NOT_FOUND.into_response();
    };

    let Some(segments) = request_segments(request.uri().path()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let file_segments = if segments.is_empty() {
        vec!["index.html".to_owned()]
    } else {
        segments
    };

    // The original resolves a request for an application folder to the
    // `index.html` entry of its archive. The shell index itself is always
    // served from disk.
    let is_folder_request =
        file_segments.len() == 1 && !file_segments[0].eq_ignore_ascii_case("index.html");
    let archive_request = if file_segments.len() >= 2 {
        Some((file_segments[0].clone(), file_segments[1..].join("/")))
    } else if is_folder_request {
        Some((file_segments[0].clone(), "index.html".to_owned()))
    } else {
        None
    };

    if let Some((app_name, virtual_path)) = archive_request {
        match state.archives.lookup(&app_name, &virtual_path).await {
            Ok(ArchiveLookup::Found(bytes)) => {
                // The digest of the archive names the content of every entry,
                // so the client app keeps the asset in its cache until the
                // archive changes.
                let etag = state.archives.archive_digest(&app_name);
                return serve_archive_entry(
                    bytes,
                    &virtual_path,
                    &app_name,
                    etag,
                    method,
                    request.headers(),
                    &state.api_access,
                )
                .await;
            }
            Ok(ArchiveLookup::Missing) => {}
            Err(error) => {
                warn!(%error, app = %app_name, "failed to load an application archive");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    }

    let (path, request_path) = match resolve_file(frontend_root, &file_segments).await {
        Ok(ResolveOutcome::File(path)) => (path, file_segments.join("/")),
        Ok(ResolveOutcome::NotFound)
            if is_folder_request && state.app_catalogue.contains_folder(&file_segments[0]) =>
        {
            let index_segments = [file_segments[0].clone(), "index.html".to_owned()];
            match resolve_file(frontend_root, &index_segments).await {
                Ok(ResolveOutcome::File(path)) => (path, index_segments.join("/")),
                Ok(ResolveOutcome::NotFound) => return StatusCode::NOT_FOUND.into_response(),
                Ok(ResolveOutcome::Unsafe) => return StatusCode::BAD_REQUEST.into_response(),
                Err(error) => {
                    warn!(%error, "failed to resolve a frontend asset");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            }
        }
        Ok(ResolveOutcome::NotFound) => {
            // Not on disk: try to fetch the asset from the original efbX
            // backend, decrypt application archives if needed, and cache it
            // locally so the client app can run without a local `efbFiles`
            // tree.
            if let Some(bytes) = state
                .archives
                .fetch_plain_asset(&file_segments.join("/"))
                .await
                .ok()
                .flatten()
            {
                return serve_remote_asset(
                    &bytes,
                    &file_segments.join("/"),
                    method,
                    request.headers(),
                )
                .await;
            }
            return StatusCode::NOT_FOUND.into_response();
        }
        Ok(ResolveOutcome::Unsafe) => return StatusCode::BAD_REQUEST.into_response(),
        Err(error) => {
            warn!(%error, "failed to resolve a frontend asset");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    if content_type(&request_path, false) == "text/html" {
        if let Some(caller) = disk_html_caller(&request_path, &state.app_catalogue) {
            return serve_disk_html(path, method, &state.api_access, &caller).await;
        }
    }

    serve_file(path, &request_path, false, method, request.headers()).await
}

async fn serve_disk_html(
    path: PathBuf,
    method: Method,
    api_access: &ConnectorApiAccess,
    caller: &str,
) -> Response {
    let original = match tokio::fs::read(&path).await {
        Ok(original) => original,
        Err(error) => {
            warn!(%error, path = %path.display(), "failed to read frontend HTML");
            return StatusCode::NOT_FOUND.into_response();
        }
    };
    let html = match api_access.inject_html(&original, caller) {
        Ok(html) => html,
        Err(error) => {
            warn!(%error, "failed to inject the connector API bootstrap");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(html.clone())
    };
    let mut response = Response::new(body);
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&html.len().to_string()).expect("a valid frontend HTML length"),
    );
    prepare_html_headers(response.headers_mut(), api_access);
    response
}

/// Serves an asset that was fetched from the original efbX backend and cached
/// locally. The asset carries cache headers so the client app keeps it in its
/// cache until it changes.
async fn serve_remote_asset(
    bytes: &[u8],
    request_path: &str,
    method: Method,
    _headers: &HeaderMap,
) -> Response {
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes.to_vec())
    };
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static(content_type(request_path, false)),
    );
    response.headers_mut().insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&bytes.len().to_string()).expect("a valid content length"),
    );
    response
        .headers_mut()
        .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    apply_asset_cache_headers(response.headers_mut(), request_path, false, None);
    response
}

async fn serve_file(
    path: PathBuf,
    request_path: &str,
    is_shell_index: bool,
    method: Method,
    headers: &HeaderMap,
) -> Response {
    let mut file = match File::open(&path).await {
        Ok(file) => file,
        Err(error) => {
            warn!(%error, path = %path.display(), "failed to open a frontend asset");
            return StatusCode::NOT_FOUND.into_response();
        }
    };

    let metadata = match file.metadata().await {
        Ok(metadata) => metadata,
        Err(error) => {
            warn!(%error, path = %path.display(), "failed to inspect a frontend asset");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let length = metadata.len();
    let byte_range = parse_byte_range(headers.get(RANGE), length);

    // A document of HTML carries the token of the shell of the request, so
    // only the other assets answer from the cache of the client app.
    let is_html = content_type(request_path, is_shell_index) == "text/html";
    let etag = if is_html || !asset_caching_enabled() {
        None
    } else {
        Some(file_etag(&metadata))
    };
    if let (ByteRange::Full, Some(etag)) = (&byte_range, etag.as_deref()) {
        if etag_matches(headers, etag) {
            return not_modified(etag, request_path, false);
        }
    }

    let (status, start, end, response_length) = match byte_range {
        ByteRange::Full => {
            let length = length.saturating_sub(1);
            (StatusCode::OK, 0, length, metadata.len())
        }
        ByteRange::Partial { start, end } => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end,
            end.saturating_sub(start).saturating_add(1),
        ),
        ByteRange::Invalid => {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            response.headers_mut().insert(
                CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{length}")).unwrap(),
            );
            response
                .headers_mut()
                .insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
            response
                .headers_mut()
                .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            return response;
        }
    };

    if matches!(byte_range, ByteRange::Partial { .. }) && start > 0 {
        if let Err(error) = file.seek(SeekFrom::Start(start)).await {
            warn!(%error, path = %path.display(), "failed to seek to a frontend byte range");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from_stream(ReaderStream::new(file.take(response_length)))
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;

    let response_headers = response.headers_mut();
    response_headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static(content_type(request_path, is_shell_index)),
    );
    response_headers.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&response_length.to_string()).expect("a valid content length"),
    );
    response_headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if matches!(byte_range, ByteRange::Partial { .. }) {
        response_headers.insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{length}"))
                .expect("a valid content range"),
        );
    }
    apply_asset_cache_headers(response_headers, request_path, false, etag.as_deref());

    response
}

async fn serve_archive_entry(
    bytes: Arc<Vec<u8>>,
    request_path: &str,
    app_name: &str,
    etag: Option<String>,
    method: Method,
    headers: &HeaderMap,
    api_access: &ConnectorApiAccess,
) -> Response {
    let is_html = content_type(request_path, false) == "text/html";
    let bytes = if is_html {
        match api_access.inject_html(&bytes, &app_name.to_ascii_lowercase()) {
            Ok(html) => Arc::new(html),
            Err(error) => {
                warn!(%error, app = %app_name, "failed to inject the connector API bootstrap");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        }
    } else {
        bytes
    };
    let length = bytes.len() as u64;
    let byte_range = parse_byte_range(headers.get(RANGE), length);

    // A document of HTML carries the token of the shell of the request, so
    // only the other assets answer from the cache of the client app.
    if let (ByteRange::Full, false, Some(etag)) = (&byte_range, is_html, etag.as_deref()) {
        if asset_caching_enabled() && etag_matches(headers, etag) {
            return not_modified(etag, request_path, true);
        }
    }

    let (status, start, response_length) = match byte_range {
        ByteRange::Full => (StatusCode::OK, 0, length),
        ByteRange::Partial { start, end } => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end.saturating_sub(start).saturating_add(1),
        ),
        ByteRange::Invalid => {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            response.headers_mut().insert(
                CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{length}")).unwrap(),
            );
            response
                .headers_mut()
                .insert(CONTENT_LENGTH, HeaderValue::from_static("0"));
            response
                .headers_mut()
                .insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            return response;
        }
    };

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let start = usize::try_from(start).expect("a valid archive range start");
        let end = start
            .checked_add(usize::try_from(response_length).expect("a valid archive range length"))
            .expect("a valid archive range end");
        Body::from(bytes[start..end].to_vec())
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;

    let response_headers = response.headers_mut();
    let mut content_type = content_type(request_path, false);
    if content_type == "text/html" {
        content_type = "text/html; charset=utf-8";
    }
    response_headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    response_headers.insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&response_length.to_string()).expect("a valid content length"),
    );
    response_headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let ByteRange::Partial { start, end } = byte_range {
        response_headers.insert(
            CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{length}"))
                .expect("a valid content range"),
        );
    }
    apply_asset_cache_headers(response_headers, request_path, true, etag.as_deref());
    if is_html {
        prepare_html_headers(response_headers, api_access);
    }

    response
}

async fn resolve_file(
    frontend_root: &std::path::Path,
    segments: &[String],
) -> Result<ResolveOutcome, std::io::Error> {
    let root = match tokio::fs::canonicalize(frontend_root).await {
        Ok(root) => root,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ResolveOutcome::NotFound),
        Err(error) => return Err(error),
    };

    let mut candidate = root.clone();
    for segment in segments {
        candidate.push(segment);
    }

    let candidate = match tokio::fs::canonicalize(&candidate).await {
        Ok(candidate) => candidate,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ResolveOutcome::NotFound),
        Err(error) => return Err(error),
    };

    if !candidate.starts_with(&root) {
        return Ok(ResolveOutcome::Unsafe);
    }

    let metadata = match tokio::fs::metadata(&candidate).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(ResolveOutcome::NotFound),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Ok(ResolveOutcome::NotFound);
    }

    Ok(ResolveOutcome::File(candidate))
}

fn disk_html_caller(request_path: &str, catalogue: &AppCatalogue) -> Option<String> {
    let clean_path = request_path.trim_start_matches('/').replace('\\', "/");
    if clean_path.eq_ignore_ascii_case("index.html") {
        return Some("shell".to_owned());
    }

    let folder = clean_path.split('/').next()?;
    if folder.is_empty() || !catalogue.contains_folder(folder) {
        return None;
    }
    Some(folder.to_ascii_lowercase())
}

fn request_segments(path: &str) -> Option<Vec<String>> {
    let decoded = percent_decode(path)?;
    if decoded.contains('\0') {
        return None;
    }

    let mut segments = Vec::new();
    for segment in decoded.replace('\\', "/").split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." || segment.contains(':') {
            return None;
        }
        segments.push(segment.to_owned());
    }
    Some(segments)
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }

    String::from_utf8(decoded).ok()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn parse_byte_range(header: Option<&HeaderValue>, length: u64) -> ByteRange {
    let Some(header) = header else {
        return ByteRange::Full;
    };
    let Ok(header) = header.to_str() else {
        return ByteRange::Invalid;
    };
    if header.trim().is_empty() {
        return ByteRange::Full;
    }
    if length == 0 {
        return ByteRange::Invalid;
    }
    if !header.to_ascii_lowercase().starts_with("bytes=") {
        return ByteRange::Invalid;
    }

    let value = header[6..].trim();
    if value.is_empty() || value.contains(',') {
        return ByteRange::Invalid;
    }
    let Some(dash) = value.find('-') else {
        return ByteRange::Invalid;
    };

    let start_text = value[..dash].trim();
    let end_text = value[dash + 1..].trim();
    if start_text.is_empty() {
        let Ok(suffix_length) = end_text.parse::<u64>() else {
            return ByteRange::Invalid;
        };
        if suffix_length == 0 {
            return ByteRange::Invalid;
        }
        let suffix_length = suffix_length.min(length);
        return ByteRange::Partial {
            start: length - suffix_length,
            end: length - 1,
        };
    }

    let Ok(start) = start_text.parse::<u64>() else {
        return ByteRange::Invalid;
    };
    if start >= length {
        return ByteRange::Invalid;
    }

    let end = if end_text.is_empty() {
        length - 1
    } else {
        let Ok(end) = end_text.parse::<u64>() else {
            return ByteRange::Invalid;
        };
        if end < start {
            return ByteRange::Invalid;
        }
        end.min(length - 1)
    };

    ByteRange::Partial { start, end }
}

fn cache_policy(request_path: &str, app_asset: bool) -> CachePolicy {
    let clean_path = request_path
        .split(['?', '#'])
        .next()
        .unwrap_or(request_path)
        .trim_start_matches('/')
        .to_ascii_lowercase();

    if clean_path.ends_with(".js") || clean_path.ends_with(".css") || clean_path.ends_with(".json")
    {
        CachePolicy::Dynamic
    } else if clean_path.ends_with("index.html") {
        CachePolicy::Index
    } else if clean_path.starts_with("img/") {
        CachePolicy::StaticImage
    } else if app_asset {
        CachePolicy::AppAsset
    } else {
        CachePolicy::Static
    }
}

fn apply_cache_headers(headers: &mut HeaderMap, policy: CachePolicy) {
    match policy {
        CachePolicy::Dynamic => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
            );
            headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
            headers.insert(EXPIRES, HeaderValue::from_static("0"));
            headers.insert(
                CACHE_MODE,
                HeaderValue::from_static("dynamic-asset-no-cache"),
            );
        }
        CachePolicy::Index => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("no-cache, must-revalidate"),
            );
            headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
            headers.insert(EXPIRES, HeaderValue::from_static("0"));
            headers.insert(CACHE_MODE, HeaderValue::from_static("index-revalidate"));
        }
        CachePolicy::StaticImage => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            headers.insert(CACHE_MODE, HeaderValue::from_static("static-image-24h"));
        }
        CachePolicy::AppAsset => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            headers.insert(CACHE_MODE, HeaderValue::from_static("app-asset-24h"));
        }
        CachePolicy::Static => {
            headers.insert(
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600"),
            );
            headers.insert(CACHE_MODE, HeaderValue::from_static("static-1h"));
        }
    }
}

fn prepare_html_headers(headers: &mut HeaderMap, api_access: &ConnectorApiAccess) {
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(EXPIRES, HeaderValue::from_static("0"));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    let cookie = format!(
        "EFBX-Resources={}; Path=/; HttpOnly; SameSite=Strict",
        api_access.resource_token()
    );
    headers.append(
        SET_COOKIE,
        HeaderValue::from_str(&cookie).expect("a valid resources cookie"),
    );
}

fn content_type(request_path: &str, is_shell_index: bool) -> &'static str {
    let extension = std::path::Path::new(request_path)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    match extension.as_str() {
        "html" if is_shell_index => "text/html; charset=utf-8",
        "html" => "text/html",
        "css" => "text/css",
        "js" => "application/javascript",
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "txt" => "text/plain",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn placeholder(method: Method) -> Response {
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(PLACEHOLDER_HTML)
    };
    let mut response = Response::new(body);
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        CONTENT_LENGTH,
        HeaderValue::from_str(&PLACEHOLDER_HTML.len().to_string())
            .expect("a valid placeholder content length"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{parse_byte_range, request_segments};
    use axum::http::HeaderValue;

    #[test]
    fn rejects_parent_and_absolute_path_segments() {
        assert!(request_segments("/../secret.txt").is_none());
        assert!(request_segments("/%2e%2e/secret.txt").is_none());
        assert!(request_segments("/%2e%2e%2fsecret.txt").is_none());
        assert!(request_segments("/C:/Windows/win.ini").is_none());
        assert!(request_segments("/safe/path.txt").is_some());
    }

    #[test]
    fn resolves_single_byte_ranges_like_the_original_connector() {
        assert!(matches!(parse_byte_range(None, 10), super::ByteRange::Full));
        assert!(matches!(
            parse_byte_range(Some(&HeaderValue::from_static("bytes=2-5")), 10),
            super::ByteRange::Partial { start: 2, end: 5 }
        ));
        assert!(matches!(
            parse_byte_range(Some(&HeaderValue::from_static("bytes=-3")), 10),
            super::ByteRange::Partial { start: 7, end: 9 }
        ));
        assert!(matches!(
            parse_byte_range(Some(&HeaderValue::from_static("bytes=0-1,3-4")), 10),
            super::ByteRange::Invalid
        ));
        assert!(matches!(
            parse_byte_range(Some(&HeaderValue::from_static("bytes=10-")), 10),
            super::ByteRange::Invalid
        ));
    }
}
