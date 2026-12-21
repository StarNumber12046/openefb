//! `version/checkVersion.php` — resolves the stream and update info.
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

    // Read the raw body
    let body_bytes = request
        .into_body()
        .collect()
        .await
        .ok()
        .map(|b| b.to_bytes().to_vec())
        .unwrap_or_default();

    let body_str = String::from_utf8_lossy(&body_bytes);

    // Extract currentVersion from the JSON body
    let latest_version = if let Some(start) = body_str.find("\"currentVersion\":\"") {
        let start = start + "\"currentVersion\":\"".len();
        let end = body_str[start..].find('"').unwrap_or(0);
        body_str[start..start + end].to_owned()
    } else {
        "1.0.0".to_owned()
    };

    let response = serde_json::json!({
        "success": true,
        "deviceKnown": true,
        "userGroup": 0,
        "autoDownload": "http://127.0.0.1:9877/update/placeholder.exe",
        "latestVersion": latest_version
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