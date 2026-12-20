//! The update check of the coordinator.
//!
//! The original launcher asks the backend of efbX for the version of the
//! account before it starts the connector, compares the answer with the
//! version of the installed application and hands the update over to the
//! coordinator when the versions differ.
//!
//! The port performs the same check with the session of the account and
//! reports the result to the shell. The port also downloads the installer of
//! the update and verifies it against the manifest of the release, the way
//! the original launcher does. The port does not run the installer: the
//! installer of efbX replaces the installed application of the vendor and the
//! packaging of the launcher is still open.
//!
//! The source is the decompiled `Program.cs` of the launcher under
//! `tools/work/decompiled/launcher/efbXLauncher/`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::account_session::{AccountSessionService, AuthenticatedSession};

/// The time that the client of the installer waits for the download.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// The largest installer that the port accepts.
const INSTALLER_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// The report of the update check of the coordinator.
///
/// The original keeps the answer of the backend in the fields of its
/// `VersionCheckResult` and writes the decision of the update in its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReport {
    /// The version of the installed application.
    pub installed_version: String,
    /// The version that the backend publishes.
    pub latest_version: Option<String>,
    /// Whether the installed application is older than the published one.
    pub update_required: bool,
    /// Whether the device has to sign in before the update can run.
    pub requires_device_sign_in: bool,
    /// Whether the backend knows the device.
    pub device_known: Option<bool>,
    /// The way that the backend resolved the stream of the account.
    pub stream_resolution: String,
    /// The address of the installer that the backend publishes.
    pub download_url: Option<String>,
    /// The address that the backend downloads the installer from.
    pub auto_download: Option<String>,
    /// The digest of the installer of the update.
    pub updater_sha256: Option<String>,
    /// The size of the installer of the update.
    pub updater_size_bytes: Option<i64>,
    /// The way that the report was made.
    pub source: &'static str,
    /// The reason that the report does not name an update.
    pub detail: String,
}

impl UpdateReport {
    /// The report of a check that could not name an update.
    fn failed(installed_version: &str, source: &'static str, detail: impl Into<String>) -> Self {
        Self {
            installed_version: installed_version.to_owned(),
            latest_version: None,
            update_required: false,
            requires_device_sign_in: false,
            device_known: None,
            stream_resolution: "unknown".to_owned(),
            download_url: None,
            auto_download: None,
            updater_sha256: None,
            updater_size_bytes: None,
            source,
            detail: detail.into(),
        }
    }
}

/// Checks the version of the connector against the backend of efbX.
///
/// The original launcher performs the check before it starts the connector
/// and repeats it while the backend cannot be reached. The port checks the
/// version when it restores the account session, because the check of the
/// version needs the session of the account.
///
/// The check is skipped when update checks are disabled in the consent of
/// the privacy, so the pilot is not nagged about an update they did not ask
/// for.
pub async fn check_update(
    service: &AccountSessionService,
    session: &AuthenticatedSession,
    installed_version: Option<&str>,
    privacy_consent_path: Option<&Path>,
) -> UpdateReport {
    let installed = installed_version.unwrap_or_default().trim().to_owned();
    if !super::local_preferences::update_checks_enabled(privacy_consent_path) {
        return UpdateReport::failed(
            &installed,
            "update_checks_disabled",
            "Update checks are skipped; auto updates are disabled by the pilot.",
        );
    }
    match service.version_check(session, installed_version).await {
        Ok(body) => parse_version_check(&body, &installed),
        Err(failure) => {
            UpdateReport::failed(&installed, "version_check_failed", failure.to_string())
        }
    }
}

