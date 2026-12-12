//! The encrypted navigation pack of the original connector.
//!
//! The original connector downloads a navigation pack into
//! `%LOCALAPPDATA%\efbX\navdata` and serves the PMTiles archives inside it
//! from `/efbx/navdata/<archive>.pmtiles`. The pack starts with a 4 KiB
//! header that describes the encrypted archives and is followed by
//! AES-GCM encrypted chunks of 64 KiB.
//!
//! The pack is not tied to the efbX account: the original uses a fixed key
//! that ships inside the connector.

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::Value;
use tracing::warn;

/// The AES-256-GCM key the original connector uses for the navigation pack.
///
/// The original uses `new AesGcm(key, 16)`, which selects AES-256 for a
/// 32 byte key and keeps the standard 16 byte authentication tag.
const NAV_PACK_KEY: &str = "Bh42ehkoQ+vByinZWHByaMx9fo8/7ar33xWOqLb/E+Q=";

/// The size of the pack header.
const HEADER_SIZE: u64 = 4096;

/// The plaintext size of one encrypted chunk.
const CHUNK_SIZE: u64 = 65536;

/// The size of the AES-GCM tag that follows every chunk.
const TAG_SIZE: u64 = 16;

/// The number of leading nonce bytes that the pack stores in its index.
const NONCE_PREFIX_LEN: usize = 8;

/// The size of the buffer that the reader fills before it hands data over.
const SCRATCH_SIZE: usize = 16 * 1024;

/// The magic bytes at the start of a navigation pack.
const MAGIC: &[u8; 8] = b"EFBNAV01";

/// The archives the original serves from the navigation pack.
pub(crate) const NAV_ARCHIVES: &[(&str, &str)] = &[
    ("airways", "airways.pmtiles"),
    ("waypoints", "waypoints.pmtiles"),
    ("navaids", "navaids.pmtiles"),
];

/// The failures that can occur while reading a navigation pack.
#[derive(Debug)]
pub(crate) enum NavError {
    Io(std::io::Error),
    InvalidPack(String),
    Decryption,
}

impl From<std::io::Error> for NavError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for NavError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "navigation pack I/O failed: {error}"),
            Self::InvalidPack(reason) => {
                write!(formatter, "the navigation pack is invalid: {reason}")
            }
            Self::Decryption => formatter.write_str("the navigation chunk could not be decrypted"),
        }
    }
}

impl std::error::Error for NavError {}

/// One archive inside a navigation pack.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NavArchive {
    /// The offset of the first encrypted chunk inside the pack.
    pub(crate) offset: u64,
    /// The plaintext size of the archive.
    pub(crate) size: u64,
    /// The number of the first chunk inside the global chunk sequence.
    pub(crate) first_chunk: i64,
}

/// A parsed navigation pack.
#[derive(Debug)]
pub(crate) struct NavPack {
    path: PathBuf,
    nonce_prefix: [u8; NONCE_PREFIX_LEN],
    archives: HashMap<String, NavArchive>,
}

