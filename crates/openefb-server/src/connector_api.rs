use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::Response;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use tracing::warn;
use url::Url;

use super::endpoint_policy;

const BOOTSTRAP_SCRIPT: &str = include_str!("connector_api_bootstrap.js");
const TOKEN_PLACEHOLDER: &str = "__EFBX_TOKEN_JSON__";
const SIGNED_OUT_ACCOUNT: &str = "signed-out";
const TOKEN_MAC_BYTES: usize = 32;
const ACCESS_HEADER: &str = "X-EFBX-Access";
const RESOURCE_COOKIE: &str = "EFBX-Resources";
const ACCESS_MODE_ENV: &str = "EFBX_API_ACCESS_MODE";

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiAccountError {
    EmptyAccount,
    AccountAlreadyBound,
}

impl fmt::Display for ApiAccountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyAccount => formatter.write_str("a verified account is required"),
            Self::AccountAlreadyBound => {
                formatter.write_str("changing the connector account requires a restart")
            }
        }
    }
}

impl std::error::Error for ApiAccountError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiTokenError {
    InvalidCaller,
}

impl fmt::Display for ApiTokenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCaller => formatter.write_str("invalid app identity"),
        }
    }
}

impl std::error::Error for ApiTokenError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccessDecision {
    pub(crate) allowed: bool,
    pub(crate) caller: String,
    pub(crate) reason: &'static str,
}

impl AccessDecision {
    fn allow(caller: impl Into<String>, reason: &'static str) -> Self {
        Self {
            allowed: true,
            caller: caller.into(),
            reason,
        }
    }

    fn deny(reason: &'static str) -> Self {
        Self::deny_as("unknown", reason)
    }

    fn deny_as(caller: impl Into<String>, reason: &'static str) -> Self {
        Self {
            allowed: false,
            caller: caller.into(),
            reason,
        }
    }
}

pub(crate) struct ConnectorApiAccess {
    boot_secret: [u8; 32],
    bound_account: RwLock<String>,
    enforce: bool,
    /// The key that the frontend carries when it asks for a file.
    ///
    /// The original writes the key of the picker into the script that it adds
    /// to every page of the window of efbX.
    picker_key: RwLock<String>,
}

impl ConnectorApiAccess {
    pub(crate) fn new() -> Result<Self, std::io::Error> {
        let mut boot_secret = [0_u8; 32];
        getrandom::fill(&mut boot_secret).map_err(|error| {
            std::io::Error::other(format!(
                "failed to create the connector API boot secret: {error}"
            ))
        })?;
        Ok(Self {
            boot_secret,
            bound_account: RwLock::new(SIGNED_OUT_ACCOUNT.to_owned()),
            enforce: std::env::var(ACCESS_MODE_ENV)
                .map(|mode| !mode.eq_ignore_ascii_case("audit"))
                .unwrap_or(true),
            picker_key: RwLock::new(String::new()),
        })
    }

    /// Selects the key that the frontend carries when it asks for a file.
    pub(crate) fn set_picker_key(&self, key: String) {
        if let Ok(mut configured) = self.picker_key.write() {
            *configured = key;
        }
    }

    /// The key that the frontend carries when it asks for a file.
    fn picker_key(&self) -> String {
        self.picker_key
            .read()
            .map(|key| key.clone())
            .unwrap_or_default()
    }

    pub(crate) fn bind_account(&self, account: &str) -> Result<(), ApiAccountError> {
        if account.trim().is_empty() {
            return Err(ApiAccountError::EmptyAccount);
        }

        let mut bound_account = self
            .bound_account
            .write()
            .map_err(|_| ApiAccountError::AccountAlreadyBound)?;
        if *bound_account != SIGNED_OUT_ACCOUNT && *bound_account != account {
            return Err(ApiAccountError::AccountAlreadyBound);
        }
        *bound_account = account.to_owned();
        Ok(())
    }

