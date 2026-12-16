//! The routes of the developer of efbX.
//!
//! The original connector serves the tools of the developers of efbX: the key
//! of the developer of the account, the page of the data of the streams and of
//! the users, and the actions of the billing and of the approval of a
//! developer.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `WebServer.cs:13576` — `IsSameOriginDeveloperRequest`, the guard of the
//!   key of the developer.
//! - `WebServer.cs:13585` — `HandleDeveloperKeyProxyAsync`, the key of the
//!   developer.
//! - `WebServer.cs:10915` — `HandleDevDataPageAsync`, the page of the data.
//! - `WebServer.cs:10992` — `HandleDevBillingActionAsync`, the action of the
//!   billing.
//! - `WebServer.cs:11062` — `HandleDevDeveloperActionAsync`, the action of the
//!   approval of a developer.

use std::net::IpAddr;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::json;

use super::AppState;

/// The largest body that the action of the billing accepts.
const MAX_BILLING_BODY_BYTES: usize = 8192;

/// The largest body that the action of the developer accepts.
const MAX_DEVELOPER_BODY_BYTES: usize = 4096;

/// The header that the frontend of the developer sends when it changes the key
/// of the developer.
const DEVELOPER_KEY_HEADER: &str = "x-efbx-developer-key";

/// The header that the application of the data of the developers sends.
const DEV_DATA_HEADER: &str = "x-efbx-dev-data";

/// Answers `GET`, `POST` and `DELETE /efbx/developer/key`.
///
/// The original relays the route to the service of the keys of the developers
/// of efbX, with the access code of the account in the header of the request.
pub(crate) async fn key(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    private_response(key_inner(state, method, request).await)
}

/// The work of the route of the key of the developer.
async fn key_inner(
    state: AppState,
    method: Method,
    request: Request,
) -> Response {
    let expected = match method {
        Method::GET => Method::GET,
        Method::POST => Method::POST,
        Method::DELETE => Method::DELETE,
        _ => return error_response(StatusCode::NOT_FOUND, "unknown_endpoint", JsonStyle::Plain),
    };

    // The original accepts the route only when the request comes from the
    // frontend of efbX itself, and it accepts a change of the key only when
    // the frontend marks it.
    if !is_same_origin(&request) {
        return error_response(
            StatusCode::FORBIDDEN,
            "same_origin_request_required",
            JsonStyle::Plain,
        );
    }
    if expected != Method::GET
        && request
            .headers()
            .get(DEVELOPER_KEY_HEADER)
            .and_then(|value| value.to_str().ok())
            != Some("1")
    {
        return error_response(
            StatusCode::FORBIDDEN,
            "same_origin_request_required",
            JsonStyle::Plain,
        );
    }

    let Some(code) = state.root_access_code() else {
        return error_response(StatusCode::UNAUTHORIZED, "not_signed_in", JsonStyle::Plain);
    };

    let Some(origin) = state.developer_origin() else {
        return error_response(
            StatusCode::BAD_GATEWAY,
            "developer_service_unavailable",
            JsonStyle::Plain,
        );
    };

    let mut outgoing = state
        .cloud
        .client()
        .request(expected.clone(), format!("{origin}keys.php"))
        .bearer_auth(code)
        .header(header::ORIGIN, state.local_origin.clone())
        .header(header::ACCEPT, "application/json");
    if expected == Method::POST {
        outgoing = outgoing
            .header(header::CONTENT_TYPE, "application/json")
            .body("{}");
    }

    match outgoing.send().await {
        Ok(response) => {
            let status = response.status();
            let body = response.bytes().await.unwrap_or_default();
            raw_response(status, body.to_vec(), JsonStyle::Plain)
        }
        Err(error) if error.is_timeout() => error_response(
            StatusCode::GATEWAY_TIMEOUT,
            "developer_service_timeout",
            JsonStyle::Plain,
        ),
        Err(error) => {
            tracing::warn!(%error, "the service of the developers could not be reached");
            error_response(
                StatusCode::BAD_GATEWAY,
                "developer_service_unavailable",
                JsonStyle::Plain,
            )
        }
    }
}

