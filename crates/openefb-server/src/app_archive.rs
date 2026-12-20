use std::collections::HashMap;
use std::fmt;
use std::io::{Cursor, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex as AsyncMutex;
use tracing::{info, warn};
use zip::ZipArchive;

use super::app_catalogue::AppCatalogueEntry;

const ARCHIVE_CACHE_IDLE_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKeyError {
    InvalidBase64,
    UnsupportedKeyLength,
}

impl fmt::Display for ArchiveKeyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBase64 => formatter.write_str("the archive key is not valid Base64"),
            Self::UnsupportedKeyLength => {
                formatter.write_str("the archive key must decode to 16, 24, or 32 bytes")
            }
        }
    }
}

impl std::error::Error for ArchiveKeyError {}

#[derive(Debug)]
pub(crate) enum ArchiveLookup {
    Found(Arc<Vec<u8>>),
    Missing,
}

#[derive(Debug)]
pub(crate) enum ArchiveError {
    Io(std::io::Error),
    InvalidCiphertext,
    InvalidZip(String),
}

impl From<std::io::Error> for ArchiveError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "archive I/O failed: {error}"),
            Self::InvalidCiphertext => formatter.write_str("the encrypted archive is invalid"),
            Self::InvalidZip(error) => {
                write!(formatter, "the decrypted archive is invalid: {error}")
            }
        }
    }
}

impl std::error::Error for ArchiveError {}

pub(crate) struct DecodedArchive {
    archive: Mutex<ZipArchive<Cursor<Vec<u8>>>>,
    /// The number of the bytes of the archive.
    bytes: usize,
    /// The digest of the content of the archive.
    ///
    /// The client app keeps the assets of the archive in its cache, and the
    /// digest names the content, so a renewed archive replaces the cache.
    digest: String,
    entry_indexes: HashMap<String, usize>,
    entry_bytes: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    last_access: Mutex<Instant>,
}

/// The memory that the archive of an application uses.
///
/// The original publishes the same numbers in the section of the archives of
/// the applications of its diagnostics of the memory.
#[derive(Debug, Clone)]
pub(crate) struct AppArchiveDiagnostics {
    /// The name of the application.
    pub app: String,
    /// The number of the bytes of the archive.
    pub zip_bytes: u64,
    /// The number of the entries of the archive.
    pub archive_entries: usize,
    /// The number of the entries that were read.
    pub decompressed_entries: usize,
    /// The number of the bytes of the entries that were read.
    pub decompressed_bytes: u64,
}

impl DecodedArchive {
    fn new(decrypted: Vec<u8>) -> Result<Self, ArchiveError> {
        let bytes = decrypted.len();
        let digest = Sha256::digest(&decrypted);
        let digest = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut archive = ZipArchive::new(Cursor::new(decrypted))
            .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;
        let mut entry_indexes = HashMap::new();

        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;
            let name = entry.name().replace('\\', "/");
            let name = name.trim_start_matches('/');
            if !name.trim().is_empty() {
                entry_indexes.insert(name.to_ascii_lowercase(), index);
            }
        }

        Ok(Self {
            archive: Mutex::new(archive),
            bytes,
            digest,
            entry_indexes,
            entry_bytes: Mutex::new(HashMap::new()),
            last_access: Mutex::new(Instant::now()),
        })
    }

    /// The digest of the content of the archive.
    fn digest(&self) -> &str {
        &self.digest
    }

    fn touch(&self) {
        if let Ok(mut last_access) = self.last_access.lock() {
            *last_access = Instant::now();
        }
    }

    fn idle_for(&self) -> Duration {
        self.last_access
            .lock()
            .map(|last_access| last_access.elapsed())
            .unwrap_or_default()
    }

    fn read_entry(&self, request_path: &str) -> Result<Option<Arc<Vec<u8>>>, ArchiveError> {
        self.touch();

        let normalized_path = normalize_entry_path(request_path);
        let Some(index) = self.entry_indexes.get(&normalized_path).copied() else {
            return Ok(None);
        };

        let mut entry_bytes = self
            .entry_bytes
            .lock()
            .map_err(|_| ArchiveError::InvalidZip("entry cache lock was poisoned".to_owned()))?;
        if let Some(bytes) = entry_bytes.get(&normalized_path) {
            return Ok(Some(Arc::clone(bytes)));
        }

        let mut archive = self
            .archive
            .lock()
            .map_err(|_| ArchiveError::InvalidZip("archive lock was poisoned".to_owned()))?;
        let mut entry = archive
            .by_index(index)
            .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;
        let bytes = Arc::new(bytes);
        entry_bytes.insert(normalized_path, Arc::clone(&bytes));
        Ok(Some(bytes))
    }
}

