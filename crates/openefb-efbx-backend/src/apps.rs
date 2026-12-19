//! The catalogue routes of the efbx.io backend API.
//!
//! Replicates the services that hold the catalogue of the applications:
//!
//! - `GET /php/getUserApps.php?dataUserID=<user id>&stream=<stream>&includeOrder=1`
//! - `GET /php/getAppStoreData.php?stream=<stream>`
//! - `POST /php/updateUserApp.php?stream=<stream>`
//! - `POST /apps/addUserApp.php?stream=<stream>`
//! - `POST /apps/removeUserApp.php?stream=<stream>`
//! - `POST /stream/update.php?userID=<user id>&macEnt=<device identity>`
//! - `POST /version/checkVersion.php?macEnt=<device identity>`
//!
//! The catalogue of the account is a JSON object whose keys are the
//! identifiers of the applications and whose members carry the folder name of
//! the application. The order of the applications travels in the `appOrder`
//! array, and the revision of the order travels in the header
//! `X-Efbx-App-Order-Revision`.

use axum::{
    body::Body,
    extract::{RawQuery, Request, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::{json, Map, Value};
use std::sync::Arc;

use super::{auth, bearer_token, json_response, no_store_json, AppState};

/// The identifier of the retired application of the route manual.
const RETIRED_APP_ID: &str = "RMLITE";

/// The folder of the retired application of the route manual.
const RETIRED_APP_FOLDER: &str = "routemanuallite";

/// Handles `GET /php/getUserApps.php`.
///
/// The answer carries the catalogue of the account and the order of the
/// applications. The revision of the order travels in the header
/// `X-Efbx-App-Order-Revision` when the order has one.
pub(crate) async fn get_user_apps(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    let catalogue = state.store().catalogue_of(&account.user_id);

    let mut document = Map::new();
    document.insert("apps".to_owned(), Value::Object(catalogue.apps));
    document.insert(
        "appOrder".to_owned(),
        Value::Array(catalogue.order.into_iter().map(Value::String).collect()),
    );

    let mut response = json_response(StatusCode::OK, Value::Object(document));
    if let Some(revision) = catalogue.revision {
        if let Ok(value) = HeaderValue::from_str(&revision) {
            response
                .headers_mut()
                .insert("x-efbx-app-order-revision", value);
        }
    }
    response
}

/// Handles `GET /php/getAppStoreData.php`.
///
/// The original writes three line breaks before the catalogue of the store.
/// The client app reads the document as JSON, so the line breaks are part of
/// the contract.
pub(crate) async fn get_app_store_data(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    RawQuery(_query): RawQuery,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    if state.store().account(&token).is_none() {
        return unauthorized();
    }

    let mut catalogue = state.store().app_store();
    remove_retired_applications(&mut catalogue);

    let Ok(body) = serde_json::to_vec(&catalogue) else {
        return no_store_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "Invalid access token" }),
        );
    };

    let mut document = Vec::with_capacity(body.len() + 3);
    document.extend_from_slice(b"\n\n\n");
    document.extend_from_slice(&body);

    let mut response = Response::new(Body::from(document));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Handles `POST /php/updateUserApp.php`.
///
/// The request carries the order of the applications of the account in the
/// body. The answer reports the new revision of the order.
pub(crate) async fn update_user_app(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let order = read_order(&body);
    state.store().set_app_order(&account.user_id, order.clone());

    let revision = revision_of(&order);
    state
        .store()
        .set_order_revision(&account.user_id, revision.clone());

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "appOrder": order,
            "revision": revision,
        }),
    )
}

/// Handles `POST /apps/addUserApp.php`.
///
/// The request names the application that the pilot bought.
pub(crate) async fn add_user_app(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let identifier = read_application_id(&body);
    if identifier.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "missing_app_id" }),
        );
    }

    let mut catalogue = state.store().user_apps(&account.user_id);
    let Some(map) = catalogue.as_object_mut() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "invalid_catalogue" }),
        );
    };
    // A removal of an application of the catalogue that the operator placed
    // down is recorded as a `null` member, so adding the application again
    // replaces the removal.
    if map.get(&identifier).is_some_and(Value::is_null) {
        map.insert(identifier.clone(), Value::Object(Map::new()));
    }
    let entry = map
        .entry(identifier.clone())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(entry) = entry.as_object_mut() {
        entry
            .entry("folderName".to_owned())
            .or_insert_with(|| Value::String(identifier.clone()));
    }
    state.store().set_user_apps(&account.user_id, catalogue);

    // The original client names the order of the applications in the request
    // that follows, and the backend keeps the application in the order of the
    // home screen as soon as it is added.
    let mut order = state.store().app_order(&account.user_id);
    if !order
        .iter()
        .any(|named| named.eq_ignore_ascii_case(&identifier))
    {
        order.push(identifier.clone());
        state.store().set_app_order(&account.user_id, order);
    }

    json_response(
        StatusCode::OK,
        json!({ "success": true, "appID": identifier }),
    )
}

