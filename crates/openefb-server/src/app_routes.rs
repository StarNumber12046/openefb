//! The routes of the application store that the frontend of efbX calls.
//!
//! The original connector answers the routes of the order of the
//! applications, of the onboarding of the applications and of the retirement
//! of the retired route manual:
//!
//! - `POST /efbx/apps/reorder` and `POST /efbx/apps/draft-order` remember the
//!   order that the pilot chose.
//! - `POST /efbx/apps/onboarding/commit` tells the backend of efbX about the
//!   applications that the onboarding installed.
//! - `POST /efbx/apps/retire-routemanual-lite` removes the retired route
//!   manual of the installation.
//!
//! The order of the applications and the journal of the onboarding live on
//! the disk of the account. The backend of efbX keeps the order and the
//! records of the installations, so its address is configurable and the port
//! has no address of its own.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The largest body that the routes of the application store accept.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The folder of the retired route manual.
const RETIRED_ROUTE_MANUAL_LITE_FOLDER: &str = "routemanuallite";

/// The identifier of the retired route manual.
const RETIRED_ROUTE_MANUAL_LITE_REPO: &str = "RMLITE";

/// The response of `POST /efbx/apps/reorder` and of
/// `POST /efbx/apps/draft-order`.
///
/// The original answers the two routes with the same handler. It keeps the
/// order of the applications in a draft on the disk of the account and sends
/// the draft to the backend of efbX the next time the session of the account
/// is loaded.
pub(crate) async fn reorder_apps(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/reorder");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return reorder_unavailable(StatusCode::BAD_REQUEST),
    };

    // The original reads a dictionary of values. A body that is not such a
    // dictionary is a failure of the route.
    let document = match serde_json::from_slice::<Value>(&body) {
        Ok(document) => document,
        Err(_) => return reorder_unavailable(StatusCode::BAD_REQUEST),
    };
    let Some(object) = document.as_object() else {
        return text_error(StatusCode::BAD_REQUEST, "Missing or invalid appOrder");
    };
    let Some(app_order) = object.get("appOrder") else {
        return text_error(StatusCode::BAD_REQUEST, "Missing or invalid appOrder");
    };
    if app_order.is_null() {
        return text_error(StatusCode::BAD_REQUEST, "Missing or invalid appOrder");
    }

    // The original needs a token of the account before it changes the order.
    let Some(token) = state.social_access_token() else {
        return text_error(
            StatusCode::UNAUTHORIZED,
            "No authenticated efbX access token is available",
        );
    };

    // The original accepts only an array of texts that are not empty.
    let order = match super::app_store::parse_app_order(app_order) {
        Ok(order) => order,
        Err(_) => return reorder_unavailable(StatusCode::BAD_REQUEST),
    };

    // The original refuses the order of an account that it cannot verify.
    if state.verified_account_session().is_none() {
        return reorder_unavailable(StatusCode::UNAUTHORIZED);
    }

    // The original keeps the order of the applications that the backend
    // publishes and adds the applications that the pilot moved to the front.
    let cloud_order = cloud_order(&state);
    let mut local_order: Vec<String> = order
        .iter()
        .filter(|id| cloud_order.contains(id))
        .cloned()
        .collect();
    for id in &cloud_order {
        if !local_order.iter().any(|known| known == id) {
            local_order.push(id.clone());
        }
    }

    if local_order != state.app_store.order() {
        let draft = super::app_store::AppOrderDraft {
            base_revision: state.app_store.revision(),
            base_order: cloud_order.clone(),
            order: local_order.clone(),
        };
        if let Err(error) = state.app_store.persist_draft(Some(&draft)) {
            tracing::warn!(%error, "the draft of the order of the applications could not be written");
            return reorder_unavailable(StatusCode::SERVICE_UNAVAILABLE);
        }
        state.app_store.apply_order(&local_order);
    }

    // The original sends the draft to the backend of efbX the next time the
    // session of the account is loaded. The port sends it right away, when
    // the backend is known, and keeps the draft when the backend refuses it.
    if let Some(stream) = state.app_stream().await {
        let revision = state.app_store.revision();
        match state
            .app_repository
            .post_app_order(&local_order, revision.as_deref(), &stream, &token)
            .await
        {
            Ok(_) => {
                let _ = state.app_store.persist_draft(None);
            }
            Err(error) => {
                tracing::warn!(%error, "the order of the applications waits for the backend of efbX");
            }
        }
    }

    json_response(StatusCode::OK, json!({ "reordered": true }))
}

