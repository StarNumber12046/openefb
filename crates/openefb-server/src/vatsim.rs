//! The connection of the account of efbX and the connection of VATSIM.
//!
//! The original connector answers four routes of the sign-in:
//!
//! - `POST /auth` keeps the access code of the account and starts the
//!   application again,
//! - `POST /oauth/vatsim/validate` checks the access token of VATSIM and
//!   keeps the profile of the pilot,
//! - `POST /oauth/vatsim/refresh` renews the access token of VATSIM,
//! - `POST /efbx/vatsim/disconnect` forgets the connection of VATSIM.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the sign-in at the line
//! 12453, the validation at the line 29157, the renewal at the line 29220 and
//! the disconnection at the line 44827.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{Map, Value};

use super::settings_file::SettingsFile;
use super::AppState;

/// The largest body that the routes of the sign-in accept.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Answers `POST /auth`.
///
/// The original keeps the access code of the account in the root of the
/// settings document and starts the application again, so that the new access
/// code is used by the session of the account.
pub(crate) async fn sign_in(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/auth");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return text_response(StatusCode::BAD_REQUEST, "Invalid JSON format."),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return text_response(StatusCode::BAD_REQUEST, "Invalid JSON format.");
    };
    let Some(payload) = document.as_object() else {
        return text_response(StatusCode::BAD_REQUEST, "Invalid JSON format.");
    };
    // The original reads the body as a dictionary of texts, so that a value
    // of another kind makes the reading fail.
    let mut values: Map<String, Value> = Map::new();
    for (key, value) in payload {
        match value {
            Value::String(text) => {
                values.insert(key.clone(), Value::String(text.clone()));
            }
            Value::Null => {
                values.insert(key.clone(), Value::Null);
            }
            _ => return text_response(StatusCode::BAD_REQUEST, "Invalid JSON format."),
        }
    }

    let token = values
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty());
    let Some(token) = token else {
        return text_response(StatusCode::BAD_REQUEST, "Missing 'token' in JSON.");
    };

    let remember = values
        .get("remember")
        .and_then(Value::as_str)
        .map(|value| {
            value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("1")
                || value.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false);
    let refresh_token = values
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty());

    let Some(settings_path) = state.app_data.settings_path() else {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The settings of efbX could not be found.",
        );
    };
    let mut settings = match SettingsFile::read(&settings_path) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(?error, "the efbX settings file could not be read");
            return text_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The settings of efbX could not be read.",
            );
        }
    };
    let root = settings
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(root) = root.as_object_mut() else {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The settings of efbX could not be read.",
        );
    };
    root.insert("accessCode".to_owned(), Value::String(token.to_owned()));
    if let Some(refresh_token) = refresh_token {
        if remember {
            root.insert(
                "refreshToken".to_owned(),
                Value::String(refresh_token.to_owned()),
            );
            root.insert("temp_refreshToken".to_owned(), Value::String(String::new()));
        } else {
            root.insert(
                "temp_refreshToken".to_owned(),
                Value::String(refresh_token.to_owned()),
            );
            root.insert("refreshToken".to_owned(), Value::String(String::new()));
        }
    }
    if let Err(error) = SettingsFile::write(&settings_path, &Value::Object(settings)) {
        tracing::warn!(?error, "the efbX settings file could not be written");
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The settings of efbX could not be written.",
        );
    }

    // The original starts the application again, so that the session of the
    // account uses the new access code.
    state.gui.request_restart();
    text_response(StatusCode::OK, "Access token saved. Restarting app...")
}

/// Forwards `POST /efbx/cloud/signin` and `POST /efbx/cloud/signup` to the
/// configured `OPENEFB_CLOUD_ORIGIN` backend so the login page stays
/// same-origin without cross-origin requests.
pub(crate) async fn cloud_auth(
    method: Method,
    request: Request,
    upstream_path: &str,
    route: &str,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint(route);
    }

    let Some(origin) = super::vendor::cloud_origin() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "OPENEFB_CLOUD_ORIGIN is not configured." }),
        );
    };

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": "Invalid request body." }),
            );
        }
    };

    let url = format!("{}{upstream_path}", origin.trim_end_matches('/'));
    let response = match reqwest::Client::new()
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(bytes.to_vec())
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(%error, %url, "failed to reach OpenEFB cloud backend");
            return json_response(
                StatusCode::BAD_GATEWAY,
                serde_json::json!({ "error": "Unable to reach OpenEFB backend." }),
            );
        }
    };

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("text/plain")
        .to_owned();
    let body = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(_) => {
            return json_response(
                StatusCode::BAD_GATEWAY,
                serde_json::json!({ "error": "Unable to read response from OpenEFB backend." }),
            );
        }
    };

    let mut answer = Response::new(Body::from(body));
    *answer.status_mut() = status;
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        answer.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    answer
}

