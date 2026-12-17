//! The local data of the WF2024 application.
//!
//! The original connector keeps an encrypted SQLite database in the folder
//! `Data` of its installation. The database holds the register of the
//! aircraft and five documents of the application. The connector decrypts
//! the database when it reads it for the first time and keeps it in memory,
//! so that the frontend may read the register and the documents without
//! waiting for the decryption again.
//!
//! The two routes of the local data are:
//!
//! - `GET /efbx/wf2024/aircraft` looks the registration of an aircraft up in
//!   the register and asks the service of JetLog when the register does not
//!   know the aircraft,
//! - `GET /efbx/wf2024/data/*` publishes one of the documents of the
//!   application.
//!
//! The two other routes of the application, `GET
//! /efbx/wf2024/vatsim-history/manifest.json` and `GET
//! /efbx/wf2024/vatsim-history/chunks/*`, relay the history of VATSIM that
//! efbX itself serves, so they wait for the replacement of the origin.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::Client;
use rusqlite::Connection;
use serde_json::{json, Value};

use super::AppState;

/// The key of the encrypted database of the application.
///
/// The original keeps the key in its assembly.
const DATABASE_KEY: &str = "LsX/kKWOh5ZZ+lQPHIBeNYmZqFC8qtPEmGj6oRikaiQ=";

/// The name of the folder that holds the database and the name of the file.
///
/// The original reads the database out of the folder `data` below the folder
/// of its assembly.
const DATABASE_FOLDER: &str = "Data";

/// The name of the file of the database.
const DATABASE_FILE: &str = "wf.dat";

/// The service that holds the register of the aircraft of JetLog.
///
/// The original asks the service with the key of efbX and with the
/// registration of the aircraft.
const JETLOG_URL: &str =
    "https://jetlogapp.com/api.php?api_key=jetlog_live_5798d3da71428a6009a382ef&reg=";

/// The time that the client waits for the service of JetLog.
const JETLOG_TIMEOUT: Duration = Duration::from_secs(15);

/// The largest answer of the service of JetLog.
const JETLOG_LIMIT: usize = 1_048_576;

/// One aircraft of the register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Aircraft {
    /// The registration of the aircraft.
    pub(crate) reg_no: String,
    /// The code of the manufacturer of the aircraft.
    pub(crate) manufacturer_icao: Option<String>,
    /// The type of the aircraft.
    pub(crate) model: Option<String>,
    /// The day on which the aircraft was registered.
    pub(crate) registered_date: Option<String>,
    /// The serial number of the aircraft.
    pub(crate) serial_no: Option<String>,
    /// The type code of the aircraft.
    pub(crate) aircraft_icao: Option<String>,
    /// The source of the answer.
    pub(crate) source: &'static str,
}

impl Aircraft {
    /// The answer of the route for this aircraft.
    fn payload(&self) -> Value {
        json!({
            "regNo": self.reg_no,
            "manufacturerIcao": self.manufacturer_icao,
            "model": self.model,
            "registeredDate": self.registered_date,
            "serialNo": self.serial_no,
            "aircraftIcao": self.aircraft_icao,
            "source": self.source,
        })
    }

    /// The type code of the aircraft in upper case.
    fn aircraft_icao(&self) -> String {
        self.aircraft_icao
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_uppercase()
    }
}

/// The memory that the local data of WF2024 use.
///
/// The original publishes the same numbers in the section of the database of
/// WF2024 of its diagnostics of the memory.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Wf2024Diagnostics {
    /// Whether the decrypted database is open.
    pub loaded_in_memory: bool,
    /// The number of the bytes of the encrypted database.
    pub encrypted_file_bytes: u64,
}

/// The failure of a read of the local data.
#[derive(Debug)]
pub(crate) enum Wf2024Error {
    /// The database is not installed.
    Missing {
        /// The path of the database.
        path: PathBuf,
        /// The detail of the failure.
        detail: String,
    },
    /// The database cannot be read or decrypted.
    Unreadable {
        /// The path of the database.
        path: PathBuf,
        /// The detail of the failure.
        detail: String,
    },
    /// The database does not answer the question.
    Query(rusqlite::Error),
}

