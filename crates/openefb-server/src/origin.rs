//! Configuration and validation for outbound service origins.
//!
//! The connector keeps the local API independent from the services that back
//! the account, artifacts, data, and social features. Every such service has
//! its own base URL. No base URL has a built-in default, so a missing value
//! disables the dependent feature instead of silently contacting a legacy
//! service.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use url::Url;

use super::legacy_migration::is_legacy_controlled_host;

/// The environment variable that selects the origin configuration profile.
pub const ORIGIN_PROFILE_ENV: &str = "OPENEFB_ORIGIN_PROFILE";

/// The independently replaceable outbound service groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OriginGroup {
    AccountApi,
    AccountWeb,
    AccountPortal,
    Artifacts,
    StaticData,
    Weather,
    Social,
    Presence,
    Discord,
    Billing,
    Maps,
    History,
    ThirdParty,
}

impl OriginGroup {
    /// Every group in configuration order.
    pub const ALL: [Self; 13] = [
        Self::AccountApi,
        Self::AccountWeb,
        Self::AccountPortal,
        Self::Artifacts,
        Self::StaticData,
        Self::Weather,
        Self::Social,
        Self::Presence,
        Self::Discord,
        Self::Billing,
        Self::Maps,
        Self::History,
        Self::ThirdParty,
    ];

    /// The stable name used in diagnostics and configuration.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AccountApi => "account_api",
            Self::AccountWeb => "account_web",
            Self::AccountPortal => "account_portal",
            Self::Artifacts => "artifacts",
            Self::StaticData => "static_data",
            Self::Weather => "weather",
            Self::Social => "social",
            Self::Presence => "presence",
            Self::Discord => "discord",
            Self::Billing => "billing",
            Self::Maps => "maps",
            Self::History => "history",
            Self::ThirdParty => "third_party",
        }
    }

    /// The environment variable that configures this group.
    pub const fn environment_variable(self) -> &'static str {
        match self {
            Self::AccountApi => "OPENEFB_ORIGIN_ACCOUNT_API",
            Self::AccountWeb => "OPENEFB_ORIGIN_ACCOUNT_WEB",
            Self::AccountPortal => "OPENEFB_ORIGIN_ACCOUNT_PORTAL",
            Self::Artifacts => "OPENEFB_ORIGIN_ARTIFACTS",
            Self::StaticData => "OPENEFB_ORIGIN_STATIC_DATA",
            Self::Weather => "OPENEFB_ORIGIN_WEATHER",
            Self::Social => "OPENEFB_ORIGIN_SOCIAL",
            Self::Presence => "OPENEFB_ORIGIN_PRESENCE",
            Self::Discord => "OPENEFB_ORIGIN_DISCORD",
            Self::Billing => "OPENEFB_ORIGIN_BILLING",
            Self::Maps => "OPENEFB_ORIGIN_MAPS",
            Self::History => "OPENEFB_ORIGIN_HISTORY",
            Self::ThirdParty => "OPENEFB_ORIGIN_THIRD_PARTY",
        }
    }
}

impl fmt::Display for OriginGroup {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The policy profile that validates configured origins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OriginProfile {
    /// Normal runtime policy. Legacy efbX-controlled hosts are rejected.
    #[default]
    Standard,
    /// An explicit profile for controlled migration tests only.
    MigrationTest,
}

impl OriginProfile {
    /// Parses a profile name.
    pub fn parse(value: &str) -> Result<Self, OriginError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "standard" => Ok(Self::Standard),
            "migration-test" => Ok(Self::MigrationTest),
            _ => Err(OriginError::InvalidProfile),
        }
    }

    /// The stable profile name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::MigrationTest => "migration-test",
        }
    }
}

impl fmt::Display for OriginProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A failure in an origin configuration or URL policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginError {
    /// The group has no configured base URL.
    Missing(OriginGroup),
    /// The configured value is not a valid absolute base URL.
    InvalidUrl {
        group: OriginGroup,
        reason: &'static str,
    },
    /// A non-loopback service must use HTTPS.
    InsecureTransport(OriginGroup),
    /// A base URL must not contain credentials, a query, or a fragment.
    ForbiddenUrlComponent(OriginGroup),
    /// A legacy endpoint path is not valid.
    InvalidEndpoint(OriginGroup),
    /// The selected profile name is not supported.
    InvalidProfile,
    /// A normal profile cannot use an efbX-controlled host.
    LegacyOrigin(OriginGroup),
    /// A returned URL does not use HTTPS.
    InsecureReturnedUrl,
    /// A returned URL has credentials or no host.
    InvalidReturnedUrl,
    /// A returned URL uses a host outside the explicit allowlist.
    DisallowedReturnedHost(String),
    /// A returned URL uses a legacy host outside the migration profile.
    LegacyReturnedHost,
}

