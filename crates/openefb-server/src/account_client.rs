//! The typed client for the account and application-service origins.
//!
//! Legacy paths, field aliases, authentication forms, and status semantics
//! stop at this adapter edge. Callers work with typed account facts instead
//! of parsing raw PHP responses.

use std::fmt;
use std::time::{Duration, Instant};

use reqwest::{Client, Method, StatusCode};
use serde_json::{Map, Value};

use super::app_catalogue::AppCatalogueEntry;
use super::origin::{OriginConfig, OriginError, OriginGroup};

const VALIDATE_PATH: &str = "/auth/validate.php";
const REFRESH_PATH: &str = "/auth/refreshTokens.php";
const VERSION_PATH: &str = "/version/checkVersion.php";
const USER_APPS_PATH: &str = "/php/getUserApps.php";
pub(crate) const APP_STORE_PATH: &str = "/php/getAppStoreData.php";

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

/// The failure of a typed account-origin request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AccountClientError {
    /// The required origin group is not configured.
    Disabled(OriginGroup),
    /// The service rejected the credential.
    Unauthorized,
    /// The service could not be reached or was temporarily unavailable.
    Unavailable,
    /// The service answered with a document that the compatibility contract
    /// does not allow.
    InvalidResponse(&'static str),
    /// The local origin configuration is invalid.
    Configuration(OriginError),
}

impl fmt::Display for AccountClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled(group) => write!(formatter, "origin_not_configured:{group}"),
            Self::Unauthorized => formatter.write_str("authentication_rejected"),
            Self::Unavailable => formatter.write_str("authentication_unavailable"),
            Self::InvalidResponse(reason) => write!(formatter, "invalid_response:{reason}"),
            Self::Configuration(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for AccountClientError {}

impl From<OriginError> for AccountClientError {
    fn from(error: OriginError) -> Self {
        Self::Configuration(error)
    }
}

/// The account facts returned by the validation adapter.
#[derive(Debug, Clone)]
pub(crate) struct ValidatedAccount {
    pub(crate) registered_identity: String,
    pub(crate) user_id: String,
    pub(crate) aes_key_base64: Option<String>,
    pub(crate) username: String,
    pub(crate) email: String,
    pub(crate) first_name: String,
    pub(crate) last_name: String,
    pub(crate) image: String,
    pub(crate) premium: bool,
    pub(crate) founder: bool,
    pub(crate) developer: bool,
}

/// The tokens returned by the refresh adapter.
#[derive(Debug, Clone)]
pub(crate) struct RefreshedTokens {
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
}

/// The entitlement facts returned by the application-store adapter.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct AppStoreData {
    pub(crate) access_verified: bool,
    pub(crate) is_premium: bool,
    pub(crate) has_charts: bool,
    pub(crate) apps: Map<String, Value>,
}

/// A version response that preserves the upstream status and body.
#[derive(Debug, Clone)]
pub(crate) struct VersionResponse {
    pub(crate) status: StatusCode,
    pub(crate) body: String,
}

/// The failure of a version request.
#[derive(Debug, Clone)]
pub(crate) enum VersionClientError {
    /// The origin is disabled.
    Disabled(OriginGroup),
    /// The request did not produce an HTTP response.
    Transport,
    /// The service answered with a non-success status.
    Status { status: StatusCode, body: String },
}

impl fmt::Display for VersionClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled(group) => write!(formatter, "origin_not_configured:{group}"),
            Self::Transport => formatter.write_str("account_origin_unavailable"),
            Self::Status { status, .. } => write!(formatter, "account_origin_status:{status}"),
        }
    }
}

impl std::error::Error for VersionClientError {}

