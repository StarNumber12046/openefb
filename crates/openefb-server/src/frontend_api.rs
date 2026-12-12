//! The shared frontend persistence API.
//!
//! Every efbX application reads its settings through
//! `GET /efbx/settings/get` and writes them back through
//! `POST /efbx/settings/store`. The simulator data cache and the
//! per-application private store follow the same pattern. These routes are
//! the seven shared routes that every installed application may call.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::AppState;

const CONTENT_TYPE_OPTIONS: HeaderName = HeaderName::from_static("x-content-type-options");

/// The refresh credentials that never reach the frontend.
const REFRESH_CREDENTIAL_KEYS: &[&str] = &[
    "refreshToken",
    "temp_refreshToken",
    "vatsimRefreshToken",
    "simbrief_refresh_token",
    "refresh_token",
];

/// The account connection values that the client-safe settings drop before
/// the account-owned connections are applied again.
const ROOT_CONNECTION_KEYS: &[&str] = &[
    "vatsimAccessToken",
    "vatsimRefreshToken",
    "vatsimUser",
    "simbrief_access_token",
    "simbrief_refresh_token",
    "simbrief_expires_in",
    "simbrief_token_type",
    "simbrief_refresh_token_available",
];

/// The largest settings document the connector accepts.
const MAX_SETTINGS_BYTES: usize = 16 * 1024 * 1024;

/// The largest private-store request the connector accepts.
const MAX_PRIVATE_STORE_REQUEST_BYTES: usize = 64 * 1024;

/// The largest private-store document the connector accepts.
const MAX_PRIVATE_STORE_FILE_BYTES: usize = 1024 * 1024;

/// The keys that the private store refuses because they would pollute the
/// JavaScript object prototype chain.
const RESERVED_PRIVATE_STORE_KEYS: &[&str] = &["__proto__", "prototype", "constructor"];

/// The original `%APPDATA%\efbX` directory.
#[derive(Clone, Default)]
pub(crate) struct AppDataPaths {
    root: Arc<RwLock<Option<PathBuf>>>,
}

impl AppDataPaths {
    pub(crate) fn set_root(&self, root: Option<PathBuf>) {
        if let Ok(mut configured) = self.root.write() {
            *configured = root;
        }
    }

    pub(crate) fn root(&self) -> Option<PathBuf> {
        self.root.read().ok().and_then(|root| root.clone())
    }

    fn settings_path(&self) -> Option<PathBuf> {
        self.root().map(|root| root.join("Settings.json"))
    }

    fn privacy_consent_path(&self) -> Option<PathBuf> {
        self.root().map(|root| root.join("PrivacyConsent.json"))
    }

    fn private_app_data(&self) -> Option<PathBuf> {
        self.root().map(|root| root.join("PrivateAppData"))
    }
}

/// The simulator data cache that the frontend stores between sessions.
#[derive(Default)]
pub(crate) struct SimDataStore {
    stored: RwLock<Option<String>>,
}

impl SimDataStore {
    pub(crate) fn get(&self) -> Option<String> {
        self.stored.read().ok().and_then(|stored| stored.clone())
    }

    pub(crate) fn set(&self, value: String) {
        if let Ok(mut stored) = self.stored.write() {
            *stored = Some(value);
        }
    }
}

/// The failures that the settings routes report.
#[derive(Debug)]
enum SettingsError {
    /// The stored settings file cannot be parsed.
    InvalidStored,
    /// The request body is not a JSON object.
    InvalidRequest,
    /// The settings file cannot be written.
    Io(std::io::Error),
}