impl fmt::Display for OriginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(group) => write!(formatter, "origin_not_configured:{group}"),
            Self::InvalidUrl { group, reason } => {
                write!(formatter, "invalid_origin:{group}:{reason}")
            }
            Self::InsecureTransport(group) => {
                write!(formatter, "insecure_origin_transport:{group}")
            }
            Self::ForbiddenUrlComponent(group) => {
                write!(formatter, "forbidden_origin_url_component:{group}")
            }
            Self::InvalidEndpoint(group) => write!(formatter, "invalid_origin_endpoint:{group}"),
            Self::InvalidProfile => formatter.write_str("invalid_origin_profile"),
            Self::LegacyOrigin(group) => write!(formatter, "legacy_origin_not_allowed:{group}"),
            Self::InsecureReturnedUrl => formatter.write_str("insecure_returned_url"),
            Self::InvalidReturnedUrl => formatter.write_str("invalid_returned_url"),
            Self::DisallowedReturnedHost(host) => {
                write!(formatter, "disallowed_returned_host:{host}")
            }
            Self::LegacyReturnedHost => formatter.write_str("legacy_returned_host_not_allowed"),
        }
    }
}

impl std::error::Error for OriginError {}

/// One validated outbound service base URL.
#[derive(Debug, Clone)]
pub struct OriginBase {
    url: Url,
}

impl OriginBase {
    /// Parses and validates one base URL under the selected profile.
    pub fn parse(
        group: OriginGroup,
        value: &str,
        profile: OriginProfile,
    ) -> Result<Self, OriginError> {
        let url = Url::parse(value).map_err(|_| OriginError::InvalidUrl {
            group,
            reason: "not_an_absolute_url",
        })?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(OriginError::ForbiddenUrlComponent(group));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(OriginError::ForbiddenUrlComponent(group));
        }
        let Some(host) = url.host_str() else {
            return Err(OriginError::InvalidUrl {
                group,
                reason: "missing_host",
            });
        };
        if host.is_empty() || host.contains('*') {
            return Err(OriginError::InvalidUrl {
                group,
                reason: "invalid_host",
            });
        }
        if profile == OriginProfile::Standard && is_legacy_controlled_host(host) {
            return Err(OriginError::LegacyOrigin(group));
        }

        match (group, url.scheme()) {
            (_, "https") => {}
            (_, "http") if is_loopback_url(&url) => {}
            (_, "http") => return Err(OriginError::InsecureTransport(group)),
            (OriginGroup::Presence, "wss") => {}
            (OriginGroup::Presence, "ws") if is_loopback_url(&url) => {}
            (OriginGroup::Presence, "ws") => return Err(OriginError::InsecureTransport(group)),
            _ => {
                return Err(OriginError::InvalidUrl {
                    group,
                    reason: "unsupported_scheme",
                })
            }
        }

        Ok(Self { url })
    }

    /// The validated base URL.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The canonical origin, without a trailing slash.
    pub fn origin(&self) -> String {
        let host = self
            .url
            .host()
            .map(|host| host.to_string())
            .unwrap_or_default();
        let mut origin = format!("{}://{host}", self.url.scheme());
        if let Some(port) = self.url.port() {
            origin.push(':');
            origin.push_str(&port.to_string());
        }
        origin
    }

    /// Builds a legacy endpoint below this base URL.
    ///
    /// The path is appended to a configured path prefix. Query parameters are
    /// added by the HTTP client after this method returns.
    pub fn endpoint(&self, group: OriginGroup, path: &str) -> Result<Url, OriginError> {
        if !path.starts_with('/') || path.contains('?') || path.contains('#') {
            return Err(OriginError::InvalidEndpoint(group));
        }

        let mut endpoint = self.url.clone();
        let prefix = endpoint.path().trim_end_matches('/');
        let suffix = path.trim_start_matches('/');
        endpoint.set_path(&format!("{prefix}/{suffix}"));
        endpoint.set_query(None);
        endpoint.set_fragment(None);
        Ok(endpoint)
    }
}

/// The configured base URLs of all outbound service groups.
#[derive(Debug, Clone)]
pub struct OriginConfig {
    groups: [Option<OriginBase>; OriginGroup::ALL.len()],
    profile: OriginProfile,
}

impl Default for OriginConfig {
    fn default() -> Self {
        Self {
            groups: [const { None }; OriginGroup::ALL.len()],
            profile: OriginProfile::Standard,
        }
    }
}

