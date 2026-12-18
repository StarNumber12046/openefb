//! The `%APPDATA%\efbX\Settings.json` lifecycle.
//!
//! The original connector does not simply overwrite the settings file. It
//! repairs a corrupt file at startup, keeps a last-known-good backup next to
//! it, writes an hourly history and replaces the file atomically. This
//! module reproduces that behavior so the unchanged frontend can store its
//! preferences without losing the account session.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

/// The refresh credentials that never reach the frontend.
///
/// The original compares the property names without regard to case.
const REFRESH_CREDENTIAL_KEYS: &[&str] = &[
    "refreshToken",
    "temp_refreshToken",
    "vatsimRefreshToken",
    "simbrief_refresh_token",
    "refresh_token",
];

/// The account connection values that the client-safe settings drop before
/// the account-owned connections are applied again.
const ROOT_CONNECTION_KEYS: &[&str] = &[
    "vatsimAccessToken",
    "vatsimRefreshToken",
    "vatsimUser",
    "simbrief_access_token",
    "simbrief_refresh_token",
    "simbrief_expires_in",
    "simbrief_token_type",
    "simbrief_refresh_token_available",
];

/// The shortest interval between two last-known-good backups.
const BACKUP_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// The shortest interval between two historical backups.
const HISTORY_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// The number of historical backups that are kept.
const MAX_HISTORY_FILES: usize = 20;

/// The name of the last-known-good backup.
const BACKUP_FILE_NAME: &str = "Settings.backup.json";

/// The directory that holds the historical backups.
const HISTORY_DIRECTORY_NAME: &str = "SettingsBackups";

/// The prefix of a historical backup.
const HISTORY_FILE_PREFIX: &str = "Settings_";

/// Counts the temporary files of this process.
static TEMPORARY_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The failures of the settings file.
#[derive(Debug)]
pub(crate) enum SettingsError {
    /// The stored settings file cannot be parsed.
    InvalidStored,
    /// The request body is not a JSON object.
    InvalidRequest,
    /// The settings file cannot be read or written.
    Io(std::io::Error),
}

impl From<std::io::Error> for SettingsError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// How the backups of a write are throttled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BackupMode {
    /// The backups follow the process-wide throttle of the original.
    Throttled,
    /// The backups are always written.
    Forced,
}

/// The timestamps that throttle the backups.
///
/// The original keeps them in static fields, so the throttle is shared by
/// every writer of the process.
struct BackupTimestamps {
    /// When the last-known-good backup was written.
    backup: Option<SystemTime>,
    /// When the newest historical backup was written.
    history: Option<SystemTime>,
}

impl BackupTimestamps {
    const fn new() -> Self {
        Self {
            backup: None,
            history: None,
        }
    }
}

/// The timestamps of the backups of every settings file of this process.
///
/// The original keeps them in static fields, so the throttle is shared by
/// every writer of the process. The port may serve more than one settings
/// file, so every file keeps the timestamps of its own backups.
static BACKUP_TIMESTAMPS: Mutex<Option<HashMap<PathBuf, BackupTimestamps>>> = Mutex::new(None);

/// The settings file of the running connector.
pub(crate) struct SettingsFile;

