//! The routes of the link of Raven.
//!
//! The original connector asks the backend of efbX for the link of the account
//! of Raven, so that the pilot may pair the account of efbX with the account
//! of Raven. The routes accept only the requests of the frontend of efbX, on
//! the network of the machine of the pilot.
//!
//! The sources are the decompiled `WebServer.cs` and `ConnectorApiAccess.cs`
//! of the connector under `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:40452` — `RavenChallenge`, the challenge of the pairing.
//! - `WebServer.cs:40461` — `IsRavenUrl`, the address of the approval.
//! - `WebServer.cs:40474` — `AskRavenBroker`, the question to the backend.
//! - `WebServer.cs:40510` — `RavenEmbedError`, the failure of the link.
//! - `WebServer.cs:40524` — `RavenSettings`, the state of the link.
//! - `WebServer.cs:40556` — `HandleRavenAction`, the action of the pilot.
//! - `WebServer.cs:40650` — `HandleRavenAsync`, the routes of the link.
//! - `ConnectorApiAccess.cs:383` — `IsRavenLocalNetwork`, the network of the
//!   machine of the pilot.

use std::net::IpAddr;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};

use super::AppState;

/// The maximum size of the body of a request of the link.
const MAX_BODY_BYTES: usize = 4096;

/// The address of the approval of Raven.
const RAVEN_HOST: &str = "https://raven.sayintentions.ai";

/// The client of the service that links the account of Raven.
pub(crate) struct RavenService {
    client: Client,
    origin: std::sync::RwLock<String>,
}

impl RavenService {
    /// Builds the client of the service that links the account of Raven.
    ///
    /// The original names the address of the service in its own code, and the
    /// port keeps it, so that the port works against the service of efbX. The
    /// environment or the caller may replace the address, so that the port
    /// may work against another backend later.
    pub(crate) fn new() -> Self {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            client,
            origin: std::sync::RwLock::new(
                super::vendor::service_address(super::vendor::RAVEN_VARIABLE, super::vendor::RAVEN)
                    .unwrap_or_default(),
            ),
        }
    }

    /// The address of the service that links the account of Raven.
    fn origin(&self) -> Option<String> {
        let origin = self
            .origin
            .read()
            .map(|origin| origin.clone())
            .unwrap_or_else(|_| super::vendor::RAVEN.to_owned());
        if origin.trim().is_empty() {
            None
        } else {
            Some(origin)
        }
    }

    /// Replaces the address of the service that links the account of Raven.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin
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

/// Answers `POST /efbx/raven/settings` and `POST /efbx/raven/embed`.
///
/// The original reads the state of the link of Raven, or it asks for the
/// address and for the credential that the frontend of Raven needs.
pub(crate) async fn action(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    remote: Option<IpAddr>,
    local: Option<IpAddr>,
) -> Response {
    let settings = request.uri().path() == "/efbx/raven/settings";
    if method != Method::POST {
        return error_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "unknown_raven_endpoint" }),
        );
    }

    // The original accepts only the requests of the account that is signed in
    // and that come from the machine of the pilot.
    let Some(session) = state.verified_account_session() else {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    };
    if session.user_id.trim().is_empty() {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }
    if !is_raven_local_network(remote, local, &request) {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }
    if has_forwarded_headers(&request) {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }
    if !has_same_origin(&request) {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }
    let site = request
        .headers()
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !site.is_empty() && !site.eq_ignore_ascii_case("same-origin") {
        return error_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }

    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if !matches!(length, Some(length) if (1..=MAX_BODY_BYTES as u64).contains(&length)) {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_request" }),
        );
    }

    // The original marks the request as local when it comes from the loopback
    // of the machine of the pilot and when the frontend asked the connector
    // through the loopback.
    let desktop = remote.is_some_and(|remote| remote.is_loopback())
        && local.is_some_and(|local| local.is_loopback())
        && names_the_loopback(&request);

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_request" }),
            )
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(payload) => payload,
        Err(_) => {
            return error_response(
                StatusCode::OK,
                json!({ "error": "temporarily_unavailable" }),
            )
        }
    };

    match handle_action(&state, settings, &payload, desktop).await {
        Ok(answer) => error_response(StatusCode::OK, answer),
        Err(answer) => error_response(StatusCode::OK, answer),
    }
}