impl From<std::io::Error> for SettingsError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads the client-safe settings document.
///
/// The original removes the refresh credentials at every depth, drops the
/// account connection values from `root` and then applies the account-owned
/// VATSIM and Navigraph connections again.
fn client_safe_settings(
    paths: &AppDataPaths,
    vatsim: Option<&Map<String, Value>>,
) -> Result<Value, SettingsError> {
    let mut settings = match paths.settings_path() {
        Some(path) => read_client_settings_document(&path)?,
        None => Map::new(),
    };

    include_privacy_consent(&mut settings, paths.privacy_consent_path().as_deref());

    remove_refresh_credentials(&mut settings);
    remove_root_connection_values(&mut settings);

    apply_vatsim_connection(&mut settings, vatsim);
    apply_navigraph_connection(&mut settings);

    Ok(Value::Object(settings))
}
/// Stores a settings document that the frontend sent.
///
/// The original keeps the refresh credentials of the live settings file, so a
/// frontend that never received the credentials cannot delete them.
fn store_settings(paths: &AppDataPaths, body: &str) -> Result<(), SettingsError> {
    let mut replacement = match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(map)) => map,
        _ => return Err(SettingsError::InvalidRequest),
    };

    let settings_path = paths.settings_path().ok_or(SettingsError::InvalidRequest)?;

    match read_live_settings_document(&settings_path)? {
        Some(existing) => preserve_refresh_credentials(&existing, &mut replacement),
        None => {
            remove_refresh_credentials(&mut replacement);
            remove_root_connection_values(&mut replacement);
        }
    }

    write_settings_document(&settings_path, &Value::Object(replacement))?;
    Ok(())
}

/// Reads the settings file for the frontend.
///
/// A missing or empty file is an empty document. A malformed file is an
/// error, exactly like the original parser.
fn read_client_settings_document(path: &Path) -> Result<Map<String, Value>, SettingsError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(SettingsError::Io(error)),
    };

    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Ok(Map::new());
    }

    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(SettingsError::InvalidStored),
    }
}

/// Reads the live settings file before it is replaced.
///
/// The original refuses to replace a settings file that it cannot parse, so
/// an empty or malformed file is reported as an error here.
fn read_live_settings_document(path: &Path) -> Result<Option<Map<String, Value>>, SettingsError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SettingsError::Io(error)),
    };

    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Err(SettingsError::InvalidStored);
    }

    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(SettingsError::InvalidStored),
    }
}

/// Writes the settings document the way the original connector does.
fn write_settings_document(path: &Path, settings: &Value) -> Result<(), std::io::Error> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the settings path has no parent directory",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let temporary = path.with_extension(format!("json.tmp.{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(&format_settings_json(settings))?;
        file.sync_all()?;
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// Formats a settings document like the original connector.
///
/// The original serializes with an indented writer that uses the platform
/// newline and does not append a trailing newline.
fn format_settings_json(settings: &Value) -> Vec<u8> {
    let mut text = serde_json::to_string_pretty(settings).unwrap_or_else(|_| "{}".to_owned());
    if cfg!(windows) {
        text = text.replace('\n', "\r\n");
    }
    text.into_bytes()
}

/// Adds the privacy consent block to the settings document.
fn include_privacy_consent(settings: &mut Map<String, Value>, path: Option<&Path>) {
    let mut privacy = match path {
        Some(path) => read_json_object(path).unwrap_or_default(),
        None => Map::new(),
    };
    let analytics = privacy
        .get("aggregateUsage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    privacy.insert("analytics".to_owned(), Value::Bool(analytics));
    settings.insert("privacyConsent".to_owned(), Value::Object(privacy));
}

/// Reads a JSON object, treating an unreadable or malformed file as empty.
fn read_json_object(path: &Path) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Some(Map::new());
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// Removes the refresh credentials at every depth.
fn remove_refresh_credentials(map: &mut Map<String, Value>) {
    map.retain(|key, _| {
        !REFRESH_CREDENTIAL_KEYS
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(key))
    });
    for child in map.values_mut() {
        remove_refresh_credentials_in_value(child);
    }
}

/// Removes the refresh credentials from a nested value.
fn remove_refresh_credentials_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => remove_refresh_credentials(map),
        Value::Array(items) => {
            for item in items {
                remove_refresh_credentials_in_value(item);
            }
        }
        _ => {}
    }
}

