//! The routes of the connection of Navigraph.
//!
//! `GET /efbx/navigraph/session` publishes the state of the connection of the
//! account, `POST /efbx/navigraph/disconnect` removes it,
//! `POST /efbx/navigraph/auth` performs the connection of the device and
//! `POST /efbx/navigraph/refresh` renews the token of the connection. The
//! credentials live in the file `Navigraph.json` of the folder of the account,
//! exactly like the original does.
//!
//! The original asks the backend of efbX for the connection itself. That call
//! waits for the replacement of the origin, so the port reads the address of
//! the service from the configuration and reports that the service is
//! unavailable when the configuration names no address.

use std::path::PathBuf;
use std::sync::RwLock;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};

use super::AppState;

/// The time that the client of the connection waits for the service.
const AUTH_TIMEOUT: Duration = Duration::from_secs(35);

/// The largest body of a request of the connection that the port reads.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The path of the script of the service that connects the device.
const AUTH_SCRIPT: &str = "simbriefDeviceAuth.php";

/// The path of the script of the service that renews the token.
const REFRESH_SCRIPT: &str = "refreshAccessToken.php";

/// The keys of the credentials of the renewal that the original hides from
/// the client.
const REFRESH_CREDENTIAL_KEYS: [&str; 5] = [
    "refreshToken",
    "temp_refreshToken",
    "vatsimRefreshToken",
    "simbrief_refresh_token",
    "refresh_token",
];

/// The credentials of the connection of Navigraph of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NavigraphCredentials {
    /// The token of the connection.
    pub(crate) access_token: String,
    /// The token that renews the connection.
    pub(crate) refresh_token: String,
    /// The kind of the token of the connection.
    pub(crate) token_type: String,
    /// The time that the token of the connection remains valid.
    pub(crate) expires_in: String,
}

/// The store of the credentials of Navigraph.
///
/// The original keeps the credentials of the account in the file
/// `Navigraph.json` below the folder of the account and refuses the
/// credentials that another account owns.
#[derive(Debug)]
pub(crate) struct NavigraphStore {
    users_root: RwLock<Option<PathBuf>>,
    /// The address of the service that connects the device and that renews
    /// the token.
    origin: RwLock<Option<String>>,
    /// The client of the service.
    client: Client,
}

impl Default for NavigraphStore {
    fn default() -> Self {
        Self::new()
    }
}

impl NavigraphStore {
    /// Builds the store of the credentials.
    ///
    /// The original names the address of the service of efbX in its own code,
    /// and the port keeps it, so that the port works against the service of
    /// efbX. The environment or the caller may replace it, so that the port
    /// may work against another service later.
    pub(crate) fn new() -> Self {
        Self {
            users_root: RwLock::new(None),
            origin: RwLock::new(super::vendor::service_address(
                super::vendor::NAVIGRAPH_VARIABLE,
                super::vendor::NAVIGRAPH,
            )),
            client: Client::builder()
                .timeout(AUTH_TIMEOUT)
                .build()
                .unwrap_or_default(),
        }
    }

    /// Selects the root that holds the folders of the accounts.
    pub(crate) fn set_users_root(&self, root: Option<PathBuf>) {
        if let Ok(mut configured) = self.users_root.write() {
            *configured = root;
        }
    }

