//! The Raven routes of the efbx.io backend API.
//!
//! Replicates the service that links the account of the pilot with Raven:
//!
//! - `POST /raven/link.php`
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

use super::{auth, json_response, no_store_json, AppState};

/// The number of the characters of the challenge of the pairing.
const CHALLENGE_LENGTH: usize = 43;

/// Handles `POST /raven/link.php`.
///
/// The request carries the state of the link and the action that the pilot
/// chose.
pub(crate) async fn link(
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

    let action = body
        .get("action")
        .map(super::integer_text)
        .unwrap_or_default()
        .trim()
        .to_owned();

    let mut record = state.store().raven(&account.user_id);
    let Some(map) = record.as_object_mut() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "raven_unavailable" }),
        );
    };

    match action.as_str() {
        "unlink" | "disconnect" => {
            map.insert("linked".to_owned(), Value::Bool(false));
            map.remove("challenge");
            map.remove("credential");
        }
        "link" | "connect" | "" => {
            let challenge = super::auth::random_token();
            let credential = super::auth::random_token();
            map.insert("linked".to_owned(), Value::Bool(true));
            map.insert("challenge".to_owned(), Value::String(challenge.clone()));
            map.insert(
                "credential".to_owned(),
                Value::String(credential.clone()),
            );
            map.insert(
                "challengeLength".to_owned(),
                Value::from(CHALLENGE_LENGTH),
            );
        }
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "success": false, "error": "invalid_action" }),
            )
        }
    }

    state.store().set_raven(&account.user_id, record.clone());

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "linked": record.get("linked").cloned().unwrap_or(Value::Bool(false)),
            "challenge": record.get("challenge").cloned().unwrap_or(Value::Null),
            "credential": record.get("credential").cloned().unwrap_or(Value::Null),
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
