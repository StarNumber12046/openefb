//! On-demand asset ingestion.
//!
//! Fetches efbX-hosted assets with the Instance operator's credential,
//! decrypts them with the operator's archive key, and caches the plaintext
//! in SQLite so OpenEFB users never call efbX directly.
//!
//! The decryption matches the original connector: AES-CBC with PKCS7
//! padding, a zero IV, and the Base64-decoded `aesCode` from
//! `auth/validate.php`.

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::Client;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

/// An encrypted asset fetched from efbX and ready for decryption.
struct EncryptedAsset {
    /// The raw ciphertext bytes.
    bytes: Vec<u8>,
    /// The Base64-encoded AES key from the operator's validation response.
    aes_code: String,
}

/// A decrypted, cached asset.
#[derive(Clone)]
pub struct CachedAsset {
    /// The cache key (upstream URL hash or revision).
    pub key: String,
    /// The decrypted plaintext.
    pub content: Vec<u8>,
    /// The content type to serve.
    pub content_type: String,
}

/// The on-demand ingestion service.
///
/// Holds the operator credential and an HTTP client. On a cache miss it
/// fetches the asset from efbX, decrypts it, and stores the plaintext.
///
/// All mutexes are `std::sync::Mutex` because no lock is held across an
/// `.await` point.
pub struct IngestionService {
    client: Client,
    /// The SQLite connection, shared with the Connector.
    db: Arc<Mutex<rusqlite::Connection>>,
    /// The operator's current access token, refreshed automatically.
    access_token: Mutex<Option<String>>,
    /// The operator's refresh token.
    refresh_token: Mutex<Option<String>>,
    /// Path to the operator credential JSON file, used to persist refreshes.
    credential_path: Mutex<Option<std::path::PathBuf>>,
    /// Serializes concurrent refresh attempts so rotated refresh tokens are not reused.
    refresh_lock: Mutex<()>,
    /// The operator's archive key (Base64-decoded `aesCode`).
    aes_key: Mutex<Option<Vec<u8>>>,
    /// In-memory cache of recently ingested assets.
    cache: Mutex<HashMap<String, Arc<CachedAsset>>>,
}

impl IngestionService {
    /// Creates a new ingestion service.
    ///
    /// Ingestion is disabled until `set_credential_file` is called.
    pub fn new(db: Arc<Mutex<rusqlite::Connection>>) -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("HTTP client builds"),
            db,
            access_token: Mutex::new(None),
            refresh_token: Mutex::new(None),
            credential_path: Mutex::new(None),
            refresh_lock: Mutex::new(()),
            aes_key: Mutex::new(None),
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Returns a reference to the HTTP client used for ingestion requests.
    pub fn http_client(&self) -> &Client {
        &self.client
    }

    /// Returns the operator's current access token, if any.
    pub async fn access_token(&self) -> Option<String> {
        self.access_token.lock().await.clone()
    }

    /// Sets the operator credential from a JSON file.
    ///
    /// The file contains `{"access_token": "...", "refresh_token": "..."}`.
    pub async fn set_credential_file(
        &self,
        path: &std::path::Path,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let content = std::fs::read_to_string(path)?;
        let document: Value = serde_json::from_str(&content)?;
        let access_token = document
            .get("access_token")
            .and_then(|v| v.as_str())
            .map(|v| v.to_owned());
        let refresh_token = document
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(|v| v.to_owned());
        *self.access_token.lock().await = access_token;
        *self.refresh_token.lock().await = refresh_token;
        *self.credential_path.lock().await = Some(path.to_path_buf());
        Ok(())
    }

    /// Refreshes the operator's access token after a 401 response and persists
    /// the rotated credentials back to the configured credential file.
    pub async fn refresh_access_token(
        &self,
        refresh_url: &str,
        failed_token: Option<&str>,
    ) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let _refresh_guard = self.refresh_lock.lock().await;

