pub const APP_NAME: &str = "OpenEFB";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Matches the mutex used by the installed connector. Keeping the exact name
/// prevents the original application and this port from running concurrently
/// and racing over the shared `%APPDATA%\\efbX` state.
pub const SINGLE_INSTANCE_NAME: &str = r"Local\efbX_SingleInstance";

#[derive(Debug)]
pub enum SingleInstanceError {
    AlreadyRunning,
    #[cfg(windows)]
    Failed(windows::core::Error),
    #[cfg(not(windows))]
    Failed(String),
}

impl std::fmt::Display for SingleInstanceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => write!(formatter, "another instance is already running"),
            #[cfg(windows)]
            Self::Failed(error) => write!(
                formatter,
                "failed to create the single-instance mutex: {error}"
            ),
            #[cfg(not(windows))]
            Self::Failed(error) => {
                write!(
                    formatter,
                    "failed to create the single-instance mutex: {error}"
                )
            }
        }
    }
}

impl std::error::Error for SingleInstanceError {}

#[cfg(windows)]
pub struct SingleInstanceGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl std::fmt::Debug for SingleInstanceGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SingleInstanceGuard")
            .field("handle", &self.handle)
            .finish()
    }
}

#[cfg(windows)]
impl SingleInstanceGuard {
    pub fn acquire(name: &str) -> Result<Self, SingleInstanceError> {
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;

        let name = HSTRING::from(name);
        let handle = unsafe { CreateMutexW(None, true, &name) };
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let handle = handle.map_err(SingleInstanceError::Failed)?;

        if already_exists {
            let _ = unsafe { CloseHandle(handle) };
            return Err(SingleInstanceError::AlreadyRunning);
        }

        Ok(Self { handle })
    }
}

#[cfg(not(windows))]
pub struct SingleInstanceGuard;

#[cfg(not(windows))]
impl std::fmt::Debug for SingleInstanceGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SingleInstanceGuard")
    }
}

#[cfg(not(windows))]
impl SingleInstanceGuard {
    pub fn acquire(_name: &str) -> Result<Self, SingleInstanceError> {
        Err(SingleInstanceError::Failed(
            "Windows named mutexes are required for this application".to_owned(),
        ))
    }
}

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;

        let _ = unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{SingleInstanceError, SingleInstanceGuard};

    #[test]
    fn rejects_a_second_owner_of_the_same_named_mutex() {
        let name = format!(r"Local\OpenEFB_Test_{}", std::process::id());
        let _first = SingleInstanceGuard::acquire(&name).expect("first mutex owner");
        let second = SingleInstanceGuard::acquire(&name);

        assert!(matches!(second, Err(SingleInstanceError::AlreadyRunning)));
    }
}
