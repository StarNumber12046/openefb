//! Builder and inspector for efbX `app.bin` application archives.
//!
//! The installed connector reads `efbFiles/<app>/app.bin` as AES-CBC ciphertext
//! with an all-zero IV and PKCS7 padding. The key is the Base64-decoded
//! `aesCode` from the authenticated validation response. Decrypted bytes are a
//! ZIP archive whose entry names are matched case-insensitively after `\` is
//! replaced with `/` and a leading `/` is removed.
//!
//! See `docs/reverse-engineering/app-bin-format.md` for the full format.
//!
//! The key is never persisted by this crate. Callers must supply it explicitly.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path};

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const IV: [u8; 16] = [0_u8; 16];

/// Errors produced while packing, decrypting, or unpacking an archive.
#[derive(Debug)]
pub enum AppBinError {
    InvalidBase64,
    UnsupportedKeyLength(usize),
    InvalidCiphertext,
    InvalidZip(String),
    UnsafeEntry(String),
    DuplicateEntry(String),
    Io(std::io::Error),
}

impl From<std::io::Error> for AppBinError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for AppBinError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBase64 => formatter.write_str("the archive key is not valid Base64"),
            Self::UnsupportedKeyLength(length) => write!(
                formatter,
                "the archive key must be 16, 24, or 32 bytes (got {length})"
            ),
            Self::InvalidCiphertext => {
                formatter.write_str("the encrypted archive is not valid AES-CBC/PKCS7 ciphertext")
            }
            Self::InvalidZip(error) => write!(
                formatter,
                "the decrypted archive is not a valid ZIP: {error}"
            ),
            Self::UnsafeEntry(name) => write!(formatter, "unsafe archive entry name: {name}"),
            Self::DuplicateEntry(name) => write!(
                formatter,
                "archive entries collide case-insensitively after normalization: {name}"
            ),
            Self::Io(error) => write!(formatter, "archive I/O failed: {error}"),
        }
    }
}

impl std::error::Error for AppBinError {}

/// Metadata for one entry in a decrypted archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    pub name: String,
    pub size: u64,
    pub compressed_size: u64,
}

/// Decodes a Base64 `aesCode` into a key the connector accepts.
pub fn decode_key_base64(encoded: &str) -> Result<Vec<u8>, AppBinError> {
    let key = BASE64
        .decode(encoded.trim())
        .map_err(|_| AppBinError::InvalidBase64)?;
    check_key_length(&key)?;
    Ok(key)
}

fn check_key_length(key: &[u8]) -> Result<(), AppBinError> {
    if matches!(key.len(), 16 | 24 | 32) {
        Ok(())
    } else {
        Err(AppBinError::UnsupportedKeyLength(key.len()))
    }
}

/// Returns true for a relative, forward-slash path that stays inside the app.
pub fn is_safe_entry_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
    {
        return false;
    }
    if name
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    Path::new(name)
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
}

/// Reads all files under `source` and packs them into an encrypted `app.bin`.
///
/// Paths are made relative to `source` and use `/` separators. A root-level
/// `app.bin` is skipped so packing an already-packed folder is harmless.
pub fn pack_dir(source: &Path, key: &[u8]) -> Result<Vec<u8>, AppBinError> {
    check_key_length(key)?;
    let mut files = Vec::new();
    collect_files(source, source, &mut files)?;
    pack_bytes(files, key)
}

fn collect_files(
    directory: &Path,
    root: &Path,
    files: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), AppBinError> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_files(&path, root, files)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| AppBinError::UnsafeEntry(path.to_string_lossy().into_owned()))?;
            let name = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if relative.components().count() == 1 && name.eq_ignore_ascii_case("app.bin") {
                continue;
            }
            files.push((name, fs::read(&path)?));
        }
    }
    Ok(())
}

