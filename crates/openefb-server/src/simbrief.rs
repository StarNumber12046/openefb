//! The plan of SimBrief that the connector holds.
//!
//! The original connector downloads the plan of the pilot from SimBrief when
//! the frontend asks for a refresh and keeps it in a static field. The
//! frontend reads the plan again from the connector, the route of the import
//! into the electronic flight bag of the Fenix aircraft reads it from there
//! as well, and the route that restarts the tracked flight compares the plan
//! that it holds with the plan that the request names.
//!
//! The service of SimBrief is public, so the port can talk to it without the
//! backend of efbX. Only the account of SimBrief comes from the settings of
//! the pilot.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use tokio::sync::OnceCell;

use super::frontend_api::read_body;
use super::settings_file::SettingsFile;
use super::AppState;

/// The address of the service of SimBrief.
pub(crate) const SIMBRIEF_FETCHER_URL: &str = "https://www.simbrief.com/api/xml.fetcher.php";

/// The largest body that the route of the refresh accepts.
///
/// The original reads the body of the refresh without a limit, but the body
/// only carries two small fields.
const MAX_REFRESH_BODY_BYTES: usize = 64 * 1024;

/// The timeout of one request to the service of SimBrief.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The pause between two attempts of a request to the service of SimBrief.
const RETRY_DELAY: Duration = Duration::from_millis(500);

/// The plan of SimBrief that the connector holds.
#[derive(Clone, Debug)]
pub(crate) struct SimBriefPlan {
    /// The plan in the format of SimBrief.
    pub plan: Value,
    /// The plan in the format of XML.
    pub xml: String,
    /// The account of SimBrief that the plan belongs to.
    pub user: String,
    /// The moment of the import of the plan.
    pub fetched_at: String,
    /// The identifier of the plan.
    pub request_id: Option<String>,
}

/// The cache of the plan of SimBrief.
///
/// The original keeps the plan, the document of XML, the moment of the import
/// and the account of the pilot in one static field.
#[derive(Default)]
pub(crate) struct SimBriefCache {
    plan: RwLock<Option<SimBriefPlan>>,
}

impl SimBriefCache {
    /// The plan that the connector holds.
    pub(crate) fn get(&self) -> Option<SimBriefPlan> {
        self.plan.read().ok().and_then(|plan| plan.clone())
    }

    /// Keeps the plan of the pilot.
    pub(crate) fn set(&self, plan: SimBriefPlan) {
        if let Ok(mut stored) = self.plan.write() {
            *stored = Some(plan);
        }
    }
}

/// The failure of a request to the service of SimBrief.
pub(crate) struct SimBriefFailure {
    /// The status code of the answer.
    pub status: StatusCode,
    /// The name of the failure.
    pub error: &'static str,
    /// The detail of the failure.
    pub detail: Option<String>,
    /// The status code that the service of SimBrief answered.
    ///
    /// The original names the status of the service in the answer of a
    /// request that the service refused.
    pub upstream_status: Option<u16>,
}

impl SimBriefFailure {
    fn new(status: StatusCode, error: &'static str) -> Self {
        Self {
            status,
            error,
            detail: None,
            upstream_status: None,
        }
    }

    fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
}

/// The client of the service of SimBrief.
///
/// The original keeps one HTTP client for the service and asks it for the
/// plan in both formats at the same time.
#[derive(Clone)]
pub(crate) struct SimBriefClient {
    http: Arc<OnceCell<reqwest::Client>>,
    url: Arc<RwLock<String>>,
}

impl Default for SimBriefClient {
    fn default() -> Self {
        Self::new()
    }
}

impl SimBriefClient {
    /// Builds a client.
    pub(crate) fn new() -> Self {
        Self {
            http: Arc::new(OnceCell::new()),
            url: Arc::new(RwLock::new(SIMBRIEF_FETCHER_URL.to_owned())),
        }
    }

