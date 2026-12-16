//! The capture of the transmissions of vPilot.
//!
//! The original connector watches the process of vPilot and starts a helper
//! that records the audio of the process in a file of the cache of the
//! account. The frontend of efbX plays the last transmission of vPilot and it
//! shows the state of the capture.
//!
//! The helper of the original is `efbX.VPilotCapture.exe`, which lives beside
//! the executable of the connector. The port starts the same helper when it
//! finds it beside its own executable, and it reports the same state when it
//! does not.

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The name of the process of vPilot.
const TARGET_PROCESS: &str = "vPilot.exe";

/// The name of the helper that records the audio of the process.
const HELPER_NAME: &str = "efbX.VPilotCapture.exe";

/// The folder of the cache of the audio, below the data of the account.
const AUDIO_CACHE_FOLDER: &str = "cache/audio";

/// The name of the file of the last transmission.
const LAST_TRANSMISSION_NAME: &str = "last-transmission.wav";

/// The name of the file of the transmission that the helper writes.
const ACTIVE_TRANSMISSION_NAME: &str = "last-transmission.active.wav";

/// The state of the capture of the transmissions of vPilot.
///
/// The original keeps the state in a static class.
pub(crate) struct VpilotCapture {
    /// The helper that records the audio of the process.
    child: Mutex<Option<Child>>,
    /// The identifier of the process of vPilot.
    target_process_id: Mutex<Option<u32>>,
    /// The reason why the last attempt failed.
    last_error: Mutex<Option<String>>,
    /// The text that the helper wrote on its output.
    last_stdout: Arc<Mutex<Option<String>>>,
    /// The text that the helper wrote on its error output.
    last_stderr: Arc<Mutex<Option<String>>>,
    /// The code of the exit of the helper.
    last_exit_code: Mutex<Option<i32>>,
    /// The folder of the cache of the audio.
    cache_directory: Mutex<Option<PathBuf>>,
    /// Whether the monitor of the process of vPilot runs.
    monitor_running: AtomicBool,
    /// The signal that stops the monitor of the process of vPilot.
    monitor_stop: AtomicBool,
}

impl Default for VpilotCapture {
    fn default() -> Self {
        Self {
            child: Mutex::new(None),
            target_process_id: Mutex::new(None),
            last_error: Mutex::new(None),
            last_stdout: Arc::new(Mutex::new(None)),
            last_stderr: Arc::new(Mutex::new(None)),
            last_exit_code: Mutex::new(None),
            cache_directory: Mutex::new(None),
            monitor_running: AtomicBool::new(false),
            monitor_stop: AtomicBool::new(false),
        }
    }
}

impl VpilotCapture {
    /// The folder of the cache of the audio.
    ///
    /// The original keeps the last transmission of vPilot below the cache of
    /// the account.
    pub(crate) fn set_cache_directory(&self, directory: PathBuf) {
        if let Ok(mut configured) = self.cache_directory.lock() {
            *configured = Some(directory);
        }
    }

    /// The path of the last transmission.
    fn last_transmission_path(&self) -> Option<PathBuf> {
        self.cache_directory.lock().ok().and_then(|directory| {
            directory
                .as_ref()
                .map(|directory| directory.join(LAST_TRANSMISSION_NAME))
        })
    }

    /// Whether the connector recorded a transmission.
    fn has_last_transmission(&self) -> bool {
        self.last_transmission_path()
            .is_some_and(|path| path.is_file())
    }