/// Carries out the action of the pilot.
async fn handle_action(
    state: &AppState,
    settings: bool,
    payload: &Value,
    desktop: bool,
) -> Result<Value, Value> {
    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    if settings {
        if !matches!(action.as_str(), "status" | "connect" | "disconnect") {
            return Err(json!({ "error": "invalid_request" }));
        }
    } else if !matches!(action.as_str(), "mode" | "address" | "credential") {
        return Err(json!({ "error": "invalid_request" }));
    }

    if action == "mode" {
        let mode = ask_broker(state, "mode", None).await;
        let configured = mode.get("configured").and_then(Value::as_bool) == Some(true);
        return Ok(json!({
            "configured": configured,
            "desktop": desktop,
            "canPair": configured,
            "error": mode.get("error").cloned().unwrap_or(Value::Null),
        }));
    }

    if settings {
        return Ok(raven_settings(state, &action, desktop).await);
    }

    let challenge = payload
        .get("challenge")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if action == "credential" && !is_raven_challenge(challenge.as_deref()) {
        return Err(json!({ "error": "invalid_request" }));
    }
    let answer = ask_broker(state, &action, challenge.as_deref()).await;
    let url = answer
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let token = answer
        .get("frame_token")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if action == "address" && is_raven_url(url, "/f/") {
        return Ok(json!({ "url": url }));
    }
    if action == "credential" && !token.trim().is_empty() {
        return Ok(json!({ "frame_token": token }));
    }
    Ok(json!({
        "error": embed_error(&answer),
        "retryAfter": answer.get("retryAfter").and_then(Value::as_i64).unwrap_or(0),
    }))
}

/// The state of the link of Raven.
async fn raven_settings(state: &AppState, action: &str, desktop: bool) -> Value {
    let result = ask_broker(state, action, None).await;
    match result.get("configured").and_then(Value::as_bool) {
        Some(false) => json!({ "configured": false }),
        Some(true) => {
            let url = result
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let has_approval = is_raven_url(url, "/connect");
            json!({
                "configured": true,
                "desktop": desktop,
                "canPair": true,
                "linked": result.get("linked").and_then(Value::as_bool) == Some(true),
                "needsReconnect": result.get("needsReconnect").and_then(Value::as_bool) == Some(true),
                "code": if has_approval {
                    result.get("code").cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                },
                "url": if has_approval { json!(url) } else { Value::Null },
                "error": result.get("error").cloned().unwrap_or(Value::Null),
            })
        }
        None => json!({
            "error": result
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("temporarily_unavailable")
        }),
    }
}

/// Asks the backend of efbX about the link of Raven.
async fn ask_broker(state: &AppState, action: &str, challenge: Option<&str>) -> Value {
    let Some(token) = state.root_access_code() else {
        return json!({ "error": "invalid_connector_session" });
    };
    let Some(origin) = state.raven.origin() else {
        return json!({ "error": "temporarily_unavailable" });
    };

    let mut payload = json!({ "action": action });
    if action == "connect" {
        payload["device_name"] = json!(format!("efbX - {}", machine_name()));
    }
    if let Some(challenge) = challenge {
        payload["challenge"] = json!(challenge);
    }

    let url = format!("{origin}link.php");
    let Ok(response) = state
        .raven
        .client
        .post(&url)
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
    else {
        return json!({ "error": "temporarily_unavailable" });
    };

    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return json!({ "configured": false });
    }
    if status == StatusCode::UNAUTHORIZED {
        return json!({ "error": "invalid_connector_session" });
    }

    let text = response.text().await.unwrap_or_default();
    let mut result: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() && result.get("error").is_none() {
        if let Some(object) = result.as_object_mut() {
            object.insert("error".to_owned(), json!("temporarily_unavailable"));
        }
    }
    result
}

/// The failure of the link of Raven.
fn embed_error(answer: &Value) -> &'static str {
    match answer.get("error").and_then(Value::as_str) {
        Some("not_connected") => "not_connected",
        Some("no_access") => "no_access",
        _ => "temporarily_unavailable",
    }
}

