use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reqwest::Client;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

const CALLBACK_TEMPLATE: &str = include_str!("oauth_callback.html");
const VATSIM_CLIENT_ID: &str = "1796";
const VATSIM_SCOPE: &str = "full_name email vatsim_details";
const DEFAULT_REDIRECT_URI: &str = "http://localhost:35810/oauth/callback";

/// Configuration for the original VATSIM OAuth/PKCE integration.
#[derive(Debug, Clone)]
pub struct OAuthConfig {
    pub authorize_url: String,
    pub token_url: String,
    pub user_url: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: String,
    /// Root containing the per-account `Users` directories. When omitted,
    /// successful OAuth callbacks are not persisted to disk.
    pub user_data_root: Option<PathBuf>,
}

impl Default for OAuthConfig {
    fn default() -> Self {
        Self {
            authorize_url: "https://auth.vatsim.net/oauth/authorize".to_owned(),
            token_url: "https://auth.vatsim.net/oauth/token".to_owned(),
            user_url: "https://auth.vatsim.net/api/user".to_owned(),
            client_id: VATSIM_CLIENT_ID.to_owned(),
            redirect_uri: DEFAULT_REDIRECT_URI.to_owned(),
            scope: VATSIM_SCOPE.to_owned(),
            user_data_root: None,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingAuthorization {
    state: String,
    code_verifier: String,
}

pub(crate) struct OAuthService {
    client: Client,
    config: RwLock<OAuthConfig>,
    user_data_root: RwLock<Option<PathBuf>>,
    pending: Mutex<Option<PendingAuthorization>>,
}

impl OAuthService {
    pub(crate) fn new(config: OAuthConfig) -> Result<Self, reqwest::Error> {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()?;
        Ok(Self {
            client,
            user_data_root: RwLock::new(config.user_data_root.clone()),
            config: RwLock::new(config),
            pending: Mutex::new(None),
        })
    }

    /// Selects the addresses of the service of VATSIM.
    ///
    /// The original asks the service of VATSIM for the token and for the
    /// profile of the pilot. The addresses are configurable, so that a test
    /// may answer them without the network.
    pub(crate) fn set_endpoints(&self, token_url: Option<String>, user_url: Option<String>) {
        let Ok(mut config) = self.config.write() else {
            return;
        };
        if let Some(token_url) = token_url {
            config.token_url = token_url;
        }
        if let Some(user_url) = user_url {
            config.user_url = user_url;
        }
    }

    /// The configuration of the connection.
    fn config(&self) -> OAuthConfig {
        self.config
            .read()
            .map(|config| config.clone())
            .unwrap_or_default()
    }

    pub(crate) fn set_user_data_root(&self, root: Option<PathBuf>) {
        if let Ok(mut configured) = self.user_data_root.write() {
            *configured = root;
        }
    }

    /// The account-owned VATSIM connection of an account.
    ///
    /// The original connector refuses a connection that belongs to another
    /// account and reports no connection when neither token is present.
    pub(crate) fn connection_for(&self, account: &str) -> Option<Map<String, Value>> {
        let root = self
            .user_data_root
            .read()
            .ok()
            .and_then(|root| root.as_deref().map(Path::to_path_buf))?;
        let path = root
            .join(safe_user_folder_name(account))
            .join("Vatsim.json");
        let connection = read_vatsim_connection(&path, account).ok()?;

        let access_token = connection
            .get("vatsimAccessToken")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let refresh_token = connection
            .get("vatsimRefreshToken")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if access_token.trim().is_empty() && refresh_token.trim().is_empty() {
            return None;
        }
        Some(connection)
    }

    fn login_url(&self) -> Result<String, std::io::Error> {
        let mut state_bytes = [0_u8; 16];
        getrandom::fill(&mut state_bytes)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let state = encode_hex(&state_bytes);

        let mut verifier_bytes = [0_u8; 32];
        getrandom::fill(&mut verifier_bytes)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
        let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

        *self
            .pending
            .lock()
            .map_err(|_| std::io::Error::other("the OAuth state lock is poisoned"))? =
            Some(PendingAuthorization {
                state: state.clone(),
                code_verifier: code_verifier.clone(),
            });

        let config = self.config();
        Ok(format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
            config.authorize_url,
            escape_data_string(&config.client_id),
            escape_data_string(&config.redirect_uri),
            escape_data_string(&config.scope),
            escape_data_string(&state),
            escape_data_string(&code_challenge),
        ))
    }

    async fn callback(
        &self,
        uri: &Uri,
        account: Option<&str>,
    ) -> Result<CallbackResult, CallbackError> {
        let query = query_values(uri.query().unwrap_or_default());
        let state = query.get("state").map(String::as_str).unwrap_or_default();
        let error = query.get("error").map(String::as_str).unwrap_or_default();
        let code = query.get("code").map(String::as_str).unwrap_or_default();

        let pending = self
            .pending
            .lock()
            .map_err(|_| CallbackError::internal("the OAuth state lock is poisoned"))?
            .clone();
        if state.trim().is_empty()
            || pending
                .as_ref()
                .is_none_or(|pending| pending.state != state)
        {
            return Ok(CallbackResult::failure(
                StatusCode::BAD_REQUEST,
                "Authentication failed",
                "efbX could not complete authentication. Please close this window and try again.",
            ));
        }
        if !error.trim().is_empty() {
            return Ok(CallbackResult::failure(
                StatusCode::BAD_REQUEST,
                "Authentication failed",
                "efbX could not complete authentication. Please close this window and try again.",
            ));
        }
        if code.trim().is_empty() {
            return Ok(CallbackResult::failure(
                StatusCode::BAD_REQUEST,
                "Authentication failed",
                "efbX could not complete authentication. Please close this window and try again.",
            ));
        }

        let pending = pending.expect("the pending OAuth state was checked above");
        let token = self
            .exchange_code(code, &pending.code_verifier)
            .await
            .map_err(|error| CallbackError::internal(error.to_string()))?;
        let access_token = token
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| CallbackError::internal("the OAuth token response was invalid"))?
            .to_owned();
        let refresh_token = token
            .get("refresh_token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        if let Err(error) =
            self.save_connection(account, Some(&access_token), Some(&refresh_token), None)
        {
            tracing::warn!(%error, "the VATSIM OAuth tokens could not be saved");
        }

        let user = self
            .fetch_user(&access_token)
            .await
            .map_err(|error| CallbackError::internal(error.to_string()))?;
        if let Ok(user_value) = serde_json::from_str::<Value>(&user) {
            if let Err(error) = self.save_connection(account, None, None, Some(&user_value)) {
                tracing::warn!(%error, "the VATSIM OAuth user could not be saved");
            }
        }

        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }

        Ok(CallbackResult::success())
    }

    async fn exchange_code(
        &self,
        code: &str,
        code_verifier: &str,
    ) -> Result<Map<String, Value>, String> {
        let config = self.config();
        let response = self
            .client
            .post(&config.token_url)
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", config.client_id.as_str()),
                ("redirect_uri", config.redirect_uri.as_str()),
                ("code", code),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "the OAuth token request returned HTTP {}",
                status.as_u16()
            ));
        }
        serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .ok_or_else(|| "the OAuth token response was not a JSON object".to_owned())
    }

    async fn fetch_user(&self, access_token: &str) -> Result<String, String> {
        let response = self
            .client
            .get(&self.config().user_url)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "the OAuth user request returned HTTP {}",
                status.as_u16()
            ));
        }
        Ok(body)
    }

    /// Renews the access token of VATSIM with the refresh token.
    ///
    /// The original asks the service of VATSIM for a new access token with
    /// the grant `refresh_token` and the client of efbX.
    pub(crate) async fn refresh(&self, refresh_token: &str) -> Result<(String, String), String> {
        let config = self.config();
        let response = self
            .client
            .post(&config.token_url)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", config.client_id.as_str()),
                ("refresh_token", refresh_token),
            ])
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let body = response.text().await.map_err(|error| error.to_string())?;
        if !status.is_success() {
            return Err(body);
        }
        let token = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|value| value.as_object().cloned())
            .ok_or_else(|| "the OAuth token response was not a JSON object".to_owned())?;
        let access_token = token
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Token refresh response missing access_token".to_owned())?
            .to_owned();
        let new_refresh_token = token
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(refresh_token)
            .to_owned();
        Ok((access_token, new_refresh_token))
    }

    /// Reads the profile of the pilot from the service of VATSIM.
    ///
    /// The original publishes the answer of the service of VATSIM unchanged,
    /// so that the frontend of efbX sees the same profile.
    pub(crate) async fn user(&self, access_token: &str) -> Result<Value, String> {
        let body = self.fetch_user(access_token).await?;
        serde_json::from_str::<Value>(&body)
            .map_err(|error| format!("the OAuth user response was not valid JSON: {error}"))
    }

    /// Keeps the connection of VATSIM of an account.
    ///
    /// The original keeps the connection in the file `Vatsim.json` of the
    /// account, so that the connection of a pilot never leaks into the
    /// account of another pilot.
    pub(crate) fn store(
        &self,
        account: Option<&str>,
        access_token: Option<&str>,
        refresh_token: Option<&str>,
        user: Option<&Value>,
    ) {
        if let Err(error) = self.save_connection(account, access_token, refresh_token, user) {
            tracing::warn!(%error, "the VATSIM connection could not be saved");
        }
    }

    /// Clears the VATSIM connection of an account.
    ///
    /// The original clears the connection of the account when the pilot logs
    /// out, so that the application of efbX never shows the connection of a
    /// session that ended.
    pub(crate) fn clear_connection(&self, account: Option<&str>) {
        let Some(account) = account.map(str::trim).filter(|account| !account.is_empty()) else {
            return;
        };
        let Some(root) = self
            .user_data_root
            .read()
            .ok()
            .and_then(|root| root.as_deref().map(Path::to_path_buf))
        else {
            return;
        };
        let path = root
            .join(safe_user_folder_name(account))
            .join("Vatsim.json");
        let _ = std::fs::remove_file(path);
        // The original forgets the state of the authorization that waits for
        // its answer.
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
    }

    fn save_connection(
        &self,
        account: Option<&str>,
        access_token: Option<&str>,
        refresh_token: Option<&str>,
        user: Option<&Value>,
    ) -> Result<(), std::io::Error> {
        let root = self
            .user_data_root
            .read()
            .ok()
            .and_then(|root| root.as_deref().map(Path::to_path_buf));
        let (Some(account), Some(root)) = (account, root.as_deref()) else {
            return Ok(());
        };
        let account = account.trim();
        if account.is_empty() {
            return Ok(());
        }

        let path = root
            .join(safe_user_folder_name(account))
            .join("Vatsim.json");
        let mut connection = read_vatsim_connection(&path, account)?;
        if let Some(access_token) = access_token {
            connection.insert(
                "vatsimAccessToken".to_owned(),
                Value::String(access_token.trim().to_owned()),
            );
        }
        if let Some(refresh_token) = refresh_token {
            connection.insert(
                "vatsimRefreshToken".to_owned(),
                Value::String(refresh_token.trim().to_owned()),
            );
        }
        if let Some(user) = user {
            connection.insert("vatsimUser".to_owned(), user.clone());
        }
        write_json_atomically(&path, &Value::Object(connection))
    }
}