/// Removes the account connection values from the `root` section.
fn remove_root_connection_values(settings: &mut Map<String, Value>) {
    if let Some(root) = settings.get_mut("root").and_then(Value::as_object_mut) {
        for key in ROOT_CONNECTION_KEYS {
            root.remove(*key);
        }
    }
}

/// Removes every `simbrief_refresh_token_available` marker.
fn remove_refresh_token_markers(map: &mut Map<String, Value>) {
    map.remove("simbrief_refresh_token_available");
    for child in map.values_mut() {
        remove_refresh_token_markers_in_value(child);
    }
}

/// Removes every `simbrief_refresh_token_available` marker from a nested
/// value.
fn remove_refresh_token_markers_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => remove_refresh_token_markers(map),
        Value::Array(items) => {
            for item in items {
                remove_refresh_token_markers_in_value(item);
            }
        }
        _ => {}
    }
}

/// Copies the refresh credentials of the live settings into the replacement.
///
/// The VATSIM and Navigraph refresh tokens are owned by their own files and
/// are not copied.
fn preserve_refresh_credentials(
    existing: &Map<String, Value>,
    replacement: &mut Map<String, Value>,
) {
    remove_refresh_credentials(replacement);
    remove_root_connection_values(replacement);
    remove_refresh_token_markers(replacement);

    let Some(existing_root) = existing.get("root").and_then(Value::as_object) else {
        return;
    };

    let credentials = existing_root.iter().filter(|(key, _)| {
        REFRESH_CREDENTIAL_KEYS
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(key))
            && !key.eq_ignore_ascii_case("vatsimRefreshToken")
            && !key.eq_ignore_ascii_case("simbrief_refresh_token")
    });
    if credentials.clone().count() == 0 {
        return;
    }

    let replacement_root = replacement
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !replacement_root.is_object() {
        *replacement_root = Value::Object(Map::new());
    }
    let replacement_root = replacement_root.as_object_mut().expect("an object");
    for (key, value) in credentials {
        replacement_root.insert(key.clone(), value.clone());
    }
}

/// Applies the account-owned VATSIM connection to the client settings.
fn apply_vatsim_connection(settings: &mut Map<String, Value>, vatsim: Option<&Map<String, Value>>) {
    let root = settings
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let root = root.as_object_mut().expect("an object");

    root.remove("vatsimAccessToken");
    root.remove("vatsimRefreshToken");
    root.remove("vatsimUser");

    if let Some(connection) = vatsim {
        if let Some(access_token) = connection.get("vatsimAccessToken") {
            root.insert("vatsimAccessToken".to_owned(), access_token.clone());
        }
        if let Some(user) = connection.get("vatsimUser") {
            root.insert("vatsimUser".to_owned(), user.clone());
        }
    }
}

/// Applies the account-owned Navigraph connection to the client settings.
///
/// The Navigraph connection is not linked yet, so the original reports that
/// no refresh token is available.
fn apply_navigraph_connection(settings: &mut Map<String, Value>) {
    let root = settings
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    root.as_object_mut().expect("an object").insert(
        "simbrief_refresh_token_available".to_owned(),
        Value::Bool(false),
    );
}

