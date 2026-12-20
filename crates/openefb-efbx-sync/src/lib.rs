//! The tool that syncs the catalogue of the applications of efbX.
//!
//! The local backend serves the catalogue of the applications of the account
//! from the document `apps.json` of its data root, and the catalogue of the
//! application store from `appstore.json`. This tool reads the catalogue of
//! the account of the original backend and writes the two documents down, so
//! that the client app sees the same home screen against the local backend as
//! it sees against the original one.
//!
//! The tool keeps the session of the original backend in the document
//! `auth.json` of the data root, so the session of the installed efbX in
//! `%APPDATA%\efbX\Settings.json` stays untouched: testing efbX renews that
//! session, and the tool keeps working with the session of its own document.
//! When the tool runs for the first time, it seeds `auth.json` from the
//! settings of the installed efbX.

use std::path::{Path, PathBuf};

use openefb_efbx_backend::{store::user_catalogue_path, APP_STORE_FILE_NAME, CATALOGUE_FILE_NAME};
use serde_json::{Map, Value};

/// The name of the document that holds the session of the tool.
pub const AUTH_FILE_NAME: &str = "auth.json";

/// The origins and the folders that the tool reads.
#[derive(Debug, Clone)]
pub struct Options {
    /// The document that holds the session of the tool.
    ///
    /// The document is read and written by the tool. When it is not named,
    /// the tool uses `auth.json` of the data root.
    pub auth_path: Option<PathBuf>,
    /// The settings of the installed efbX, from which the session is seeded
    /// when the document of the tool does not exist yet.
    pub settings_path: PathBuf,
    /// The origin of the session services of the original backend.
    pub auth_origin: String,
    /// The origin of the catalogue services of the original backend.
    pub php_origin: String,
    /// The stream of the catalogue of the account.
    pub stream: String,
    /// The data root of the local backend.
    pub data_root: PathBuf,
    /// The user id of the account of the local backend to write the
    /// catalogue for.
    ///
    /// When it is not named, the tool derives the user id from the session of
    /// the tool: the refresh token of `auth.json` is matched against
    /// `accounts.json` of the data root. The option overrides the derivation.
    pub user_id: Option<String>,
    /// Whether the renewed tokens are written back into the session document.
    pub persist_renewal: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            auth_path: None,
            settings_path: default_settings_path(),
            auth_origin: "https://api2.efbx.io".to_owned(),
            php_origin: "https://efbx.io".to_owned(),
            stream: "public".to_owned(),
            data_root: openefb_efbx_backend::default_data_root(),
            user_id: None,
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

/// The path of the document that holds the session of the tool.
pub fn default_auth_path(data_root: &Path) -> PathBuf {
    data_root.join(AUTH_FILE_NAME)
}

/// What the tool did.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The user id of the account of the local backend the catalogue was
    /// written for.
    pub user_id: String,
    /// The number of the applications of the catalogue.
    pub apps: usize,
    /// The number of the entries of the order.
    pub order: usize,
    /// The number of the applications of the catalogue of the store.
    pub store_apps: usize,
    /// Whether the tool renewed the session of the original backend.
    pub renewed: bool,
    /// The document that holds the session that the tool uses.
    pub session_path: PathBuf,
    /// The path of the document of the catalogue.
    pub catalogue_path: PathBuf,
    /// The path of the document of the catalogue of the store.
    pub store_path: PathBuf,
}

/// The failures of the tool.
#[derive(Debug)]
pub enum SyncError {
    /// A document of the tool could not be read.
    Read(std::io::Error),
    /// No document names a session.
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
            Self::Read(error) => {
                write!(
                    formatter,
                    "a document of the tool could not be read: {error}"
                )
            }
            Self::NoSession => write!(
                formatter,
                "no document names a session; sign in to efbX once and run the tool again"
            ),
            Self::Request(error) => {
                write!(formatter, "the original backend could not be read: {error}")
            }
            Self::Authentication(reason) => {
                write!(
                    formatter,
                    "the original backend refused the session: {reason}"
                )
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
            Self::Read(error) | Self::Write(error) => Some(error),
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

    // The session lives in the document of the tool, and the settings of the
    // installed efbX seed it. Testing efbX renews the session of the
    // settings, so the tool falls back to it when its own session is refused.
    let auth_path = match &options.auth_path {
        Some(path) => path.clone(),
        None => default_auth_path(&options.data_root),
    };
    let session_file = SessionFile::at(auth_path.clone());
    if !session_file.exists() {
        let settings = SessionFile::at(options.settings_path.clone());
        if let Some(session) = settings.read()? {
            session_file.write(&session)?;
        }
    }

    let original_access_code = session_file
        .read()?
        .map(|read| read.access_code)
        .unwrap_or_default();
    let mut session = session_file.read()?.ok_or(SyncError::NoSession)?;
    let mut renewed = false;
    if let Err(error) = working_session(&client, &options.auth_origin, &mut session).await {
        // The session of the tool was refused. The settings of the installed
        // efbX may carry a newer session.
        let settings = SessionFile::at(options.settings_path.clone());
        let Some(mut fallback) = settings.read()? else {
            return Err(error);
        };
        working_session(&client, &options.auth_origin, &mut fallback).await?;
        session = fallback;
        renewed = true;
    } else if session.access_code != original_access_code {
        // The session of the tool was accepted after a renewal.
        renewed = true;
    }

    let user_id = validated_user_id(&client, &options.auth_origin, &session.access_code).await?;

    // The catalogue is written for the account of the local backend, not for
    // the account of the original backend. The user id of the local account is
    // derived from the session of the tool (the refresh token of `auth.json`
    // matched against `accounts.json`), or overridden with `--user`.
    let local_user_id = options
        .user_id
        .clone()
        .or_else(|| local_user_id(&options.data_root, &auth_path));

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
        .bearer_auth(&session.access_code)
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
        .bearer_auth(&session.access_code)
        .send()
        .await
        .map_err(SyncError::Request)?;
    let store_body = store.text().await.map_err(SyncError::Request)?;
    let store_document: Value = serde_json::from_str(store_body.trim_start())
        .map_err(|_| SyncError::InvalidAnswer("the catalogue of the store is not a document"))?;

    // The session that the tool used is kept in its own document, so testing
    // efbX cannot take it away.
    if options.persist_renewal {
        session_file.write(&session)?;
    }

    // The catalogue of the account is written into the per-user document of
    // the local account. The catalogue of the store stays global.
    let catalogue_path = local_user_id
        .as_deref()
        .map(|user_id| user_catalogue_path(&options.data_root, user_id))
        .unwrap_or_else(|| options.data_root.join(CATALOGUE_FILE_NAME));
    write_catalogue(&catalogue_path, &document, revision)?;
    write_document(
        &options.data_root.join(APP_STORE_FILE_NAME),
        &store_document,
    )?;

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
        user_id: local_user_id.clone().unwrap_or_else(|| user_id.clone()),
        apps,
        order,
        store_apps,
        renewed,
        session_path: session_file.path,
        catalogue_path,
        store_path: options.data_root.join(APP_STORE_FILE_NAME),
    })
}

