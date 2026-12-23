//! Application catalogue, installation and order handlers.
//!
//! These mirror the efbX cloud routes (`php/getUserApps.php`,
//! `php/getAppStoreData.php`, `apps/{add,remove}UserApp.php`,
//! `php/updateUserApp.php`, `stream/update.php`) against local accounts.
//!
//! `getUserApps.php` is the catalogue of the applications installed for the
//! account (upstream operator installs plus the local account's own installs
//! minus its removals). `getAppStoreData.php` is the full store catalogue with
//! `isInstalled` and lock flags derived from that installed set, so the App
//! Store reflects the state of the local backend.

use crate::State;
use axum::body::Bytes;
use axum::extract::{Query, State as AxumState};
use axum::http::{header::AUTHORIZATION, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::time::{Duration, Instant};

/// Resolves the local account named by the bearer token, if any.
async fn account_id(state: &State, headers: &HeaderMap) -> Option<i64> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())?
        .strip_prefix("Bearer ")?
        .trim();
    let db = state.db.lock().await;
    crate::db::find_account_by_access_token(&db, token)
        .ok()
        .flatten()
        .map(|account| account.id)
}

/// Builds an `AppItem` catalogue entry for an installed application.
fn catalogue_item(id: &str, folder: &str, store: &[Value]) -> Value {
    let mut item = Map::new();
    item.insert("folderName".to_owned(), Value::String(folder.to_owned()));
    if let Some(app) = store.iter().find(|app| {
        app.get("id")
            .and_then(Value::as_str)
            .is_some_and(|value| value.eq_ignore_ascii_case(id))
    }) {
        for field in ["name", "imgBase64", "short"] {
            if let Some(value) = app.get(field) {
                let target = match field {
                    "name" => "appName",
                    "imgBase64" => "appImg",
                    _ => "appDescription",
                };
                item.insert(target.to_owned(), value.clone());
            }
        }
    }
    item.insert("autoOpen".to_owned(), Value::String("0".to_owned()));
    Value::Object(item)
}

/// Cached upstream installed-apps catalogue, so store requests do not repeat
/// the multi-megabyte upstream fetch on every load.
static UPSTREAM_INSTALLED: std::sync::LazyLock<tokio::sync::RwLock<Option<(Instant, Value)>>> =
    std::sync::LazyLock::new(|| tokio::sync::RwLock::new(None));
const INSTALLED_CACHE_TTL: Duration = Duration::from_secs(120);

/// Fetches (or returns the cached) upstream `getUserApps.php` document.
async fn upstream_installed(state: &State) -> Value {
    {
        let cache = UPSTREAM_INSTALLED.read().await;
        if let Some((fetched, value)) = cache.as_ref() {
            if fetched.elapsed() < INSTALLED_CACHE_TTL {
                return value.clone();
            }
        }
    }
    let query = [
        ("dataUserID".to_owned(), "1".to_owned()),
        ("stream".to_owned(), "public".to_owned()),
        ("includeOrder".to_owned(), "1".to_owned()),
    ];
    let Ok((status, _, bytes)) =
        crate::routes::proxy_efbx_get_bytes(state, "https://efbx.io/php/getUserApps.php", &query)
            .await
    else {
        return Value::Null;
    };
    if !status.is_success() {
        return Value::Null;
    }
    let document = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| serde_json::json!({ "apps": {}, "appOrder": [] }));
    *UPSTREAM_INSTALLED.write().await = Some((Instant::now(), document.clone()));
    document
}

/// Computes the effective authenticated catalogue of installed applications.
///
/// Starts from the operator's upstream `getUserApps.php`, subtracts the local
/// account's removals, adds the local account's installs and the operator's
/// local packages, and keeps `appOrder` in sync with `apps`.
async fn installed_catalogue(state: &State, headers: &HeaderMap) -> Result<Value, Response> {
    let mut document = upstream_installed(state).await;
    if document.is_null() {
        return Ok(serde_json::json!({ "apps": {}, "appOrder": [] }));
    }
    let store = crate::local_apps::store_apps(state).await;
    let local = crate::local_apps::catalogue_entries(state).await;

    if let Some(account_id) = account_id(state, headers).await {
        let db = state.db.lock().await;
        if let Ok(removed) = crate::db::removed_user_apps(&db, account_id) {
            if let Some(apps) = document.get_mut("apps").and_then(Value::as_object_mut) {
                for id in &removed {
                    if let Some(key) = apps
                        .keys()
                        .find(|key| key.eq_ignore_ascii_case(id))
                        .cloned()
                    {
                        apps.remove(&key);
                    }
                }
            }
            if let Some(order) = document.get_mut("appOrder").and_then(Value::as_array_mut) {
                order.retain(|value| {
                    !value
                        .as_str()
                        .is_some_and(|text| removed.iter().any(|id| id.eq_ignore_ascii_case(text)))
                });
            }
        }
        if let Ok(installed) = crate::db::user_apps(&db, account_id) {
            if let Some(apps) = document.get_mut("apps").and_then(Value::as_object_mut) {
                for (id, folder) in installed {
                    apps.entry(id.clone())
                        .or_insert_with(|| catalogue_item(&id, &folder, &store));
                }
            }
        }
    }

    if let Some(apps) = document.get_mut("apps").and_then(Value::as_object_mut) {
        for entry in apps.values_mut() {
            let Some(folder) =
                crate::local_apps::folder_for_catalogue_entry(&state.config.local_apps, entry)
            else {
                continue;
            };
            if let Ok((_, hash)) =
                crate::local_apps::package_folder(&state.config.local_apps, &folder)
            {
                if let Some(object) = entry.as_object_mut() {
                    object.insert("appHash".to_owned(), Value::String(hash));
                }
            }
        }
        for (id, entry) in &local {
            apps.entry(id.clone()).or_insert_with(|| entry.clone());
        }
    }
    let app_ids: Vec<String> = document
        .get("apps")
        .and_then(Value::as_object)
        .map(|apps| apps.keys().cloned().collect())
        .unwrap_or_default();
    if let Some(order) = document.get_mut("appOrder").and_then(Value::as_array_mut) {
        for id in app_ids {
            let present = order.iter().any(|value| {
                value
                    .as_str()
                    .is_some_and(|text| text.eq_ignore_ascii_case(&id))
            });
            if !present {
                order.push(Value::String(id));
            }
        }
    }
    Ok(document)
}

