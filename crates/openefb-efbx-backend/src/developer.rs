//! The developer routes of the efbx.io backend API.
//!
//! Replicates the services that hold the key of the developer and the pages
//! of the data of the developers:
//!
//! - `GET /developer/keys.php`
//! - `POST /developer/keys.php`
//! - `DELETE /developer/keys.php`
//! - `POST /developer/admin-approval.php`
//! - `GET /data/index.php`
//! - `GET /data/users.php`
//!
//! The pages of the data of the developers are documents of HTML in the
//! original. The backend answers a document of HTML that carries the same
//! information, so that the application of the data of the developers keeps
//! working.

use axum::{
    body::Body,
    extract::{RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{auth, bearer_token, json_response, no_store_json, AppState};

/// Handles `GET /developer/keys.php`.
///
/// The answer carries the key of the developer of the account.
pub(crate) async fn keys(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    let key = state
        .store()
        .developer_key(&account.user_id)
        .unwrap_or_default();
    json_response(
        StatusCode::OK,
        json!({ "success": true, "key": key, "keys": [key] }),
    )
}

/// Handles `POST /developer/keys.php`.
///
/// The request carries the new key of the developer.
pub(crate) async fn set_key(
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

    let key = body
        .get("key")
        .or_else(|| body.get("developerKey"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if key.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_key" }),
        );
    }

    state
        .store()
        .set_developer_key(&account.user_id, key.clone());
    json_response(StatusCode::OK, json!({ "success": true, "key": key }))
}

/// Handles `DELETE /developer/keys.php`.
///
/// The request removes the key of the developer of the account.
pub(crate) async fn delete_key(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    state
        .store()
        .set_developer_key(&account.user_id, String::new());
    json_response(StatusCode::OK, json!({ "success": true }))
}

/// Handles `POST /developer/admin-approval.php`.
///
/// The request carries the approval of a developer.
pub(crate) async fn admin_approval(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if state.store().account(&token_of(&headers)).is_none() {
        return unauthorized();
    }

    let user = body
        .get("userID")
        .or_else(|| body.get("userId"))
        .map(super::integer_text)
        .unwrap_or_default();
    if user.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_user" }),
        );
    }

    json_response(StatusCode::OK, json!({ "success": true, "userID": user }))
}

/// Handles `GET /data/index.php`.
///
/// The page of the streams of the data of the developers.
pub(crate) async fn data_index(
    State(_state): State<Arc<AppState>>,
    _headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let streams = json!({
        "streams": [
            { "id": "public", "name": "Public" },
            { "id": "beta", "name": "Beta" },
            { "id": "alpha", "name": "Alpha" },
            { "id": "dev", "name": "Development" }
        ]
    });

    html_document(&streams.to_string())
}

/// Handles `GET /data/users.php`.
///
/// The page of the users of the data of the developers.
pub(crate) async fn data_users(
    State(_state): State<Arc<AppState>>,
    _headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let users = json!({ "users": [] });
    html_document(&users.to_string())
}

/// A document of HTML that carries a document of JSON.
fn html_document(payload: &str) -> Response {
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>efbX developer data</title>\n</head>\n<body>\n\
         <script id=\"efbx-data\" type=\"application/json\">{payload}</script>\n\
         </body>\n</html>\n"
    );
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response
}

/// The access code that the request carries.
fn token_of(headers: &axum::http::HeaderMap) -> String {
    bearer_token(headers).unwrap_or_default()
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Not signed in" }),
    )
}
