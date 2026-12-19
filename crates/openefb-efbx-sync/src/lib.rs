//! The tool that syncs the catalogue of the applications of efbX.
//!
//! The local backend serves the catalogue of the applications of the account
//! from the document `apps.json` of its data root, and the catalogue of the
//! application store from `appstore.json`. This tool reads the catalogue of
//! the account of the original backend and writes the two documents down, so
//! that the client app sees the same home screen against the local backend as
//! it sees against the original one.
//!
//! The session of the original backend is the one that the installed efbX
//! keeps in `%APPDATA%\efbX\Settings.json`. When the backend refuses the
//! stored access code, the tool renews the session, and it writes the renewed
//! tokens back into the settings, the way the connector does.

use std::path::{Path, PathBuf};

use openefb_efbx_backend::{APP_STORE_FILE_NAME, CATALOGUE_FILE_NAME};
use serde_json::{Map, Value};

/// The origins and the folders that the tool reads.
#[derive(Debug, Clone)]
pub struct Options {
    /// The path of the settings of the installed efbX.
    pub settings_path: PathBuf,
    /// The origin of the session services of the original backend.
    pub auth_origin: String,
    /// The origin of the catalogue services of the original backend.
    pub php_origin: String,
    /// The stream of the catalogue of the account.
    pub stream: String,
    /// The data root of the local backend.
    pub data_root: PathBuf,
    /// Whether the renewed tokens are written back into the settings.
    pub persist_renewal: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            settings_path: default_settings_path(),
            auth_origin: "https://api2.efbx.io".to_owned(),
            php_origin: "https://efbx.io".to_owned(),
            stream: "public".to_owned(),
            data_root: openefb_efbx_backend::default_data_root(),
            persist_renewal: true,
        }
    }
}

/// The path of the settings of the installed efbX.
pub fn default_settings_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("efbX")
        .join("Settings.json")
}

/// What the tool did.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The user id of the account of the original backend.
    pub user_id: String,
    /// The number of the applications of the catalogue.
    pub apps: usize,
    /// The number of the entries of the order.
    pub order: usize,
    /// The number of the applications of the catalogue of the store.
    pub store_apps: usize,
    /// Whether the tool renewed the session of the original backend.
    pub renewed: bool,
    /// The path of the document of the catalogue.
    pub catalogue_path: PathBuf,
    /// The path of the document of the catalogue of the store.
    pub store_path: PathBuf,
}

/// The failures of the tool.
#[derive(Debug)]
pub enum SyncError {
    /// The settings of the installed efbX could not be read.
    Settings(std::io::Error),
    /// The settings do not name a session.
    NoSession,
    /// The original backend could not be reached or answered unexpectedly.
    Request(reqwest::Error),
    /// The original backend refused the session.
    Authentication(&'static str),
    /// The original backend answered a document that the tool cannot read.
    InvalidAnswer(&'static str),
    /// The documents could not be written.
    Write(std::io::Error),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Settings(error) => write!(
                formatter,
                "the settings of the installed efbX could not be read: {error}"
            ),
            Self::NoSession => write!(
                formatter,
                "the settings of the installed efbX name no session; \
                 sign in to efbX once and run the tool again"
            ),
            Self::Request(error) => {
                write!(formatter, "the original backend could not be read: {error}")
            }
            Self::Authentication(reason) => {
                write!(formatter, "the original backend refused the session: {reason}")
            }
            Self::InvalidAnswer(reason) => write!(
                formatter,
                "the original backend answered a document that cannot be read: {reason}"
            ),
            Self::Write(error) => write!(formatter, "the documents could not be written: {error}"),
        }
    }
}

impl std::error::Error for SyncError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Settings(error) | Self::Write(error) => Some(error),
            Self::Request(error) => Some(error),
            _ => None,
        }
    }
}

