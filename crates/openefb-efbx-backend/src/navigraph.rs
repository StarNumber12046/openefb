//! The connection of Navigraph.
//!
//! Replicates the service of efbX that connects the device of the pilot with
//! Navigraph:
//!
//! - `POST /php/simbriefDeviceAuth.php`
//! - `POST /php/refreshAccessToken.php`
//!
//! The backend replaces the service, so it keeps the connection of the
//! account with the other documents of the account.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{auth, json_response, no_store_json, AppState};

/// Handles `POST /php/simbriefDeviceAuth.php`.
///
/// The request asks for the connection of the device of the pilot.
pub(crate) async fn device_auth(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let token = super::auth::random_token();
    let mut social = state.store().social(&account.user_id);
    if let Some(map) = social.as_object_mut() {
        map.insert(
            "navigraphToken".to_owned(),
            Value::String(token.clone()),
        );
        map.insert("navigraphLinked".to_owned(), Value::Bool(true));
    }
    state.store().set_social(&account.user_id, social);

    json_response(
        StatusCode::OK,
        json!({ "success": true, "token": token }),
    )
}

/// Handles `POST /php/refreshAccessToken.php`.
///
/// The request asks for the renewal of the token of the connection.
pub(crate) async fn refresh_access_token(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let social = state.store().social(&account.user_id);
    let linked = social
        .get("navigraphLinked")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !linked {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "not_linked" }),
        );
    }

    let token = super::auth::random_token();
    let mut social = state.store().social(&account.user_id);
    if let Some(map) = social.as_object_mut() {
        map.insert(
            "navigraphToken".to_owned(),
            Value::String(token.clone()),
        );
    }
    state.store().set_social(&account.user_id, social);

    json_response(StatusCode::OK, json!({ "success": true, "token": token }))
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Not signed in" }),
    )
}