/// The order of the applications that the backend of the account publishes.
fn cloud_order(state: &AppState) -> Vec<String> {
    state
        .app_catalogue
        .ids()
        .as_array()
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The response of `POST /efbx/apps/onboarding/commit`.
///
/// The original tells the backend of efbX about every application that the
/// onboarding installed and that it has not remembered yet.
pub(crate) async fn onboarding_commit(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/onboarding/commit");
    }

    let _ = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .unwrap_or_default();

    match commit_onboarding(&state).await {
        Ok(committed) => json_response(StatusCode::OK, json!({ "committed": committed })),
        Err(error) => {
            tracing::warn!(%error, "the onboarding apps save is pending");
            json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "onboarding_apps_save_pending" }),
            )
        }
    }
}

/// Sends the applications of the onboarding to the backend of efbX.
async fn commit_onboarding(state: &AppState) -> Result<bool, String> {
    let Some(session) = state.verified_account_session() else {
        return Err("The verified onboarding session changed.".to_owned());
    };
    let Some(stream) = state.app_store_stream() else {
        return Err("No verified onboarding session.".to_owned());
    };
    if !matches!(stream.as_str(), "public" | "alpha" | "beta" | "dev") {
        return Err("No verified onboarding session.".to_owned());
    }

    let apps = state.app_store.read_journal()?;
    if apps.is_empty() {
        return Ok(false);
    }

    // The original sends only the applications that are really installed.
    let Some(root) = state.frontend_root.as_ref() else {
        return Err("The folder of the applications is not available.".to_owned());
    };
    let ids: Vec<String> = apps
        .iter()
        .filter(|app| root.join(&app.folder).join("app.bin").is_file())
        .map(|app| app.id.clone())
        .collect();
    if !ids.is_empty() {
        state
            .app_repository
            .post_onboarding_apps(&ids, &stream, &session.access_token)
            .await?;
    }
    state.app_store.clear_journal()?;
    if !ids.is_empty() {
        state.refresh_app_catalogue().await.ok();
    }
    Ok(!ids.is_empty())
}

/// The response of `POST /efbx/apps/retire-routemanual-lite`.
///
/// The original removes the retired route manual of the installation and
/// tells the backend of efbX that the account does not use it any more.
pub(crate) async fn retire_route_manual_lite(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/retire-routemanual-lite");
    }

    let _ = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .unwrap_or_default();

    // The original needs a token of the account, because it tells the backend
    // of efbX that the account does not use the retired route manual.
    let Some(token) = state.social_access_token() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "login_required" }),
        );
    };

    let mut removed = false;
    if let Some(root) = state.frontend_root.as_ref() {
        let legacy = root.join(RETIRED_ROUTE_MANUAL_LITE_FOLDER);
        if legacy.is_dir() {
            if let Err(error) = tokio::fs::remove_dir_all(&legacy).await {
                tracing::warn!(%error, "the retired route manual could not be removed");
                return retirement_retry_required();
            }
            removed = true;
            state.archives.invalidate(RETIRED_ROUTE_MANUAL_LITE_FOLDER);
        }
        let backups = root
            .parent()
            .map(|parent| parent.join("efbXRetiredAppBackups"));
        if let Some(backups) = backups {
            if backups.is_dir() {
                if let Err(error) = tokio::fs::remove_dir_all(&backups).await {
                    tracing::warn!(%error, "the backup of the retired route manual could not be removed");
                    return retirement_retry_required();
                }
                removed = true;
            }
        }
    }
    state.refresh_local_app_catalogue().await;

    // The original tells the backend of efbX that the account does not use
    // the retired route manual any more.
    let Some(stream) = state.app_stream().await else {
        return retirement_retry_required();
    };
    if let Err(error) = state
        .app_repository
        .post_uninstall_record(RETIRED_ROUTE_MANUAL_LITE_REPO, &stream, &token)
        .await
    {
        tracing::warn!(%error, "the retirement of the retired route manual waits for the backend of efbX");
        return retirement_retry_required();
    }
    state.refresh_app_catalogue().await.ok();

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "removed": removed,
            "migrated": false,
            "dataBackup": ""
        }),
    )
}

/// The answer of the original connector when the retirement has to be
/// repeated.
fn retirement_retry_required() -> Response {
    json_response(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({ "success": false, "error": "migration_retry_required" }),
    )
}

/// The answer of the original connector when the order of the applications
/// cannot be remembered.
fn reorder_unavailable(status: StatusCode) -> Response {
    json_response(status, json!({ "error": "app_reorder_unavailable" }))
}

/// A JSON answer with the content type of the original connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The text answer of the original connector.
fn text_error(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}