/// Whether the original backend accepts the session.
///
/// A refused access code is renewed with the refresh token of the session.
async fn working_session(
    client: &reqwest::Client,
    auth_origin: &str,
    session: &mut Session,
) -> Result<(), SyncError> {
    if is_valid(client, auth_origin, &session.access_code).await {
        return Ok(());
    }
    let renewal = renew(
        client,
        auth_origin,
        &session.refresh_token,
        &session.access_code,
    )
    .await?;
    session.access_code = renewal.access_code;
    if let Some(token) = renewal.refresh_token {
        session.refresh_token = token;
    }
    Ok(())
}

/// The session of the account of the original backend.
#[derive(Debug, Clone, Default)]
struct Session {
    access_code: String,
    refresh_token: String,
}

impl Session {
    fn is_empty(&self) -> bool {
        self.access_code.is_empty() && self.refresh_token.is_empty()
    }
}

/// The document that holds the session of the tool.
struct SessionFile {
    path: PathBuf,
}

impl SessionFile {
    /// The document at the path that the caller named.
    fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// Whether the document exists.
    fn exists(&self) -> bool {
        self.path.is_file()
    }

    /// Reads the session that the document keeps.
    ///
    /// The document of the tool names the session at its root, and the
    /// settings of the installed efbX wrap it in a `root` member. A missing
    /// document is no session at all.
    fn read(&self) -> Result<Option<Session>, SyncError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(SyncError::Read(error)),
        };
        let document: Value = serde_json::from_slice(&bytes).map_err(|_| {
            SyncError::Read(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is not a JSON document", self.path.display()),
            ))
        })?;
        // The settings of the installed efbX wrap the session in a `root`
        // member, and the document of the tool names it at its root.
        let empty = Map::new();
        let root = document
            .get("root")
            .and_then(Value::as_object)
            .or_else(|| document.as_object())
            .unwrap_or(&empty);
        let read = |name: &str| {
            root.get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let session = Session {
            access_code: read("accessCode"),
            refresh_token: read("refreshToken"),
        };
        if session.is_empty() {
            return Ok(None);
        }
        Ok(Some(session))
    }

    /// Writes the session into the document.
    fn write(&self, session: &Session) -> Result<(), SyncError> {
        let mut map = Map::new();
        map.insert(
            "accessCode".to_owned(),
            Value::String(session.access_code.clone()),
        );
        map.insert(
            "refreshToken".to_owned(),
            Value::String(session.refresh_token.clone()),
        );
        write_atomically(&self.path, &Value::Object(map))
    }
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

/// Writes the document of the catalogue of the account into the per-user
/// document that the caller named.
fn write_catalogue(
    path: &Path,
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
    write_atomically(path, &Value::Object(catalogue))
}

/// The user id of the account of the local backend to write the catalogue
/// for.
///
/// The refresh token of the session of the tool (`auth.json`) is matched
/// against the accounts of `accounts.json` of the data root. When several
/// accounts share the refresh token, the first match wins.
fn local_user_id(data_root: &Path, auth_path: &Path) -> Option<String> {
    let session = match SessionFile::at(auth_path.to_path_buf()).read() {
        Ok(Some(session)) => session,
        _ => return None,
    };
    let refresh_token = session.refresh_token.trim();
    if refresh_token.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(data_root.join("accounts.json")).ok()?;
    let accounts: Value = serde_json::from_str(&text).ok()?;
    let map = accounts.as_object()?;
    for (_code, account) in map {
        let account = account.as_object()?;
        if account.get("refreshToken").and_then(Value::as_str) == Some(refresh_token) {
            return account
                .get("userId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|user_id| !user_id.is_empty())
                .map(str::to_owned);
        }
    }
    None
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
