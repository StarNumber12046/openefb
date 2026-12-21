//! `version/checkVersion.php` — resolves the application stream of an account.
//!
//! The Connector uses this to decide which repository stream (public, beta,
//! alpha, dev) the account is entitled to, and to learn about available
//! updates.

use crate::State;
use axum::extract::{Query, State as AxumState};
use axum::response::{IntoResponse, Response};
use axum::http::StatusCode;
use http_body_util::BodyExt;
use serde::Deserialize;

/// Query parameters of `checkVersion.php`.
#[derive(Deserialize)]
pub struct CheckVersionQuery {
    #[serde(rename = "macEnt")]
    pub mac_ent: String,
}

/// Body of `checkVersion.php`.
#[derive(Deserialize)]
pub struct CheckVersionBody {
    #[serde(default)]
    pub current_version: Option<String>,
}

/// POST /version/checkVersion.php — resolves the stream and update info.
pub async fn check_version(
    AxumState(_state): AxumState<State>,
    Query(query): Query<CheckVersionQuery>,
    request: axum::extract::Request,
) -> Result<impl IntoResponse, Response> {
    let _ = query; // mac_ent is the device identity; for local accounts we trust it.

    // Read the raw body to debug what we receive
    let body_bytes = request
        .into_body()
        .collect()
        .await
        .ok()
        .map(|b| b.to_bytes().to_vec())
        .unwrap_or_default();

    let _body_str = String::from_utf8_lossy(&body_bytes);

    // Echo back the installed version as latestVersion so the Connector
    // reports no update required. We always report 1.0.0 as the latest
    // version; if the Connector reports the same version, no update is shown.
    let latest_version = "1.0.0".to_owned();

    let response = serde_json::json!({
        "success": true,
        "deviceKnown": true,
        "userGroup": 0,
        "autoDownload": "http://127.0.0.1:9877/update/placeholder.exe",
        "latestVersion": latest_version,
        "debug_received": _body_str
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