struct CallbackResult {
    status: StatusCode,
    success: bool,
    title: &'static str,
    message: String,
}

impl CallbackResult {
    fn success() -> Self {
        Self {
            status: StatusCode::OK,
            success: true,
            title: "Authentication complete",
            message: "Your account has been linked successfully. You can now close this browser window and return to efbX.".to_owned(),
        }
    }

    fn failure(status: StatusCode, title: &'static str, message: &str) -> Self {
        Self {
            status,
            success: false,
            title,
            message: message.to_owned(),
        }
    }

    fn into_response(self) -> Response {
        let html = callback_html(self.success, self.title, &self.message);
        let mut response = (self.status, html).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        response
    }
}

#[derive(Debug)]
struct CallbackError(String);

impl std::fmt::Display for CallbackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl CallbackError {
    fn internal(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

pub(crate) async fn login(State(state): State<super::AppState>) -> Response {
    match state.oauth.login_url() {
        Ok(auth_url) => {
            let mut response = JsonResponse(json!({
                "success": true,
                "authUrl": auth_url,
            }))
            .into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            response
        }
        Err(error) => {
            let mut response = JsonResponse(json!({
                "success": false,
                "error": error.to_string(),
            }))
            .into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            response
        }
    }
}

pub(crate) async fn callback(State(state): State<super::AppState>, uri: Uri) -> Response {
    let account = state.api_access.signed_in_account();
    match state.oauth.callback(&uri, account.as_deref()).await {
        Ok(result) => result.into_response(),
        Err(error) => {
            tracing::warn!(%error, "the VATSIM OAuth callback failed");
            CallbackResult::failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Authentication failed",
                &format!("efbX could not complete authentication: {}", error.0),
            )
            .into_response()
        }
    }
}

pub(crate) async fn close() -> Response {
    let mut response = axum::body::Body::from("{\"success\":true}").into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

struct JsonResponse(Value);

impl IntoResponse for JsonResponse {
    fn into_response(self) -> Response {
        let body = serde_json::to_vec(&self.0).unwrap_or_else(|_| b"{}".to_vec());
        let mut response = axum::body::Body::from(body).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        response
    }
}

fn callback_html(success: bool, title: &str, message: &str) -> String {
    CALLBACK_TEMPLATE
        .replace("{statusClass}", if success { "success" } else { "failed" })
        .replace("{statusText}", if success { "Linked" } else { "Failed" })
        .replace("{safeTitle}", &html_encode(title))
        .replace("{safeMessage}", &html_encode(message))
        .replace(
            "{footerText}",
            if success {
                "You may now return to efbX"
            } else {
                "Please return to efbX and try again"
            },
        )
}

fn html_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => encoded.push_str("\u{0026}amp;"),
            '<' => encoded.push_str("\u{0026}lt;"),
            '>' => encoded.push_str("\u{0026}gt;"),
            '"' => encoded.push_str("\u{0026}quot;"),
            '\'' => encoded.push_str("\u{0026}#39;"),
            _ => encoded.push(character),
        }
    }
    encoded
}

