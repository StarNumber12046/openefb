//! The `openefb-backend` binary — a self-hostable replacement for the efbX cloud.

use openefb_backend::{default_local_apps_dir, run, Config};
use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use tracing_subscriber::{EnvFilter, FmtSubscriber};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let subscriber = FmtSubscriber::builder()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .finish();
    tracing::subscriber::set_global_default(subscriber)?;

    let config_path = std::env::var_os("OPENEFB_BACKEND_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs_next_cache_dir().join("openefb-backend.json"));
    let file_config = if config_path.is_file() {
        serde_json::from_slice::<FileConfig>(&std::fs::read(&config_path)?)?
    } else {
        FileConfig::default()
    };

    let bind_address: SocketAddr = env_value("OPENEFB_BACKEND_BIND")
        .or(file_config.bind_address)
        .unwrap_or_else(|| "127.0.0.1:9877".to_owned())
        .parse()
        .expect("OPENEFB_BACKEND_BIND must be a socket address");

    let database_path = env_value("OPENEFB_BACKEND_DATABASE")
        .or(file_config.database_path)
        .map(expand_local_appdata)
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs_next_cache_dir().join("openefb-backend.sqlite"));

    let file_operator_credential = file_config
        .operator_credential
        .map(|value| (!value.is_empty()).then(|| PathBuf::from(expand_local_appdata(value))))
        .unwrap_or_else(|| Some(dirs_next_cache_dir().join("operator-credential.json")));
    let operator_credential = env_value("OPENEFB_BACKEND_OPERATOR_CREDENTIAL")
        .map(|value| (!value.is_empty()).then(|| PathBuf::from(expand_local_appdata(value))))
        .unwrap_or(file_operator_credential);

    let operator_validate_url = env_value("OPENEFB_BACKEND_VALIDATE_URL")
        .or(file_config.operator_validate_url)
        .unwrap_or_else(|| "https://api2.efbx.io/auth/validate.php".to_owned());

    let operator_refresh_url = env_value("OPENEFB_BACKEND_REFRESH_URL")
        .or(file_config.operator_refresh_url)
        .unwrap_or_else(|| "https://api2.efbx.io/auth/refreshTokens.php".to_owned());

    let local_apps = env_value("OPENEFB_BACKEND_LOCAL_APPS")
        .or(file_config.local_apps)
        .filter(|value| !value.is_empty())
        .map(expand_local_appdata)
        .map(PathBuf::from)
        .unwrap_or_else(default_local_apps_dir);

    let navigraph_client_id = env_value("OPENEFB_BACKEND_NAVIGRAPH_CLIENT_ID")
        .or(file_config.navigraph_client_id)
        .filter(|value| !value.trim().is_empty());
    let navigraph_client_secret = env_value("OPENEFB_BACKEND_NAVIGRAPH_CLIENT_SECRET")
        .or(file_config.navigraph_client_secret)
        .filter(|value| !value.trim().is_empty());
    let windy_api_key = env_value("OPENEFB_BACKEND_WINDY_API_KEY")
        .or(file_config.windy_api_key)
        .filter(|value| !value.trim().is_empty());

    let config = Config {
        bind_address,
        database_path,
        operator_credential,
        operator_validate_url,
        operator_refresh_url,
        local_apps,
        navigraph_client_id,
        navigraph_client_secret,
        windy_api_key,
    };

    run(config).await
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileConfig {
    bind_address: Option<String>,
    database_path: Option<String>,
    operator_credential: Option<String>,
    operator_validate_url: Option<String>,
    operator_refresh_url: Option<String>,
    local_apps: Option<String>,
    navigraph_client_id: Option<String>,
    navigraph_client_secret: Option<String>,
    windy_api_key: Option<String>,
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn expand_local_appdata(value: String) -> String {
    let local_app_data = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| dirs_next_cache_dir().to_string_lossy().into_owned());
    value.replace("%LOCALAPPDATA%", &local_app_data)
}

/// Returns the platform cache directory used by the backend.
fn dirs_next_cache_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return std::path::PathBuf::from(dir).join("OpenEFB");
    }
    if let Ok(dir) = std::env::var("APPDATA") {
        return std::path::PathBuf::from(dir).join("OpenEFB");
    }
    #[cfg(target_os = "windows")]
    {
        return std::path::PathBuf::from(".").join("OpenEFB");
    }
    #[cfg(not(target_os = "windows"))]
    {
        let cache_dir = std::env::var_os("XDG_CACHE_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(std::path::PathBuf::from)
                    .map(|home| home.join(".cache"))
            })
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        cache_dir.join("openefb")
    }
}
