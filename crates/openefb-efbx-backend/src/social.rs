//! The social network routes of the efbx.io backend API.
//!
//! Replicates the service of the social network of efbX:
//!
//! - `GET /social/friends.php`
//! - `GET /social/requests.php`
//! - `GET /social/blocked.php`
//! - `GET /social/privacy.php`
//! - `GET /social/summary.php`
//! - `GET /social/realtimeToken.php`
//! - `GET /social/presence.php`
//! - `GET /social/presenceTrack.php?userId=<user id>`
//! - `GET /social/sharedScreenshots.php`
//! - `GET /social/sharedScreenshotUrl.php?id=<share>`
//! - `GET /social/search.php?q=<text>`
//! - `POST /social/sendRequest.php`
//! - `POST /social/respondRequest.php`
//! - `POST /social/removeFriend.php`
//! - `POST /social/blockUser.php`
//! - `POST /social/unblockUser.php`
//! - `POST /social/revokeScreenshotShare.php`
//! - `POST /social/prepareScreenshotShare.php`
//! - `POST /social/completeScreenshotShare.php`
//!
//! The state of the social network belongs to the account, so the backend
//! keeps it with the other documents of the account.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::{json, Map, Value};
use std::sync::Arc;

use super::{auth, bearer_token, json_response, no_store_json, query_value, AppState};

/// Handles `GET /social/friends.php`.
pub(crate) async fn friends(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "friends": social.get("friends").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        }),
    )
}

/// Handles `GET /social/requests.php`.
pub(crate) async fn requests(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "requests": social.get("requests").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        }),
    )
}

/// Handles `GET /social/blocked.php`.
pub(crate) async fn blocked(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "blocked": social.get("blocked").cloned().unwrap_or_else(|| Value::Array(Vec::new())),
        }),
    )
}

/// Handles `GET /social/privacy.php`.
pub(crate) async fn privacy(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "privacy": social.get("privacy").cloned().unwrap_or_else(|| Value::Object(Map::new())),
        }),
    )
}

/// Handles `GET /social/summary.php`.
pub(crate) async fn summary(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "summary": social.get("summary").cloned().unwrap_or_else(|| Value::Object(Map::new())),
        }),
    )
}

/// Handles `GET /social/realtimeToken.php`.
pub(crate) async fn realtime_token(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    let token = social
        .get("realtimeToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    json_response(StatusCode::OK, json!({ "success": true, "token": token }))
}

/// Handles `GET /social/presence.php`.
pub(crate) async fn presence(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "presence": social.get("presence").cloned().unwrap_or(Value::Null),
        }),
    )
}

/// Handles `GET /social/presenceTrack.php`.
///
/// The request names the user whose route the client asks for.
pub(crate) async fn presence_track(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if account_of(&state, &headers).is_none() {
        return unauthorized();
    }
    let Some(user_id) = super::positive_number(query_value(query.as_deref(), "userId").as_deref()) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_user" }),
        );
    };

    json_response(
        StatusCode::OK,
        json!({ "success": true, "userId": user_id, "points": [] }),
    )
}

/// Handles `GET /social/sharedScreenshots.php`.
pub(crate) async fn shared_screenshots(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let Some(account) = account_of(&state, &headers) else {
        return unauthorized();
    };
    let social = state.store().social(&account.user_id);
    let shares = social
        .get("sharedScreenshots")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));

    json_response(
        StatusCode::OK,
        json!({ "success": true, "screenshots": shares }),
    )
}

/// Handles `GET /social/sharedScreenshotUrl.php`.
///
/// The request names the share whose address the client asks for.
pub(crate) async fn shared_screenshot_url(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if account_of(&state, &headers).is_none() {
        return unauthorized();
    }
    let Some(identifier) = super::positive_number(query_value(query.as_deref(), "id").as_deref()) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_shared_screenshot" }),
        );
    };

    json_response(
        StatusCode::OK,
        json!({ "success": true, "id": identifier, "url": "" }),
    )
}

/// Handles `GET /social/search.php`.
///
/// The request carries the text of the search, which accepts two to sixty-four
/// characters.
pub(crate) async fn search(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    if account_of(&state, &headers).is_none() {
        return unauthorized();
    }
    let Some(text) = query_value(query.as_deref(), "q") else {
        return invalid_search();
    };
    let text = text.trim();
    if text.len() < 2 || text.len() > 64 {
        return invalid_search();
    }

    json_response(
        StatusCode::OK,
        json!({ "success": true, "results": [] }),
    )
}

