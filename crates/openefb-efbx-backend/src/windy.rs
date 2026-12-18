//! The map of the wind of efbX.
//!
//! Replicates the service that gives the ticket of the map of the wind:
//!
//! - `POST /windy/embed-ticket.php`
//!
//! The original lends the ticket to a frame of the frontend and it answers a
//! redirection to the map of the wind. The ticket travels in the bearer
//! header and the body of the request is empty.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// Handles `POST /windy/embed-ticket.php`.
///
/// The answer carries the ticket of the map of the wind and the address of
/// the map.
pub(crate) async fn embed_ticket(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let Some(token) = super::bearer_token(&headers) else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };
    if state.store().account(&token).is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    }

    // The original sends an empty body, but it reads the body of the request
    // before it answers, so the backend reads it too.
    if axum::body::to_bytes(request.into_body(), 64 * 1024)
        .await
        .is_err()
    {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_request" }),
        );
    }

    let origin = query_value(query.as_deref(), "origin").unwrap_or_default();
    let ticket = super::auth::random_token();
    let application = state
        .store()
        .read_asset("windy/application-url")
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .unwrap_or_else(|| "https://windy.efbx.io/".to_owned());

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "ticket": ticket,
            "origin": origin,
            "application": application,
        }),
    )
}
