use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::Client;
use serde_json::{Map, Value};

use super::app_catalogue::AppCatalogueEntry;
use super::device_identity::DeviceIdentityStore;
use super::settings_file::{SettingsError, SettingsFile};

/// The user group that the original reports before the version check ran.
const UNKNOWN_USER_GROUP: i64 = -1;

/// The env var that overrides the root directory used for the shared
/// settings file and the device identity.
///
/// When set, both are stored below `$OPENEFB_APP_DATA_ROOT\efbX` instead of
/// `%APPDATA%\efbX` and `%LOCALAPPDATA%\efbX`. This lets a pilot run the
/// bin without it taking settings from localappdata.
const APP_DATA_ROOT_VARIABLE: &str = "OPENEFB_APP_DATA_ROOT";

/// The app data root selected through `OPENEFB_APP_DATA_ROOT`, if any.
fn app_data_root_from_env() -> Option<PathBuf> {
    std::env::var_os(APP_DATA_ROOT_VARIABLE).map(PathBuf::from)
}

/// The original connector accepts these aliases for the validated user id.
const USER_ID_KEYS: &[&str] = &["userId", "userID"];
const USERNAME_KEYS: &[&str] = &["username", "userName"];
const EMAIL_KEYS: &[&str] = &["useremail", "email"];
const PREMIUM_KEYS: &[&str] = &[
    "isPremium",
    "premium",
    "premiumActive",
    "hasPremium",
    "isPrem",
];
const FOUNDER_KEYS: &[&str] = &["isFounder", "founder", "founderUser"];

/// Locations and endpoints used by the efbX account session.
#[derive(Debug, Clone)]
pub struct AccountSessionConfig {
    /// `%APPDATA%\efbX\Settings.json`.
    pub settings_path: PathBuf,
    /// `%LOCALAPPDATA%\efbX\DeviceIdentity.json`.
    pub device_identity_path: PathBuf,
    pub validate_url: String,
    pub refresh_url: String,
    pub app_stream_url: String,
    pub app_catalogue_url: String,
    /// The IANA time zone identifier sent with the validation request.
    pub time_zone: String,
    /// Replaces the installation-bound device identity. This exists for
    /// tests and for ports that manage the identity themselves.
    pub device_identity: Option<String>,
}

impl Default for AccountSessionConfig {
    fn default() -> Self {
        let env_root = app_data_root_from_env();
        let app_data_root = env_root.clone().unwrap_or_else(|| {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("efbX"))
        });
        // When OPENEFB_APP_DATA_ROOT is set, the device identity lives below
        // the same root as the settings. Otherwise it uses LOCALAPPDATA.
        let local_app_data_root = env_root.unwrap_or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| app_data_root.clone())
        });

        Self {
            settings_path: app_data_root.join("efbX").join("Settings.json"),
            device_identity_path: local_app_data_root.join("efbX").join("DeviceIdentity.json"),
            validate_url: configured_address(
                super::vendor::VALIDATE_VARIABLE,
                super::vendor::VALIDATE,
            ),
            refresh_url: configured_address(
                super::vendor::REFRESH_VARIABLE,
                super::vendor::REFRESH,
            ),
            app_stream_url: configured_address(
                super::vendor::APP_STREAM_VARIABLE,
                super::vendor::APP_STREAM,
            ),
            app_catalogue_url: configured_address(
                super::vendor::APP_CATALOGUE_VARIABLE,
                super::vendor::APP_CATALOGUE,
            ),
            time_zone: local_time_zone(),
            device_identity: None,
        }
    }
}

/// The address of a service of efbX, as the environment names it.
///
/// The original names the addresses of the services of efbX in its own code,
/// and the port keeps them, so that the port works against the services of
/// efbX. The environment may replace every address, so that the port may work
/// against another backend later. An empty value in the environment disables
/// the service that the address serves.
fn configured_address(variable: &str, default: &str) -> String {
    super::vendor::address(variable, default).unwrap_or_default()
}

/// The app data root of the connector.
///
/// It holds `Settings.json`, `PrivacyConsent.json` and the private
/// application data of every account. The `OPENEFB_APP_DATA_ROOT` env var
/// overrides the root, so settings can be stored outside of localappdata.
pub fn default_app_data_root() -> PathBuf {
    if let Some(root) = app_data_root_from_env() {
        return root.join("efbX");
    }
    AccountSessionConfig::default()
        .settings_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("efbX"))
}