pub(crate) struct AppArchiveStore {
    frontend_root: Option<PathBuf>,
    session_key: RwLock<Option<Arc<Vec<u8>>>>,
    caches: Mutex<HashMap<String, Arc<DecodedArchive>>>,
    loading_locks: Mutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// The origin of the original efbX backend from which application
    /// archives are fetched when they are not available on disk.
    remote_origin: Option<String>,
    /// The HTTP client used to fetch remote archives and plain assets.
    remote_client: Option<Client>,
    /// The folder that holds cached remotely fetched assets.
    cache_dir: Option<PathBuf>,
}

impl AppArchiveStore {
    pub(crate) fn new(frontend_root: Option<PathBuf>) -> Self {
        Self {
            frontend_root,
            session_key: RwLock::new(None),
            caches: Mutex::new(HashMap::new()),
            loading_locks: Mutex::new(HashMap::new()),
            remote_origin: None,
            remote_client: None,
            cache_dir: None,
        }
    }

    /// Selects the origin of the original efbX backend from which
    /// application archives and plain assets are fetched when they are not
    /// available on disk.
    pub(crate) fn set_remote_origin(&mut self, origin: Option<String>) {
        self.remote_origin = origin.map(|value| value.trim_end_matches('/').to_owned() + "/");
    }

    /// Selects the HTTP client used to fetch remote archives and plain assets.
    pub(crate) fn set_remote_client(&mut self, client: Client) {
        self.remote_client = Some(client);
    }

    /// Selects the folder that holds cached remotely fetched assets.
    pub(crate) fn set_cache_dir(&mut self, dir: PathBuf) {
        self.cache_dir = Some(dir);
    }

    pub(crate) fn set_key_base64(&self, encoded_key: &str) -> Result<(), ArchiveKeyError> {
        let decoded = BASE64
            .decode(encoded_key.trim())
            .map_err(|_| ArchiveKeyError::InvalidBase64)?;
        if !matches!(decoded.len(), 16 | 24 | 32) {
            return Err(ArchiveKeyError::UnsupportedKeyLength);
        }

        let mut session_key = self
            .session_key
            .write()
            .map_err(|_| ArchiveKeyError::InvalidBase64)?;
        if session_key
            .as_ref()
            .is_some_and(|current| current.as_slice() == decoded.as_slice())
        {
            return Ok(());
        }

        *session_key = Some(Arc::new(decoded));
        self.clear_caches();
        info!("Configured the encrypted application archive session key");
        Ok(())
    }

    pub(crate) fn clear_key(&self) {
        if let Ok(mut session_key) = self.session_key.write() {
            *session_key = None;
        }
        self.clear_caches();
    }

    pub(crate) fn has_key(&self) -> bool {
        self.session_key
            .read()
            .map(|key| key.is_some())
            .unwrap_or(false)
    }

    /// Forgets the archive of an application.
    ///
    /// The original drops the cached archive of an application when the
    /// application is installed or removed.
    pub(crate) fn invalidate(&self, app_name: &str) {
        let cache_key = app_name.to_ascii_lowercase();
        if let Ok(mut caches) = self.caches.lock() {
            caches.remove(&cache_key);
        }
    }