/// Syncs the catalogue of the applications of the original backend.
pub async fn run(options: &Options) -> Result<Outcome, SyncError> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(SyncError::Request)?;

    let settings = read_session(&options.settings_path)?;
    let mut access_code = settings.access_code;
    let mut refresh_token = settings.refresh_token;
    if access_code.is_empty() && refresh_token.is_empty() {
        return Err(SyncError::NoSession);
    }

    // The original refuses an access code that it has renewed already, so the
    // tool renews the session before it reads the catalogue.
    let mut renewed = false;
    if !is_valid(&client, &options.auth_origin, &access_code).await {
        let renewal = renew(
            &client,
            &options.auth_origin,
            &refresh_token,
            &access_code,
        )
        .await?;
        access_code = renewal.access_code;
        if let Some(token) = renewal.refresh_token {
            refresh_token = token;
        }
        renewed = true;
        if options.persist_renewal {
            persist_renewal(&options.settings_path, &access_code, &refresh_token)?;
        }
    }

    let user_id = validated_user_id(&client, &options.auth_origin, &access_code).await?;

    // The catalogue of the account of the original backend.
    let catalogue = client
        .get(format!(
            "{}/php/getUserApps.php",
            options.php_origin.trim_end_matches('/')
        ))
        .query(&[
            ("dataUserID", user_id.as_str()),
            ("stream", options.stream.as_str()),
            ("includeOrder", "1"),
        ])
        .bearer_auth(&access_code)
        .send()
        .await
        .map_err(SyncError::Request)?;
    if catalogue.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(SyncError::Authentication("the access code was refused"));
    }
    let revision = catalogue
        .headers()
        .get("x-efbx-app-order-revision")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|revision| !revision.is_empty())
        .map(str::to_owned);
    let body = catalogue.text().await.map_err(SyncError::Request)?;
    let document: Value = serde_json::from_str(body.trim_start_matches('\u{feff}').trim_start())
        .map_err(|_| SyncError::InvalidAnswer("the catalogue is not a JSON document"))?;

    // The catalogue of the store of the original backend. The original writes
    // three line breaks before the document.
    let store = client
        .get(format!(
            "{}/php/getAppStoreData.php",
            options.php_origin.trim_end_matches('/')
        ))
        .query(&[("stream", options.stream.as_str())])
        .bearer_auth(&access_code)
        .send()
        .await
        .map_err(SyncError::Request)?;
    let store_body = store.text().await.map_err(SyncError::Request)?;
    let store_document: Value =
        serde_json::from_str(store_body.trim_start())
            .map_err(|_| SyncError::InvalidAnswer("the catalogue of the store is not a document"))?;

    write_catalogue(&options.data_root, &document, revision)?;
    write_document(&options.data_root.join(APP_STORE_FILE_NAME), &store_document)?;

    let apps = document
        .get("apps")
        .and_then(Value::as_object)
        .map(Map::len)
        .unwrap_or(0);
    let order = document
        .get("appOrder")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let store_apps = store_document
        .get("apps")
        .and_then(Value::as_array)
        .map(Vec::len)
        .or_else(|| store_document.as_array().map(Vec::len))
        .unwrap_or(0);

    Ok(Outcome {
        user_id,
        apps,
        order,
        store_apps,
        renewed,
        catalogue_path: options.data_root.join(CATALOGUE_FILE_NAME),
        store_path: options.data_root.join(APP_STORE_FILE_NAME),
    })
}

/// The session that the settings of the installed efbX keep.
struct Settings {
    access_code: String,
    refresh_token: String,
}

/// Reads the session that the settings of the installed efbX keep.
fn read_session(path: &Path) -> Result<Settings, SyncError> {
    let bytes = std::fs::read(path).map_err(SyncError::Settings)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(|_| SyncError::NoSession)?;
    let root = document.get("root").and_then(Value::as_object);
    let read = |name: &str| {
        root.and_then(|root| root.get(name))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    Ok(Settings {
        access_code: read("accessCode"),
        refresh_token: read("refreshToken"),
    })
}

/// Whether the original backend accepts an access code.
async fn is_valid(client: &reqwest::Client, auth_origin: &str, code: &str) -> bool {
    if code.is_empty() {
        return false;
    }
    let Ok(answer) = client
        .get(format!(
            "{}/auth/validate.php",
            auth_origin.trim_end_matches('/')
        ))
        .query(&[("code", code), ("timeZone", "UTC")])
        .send()
        .await
    else {
        return false;
    };
    let Ok(document) = answer.json::<Value>().await else {
        return false;
    };
    document
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|status| status.eq_ignore_ascii_case("valid"))
}

/// The renewal of the session of the original backend.
struct Renewal {
    access_code: String,
    refresh_token: Option<String>,
}