    /// The path of the helper that records the audio of the process.
    ///
    /// The original looks for the helper beside the executable of the
    /// connector.
    fn helper_path(&self) -> Option<PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|executable| executable.parent().map(Path::to_path_buf))
            .map(|folder| folder.join(HELPER_NAME))
    }

    /// The identifier of the process of vPilot that runs now.
    ///
    /// The original takes the process of vPilot that started last.
    fn target_process_id(&self) -> Option<u32> {
        latest_vpilot_process()
    }

    /// Whether the helper runs now.
    fn is_running(&self) -> bool {
        let Ok(mut guard) = self.child.lock() else {
            return false;
        };
        let Some(child) = guard.as_mut() else {
            return false;
        };
        let result = child.try_wait();
        match result {
            Ok(Some(status)) => {
                let code = status.code();
                if let Ok(mut exit_code) = self.last_exit_code.lock() {
                    *exit_code = code;
                }
                let _ = guard.take();
                false
            }
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// Stops the helper that records the audio of the process.
    fn stop(&self) {
        let Ok(mut child) = self.child.lock() else {
            return;
        };
        if let Some(mut child) = child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Removes the transmissions that the connector recorded.
    fn clear_saved_transmission(&self) {
        let Some(directory) = self.cache_directory.lock().ok().and_then(|d| d.clone()) else {
            return;
        };
        let _ = std::fs::create_dir_all(&directory);
        let _ = std::fs::remove_file(directory.join(LAST_TRANSMISSION_NAME));
        let _ = std::fs::remove_file(directory.join(ACTIVE_TRANSMISSION_NAME));
    }

    /// Starts the helper for the process of vPilot.
    ///
    /// The original clears the transmission that it recorded, stops the helper
    /// that runs and starts a new one for the process of vPilot.
    fn start_for_process(&self, process_id: u32) -> bool {
        self.stop();
        self.clear_saved_transmission();

        let Some(helper) = self.helper_path() else {
            self.set_error("The path of the helper of the capture is unknown.".to_owned());
            return false;
        };
        if !helper.is_file() {
            self.set_error(format!(
                "{HELPER_NAME} was not found beside the main efbX executable. Looked in: {}",
                helper.display()
            ));
            return false;
        }

        let Some(output) = self.last_transmission_path() else {
            self.set_error("The folder of the cache of the audio is unknown.".to_owned());
            return false;
        };
        if let Some(parent) = output.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if let Ok(mut stdout) = self.last_stdout.lock() {
            *stdout = None;
        }
        if let Ok(mut stderr) = self.last_stderr.lock() {
            *stderr = None;
        }
        if let Ok(mut exit_code) = self.last_exit_code.lock() {
            *exit_code = None;
        }
        if let Ok(mut error) = self.last_error.lock() {
            *error = None;
        }
        if let Ok(mut target) = self.target_process_id.lock() {
            *target = Some(process_id);
        }

        let child = Command::new(&helper)
            .arg(process_id.to_string())
            .arg("includetree")
            .arg(&output)
            .current_dir(helper.parent().unwrap_or_else(|| Path::new(".")))
            .stdin(std::process::Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();

        match child {
            Ok(mut child) => {
                // The original reads the output of the helper and keeps the
                // last line that it wrote.
                if let Some(output) = child.stdout.take() {
                    read_output(
                        output,
                        Arc::clone(&self.last_stdout),
                        "the capture of vPilot",
                    );
                }
                if let Some(output) = child.stderr.take() {
                    read_output(
                        output,
                        Arc::clone(&self.last_stderr),
                        "the capture of vPilot",
                    );
                }
                if let Ok(mut stored) = self.child.lock() {
                    *stored = Some(child);
                }
                tracing::info!(
                    process_id,
                    "the capture of the transmissions of vPilot started"
                );
                true
            }
            Err(error) => {
                self.set_error(error.to_string());
                false
            }
        }
    }

    /// Restarts the capture of the transmissions of vPilot.
    ///
    /// The original stops the helper, removes the transmission that it
    /// recorded and starts the helper again for the process of vPilot.
    pub(crate) fn restart(&self) -> bool {
        self.stop();
        self.clear_saved_transmission();
        let Some(process_id) = self.target_process_id() else {
            self.set_error(format!("{TARGET_PROCESS} is not running."));
            if let Ok(mut target) = self.target_process_id.lock() {
                *target = None;
            }
            return false;
        };
        self.start_for_process(process_id)
    }

    /// Starts the monitor of the process of vPilot.
    ///
    /// The original starts the monitor when the connector starts, and the
    /// monitor follows the process of vPilot: it starts the helper for the
    /// process that runs, and it stops the helper when vPilot ends.
    pub(crate) fn start_monitor(self: &Arc<Self>) {
        if self.monitor_running.swap(true, Ordering::SeqCst) {
            return;
        }
        self.monitor_stop.store(false, Ordering::SeqCst);
        let shared = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("openefb-vpilot-capture".to_owned())
            .spawn(move || {
                tracing::info!("the monitor of the capture of vPilot started");
                shared.clear_saved_transmission();
                while !shared.monitor_stop.load(Ordering::SeqCst) {
                    shared.sync_with_vpilot_process();
                    std::thread::sleep(MONITOR_INTERVAL);
                }
                shared.stop();
                shared.monitor_running.store(false, Ordering::SeqCst);
                tracing::info!("the monitor of the capture of vPilot stopped");
            });
        if spawned.is_err() {
            self.monitor_running.store(false, Ordering::SeqCst);
        }
    }

    /// Stops the monitor of the process of vPilot.
    ///
    /// The original stops the monitor when the connector ends.
    pub(crate) fn stop_monitor(&self) {
        self.monitor_stop.store(true, Ordering::SeqCst);
        self.stop();
    }

    /// Follows the process of vPilot.
    ///
    /// The original starts the helper for the process of vPilot that runs and
    /// it stops the helper when vPilot does not run any more.
    fn sync_with_vpilot_process(&self) {
        let Some(process_id) = self.target_process_id() else {
            let had_target = self
                .target_process_id
                .lock()
                .ok()
                .and_then(|target| *target)
                .is_some();
            if self.is_running() || had_target || self.has_last_transmission() {
                self.stop();
                self.clear_saved_transmission();
            }
            if let Ok(mut target) = self.target_process_id.lock() {
                *target = None;
            }
            self.set_error(format!("{TARGET_PROCESS} is not running."));
            return;
        };
        let running = self.is_running();
        let known = self
            .target_process_id
            .lock()
            .ok()
            .and_then(|target| *target)
            .unwrap_or_default();
        if !running || known != process_id {
            self.clear_saved_transmission();
            self.start_for_process(process_id);
        }
    }

    /// Records the reason why the last attempt failed.
    fn set_error(&self, message: String) {
        if let Ok(mut error) = self.last_error.lock() {
            *error = Some(message);
        }
    }

    /// The state of the capture, as the original publishes it.
    fn payload(&self) -> Value {
        let has_transmission = self.has_last_transmission();
        json!({
            "mode": "process-loopback",
            "targetProcess": TARGET_PROCESS,
            "targetProcessId": self
                .target_process_id
                .lock()
                .ok()
                .and_then(|target| *target),
            "monitorRunning": self.monitor_running.load(Ordering::SeqCst),
            "captureRunning": self.is_running(),
            "available": has_transmission,
            "helperPath": self
                .helper_path()
                .map(|path| path.display().to_string()),
            "lastError": self
                .last_error
                .lock()
                .ok()
                .and_then(|error| error.clone()),
            "lastExitCode": self
                .last_exit_code
                .lock()
                .ok()
                .and_then(|code| *code),
            "lastStdOut": self
                .last_stdout
                .lock()
                .ok()
                .and_then(|text| text.clone()),
            "lastStdErr": self
                .last_stderr
                .lock()
                .ok()
                .and_then(|text| text.clone()),
            "lastTransmissionPath": has_transmission.then(|| {
                self.last_transmission_path()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default()
            }),
        })
    }
}

/// Reads the output of the helper and keeps the last line that it wrote.
fn read_output(
    output: impl std::io::Read + Send + 'static,
    store: Arc<Mutex<Option<String>>>,
    name: &str,
) {
    let name = name.to_owned();
    std::thread::spawn(move || {
        let reader = std::io::BufReader::new(output);
        let mut last = None;
        for line in reader.lines().map_while(Result::ok) {
            if line.trim().is_empty() {
                continue;
            }
            tracing::info!("[{name} OUT] {line}");
            last = Some(line);
        }
        if let Some(last) = last {
            if let Ok(mut stored) = store.lock() {
                *stored = Some(last);
            }
        }
    });
}

/// The identifier of the process of vPilot that started last.
///
/// The original takes the process of vPilot that started last.
fn latest_vpilot_process() -> Option<u32> {
    let processes = sysinfo_processes()?;
    let mut latest: Option<(u32, std::time::SystemTime)> = None;
    for (process_id, name, started) in processes {
        if !name.eq_ignore_ascii_case(TARGET_PROCESS) {
            continue;
        }
        let Some(started) = started else {
            continue;
        };
        if latest.is_none_or(|(_, latest_started)| started > latest_started) {
            latest = Some((process_id, started));
        }
    }
    latest.map(|(process_id, _)| process_id)
}

/// The processes of the machine, with the moment of their start.
///
/// The original asks .NET for the processes of vPilot. The port asks Windows
/// for the processes of the machine.
#[cfg(windows)]
fn sysinfo_processes() -> Option<Vec<(u32, String, Option<std::time::SystemTime>)>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut processes = Vec::new();
    let mut first = true;
    loop {
        let ok = unsafe {
            if first {
                Process32FirstW(snapshot, &mut entry)
            } else {
                Process32NextW(snapshot, &mut entry)
            }
        };
        first = false;
        if ok.is_err() {
            break;
        }
        let name = {
            let buffer: Vec<u16> = entry
                .szExeFile
                .iter()
                .copied()
                .take_while(|character| *character != 0)
                .collect();
            String::from_utf16_lossy(&buffer)
        };
        let started = process_start_time(entry.th32ProcessID);
        processes.push((entry.th32ProcessID, name, started));
    }
    let _ = unsafe { CloseHandle(snapshot) };
    Some(processes)
}

/// The moment at which a process started.
///
/// The original reads the moment of the start of the process, so that it may
/// take the process of vPilot that started last.
#[cfg(windows)]
fn process_start_time(process_id: u32) -> Option<std::time::SystemTime> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let handle =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let times =
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    let _ = unsafe { CloseHandle(handle) };
    times.ok()?;
    let ticks = ((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64;
    let duration = std::time::Duration::from_nanos(ticks / 100);
    std::time::UNIX_EPOCH.checked_add(duration)
}

/// The processes of the machine on the other systems.
///
/// The port of efbX only runs on Windows.
#[cfg(not(windows))]
fn sysinfo_processes() -> Option<Vec<(u32, String, Option<std::time::SystemTime>)>> {
    None
}

/// Answers `GET /efbx/audio/vpilot-capture/status`.
///
/// The original publishes the state of the capture of the transmissions of
/// vPilot.
pub(crate) async fn capture_status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/audio/vpilot-capture/status");
    }
    json_response(StatusCode::OK, state.vpilot_capture.payload())
}

/// Answers `GET /efbx/audio/vpilot-capture/restart`.
///
/// The original restarts the capture of the transmissions of vPilot and
/// publishes whether the helper started.
pub(crate) async fn capture_restart(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/audio/vpilot-capture/restart");
    }

    let started = state.vpilot_capture.restart();
    let status = if started {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    };
    json_response(
        status,
        json!({
            "started": started,
            "targetProcess": TARGET_PROCESS,
            "targetProcessId": state
                .vpilot_capture
                .target_process_id
                .lock()
                .ok()
                .and_then(|target| *target),
            "captureRunning": state.vpilot_capture.is_running(),
            "lastError": state
                .vpilot_capture
                .last_error
                .lock()
                .ok()
                .and_then(|error| error.clone()),
        }),
    )
}