impl SettingsFile {
    /// Reads a settings document.
    ///
    /// A missing or blank file is an empty document. A malformed file is an
    /// error, exactly like the original parser.
    pub(crate) fn read(path: &Path) -> Result<Map<String, Value>, SettingsError> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => return Err(SettingsError::Io(error)),
        };
        if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
            return Ok(Map::new());
        }
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(SettingsError::InvalidStored),
        }
    }

    /// Writes a settings document.
    ///
    /// The original keeps a last-known-good backup next to the file and an
    /// hourly history, then replaces the file atomically.
    pub(crate) fn write(path: &Path, settings: &Value) -> Result<(), SettingsError> {
        backup_existing_document(path, BackupMode::Throttled);
        write_document_atomically(path, &format_document(settings)).map_err(SettingsError::Io)
    }

    /// Repairs the settings file at startup.
    ///
    /// The original keeps a valid file as it is, preserves a corrupt file
    /// next to it and restores the newest valid backup. When no backup
    /// exists, it writes an empty document.
    pub(crate) fn ensure_healthy_on_startup(path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if path.is_file() {
            match std::fs::read_to_string(path) {
                Ok(text) => {
                    if parse_settings_object(&text).is_some() {
                        initialise_backup_timestamps(path);
                        return;
                    }
                    tracing::warn!(
                        path = %path.display(),
                        "the efbX settings file is invalid; attempting recovery"
                    );
                    preserve_corrupt_settings(path);
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %path.display(),
                        "the efbX settings file could not be read; attempting recovery"
                    );
                    preserve_corrupt_settings(path);
                }
            }
        }

        match restore_latest_valid_backup(path) {
            Some((document, source)) => {
                if let Err(error) = write_document_atomically(path, document.as_bytes()) {
                    tracing::warn!(%error, "failed to restore the efbX settings file");
                    return;
                }
                tracing::info!(
                    source = %source.display(),
                    "restored the efbX settings file from its backup"
                );
            }
            None => {
                if let Err(error) = write_document_atomically(path, b"{}") {
                    tracing::warn!(%error, "failed to create the efbX settings file");
                    return;
                }
                tracing::info!("no valid efbX settings backup was available; created a blank file");
            }
        }
        initialise_backup_timestamps(path);
    }

    /// Stores a settings document that the frontend sent.
    ///
    /// The original keeps the refresh credentials of the live settings file,
    /// so a frontend that never received the credentials cannot delete them.
    pub(crate) fn store_body(path: &Path, body: &str) -> Result<(), SettingsError> {
        SettingsFile::store_body_with_mode(path, body, BackupMode::Throttled)
    }

    /// Stores a settings document and always refreshes the backups.
    ///
    /// The original throttles the backups with process-wide timestamps, so
    /// the tests need a way to force a backup.
    #[cfg(test)]
    pub(crate) fn store_body_with_forced_backup(
        path: &Path,
        body: &str,
    ) -> Result<(), SettingsError> {
        SettingsFile::store_body_with_mode(path, body, BackupMode::Forced)
    }

    /// Stores a settings document that the frontend sent.
    fn store_body_with_mode(
        path: &Path,
        body: &str,
        mode: BackupMode,
    ) -> Result<(), SettingsError> {
        let mut replacement = match serde_json::from_str::<Value>(body) {
            Ok(Value::Object(map)) => map,
            _ => return Err(SettingsError::InvalidRequest),
        };

        match read_live_document(path)? {
            Some(existing) => preserve_refresh_credentials(&existing, &mut replacement),
            None => {
                remove_refresh_credentials(&mut replacement);
                remove_root_connection_values(&mut replacement);
            }
        }

        backup_existing_document(path, mode);
        write_document_atomically(path, &format_document(&Value::Object(replacement)))
            .map_err(SettingsError::Io)
    }
}