        let current_access = self.access_token.lock().await.clone();
        if let (Some(failed), Some(current)) = (failed_token, current_access.as_deref()) {
            if current != failed && !current.is_empty() {
                return Ok(Some(current.to_owned()));
            }
        }

        let current_refresh = self.refresh_token.lock().await.clone();
        let Some(refresh_token) = current_refresh.filter(|s| !s.trim().is_empty()) else {
            return Ok(None);
        };

        let mut form = vec![("refresh_token", refresh_token.clone())];
        if let Some(access) = current_access.filter(|s| !s.trim().is_empty()) {
            form.push(("access_token", access));
        }

        let response = self.client.post(refresh_url).form(&form).send().await?;
        let status = response.status();
        let text = response.text().await?;
        if !status.is_success() || text.trim().eq_ignore_ascii_case("invalid") {
            return Err(format!("operator token refresh rejected (status {status})").into());
        }

        let body: Value = serde_json::from_str(&text)?;
        let new_access = body
            .get("token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("refresh response missing token")?
            .to_owned();
        let new_refresh = body
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or(refresh_token);

        *self.access_token.lock().await = Some(new_access.clone());
        *self.refresh_token.lock().await = Some(new_refresh.clone());

        if let Some(path) = self.credential_path.lock().await.clone() {
            let serialized = serde_json::to_string_pretty(&serde_json::json!({
                "access_token": new_access,
                "refresh_token": new_refresh,
            }))?;
            let temp_path = path.with_extension("json.tmp");
            if let Err(error) = std::fs::write(&temp_path, &serialized)
                .and_then(|_| std::fs::rename(&temp_path, &path))
            {
                warn!(%error, path = %path.display(), "failed to persist refreshed operator credential");
            }
        }

        info!("refreshed operator access token");
        Ok(Some(new_access))
    }

    /// Returns the archive key, validating or refreshing the operator session
    /// as needed.
    pub async fn archive_key(
        &self,
        validate_url: &str,
        refresh_url: &str,
    ) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error + Send + Sync>> {
        // Fast path: already have the key.
        {
            let key = self.aes_key.lock().await;
            if key.is_some() {
                return Ok(key.clone());
            }
        }

        let Some(mut token) = self.access_token.lock().await.clone() else {
            return Ok(None);
        };

        let mut response = self
            .client
            .get(validate_url)
            .query(&[("code", token.as_str()), ("timeZone", "UTC")])
            .send()
            .await?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            if let Some(new_token) = self.refresh_access_token(refresh_url, Some(&token)).await? {
                token = new_token;
                response = self
                    .client
                    .get(validate_url)
                    .query(&[("code", token.as_str()), ("timeZone", "UTC")])
                    .send()
                    .await?;
            }
        }

        let body: Value = response.error_for_status()?.json().await?;

