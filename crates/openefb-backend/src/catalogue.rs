//! Application catalogue, installation and order handlers.
//!
//! These mirror the efbX cloud routes (`php/getUserApps.php`,
//! `php/getAppStoreData.php`, `apps/{add,remove}UserApp.php`,
//! `php/updateUserApp.php`, `stream/update.php`) against local accounts.

use crate::State;
use axum::extract::{Query, State as AxumState};
use axum::response::{IntoResponse, Response};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Query parameters of `getUserApps.php`.
#[derive(Deserialize)]
pub struct GetUserAppsQuery {
    #[serde(rename = "dataUserID")]
    pub data_user_id: Option<String>,
    pub stream: Option<String>,
    #[serde(default)]
    pub include_order: i64,
}

/// A catalogue entry, matching efbX's PascalCase keys.
#[derive(Serialize)]
pub struct AppCatalogueEntry {
    pub folder_name: String,
    pub app_name: Option<String>,
    pub app_img: Option<String>,
    pub app_hash: Option<String>,
    pub app_description: Option<String>,
    pub auto_open: Option<String>,
}

/// JSON headers used by catalogue responses.
fn json_headers() -> [(axum::http::header::HeaderName, &'static str); 2] {
    [
        (axum::http::header::CONTENT_TYPE, "application/json"),
        (axum::http::header::CACHE_CONTROL, "no-store"),
    ]
}

/// GET /php/getUserApps.php — the authenticated application catalogue.
pub async fn get_user_apps(
    AxumState(_state): AxumState<State>,
    Query(_query): Query<GetUserAppsQuery>,
) -> Result<impl IntoResponse, Response> {
    // For Stage 1 the catalogue is empty until ingestion populates it.
    // The Connector accepts an empty catalogue gracefully.
    let apps = Map::new();
    let mut response = Map::new();
    response.insert("apps".to_owned(), Value::Object(apps));
    response.insert("appOrder".to_owned(), Value::Array(Vec::new()));

    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&Value::Object(response)).unwrap(),
    )
        .into_response())
}

/// GET /php/getAppStoreData.php — the public application store catalogue.
pub async fn get_app_store_data(
    Query(_query): Query<GetUserAppsQuery>,
) -> Result<impl IntoResponse, Response> {
    let response = serde_json::json!({ "apps": [] });

    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&response).unwrap(),
    )
        .into_response())
}

/// POST /apps/addUserApp.php — installs an application for the account.
pub async fn add_user_app() -> Result<impl IntoResponse, Response> {
    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&serde_json::json!({ "success": true })).unwrap(),
    )
        .into_response())
}

/// POST /apps/removeUserApp.php — uninstalls an application.
pub async fn remove_user_app() -> Result<impl IntoResponse, Response> {
    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&serde_json::json!({ "success": true })).unwrap(),
    )
        .into_response())
}

/// POST /php/updateUserApp.php — reorders applications.
pub async fn update_user_app() -> Result<impl IntoResponse, Response> {
    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&serde_json::json!({ "success": true })).unwrap(),
    )
        .into_response())
}

/// Query parameters of `stream/update.php` (GET).
#[derive(Deserialize)]
pub struct StreamUpdateGetQuery {
    pub user_id: String,
    pub mac_ent: String,
}

/// GET /stream/update.php — reads the install stream.
pub async fn stream_update_get(
    Query(_query): Query<StreamUpdateGetQuery>,
) -> Result<impl IntoResponse, Response> {
    // Empty stream: no pending installations.
    Ok((
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
        Vec::<u8>::new(),
    )
        .into_response())
}

/// POST /stream/update.php — writes to the install stream.
pub async fn stream_update_post() -> Result<impl IntoResponse, Response> {
    Ok(StatusCode::OK.into_response())
}