/// Whether the challenge of the pairing is valid.
///
/// The original accepts a challenge of forty-three letters, of digits, of
/// hyphens and of underlines.
fn is_raven_challenge(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    value.len() == 43
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether the address of the approval of Raven is valid.
fn is_raven_url(value: &str, path: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if url.origin().ascii_serialization() != RAVEN_HOST || !url.username().is_empty() {
        return false;
    }
    let absolute = url.path();
    if path.ends_with('/') {
        absolute.starts_with(path)
    } else {
        absolute == path
    }
}

/// Whether the request comes from the network of the machine of the pilot.
///
/// The original accepts the private addresses of the machine and the names of
/// the network of the machine.
fn is_raven_local_network(
    remote: Option<IpAddr>,
    local: Option<IpAddr>,
    request: &Request,
) -> bool {
    let (Some(remote), Some(local)) = (remote, local) else {
        return false;
    };
    if !is_private_development_address(remote) || !is_private_development_address(local) {
        return false;
    }
    let authority = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        });
    let Some(authority) = authority else {
        return false;
    };
    let host = authority
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(authority)
        .trim_matches(['[', ']']);
    if let Ok(address) = host.parse::<IpAddr>() {
        return is_private_development_address(address);
    }
    if host.contains('.') {
        return host.to_ascii_lowercase().ends_with(".local");
    }
    true
}

/// Whether the request names the loopback of the machine of the pilot.
///
/// The original reads the host of the address of the request, so that the
/// frontend of the machine of the pilot is named the same way.
fn names_the_loopback(request: &Request) -> bool {
    let Some(authority) = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        })
    else {
        return false;
    };
    let host = authority
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(authority)
        .trim_matches(['[', ']']);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

/// Whether the request names the address of a proxy.
fn has_forwarded_headers(request: &Request) -> bool {
    [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-real-ip",
    ]
    .iter()
    .any(|name| request.headers().contains_key(*name))
}

/// Whether the origin of the request is the connector itself.
fn has_same_origin(request: &Request) -> bool {
    let Some(origin) = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let authority = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        });
    let Some(authority) = authority else {
        return false;
    };
    let Ok(source) = url::Url::parse(origin) else {
        return false;
    };
    let Ok(target) = url::Url::parse(&format!("http://{authority}")) else {
        return false;
    };
    source.host_str().is_some_and(|host| {
        target
            .host_str()
            .is_some_and(|target_host| host.eq_ignore_ascii_case(target_host))
    }) && source.port_or_known_default() == target.port_or_known_default()
}

/// Whether the address belongs to the network of the machine of the pilot.
fn is_private_development_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_loopback()
                || address.octets()[0] == 10
                || (address.octets()[0] == 172 && (16..=31).contains(&address.octets()[1]))
                || (address.octets()[0] == 192 && address.octets()[1] == 168)
        }
        IpAddr::V6(address) => {
            if let Some(address) = address.to_ipv4_mapped() {
                return is_private_development_address(IpAddr::V4(address));
            }
            address.is_loopback()
                || address.is_unicast_link_local()
                || (address.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// The name of the machine of the pilot.
fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default()
}

/// An answer with an error message.
fn error_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::{embed_error, is_raven_challenge, is_raven_url};
    use serde_json::json;

    #[test]
    fn accepts_the_challenge_of_the_pairing() {
        assert!(is_raven_challenge(Some(&"a".repeat(43))));
        assert!(is_raven_challenge(Some(&"a-_0".repeat(11)[..43])));
        assert!(!is_raven_challenge(Some(&"a".repeat(42))));
        assert!(!is_raven_challenge(Some(&"a".repeat(44))));
        assert!(!is_raven_challenge(Some("a b c")));
        assert!(!is_raven_challenge(None));
    }

    #[test]
    fn accepts_the_address_of_the_approval() {
        assert!(is_raven_url(
            "https://raven.sayintentions.ai/connect",
            "/connect"
        ));
        assert!(is_raven_url("https://raven.sayintentions.ai/f/abc", "/f/"));
        assert!(!is_raven_url(
            "https://raven.sayintentions.ai/other",
            "/connect"
        ));
        assert!(!is_raven_url("https://other.invalid/connect", "/connect"));
        assert!(!is_raven_url("not an address", "/connect"));
    }

    #[test]
    fn names_the_failure_of_the_link() {
        assert_eq!(
            embed_error(&json!({ "error": "not_connected" })),
            "not_connected"
        );
        assert_eq!(embed_error(&json!({ "error": "no_access" })), "no_access");
        assert_eq!(
            embed_error(&json!({ "error": "something_else" })),
            "temporarily_unavailable"
        );
        assert_eq!(embed_error(&json!({})), "temporarily_unavailable");
    }
}