impl NavPack {
    /// Parses the header of a navigation pack.
    fn load(path: &Path) -> Result<Self, NavError> {
        let file_size = std::fs::metadata(path)?.len();
        let mut header = vec![0_u8; HEADER_SIZE as usize];
        File::open(path)?.read_exact(&mut header)?;

        if &header[..MAGIC.len()] != MAGIC {
            return Err(NavError::InvalidPack(
                "invalid navigation.dat header".to_owned(),
            ));
        }

        let count = i32::from_le_bytes(header[8..12].try_into().expect("a four byte index length"));
        if !(2..=4084).contains(&count) {
            return Err(NavError::InvalidPack(
                "invalid navigation.dat index length".to_owned(),
            ));
        }

        let index_text = std::str::from_utf8(&header[12..12 + count as usize])
            .map_err(|_| NavError::InvalidPack("invalid navigation.dat index".to_owned()))?;
        let index: Value = serde_json::from_str(index_text)
            .map_err(|_| NavError::InvalidPack("invalid navigation.dat index".to_owned()))?;

        if index_value(&index, "version").and_then(Value::as_i64) != Some(1)
            || index_value(&index, "chunkSize").and_then(Value::as_i64) != Some(CHUNK_SIZE as i64)
        {
            return Err(NavError::InvalidPack(
                "invalid navigation.dat index".to_owned(),
            ));
        }

        let nonce_prefix_text = index_value(&index, "noncePrefix")
            .and_then(Value::as_str)
            .ok_or_else(|| NavError::InvalidPack("invalid navigation.dat index".to_owned()))?;
        let nonce_prefix_bytes = BASE64
            .decode(nonce_prefix_text)
            .map_err(|_| NavError::InvalidPack("invalid navigation.dat index".to_owned()))?;
        if nonce_prefix_bytes.len() != NONCE_PREFIX_LEN {
            return Err(NavError::InvalidPack(
                "invalid navigation.dat index".to_owned(),
            ));
        }
        let mut nonce_prefix = [0_u8; NONCE_PREFIX_LEN];
        nonce_prefix.copy_from_slice(&nonce_prefix_bytes);

        let archives_value = index_value(&index, "archives")
            .and_then(Value::as_object)
            .ok_or_else(|| NavError::InvalidPack("invalid navigation.dat index".to_owned()))?;

        let mut archives = HashMap::new();
        for (name, entry) in archives_value {
            let offset = index_value(entry, "offset")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            let size = index_value(entry, "size")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            let first_chunk = index_value(entry, "firstChunk")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            let chunk_count = index_value(entry, "chunkCount")
                .and_then(Value::as_i64)
                .unwrap_or(-1);

            let expected_chunks = (size + CHUNK_SIZE as i64 - 1) / CHUNK_SIZE as i64;
            let outside = offset < HEADER_SIZE as i64
                || size <= 0
                || first_chunk < 0
                || chunk_count != expected_chunks
                || offset as u64 > file_size
                || (size as u64)
                    .checked_add(TAG_SIZE * chunk_count as u64)
                    .map(|required| required > file_size.saturating_sub(offset as u64))
                    .unwrap_or(true);
            if outside {
                return Err(NavError::InvalidPack(
                    "navigation.dat archive entry outside encrypted file".to_owned(),
                ));
            }

            archives.insert(
                name.clone(),
                NavArchive {
                    offset: offset as u64,
                    size: size as u64,
                    first_chunk,
                },
            );
        }

        Ok(Self {
            path: path.to_path_buf(),
            nonce_prefix,
            archives,
        })
    }

    /// The archive with the given name.
    pub(crate) fn archive(&self, name: &str) -> Option<&NavArchive> {
        self.archives.get(name)
    }

    /// Opens a reader for a byte range of one archive.
    pub(crate) fn reader(
        &self,
        name: &str,
        archive: &NavArchive,
        start: u64,
        end: u64,
    ) -> Result<NavReader, NavError> {
        let key = BASE64
            .decode(NAV_PACK_KEY)
            .map_err(|_| NavError::Decryption)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| NavError::Decryption)?;
        let file = File::open(&self.path)?;
        Ok(NavReader {
            file,
            cipher,
            nonce_prefix: self.nonce_prefix,
            name: name.to_owned(),
            size: archive.size,
            archive_offset: archive.offset,
            first_chunk: archive.first_chunk,
            position: start,
            remaining: end.saturating_sub(start).saturating_add(1),
            chunk: Vec::new(),
            chunk_offset: 0,
            scratch: vec![0_u8; SCRATCH_SIZE],
        })
    }
}

/// Reads the plaintext of one navigation archive.
pub(crate) struct NavReader {
    file: File,
    cipher: Aes256Gcm,
    nonce_prefix: [u8; NONCE_PREFIX_LEN],
    name: String,
    size: u64,
    archive_offset: u64,
    first_chunk: i64,
    position: u64,
    remaining: u64,
    chunk: Vec<u8>,
    chunk_offset: usize,
    scratch: Vec<u8>,
}