    /// Selects the address of the service of the connection.
    ///
    /// The original names the scripts of the service of efbX. The port has no
    /// address of its own, because the service of efbX is to be replaced, so a
    /// missing value disables the routes of the connection.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin.map(|origin| {
                if origin.ends_with('/') {
                    origin
                } else {
                    format!("{origin}/")
                }
            });
        }
    }

    /// The address of the service of the connection.
    fn origin(&self) -> Option<String> {
        self.origin.read().ok().and_then(|origin| origin.clone())
    }

    /// The address of the script that connects the device.
    fn auth_endpoint(&self) -> Option<String> {
        self.origin().map(|origin| format!("{origin}{AUTH_SCRIPT}"))
    }

    /// The address of the script that renews the token.
    fn refresh_endpoint(&self) -> Option<String> {
        self.origin()
            .map(|origin| format!("{origin}{REFRESH_SCRIPT}"))
    }

    /// The path of the credentials of an account.
    fn path(&self, account: &str) -> Option<PathBuf> {
        let root = self
            .users_root
            .read()
            .ok()
            .and_then(|root| root.as_deref().map(PathBuf::from))?;
        Some(
            root.join(super::oauth::safe_user_folder_name(account))
                .join("Navigraph.json"),
        )
    }

    /// The credentials of an account.
    ///
    /// The original reports no connection when the account owns no refresh
    /// token and refuses the credentials of another account.
    pub(crate) fn connection_for(&self, account: Option<&str>) -> Option<NavigraphCredentials> {
        let account = account?;
        let path = self.path(account)?;
        let bytes = std::fs::read(path).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;

        let owner = value
            .get("ownerUserId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if owner != account {
            return None;
        }

        let credentials = NavigraphCredentials {
            access_token: credential(&value, "simbrief_access_token"),
            refresh_token: credential(&value, "simbrief_refresh_token"),
            token_type: credential(&value, "simbrief_token_type"),
            expires_in: credential(&value, "simbrief_expires_in"),
        };
        if credentials.refresh_token.trim().is_empty() {
            return None;
        }
        Some(credentials)
    }

    /// Writes the credentials of an account.
    ///
    /// The original writes the credentials of the account atomically and
    /// refuses to write them when no account owns them.
    pub(crate) fn save(&self, account: Option<&str>, credentials: &NavigraphCredentials) -> bool {
        let Some(account) = account else {
            return false;
        };
        let Some(path) = self.path(account) else {
            return false;
        };
        let value = json!({
            "version": 1,
            "ownerUserId": account,
            "simbrief_access_token": credentials.access_token,
            "simbrief_refresh_token": credentials.refresh_token,
            "simbrief_token_type": credentials.token_type,
            "simbrief_expires_in": credentials.expires_in,
        });
        let Ok(bytes) = serde_json::to_vec_pretty(&value) else {
            return false;
        };
        super::settings_file::write_document_atomically(&path, &bytes).is_ok()
    }

    /// Removes the credentials of an account.
    ///
    /// The original reports the removal of the credentials as a success even
    /// when the account owns none.
    pub(crate) fn clear(&self, account: Option<&str>) -> bool {
        let Some(account) = account else {
            return false;
        };
        let Some(path) = self.path(account) else {
            return false;
        };
        match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }
}

/// The text of a credential of the connection.
fn credential(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The text of a token of the answer of the service.
fn token(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// The response of `GET /efbx/navigraph/session`.
pub(crate) async fn session(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/session");
    }

    let credentials = state
        .navigraph
        .connection_for(state.api_access.signed_in_account().as_deref());
    let connected = credentials.is_some();
    let credentials = credentials.unwrap_or_default();
    json_response(
        StatusCode::OK,
        json!({
            "connected": connected,
            "refresh_token_available": connected,
            "access_token": if connected { credentials.access_token } else { String::new() },
            "expires_in": if connected { credentials.expires_in } else { String::new() },
            "token_type": if connected { credentials.token_type } else { String::new() },
        }),
    )
}

/// The response of `POST /efbx/navigraph/disconnect`.
pub(crate) async fn disconnect(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/disconnect");
    }

    let account = state.api_access.signed_in_account();
    if state.navigraph.clear(account.as_deref()) {
        json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "connected": false,
            }),
        )
    } else {
        json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "disconnect_failed",
            }),
        )
    }
}

/// The response of `POST /efbx/navigraph/auth`.
///
/// The original reads a body of the form `action=start` or `action=poll`,
/// hands the body to the service of efbX and keeps the tokens of the answer
/// when the service approved the connection.
pub(crate) async fn auth(
    State(state): State<AppState>,
    method: Method,
    request: axum::extract::Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/auth");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return failure(StatusCode::BAD_GATEWAY, "auth_unavailable"),
    };
    let form = parse_form_body(&String::from_utf8_lossy(&body));

    // The original accepts only the actions that start and that poll the
    // connection of the device.
    let action = form
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("action"))
        .map(|(_, value)| value.as_str());
    if !matches!(action, Some("start") | Some("poll")) {
        return failure(StatusCode::BAD_REQUEST, "invalid_action");
    }

    let Some(endpoint) = state.navigraph.auth_endpoint() else {
        return failure(StatusCode::BAD_GATEWAY, "auth_unavailable");
    };

    let payload = encode_form(&form);
    let upstream = match state
        .navigraph
        .client
        .post(endpoint)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(payload)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return failure(StatusCode::GATEWAY_TIMEOUT, "auth_timeout")
        }
        Err(_) => return failure(StatusCode::BAD_GATEWAY, "auth_unavailable"),
    };

    let status = upstream.status();
    let text = match upstream.text().await {
        Ok(text) => text,
        Err(error) if error.is_timeout() => {
            return failure(StatusCode::GATEWAY_TIMEOUT, "auth_timeout")
        }
        Err(_) => return failure(StatusCode::BAD_GATEWAY, "auth_unavailable"),
    };

    // The original expects the service to answer with a document of JSON.
    let Ok(mut answer) = serde_json::from_str::<Value>(&text) else {
        return failure(StatusCode::BAD_GATEWAY, "invalid_auth_response");
    };

    // The original keeps the tokens of the answer when the service approved
    // the connection of the device.
    if answer.get("status").and_then(Value::as_str) == Some("approved") {
        let Some(credentials) = credentials_of(&answer, None) else {
            return failure(StatusCode::BAD_GATEWAY, "auth_tokens_not_saved");
        };
        if !state.navigraph.save(
            state.api_access.signed_in_account().as_deref(),
            &credentials,
        ) {
            return failure(StatusCode::BAD_GATEWAY, "auth_tokens_not_saved");
        }
        answer = client_response(answer);
    }

    json_response(status, answer)
}