impl Wf2024Error {
    /// The detail of the failure.
    ///
    /// The original names the detail of a missing database in the answer of
    /// the route and writes the other failures into its log.
    fn detail(&self) -> String {
        match self {
            Wf2024Error::Missing { detail, .. } => detail.clone(),
            Wf2024Error::Unreadable { detail, .. } => detail.clone(),
            Wf2024Error::Query(error) => error.to_string(),
        }
    }

    /// The path of the database.
    fn path(&self) -> Option<&Path> {
        match self {
            Wf2024Error::Missing { path, .. } | Wf2024Error::Unreadable { path, .. } => {
                Some(path.as_path())
            }
            Wf2024Error::Query(_) => None,
        }
    }
}

/// The store of the local data of the application.
///
/// The original keeps the decrypted database in a connection of its own and
/// shares it with every reader. The port keeps the same connection and
/// opens it when the first reader asks for it.
pub(crate) struct Wf2024Store {
    /// The path of the encrypted database.
    asset_path: RwLock<Option<PathBuf>>,
    /// The connection of the decrypted database.
    database: Mutex<Option<Connection>>,
    /// The client of the service of JetLog.
    client: Client,
    /// The address of the service of JetLog.
    jetlog_url: RwLock<String>,
}

impl Wf2024Store {
    /// Builds the store of the local data.
    pub(crate) fn new(asset_path: Option<PathBuf>) -> Self {
        Self {
            asset_path: RwLock::new(asset_path),
            database: Mutex::new(None),
            client: Client::builder()
                .timeout(JETLOG_TIMEOUT)
                .build()
                .unwrap_or_default(),
            jetlog_url: RwLock::new(JETLOG_URL.to_owned()),
        }
    }

    /// Selects the path of the encrypted database.
    pub(crate) fn set_asset_path(&self, path: Option<PathBuf>) {
        if let Ok(mut configured) = self.asset_path.write() {
            *configured = path;
            // The original loads the database again when the installation
            // changes.
            if let Ok(mut database) = self.database.lock() {
                *database = None;
            }
        }
    }

