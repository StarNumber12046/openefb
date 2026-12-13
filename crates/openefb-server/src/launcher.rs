//! The launcher routes of the connector.
//!
//! The original connector answers the routes that start Microsoft Flight
//! Simulator and the routes that configure the companion applications that
//! the connector starts with the simulator:
//!
//! - `POST /efbx/launcher` starts the simulator that the request names.
//! - `GET /efbx/admin/msfslauncher` reports the simulator that the settings
//!   or the automatic detection found.
//! - `GET /efbx/launchpad/scan` searches the disk for the companion
//!   applications of the pilot.
//! - `GET|POST /efbx/launchpad/config` reads and writes the configuration of
//!   the companion applications.
//!
//! The sources are the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::extract::{ConnectInfo, Extension, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::frontend_api::AppDataPaths;
use super::installed_aircraft::InstalledAircraftStore;
use super::sim_state::AccountStatus;
use super::AppState;

/// The largest body the launcher routes accept.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The marker of the user agent of the desktop WebView.
///
/// The original only lets the desktop WebView configure the Launchpad.
const DESKTOP_WEBVIEW_MARKER: &str = "efbx-webview";

/// The name of the file that holds the configuration of the Launchpad.
///
/// The original keeps the file in the folder of the account. The port keeps
/// it in the folder of the application data.
const LAUNCHPAD_SETTINGS_FILE: &str = "Launchpad.json";

/// The largest number of entries that the Launchpad accepts.
const LAUNCHPAD_ENTRY_LIMIT: usize = 50;

/// The keywords that name a companion application of the simulator.
const LAUNCHPAD_COMPANION_KEYWORDS: &[&str] = &[
    "fsuipc",
    "vpilot",
    "simlink",
    "navigraph",
    "volanta",
    "yourcontrols",
    "pilot2atc",
    "beyondatc",
    "sayintentions",
    "fsltl",
    "aig traffic",
    "elevatex",
    "elevate x",
    "spad.next",
    "axis and ohs",
    "mobiflight",
    "rex",
    "bbs_nest",
    "bluebird nest",
    "bluebird simulations",
];

/// The trigger that starts a companion application with the simulator.
const TRIGGER_SIM_START: &str = "simStart";

/// The trigger that starts a companion application with an aircraft.
const TRIGGER_AIRCRAFT_LOAD: &str = "aircraftLoad";

/// The launch information of one simulator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MsfsLaunchInfo {
    /// Whether the connector found the simulator.
    pub detected: bool,
    /// The year of the simulator.
    pub sim: String,
    /// The name of the executable of the simulator.
    pub exe_name: String,
    /// The path of the executable of the simulator.
    pub exe_path: Option<String>,
    /// The folder that the connector starts the simulator in.
    pub working_directory: Option<String>,
}

impl MsfsLaunchInfo {
    /// The launch information that the original uses before it reads the
    /// settings of the account.
    fn default_for(sim: &str, exe_name: &str) -> Self {
        Self {
            detected: false,
            sim: sim.to_owned(),
            exe_name: exe_name.to_owned(),
            exe_path: None,
            working_directory: None,
        }
    }
}

/// The paths of the simulator executables that the port found.
#[derive(Debug, Default, Clone)]
struct MsfsExePaths {
    msfs2020: Option<String>,
    msfs2024: Option<String>,
}

/// The Launchpad of the connector.
///
/// The original starts the companion applications of the pilot when the
/// simulator opens its session and when an aircraft loads. The port keeps
/// the configuration in `Launchpad.json` next to the settings of the account.
pub(crate) struct Launchpad {
    /// The folder of the application data.
    app_data: AppDataPaths,
    /// The entitlement of the account.
    account_status: Arc<RwLock<AccountStatus>>,
    /// The aircraft that the simulator has installed.
    installed_aircraft: Arc<InstalledAircraftStore>,
    /// The applications that already ran for the loaded aircraft.
    launched_for_aircraft: Mutex<Vec<String>>,
}

impl Launchpad {
    /// Builds the Launchpad of the connector.
    pub(crate) fn new(
        app_data: AppDataPaths,
        account_status: Arc<RwLock<AccountStatus>>,
        installed_aircraft: Arc<InstalledAircraftStore>,
    ) -> Self {
        Self {
            app_data,
            account_status,
            installed_aircraft,
            launched_for_aircraft: Mutex::new(Vec::new()),
        }
    }

    /// Starts the companion applications of the `simStart` trigger.
    ///
    /// The original starts them once per SimConnect session.
    pub(crate) fn simulator_started(&self) {
        self.launch(TRIGGER_SIM_START, "", "");
    }

    /// Starts the companion applications of the `aircraftLoad` trigger.
    ///
    /// The original resolves the folder of the loaded aircraft and starts the
    /// applications that serve it. The port resolves the folder from the
    /// cache of the installed aircraft.
    pub(crate) fn aircraft_loaded(&self, title: &str) {
        let installed = self.installed_aircraft.snapshot();
        let identity = super::aircraft_context::resolve_identity(title, None, &installed);
        let folder = identity.folder.unwrap_or_default();
        if folder.trim().is_empty() {
            return;
        }
        if let Ok(mut launched) = self.launched_for_aircraft.lock() {
            launched.clear();
        }
        self.launch(TRIGGER_AIRCRAFT_LOAD, "", &folder);
    }

    /// Starts the companion applications that the configuration names.
    fn launch(&self, trigger: &str, package_path: &str, aircraft_folder: &str) {
        let status = self
            .account_status
            .read()
            .map(|status| *status)
            .unwrap_or_default();
        if !status.is_premium {
            tracing::info!("[Launchpad] skipped because the Premium Apps entitlement is inactive");
            return;
        }
        let Some(root) = self.app_data.root() else {
            return;
        };
        let configured = load_configured_executables(&root.join(LAUNCHPAD_SETTINGS_FILE));
        if configured.is_empty() {
            tracing::info!("[Launchpad] no executables are configured");
            return;
        }

        let active_sim = active_sim_key();
        for executable in configured {
            if !executable.enabled || executable.trigger != trigger {
                continue;
            }
            if trigger == TRIGGER_SIM_START {
                if active_sim.is_empty() || executable.sim.is_empty() {
                    continue;
                }
                if executable.sim != "both" && !executable.sim.eq_ignore_ascii_case(active_sim) {
                    continue;
                }
            }
            if trigger == TRIGGER_AIRCRAFT_LOAD {
                let folder_matches = executable
                    .aircraft_folders
                    .iter()
                    .any(|folder| folder.eq_ignore_ascii_case(aircraft_folder));
                let package_matches = executable.aircraft_folders.is_empty()
                    && executable.aircraft_package_paths.iter().any(|path| {
                        path.eq_ignore_ascii_case(package_path.trim_end_matches(['\\', '/']))
                            || path.eq_ignore_ascii_case(package_path.trim_end_matches(['\\', '/']))
                    });
                if !folder_matches && !package_matches {
                    continue;
                }
                if !self.mark_launched(&executable.path) {
                    continue;
                }
            }
            if executable_already_running(&executable.path) {
                tracing::info!("[Launchpad] already running: {}", executable.name);
                continue;
            }

            let mut command = Command::new(&executable.path);
            for argument in split_arguments(&executable.arguments) {
                command.arg(argument);
            }
            if let Some(directory) = Path::new(&executable.path).parent() {
                command.current_dir(directory);
            }
            match command.spawn() {
                Ok(_) => tracing::info!("[Launchpad] started: {}", executable.name),
                Err(error) => {
                    tracing::warn!("[Launchpad] failed to start {}: {error}", executable.name)
                }
            }
        }
    }

