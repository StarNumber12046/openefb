//! The archives of the map of efbX.
//!
//! Replicates the services that hold the archives of the map and the tiles of
//! the rain:
//!
//! - `GET /pmtiles3/<archive>.pmtiles`
//! - `GET /airspaces/<file>.pmtiles`
//! - `GET /weather/tile.php?z=<zoom>&x=<column>&y=<line>`
//!
//! The archives live below the data root of the backend. A request for an
//! archive that the backend does not hold answers the failure of the original.

use axum::{
    body::Body,
    extract::{Path, RawQuery, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// Handles `GET /pmtiles3/<archive>`.
///
/// The original accepts the folders `pmtiles3` and `airspaces`, and a file
/// whose name begins with a letter, a digit or an underline.
pub(crate) async fn tile_archive(
    State(state): State<Arc<AppState>>,
    Path(archive): Path<String>,
) -> Response {
    if !is_tile_archive_path(&archive) {
        return invalid_archive();
    }
    match state.store().read_asset(&format!("pmtiles3/{archive}")) {
        Some(bytes) => archive_response(bytes, "application/vnd.pmtiles"),
        None => unavailable(),
    }
}

/// Handles `GET /airspaces/<file>`.
///
/// The original answers the archives of the airspaces with the cycle of the
/// AIRAC and the time of the answer in the query.
pub(crate) async fn airspace_archive(
    State(state): State<Arc<AppState>>,
    Path(file): Path<String>,
    RawQuery(query): RawQuery,
) -> Response {
    if !is_tile_archive_path(&file) {
        return invalid_archive();
    }
    let _ = &query;
    match state.store().read_asset(&format!("airspaces/{file}")) {
        Some(bytes) => archive_response(bytes, "application/vnd.pmtiles"),
        None => unavailable(),
    }
}

/// Handles `GET /weather/tile.php`.
///
/// The request names the tile of the rain.
pub(crate) async fn weather_tile(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let zoom = query_value(query.as_deref(), "z").unwrap_or_default();
    let column = query_value(query.as_deref(), "x").unwrap_or_default();
    let line = query_value(query.as_deref(), "y").unwrap_or_default();
    if zoom.is_empty() || column.is_empty() || line.is_empty() {
        return invalid_archive();
    }

    match state
        .store()
        .read_asset(&format!("weather/{zoom}/{column}/{line}.png"))
    {
        Some(bytes) => archive_response(bytes, "image/png"),
        None => unavailable(),
    }
}

/// Whether the name of an archive is a name that the original accepts.
fn is_tile_archive_path(relative: &str) -> bool {
    if relative.contains("..") || relative.contains('/') {
        return false;
    }
    let Some(stem) = relative.strip_suffix(".pmtiles") else {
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

/// An archive of the map.
fn archive_response(bytes: Vec<u8>, content_type: &str) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    if let Ok(value) = HeaderValue::from_str(content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    response
}

/// The answer of a request for an archive that the backend refuses.
fn invalid_archive() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "error": "Invalid tile archive path" }),
    )
}

/// The answer of a request for an archive that the backend does not hold.
fn unavailable() -> Response {
    let mut response = json_response(
        StatusCode::BAD_GATEWAY,
        json!({ "error": "Tile server unavailable" }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::is_tile_archive_path;

    #[test]
    fn accepts_the_archives_that_the_original_accepts() {
        assert!(is_tile_archive_path("airport.pmtiles"));
        assert!(is_tile_archive_path("my archive.pmtiles"));
        assert!(!is_tile_archive_path("airport.pmtiles.txt"));
        assert!(!is_tile_archive_path("../secret.pmtiles"));
        assert!(!is_tile_archive_path(".hidden.pmtiles"));
        assert!(!is_tile_archive_path("pmtiles3/airport.pmtiles"));
    }
}