/// The response of `GET /efbx/settings/get`.
pub(crate) async fn settings_get(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/settings/get");
    }

    let account = state.api_access.signed_in_account();
    let vatsim = account
        .as_deref()
        .and_then(|account| state.oauth.connection_for(account));

    match client_safe_settings(&state.app_data, vatsim.as_ref()) {
        Ok(settings) => json_response(settings),
        Err(SettingsError::InvalidStored) | Err(SettingsError::InvalidRequest) => {
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(SettingsError::Io(error)) => {
            tracing::warn!(%error, "failed to read the efbX settings file");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The response of `POST /efbx/settings/store`.
pub(crate) async fn settings_store(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_body(request, MAX_SETTINGS_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };

    match store_settings(&state.app_data, &String::from_utf8_lossy(&body)) {
        Ok(()) => text_response("Settings data received and stored successfully."),
        Err(SettingsError::InvalidRequest) | Err(SettingsError::InvalidStored) => {
            let mut response = json_response(json!({
                "error": "Settings JSON was invalid and was not saved."
            }));
            *response.status_mut() = StatusCode::BAD_REQUEST;
            response
        }
        Err(SettingsError::Io(error)) => {
            tracing::warn!(%error, "failed to store the efbX settings file");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The response of `GET /efbx/simdata/getdata`.
pub(crate) async fn sim_data_get(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/simdata/getdata");
    }

    let body = state.sim_data.get().unwrap_or_else(|| "{}".to_owned());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The response of `POST /efbx/simdata/storedata`.
pub(crate) async fn sim_data_store(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_body(request, MAX_SETTINGS_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };

    state
        .sim_data
        .set(String::from_utf8_lossy(&body).into_owned());
    text_response("LastState data received and stored successfully.")
}

/// The response of `GET /efbx/admin/macent`.
pub(crate) async fn device_identity(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/admin/macent");
    }

    let identity = state
        .device_identity
        .read()
        .ok()
        .and_then(|identity| identity.clone())
        .unwrap_or_default();
    json_response(json!({ "macEnt": identity }))
}

/// The response of `POST /efbx/private-store`.
pub(crate) async fn private_store(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));

    if method != Method::POST {
        headers.insert(header::ALLOW, HeaderValue::from_static("POST"));
        return private_store_error(
            &headers,
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
        );
    }

    if !private_store_is_same_origin(&request) {
        return private_store_error(&headers, StatusCode::FORBIDDEN, "same_origin_required");
    }

    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("application/json")
    {
        return private_store_error(
            &headers,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "json_required",
        );
    }

    let body = match read_body(request, MAX_PRIVATE_STORE_REQUEST_BYTES).await {
        Ok(body) => body,
        Err(status) => {
            let error = if status == StatusCode::PAYLOAD_TOO_LARGE {
                "request_too_large"
            } else {
                "invalid_json_or_store_data_preserved"
            };
            return private_store_error(&headers, status, error);
        }
    };

    // The original loads the body with a `JObject` reader that stops at 32
    // nesting levels. A malformed document is a reader failure, while a
    // document that carries trailing content is reported separately.
    let payload = match parse_private_store_payload(&body) {
        Ok(payload) => payload,
        Err(PrivateStorePayloadError::Malformed) => {
            return private_store_error(
                &headers,
                StatusCode::BAD_REQUEST,
                "invalid_json_or_store_data_preserved",
            );
        }
        Err(PrivateStorePayloadError::TrailingContent) => {
            return private_store_error(&headers, StatusCode::BAD_REQUEST, "invalid_json");
        }
    };

    let app_folder = payload
        .get("appFolder")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let expected_user = payload
        .get("userId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let key = payload
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if app_folder.trim().is_empty()
        || app_folder.chars().count() > 200
        || key.is_empty()
        || key.chars().count() > 128
        || RESERVED_PRIVATE_STORE_KEYS.contains(&key)
        || !matches!(action, "get" | "set" | "remove")
        || (action == "set" && !payload.contains_key("value"))
    {
        return private_store_error(&headers, StatusCode::BAD_REQUEST, "invalid_request");
    }

    let Some(account) = state.api_access.signed_in_account() else {
        return private_store_error(&headers, StatusCode::UNAUTHORIZED, "sign_in_required");
    };
    if !state.session_is_authenticated() {
        return private_store_error(&headers, StatusCode::UNAUTHORIZED, "sign_in_required");
    }
    if expected_user != account {
        return private_store_error(
            &headers,
            StatusCode::CONFLICT,
            "user_changed_reinitialise_app",
        );
    }

    let Some(app_id) = state.app_catalogue.id_for_folder(app_folder) else {
        return private_store_error(&headers, StatusCode::NOT_FOUND, "app_not_installed");
    };
    let Some(root) = state.app_data.private_app_data() else {
        return private_store_error(
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            "private_store_unavailable",
        );
    };

    let user_hash = sha256_hex_uppercase(account.as_bytes());
    let app_hash = sha256_hex_uppercase(app_id.as_bytes());
    let folder = root.join(&user_hash);
    let path = folder.join(format!("{app_hash}.json"));

    let mut data = match read_private_store(&path) {
        Ok(data) => data,
        Err(PrivateStoreError::TooLarge) | Err(PrivateStoreError::Invalid) => {
            return private_store_error(
                &headers,
                StatusCode::CONFLICT,
                "store_limit_session_or_data_conflict",
            );
        }
        Err(PrivateStoreError::Io(error)) => {
            tracing::warn!(%error, "failed to read the private application store");
            return private_store_error(
                &headers,
                StatusCode::INTERNAL_SERVER_ERROR,
                "private_store_unavailable",
            );
        }
    };

    if action == "get" {
        let found = data.contains_key(key);
        let value = data.get(key).cloned().unwrap_or(Value::Null);
        return private_store_success(
            &headers,
            json!({ "ok": true, "found": found, "value": value }),
        );
    }

    let mut removed = false;
    if action == "set" {
        data.insert(
            key.to_owned(),
            payload.get("value").cloned().unwrap_or(Value::Null),
        );
    } else {
        removed = data.remove(key).is_some();
    }

    if action == "set" || removed {
        let bytes = serde_json::to_vec(&Value::Object(data.clone())).unwrap_or_default();
        if bytes.len() > MAX_PRIVATE_STORE_FILE_BYTES {
            return private_store_error(
                &headers,
                StatusCode::CONFLICT,
                "store_limit_session_or_data_conflict",
            );
        }
        if let Err(error) = write_private_store(&folder, &path, &bytes) {
            tracing::warn!(%error, "failed to write the private application store");
            return private_store_error(
                &headers,
                StatusCode::INTERNAL_SERVER_ERROR,
                "private_store_unavailable",
            );
        }
    }

    private_store_success(&headers, json!({ "ok": true, "removed": removed }))
}

/// The failures of the private store.
enum PrivateStoreError {
    TooLarge,
    Invalid,
    Io(std::io::Error),
}

/// Reads the private store document of one application.
fn read_private_store(path: &Path) -> Result<Map<String, Value>, PrivateStoreError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(PrivateStoreError::Io(error)),
    };
    if metadata.len() > MAX_PRIVATE_STORE_FILE_BYTES as u64 {
        return Err(PrivateStoreError::TooLarge);
    }

    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return Err(PrivateStoreError::Io(error)),
    };
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(PrivateStoreError::Invalid),
        Err(_) => Err(PrivateStoreError::Invalid),
    }
}