        let aes_code = body
            .get("aesCode")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());

        let key = match aes_code {
            Some(code) => {
                let decoded = BASE64.decode(code.trim())?;
                if !matches!(decoded.len(), 16 | 24 | 32) {
                    warn!(
                        "operator archive key has unsupported length {}",
                        decoded.len()
                    );
                    None
                } else {
                    Some(decoded)
                }
            }
            None => None,
        };

        *self.aes_key.lock().await = key.clone();
        Ok(key)
    }

    /// Ensures a valid access token, refreshing if needed.
    async fn ensure_access_token(
        &self,
        validate_url: &str,
        refresh_url: &str,
    ) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let token = {
            let guard = self.access_token.lock().await;
            guard.clone()
        };

        if let Some(token_str) = &token {
            if !token_str.is_empty() {
                // Try validating; if it fails, refresh.
                if self.validate_token(validate_url, token_str).await? {
                    return Ok(Some(token_str.clone()));
                }
            }
        }

        // Refresh.
        let refresh_token = {
            let guard = self.refresh_token.lock().await;
            guard.clone()
        };
        if refresh_token.is_none() || refresh_token.as_ref().unwrap().is_empty() {
            return Ok(None);
        }

        let refreshed = self
            .refresh_token(refresh_url, refresh_token.as_deref().unwrap())
            .await?;
        *self.access_token.lock().await = Some(refreshed.clone());
        Ok(Some(refreshed))
    }

    /// Validates an access token by calling validate.php.
    async fn validate_token(
        &self,
        validate_url: &str,
        token: &str,
    ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        let response = self
            .client
            .get(validate_url)
            .query(&[("code", token), ("timeZone", "UTC")])
            .send()
            .await?;
        Ok(response.status().is_success())
    }

    /// Refreshes the access token using the refresh token.
    async fn refresh_token(
        &self,
        refresh_url: &str,
        refresh_token: &str,
    ) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let response = self
            .client
            .post(refresh_url)
            .form(&[("refresh_token", refresh_token)])
            .send()
            .await?
            .error_for_status()?;
        let body: Value = response.json().await?;
        let new_token = body
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or("refresh response missing token")?
            .to_owned();
        Ok(new_token)
    }

    /// Ingests an asset from efbX on a cache miss.
    ///
    /// Fetches the ciphertext from `upstream_url`, decrypts with the operator's
    /// archive key, and stores the plaintext in the database cache keyed by
    /// `cache_key`.
    pub async fn ingest(
        &self,
        cache_key: &str,
        upstream_url: &str,
        validate_url: &str,
        refresh_url: &str,
    ) -> Option<Arc<CachedAsset>> {
        let db = self.db.lock().await;
        // Check in-memory cache first.
        {
            let cache = self.cache.lock().await;
            if let Some(asset) = cache.get(cache_key) {
                return Some(Arc::clone(asset));
            }
        }

        // Check SQLite cache.
        if let Ok(Some(asset)) = self.read_cache(&db, cache_key) {
            let arc = Arc::new(asset);
            self.cache
                .lock()
                .await
                .insert(cache_key.to_owned(), Arc::clone(&arc));
            return Some(arc);
        }

        // Need the archive key to decrypt.
        let key = match self.archive_key(validate_url, refresh_url).await {
            Ok(Some(key)) => key,
            _ => {
                warn!("no operator archive key; cannot ingest {}", upstream_url);
                return None;
            }
        };

        // Fetch ciphertext from efbX.
        let bearer = self.access_token.lock().await;
        let Some(_bearer_str) = &*bearer else {
            return None;
        };

        let response = match self
            .client
            .get(upstream_url)
            .bearer_auth(bearer.as_deref().unwrap())
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) => return None,
        };
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let ciphertext = match response.bytes().await {
            Ok(bytes) => bytes.to_vec(),
            Err(_) => return None,
        };

        // Decrypt.
        let plaintext = match decrypt_archive(&ciphertext, &key) {
            Ok(plaintext) => plaintext,
            Err(_) => return None,
        };

        let asset = CachedAsset {
            key: cache_key.to_owned(),
            content: plaintext,
            content_type,
        };

        // Store in SQLite (best effort).
        let _ = self.write_cache(&*db, cache_key, &asset);

        // Store in memory.
        let arc = Arc::new(asset);
        self.cache
            .lock()
            .await
            .insert(cache_key.to_owned(), Arc::clone(&arc));

        info!(cache_key, upstream = %upstream_url, "ingested asset from efbX");
        Some(arc)
    }

    /// Reads an asset from the SQLite cache.
    fn read_cache(
        &self,
        db: &Connection,
        cache_key: &str,
    ) -> Result<Option<CachedAsset>, rusqlite::Error> {
        let row = db.query_row(
            "SELECT content, content_type FROM asset_cache WHERE key = ?1",
            rusqlite::params![cache_key],
            |row| {
                Ok(CachedAsset {
                    key: cache_key.to_owned(),
                    content: row.get(0)?,
                    content_type: row.get(1)?,
                })
            },
        );
        match row {
            Ok(a) => Ok(Some(a)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Writes an asset to the SQLite cache.
    fn write_cache(
        &self,
        db: &Connection,
        cache_key: &str,
        asset: &CachedAsset,
    ) -> Result<(), rusqlite::Error> {
        db.execute(
            "INSERT OR REPLACE INTO asset_cache (key, upstream_url, content_type, content, fetched_at)
             VALUES (?1, ?2, ?3, ?4, datetime('now'))",
            rusqlite::params![
                cache_key,
                asset.content_type,
                asset.content_type,
                asset.content
            ],
        )?;
        Ok(())
    }
}

/// Convenience wrapper around [`IngestionService::ingest`] for use in route handlers.
pub async fn ingest_asset(
    service: &IngestionService,
    cache_key: &str,
    upstream_url: &str,
    validate_url: &str,
    refresh_url: &str,
) -> Option<Arc<CachedAsset>> {
    service
        .ingest(cache_key, upstream_url, validate_url, refresh_url)
        .await
}

/// Returns true when `bytes` begins with a ZIP local/end/spanned signature.
pub(crate) fn is_zip_signature(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
}

/// Decrypts any AES-CBC encrypted `app.bin` inside an efbX app package ZIP and
/// returns the repackaged plaintext ZIP together with its recomputed
/// `X-efbX-App-Hash` (matching `app_repository::folder_hash`).
///
/// Returns `Ok(None)` if the package contains no encrypted `app.bin`.
pub fn decrypt_app_package_zip(
    zip_bytes: &[u8],
    key: &[u8],
) -> Result<Option<(Vec<u8>, String)>, Box<dyn std::error::Error + Send + Sync>> {
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Read, Write};
    use zip::write::SimpleFileOptions;
    use zip::{ZipArchive, ZipWriter};

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))?;
    let mut entries: Vec<(String, bool, Vec<u8>)> = Vec::with_capacity(archive.len());
    let mut decrypted_any = false;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().replace('\\', "/");
        if entry.is_dir() {
            entries.push((name, true, Vec::new()));
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;

        let is_app_bin = name
            .rsplit('/')
            .next()
            .is_some_and(|file| file.eq_ignore_ascii_case("app.bin"));
        if is_app_bin && !is_zip_signature(&data) {
            data = decrypt_archive(&data, key)?;
            decrypted_any = true;
        }
        entries.push((name, false, data));
    }

    if !decrypted_any {
        return Ok(None);
    }

    let mut hashed_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut out = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut out);
        let options = SimpleFileOptions::default();
        for (name, is_dir, data) in entries {
            if is_dir {
                writer.add_directory(&name, options)?;
            } else {
                writer.start_file(&name, options)?;
                writer.write_all(&data)?;
                let relative = name
                    .split_once('/')
                    .map(|(_, rest)| rest)
                    .unwrap_or(&name)
                    .to_owned();
                hashed_files.push((relative, Sha256::digest(&data).to_vec()));
            }
        }
        writer.finish()?;
    }

    let hash = hash_relative_files(hashed_files);
    Ok(Some((out.into_inner(), hash)))
}

