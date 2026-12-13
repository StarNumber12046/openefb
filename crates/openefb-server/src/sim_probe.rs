//! The process and window probes of the simulator status.
//!
//! The original connector inspects the running processes and the visible
//! Flight Simulator window when it answers `GET /simdata/status`. These
//! helpers reproduce that inspection on Windows.

use std::path::PathBuf;

use serde_json::{json, Value};

/// The default remote server port of the GSX remote API.
const DEFAULT_REMOTE_SERVER_PORT: i64 = 8744;

/// The names of the running processes.
#[cfg(windows)]
pub(crate) fn process_names() -> Vec<String> {
    process_entries()
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

/// A running process.
#[derive(Debug, Clone)]
pub(crate) struct ProcessEntry {
    /// The name of the process without its extension.
    pub name: String,
    /// The number of the process.
    pub pid: u32,
}

/// The running processes with their numbers.
#[cfg(windows)]
pub(crate) fn process_entries() -> Vec<ProcessEntry> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                entries.push(ProcessEntry {
                    name: window_process_name(&entry.szExeFile),
                    pid: entry.th32ProcessID,
                });
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }

    entries
}

/// The running processes with their numbers.
#[cfg(not(windows))]
pub(crate) fn process_entries() -> Vec<ProcessEntry> {
    Vec::new()
}

/// The name of a process without its extension.
#[cfg(windows)]
fn window_process_name(name: &[u16]) -> String {
    let text = String::from_utf16_lossy(name);
    let trimmed = text.trim_end_matches('\0');
    match trimmed.rsplit_once('.') {
        Some((stem, _)) => stem.to_owned(),
        None => trimmed.to_owned(),
    }
}

/// The names of the running processes.
#[cfg(not(windows))]
pub(crate) fn process_names() -> Vec<String> {
    Vec::new()
}

/// Whether a process with the given name is running.
///
/// The original compares the process name without its extension.
pub(crate) fn is_process_running(name: &str) -> bool {
    process_names()
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(name))
}

/// Whether a process whose name starts with the given prefix is running.
pub(crate) fn is_process_running_with_prefix(prefix: &str) -> bool {
    process_names()
        .iter()
        .any(|candidate| candidate.to_lowercase().starts_with(&prefix.to_lowercase()))
}

/// The snapshot of the visible Flight Simulator window.
#[cfg(windows)]
pub(crate) fn msfs_window_snapshot() -> Value {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };

    let foreground = unsafe { GetForegroundWindow() };

    unsafe extern "system" fn visit(window: HWND, parameter: LPARAM) -> BOOL {
        let state = &mut *(parameter.0 as *mut MsfsWindow);
        if !unsafe { IsWindowVisible(window) }.as_bool() {
            return BOOL(1);
        }
        let title = window_title(window);
        if !title.to_lowercase().contains("microsoft flight simulator") {
            return BOOL(1);
        }

        state.found = true;
        state.title = title;
        state.window_handle = format!("0x{:X}", window.0 as i64);
        state.is_visible = true;
        state.is_minimized = unsafe { IsIconic(window) }.as_bool();
        state.is_foreground = window == state.foreground;

        let mut process_id = 0u32;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process_id)) };
        state.process_id = process_id as i64;
        state.process_name = process_name_for_id(process_id);

        BOOL(0)
    }

    let mut state = MsfsWindow {
        foreground,
        ..MsfsWindow::default()
    };
    let parameter = LPARAM(&mut state as *mut MsfsWindow as isize);
    unsafe {
        let _ = EnumWindows(Some(visit), parameter);
    }

    json!({
        "Found": state.found,
        "Title": state.title,
        "WindowHandle": state.window_handle,
        "IsVisible": state.is_visible,
        "IsMinimized": state.is_minimized,
        "IsForeground": state.is_foreground,
        "ProcessId": state.process_id,
        "ProcessName": state.process_name,
    })
}

/// The snapshot of the visible Flight Simulator window.
#[cfg(not(windows))]
pub(crate) fn msfs_window_snapshot() -> Value {
    json!({
        "Found": false,
        "Title": "",
        "WindowHandle": "",
        "IsVisible": false,
        "IsMinimized": false,
        "IsForeground": false,
        "ProcessId": 0,
        "ProcessName": "",
    })
}

/// The window that the probes found.
#[cfg(windows)]
#[derive(Default)]
struct MsfsWindow {
    found: bool,
    title: String,
    window_handle: String,
    is_visible: bool,
    is_minimized: bool,
    is_foreground: bool,
    process_id: i64,
    process_name: String,
    foreground: windows::Win32::Foundation::HWND,
}

/// The title of a window.
#[cfg(windows)]
fn window_title(window: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    let mut buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(window, &mut buffer) };
    if length == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// The name of the process with the given id.
#[cfg(windows)]
fn process_name_for_id(process_id: u32) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    if process_id == 0 {
        return String::new();
    }

    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return String::new();
    };

    let mut name = String::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                if entry.th32ProcessID == process_id {
                    name = window_process_name(&entry.szExeFile);
                    break;
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    name
}

