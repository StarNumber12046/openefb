//! The code of the application of the mobile phone of the pilot.
//!
//! `POST /efbx/mobile-app/qr` asks the portal of the account of efbX for a
//! signed address that the application of the mobile phone reads with its
//! camera. The original sends the token of the session, renews the token
//! when the portal refuses it, and only accepts an address that names the
//! portal of the account.

use std::sync::RwLock;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use reqwest::Client;
use serde_json::{json, Value};

use super::AppState;

/// The largest body that the route accepts.
///
/// The original refuses a body that carries more than 1024 bytes.
const MAX_BODY_BYTES: usize = 1024;

/// The timeout of one request to the portal of the account.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// The action of the portal of the account that names the code of the
/// application of the mobile phone.
const QR_ACTION: &str = "connector-mobile-qr";

/// The action of the signed address that the application of the mobile phone
/// reads.
const SCAN_ACTION: &str = "action=mobile-scan";

/// The service of the code of the application of the mobile phone.
///
/// The original names the address of the portal of the account in its own
/// code, and the port keeps it, so that the port works against the portal of
/// efbX. The environment or the caller may replace the address, so that the
/// port may work against another backend later.
pub(crate) struct MobileQrService {
    client: Client,
    portal: RwLock<String>,
}

impl MobileQrService {
    /// Builds the service of the code of the application.
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(REQUEST_TIMEOUT).build()?;
        Ok(Self {
            client,
            portal: RwLock::new(
                super::vendor::service_address(
                    super::vendor::ACCOUNT_PORTAL_VARIABLE,
                    super::vendor::ACCOUNT_PORTAL,
                )
                .unwrap_or_default(),
            ),
        })
    }

    /// The address of the portal of the account.
    fn portal(&self) -> String {
        self.portal
            .read()
            .map(|portal| portal.trim_end_matches('/').to_owned())
            .unwrap_or_else(|_| super::vendor::ACCOUNT_PORTAL.to_owned())
    }

    /// Selects the address of the portal of the account.
    pub(crate) fn set_portal(&self, portal: Option<String>) {
        if let Ok(mut configured) = self.portal.write() {
            *configured = portal.unwrap_or_else(|| super::vendor::ACCOUNT_PORTAL.to_owned());
        }
    }

    /// The host of the portal of the account.
    ///
    /// The original only accepts an address that names the portal of the
    /// account of efbX.
    fn host(&self) -> Option<String> {
        let portal = self.portal();
        let url = url::Url::parse(&portal).ok()?;
        Some(url.host_str()?.to_ascii_lowercase())
    }
}