/// GET /php/getUserApps.php — the authenticated catalogue of installed apps.
pub async fn get_user_apps(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let document = installed_catalogue(&state, &headers).await?;
    let body = serde_json::to_vec(&document)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    Ok((StatusCode::OK, json_headers(), body).into_response())
}

/// GET /php/getAppStoreData.php — the store catalogue with local install and
/// entitlement flags.
pub async fn get_app_store_data(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let installed = installed_catalogue(&state, &headers).await?;
    let installed_ids: Vec<String> = installed
        .get("apps")
        .and_then(Value::as_object)
        .map(|apps| apps.keys().cloned().collect())
        .unwrap_or_default();
    let is_installed = |id: &str| {
        installed_ids
            .iter()
            .any(|installed| installed.eq_ignore_ascii_case(id))
    };

    let mut document = crate::local_apps::store_document(&state).await;
    if document.is_null() {
        document = serde_json::json!({ "apps": [], "access": { "verified": false, "isPremium": false, "hasCharts": false } });
    }
    // The local auth endpoint grants Premium Apps to every valid local
    // account. The public store document belongs to the ingestion account and
    // can report that account's entitlement instead, so it must not overwrite
    // the entitlement of the account currently using this backend.
    if account_id(&state, &headers).await.is_some() {
        if let Some(access) = document.get_mut("access").and_then(Value::as_object_mut) {
            access.insert("verified".to_owned(), Value::Bool(true));
            access.insert("isPremium".to_owned(), Value::Bool(true));
        } else if let Some(document) = document.as_object_mut() {
            document.insert(
                "access".to_owned(),
                serde_json::json!({ "verified": true, "isPremium": true, "hasCharts": false }),
            );
        }
    }
    if let Some(apps) = document.get_mut("apps").and_then(Value::as_array_mut) {
        for app in apps {
            let Some(id) = app.get("id").and_then(Value::as_str) else {
                continue;
            };
            let local = crate::local_apps::LOCAL_PACKAGES
                .iter()
                .any(|(local_id, _, _)| local_id.eq_ignore_ascii_case(id))
                || crate::local_apps::folder_for_catalogue_entry(&state.config.local_apps, app)
                    .is_some();
            let installed = is_installed(id);
            if let Some(object) = app.as_object_mut() {
                object.insert(
                    "isInstalled".to_owned(),
                    Value::from(if installed { 1 } else { 0 }),
                );
                // Apps this backend can serve are never premium-locked.
                if installed || local {
                    object.insert("isLockedByAccess".to_owned(), Value::Bool(false));
                    object.insert("isLockedByPremium".to_owned(), Value::Bool(false));
                }
            }
        }
    }
    let body = serde_json::to_vec(&document)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    Ok((StatusCode::OK, json_headers(), body).into_response())
}

/// Reads the `appID` or `repoId` of an installation record request.
fn record_app_id(body: &[u8]) -> Option<String> {
    url::form_urlencoded::parse(body)
        .find(|(key, value)| {
            (key.eq_ignore_ascii_case("appID")
                || key.eq_ignore_ascii_case("appId")
                || key.eq_ignore_ascii_case("repoId")
                || key.eq_ignore_ascii_case("id"))
                && !value.trim().is_empty()
        })
        .map(|(_, value)| value.trim().to_owned())
}

/// POST /apps/addUserApp.php — records an application installed for the account.
pub async fn add_user_app(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Response> {
    if let (Some(account_id), Some(app_id)) =
        (account_id(&state, &headers).await, record_app_id(&body))
    {
        let store = crate::local_apps::store_apps(&state).await;
        let folder = store
            .iter()
            .find(|app| {
                app.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|value| value.eq_ignore_ascii_case(&app_id))
            })
            .and_then(|app| app.get("folderName"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let db = state.db.lock().await;
        crate::db::add_user_app(&db, account_id, &app_id, folder)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    }
    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&serde_json::json!({ "success": true, "userID": "1" })).unwrap(),
    )
        .into_response())
}

/// POST /apps/removeUserApp.php — records an application uninstalled by the account.
pub async fn remove_user_app(
    AxumState(state): AxumState<State>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Response> {
    if let (Some(account_id), Some(app_id)) =
        (account_id(&state, &headers).await, record_app_id(&body))
    {
        let db = state.db.lock().await;
        crate::db::remove_user_app(&db, account_id, &app_id)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    }
    Ok((
        StatusCode::OK,
        json_headers(),
        serde_json::to_string(&serde_json::json!({ "success": true, "userID": "1" })).unwrap(),
    )
        .into_response())
}

/// JSON headers used by catalogue responses.
fn json_headers() -> [(axum::http::header::HeaderName, &'static str); 2] {
    [
        (axum::http::header::CONTENT_TYPE, "application/json"),
        (axum::http::header::CACHE_CONTROL, "no-store"),
    ]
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
