//! The `openefb-backend` binary — a self-hostable replacement for the efbX cloud.

use openefb_backend::{run, Config};
use std::net::SocketAddr;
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

    let operator_credential = std::env::var_os("OPENEFB_BACKEND_OPERATOR_CREDENTIAL")
        .map(std::path::PathBuf::from);

    let config = Config {
        bind_address,
        database_path,
        operator_credential,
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