/// Answers `POST /efbx/mobile-app/qr`.
///
/// The original asks the portal of the account for the signed address that
/// the application of the mobile phone reads.
pub(crate) async fn qr(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/mobile-app/qr");
    }

    let Some(token) = state.social_access_token() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "success": false,
                "error": "not_signed_in",
            }),
        );
    };

    // The original refuses the body before it reads it when the length of the
    // request names more than 1024 bytes.
    if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .is_some_and(|length| length > MAX_BODY_BYTES)
    {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "success": false,
                "error": "request_too_large",
            }),
        );
    }

    let body = match super::frontend_api::read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => {
            if status == StatusCode::PAYLOAD_TOO_LARGE {
                return json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({
                        "success": false,
                        "error": "request_too_large",
                    }),
                );
            }
            return status.into_response();
        }
    };
    if body.len() > MAX_BODY_BYTES {
        return json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "success": false,
                "error": "request_too_large",
            }),
        );
    }

    let text = String::from_utf8_lossy(&body);
    let input: Value = if text.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                    }),
                )
            }
        }
    };

    let platform = input
        .get("platform")
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if platform != "ios" && platform != "android" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_platform",
            }),
        );
    }

    let service = &state.mobile_qr;
    let mut upstream = match send(service, &token, &platform).await {
        Ok(upstream) => upstream,
        Err(error) => {
            let status = if error.is_timeout() {
                StatusCode::GATEWAY_TIMEOUT
            } else {
                StatusCode::BAD_GATEWAY
            };
            return json_response(
                status,
                json!({
                    "success": false,
                    "error": "mobile_qr_unavailable",
                }),
            );
        }
    };

    // The original renews the token of the session when the portal refuses it
    // and it sends the request again with the new token.
    if upstream.status() == reqwest::StatusCode::UNAUTHORIZED {
        if let Some(refreshed) = renew_token(&state, &token).await {
            upstream = match send(service, &refreshed, &platform).await {
                Ok(upstream) => upstream,
                Err(error) => {
                    let status = if error.is_timeout() {
                        StatusCode::GATEWAY_TIMEOUT
                    } else {
                        StatusCode::BAD_GATEWAY
                    };
                    return json_response(
                        status,
                        json!({
                            "success": false,
                            "error": "mobile_qr_unavailable",
                        }),
                    );
                }
            };
        }
    }

    let status = upstream.status();
    let response_body = upstream.text().await.unwrap_or_default();
    if !status.is_success() {
        let (status, error) = if status == reqwest::StatusCode::UNAUTHORIZED {
            (StatusCode::UNAUTHORIZED, "sign_in_required")
        } else {
            (StatusCode::BAD_GATEWAY, "mobile_qr_unavailable")
        };
        return json_response(
            status,
            json!({
                "success": false,
                "error": error,
            }),
        );
    }

    let signed_url = serde_json::from_str::<Value>(&response_body)
        .ok()
        .and_then(|value| value.get("url").map(scalar_text))
        .unwrap_or_default();
    if !is_signed_address(service, &signed_url) {
        return json_response(
            StatusCode::BAD_GATEWAY,
            json!({
                "success": false,
                "error": "invalid_mobile_qr_response",
            }),
        );
    }

    let mut response = json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "platform": platform,
            "url": signed_url,
            "expiresIn": 900,
        }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Sends the request to the portal of the account.
async fn send(
    service: &MobileQrService,
    token: &str,
    platform: &str,
) -> Result<reqwest::Response, reqwest::Error> {
    service
        .client
        .post(format!("{}/?action={QR_ACTION}", service.portal()))
        .bearer_auth(token)
        .header(header::ACCEPT, "application/json")
        .json(&json!({ "platform": platform }))
        .send()
        .await
}

/// Renews the token of the session.
///
/// The original renews the token of the account when the portal of the
/// account refuses it.
async fn renew_token(state: &AppState, token: &str) -> Option<String> {
    let service = state.account_session_service()?;
    let renewed = service.renew(token).await.ok()?;
    if let Ok(mut stored) = state.session.write() {
        if let Some(session) = stored.as_mut() {
            session.access_token = renewed.clone();
        }
    }
    Some(renewed)
}

/// Whether the address of the portal names the code of the application.
///
/// The original only accepts an address that uses the secure protocol, that
/// names the portal of the account, that carries the path of the portal and
/// whose query names the action of the scan and its token.
fn is_signed_address(service: &MobileQrService, signed_url: &str) -> bool {
    let Ok(url) = url::Url::parse(signed_url) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = service.host() else {
        return false;
    };
    if !url
        .host_str()
        .unwrap_or_default()
        .eq_ignore_ascii_case(&host)
    {
        return false;
    }
    if url.path() != "/" {
        return false;
    }
    let query = url.query().unwrap_or_default();
    if query.len() > 2048 {
        return false;
    }
    query.contains(SCAN_ACTION) && query.contains("t=")
}

/// The text of a value of the body of the request.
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

/// A JSON response of the route.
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

#[cfg(test)]
mod tests {
    use super::{is_signed_address, MobileQrService};

    #[test]
    fn accepts_only_the_addresses_of_the_portal() {
        let service = MobileQrService::new().expect("the service");
        assert!(is_signed_address(
            &service,
            "https://account.efbx.io/?action=mobile-scan&t=abc"
        ));
        assert!(!is_signed_address(
            &service,
            "http://account.efbx.io/?action=mobile-scan&t=abc"
        ));
        assert!(!is_signed_address(
            &service,
            "https://example.test/?action=mobile-scan&t=abc"
        ));
        assert!(!is_signed_address(
            &service,
            "https://account.efbx.io/other"
        ));
        assert!(!is_signed_address(
            &service,
            "https://account.efbx.io/?t=abc"
        ));
        assert!(!is_signed_address(&service, "not an address"));
    }
}
