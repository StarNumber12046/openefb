//! HTTP framing that the original connector applies to every response.
//!
//! The original connector is a raw `HttpListener`. It writes the same
//! cross-origin headers onto every response before it evaluates the request,
//! so a denied API call, a static asset and an API result all carry them.
//! The access check removes the permissive origin again for API routes, and
//! two routes replace the headers with a stricter policy of their own.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::{connector_api::ConnectorApiAccess, endpoint_policy};

const ALLOW_ORIGIN: HeaderName = HeaderName::from_static("access-control-allow-origin");
const ALLOW_METHODS: HeaderName = HeaderName::from_static("access-control-allow-methods");
const ALLOW_HEADERS: HeaderName = HeaderName::from_static("access-control-allow-headers");
const ALLOW_PRIVATE_NETWORK: HeaderName =
    HeaderName::from_static("access-control-allow-private-network");
const CACHE_CONTROL: HeaderName = HeaderName::from_static("cache-control");
const ACCESS_ERROR: HeaderName = HeaderName::from_static("x-efbx-access-error");
/// The header that names the reason of the page of the subscription.
const PREMIUM_REQUIRED: HeaderName = HeaderName::from_static("x-efbx-premium-required");

/// The only origin that may read the device identity from the connector.
///
/// The original names the portal of the account, and the port keeps the
/// address of the original. The environment may replace it, so that the port
/// may work against another portal later.
const ACCOUNT_PORTAL_ORIGIN: &str = super::vendor::ACCOUNT_PORTAL;

/// The address of the portal of the account.
///
/// The original names the portal of the account in the headers of the answer
/// of the identity of the device. The environment may replace it.
fn account_portal_origin() -> &'static str {
    // The address of the environment lives as long as the process, so the
    // port keeps it in a value that never changes.
    static ORIGIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(|| {
        super::vendor::address(
            super::vendor::ACCOUNT_PORTAL_VARIABLE,
            ACCOUNT_PORTAL_ORIGIN,
        )
        .unwrap_or_else(|| ACCOUNT_PORTAL_ORIGIN.to_owned())
        // The browser compares the header of the answer with the origin of
        // the request, and an origin never carries a trailing slash.
        .trim_end_matches('/')
        .to_owned()
    })
}

/// The route that serves the device identity to the account portal.
const DEVICE_IDENTITY_ROUTE: &str = "/efbx/admin/macent";

/// The route that only accepts same-origin requests.
const PRIVATE_STORE_ROUTE: &str = "/efbx/private-store";

/// The routes that stay readable from every origin because they only serve
/// public flight-plan documents.
const PUBLIC_SIMBRIEF_ROUTES: &[&str] = &["/efbx/simbrief/json", "/efbx/simbrief/xml"];

/// Writes the cross-origin headers of the original connector onto every
/// response.
pub(crate) async fn cors(
    State(access): State<Arc<ConnectorApiAccess>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_ascii_lowercase();
    let mut response = next.run(request).await;
    apply_cors(response.headers_mut(), &path, access.enforcing());
    response
}

/// Adds the cross-origin headers for one route.
fn apply_cors(headers: &mut HeaderMap, path: &str, enforcing: bool) {
    if headers.contains_key(PREMIUM_REQUIRED) {
        // The original serves the page of the subscription before it checks
        // the access of the API, so the page keeps the permissive origin even
        // when the path of it is a route of the API.
        headers.insert(ALLOW_ORIGIN, HeaderValue::from_static("*"));
        return;
    }

    if path == PRIVATE_STORE_ROUTE {
        // The private store drops the cross-origin headers again because it
        // only serves same-origin requests.
        headers.remove(ALLOW_ORIGIN);
        headers.remove(ALLOW_METHODS);
        headers.remove(ALLOW_HEADERS);
        return;
    }

    headers.insert(
        ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
    );
    headers.insert(
        ALLOW_HEADERS,
        HeaderValue::from_static(
            "Content-Type, Accept, X-Requested-With, X-EFBX-Discord-UI, Range, If-Range, If-None-Match, If-Modified-Since",
        ),
    );

    if path == DEVICE_IDENTITY_ROUTE {
        if let Ok(origin) = HeaderValue::from_str(account_portal_origin()) {
            headers.insert(ALLOW_ORIGIN, origin);
        }
        headers.insert(ALLOW_PRIVATE_NETWORK, HeaderValue::from_static("true"));
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return;
    }

    if enforcing && endpoint_policy::is_api_path(path) && !PUBLIC_SIMBRIEF_ROUTES.contains(&path) {
        // The access check removes the permissive origin for API routes so
        // that a browser on another origin cannot read the answer.
        headers.remove(ALLOW_ORIGIN);
        return;
    }

    if headers.contains_key(ACCESS_ERROR) {
        // The denial response of the original connector removes the origin as
        // well, even when the audit mode let the request continue.
        headers.remove(ALLOW_ORIGIN);
        return;
    }

    headers.insert(ALLOW_ORIGIN, HeaderValue::from_static("*"));
}

/// Answers the preflight requests of the original connector.
///
/// Every `OPTIONS` request is answered with an empty body, except the
/// private store, which reports its own method-not-allowed answer.
pub(crate) async fn preflight(request: Request, next: Next) -> Response {
    if request.method() == Method::OPTIONS
        && request.uri().path().to_ascii_lowercase() != PRIVATE_STORE_ROUTE
    {
        return StatusCode::OK.into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::{apply_cors, ALLOW_HEADERS, ALLOW_METHODS, ALLOW_ORIGIN, ALLOW_PRIVATE_NETWORK};
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn writes_the_original_cross_origin_headers() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/js/common.js", true);

        assert_eq!(
            headers.get(ALLOW_ORIGIN),
            Some(&HeaderValue::from_static("*"))
        );
        assert_eq!(
            headers.get(ALLOW_METHODS),
            Some(&HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"))
        );
        assert_eq!(
            headers.get(ALLOW_HEADERS),
            Some(&HeaderValue::from_static(
                "Content-Type, Accept, X-Requested-With, X-EFBX-Discord-UI, Range, If-Range, If-None-Match, If-Modified-Since"
            ))
        );
        assert!(headers.get(ALLOW_PRIVATE_NETWORK).is_none());
    }

    #[test]
    fn removes_the_permissive_origin_for_api_routes() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/settings/get", true);

        assert!(headers.get(ALLOW_ORIGIN).is_none());
        assert!(headers.get(ALLOW_METHODS).is_some());
        assert!(headers.get(ALLOW_HEADERS).is_some());
    }

    #[test]
    fn keeps_the_permissive_origin_in_the_audit_mode() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/settings/get", false);

        assert_eq!(
            headers.get(ALLOW_ORIGIN),
            Some(&HeaderValue::from_static("*"))
        );
    }

    #[test]
    fn limits_the_device_identity_route_to_the_account_portal() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/admin/macent", true);

        assert_eq!(
            headers.get(ALLOW_ORIGIN),
            Some(&HeaderValue::from_static("https://account.efbx.io"))
        );
        assert_eq!(
            headers.get(ALLOW_PRIVATE_NETWORK),
            Some(&HeaderValue::from_static("true"))
        );
        assert_eq!(
            headers.get("cache-control"),
            Some(&HeaderValue::from_static("no-store"))
        );
    }

    #[test]
    fn removes_the_cross_origin_headers_for_the_private_store() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/private-store", true);

        assert!(headers.get(ALLOW_ORIGIN).is_none());
        assert!(headers.get(ALLOW_METHODS).is_none());
        assert!(headers.get(ALLOW_HEADERS).is_none());
    }
}