    /// Selects the address of the service of JetLog.
    pub(crate) fn set_jetlog_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.jetlog_url.write() {
            *configured = url.unwrap_or_else(|| JETLOG_URL.to_owned());
        }
    }

    /// The memory that the local data use.
    ///
    /// The original publishes the same numbers in the section of the database
    /// of WF2024 of its diagnostics of the memory.
    pub(crate) fn diagnostics(&self) -> Wf2024Diagnostics {
        let loaded_in_memory = self
            .database
            .lock()
            .ok()
            .is_some_and(|database| database.is_some());
        let encrypted_file_bytes = self
            .asset_path
            .read()
            .ok()
            .and_then(|path| path.clone())
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|metadata| metadata.len())
            .unwrap_or_default();
        Wf2024Diagnostics {
            loaded_in_memory,
            encrypted_file_bytes,
        }
    }

    /// Reads an aircraft of the register.
    pub(crate) fn aircraft(&self, registration: &str) -> Result<Option<Aircraft>, Wf2024Error> {
        self.with_database(|connection| {
            let mut statement = connection.prepare(
                "SELECT reg_no, manufacturer_icao, model, registered_date, serial_no, aircraft_icao \
                 FROM aircraft WHERE registration_key = ?1 LIMIT 1",
            )?;
            let mut rows = statement.query([registration])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            Ok(Some(Aircraft {
                reg_no: row.get(0)?,
                manufacturer_icao: row.get(1)?,
                model: row.get(2)?,
                registered_date: row.get(3)?,
                serial_no: row.get(4)?,
                aircraft_icao: row.get(5)?,
                source: "local",
            }))
        })
    }

    /// Reads a document of the application.
    ///
    /// The document is the pair of its JSON and of its entity tag.
    pub(crate) fn resource(&self, key: &str) -> Result<Option<(String, String)>, Wf2024Error> {
        self.with_database(|connection| {
            let mut statement = connection
                .prepare("SELECT json, etag FROM resources WHERE resource_key = ?1 LIMIT 1")?;
            let mut rows = statement.query([key])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            Ok(Some((row.get(0)?, row.get(1)?)))
        })
    }

    /// Asks the service of JetLog for an aircraft.
    ///
    /// The original asks the service with the registration in lower case and
    /// refuses an answer that names another aircraft or another type.
    pub(crate) async fn jetlog_aircraft(
        &self,
        registration: &str,
        expected_aircraft_icao: &str,
    ) -> Option<Aircraft> {
        let url = format!(
            "{}{}",
            self.jetlog_url(),
            escape_data(&registration.to_lowercase())
        );
        let response = self.client.get(url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let bytes = response.bytes().await.ok()?;
        if bytes.len() > JETLOG_LIMIT {
            return None;
        }
        let payload: Value = serde_json::from_slice(&bytes).ok()?;

        let success = payload
            .get("status")
            .and_then(Value::as_str)
            .map(|status| status.eq_ignore_ascii_case("success"))
            .unwrap_or(false);
        if !success {
            return None;
        }
        let data = payload.get("data")?.as_object()?;

        let returned_registration = data
            .get("REGISTRATION")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let returned_icao = data
            .get("Aircraft ICAO")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_uppercase();
        if normalize_registration(&returned_registration) != registration {
            return None;
        }
        if !expected_aircraft_icao.is_empty() && returned_icao != expected_aircraft_icao {
            return None;
        }

        Some(Aircraft {
            reg_no: returned_registration,
            manufacturer_icao: None,
            model: data
                .get("AIRCRAFT")
                .and_then(Value::as_str)
                .map(|model| model.trim().to_owned()),
            registered_date: None,
            serial_no: data
                .get("MSN")
                .and_then(Value::as_str)
                .map(|serial| serial.trim().to_owned()),
            aircraft_icao: Some(returned_icao),
            source: "jetlog",
        })
    }

    /// The address of the service of JetLog.
    fn jetlog_url(&self) -> String {
        self.jetlog_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| JETLOG_URL.to_owned())
    }

    /// Runs a question against the database.
    ///
    /// The original opens the database once and keeps it open, so that the
    /// readers share the same connection.
    fn with_database<T>(
        &self,
        action: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, Wf2024Error> {
        let mut guard = self.database.lock().map_err(|_| Wf2024Error::Unreadable {
            path: PathBuf::new(),
            detail: "The lock of the database was poisoned.".to_owned(),
        })?;
        if guard.is_none() {
            let connection = self.open_database()?;
            *guard = Some(connection);
        }
        let connection = guard.as_ref().expect("the connection of the database");
        action(connection).map_err(Wf2024Error::Query)
    }

    /// Decrypts the database and opens it in memory.
    fn open_database(&self) -> Result<Connection, Wf2024Error> {
        let path = self
            .asset_path
            .read()
            .ok()
            .and_then(|path| path.clone())
            .ok_or_else(|| Wf2024Error::Missing {
                path: PathBuf::new(),
                detail: "Encrypted database asset is not installed.".to_owned(),
            })?;

        let bytes = std::fs::read(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Wf2024Error::Missing {
                    path: path.clone(),
                    detail: "Encrypted database asset is not installed.".to_owned(),
                }
            } else {
                Wf2024Error::Unreadable {
                    path: path.clone(),
                    detail: error.to_string(),
                }
            }
        })?;

        let plaintext =
            decrypt_database_asset(&bytes).map_err(|detail| Wf2024Error::Unreadable {
                path: path.clone(),
                detail,
            })?;
        if !plaintext.starts_with(b"SQLite format 3\0") {
            return Err(Wf2024Error::Unreadable {
                path,
                detail: "Decrypted database asset has an invalid SQLite header.".to_owned(),
            });
        }

        let size = plaintext.len();
        let mut connection = Connection::open_in_memory().map_err(Wf2024Error::Query)?;
        connection
            .deserialize_read_exact(rusqlite::MAIN_DB, Cursor::new(plaintext), size, true)
            .map_err(Wf2024Error::Query)?;
        connection
            .execute_batch("PRAGMA query_only=ON;")
            .map_err(Wf2024Error::Query)?;
        Ok(connection)
    }
}