impl Read for NavReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 || buffer.is_empty() {
            return Ok(0);
        }

        if self.chunk_offset >= self.chunk.len() {
            let chunk_index = self.position / CHUNK_SIZE;
            let plain_length = CHUNK_SIZE.min(self.size - chunk_index * CHUNK_SIZE);
            let global_chunk = self.first_chunk + chunk_index as i64;

            let mut encrypted = vec![0_u8; plain_length as usize + TAG_SIZE as usize];
            let encrypted_offset = self.archive_offset + chunk_index * (CHUNK_SIZE + TAG_SIZE);
            self.file.seek(SeekFrom::Start(encrypted_offset))?;
            self.file.read_exact(&mut encrypted)?;

            let mut nonce = [0_u8; 12];
            nonce[..NONCE_PREFIX_LEN].copy_from_slice(&self.nonce_prefix);
            nonce[8..].copy_from_slice(&(global_chunk as u32).to_be_bytes());

            let associated_data =
                format!("{}:{}:{}", self.name, global_chunk, self.size).into_bytes();

            let plaintext = self
                .cipher
                .decrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        // The authentication tag follows the ciphertext, so
                        // the whole encrypted chunk is passed at once.
                        msg: &encrypted,
                        aad: &associated_data,
                    },
                )
                .map_err(|_| std::io::Error::other(NavError::Decryption))?;

            self.chunk = plaintext;
            // The requested range can start inside the chunk.
            self.chunk_offset = (self.position % CHUNK_SIZE) as usize;
        }

        let available = (self.chunk.len() - self.chunk_offset) as u64;
        let wanted = available.min(self.remaining).min(buffer.len() as u64) as usize;
        buffer[..wanted]
            .copy_from_slice(&self.chunk[self.chunk_offset..self.chunk_offset + wanted]);
        self.chunk_offset += wanted;
        self.position += wanted as u64;
        self.remaining -= wanted as u64;
        Ok(wanted)
    }
}

impl tokio::io::AsyncRead for NavReader {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let reader = self.get_mut();
        let wanted = buffer.remaining().min(reader.scratch.len());
        if wanted == 0 {
            return std::task::Poll::Ready(Ok(()));
        }

        let mut scratch = std::mem::take(&mut reader.scratch);
        let result = reader.read(&mut scratch[..wanted]);
        reader.scratch = scratch;

        match result {
            Ok(0) => std::task::Poll::Ready(Ok(())),
            Ok(count) => {
                buffer.put_slice(&reader.scratch[..count]);
                std::task::Poll::Ready(Ok(()))
            }
            Err(error) => std::task::Poll::Ready(Err(error)),
        }
    }
}

/// Finds the active navigation pack of this installation.
///
/// The original prefers the newest `nav<cycle>.dat` file in
/// `%LOCALAPPDATA%\efbX\navdata` and falls back to the legacy
/// `navigation.dat` file of the installed frontend.
pub(crate) struct NavPackStore {
    /// `%LOCALAPPDATA%\efbX\navdata`.
    folder: std::sync::RwLock<Option<PathBuf>>,
    /// The `routemanual` folder of the installed frontend.
    legacy_folder: std::sync::RwLock<Option<PathBuf>>,
    cached: Mutex<Option<CachedPack>>,
}

#[derive(Clone)]
struct CachedPack {
    stamp: String,
    pack: Arc<NavPack>,
}

impl NavPackStore {
    /// Creates the store for the given folders.
    pub(crate) fn new(folder: Option<PathBuf>, legacy_folder: Option<PathBuf>) -> Self {
        Self {
            folder: std::sync::RwLock::new(folder),
            legacy_folder: std::sync::RwLock::new(legacy_folder),
            cached: Mutex::new(None),
        }
    }

    /// Selects the folder that holds the installed navigation packages.
    pub(crate) fn set_folder(&self, folder: Option<PathBuf>) {
        if let Ok(mut configured) = self.folder.write() {
            *configured = folder;
        }
        if let Ok(mut cached) = self.cached.lock() {
            *cached = None;
        }
    }

    /// The active navigation pack, if the installation has one.
    pub(crate) fn active(&self) -> Option<Arc<NavPack>> {
        let cached = self.cached.lock().ok().and_then(|cached| cached.clone());
        if let Some(cached) = cached {
            if file_stamp(&cached.pack.path).as_deref() == Some(cached.stamp.as_str()) {
                return Some(cached.pack);
            }
        }

        for candidate in self.candidates() {
            match NavPack::load(&candidate) {
                Ok(pack) => {
                    let pack = Arc::new(pack);
                    self.remember(&candidate, Arc::clone(&pack));
                    return Some(pack);
                }
                Err(error) => {
                    warn!(
                        %error,
                        path = %candidate.display(),
                        "skipping an invalid installed navigation package"
                    );
                }
            }
        }

        for candidate in self.legacy_candidates() {
            match NavPack::load(&candidate) {
                Ok(pack) => {
                    let pack = Arc::new(pack);
                    self.remember(&candidate, Arc::clone(&pack));
                    return Some(pack);
                }
                Err(error) => {
                    warn!(
                        %error,
                        path = %candidate.display(),
                        "legacy navigation package is invalid"
                    );
                }
            }
        }

        None
    }