/// The path of the file that holds the identity of the installation.
///
/// The original keeps the identity of the installation in
/// `%LOCALAPPDATA%\efbX\DeviceIdentity.json`.
pub fn default_device_identity_path() -> PathBuf {
    AccountSessionConfig::default().device_identity_path
}

/// The failure modes of the original account session.
#[derive(Debug)]
pub enum SessionError {
    /// The stored access token is missing or rejected and no refresh token
    /// could recover the session.
    SignInRequired,
    /// The efbX backend could not be reached or answered unexpectedly.
    AuthenticationUnavailable,
    /// The backend reported a device identity that this installation does
    /// not own.
    DeviceMismatch,
    /// The validated session could not be written to the local settings.
    LocalStorageUnavailable,
    /// The backend answered with a payload that the original connector would
    /// have rejected.
    InvalidResponse(&'static str),
    Io(std::io::Error),
    Http(String),
}

/// The failure of the version check of the efbX backend.
///
/// The original mirrors the status of the backend and publishes the body of
/// the answer in `/efbx/version`, so the port keeps both.
#[derive(Debug, Clone)]
pub struct VersionCheckFailure {
    /// The status of the answer of the backend, when it answered.
    pub status: Option<reqwest::StatusCode>,
    /// The body of the answer of the backend, when it answered.
    pub body: String,
    /// The message of the transport failure.
    pub message: Option<String>,
}

impl VersionCheckFailure {
    /// A failure of the transport to the backend.
    fn transport(message: String) -> Self {
        Self {
            status: None,
            body: String::new(),
            message: Some(message),
        }
    }

    /// The failure as the failure of a session.
    ///
    /// The original treats a rejected token as a missing sign-in and every
    /// other failure as an unavailable authentication.
    pub fn session_error(&self) -> SessionError {
        match self.status {
            Some(reqwest::StatusCode::UNAUTHORIZED) | Some(reqwest::StatusCode::FORBIDDEN) => {
                SessionError::SignInRequired
            }
            _ => SessionError::AuthenticationUnavailable,
        }
    }
}

impl fmt::Display for VersionCheckFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.message, self.status) {
            (Some(message), _) => formatter.write_str(message),
            (None, Some(status)) => write!(formatter, "the backend answered with {status}"),
            (None, None) => formatter.write_str("the backend could not be reached"),
        }
    }
}

impl SessionError {
    /// The reason the original connector reports when the session is not
    /// available.
    ///
    /// The original keeps the reason in `Program.AuthenticationFailure` and
    /// publishes it in `/efbx/auth/session`.
    pub fn failure_reason(&self) -> &'static str {
        match self {
            SessionError::SignInRequired => "sign_in_required",
            SessionError::AuthenticationUnavailable => "authentication_unavailable",
            SessionError::DeviceMismatch => "device_mismatch",
            SessionError::LocalStorageUnavailable => "local_user_storage_unavailable",
            SessionError::InvalidResponse(_) => "authentication_unavailable",
            SessionError::Io(error) => match error.kind() {
                std::io::ErrorKind::NotFound => "sign_in_required",
                _ => "authentication_unavailable",
            },
            SessionError::Http(_) => "authentication_unavailable",
        }
    }
}

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::SignInRequired => formatter.write_str("sign_in_required"),
            SessionError::AuthenticationUnavailable => {
                formatter.write_str("authentication_unavailable")
            }
            SessionError::DeviceMismatch => formatter.write_str("device_mismatch"),
            SessionError::LocalStorageUnavailable => {
                formatter.write_str("local_user_storage_unavailable")
            }
            SessionError::InvalidResponse(reason) => write!(formatter, "invalid_response:{reason}"),
            SessionError::Io(error) => write!(formatter, "{error}"),
            SessionError::Http(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<std::io::Error> for SessionError {
    fn from(error: std::io::Error) -> Self {
        SessionError::Io(error)
    }
}

/// Reads the original `Settings.json` document.
///
/// A missing or blank file is an empty document. A malformed file is an
/// error, like the original parser.
fn read_settings(path: &Path) -> Result<Value, SessionError> {
    SettingsFile::read(path)
        .map(Value::Object)
        .map_err(|error| match error {
            SettingsError::Io(error) => SessionError::Io(error),
            SettingsError::InvalidStored => SessionError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the efbX settings file is invalid",
            )),
            SettingsError::InvalidRequest => SessionError::LocalStorageUnavailable,
        })
}