fn pack_bytes(mut files: Vec<(String, Vec<u8>)>, key: &[u8]) -> Result<Vec<u8>, AppBinError> {
    check_key_length(key)?;

    if files.is_empty() {
        return Err(AppBinError::InvalidZip(
            "the source folder has no files".to_owned(),
        ));
    }

    let mut names = HashSet::new();
    for (name, _) in &files {
        if !is_safe_entry_name(name) {
            return Err(AppBinError::UnsafeEntry(name.clone()));
        }
        let normalized = name.to_ascii_lowercase();
        if !names.insert(normalized) {
            return Err(AppBinError::DuplicateEntry(name.clone()));
        }
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in files {
        writer
            .start_file(&name, options)
            .map_err(|error| AppBinError::InvalidZip(error.to_string()))?;
        writer
            .write_all(&bytes)
            .map_err(|error| AppBinError::InvalidZip(error.to_string()))?;
    }
    let zip = writer
        .finish()
        .map_err(|error| AppBinError::InvalidZip(error.to_string()))?
        .into_inner();

    encrypt(&zip, key)
}

fn encrypt(plaintext: &[u8], key: &[u8]) -> Result<Vec<u8>, AppBinError> {
    let mut buffer = vec![0_u8; plaintext.len() + 16];
    buffer[..plaintext.len()].copy_from_slice(plaintext);

    let ciphertext = match key.len() {
        16 => cbc::Encryptor::<aes::Aes128>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        24 => cbc::Encryptor::<aes::Aes192>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        32 => cbc::Encryptor::<aes::Aes256>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .encrypt_padded_mut::<Pkcs7>(&mut buffer, plaintext.len())
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        _ => return Err(AppBinError::UnsupportedKeyLength(key.len())),
    };
    Ok(ciphertext.to_vec())
}

/// Decrypts an `app.bin` file into its raw ZIP bytes.
pub fn decrypt(ciphertext: &[u8], key: &[u8]) -> Result<Vec<u8>, AppBinError> {
    check_key_length(key)?;
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(AppBinError::InvalidCiphertext);
    }

    let mut buffer = ciphertext.to_vec();
    let plaintext = match key.len() {
        16 => cbc::Decryptor::<aes::Aes128>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        24 => cbc::Decryptor::<aes::Aes192>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        32 => cbc::Decryptor::<aes::Aes256>::new_from_slices(key, &IV)
            .map_err(|_| AppBinError::InvalidCiphertext)?
            .decrypt_padded_mut::<Pkcs7>(&mut buffer)
            .map_err(|_| AppBinError::InvalidCiphertext)?,
        _ => return Err(AppBinError::UnsupportedKeyLength(key.len())),
    };
    Ok(plaintext.to_vec())
}

fn open_archive(ciphertext: &[u8], key: &[u8]) -> Result<ZipArchive<Cursor<Vec<u8>>>, AppBinError> {
    let plaintext = decrypt(ciphertext, key)?;
    ZipArchive::new(Cursor::new(plaintext))
        .map_err(|error| AppBinError::InvalidZip(error.to_string()))
}

/// Lists the entries of an encrypted archive without extracting them.
pub fn inspect(ciphertext: &[u8], key: &[u8]) -> Result<Vec<EntryInfo>, AppBinError> {
    let mut archive = open_archive(ciphertext, key)?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| AppBinError::InvalidZip(error.to_string()))?;
        entries.push(EntryInfo {
            name: entry.name().to_owned(),
            size: entry.size(),
            compressed_size: entry.compressed_size(),
        });
    }
    Ok(entries)
}