    /// Selects the address of the service.
    ///
    /// The address of the service is configurable so that the tests can point
    /// the routes at a mock service.
    pub(crate) fn set_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.url.write() {
            *configured = url.unwrap_or_else(|| SIMBRIEF_FETCHER_URL.to_owned());
        }
    }

    /// The address of the service.
    fn url(&self) -> String {
        self.url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| SIMBRIEF_FETCHER_URL.to_owned())
    }

    /// The HTTP client of the service.
    async fn client(&self) -> Result<&reqwest::Client, String> {
        self.http
            .get_or_try_init(|| async {
                reqwest::Client::builder()
                    .timeout(REQUEST_TIMEOUT)
                    .build()
                    .map_err(|error| error.to_string())
            })
            .await
    }

    /// Downloads the plan of the pilot from SimBrief.
    ///
    /// The original asks for the plan in both formats, compares the
    /// identifiers of the two documents and refuses the plan when they do not
    /// name the same flight.
    pub(crate) async fn fetch(
        &self,
        user: &str,
        static_id: &str,
    ) -> Result<SimBriefPlan, SimBriefFailure> {
        let client = self.client().await.map_err(|error| {
            SimBriefFailure::new(StatusCode::INTERNAL_SERVER_ERROR, "simbrief_refresh_failed")
                .with_detail(error)
        })?;

        // The original asks for the plan with the identifier of the account
        // when the account is a number and with its name otherwise.
        let lookup_key = if user.parse::<u64>().is_ok() {
            "userid"
        } else {
            "username"
        };
        let mut url = format!("{}?{lookup_key}={}", self.url(), encode_component(user));
        if !static_id.is_empty() {
            url.push_str(&format!("&static_id={}", encode_component(static_id)));
        }
        let json_url = format!("{url}&json=1");

        let (json, xml) = tokio::join!(
            self.fetch_document(client, &json_url),
            self.fetch_document(client, &url)
        );
        let json = json?;
        let xml = xml?;

        let plan: Value = serde_json::from_str(&json.body)
            .map_err(|_| SimBriefFailure::new(StatusCode::BAD_GATEWAY, "simbrief_invalid_json"))?;
        let xml_request_id = xml_request_id(&xml.body)
            .ok_or_else(|| SimBriefFailure::new(StatusCode::BAD_GATEWAY, "simbrief_invalid_xml"))?;
        let json_request_id = plan
            .get("params")
            .and_then(|params| params.get("request_id"))
            .map(json_text)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if json_request_id.is_empty() || json_request_id != xml_request_id {
            return Err(SimBriefFailure::new(
                StatusCode::BAD_GATEWAY,
                "simbrief_format_plan_mismatch",
            ));
        }

        Ok(SimBriefPlan {
            plan,
            xml: xml.body,
            user: user.to_owned(),
            fetched_at: super::utc::format_utc(Some(std::time::SystemTime::now()))
                .unwrap_or_default(),
            request_id: Some(json_request_id),
        })
    }

    /// Downloads one document of the service of SimBrief.
    ///
    /// The original tries every request twice and waits half a second
    /// between the two attempts.
    async fn fetch_document(
        &self,
        client: &reqwest::Client,
        url: &str,
    ) -> Result<SimBriefDocument, SimBriefFailure> {
        let is_json = url.ends_with("&json=1");
        let mut last: Option<SimBriefFailure> = None;
        for attempt in 1..=2 {
            match client.get(url).send().await {
                Ok(response) => {
                    let status = response.status();
                    let body = response.text().await.unwrap_or_default();
                    if !status.is_success() {
                        let error = if is_json {
                            "simbrief_request_failed"
                        } else {
                            "simbrief_xml_request_failed"
                        };
                        return Err(SimBriefFailure {
                            status: StatusCode::from_u16(status.as_u16())
                                .unwrap_or(StatusCode::BAD_GATEWAY),
                            error,
                            detail: None,
                            upstream_status: Some(status.as_u16()),
                        });
                    }
                    return Ok(SimBriefDocument { body });
                }
                Err(error) => {
                    // The original reports a request that ran out of time as
                    // a timeout and every other failure of the transport as a
                    // failure of the request.
                    let failure = if error.is_timeout() {
                        SimBriefFailure::new(
                            StatusCode::GATEWAY_TIMEOUT,
                            "simbrief_request_timeout",
                        )
                        .with_detail(error.to_string())
                    } else {
                        SimBriefFailure::new(StatusCode::BAD_GATEWAY, "simbrief_request_failed")
                            .with_detail(error.to_string())
                    };
                    if attempt == 2 {
                        last = Some(failure);
                    }
                }
            }
            tokio::time::sleep(RETRY_DELAY).await;
        }
        Err(last.unwrap_or_else(|| {
            SimBriefFailure::new(StatusCode::BAD_GATEWAY, "simbrief_request_failed")
        }))
    }
}

/// One document of the service of SimBrief.
struct SimBriefDocument {
    body: String,
}

