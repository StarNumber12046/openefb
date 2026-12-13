use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use serde_json::Value;

use super::account_client::{
    AccountClient, AccountClientError, RefreshedTokens, ValidatedAccount, VersionClientError,
};
use super::app_catalogue::AppCatalogueEntry;
use super::device_identity::DeviceIdentityStore;
use super::origin::OriginConfig;
use super::settings_file::{SettingsError, SettingsFile};

/// The user group that the original reports before the version check ran.
const UNKNOWN_USER_GROUP: i64 = -1;

/// Locations and endpoints used by the efbX account session.
#[derive(Debug, Clone)]
pub struct AccountSessionConfig {
    /// `%APPDATA%\efbX\Settings.json`.
    pub settings_path: PathBuf,
    /// `%LOCALAPPDATA%\efbX\DeviceIdentity.json`.
    pub device_identity_path: PathBuf,
    /// The independently configured account API and account web origins.
    ///
    /// The default configuration is empty. A missing origin disables the
    /// dependent account operation instead of falling back to a legacy host.
    pub origins: OriginConfig,
    /// The IANA time zone identifier sent with the validation request.
    pub time_zone: String,
    /// Replaces the installation-bound device identity. This exists for
    /// tests and for ports that manage the identity themselves.
    pub device_identity: Option<String>,
}

impl Default for AccountSessionConfig {
    fn default() -> Self {
        let app_data = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("efbX"));
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| app_data.clone());

        Self {
            settings_path: app_data.join("efbX").join("Settings.json"),
            device_identity_path: local_app_data.join("efbX").join("DeviceIdentity.json"),
            origins: OriginConfig::default(),
            time_zone: local_time_zone(),
            device_identity: None,
        }
    }
}

/// The original `%APPDATA%\efbX` directory.
///
/// It holds `Settings.json`, `PrivacyConsent.json` and the private
/// application data of every account.
pub fn default_app_data_root() -> PathBuf {
    AccountSessionConfig::default()
        .settings_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("efbX"))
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
    client: AccountClient,
    config: AccountSessionConfig,
    /// The user group that the version check reported.
    ///
    /// The original keeps the group in a static field that starts at `-1`
    /// and that the simulator status reports.
    user_group: Arc<AtomicI64>,
}

impl AccountSessionService {
    pub fn new(config: AccountSessionConfig) -> Result<Self, SessionError> {
        let client =
            AccountClient::new(config.origins.clone()).map_err(map_account_client_error)?;
        Ok(Self {
            client,
            config,
            user_group: Arc::new(AtomicI64::new(UNKNOWN_USER_GROUP)),
        })
    }

    /// The user group of the account.
    ///
    /// The original reports `-1` until the version check has named a group.
    pub fn user_group(&self) -> i64 {
        self.user_group.load(Ordering::Acquire)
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
        self.client
            .catalogue(
                session.user_id.as_str(),
                stream.as_str(),
                session.access_token.as_str(),
            )
            .await
            .map_err(map_account_client_error)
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
        match self
            .client
            .version_check(
                session.device_identity.as_str(),
                current_version,
                session.access_token.as_str(),
            )
            .await
        {
            Ok(response) => {
                let _ = response.status;
                Ok(response.body)
            }
            Err(VersionClientError::Disabled(_)) => Err(VersionCheckFailure::transport(
                "the account origin is not configured".to_owned(),
            )),
            Err(VersionClientError::Transport) => Err(VersionCheckFailure::transport(
                "the account origin could not be reached".to_owned(),
            )),
            Err(VersionClientError::Status { status, body }) => Err(VersionCheckFailure {
                status: Some(status),
                body,
                message: None,
            }),
        }
    }