/// Reads the answer of the backend of the version check.
///
/// The original launcher accepts the answer of the backend only when it
/// names a stream, when it knows the device and when it publishes the
/// version of the update.
fn parse_version_check(body: &str, installed_version: &str) -> UpdateReport {
    let mut report = UpdateReport::failed(installed_version, "invalid_response", "");
    let Ok(document) = serde_json::from_str::<Value>(body) else {
        report.detail = "The update server did not answer with a JSON document.".to_owned();
        return report;
    };
    if document.get("success").and_then(Value::as_bool) != Some(true) {
        report.detail = "The update server could not resolve the app stream.".to_owned();
        return report;
    }
    let Some(device_known) = document.get("deviceKnown").and_then(Value::as_bool) else {
        report.detail =
            "Update checkVersion.php from the network/login fix before using this launcher."
                .to_owned();
        return report;
    };
    report.device_known = Some(device_known);
    if !device_known {
        report.source = "device_sign_in_required";
        report.requires_device_sign_in = true;
        report.detail = "The device is not registered; the account has to sign in.".to_owned();
        return report;
    }

    let Some(latest_version) = document
        .get("latestVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|version| !version.is_empty())
    else {
        report.detail = "Could not read latestVersion from version check response.".to_owned();
        return report;
    };
    let Some(auto_download) = document
        .get("autoDownload")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|address| !address.is_empty())
    else {
        report.detail = "Could not read autoDownload from version check response.".to_owned();
        return report;
    };

    let sha256 = document.get("updaterSha256");
    let size = document.get("updaterSizeBytes");
    match (sha256, size) {
        (None, None) => {}
        (Some(sha256), Some(size)) => {
            let Some(sha256) = sha256.as_str() else {
                report.detail =
                    "Update server returned invalid updater integrity metadata.".to_owned();
                return report;
            };
            let sha256 = sha256.to_ascii_lowercase();
            let Some(size) = size.as_i64() else {
                report.detail =
                    "Update server returned invalid updater integrity metadata.".to_owned();
                return report;
            };
            if !is_sha256_digest(&sha256) || size < 1 {
                report.detail =
                    "Update server returned invalid updater integrity metadata.".to_owned();
                return report;
            }
            report.updater_sha256 = Some(sha256);
            report.updater_size_bytes = Some(size);
        }
        _ => {
            report.detail =
                "Update server returned incomplete updater integrity metadata.".to_owned();
            return report;
        }
    }

    report.source = "version_check";
    report.latest_version = Some(latest_version.to_owned());
    report.auto_download = Some(auto_download.to_owned());
    report.download_url = document
        .get("downloadUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|address| !address.is_empty())
        .map(str::to_owned);
    report.stream_resolution = document
        .get("streamResolution")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|stream| !stream.is_empty())
        .unwrap_or("unknown")
        .to_owned();
    report.update_required = !versions_match(installed_version, latest_version);
    report.detail = String::new();
    report
}

/// Whether the installed version and the published version are the same.
///
/// The original removes the build metadata of the version and compares the
/// rest of the version without the case.
pub fn versions_match(installed: &str, latest: &str) -> bool {
    normalise_version(installed).eq_ignore_ascii_case(&normalise_version(latest))
}

/// The version without the build metadata.
///
/// The original answers `0.0.0` for an empty version.
pub fn normalise_version(version: &str) -> String {
    let trimmed = version.trim();
    if trimmed.is_empty() {
        return "0.0.0".to_owned();
    }
    match trimmed.split_once('+') {
        Some((head, _)) => head.to_owned(),
        None => trimmed.to_owned(),
    }
}

/// Whether the digest is the digest of a file.
///
/// The original accepts the digest of the installer only when it is written
/// with 64 hexadecimal characters.
fn is_sha256_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The failure of the download of the installer of the update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallerError {
    /// The network or the disk failed.
    Transport(String),
    /// The installer does not match the manifest of the release.
    Rejected(String),
}

impl std::fmt::Display for InstallerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(message) | Self::Rejected(message) => formatter.write_str(message),
        }
    }
}