    pub(crate) fn signed_in_account(&self) -> Option<String> {
        self.bound_account
            .read()
            .ok()
            .filter(|account| account.as_str() != SIGNED_OUT_ACCOUNT)
            .map(|account| account.clone())
    }

    /// Whether the access policy is enforced.
    ///
    /// The original connector removes the permissive cross-origin header for
    /// API routes only while it enforces the policy.
    pub(crate) fn enforcing(&self) -> bool {
        self.enforce
    }

    pub(crate) fn create_token(&self, caller: &str) -> Result<String, ApiTokenError> {
        let caller = caller.to_ascii_lowercase();
        if !is_valid_caller(&caller) {
            return Err(ApiTokenError::InvalidCaller);
        }

        let account = self.current_account();
        let mac = self.create_mac(&account, &caller);
        Ok(format!("{caller}.{}", encode_hex(&mac)))
    }

    pub(crate) fn validate_token(&self, token: &str) -> Option<String> {
        if token.is_empty() || token.len() > 265 {
            return None;
        }
        let split = token.rfind('.')?;
        if split < 1 || token.len() - split - 1 != TOKEN_MAC_BYTES * 2 {
            return None;
        }
        let caller = &token[..split];
        if !is_valid_caller(caller) {
            return None;
        }
        let supplied = decode_hex(&token[split + 1..])?;
        let account = self.current_account();
        let mac = self.create_hmac(&account, caller);
        mac.verify_slice(&supplied).ok()?;
        Some(caller.to_owned())
    }

    pub(crate) fn inject_html(
        &self,
        original: &[u8],
        caller: &str,
    ) -> Result<Vec<u8>, ApiTokenError> {
        if matches!(caller, "connector" | "resources" | "unknown") {
            return Ok(original.to_vec());
        }

        let token = self.create_token(caller)?;
        let token_json = serde_json::to_string(&token).expect("an API token is valid JSON");
        let script = BOOTSTRAP_SCRIPT.replace(TOKEN_PLACEHOLDER, &token_json);
        // The original adds the script of the picker of the files to every
        // page of the window of efbX, so the frontend may ask for a file
        // without knowing the key of the picker.
        let picker = super::file_picker::picker_script(
            &self.picker_key(),
            &format!("http://localhost:{}", super::CONNECTOR_PORT),
        );
        // The original uses Encoding.UTF8.GetString, which replaces malformed
        // byte sequences instead of rejecting the entire document.
        let html = String::from_utf8_lossy(original);
        let insertion = html_insertion_point(&html);
        let mut injected = String::with_capacity(html.len() + script.len() + picker.len() + 128);
        injected.push_str(&html[..insertion]);
        injected.push_str("<script data-efbx-api-bootstrap>");
        injected.push_str(&script);
        injected.push_str("</script>");
        injected.push_str("<script data-efbx-upload-picker>");
        injected.push_str(&picker);
        injected.push_str("</script>");
        injected.push_str(&html[insertion..]);
        Ok(injected.into_bytes())
    }

    pub(crate) fn resource_token(&self) -> String {
        self.create_token("resources")
            .expect("the resources caller is valid")
    }

