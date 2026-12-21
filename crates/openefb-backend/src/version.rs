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
    axum::extract::Json(body): axum::extract::Json<Option<CheckVersionBody>>,
) -> Result<impl IntoResponse, Response> {
    let _ = query; // mac_ent is the device identity; for local accounts we trust it.

    // Echo back the installed version as latestVersion so the Connector
    // reports no update required. Provide a dummy autoDownload URL so the
    // parser accepts the response; it won't be used because no update is
    // reported as required.
    let latest_version = body
        .and_then(|b| b.current_version.clone())
        .unwrap_or_else(|| "1.0.0".to_owned());

    let response = serde_json::json!({
        "success": true,
        "deviceKnown": true,
        "userGroup": 0,
        "autoDownload": "http://127.0.0.1:9876/update/placeholder.exe",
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
