//! The cloud routes of the connector.
//!
//! `/efbx/apps/catalogue` and `/efbx/billing/summary` are proxies of the
//! efbX backend. The original connector creates a client for every request,
//! forwards the status of the backend and only changes the body of the
//! catalogue of the application store.

use std::sync::RwLock;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};

use super::AppState;

/// The catalogue of the application store of efbX.
const APP_STORE_URL: &str = "https://efbx.io/php/getAppStoreData.php";

/// The summary of the billing account of efbX.
const BILLING_SUMMARY_URL: &str = "https://api2.efbx.io/billing/summary-paddle.php";

/// The identifier of the retired application of the route manual.
const RETIRED_APP_ID: &str = "RMLITE";

/// The folder of the retired application of the route manual.
const RETIRED_APP_FOLDER: &str = "routemanuallite";

/// The client and the endpoints of the efbX backend.
///
/// The endpoints are configurable so that the tests can point the routes at
/// a mock backend.
pub(crate) struct CloudService {
    client: Client,
    app_store_url: RwLock<String>,
    billing_summary_url: RwLock<String>,
}

impl CloudService {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(Duration::from_secs(15)).build()?;
        Ok(Self {
            client,
            app_store_url: RwLock::new(APP_STORE_URL.to_owned()),
            billing_summary_url: RwLock::new(BILLING_SUMMARY_URL.to_owned()),
        })
    }

    fn app_store_url(&self) -> String {
        self.app_store_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| APP_STORE_URL.to_owned())
    }

    fn billing_summary_url(&self) -> String {
        self.billing_summary_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| BILLING_SUMMARY_URL.to_owned())
    }

    pub(crate) fn set_app_store_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.app_store_url.write() {
            *configured = url.unwrap_or_else(|| APP_STORE_URL.to_owned());
        }
    }

    pub(crate) fn set_billing_summary_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.billing_summary_url.write() {
            *configured = url.unwrap_or_else(|| BILLING_SUMMARY_URL.to_owned());
        }
    }
}

/// The response of `GET /efbx/apps/catalogue`.
///
/// The original asks the application store of efbX for the catalogue of the
/// stream of the account and removes the retired route manual from the
/// answer.
pub(crate) async fn app_catalogue(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/catalogue");
    }

    let Some(token) = state.social_access_token() else {
        return no_store(json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Not signed in" }),
        ));
    };

    let Some(stream) = state.app_stream().await else {
        return no_store(json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "App catalogue unavailable" }),
        ));
    };

    let service = &state.cloud;
    let url = format!(
        "{}?stream={}",
        service.app_store_url(),
        escape_data_string(&stream)
    );
    let response = service.client.get(url).bearer_auth(token).send().await;
    let Ok(response) = response else {
        return no_store(json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "App catalogue unavailable" }),
        ));
    };

    let status = response.status();
    let bytes = response.bytes().await.unwrap_or_default();
    let mut body = bytes.to_vec();
    if status.is_success() {
        // The original parses the answer of the store. A document that is
        // not a JSON object is a failure of the route.
        let Ok(mut document) = serde_json::from_slice::<Value>(&body) else {
            return no_store(json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "App catalogue unavailable" }),
            ));
        };
        remove_retired_applications(&mut document);
        body = serde_json::to_vec(&document).unwrap_or(body);
    }

    no_store(raw_json_response(status, body))
}

/// The response of `GET /efbx/billing/summary`.
///
/// The original asks the backend for the summary of the billing account and
/// caches the answer in the settings of the account.
pub(crate) async fn billing_summary(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/summary");
    }

    let Some(code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    };

    let service = &state.cloud;
    let response = service
        .client
        .get(service.billing_summary_url())
        .bearer_auth(code)
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "success": false, "error": error.to_string() }),
            );
        }
    };

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if status.is_success() {
        if let Ok(document) = serde_json::from_str::<Value>(&text) {
            if document.is_object() {
                state.cache_billing(&document);
            }
        }
    }

    raw_json_response(status, text.into_bytes())
}

/// Removes the retired route manual from the catalogue of the store.
fn remove_retired_applications(document: &mut Value) {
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
        let id = json_text(item.get("id"));
        let folder = json_text(item.get("folderName"));
        !id.eq_ignore_ascii_case(RETIRED_APP_ID) && !folder.eq_ignore_ascii_case(RETIRED_APP_FOLDER)
    });
}

/// The text of a JSON value.
///
/// Newtonsoft returns the raw text of a string and the JSON text of every
/// other value.
pub(crate) fn json_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Escapes a value the way `Uri.EscapeDataString` does.
///
/// Everything but the unreserved characters of RFC 3986 is percent encoded.
fn escape_data_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(*byte as char);
            }
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
}

/// A JSON response of the cloud routes.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    raw_json_response(status, body)
}

/// A response that forwards the body of the backend.
fn raw_json_response(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Marks a response of the route of the application store as private.
///
/// The original sets the header before it writes the body, so every answer
/// of the route carries it.
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::{escape_data_string, json_text, remove_retired_applications};
    use serde_json::json;

    #[test]
    fn escapes_the_values_that_the_original_escapes() {
        assert_eq!(escape_data_string("public"), "public");
        assert_eq!(escape_data_string("a b"), "a%20b");
        assert_eq!(escape_data_string("a/b"), "a%2Fb");
        assert_eq!(escape_data_string("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn reads_the_text_of_a_json_value() {
        assert_eq!(json_text(Some(&json!("RMLITE"))), "RMLITE");
        assert_eq!(json_text(Some(&json!(7))), "7");
        assert_eq!(json_text(Some(&json!(null))), "");
        assert_eq!(json_text(None), "");
    }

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
        // The original only removes the entries whose identifier is `RMLITE`
        // or whose folder is `routemanuallite`.
        assert_eq!(apps.len(), 3);
        assert_eq!(apps[0]["id"], json!("ebrief"));
        assert_eq!(apps[1]["id"], json!("routemanuallite"));
        assert_eq!(apps[2], json!("not-an-object"));
    }
}