/// Backs the live settings file up before it is replaced.
fn backup_existing_document(path: &Path, mode: BackupMode) {
    let Some(parent) = path.parent() else {
        return;
    };

    if !path.is_file() {
        return;
    }

    let current = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            tracing::warn!(%error, "the existing efbX settings file could not be read");
            return;
        }
    };
    if parse_settings_object(&current).is_none() {
        tracing::warn!(
            "the existing efbX settings file is invalid; it will not overwrite a known-good backup"
        );
        return;
    }

    let now = SystemTime::now();
    let Ok(mut guard) = BACKUP_TIMESTAMPS.lock() else {
        return;
    };
    let timestamps = guard
        .get_or_insert_with(HashMap::new)
        .entry(path.to_path_buf())
        .or_insert_with(BackupTimestamps::new);
    if mode == BackupMode::Forced {
        *timestamps = BackupTimestamps::new();
    }

    let backup_path = parent.join(BACKUP_FILE_NAME);
    let backup_due = !backup_path.is_file()
        || timestamps.backup.is_none_or(|written| {
            now.duration_since(written).unwrap_or_default() >= BACKUP_INTERVAL
        });
    if backup_due && write_document_atomically(&backup_path, current.as_bytes()).is_ok() {
        timestamps.backup = Some(now);
    }

    let history_directory = parent.join(HISTORY_DIRECTORY_NAME);
    let history_due = !history_directory.is_dir()
        || timestamps.history.is_none_or(|written| {
            now.duration_since(written).unwrap_or_default() >= HISTORY_INTERVAL
        });
    if history_due {
        let stamp = format_utc_stamp(now);
        let history_path = history_directory.join(format!("{HISTORY_FILE_PREFIX}{stamp}.json"));
        if std::fs::create_dir_all(&history_directory).is_ok()
            && write_document_atomically(&history_path, current.as_bytes()).is_ok()
        {
            timestamps.history = Some(now);
            cleanup_history(&history_directory);
        }
    }
}

/// Seeds the backup timestamps from the files that already exist.
fn initialise_backup_timestamps(path: &Path) {
    let Some(parent) = path.parent() else {
        return;
    };
    let Ok(mut guard) = BACKUP_TIMESTAMPS.lock() else {
        return;
    };
    let timestamps = guard
        .get_or_insert_with(HashMap::new)
        .entry(path.to_path_buf())
        .or_insert_with(BackupTimestamps::new);

    let backup_path = parent.join(BACKUP_FILE_NAME);
    timestamps.backup = std::fs::metadata(&backup_path)
        .ok()
        .and_then(|metadata| metadata.modified().ok());

    let history_directory = parent.join(HISTORY_DIRECTORY_NAME);
    timestamps.history = std::fs::read_dir(&history_directory)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(HISTORY_FILE_PREFIX)
        })
        .filter_map(|entry| entry.metadata().ok())
        .filter_map(|metadata| metadata.modified().ok())
        .max();
}

/// Parses a settings document the way the original parser does.
///
/// A blank document, a malformed document and a document that is not an
/// object are all rejected.
fn parse_settings_object(text: &str) -> Option<Map<String, Value>> {
    if text.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// Reads the live settings file before it is replaced.
///
/// The original refuses to replace a settings file that it cannot parse, so
/// an empty or malformed file is reported as an error here.
fn read_live_document(path: &Path) -> Result<Option<Map<String, Value>>, SettingsError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SettingsError::Io(error)),
    };
    if bytes.iter().all(|byte| byte.is_ascii_whitespace()) {
        return Err(SettingsError::InvalidStored);
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(SettingsError::InvalidStored),
    }
}

/// Formats a settings document like the original connector.
///
/// The original serializes with an indented writer that uses the platform
/// newline and does not append a trailing newline.
pub(crate) fn format_document(settings: &Value) -> Vec<u8> {
    let mut text = serde_json::to_string_pretty(settings).unwrap_or_else(|_| "{}".to_owned());
    if cfg!(windows) {
        text = text.replace('\n', "\r\n");
    }
    text.into_bytes()
}

/// Writes a document through a temporary file that replaces the destination.
pub(crate) fn write_document_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the destination path has no parent directory",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let temporary = temporary_path(path);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// The temporary path of a document that is about to be replaced.
///
/// The original appends a unique suffix to the destination name.
pub(crate) fn temporary_path(destination: &Path) -> PathBuf {
    let counter = TEMPORARY_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or_default();
    let name = format!(
        "{}.tmp.{}{:x}{:x}",
        destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        std::process::id(),
        nanos,
        counter
    );
    destination.with_file_name(name)
}