/// Answers `GET /efbx/admin/data`.
///
/// The original asks the service of the data of the developers for the page of
/// the streams or for the page of the users, and it serves the page only to
/// the application of the data of the developers on the machine of the pilot.
pub(crate) async fn data_page(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    remote: Option<IpAddr>,
) -> Response {
    if method != Method::GET {
        return text_response(StatusCode::NOT_FOUND, "Unknown page.");
    }

    if !is_local_dev_app(&request, remote) {
        return text_response(
            StatusCode::FORBIDDEN,
            "Open Dev Data inside efbX on this PC.",
        );
    }

    let page = request
        .uri()
        .query()
        .and_then(|query| query_parameter(query, "page"))
        .unwrap_or_else(|| "streams".to_owned());
    if !matches!(page.as_str(), "streams" | "users") {
        return text_response(StatusCode::BAD_REQUEST, "Unknown page.");
    }

    let Some(token) = state.social_access_token() else {
        return text_response(StatusCode::UNAUTHORIZED, "Sign in to efbX first.");
    };

    let Some(origin) = state.dev_data_origin() else {
        return text_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Unable to contact the data server.",
        );
    };
    let file = if page == "users" {
        "users.php"
    } else {
        "index.php"
    };
    let url = format!("{origin}{file}");

    let response = state
        .cloud
        .client()
        .get(&url)
        .bearer_auth(token)
        .send()
        .await;
    let Ok(response) = response else {
        return text_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Unable to contact the data server.",
        );
    };

    let status = response.status();
    if status.is_success() {
        let body = response.bytes().await.unwrap_or_default();
        return html_response(status, body.to_vec());
    }
    let body = match status {
        StatusCode::UNAUTHORIZED => "Your access code is invalid or expired. Sign in again.",
        StatusCode::FORBIDDEN => "Dev privileges are required.",
        _ => "Unable to load the protected page.",
    };
    text_response(status, body)
}

/// Answers `POST /efbx/admin/billing-action`.
///
/// The original relays the action to the service of the billing of efbX, so
/// that a developer may change the rights of an account.
pub(crate) async fn billing_action(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    remote: Option<IpAddr>,
) -> Response {
    action(
        &state,
        method,
        request,
        remote,
        MAX_BILLING_BODY_BYTES,
        Action::Billing,
    )
    .await
}

/// Answers `POST /efbx/admin/developer-action`.
///
/// The original relays the action to the service of the approval of the
/// developers of efbX.
pub(crate) async fn developer_action(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    remote: Option<IpAddr>,
) -> Response {
    action(
        &state,
        method,
        request,
        remote,
        MAX_DEVELOPER_BODY_BYTES,
        Action::Developer,
    )
    .await
}

/// The action that the application of the data of the developers asks for.
#[derive(Clone, Copy)]
enum Action {
    /// The action of the billing of the account.
    Billing,
    /// The action of the approval of a developer.
    Developer,
}

