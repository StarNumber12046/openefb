//! `version/checkVersion.php` — resolves the application stream of an account.
//!
//! The Connector uses this to decide which repository stream (public, beta,
//! alpha, dev) the account is entitled to, and to learn about available
//! updates.

use crate::State;
use axum::extract::{Query, State as AxumState};
use axum::response::{IntoResponse, Response};
use axum::http::StatusCode;
use serde::Deserialize;

/// Query parameters of `checkVersion.php`.
#[derive(Deserialize)]
pub struct CheckVersionQuery {
    #[serde(rename = "macEnt")]
    pub mac_ent: String,
}

/// POST /version/checkVersion.php — resolves the stream and update info.
pub async fn check_version(
    _axum_state: AxumState<State>,
    Query(query): Query<CheckVersionQuery>,
) -> Result<impl IntoResponse, Response> {
    let _ = query; // mac_ent is the device identity; for local accounts we trust it.

    // For now every local account is in the public stream with no pending
    // update. Catalogue and app installation are resolved against local state.
    let response = serde_json::json!({
        "success": true,
        "deviceKnown": true,
        "userGroup": 0,
        "autoDownload": false,
        "latestVersion": "1.0.0"
    });

    Ok((
        StatusCode::OK,
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/json",
            ),
        ],
        serde_json::to_string(&response).unwrap(),
    )
        .into_response())
}