/// The authentication boundary of one account request.
///
/// This type deliberately does not implement `Debug`, so a credential cannot
/// be added to a diagnostic by formatting a request.
#[derive(Clone, Copy)]
enum Authentication<'a> {
    /// The request does not carry an account credential.
    #[allow(dead_code)]
    None,
    /// The legacy validation code in the query string.
    QueryAccessCode(&'a str),
    /// The refresh token and optional access token in a form body.
    RefreshToken {
        refresh_token: &'a str,
        access_token: Option<&'a str>,
    },
    /// The account bearer token.
    Bearer(&'a str),
    /// The legacy installation code in a form body.
    #[allow(dead_code)]
    FormCode(&'a str),
    /// A scoped ticket that authorizes one artifact operation.
    #[allow(dead_code)]
    Ticket(&'a str),
    /// A credential owned by an explicitly selected third-party service.
    #[allow(dead_code)]
    ThirdParty {
        header: &'static str,
        value: &'a str,
    },
}

/// The body boundary of one account request.
enum RequestBody<'a> {
    Empty,
    Json(&'a Value),
}

/// One typed legacy request.
struct AccountRequest<'a> {
    method: Method,
    group: OriginGroup,
    path: &'static str,
    query: Vec<(&'static str, String)>,
    body: RequestBody<'a>,
    authentication: Authentication<'a>,
}

/// The typed client for the account API and account web origins.
#[derive(Debug)]
pub(crate) struct AccountClient {
    client: Client,
    origins: OriginConfig,
}

impl AccountClient {
    /// Creates the client. A missing origin is represented by `Disabled` when
    /// the dependent operation is invoked.
    pub(crate) fn new(origins: OriginConfig) -> Result<Self, AccountClientError> {
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| AccountClientError::Unavailable)?;
        Ok(Self { client, origins })
    }

    /// Validates an access code and converts the legacy aliases into typed
    /// account facts.
    pub(crate) async fn validate(
        &self,
        access_code: &str,
        time_zone: &str,
    ) -> Result<ValidatedAccount, AccountClientError> {
        let response = self
            .send(AccountRequest {
                method: Method::GET,
                group: OriginGroup::AccountApi,
                path: VALIDATE_PATH,
                query: vec![("timeZone", time_zone.to_owned())],
                body: RequestBody::Empty,
                authentication: Authentication::QueryAccessCode(access_code),
            })
            .await?;
        if !response.status().is_success() {
            return Err(AccountClientError::Unavailable);
        }
        let body = response
            .text()
            .await
            .map_err(|_| AccountClientError::Unavailable)?;
        let values = parse_response_map(&body).ok_or(AccountClientError::InvalidResponse(
            "invalid_validation_json",
        ))?;
        let response_status = values.get("status").and_then(value_as_string).ok_or(
            AccountClientError::InvalidResponse("invalid_validation_status"),
        )?;
        if !response_status.trim().eq_ignore_ascii_case("valid") {
            return Err(AccountClientError::Unauthorized);
        }

        Ok(ValidatedAccount {
            registered_identity: values
                .get("macRet")
                .and_then(value_as_string)
                .unwrap_or_default(),
            user_id: validated_value(&values, USER_ID_KEYS),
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
            founder: founder_status(&values),
            developer: values
                .get("hasDevEnv")
                .and_then(value_as_string)
                .is_some_and(|value| is_truthy(&value)),
        })
    }

    /// Refreshes the account tokens.
    pub(crate) async fn refresh(
        &self,
        refresh_token: &str,
        access_token: Option<&str>,
    ) -> Result<RefreshedTokens, AccountClientError> {
        let refresh_token = refresh_token.trim();
        if refresh_token.is_empty() {
            return Err(AccountClientError::Unauthorized);
        }
        let response = self
            .send(AccountRequest {
                method: Method::POST,
                group: OriginGroup::AccountApi,
                path: REFRESH_PATH,
                query: Vec::new(),
                body: RequestBody::Empty,
                authentication: Authentication::RefreshToken {
                    refresh_token,
                    access_token: access_token
                        .map(str::trim)
                        .filter(|token| !token.is_empty()),
                },
            })
            .await?;
        let status = response.status();
        if status.is_server_error()
            || status == StatusCode::REQUEST_TIMEOUT
            || status == StatusCode::TOO_MANY_REQUESTS
        {
            return Err(AccountClientError::Unavailable);
        }

        let body = response
            .text()
            .await
            .map_err(|_| AccountClientError::Unavailable)?;
        if body.trim().eq_ignore_ascii_case("invalid") {
            return Err(AccountClientError::Unauthorized);
        }
        let values = parse_response_map(&body)
            .ok_or(AccountClientError::InvalidResponse("invalid_refresh_json"))?;
        let Some(access_token) = values
            .get("token")
            .and_then(value_as_string)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        else {
            return if values.contains_key("error") {
                Err(AccountClientError::Unauthorized)
            } else {
                Err(AccountClientError::Unavailable)
            };
        };

        Ok(RefreshedTokens {
            access_token,
            refresh_token: values
                .get("refresh_token")
                .and_then(value_as_string)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        })
    }

    /// Reads the connector stream document.
    pub(crate) async fn version_check(
        &self,
        device_identity: &str,
        current_version: Option<&str>,
        bearer_token: &str,
    ) -> Result<VersionResponse, VersionClientError> {
        let mut body = Map::new();
        if let Some(version) = current_version {
            body.insert(
                "currentVersion".to_owned(),
                Value::String(version.to_owned()),
            );
            body.insert(
                "macEnt".to_owned(),
                Value::String(device_identity.to_owned()),
            );
        }
        let body = Value::Object(body);

        let response = self
            .send(AccountRequest {
                method: Method::POST,
                group: OriginGroup::AccountApi,
                path: VERSION_PATH,
                query: vec![("macEnt", device_identity.to_owned())],
                body: RequestBody::Json(&body),
                authentication: Authentication::Bearer(bearer_token),
            })
            .await
            .map_err(|error| match error {
                AccountClientError::Disabled(group) => VersionClientError::Disabled(group),
                _ => VersionClientError::Transport,
            })?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|_| VersionClientError::Transport)?;
        if !status.is_success() {
            return Err(VersionClientError::Status { status, body });
        }
        Ok(VersionResponse { status, body })
    }

    /// Loads the authenticated installed-application catalogue.
    pub(crate) async fn catalogue(
        &self,
        user_id: &str,
        stream: &str,
        bearer_token: &str,
    ) -> Result<Vec<AppCatalogueEntry>, AccountClientError> {
        let response = self
            .send(AccountRequest {
                method: Method::GET,
                group: OriginGroup::AccountWeb,
                path: USER_APPS_PATH,
                query: vec![
                    ("dataUserID", user_id.to_owned()),
                    ("stream", stream.to_owned()),
                    ("includeOrder", "1".to_owned()),
                ],
                body: RequestBody::Empty,
                authentication: Authentication::Bearer(bearer_token),
            })
            .await?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(AccountClientError::Unauthorized);
        }
        if !status.is_success() {
            return Err(AccountClientError::Unavailable);
        }
        let body = response
            .text()
            .await
            .map_err(|_| AccountClientError::Unavailable)?;
        parse_catalogue(&body)
    }

    /// Loads the application-store entitlements of one stream.
    #[allow(dead_code)]
    pub(crate) async fn app_store(
        &self,
        stream: &str,
        bearer_token: &str,
    ) -> Result<AppStoreData, AccountClientError> {
        let response = self
            .send(AccountRequest {
                method: Method::GET,
                group: OriginGroup::AccountWeb,
                path: APP_STORE_PATH,
                query: vec![("stream", stream.to_owned())],
                body: RequestBody::Empty,
                authentication: Authentication::Bearer(bearer_token),
            })
            .await?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(AccountClientError::Unauthorized);
        }
        if !status.is_success() {
            return Err(AccountClientError::Unavailable);
        }
        let body = response
            .text()
            .await
            .map_err(|_| AccountClientError::Unavailable)?;
        let payload: Value = serde_json::from_str(&body)
            .map_err(|_| AccountClientError::InvalidResponse("invalid_app_store_json"))?;
        let Some(payload) = payload.as_object() else {
            return Err(AccountClientError::InvalidResponse(
                "invalid_app_store_json",
            ));
        };
        let apps = payload
            .get("apps")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        Ok(AppStoreData {
            access_verified: payload
                .get("access")
                .and_then(Value::as_object)
                .and_then(|access| access.get("verified"))
                .and_then(value_as_string)
                .is_some_and(|value| is_truthy(&value)),
            is_premium: payload
                .get("isPremium")
                .and_then(value_as_string)
                .is_some_and(|value| is_truthy(&value)),
            has_charts: payload
                .get("hasCharts")
                .and_then(value_as_string)
                .is_some_and(|value| is_truthy(&value)),
            apps,
        })
    }

    async fn send(
        &self,
        request: AccountRequest<'_>,
    ) -> Result<reqwest::Response, AccountClientError> {
        let endpoint = self
            .origins
            .endpoint(request.group, request.path)
            .map_err(|error| match error {
                OriginError::Missing(group) => AccountClientError::Disabled(group),
                error => AccountClientError::Configuration(error),
            })?;
        let mut builder = self.client.request(request.method, endpoint);
        for (name, value) in request.query {
            builder = builder.query(&[(name, value)]);
        }
        match request.body {
            RequestBody::Empty => {}
            RequestBody::Json(body) => {
                builder = builder
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(serde_json::to_string(body).unwrap_or_else(|_| "{}".to_owned()));
            }
        }
        match request.authentication {
            Authentication::None => {}
            Authentication::QueryAccessCode(code) => {
                builder = builder.query(&[("code", code)]);
            }
            Authentication::RefreshToken {
                refresh_token,
                access_token,
            } => {
                let mut form = vec![("refresh_token", refresh_token.to_owned())];
                if let Some(access_token) = access_token {
                    form.push(("access_token", access_token.to_owned()));
                }
                builder = builder.form(&form);
            }
            Authentication::Bearer(token) => {
                builder = builder.bearer_auth(token);
            }
            Authentication::FormCode(code) => {
                builder = builder.form(&[("code", code)]);
            }
            Authentication::Ticket(ticket) => {
                builder = builder.bearer_auth(ticket);
            }
            Authentication::ThirdParty { header, value } => {
                builder = builder.header(header, value);
            }
        }

        let started = Instant::now();
        let origin = self
            .origins
            .get(request.group)
            .map(|base| base.origin())
            .unwrap_or_default();
        let response = builder.send().await.map_err(|error| {
            tracing::debug!(
                group = %request.group,
                origin = %origin,
                path = request.path,
                duration_ms = started.elapsed().as_millis() as u64,
                failure_class = transport_failure(&error),
                "The account origin request failed"
            );
            AccountClientError::Unavailable
        })?;
        let status = response.status();
        tracing::debug!(
            group = %request.group,
            origin = %origin,
            path = request.path,
            status = status.as_u16(),
            duration_ms = started.elapsed().as_millis() as u64,
            failure_class = if status.is_success() { "none" } else { "http_status" },
            "The account origin request completed"
        );
        Ok(response)
    }
}