/// A validated efbX account session.
#[derive(Debug, Clone)]
pub struct AuthenticatedSession {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub user_id: String,
    /// The Base64 AES key used for the encrypted application archives.
    pub aes_key_base64: Option<String>,
    pub username: String,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
    pub image: String,
    pub premium: bool,
    pub founder: bool,
    pub developer: bool,
    /// The installation-bound device identity used for this session.
    pub device_identity: String,
}

/// Restores and refreshes the efbX account session.
pub struct AccountSessionService {
    client: Client,
    config: AccountSessionConfig,
    /// The addresses that the caller selected while the service runs.
    ///
    /// The original names the addresses of the services of efbX in its own
    /// code, and the port lets the caller replace them while it runs, so that
    /// the client app may switch to another backend.
    addresses: RwLock<SessionAddresses>,
    /// The user group that the version check reported.
    ///
    /// The original keeps the group in a static field that starts at `-1`
    /// and that the simulator status reports.
    user_group: Arc<AtomicI64>,
}

/// The addresses of the services of the session.
#[derive(Debug, Clone, Default)]
struct SessionAddresses {
    validate: Option<String>,
    refresh: Option<String>,
    app_stream: Option<String>,
    app_catalogue: Option<String>,
}

impl AccountSessionService {
    pub fn new(config: AccountSessionConfig) -> Result<Self, SessionError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|error| SessionError::Http(error.to_string()))?;
        Ok(Self {
            client,
            config,
            addresses: RwLock::new(SessionAddresses::default()),
            user_group: Arc::new(AtomicI64::new(UNKNOWN_USER_GROUP)),
        })
    }

    /// The identity of the installation that the service uses.
    ///
    /// The original publishes the identity of the installation to the portal
    /// of the account, so that the portal binds the account to the
    /// installation before the account is signed in.
    pub fn device_identity(&self) -> Option<String> {
        self.device_identity_store()
            .resolve(None)
            .ok()
            .map(|identity| identity.identity().to_owned())
    }

    /// The address of the validation of the session.
    fn validate_url(&self) -> String {
        self.addresses
            .read()
            .ok()
            .and_then(|addresses| addresses.validate.clone())
            .unwrap_or_else(|| self.config.validate_url.clone())
    }

    /// The address of the renewal of the session.
    fn refresh_url(&self) -> String {
        self.addresses
            .read()
            .ok()
            .and_then(|addresses| addresses.refresh.clone())
            .unwrap_or_else(|| self.config.refresh_url.clone())
    }

    /// The address of the check of the version.
    fn app_stream_url(&self) -> String {
        self.addresses
            .read()
            .ok()
            .and_then(|addresses| addresses.app_stream.clone())
            .unwrap_or_else(|| self.config.app_stream_url.clone())
    }

    /// The address of the catalogue of the applications of the account.
    fn app_catalogue_url(&self) -> String {
        self.addresses
            .read()
            .ok()
            .and_then(|addresses| addresses.app_catalogue.clone())
            .unwrap_or_else(|| self.config.app_catalogue_url.clone())
    }

    /// The user group of the account.
    ///
    /// The original reports `-1` until the version check has named a group.
    pub fn user_group(&self) -> i64 {
        self.user_group.load(Ordering::Acquire)
    }

    /// Selects the addresses of the services of the session.
    ///
    /// The original reads the session of the account from the backend of efbX
    /// and it writes it back to it. The addresses are configurable, because
    /// the services of efbX are to be replaced. A missing address disables
    /// the service that the address serves.
    pub fn set_addresses(
        &self,
        validate: Option<String>,
        refresh: Option<String>,
        app_stream: Option<String>,
        app_catalogue: Option<String>,
    ) {
        let Ok(mut addresses) = self.addresses.write() else {
            return;
        };
        // A missing address disables the service that the address serves, the
        // same way that an empty value in the environment disables it.
        addresses.validate = Some(validate.unwrap_or_default());
        addresses.refresh = Some(refresh.unwrap_or_default());
        addresses.app_stream = Some(app_stream.unwrap_or_default());
        addresses.app_catalogue = Some(app_catalogue.unwrap_or_default());
    }

    /// The application stream of the account.
    ///
    /// The original names the stream when it downloads the startup page of
    /// the account. The port serves the installed page and names the stream
    /// that the account is entitled to.
    pub fn app_stream(&self) -> Option<String> {
        match self.user_group() {
            0 => Some("public".to_owned()),
            1 => Some("beta".to_owned()),
            2 => Some("alpha".to_owned()),
            3 => Some("dev".to_owned()),
            _ => None,
        }
    }

    /// Restores the account session from the original `Settings.json`.
    ///
    /// The stored access token is validated first. When it is rejected, the
    /// persisted refresh token is used to obtain a new access token before
    /// the session is validated again.
    pub async fn restore(&self) -> Result<AuthenticatedSession, SessionError> {
        let settings = read_settings(&self.config.settings_path)?;
        let root = SettingsRoot::from_settings(&settings);
        let access_code = root.access_code.trim().to_owned();
        if access_code.is_empty() {
            return Err(SessionError::SignInRequired);
        }

        let (refresh_token, persist_refresh_token) = root.refresh_token();
        let mut identity = self.device_identity_store().resolve(Some(&access_code))?;

        match self.validate(&access_code, &mut identity).await {
            Ok(session) => Ok(session),
            Err(SessionError::SignInRequired) => {
                let refreshed = self
                    .refresh(
                        &access_code,
                        refresh_token.as_deref(),
                        persist_refresh_token,
                    )
                    .await?;
                self.validate(&refreshed, &mut identity).await
            }
            Err(error) => Err(error),
        }
    }

    /// Renews the access token of the account.
    ///
    /// The original renews the token of the session when the service refuses
    /// it, and it uses the new token for the request that follows.
    pub(crate) async fn renew(&self, current_access_code: &str) -> Result<String, SessionError> {
        let settings = read_settings(&self.config.settings_path)?;
        let root = SettingsRoot::from_settings(&settings);
        let (refresh_token, persist_refresh_token) = root.refresh_token();
        self.refresh(
            current_access_code,
            refresh_token.as_deref(),
            persist_refresh_token,
        )
        .await
    }

    /// Loads the authenticated installed-application catalogue.
    pub async fn load_catalogue(
        &self,
        session: &AuthenticatedSession,
    ) -> Result<Vec<AppCatalogueEntry>, SessionError> {
        self.load_catalogue_with_revision(session)
            .await
            .map(|(entries, _revision)| entries)
    }

    /// Loads the catalogue of the account and the revision of its order.
    ///
    /// The original reads the revision of the order of the backend from the
    /// header `X-Efbx-App-Order-Revision` of the answer of the catalogue. The
    /// revision belongs to the draft of the order of the account.
    pub async fn load_catalogue_with_revision(
        &self,
        session: &AuthenticatedSession,
    ) -> Result<(Vec<AppCatalogueEntry>, Option<String>), SessionError> {
        let stream = self.resolve_app_stream(session).await?;
        let response = self
            .client
            .get(self.app_catalogue_url())
            .query(&[
                ("dataUserID", session.user_id.as_str()),
                ("stream", stream.as_str()),
                ("includeOrder", "1"),
            ])
            .bearer_auth(session.access_token.as_str())
            .send()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(SessionError::SignInRequired);
        }
        if !status.is_success() {
            return Err(SessionError::AuthenticationUnavailable);
        }

        // The original keeps the revision of the order of the backend when the
        // header names a digest of 64 hexadecimal characters.
        let revision = read_app_revision(response.headers(), "x-efbx-app-order-revision");

        let body = response
            .text()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;
        parse_catalogue(&body).map(|entries| (entries, revision))
    }

    /// Resolves the efbX application repository stream for this account.
    pub async fn resolve_app_stream(
        &self,
        session: &AuthenticatedSession,
    ) -> Result<String, SessionError> {
        let body = self
            .version_check(session, None)
            .await
            .map_err(|failure| failure.session_error())?;
        let payload: Value = serde_json::from_str(&body)
            .map_err(|_| SessionError::InvalidResponse("invalid_app_stream_json"))?;

        if payload.get("success").and_then(Value::as_bool) != Some(true) {
            return Err(SessionError::InvalidResponse("invalid_app_stream"));
        }
        if payload.get("deviceKnown").and_then(Value::as_bool) != Some(true) {
            return Err(SessionError::SignInRequired);
        }

        let group = payload
            .get("userGroup")
            .and_then(|value| match value {
                Value::Number(number) => number.as_i64(),
                Value::String(text) => text.trim().parse::<i64>().ok(),
                _ => None,
            })
            .ok_or(SessionError::InvalidResponse("invalid_app_stream"))?;

        self.user_group.store(group, Ordering::Release);

        match group {
            0 => Ok("public".to_owned()),
            1 => Ok("beta".to_owned()),
            2 => Ok("alpha".to_owned()),
            3 => Ok("dev".to_owned()),
            _ => Err(SessionError::InvalidResponse("invalid_app_stream")),
        }
    }

    /// Reads the version document of the efbX backend.
    ///
    /// The original asks the backend for the version of the account and
    /// publishes the answer in `/efbx/version`. The installed version is
    /// only part of the request when the caller knows it. The answer is
    /// returned unchanged so that the caller can publish a document that
    /// the backend did not write.
    pub async fn version_check(
        &self,
        session: &AuthenticatedSession,
        current_version: Option<&str>,
    ) -> Result<String, VersionCheckFailure> {
        let mut body = serde_json::Map::new();
        if let Some(version) = current_version {
            body.insert(
                "currentVersion".to_owned(),
                Value::String(version.to_owned()),
            );
            body.insert(
                "macEnt".to_owned(),
                Value::String(session.device_identity.clone()),
            );
        }
        let body = if body.is_empty() {
            "{}".to_owned()
        } else {
            serde_json::to_string(&Value::Object(body)).unwrap_or_else(|_| "{}".to_owned())
        };

        let response = self
            .client
            .post(self.app_stream_url())
            .query(&[("macEnt", session.device_identity.as_str())])
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .bearer_auth(session.access_token.as_str())
            .send()
            .await
            .map_err(|error| VersionCheckFailure::transport(error.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| VersionCheckFailure::transport(error.to_string()))?;
        if !status.is_success() {
            return Err(VersionCheckFailure {
                status: Some(status),
                body,
                message: None,
            });
        }

        Ok(body)
    }

    async fn validate(
        &self,
        code: &str,
        identity: &mut super::device_identity::DeviceIdentity,
    ) -> Result<AuthenticatedSession, SessionError> {
        let response = self
            .client
            .get(self.validate_url())
            .query(&[("code", code), ("timeZone", self.config.time_zone.as_str())])
            .send()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;

        if !status.is_success() {
            return Err(SessionError::AuthenticationUnavailable);
        }

        let Some(values) = parse_response_map(&body) else {
            return Err(SessionError::AuthenticationUnavailable);
        };

        let Some(response_status) = values.get("status").and_then(value_as_string) else {
            return Err(SessionError::AuthenticationUnavailable);
        };

        if !response_status.trim().eq_ignore_ascii_case("valid") {
            return Err(SessionError::SignInRequired);
        }

        let registered_identity = values
            .get("macRet")
            .and_then(value_as_string)
            .unwrap_or_default();
        let store = self.device_identity_store();
        if !store.accept(identity, registered_identity.trim())? {
            return Err(SessionError::DeviceMismatch);
        }

        let user_id = validated_value(&values, USER_ID_KEYS);
        if user_id.is_empty() {
            return Err(SessionError::LocalStorageUnavailable);
        }

        let founder = founder_status(&values);
        self.persist_validated_user(&values, &user_id, founder)?;

        Ok(AuthenticatedSession {
            access_token: code.to_owned(),
            refresh_token: None,
            user_id,
            aes_key_base64: values
                .get("aesCode")
                .and_then(value_as_string)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
            username: validated_value(&values, USERNAME_KEYS),
            email: validated_value(&values, EMAIL_KEYS),
            first_name: validated_value(&values, &["userFirst"]),
            last_name: validated_value(&values, &["userLast"]),
            image: validated_value(&values, &["userImg"]),
            premium: premium_status(&values),
            founder,
            developer: values
                .get("hasDevEnv")
                .and_then(value_as_string)
                .is_some_and(|value| is_truthy(&value)),
            device_identity: identity.identity().to_owned(),
        })
    }

    async fn refresh(
        &self,
        current_access_code: &str,
        refresh_token: Option<&str>,
        persist_refresh_token: bool,
    ) -> Result<String, SessionError> {
        let Some(refresh_token) = refresh_token
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return Err(SessionError::SignInRequired);
        };

        let mut form = vec![("refresh_token", refresh_token.to_owned())];
        if !current_access_code.trim().is_empty() {
            form.push(("access_token", current_access_code.to_owned()));
        }

        let response = self
            .client
            .post(self.refresh_url())
            .form(&form)
            .send()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;

        let status = response.status();
        if status.is_server_error()
            || status == reqwest::StatusCode::REQUEST_TIMEOUT
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            return Err(SessionError::AuthenticationUnavailable);
        }

        let body = response
            .text()
            .await
            .map_err(|error| SessionError::Http(error.to_string()))?;
        if body.trim().eq_ignore_ascii_case("invalid") {
            return Err(SessionError::SignInRequired);
        }

        let Some(values) = parse_response_map(&body) else {
            return Err(SessionError::AuthenticationUnavailable);
        };

        let Some(new_token) = values
            .get("token")
            .and_then(value_as_string)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        else {
            return Err(if values.contains_key("error") {
                SessionError::SignInRequired
            } else {
                SessionError::AuthenticationUnavailable
            });
        };

        let mut updates = vec![("accessCode".to_owned(), new_token.clone())];
        if let Some(new_refresh_token) = values
            .get("refresh_token")
            .and_then(value_as_string)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        {
            if persist_refresh_token {
                updates.push(("refreshToken".to_owned(), new_refresh_token));
            }
            updates.push(("temp_refreshToken".to_owned(), String::new()));
        }

        self.update_root_settings(&updates)?;

        Ok(new_token)
    }

    fn persist_validated_user(
        &self,
        values: &Map<String, Value>,
        user_id: &str,
        founder: bool,
    ) -> Result<(), SessionError> {
        let mut settings = read_settings(&self.config.settings_path)?;
        let root = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?
            .entry("root")
            .or_insert_with(|| Value::Object(Map::new()));
        let root = root
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        root.insert(
            "loggedInUserID".to_owned(),
            Value::String(user_id.to_owned()),
        );

        let document = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let user = document
            .entry(user_id.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        let user = user
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let index = user
            .entry("index")
            .or_insert_with(|| Value::Object(Map::new()));
        let index = index
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;

        index.insert("userID".to_owned(), Value::String(user_id.to_owned()));
        index.insert(
            "username".to_owned(),
            Value::String(validated_value(values, USERNAME_KEYS)),
        );
        index.insert(
            "email".to_owned(),
            Value::String(validated_value(values, EMAIL_KEYS)),
        );
        index.insert(
            "userFirst".to_owned(),
            Value::String(validated_value(values, &["userFirst"])),
        );
        index.insert(
            "userLast".to_owned(),
            Value::String(validated_value(values, &["userLast"])),
        );
        index.insert(
            "userImg".to_owned(),
            Value::String(validated_value(values, &["userImg"])),
        );
        index.insert("isFounder".to_owned(), Value::Bool(founder));

        self.write_settings(&settings)
    }

    fn update_root_settings(&self, updates: &[(String, String)]) -> Result<(), SessionError> {
        let mut settings = read_settings(&self.config.settings_path)?;
        let document = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let root = document
            .entry("root")
            .or_insert_with(|| Value::Object(Map::new()));
        let root = root
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        for (key, value) in updates {
            root.insert(key.clone(), Value::String(value.clone()));
        }
        self.write_settings(&settings)
    }

    fn write_settings(&self, settings: &Value) -> Result<(), SessionError> {
        SettingsFile::write(&self.config.settings_path, settings)
            .map_err(|_| SessionError::LocalStorageUnavailable)
    }

    fn device_identity_store(&self) -> DeviceIdentityStore {
        match &self.config.device_identity {
            Some(installation) => DeviceIdentityStore::with_installation(
                self.config.device_identity_path.clone(),
                installation.clone(),
            ),
            None => DeviceIdentityStore::new(self.config.device_identity_path.clone()),
        }
    }
}