    /// Records that an application ran for the loaded aircraft.
    ///
    /// The original starts every application of the `aircraftLoad` trigger
    /// only once per loaded aircraft.
    fn mark_launched(&self, path: &str) -> bool {
        let Ok(mut launched) = self.launched_for_aircraft.lock() else {
            return true;
        };
        if launched
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(path))
        {
            return false;
        }
        launched.push(path.to_owned());
        true
    }
}

/// The response of `POST /efbx/launcher`.
pub(crate) async fn launch(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/launcher");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return launcher_exception("the body of the request could not be read"),
    };

    let requested = normalise_sim(&requested_sim(&body));
    if requested != "2020" && requested != "2024" {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_sim",
                "message": "POST parameter must be either 2020 or 2024."
            }),
            "application/json; charset=utf-8",
        );
    }

    let sim_key = if requested == "2024" {
        "MSFS2024"
    } else {
        "MSFS"
    };
    let default_exe_name = if requested == "2024" {
        "FlightSimulator2024.exe"
    } else {
        "FlightSimulator.exe"
    };

    let settings = load_launch_info(state.app_data.settings_path().as_deref());
    let settings_launch = settings.as_ref().and_then(|settings| settings.get(sim_key));
    let settings_exe_path = settings_launch
        .and_then(|launch| launch.exe_path.as_deref())
        .map(str::trim)
        .filter(|path| !path.is_empty());
    let settings_working_directory = settings_launch
        .and_then(|launch| launch.working_directory.as_deref())
        .map(str::trim)
        .filter(|path| !path.is_empty());
    let settings_exe_name = settings_launch
        .and_then(|launch| Some(launch.exe_name.as_str()))
        .map(str::trim)
        .filter(|name| !name.is_empty());

    let using_settings_path = settings_exe_path.is_some();
    let launch_source = if using_settings_path {
        "settings"
    } else {
        "auto"
    };

    let exe_path = match settings_exe_path {
        Some(path) => Some(path.to_owned()),
        None => detect_msfs_exe_paths_async()
            .await
            .path_for(&requested)
            .map(|path| path.trim().to_owned())
            .filter(|path| !path.is_empty()),
    };

    let exe_name = settings_exe_name
        .map(str::to_owned)
        .unwrap_or_else(|| default_exe_name.to_owned());

    let working_directory = match exe_path.as_deref() {
        Some(path) => Path::new(path)
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default(),
        None => settings_working_directory
            .map(str::to_owned)
            .unwrap_or_default(),
    };

    let Some(exe_path) = exe_path else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({
                "success": false,
                "error": "sim_exe_not_detected",
                "sim": requested,
                "simKey": sim_key,
                "exeName": exe_name,
                "exePath": Value::Null,
                "source": launch_source,
                "settingsPathFound": using_settings_path
            }),
            "application/json; charset=utf-8",
        );
    };

    if !Path::new(&exe_path).is_file() {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({
                "success": false,
                "error": "sim_exe_not_detected",
                "sim": requested,
                "simKey": sim_key,
                "exeName": exe_name,
                "exePath": exe_path,
                "source": launch_source,
                "settingsPathFound": using_settings_path
            }),
            "application/json; charset=utf-8",
        );
    }

    let mut command = Command::new(&exe_path);
    if !working_directory.is_empty() {
        command.current_dir(&working_directory);
    }
    if let Err(error) = command.spawn() {
        return launcher_exception(&error.to_string());
    }

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "launched": true,
            "sim": requested,
            "simKey": sim_key,
            "exeName": exe_name,
            "exePath": exe_path,
            "workingDirectory": working_directory,
            "source": launch_source
        }),
        "application/json; charset=utf-8",
    )
}

/// The response of `GET /efbx/admin/msfslauncher`.
pub(crate) async fn msfs_launcher(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/msfslauncher");
    }

    let settings = load_launch_info(state.app_data.settings_path().as_deref());
    // The original searches the disk for the executables of the simulators
    // before it answers the route. The port only searches the disk when the
    // settings do not name the executable of a simulator, because the search
    // of the folders of Steam takes seconds.
    let needs_detection = settings
        .as_ref()
        .map(|settings| {
            settings
                .values()
                .any(|info| settings_exe_path(info).is_none())
        })
        .unwrap_or(true);
    let detected = if needs_detection {
        detect_msfs_exe_paths_async().await
    } else {
        MsfsExePaths::default()
    };

    let payload = json!({
        "success": true,
        "source": if settings.is_some() { "settings_json" } else { "auto_detection_fallback" },
        "msfs2020": sim_payload(
            settings.as_ref().and_then(|settings| settings.get("MSFS")),
            "2020",
            "FlightSimulator.exe",
            detected.msfs2020.as_deref(),
        ),
        "msfs2024": sim_payload(
            settings.as_ref().and_then(|settings| settings.get("MSFS2024")),
            "2024",
            "FlightSimulator2024.exe",
            detected.msfs2024.as_deref(),
        ),
    });

    let mut response = json_response(StatusCode::OK, payload, "application/json; charset=utf-8");
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// The response of `GET /efbx/launchpad/scan`.
pub(crate) async fn launchpad_scan(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/launchpad/scan");
    }
    if let Some(response) = desktop_webview_only(&headers, connect_info.as_ref()) {
        return response;
    }
    if let Some(response) = require_premium(&state) {
        return response;
    }

    let executables = tokio::task::spawn_blocking(scan_for_launchpad_executables)
        .await
        .unwrap_or_default();
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "count": executables.len(),
            "executables": executables
        }),
        "application/json",
    )
}

/// The response of `GET /efbx/launchpad/config`.
pub(crate) async fn launchpad_config_get(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/launchpad/config");
    }
    if let Some(response) = desktop_webview_only(&headers, connect_info.as_ref()) {
        return response;
    }
    if let Some(response) = require_premium(&state) {
        return response;
    }

    let executables = configured_executables(&state);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "count": executables.len(),
            "executables": executables
        }),
        "application/json",
    )
}