    /// The memory that the archives of the applications use.
    ///
    /// The original names this method `GetMemoryDiagnosticsSnapshot` and
    /// publishes the number of the bytes of every archive and of the entries
    /// that it read.
    pub(crate) fn diagnostics(&self) -> Vec<AppArchiveDiagnostics> {
        let Ok(caches) = self.caches.lock() else {
            return Vec::new();
        };
        let mut rows: Vec<AppArchiveDiagnostics> = caches
            .iter()
            .map(|(app, archive)| {
                let zip_bytes = archive.bytes as u64;
                let archive_entries = archive
                    .archive
                    .lock()
                    .ok()
                    .map(|archive| archive.len())
                    .unwrap_or_default();
                let (decompressed_entries, decompressed_bytes) = archive
                    .entry_bytes
                    .lock()
                    .ok()
                    .map(|entries| {
                        (
                            entries.len(),
                            entries
                                .values()
                                .map(|bytes| bytes.len() as u64)
                                .sum::<u64>(),
                        )
                    })
                    .unwrap_or_default();
                AppArchiveDiagnostics {
                    app: app.clone(),
                    zip_bytes,
                    archive_entries,
                    decompressed_entries,
                    decompressed_bytes,
                }
            })
            .collect();
        rows.sort_by(|left, right| left.app.cmp(&right.app));
        rows
    }

    pub(crate) async fn lookup(
        &self,
        app_name: &str,
        request_path: &str,
    ) -> Result<ArchiveLookup, ArchiveError> {
        if !is_safe_component(app_name) {
            return Ok(ArchiveLookup::Missing);
        }

        let key = self.session_key.read().ok().and_then(|key| key.clone());

        self.sweep_idle_caches();

        let cache_key = app_name.to_ascii_lowercase();
        if let Some(cache) = self.cached_archive(&cache_key) {
            return match cache.read_entry(request_path)? {
                Some(bytes) => Ok(ArchiveLookup::Found(bytes)),
                None => Ok(ArchiveLookup::Missing),
            };
        }

        let load_lock = self.load_lock(&cache_key);
        let _guard = load_lock.lock().await;
        if let Some(cache) = self.cached_archive(&cache_key) {
            return match cache.read_entry(request_path)? {
                Some(bytes) => Ok(ArchiveLookup::Found(bytes)),
                None => Ok(ArchiveLookup::Missing),
            };
        }

        // Clone the session key into owned bytes for both local and remote
        // decryption paths (needed by the blocking decode task).
        let key_bytes: Option<Vec<u8>> = key.as_ref().map(|arc_key| arc_key.as_slice().to_vec());

        // Try the local disk first.
        let local_archive = if let Some(frontend_root) = self.frontend_root.as_ref() {
            match resolve_app_file(frontend_root, app_name, "app.bin").await? {
                Some(path) => {
                    if key_bytes.is_none() && !has_zip_signature(&path).await? {
                        None
                    } else {
                        Some(tokio::fs::read(&path).await?)
                    }
                }
                None => None,
            }
        } else {
            None
        };

        let raw_archive = match local_archive {
            Some(bytes) => bytes,
            None => {
                // Not on disk: fetch the application archive from the original
                // efbX backend, decrypt it, and cache it in memory.
                let Some(origin) = self.remote_origin.as_deref() else {
                    return Ok(ArchiveLookup::Missing);
                };
                let Some(client) = self.remote_client.as_ref() else {
                    return Ok(ArchiveLookup::Missing);
                };
                if key_bytes.is_none() {
                    return Ok(ArchiveLookup::Missing);
                };
                let url = format!("{origin}{app_name}/app.bin");
                let response = client
                    .get(&url)
                    .send()
                    .await
                    .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;
                if response.status() == reqwest::StatusCode::NOT_FOUND {
                    return Ok(ArchiveLookup::Missing);
                }
                if !response.status().is_success() {
                    return Err(ArchiveError::InvalidZip(format!(
                        "remote backend answered {}",
                        response.status()
                    )));
                }
                response
                    .bytes()
                    .await
                    .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?
                    .to_vec()
            }
        };

        let decoded = tokio::task::spawn_blocking(move || {
            decode_archive_bytes(raw_archive, key_bytes.as_deref())
        })
        .await
        .map_err(|error| ArchiveError::InvalidZip(error.to_string()))??;

        let Some((decoded, encrypted)) = decoded else {
            return Ok(ArchiveLookup::Missing);
        };
        let cache = Arc::new(decoded);
        if let Ok(mut caches) = self.caches.lock() {
            caches.insert(cache_key, Arc::clone(&cache));
        }
        if encrypted {
            info!(app = %app_name, "Loaded encrypted application archive into memory");
        } else {
            info!(app = %app_name, "Loaded unencrypted application archive into memory");
        }

        match cache.read_entry(request_path)? {
            Some(bytes) => Ok(ArchiveLookup::Found(bytes)),
            None => Ok(ArchiveLookup::Missing),
        }
    }

