//! The repository of the packages of the applications.
//!
//! Replicates the service that holds the packages of the applications:
//!
//! - `GET /download.php?file=<application>&stream=<stream>`
//!
//! The packages live below the data root of the backend. A request for a
//! package that the backend does not hold answers the failure of the
//! original.

use axum::{
    body::Body,
    extract::{Path, RawQuery, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// Handles `GET /download.php`.
///
/// The request names the application and the stream of the repository.
pub(crate) async fn download(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let file = query_value(query.as_deref(), "file")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let stream = query_value(query.as_deref(), "stream")
        .map(|value| value.trim().to_owned())
        .unwrap_or_else(|| "public".to_owned());

    if file.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Missing file" }),
        );
    }

    // The original accepts the name of the package with or without the
    // extension.
    let name = if file.ends_with(".zip") {
        file.clone()
    } else {
        format!("{file}.zip")
    };
    if !is_package_name(&name) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid package" }),
        );
    }

    let Some(bytes) = state
        .store()
        .read_asset(&format!("repository/{stream}/{name}"))
    else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "Package not found" }),
        );
    };

    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    response
}

/// Handles `GET /update/<file>`.
///
/// The launcher of efbX downloads the installer of the update from the
/// address that the check of the version publishes. The installer lives below
/// the folder `update` of the data root of the backend.
pub(crate) async fn updater(
    State(state): State<Arc<AppState>>,
    Path(file): Path<String>,
) -> Response {
    if !is_package_name(&file) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "Invalid installer" }),
        );
    }

    let Some(bytes) = state.store().read_asset(&format!("update/{file}")) else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "Installer not found" }),
        );
    };

    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.microsoft.portable-executable"),
    );
    response
}

/// Whether the name of a package is a name that the original accepts.
fn is_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.')
        && !name.contains("..")
}
