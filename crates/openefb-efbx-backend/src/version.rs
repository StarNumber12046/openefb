//! Version check route for the efbx.io backend API.
//!
//! Replicates `POST /version/checkVersion.php?macEnt=<device identity>`.

use axum::{
    extract::{State, Query},
    http::{header, HeaderMap, Method, StatusCode},
    response::Json,
};
use serde_json::Value;
use std::sync::Arc;

use super::{AppState, json_response};

/// Response of `POST /version/checkVersion.php`.
#[derive(Debug, Deserialize)]
pub(crate) struct CheckVersionResponse {
    pub success: bool,
    pub device_known: bool,
    pub user_group: Option<String>,
}

impl CheckVersionResponse {
    fn parse_user_group(body: &str) -> Option<String> {
        if body.contains("userGroup") {
            // The original returns a JSON object with "success", "deviceKnown",
            // and "userGroup". We only need to surface success and deviceKnown.
            None
        } else {
            None
        }
    }
}

/// Handle `POST /version/checkVersion.php`.
///
/// Request:
/// - Bearer access token (in header)
/// - Query param `macEnt`: the device identity (SHA-256("efbX-device-v2|" + machineGuid))
///
/// Returns the same shape as the original efbX version document.
pub(crate) async fn check_version(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CheckVersionQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mac_ent = query
        .query(&[("macEnt", query.value("macEnt"))])
        .unwrap_or_default();

    // TODO: Replace with real version check logic that uses the configured origins
    // and the account state. For now return a minimal valid response.
    let value = Value::Object({
        "success": true,
        "deviceKnown": true,
        "userGroup": Some("dev".to_owned()),
    });

    json_response(StatusCode::OK, value)
}

/// Form query for `POST /version/checkVersion.php`.
#[derive(Debug, Deserialize)]
pub(crate) struct CheckVersionQuery {
    #[serde(rename = "macEnt")]
    pub mac_ent: String,
}

impl CheckVersionQuery {
    fn new(mac_ent: String) -> Self {
        Self { mac_ent }
    }
}