    /// The installed `nav<cycle>.dat` packages, newest cycle first.
    fn candidates(&self) -> Vec<PathBuf> {
        let mut candidates: Vec<(u32, u8, PathBuf)> = Vec::new();
        for (priority, folder) in self.folders() {
            let Ok(entries) = std::fs::read_dir(folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                let Some(cycle) = nav_cycle(name) else {
                    continue;
                };
                candidates.push((cycle, priority, path));
            }
        }
        candidates.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
        candidates
            .into_iter()
            .map(|(_, _, path)| path)
            .collect::<Vec<_>>()
    }

    /// The legacy `navigation.dat` packages of every known folder.
    fn legacy_candidates(&self) -> Vec<PathBuf> {
        self.folders()
            .into_iter()
            .map(|(_, folder)| folder.join("navigation.dat"))
            .filter(|path| path.is_file())
            .collect()
    }

    /// The known folders, newest location first.
    fn folders(&self) -> Vec<(u8, PathBuf)> {
        let mut folders = Vec::new();
        if let Some(folder) = self.folder.read().ok().and_then(|folder| folder.clone()) {
            folders.push((0, folder));
        }
        if let Some(folder) = self
            .legacy_folder
            .read()
            .ok()
            .and_then(|folder| folder.clone())
        {
            folders.push((1, folder));
        }
        folders
    }

    /// Caches the parsed pack while the file on disk stays the same.
    fn remember(&self, path: &Path, pack: Arc<NavPack>) {
        let Some(stamp) = file_stamp(path) else {
            return;
        };
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some(CachedPack { stamp, pack });
        }
    }
}

/// Reads a value from a JSON object while ignoring the case of its name.
///
/// The original deserializes the pack index with
/// `PropertyNameCaseInsensitive = true`.
fn index_value<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value
        .as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// The AIRAC cycle of an installed `nav<cycle>.dat` package.
///
/// The original matches the name with `\Anav(?<cycle>\d{4})\.dat\z` and
/// `RegexOptions.IgnoreCase`.
fn nav_cycle(name: &str) -> Option<u32> {
    if name.len() != 11 || !name.is_ascii() {
        return None;
    }
    let bytes = name.as_bytes();
    if !bytes[..3].eq_ignore_ascii_case(b"nav".as_slice())
        || !bytes[7..].eq_ignore_ascii_case(b".dat".as_slice())
    {
        return None;
    }
    let digits = &name[3..7];
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The stamp that identifies the content of a pack file.
fn file_stamp(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    Some(format!(
        "{}:{}:{}",
        path.canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
            .display(),
        metadata.len(),
        modified
    ))
}

/// The navigation pack store of the running server.
pub(crate) fn default_store(frontend_root: Option<PathBuf>) -> NavPackStore {
    let folder = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|local| local.join("efbX").join("navdata"));
    let legacy_folder = frontend_root.map(|root| root.join("routemanual"));
    NavPackStore::new(folder, legacy_folder)
}

#[cfg(test)]
mod tests {
    use super::{index_value, nav_cycle, NavError, NavPack, NAV_ARCHIVES, NONCE_PREFIX_LEN};
    use aes_gcm::aead::Payload;
    use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
    use base64::Engine;
    use serde_json::json;
    use std::io::Write;

    fn write_pack(path: &std::path::Path, archives: &str) {
        let mut header = vec![0_u8; 4096];
        header[..8].copy_from_slice(b"EFBNAV01");
        header[8..12].copy_from_slice(&(archives.len() as i32).to_le_bytes());
        header[12..12 + archives.len()].copy_from_slice(archives.as_bytes());
        let mut file = std::fs::File::create(path).expect("a navigation pack");
        file.write_all(&header).expect("the pack header");
    }

    #[test]
    fn reads_the_installed_archives() {
        assert_eq!(NAV_ARCHIVES.len(), 3);
        assert_eq!(NAV_ARCHIVES[0].0, "airways");
    }

    #[test]
    fn parses_the_cycle_of_an_installed_package() {
        assert_eq!(nav_cycle("nav2612.dat"), Some(2612));
        assert_eq!(nav_cycle("NAV2612.DAT"), Some(2612));
        assert_eq!(nav_cycle("Nav2612.dat"), Some(2612));
        assert_eq!(nav_cycle("navigation.dat"), None);
        assert_eq!(nav_cycle("nav261.dat"), None);
        assert_eq!(nav_cycle("nav26122.dat"), None);
        assert_eq!(nav_cycle("näv2612.dat"), None);
    }

