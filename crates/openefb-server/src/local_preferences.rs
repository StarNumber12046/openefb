//! The local preferences of the connector.
//!
//! The original connector keeps a few preferences of the machine of the pilot
//! next to its settings: the scratchpad of the frontend, the consent of the
//! privacy, the preference of the start of Windows, the folder of the backups
//! and the paths that the settings application offers to the pilot.
//!
//! None of these routes asks the backend of efbX, so the port serves them
//! without an origin.
//!
//! The source is the decompiled `WebServer.cs`, `Program.cs` and
//! `BackupStorage.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::AppState;

/// The largest body of a request of the scratchpad.
const MAX_SCRATCHPAD_REQUEST_BYTES: usize = 16 * 1024 * 1024;

/// The largest image of the scratchpad.
const MAX_SCRATCHPAD_IMAGE_BYTES: usize = 12 * 1024 * 1024;

/// The prefix of the image of the scratchpad.
const SCRATCHPAD_IMAGE_PREFIX: &str = "data:image/png;base64,";

/// The moment that the original writes for a state that was never changed.
const MINIMUM_DATE: &str = "0001-01-01T00:00:00";

/// The largest body of a request of the privacy.
const MAX_PRIVACY_REQUEST_BYTES: usize = 4096;

/// The header that marks a request that changes the privacy.
const PRIVACY_MARKER: &str = "x-efbx-privacy";

/// The key of the registry of Windows that holds the start of efbX.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The name of the value of the registry that starts efbX.
const RUN_VALUE: &str = "efbX";

/// The argument that starts efbX in a window.
pub const WINDOWS_STARTUP_WINDOWED_ARGUMENT: &str = "--efbx-windows-startup-windowed";

/// The argument that starts efbX as a host.
pub const WINDOWS_STARTUP_HOST_ARGUMENT: &str = "--efbx-windows-startup-host";

/// The registration of efbX in the start of Windows.
///
/// The original writes a value of the registry of the current user and reads
/// the preference back from its settings file. The seam exists so that the
/// tests do not change the registration of the machine of the pilot.
pub trait WindowsStartup: Send + Sync {
    /// Writes the command that starts efbX, or removes the registration.
    fn register(&self, command: Option<&str>) -> Result<(), String>;
}

/// The registration that writes to the registry of the current user.
pub struct RegistryStartup;

impl WindowsStartup for RegistryStartup {
    fn register(&self, command: Option<&str>) -> Result<(), String> {
        #[cfg(windows)]
        {
            use winreg::enums::HKEY_CURRENT_USER;
            use winreg::RegKey;

            let (run, _) = RegKey::predef(HKEY_CURRENT_USER)
                .create_subkey(RUN_KEY)
                .map_err(|error| error.to_string())?;
            match command {
                Some(command) => run
                    .set_value(RUN_VALUE, &command)
                    .map_err(|error| error.to_string()),
                None => {
                    // The original removes the value without complaining when
                    // it is not there.
                    if run.get_value::<String, _>(RUN_VALUE).is_ok() {
                        run.delete_value(RUN_VALUE)
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(())
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = command;
            Err("Windows does not register the start of an application.".to_owned())
        }
    }
}

/// The answer of the picker of the shell.
pub type PathPickerAnswer<'a> =
    Pin<Box<dyn Future<Output = Result<Option<PathBuf>, String>> + Send + 'a>>;

/// The dialog that asks the pilot for a folder.
///
/// The original opens the dialog of the file system in the window of the
/// connector. The port keeps the dialog behind a seam, because the server
/// cannot open a window of its own.
pub trait PathPicker: Send + Sync {
    /// Asks the pilot for a folder and returns the folder that was chosen.
    fn pick_folder<'a>(
        &'a self,
        current: Option<&'a Path>,
        title: &'a str,
        key: &'a str,
    ) -> PathPickerAnswer<'a>;

    /// Asks the pilot for a file and returns the file that was chosen.
    ///
    /// The original opens the dialog of the file system for the picture of
    /// the account, for the background of the application and for the export
    /// of Volanta. The port keeps the dialog behind the same seam.
    fn pick_file<'a>(&'a self, _title: &'a str, _filter: &'a str) -> PathPickerAnswer<'a> {
        Box::pin(async { Err("gui_not_available".to_owned()) })
    }
}

/// The picker of a connector that has no window.
pub struct UnavailablePathPicker;

impl PathPicker for UnavailablePathPicker {
    fn pick_folder<'a>(
        &'a self,
        _current: Option<&'a Path>,
        _title: &'a str,
        _key: &'a str,
    ) -> PathPickerAnswer<'a> {
        Box::pin(async { Err("gui_not_available".to_owned()) })
    }
}

