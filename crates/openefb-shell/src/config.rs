//! Configuration of the shell of efbX.
//!
//! The original connector reads a handful of settings from the environment of
//! the process: where the installed `efbFiles` tree lives, the address of the
//! OpenEFB cloud service and the folders that hold the shared settings file
//! and the device identity. The port keeps the same environment variables, but
//! gathers their defaults here so that a pilot can see at one place which
//! values the shell uses when the environment does not name them.
//!
//! A value that the environment leaves unset falls back to the default below,
//! so the shell keeps working without any variable set.

use std::net::SocketAddr;
use std::path::PathBuf;

/// The env var that selects the root of the installed `efbFiles` tree.
///
/// When unset, the shell looks beside the executable and below
/// `%LOCALAPPDATA%\OpenEFB\efbFiles`, exactly like the original connector.
pub const FRONTEND_ROOT_VARIABLE: &str = "OPENEFB_FRONTEND_ROOT";

/// The env var that selects the address of the OpenEFB cloud service.
///
/// When unset, Discord sign-in is not available and the shell warns at
/// startup, because an OpenEFB cloud service is required for it.
pub const CLOUD_ORIGIN_VARIABLE: &str = "OPENEFB_CLOUD_ORIGIN";

/// The env var that selects the root directory used for the shared settings
/// file and the device identity.
///
/// When set, both are stored below `$OPENEFB_APP_DATA_ROOT\efbX` instead of
/// `%APPDATA%\efbX` and `%LOCALAPPDATA%\efbX`. This lets a pilot run the
/// shell without it taking settings from localappdata.
pub const APP_DATA_ROOT_VARIABLE: &str = "OPENEFB_APP_DATA_ROOT";

/// The env var that selects the folder of the roaming application data.
pub const ROAMING_APP_DATA_VARIABLE: &str = "APPDATA";

/// The env var that selects the folder of the local application data.
pub const LOCAL_APP_DATA_VARIABLE: &str = "LOCALAPPDATA";

/// The port that the connector of efbX listens on.
///
/// The shell connects the window of efbX to this address.
pub const CONNECTOR_PORT: u16 = openefb_server::CONNECTOR_PORT;

/// The address that the connector of efbX listens on by default.
///
/// The shell binds the server to every interface on this port.
fn default_bind_addr() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], CONNECTOR_PORT))
}

/// The name of the directory that holds the shared settings file and the
/// device identity below the app data root.
const EFBX_DIRECTORY: &str = "efbX";

/// The name of the settings file of the connector.
const SETTINGS_FILE_NAME: &str = "Settings.json";

/// The configuration of the shell of efbX.
///
/// Every field defaults to the value that the shell uses when the matching
/// environment variable is unset. Build one with [`Config::from_env`] so that
/// the environment may override the defaults.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Config {
    /// The address that the connector of efbX listens on.
    pub bind_addr: SocketAddr,
    /// The root of the installed `efbFiles` tree, when the environment names
    /// one.
    pub frontend_root: Option<PathBuf>,
    /// The address of the OpenEFB cloud service, when the environment names
    /// one.
    pub cloud_origin: Option<String>,
    /// The root directory that holds the shared settings file and the device
    /// identity, when the environment names one.
    pub app_data_root: Option<PathBuf>,
    /// The folder of the roaming application data, used as the fallback for
    /// the shared settings file.
    pub roaming_app_data: Option<PathBuf>,
    /// The folder of the local application data, used as the fallback for the
    /// device identity.
    pub local_app_data: Option<PathBuf>,
}

impl Config {
    /// Reads the configuration from the environment.
    ///
    /// Every environment variable is optional: when it is unset or empty, the
    /// matching field keeps its default.
    pub fn from_env() -> Self {
        Self {
            bind_addr: default_bind_addr(),
            frontend_root: frontend_root_from_env(),
            cloud_origin: cloud_origin_from_env(),
            app_data_root: app_data_root_from_env(),
            roaming_app_data: app_data_folder_from_env(ROAMING_APP_DATA_VARIABLE),
            local_app_data: app_data_folder_from_env(LOCAL_APP_DATA_VARIABLE),
        }
    }

    /// The path of the settings file of the connector.
    ///
    /// It lives below `$OPENEFB_APP_DATA_ROOT\efbX\Settings.json` when the
    /// variable is set, otherwise below `%APPDATA%\efbX\Settings.json`.
    #[allow(dead_code)]
    pub fn settings_path(&self) -> PathBuf {
        let root = self
            .app_data_root
            .clone()
            .or_else(|| self.roaming_app_data.clone())
            .unwrap_or_else(|| PathBuf::from("efbX"));
        root.join(EFBX_DIRECTORY).join(SETTINGS_FILE_NAME)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind_addr: default_bind_addr(),
            frontend_root: None,
            cloud_origin: None,
            app_data_root: None,
            roaming_app_data: None,
            local_app_data: None,
        }
    }
}