/// The response of `POST /efbx/navigraph/refresh`.
///
/// The original hands the token of the renewal to the service of efbX and
/// keeps the tokens of the answer when the service renewed them.
pub(crate) async fn refresh(
    State(state): State<AppState>,
    method: Method,
    request: axum::extract::Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/refresh");
    }

    // The original ignores the body of the request of the renewal and only
    // reads the token that it already owns.
    let _ = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await;

    // The original refuses the renewal when the account owns no connection.
    let Some(existing) = state
        .navigraph
        .connection_for(state.api_access.signed_in_account().as_deref())
    else {
        return failure(StatusCode::UNAUTHORIZED, "not_connected");
    };

    let Some(endpoint) = state.navigraph.refresh_endpoint() else {
        return failure(StatusCode::BAD_GATEWAY, "refresh_unavailable");
    };

    let payload = encode_form(&[("refreshToken".to_owned(), existing.refresh_token.clone())]);
    let upstream = match state
        .navigraph
        .client
        .post(endpoint)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(payload)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return failure(StatusCode::GATEWAY_TIMEOUT, "refresh_timeout")
        }
        Err(_) => return failure(StatusCode::BAD_GATEWAY, "refresh_unavailable"),
    };

    let status = upstream.status();
    let text = match upstream.text().await {
        Ok(text) => text,
        Err(error) if error.is_timeout() => {
            return failure(StatusCode::GATEWAY_TIMEOUT, "refresh_timeout")
        }
        Err(_) => return failure(StatusCode::BAD_GATEWAY, "refresh_unavailable"),
    };

    // The original expects the service to answer with a document of JSON.
    let Ok(answer) = serde_json::from_str::<Value>(&text) else {
        return failure(StatusCode::BAD_GATEWAY, "invalid_refresh_response");
    };

    // The original hands the refusal of the service to the frontend without
    // the credentials of the renewal.
    if !status.is_success() || answer.get("error").is_some() {
        let mut answer = answer;
        remove_refresh_credentials(&mut answer);
        return json_response(status, answer);
    }

    let Some(credentials) = credentials_of(&answer, Some(&existing.refresh_token)) else {
        return failure(StatusCode::BAD_GATEWAY, "refreshed_tokens_not_saved");
    };
    if !state.navigraph.save(
        state.api_access.signed_in_account().as_deref(),
        &credentials,
    ) {
        return failure(StatusCode::BAD_GATEWAY, "refreshed_tokens_not_saved");
    }

    json_response(StatusCode::OK, client_response(answer))
}

/// The tokens of the answer of the service.
///
/// The original refuses the answer that names no token of the connection and
/// keeps the token of the renewal that it already owns when the service names
/// no new one.
fn credentials_of(
    answer: &Value,
    existing_refresh_token: Option<&str>,
) -> Option<NavigraphCredentials> {
    let access_token = token(answer, "access_token");
    let mut refresh_token = token(answer, "refresh_token");
    if refresh_token.trim().is_empty() {
        refresh_token = existing_refresh_token.unwrap_or_default().trim().to_owned();
    }
    if access_token.trim().is_empty() || refresh_token.trim().is_empty() {
        return None;
    }
    Some(NavigraphCredentials {
        access_token,
        refresh_token,
        token_type: token(answer, "token_type"),
        expires_in: token(answer, "expires_in"),
    })
}