/// Renews the session of the original backend.
async fn renew(
    client: &reqwest::Client,
    auth_origin: &str,
    refresh_token: &str,
    access_code: &str,
) -> Result<Renewal, SyncError> {
    if refresh_token.is_empty() {
        return Err(SyncError::Authentication("the session cannot be renewed"));
    }
    let answer = client
        .post(format!(
            "{}/auth/refreshTokens.php",
            auth_origin.trim_end_matches('/')
        ))
        .form(&[
            ("refresh_token", refresh_token),
            ("access_token", access_code),
        ])
        .send()
        .await
        .map_err(SyncError::Request)?;
    if !answer.status().is_success() {
        return Err(SyncError::Authentication("the session cannot be renewed"));
    }
    let body = answer.text().await.map_err(SyncError::Request)?;
    if body.trim() == "invalid" {
        return Err(SyncError::Authentication(
            "the refresh token of the session was refused",
        ));
    }
    let document: Value =
        serde_json::from_str(&body).map_err(|_| SyncError::InvalidAnswer("the renewal"))?;
    let access_code = document
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or(SyncError::InvalidAnswer("the renewal names no token"))?
        .to_owned();
    let refresh_token = document
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned);
    Ok(Renewal {
        access_code,
        refresh_token,
    })
}

/// Writes the renewed tokens back into the settings.
///
/// The original connector does the same after it renews the session, so the
/// installed efbX keeps working with the session that the tool renewed.
fn persist_renewal(path: &Path, access_code: &str, refresh_token: &str) -> Result<(), SyncError> {
    let bytes = std::fs::read(path).map_err(SyncError::Settings)?;
    let mut document: Value =
        serde_json::from_slice(&bytes).map_err(|_| SyncError::Settings(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the settings are not a JSON document",
        )))?;
    let Some(root) = document.get_mut("root").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if !access_code.is_empty() {
        root.insert("accessCode".to_owned(), Value::String(access_code.to_owned()));
    }
    if !refresh_token.is_empty() {
        root.insert(
            "refreshToken".to_owned(),
            Value::String(refresh_token.to_owned()),
        );
    }
    write_atomically(path, &document)
}

/// The user id of the account of the original backend.
async fn validated_user_id(
    client: &reqwest::Client,
    auth_origin: &str,
    access_code: &str,
) -> Result<String, SyncError> {
    let answer = client
        .get(format!(
            "{}/auth/validate.php",
            auth_origin.trim_end_matches('/')
        ))
        .query(&[("code", access_code), ("timeZone", "UTC")])
        .send()
        .await
        .map_err(SyncError::Request)?;
    let document: Value = answer.json().await.map_err(SyncError::Request)?;
    let user_id = document
        .get("userId")
        .or_else(|| document.get("userID"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if user_id.is_empty() {
        return Err(SyncError::InvalidAnswer("the validation names no user id"));
    }
    Ok(user_id)
}

/// Writes the document of the catalogue of the account.
fn write_catalogue(
    data_root: &Path,
    document: &Value,
    revision: Option<String>,
) -> Result<(), SyncError> {
    let mut catalogue = Map::new();
    catalogue.insert(
        "apps".to_owned(),
        document
            .get("apps")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new())),
    );
    catalogue.insert(
        "appOrder".to_owned(),
        document
            .get("appOrder")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
    );
    if let Some(revision) = revision {
        catalogue.insert("orderRevision".to_owned(), Value::String(revision));
    }
    write_atomically(&data_root.join(CATALOGUE_FILE_NAME), &Value::Object(catalogue))
}

/// Writes a JSON document through a temporary file and an atomic rename.
fn write_document(path: &Path, document: &Value) -> Result<(), SyncError> {
    write_atomically(path, document)
}

fn write_atomically(path: &Path, document: &Value) -> Result<(), SyncError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(SyncError::Write)?;
    let text = serde_json::to_vec_pretty(document).map_err(|_| {
        SyncError::Write(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "the document cannot be written",
        ))
    })?;
    let temporary = parent.join(format!(
        "{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "document".to_owned())
    ));
    std::fs::write(&temporary, &text).map_err(SyncError::Write)?;
    std::fs::rename(&temporary, path).map_err(SyncError::Write)?;
    Ok(())
}