/// The seams of the routes of the local preferences.
///
/// The handle of the server and the state of the routes share the holder, so
/// that the shell may replace a seam while the server runs.
#[derive(Clone)]
pub struct LocalPreferences {
    windows_startup: Arc<std::sync::RwLock<Arc<dyn WindowsStartup>>>,
    path_picker: Arc<std::sync::RwLock<Arc<dyn PathPicker>>>,
    startup_executable: Arc<std::sync::RwLock<Option<PathBuf>>>,
}

impl Default for LocalPreferences {
    fn default() -> Self {
        Self {
            windows_startup: Arc::new(std::sync::RwLock::new(Arc::new(RegistryStartup))),
            path_picker: Arc::new(std::sync::RwLock::new(Arc::new(UnavailablePathPicker))),
            startup_executable: Arc::new(std::sync::RwLock::new(None)),
        }
    }
}

impl LocalPreferences {
    /// The registration of efbX in the start of Windows.
    pub fn windows_startup(&self) -> Arc<dyn WindowsStartup> {
        self.windows_startup
            .read()
            .map(|startup| Arc::clone(&startup))
            .unwrap_or_else(|_| Arc::new(RegistryStartup))
    }

    /// Selects the registration of efbX in the start of Windows.
    pub fn set_windows_startup(&self, startup: Arc<dyn WindowsStartup>) {
        if let Ok(mut configured) = self.windows_startup.write() {
            *configured = startup;
        }
    }

    /// The dialog that asks the pilot for a folder.
    pub fn path_picker(&self) -> Arc<dyn PathPicker> {
        self.path_picker
            .read()
            .map(|picker| Arc::clone(&picker))
            .unwrap_or_else(|_| Arc::new(UnavailablePathPicker))
    }

    /// Selects the dialog that asks the pilot for a folder.
    pub fn set_path_picker(&self, picker: Arc<dyn PathPicker>) {
        if let Ok(mut configured) = self.path_picker.write() {
            *configured = picker;
        }
    }

    /// The executable that the start of Windows launches.
    ///
    /// The original points the registration of Windows at its launcher. The
    /// port points it at its own executable until the launcher of the port
    /// is packaged.
    pub fn startup_executable(&self) -> Option<PathBuf> {
        if let Ok(configured) = self.startup_executable.read() {
            if let Some(executable) = configured.clone() {
                return Some(executable);
            }
        }
        std::env::current_exe().ok()
    }

    /// Selects the executable that the start of Windows launches.
    pub fn set_startup_executable(&self, executable: Option<PathBuf>) {
        if let Ok(mut configured) = self.startup_executable.write() {
            *configured = executable;
        }
    }
}

/// The state of the scratchpad, as the original writes it on the disk.
///
/// The original serialises the class without renaming its properties, so the
/// file carries the names of the properties of the class.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct ScratchpadFile {
    #[serde(rename = "Version", default = "one")]
    version: i64,
    #[serde(rename = "Revision", default)]
    revision: i64,
    #[serde(rename = "UpdatedUtc", default = "minimum_date")]
    updated_utc: String,
    #[serde(rename = "ExpiresUtc", default)]
    expires_utc: Option<String>,
    #[serde(rename = "Pads", default)]
    pads: BTreeMap<String, ScratchpadPad>,
}

impl Default for ScratchpadFile {
    fn default() -> Self {
        Self {
            version: one(),
            revision: 0,
            updated_utc: minimum_date(),
            expires_utc: None,
            pads: BTreeMap::new(),
        }
    }
}

/// The state of one pad of the scratchpad.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ScratchpadPad {
    #[serde(rename = "ImageDataUrl", default)]
    image_data_url: String,
    #[serde(rename = "Width", default)]
    width: i64,
    #[serde(rename = "Height", default)]
    height: i64,
    #[serde(rename = "Revision", default)]
    revision: i64,
    #[serde(rename = "UpdatedUtc", default = "minimum_date")]
    updated_utc: String,
}

/// The version of the state of the scratchpad.
fn one() -> i64 {
    1
}

/// The moment that the original writes for a state that was never changed.
fn minimum_date() -> String {
    MINIMUM_DATE.to_owned()
}