impl OriginConfig {
    /// Creates an empty configuration under the selected profile.
    pub fn with_profile(profile: OriginProfile) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }

    /// Reads the origin configuration from the process environment.
    ///
    /// Blank values are treated as absent. Invalid values fail startup with
    /// the affected group in the diagnostic; the value itself is not logged.
    pub fn from_env() -> Result<Self, OriginError> {
        let profile_value = match std::env::var_os(ORIGIN_PROFILE_ENV) {
            Some(value) => value
                .to_str()
                .ok_or(OriginError::InvalidProfile)?
                .to_owned(),
            None => String::new(),
        };
        let profile = OriginProfile::parse(&profile_value)?;
        let mut config = Self::with_profile(profile);
        for group in OriginGroup::ALL {
            let value = match std::env::var_os(group.environment_variable()) {
                Some(value) => Some(
                    value
                        .to_str()
                        .ok_or(OriginError::InvalidUrl {
                            group,
                            reason: "not_utf8",
                        })?
                        .to_owned(),
                ),
                None => None,
            };
            config.set(group, value.as_deref())?;
        }
        Ok(config)
    }

    /// Configures one group. A blank or absent value clears the group.
    pub fn set(&mut self, group: OriginGroup, value: Option<&str>) -> Result<(), OriginError> {
        let index = group_index(group);
        let value = value.map(str::trim).filter(|value| !value.is_empty());
        self.groups[index] = match value {
            Some(value) => Some(OriginBase::parse(group, value, self.profile)?),
            None => None,
        };
        Ok(())
    }

    /// The selected validation profile.
    pub fn profile(&self) -> OriginProfile {
        self.profile
    }

    /// The base URL of one group, when it is configured.
    pub fn get(&self, group: OriginGroup) -> Option<&OriginBase> {
        self.groups[group_index(group)].as_ref()
    }

    /// Builds a legacy endpoint of one group.
    pub fn endpoint(&self, group: OriginGroup, path: &str) -> Result<Url, OriginError> {
        self.get(group)
            .ok_or(OriginError::Missing(group))?
            .endpoint(group, path)
    }

    /// The canonical origin of the account portal, when it is configured.
    pub fn account_portal_origin(&self) -> Option<String> {
        self.get(OriginGroup::AccountPortal).map(OriginBase::origin)
    }

    /// The configured groups and their canonical origins.
    ///
    /// The values are safe to log because credentials, queries, and fragments
    /// are rejected when a base URL is parsed.
    pub fn configured_origins(&self) -> Vec<(OriginGroup, String)> {
        OriginGroup::ALL
            .into_iter()
            .filter_map(|group| self.get(group).map(|base| (group, base.origin())))
            .collect()
    }
}

/// Validates a URL returned by an upstream before it is fetched or opened.
///
/// The URL must use HTTPS and its host must exactly match, or be a subdomain
/// of, one of the explicitly allowed hosts.
pub fn validate_returned_url(
    value: &str,
    allowed_hosts: &[&str],
    profile: OriginProfile,
) -> Result<Url, OriginError> {
    let url = Url::parse(value).map_err(|_| OriginError::InvalidReturnedUrl)?;
    if url.scheme() != "https" {
        return Err(OriginError::InsecureReturnedUrl);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(OriginError::InvalidReturnedUrl);
    }
    let Some(host) = url.host_str() else {
        return Err(OriginError::InvalidReturnedUrl);
    };
    let host = host.to_ascii_lowercase();

    let allowed = allowed_hosts.iter().any(|allowed| {
        let allowed = allowed.trim().trim_start_matches('.').to_ascii_lowercase();
        !allowed.is_empty() && (host == allowed || host.ends_with(&format!(".{allowed}")))
    });
    if !allowed {
        return Err(OriginError::DisallowedReturnedHost(host));
    }
    if profile == OriginProfile::Standard && is_legacy_controlled_host(&host) {
        return Err(OriginError::LegacyReturnedHost);
    }
    Ok(url)
}

fn group_index(group: OriginGroup) -> usize {
    OriginGroup::ALL
        .iter()
        .position(|candidate| *candidate == group)
        .expect("every origin group has an index")
}

