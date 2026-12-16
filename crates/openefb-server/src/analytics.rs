//! The usage of the applications of the pilot.
//!
//! `POST /efbx/analytics/app-active` tells the connector which application of
//! efbX the pilot opened. The original only counts the time of the application
//! when the pilot agreed to the collection of the usage in
//! `PrivacyConsent.json`, and the counters leave the connector only when it
//! stops.
//!
//! The port keeps the counters of the usage in the state of the server and
//! never sends them anywhere, so that the port never reports the behaviour of
//! the pilot to a service of efbX.

use std::sync::Mutex;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::AppState;

/// The largest body that the route accepts.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The counters of the usage of the applications.
///
/// The original keeps the counters in static fields of the connector.
#[derive(Default)]
pub(crate) struct Usage {
    /// The application that the pilot uses now.
    current: Mutex<Option<String>>,
    /// The number of the openings of every application.
    opens: Mutex<Vec<(String, u64)>>,
}

impl Usage {
    /// Records that the pilot opened an application.
    ///
    /// The original counts the opening of an application only when the
    /// frontend names the opening in the field `source`.
    pub(crate) fn record(&self, bucket: Option<&str>, counts_as_open: bool) {
        let Ok(mut current) = self.current.lock() else {
            return;
        };
        let next = bucket.map(str::to_owned);
        if *current == next {
            return;
        }
        *current = next.clone();
        let Some(bucket) = next else {
            return;
        };
        if !counts_as_open {
            return;
        }
        let Ok(mut opens) = self.opens.lock() else {
            return;
        };
        if let Some(entry) = opens.iter_mut().find(|(name, _)| name == &bucket) {
            entry.1 = entry.1.saturating_add(1);
            return;
        }
        opens.push((bucket, 1));
    }

    /// The application that the pilot uses now.
    #[allow(dead_code)]
    pub(crate) fn current(&self) -> Option<String> {
        self.current.lock().ok().and_then(|current| current.clone())
    }
}

/// Answers `POST /efbx/analytics/app-active`.
///
/// The original only serves the route to a request that comes from the
/// connector itself, and it only counts the usage when the pilot agreed to
/// the collection of it.
pub(crate) async fn app_active(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/analytics/app-active");
    }

    if !super::local_preferences::same_origin(&headers, &request) {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
            }),
        );
    }

    if !aggregate_usage_enabled(&state) {
        return json_response(StatusCode::OK, json!({ "success": true }));
    }

    let body = match super::frontend_api::read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };

    let input: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                }),
            )
        }
    };

    let app_signal = input
        .get("appID")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let counts_as_open = match input.get("source").and_then(Value::as_str) {
        None | Some("openApp") | Some("appSwitcher") => true,
        Some(_) => false,
    };

    let bucket = resolve_usage_app_bucket(&state, app_signal);
    state.usage.record(bucket.as_deref(), counts_as_open);

    json_response(StatusCode::OK, json!({ "success": true }))
}

/// Whether the pilot agreed to the collection of the usage.
///
/// The original reads the consent of the privacy of the file
/// `PrivacyConsent.json` of the data of the account.
fn aggregate_usage_enabled(state: &AppState) -> bool {
    let Some(path) = state.app_data.privacy_consent_path() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(document) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    document
        .get("aggregateUsage")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The name of the folder of the application that the frontend named.
///
/// The original looks for the application in the catalogue of the
/// applications, by its identifier or by its folder, and it only counts an
/// application whose folder holds between one and twenty-four characters of
/// the letters, the digits, the dash and the underline.
fn resolve_usage_app_bucket(state: &AppState, app_signal: &str) -> Option<String> {
    if app_signal.is_empty() {
        return None;
    }
    let entry = state.app_catalogue.entries().into_iter().find(|entry| {
        entry.id.eq_ignore_ascii_case(app_signal)
            || entry.folder_name.eq_ignore_ascii_case(app_signal)
    })?;
    let bucket = entry.folder_name.to_lowercase();
    if is_usage_app_id(&bucket) {
        Some(bucket)
    } else {
        None
    }
}

/// Whether the name of the folder of an application may be counted.
///
/// The original accepts the names of one to twenty-four characters of the
/// small letters, the digits, the dash and the underline.
fn is_usage_app_id(bucket: &str) -> bool {
    !bucket.is_empty()
        && bucket.len() <= 24
        && bucket.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '_'
                || character == '-'
        })
}

/// A JSON response of the route.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{is_usage_app_id, Usage};

    #[test]
    fn accepts_the_names_of_the_folders_of_the_original() {
        // The original writes the name of the folder in small letters before
        // it compares it with its pattern.
        assert!(is_usage_app_id("ebrief"));
        assert!(is_usage_app_id("efb_files_1"));
        assert!(!is_usage_app_id(""));
        assert!(!is_usage_app_id("EBrief"));
        assert!(!is_usage_app_id("a".repeat(25).as_str()));
    }

    #[test]
    fn counts_the_openings_of_the_applications() {
        let usage = Usage::default();
        usage.record(Some("ebrief"), true);
        usage.record(Some("ebrief"), true);
        assert_eq!(usage.current(), Some("ebrief".to_owned()));
    }
}
