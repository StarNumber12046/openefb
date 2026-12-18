//! The Discord routes of the efbx.io backend API.
//!
//! Replicates the service that links the account of the pilot with Discord:
//!
//! - `GET /discord/status.php`
//! - `GET /discord/screenshotDestinations.php?guild=<server>`
//! - `POST /discord/connect.php`
//! - `POST /discord/disconnect.php`
//! - `POST /discord/openDiscordLaunch.php`
//! - `POST /discord/prepareScreenshotPost.php`
//!
//! The state of the link belongs to the account, so the backend keeps it with
//! the other documents of the account.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{auth, bearer_token, json_response, no_store_json, query_value, AppState};

/// Handles `GET /discord/status.php`.
///
/// The answer carries the state of the link of the account.
pub(crate) async fn status(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    let link = state.store().discord(&account.user_id);
    let connected = link
        .get("connected")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "connected": connected,
            "guild": link.get("guild").cloned().unwrap_or(Value::Null),
        }),
    )
}

/// Handles `GET /discord/screenshotDestinations.php`.
///
/// The request names the server of Discord in the field `guild`.
pub(crate) async fn screenshot_destinations(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    if let Some(guild) = query_value(query.as_deref(), "guild") {
        if !is_discord_guild(&guild) {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "Invalid Discord server" }),
            );
        }
    }

    let link = state.store().discord(&account.user_id);
    let destinations = link
        .get("destinations")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));

    json_response(
        StatusCode::OK,
        json!({ "success": true, "destinations": destinations }),
    )
}

/// Handles `POST /discord/connect.php`.
///
/// The request links the account of the pilot with a server of Discord.
pub(crate) async fn connect(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change_link(state, headers, request, true).await
}

/// Handles `POST /discord/disconnect.php`.
///
/// The request removes the link of the account of the pilot.
pub(crate) async fn disconnect(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    change_link(state, headers, request, false).await
}

/// Handles `POST /discord/openDiscordLaunch.php`.
///
/// The request asks the backend to open Discord for the account of the pilot.
pub(crate) async fn open(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    if auth::request_account(&state, &headers, &body).is_none() {
        return unauthorized();
    }

    json_response(
        StatusCode::OK,
        json!({ "success": true, "launch": "discord://" }),
    )
}

/// Handles `POST /discord/prepareScreenshotPost.php`.
///
/// The request asks the backend for the ticket that carries a screenshot to
/// the service that holds the pictures of Discord.
pub(crate) async fn prepare_screenshot_post(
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
    let mut link = state.store().discord(&account.user_id);
    if let Some(map) = link.as_object_mut() {
        map.insert(
            "ticket".to_owned(),
            Value::String(ticket.clone()),
        );
    }
    state.store().set_discord(&account.user_id, link);
    state.store().add_ticket(&ticket, "discord");

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "ticket": ticket,
            "results": [],
        }),
    )
}

/// Changes the link of the account with Discord.
async fn change_link(
    state: Arc<AppState>,
    headers: axum::http::HeaderMap,
    request: Request,
    connect: bool,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let guild = body
        .get("guild")
        .or_else(|| body.get("guildId"))
        .or_else(|| body.get("server"))
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if connect && !guild.is_empty() && !is_discord_guild(&guild) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "Invalid Discord server" }),
        );
    }

    let mut link = state.store().discord(&account.user_id);
    if let Some(map) = link.as_object_mut() {
        map.insert("connected".to_owned(), Value::Bool(connect));
        if connect {
            map.insert("guild".to_owned(), Value::String(guild.clone()));
        } else {
            map.remove("guild");
        }
    }
    state.store().set_discord(&account.user_id, link);

    json_response(
        StatusCode::OK,
        json!({ "success": true, "connected": connect, "guild": guild }),
    )
}

/// Whether the name of a server of Discord is the name that the original
/// accepts.
///
/// The original accepts the number of a server of Discord.
pub(crate) fn is_discord_guild(guild: &str) -> bool {
    let guild = guild.trim();
    !guild.is_empty() && guild.len() <= 32 && guild.bytes().all(|byte| byte.is_ascii_digit())
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "success": false, "error": "Not signed in" }),
    )
}

#[cfg(test)]
mod tests {
    use super::is_discord_guild;

    #[test]
    fn accepts_only_the_numbers_of_the_servers() {
        assert!(is_discord_guild("123456789012345678"));
        assert!(!is_discord_guild(""));
        assert!(!is_discord_guild("my-server"));
        assert!(!is_discord_guild(&"1".repeat(33)));
    }
}