/// Removes the refresh credentials at every depth.
pub(crate) fn remove_refresh_credentials(map: &mut Map<String, Value>) {
    map.retain(|key, _| {
        !REFRESH_CREDENTIAL_KEYS
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(key))
    });
    for child in map.values_mut() {
        remove_refresh_credentials_in_value(child);
    }
}

/// Removes the refresh credentials from a nested value.
fn remove_refresh_credentials_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => remove_refresh_credentials(map),
        Value::Array(items) => {
            for item in items {
                remove_refresh_credentials_in_value(item);
            }
        }
        _ => {}
    }
}

/// Removes the account connection values from the `root` section.
pub(crate) fn remove_root_connection_values(settings: &mut Map<String, Value>) {
    if let Some(root) = settings.get_mut("root").and_then(Value::as_object_mut) {
        for key in ROOT_CONNECTION_KEYS {
            root.remove(*key);
        }
    }
}

/// Removes every `simbrief_refresh_token_available` marker.
fn remove_refresh_token_markers(map: &mut Map<String, Value>) {
    map.remove("simbrief_refresh_token_available");
    for child in map.values_mut() {
        remove_refresh_token_markers_in_value(child);
    }
}

/// Removes every `simbrief_refresh_token_available` marker from a nested
/// value.
fn remove_refresh_token_markers_in_value(value: &mut Value) {
    match value {
        Value::Object(map) => remove_refresh_token_markers(map),
        Value::Array(items) => {
            for item in items {
                remove_refresh_token_markers_in_value(item);
            }
        }
        _ => {}
    }
}

/// Copies the refresh credentials of the live settings into the replacement.
///
/// The VATSIM and Navigraph refresh tokens are owned by their own files and
/// are not copied.
pub(crate) fn preserve_refresh_credentials(
    existing: &Map<String, Value>,
    replacement: &mut Map<String, Value>,
) {
    remove_refresh_credentials(replacement);
    remove_root_connection_values(replacement);
    remove_refresh_token_markers(replacement);

    let Some(existing_root) = existing.get("root").and_then(Value::as_object) else {
        return;
    };

    let credentials = existing_root.iter().filter(|(key, _)| {
        REFRESH_CREDENTIAL_KEYS
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(key))
            && !key.eq_ignore_ascii_case("vatsimRefreshToken")
            && !key.eq_ignore_ascii_case("simbrief_refresh_token")
    });
    if credentials.clone().count() == 0 {
        return;
    }

    let replacement_root = replacement
        .entry("root".to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !replacement_root.is_object() {
        *replacement_root = Value::Object(Map::new());
    }
    let replacement_root = replacement_root.as_object_mut().expect("an object");
    for (key, value) in credentials {
        replacement_root.insert(key.clone(), value.clone());
    }
}

/// Copies a corrupt settings file next to itself.
fn preserve_corrupt_settings(path: &Path) {
    let Some(parent) = path.parent() else {
        return;
    };
    let stamp = format_utc_stamp_millis(SystemTime::now());
    let corrupt_path = parent.join(format!("Settings.corrupt.{stamp}.json"));
    if let Err(error) = std::fs::copy(path, &corrupt_path) {
        tracing::warn!(%error, "could not preserve the corrupt efbX settings file");
        return;
    }
    tracing::warn!(
        path = %corrupt_path.display(),
        "preserved the corrupt efbX settings file"
    );
}

/// The newest valid backup of the settings file.
///
/// The original prefers the last-known-good backup and then walks the
/// historical backups from the newest to the oldest.
fn restore_latest_valid_backup(path: &Path) -> Option<(String, PathBuf)> {
    let parent = path.parent()?;
    let mut candidates = Vec::new();

    let backup_path = parent.join(BACKUP_FILE_NAME);
    if backup_path.is_file() {
        candidates.push(backup_path);
    }

    let history_directory = parent.join(HISTORY_DIRECTORY_NAME);
    let mut history = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&history_directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(HISTORY_FILE_PREFIX) {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok();
            history.push((modified, entry.path()));
        }
    }
    history.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    candidates.extend(history.into_iter().map(|(_, path)| path));

    for candidate in candidates {
        let Ok(text) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Some(map) = parse_settings_object(&text) else {
            continue;
        };
        let mut document =
            String::from_utf8_lossy(&format_document(&Value::Object(map))).into_owned();
        if cfg!(windows) {
            document = document.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        return Some((document, candidate));
    }
    None
}