    pub(crate) fn evaluate(
        &self,
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
        remote: Option<IpAddr>,
    ) -> AccessDecision {
        let path = uri.path().to_lowercase();
        let method_name = method.as_str();
        if !endpoint_policy::is_api_path(&path) || method_name == "OPTIONS" {
            return AccessDecision::allow("unknown", "not_an_api_path");
        }

        let loopback = remote.is_some_and(|address| address.is_loopback());
        let private_network = remote.is_some_and(is_private_development_address);
        let request_url = request_url(uri, headers);
        let origin = header(headers, "Origin");
        let referrer = header(headers, "Referer");
        let fetch_site = header(headers, "Sec-Fetch-Site");
        let fetch_mode = header(headers, "Sec-Fetch-Mode");
        let fetch_dest = header(headers, "Sec-Fetch-Dest");
        let user_agent = header(headers, "User-Agent");
        let token = header(headers, ACCESS_HEADER);

        if loopback && matches!(method_name, "GET" | "HEAD") && path == "/efbx/diagnostics/memory" {
            return AccessDecision::allow("connector", "loopback_memory_diagnostics");
        }
        if matches!(
            path.as_str(),
            "/oauth/callback"
                | "/oauth/close"
                | "/oauth/discord/login"
                | "/oauth/discord/callback"
                | "/efbx/admin/macent"
        ) {
            return AccessDecision::allow("connector", "connector_endpoint");
        }
        if matches!(method_name, "GET" | "HEAD") && is_public_simbrief_route(&path) {
            return AccessDecision::allow("public-simbrief", "public_simbrief_endpoint");
        }

        if let Some(origin) = origin.filter(|value| !value.is_empty()) {
            let same_origin = Url::parse(origin)
                .ok()
                .zip(request_url.as_ref())
                .is_some_and(|(source, target)| same_origin(&source, target));
            if !same_origin {
                return AccessDecision::deny("cross_origin");
            }
        }

        if (loopback || private_network)
            && matches!(method_name, "GET" | "HEAD")
            && has_exact_development_query(uri)
            && endpoint_policy::allows("shell", method_name, &path)
        {
            return AccessDecision::allow("development", "loopback_dev_query");
        }
        if method_name == "POST" && path == "/efbx/dev/flights/taxi-in" {
            return AccessDecision::allow("development", "public_development_endpoint");
        }

        let cookie = cookie_value(headers, RESOURCE_COOKIE);
        if method_name == "POST"
            && path == "/efbx/vpilot/message"
            && loopback
            && token.is_none_or(str::is_empty)
            && cookie.as_deref().is_none_or(str::is_empty)
            && origin.is_none_or(str::is_empty)
            && referrer.is_none_or(str::is_empty)
            && fetch_site.is_none_or(str::is_empty)
            && fetch_mode.is_none_or(str::is_empty)
            && fetch_dest.is_none_or(str::is_empty)
        {
            return AccessDecision::allow("vpilot-bridge", "loopback_vpilot_bridge");
        }

        let ios_native = is_ios_native_request(method_name, &path, user_agent);
        let android_native = method_name == "GET"
            && path == "/simdata/status"
            && user_agent.is_some_and(is_android_native_user_agent);
        if token.is_none_or(str::is_empty)
            && (ios_native || android_native)
            && origin.is_none_or(str::is_empty)
            && referrer.is_none_or(str::is_empty)
            && fetch_site.is_none_or(str::is_empty)
            && fetch_mode.is_none_or(str::is_empty)
            && fetch_dest.is_none_or(str::is_empty)
        {
            let caller = if ios_native {
                "ios-native"
            } else {
                "android-native"
            };
            return AccessDecision::allow(caller, "legacy_native_compat");
        }

        let caller = if let Some(token) = token.filter(|value| !value.is_empty()) {
            let Some(valid_caller) = self.validate_token(token) else {
                return AccessDecision::deny("expired_or_invalid_token");
            };
            if valid_caller == "resources" {
                return AccessDecision::deny("expired_or_invalid_token");
            }
            if valid_caller == "connector" && !loopback {
                return AccessDecision::deny_as(valid_caller, "internal_token_requires_loopback");
            }
            valid_caller
        } else {
            if !matches!(method_name, "GET" | "HEAD")
                || !is_resource_route(&path)
                || cookie.as_deref() != Some(self.resource_token().as_str())
            {
                return AccessDecision::deny(if cookie.as_deref().is_none_or(str::is_empty) {
                    "missing_token"
                } else {
                    "app_header_required_or_resource_cookie_expired"
                });
            }

            let page = referrer
                .and_then(|value| Url::parse(value).ok())
                .zip(request_url.as_ref());
            let mut caller = page
                .as_ref()
                .and_then(|(page, request_url)| caller_from_page(page, request_url))
                .unwrap_or_else(|| "unknown".to_owned());
            if caller == "unknown"
                && referrer.is_none_or(str::is_empty)
                && fetch_site == Some("same-origin")
                && fetch_dest == Some("empty")
                && (path.starts_with("/efbx/navdata/")
                    || path.starts_with("/efbx/tiles/")
                    || path.starts_with("/efbx/sigwx/")
                    || path.starts_with("/efbx/weather/precipitation/"))
            {
                caller = "map-worker".to_owned();
            }
            if caller == "unknown" {
                return AccessDecision::deny("resource_page_required");
            }
            caller
        };

        if fetch_mode == Some("navigate")
            && fetch_dest == Some("document")
            && !is_resource_route(&path)
        {
            return AccessDecision::deny_as(&caller, "api_navigation");
        }
        if !endpoint_policy::allows(&caller, method_name, &path) {
            return AccessDecision::deny_as(&caller, "page_not_allowed");
        }

        AccessDecision::allow(caller, "authorized")
    }

