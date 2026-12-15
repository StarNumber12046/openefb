//! The coordinator of the update of efbX.
//!
//! The original launcher of efbX downloads the installer of the update,
//! verifies it against the manifest of the release, hands the update over to
//! a coordinator and leaves. The coordinator waits for the launcher, runs the
//! installer with the elevation of the administrator, waits for the installer
//! to release its lock and starts the launcher again.
//!
//! The port has no separate launcher: the shell of the port is the launcher
//! and the connector at the same time. The coordinator therefore runs in the
//! same executable, in a process of its own, so that the installer of efbX
//! can replace the files of the application while the coordinator waits.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The argument that starts the coordinator of the update.
pub const COORDINATOR_ARGUMENT: &str = "--efbx-update-coordinator";
/// The prefix of the argument that carries the installer of the update.
pub const INSTALLER_ARGUMENT_PREFIX: &str = "--efbx-update-installer=";
/// The prefix of the argument that carries the process that handed the update
/// over to the coordinator.
pub const PARENT_ARGUMENT_PREFIX: &str = "--efbx-update-parent=";
/// The prefix of the argument that carries the file of the handshake between
/// the application and the coordinator.
pub const READY_ARGUMENT_PREFIX: &str = "--efbx-update-ready=";
/// The argument that tells the application that it starts after an update.
pub const AFTER_UPDATE_ARGUMENT: &str = "--efbx-after-update";
/// The argument that tells the application that a launcher started it.
pub const LAUNCHED_BY_LAUNCHER_ARGUMENT: &str = "--efbx-launched-by-launcher";
/// The prefix of the argument that carries the process that the application
/// waits for before it starts.
pub const RESTART_WAIT_ARGUMENT_PREFIX: &str = "--efbx-restart-wait=";

/// The mutex that keeps a single update at a time.
pub const COORDINATOR_MUTEX: &str = r"Local\efbX_UpdateCoordinator";
/// The mutex that the installer of efbX holds while it runs.
pub const INSTALLER_MUTEX: &str = r"Global\efbX_Installer_SingleInstance";

/// The time that the coordinator waits for the process that handed the update
/// over.
const PARENT_TIMEOUT: Duration = Duration::from_secs(60);
/// The time that the coordinator waits for the installer to release its lock.
const INSTALLER_TIMEOUT: Duration = Duration::from_secs(120);
/// The time that the application waits for the handshake of the coordinator.
const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// The time that the application waits for the previous process of a restart.
const RESTART_TIMEOUT: Duration = Duration::from_secs(45);