    async fn validate(
        &self,
        code: &str,
        identity: &mut super::device_identity::DeviceIdentity,
    ) -> Result<AuthenticatedSession, SessionError> {
        let validated = self
            .client
            .validate(code, self.config.time_zone.as_str())
            .await
            .map_err(map_validation_error)?;

        let store = self.device_identity_store();
        if !store.accept(identity, validated.registered_identity.trim())? {
            return Err(SessionError::DeviceMismatch);
        }
        if validated.user_id.is_empty() {
            return Err(SessionError::LocalStorageUnavailable);
        }

        self.persist_validated_user(&validated)?;

        Ok(AuthenticatedSession {
            access_token: code.to_owned(),
            refresh_token: None,
            user_id: validated.user_id,
            aes_key_base64: validated.aes_key_base64,
            username: validated.username,
            email: validated.email,
            first_name: validated.first_name,
            last_name: validated.last_name,
            image: validated.image,
            premium: validated.premium,
            founder: validated.founder,
            developer: validated.developer,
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

        let tokens: RefreshedTokens = self
            .client
            .refresh(
                refresh_token,
                Some(current_access_code).filter(|value| !value.trim().is_empty()),
            )
            .await
            .map_err(map_account_client_error)?;

        let mut updates = vec![("accessCode".to_owned(), tokens.access_token.clone())];
        if let Some(new_refresh_token) = tokens.refresh_token {
            if persist_refresh_token {
                updates.push(("refreshToken".to_owned(), new_refresh_token));
            }
            updates.push(("temp_refreshToken".to_owned(), String::new()));
        }

        self.update_root_settings(&updates)?;

        Ok(tokens.access_token)
    }

    fn persist_validated_user(&self, validated: &ValidatedAccount) -> Result<(), SessionError> {
        let mut settings = read_settings(&self.config.settings_path)?;
        let root = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?
            .entry("root")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let root = root
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        root.insert(
            "loggedInUserID".to_owned(),
            Value::String(validated.user_id.clone()),
        );

        let document = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let user = document
            .entry(validated.user_id.clone())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let user = user
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let index = user
            .entry("index")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let index = index
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;

        index.insert(
            "userID".to_owned(),
            Value::String(validated.user_id.clone()),
        );
        index.insert(
            "username".to_owned(),
            Value::String(validated.username.clone()),
        );
        index.insert("email".to_owned(), Value::String(validated.email.clone()));
        index.insert(
            "userFirst".to_owned(),
            Value::String(validated.first_name.clone()),
        );
        index.insert(
            "userLast".to_owned(),
            Value::String(validated.last_name.clone()),
        );
        index.insert("userImg".to_owned(), Value::String(validated.image.clone()));
        index.insert("isFounder".to_owned(), Value::Bool(validated.founder));

        self.write_settings(&settings)
    }

    fn update_root_settings(&self, updates: &[(String, String)]) -> Result<(), SessionError> {
        let mut settings = read_settings(&self.config.settings_path)?;
        let document = settings
            .as_object_mut()
            .ok_or(SessionError::LocalStorageUnavailable)?;
        let root = document
            .entry("root")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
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

fn map_validation_error(error: AccountClientError) -> SessionError {
    match error {
        AccountClientError::Unauthorized => SessionError::SignInRequired,
        AccountClientError::InvalidResponse(_) => SessionError::AuthenticationUnavailable,
        AccountClientError::Disabled(_)
        | AccountClientError::Unavailable
        | AccountClientError::Configuration(_) => SessionError::AuthenticationUnavailable,
    }
}

fn map_account_client_error(error: AccountClientError) -> SessionError {
    match error {
        AccountClientError::Unauthorized => SessionError::SignInRequired,
        AccountClientError::InvalidResponse(reason) => SessionError::InvalidResponse(reason),
        AccountClientError::Disabled(_)
        | AccountClientError::Unavailable
        | AccountClientError::Configuration(_) => SessionError::AuthenticationUnavailable,
    }
}

fn local_time_zone() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".to_owned())
}

#[cfg(test)]
mod tests {
    use super::SettingsRoot;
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
}