/// The `root` section of the original settings document.
struct SettingsRoot {
    access_code: String,
    refresh_token: String,
    temporary_refresh_token: String,
}

impl SettingsRoot {
    fn from_settings(settings: &Value) -> Self {
        let root = settings.get("root").and_then(Value::as_object);
        let read = |key: &str| {
            root.and_then(|root| root.get(key))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };

        Self {
            access_code: read("accessCode"),
            refresh_token: read("refreshToken"),
            temporary_refresh_token: read("temp_refreshToken"),
        }
    }

    /// Returns the refresh token and whether it may be persisted again.
    fn refresh_token(&self) -> (Option<String>, bool) {
        let persistent = self.refresh_token.trim();
        if !persistent.is_empty() {
            return (Some(persistent.to_owned()), true);
        }

        let temporary = self.temporary_refresh_token.trim();
        if !temporary.is_empty() {
            return (Some(temporary.to_owned()), false);
        }

        (None, false)
    }
}

fn parse_response_map(body: &str) -> Option<Map<String, Value>> {
    let value: Value = serde_json::from_str(body).ok()?;
    match value {
        Value::Object(map) => Some(map),
        Value::Null => None,
        _ => None,
    }
}

fn value_as_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(if *flag { "True" } else { "False" }.to_owned()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn validated_value(values: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        let Some(value) = values.get(*key).and_then(value_as_string) else {
            continue;
        };
        let trimmed = value.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("null")
            || trimmed.eq_ignore_ascii_case("undefined")
        {
            continue;
        }
        return trimmed.to_owned();
    }
    String::new()
}