/// The response of `POST /efbx/launchpad/config`.
pub(crate) async fn launchpad_config_post(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/launchpad/config");
    }
    if let Some(response) = desktop_webview_only(&headers, connect_info.as_ref()) {
        return response;
    }
    if let Some(response) = require_premium(&state) {
        return response;
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return invalid_json(),
    };
    let Ok(document) = serde_json::from_slice::<Value>(&body) else {
        return invalid_json();
    };

    let entries = document
        .as_object()
        .and_then(|document| document.get("executables"))
        .and_then(Value::as_array)
        .cloned();

    let Some(entries) = entries else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "The executable list is missing." }),
            "application/json",
        );
    };

    if let Err(error) = save_launchpad_executables(&state, &entries) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": error }),
            "application/json",
        );
    }

    let executables = configured_executables(&state);
    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "count": executables.len(),
            "executables": executables
        }),
        "application/json",
    )
}

/// The answer of the original connector when the body of the Launchpad is
/// not a JSON document.
fn invalid_json() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({ "success": false, "error": "invalid_json" }),
        "application/json",
    )
}

/// The answer of the original connector when the Launchpad is not the desktop
/// WebView.
fn desktop_webview_only(
    headers: &HeaderMap,
    connect_info: Option<&Extension<ConnectInfo<SocketAddr>>>,
) -> Option<Response> {
    let loopback = connect_info
        .map(|Extension(ConnectInfo(address))| address.ip().is_loopback())
        .unwrap_or(false);
    let agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if loopback && agent.to_ascii_lowercase().contains(DESKTOP_WEBVIEW_MARKER) {
        return None;
    }
    Some(json_response(
        StatusCode::FORBIDDEN,
        json!({ "success": false, "error": "desktop_webview_only" }),
        "application/json",
    ))
}

/// The answer of the original connector when the account has no Premium Apps
/// subscription.
fn require_premium(state: &AppState) -> Option<Response> {
    if state.account_status().is_premium {
        return None;
    }
    Some(json_response(
        StatusCode::FORBIDDEN,
        json!({
            "success": false,
            "error": "premium_apps_required",
            "detail": "Launchpad requires an active Premium Apps subscription."
        }),
        "application/json",
    ))
}

/// The launch information of the simulators, as the settings file stores it.
///
/// The original returns nothing when the settings file does not carry the
/// directories of the simulators.
fn load_launch_info(path: Option<&Path>) -> Option<BTreeMap<String, MsfsLaunchInfo>> {
    let path = path?;
    let bytes = std::fs::read(path).ok()?;
    let document: Value = serde_json::from_slice(&bytes).ok()?;
    let root = document.get("root")?.as_object()?;
    let user_id = root.get("loggedInUserID")?.as_str()?.trim();
    if user_id.is_empty() {
        return None;
    }
    // The original looks the account up in the document itself.
    let user = document.get(user_id)?.as_object()?;
    let index = user.get("index")?.as_object()?;
    let directories = index.get("msfsDirectories")?.as_object()?;
    let simulators = match directories.get("sims") {
        Some(Value::Object(simulators)) => simulators,
        _ => directories,
    };

    let mut result = BTreeMap::new();
    result.insert(
        "MSFS".to_owned(),
        MsfsLaunchInfo::default_for("2020", "FlightSimulator.exe"),
    );
    result.insert(
        "MSFS2024".to_owned(),
        MsfsLaunchInfo::default_for("2024", "FlightSimulator2024.exe"),
    );
    for (key, sim, exe_name) in [
        ("MSFS", "2020", "FlightSimulator.exe"),
        ("MSFS2024", "2024", "FlightSimulator2024.exe"),
    ] {
        let Some(entry) = simulators.get(key).and_then(Value::as_object) else {
            continue;
        };
        result.insert(key.to_owned(), launch_info_of(entry, sim, exe_name));
    }
    Some(result)
}

/// The launch information that the settings of one simulator carry.
fn launch_info_of(entry: &Map<String, Value>, sim: &str, exe_name: &str) -> MsfsLaunchInfo {
    let mut info = MsfsLaunchInfo::default_for(sim, exe_name);
    let Some(launch) = entry.get("launch").and_then(Value::as_object) else {
        return info;
    };
    if let Some(value) = launch.get("sim").and_then(Value::as_str) {
        info.sim = value.to_owned();
    }
    if let Some(value) = launch.get("exeName").and_then(Value::as_str) {
        info.exe_name = value.to_owned();
    }
    info.exe_path = extract_settings_path(launch.get("exePath"));
    info.working_directory = extract_settings_path(launch.get("workingDirectory"));
    info.detected = match launch.get("detected") {
        Some(Value::Bool(value)) => *value,
        _ => info
            .exe_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty()),
    };
    info
}

/// The path that the settings of the account store.
///
/// The original accepts a text and an object with the fields `path`, `value`
/// or `fullPath`.
fn extract_settings_path(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Object(map) => ["path", "value", "fullPath"].iter().find_map(|name| {
            let text = map.get(*name).and_then(Value::as_str)?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }),
        _ => None,
    }
}

/// The path of the executable that the settings of a simulator carry.
fn settings_exe_path(info: &MsfsLaunchInfo) -> Option<&str> {
    info.exe_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

/// The payload of one simulator of `GET /efbx/admin/msfslauncher`.
fn sim_payload(
    settings: Option<&MsfsLaunchInfo>,
    default_sim: &str,
    default_exe_name: &str,
    detected: Option<&str>,
) -> Value {
    let settings_exe_path = settings.and_then(settings_exe_path);
    let settings_working_directory = settings
        .and_then(|launch| launch.working_directory.as_deref())
        .map(str::trim)
        .filter(|path| !path.is_empty());

    let exe_path = match settings_exe_path {
        Some(path) => Some(path.to_owned()),
        None => detected
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_owned),
    };
    let working_directory = match settings_working_directory {
        Some(directory) => Some(directory.to_owned()),
        None => exe_path
            .as_deref()
            .and_then(|path| Path::new(path).parent())
            .map(|parent| parent.to_string_lossy().into_owned()),
    };
    let exe_name = settings
        .and_then(|launch| Some(launch.exe_name.as_str()))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(default_exe_name)
        .to_owned();
    let sim = settings
        .and_then(|launch| Some(launch.sim.as_str()))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default_sim)
        .to_owned();
    let source = if settings_exe_path.is_some() {
        "settings"
    } else if detected.is_some_and(|path| !path.trim().is_empty()) {
        "auto"
    } else {
        "none"
    };

    json!({
        "exeName": exe_name,
        "exePath": exe_path,
        "workingDirectory": working_directory,
        "detected": exe_path.is_some(),
        "source": source,
        "sim": sim
    })
}