/// The response of `GET /efbx/scratchpad` and `POST /efbx/scratchpad`.
///
/// The original publishes the pad only when it changed after the revision
/// that the frontend knows, so that the frontend may poll the route.
pub(crate) async fn scratchpad(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method == Method::GET {
        let since = query_value(request.uri().query(), "since")
            .and_then(|value| value.trim().parse::<i64>().ok())
            .unwrap_or(0);
        let document = read_scratchpad(state.app_data.scratchpad_path().as_deref());
        let mut response =
            json_response(StatusCode::OK, scratchpad_payload(&document, since, None));
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
        );
        return response;
    }
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/scratchpad");
    }

    let body = match super::frontend_api::read_body(request, MAX_SCRATCHPAD_REQUEST_BYTES).await {
        Ok(body) => body,
        Err(status) => {
            let mut response = json_response(
                status,
                json!({
                    "success": false,
                    "error": "scratchpad_image_too_large",
                }),
            );
            *response.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
            return response;
        }
    };

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            )
        }
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            )
        }
    };

    let pad_id = payload
        .get("padId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let image_data_url = payload
        .get("imageDataUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let width = payload.get("width").and_then(Value::as_i64).unwrap_or(0);
    let height = payload.get("height").and_then(Value::as_i64).unwrap_or(0);
    let known_revision = payload
        .get("knownRevision")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .max(0);

    if pad_id != "main" || !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_scratchpad_pad",
            }),
        );
    }

    if !image_data_url.is_empty() {
        if !image_data_url
            .to_ascii_lowercase()
            .starts_with(SCRATCHPAD_IMAGE_PREFIX)
        {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_scratchpad_image",
                }),
            );
        }
        let encoded = &image_data_url[SCRATCHPAD_IMAGE_PREFIX.len()..];
        let decoded = match base64_decode(encoded) {
            Ok(decoded) => decoded,
            Err(_) => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_scratchpad_image",
                    }),
                )
            }
        };
        if decoded.len() > MAX_SCRATCHPAD_IMAGE_BYTES {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "success": false,
                    "error": "scratchpad_image_too_large",
                }),
            );
        }
    }

    let path = state.app_data.scratchpad_path();
    let mut document = read_scratchpad(path.as_deref());
    let now = super::utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default();
    document.revision += 1;
    document.updated_utc = now.clone();
    document.pads.insert(
        pad_id.clone(),
        ScratchpadPad {
            image_data_url,
            width,
            height,
            revision: document.revision,
            updated_utc: now,
        },
    );

    if let Some(path) = path.as_deref() {
        if let Err(error) = write_scratchpad(path, &document) {
            tracing::warn!(%error, "the scratchpad could not be saved");
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": "scratchpad_save_failed",
                }),
            );
        }
    }

    let mut payload = scratchpad_payload(&document, known_revision, Some(&pad_id));
    if let Some(map) = payload.as_object_mut() {
        map.insert("padId".to_owned(), Value::String(pad_id));
        map.insert("padRevision".to_owned(), json!(document.revision));
    }
    let mut response = json_response(StatusCode::OK, payload);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The payload of the scratchpad.
///
/// The original leaves the pad out of the payload when the frontend already
/// knows its revision or when the pad is the one that the request changed.
fn scratchpad_payload(document: &ScratchpadFile, since: i64, excluded: Option<&str>) -> Value {
    let mut pads = Map::new();
    let excluded_is_main = excluded.is_some_and(|id| id.eq_ignore_ascii_case("main"));
    if !excluded_is_main {
        if let Some(pad) = document.pads.get("main") {
            if pad.revision > since {
                pads.insert(
                    "main".to_owned(),
                    json!({
                        "imageDataUrl": pad.image_data_url,
                        "width": pad.width,
                        "height": pad.height,
                        "revision": pad.revision,
                        "updatedUtc": pad.updated_utc,
                    }),
                );
            }
        }
    }

    json!({
        "success": true,
        "changed": !pads.is_empty(),
        "version": document.version,
        "revision": document.revision,
        "updatedUtc": document.updated_utc,
        "pads": Value::Object(pads),
    })
}

/// Reads the state of the scratchpad.
///
/// A missing file, a malformed file and a file of another version are an empty
/// state, exactly like the original.
fn read_scratchpad(path: Option<&Path>) -> ScratchpadFile {
    let Some(path) = path else {
        return ScratchpadFile::default();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return ScratchpadFile::default();
    };
    let Ok(mut document) = serde_json::from_slice::<ScratchpadFile>(&bytes) else {
        return ScratchpadFile::default();
    };
    if document.version != 1 {
        return ScratchpadFile::default();
    }
    // The original keeps only the pad of the main panel.
    let mut pads = BTreeMap::new();
    if let Some(pad) = document.pads.remove("main") {
        pads.insert("main".to_owned(), pad);
    }
    document.pads = pads;
    document
}