/// Computes the `X-efbX-App-Hash` of a plain app-package ZIP whose entries are
/// already the application's files (no nested encrypted `app.bin`).
///
/// efbX publishes a stale folder hash for some plain packages (notably
/// `img.zip`), so we recompute the digest from the exact bytes we serve. This
/// matches `app_repository::folder_hash` and lets the Connector verify the
/// package.
pub fn package_zip_folder_hash(
    zip_bytes: &[u8],
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Read};
    use zip::ZipArchive;

    let mut archive = ZipArchive::new(Cursor::new(zip_bytes))?;
    let mut hashed_files = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/");
        let relative = name
            .split_once('/')
            .map(|(_, rest)| rest)
            .unwrap_or(&name)
            .to_owned();
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        hashed_files.push((relative, Sha256::digest(&data).to_vec()));
    }
    Ok(hash_relative_files(hashed_files))
}

/// Folds the digests of the individual files of a folder into its SHA-256,
/// sorting the relative paths the same way as `app_repository::folder_hash`.
pub(crate) fn hash_relative_files(files: Vec<(String, Vec<u8>)>) -> String {
    use sha2::{Digest, Sha256};

    let mut files = files;
    files.sort_by_key(|(relative, _)| relative.replace('/', "\\"));
    let mut hasher = Sha256::new();
    for (_, digest) in files {
        hasher.update(digest);
    }
    hex::encode(hasher.finalize())
}