/// The answer of the original connector when the launcher failed.
fn launcher_exception(detail: &str) -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "success": false,
            "error": "launcher_exception",
            "detail": detail
        }),
        "application/json; charset=utf-8",
    )
}

/// The simulator that the request names.
///
/// The original reads the field `sim` of a JSON body and falls back to the
/// field `version`, to a form encoded body and to the body itself.
fn requested_sim(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    if let Ok(Value::Object(document)) = serde_json::from_slice::<Value>(body) {
        let value = document
            .get("sim")
            .map(|value| super::json_text(Some(value)))
            .or_else(|| {
                document
                    .get("version")
                    .map(|value| super::json_text(Some(value)))
            });
        if let Some(value) = value {
            if !value.trim().is_empty() {
                return value;
            }
        }
    }
    if text.contains('=') {
        for pair in text.split('&').filter(|pair| !pair.is_empty()) {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let key = super::percent_decode(key).trim().to_ascii_lowercase();
            let value = super::percent_decode(value);
            let value = value.trim();
            if key == "sim" || key == "version" {
                return value.to_owned();
            }
        }
    }
    text.trim().trim_matches('"').to_owned()
}

/// The year of the simulator that the request names.
///
/// The original lowers the name and removes `msfs`, `flight simulator` and
/// the spaces.
fn normalise_sim(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .replace("msfs", "")
        .replace("flight simulator", "")
        .replace(' ', "")
}

/// Searches the disk for the executables of the simulators.
///
/// The search walks the folders of Steam, which takes seconds. The port
/// runs it in a blocking task, so that the server keeps answering while
/// the search runs.
async fn detect_msfs_exe_paths_async() -> MsfsExePaths {
    tokio::task::spawn_blocking(detect_msfs_exe_paths)
        .await
        .unwrap_or_default()
}

/// The paths of the simulator executables that the port found.
///
/// The original searches the disk for the executable every time that it
/// answers a route. The port keeps the result for a short time, because the
/// search of the folders of Steam takes seconds.
fn detect_msfs_exe_paths() -> MsfsExePaths {
    static CACHE: OnceLock<Mutex<Option<(Instant, MsfsExePaths)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));

    if let Ok(cache) = cache.lock() {
        if let Some((at, paths)) = cache.as_ref() {
            if at.elapsed() < DETECTION_CACHE_LIFETIME {
                return paths.clone();
            }
        }
    }

    let paths = search_msfs_exe_paths();
    if let Ok(mut cache) = cache.lock() {
        *cache = Some((Instant::now(), paths.clone()));
    }
    paths
}

/// The time that the port keeps the result of the detection.
const DETECTION_CACHE_LIFETIME: Duration = Duration::from_secs(60);