/// Writes the state of the scratchpad.
fn write_scratchpad(path: &Path, document: &ScratchpadFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = temporary_path(path);
    let bytes = serde_json::to_vec(document).unwrap_or_else(|_| b"{}".to_vec());
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

/// Decodes the image of the scratchpad.
fn base64_decode(value: &str) -> Result<Vec<u8>, ()> {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;

    STANDARD.decode(value).map_err(|_| ())
}

/// The response of `GET /efbx/privacy` and `POST /efbx/privacy`.
///
/// The original only serves the privacy to a request that comes from the
/// connector itself, and it only changes it when the request carries the
/// marker of the privacy.
pub(crate) async fn privacy(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/privacy");
    }

    if !same_origin(&headers, &request) {
        return privacy_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "same_origin_request_required",
            }),
        );
    }
    if method == Method::POST
        && headers
            .get(PRIVACY_MARKER)
            .and_then(|value| value.to_str().ok())
            != Some("1")
    {
        return privacy_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "same_origin_request_required",
            }),
        );
    }

    let path = state.app_data.privacy_consent_path();
    let mut consent = read_privacy_consent(path.as_deref());

    if method == Method::POST {
        let body = match super::frontend_api::read_body(request, MAX_PRIVACY_REQUEST_BYTES).await {
            Ok(body) => body,
            Err(_) => {
                return privacy_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({
                        "success": false,
                        "error": "request_too_large",
                    }),
                )
            }
        };
        let input: Value = if body.iter().all(|byte| byte.is_ascii_whitespace()) {
            Value::Object(Map::new())
        } else {
            match serde_json::from_slice(&body) {
                Ok(Value::Object(map)) => Value::Object(map),
                Ok(_) => {
                    return privacy_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "success": false,
                            "error": "invalid_json",
                        }),
                    )
                }
                Err(_) => {
                    return privacy_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "success": false,
                            "error": "invalid_json",
                        }),
                    )
                }
            }
        };

        for field in ["aggregateUsage", "crashDiagnostics", "updateChecks"] {
            let Some(value) = input.get(field) else {
                continue;
            };
            let Some(value) = value.as_bool() else {
                return privacy_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "boolean_required",
                        "field": field,
                    }),
                );
            };
            consent.insert(field.to_owned(), Value::Bool(value));
        }
        consent
            .entry("privacyConsentVersion".to_owned())
            .or_insert_with(|| Value::String("1.0".to_owned()));
        consent
            .entry("acceptedAtUtc".to_owned())
            .or_insert_with(|| Value::String(now_utc()));
        consent.insert("essentialStorage".to_owned(), Value::Bool(true));
        consent.insert("licenceChecks".to_owned(), Value::Bool(true));
        consent.insert("localConnectorCommunication".to_owned(), Value::Bool(true));
        consent.insert("updatedAtUtc".to_owned(), Value::String(now_utc()));

        if let Some(path) = path.as_deref() {
            if let Err(error) = write_json_document(path, &Value::Object(consent.clone())) {
                tracing::warn!(%error, "the privacy consent could not be saved");
                return privacy_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({
                        "success": false,
                        "error": "privacy_settings_unavailable",
                    }),
                );
            }
        }
    }

    privacy_response(StatusCode::OK, privacy_payload(&consent))
}

/// The payload of the privacy.
fn privacy_payload(consent: &Map<String, Value>) -> Value {
    json!({
        "success": true,
        "privacy": {
            "aggregateUsage": consent
                .get("aggregateUsage")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            "crashDiagnostics": consent
                .get("crashDiagnostics")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "required": {
            "essentialStorage": true,
            "licenceChecks": true,
            "updateChecks": consent
                .get("updateChecks")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            "localConnectorCommunication": true,
        },
    })
}

/// Reads the consent of the privacy.
fn read_privacy_consent(path: Option<&Path>) -> Map<String, Value> {
    let Some(path) = path else {
        return Map::new();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return Map::new();
    };
    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Map::new();
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Whether update checks are enabled, read from the consent of the privacy.
///
/// A missing or unreadable consent means updates are skipped, so the pilot is
/// not nagged about an update they did not ask for.
pub fn update_checks_enabled(path: Option<&Path>) -> bool {
    read_privacy_consent(path)
        .get("updateChecks")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The response of the routes of the privacy.
fn privacy_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// The response of `GET /efbx/settings/windows-startup` and
/// `POST /efbx/settings/windows-startup`.
///
/// The original only serves the preference to a request of the loopback
/// interface, because the preference writes to the registry of the user.
pub(crate) async fn windows_startup(
    State(state): State<AppState>,
    method: Method,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/settings/windows-startup");
    }

    let loopback = is_loopback_request(&connect_info);
    if !loopback {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "local_only",
            }),
        );
    }

    let settings_path = state.app_data.settings_path();
    if method == Method::GET {
        return json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "preference": startup_preference(settings_path.as_deref()),
            }),
        );
    }

    let body = match super::frontend_api::read_body(request, 64 * 1024).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "success": false,
                    "error": "request_too_large",
                }),
            )
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            )
        }
    };
    let preference = payload
        .get("preference")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !matches!(preference.as_str(), "none" | "windowed" | "host") {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "The Windows startup preference must be none, windowed, or host.",
            }),
        );
    }

    let command = if preference == "none" {
        None
    } else {
        let argument = if preference == "host" {
            WINDOWS_STARTUP_HOST_ARGUMENT
        } else {
            WINDOWS_STARTUP_WINDOWED_ARGUMENT
        };
        state
            .local_preferences
            .startup_executable()
            .map(|executable| format!("\"{}\" {argument}", executable.display()))
    };
    if let Err(error) = state
        .local_preferences
        .windows_startup()
        .register(command.as_deref())
    {
        tracing::warn!(%error, "the start of Windows could not be changed");
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": error,
            }),
        );
    }

    if let Some(path) = settings_path.as_deref() {
        if let Err(error) = store_startup_preference(path, &preference) {
            tracing::warn!(%error, "the preference of the start of Windows could not be saved");
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": error,
                }),
            );
        }
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "preference": preference,
        }),
    )
}