/// Handles `POST /apps/removeUserApp.php`.
///
/// The request names the application that the pilot removed.
pub(crate) async fn remove_user_app(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let body = match super::read_json_body(request).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(account) = auth::request_account(&state, &headers, &body) else {
        return unauthorized();
    };

    let identifier = read_application_id(&body);
    if identifier.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "missing_app_id" }),
        );
    }

    let mut catalogue = state.store().user_apps(&account.user_id);
    if let Some(map) = catalogue.as_object_mut() {
        map.remove(&identifier);
        // The application may live in the catalogue that the operator placed
        // down, so the removal is recorded against it.
        if state.store().catalogue_contains(&identifier) && !map.contains_key(&identifier) {
            map.insert(identifier.clone(), Value::Null);
        }
    }
    state.store().set_user_apps(&account.user_id, catalogue);

    let mut order = state.store().app_order(&account.user_id);
    order.retain(|entry| !entry.eq_ignore_ascii_case(&identifier));
    state.store().set_app_order(&account.user_id, order);

    json_response(
        StatusCode::OK,
        json!({ "success": true, "appID": identifier }),
    )
}

/// Handles `POST /stream/update.php`.
///
/// The request names the account and the device identity. The answer reports
/// the stream of the account.
pub(crate) async fn stream_update(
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

    let stream = stream_of(account.user_group);
    json_response(
        StatusCode::OK,
        json!({ "success": true, "stream": stream }),
    )
}

/// Handles `POST /version/checkVersion.php`.
///
/// The request carries the device identity in the query and the access token
/// as a bearer token. The answer names the group of the user, which selects
/// the repository stream.
pub(crate) async fn version_check(
    state: Arc<AppState>,
    headers: axum::http::HeaderMap,
    query: Option<String>,
) -> Response {
    let Some(token) = bearer_token(&headers) else {
        return unauthorized();
    };
    let Some(account) = state.store().account(&token) else {
        return unauthorized();
    };

    // The original binds an account to the identity of the installation that
    // reads it. The backend binds the identity that the request names when
    // the account has none.
    let account = if account.device_identity.is_empty() {
        let identity = super::query_value(query.as_deref(), "macEnt")
            .or_else(|| super::query_value(query.as_deref(), "macent"))
            .unwrap_or_default();
        state
            .store()
            .bind_device_identity(&token, &identity)
            .unwrap_or(account)
    } else {
        account
    };

    // The original answers the version check with the state of the device and
    // the group of the user. The launcher of efbX reads the same document and
    // it needs the fields of the update in it, so the backend writes them.
    let mut document = Map::new();
    document.insert("success".to_owned(), Value::Bool(true));
    document.insert("deviceKnown".to_owned(), Value::Bool(true));
    document.insert(
        "userGroup".to_owned(),
        Value::from(account.user_group),
    );
    let stream = stream_of(account.user_group);
    document.insert("stream".to_owned(), Value::String(stream.clone()));
    document.insert(
        "streamResolution".to_owned(),
        Value::String("authenticated".to_owned()),
    );
    document.insert(
        "latestVersion".to_owned(),
        Value::String(state.store().latest_version()),
    );
    document.insert(
        "downloadUrl".to_owned(),
        Value::String(state.store().updater_url()),
    );
    document.insert(
        "autoDownload".to_owned(),
        Value::String(state.store().updater_url()),
    );

    let mut response = json_response(StatusCode::OK, Value::Object(document));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// The stream that the group of the user selects.
pub(crate) fn stream_of(group: i64) -> String {
    match group {
        1 => "beta".to_owned(),
        2 => "alpha".to_owned(),
        3 => "dev".to_owned(),
        _ => "public".to_owned(),
    }
}

/// Reads the order of the applications from the body of a request.
fn read_order(body: &Value) -> Vec<String> {
    for name in ["appOrder", "order", "apps"] {
        let Some(value) = body.get(name) else {
            continue;
        };
        let Some(entries) = value.as_array() else {
            continue;
        };
        return entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => text.trim().to_owned(),
                Value::Object(map) => map
                    .get("id")
                    .or_else(|| map.get("appID"))
                    .map(super::integer_text)
                    .unwrap_or_default(),
                other => super::integer_text(other),
            })
            .filter(|entry| !entry.is_empty())
            .collect();
    }
    Vec::new()
}

