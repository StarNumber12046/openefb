//! The trial navigation data of Lido.
//!
//! The original connector answers every route of the trial navigation data of
//! Lido with the status 410, because the trial data of Lido was removed. The
//! port answers the same, so that the frontend of efbX shows the message that
//! the original shows.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`, at the lines 47340-47363.

use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;

use super::AppState;

/// The error that the original answers for every route of the trial data.
const REMOVED: &str = "Trial navigation data has been removed.";

/// Answers `GET /efbx/lido/waypoints`.
///
/// The original removed the trial navigation data of Lido.
pub(crate) async fn waypoints(State(_state): State<AppState>, method: Method) -> Response {
    removed(method)
}

/// Answers `GET /efbx/lido/waypoints/status`.
///
/// The original removed the trial navigation data of Lido.
pub(crate) async fn waypoints_status(State(_state): State<AppState>, method: Method) -> Response {
    removed(method)
}

/// Answers `GET /efbx/lido/navaids`.
///
/// The original removed the trial navigation data of Lido.
pub(crate) async fn navaids(State(_state): State<AppState>, method: Method) -> Response {
    removed(method)
}

/// Answers `GET /efbx/lido/navaids/status`.
///
/// The original removed the trial navigation data of Lido.
pub(crate) async fn navaids_status(State(_state): State<AppState>, method: Method) -> Response {
    removed(method)
}

/// The answer of the original for every route of the trial data.
fn removed(method: Method) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return super::frontend_api::unknown_post_endpoint("/efbx/lido");
    }
    let body = serde_json::json!({ "error": REMOVED });
    let mut response = Response::new(axum::body::Body::from(body.to_string()));
    *response.status_mut() = StatusCode::GONE;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}