/// Carries out an action of the application of the data of the developers.
async fn action(
    state: &AppState,
    method: Method,
    request: Request,
    remote: Option<IpAddr>,
    max_body: usize,
    action: Action,
) -> Response {
    if method != Method::POST {
        return error_response(
            StatusCode::NOT_FOUND,
            "unknown_endpoint",
            JsonStyle::Charset,
        );
    }

    if !is_local_dev_app(&request, remote) {
        return error_response(
            StatusCode::FORBIDDEN,
            "local_dev_app_required",
            JsonStyle::Charset,
        );
    }

    let Some(token) = state.social_access_token() else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            JsonStyle::Charset,
        );
    };

    let length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if !matches!(length, Some(length) if (1..=max_body as u64).contains(&length)) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_request_size",
            JsonStyle::Charset,
        );
    }

    let body = match axum::body::to_bytes(request.into_body(), max_body).await {
        Ok(body) => body,
        Err(_) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_request_size",
                JsonStyle::Charset,
            )
        }
    };

    let (url, failure) = match action {
        Action::Billing => (
            state
                .billing_api_origin()
                .map(|origin| format!("{origin}admin-action-paddle.php")),
            "billing_action_unavailable",
        ),
        Action::Developer => (
            state
                .developer_origin()
                .map(|origin| format!("{origin}admin-approval.php")),
            "developer_approval_unavailable",
        ),
    };
    let Some(url) = url else {
        return error_response(StatusCode::SERVICE_UNAVAILABLE, failure, JsonStyle::Charset);
    };

    let response = state
        .cloud
        .client()
        .post(&url)
        .bearer_auth(token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.to_vec())
        .send()
        .await;
    match response {
        Ok(response) => {
            let status = response.status();
            let body = response.bytes().await.unwrap_or_default();
            no_store(raw_response(status, body.to_vec(), JsonStyle::Charset))
        }
        Err(error) => {
            tracing::warn!(%error, "the action of the developer could not be carried out");
            error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                failure,
                JsonStyle::Charset,
            )
        }
    }
}

/// Whether the request comes from the application of the data of the
/// developers on the machine of the pilot.
///
/// The original accepts the request only when it comes from the loopback, when
/// the page of the frontend lives under `/monitor/`, and when the frontend
/// marks the request with the header of the application.
fn is_local_dev_app(request: &Request, remote: Option<IpAddr>) -> bool {
    let Some(remote) = remote else {
        return false;
    };
    if !remote.is_loopback() {
        return false;
    }
    let Some(authority) = authority_of(request) else {
        return false;
    };
    if !is_loopback_authority(&authority) {
        return false;
    }
    let Some(referrer) = request
        .headers()
        .get(header::REFERER)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Ok(referrer) = url::Url::parse(referrer) else {
        return false;
    };
    if !same_host_and_port(
        referrer.host_str().unwrap_or_default(),
        referrer.port_or_known_default(),
        &authority,
    ) {
        return false;
    }
    if !referrer
        .path()
        .to_ascii_lowercase()
        .starts_with("/monitor/")
    {
        return false;
    }
    if request
        .headers()
        .get(DEV_DATA_HEADER)
        .and_then(|value| value.to_str().ok())
        != Some("1")
    {
        return false;
    }
    // The original refuses the request when the frontend names another origin.
    match request
        .headers()
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(origin) => match url::Url::parse(origin) {
            Ok(origin) => same_host_and_port(
                origin.host_str().unwrap_or_default(),
                origin.port_or_known_default(),
                &authority,
            ),
            Err(_) => false,
        },
        None => true,
    }
}

/// Whether the request comes from the frontend of efbX itself.
///
/// The original reads the header `Origin`, or the header `Referer` when the
/// first one is missing, and it compares the address of that header with the
/// address of the request.
fn is_same_origin(request: &Request) -> bool {
    let source = request
        .headers()
        .get(header::ORIGIN)
        .or_else(|| request.headers().get(header::REFERER))
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(source) = source else {
        return false;
    };
    let Ok(source) = url::Url::parse(source) else {
        return false;
    };
    let Some(authority) = authority_of(request) else {
        return false;
    };
    same_host_and_port(
        source.host_str().unwrap_or_default(),
        source.port_or_known_default(),
        &authority,
    )
}

/// Whether a host and a port name the same place as an authority.
///
/// The original compares the host and the port of the address of the request
/// with the host and the port of the address of the frontend.
fn same_host_and_port(host: &str, port: Option<u16>, authority: &str) -> bool {
    let (authority_host, authority_port) = split_authority(authority);
    host.eq_ignore_ascii_case(&authority_host)
        && authority_port.is_none_or(|authority_port| Some(authority_port) == port)
}