/// Removes the historical backups beyond the newest ones.
fn cleanup_history(history_directory: &Path) {
    let Ok(entries) = std::fs::read_dir(history_directory) else {
        return;
    };
    let mut history = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(HISTORY_FILE_PREFIX) {
            continue;
        }
        let created = entry
            .metadata()
            .and_then(|metadata| metadata.created().or_else(|_| metadata.modified()))
            .ok();
        history.push((created, name, entry.path()));
    }
    history.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.to_lowercase().cmp(&left.1.to_lowercase()))
    });
    for (_, _, path) in history.into_iter().skip(MAX_HISTORY_FILES) {
        let _ = std::fs::remove_file(path);
    }
}

/// Formats a UTC timestamp the way the original names its backups.
fn format_utc_stamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let days = (seconds / 86_400) as i64;
    let second_of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}_{:02}{:02}{:02}",
        second_of_day / 3_600,
        (second_of_day % 3_600) / 60,
        second_of_day % 60
    )
}

/// Formats a UTC timestamp with milliseconds.
fn format_utc_stamp_millis(time: SystemTime) -> String {
    let duration = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| Duration::from_secs(0));
    let millis = duration.subsec_millis();
    format!("{}.{millis:03}", format_utc_stamp(time))
}

/// The calendar date of a day count since the Unix epoch.
///
/// The conversion follows the civil-from-days algorithm, which maps the
/// proleptic Gregorian calendar onto the day count.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = (if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    }) / 146_097;
    let day_of_era = (shifted - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_position = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_position + 2) / 5 + 1) as u32;
    let month = if month_position < 10 {
        month_position + 3
    } else {
        month_position - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{
        civil_from_days, cleanup_history, format_document, format_utc_stamp,
        format_utc_stamp_millis, parse_settings_object, preserve_refresh_credentials,
        remove_refresh_credentials, remove_root_connection_values, restore_latest_valid_backup,
        temporary_path, write_document_atomically, SettingsFile, BACKUP_FILE_NAME,
        HISTORY_DIRECTORY_NAME,
    };
    use serde_json::{json, Map, Value};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn temporary_root(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "openefb-settings-{name}-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("create the test directory");
        directory
    }

    #[test]
    fn formats_the_backup_timestamps_in_utc() {
        // 2026-12-12T11:36:04Z
        let time = UNIX_EPOCH + Duration::from_secs(1_797_075_364);
        assert_eq!(format_utc_stamp(time), "20261212_113604");
        assert_eq!(format_utc_stamp_millis(time), "20261212_113604.000");
    }

    #[test]
    fn converts_the_day_count_into_a_calendar_date() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_713), (2026, 9, 17));
        assert_eq!(civil_from_days(20_799), (2026, 12, 12));
    }

    #[test]
    fn rejects_the_documents_that_the_original_rejects() {
        assert!(parse_settings_object("").is_none());
        assert!(parse_settings_object("   ").is_none());
        assert!(parse_settings_object("not json").is_none());
        assert!(parse_settings_object("[1,2]").is_none());
        assert!(parse_settings_object("{\"a\":1}").is_some());
    }

    #[test]
    fn keeps_a_valid_settings_file_at_startup() {
        let directory = temporary_root("valid");
        let path = directory.join("Settings.json");
        std::fs::write(&path, br#"{"root":{"loggedInUserID":"5374"}}"#)
            .expect("write the settings file");

        SettingsFile::ensure_healthy_on_startup(&path);

        let stored: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("parse");
        assert_eq!(stored["root"]["loggedInUserID"], json!("5374"));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn restores_a_corrupt_settings_file_from_its_backup() {
        let directory = temporary_root("corrupt");
        let path = directory.join("Settings.json");
        std::fs::write(&path, b"not json").expect("write the corrupt file");
        std::fs::write(
            directory.join(BACKUP_FILE_NAME),
            br#"{"root":{"kept":true}}"#,
        )
        .expect("write the backup");

        SettingsFile::ensure_healthy_on_startup(&path);

        let stored: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("parse");
        assert_eq!(stored["root"]["kept"], json!(true));

        let corrupt: Vec<_> = std::fs::read_dir(&directory)
            .expect("list")
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("Settings.corrupt.")
            })
            .collect();
        assert_eq!(corrupt.len(), 1, "the corrupt file was not preserved");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn creates_a_blank_settings_file_when_no_backup_exists() {
        let directory = temporary_root("blank");
        let path = directory.join("Settings.json");

        SettingsFile::ensure_healthy_on_startup(&path);

        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{}");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn backs_the_settings_file_up_before_it_is_replaced() {
        let directory = temporary_root("backup");
        let path = directory.join("Settings.json");
        std::fs::write(&path, br#"{"root":{"refreshToken":"keep-me"}}"#)
            .expect("write the settings file");

        // The throttle of the backups is shared by the whole process, so the
        // test forces the backup.
        SettingsFile::store_body_with_forced_backup(&path, r#"{"root":{"loggedInUserID":"5374"}}"#)
            .expect("store the settings");

        let backup = directory.join(BACKUP_FILE_NAME);
        assert!(backup.is_file(), "the last-known-good backup is missing");
        let backed_up: Value =
            serde_json::from_slice(&std::fs::read(&backup).expect("read")).expect("parse");
        assert_eq!(backed_up["root"]["refreshToken"], json!("keep-me"));

        let history = directory.join(HISTORY_DIRECTORY_NAME);
        assert!(history.is_dir(), "the history directory is missing");
        assert_eq!(
            std::fs::read_dir(&history).expect("list").count(),
            1,
            "the historical backup is missing"
        );

        let stored: Value =
            serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("parse");
        assert_eq!(stored["root"]["refreshToken"], json!("keep-me"));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn trims_the_history_beyond_the_newest_files() {
        let directory = temporary_root("history");
        std::fs::create_dir_all(directory.join(HISTORY_DIRECTORY_NAME))
            .expect("create the history directory");
        for index in 0..25 {
            std::fs::write(
                directory
                    .join(HISTORY_DIRECTORY_NAME)
                    .join(format!("Settings_20260101_0000{index:02}.json")),
                b"{}",
            )
            .expect("write the historical backup");
        }

        cleanup_history(&directory.join(HISTORY_DIRECTORY_NAME));

        assert_eq!(
            std::fs::read_dir(directory.join(HISTORY_DIRECTORY_NAME))
                .expect("list")
                .count(),
            20
        );

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn prefers_the_last_known_good_backup() {
        let directory = temporary_root("restore");
        std::fs::write(directory.join(BACKUP_FILE_NAME), br#"{"source":"backup"}"#)
            .expect("write the backup");

        let (document, source) =
            restore_latest_valid_backup(&directory.join("Settings.json")).expect("a backup");
        assert_eq!(source, directory.join(BACKUP_FILE_NAME));
        assert!(document.contains("backup"));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn removes_the_refresh_credentials_at_every_depth() {
        let mut settings = json!({
            "root": { "refreshToken": "a", "temp_refreshToken": "b", "keep": 1 },
            "nested": { "deep": { "refresh_token": "c", "vatsimRefreshToken": "d" } }
        })
        .as_object()
        .cloned()
        .expect("an object");
        remove_refresh_credentials(&mut settings);

        assert_eq!(settings["root"]["keep"], json!(1));
        assert!(settings["root"].get("refreshToken").is_none());
        assert!(settings["root"].get("temp_refreshToken").is_none());
        assert!(settings["nested"]["deep"].get("refresh_token").is_none());
        assert!(settings["nested"]["deep"]
            .get("vatsimRefreshToken")
            .is_none());
    }

    #[test]
    fn drops_the_account_connection_values_from_the_root() {
        let mut settings = json!({
            "root": {
                "vatsimAccessToken": "a",
                "vatsimUser": {},
                "simbrief_access_token": "b",
                "simbrief_refresh_token_available": true,
                "keep": 2
            }
        })
        .as_object()
        .cloned()
        .expect("an object");
        remove_root_connection_values(&mut settings);

        assert_eq!(settings["root"]["keep"], json!(2));
        assert!(settings["root"].get("vatsimAccessToken").is_none());
        assert!(settings["root"].get("vatsimUser").is_none());
        assert!(settings["root"].get("simbrief_access_token").is_none());
        assert!(settings["root"]
            .get("simbrief_refresh_token_available")
            .is_none());
    }

    #[test]
    fn keeps_the_refresh_credentials_of_the_live_settings() {
        let existing = json!({
            "root": {
                "refreshToken": "keep-me",
                "temp_refreshToken": "keep-me-too",
                "vatsimRefreshToken": "owned-elsewhere",
                "simbrief_refresh_token": "owned-elsewhere",
                "accessCode": "drop-me"
            }
        })
        .as_object()
        .cloned()
        .expect("an object");

        let mut replacement = json!({
            "root": { "accessCode": "replacement" },
            "nested": { "simbrief_refresh_token_available": true }
        })
        .as_object()
        .cloned()
        .expect("an object");
        preserve_refresh_credentials(&existing, &mut replacement);

        assert_eq!(replacement["root"]["refreshToken"], json!("keep-me"));
        assert_eq!(
            replacement["root"]["temp_refreshToken"],
            json!("keep-me-too")
        );
        assert!(replacement["root"].get("vatsimRefreshToken").is_none());
        assert!(replacement["root"].get("simbrief_refresh_token").is_none());
        assert_eq!(replacement["root"]["accessCode"], json!("replacement"));
        assert!(replacement["nested"]
            .get("simbrief_refresh_token_available")
            .is_none());
    }

    #[test]
    fn formats_the_settings_document_like_the_original() {
        let settings = json!({ "root": { "a": 1 } });
        let bytes = format_document(&settings);
        let text = String::from_utf8(bytes).expect("UTF-8 settings");

        assert!(text.starts_with("{\n") || text.starts_with("{\r\n"));
        assert!(!text.ends_with('\n'));
        assert!(text.contains("  \"root\": {"));
    }

    #[test]
    fn uses_a_unique_temporary_path() {
        let destination = Path::new("Settings.json");
        let first = temporary_path(destination);
        let second = temporary_path(destination);
        assert_ne!(first, second);
        assert!(first.to_string_lossy().starts_with("Settings.json.tmp."));
    }

    #[test]
    fn replaces_the_destination_atomically() {
        let directory = temporary_root("atomic");
        let path = directory.join("Settings.json");
        write_document_atomically(&path, b"{\"a\":1}").expect("write");
        write_document_atomically(&path, b"{\"a\":2}").expect("replace");

        let stored: Map<String, Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("parse");
        assert_eq!(stored["a"], json!(2));

        let leftovers: Vec<_> = std::fs::read_dir(&directory)
            .expect("list")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "a temporary file was left behind");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reports_the_current_time_with_milliseconds() {
        let stamp = format_utc_stamp_millis(SystemTime::now());
        assert_eq!(stamp.len(), 19, "unexpected stamp: {stamp}");
        assert!(stamp.contains('.'), "unexpected stamp: {stamp}");
    }
}