/// Answers `GET /efbx/audio/last-transmission`.
///
/// The original publishes the audio of the last transmission of vPilot.
pub(crate) async fn last_transmission(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/audio/last-transmission");
    }
    let _ = request;

    let Some(path) = state.vpilot_capture.last_transmission_path() else {
        return text_response(
            StatusCode::NOT_FOUND,
            "No vPilot transmission has been recorded yet.",
        );
    };
    if !path.is_file() {
        return text_response(
            StatusCode::NOT_FOUND,
            "No vPilot transmission has been recorded yet.",
        );
    }
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/wav"));
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
            );
            response
                .headers_mut()
                .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
            response
        }
        Err(error) => text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Failed to serve vPilot transmission: {error}"),
        ),
    }
}

/// A JSON response of the routes.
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

/// A plain-text response of the routes.
fn text_response(status: StatusCode, body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

/// The pause between two checks of the process of vPilot.
pub(crate) const MONITOR_INTERVAL: Duration = Duration::from_secs(3);

/// The folder of the cache of the audio, below the data of the account.
pub(crate) fn audio_cache_folder() -> PathBuf {
    PathBuf::from(AUDIO_CACHE_FOLDER)
}

#[cfg(test)]
mod tests {
    use super::VpilotCapture;

    #[test]
    fn publishes_the_state_of_the_capture() {
        let capture = VpilotCapture::default();
        let payload = capture.payload();
        assert_eq!(payload["mode"], serde_json::json!("process-loopback"));
        assert_eq!(payload["targetProcess"], serde_json::json!("vPilot.exe"));
        assert_eq!(payload["captureRunning"], serde_json::json!(false));
        assert_eq!(payload["available"], serde_json::json!(false));
    }
}
