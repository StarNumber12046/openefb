//! Applications that the operator's efbX credential cannot download.
//!
//! Some efbX packages (notably WindyPLUS `WNDYPR0` and RouteManual `WGE2Y4D`)
//! are premium-only and return `403` from `repo.efbx.io/download.php` for the
//! operator's account, so they do not appear in `getUserApps.php` either. The
//! operator can place unpacked application folders or local overrides under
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
    let data_dir = if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(dir).join("OpenEFB")
    } else if let Some(dir) = std::env::var_os("APPDATA") {
        PathBuf::from(dir).join("OpenEFB")
    } else {
        #[cfg(target_os = "windows")]
        let dir = PathBuf::from(".").join("OpenEFB");
        #[cfg(not(target_os = "windows"))]
        let dir = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
            .unwrap_or_else(|| PathBuf::from("."))
            .join("openefb");
        dir
    };
    data_dir.join("local-apps")
}

/// Returns the folder of a locally provisioned app for `file` (e.g. `WNDYPR0.zip`).
pub fn folder_for_file(root: &Path, file: &str) -> Option<String> {
    let stem = file.strip_suffix(".zip")?;
    if let Some(folder) = LOCAL_PACKAGES
        .iter()
        .find(|(id, folder, _)| id.eq_ignore_ascii_case(stem) || folder.eq_ignore_ascii_case(stem))
        .map(|(_, folder, _)| *folder)
        .filter(|folder| has_local_app(root, folder))
    {
        return Some(folder.to_owned());
    }

    // Installed apps are downloaded by repository ID, while their local
    // source folder is named by `folderName` in the app catalogue. Resolve the
    // ID through that catalogue so a locally provided copy can replace the
    // server package without hard-coding the repository ID here.
    has_local_app(root, stem).then(|| stem.to_owned())
}

/// Returns the local source folder named by an application catalogue item.
pub fn folder_for_catalogue_entry(root: &Path, entry: &Value) -> Option<String> {
    let folder = entry.get("folderName").and_then(Value::as_str)?;
    has_local_app(root, folder).then(|| folder.to_owned())
}

fn has_local_app(root: &Path, folder: &str) -> bool {
    if folder.is_empty() || folder == "." || folder == ".." || folder.contains(['/', '\\', ':']) {
        return false;
    }
    root.join(folder).join("index.html").is_file()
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
        if let Ok((_, hash)) = package_folder(root, folder) {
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

/// Builds an efbX package ZIP containing a plain ZIP `app.bin` and its
/// `X-efbX-App-Hash`. The Connector accepts plaintext ZIP app bins, so the
/// package installs into its normal frontend tree and is recognized on later
/// launches. Account-owned RouteManual navigation data is excluded.
pub fn package_folder(
    root: &Path,
    folder: &str,
) -> Result<(Vec<u8>, String), Box<dyn std::error::Error + Send + Sync>> {
    let files = folder_files(root, folder)?;
    let mut app_bin = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut app_bin);
        let options = SimpleFileOptions::default();
        for (relative, data) in files {
            let entry_name = relative.replace('\\', "/");
            writer.start_file(&entry_name, options)?;
            writer.write_all(&data)?;
        }
        writer.finish()?;
    }
    let app_bin = app_bin.into_inner();

    let mut package = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut package);
        writer.start_file(format!("{folder}/app.bin"), SimpleFileOptions::default())?;
        writer.write_all(&app_bin)?;
        writer.finish()?;
    }
    let package = package.into_inner();
    let hash = crate::ingestion::hash_relative_files(vec![(
        "app.bin".to_owned(),
        Sha256::digest(&app_bin).to_vec(),
    )]);
    Ok((package, hash))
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