/// The host and the port of an authority.
///
/// The original reads the authority of the address of the request, which
/// holds the host and the port.
fn split_authority(authority: &str) -> (String, Option<u16>) {
    let authority = authority.trim();
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            let port = tail
                .strip_prefix(':')
                .and_then(|port| port.parse::<u16>().ok());
            return (host.to_ascii_lowercase(), port);
        }
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => (
            host.to_ascii_lowercase(),
            port.parse::<u16>()
                .ok()
                .or(Some(0))
                .filter(|port| *port > 0),
        ),
        None => (authority.to_ascii_lowercase(), None),
    }
}

/// The authority of the address of the request.
///
/// The original reads the authority of the address of the request. The port
/// reads the authority of the address when it is known, and the header `Host`
/// otherwise.
fn authority_of(request: &Request) -> Option<String> {
    request
        .uri()
        .authority()
        .map(|authority| authority.as_str().to_owned())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
}

/// Whether the authority names the loopback of the machine of the pilot.
fn is_loopback_authority(authority: &str) -> bool {
    let (host, _) = split_authority(authority);
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

/// The value of a parameter of the query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim().to_owned());
        }
    }
    None
}

/// An answer with an error message.
///
/// The original answers every failure of the routes of the developers with the
/// same shape: the flag `success` is false and the key `error` names the
/// failure.
fn error_response(status: StatusCode, code: &str, style: JsonStyle) -> Response {
    let body = serde_json::to_vec(&json!({ "success": false, "error": code }))
        .unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, style.content_type());
    response
}

/// The kind of the JSON answer of the routes of the developers.
///
/// The original names the type of the content of the answer of the key of the
/// developer without a charset, and the type of the content of the answer of
/// the actions of the developers with a charset.
#[derive(Clone, Copy)]
enum JsonStyle {
    /// The type of the content of the key of the developer.
    Plain,
    /// The type of the content of the actions of the developers.
    Charset,
}

impl JsonStyle {
    /// The type of the content of the answer.
    fn content_type(self) -> HeaderValue {
        match self {
            JsonStyle::Plain => HeaderValue::from_static("application/json"),
            JsonStyle::Charset => HeaderValue::from_static("application/json; charset=utf-8"),
        }
    }
}

/// A plain-text answer.
fn text_response(status: StatusCode, body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    no_store(response)
}

/// An answer that holds the page of the service of the data.
fn html_response(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    no_store(response)
}

/// A response that forwards the body of the backend.
fn raw_response(status: StatusCode, body: Vec<u8>, style: JsonStyle) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, style.content_type());
    response
}

/// Marks a response of the routes of the developer as private.
///
/// The original sets the header before it writes the body, so every answer of
/// the routes carries it.
fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Marks a response of the key of the developer as private.
///
/// The original sets the header `Cache-Control` and the header `Pragma` before
/// it writes the body of the route.
fn private_response(mut response: Response) -> Response {
    response = no_store(response);
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{is_loopback_authority, query_parameter, split_authority};

    #[test]
    fn reads_the_page_of_the_data() {
        assert_eq!(
            query_parameter("page=users", "page"),
            Some("users".to_owned())
        );
        assert_eq!(query_parameter("", "page"), None);
    }

    #[test]
    fn names_the_loopback_of_the_machine() {
        assert!(is_loopback_authority("localhost:35810"));
        assert!(is_loopback_authority("127.0.0.1:35810"));
        assert!(!is_loopback_authority("192.168.0.5:35810"));
        assert!(!is_loopback_authority("efbx.local"));
    }

    #[test]
    fn reads_the_host_and_the_port_of_an_authority() {
        assert_eq!(
            split_authority("127.0.0.1:35810"),
            ("127.0.0.1".to_owned(), Some(35810))
        );
        assert_eq!(
            split_authority("[::1]:35810"),
            ("::1".to_owned(), Some(35810))
        );
        assert_eq!(
            split_authority("efbx.local"),
            ("efbx.local".to_owned(), None)
        );
    }
}