/// The response of `POST /efbx/simbrief/refresh`.
///
/// The original downloads the plan of the pilot from SimBrief, keeps it in
/// its cache and names the account and the identifier of the plan.
pub(crate) async fn refresh(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST && method != Method::GET {
        return no_store(StatusCode::NOT_FOUND.into_response());
    }

    // The original accepts a body that asks the connector to reset the state
    // of the loading of the plan and that names a static plan of SimBrief.
    let mut static_id = String::new();
    if method == Method::POST {
        let body = match read_body(request, MAX_REFRESH_BODY_BYTES).await {
            Ok(body) => body,
            Err(status) => return no_store(status.into_response()),
        };
        let text = String::from_utf8_lossy(&body);
        if !text.trim().is_empty() {
            let Ok(payload) = serde_json::from_str::<Value>(&text) else {
                return no_store(json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                    }),
                ));
            };
            if let Some(value) = payload.get("reset_loading_state") {
                if !value.is_boolean() {
                    return no_store(json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "success": false,
                            "error": "invalid_reset_loading_state",
                        }),
                    ));
                }
            }
            match payload.get("static_id") {
                Some(Value::Null) | None => {}
                Some(Value::String(value)) => {
                    static_id = value.trim().to_owned();
                }
                Some(_) => {
                    return no_store(json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "success": false,
                            "error": "invalid_static_id",
                            "detail": "static_id must be a string containing only letters, numbers, underscores or hyphens.",
                        }),
                    ));
                }
            }
            if !static_id.is_empty()
                && !static_id.chars().all(|character| {
                    character.is_ascii_alphanumeric() || character == '_' || character == '-'
                })
            {
                return no_store(json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_static_id",
                        "detail": "static_id must contain only letters, numbers, underscores or hyphens.",
                    }),
                ));
            }
        }
    }

    let user = match configured_user(&state) {
        Ok(user) => user,
        Err(detail) => {
            return no_store(json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "simbrief_user_not_configured",
                    "detail": detail,
                }),
            ))
        }
    };

    let plan = match state.simbrief_client.fetch(&user, &static_id).await {
        Ok(plan) => plan,
        Err(failure) => {
            let mut document = json!({
                "success": false,
                "error": failure.error,
            });
            if let Some(status) = failure.upstream_status {
                document["upstreamStatus"] = Value::from(status);
            }
            if let Some(detail) = failure.detail.as_ref() {
                if !detail.is_empty() {
                    document["detail"] = Value::String(detail.clone());
                }
            }
            return no_store(json_response(failure.status, document));
        }
    };

    let request_id = plan.request_id.clone();
    let fetched_at = plan.fetched_at.clone();
    let lookup_type = if user.parse::<u64>().is_ok() {
        "userid"
    } else {
        "username"
    };
    state.simbrief_cache.set(plan);
    if let Ok(mut stored) = state.simbrief_request_id.write() {
        *stored = request_id.clone().unwrap_or_default();
    }
    // The original forgets the flight that the presence kept and it asks for
    // an immediate update, because the plan of SimBrief names the flight.
    state.flight_tracker.clear_retained_presence();
    state.apply_presence_change();
    state.presence_signal.request();

    no_store(json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "simBriefUser": user,
            "lookupType": lookup_type,
            "static_id": if static_id.is_empty() { Value::Null } else { Value::String(static_id) },
            "requestId": request_id,
            "fetchedAtUtc": fetched_at,
        }),
    ))
}

/// The response of `GET /efbx/simbrief` and `GET /efbx/simbrief/json`.
///
/// The original answers with the plan that it holds and with the moment of
/// the import and the account of the pilot in two headers.
pub(crate) async fn plan(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return no_store(StatusCode::NOT_FOUND.into_response());
    }
    let Some(plan) = state.simbrief_cache.get() else {
        return no_store(json_response(
            StatusCode::NOT_FOUND,
            json!({
                "success": false,
                "error": "simbrief_plan_not_cached",
                "detail": "Call /efbx/simbrief/refresh first.",
            }),
        ));
    };

    let mut response = json_response(StatusCode::OK, plan.plan);
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&plan.fetched_at) {
        headers.insert("x-efbx-simbrief-fetched-at", value);
    }
    if let Ok(value) = HeaderValue::from_str(&plan.user) {
        headers.insert("x-efbx-simbrief-user", value);
    }
    no_store(response)
}

/// The response of `GET /efbx/simbrief/xml`.
///
/// The original answers with the document of XML that it holds and with a
/// document of XML that names the failure when it holds no plan.
pub(crate) async fn xml(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return no_store(StatusCode::NOT_FOUND.into_response());
    }
    let Some(plan) = state.simbrief_cache.get() else {
        let mut response = Response::new(Body::from(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><error><code>simbrief_plan_not_cached</code><detail>Call /efbx/simbrief/refresh first.</detail></error>",
        ));
        *response.status_mut() = StatusCode::NOT_FOUND;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/xml; charset=utf-8"),
        );
        return no_store(response);
    };

    let mut response = Response::new(Body::from(plan.xml));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&plan.fetched_at) {
        headers.insert("x-efbx-simbrief-fetched-at", value);
    }
    if let Ok(value) = HeaderValue::from_str(&plan.user) {
        headers.insert("x-efbx-simbrief-user", value);
    }
    no_store(response)
}