/// Handles `POST /social/sendRequest.php`.
pub(crate) async fn send_request(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change(state, headers, request, "requests").await
}

/// Handles `POST /social/respondRequest.php`.
pub(crate) async fn respond_request(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change(state, headers, request, "friends").await
}

/// Handles `POST /social/removeFriend.php`.
pub(crate) async fn remove_friend(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change(state, headers, request, "friends").await
}

/// Handles `POST /social/blockUser.php`.
pub(crate) async fn block_user(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change(state, headers, request, "blocked").await
}

/// Handles `POST /social/unblockUser.php`.
pub(crate) async fn unblock_user(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change(state, headers, request, "blocked").await
}

/// Handles `POST /social/revokeScreenshotShare.php`.
pub(crate) async fn revoke_screenshot(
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

    let identifier = super::positive_number(
        body.get("id")
            .or_else(|| body.get("shareID"))
            .map(|value| super::integer_text(value))
            .as_deref(),
    );
    if identifier.is_none() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_shared_screenshot" }),
        );
    }

    let mut social = state.store().social(&account.user_id);
    if let Some(map) = social.as_object_mut() {
        if let Some(Value::Array(shares)) = map.get_mut("sharedScreenshots") {
            shares.retain(|share| {
                super::integer_text(share.get("id").unwrap_or(&Value::Null)) != identifier.unwrap().to_string()
            });
        }
    }
    state.store().set_social(&account.user_id, social);

    json_response(StatusCode::OK, json!({ "success": true }))
}

/// Handles `POST /social/prepareScreenshotShare.php`.
///
/// The request asks the backend for the ticket that carries a screenshot to
/// the friends of the pilot.
pub(crate) async fn prepare_screenshot_share(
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

    let ticket = super::auth::random_token();
    let mut social = state.store().social(&account.user_id);
    if let Some(map) = social.as_object_mut() {
        map.insert(
            "pendingShareTicket".to_owned(),
            Value::String(ticket.clone()),
        );
    }
    state.store().set_social(&account.user_id, social);
    state.store().add_ticket(&ticket, "social");

    json_response(StatusCode::OK, json!({ "success": true, "ticket": ticket }))
}

/// Handles `POST /social/completeScreenshotShare.php`.
///
/// The request names the friends that the screenshot is shared with.
pub(crate) async fn complete_screenshot_share(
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

    let recipients = body
        .get("recipients")
        .or_else(|| body.get("friends"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut social = state.store().social(&account.user_id);
    if let Some(map) = social.as_object_mut() {
        map.remove("pendingShareTicket");
        let shares = map
            .entry("sharedScreenshots".to_owned())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(Value::Array(shares)) = Some(shares) {
            let mut share = Map::new();
            share.insert(
                "id".to_owned(),
                Value::String(super::auth::random_token()),
            );
            share.insert("recipients".to_owned(), Value::Array(recipients));
            shares.push(Value::Object(share));
        }
    }
    state.store().set_social(&account.user_id, social);

    json_response(StatusCode::OK, json!({ "success": true }))
}

/// Changes the social network of the account.
async fn change(
    state: Arc<AppState>,
    headers: axum::http::HeaderMap,
    request: Request,
    list: &str,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let target = body
        .get("userID")
        .or_else(|| body.get("userId"))
        .or_else(|| body.get("targetUserID"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if target.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_user" }),
        );
    }

    let mut social = state.store().social(&account.user_id);
    let Some(map) = social.as_object_mut() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "social_api_unavailable" }),
        );
    };
    let entries = map
        .entry(list.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(Value::Array(entries)) = Some(entries) {
        if !entries.iter().any(|entry| {
            entry
                .as_str()
                .map(|text| text == target)
                .unwrap_or(false)
        }) {
            entries.push(Value::String(target.clone()));
        }
    }
    state.store().set_social(&account.user_id, social);

    json_response(StatusCode::OK, json!({ "success": true }))
}

/// The account that the access code of a request names.
fn account_of(
    state: &AppState,
    headers: &axum::http::HeaderMap,
) -> Option<super::store::Account> {
    let token = bearer_token(headers)?;
    state.store().account(&token)
}

/// The answer of a search whose text the original refuses.
fn invalid_search() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({
            "success": false,
            "error": "invalid_search",
            "message": "Search text must be between 2 and 64 characters.",
        }),
    )
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Not signed in" }),
    )
}