/// The answer of the service that the frontend may read.
///
/// The original hides the credentials of the renewal and publishes that the
/// account owns a connection.
fn client_response(answer: Value) -> Value {
    let mut answer = answer;
    remove_refresh_credentials(&mut answer);
    if let Some(object) = answer.as_object_mut() {
        object.insert("refresh_token_available".to_owned(), Value::Bool(true));
        object.insert("connected".to_owned(), Value::Bool(true));
    }
    answer
}

/// Removes the credentials of the renewal from an answer.
///
/// The original removes them from every object of the document.
fn remove_refresh_credentials(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.retain(|name, _| {
                !REFRESH_CREDENTIAL_KEYS
                    .iter()
                    .any(|key| name.eq_ignore_ascii_case(key))
            });
            for (_, child) in object.iter_mut() {
                remove_refresh_credentials(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                remove_refresh_credentials(item);
            }
        }
        _ => {}
    }
}

/// The pairs of the body of the form of a request of the connection.
///
/// The original reads the pairs of the body without regard to the case of
/// their names and keeps the last value of a repeated name.
fn parse_form_body(body: &str) -> Vec<(String, String)> {
    let mut values: Vec<(String, String)> = Vec::new();
    for pair in body.split('&').filter(|pair| !pair.is_empty()) {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let name = decode_component(name);
        let value = decode_component(value);
        match values
            .iter_mut()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(&name))
        {
            Some(entry) => entry.1 = value,
            None => values.push((name, value)),
        }
    }
    values
}

