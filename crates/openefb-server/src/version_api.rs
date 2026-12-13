//! The version route of the connector.
//!
//! `GET /efbx/version` asks the efbX backend for the version of the
//! account and publishes the answer together with the installed version and
//! the stream that the shell was loaded for. The frontend uses the document
//! to warn the pilot when the installed shell and the entitled stream do not
//! match.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{Map, Value};

use super::account_session::VersionCheckFailure;
use super::frontend_api::unknown_post_endpoint;
use super::AppState;

/// The response of `GET /efbx/version`.
pub(crate) async fn version(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/version");
    }

    let installed_version = state.installed_version();
    let Some(service) = state.account_session_service() else {
        return version_exception(&installed_version, "the session service is not available");
    };
    let Some(session) = state.verified_account_session() else {
        return version_exception(
            &installed_version,
            "no verified account session is available",
        );
    };

    let body = match service
        .version_check(&session, Some(installed_version.as_str()))
        .await
    {
        Ok(body) => body,
        Err(failure) => return version_failure(&installed_version, failure),
    };

    // The original publishes the answer of the backend unchanged when the
    // backend did not write a document that it could read.
    let Ok(payload) = serde_json::from_str::<Value>(&body) else {
        state.set_user_group(-1);
        return text_response(StatusCode::OK, &body);
    };
    let Some(mut document) = payload.as_object().cloned() else {
        state.set_user_group(-1);
        return text_response(StatusCode::OK, &body);
    };

    let user_group = document.get("userGroup").and_then(|value| match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    });
    let max_user_group = document.get("maxUserGroup").and_then(|value| match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    });
    let stream_selection_verified = document
        .get("streamResolution")
        .and_then(Value::as_str)
        .is_some_and(|value| value.eq_ignore_ascii_case("authenticated"));

    let loaded_shell_stream = state
        .loaded_shell_stream()
        .unwrap_or_else(|| "unknown".to_owned());
    let selected_stream = if stream_selection_verified {
        user_group.map(stream_name_for_group)
    } else {
        None
    };
    let max_entitled_stream = if stream_selection_verified {
        max_user_group.map(stream_name_for_group)
    } else {
        None
    };
    let loaded_shell_stream_known = !loaded_shell_stream.trim().is_empty()
        && !loaded_shell_stream.eq_ignore_ascii_case("unknown");
    let stream_matches_selection = match (selected_stream.as_deref(), loaded_shell_stream_known) {
        (Some(selected), true) => Some(selected.eq_ignore_ascii_case(loaded_shell_stream.trim())),
        _ => None,
    };

    document.insert(
        "installedVersion".to_owned(),
        Value::String(installed_version.clone()),
    );
    document.insert(
        "loadedShellStream".to_owned(),
        Value::String(loaded_shell_stream.clone()),
    );
    document.insert(
        "selectedStream".to_owned(),
        selected_stream.map(Value::String).unwrap_or(Value::Null),
    );
    document.insert(
        "maxEntitledStream".to_owned(),
        max_entitled_stream
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    document.insert(
        "streamSelectionVerified".to_owned(),
        Value::Bool(stream_selection_verified),
    );
    document.insert(
        "streamMatchesSelection".to_owned(),
        stream_matches_selection
            .map(Value::Bool)
            .unwrap_or(Value::Null),
    );
    document.insert(
        "streamMismatch".to_owned(),
        Value::Bool(stream_matches_selection == Some(false)),
    );

    // The original publishes the group of the account in the simulator
    // status.
    if let Some(group) = user_group {
        state.set_user_group(group);
    } else {
        state.set_user_group(-1);
    }

    let mut response = json_response(Value::Object(document));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The name of the stream of a group.
///
/// The original maps the groups `1`, `2` and `3` to the streams `beta`,
/// `alpha` and `dev` and every other group to `public`.
fn stream_name_for_group(group: i64) -> String {
    match group {
        1 => "beta".to_owned(),
        2 => "alpha".to_owned(),
        3 => "dev".to_owned(),
        _ => "public".to_owned(),
    }
}

/// The answer of the original connector when the backend rejects the check.
///
/// The original mirrors the status of the backend and publishes its body.
fn version_failure(installed_version: &str, failure: VersionCheckFailure) -> Response {
    let mut document = Map::new();
    document.insert("success".to_owned(), Value::Bool(false));
    document.insert(
        "currentVersion".to_owned(),
        Value::String(installed_version.to_owned()),
    );
    document.insert(
        "error".to_owned(),
        Value::String("version_check_failed".to_owned()),
    );
    document.insert("details".to_owned(), Value::String(failure.body.clone()));

    let status = failure
        .status
        .and_then(|status| StatusCode::from_u16(status.as_u16()).ok())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = json_response(Value::Object(document));
    *response.status_mut() = status;
    response
}

/// The answer of the original connector when the check could not run.
fn version_exception(installed_version: &str, details: &str) -> Response {
    let mut document = Map::new();
    document.insert("success".to_owned(), Value::Bool(false));
    document.insert(
        "currentVersion".to_owned(),
        Value::String(installed_version.to_owned()),
    );
    document.insert("error".to_owned(), Value::String("exception".to_owned()));
    document.insert("details".to_owned(), Value::String(details.to_owned()));

    let mut response = json_response(Value::Object(document));
    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    response
}

/// A JSON response with the content type of the original connector.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A response that publishes the answer of the backend unchanged.
fn text_response(status: StatusCode, body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}