/// Searches the disk for the executables of the simulators.
fn search_msfs_exe_paths() -> MsfsExePaths {
    let mut paths = MsfsExePaths::default();

    for root in fixed_drive_roots() {
        let xbox_games = root.join("XboxGames");
        if !xbox_games.is_dir() {
            continue;
        }
        for (folder, exe_name) in [
            ("MicrosoftFlightSimulator\\Content", "FlightSimulator.exe"),
            ("Microsoft Flight Simulator\\Content", "FlightSimulator.exe"),
            (
                "MicrosoftFlightSimulator2024\\Content",
                "FlightSimulator2024.exe",
            ),
            (
                "Microsoft Flight Simulator 2024\\Content",
                "FlightSimulator2024.exe",
            ),
            ("Limitless\\Content", "FlightSimulator2024.exe"),
        ] {
            let candidate = join_relative(&xbox_games, folder).join(exe_name);
            if !candidate.is_file() {
                continue;
            }
            if exe_name == "FlightSimulator.exe" {
                paths.msfs2020 = Some(candidate.to_string_lossy().into_owned());
            } else {
                paths.msfs2024 = Some(candidate.to_string_lossy().into_owned());
            }
        }
        // The original searches the whole folder of the games of the Xbox
        // when the known folders do not carry the simulator.
        let found = safe_find_files(
            &xbox_games,
            &["FlightSimulator.exe", "FlightSimulator2024.exe"],
        );
        if paths.msfs2020.is_none() {
            paths.msfs2020 = found
                .get("FlightSimulator.exe")
                .map(|path| path.to_string_lossy().into_owned());
        }
        if paths.msfs2024.is_none() {
            paths.msfs2024 = found
                .get("FlightSimulator2024.exe")
                .map(|path| path.to_string_lossy().into_owned());
        }
    }

    let common_folders = steam_common_folders();
    for common in &common_folders {
        for (steam_app_id, exe_name) in [
            ("1250410", "FlightSimulator.exe"),
            ("2537590", "FlightSimulator2024.exe"),
        ] {
            let Some(install) = steam_install_folder(common, steam_app_id) else {
                continue;
            };
            let candidate = common.join(install).join(exe_name);
            if !candidate.is_file() {
                continue;
            }
            if exe_name == "FlightSimulator.exe" {
                paths.msfs2020 = Some(candidate.to_string_lossy().into_owned());
            } else {
                paths.msfs2024 = Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    for common in &common_folders {
        for (folder, exe_name) in [
            ("MicrosoftFlightSimulator", "FlightSimulator.exe"),
            ("Microsoft Flight Simulator", "FlightSimulator.exe"),
            ("MSFS", "FlightSimulator.exe"),
            ("MSFS2024", "FlightSimulator2024.exe"),
            ("MicrosoftFlightSimulator2024", "FlightSimulator2024.exe"),
            ("Microsoft Flight Simulator 2024", "FlightSimulator2024.exe"),
            ("Limitless", "FlightSimulator2024.exe"),
        ] {
            if exe_name == "FlightSimulator.exe" && paths.msfs2020.is_some() {
                continue;
            }
            if exe_name == "FlightSimulator2024.exe" && paths.msfs2024.is_some() {
                continue;
            }
            let candidate = common.join(folder).join(exe_name);
            if !candidate.is_file() {
                continue;
            }
            if exe_name == "FlightSimulator.exe" {
                paths.msfs2020 = Some(candidate.to_string_lossy().into_owned());
            } else {
                paths.msfs2024 = Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    for common in &common_folders {
        if paths.msfs2020.is_some() && paths.msfs2024.is_some() {
            break;
        }
        let found = safe_find_files(common, &["FlightSimulator.exe", "FlightSimulator2024.exe"]);
        if paths.msfs2020.is_none() {
            paths.msfs2020 = found
                .get("FlightSimulator.exe")
                .map(|path| path.to_string_lossy().into_owned());
        }
        if paths.msfs2024.is_none() {
            paths.msfs2024 = found
                .get("FlightSimulator2024.exe")
                .map(|path| path.to_string_lossy().into_owned());
        }
    }

    paths
}

impl MsfsExePaths {
    /// The path of the executable of the simulator of a year.
    fn path_for(&self, sim: &str) -> Option<&str> {
        match sim {
            "2024" => self.msfs2024.as_deref(),
            _ => self.msfs2020.as_deref(),
        }
    }
}

/// The roots of the fixed drives of the machine.
///
/// The original searches the fixed drives of the machine, because the
/// simulator may live on any of them.
#[cfg(windows)]
fn fixed_drive_roots() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;

    let mut roots = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(wide.as_ptr())) };
        if kind == DRIVE_FIXED {
            roots.push(PathBuf::from(root));
        }
    }
    roots
}

/// The roots of the fixed drives of the machine.
#[cfg(not(windows))]
fn fixed_drive_roots() -> Vec<PathBuf> {
    Vec::new()
}

/// The folders that hold the common applications of Steam.
fn steam_common_folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = Vec::new();

    let add_root = |root: PathBuf, folders: &mut Vec<PathBuf>| {
        if !root.is_dir() {
            return;
        }
        add_steam_library_root(&root, folders);
        for library in read_steam_library_roots(&root.join("steamapps").join("libraryfolders.vdf"))
        {
            add_steam_library_root(Path::new(&library), folders);
        }
    };

    if let Ok(program_files) = std::env::var("ProgramFiles(x86)") {
        add_root(Path::new(&program_files).join("Steam"), &mut folders);
    }
    if let Ok(program_files) = std::env::var("ProgramFiles") {
        add_root(Path::new(&program_files).join("Steam"), &mut folders);
    }
    for root in fixed_drive_roots() {
        for relative in [
            "Steam",
            "SteamLibrary",
            "Games/Steam",
            "Games/SteamLibrary",
            "Program Files (x86)/Steam",
            "Program Files/Steam",
        ] {
            add_root(root.join(relative), &mut folders);
        }
        add_steam_library_root(&root, &mut folders);
    }

    folders
}

/// The common folder of a library of Steam.
fn add_steam_library_root(library_root: &Path, folders: &mut Vec<PathBuf>) {
    let common = library_root.join("steamapps").join("common");
    if !common.is_dir() {
        return;
    }
    let common = common.to_string_lossy().to_ascii_lowercase();
    if folders
        .iter()
        .any(|folder| folder.to_string_lossy().to_ascii_lowercase() == common)
    {
        return;
    }
    folders.push(PathBuf::from(common));
}

/// The libraries that the file `libraryfolders.vdf` names.
fn read_steam_library_roots(vdf: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(vdf) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    let mut rest = text.as_str();
    while let Some(position) = rest.to_ascii_lowercase().find("\"path\"") {
        rest = &rest[position + "\"path\"".len()..];
        let Some(open) = rest.find('"') else {
            break;
        };
        rest = &rest[open + 1..];
        let Some(close) = rest.find('"') else {
            break;
        };
        let value = unescape_steam_path(&rest[..close]);
        rest = &rest[close + 1..];
        if !value.is_empty() {
            roots.push(value);
        }
    }
    roots
}

/// The folder that the manifest of an application of Steam names.
fn steam_install_folder(common: &Path, steam_app_id: &str) -> Option<String> {
    let steam_apps = common.parent()?;
    let manifest = steam_apps.join(format!("appmanifest_{steam_app_id}.acf"));
    let text = std::fs::read_to_string(&manifest).ok()?;
    let lowered = text.to_ascii_lowercase();
    let position = lowered.find("\"installdir\"")? + "\"installdir\"".len();
    let rest = &text[position..];
    let open = rest.find('"')? + 1;
    let close = rest[open..].find('"')? + open;
    let value = unescape_steam_path(&rest[open..close]);
    (!value.is_empty()).then_some(value)
}

/// The escapes of a path of the file of Steam.
fn unescape_steam_path(value: &str) -> String {
    value
        .replace("\\\\", "\\")
        .replace("\\/", "/")
        .trim()
        .to_owned()
}

/// Searches a folder and its subfolders for the files of a list.
///
/// The original searches the folder for the name of one executable. The port
/// searches for the names of both simulators in one pass, because the walk
/// of the folders of Steam takes seconds.
fn safe_find_files(root: &Path, file_names: &[&str]) -> BTreeMap<String, PathBuf> {
    fn walk(root: &Path, file_names: &[&str], depth: usize, found: &mut BTreeMap<String, PathBuf>) {
        const MAX_DEPTH: usize = 16;
        if depth > MAX_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        let mut directories = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            for file_name in file_names {
                if name.eq_ignore_ascii_case(file_name) {
                    found
                        .entry((*file_name).to_owned())
                        .or_insert_with(|| path.clone());
                }
            }
        }
        for directory in directories {
            walk(&directory, file_names, depth + 1, found);
        }
    }

    let mut found = BTreeMap::new();
    walk(root, file_names, 0, &mut found);
    found
}

/// Joins a relative path that may carry the separators of Windows.
fn join_relative(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative.split(['\\', '/']).filter(|part| !part.is_empty()) {
        path.push(part);
    }
    path
}

/// A companion application of the simulator.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchpadExecutable {
    /// The arguments that the application receives.
    pub arguments: String,
    /// The event that starts the application.
    pub trigger: String,
    /// The first package of the aircraft that the application serves.
    pub aircraft_package_path: String,
    /// The packages of the aircraft that the application serves.
    pub aircraft_package_paths: Vec<String>,
    /// The first folder of the aircraft that the application serves.
    pub aircraft_folder: String,
    /// The folders of the aircraft that the application serves.
    pub aircraft_folders: Vec<String>,
    /// The simulator that the application serves.
    pub sim: String,
    /// Whether the application starts.
    pub enabled: bool,
    /// The name of the application.
    pub name: String,
    /// The path of the application.
    pub path: String,
    /// The origin of the entry.
    pub source: String,
}

/// The entries of the configuration of the Launchpad.
#[derive(Debug, Clone)]
struct LaunchpadEntry {
    name: String,
    path: String,
    arguments: String,
    trigger: String,
    aircraft_package_paths: Vec<String>,
    aircraft_folders: Vec<String>,
    enabled: bool,
    sim: String,
    source: String,
}

impl LaunchpadEntry {
    /// The entry that the answer of the routes reports.
    fn to_executable(&self) -> LaunchpadExecutable {
        LaunchpadExecutable {
            arguments: self.arguments.clone(),
            trigger: self.trigger.clone(),
            aircraft_package_path: self
                .aircraft_package_paths
                .first()
                .cloned()
                .unwrap_or_default(),
            aircraft_package_paths: self.aircraft_package_paths.clone(),
            aircraft_folder: self.aircraft_folders.first().cloned().unwrap_or_default(),
            aircraft_folders: self.aircraft_folders.clone(),
            sim: self.sim.clone(),
            enabled: self.enabled,
            name: self.name.clone(),
            path: self.path.clone(),
            source: self.source.clone(),
        }
    }
}