/// Reads the root of the installed `efbFiles` tree from the environment.
///
/// When `OPENEFB_FRONTEND_ROOT` is unset or does not name a directory, the
/// shell falls back to an `efbFiles` sibling of the executable and then to
/// `%LOCALAPPDATA%\OpenEFB\efbFiles`, exactly like the original connector.
fn frontend_root_from_env() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os(FRONTEND_ROOT_VARIABLE) {
        let configured = PathBuf::from(configured);
        if configured.is_dir() {
            return Some(configured);
        }
    }

    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let sibling = directory.join("efbFiles");
            if sibling.is_dir() {
                return Some(sibling);
            }
        }
    }

    let local_app_data = std::env::var_os(LOCAL_APP_DATA_VARIABLE)?;
    let installed = PathBuf::from(local_app_data)
        .join("OpenEFB")
        .join("efbFiles");
    if installed.is_dir() {
        return Some(installed);
    }

    None
}

/// Reads the address of the OpenEFB cloud service from the environment.
fn cloud_origin_from_env() -> Option<String> {
    let origin = std::env::var(CLOUD_ORIGIN_VARIABLE).ok()?;
    let origin = origin.trim();
    if origin.is_empty() {
        return None;
    }
    Some(origin.to_owned())
}

/// Reads the root directory for the shared settings file and the device
/// identity from the environment.
fn app_data_root_from_env() -> Option<PathBuf> {
    std::env::var_os(APP_DATA_ROOT_VARIABLE).map(PathBuf::from)
}

/// Reads an application data folder from the environment.
fn app_data_folder_from_env(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};

    /// Serialises access to process-global environment variables so that the
    /// tests in this module never race with each other when run in parallel.
    static ENV_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_MUTEX
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap()
    }

    /// Holds an environment variable for the lifetime of the test and removes
    /// it again when dropped, so tests never leak variables into each other.
    struct EnvVar {
        variable: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVar {
        fn set(variable: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(variable);
            std::env::set_var(variable, value);
            Self { variable, previous }
        }

        fn remove(variable: &'static str) -> Self {
            let previous = std::env::var_os(variable);
            std::env::remove_var(variable);
            Self { variable, previous }
        }
    }

    impl Drop for EnvVar {
        fn drop(&mut self) {
            match &self.previous {
                Some(previous) => std::env::set_var(self.variable, previous),
                None => std::env::remove_var(self.variable),
            }
        }
    }

    /// Points `LOCALAPPDATA` at an empty temporary directory so that the
    /// `efbFiles` fallback of `frontend_root_from_env` finds nothing.
    fn empty_local_app_data() -> EnvVar {
        let directory = std::env::temp_dir().join(format!(
            "openefb-config-test-localappdata-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&directory);
        EnvVar::set(LOCAL_APP_DATA_VARIABLE, directory.to_str().unwrap())
    }

    #[test]
    fn defaults_without_environment() {
        let _lock = env_lock();
        let _cleanup = EnvVar::remove(FRONTEND_ROOT_VARIABLE);
        let _cleanup = EnvVar::remove(CLOUD_ORIGIN_VARIABLE);
        let _cleanup = EnvVar::remove(APP_DATA_ROOT_VARIABLE);
        let _local_app_data = empty_local_app_data();
        let config = Config::from_env();
        assert_eq!(config.bind_addr, default_bind_addr());
        assert_eq!(config.frontend_root, None);
        assert_eq!(config.cloud_origin, None);
        assert_eq!(config.app_data_root, None);
    }

    #[test]
    fn frontend_root_is_honoured() {
        let _lock = env_lock();
        let directory = std::env::temp_dir().join("openefb-config-test-frontend");
        let _ = std::fs::create_dir_all(&directory);
        let _cleanup = EnvVar::set(FRONTEND_ROOT_VARIABLE, directory.to_str().unwrap());
        let config = Config::from_env();
        assert_eq!(config.frontend_root.as_deref(), Some(directory.as_path()));
    }

    #[test]
    fn empty_frontend_root_is_ignored() {
        let _lock = env_lock();
        let _cleanup = EnvVar::set(FRONTEND_ROOT_VARIABLE, "");
        let _local_app_data = empty_local_app_data();
        let config = Config::from_env();
        assert_eq!(config.frontend_root, None);
    }

    #[test]
    fn nonexistent_frontend_root_falls_back_to_none() {
        let _lock = env_lock();
        let _cleanup =
            EnvVar::set(FRONTEND_ROOT_VARIABLE, "C:\\this-path-does-not-exist");
        let _local_app_data = empty_local_app_data();
        let config = Config::from_env();
        assert_eq!(config.frontend_root, None);
    }

    #[test]
    fn cloud_origin_is_honoured() {
        let _lock = env_lock();
        let _cleanup = EnvVar::set(CLOUD_ORIGIN_VARIABLE, "https://cloud.example.com/");
        let config = Config::from_env();
        assert_eq!(
            config.cloud_origin.as_deref(),
            Some("https://cloud.example.com/")
        );
    }

    #[test]
    fn empty_cloud_origin_is_ignored() {
        let _lock = env_lock();
        let _cleanup = EnvVar::set(CLOUD_ORIGIN_VARIABLE, "   ");
        let config = Config::from_env();
        assert_eq!(config.cloud_origin, None);
    }

    #[test]
    fn settings_path_uses_app_data_root() {
        let _lock = env_lock();
        let directory = std::env::temp_dir().join("openefb-config-test-appdata");
        let _ = std::fs::create_dir_all(&directory);
        let _cleanup = EnvVar::set(APP_DATA_ROOT_VARIABLE, directory.to_str().unwrap());
        let config = Config::from_env();
        assert_eq!(
            config.settings_path(),
            directory.join("efbX").join("Settings.json")
        );
    }
}