/// Whether the request came from the loopback interface.
///
/// The original only serves the preference of the start of Windows to the
/// machine of the pilot, because the preference writes to the registry of the
/// user.
fn is_loopback_request(
    connect_info: &Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> bool {
    connect_info
        .map(|Extension(ConnectInfo(address))| address.ip().is_loopback())
        .unwrap_or(false)
}

/// The preference of the start of Windows.
///
/// The original reads the preference from its settings file and answers
/// `none` when the file is missing or when the preference is another value.
fn startup_preference(settings_path: Option<&Path>) -> String {
    let Some(path) = settings_path else {
        return "none".to_owned();
    };
    let Ok(bytes) = std::fs::read(path) else {
        return "none".to_owned();
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return "none".to_owned();
    };
    let preference = document
        .get("root")
        .and_then(|root| root.get("windowsStartupPreference"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if matches!(preference.as_str(), "none" | "windowed" | "host") {
        preference
    } else {
        "none".to_owned()
    }
}

/// Writes the preference of the start of Windows into the settings file.
fn store_startup_preference(path: &Path, preference: &str) -> Result<(), String> {
    let mut document = super::settings_file::SettingsFile::read(path)
        .map_err(|error| settings_error_message(&error))?;
    let root = document
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !root.is_object() {
        *root = Value::Object(Map::new());
    }
    let root = root.as_object_mut().expect("an object");
    root.insert(
        "windowsStartupPreference".to_owned(),
        Value::String(preference.to_owned()),
    );
    super::settings_file::SettingsFile::write(path, &Value::Object(document))
        .map_err(|error| settings_error_message(&error))
}

/// The message of an error of the settings file.
fn settings_error_message(error: &super::settings_file::SettingsError) -> String {
    match error {
        super::settings_file::SettingsError::InvalidRequest => {
            "The settings document was invalid.".to_owned()
        }
        super::settings_file::SettingsError::InvalidStored => {
            "The settings document was invalid.".to_owned()
        }
        super::settings_file::SettingsError::Io(error) => error.to_string(),
    }
}

/// The response of `GET /efbx/settings/backups` and
/// `POST /efbx/settings/backups`.
///
/// The original publishes the folders of the backups and lets the pilot
/// choose another folder for them.
pub(crate) async fn backup_settings(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET && method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/settings/backups");
    }

    let preferences_path = state.app_data.backup_preferences_path();
    if method == Method::GET {
        let configured = read_backup_root(preferences_path.as_deref());
        let settings_folder = state
            .app_data
            .settings_path()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        // The original only offers the folder of the logbook when an account
        // is bound, because the logbook belongs to the account.
        let account = state.api_access.signed_in_account();
        let logbook_folder = match (&account, state.app_data.flights_folder()) {
            (Some(_), flights) => flights
                .map(|path| path.join("Backups").to_string_lossy().into_owned())
                .unwrap_or_else(|| "Available after sign-in".to_owned()),
            (None, _) => "Available after sign-in".to_owned(),
        };
        let settings_mirror = configured
            .as_ref()
            .map(|root| root.join("Settings").to_string_lossy().into_owned())
            .unwrap_or_else(|| "Not enabled".to_owned());
        let logbook_mirror = match (&configured, &account) {
            (Some(root), Some(account)) => root
                .join("Users")
                .join(safe_user_folder_name(account))
                .join("Logbook")
                .to_string_lossy()
                .into_owned(),
            _ => "Not enabled".to_owned(),
        };

        return json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "custom": configured.is_some(),
                "location": configured
                    .as_ref()
                    .map(|root| root.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                "settingsBackupFolder": settings_folder,
                "logbookBackupFolder": logbook_folder,
                "settingsMirrorFolder": settings_mirror,
                "logbookMirrorFolder": logbook_mirror,
            }),
        );
    }

    let body = match super::frontend_api::read_body(request, 64 * 1024).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "success": false,
                    "error": "request_too_large",
                }),
            )
        }
    };
    let payload: Value = if body.iter().all(|byte| byte.is_ascii_whitespace()) {
        Value::Object(Map::new())
    } else {
        match serde_json::from_slice(&body) {
            Ok(Value::Object(map)) => Value::Object(map),
            _ => {
                return json_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                    }),
                )
            }
        }
    };
    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("select")
        .trim()
        .to_ascii_lowercase();

    if action == "reset" {
        if let Some(path) = preferences_path.as_deref() {
            let _ = std::fs::remove_file(path);
        }
        return json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "custom": false,
                "location": "",
            }),
        );
    }
    if action != "select" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_action",
            }),
        );
    }

    let current = read_backup_root(preferences_path.as_deref());
    match state
        .local_preferences
        .path_picker()
        .pick_folder(current.as_deref(), "efbX", "backupLocation")
        .await
    {
        Ok(None) => {
            let custom = current.is_some();
            json_response(
                StatusCode::OK,
                json!({
                    "success": true,
                    "cancelled": true,
                    "custom": custom,
                    "location": current
                        .as_ref()
                        .map(|root| root.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                }),
            )
        }
        Ok(Some(selected)) => {
            let account = state.api_access.signed_in_account();
            let root =
                match store_backup_root(preferences_path.as_deref(), &selected, account.as_deref())
                {
                    Ok(root) => root,
                    Err(error) => {
                        tracing::warn!(%error, "the folder of the backups could not be changed");
                        return json_response(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            json!({
                                "success": false,
                                "error": error,
                            }),
                        );
                    }
                };
            json_response(
                StatusCode::OK,
                json!({
                    "success": true,
                    "cancelled": false,
                    "custom": true,
                    "location": root.to_string_lossy().into_owned(),
                }),
            )
        }
        Err(error) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "error": error,
            }),
        ),
    }
}