fn query_values(query: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(query.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

pub(crate) fn safe_user_folder_name(user_id: &str) -> String {
    if (1..=20).contains(&user_id.len()) && user_id.bytes().all(|byte| byte.is_ascii_digit()) {
        return user_id.to_owned();
    }
    let digest = Sha256::digest(user_id.as_bytes());
    let mut name = String::from("user-");
    for byte in digest.iter().take(16) {
        write!(&mut name, "{byte:02x}").expect("writing to a String cannot fail");
    }
    name
}

fn read_vatsim_connection(
    path: &Path,
    account: &str,
) -> Result<Map<String, Value>, std::io::Error> {
    let mut connection = if path.exists() {
        let bytes = std::fs::read(path)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("the saved VATSIM connection is invalid: {error}"),
            )
        })?;
        value.as_object().cloned().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the saved VATSIM connection is not a JSON object",
            )
        })?
    } else {
        Map::new()
    };

    if let Some(owner) = connection.get("ownerUserId").and_then(Value::as_str) {
        if owner.trim() != account {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the VATSIM connection belongs to another efbX account",
            ));
        }
    }

    connection.insert("version".to_owned(), json!(1));
    connection.insert("ownerUserId".to_owned(), Value::String(account.to_owned()));
    connection
        .entry("vatsimAccessToken".to_owned())
        .or_insert_with(|| Value::String(String::new()));
    connection
        .entry("vatsimRefreshToken".to_owned())
        .or_insert_with(|| Value::String(String::new()));
    connection
        .entry("vatsimUser".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    Ok(connection)
}

