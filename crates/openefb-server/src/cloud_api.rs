//! The cloud routes of the connector.
//!
//! `/efbx/apps/catalogue` and `/efbx/billing/summary` are proxies of the
//! efbX backend. The original connector creates a client for every request,
//! forwards the status of the backend and only changes the body of the
//! catalogue of the application store.

use std::sync::RwLock;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};
use url::Url;

use super::account_client::{transport_failure, APP_STORE_PATH};
use super::json_text;
use super::origin::{OriginBase, OriginConfig, OriginError, OriginGroup};
use super::AppState;

/// The summary of the billing account.
const BILLING_SUMMARY_PATH: &str = "/billing/summary-paddle.php";

/// The identifier of the retired application of the route manual.
const RETIRED_APP_ID: &str = "RMLITE";

/// The folder of the retired application of the route manual.
const RETIRED_APP_FOLDER: &str = "routemanuallite";

/// The client for the application-store and billing origins.
///
/// A missing origin disables the dependent route. The service never falls
/// back to another origin.
pub(crate) struct CloudService {
    client: Client,
    origins: OriginConfig,
    app_store_override: RwLock<Option<String>>,
    billing_summary_override: RwLock<Option<String>>,
    billing_api_override: RwLock<Option<String>>,
    developer_override: RwLock<Option<String>>,
    dev_data_override: RwLock<Option<String>>,
}

impl CloudService {
    pub(crate) fn new(origins: OriginConfig) -> Result<Self, reqwest::Error> {
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            client,
            origins,
            app_store_override: RwLock::new(None),
            billing_summary_override: RwLock::new(None),
            billing_api_override: RwLock::new(None),
            developer_override: RwLock::new(None),
            dev_data_override: RwLock::new(None),
        })
    }

    /// The client of the backend of efbX.
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    fn app_store_url(&self) -> Result<Url, OriginError> {
        match self.override_url(&self.app_store_override, OriginGroup::AccountWeb)? {
            Some(url) => Ok(url),
            None => self
                .origins
                .endpoint(OriginGroup::AccountWeb, APP_STORE_PATH),
        }
    }

    fn billing_summary_url(&self) -> Result<Url, OriginError> {
        match self.override_url(&self.billing_summary_override, OriginGroup::Billing)? {
            Some(url) => Ok(url),
            None => self
                .origins
                .endpoint(OriginGroup::Billing, BILLING_SUMMARY_PATH),
        }
    }

    /// The address of the service that drives the payments of the account.
    pub(crate) fn billing_api_url(&self) -> Option<String> {
        if let Ok(Some(url)) =
            self.override_url(&self.billing_api_override, OriginGroup::Billing)
        {
            return Some(folder_url(url));
        }
        self.origins
            .endpoint(OriginGroup::Billing, "/billing/")
            .ok()
            .map(folder_url)
    }

    pub(crate) fn set_app_store_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.app_store_override.write() {
            *configured = url.filter(|value| !value.trim().is_empty());
        }
    }

    pub(crate) fn set_billing_summary_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.billing_summary_override.write() {
            *configured = url.filter(|value| !value.trim().is_empty());
        }
    }

    /// Replaces the address of the service that drives the payments.
    pub(crate) fn set_billing_api_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.billing_api_override.write() {
            *configured = url.filter(|value| !value.trim().is_empty());
        }
    }

    /// The address of the service of the developers of efbX.
    pub(crate) fn developer_url(&self) -> Option<String> {
        if let Ok(Some(url)) =
            self.override_url(&self.developer_override, OriginGroup::AccountApi)
        {
            return Some(folder_url(url));
        }
        self.origins
            .endpoint(OriginGroup::AccountApi, "/developer/")
            .ok()
            .map(folder_url)
    }

    /// The address of the service of the data of the developers of efbX.
    pub(crate) fn dev_data_url(&self) -> Option<String> {
        if let Ok(Some(url)) =
            self.override_url(&self.dev_data_override, OriginGroup::AccountWeb)
        {
            return Some(folder_url(url));
        }
        self.origins
            .endpoint(OriginGroup::AccountWeb, "/data/")
            .ok()
            .map(folder_url)
    }

    /// Replaces the address of the service of the developers of efbX.
    pub(crate) fn set_developer_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.developer_override.write() {
            *configured = url.filter(|value| !value.trim().is_empty());
        }
    }

    /// Replaces the address of the service of the data of the developers.
    pub(crate) fn set_dev_data_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.dev_data_override.write() {
            *configured = url.filter(|value| !value.trim().is_empty());
        }
    }

    fn override_url(
        &self,
        value: &RwLock<Option<String>>,
        group: OriginGroup,
    ) -> Result<Option<Url>, OriginError> {
        let Some(value) = value.read().ok().and_then(|value| value.clone()) else {
            return Ok(None);
        };
        OriginBase::parse(group, &value, self.origins.profile())
            .map(|base| Some(base.url().clone()))
    }
}

fn folder_url(mut url: Url) -> String {
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    url.to_string()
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
    let Ok(mut url) = service.app_store_url() else {
        return no_store(json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "App catalogue unavailable" }),
        ));
    };
    url.set_query(Some(&format!(
        "stream={}",
        super::escape_data_string(&stream)
    )));
    let started = Instant::now();
    let origin = service
        .origins
        .get(OriginGroup::AccountWeb)
        .map(|base| base.origin())
        .unwrap_or_default();
    let response = service.client.get(url).bearer_auth(token).send().await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::debug!(
                group = %OriginGroup::AccountWeb,
                origin = %origin,
                path = APP_STORE_PATH,
                duration_ms = started.elapsed().as_millis() as u64,
                failure_class = transport_failure(&error),
                "The application-store request failed"
            );
            return no_store(json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "App catalogue unavailable" }),
            ));
        }
    };

    let status = response.status();
    tracing::debug!(
        group = %OriginGroup::AccountWeb,
        origin = %origin,
        path = APP_STORE_PATH,
        status = status.as_u16(),
        duration_ms = started.elapsed().as_millis() as u64,
        failure_class = if status.is_success() { "none" } else { "http_status" },
        "The application-store request completed"
    );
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
    let Ok(url) = service.billing_summary_url() else {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "success": false, "error": "Billing origin is not configured" }),
        );
    };
    let started = Instant::now();
    let origin = service
        .origins
        .get(OriginGroup::Billing)
        .map(|base| base.origin())
        .unwrap_or_default();
    let response = service.client.get(url).bearer_auth(code).send().await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            tracing::debug!(
                group = %OriginGroup::Billing,
                origin = %origin,
                path = BILLING_SUMMARY_PATH,
                duration_ms = started.elapsed().as_millis() as u64,
                failure_class = transport_failure(&error),
                "The billing-summary request failed"
            );
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "success": false, "error": error.to_string() }),
            );
        }
    };

    let status = response.status();
    tracing::debug!(
        group = %OriginGroup::Billing,
        origin = %origin,
        path = BILLING_SUMMARY_PATH,
        status = status.as_u16(),
        duration_ms = started.elapsed().as_millis() as u64,
        failure_class = if status.is_success() { "none" } else { "http_status" },
        "The billing-summary request completed"
    );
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
    use super::remove_retired_applications;
    use crate::escape_data_string;
    use serde_json::json;

    #[test]
    fn escapes_the_values_that_the_original_escapes() {
        assert_eq!(escape_data_string("public"), "public");
        assert_eq!(escape_data_string("a b"), "a%20b");
        assert_eq!(escape_data_string("a/b"), "a%2Fb");
        assert_eq!(escape_data_string("a-b_c.d~e"), "a-b_c.d~e");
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
