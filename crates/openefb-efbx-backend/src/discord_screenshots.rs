//! The service that receives the screenshots of Discord.
//!
//! Replicates the service `discord-screenshots.efbx.io`:
//!
//! - `POST /reserve` – reserves the place of a screenshot with the ticket
//!   that the service of the link of Discord gave;
//! - `POST /upload` – sends the picture of the screenshot with the same
//!   ticket.
//!
//! The original answers `204` to the reservation and a document with the
//! field `results` to the delivery. The backend keeps the screenshots below
//! the data root, so that the service keeps working without the service of
//! efbX.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, AppState};

/// The largest size of a screenshot that the service accepts.
const MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;

/// Handles `POST /reserve`.
///
/// The ticket of the screenshot travels in the bearer header. The answer is
/// `204` without a body.
pub(crate) async fn reserve(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let Some(ticket) = super::bearer_token(&headers) else {
        return unauthorized();
    };
    if !state.store().has_ticket(&ticket) {
        return unauthorized();
    }

    // The body of the reservation carries nothing that the backend keeps, but
    // the original reads it, so the backend reads it too.
    if axum::body::to_bytes(request.into_body(), 64 * 1024)
        .await
        .is_err()
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_request" }),
        );
    }

    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

/// Handles `POST /upload`.
///
/// The ticket of the screenshot travels in the bearer header and the picture
/// travels in the body. The answer carries the field `results`.
pub(crate) async fn upload(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let Some(ticket) = super::bearer_token(&headers) else {
        return unauthorized();
    };
    if !state.store().has_ticket(&ticket) {
        return unauthorized();
    }

    let Ok(bytes) = axum::body::to_bytes(request.into_body(), MAX_SCREENSHOT_BYTES).await else {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "success": false, "error": "screenshot_too_large" }),
        );
    };
    if bytes.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "empty_screenshot" }),
        );
    }

    state.store().save_screenshot(&ticket, &bytes);

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "results": [{ "success": true }],
        }),
    )
}

/// The answer of a request that carries no usable ticket.
fn unauthorized() -> Response {
    json_response(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Invalid ticket" }),
    )
}