/// Decrypts the database of the application.
///
/// The original reads the first sixteen bytes of the file as the vector of
/// the cipher and decrypts the rest with AES in the mode of the blocks with
/// the padding of PKCS7.
fn decrypt_database_asset(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() < 32 {
        return Err("Encrypted database asset is too small.".to_owned());
    }
    let key = BASE64
        .decode(DATABASE_KEY)
        .map_err(|_| "The key of the database is not valid.".to_owned())?;
    let (iv, body) = bytes.split_at(16);
    let mut buffer = body.to_vec();
    let decryptor = cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, iv)
        .map_err(|_| "The key or the vector of the database is not valid.".to_owned())?;
    let plaintext = decryptor
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_| "Encrypted database asset could not be decrypted.".to_owned())?;
    Ok(plaintext.to_vec())
}

/// Finds the database of the application.
///
/// The original reads the database out of the folder of its assembly. The
/// port looks at the folder of the installed application first, because that
/// is the folder of the installation of efbX.
pub(crate) fn asset_path(frontend_root: Option<&Path>) -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(root) = frontend_root {
        if let Some(parent) = root.parent() {
            candidates.push(parent.join(DATABASE_FOLDER).join(DATABASE_FILE));
        }
        candidates.push(root.join(DATABASE_FOLDER).join(DATABASE_FILE));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            candidates.push(directory.join(DATABASE_FOLDER).join(DATABASE_FILE));
        }
    }
    for variable in ["ProgramFiles", "ProgramW6432"] {
        let Some(program_files) = std::env::var_os(variable) else {
            continue;
        };
        candidates.push(
            PathBuf::from(program_files)
                .join("efbX")
                .join(DATABASE_FOLDER)
                .join(DATABASE_FILE),
        );
    }

    candidates
        .iter()
        .find(|candidate| candidate.is_file())
        .cloned()
        .unwrap_or_else(|| {
            candidates
                .into_iter()
                .next()
                .unwrap_or_else(|| PathBuf::from(DATABASE_FILE))
        })
}

/// The response of `GET /efbx/wf2024/aircraft`.
///
/// The original looks the registration up in the register of the
/// installation and asks the service of JetLog when the register does not
/// know the aircraft.
pub(crate) async fn aircraft_lookup(
    State(state): State<AppState>,
    method: Method,
    request: axum::extract::Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed();
    }
    let head = method == Method::HEAD;

    let query = parse_query(request.uri().query().unwrap_or_default());
    let registration = normalize_registration(
        query_value(&query, "registration")
            .or_else(|| query_value(&query, "reg"))
            .unwrap_or_default()
            .as_str(),
    );
    let expected_aircraft_icao = normalize_registration(
        query_value(&query, "aircraftIcao")
            .unwrap_or_default()
            .as_str(),
    );
    if registration.is_empty() || registration.len() > 32 || expected_aircraft_icao.len() > 4 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "A valid aircraft registration is required.",
            }),
            None,
            head,
        );
    }

    let store = std::sync::Arc::clone(&state.wf2024);
    let lookup = store.clone();
    let wanted = registration.clone();
    let local = match tokio::task::spawn_blocking(move || lookup.aircraft(&wanted)).await {
        Ok(Ok(aircraft)) => Ok(aircraft),
        Ok(Err(error)) => Err(error),
        Err(_) => Err(Wf2024Error::Unreadable {
            path: PathBuf::new(),
            detail: "The reader of the database did not finish.".to_owned(),
        }),
    };

    let mut missing = None;
    let local = match local {
        Ok(aircraft) => aircraft,
        Err(Wf2024Error::Missing { detail, .. }) => {
            missing = Some(detail);
            None
        }
        Err(error) => {
            tracing::warn!(
                path = ?error.path(),
                detail = %error.detail(),
                "WF2024 aircraft lookup failed"
            );
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": "wf2024_aircraft_lookup_failed",
                }),
                None,
                head,
            );
        }
    };

    if let Some(aircraft) = &local {
        if expected_aircraft_icao.is_empty() || aircraft.aircraft_icao() == expected_aircraft_icao {
            return json_response(
                StatusCode::OK,
                aircraft.payload(),
                Some("public, max-age=86400"),
                head,
            );
        }
    }

    if let Some(aircraft) = store
        .jetlog_aircraft(&registration, &expected_aircraft_icao)
        .await
    {
        return json_response(
            StatusCode::OK,
            aircraft.payload(),
            Some("public, max-age=86400"),
            head,
        );
    }

    if let Some(aircraft) = &local {
        return json_response(
            StatusCode::OK,
            aircraft.payload(),
            Some("public, max-age=3600"),
            head,
        );
    }

    if let Some(detail) = missing {
        return json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "error": "wf2024_data_not_installed",
                "detail": detail,
            }),
            None,
            head,
        );
    }

    json_response(
        StatusCode::NOT_FOUND,
        json!({
            "success": false,
            "error": "not_found",
        }),
        Some("public, max-age=3600"),
        head,
    )
}