/// Reads the configuration of the Launchpad of the account.
fn configured_executables(state: &AppState) -> Vec<Value> {
    let Some(root) = state.app_data.root() else {
        return Vec::new();
    };
    load_configured_executables(&root.join(LAUNCHPAD_SETTINGS_FILE))
        .iter()
        .map(LaunchpadEntry::to_executable)
        .map(|executable| serde_json::to_value(executable).unwrap_or(Value::Null))
        .collect()
}

/// Reads the configuration of the Launchpad from a file.
fn load_configured_executables(path: &Path) -> Vec<LaunchpadEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(document) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(entries) = document
        .as_object()
        .and_then(|document| document.get("executables"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };

    let mut result: Vec<LaunchpadEntry> = Vec::new();
    for value in entries {
        let mut entry = parse_launchpad_entry(value);
        entry.path = clean_executable_path(&entry.path);
        if entry.path.is_empty()
            || !entry.path.to_ascii_lowercase().ends_with(".exe")
            || is_efbx_or_simulator_executable(&entry.path)
        {
            continue;
        }
        if entry.name.trim().is_empty() {
            entry.name = file_stem(&entry.path);
        } else {
            entry.name = entry.name.trim().to_owned();
        }
        if result
            .iter()
            .any(|existing| existing.path.eq_ignore_ascii_case(&entry.path))
        {
            continue;
        }
        result.push(entry);
    }
    result
}

/// Reads one entry of the configuration of the Launchpad.
fn parse_launchpad_entry(value: &Value) -> LaunchpadEntry {
    let object = value.as_object();
    let path = match object {
        Some(object) => super::json_text(object.get("path")),
        None => super::json_text(Some(value)),
    };
    let field = |name: &str| -> String {
        object
            .and_then(|object| object.get(name))
            .map(|value| super::json_text(Some(value)))
            .unwrap_or_default()
    };
    let enabled = match object.and_then(|object| object.get("enabled")) {
        Some(Value::Bool(value)) => *value,
        Some(Value::Null) | None => true,
        Some(other) => !matches!(other, Value::String(text) if text.eq_ignore_ascii_case("false")),
    };
    let trigger = match object.and_then(|object| object.get("trigger")) {
        Some(Value::String(value)) => value.clone(),
        _ => TRIGGER_SIM_START.to_owned(),
    };
    let source = match object.and_then(|object| object.get("source")) {
        Some(Value::String(value)) if value.eq_ignore_ascii_case("auto") => "auto".to_owned(),
        _ => "manual".to_owned(),
    };

    LaunchpadEntry {
        name: field("name"),
        path,
        arguments: field("arguments"),
        trigger,
        aircraft_package_paths: read_aircraft_paths(value),
        aircraft_folders: read_aircraft_folders(value),
        enabled,
        sim: field("sim").trim().to_owned(),
        source,
    }
}

/// The packages of the aircraft that an entry names.
fn read_aircraft_paths(value: &Value) -> Vec<String> {
    let object = value.as_object();
    let raw: Vec<String> = match object.and_then(|object| object.get("aircraftPackagePaths")) {
        Some(Value::Array(paths)) => paths
            .iter()
            .map(|path| super::json_text(Some(path)))
            .collect(),
        _ => vec![object
            .and_then(|object| object.get("aircraftPackagePath"))
            .map(|path| super::json_text(Some(path)))
            .unwrap_or_default()],
    };
    let mut result: Vec<String> = Vec::new();
    for path in raw {
        let path = path.trim().trim_end_matches(['\\', '/']).to_owned();
        if path.is_empty() {
            continue;
        }
        if result
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&path))
        {
            continue;
        }
        result.push(path);
    }
    result
}

/// The folders of the aircraft that an entry names.
fn read_aircraft_folders(value: &Value) -> Vec<String> {
    let object = value.as_object();
    let raw: Vec<String> = match object.and_then(|object| object.get("aircraftFolders")) {
        Some(Value::Array(folders)) => folders
            .iter()
            .map(|folder| super::json_text(Some(folder)))
            .collect(),
        _ => vec![object
            .and_then(|object| object.get("aircraftFolder"))
            .map(|folder| super::json_text(Some(folder)))
            .unwrap_or_default()],
    };
    let mut result: Vec<String> = Vec::new();
    for folder in raw {
        let folder = folder.trim().to_lowercase();
        if folder.is_empty() {
            continue;
        }
        if result.iter().any(|existing| existing == &folder) {
            continue;
        }
        result.push(folder);
    }
    result
}

/// Validates and stores the configuration of the Launchpad.
fn save_launchpad_executables(state: &AppState, entries: &[Value]) -> Result<(), String> {
    if entries.len() > LAUNCHPAD_ENTRY_LIMIT {
        return Err("Launchpad supports a maximum of 50 executables.".to_owned());
    }

    let mut clean: Vec<LaunchpadEntry> = Vec::new();
    for value in entries {
        let mut entry = parse_launchpad_entry(value);
        entry.path = clean_executable_path(&entry.path);
        if entry.path.is_empty()
            || !Path::new(&entry.path).is_absolute()
            || !entry.path.to_ascii_lowercase().ends_with(".exe")
            || is_efbx_or_simulator_executable(&entry.path)
        {
            return Err(
                "Every Launchpad entry must be a full .exe path and cannot point to efbX or the simulator."
                    .to_owned(),
            );
        }
        if entry.trigger != TRIGGER_SIM_START && entry.trigger != TRIGGER_AIRCRAFT_LOAD {
            return Err("Choose simStart or aircraftLoad as the Launchpad trigger.".to_owned());
        }
        if entry
            .aircraft_package_paths
            .iter()
            .any(|path| !Path::new(path).is_absolute())
        {
            return Err("Select an installed aircraft for the aircraft-load trigger.".to_owned());
        }
        if entry.aircraft_folders.iter().any(|folder| {
            folder.len() > 256
                || folder == "."
                || folder == ".."
                || folder.contains('/')
                || folder.contains('\\')
        }) {
            return Err(
                "Select a valid installed aircraft for the aircraft-load trigger.".to_owned(),
            );
        }
        if !entry.sim.is_empty()
            && entry.sim != "MSFS2020"
            && entry.sim != "MSFS2024"
            && entry.sim != "both"
        {
            return Err(
                "Select MSFS 2020, MSFS 2024, both sims, or leave the simulator unselected."
                    .to_owned(),
            );
        }
        if entry.name.trim().is_empty() {
            entry.name = file_stem(&entry.path);
        } else {
            entry.name = entry.name.trim().to_owned();
        }
        if clean
            .iter()
            .any(|existing| existing.path.eq_ignore_ascii_case(&entry.path))
        {
            continue;
        }
        clean.push(entry);
    }

    let Some(root) = state.app_data.root() else {
        return Err("The application data folder is not available.".to_owned());
    };
    let path = root.join(LAUNCHPAD_SETTINGS_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Unable to create the Launchpad folder: {error}"))?;
    }
    let document = json!({
        "executables": clean.iter().map(LaunchpadEntry::to_executable).collect::<Vec<_>>(),
        "updatedUtc": super::utc::format_utc(Some(SystemTime::now())).unwrap_or_default(),
    });
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("Unable to serialise the Launchpad configuration: {error}"))?;
    super::settings_file::write_document_atomically(&path, &bytes)
        .map_err(|error| format!("Unable to store the Launchpad configuration: {error}"))
}