/// Downloads the installer of the update and verifies it.
///
/// The original launcher downloads the installer of the update into the
/// temporary folder of efbX, checks the size that the manifest of the
/// release publishes, checks that the file is a Windows executable and checks
/// the digest of the file against the manifest. The port performs the same
/// steps and answers the path of the verified installer.
pub async fn download_installer(
    download_url: &str,
    latest_version: &str,
    expected_sha256: Option<&str>,
    expected_size_bytes: Option<i64>,
) -> Result<PathBuf, InstallerError> {
    let safe_version = safe_file_name(latest_version);
    let download_folder = std::env::temp_dir()
        .join("efbX")
        .join("updates")
        .join(unique_folder());
    std::fs::create_dir_all(&download_folder)
        .map_err(|error| InstallerError::Transport(error.to_string()))?;
    let installer_path = download_folder.join(format!("efbX_Updater_{safe_version}.exe"));

    let client = Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|error| InstallerError::Transport(error.to_string()))?;
    let response = client
        .get(download_url)
        .send()
        .await
        .map_err(|error| InstallerError::Transport(error.to_string()))?;
    if !response.status().is_success() {
        return Err(InstallerError::Transport(format!(
            "The update server answered with the status {}.",
            response.status().as_u16()
        )));
    }

    let total_bytes = response.content_length();
    if let (Some(expected), Some(total)) = (expected_size_bytes, total_bytes) {
        if expected >= 0 && total != expected as u64 {
            return Err(InstallerError::Rejected(
                "Update download size does not match the release manifest.".to_owned(),
            ));
        }
    }

    let mut bytes: Vec<u8> = Vec::new();
    let mut first_byte = 0_u8;
    let mut second_byte = 0_u8;
    let mut response = response;
    loop {
        let Some(part) = response
            .chunk()
            .await
            .map_err(|error| InstallerError::Transport(error.to_string()))?
        else {
            break;
        };
        if bytes.is_empty() {
            if let Some(byte) = part.first() {
                first_byte = *byte;
            }
            if let Some(byte) = part.get(1) {
                second_byte = *byte;
            }
        }
        if bytes.len() as u64 + part.len() as u64 > INSTALLER_LIMIT {
            return Err(InstallerError::Rejected(
                "The installer of the update is too large.".to_owned(),
            ));
        }
        bytes.extend_from_slice(&part);
    }

    let downloaded_bytes = bytes.len() as u64;
    if downloaded_bytes < 2 || first_byte != b'M' || second_byte != b'Z' {
        return Err(InstallerError::Rejected(
            "Downloaded updater is not a Windows executable.".to_owned(),
        ));
    }
    if let Some(expected) = expected_size_bytes {
        if expected >= 0 && downloaded_bytes != expected as u64 {
            return Err(InstallerError::Rejected(
                "Downloaded updater size does not match the release manifest.".to_owned(),
            ));
        }
    }
    if let Some(expected) = expected_sha256 {
        if !expected.trim().is_empty() {
            let actual = hex(&Sha256::digest(&bytes));
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(InstallerError::Rejected(
                    "Downloaded updater hash does not match the release manifest.".to_owned(),
                ));
            }
        }
    }

    std::fs::write(&installer_path, &bytes)
        .map_err(|error| InstallerError::Transport(error.to_string()))?;
    Ok(installer_path)
}

/// The name of a file that the file system of Windows accepts.
///
/// The original replaces every character that Windows does not accept in the
/// name of a file with an underline.
fn safe_file_name(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            ) || (character as u32) < 0x20
            {
                '_'
            } else {
                character
            }
        })
        .collect()
}

/// The name of the temporary folder of the download.
///
/// The original names the folder with a GUID.
fn unique_folder() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}{:x}", std::process::id(), nanos, counter)
}