pub(crate) fn transport_failure(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_body() || error.is_decode() {
        "body"
    } else if error.is_request() {
        "request"
    } else {
        "transport"
    }
}

fn parse_response_map(body: &str) -> Option<Map<String, Value>> {
    let value: Value = serde_json::from_str(body).ok()?;
    match value {
        Value::Object(map) => Some(map),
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
    PREMIUM_KEYS
        .iter()
        .filter_map(|key| values.get(*key).and_then(value_as_string))
        .any(|value| is_truthy(&value))
}

fn founder_status(values: &Map<String, Value>) -> bool {
    FOUNDER_KEYS
        .iter()
        .find_map(|key| values.get(*key).and_then(value_as_string))
        .is_some_and(|value| is_truthy(&value))
}

fn parse_catalogue(body: &str) -> Result<Vec<AppCatalogueEntry>, AccountClientError> {
    let body = body
        .trim_start_matches(|character: char| character == '\u{feff}' || character.is_whitespace());
    let payload: Value = serde_json::from_str(body)
        .map_err(|_| AccountClientError::InvalidResponse("invalid_app_catalogue_json"))?;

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
        _ => {
            return Err(AccountClientError::InvalidResponse(
                "invalid_app_catalogue_json",
            ))
        }
    };
    if apps.is_empty() {
        return Err(AccountClientError::InvalidResponse("empty_app_catalogue"));
    }

    let mut entries = Vec::with_capacity(apps.len());
    for (id, app) in &apps {
        let Some(app) = app.as_object() else {
            return Err(AccountClientError::InvalidResponse(
                "invalid_app_catalogue_entry",
            ));
        };
        let Some(folder_name) = app.get("folderName").and_then(Value::as_str) else {
            return Err(AccountClientError::InvalidResponse(
                "invalid_app_catalogue_folder",
            ));
        };
        if folder_name.trim().is_empty() {
            return Err(AccountClientError::InvalidResponse(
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

fn app_property(app: &Map<String, Value>, name: &str) -> Option<String> {
    app.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    use super::{
        founder_status, parse_catalogue, parse_response_map, premium_status, validated_value,
        AccountClientError,
    };
    use serde_json::json;

    #[test]
    fn reads_the_original_root_session_values() {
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

        let values =
            parse_response_map(&json!({ "isFounder": false, "founder": true }).to_string())
                .expect("response map");
        assert!(
            !founder_status(&values),
            "the first present founder alias keeps the original precedence"
        );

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
            AccountClientError::InvalidResponse("invalid_app_catalogue_folder")
        ));
    }
}
