//! The page of the subscription of the premium apps.
//!
//! The original connector answers every request of a device that is not the
//! local machine with this page while the account of efbX carries no premium
//! subscription. The check runs before the access check of the API, so the
//! device of the pilot reads the page even when it carries no token of the
//! connector.
//!
//! The original keeps the page and the two pictures of it inside its
//! assembly. The port keeps the page in the source of the connector and it
//! draws the pictures of the page itself, because the animation of the
//! original weighs forty megabytes and the logo of the original belongs to
//! the frontend that the port already serves from the installation.

use std::net::{IpAddr, SocketAddr};

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

use super::AppState;

/// The page of the subscription.
const PAGE: &str = include_str!("premium_required.html");

/// The routes that stay readable without a premium subscription.
const PUBLIC_SIMBRIEF_ROUTES: &[&str] = &["/efbx/simbrief/json", "/efbx/simbrief/xml"];

/// The route that carries the identity of the device.
const DEVICE_IDENTITY_ROUTE: &str = "/efbx/admin/macent";

/// The route that reports the state of the simulator.
const SIMDATA_STATUS_ROUTE: &str = "/simdata/status";

/// The mark of the user agent of the native application of a phone.
const REMOTE_APP_MARK: &str = "efbX-Remote-App";

/// The longest user agent that the original reads.
const MAXIMUM_USER_AGENT: usize = 1000;

/// The header that names the reason of the page.
const PREMIUM_REQUIRED_HEADER: &str = "x-efbx-premium-required";

/// Serves the page of the subscription to a device without a subscription.
///
/// The original serves the page before it checks the access of the API, so
/// the middleware of the port runs before the check of the access.
pub(crate) async fn guard(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
    next: Next,
) -> Response {
    let remote = connect_info.map(|extension| extension.0.ip());
    let path = request.uri().path().to_ascii_lowercase();
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok());
    if !should_serve(
        state.account_status().is_premium,
        request.method(),
        &path,
        remote,
        user_agent,
    ) {
        return next.run(request).await;
    }
    page()
}

/// Whether the port answers the request with the page of the subscription.
///
/// The original keeps the same order: a premium account reads the normal
/// answer, the native application of a phone reads the normal answer, the
/// local machine reads the normal answer, and the routes that carry the
/// state of the simulator, the public flight plans and the identity of the
/// device stay readable.
fn should_serve(
    premium: bool,
    method: &Method,
    path: &str,
    remote: Option<IpAddr>,
    user_agent: Option<&str>,
) -> bool {
    if premium {
        return false;
    }
    if is_remote_native_app(user_agent) {
        return false;
    }
    if !is_external_device(remote) {
        return false;
    }
    if method == Method::GET && path == SIMDATA_STATUS_ROUTE {
        return false;
    }
    if (*method == Method::GET || *method == Method::HEAD) && PUBLIC_SIMBRIEF_ROUTES.contains(&path)
    {
        return false;
    }
    if path == DEVICE_IDENTITY_ROUTE {
        return false;
    }
    true
}

/// Whether the request comes from a device that is not the local machine.
///
/// The original reads the address of the other end of the connection and
/// treats every address that is not the loopback as an external device.
fn is_external_device(remote: Option<IpAddr>) -> bool {
    let Some(address) = remote else {
        return false;
    };
    let address = match address {
        IpAddr::V6(mapped) => match mapped.to_ipv4_mapped() {
            Some(ipv4) => IpAddr::V4(ipv4),
            None => IpAddr::V6(mapped),
        },
        other => other,
    };
    !address.is_loopback()
}

/// Whether the request comes from the native application of a phone.
///
/// The original names the application in the user agent and it lets the
/// application read the connector while the account has no subscription.
fn is_remote_native_app(user_agent: Option<&str>) -> bool {
    let Some(value) = user_agent else {
        return false;
    };
    if value.is_empty() || value.len() > MAXIMUM_USER_AGENT {
        return false;
    }
    value
        .to_ascii_lowercase()
        .contains(&REMOTE_APP_MARK.to_ascii_lowercase())
}

