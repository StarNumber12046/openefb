//! The name and the picture of the account.
//!
//! Replicates the service of the account of the pilot:
//!
//! - `POST /user/updateProfileImage.php`
//! - `POST /user/updateUsername.php`
//!
//! The original refuses a name that it does not accept and it cuts the
//! picture of the account to a square of a hundred pixels.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{auth, json_response, no_store_json, query_value, AppState};

/// The smallest and the largest name that the original accepts.
const MINIMUM_NAME: usize = 3;
const MAXIMUM_NAME: usize = 32;

/// Handles `POST /user/updateProfileImage.php`.
///
/// The request carries the picture of the account.
pub(crate) async fn update_profile_image(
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

    let image = body
        .get("image")
        .or_else(|| body.get("profileImage"))
        .or_else(|| body.get("userImg"))
        .map(super::integer_text)
        .unwrap_or_default();
    if image.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_image" }),
        );
    }

    let mut updated = account.clone();
    updated.user_img = image.clone();
    state
        .store()
        .insert_account(access_code_of(&headers), updated);

    json_response(StatusCode::OK, json!({ "success": true, "userImg": image }))
}

/// Handles `POST /user/updateUsername.php`.
///
/// The request carries the new name of the account. The original accepts only
/// the names that it accepts.
pub(crate) async fn update_username(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let username = body
        .get("username")
        .or_else(|| body.get("userName"))
        .map(super::integer_text)
        .or_else(|| query_value(query.as_deref(), "username"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !is_valid_username(&username) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_username" }),
        );
    }

    let mut updated = account.clone();
    updated.username = username.clone();
    state
        .store()
        .insert_account(access_code_of(&headers), updated);

    json_response(
        StatusCode::OK,
        json!({ "success": true, "username": username }),
    )
}

/// Whether the name is a name that the original accepts.
///
/// The original accepts a name of three to thirty-two characters that holds
/// letters, digits, spaces, dots, dashes and underlines.
pub(crate) fn is_valid_username(username: &str) -> bool {
    let length = username.chars().count();
    if !(MINIMUM_NAME..=MAXIMUM_NAME).contains(&length) {
        return false;
    }
    username.chars().all(|character| {
        character.is_alphanumeric()
            || character == ' '
            || character == '.'
            || character == '-'
            || character == '_'
    })
}

/// The access code that the request carries.
fn access_code_of(headers: &axum::http::HeaderMap) -> String {
    super::bearer_token(headers).unwrap_or_default()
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
    use super::is_valid_username;

    #[test]
    fn accepts_only_the_names_that_the_original_accepts() {
        assert!(is_valid_username("Pilot"));
        assert!(is_valid_username("Piloto_1"));
        assert!(is_valid_username("Piloto da Silva"));
        assert!(!is_valid_username("ab"));
        assert!(!is_valid_username(""));
        assert!(!is_valid_username(&"a".repeat(33)));
        assert!(!is_valid_username("Pilot<1>"));
    }
}