    fn current_account(&self) -> String {
        self.bound_account
            .read()
            .map(|account| account.clone())
            .unwrap_or_else(|_| SIGNED_OUT_ACCOUNT.to_owned())
    }

    fn create_hmac(&self, account: &str, caller: &str) -> HmacSha256 {
        let mut mac =
            HmacSha256::new_from_slice(&self.boot_secret).expect("HMAC accepts a 32-byte key");
        mac.update(account.as_bytes());
        mac.update(b"\n");
        mac.update(caller.as_bytes());
        mac
    }

    fn create_mac(&self, account: &str, caller: &str) -> [u8; TOKEN_MAC_BYTES] {
        self.create_hmac(account, caller)
            .finalize()
            .into_bytes()
            .into()
    }
}

pub(crate) async fn guard(
    State(access): State<Arc<ConnectorApiAccess>>,
    request: Request,
    next: Next,
) -> Response {
    let remote = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|connect_info| connect_info.0.ip());
    let decision = access.evaluate(request.method(), request.uri(), request.headers(), remote);
    if decision.allowed {
        return next.run(request).await;
    }
    if !access.enforce
        && !request
            .uri()
            .path()
            .to_ascii_lowercase()
            .starts_with("/efbx/raven/")
    {
        return next.run(request).await;
    }

    warn!(
        caller = %decision.caller,
        reason = decision.reason,
        method = %request.method(),
        path = %request.uri().path(),
        "denied connector API request"
    );
    denied_response(decision.reason)
}

fn denied_response(reason: &'static str) -> Response {
    let body = br#"{"success":false,"error":"access_denied"}"#;
    let mut response = Response::new(Body::from(body.to_vec()));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response.headers_mut().insert(
        "cache-control",
        "no-store".parse().expect("a valid cache-control header"),
    );
    response.headers_mut().insert(
        "x-efbx-access-error",
        reason.parse().expect("a valid access error header"),
    );
    response.headers_mut().insert(
        "content-type",
        "application/json; charset=utf-8"
            .parse()
            .expect("a valid content-type header"),
    );
    response.headers_mut().insert(
        "content-length",
        body.len()
            .to_string()
            .parse()
            .expect("a valid content-length header"),
    );
    response
}

fn is_valid_caller(caller: &str) -> bool {
    !caller.is_empty()
        && caller.len() <= 200
        && caller.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_value(pair[0])?;
        let low = hex_value(pair[1])?;
        decoded.push((high << 4) | low);
    }
    Some(decoded)
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn html_insertion_point(html: &str) -> usize {
    if let Some(end) = find_html_tag_end(html, "head") {
        return end;
    }

    let html_tag = find_html_tag_end(html, "html");
    let doctype_tag = find_html_tag_end(html, "!doctype");
    match (html_tag, doctype_tag) {
        (Some(html_tag), Some(doctype_tag)) => html_tag.min(doctype_tag),
        (Some(position), None) | (None, Some(position)) => position,
        (None, None) => 0,
    }
}