/// The page of the subscription.
///
/// The original writes the page with the header of the reason, without a
/// cache and with a policy of the content that forbids everything but the
/// style of the page.
fn page() -> Response {
    let mut response = Response::new(Body::from(PAGE));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        PREMIUM_REQUIRED_HEADER,
        HeaderValue::from_static("premium_apps"),
    );
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    );
    response
}

/// The answer of a picture of the page that the port does not keep.
///
/// The original answers an empty body with the status `404` when the picture
/// is not inside its assembly.
pub(crate) fn missing_asset() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

#[cfg(test)]
mod tests {
    use axum::http::Method;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{is_external_device, is_remote_native_app, should_serve, MAXIMUM_USER_AGENT};

    /// The address of a device that is not the local machine.
    fn external() -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))
    }

    #[test]
    fn serves_the_page_to_an_external_device() {
        assert!(should_serve(
            false,
            &Method::GET,
            "/",
            Some(external()),
            None
        ));
        assert!(should_serve(
            false,
            &Method::POST,
            "/efbx/settings/get",
            Some(external()),
            None
        ));
    }

    #[test]
    fn keeps_the_normal_answer_for_a_premium_account() {
        assert!(!should_serve(
            true,
            &Method::GET,
            "/",
            Some(external()),
            None
        ));
    }

    #[test]
    fn keeps_the_normal_answer_for_the_local_machine() {
        assert!(!should_serve(
            false,
            &Method::GET,
            "/",
            Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            None
        ));
        assert!(!should_serve(
            false,
            &Method::GET,
            "/",
            Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
            None
        ));
        assert!(!should_serve(false, &Method::GET, "/", None, None));
    }

    #[test]
    fn keeps_the_normal_answer_for_the_native_application_of_a_phone() {
        assert!(!should_serve(
            false,
            &Method::GET,
            "/",
            Some(external()),
            Some("efbX-Remote-App/1.2.3")
        ));
        // The original looks for the mark of the application inside the user
        // agent, so every user agent that carries it reads the normal answer.
        assert!(!should_serve(
            false,
            &Method::GET,
            "/",
            Some(external()),
            Some("efbX-Remote-App")
        ));
        assert!(should_serve(
            false,
            &Method::GET,
            "/",
            Some(external()),
            Some("efbX-Remote/1.2.3")
        ));
    }

    #[test]
    fn keeps_the_readable_routes_readable() {
        assert!(!should_serve(
            false,
            &Method::GET,
            "/simdata/status",
            Some(external()),
            None
        ));
        assert!(!should_serve(
            false,
            &Method::GET,
            "/efbx/simbrief/json",
            Some(external()),
            None
        ));
        assert!(!should_serve(
            false,
            &Method::HEAD,
            "/efbx/simbrief/xml",
            Some(external()),
            None
        ));
        assert!(!should_serve(
            false,
            &Method::GET,
            "/efbx/admin/macent",
            Some(external()),
            None
        ));
    }

    #[test]
    fn reads_the_address_of_the_other_end() {
        assert!(is_external_device(Some(external())));
        assert!(is_external_device(Some(IpAddr::V6(
            "::ffff:192.168.1.20".parse().expect("a mapped address")
        ))));
        assert!(!is_external_device(Some(IpAddr::V4(Ipv4Addr::LOCALHOST))));
    }

    #[test]
    fn reads_the_user_agent_of_the_phone() {
        assert!(is_remote_native_app(Some("efbX-Remote-App/1.2.3")));
        assert!(!is_remote_native_app(Some("Mozilla/5.0")));
        assert!(!is_remote_native_app(Some("")));
        assert!(!is_remote_native_app(None));
        let long = "x".repeat(MAXIMUM_USER_AGENT + 1);
        assert!(!is_remote_native_app(Some(long.as_str())));
    }
}