/// Searches the machine for the companion applications of the simulator.
fn scan_for_launchpad_executables() -> Vec<Value> {
    let mut found: Vec<LaunchpadExecutable> = Vec::new();

    let mut add = |path: &str, text: Option<&str>| {
        let clean = clean_executable_path(path);
        if clean.is_empty()
            || !clean.to_ascii_lowercase().ends_with(".exe")
            || !Path::new(&clean).is_file()
            || is_efbx_or_simulator_executable(&clean)
        {
            return;
        }
        let stem = file_stem(&clean);
        let haystack = format!("{} {}", text.unwrap_or_default(), stem);
        if !is_likely_launchpad_companion(&haystack) {
            return;
        }
        if found
            .iter()
            .any(|entry| entry.path.eq_ignore_ascii_case(&clean))
        {
            return;
        }
        let name = if clean.to_ascii_lowercase().ends_with("bbs_nest.exe") {
            "BlueBird Nest".to_owned()
        } else if text.is_none_or(|text| text.trim().is_empty()) {
            stem
        } else {
            text.unwrap_or_default().trim().to_owned()
        };
        found.push(LaunchpadExecutable {
            arguments: String::new(),
            trigger: TRIGGER_SIM_START.to_owned(),
            aircraft_package_path: String::new(),
            aircraft_package_paths: Vec::new(),
            aircraft_folder: String::new(),
            aircraft_folders: Vec::new(),
            sim: String::new(),
            enabled: true,
            name,
            path: clean,
            source: "auto".to_owned(),
        });
    };

    for path in known_companion_paths() {
        add(&path, None);
    }
    for (path, name) in running_process_paths() {
        add(&path, Some(&name));
    }
    for (path, name) in installed_companion_paths() {
        add(&path, Some(&name));
    }

    let mut results: Vec<Value> = found
        .iter()
        .map(|entry| serde_json::to_value(entry).unwrap_or(Value::Null))
        .collect();
    add_vamsys_pegasus(&mut results);

    results.sort_by(|left, right| {
        let name = |value: &Value| {
            value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        let path = |value: &Value| {
            value
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        name(left)
            .cmp(&name(right))
            .then_with(|| path(left).cmp(&path(right)))
    });
    results
}

/// The companion applications that the original knows.
fn known_companion_paths() -> Vec<String> {
    let local_app_data = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let program_files = std::env::var("ProgramFiles").unwrap_or_default();
    let program_files_x86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();

    let mut paths = Vec::new();
    if !local_app_data.is_empty() {
        let local = Path::new(&local_app_data);
        paths.push(
            local
                .join("Programs")
                .join("BlueBird Simulations")
                .join("NEST")
                .join("bbs_nest.exe"),
        );
        paths.push(local.join("vPilot").join("vPilot.exe"));
        paths.push(local.join("Programs").join("Volanta").join("Volanta.exe"));
        paths.push(
            local
                .join("Programs")
                .join("Navigraph Simlink")
                .join("Navigraph Simlink.exe"),
        );
        paths.push(local.join("Programs").join("ELEVATEX").join("ELEVATEX.exe"));
        paths.push(local.join("Programs").join("ElevateX").join("ElevateX.exe"));
    }
    for program_files in [&program_files, &program_files_x86] {
        if program_files.is_empty() {
            continue;
        }
        let program_files = Path::new(program_files);
        paths.push(program_files.join("FSUIPC7").join("FSUIPC7.exe"));
        paths.push(program_files.join("SPAD.neXt").join("SPAD.neXt.exe"));
        paths.push(
            program_files
                .join("MobiFlight")
                .join("MobiFlightConnector.exe"),
        );
    }
    paths
        .into_iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// The companion applications that the registry of the machine names.
#[cfg(windows)]
fn installed_companion_paths() -> Vec<(String, String)> {
    use winreg::enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    };
    use winreg::RegKey;

    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

    let mut found = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for flags in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(uninstall) =
                RegKey::predef(hive).open_subkey_with_flags(UNINSTALL, KEY_READ | flags)
            else {
                continue;
            };
            for name in uninstall.enum_keys().flatten() {
                let Ok(application) = uninstall.open_subkey(&name) else {
                    continue;
                };
                let display_name = application
                    .get_value::<String, _>("DisplayName")
                    .unwrap_or_default();
                if !is_likely_launchpad_companion(&display_name) {
                    continue;
                }
                if let Ok(icon) = application.get_value::<String, _>("DisplayIcon") {
                    found.push((icon, display_name.clone()));
                }
                let install_location = application
                    .get_value::<String, _>("InstallLocation")
                    .unwrap_or_default();
                let install_location = install_location.trim().trim_matches('"');
                if install_location.is_empty() || !Path::new(install_location).is_dir() {
                    continue;
                }
                let Ok(entries) = std::fs::read_dir(install_location) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path
                        .extension()
                        .is_none_or(|extension| !extension.eq_ignore_ascii_case("exe"))
                    {
                        continue;
                    }
                    let stem = file_stem(&path.to_string_lossy());
                    if is_likely_launchpad_companion(&stem) {
                        found.push((path.to_string_lossy().into_owned(), stem));
                    }
                }
            }
        }
    }
    found
}

/// The companion applications that the registry of the machine names.
#[cfg(not(windows))]
fn installed_companion_paths() -> Vec<(String, String)> {
    Vec::new()
}

/// The executables of the running processes.
#[cfg(windows)]
fn running_process_paths() -> Vec<(String, String)> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let mut found = Vec::new();
    for entry in super::sim_probe::process_entries() {
        let Ok(handle) =
            (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.pid) })
        else {
            continue;
        };
        let mut buffer = [0_u16; 1024];
        let mut length = buffer.len() as u32;
        let result = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        };
        let _ = unsafe { CloseHandle(handle) };
        if result.is_err() {
            continue;
        }
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        found.push((path, entry.name));
    }
    found
}

/// The executables of the running processes.
#[cfg(not(windows))]
fn running_process_paths() -> Vec<(String, String)> {
    Vec::new()
}