/// The response of `GET /efbx/simbrief/request-id`.
///
/// The original answers with the identifier of the plan that it holds and
/// with the notifications of the connector.
pub(crate) async fn request_id(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return no_store(StatusCode::NOT_FOUND.into_response());
    }
    let plan = state.simbrief_cache.get();
    let cached = plan.is_some();
    let request_id = plan
        .as_ref()
        .and_then(|plan| plan.request_id.clone())
        .filter(|request_id| !request_id.trim().is_empty());
    let fetched_at = plan.as_ref().map(|plan| plan.fetched_at.clone());
    let notifications = state.sim_state.snapshot().notifications;

    no_store(json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "cached": cached,
            "requestId": request_id,
            "fetchedAtUtc": fetched_at,
            "Notifications": notifications,
        }),
    ))
}

/// The account of SimBrief that the pilot configured.
///
/// The original reads the account of the pilot from the settings of the
/// account that is signed in.
pub(crate) fn configured_user(state: &AppState) -> Result<String, String> {
    let Some(path) = state.app_data.settings_path() else {
        return Err(
            "Settings.json could not be read: the folder of the application is unknown.".to_owned(),
        );
    };
    let settings =
        SettingsFile::read(&path).map_err(|_| "Settings.json is not valid JSON.".to_owned())?;
    let user_id = settings
        .get("root")
        .and_then(|root| root.get("loggedInUserID"))
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if user_id.is_empty() {
        return Err("No logged-in user was found in Settings.json.".to_owned());
    }
    let user = settings
        .get(&user_id)
        .and_then(|user| user.get("index"))
        .and_then(|index| index.get("simbriefID"))
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if user.is_empty() {
        return Err(
            "No SimBrief username or user ID is configured for the logged-in user.".to_owned(),
        );
    }
    Ok(user)
}

/// The text of a value of the settings of the pilot.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// The text of a value of the plan of SimBrief.
///
/// The original reads the identifier of the plan with the conversion of
/// Newtonsoft, which writes the text of a string without its quotes.
fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// Reads the identifier of the plan from the document of XML.
///
/// The original reads the element `request_id` of the element `params` of the
/// root of the document with an XML reader that refuses the definitions of
/// the document type.
fn xml_request_id(xml: &str) -> Option<String> {
    let params = find_element(xml, "params")?;
    let request = find_element(&xml[params..], "request_id")?;
    let rest = &xml[params + request..];
    let end = rest.find("</request_id>")?;
    Some(rest[..end].trim().to_owned())
}

/// Finds the start of the content of an element of a document of XML.
///
/// The function returns the index behind the tag that opens the element.
fn find_element(xml: &str, name: &str) -> Option<usize> {
    let mut search = 0;
    while let Some(start) = xml[search..].find('<') {
        let start = search + start;
        let rest = &xml[start + 1..];
        if !rest.starts_with(name) {
            search = start + 1;
            continue;
        }
        let after = &rest[name.len()..];
        let is_element = after
            .chars()
            .next()
            .is_some_and(|character| character == '>' || character.is_whitespace());
        if !is_element {
            search = start + 1;
            continue;
        }
        let end = after.find('>')?;
        return Some(start + 1 + name.len() + end + 1);
    }
    None
}

/// Escapes a value for the query of the service of SimBrief.
fn encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// A JSON response with a status code.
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

/// Keeps the answer of the routes of SimBrief out of the caches.
fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{
        encode_component, find_element, xml_request_id, SimBriefClient, SIMBRIEF_FETCHER_URL,
    };

    #[test]
    fn starts_with_the_public_service_address() {
        assert_eq!(SimBriefClient::new().url(), SIMBRIEF_FETCHER_URL);
    }

    #[test]
    fn reads_the_identifier_of_the_plan_from_the_document() {
        let xml = "<?xml version=\"1.0\"?><SimBrief><params><request_id>plan-1</request_id><icao>EDDF</icao></params></SimBrief>";
        assert_eq!(xml_request_id(xml), Some("plan-1".to_owned()));
    }

    #[test]
    fn refuses_a_document_without_a_plan() {
        assert_eq!(xml_request_id("<SimBrief></SimBrief>"), None);
        assert_eq!(xml_request_id("not xml at all"), None);
    }

    #[test]
    fn finds_the_start_of_an_element() {
        let xml = "<root><params attr=\"1\"><request_id>x</request_id></params></root>";
        let params = find_element(xml, "params").expect("the element");
        assert!(xml[params..].starts_with("<request_id>"));
        assert_eq!(find_element(xml, "missing"), None);
    }

    #[test]
    fn escapes_a_value_of_the_query() {
        assert_eq!(encode_component("plan 1"), "plan%201");
        assert_eq!(encode_component("abc-123_x.y~z"), "abc-123_x.y~z");
    }
}