/// The failure of the coordinator of the update.
#[derive(Debug)]
pub enum UpdateError {
    /// The disk or the process failed.
    Io(std::io::Error),
    /// The coordinator could not run the installer.
    Failed(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<std::io::Error> for UpdateError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// The request that the coordinator of the update runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordinatorRequest {
    /// The installer that the coordinator runs.
    pub installer: PathBuf,
    /// The process that handed the update over to the coordinator.
    pub parent: Option<u32>,
    /// The file that the coordinator creates when it is ready.
    pub ready: Option<PathBuf>,
    /// The argument of the way that Windows started the application.
    pub startup_mode: Option<String>,
}

impl CoordinatorRequest {
    /// Reads the request of the coordinator from the arguments of the process.
    ///
    /// The arguments that do not name the coordinator are ignored, so that the
    /// same list carries the arguments of the startup.
    pub fn from_arguments<I>(arguments: I) -> Result<Option<Self>, UpdateError>
    where
        I: IntoIterator<Item = String>,
    {
        let mut coordinator = false;
        let mut installer: Option<PathBuf> = None;
        let mut parent = None;
        let mut ready = None;
        let mut startup_mode = None;

        for argument in arguments {
            if argument == COORDINATOR_ARGUMENT {
                coordinator = true;
            } else if let Some(value) = argument.strip_prefix(INSTALLER_ARGUMENT_PREFIX) {
                installer = Some(PathBuf::from(value));
            } else if let Some(value) = argument.strip_prefix(PARENT_ARGUMENT_PREFIX) {
                parent = value.trim().parse::<u32>().ok().filter(|id| *id > 0);
            } else if let Some(value) = argument.strip_prefix(READY_ARGUMENT_PREFIX) {
                ready = Some(PathBuf::from(value));
            } else if argument == "--efbx-windows-startup-host"
                || argument == "--efbx-windows-startup-windowed"
            {
                startup_mode = Some(argument);
            }
        }

        if !coordinator {
            return Ok(None);
        }

        let Some(installer) = installer else {
            return Err(UpdateError::Failed(
                "The coordinator of the update needs the installer of the update.".to_owned(),
            ));
        };

        Ok(Some(Self {
            installer,
            parent,
            ready,
            startup_mode,
        }))
    }
}

/// Reads the process that the application waits for before it starts.
///
/// The original connector starts itself again with the argument
/// `--efbx-restart-wait=<the process>` and waits for that process to leave,
/// so that the two processes never write the same files at the same time.
pub fn restart_wait_target<I>(arguments: I) -> Option<u32>
where
    I: IntoIterator<Item = String>,
{
    arguments.into_iter().find_map(|argument| {
        argument
            .strip_prefix(RESTART_WAIT_ARGUMENT_PREFIX)
            .and_then(|value| value.trim().parse::<u32>().ok())
            .filter(|id| *id > 0 && *id != std::process::id())
    })
}

/// Hands the update over to the coordinator and waits until it is ready.
///
/// The original launcher starts the coordinator, waits for the event of the
/// handshake and leaves the application. The port starts the coordinator in a
/// process of its own and waits for the file of the handshake.
pub fn hand_over(installer: &Path, startup_mode: Option<&str>) -> Result<(), UpdateError> {
    let executable = std::env::current_exe()?;
    if !installer.is_file() {
        return Err(UpdateError::Failed(format!(
            "The installer of the update could not be found: {}",
            installer.display()
        )));
    }

    let ready = ready_file();
    let mut command = std::process::Command::new(executable);
    command
        .arg(COORDINATOR_ARGUMENT)
        .arg(format!(
            "{INSTALLER_ARGUMENT_PREFIX}{}",
            installer.display()
        ))
        .arg(format!("{PARENT_ARGUMENT_PREFIX}{}", std::process::id()))
        .arg(format!("{READY_ARGUMENT_PREFIX}{}", ready.display()));
    if let Some(mode) = startup_mode {
        command.arg(mode);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_console(&mut command);

    let mut child = command.spawn()?;
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if ready.is_file() {
            return Ok(());
        }
        if let Ok(Some(_)) = child.try_wait() {
            return Err(UpdateError::Failed(
                "The coordinator of the update left before it was ready.".to_owned(),
            ));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(UpdateError::Failed(
                "The coordinator of the update did not become ready.".to_owned(),
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Runs the coordinator of the update.
///
/// The coordinator waits for the process that handed the update over, runs
/// the installer with the elevation of the administrator, waits for the
/// installer to release its lock and starts the application again.
pub fn run_coordinator(request: &CoordinatorRequest) -> Result<(), UpdateError> {
    let _guard = CoordinatorGuard::acquire()?;
    log("The coordinator of the update started.");

    if let Some(ready) = request.ready.as_ref() {
        if let Some(parent) = ready.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(ready, std::process::id().to_string())?;
    }

    if let Some(parent) = request.parent {
        log(&format!("Waiting for the process {parent} to leave."));
        wait_for_process(parent, PARENT_TIMEOUT)?;
    }

    if installer_is_running() {
        return Err(UpdateError::Failed(
            "Another installer is running.".to_owned(),
        ));
    }

    let exit_code = run_installer(&request.installer)?;
    log(&format!(
        "The installer of the update left with the code {exit_code}."
    ));
    if exit_code != 0 {
        return Err(UpdateError::Failed(format!(
            "The installer did not complete successfully (exit code {exit_code})."
        )));
    }

    wait_for_installer_release(INSTALLER_TIMEOUT)?;
    restart_application(request.startup_mode.as_deref())?;
    log("The application started again after the update.");
    Ok(())
}

/// Waits for the installer of efbX to release its lock.
///
/// The original launcher waits for the same lock before it starts, so that
/// the application never reads the files while the installer writes them.
pub fn wait_for_installer_release(timeout: Duration) -> Result<(), UpdateError> {
    let deadline = Instant::now() + timeout;
    while installer_is_running() {
        if Instant::now() >= deadline {
            return Err(UpdateError::Failed(
                "The installer has not released its installation lock.".to_owned(),
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// Waits for the process of a restart to leave.
///
/// The original connector waits 45 seconds for the previous process. The port
/// waits for the same time and reports the failure when the process stays.
pub fn wait_for_restart(target: u32) -> Result<(), UpdateError> {
    wait_for_process(target, RESTART_TIMEOUT).map_err(|_| {
        UpdateError::Failed("The previous efbX process did not finish shutting down.".to_owned())
    })
}

/// Starts the application again after an update.
pub fn restart_application(startup_mode: Option<&str>) -> Result<(), UpdateError> {
    let executable = std::env::current_exe()?;
    let mut command = std::process::Command::new(executable);
    command.arg(AFTER_UPDATE_ARGUMENT);
    if let Some(mode) = startup_mode {
        command.arg(mode);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_console(&mut command);
    command.spawn()?;
    Ok(())
}

/// Starts the application again after a request of the frontend.
///
/// The original connector starts itself again with the arguments
/// `--efbx-launched-by-launcher` and `--efbx-restart-wait=<the process>` and
/// leaves. The new process waits for the process to leave before it takes the
/// mutex of the single instance, so that the two processes never write the
/// same files at the same time.
pub fn restart_after_request() -> Result<(), UpdateError> {
    let executable = std::env::current_exe()?;
    let mut command = std::process::Command::new(executable);
    command.arg(LAUNCHED_BY_LAUNCHER_ARGUMENT).arg(format!(
        "{RESTART_WAIT_ARGUMENT_PREFIX}{}",
        std::process::id()
    ));
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_console(&mut command);
    command.spawn()?;
    Ok(())
}

/// The arguments that the coordinator gives to the installer of efbX.
pub fn installer_arguments(log_path: &Path) -> Vec<String> {
    vec![
        "/VERYSILENT".to_owned(),
        "/SUPPRESSMSGBOXES".to_owned(),
        "/NORESTART".to_owned(),
        "/CLOSEAPPLICATIONS".to_owned(),
        "/NORESTARTAPPLICATIONS".to_owned(),
        format!("/LOG={}", log_path.display()),
    ]
}

/// The file of the log of the coordinator.
pub fn coordinator_log_path() -> PathBuf {
    update_folder().join("efbX_UpdateCoordinator.log")
}

/// The file of the log of the installer of efbX.
pub fn installer_log_path() -> PathBuf {
    update_folder().join("efbX_Update.log")
}

/// The folder that holds the logs and the installers of the update.
pub fn update_folder() -> PathBuf {
    std::env::temp_dir().join("efbX").join("updates")
}

/// Writes a line in the log of the coordinator.
pub fn log(message: &str) {
    let path = coordinator_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = format!("[{}] {}\n", timestamp(), message);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = file.write_all(line.as_bytes());
    }
}

/// The moment of the log in the format of the original.
fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", now.as_millis())
}

/// The file of the handshake between the application and the coordinator.
fn ready_file() -> PathBuf {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    update_folder().join(format!(
        "ready-{}-{}.handoff",
        std::process::id(),
        now.as_millis()
    ))
}

/// Runs the installer of the update and answers the code of its exit.
fn run_installer(installer: &Path) -> Result<i32, UpdateError> {
    if !installer.is_file() {
        return Err(UpdateError::Failed(format!(
            "The installer of the update could not be found: {}",
            installer.display()
        )));
    }
    let log_path = installer_log_path();
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let arguments = installer_arguments(&log_path);
    let directory = installer
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(update_folder);

    log(&format!(
        "Starting the installer {} with the arguments {}.",
        installer.display(),
        arguments.join(" ")
    ));

    #[cfg(windows)]
    {
        let code = run_elevated(installer, &arguments, &directory)?;
        Ok(code)
    }

    #[cfg(not(windows))]
    {
        let status = std::process::Command::new(installer)
            .args(&arguments)
            .current_dir(&directory)
            .status()?;
        Ok(status.code().unwrap_or(-1))
    }
}

/// Hides the console of a process that the port starts.
fn hide_console(command: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW.0);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

/// The guard of the mutex of the coordinator.
///
/// The original coordinator takes the mutex `Local\efbX_UpdateCoordinator` and
/// refuses to run when another update is already being coordinated.
struct CoordinatorGuard {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

impl CoordinatorGuard {
    fn acquire() -> Result<Self, UpdateError> {
        #[cfg(windows)]
        {
            use windows::core::HSTRING;
            use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
            use windows::Win32::System::Threading::CreateMutexW;

            let name = HSTRING::from(COORDINATOR_MUTEX);
            let handle = unsafe { CreateMutexW(None, true, &name) };
            let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let handle = handle.map_err(|error| UpdateError::Failed(error.to_string()))?;
            if already_exists {
                let _ = unsafe { CloseHandle(handle) };
                return Err(UpdateError::Failed(
                    "Another update is already being coordinated.".to_owned(),
                ));
            }
            Ok(Self { handle })
        }

        #[cfg(not(windows))]
        {
            static RUNNING: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return Err(UpdateError::Failed(
                    "Another update is already being coordinated.".to_owned(),
                ));
            }
            Ok(Self {})
        }
    }
}

#[cfg(windows)]
impl Drop for CoordinatorGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// Whether the installer of efbX runs.
fn installer_is_running() -> bool {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::System::Threading::{
            OpenMutexW, SYNCHRONIZATION_ACCESS_RIGHTS, SYNCHRONIZATION_SYNCHRONIZE,
        };

        let name = HSTRING::from(INSTALLER_MUTEX);
        let access = SYNCHRONIZATION_ACCESS_RIGHTS(SYNCHRONIZATION_SYNCHRONIZE.0);
        match unsafe { OpenMutexW(access, false, &name) } {
            Ok(handle) => {
                use windows::Win32::Foundation::CloseHandle;
                let _ = unsafe { CloseHandle(handle) };
                true
            }
            Err(_) => false,
        }
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Waits for a process to leave.
fn wait_for_process(process: u32, timeout: Duration) -> Result<(), UpdateError> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_ACCESS_RIGHTS,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };

        let access =
            PROCESS_ACCESS_RIGHTS(PROCESS_SYNCHRONIZE.0 | PROCESS_QUERY_LIMITED_INFORMATION.0);
        let handle = match unsafe { OpenProcess(access, false, process) } {
            Ok(handle) => handle,
            // The process already left.
            Err(_) => return Ok(()),
        };
        let deadline = Instant::now() + timeout;
        let result = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let millis = remaining.as_millis().min(u32::MAX as u128) as u32;
            let wait = unsafe { WaitForSingleObject(handle, millis) };
            if wait == WAIT_OBJECT_0 {
                break Ok(());
            }
            if Instant::now() >= deadline {
                break Err(UpdateError::Failed(
                    "The previous efbX process did not finish shutting down.".to_owned(),
                ));
            }
        };
        let _ = unsafe { CloseHandle(handle) };
        result
    }

    #[cfg(not(windows))]
    {
        let _ = (process, timeout);
        Ok(())
    }
}

/// Runs the installer of efbX with the elevation of the administrator.
///
/// The original coordinator starts the installer with the verb `runas` of the
/// shell of Windows and waits for its exit.
#[cfg(windows)]
fn run_elevated(
    installer: &Path,
    arguments: &[String],
    directory: &Path,
) -> Result<i32, UpdateError> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    /// The flag that keeps the process of the installer open.
    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    /// The time that the coordinator waits for the installer.
    const INSTALLER_WAIT: u32 = u32::MAX;

    let verb = HSTRING::from("runas");
    let file = HSTRING::from(installer.as_os_str());
    let parameters = HSTRING::from(arguments.join(" "));
    let folder = HSTRING::from(directory.as_os_str());

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        lpDirectory: PCWSTR(folder.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        UpdateError::Failed(format!("The installer could not be started: {error}"))
    })?;

    let process = info.hProcess;
    if process.is_invalid() {
        return Err(UpdateError::Failed(
            "The installer could not be started.".to_owned(),
        ));
    }

    unsafe { WaitForSingleObject(process, INSTALLER_WAIT) };
    let mut code = 0_u32;
    let read = unsafe { GetExitCodeProcess(process, &mut code) };
    let _ = unsafe { CloseHandle(process) };
    read.map_err(|error| UpdateError::Failed(error.to_string()))?;
    Ok(code as i32)
}

#[cfg(test)]
mod tests {
    use super::{
        CoordinatorRequest, AFTER_UPDATE_ARGUMENT, INSTALLER_ARGUMENT_PREFIX,
        PARENT_ARGUMENT_PREFIX, READY_ARGUMENT_PREFIX,
    };

    #[test]
    fn reads_the_request_of_the_coordinator() {
        let request = CoordinatorRequest::from_arguments([
            "--efbx-update-coordinator".to_owned(),
            format!("{INSTALLER_ARGUMENT_PREFIX}C:\\temp\\updater.exe"),
            format!("{PARENT_ARGUMENT_PREFIX}4242"),
            format!("{READY_ARGUMENT_PREFIX}C:\\temp\\ready.handoff"),
            "--efbx-windows-startup-host".to_owned(),
        ])
        .expect("the request of the coordinator")
        .expect("the arguments name the coordinator");

        assert_eq!(request.installer.to_string_lossy(), "C:\\temp\\updater.exe");
        assert_eq!(request.parent, Some(4242));
        assert_eq!(
            request
                .ready
                .map(|path| path.to_string_lossy().into_owned()),
            Some("C:\\temp\\ready.handoff".to_owned())
        );
        assert_eq!(
            request.startup_mode.as_deref(),
            Some("--efbx-windows-startup-host")
        );
    }

    #[test]
    fn ignores_the_arguments_of_a_start_without_a_coordinator() {
        let request = CoordinatorRequest::from_arguments([
            AFTER_UPDATE_ARGUMENT.to_owned(),
            "--efbx-windows-startup-windowed".to_owned(),
        ])
        .expect("the request of the coordinator");

        assert!(request.is_none());
    }

    #[test]
    fn refuses_a_coordinator_without_an_installer() {
        let error = CoordinatorRequest::from_arguments(["--efbx-update-coordinator".to_owned()])
            .expect_err("the coordinator needs an installer");

        assert!(error.to_string().contains("installer"));
    }
}
