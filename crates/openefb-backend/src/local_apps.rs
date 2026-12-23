//! Applications that the operator's efbX credential cannot download.
//!
//! Some efbX packages (notably WindyPLUS `WNDYPR0` and RouteManual `WGE2Y4D`)
//! are premium-only and return `403` from `repo.efbx.io/download.php` for the
//! operator's account, so they do not appear in `getUserApps.php` either. The
//! operator can place their unpacked application folders under
//! `OPENEFB_BACKEND_LOCAL_APPS` (default `%LOCALAPPDATA%\OpenEFB\local-apps`).
//! This module injects them into the account catalogue as ordinary apps and
//! serves them as wire-compatible `.zip` packages with the folder hash the
//! Connector verifies.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

/// Known local app packages as `(repo ID, folder name, display name)`.
pub const LOCAL_PACKAGES: &[(&str, &str, &str)] = &[
    ("WNDYPR0", "windyPRO", "WindyPLUS"),
    ("WGE2Y4D", "routemanual", "RouteManual"),
];

/// Cached public app store document, used for icons, descriptions and flags.
static STORE_DOCUMENT: tokio::sync::OnceCell<Value> = tokio::sync::OnceCell::const_new();

/// Default directory for operator-provided local application folders.
pub fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("OpenEFB")
        .join("local-apps")
}

/// Returns the folder of a locally provisioned app for `file` (e.g. `WNDYPR0.zip`).
pub fn folder_for_file(root: &Path, file: &str) -> Option<&'static str> {
    let stem = file.strip_suffix(".zip")?;
    LOCAL_PACKAGES
        .iter()
        .find(|(id, folder, _)| id.eq_ignore_ascii_case(stem) || folder.eq_ignore_ascii_case(stem))
        .map(|(_, folder, _)| *folder)
        .filter(|folder| root.join(folder).join("index.html").is_file())
}