/// Reads the folder of the backups.
///
/// The original answers the full path of the folder, because it normalises
/// the path before it remembers it.
fn read_backup_root(path: Option<&Path>) -> Option<PathBuf> {
    let path = path?;
    let bytes = std::fs::read(path).ok()?;
    let document = serde_json::from_slice::<Value>(&bytes).ok()?;
    let root = document
        .get("root")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let root = root.trim();
    if root.is_empty() {
        return None;
    }
    Some(full_path(Path::new(root)))
}

/// The full path of a folder.
///
/// The original uses `Path.GetFullPath`, which resolves the relative parts of
/// the path without requiring it to exist.
fn full_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The name of the folder of an account.
///
/// The original names the folder of an account after its number and hashes
/// every other identifier.
fn safe_user_folder_name(user_id: &str) -> String {
    let trimmed = user_id.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 20
        && trimmed.chars().all(|character| character.is_ascii_digit())
    {
        return trimmed.to_owned();
    }
    let digest = sha256(trimmed.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("user-{}", &hex[..32])
}

/// Writes the folder of the backups.
///
/// The original creates the folder of the mirrors and checks that the folder
/// may be written before it remembers the choice.
fn store_backup_root(
    path: Option<&Path>,
    selected: &Path,
    account: Option<&str>,
) -> Result<PathBuf, String> {
    let root = full_path(selected);
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    verify_writable(&root)?;
    std::fs::create_dir_all(root.join("Settings").join("History"))
        .map_err(|error| error.to_string())?;
    if let Some(account) = account {
        std::fs::create_dir_all(
            root.join("Users")
                .join(safe_user_folder_name(account))
                .join("Logbook"),
        )
        .map_err(|error| error.to_string())?;
    }

    let Some(path) = path else {
        return Ok(root);
    };
    let document = json!({
        "version": 1,
        "root": root.to_string_lossy(),
        "updatedUtc": now_utc(),
    });
    write_json_document(path, &document)?;
    Ok(root)
}

/// Checks that the folder of the backups may be written.
fn verify_writable(directory: &Path) -> Result<(), String> {
    let probe = directory.join(format!(".efbx-backup-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"efbX").map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// The digest of a value.
fn sha256(value: &[u8]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(value);
    digest.finalize().into()
}

/// The response of `POST /efbx/admin/path/exists`.
///
/// The original checks a path of the machine of the pilot before the settings
/// application stores it.
pub(crate) async fn path_exists(
    State(_state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/path/exists");
    }

    let body = match super::frontend_api::read_body(request, 64 * 1024).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "success": false,
                    "exists": false,
                    "error": "request_too_large",
                }),
            )
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "exists": false,
                    "error": "invalid_json",
                }),
            )
        }
    };

    let requested = payload
        .get("path")
        .or_else(|| payload.get("currentPath"))
        .or_else(|| payload.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let path_key = payload
        .get("pathKey")
        .or_else(|| payload.get("settingKey"))
        .or_else(|| payload.get("field"))
        .and_then(Value::as_str)
        .unwrap_or_default();

    let clean_path = requested.trim().trim_matches('"');
    if clean_path.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "exists": false,
                "error": "missing_path",
            }),
        );
    }

    let expanded_path = expand_environment_variables(clean_path);
    let key = path_key.trim().to_ascii_lowercase();
    let expects_executable = key == "launch.exepath" || key.contains("exe");
    let expects_option = key.contains("usercfg") || key.contains("opt");
    let expects_file = expects_executable || expects_option;
    let expected_extension = if expects_executable {
        ".exe"
    } else if expects_option {
        ".opt"
    } else {
        ""
    };

    let exists = if expects_file {
        expanded_path.is_file()
            && (expected_extension.is_empty()
                || expanded_path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case(expected_extension)))
    } else {
        expanded_path.is_dir()
    };

    let message = if exists {
        "Path found.".to_owned()
    } else if expects_file {
        "The selected file could not be found.".to_owned()
    } else {
        "The selected folder could not be found.".to_owned()
    };

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "exists": exists,
            "kind": if expects_file { "file" } else { "directory" },
            "expectedExtension": expected_extension,
            "path": expanded_path.to_string_lossy(),
            "message": message,
        }),
    )
}