/// The response of `GET /efbx/wf2024/data/*`.
///
/// The original publishes the document of the application with its entity
/// tag and answers the request of the frontend with the status 304 when the
/// frontend already knows the document.
pub(crate) async fn data_resource(
    State(state): State<AppState>,
    method: Method,
    request: axum::extract::Request,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed();
    }
    let head = method == Method::HEAD;

    let path = request.uri().path().to_ascii_lowercase();
    let key = path
        .strip_prefix("/efbx/wf2024/data/")
        .unwrap_or_default()
        .trim_matches('/')
        .to_owned();

    let store = std::sync::Arc::clone(&state.wf2024);
    let lookup = store.clone();
    let result = tokio::task::spawn_blocking(move || lookup.resource(&key)).await;

    let resource = match result {
        Ok(Ok(resource)) => resource,
        Ok(Err(Wf2024Error::Missing { detail, .. })) => {
            return json_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "success": false,
                    "error": "wf2024_data_not_installed",
                    "detail": detail,
                }),
                None,
                head,
            )
        }
        Ok(Err(error)) => {
            tracing::warn!(
                path = ?error.path(),
                detail = %error.detail(),
                "WF2024 data request failed"
            );
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": "wf2024_data_request_failed",
                }),
                None,
                head,
            );
        }
        Err(_) => {
            return json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": "wf2024_data_request_failed",
                }),
                None,
                head,
            )
        }
    };

    let Some((body, etag)) = resource else {
        return json_response(
            StatusCode::NOT_FOUND,
            json!({
                "success": false,
                "error": "not_found",
            }),
            None,
            head,
        );
    };

    let entity_tag = format!("\"{etag}\"");
    let mut response = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body.into_bytes())
    });
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, must-revalidate"),
    );
    if let Ok(value) = HeaderValue::from_str(&entity_tag) {
        response.headers_mut().insert(header::ETAG, value);
    }

    let unchanged = request
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(|value| value == entity_tag)
        .unwrap_or(false);
    if unchanged {
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        let body = std::mem::take(response.body_mut());
        *response.body_mut() = Body::empty();
        drop(body);
    }

    response
}

/// Removes every character that is not a letter or a digit.
///
/// The original removes them with a regular expression and writes the
/// registration in upper case.
fn normalize_registration(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

/// Escapes the characters of a query of the service of JetLog.
fn escape_data(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                escaped.push(*byte as char)
            }
            _ => escaped.push_str(&format!("%{byte:02X}")),
        }
    }
    escaped
}

/// Reads the parameters of a query string.
fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => (super::percent_decode(name), super::percent_decode(value)),
            None => (super::percent_decode(pair), String::new()),
        })
        .collect()
}

/// The value of a parameter of a query string.
fn query_value(query: &[(String, String)], name: &str) -> Option<String> {
    query
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

/// A JSON response of the routes of the local data.
fn json_response(
    status: StatusCode,
    value: Value,
    cache_control: Option<&str>,
    head: bool,
) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some(cache_control) = cache_control {
        if let Ok(value) = HeaderValue::from_str(cache_control) {
            response.headers_mut().insert(header::CACHE_CONTROL, value);
        }
    }
    response
}

/// The answer of a route of the local data that was asked with a method that
/// it does not serve.
fn method_not_allowed() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
    response
}

#[cfg(test)]
mod tests {
    use super::{
        decrypt_database_asset, escape_data, normalize_registration, parse_query, query_value,
        Wf2024Store,
    };
    use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use rusqlite::Connection;
    use std::path::PathBuf;

    const DATABASE_KEY: &str = "LsX/kKWOh5ZZ+lQPHIBeNYmZqFC8qtPEmGj6oRikaiQ=";

