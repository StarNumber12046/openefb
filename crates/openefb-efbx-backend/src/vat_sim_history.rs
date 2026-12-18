//! The history of VATSIM.
//!
//! Replicates the service of efbX that holds the history of VATSIM:
//!
//! - `GET /history/v1/manifest.json`
//! - `GET /history/v1/chunks/<name>`
//!
//! The chunks live below the data root of the backend. A request for a chunk
//! that the backend does not hold answers the failure of the original.

use axum::{
    body::Body,
    extract::{Path, RawQuery, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, AppState};

/// Handles `GET /history/v1/manifest.json`.
pub(crate) async fn manifest(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let _ = &query;
    match state.store().read_asset("history/manifest.json") {
        Some(bytes) => json_bytes_response(bytes),
        None => {
            // The original answers the manifest of a service that holds no
            // history with an empty document.
            json_response(
                StatusCode::OK,
                json!({ "version": 1, "chunks": [] }),
            )
        }
    }
}

/// Handles `GET /history/v1/chunks/<name>`.
pub(crate) async fn chunk(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Response {
    if !is_chunk_name(&name) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid chunk name" }),
        );
    }

    match state.store().read_asset(&format!("history/chunks/{name}")) {
        Some(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = StatusCode::OK;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            response
        }
        None => json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "Chunk not found" }),
        ),
    }
}

/// A document of JSON that the backend reads from its data root.
fn json_bytes_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Whether the name of a chunk is a name that the original accepts.
fn is_chunk_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.')
        && !name.contains("..")
}