    /// Fetches a plain static asset (script, stylesheet, image, HTML) from the
    /// original efbX backend and caches it locally under the data root.
    ///
    /// Returns `None` when the original backend does not know the asset.
    pub(crate) async fn fetch_plain_asset(
        &self,
        path: &str,
    ) -> Result<Option<Vec<u8>>, ArchiveError> {
        let Some(origin) = self.remote_origin.as_deref() else {
            return Ok(None);
        };
        let Some(client) = self.remote_client.as_ref() else {
            return Ok(None);
        };

        // Check the local cache first.
        let cache_path = self.remote_cache_path(path);
        if cache_path.is_file() {
            if let Ok(bytes) = tokio::fs::read(&cache_path).await {
                return Ok(Some(bytes));
            }
        }

        let url = format!("{origin}{path}");
        let response = client
            .get(&url)
            .send()
            .await
            .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?;

        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(ArchiveError::InvalidZip(format!(
                "remote backend answered {}",
                response.status()
            )));
        }

        let bytes = response
            .bytes()
            .await
            .map_err(|error| ArchiveError::InvalidZip(error.to_string()))?
            .to_vec();

        // Cache locally for subsequent requests.
        let _ = self.cache_plain_asset(path, &bytes);

        Ok(Some(bytes))
    }

    /// The local cache path for a remotely fetched asset.
    fn remote_cache_path(&self, path: &str) -> PathBuf {
        let cache_root = self.cache_dir.as_deref().unwrap_or_else(|| Path::new("."));
        cache_root.join(path)
    }

    /// Caches a remotely fetched plain asset to the local cache directory.
    fn cache_plain_asset(&self, path: &str, bytes: &[u8]) -> std::io::Result<()> {
        let cache_path = self.remote_cache_path(path);
        if let Some(parent) = cache_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(cache_path, bytes)
    }

    /// Discovers locally installed applications from their archive or folder
    /// metadata.
    ///
    /// A local application opts in with `"local": true` in
    /// `json/config.json`. Plain ZIP `app.bin` archives and loose application
    /// folders are discovered without a session key; encrypted archives still
    /// require the session key to be configured. Account-catalogue folders are
    /// excluded so an account application is never published a second time as
    /// a local application.
    pub(crate) async fn discover_local_apps(
        &self,
        excluded_folders: &[String],
    ) -> Result<Vec<AppCatalogueEntry>, ArchiveError> {
        let Some(frontend_root) = self.frontend_root.as_ref() else {
            return Ok(Vec::new());
        };

        let mut entries = Vec::new();
        for folder in local_app_folders(frontend_root).await? {
            if !is_safe_component(&folder)
                || excluded_folders
                    .iter()
                    .any(|excluded| excluded.eq_ignore_ascii_case(&folder))
            {
                continue;
            }

            let config_bytes = match self.lookup(&folder, "json/config.json").await {
                Ok(ArchiveLookup::Found(bytes)) => Some(bytes),
                Ok(ArchiveLookup::Missing) => {
                    read_disk_app_file(frontend_root, &folder, "json/config.json")
                        .await?
                        .map(Arc::new)
                }
                Err(error) => {
                    warn!(%error, app = %folder, "failed to inspect a local application archive");
                    None
                }
            };
            if let Some(bytes) = config_bytes {
                if let Some(entry) = parse_local_app_entry(&folder, bytes.as_slice()) {
                    info!(app = %folder, "Discovered a locally installed application");
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    fn cached_archive(&self, cache_key: &str) -> Option<Arc<DecodedArchive>> {
        let caches = self.caches.lock().ok()?;
        let cache = caches.get(cache_key).cloned()?;
        cache.touch();
        Some(cache)
    }

    /// The digest of the content of the archive of an application.
    ///
    /// The client app keeps the assets of the archive in its cache, and the
    /// digest names the content, so a renewed archive replaces the cache.
    pub(crate) fn archive_digest(&self, app_name: &str) -> Option<String> {
        let cache = self.cached_archive(&app_name.to_ascii_lowercase())?;
        Some(cache.digest().to_owned())
    }

    fn load_lock(&self, cache_key: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .loading_locks
            .lock()
            .expect("archive load locks are not poisoned");
        Arc::clone(
            locks
                .entry(cache_key.to_owned())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    fn sweep_idle_caches(&self) {
        let Ok(mut caches) = self.caches.lock() else {
            return;
        };
        caches.retain(|_, cache| cache.idle_for() < ARCHIVE_CACHE_IDLE_LIMIT);
    }

    fn clear_caches(&self) {
        if let Ok(mut caches) = self.caches.lock() {
            caches.clear();
        }
    }
}

/// Lists the immediate application folders that contain either an `app.bin`
/// archive or a loose `json/config.json` manifest.
async fn local_app_folders(root: &Path) -> Result<Vec<String>, ArchiveError> {
    let mut reader = tokio::fs::read_dir(root).await?;
    let mut folders = Vec::new();

    while let Some(entry) = reader.next_entry().await? {
        if !entry.file_type().await?.is_dir() {
            continue;
        }
        let path = entry.path();
        if is_regular_file(&path.join("app.bin")).await?
            || is_regular_file(&path.join("json").join("config.json")).await?
        {
            if let Some(folder) = entry.file_name().to_str() {
                folders.push(folder.to_owned());
            }
        }
    }

    folders.sort_by_key(|folder| folder.to_ascii_lowercase());
    Ok(folders)
}

async fn is_regular_file(path: &Path) -> Result<bool, std::io::Error> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

async fn read_disk_app_file(
    frontend_root: &Path,
    app_name: &str,
    relative_path: &str,
) -> Result<Option<Vec<u8>>, std::io::Error> {
    let Some(path) = resolve_app_file(frontend_root, app_name, relative_path).await? else {
        return Ok(None);
    };
    if !is_regular_file(&path).await? {
        return Ok(None);
    }
    Ok(Some(tokio::fs::read(path).await?))
}

/// Reads the catalogue metadata of an opted-in local application.
fn parse_local_app_entry(folder: &str, bytes: &[u8]) -> Option<AppCatalogueEntry> {
    let document: Value = serde_json::from_slice(bytes).ok()?;
    if !json_truthy(document.get("local")) {
        return None;
    }

    let configured_folder = config_string(&document, &["appFolder", "appfolder"])?;
    if !configured_folder.eq_ignore_ascii_case(folder) {
        warn!(
            app = %folder,
            configured_folder = %configured_folder,
            "ignored local application metadata for a different folder"
        );
        return None;
    }

    let id = config_string(&document, &["appID", "appId"]).unwrap_or_else(|| folder.to_owned());
    if id.trim().is_empty() {
        return None;
    }
    let app_name =
        config_string(&document, &["appName", "AppName"]).unwrap_or_else(|| folder.to_owned());
    let app_img = config_string(&document, &["appImg", "AppImg"])
        .and_then(|value| local_app_image(folder, &value));
    let app_description = config_string(&document, &["appDescription", "AppDescription"]);
    let auto_open = config_string(&document, &["autoOpen", "AutoOpen"]);

    Some(AppCatalogueEntry {
        id,
        folder_name: folder.to_owned(),
        app_name: Some(app_name),
        app_img,
        app_hash: None,
        app_description,
        auto_open,
    })
}

/// Reads the first non-empty string property from a configuration document.
fn config_string(document: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        document
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

/// Whether a configuration flag explicitly enables a behavior.
fn json_truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_i64() == Some(1),
        Some(Value::String(value)) => {
            value.trim().eq_ignore_ascii_case("true") || value.trim() == "1"
        }
        _ => false,
    }
}

/// Resolves a local application's icon to a safe shell-relative URL.
fn local_app_image(folder: &str, value: &str) -> Option<String> {
    let clean = value.trim().replace('\\', "/");
    if clean.is_empty() {
        return None;
    }
    if clean.starts_with("https://") || clean.starts_with("data:image/") {
        return Some(clean);
    }

    if let Some(root_relative) = clean.strip_prefix('/') {
        if is_safe_relative_path(root_relative) {
            return Some(format!("/{root_relative}"));
        }
        return None;
    }
    if !is_safe_relative_path(&clean) {
        return None;
    }
    Some(format!("{folder}/{clean}"))
}

/// Whether a relative application asset path stays inside its archive.
fn is_safe_relative_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn normalize_entry_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn is_safe_component(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', ':', '\0'])
}

async fn resolve_app_file(
    frontend_root: &Path,
    app_name: &str,
    relative_path: &str,
) -> Result<Option<PathBuf>, std::io::Error> {
    let root = match tokio::fs::canonicalize(frontend_root).await {
        Ok(root) => root,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };

    let candidate = match tokio::fs::canonicalize(root.join(app_name).join(relative_path)).await {
        Ok(candidate) => candidate,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };

    if !candidate.starts_with(&root) {
        warn!(
            app = %app_name,
            path = %relative_path,
            "Rejected an application file outside the frontend root"
        );
        return Ok(None);
    }

    Ok(Some(candidate))
}

/// Whether a byte slice begins with a standard ZIP archive signature.
fn is_zip_signature(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && matches!(&bytes[..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08")
}

/// Checks whether the start of an archive file looks like a plain ZIP archive.
async fn has_zip_signature(path: &Path) -> Result<bool, std::io::Error> {
    use tokio::io::AsyncReadExt;

    let mut file = tokio::fs::File::open(path).await?;
    let mut magic = [0_u8; 4];
    let read = file.read(&mut magic).await?;
    Ok(read == 4 && is_zip_signature(&magic))
}

/// Decodes a plain ZIP archive directly, or decrypts an AES-CBC `app.bin` when
/// a session key is configured.
pub(crate) fn decode_archive_bytes(
    bytes: Vec<u8>,
    key: Option<&[u8]>,
) -> Result<Option<(DecodedArchive, bool)>, ArchiveError> {
    if is_zip_signature(&bytes) && ZipArchive::new(Cursor::new(bytes.as_slice())).is_ok() {
        return Ok(Some((DecodedArchive::new(bytes)?, false)));
    }

    let Some(key) = key else {
        return Ok(None);
    };
    let plaintext = decrypt_archive(&bytes, key)?;
    Ok(Some((DecodedArchive::new(plaintext)?, true)))
}

fn decrypt_archive(encrypted: &[u8], key: &[u8]) -> Result<Vec<u8>, ArchiveError> {
    let iv = [0_u8; 16];
    let mut buffer = encrypted.to_vec();

    let plaintext = match key.len() {
        16 => {
            let decryptor = cbc::Decryptor::<aes::Aes128>::new_from_slices(key, &iv)
                .map_err(|_| ArchiveError::InvalidCiphertext)?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|_| ArchiveError::InvalidCiphertext)?
        }
        24 => {
            let decryptor = cbc::Decryptor::<aes::Aes192>::new_from_slices(key, &iv)
                .map_err(|_| ArchiveError::InvalidCiphertext)?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|_| ArchiveError::InvalidCiphertext)?
        }
        32 => {
            let decryptor = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, &iv)
                .map_err(|_| ArchiveError::InvalidCiphertext)?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|_| ArchiveError::InvalidCiphertext)?
        }
        _ => return Err(ArchiveError::InvalidCiphertext),
    };

    Ok(plaintext.to_vec())
}

#[cfg(test)]
mod tests {
    use super::{
        decode_archive_bytes, decrypt_archive, normalize_entry_path, AppArchiveStore,
        ArchiveLookup, DecodedArchive,
    };
    use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
    use std::io::{Cursor, Write};
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn encrypt(plaintext: &[u8], key: &[u8; 32]) -> Vec<u8> {
        let iv = [0_u8; 16];
        let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(key, &iv)
            .expect("valid AES-256 key and IV");
        let mut buffer = vec![0_u8; plaintext.len() + 16];
        buffer[..plaintext.len()].copy_from_slice(plaintext);
        let ciphertext = encryptor
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .expect("PKCS7 encryption succeeds");
        ciphertext.to_vec()
    }

    fn create_zip() -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file("index.html", SimpleFileOptions::default())
            .expect("start index.html");
        writer
            .write_all(b"<html>archive</html>")
            .expect("write index.html");
        writer
            .start_file("Nested/MixedCase.TXT", SimpleFileOptions::default())
            .expect("start nested entry");
        writer.write_all(b"mixed").expect("write nested entry");
        writer.finish().expect("finish ZIP archive").into_inner()
    }

    #[test]
    fn decrypts_and_matches_zip_entries_case_insensitively() {
        let key = [0x42; 32];
        let encrypted = encrypt(&create_zip(), &key);
        let decrypted = decrypt_archive(&encrypted, &key).expect("decrypt archive");
        let archive = DecodedArchive::new(decrypted).expect("decode ZIP archive");

        let entry = archive
            .read_entry("nested/mixedcase.txt")
            .expect("read ZIP entry")
            .expect("entry exists");
        assert_eq!(entry.as_slice(), b"mixed");
    }

    #[test]
    fn normalizes_archive_entry_names() {
        assert_eq!(
            normalize_entry_path("\\Nested\\MixedCase.TXT"),
            "nested/mixedcase.txt"
        );
    }

    #[test]
    fn decodes_plain_zip_archives_with_or_without_a_session_key() {
        let zip = create_zip();
        let (archive, encrypted) = decode_archive_bytes(zip.clone(), None)
            .expect("decode plain ZIP without key")
            .expect("plain ZIP is available without key");
        assert!(!encrypted);
        assert_eq!(
            archive
                .read_entry("index.html")
                .expect("read index.html")
                .expect("entry exists")
                .as_slice(),
            b"<html>archive</html>"
        );

        let (archive, encrypted) = decode_archive_bytes(zip, Some(&[0x42; 32]))
            .expect("decode plain ZIP with key")
            .expect("plain ZIP is available with key");
        assert!(!encrypted);
        assert_eq!(
            archive
                .read_entry("nested/mixedcase.txt")
                .expect("read nested entry")
                .expect("entry exists")
                .as_slice(),
            b"mixed"
        );
    }

    #[test]
    fn leaves_encrypted_archives_unavailable_without_a_key() {
        let key = [0x42; 32];
        let encrypted = encrypt(&create_zip(), &key);
        assert!(decode_archive_bytes(encrypted.clone(), None)
            .expect("decode result")
            .is_none());

        let (archive, was_encrypted) = decode_archive_bytes(encrypted, Some(&key))
            .expect("decrypt with key")
            .expect("encrypted archive decoded");
        assert!(was_encrypted);
        assert_eq!(
            archive
                .read_entry("index.html")
                .expect("read index.html")
                .expect("entry exists")
                .as_slice(),
            b"<html>archive</html>"
        );
    }

    #[tokio::test]
    async fn an_unconfigured_key_leaves_archives_unavailable() {
        let store = AppArchiveStore::new(None);
        let result = store
            .lookup("js", "common.js")
            .await
            .expect("archive lookup");
        assert!(matches!(result, ArchiveLookup::Missing));
    }
}