fn find_html_tag_end(html: &str, tag_name: &str) -> Option<usize> {
    let lowercase = html.to_ascii_lowercase();
    let mut search_start = 0;
    while let Some(relative_start) = lowercase[search_start..].find(&format!("<{tag_name}")) {
        let start = search_start + relative_start;
        let after_name = start + 1 + tag_name.len();
        let has_word_boundary = lowercase
            .as_bytes()
            .get(after_name)
            .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_');
        if has_word_boundary {
            if let Some(relative_end) = lowercase[after_name..].find('>') {
                return Some(after_name + relative_end + 1);
            }
        }
        search_start = after_name;
    }
    None
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookies = header(headers, "Cookie")?;
    cookies.split(';').find_map(|cookie| {
        let (key, value) = cookie.trim().split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_owned())
    })
}

fn request_url(uri: &Uri, headers: &HeaderMap) -> Option<Url> {
    let authority = uri
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| header(headers, "Host"))?;
    let mut url = Url::parse(&format!("http://{authority}")).ok()?;
    url.set_path(uri.path());
    url.set_query(uri.query());
    Some(url)
}

fn same_origin(source: &Url, target: &Url) -> bool {
    source.scheme() == target.scheme()
        && source.port_or_known_default() == target.port_or_known_default()
        && source
            .host_str()
            .zip(target.host_str())
            .is_some_and(|(source, target)| source.eq_ignore_ascii_case(target))
}

fn is_public_simbrief_route(path: &str) -> bool {
    matches!(path, "/efbx/simbrief/json" | "/efbx/simbrief/xml")
}

fn is_resource_route(path: &str) -> bool {
    matches!(
        path,
        "/efbx/airlines/logo"
            | "/efbx/vpilot/events"
            | "/efbx/charts"
            | "/efbx/manuals/render"
            | "/efbx/screenshots/render"
            | "/efbx/image/get"
            | "/efbx/gsx/fuel/operator-logo"
            | "/efbx/audio/last-transmission"
            | "/efbx/windy/embed"
            | "/efbx/apps/install/bin"
            | "/efbx/settings/events"
    ) || path.starts_with("/efbx/tiles/")
        || path.starts_with("/efbx/navdata/")
        || path.starts_with("/efbx/sigwx/")
        || path.starts_with("/efbx/weather/precipitation/")
}

fn caller_from_page(page: &Url, request_url: &Url) -> Option<String> {
    if !same_origin(page, request_url) {
        return None;
    }
    let path = page.path().to_lowercase();
    if matches!(
        path.as_str(),
        "/" | "/index.html" | "/index_inval.html" | "/index_login.html"
    ) {
        return Some("shell".to_owned());
    }
    if path == "/js/pdf.worker.js" {
        return Some("pdfviewer".to_owned());
    }
    let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
    if parts.len() < 2
        || !is_valid_caller(parts[0])
        || !(parts.last().is_some_and(|part| {
            part.ends_with(".html") || part.ends_with(".htm") || part.ends_with(".js")
        }))
    {
        return None;
    }
    Some(parts[0].to_owned())
}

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

fn has_exact_development_query(uri: &Uri) -> bool {
    let Some(query) = uri.query() else {
        return false;
    };
    if query.len() <= 1 {
        return false;
    }

    let mut matches = 0_usize;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let Some(name) = decode_form_component(name) else {
            return false;
        };
        let Some(value) = decode_form_component(value) else {
            return false;
        };
        if name.eq_ignore_ascii_case("dev") {
            matches += 1;
            if value != "1" {
                return false;
            }
        }
    }
    matches == 1
}

fn decode_form_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' => {
                if index + 2 >= bytes.len() {
                    return None;
                }
                let high = hex_value(bytes[index + 1])?;
                let low = hex_value(bytes[index + 2])?;
                decoded.push((high << 4) | low);
                index += 3;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