    /// Builds a database of the application and encrypts it like the original.
    fn encrypted_database() -> Vec<u8> {
        let mut connection = Connection::open_in_memory().expect("a database");
        connection
            .execute_batch(
                "CREATE TABLE aircraft (
                    registration_key TEXT PRIMARY KEY,
                    reg_no TEXT NOT NULL,
                    manufacturer_icao TEXT,
                    model TEXT,
                    registered_date TEXT,
                    serial_no TEXT,
                    aircraft_icao TEXT
                ) WITHOUT ROWID;
                CREATE TABLE resources (
                    resource_key TEXT PRIMARY KEY,
                    json TEXT NOT NULL,
                    etag TEXT NOT NULL
                ) WITHOUT ROWID;",
            )
            .expect("the tables of the database");
        connection
            .execute(
                "INSERT INTO aircraft VALUES ('GABCD', 'G-ABCD', 'AIRBUS', 'A320', NULL, '1234', 'A320')",
                [],
            )
            .expect("an aircraft");
        connection
            .execute(
                "INSERT INTO resources VALUES ('fir', '{\"fir\":[]}', 'abc123')",
                [],
            )
            .expect("a document");

        let data = connection
            .serialize(rusqlite::MAIN_DB)
            .expect("the database");
        let database = match data {
            rusqlite::serialize::Data::Owned(data) => data.to_vec(),
            rusqlite::serialize::Data::Shared(data) => data.to_vec(),
        };

        let key = BASE64
            .decode(DATABASE_KEY)
            .expect("the key of the database");
        let iv = [7_u8; 16];
        let mut buffer = vec![0_u8; database.len() + 16];
        buffer[..database.len()].copy_from_slice(&database);
        let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
            .expect("valid AES-256 key and IV");
        let encrypted = encryptor
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, database.len())
            .expect("the encrypted database");

        let mut asset = iv.to_vec();
        asset.extend_from_slice(encrypted);
        asset
    }

    #[test]
    fn decrypts_the_database_of_the_application() {
        let asset = encrypted_database();
        let plaintext = decrypt_database_asset(&asset).expect("the decrypted database");
        assert!(plaintext.starts_with(b"SQLite format 3\0"));
    }

    #[test]
    fn reads_the_aircraft_and_the_documents_of_the_database() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-wf2024-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).expect("the folder of the test");
        let path = directory.join("wf.dat");
        std::fs::write(&path, encrypted_database()).expect("the database of the test");

        let store = Wf2024Store::new(Some(path));
        let aircraft = store
            .aircraft("GABCD")
            .expect("the register")
            .expect("the aircraft");
        assert_eq!(aircraft.reg_no, "G-ABCD");
        assert_eq!(aircraft.model.as_deref(), Some("A320"));
        assert_eq!(aircraft.source, "local");

        let resource = store
            .resource("fir")
            .expect("the document")
            .expect("the document of the application");
        assert_eq!(resource.0, "{\"fir\":[]}");
        assert_eq!(resource.1, "abc123");

        assert!(store.aircraft("MISSING").expect("the register").is_none());
        assert!(store.resource("missing").expect("the document").is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reports_a_database_that_is_not_installed() {
        let store = Wf2024Store::new(Some(PathBuf::from("missing-wf.dat")));
        let error = store.aircraft("GABCD").expect_err("the failure");
        assert!(matches!(error, super::Wf2024Error::Missing { .. }));
    }

    #[test]
    fn writes_the_registration_in_upper_case() {
        assert_eq!(normalize_registration("g- abcd"), "GABCD");
        assert_eq!(normalize_registration("01 blue"), "01BLUE");
    }

    #[test]
    fn escapes_the_characters_of_a_query() {
        assert_eq!(escape_data("g-abcd"), "g-abcd");
        assert_eq!(escape_data("a b"), "a%20b");
    }

    #[test]
    fn reads_the_parameters_of_a_query() {
        let query = parse_query("registration=G-ABCD&aircraftIcao=A320");
        assert_eq!(
            query_value(&query, "registration").as_deref(),
            Some("G-ABCD")
        );
        assert_eq!(query_value(&query, "aircrafticao").as_deref(), Some("A320"));
        assert_eq!(query_value(&query, "missing"), None);
    }
}
