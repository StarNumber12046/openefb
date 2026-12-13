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

/// The route that serves the device identity to the account portal.
const DEVICE_IDENTITY_ROUTE: &str = "/efbx/admin/macent";

/// The route that only accepts same-origin requests.
const PRIVATE_STORE_ROUTE: &str = "/efbx/private-store";

/// The routes that stay readable from every origin because they only serve
/// public flight-plan documents.
const PUBLIC_SIMBRIEF_ROUTES: &[&str] = &["/efbx/simbrief/json", "/efbx/simbrief/xml"];

/// The cross-origin policy of the running connector.
pub(crate) struct CorsPolicy {
    access: Arc<ConnectorApiAccess>,
    account_portal_origin: Option<HeaderValue>,
}

impl CorsPolicy {
    /// Creates the policy. An account portal that is not configured cannot
    /// read the device identity route.
    pub(crate) fn new(
        access: Arc<ConnectorApiAccess>,
        account_portal_origin: Option<String>,
    ) -> Self {
        let account_portal_origin = account_portal_origin.and_then(|origin| origin.parse().ok());
        Self {
            access,
            account_portal_origin,
        }
    }
}

/// Writes the cross-origin headers of the original connector onto every
/// response.
pub(crate) async fn cors(
    State(policy): State<Arc<CorsPolicy>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_ascii_lowercase();
    let mut response = next.run(request).await;
    apply_cors(
        response.headers_mut(),
        &path,
        policy.access.enforcing(),
        policy.account_portal_origin.as_ref(),
    );
    response
}

/// Adds the cross-origin headers for one route.
fn apply_cors(
    headers: &mut HeaderMap,
    path: &str,
    enforcing: bool,
    account_portal_origin: Option<&HeaderValue>,
) {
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
        if let Some(origin) = account_portal_origin {
            headers.insert(ALLOW_ORIGIN, origin.clone());
            headers.insert(ALLOW_PRIVATE_NETWORK, HeaderValue::from_static("true"));
        } else {
            // The portal is disabled when its origin is not configured. The
            // route must not fall back to a permissive browser policy.
            headers.remove(ALLOW_ORIGIN);
            headers.remove(ALLOW_PRIVATE_NETWORK);
        }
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

    fn account_portal_origin() -> HeaderValue {
        "https://portal.example.test"
            .parse()
            .expect("portal origin")
    }

    #[test]
    fn writes_the_original_cross_origin_headers() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/js/common.js", true, None);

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
        apply_cors(&mut headers, "/efbx/settings/get", true, None);

        assert!(headers.get(ALLOW_ORIGIN).is_none());
        assert!(headers.get(ALLOW_METHODS).is_some());
        assert!(headers.get(ALLOW_HEADERS).is_some());
    }

    #[test]
    fn keeps_the_permissive_origin_in_the_audit_mode() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/settings/get", false, None);

        assert_eq!(
            headers.get(ALLOW_ORIGIN),
            Some(&HeaderValue::from_static("*"))
        );
    }

    #[test]
    fn limits_the_device_identity_route_to_the_configured_account_portal() {
        let mut headers = HeaderMap::new();
        apply_cors(
            &mut headers,
            "/efbx/admin/macent",
            true,
            Some(&account_portal_origin()),
        );

        assert_eq!(headers.get(ALLOW_ORIGIN), Some(&account_portal_origin()));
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
    fn disables_cross_origin_access_when_the_account_portal_is_unset() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/admin/macent", true, None);

        assert!(headers.get(ALLOW_ORIGIN).is_none());
        assert!(headers.get(ALLOW_PRIVATE_NETWORK).is_none());
        assert_eq!(
            headers.get("cache-control"),
            Some(&HeaderValue::from_static("no-store"))
        );
    }

    #[test]
    fn removes_the_cross_origin_headers_for_the_private_store() {
        let mut headers = HeaderMap::new();
        apply_cors(&mut headers, "/efbx/private-store", true, None);

        assert!(headers.get(ALLOW_ORIGIN).is_none());
        assert!(headers.get(ALLOW_METHODS).is_none());
        assert!(headers.get(ALLOW_HEADERS).is_none());
    }
}