fn is_loopback_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    IpAddr::from_str(host).is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::{validate_returned_url, OriginConfig, OriginError, OriginGroup, OriginProfile};
    use url::Url;

    #[test]
    fn accepts_only_the_explicit_migration_profile_name() {
        assert_eq!(
            OriginProfile::parse("migration-test"),
            Ok(OriginProfile::MigrationTest)
        );
        assert_eq!(
            OriginProfile::parse("migration_test"),
            Err(OriginError::InvalidProfile)
        );
        assert_eq!(
            OriginProfile::parse("unknown"),
            Err(OriginError::InvalidProfile)
        );
    }

    #[test]
    fn has_no_built_in_service_origins() {
        let config = OriginConfig::default();
        assert!(config.configured_origins().is_empty());
        assert_eq!(
            config.endpoint(OriginGroup::AccountApi, "/auth/validate.php"),
            Err(OriginError::Missing(OriginGroup::AccountApi))
        );
    }

    #[test]
    fn accepts_https_and_loopback_http_services() {
        let mut config = OriginConfig::default();
        config
            .set(OriginGroup::AccountApi, Some("https://api.example.test"))
            .expect("configure HTTPS service");
        config
            .set(OriginGroup::AccountWeb, Some("http://127.0.0.1:8080/api"))
            .expect("configure loopback service");

        assert_eq!(
            config
                .endpoint(OriginGroup::AccountApi, "/auth/validate.php")
                .expect("endpoint"),
            Url::parse("https://api.example.test/auth/validate.php").expect("URL")
        );
        assert_eq!(
            config
                .endpoint(OriginGroup::AccountWeb, "/php/getUserApps.php")
                .expect("endpoint"),
            Url::parse("http://127.0.0.1:8080/api/php/getUserApps.php").expect("URL")
        );
    }

    #[test]
    fn accepts_secure_websocket_presence_origins() {
        let mut config = OriginConfig::default();
        config
            .set(
                OriginGroup::Presence,
                Some("wss://presence.example.test/socket"),
            )
            .expect("configure the secure presence service");
        assert_eq!(
            config
                .endpoint(OriginGroup::Presence, "/ws")
                .expect("presence endpoint"),
            Url::parse("wss://presence.example.test/socket/ws").expect("URL")
        );
        assert_eq!(
            config
                .get(OriginGroup::Presence)
                .expect("presence base")
                .origin(),
            "wss://presence.example.test"
        );

        assert_eq!(
            config.set(
                OriginGroup::Presence,
                Some("ws://presence.example.test/socket")
            ),
            Err(OriginError::InsecureTransport(OriginGroup::Presence))
        );
    }

    #[test]
    fn rejects_insecure_remote_and_ambiguous_base_urls() {
        let mut config = OriginConfig::default();
        assert_eq!(
            config.set(OriginGroup::Social, Some("http://social.example.test")),
            Err(OriginError::InsecureTransport(OriginGroup::Social))
        );
        assert_eq!(
            config.set(
                OriginGroup::Social,
                Some("https://user:secret@social.example.test")
            ),
            Err(OriginError::ForbiddenUrlComponent(OriginGroup::Social))
        );
        assert_eq!(
            config.set(
                OriginGroup::Social,
                Some("https://social.example.test?token=secret")
            ),
            Err(OriginError::ForbiddenUrlComponent(OriginGroup::Social))
        );
    }

    #[test]
    fn rejects_legacy_origins_unless_the_migration_profile_is_explicit() {
        let mut config = OriginConfig::default();
        assert_eq!(
            config.set(OriginGroup::AccountApi, Some("https://legacy.example.test")),
            Ok(())
        );

        let mut legacy = OriginConfig::default();
        let legacy_host = format!("https://{}/", legacy_migration_host());
        assert_eq!(
            legacy.set(OriginGroup::AccountApi, Some(&legacy_host)),
            Err(OriginError::LegacyOrigin(OriginGroup::AccountApi))
        );

        let mut migration = OriginConfig::with_profile(OriginProfile::MigrationTest);
        assert_eq!(
            migration.set(OriginGroup::AccountApi, Some(&legacy_host)),
            Ok(())
        );
    }

    #[test]
    fn validates_returned_urls_against_the_explicit_host_allowlist() {
        let allowed = validate_returned_url(
            "https://bucket.r2.cloudflarestorage.com/image.png?signature=x",
            &["r2.cloudflarestorage.com"],
            OriginProfile::Standard,
        )
        .expect("allowed URL");
        assert_eq!(allowed.host_str(), Some("bucket.r2.cloudflarestorage.com"));

        assert_eq!(
            validate_returned_url(
                "http://bucket.r2.cloudflarestorage.com/image.png",
                &["r2.cloudflarestorage.com"],
                OriginProfile::Standard,
            ),
            Err(OriginError::InsecureReturnedUrl)
        );
        assert_eq!(
            validate_returned_url(
                "https://attacker.invalid/image.png",
                &["r2.cloudflarestorage.com"],
                OriginProfile::Standard,
            ),
            Err(OriginError::DisallowedReturnedHost(
                "attacker.invalid".to_owned()
            ))
        );
    }

    fn legacy_migration_host() -> &'static str {
        // Keep the literal in the migration allowlist rather than this test.
        super::super::legacy_migration::LEGACY_CONTROLLED_SUFFIXES[0]
    }
}
