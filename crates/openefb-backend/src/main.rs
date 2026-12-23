//! The `openefb-backend` binary — a self-hostable replacement for the efbX cloud.

use openefb_backend::{default_local_apps_dir, run, Config};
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

    let bind_address: SocketAddr = std::env::var("OPENEFB_BACKEND_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8080".to_owned())
        .parse()
        .expect("OPENEFB_BACKEND_BIND must be a socket address");

    let database_path = std::env::var("OPENEFB_BACKEND_DATABASE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| dirs_next_cache_dir().join("openefb-backend.sqlite"));

    let operator_credential = match std::env::var_os("OPENEFB_BACKEND_OPERATOR_CREDENTIAL") {
        Some(value) if value.is_empty() => None,
        Some(value) => Some(std::path::PathBuf::from(value)),
        None => Some(dirs_next_cache_dir().join("operator-credential.json")),
    };

    let operator_validate_url = std::env::var("OPENEFB_BACKEND_VALIDATE_URL")
        .unwrap_or_else(|_| "https://api2.efbx.io/auth/validate.php".to_owned());

    let operator_refresh_url = std::env::var("OPENEFB_BACKEND_REFRESH_URL")
        .unwrap_or_else(|_| "https://api2.efbx.io/auth/refreshTokens.php".to_owned());

    let local_apps = match std::env::var_os("OPENEFB_BACKEND_LOCAL_APPS") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => default_local_apps_dir(),
    };

    let navigraph_client_id = std::env::var("OPENEFB_BACKEND_NAVIGRAPH_CLIENT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let navigraph_client_secret = std::env::var("OPENEFB_BACKEND_NAVIGRAPH_CLIENT_SECRET")
        .ok()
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
    };

    run(config).await
}

/// Falls back to a cache directory when the `dirs` crate is not available.
fn dirs_next_cache_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return std::path::PathBuf::from(dir).join("OpenEFB");
    }
    if let Ok(dir) = std::env::var("APPDATA") {
        return std::path::PathBuf::from(dir).join("OpenEFB");
    }
    std::path::PathBuf::from(".")
}