/// The response of `POST /efbx/admin/folderpicker`.
///
/// The original opens the dialog of the file system in the window of the
/// connector and publishes the folder that the pilot chose.
pub(crate) async fn folder_picker(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/folderpicker");
    }

    let body = match super::frontend_api::read_body(request, 64 * 1024).await {
        Ok(body) => body,
        Err(_) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({
                    "success": false,
                    "error": "request_too_large",
                }),
            )
        }
    };
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(Value::Object(map)) => Value::Object(map),
        _ => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            )
        }
    };
    let options = payload
        .get("options")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| payload.clone());

    let request_id = first_string(&[
        (&payload, "requestID"),
        (&payload, "requestId"),
        (&options, "requestID"),
        (&options, "requestId"),
    ]);
    let current_path = first_string(&[
        (&options, "currentPath"),
        (&options, "path"),
        (&options, "selectedPath"),
    ]);
    let sim_key = first_string(&[
        (&options, "simKey"),
        (&options, "sim"),
        (&options, "simulator"),
    ]);
    let path_key = first_string(&[
        (&options, "pathKey"),
        (&options, "settingKey"),
        (&options, "field"),
    ]);

    let current = if current_path.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(current_path.trim()))
    };

    match state
        .local_preferences
        .path_picker()
        .pick_folder(current.as_deref(), &sim_key, &path_key)
        .await
    {
        Ok(selected) => {
            let path = selected
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            json_response(
                StatusCode::OK,
                json!({
                    "success": true,
                    "requestID": request_id,
                    "requestId": request_id,
                    "cancelled": selected.is_none(),
                    "path": path,
                    "filePath": path,
                    "folderPath": path,
                }),
            )
        }
        Err(error) => {
            // The original answers the refusal of the window with 503 and
            // every other failure of the dialog with 500.
            let status = if error == "gui_not_available" {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            json_response(
                status,
                json!({
                    "success": false,
                    "requestID": request_id,
                    "requestId": request_id,
                    "error": error,
                }),
            )
        }
    }
}

/// Reads the first of the named values of a request.
///
/// The original reads the identifier of the request from the body and the
/// options of the dialog from the options of the body.
fn first_string(sources: &[(&Value, &str)]) -> String {
    for (source, name) in sources {
        if let Some(value) = source.get(name).and_then(Value::as_str) {
            return value.to_owned();
        }
    }
    String::new()
}

/// Whether the request comes from the connector itself.
///
/// The original compares the origin of the request with the address of the
/// request, so that another origin cannot read the privacy of the pilot.
pub(crate) fn same_origin(headers: &HeaderMap, request: &Request) -> bool {
    let source = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
        .and_then(|value| value.to_str().ok());
    let Some(source) = source else {
        return false;
    };
    let Ok(source) = url::Url::parse(source) else {
        return false;
    };
    let authority = request
        .uri()
        .authority()
        .map(|authority| authority.as_str())
        .or_else(|| {
            headers
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
        });
    let Some(authority) = authority else {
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

/// Reads the value of a parameter of a query.
fn query_value(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(percent_decode(value));
        }
    }
    None
}