/// The text of a pair of the body of the form.
///
/// The original decodes the escapes of the body and reads the plus as a
/// space.
fn decode_component(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// The body of the form that the port hands to the service.
fn encode_form(values: &[(String, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in values {
        serializer.append_pair(name, value);
    }
    serializer.finish()
}

/// A JSON response with the content type of the original connector.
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

/// The refusal of a route of the connection.
fn failure(status: StatusCode, error: &str) -> Response {
    json_response(status, json!({ "error": error }))
}

#[cfg(test)]
mod tests {
    use super::{
        client_response, credential, credentials_of, decode_component, parse_form_body,
        remove_refresh_credentials, NavigraphStore, REFRESH_CREDENTIAL_KEYS,
    };
    use serde_json::json;

    #[test]
    fn reads_the_credentials_of_the_account() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-navigraph-{}-{}",
            std::process::id(),
            "credentials"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("12345")).expect("the folder of the account");
        std::fs::write(
            directory.join("12345").join("Navigraph.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "ownerUserId": "12345",
                "simbrief_access_token": "access",
                "simbrief_refresh_token": "refresh",
                "simbrief_token_type": "Bearer",
                "simbrief_expires_in": "3600",
            }))
            .expect("the credentials"),
        )
        .expect("the credentials");

        let store = NavigraphStore::new();
        store.set_users_root(Some(directory.clone()));
        let credentials = store
            .connection_for(Some("12345"))
            .expect("the connection of the account");
        assert_eq!(credentials.access_token, "access");
        assert_eq!(credentials.refresh_token, "refresh");
        assert_eq!(credentials.token_type, "Bearer");
        assert_eq!(credentials.expires_in, "3600");

        // The original refuses the credentials of another account.
        assert!(store.connection_for(Some("67890")).is_none());
        // The original reports no connection without an account.
        assert!(store.connection_for(None).is_none());

        // The original removes the credentials of the account.
        assert!(store.clear(Some("12345")));
        assert!(store.connection_for(Some("12345")).is_none());
        // The original reports the removal of absent credentials as a success.
        assert!(store.clear(Some("12345")));
        // The original reports the removal without an account as a failure.
        assert!(!store.clear(None));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn refuses_the_credentials_without_a_refresh_token() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-navigraph-{}-{}",
            std::process::id(),
            "refresh"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("12345")).expect("the folder of the account");
        std::fs::write(
            directory.join("12345").join("Navigraph.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "ownerUserId": "12345",
                "simbrief_access_token": "access",
                "simbrief_refresh_token": "",
            }))
            .expect("the credentials"),
        )
        .expect("the credentials");

        let store = NavigraphStore::new();
        store.set_users_root(Some(directory.clone()));
        assert!(store.connection_for(Some("12345")).is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reads_the_text_of_a_credential() {
        let value = json!({
            "simbrief_access_token": "access",
            "simbrief_expires_in": 3600,
        });
        assert_eq!(credential(&value, "simbrief_access_token"), "access");
        assert_eq!(credential(&value, "simbrief_expires_in"), "3600");
        assert_eq!(credential(&value, "simbrief_token_type"), "");
    }

    #[test]
    fn writes_the_credentials_of_the_account() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-navigraph-{}-{}",
            std::process::id(),
            "save"
        ));
        let _ = std::fs::remove_dir_all(&directory);

        let store = NavigraphStore::new();
        store.set_users_root(Some(directory.clone()));
        let credentials = super::NavigraphCredentials {
            access_token: "access".to_owned(),
            refresh_token: "refresh".to_owned(),
            token_type: "Bearer".to_owned(),
            expires_in: "3600".to_owned(),
        };

        // The original refuses to write the credentials without an account.
        assert!(!store.save(None, &credentials));

        assert!(store.save(Some("12345"), &credentials));
        let stored = store
            .connection_for(Some("12345"))
            .expect("the connection of the account");
        assert_eq!(stored, credentials);

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reads_the_pairs_of_the_body_of_the_form() {
        let form = parse_form_body("action=start&code=abc%20def&space=a+b");
        assert_eq!(form.len(), 3);
        assert_eq!(form[0], ("action".to_owned(), "start".to_owned()));
        assert_eq!(form[1], ("code".to_owned(), "abc def".to_owned()));
        assert_eq!(form[2], ("space".to_owned(), "a b".to_owned()));

        // The original reads the name of the action without regard to its case.
        let form = parse_form_body("ACTION=poll");
        assert_eq!(form.len(), 1);
        assert_eq!(form[0].0, "ACTION");

        // The original keeps the last value of a repeated name.
        let form = parse_form_body("action=start&action=poll");
        assert_eq!(form.len(), 1);
        assert_eq!(form[0].1, "poll");

        // The original ignores a pair that names no value.
        let form = parse_form_body("action");
        assert!(form.is_empty());
    }

    #[test]
    fn decodes_the_escapes_of_the_body_of_the_form() {
        assert_eq!(decode_component("a+b"), "a b");
        assert_eq!(decode_component("a%20b"), "a b");
        assert_eq!(decode_component("a%2Fb"), "a/b");
        assert_eq!(decode_component("100%"), "100%");
    }

    #[test]
    fn reads_the_tokens_of_the_answer_of_the_service() {
        let answer = json!({
            "access_token": " access ",
            "refresh_token": "refresh",
            "token_type": "Bearer",
            "expires_in": 3600,
        });
        let credentials = credentials_of(&answer, None).expect("the tokens of the answer");
        assert_eq!(credentials.access_token, "access");
        assert_eq!(credentials.refresh_token, "refresh");
        assert_eq!(credentials.token_type, "Bearer");
        assert_eq!(credentials.expires_in, "3600");

        // The original keeps the token of the renewal that it owns when the
        // service names no new one.
        let answer = json!({ "access_token": "access" });
        let credentials =
            credentials_of(&answer, Some("existing")).expect("the tokens of the answer");
        assert_eq!(credentials.refresh_token, "existing");

        // The original refuses the answer that names no token.
        assert!(credentials_of(&json!({ "status": "approved" }), None).is_none());
    }

    #[test]
    fn hides_the_credentials_of_the_renewal() {
        let mut answer = json!({
            "access_token": "access",
            "refresh_token": "refresh",
            "refreshToken": "refresh",
            "nested": { "temp_refreshToken": "refresh" },
            "items": [{ "vatsimRefreshToken": "refresh" }],
        });
        remove_refresh_credentials(&mut answer);
        assert!(answer.get("refresh_token").is_none());
        assert!(answer.get("refreshToken").is_none());
        assert!(answer["nested"].get("temp_refreshToken").is_none());
        assert!(answer["items"][0].get("vatsimRefreshToken").is_none());
        assert_eq!(answer["access_token"], json!("access"));

        let answer = client_response(json!({
            "access_token": "access",
            "refresh_token": "refresh",
        }));
        assert!(answer.get("refresh_token").is_none());
        assert_eq!(answer["refresh_token_available"], json!(true));
        assert_eq!(answer["connected"], json!(true));

        assert_eq!(REFRESH_CREDENTIAL_KEYS.len(), 5);
    }
}
