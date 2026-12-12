//! The navigation routes of the original connector.
//!
//! The original serves the encrypted PMTiles archives of the installed
//! navigation pack from `/efbx/navdata/<archive>.pmtiles` and reports that
//! the waypoint and navaid search is unavailable.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use tracing::warn;

use super::nav_pack::NAV_ARCHIVES;
use super::AppState;

/// The prefix of the navigation pack route.
const NAV_PREFIX: &str = "/efbx/navdata/";

/// Serves one archive of the installed navigation pack.
///
/// The original only accepts `GET` and `HEAD`, answers `404` when no
/// navigation pack is installed and supports a single `bytes=<start>-<end>`
/// range. Every other range form is rejected with `416`.
pub(crate) async fn nav_asset(State(state): State<AppState>, request: Request) -> Response {
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let path = request.uri().path().to_ascii_lowercase();
    let Some(requested_file) = path.strip_prefix(NAV_PREFIX) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some((name, _)) = NAV_ARCHIVES
        .iter()
        .find(|(_, file_name)| *file_name == requested_file)
    else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let Some(pack) = state.nav_packs.active() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(archive) = pack.archive(name) else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let length = archive.size;
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let (start, end, partial) = match range.as_deref() {
        None => (0, length.saturating_sub(1), false),
        Some("") => (0, length.saturating_sub(1), false),
        Some(value) => match parse_range(value, length) {
            Ok(Some((start, end))) => (start, end, true),
            Ok(None) => (0, length.saturating_sub(1), false),
            Err(()) => return range_not_satisfiable(length),
        },
    };

    let content_length = end.saturating_sub(start).saturating_add(1);
    let mut response = Response::new(Body::empty());
    let headers = response.headers_mut();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    headers.insert(
        "access-control-expose-headers",
        HeaderValue::from_static("Accept-Ranges, Content-Range, Content-Length"),
    );
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&content_length.to_string())
            .expect("a valid navigation content length"),
    );
    if partial {
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{length}"))
                .expect("a valid navigation content range"),
        );
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
    }

    if method == Method::HEAD {
        return response;
    }

    match pack.reader(name, archive, start, end) {
        Ok(reader) => {
            let stream = tokio_util::io::ReaderStream::new(reader);
            *response.body_mut() = Body::from_stream(stream);
            response
        }
        Err(error) => {
            warn!(%error, "failed to open a navigation archive");
            StatusCode::NOT_FOUND.into_response()
        }
    }
}

/// The answer of the original connector for an unusable range.
fn range_not_satisfiable(length: u64) -> Response {
    let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    response.headers_mut().insert(
        header::CONTENT_RANGE,
        HeaderValue::from_str(&format!("bytes */{length}"))
            .expect("a valid navigation content range"),
    );
    response
}

/// Parses the range header of the original connector.
///
/// The original accepts `bytes=<start>-<end>` and `bytes=<start>-` only.
/// Suffix ranges and multi-part ranges are rejected.
fn parse_range(value: &str, length: u64) -> Result<Option<(u64, u64)>, ()> {
    if length == 0 {
        return Err(());
    }

    let lowered = value.to_ascii_lowercase();
    let Some(rest) = lowered.strip_prefix("bytes=") else {
        return Err(());
    };
    let Some((first, second)) = rest.split_once('-') else {
        return Err(());
    };
    if first.is_empty() || !first.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(());
    }
    if !second.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(());
    }

    let start: u64 = first.parse().map_err(|_| ())?;
    let end: u64 = if second.is_empty() {
        length - 1
    } else {
        second.parse().map_err(|_| ())?
    };
    if start >= length || end < start {
        return Err(());
    }

    Ok(Some((start, end.min(length - 1))))
}

/// Reports that the waypoint and navaid search is unavailable.
///
/// The original removed its navigation search when the navigation data moved
/// to the encrypted pack and answers a fixed payload for the route.
pub(crate) async fn navigation_search() -> Response {
    let body = serde_json::json!({
        "ready": false,
        "loading": false,
        "available": false,
        "error": "Waypoint and navaid search is unavailable until a replacement navigation source is installed.",
        "results": []
    })
    .to_string();
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn accepts_the_range_forms_of_the_original() {
        assert_eq!(parse_range("bytes=0-10", 100), Ok(Some((0, 10))));
        assert_eq!(parse_range("bytes=0-", 100), Ok(Some((0, 99))));
        assert_eq!(parse_range("BYTES=90-200", 100), Ok(Some((90, 99))));
    }

    #[test]
    fn rejects_every_other_range_form() {
        assert_eq!(parse_range("bytes=-10", 100), Err(()));
        assert_eq!(parse_range("bytes=0", 100), Err(()));
        assert_eq!(parse_range("bytes=100-", 100), Err(()));
        assert_eq!(parse_range("bytes=20-10", 100), Err(()));
        assert_eq!(parse_range("bytes=0-10,20-30", 100), Err(()));
        assert_eq!(parse_range("items=0-10", 100), Err(()));
    }
}