/// Reads a value of a query that is written in the percent encoding.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Expands the variables of the environment of a path.
fn expand_environment_variables(value: &str) -> PathBuf {
    let mut expanded = value.to_owned();
    for (name, replacement) in [
        ("%APPDATA%", app_data()),
        ("%LOCALAPPDATA%", local_app_data()),
        ("%USERPROFILE%", user_profile()),
        ("%PROGRAMFILES%", program_files()),
        ("%TEMP%", temp()),
    ] {
        if let Some(replacement) = replacement {
            expanded = expanded.replace(name, &replacement);
        }
    }
    PathBuf::from(expanded)
}

/// The folder of the roaming data of the user.
fn app_data() -> Option<String> {
    std::env::var("APPDATA")
        .ok()
        .filter(|value| !value.is_empty())
}

/// The folder of the local data of the user.
fn local_app_data() -> Option<String> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|value| !value.is_empty())
}

/// The folder of the profile of the user.
fn user_profile() -> Option<String> {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|value| !value.is_empty())
}

/// The folder of the programs of the machine.
fn program_files() -> Option<String> {
    std::env::var("ProgramFiles")
        .ok()
        .filter(|value| !value.is_empty())
}

/// The folder of the temporary files of the user.
fn temp() -> Option<String> {
    std::env::var("TEMP").ok().filter(|value| !value.is_empty())
}

/// Writes a JSON document on the disk.
///
/// The original writes the document to a temporary file next to it and moves
/// the temporary file over the document.
fn write_json_document(path: &Path, document: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = temporary_path(path);
    let bytes = serde_json::to_vec_pretty(document).map_err(|error| error.to_string())?;
    std::fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

/// The temporary file of a document.
///
/// The original appends `.tmp` to the name of the document, so that the
/// temporary file sits next to it.
fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".tmp");
    path.with_file_name(name)
}

/// The current moment in the form of the original.
fn now_utc() -> String {
    super::utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default()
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

#[cfg(test)]
mod tests {
    use super::{
        expand_environment_variables, is_loopback_request, query_value, safe_user_folder_name,
        scratchpad_payload, ScratchpadFile, ScratchpadPad,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn reads_a_parameter_of_a_query() {
        assert_eq!(
            query_value(Some("registration=G-ABCD&since=7"), "since").as_deref(),
            Some("7")
        );
        assert_eq!(
            query_value(Some("registration=G-ABCD"), "registration").as_deref(),
            Some("G-ABCD")
        );
        assert_eq!(query_value(Some("a=1"), "missing"), None);
        assert_eq!(query_value(None, "missing"), None);
    }

    #[test]
    fn publishes_the_pad_only_when_it_changed() {
        let mut pads = BTreeMap::new();
        pads.insert(
            "main".to_owned(),
            ScratchpadPad {
                image_data_url: "data:image/png;base64,AA==".to_owned(),
                width: 800,
                height: 600,
                revision: 4,
                updated_utc: "2026-12-15T10:00:00.0000000Z".to_owned(),
            },
        );
        let document = ScratchpadFile {
            version: 1,
            revision: 4,
            updated_utc: "2026-12-15T10:00:00.0000000Z".to_owned(),
            expires_utc: None,
            pads,
        };

        let changed = scratchpad_payload(&document, 3, None);
        assert_eq!(changed["changed"], json!(true));
        assert_eq!(changed["revision"], json!(4));
        assert_eq!(changed["pads"]["main"]["width"], json!(800));

        let known = scratchpad_payload(&document, 4, None);
        assert_eq!(known["changed"], json!(false));
        assert_eq!(known["pads"], json!({}));

        let excluded = scratchpad_payload(&document, 0, Some("main"));
        assert_eq!(excluded["changed"], json!(false));
    }

    #[test]
    fn expands_the_variables_of_the_environment() {
        let expanded = expand_environment_variables("%TEMP%/efbX");
        assert!(!expanded.to_string_lossy().contains("%TEMP%"));
    }

    #[test]
    fn refuses_a_request_that_did_not_come_from_the_loopback_interface() {
        assert!(!is_loopback_request(&None));
    }

    #[test]
    fn names_the_folder_of_an_account_like_the_original() {
        assert_eq!(safe_user_folder_name("12345"), "12345");
        assert_eq!(
            safe_user_folder_name("pilot@example.com"),
            safe_user_folder_name("pilot@example.com")
        );
        assert!(safe_user_folder_name("pilot@example.com").starts_with("user-"));
        assert_eq!(safe_user_folder_name("pilot@example.com").len(), 37);
        assert!(safe_user_folder_name("").starts_with("user-"));
    }
}