/// Writes the private store document of one application.
fn write_private_store(folder: &Path, path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(folder)?;

    let temporary = path.with_extension(format!("json.tmp.{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// The failures of the private-store request parser.
enum PrivateStorePayloadError {
    /// The document is not a JSON object, or it nests deeper than the
    /// original reader allows.
    Malformed,
    /// The document carries content after the JSON object.
    TrailingContent,
}

/// The deepest JSON nesting that the original reader accepts.
const MAX_PRIVATE_STORE_JSON_DEPTH: usize = 32;

/// Parses the body of a private-store request.
///
/// The original reads the body with a `JObject` reader that refuses a
/// nesting depth above 32 and reports trailing content separately from a
/// malformed document.
fn parse_private_store_payload(
    body: &[u8],
) -> Result<Map<String, Value>, PrivateStorePayloadError> {
    let mut documents = serde_json::Deserializer::from_slice(body).into_iter::<Value>();
    let Some(first) = documents.next() else {
        return Err(PrivateStorePayloadError::Malformed);
    };
    let value = first.map_err(|_| PrivateStorePayloadError::Malformed)?;
    if documents.next().is_some() {
        return Err(PrivateStorePayloadError::TrailingContent);
    }
    if json_depth(&value) > MAX_PRIVATE_STORE_JSON_DEPTH {
        return Err(PrivateStorePayloadError::Malformed);
    }
    let Value::Object(map) = value else {
        return Err(PrivateStorePayloadError::Malformed);
    };
    Ok(map)
}

/// The deepest nesting level of a JSON document.
fn json_depth(value: &Value) -> usize {
    match value {
        Value::Object(map) => 1 + map.values().map(json_depth).max().unwrap_or(0),
        Value::Array(items) => 1 + items.iter().map(json_depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// Checks that the private store request comes from the connector itself.
fn private_store_is_same_origin(request: &Request) -> bool {
    let marker = request
        .headers()
        .get("X-EfbX-Private-Store")
        .and_then(|value| value.to_str().ok());
    if marker != Some("1") {
        return false;
    }

    let source = request
        .headers()
        .get(header::ORIGIN)
        .or_else(|| request.headers().get(header::REFERER))
        .and_then(|value| value.to_str().ok());
    let Some(source) = source else {
        return false;
    };
    let Ok(source) = url::Url::parse(source) else {
        return false;
    };

    let Some(authority) = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            request
                .headers()
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        })
    else {
        return false;
    };
    let Ok(target) = url::Url::parse(&format!("http://{authority}")) else {
        return false;
    };

    source.scheme().eq_ignore_ascii_case(target.scheme())
        && source.host_str().is_some_and(|host| {
            target
                .host_str()
                .is_some_and(|target_host| host.eq_ignore_ascii_case(target_host))
        })
        && source.port_or_known_default() == target.port_or_known_default()
}

/// The SHA-256 digest of a value in the uppercase hexadecimal form that the
/// original connector uses for the private store paths.
fn sha256_hex_uppercase(value: &[u8]) -> String {
    let digest = Sha256::digest(value);
    digest
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            use std::fmt::Write;
            let _ = write!(text, "{byte:02X}");
            text
        })
}

/// Reads a request body with a size limit.
async fn read_body(request: Request, limit: usize) -> Result<Vec<u8>, StatusCode> {
    if let Some(length) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
    {
        if length > limit {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
    }

    let body = axum::body::to_bytes(request.into_body(), limit)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    Ok(body.to_vec())
}

/// The answer of the original connector for a POST request that it does not
/// know.
pub(crate) fn unknown_post_endpoint(path: &str) -> Response {
    let mut response = json_response(json!({
        "success": false,
        "error": "unknown_post_endpoint",
        "path": path,
    }));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// The answer for a registered POST route whose handler is not ported yet.
///
/// The original connector serves every registered POST route. The Rust
/// connector reports the missing handlers separately, so that an
/// unimplemented route never looks like an unknown endpoint.
pub(crate) fn not_implemented_post_endpoint(path: &str) -> Response {
    let mut response = json_response(json!({
        "success": false,
        "error": "not_implemented",
        "path": path,
    }));
    *response.status_mut() = StatusCode::NOT_IMPLEMENTED;
    response
}

/// A JSON response with the content type of the original connector.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A plain-text response with the content type of the original connector.
fn text_response(body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

/// The error response of the private store.
fn private_store_error(headers: &HeaderMap, status: StatusCode, error: &str) -> Response {
    let body = serde_json::to_vec(&json!({ "ok": false, "error": error }))
        .unwrap_or_else(|_| b"{\"ok\":false}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    for (name, value) in headers {
        response_headers.insert(name, value.clone());
    }
    response
}

/// The success response of the private store.
fn private_store_success(headers: &HeaderMap, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    let response_headers = response.headers_mut();
    response_headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    for (name, value) in headers {
        response_headers.insert(name, value.clone());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::{
        apply_navigraph_connection, apply_vatsim_connection, client_safe_settings,
        format_settings_json, include_privacy_consent, preserve_refresh_credentials,
        remove_refresh_credentials, remove_root_connection_values, sha256_hex_uppercase,
        store_settings, AppDataPaths,
    };
    use serde_json::{json, Map, Value};

    fn temporary_root(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("openefb-{name}-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("create the test directory");
        directory
    }

    #[test]
    fn removes_the_refresh_credentials_at_every_depth() {
        let mut settings = json!({
            "root": { "refreshToken": "a", "temp_refreshToken": "b", "keep": 1 },
            "nested": { "deep": { "refresh_token": "c", "vatsimRefreshToken": "d" } }
        })
        .as_object()
        .cloned()
        .expect("an object");
        remove_refresh_credentials(&mut settings);

        assert_eq!(settings["root"]["keep"], json!(1));
        assert!(settings["root"].get("refreshToken").is_none());
        assert!(settings["root"].get("temp_refreshToken").is_none());
        assert!(settings["nested"]["deep"].get("refresh_token").is_none());
        assert!(settings["nested"]["deep"]
            .get("vatsimRefreshToken")
            .is_none());
    }

    #[test]
    fn drops_the_account_connection_values_from_the_root() {
        let mut settings = json!({
            "root": {
                "vatsimAccessToken": "a",
                "vatsimUser": {},
                "simbrief_access_token": "b",
                "simbrief_refresh_token_available": true,
                "keep": 2
            }
        })
        .as_object()
        .cloned()
        .expect("an object");
        remove_root_connection_values(&mut settings);

        assert_eq!(settings["root"]["keep"], json!(2));
        assert!(settings["root"].get("vatsimAccessToken").is_none());
        assert!(settings["root"].get("vatsimUser").is_none());
        assert!(settings["root"].get("simbrief_access_token").is_none());
        assert!(settings["root"]
            .get("simbrief_refresh_token_available")
            .is_none());
    }

    #[test]
    fn keeps_the_refresh_credentials_of_the_live_settings() {
        let existing = json!({
            "root": {
                "refreshToken": "keep-me",
                "temp_refreshToken": "keep-me-too",
                "vatsimRefreshToken": "owned-elsewhere",
                "simbrief_refresh_token": "owned-elsewhere",
                "accessCode": "drop-me"
            }
        })
        .as_object()
        .cloned()
        .expect("an object");

        let mut replacement = json!({
            "root": { "accessCode": "replacement" },
            "nested": { "simbrief_refresh_token_available": true }
        })
        .as_object()
        .cloned()
        .expect("an object");
        preserve_refresh_credentials(&existing, &mut replacement);

        assert_eq!(replacement["root"]["refreshToken"], json!("keep-me"));
        assert_eq!(
            replacement["root"]["temp_refreshToken"],
            json!("keep-me-too")
        );
        assert!(replacement["root"].get("vatsimRefreshToken").is_none());
        assert!(replacement["root"].get("simbrief_refresh_token").is_none());
        assert_eq!(replacement["root"]["accessCode"], json!("replacement"));
        assert!(replacement["nested"]
            .get("simbrief_refresh_token_available")
            .is_none());
    }

    #[test]
    fn applies_the_account_owned_vatsim_connection() {
        let mut settings = json!({ "root": { "vatsimAccessToken": "stale" } })
            .as_object()
            .cloned()
            .expect("an object");
        let connection = json!({
            "vatsimAccessToken": "fresh",
            "vatsimUser": { "data": { "cid": "1234567" } }
        })
        .as_object()
        .cloned()
        .expect("an object");

        apply_vatsim_connection(&mut settings, Some(&connection));

        assert_eq!(settings["root"]["vatsimAccessToken"], json!("fresh"));
        assert_eq!(
            settings["root"]["vatsimUser"]["data"]["cid"],
            json!("1234567")
        );
        assert!(settings["root"].get("vatsimRefreshToken").is_none());
    }

    #[test]
    fn reports_that_no_navigraph_refresh_token_is_available() {
        let mut settings = Map::new();
        apply_navigraph_connection(&mut settings);

        assert_eq!(
            settings["root"]["simbrief_refresh_token_available"],
            Value::Bool(false)
        );
    }

    #[test]
    fn reports_the_analytics_consent_as_a_boolean() {
        let directory = temporary_root("privacy");
        let path = directory.join("PrivacyConsent.json");
        std::fs::write(&path, br#"{"aggregateUsage":true,"other":1}"#)
            .expect("write the consent file");

        let mut settings = Map::new();
        include_privacy_consent(&mut settings, Some(&path));

        assert_eq!(settings["privacyConsent"]["analytics"], Value::Bool(true));
        assert_eq!(settings["privacyConsent"]["other"], json!(1));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reads_a_client_safe_settings_document() {
        let directory = temporary_root("settings");
        std::fs::write(
            directory.join("Settings.json"),
            br#"{"root":{"accessCode":"secret","refreshToken":"hidden","loggedInUserID":"5374"}}"#,
        )
        .expect("write the settings file");

        let paths = AppDataPaths::default();
        paths.set_root(Some(directory.clone()));

        let settings = client_safe_settings(&paths, None).expect("read the settings");
        assert_eq!(settings["root"]["accessCode"], json!("secret"));
        assert!(settings["root"].get("refreshToken").is_none());
        assert_eq!(
            settings["root"]["simbrief_refresh_token_available"],
            Value::Bool(false)
        );
        assert_eq!(settings["privacyConsent"]["analytics"], Value::Bool(false));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn refuses_to_replace_a_malformed_settings_file() {
        let directory = temporary_root("malformed");
        std::fs::write(directory.join("Settings.json"), b"not json")
            .expect("write the settings file");

        let paths = AppDataPaths::default();
        paths.set_root(Some(directory.clone()));

        assert!(store_settings(&paths, r#"{"root":{}}"#).is_err());
        assert_eq!(
            std::fs::read_to_string(directory.join("Settings.json")).expect("read"),
            "not json"
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn stores_the_settings_document_and_keeps_the_credentials() {
        let directory = temporary_root("store");
        std::fs::write(
            directory.join("Settings.json"),
            br#"{"root":{"refreshToken":"keep-me","loggedInUserID":"5374"}}"#,
        )
        .expect("write the settings file");

        let paths = AppDataPaths::default();
        paths.set_root(Some(directory.clone()));

        store_settings(&paths, r#"{"root":{"loggedInUserID":"5374"},"new":true}"#)
            .expect("store the settings");

        let stored: Value =
            serde_json::from_slice(&std::fs::read(directory.join("Settings.json")).expect("read"))
                .expect("parse the stored settings");
        assert_eq!(stored["root"]["refreshToken"], json!("keep-me"));
        assert_eq!(stored["new"], json!(true));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn formats_the_settings_document_like_the_original() {
        let settings = json!({ "root": { "a": 1 } });
        let bytes = format_settings_json(&settings);
        let text = String::from_utf8(bytes).expect("UTF-8 settings");

        assert!(text.starts_with("{\n") || text.starts_with("{\r\n"));
        assert!(!text.ends_with('\n'));
        assert!(text.contains("  \"root\": {"));
    }

    #[test]
    fn hashes_the_private_store_paths_in_uppercase_hexadecimal() {
        assert_eq!(
            sha256_hex_uppercase(b""),
            "E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855"
        );
    }
}