/// Decrypts an AES-CBC `app.bin`-style archive with a zero IV.
fn decrypt_archive(
    encrypted: &[u8],
    key: &[u8],
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let iv = [0_u8; 16];
    let mut buffer = encrypted.to_vec();

    let plaintext = match key.len() {
        16 => {
            let decryptor = cbc::Decryptor::<aes::Aes128>::new_from_slices(key, &iv)
                .map_err(|e| format!("invalid AES-128 key: {e}"))?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|e| format!("decryption failed: {e}"))?
        }
        24 => {
            let decryptor = cbc::Decryptor::<aes::Aes192>::new_from_slices(key, &iv)
                .map_err(|e| format!("invalid AES-192 key: {e}"))?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|e| format!("decryption failed: {e}"))?
        }
        32 => {
            let decryptor = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, &iv)
                .map_err(|e| format!("invalid AES-256 key: {e}"))?;
            decryptor
                .decrypt_padded_mut::<Pkcs7>(&mut buffer)
                .map_err(|e| format!("decryption failed: {e}"))?
        }
        _ => return Err("unsupported key length".into()),
    };

    Ok(plaintext.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};

    #[test]
    fn decrypts_aes256_cbc_pkcs7_like_app_archive() {
        let key = [0x42; 32];
        let plaintext = b"<html>hello</html>";
        let mut buffer = vec![0_u8; plaintext.len() + 16];
        buffer[..plaintext.len()].copy_from_slice(plaintext);
        let encryptor = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &[0_u8; 16])
            .expect("valid AES-256 key and IV");
        let ciphertext = encryptor
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .expect("PKCS7 encryption succeeds");
        let decrypted = decrypt_archive(&ciphertext, &key).expect("decrypt");
        assert_eq!(&decrypted, plaintext);
    }

    #[test]
    fn decrypts_aes128_and_aes192() {
        let plaintext = b"test payload";
        // AES-128
        let key128 = [0x41; 16];
        let mut buf128 = vec![0_u8; plaintext.len() + 16];
        buf128[..plaintext.len()].copy_from_slice(plaintext);
        let enc128 = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key128, &[0_u8; 16])
            .expect("valid key");
        let ct128 = enc128
            .encrypt_padded_mut::<Pkcs7>(&mut buf128, plaintext.len())
            .expect("encrypt");
        assert_eq!(
            &decrypt_archive(ct128, &key128).expect("decrypt"),
            plaintext
        );

        // AES-192
        let key192 = [0x42; 24];
        let mut buf192 = vec![0_u8; plaintext.len() + 16];
        buf192[..plaintext.len()].copy_from_slice(plaintext);
        let enc192 = cbc::Encryptor::<aes::Aes192>::new_from_slices(&key192, &[0_u8; 16])
            .expect("valid key");
        let ct192 = enc192
            .encrypt_padded_mut::<Pkcs7>(&mut buf192, plaintext.len())
            .expect("encrypt");
        assert_eq!(
            &decrypt_archive(ct192, &key192).expect("decrypt"),
            plaintext
        );

        // AES-256
        let key256 = [0x43; 32];
        let mut buf256 = vec![0_u8; plaintext.len() + 16];
        buf256[..plaintext.len()].copy_from_slice(plaintext);
        let enc256 = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key256, &[0_u8; 16])
            .expect("valid key");
        let ct256 = enc256
            .encrypt_padded_mut::<Pkcs7>(&mut buf256, plaintext.len())
            .expect("encrypt");
        assert_eq!(
            &decrypt_archive(ct256, &key256).expect("decrypt"),
            plaintext
        );
    }

    #[test]
    fn rejects_wrong_key_length() {
        let result = decrypt_archive(&[0u8; 32], &[0u8; 8]);
        assert!(result.is_err());
    }

    #[test]
    fn hashes_plain_package_zip_like_the_connector_folder_hash() {
        use sha2::{Digest, Sha256};
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        use zip::ZipWriter;

        let mut out = std::io::Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut out);
            let options = SimpleFileOptions::default();
            for (name, data) in [
                ("img/z.txt", &b"z"[..]),
                ("img/a.txt", &b"a"[..]),
                ("img/sub/b.txt", &b"b"[..]),
            ] {
                writer.start_file(name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }

        let mut expected = Sha256::new();
        for data in [b"a".as_slice(), b"b".as_slice(), b"z".as_slice()] {
            expected.update(Sha256::digest(data));
        }
        assert_eq!(
            package_zip_folder_hash(&out.into_inner()).unwrap(),
            hex::encode(expected.finalize())
        );
    }

    #[tokio::test]
    async fn read_and_write_cache_round_trip() {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&db).unwrap();

        let service = IngestionService::new(std::sync::Arc::new(tokio::sync::Mutex::new(db)));
        let asset = CachedAsset {
            key: "test-key".to_owned(),
            content: b"hello world".to_vec(),
            content_type: "text/html".to_owned(),
        };
        let db = service.db.lock().await;
        service.write_cache(&db, "test-key", &asset).unwrap();

        let read_back = service.read_cache(&db, "test-key").unwrap().unwrap();
        assert_eq!(read_back.content, b"hello world");
        assert_eq!(read_back.content_type, "text/html");

        let missing = service.read_cache(&db, "no-such-key").unwrap();
        assert!(missing.is_none());
    }

    /// Live test against the real efbX cloud using the operator credential
    /// stored at %LOCALAPPDATA%\OpenEFB\operator-credential.json.
    ///
    /// Ignored by default — requires a live efbX account and network access.
    #[ignore]
    #[tokio::test]
    async fn live_validates_and_ingests_against_real_efbx() {
        let credential_path = std::env::var_os("LOCALAPPDATA")
            .map(|p| {
                std::path::PathBuf::from(p)
                    .join("OpenEFB")
                    .join("operator-credential.json")
            })
            .expect("LOCALAPPDATA set");
        assert!(
            credential_path.exists(),
            "credential file missing at {credential_path:?}"
        );

        let db = Connection::open_in_memory().unwrap();
        crate::db::migrate(&db).unwrap();

        let service = IngestionService::new(std::sync::Arc::new(tokio::sync::Mutex::new(db)));
        service
            .set_credential_file(&credential_path)
            .await
            .expect("load operator credential");

        // 1. Validate + extract archive key from real efbX.
        let key = service
            .archive_key(
                "https://api2.efbx.io/auth/validate.php",
                "https://api2.efbx.io/auth/refreshTokens.php",
            )
            .await
            .expect("archive key from efbX");
        assert!(
            key.is_some(),
            "expected a valid archive key from validate.php"
        );

        // 2. Ingest the public startup shell page from real efbX.
        let asset = service
            .ingest(
                "initfile:index.html",
                "https://init.efbx.io/initFiles/index.html",
                "https://api2.efbx.io/auth/validate.php",
                "https://api2.efbx.io/auth/refreshTokens.php",
            )
            .await
            .expect("init file available from efbX");

        assert!(!asset.content.is_empty(), "init file content non-empty");
        assert_eq!(asset.content_type, "text/html");

        // The shell page should be HTML.
        let head = String::from_utf8_lossy(&asset.content[..asset.content.len().min(64)]);
        assert!(
            head.contains("<html") || head.contains("<!doctype"),
            "init file looks like HTML, got: {head}"
        );

        // 3. The same URL should hit the SQLite cache on a second call.
        let db = service.db.lock().await;
        let cached = service
            .read_cache(&db, "initfile:index.html")
            .expect("read cache")
            .expect("cached init file");
        assert_eq!(cached.content, asset.content);
    }
}