/// The `CouatlAddons.ini` of the GSX installation.
///
/// The original reads this file to learn the verbosity of the GSX menu and
/// the port of the remote server.
#[derive(Debug, Clone)]
pub(crate) struct CouatlAddonsSnapshot {
    /// Whether the file exists.
    pub exists: bool,
    /// Whether the verbosity of the menu is two.
    pub ui_verbosity_is_2: bool,
    /// The raw text of the verbosity of the menu.
    pub ui_verbosity_raw: String,
    /// The verbosity of the menu.
    pub ui_verbosity: Option<i64>,
    /// The message of the last failure.
    pub error: String,
    /// The port of the remote server.
    pub remote_server_port: i64,
    /// Whether the file names a remote server port.
    pub remote_server_port_found: bool,
}

impl Default for CouatlAddonsSnapshot {
    fn default() -> Self {
        Self {
            exists: false,
            ui_verbosity_is_2: false,
            ui_verbosity_raw: String::new(),
            ui_verbosity: None,
            error: String::new(),
            remote_server_port: DEFAULT_REMOTE_SERVER_PORT,
            remote_server_port_found: false,
        }
    }
}

/// The path of the `CouatlAddons.ini` of the GSX installation.
///
/// The original reads it from the roaming application data of the current
/// user.
pub(crate) fn couatl_addons_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Virtuali")
        .join("CouatlAddons.ini")
}

/// Reads the `CouatlAddons.ini` of the GSX installation.
pub(crate) fn couatl_addons_snapshot() -> CouatlAddonsSnapshot {
    let path = couatl_addons_path();
    let mut snapshot = CouatlAddonsSnapshot {
        exists: path.is_file(),
        ..CouatlAddonsSnapshot::default()
    };
    if !snapshot.exists {
        return snapshot;
    }

    let Ok(bytes) = std::fs::read(&path) else {
        return snapshot;
    };
    // The original reads the file with a byte order mark detection and
    // replaces malformed sequences instead of failing.
    let content = String::from_utf8_lossy(&bytes);
    let content = content.strip_prefix('\u{feff}').unwrap_or(&content);
    parse_couatl_addons(content, &mut snapshot);
    snapshot
}

/// Reads the settings of the GSX installation from the addons file.
///
/// The original ignores empty lines, comments and section headers and only
/// understands the `ui_verbosity` and `remote_server_port` keys.
fn parse_couatl_addons(content: &str, snapshot: &mut CouatlAddonsSnapshot) {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with(';')
            || trimmed.starts_with('#')
            || trimmed.starts_with('[')
        {
            continue;
        }
        let Some(equals_index) = trimmed.find('=') else {
            continue;
        };
        if equals_index == 0 {
            continue;
        }

        let key = trimmed[..equals_index].trim();
        let mut value = trimmed[equals_index + 1..].trim().to_owned();
        if let Some(comment) = value.find(';') {
            value = value[..comment].trim().to_owned();
        }
        if let Some(comment) = value.find('#') {
            value = value[..comment].trim().to_owned();
        }

        if key.eq_ignore_ascii_case("ui_verbosity") {
            snapshot.ui_verbosity_raw = value.clone();
            if let Ok(parsed) = value.parse::<i64>() {
                snapshot.ui_verbosity = Some(parsed);
                snapshot.ui_verbosity_is_2 = parsed == 2;
            } else {
                snapshot.error =
                    format!("ui_verbosity in CouatlAddons.ini is not a number: '{value}'");
            }
        }
        if key.eq_ignore_ascii_case("remote_server_port") {
            snapshot.remote_server_port_found = true;
            if let Ok(parsed) = value.parse::<i64>() {
                if parsed > 0 && parsed <= 65535 {
                    snapshot.remote_server_port = parsed;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_process_running, is_process_running_with_prefix, parse_couatl_addons,
        CouatlAddonsSnapshot,
    };

    #[test]
    fn finds_the_current_process() {
        let name = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        assert!(!name.is_empty());
        assert!(is_process_running(&name));
        assert!(is_process_running_with_prefix(&name));
        assert!(!is_process_running("efbx-a-process-that-does-not-exist"));
    }

    #[test]
    fn reads_the_verbosity_and_the_port_of_the_addons_file() {
        let mut snapshot = CouatlAddonsSnapshot::default();
        parse_couatl_addons(
            "; a comment\n[General]\nui_verbosity = 2\nremote_server_port = 12345 ; inline\n",
            &mut snapshot,
        );
        assert!(snapshot.ui_verbosity_is_2);
        assert!(snapshot.remote_server_port_found);
        assert_eq!(snapshot.remote_server_port, 12345);
    }

    #[test]
    fn ignores_the_comments_and_the_invalid_ports_of_the_addons_file() {
        let mut snapshot = CouatlAddonsSnapshot::default();
        parse_couatl_addons(
            "ui_verbosity = 1\nremote_server_port = 99999\n# remote_server_port = 1000\n",
            &mut snapshot,
        );
        assert!(!snapshot.ui_verbosity_is_2);
        assert!(snapshot.remote_server_port_found);
        assert_eq!(snapshot.remote_server_port, 8744);
    }
}