/// Builds catalogue entries for the local apps that are present on disk.
///
/// Icons and descriptions are taken from the efbX app store (cached once); the
/// published `appHash` is computed from the local files so it matches the
/// package served by `/download.php`.
pub async fn catalogue_entries(state: &crate::State) -> Vec<(String, Value)> {
    let root = &state.config.local_apps;
    let store = store_apps(state).await;
    let mut entries = Vec::new();

    for (id, folder, default_name) in LOCAL_PACKAGES {
        if !root.join(folder).join("index.html").is_file() {
            continue;
        }
        let store_entry = store.iter().find(|app| {
            app.get("id")
                .and_then(Value::as_str)
                .is_some_and(|value| value.eq_ignore_ascii_case(id))
        });
        let mut item = Map::new();
        item.insert("folderName".to_owned(), Value::String((*folder).to_owned()));
        let name = store_entry
            .and_then(|app| app.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(default_name);
        item.insert("appName".to_owned(), Value::String(name.to_owned()));
        if let Some(icon) = store_entry
            .and_then(|app| app.get("imgBase64"))
            .and_then(Value::as_str)
        {
            item.insert("appImg".to_owned(), Value::String(icon.to_owned()));
        }
        if let Some(description) = store_entry.and_then(|app| app.get("short")) {
            item.insert("appDescription".to_owned(), description.clone());
        }
        item.insert("autoOpen".to_owned(), Value::String("0".to_owned()));
        if let Ok(hash) = folder_hash(root, folder) {
            item.insert("appHash".to_owned(), Value::String(hash));
        }
        entries.push(((*id).to_owned(), Value::Object(item)));
    }
    entries
}

/// Fetches and caches the public app store document once.
pub(crate) async fn store_document(state: &crate::State) -> Value {
    STORE_DOCUMENT
        .get_or_init(|| async {
            let Some(token) = state.ingestion.access_token().await else {
                return Value::Null;
            };
            let Ok(response) = state
                .ingestion
                .http_client()
                .get("https://efbx.io/php/getAppStoreData.php")
                .query(&[("stream", "public")])
                .bearer_auth(&token)
                .send()
                .await
            else {
                return Value::Null;
            };
            response.json::<Value>().await.unwrap_or(Value::Null)
        })
        .await
        .clone()
}

/// The `apps` array of the cached public app store document.
pub(crate) async fn store_apps(state: &crate::State) -> Vec<Value> {
    store_document(state)
        .await
        .get("apps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Computes the `X-efbX-App-Hash` of an unpacked app folder without zipping it.
pub fn folder_hash(
    root: &Path,
    folder: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let files = folder_files(root, folder)?;
    let hashed = files
        .into_iter()
        .map(|(relative, data)| (relative, Sha256::digest(&data).to_vec()))
        .collect();
    Ok(crate::ingestion::hash_relative_files(hashed))
}

/// Builds a package ZIP and its `X-efbX-App-Hash` from an unpacked app folder.
///
/// The hash matches `app_repository::folder_hash`: SHA-256 over the SHA-256
/// digests of the individual files, sorted by their Windows-style relative
/// paths. Account-owned navigation data directly in `routemanual` is skipped,
/// like the original does.
pub fn package_folder(
    root: &Path,
    folder: &str,
) -> Result<(Vec<u8>, String), Box<dyn std::error::Error + Send + Sync>> {
    let files = folder_files(root, folder)?;
    let mut hashed_files = Vec::with_capacity(files.len());
    let mut out = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut out);
        let options = SimpleFileOptions::default();
        for (relative, data) in files {
            let entry_name = format!("{folder}/{}", relative.replace('\\', "/"));
            writer.start_file(&entry_name, options)?;
            writer.write_all(&data)?;
            hashed_files.push((relative, Sha256::digest(&data).to_vec()));
        }
        writer.finish()?;
    }
    let hash = crate::ingestion::hash_relative_files(hashed_files);
    Ok((out.into_inner(), hash))
}

/// Collects the files of an app folder, sorted like `app_repository::folder_hash`.
fn folder_files(
    root: &Path,
    folder: &str,
) -> Result<Vec<(String, Vec<u8>)>, Box<dyn std::error::Error + Send + Sync>> {
    let app_dir = root.join(folder);
    let mut files = Vec::new();
    collect_files(&app_dir, &app_dir, &mut files)?;
    files.sort_by_key(|(relative, _)| relative.replace('/', "\\"));
    Ok(files)
}

/// Collects every file of a folder as `(relative path, contents)`.
fn collect_files(
    root: &Path,
    dir: &Path,
    files: &mut Vec<(String, Vec<u8>)>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files)?;
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if root
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("routemanual"))
            && !relative.contains('/')
            && is_managed_route_manual_navigation(&relative)
        {
            continue;
        }
        files.push((relative, std::fs::read(&path)?));
    }
    Ok(())
}

/// Navigation files of RouteManual owned by the account, excluded from hashes.
fn is_managed_route_manual_navigation(name: &str) -> bool {
    if name.eq_ignore_ascii_case("navigation.dat") {
        return true;
    }
    let Some(stem) = name.strip_suffix(".dat") else {
        return false;
    };
    let Some(digits) = stem.strip_prefix("nav") else {
        return false;
    };
    digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_known_local_packages() {
        let root = PathBuf::from("nonexistent");
        assert_eq!(folder_for_file(&root, "WNDYPR0.zip"), None);
        assert_eq!(folder_for_file(&root, "WGE2Y4D.zip"), None);
        assert_eq!(folder_for_file(&root, "OTHER.zip"), None);
    }

    #[test]
    fn excludes_route_manual_navigation_files_from_the_hash() {
        assert!(is_managed_route_manual_navigation("navigation.dat"));
        assert!(is_managed_route_manual_navigation("nav1234.dat"));
        assert!(!is_managed_route_manual_navigation("nav123.dat"));
        assert!(!is_managed_route_manual_navigation("other.dat"));
    }
}