/// The hexadecimal text of a digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        hex, normalise_version, parse_version_check, safe_file_name, versions_match, UpdateReport,
    };

    /// The answer of the backend that names an update.
    fn answer() -> String {
        serde_json::json!({
            "success": true,
            "deviceKnown": true,
            "latestVersion": "1.2.0",
            "downloadUrl": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
            "streamResolution": "authenticated",
            "updaterSha256": "a".repeat(64),
            "updaterSizeBytes": 1234
        })
        .to_string()
    }

    #[test]
    fn reads_the_update_of_the_backend() {
        let report = parse_version_check(&answer(), "1.1.0");
        let digest = "a".repeat(64);

        assert_eq!(report.source, "version_check");
        assert_eq!(report.installed_version, "1.1.0");
        assert_eq!(report.latest_version.as_deref(), Some("1.2.0"));
        assert!(report.update_required);
        assert!(!report.requires_device_sign_in);
        assert_eq!(report.device_known, Some(true));
        assert_eq!(report.stream_resolution, "authenticated");
        assert_eq!(report.updater_size_bytes, Some(1234));
        assert_eq!(report.updater_sha256.as_deref(), Some(digest.as_str()));
        assert!(report.detail.is_empty());
    }

    #[test]
    fn reports_no_update_for_the_installed_version() {
        let report = parse_version_check(&answer(), "1.2.0");

        assert!(!report.update_required);
    }

    #[test]
    fn reports_the_device_that_has_to_sign_in() {
        let body = serde_json::json!({
            "success": true,
            "deviceKnown": false,
            "latestVersion": "1.2.0",
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe"
        })
        .to_string();

        let report = parse_version_check(&body, "1.1.0");

        assert_eq!(report.source, "device_sign_in_required");
        assert!(report.requires_device_sign_in);
        assert!(!report.update_required);
        assert_eq!(report.device_known, Some(false));
    }

    #[test]
    fn refuses_an_answer_without_a_stream() {
        let body = serde_json::json!({ "success": false }).to_string();

        let report = parse_version_check(&body, "1.1.0");

        assert_eq!(report.source, "invalid_response");
        assert!(!report.update_required);
        assert_eq!(
            report.detail,
            "The update server could not resolve the app stream."
        );
    }

    #[test]
    fn refuses_an_answer_without_the_version_of_the_update() {
        let body = serde_json::json!({
            "success": true,
            "deviceKnown": true,
            "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe"
        })
        .to_string();

        let report = parse_version_check(&body, "1.1.0");

        assert_eq!(
            report.detail,
            "Could not read latestVersion from version check response."
        );
    }

    #[test]
    fn refuses_incomplete_integrity_metadata() {
        let mut document: serde_json::Value = serde_json::from_str(&answer()).expect("the answer");
        document
            .as_object_mut()
            .expect("the answer document")
            .remove("updaterSizeBytes");

        let report = parse_version_check(&document.to_string(), "1.1.0");

        assert_eq!(
            report.detail,
            "Update server returned incomplete updater integrity metadata."
        );
    }

    #[test]
    fn refuses_invalid_integrity_metadata() {
        let mut document: serde_json::Value = serde_json::from_str(&answer()).expect("the answer");
        document["updaterSha256"] = serde_json::json!("not-a-digest");

        let report = parse_version_check(&document.to_string(), "1.1.0");

        assert_eq!(
            report.detail,
            "Update server returned invalid updater integrity metadata."
        );
    }

    #[test]
    fn compares_the_versions_without_the_build_metadata() {
        assert!(versions_match("1.2.0", "1.2.0"));
        assert!(versions_match("1.2.0+build7", "1.2.0"));
        assert!(versions_match(" 1.2.0 ", "1.2.0"));
        assert!(!versions_match("1.2.0", "1.2.1"));
        assert_eq!(normalise_version(""), "0.0.0");
        assert_eq!(normalise_version("1.2.0+build7"), "1.2.0");
    }

    #[test]
    fn builds_the_report_of_a_failed_check() {
        let report = UpdateReport::failed("1.1.0", "version_check_failed", "no backend");

        assert!(!report.update_required);
        assert_eq!(report.source, "version_check_failed");
        assert_eq!(report.detail, "no backend");
    }

    #[test]
    fn names_the_file_of_the_installer_the_way_windows_accepts_it() {
        assert_eq!(safe_file_name("1.2.0"), "1.2.0");
        assert_eq!(safe_file_name("1.2.0/beta"), "1.2.0_beta");
        assert_eq!(safe_file_name("1.2.0:beta"), "1.2.0_beta");
        assert_eq!(safe_file_name("1.2.0?beta"), "1.2.0_beta");
    }

    #[test]
    fn writes_the_digest_of_a_digest() {
        assert_eq!(hex(&[0x00, 0x0f, 0xff]), "000fff");
    }
}