/// Reads the identifier of an application from the body of a request.
fn read_application_id(body: &Value) -> String {
    for name in ["appID", "appId", "id", "repoId", "file"] {
        let Some(value) = body.get(name) else {
            continue;
        };
        let text = super::integer_text(value);
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

/// The revision of an order of the applications.
///
/// The original names the revision with a digest of sixty-four hexadecimal
/// characters.
fn revision_of(order: &[String]) -> String {
    let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
    for entry in order {
        for byte in entry.as_bytes() {
            digest ^= u64::from(*byte);
            digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
        }
        digest ^= 0xff;
        digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut text = format!("{digest:016x}");
    text.push_str(&format!("{:016x}", digest.rotate_left(17)));
    text.push_str(&format!("{:016x}", digest.rotate_left(33)));
    text.push_str(&format!("{:016x}", digest.rotate_left(49)));
    text
}

/// Removes the retired route manual from the catalogue of the store.
///
/// The original removes the entries whose identifier is `RMLITE` or whose
/// folder is `routemanuallite`.
pub(crate) fn remove_retired_applications(document: &mut Value) {
    let Some(root) = document.as_object_mut() else {
        return;
    };
    let Some(Value::Array(entries)) = root.get_mut("apps") else {
        return;
    };
    entries.retain(|entry| {
        let Some(item) = entry.as_object() else {
            return true;
        };
        let id = item
            .get("id")
            .map(super::integer_text)
            .unwrap_or_default();
        let folder = item
            .get("folderName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        !id.eq_ignore_ascii_case(RETIRED_APP_ID) && !folder.eq_ignore_ascii_case(RETIRED_APP_FOLDER)
    });
}

/// The answer of a request that carries no usable access code.
fn unauthorized() -> Response {
    no_store_json(
        StatusCode::UNAUTHORIZED,
        json!({ "error": "Invalid access token" }),
    )
}

#[cfg(test)]
mod tests {
    use super::{read_application_id, read_order, remove_retired_applications, revision_of};
    use serde_json::json;

    #[test]
    fn removes_the_retired_route_manual() {
        let mut document = json!({
            "apps": [
                { "id": "RMLITE", "folderName": "routemanuallite" },
                { "id": "rmlite", "folderName": "other" },
                { "id": "ebrief", "folderName": "ebrief" },
                { "id": "other", "folderName": "routemanuallite" },
                { "id": "routemanuallite", "folderName": "other" },
                "not-an-object"
            ]
        });
        remove_retired_applications(&mut document);
        let apps = document["apps"].as_array().expect("the applications");
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0]["id"], json!("ebrief"));
        assert_eq!(apps[1]["id"], json!("routemanuallite"));
        assert_eq!(apps[2], json!("not-an-object"));
    }

    #[test]
    fn reads_the_order_of_the_applications() {
        let body = json!({ "appOrder": ["a", "b"] });
        assert_eq!(read_order(&body), vec!["a".to_owned(), "b".to_owned()]);

        let body = json!({ "order": [{ "id": "42" }] });
        assert_eq!(read_order(&body), vec!["42".to_owned()]);

        assert!(read_order(&json!({})).is_empty());
    }

    #[test]
    fn reads_the_identifier_of_an_application() {
        assert_eq!(read_application_id(&json!({ "appID": "42" })), "42");
        assert_eq!(read_application_id(&json!({ "id": 42 })), "42");
        assert_eq!(read_application_id(&json!({})), "");
    }

    #[test]
    fn writes_a_revision_that_the_client_accepts() {
        let revision = revision_of(&["a".to_owned(), "b".to_owned()]);
        assert_eq!(revision.len(), 64);
        assert!(revision.bytes().all(|byte| byte.is_ascii_hexdigit()));
        // The revision changes with the order.
        assert_ne!(revision, revision_of(&["b".to_owned(), "a".to_owned()]));
    }
}