fn is_truthy(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.eq_ignore_ascii_case("1")
        || trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("yes")
        || trimmed.eq_ignore_ascii_case("active")
        || trimmed.eq_ignore_ascii_case("premium")
}

fn premium_status(values: &Map<String, Value>) -> bool {
    for key in PREMIUM_KEYS {
        if let Some(value) = values.get(*key).and_then(value_as_string) {
            if is_truthy(&value) {
                return true;
            }
        }
    }
    false
}

fn founder_status(values: &Map<String, Value>) -> bool {
    for key in FOUNDER_KEYS {
        if let Some(value) = values.get(*key).and_then(value_as_string) {
            return is_truthy(&value);
        }
    }
    false
}

/// Reads the revision of the order of the applications from an answer.
///
/// The original keeps the value of the header only when it names a digest of
/// 64 hexadecimal characters.
fn read_app_revision(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?;
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(value.to_owned())
}

fn parse_catalogue(body: &str) -> Result<Vec<AppCatalogueEntry>, SessionError> {
    let body = body
        .trim_start_matches(|character: char| character == '\u{feff}' || character.is_whitespace());
    let payload: Value = serde_json::from_str(body)
        .map_err(|_| SessionError::InvalidResponse("invalid_app_catalogue_json"))?;

    let apps = match &payload {
        Value::Object(map)
            if map.get("apps").is_some_and(Value::is_object)
                && map.get("appOrder").is_some_and(Value::is_array) =>
        {
            map.get("apps")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default()
        }
        Value::Object(map) => map.clone(),
        _ => return Err(SessionError::InvalidResponse("invalid_app_catalogue_json")),
    };

    if apps.is_empty() {
        return Err(SessionError::InvalidResponse("empty_app_catalogue"));
    }

    let mut entries = Vec::with_capacity(apps.len());
    for (id, app) in &apps {
        let Some(app) = app.as_object() else {
            return Err(SessionError::InvalidResponse("invalid_app_catalogue_entry"));
        };
        let Some(folder_name) = app.get("folderName").and_then(Value::as_str) else {
            return Err(SessionError::InvalidResponse(
                "invalid_app_catalogue_folder",
            ));
        };
        if folder_name.trim().is_empty() {
            return Err(SessionError::InvalidResponse(
                "invalid_app_catalogue_folder",
            ));
        }
        entries.push(AppCatalogueEntry {
            id: id.clone(),
            folder_name: folder_name.to_owned(),
            app_name: app_property(app, "AppName"),
            app_img: app_property(app, "AppImg"),
            app_hash: app_property(app, "AppHash"),
            app_description: app_property(app, "AppDescription"),
            auto_open: app_property(app, "AutoOpen"),
        });
    }

    Ok(entries)
}

