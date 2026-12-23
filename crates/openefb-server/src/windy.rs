//! WindyPLUS map delivery and Windy Map Forecast API key bootstrap.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value;
use std::sync::RwLock;

use super::AppState;

const DEFAULT_VERSION: &str = "20261119.2";

/// Local configuration for WindyPLUS and Windy's Map Forecast API.
pub(crate) struct WindyService {
    backend_url: RwLock<String>,
}

impl WindyService {
    pub(crate) fn new() -> Self {
        let backend_url = std::env::var("OPENEFB_WINDY_BACKEND_URL")
            .or_else(|_| std::env::var(super::vendor::CLOUD_ORIGIN_VARIABLE))
            .unwrap_or_else(|_| "http://127.0.0.1:9876".to_owned());
        Self {
            backend_url: RwLock::new(backend_url),
        }
    }

    pub(crate) fn set_backend_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.backend_url.write() {
            *configured = url.unwrap_or_else(|| "http://127.0.0.1:9876".to_owned());
        }
    }

    fn backend_url(&self) -> String {
        self.backend_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| "http://127.0.0.1:9876".to_owned())
    }
}

/// Gives the local WindyPLUS page the configured Windy Map Forecast API key.
pub(crate) async fn bootstrap(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }
    if !is_same_origin_request(&headers, &request) {
        return json_response(
            StatusCode::FORBIDDEN,
            serde_json::json!({ "success": false, "error": "same_origin_required" }),
        );
    }
    if state.root_access_code().is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "success": false, "error": "Not signed in" }),
        );
    }
    let Some(token) = state.root_access_code() else {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "success": false, "error": "Not signed in" }),
        );
    };
    let result = reqwest::Client::new()
        .post(format!(
            "{}/windy/bootstrap",
            state.windy.backend_url().trim_end_matches('/')
        ))
        .bearer_auth(token)
        .send()
        .await;
    let Ok(result) = result else {
        return json_response(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({ "success": false, "error": "windy_backend_unavailable" }),
        );
    };
    let status = result.status();
    let body = result.json::<Value>().await.unwrap_or_else(
        |_| serde_json::json!({ "success": false, "error": "invalid_windy_backend_response" }),
    );
    let mut response = json_response(status, body);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// Redirects the WindyPLUS iframe to its local page, which initializes Windy's
/// official Map Forecast API directly.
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
            serde_json::json!({ "success": false, "error": "efbx_iframe_required" }),
        );
    }
    if state.root_access_code().is_none() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "success": false, "error": "Not signed in" }),
        );
    }

    let version = query_parameter(request.uri().query().unwrap_or_default(), "v")
        .map(|value| value.trim().to_owned())
        .filter(|value| is_version(value))
        .unwrap_or_else(|| DEFAULT_VERSION.to_owned());
    let location = format!(
        "{}?v={}",
        super::vendor::WINDY_APPLICATION,
        super::escape_data_string(&version)
    );
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::FOUND;
    if let Ok(value) = HeaderValue::from_str(&location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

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
    let Ok(authority) = url::Url::parse(&format!("{scheme}://{host}")) else {
        return false;
    };
    if !same_origin(&authority, &referrer) {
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

fn is_same_origin_request(headers: &HeaderMap, request: &Request) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| url::Url::parse(value).ok())
    else {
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
    url::Url::parse(&format!("{scheme}://{host}"))
        .is_ok_and(|authority| same_origin(&authority, &origin))
}

fn same_origin(left: &url::Url, right: &url::Url) -> bool {
    left.scheme().eq_ignore_ascii_case(right.scheme())
        && left
            .host_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case(right.host_str().unwrap_or_default())
        && left.port_or_known_default() == right.port_or_known_default()
}

fn is_version(value: &str) -> bool {
    let Some((date, build)) = value.split_once('.') else {
        return false;
    };
    date.len() == 8
        && date.chars().all(|character| character.is_ascii_digit())
        && !build.is_empty()
        && build.chars().all(|character| character.is_ascii_digit())
}

fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut response = json_response(
        StatusCode::METHOD_NOT_ALLOWED,
        serde_json::json!({ "success": false, "error": "method_not_allowed" }),
    );
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static(allow));
    response
}

fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}
