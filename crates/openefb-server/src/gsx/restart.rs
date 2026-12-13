//! The restart of Couatl.
//!
//! The original connector restarts the scripting engine of GSX when the
//! operator asks for it. The boot supervisor of GSX starts the engine again
//! after it stops, so the connector only stops the engine and waits for the
//! supervisor.

use std::time::Duration;

use serde_json::{json, Value};

use crate::sim_probe::{process_entries, ProcessEntry};

/// The name of the boot supervisor of GSX.
const BOOT_SUPERVISOR: &str = "couatl64_boot";

/// The prefix of the name of the scripting engine of GSX.
const SCRIPTING_ENGINE_PREFIX: &str = "couatl64_MSFS";

/// The time that the connector waits for the engine to stop on its own.
const GRACEFUL_WAIT: Duration = Duration::from_secs(4);

/// The time that the connector waits for the new engine.
const RELAUNCH_WAIT: Duration = Duration::from_secs(20);

/// Whether the process is the boot supervisor of GSX.
pub fn is_boot_supervisor(name: &str) -> bool {
    name.eq_ignore_ascii_case(BOOT_SUPERVISOR)
        || name
            .to_ascii_lowercase()
            .starts_with(&format!("{BOOT_SUPERVISOR}_").to_ascii_lowercase())
}

/// Whether the process is the scripting engine of GSX.
pub fn is_scripting_engine(name: &str) -> bool {
    name.to_ascii_lowercase()
        .starts_with(&SCRIPTING_ENGINE_PREFIX.to_ascii_lowercase())
        && !name.to_ascii_lowercase().contains("boot")
}

/// The failure of a restart.
#[derive(Debug, Clone)]
pub struct RestartError {
    /// The status of the answer.
    pub status: u16,
    /// The code of the failure.
    pub error: String,
    /// The message of the failure.
    pub detail: String,
}

impl RestartError {
    /// The failure of a restart that another restart already owns.
    pub fn already_in_progress() -> Self {
        Self {
            status: 409,
            error: "restart_already_in_progress".to_owned(),
            detail: String::new(),
        }
    }

    /// The failure of a restart without the boot supervisor.
    pub fn boot_not_running() -> Self {
        Self {
            status: 409,
            error: "couatl_boot_not_running".to_owned(),
            detail: String::new(),
        }
    }

    /// The failure of a restart without the scripting engine.
    pub fn engine_not_running() -> Self {
        Self {
            status: 409,
            error: "couatl_engine_not_running".to_owned(),
            detail: String::new(),
        }
    }

    /// The failure of a restart that could not stop the engine.
    pub fn termination_failed(message: String) -> Self {
        Self {
            status: 500,
            error: "engine_termination_failed".to_owned(),
            detail: message,
        }
    }
}

/// The answer of a restart.
///
/// The original names the fields of the answer after the fields of its
/// structure.
pub fn payload(restarted: bool, previous_pids: &[u32], new_pid: Option<u32>) -> Value {
    json!({
        "success": true,
        "restarted": restarted,
        "previousPids": previous_pids,
        "newPid": new_pid,
        "message": if restarted {
            "Couatl scripting engine restarted"
        } else {
            "Couatl stopped; awaiting automatic supervisor relaunch"
        },
    })
}

/// Restarts the scripting engine of GSX.
///
/// The original asks the engine to close its window, waits four seconds,
/// stops the engine when it still runs and then waits for the supervisor to
/// start a new one.
pub async fn restart() -> Result<(u16, Value), RestartError> {
    let processes = process_entries();

    if !processes
        .iter()
        .any(|process| is_boot_supervisor(&process.name))
    {
        return Err(RestartError::boot_not_running());
    }

    let engines: Vec<&ProcessEntry> = processes
        .iter()
        .filter(|process| is_scripting_engine(&process.name))
        .collect();
    if engines.is_empty() {
        return Err(RestartError::engine_not_running());
    }

    let previous_pids: Vec<u32> = engines.iter().map(|engine| engine.pid).collect();
    for engine in &engines {
        close_main_window(engine.pid);
    }

    tokio::time::sleep(GRACEFUL_WAIT).await;

    for engine in &engines {
        if process_is_running(engine.pid) {
            if let Err(message) = terminate(engine.pid) {
                return Err(RestartError::termination_failed(message));
            }
        }
    }

    let mut new_pid = None;
    let attempts = (RELAUNCH_WAIT.as_millis() / 500) as u32;
    for _ in 0..attempts {
        tokio::time::sleep(Duration::from_millis(500)).await;
        for process in process_entries() {
            if is_scripting_engine(&process.name) && !previous_pids.contains(&process.pid) {
                new_pid = Some(process.pid);
                break;
            }
        }
        if new_pid.is_some() {
            break;
        }
    }

    let status = if new_pid.is_some() { 200 } else { 202 };
    Ok((status, payload(new_pid.is_some(), &previous_pids, new_pid)))
}

/// Whether the process still runs.
fn process_is_running(pid: u32) -> bool {
    process_entries().iter().any(|process| process.pid == pid)
}

/// Asks the window of the process to close.
#[cfg(windows)]
fn close_main_window(pid: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    unsafe extern "system" fn visit(window: HWND, parameter: LPARAM) -> windows::core::BOOL {
        let pid = *(parameter.0 as *const u32);
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        if owner == pid {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }

    let target = pid;
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&target as *const u32 as isize));
    }
}

/// Asks the window of the process to close.
#[cfg(not(windows))]
fn close_main_window(_pid: u32) {}

/// Stops the process.
#[cfg(windows)]
fn terminate(pid: u32) -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    unsafe {
        let handle =
            OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|error| error.to_string())?;
        let result = TerminateProcess(HANDLE(handle.0), 1);
        let _ = CloseHandle(handle);
        result.map_err(|error| error.to_string())
    }
}

/// Stops the process.
#[cfg(not(windows))]
fn terminate(_pid: u32) -> Result<(), String> {
    Err("The process cannot be stopped on this platform.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::{is_boot_supervisor, is_scripting_engine};

    #[test]
    fn finds_the_processes_of_gsx() {
        assert!(is_boot_supervisor("couatl64_boot"));
        assert!(is_boot_supervisor("couatl64_boot_MSFS"));
        assert!(!is_boot_supervisor("couatl64_MSFS"));
        assert!(is_scripting_engine("couatl64_MSFS"));
        assert!(!is_scripting_engine("couatl64_boot_MSFS"));
        assert!(!is_scripting_engine("couatl64_boot"));
    }
}
