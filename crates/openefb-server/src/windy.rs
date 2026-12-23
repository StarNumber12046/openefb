//! The map of the wind of efbX.
//!
//! The original connector lends the frontend a ticket for the map of the wind
//! and answers a redirection to the map of the wind of efbX. The ticket is
//! only given to a frame of the frontend of efbX, so that another site may
//! not use the account of the pilot.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`, at the line 28129.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value;

use super::AppState;

/// The version of the map of the wind that the original uses by default.
const DEFAULT_VERSION: &str = "20261119.2";

/// The timeout of one request to the service of the map of the wind.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The service of the map of the wind of efbX.
///
/// The original asks the backend of efbX for a ticket and it sends the pilot
/// to the map of the wind of efbX. The addresses of both services are
/// configurable, because the services of efbX are to be replaced.
pub(crate) struct WindyService {
    /// The address of the service that gives the ticket.
    ticket_origin: RwLock<Option<String>>,
    /// The address of the map of the wind.
    application: RwLock<String>,
}

impl WindyService {
    /// Builds the service of the map of the wind.
    pub(crate) fn new() -> Self {
        Self {
            ticket_origin: RwLock::new(super::vendor::service_address(
                super::vendor::WINDY_TICKET_VARIABLE,
                super::vendor::WINDY_TICKET,
            )),
            application: RwLock::new(
                super::vendor::service_address(
                    super::vendor::WINDY_APPLICATION_VARIABLE,
                    super::vendor::WINDY_APPLICATION,
                )
                .unwrap_or_else(|| super::vendor::WINDY_APPLICATION.to_owned()),
            ),
        }
    }

    /// Selects the addresses of the service of the map of the wind.
    pub(crate) fn set_origins(&self, ticket: Option<String>, application: Option<String>) {
        if let Ok(mut configured) = self.ticket_origin.write() {
            *configured = ticket;
        }
        if let (Some(application), Ok(mut configured)) = (application, self.application.write()) {
            *configured = application;
        }
    }

    /// The address of the service that gives the ticket.
    fn ticket_origin(&self) -> Option<String> {
        self.ticket_origin
            .read()
            .ok()
            .and_then(|origin| origin.clone())
    }

    /// The address of the map of the wind.
    fn application(&self) -> String {
        self.application
            .read()
            .ok()
            .map(|application| application.clone())
            .unwrap_or_else(|| super::vendor::WINDY_APPLICATION.to_owned())
    }
}

/// Answers `GET /efbx/windy/embed`.
///
/// The original only lends the ticket to a frame of its own frontend, and it
/// answers a redirection to the map of the wind of efbX.
pub(crate) async fn embed(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/windy/embed");
    }

    if !is_own_frame(&headers, &request) {
        return json_response(
            StatusCode::FORBIDDEN,
            serde_json::json!({
                "success": false,
                "error": "efbx_iframe_required",
            }),
        );
    }

    let Some(access_code) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({
                "success": false,
                "error": "Not signed in",
            }),
        );
    };

    let Some(ticket_origin) = state.windy.ticket_origin() else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "windy_embed_unavailable",
            }),
        );
    };

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, "the client of the map of the wind could not be built");
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({
                    "success": false,
                    "error": "windy_embed_unavailable",
                }),
            );
        }
    };
    let response = client
        .post(ticket_origin)
        .bearer_auth(access_code)
        .header(header::CONTENT_TYPE, "application/json")
        .body("")
        .send()
        .await;
    let Ok(response) = response else {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "windy_embed_unavailable",
            }),
        );
    };
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let mut answer = Response::new(Body::from(body));
        *answer.status_mut() = status;
        answer.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        answer
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return answer;
    }

    let ticket = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("ticket")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .map(|ticket| ticket.trim().to_owned())
        .filter(|ticket| !ticket.is_empty());
    let Some(ticket) = ticket else {
        tracing::warn!("the service of the map of the wind did not give a ticket");
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "success": false,
                "error": "windy_embed_unavailable",
            }),
        );
    };

    let version = query_parameter(request.uri().query().unwrap_or_default(), "v")
        .map(|value| value.trim().to_owned())
        .filter(|value| is_version(value))
        .unwrap_or_else(|| DEFAULT_VERSION.to_owned());
    let application = state.windy.application();

    let location = format!(
        "{application}?ticket={}&v={}",
        super::escape_data_string(&ticket),
        super::escape_data_string(&version)
    );
    let mut answer = Response::new(Body::empty());
    *answer.status_mut() = StatusCode::FOUND;
    if let Ok(value) = HeaderValue::from_str(&location) {
        answer.headers_mut().insert(header::LOCATION, value);
    }
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    answer
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    answer
}

/// Whether the request comes from a frame of the frontend of efbX.
///
/// The original compares the address of the request with the address of the
/// referrer, and it reads the headers that name the origin of the request.
fn is_own_frame(headers: &HeaderMap, request: &Request) -> bool {
    let Some(referrer) = headers
        .get(header::REFERER)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Ok(referrer) = url::Url::parse(referrer) else {
        return false;
    };
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let scheme = request
        .uri()
        .scheme_str()
        .map(str::to_owned)
        .unwrap_or_else(|| "http".to_owned());
    let authority = url::Url::parse(&format!("{scheme}://{host}"));
    let Ok(authority) = authority else {
        return false;
    };
    if !authority.scheme().eq_ignore_ascii_case(referrer.scheme())
        || !authority
            .host_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case(referrer.host_str().unwrap_or_default())
        || authority.port_or_known_default() != referrer.port_or_known_default()
    {
        return false;
    }

    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !fetch_site.trim().is_empty() && !fetch_site.eq_ignore_ascii_case("same-origin") {
        return false;
    }
    let fetch_dest = headers
        .get("sec-fetch-dest")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    fetch_dest.trim().is_empty() || fetch_dest.eq_ignore_ascii_case("iframe")
}

/// Whether a version of the map of the wind has the shape of the original.
fn is_version(value: &str) -> bool {
    let Some((date, build)) = value.split_once('.') else {
        return false;
    };
    date.len() == 8
        && date.chars().all(|character| character.is_ascii_digit())
        && !build.is_empty()
        && build.chars().all(|character| character.is_ascii_digit())
}

/// Reads the value of a parameter of a query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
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
