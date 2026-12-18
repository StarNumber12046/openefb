//! The game of the bird that flies.
//!
//! Replicates the services that hold and keep the scores of the game:
//!
//! - `GET /get/flappybirdLeaderboard.php?userID=<user id>&macEnt=<device>`
//! - `POST /php/flappybirdStoreScore.php` with the form fields `userID`,
//!   `score` and `macEnt`
//!
//! The table of the scores belongs to the backend, so the backend keeps it
//! with the documents of the accounts.

use axum::{
    extract::{RawQuery, Request, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, text_response, AppState};

/// Handles `GET /get/flappybirdLeaderboard.php`.
///
/// The request names the account of the pilot and the device identity.
pub(crate) async fn leaderboard(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let account = query_value(query.as_deref(), "userID").map(|value| value.trim().to_owned());
    if let Some(account) = account.as_deref() {
        if account.is_empty() {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_user_id",
                }),
            );
        }
    }

    let mut entries = Vec::new();
    for user_id in state.store().flappybird_users() {
        let score = state.store().flappybird_score(&user_id);
        entries.push(json!({ "userID": user_id, "score": score }));
    }
    entries.sort_by(|left, right| {
        let left = left["score"].as_i64().unwrap_or_default();
        let right = right["score"].as_i64().unwrap_or_default();
        right.cmp(&left)
    });

    json_response(
        StatusCode::OK,
        json!({ "success": true, "leaderboard": entries }),
    )
}

/// Handles `POST /php/flappybirdStoreScore.php`.
///
/// The request carries the account of the pilot, the score and the device
/// identity.
pub(crate) async fn store_score(
    State(state): State<Arc<AppState>>,
    request: Request,
) -> Response {
    let bytes = match axum::body::to_bytes(request.into_body(), 64 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return invalid_score(),
    };
    let body = String::from_utf8_lossy(&bytes);

    let account = super::form_value(&body, "userID")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let score = super::form_value(&body, "score")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();

    let (account, score) = match (account.parse::<i64>(), score.parse::<i64>()) {
        (Ok(account), Ok(score)) if account > 0 => (account, score),
        _ => return invalid_score(),
    };

    state
        .store()
        .set_flappybird_score(&account.to_string(), score);

    json_response(StatusCode::OK, json!({ "stored": true }))
}

/// The answer of a request that carries no usable score.
fn invalid_score() -> Response {
    text_response(
        StatusCode::BAD_REQUEST,
        "Missing or invalid userID or score",
    )
}