/// The Pegasus of vAMSYS, which the original adds to the scan.
///
/// The original adds the entry with the name, the path and the source only.
fn add_vamsys_pegasus(results: &mut Vec<Value>) {
    let Ok(local_app_data) = std::env::var("LOCALAPPDATA") else {
        return;
    };
    if local_app_data.trim().is_empty() {
        return;
    }
    let preferred = Path::new(&local_app_data)
        .join("vAMSYS-Pegasus")
        .join("current")
        .join("Pegasus.exe");
    if !preferred.is_file() {
        return;
    }
    let resolved = preferred
        .canonicalize()
        .unwrap_or(preferred)
        .to_string_lossy()
        .into_owned();
    if results.iter().any(|entry| {
        entry
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|path| path.eq_ignore_ascii_case(&resolved))
    }) {
        return;
    }
    results.push(json!({
        "name": "vAMSYS Pegasus",
        "path": resolved,
        "source": "auto"
    }));
}

/// Whether the text names a companion application of the simulator.
fn is_likely_launchpad_companion(value: &str) -> bool {
    let searchable = value.trim().to_ascii_lowercase();
    LAUNCHPAD_COMPANION_KEYWORDS
        .iter()
        .any(|keyword| searchable.contains(keyword))
}

/// Whether the path points to efbX or to the simulator.
fn is_efbx_or_simulator_executable(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        name.as_str(),
        "efbx.exe" | "efbx launcher.exe" | "flightsimulator.exe" | "flightsimulator2024.exe"
    )
}

/// The name of a file without its extension.
fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The path of an executable, as the original reads it from the registry and
/// from the icon of an installed application.
fn clean_executable_path(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with('"') {
        if let Some(closing) = value[1..].find('"') {
            let quoted = &value[1..1 + closing];
            if quoted.to_ascii_lowercase().ends_with(".exe") {
                return quoted.to_owned();
            }
        }
    }
    let lowered = value.to_ascii_lowercase();
    if let Some(position) = lowered.find(".exe") {
        let end = position + ".exe".len();
        let rest = value[end..].trim();
        let icon_index = rest.strip_prefix(',').is_some_and(|index| {
            let index = index.strip_prefix('-').unwrap_or(index);
            !index.is_empty() && index.chars().all(|character| character.is_ascii_digit())
        });
        if rest.is_empty() || icon_index {
            return value[..end].trim().trim_matches('"').to_owned();
        }
    }
    value.trim_matches('"').to_owned()
}

/// Whether the application of the path already runs.
fn executable_already_running(path: &str) -> bool {
    running_process_paths()
        .iter()
        .any(|(running, _)| running.eq_ignore_ascii_case(path))
}

/// The simulator that the connector is connected to.
///
/// The original maps the version of the SimConnect session to the simulator.
/// The port maps the process of the simulator, because the session of the
/// SimConnect adapter does not carry the version of the simulator.
fn active_sim_key() -> &'static str {
    if super::sim_probe::is_process_running("FlightSimulator2024") {
        "MSFS2024"
    } else if super::sim_probe::is_process_running("FlightSimulator") {
        "MSFS2020"
    } else {
        ""
    }
}

/// Splits an argument string the way Windows splits a command line.
fn split_arguments(value: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in value.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                if started {
                    arguments.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            character => {
                current.push(character);
                started = true;
            }
        }
    }
    if started {
        arguments.push(current);
    }
    arguments
}

/// A JSON response of the launcher routes.
fn json_response(status: StatusCode, value: Value, content_type: &'static str) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

#[cfg(test)]
mod tests {
    use super::{
        clean_executable_path, launch_info_of, normalise_sim, requested_sim, split_arguments,
    };
    use serde_json::json;

    #[test]
    fn reads_the_simulator_of_a_json_body() {
        assert_eq!(requested_sim(br#"{"sim":"2024"}"#), "2024");
        assert_eq!(requested_sim(br#"{"version":"2020"}"#), "2020");
        assert_eq!(requested_sim(br#"{"sim":2024}"#), "2024");
    }

    #[test]
    fn reads_the_simulator_of_a_form_body() {
        assert_eq!(requested_sim(b"sim=2020"), "2020");
        assert_eq!(requested_sim(b"version=msfs%202024"), "msfs 2024");
    }

    #[test]
    fn reads_the_simulator_of_a_plain_body() {
        assert_eq!(requested_sim(b"  \"2020\" "), "2020");
    }

    #[test]
    fn normalises_the_name_of_the_simulator() {
        assert_eq!(normalise_sim("MSFS 2020"), "2020");
        assert_eq!(normalise_sim("msfs2024"), "2024");
        assert_eq!(normalise_sim("Flight Simulator 2024"), "2024");
        assert_eq!(normalise_sim("2022"), "2022");
    }

    #[test]
    fn reads_the_launch_information_of_the_settings() {
        let entry = json!({
            "launch": {
                "sim": "2024",
                "exeName": "FlightSimulator2024.exe",
                "exePath": "D:\\Games\\FlightSimulator2024.exe",
                "workingDirectory": "D:\\Games"
            }
        });
        let launch = launch_info_of(
            entry.as_object().expect("the entry"),
            "2024",
            "FlightSimulator2024.exe",
        );
        assert!(launch.detected);
        assert_eq!(
            launch.exe_path.as_deref(),
            Some("D:\\Games\\FlightSimulator2024.exe")
        );
        assert_eq!(launch.working_directory.as_deref(), Some("D:\\Games"));
        assert_eq!(launch.sim, "2024");
    }

    #[test]
    fn falls_back_to_the_default_launch_information() {
        let entry = json!({ "launch": { "exePath": "  " } });
        let launch = launch_info_of(
            entry.as_object().expect("the entry"),
            "2020",
            "FlightSimulator.exe",
        );
        assert!(!launch.detected);
        assert_eq!(launch.exe_name, "FlightSimulator.exe");
        assert_eq!(launch.exe_path, None);
    }

    #[test]
    fn cleans_the_path_of_an_executable() {
        assert_eq!(clean_executable_path("\"C:\\a\\b.exe\""), "C:\\a\\b.exe");
        assert_eq!(clean_executable_path("C:\\a\\b.exe,0"), "C:\\a\\b.exe");
        assert_eq!(clean_executable_path("C:\\a\\b.exe"), "C:\\a\\b.exe");
        assert_eq!(clean_executable_path("  "), "");
    }

    #[test]
    fn splits_the_arguments_of_an_application() {
        assert_eq!(split_arguments("--port 8080"), vec!["--port", "8080"]);
        assert_eq!(
            split_arguments("--name \"Blue Bird\""),
            vec!["--name", "Blue Bird"]
        );
        assert!(split_arguments("   ").is_empty());
    }
}