/// Answers `POST /oauth/vatsim/validate`.
///
/// The original asks the service of VATSIM for the profile of the pilot and
/// keeps the profile with the connection of the account.
pub(crate) async fn validate(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/oauth/vatsim/validate");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return unexpected_error(&error.to_string()),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return unexpected_error("the request body was not valid JSON");
    };
    let Some(payload) = document.as_object() else {
        return unexpected_error("the request body was not a JSON object");
    };
    let access_token = payload
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty());
    let Some(access_token) = access_token else {
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "valid": false,
                "error": "missing_access_token",
            }),
        );
    };

    let account = state.api_access.signed_in_account();
    match state.oauth.user(access_token).await {
        Ok(user) => {
            state
                .oauth
                .store(account.as_deref(), None, None, Some(&user));
            state.presence_signal.request();
            json_response(
                StatusCode::OK,
                serde_json::json!({
                    "valid": true,
                    "user": user,
                }),
            )
        }
        Err(_) => json_response(StatusCode::OK, serde_json::json!({ "valid": false })),
    }
}

/// Answers `POST /oauth/vatsim/refresh`.
///
/// The original renews the access token of VATSIM with the refresh token of
/// the pilot. When the renewal fails, the original forgets the connection of
/// VATSIM.
pub(crate) async fn refresh(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/oauth/vatsim/refresh");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => return unexpected_error(&error.to_string()),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return unexpected_error("the request body was not valid JSON");
    };
    let Some(payload) = document.as_object() else {
        return unexpected_error("the request body was not a JSON object");
    };
    let refresh_token = payload
        .get("refreshToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty());
    let Some(refresh_token) = refresh_token else {
        return json_response(
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "success": false,
                "error": "missing_refresh_token",
            }),
        );
    };

    let account = state.api_access.signed_in_account();
    let (access_token, new_refresh_token) = match state.oauth.refresh(refresh_token).await {
        Ok(tokens) => tokens,
        Err(error) => {
            tracing::warn!(%error, "the VATSIM token could not be renewed");
            state.oauth.clear_connection(account.as_deref());
            state.presence_signal.request();
            return json_response(
                StatusCode::OK,
                serde_json::json!({
                    "success": false,
                    "error": "refresh_failed",
                    "cleared": true,
                }),
            );
        }
    };

    state.oauth.store(
        account.as_deref(),
        Some(&access_token),
        Some(&new_refresh_token),
        None,
    );
    let user = state.oauth.user(&access_token).await.ok();
    if let Some(user) = user.as_ref() {
        state
            .oauth
            .store(account.as_deref(), None, None, Some(user));
    }
    state.presence_signal.request();
    json_response(
        StatusCode::OK,
        serde_json::json!({
            "success": true,
            "accessToken": access_token,
            "refreshToken": new_refresh_token,
            "user": user,
        }),
    )
}

/// Answers `POST /efbx/vatsim/disconnect`.
///
/// The original forgets the connection of VATSIM of the account.
pub(crate) async fn disconnect(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/vatsim/disconnect");
    }
    let account = state.api_access.signed_in_account();
    state.oauth.clear_connection(account.as_deref());
    state.presence_signal.request();
    json_response(
        StatusCode::OK,
        serde_json::json!({
            "success": true,
            "connected": false,
        }),
    )
}

/// The answer of the original for a failure that it did not expect.
fn unexpected_error(details: &str) -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        serde_json::json!({
            "valid": false,
            "error": "unexpected_error",
            "details": details,
        }),
    )
}

/// A JSON response of the routes.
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

/// A text response of the routes.
fn text_response(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}
