use std::collections::HashMap;
use std::fmt;
use std::io::{Cursor, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{info, warn};
use zip::ZipArchive;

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

struct DecodedArchive {
    archive: Mutex<ZipArchive<Cursor<Vec<u8>>>>,
    entry_indexes: HashMap<String, usize>,
    entry_bytes: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    last_access: Mutex<Instant>,
}

impl DecodedArchive {
    fn new(decrypted: Vec<u8>) -> Result<Self, ArchiveError> {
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
            entry_indexes,
            entry_bytes: Mutex::new(HashMap::new()),
            last_access: Mutex::new(Instant::now()),
        })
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
}

impl AppArchiveStore {
    pub(crate) fn new(frontend_root: Option<PathBuf>) -> Self {
        Self {
            frontend_root,
            session_key: RwLock::new(None),
            caches: Mutex::new(HashMap::new()),
            loading_locks: Mutex::new(HashMap::new()),
        }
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

    pub(crate) async fn lookup(
        &self,
        app_name: &str,
        request_path: &str,
    ) -> Result<ArchiveLookup, ArchiveError> {
        if !is_safe_component(app_name) {
            return Ok(ArchiveLookup::Missing);
        }

        let key = self.session_key.read().ok().and_then(|key| key.clone());
        let Some(key) = key else {
            return Ok(ArchiveLookup::Missing);
        };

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

        let Some(frontend_root) = self.frontend_root.as_ref() else {
            return Ok(ArchiveLookup::Missing);
        };
        let archive_path = match resolve_archive_path(frontend_root, app_name).await? {
            Some(path) => path,
            None => return Ok(ArchiveLookup::Missing),
        };
        let encrypted = tokio::fs::read(&archive_path).await?;
        let decrypted = tokio::task::spawn_blocking(move || {
            let plaintext = decrypt_archive(&encrypted, key.as_slice())?;
            DecodedArchive::new(plaintext)
        })
        .await
        .map_err(|error| ArchiveError::InvalidZip(error.to_string()))??;

        let cache = Arc::new(decrypted);
        if let Ok(mut caches) = self.caches.lock() {
            caches.insert(cache_key, Arc::clone(&cache));
        }
        info!(app = %app_name, "Loaded encrypted application archive into memory");

        match cache.read_entry(request_path)? {
            Some(bytes) => Ok(ArchiveLookup::Found(bytes)),
            None => Ok(ArchiveLookup::Missing),
        }
    }

    fn cached_archive(&self, cache_key: &str) -> Option<Arc<DecodedArchive>> {
        let caches = self.caches.lock().ok()?;
        let cache = caches.get(cache_key).cloned()?;
        cache.touch();
        Some(cache)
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

fn normalize_entry_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches('/')
        .to_ascii_lowercase()
}

fn is_safe_component(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', ':', '\0'])
}

async fn resolve_archive_path(
    frontend_root: &Path,
    app_name: &str,
) -> Result<Option<PathBuf>, std::io::Error> {
    let root = match tokio::fs::canonicalize(frontend_root).await {
        Ok(root) => root,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };

    let candidate = match tokio::fs::canonicalize(root.join(app_name).join("app.bin")).await {
        Ok(candidate) => candidate,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };

    if !candidate.starts_with(&root) {
        warn!(app = %app_name, "Rejected an encrypted archive outside the frontend root");
        return Ok(None);
    }

    Ok(Some(candidate))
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
        decrypt_archive, normalize_entry_path, AppArchiveStore, ArchiveLookup, DecodedArchive,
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