    #[test]
    fn reads_index_values_without_their_case() {
        let index = json!({ "NoncePrefix": "abc", "chunkSize": 65536 });
        assert_eq!(
            index_value(&index, "nonceprefix").and_then(|value| value.as_str()),
            Some("abc")
        );
    }

    #[test]
    fn rejects_a_pack_without_the_magic_bytes() {
        let directory =
            std::env::temp_dir().join(format!("openefb-nav-pack-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a temporary directory");
        let path = directory.join("nav2612.dat");
        write_pack(&path, "{}");
        let error = NavPack::load(&path).expect_err("an invalid pack");
        assert!(matches!(error, NavError::InvalidPack(_)));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn rejects_a_pack_without_a_nonce_prefix() {
        let directory =
            std::env::temp_dir().join(format!("openefb-nav-pack-index-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a temporary directory");
        let path = directory.join("nav2612.dat");
        let archives = json!({
            "version": 1,
            "chunkSize": 65536,
            "archives": {}
        })
        .to_string();
        write_pack(&path, &archives);
        let error = NavPack::load(&path).expect_err("an invalid pack");
        assert!(matches!(error, NavError::InvalidPack(_)));
        assert_eq!(NONCE_PREFIX_LEN, 8);
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// Builds a navigation pack that holds one encrypted archive.
    fn build_pack(path: &std::path::Path, plaintext: &[u8]) {
        use aes_gcm::aead::Aead;

        let key = super::BASE64
            .decode(super::NAV_PACK_KEY)
            .expect("the navigation key");
        let cipher = Aes256Gcm::new_from_slice(&key).expect("a navigation cipher");
        let nonce_prefix = [1_u8, 2, 3, 4, 5, 6, 7, 8];

        let archives = json!({
            "version": 1,
            "chunkSize": 65536,
            "noncePrefix": super::BASE64.encode(nonce_prefix),
            "archives": {
                "airways": {
                    "offset": 4096,
                    "size": plaintext.len(),
                    "firstChunk": 0,
                    "chunkCount": plaintext.len().div_ceil(65536),
                }
            }
        })
        .to_string();

        let mut file = std::fs::File::create(path).expect("a navigation pack");
        let mut header = vec![0_u8; 4096];
        header[..8].copy_from_slice(b"EFBNAV01");
        header[8..12].copy_from_slice(&(archives.len() as i32).to_le_bytes());
        header[12..12 + archives.len()].copy_from_slice(archives.as_bytes());
        file.write_all(&header).expect("the pack header");

        let mut offset = 0_usize;
        let mut global_chunk = 0_i64;
        while offset < plaintext.len() {
            let end = (offset + 65536).min(plaintext.len());
            let plain = &plaintext[offset..end];
            let mut nonce = [0_u8; 12];
            nonce[..8].copy_from_slice(&nonce_prefix);
            nonce[8..].copy_from_slice(&(global_chunk as u32).to_be_bytes());
            let associated_data =
                format!("airways:{}:{}", global_chunk, plaintext.len()).into_bytes();
            let encrypted = cipher
                .encrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: plain,
                        aad: &associated_data,
                    },
                )
                .expect("an encrypted chunk");
            file.write_all(&encrypted).expect("an encrypted chunk");
            offset = end;
            global_chunk += 1;
        }
    }

    #[test]
    fn decrypts_the_archives_of_a_pack() {
        use std::io::Read;

        let directory =
            std::env::temp_dir().join(format!("openefb-nav-pack-read-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a temporary directory");
        let path = directory.join("nav2612.dat");

        let plaintext: Vec<u8> = (0..100_000_u32).map(|value| (value % 251) as u8).collect();
        build_pack(&path, &plaintext);

        let pack = NavPack::load(&path).expect("a valid navigation pack");
        let archive = pack.archive("airways").expect("the airways archive");
        assert_eq!(archive.size, plaintext.len() as u64);

        let mut reader = pack
            .reader("airways", archive, 10, 99)
            .expect("a navigation reader");
        let mut decrypted = vec![0_u8; 90];
        reader
            .read_exact(&mut decrypted)
            .expect("the decrypted bytes");
        assert_eq!(decrypted, &plaintext[10..100]);

        let mut reader = pack
            .reader("airways", archive, 65_530, 65_540)
            .expect("a navigation reader");
        let mut decrypted = vec![0_u8; 11];
        reader
            .read_exact(&mut decrypted)
            .expect("the decrypted bytes");
        assert_eq!(decrypted, &plaintext[65_530..65_541]);

        let _ = std::fs::remove_dir_all(&directory);
    }
}