/// Extracts an encrypted archive into `destination`, rejecting unsafe paths.
pub fn unpack(
    ciphertext: &[u8],
    key: &[u8],
    destination: &Path,
) -> Result<Vec<String>, AppBinError> {
    let mut archive = open_archive(ciphertext, key)?;
    let mut extracted = Vec::with_capacity(archive.len());

    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| AppBinError::InvalidZip(error.to_string()))?;
        let raw_name = entry.name().to_owned();
        // The connector normalizes names the same way before lookup.
        let name = raw_name
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_owned();
        if !is_safe_entry_name(&name) {
            return Err(AppBinError::UnsafeEntry(raw_name));
        }
        let target = destination.join(&name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| AppBinError::InvalidZip(error.to_string()))?;
        fs::write(&target, bytes)?;
        extracted.push(name);
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::{
        decrypt, encrypt, inspect, is_safe_entry_name, pack_bytes, pack_dir, unpack, AppBinError,
    };

    use std::fs;
    use std::io::{Cursor, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    fn temp_dir() -> PathBuf {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before the Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "openefb-appbin-test-{}-{sequence}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create the temporary directory");
        path
    }

    fn key() -> Vec<u8> {
        vec![0x42; 32]
    }

    #[test]
    fn packs_and_unpacks_a_source_folder() {
        let base = temp_dir();
        let source = base.join("source");
        fs::create_dir_all(source.join("css")).expect("create the css directory");
        fs::create_dir_all(source.join("json")).expect("create the json directory");
        fs::write(source.join("index.html"), "wrapper").expect("write index.html");
        fs::write(source.join("main.html"), "app").expect("write main.html");
        fs::write(source.join("css").join("style.css"), "body{}").expect("write style.css");
        fs::write(source.join("json").join("config.json"), "{}").expect("write config.json");

        let archive = pack_dir(&source, &key()).expect("pack the source folder");
        assert_eq!(archive.len() % 16, 0);

        let entries = inspect(&archive, &key()).expect("inspect the archive");
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "css/style.css",
                "index.html",
                "json/config.json",
                "main.html"
            ]
        );

        let destination = base.join("unpacked");
        let extracted = unpack(&archive, &key(), &destination).expect("unpack the archive");
        assert_eq!(extracted.len(), 4);
        assert_eq!(
            fs::read(destination.join("main.html")).expect("read main.html"),
            b"app"
        );
        assert_eq!(
            decrypt(&archive, &key()).expect("decrypt")[..2],
            [0x50, 0x4b]
        );

        fs::remove_dir_all(&base).expect("remove the temporary directory");
    }

    #[test]
    fn supports_all_aes_key_sizes() {
        for length in [16, 24, 32] {
            let key = vec![0x11; length];
            let archive = pack_bytes(vec![("index.html".to_owned(), b"app".to_vec())], &key)
                .expect("pack with a valid key length");
            assert_eq!(decrypt(&archive, &key).expect("decrypt")[0], b'P');
        }
    }

    #[test]
    fn rejects_invalid_keys_and_ciphertext() {
        let archive = pack_bytes(vec![("index.html".to_owned(), b"app".to_vec())], &key())
            .expect("pack the archive");
        assert!(matches!(
            decrypt(&archive, &[0x42; 8]),
            Err(AppBinError::UnsupportedKeyLength(8))
        ));
        assert!(matches!(
            decrypt(b"not-a-multiple-of-16", &key()),
            Err(AppBinError::InvalidCiphertext)
        ));
        assert!(decrypt(&archive, &[0x43; 32]).is_err());
    }

    #[test]
    fn rejects_colliding_entry_names() {
        let error = pack_bytes(
            vec![
                ("Assets/Widget.js".to_owned(), b"a".to_vec()),
                ("assets/widget.js".to_owned(), b"b".to_vec()),
            ],
            &key(),
        )
        .expect_err("the normalized names collide");
        assert!(matches!(error, AppBinError::DuplicateEntry(_)));
    }

    #[test]
    fn rejects_unsafe_entry_names() {
        for name in [
            "../evil.txt",
            "/absolute.txt",
            "dir\\evil.txt",
            "C:evil.txt",
        ] {
            assert!(!is_safe_entry_name(name), "{name} should be rejected");
            let error = pack_bytes(vec![(name.to_owned(), b"x".to_vec())], &key())
                .expect_err("the entry name is unsafe");
            assert!(matches!(error, AppBinError::UnsafeEntry(_)));
        }
        assert!(is_safe_entry_name("css/style.css"));
    }

    #[test]
    fn normalizes_windows_style_and_leading_slash_names_on_unpack() {
        let base = temp_dir();
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        writer
            .start_file("\\Assets\\Widget.js", options)
            .expect("start entry");
        writer.write_all(b"widget").expect("write entry");
        let zip = writer.finish().expect("finish zip").into_inner();
        let archive = encrypt(&zip, &key()).expect("encrypt the archive");

        let destination = base.join("unpacked");
        let names = unpack(&archive, &key(), &destination).expect("unpack");
        assert_eq!(names, vec!["Assets/Widget.js"]);
        assert_eq!(
            fs::read(destination.join("Assets/Widget.js")).expect("read the normalized entry"),
            b"widget"
        );
        fs::remove_dir_all(&base).expect("remove the temporary directory");
    }

    #[test]
    fn skips_an_existing_root_archive() {
        let base = temp_dir();
        fs::write(base.join("app.bin"), b"old archive").expect("write app.bin");
        fs::write(base.join("main.html"), "app").expect("write main.html");
        let archive = pack_dir(&base, &key()).expect("pack the folder");
        let names: Vec<_> = inspect(&archive, &key())
            .expect("inspect")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, vec!["main.html"]);
        fs::remove_dir_all(&base).expect("remove the temporary directory");
    }
}
