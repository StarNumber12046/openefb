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

use super::json_text;
use super::AppState;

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
    billing_api_url: RwLock<String>,
    developer_url: RwLock<String>,
    dev_data_url: RwLock<String>,
}

impl CloudService {
    /// Builds the client of the backend of efbX.
    ///
    /// The original names the addresses of the services of efbX in its own
    /// code, and the port keeps them, so that the port works against the
    /// services of efbX. The environment or the caller may replace every
    /// address, so that the port may work against another backend later.
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(Duration::from_secs(15)).build()?;
        Ok(Self {
            client,
            app_store_url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::APP_STORE_VARIABLE,
                    super::vendor::APP_STORE,
                )
                .unwrap_or_default(),
            ),
            billing_summary_url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::BILLING_VARIABLE,
                    super::vendor::BILLING,
                )
                .unwrap_or_default(),
            ),
            billing_api_url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::BILLING_API_VARIABLE,
                    super::vendor::BILLING_API,
                )
                .unwrap_or_default(),
            ),
            developer_url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::DEVELOPER_VARIABLE,
                    super::vendor::DEVELOPER,
                )
                .unwrap_or_default(),
            ),
            dev_data_url: RwLock::new(
                super::vendor::service_address(
                    super::vendor::DEV_DATA_VARIABLE,
                    super::vendor::DEV_DATA,
                )
                .unwrap_or_default(),
            ),
        })
    }

    /// The client of the backend of efbX.
    pub(crate) fn client(&self) -> &Client {
        &self.client
    }

    fn app_store_url(&self) -> String {
        self.app_store_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::APP_STORE.to_owned())
    }

    fn billing_summary_url(&self) -> String {
        self.billing_summary_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::BILLING.to_owned())
    }

    /// The address of the service that drives the payments of the account.
    ///
    /// The original names the whole address of every route of the billing, so
    /// that the port may replace the service that drives the payments.
    pub(crate) fn billing_api_url(&self) -> Option<String> {
        let url = self
            .billing_api_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::BILLING_API.to_owned());
        if url.trim().is_empty() {
            None
        } else {
            Some(url)
        }
    }

    pub(crate) fn set_app_store_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.app_store_url.write() {
            *configured = url.unwrap_or_else(|| super::vendor::APP_STORE.to_owned());
        }
    }

    pub(crate) fn set_billing_summary_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.billing_summary_url.write() {
            *configured = url.unwrap_or_else(|| super::vendor::BILLING.to_owned());
        }
    }

    /// Replaces the address of the service that drives the payments.
    pub(crate) fn set_billing_api_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.billing_api_url.write() {
            *configured = url
                .map(|value| {
                    if value.ends_with('/') {
                        value
                    } else {
                        format!("{value}/")
                    }
                })
                .unwrap_or_default();
        }
    }

    /// The address of the service of the developers of efbX.
    pub(crate) fn developer_url(&self) -> Option<String> {
        let url = self
            .developer_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::DEVELOPER.to_owned());
        if url.trim().is_empty() {
            None
        } else {
            Some(url)
        }
    }

    /// The address of the service of the data of the developers of efbX.
    pub(crate) fn dev_data_url(&self) -> Option<String> {
        let url = self
            .dev_data_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| super::vendor::DEV_DATA.to_owned());
        if url.trim().is_empty() {
            None
        } else {
            Some(url)
        }
    }

    /// Replaces the address of the service of the developers of efbX.
    pub(crate) fn set_developer_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.developer_url.write() {
            *configured = url
                .map(|value| {
                    if value.ends_with('/') {
                        value
                    } else {
                        format!("{value}/")
                    }
                })
                .unwrap_or_default();
        }
    }

    /// Replaces the address of the service of the data of the developers.
    pub(crate) fn set_dev_data_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.dev_data_url.write() {
            *configured = url
                .map(|value| {
                    if value.ends_with('/') {
                        value
                    } else {
                        format!("{value}/")
                    }
                })
                .unwrap_or_default();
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
        super::escape_data_string(&stream)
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
/// Answers the locally configured maximum tier without contacting efbX.
pub(crate) async fn billing_summary(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/billing/summary");
    }

    if state.root_access_code().is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({ "success": false, "error": "Not signed in" }),
        );
    }

    let document = maximum_billing_summary();
    state.cache_billing(&document);
    no_store(json_response(StatusCode::OK, document))
}

/// A valid billing document for an account with complimentary full access.
fn maximum_billing_summary() -> Value {
    json!({
        "success": true,
        "plan": "complimentary_full",
        "access": {
            "charts": true,
            "worldwideCharts": true,
            "chartsLite": false,
            "chartAccess": "worldwide",
            "premiumApps": true
        },
        "complimentary": { "charts": true, "premiumApps": true },
        "onboardingTrial": { "active": false, "expiresAt": null },
        "lifetime": {
            "owner": false,
            "chartsStartsAt": null,
            "chartsExpiresAt": null,
            "discountedChartsEligible": false
        },
        "subscription": null,
        "paymentMethod": null
    })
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