/// Reads one property of an application of the catalogue.
///
/// The original stores the catalogue in a dictionary of `AppItem`, so the
/// backend names the properties of the applications without regard to case.
fn app_property(app: &Map<String, Value>, name: &str) -> Option<String> {
    app.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
}

fn local_time_zone() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".to_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        founder_status, parse_catalogue, parse_response_map, premium_status, read_app_revision,
        validated_value, SettingsRoot,
    };
    use serde_json::json;

    #[test]
    fn accepts_the_revisions_of_the_original() {
        let mut headers = reqwest::header::HeaderMap::new();
        let digest = "a".repeat(64);

        // The original keeps the revision only when it names a digest of 64
        // hexadecimal characters.
        headers.insert(
            "x-efbx-app-order-revision",
            digest.parse().expect("the header of the revision"),
        );
        assert_eq!(
            read_app_revision(&headers, "x-efbx-app-order-revision"),
            Some(digest.clone())
        );

        for value in ["a".repeat(63), "g".repeat(64), String::new()] {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(
                "x-efbx-app-order-revision",
                value.parse().expect("the header of the revision"),
            );
            assert_eq!(
                read_app_revision(&headers, "x-efbx-app-order-revision"),
                None
            );
        }

        assert_eq!(
            read_app_revision(
                &reqwest::header::HeaderMap::new(),
                "x-efbx-app-order-revision"
            ),
            None
        );
    }

    #[test]
    fn reads_the_original_root_session_values() {
        let settings = json!({
            "root": {
                "accessCode": "access",
                "refreshToken": "refresh",
                "temp_refreshToken": "temporary",
                "loggedInUserID": "5374"
            }
        });
        let root = SettingsRoot::from_settings(&settings);
        assert_eq!(root.access_code, "access");
        assert_eq!(root.refresh_token(), (Some("refresh".to_owned()), true));

        let settings = json!({
            "root": {
                "accessCode": "access",
                "refreshToken": "  ",
                "temp_refreshToken": "temporary"
            }
        });
        let root = SettingsRoot::from_settings(&settings);
        assert_eq!(root.refresh_token(), (Some("temporary".to_owned()), false));
    }

    #[test]
    fn resolves_the_original_validated_user_aliases() {
        let values = parse_response_map(
            &json!({
                "status": "valid",
                "userId": " 5374 ",
                "useremail": "pilot@example.com",
                "username": "Pilot"
            })
            .to_string(),
        )
        .expect("response map");
        assert_eq!(validated_value(&values, &["userId", "userID"]), "5374");
        assert_eq!(
            validated_value(&values, &["useremail", "email"]),
            "pilot@example.com"
        );
        assert_eq!(validated_value(&values, &["username", "userName"]), "Pilot");
        assert_eq!(validated_value(&values, &["userFirst"]), "");
    }

    #[test]
    fn reads_premium_and_founder_flags_like_the_original() {
        let values =
            parse_response_map(&json!({ "isPremium": "1" }).to_string()).expect("response map");
        assert!(premium_status(&values));

        let values =
            parse_response_map(&json!({ "isFounder": true }).to_string()).expect("response map");
        assert!(founder_status(&values));

        let values = parse_response_map(&json!({}).to_string()).expect("response map");
        assert!(!premium_status(&values));
        assert!(!founder_status(&values));
    }

    #[test]
    fn parses_the_wrapped_application_catalogue() {
        let entries = parse_catalogue(
            &json!({
                "apps": {
                    "42": { "folderName": "eBrief" }
                },
                "appOrder": ["42"]
            })
            .to_string(),
        )
        .expect("catalogue");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "42");
        assert_eq!(entries[0].folder_name, "eBrief");
    }

    #[test]
    fn rejects_catalogue_entries_without_a_folder_name() {
        let error = parse_catalogue(&json!({ "apps": { "42": {} }, "appOrder": [] }).to_string())
            .expect_err("invalid catalogue");
        assert!(matches!(
            error,
            super::SessionError::InvalidResponse("invalid_app_catalogue_folder")
        ));
    }
}