fn is_ios_native_request(method: &str, path: &str, user_agent: Option<&str>) -> bool {
    let allowed_path = (method == "GET"
        && matches!(
            path,
            "/simdata/status"
                | "/efbx/flights/current"
                | "/efbx/simbrief"
                | "/efbx/simdata"
                | "/efbx/airlines/logo"
        ))
        || (method == "POST" && path == "/efbx/liveactivity/register");
    allowed_path
        && user_agent.is_some_and(|value| {
            value.len() <= 200 && {
                let parts = value.split(' ').collect::<Vec<_>>();
                parts.len() == 3
                    && is_versioned_user_agent(parts[0], "efbX/")
                    && is_versioned_user_agent(parts[1], "CFNetwork/")
                    && is_versioned_user_agent(parts[2], "Darwin/")
            }
        })
}

fn is_android_native_user_agent(user_agent: &str) -> bool {
    user_agent.len() <= 200 && is_versioned_user_agent(user_agent, "okhttp/")
}

fn is_versioned_user_agent(value: &str, prefix: &str) -> bool {
    let Some(version) = value.strip_prefix(prefix) else {
        return false;
    };
    !version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::{
        decode_form_component, has_exact_development_query, ApiAccountError, ConnectorApiAccess,
    };
    use axum::http::Uri;

    fn access() -> ConnectorApiAccess {
        ConnectorApiAccess::new().expect("create connector API access")
    }

    #[test]
    fn binds_one_account_and_validates_its_tokens() {
        let access = access();
        assert!(access.bind_account("12345").is_ok());
        assert_eq!(access.signed_in_account().as_deref(), Some("12345"));

        let token = access.create_token("shell").expect("create shell token");
        assert!(token.starts_with("shell."));
        assert_eq!(token.len(), "shell.".len() + 64);
        assert_eq!(access.validate_token(&token).as_deref(), Some("shell"));

        let mut tampered = token.into_bytes();
        tampered[0] = b'S';
        assert!(access
            .validate_token(&String::from_utf8(tampered).unwrap())
            .is_none());
        assert!(access.validate_token("shell.not-a-mac").is_none());
    }

    #[test]
    fn refuses_to_change_a_bound_account() {
        let access = access();
        access.bind_account("12345").expect("bind account");
        assert_eq!(
            access.bind_account("67890"),
            Err(ApiAccountError::AccountAlreadyBound)
        );
        access
            .bind_account("12345")
            .expect("rebind the same account");
    }

    #[test]
    fn injects_bootstrap_after_the_head_tag() {
        let access = access();
        access.bind_account("12345").expect("bind account");
        let html = b"<!doctype html><html><head><title>efbX</title></head><body></body></html>";
        let injected = access.inject_html(html, "shell").expect("inject HTML");
        let injected = String::from_utf8(injected).expect("UTF-8 HTML");
        let script = injected
            .find("<script data-efbx-api-bootstrap>")
            .expect("bootstrap script");
        let head = injected.find("<head>").expect("head");
        let title = injected.find("<title>").expect("title");
        assert!(script > head);
        assert!(script < title);
        assert!(injected.contains("const token = \"shell."));
    }

    #[test]
    fn leaves_internal_callers_unchanged() {
        let access = access();
        let html = b"<html></html>";
        assert_eq!(
            access
                .inject_html(html, "resources")
                .expect("inject resources"),
            html
        );
    }

    #[test]
    fn recognizes_only_the_exact_development_query() {
        assert!(has_exact_development_query(&Uri::from_static(
            "/efbx/charts?dev=1"
        )));
        assert!(has_exact_development_query(&Uri::from_static(
            "/efbx/charts?DEV=1"
        )));
        assert!(!has_exact_development_query(&Uri::from_static(
            "/efbx/charts?dev=1&dev=1"
        )));
        assert!(!has_exact_development_query(&Uri::from_static(
            "/efbx/charts?dev=2"
        )));
        assert!(!has_exact_development_query(&Uri::from_static(
            "/efbx/charts?dev=01"
        )));
        assert_eq!(
            decode_form_component("dev%2Dquery+value").as_deref(),
            Some("dev-query value")
        );
    }
}