fn write_json_atomically(path: &Path, value: &Value) -> Result<(), std::io::Error> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the VATSIM connection path has no parent directory",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let mut bytes = serde_json::to_vec_pretty(value).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("could not serialize the VATSIM connection: {error}"),
        )
    })?;
    bytes.push(b'\n');

    let temporary = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("json")
    ));
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&temporary, path)?;
    Ok(())
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

/// .NET's `Uri.EscapeDataString` leaves only RFC 3986 unreserved bytes.
fn escape_data_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                escaped.push(char::from(*byte));
            }
            _ => write!(&mut escaped, "%{byte:02X}").expect("writing to a String cannot fail"),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::{
        callback_html, escape_data_string, html_encode, query_values, safe_user_folder_name,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn builds_the_original_pkce_authorization_url_shape() {
        assert_eq!(
            escape_data_string("http://localhost:35810/oauth/callback"),
            "http%3A%2F%2Flocalhost%3A35810%2Foauth%2Fcallback"
        );
        assert_eq!(
            escape_data_string("full_name email vatsim_details"),
            "full_name%20email%20vatsim_details"
        );
    }

    #[test]
    fn compares_oauth_state_values_case_sensitively() {
        let values = query_values("state=AbC&code=123");
        assert_eq!(values.get("state").map(String::as_str), Some("AbC"));
        assert_ne!(values.get("state").map(String::as_str), Some("abc"));
    }

    #[test]
    fn derives_the_original_safe_user_folder_name() {
        assert_eq!(safe_user_folder_name("5374"), "5374");
        assert_eq!(
            safe_user_folder_name("account"),
            "user-9af211329b2fc82e5efe906062c73008"
        );
    }

    #[test]
    fn encodes_callback_content_like_dotnet_html_encoding() {
        assert_eq!(
            html_encode("a&b<c>\"d\"'e'"),
            "a\u{0026}amp;b\u{0026}lt;c\u{0026}gt;\u{0026}quot;d\u{0026}quot;\u{0026}#39;e\u{0026}#39;"
        );
        let html = callback_html(false, "Failed <title>", "Try & retry");
        assert!(html.contains("<h1>Failed \u{0026}lt;title\u{0026}gt;</h1>"));
        assert!(html.contains("<p>Try \u{0026}amp; retry</p>"));
        assert!(html.contains("class=\"statusPill failed\""));
    }

    #[tokio::test]
    async fn exchanges_the_code_and_stores_the_account_owned_connection() {
        use axum::http::Uri;
        use std::str::FromStr;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the OAuth mock server");
        let address = listener.local_addr().expect("mock server address");
        let mock = tokio::spawn(async move {
            let (mut token_stream, _) = listener.accept().await.expect("token request");
            let token_request = read_request(&mut token_stream).await;
            assert!(token_request.starts_with("POST /oauth/token "));
            write_response(
                &mut token_stream,
                "application/json",
                r#"{"access_token":"test-access","refresh_token":"test-refresh"}"#,
            )
            .await;

            let (mut user_stream, _) = listener.accept().await.expect("user request");
            let user_request = read_request(&mut user_stream).await;
            assert!(user_request.starts_with("GET /api/user "));
            assert!(user_request
                .to_ascii_lowercase()
                .contains("authorization: bearer test-access"));
            write_response(
                &mut user_stream,
                "application/json",
                r#"{"data":{"cid":"1234567","name":"Test Pilot"}}"#,
            )
            .await;
        });

        let root = std::env::temp_dir().join(format!(
            "openefb-oauth-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock before the Unix epoch")
                .as_nanos()
        ));
        let mut config = super::OAuthConfig {
            token_url: format!("http://{address}/oauth/token"),
            user_url: format!("http://{address}/api/user"),
            user_data_root: Some(root.clone()),
            ..super::OAuthConfig::default()
        };
        config.redirect_uri = "http://localhost:35810/oauth/callback".to_owned();
        let service = super::OAuthService::new(config).expect("create OAuth service");
        let login_url = service.login_url().expect("create OAuth login URL");
        let state = login_url
            .split("state=")
            .nth(1)
            .and_then(|value| value.split('&').next())
            .expect("OAuth state");
        let callback_uri = Uri::from_str(&format!(
            "http://localhost:35810/oauth/callback?state={state}&code=test-code"
        ))
        .expect("callback URI");
        let result = service
            .callback(&callback_uri, Some("5374"))
            .await
            .expect("complete OAuth callback");
        assert!(result.success);
        mock.await.expect("mock OAuth server");

        let saved: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join("5374").join("Vatsim.json"))
                .expect("read the saved VATSIM connection"),
        )
        .expect("valid saved VATSIM connection");
        assert_eq!(saved["version"], 1);
        assert_eq!(saved["ownerUserId"], "5374");
        assert_eq!(saved["vatsimAccessToken"], "test-access");
        assert_eq!(saved["vatsimRefreshToken"], "test-refresh");
        assert_eq!(saved["vatsimUser"]["data"]["cid"], "1234567");

        let _ = std::fs::remove_dir_all(root);
    }

    async fn read_request<S>(stream: &mut S) -> String
    where
        S: tokio::io::AsyncRead + Unpin,
    {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        loop {
            let read = stream.read(&mut buffer).await.expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    async fn write_response<S>(stream: &mut S, content_type: &str, body: &str)
    where
        S: tokio::io::AsyncWrite + Unpin,
    {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream
            .write_all(response.as_bytes())
            .await
            .expect("write response");
        stream.shutdown().await.expect("close response");
    }
}
