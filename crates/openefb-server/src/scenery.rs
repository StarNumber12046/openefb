//! The scenery that is installed in the simulators.
//!
//! The original connector scans the package folders of every simulator that
//! it finds and reports the scenery that the pilot may use. The scan reads
//! the `manifest.json` of every package, the `layout.json` of the package and
//! the `ContentHistory.json` of the package, so that the airports of the
//! scenery are known.
//!
//! The scan is cached, and `/scenery/installed/rescan` refreshes the cache.
//!
//! The sources are the decompiled `Program.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the snapshot at the line
//! 14086, the scan at the line 13771 and the routes of the connector at the
//! lines 27564 and 27589 of `WebServer.cs`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::Response;
use serde::Serialize;
use serde_json::Value;

use crate::installed_aircraft::{
    build_sim_directories_from_installs, distinct_ignore_case, file_name, full_path,
    load_msfs_directories_from_settings, ordinal_ignore_case_cmp,
    package_roots_from_sim_directories, PackageRoot, SimDirectories,
};
use crate::utc::format_utc;
use crate::AppState;

/// The codes of the airports that the original never accepts.
const INVALID_ICAOS: &[&str] = &[
    "ORBX", "TEST", "MISC", "VDGS", "BASE", "FVFR", "NODE", "NULL", "DOOR", "PMDG", "OPEN", "PAPA",
    "FSDT", "PARO", "BLUE", "DATA",
];

/// The codes of the airports that the original never reads from a layout.
const INVALID_LAYOUT_ICAOS: &[&str] = &["BGLX", "TEXT", "HTML", "JSON", "APTX"];

/// The folders of the packages that the original never reports.
fn is_skipped_folder(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("gsx-world-of-jetways")
        || lower == "bars-removals"
        || lower.starts_with("navigraph-nav")
}

/// An airport that the original found in a package of scenery.
#[derive(Debug, Clone, Serialize, Default)]
pub struct DetectedAirportInfo {
    #[serde(rename = "Icao")]
    pub icao: String,
    #[serde(rename = "ConfirmedIata")]
    pub confirmed_iata: Option<String>,
    #[serde(rename = "Name")]
    pub name: Option<String>,
    #[serde(rename = "Latitude")]
    pub latitude: Option<f64>,
    #[serde(rename = "Longitude")]
    pub longitude: Option<f64>,
    #[serde(rename = "CoordinatesConfirmed")]
    pub coordinates_confirmed: bool,
    #[serde(rename = "CoordinateSource")]
    pub coordinate_source: String,
}

/// A package of scenery that is installed.
#[derive(Debug, Clone, Serialize, Default)]
pub struct InstalledSceneryInfo {
    #[serde(rename = "FolderName")]
    pub folder_name: String,
    #[serde(rename = "PackageName")]
    pub package_name: String,
    #[serde(rename = "Title")]
    pub title: String,
    #[serde(rename = "Creator")]
    pub creator: String,
    #[serde(rename = "Version")]
    pub version: String,
    #[serde(rename = "ContentType")]
    pub content_type: String,
    #[serde(rename = "PackagePath")]
    pub package_path: String,
    #[serde(rename = "HasManifestJson")]
    pub has_manifest_json: bool,
    #[serde(rename = "HasLayoutJson")]
    pub has_layout_json: bool,
    #[serde(rename = "SourceFolderName")]
    pub source_folder_name: String,
    #[serde(rename = "SourceCommunityPath")]
    pub source_community_path: String,
    #[serde(rename = "SourceType")]
    pub source_type: String,
    #[serde(rename = "SourceSim")]
    pub source_sim: Vec<String>,
    #[serde(rename = "FoundInMsfs2020")]
    pub found_in_msfs2020: bool,
    #[serde(rename = "FoundInMsfs2024")]
    pub found_in_msfs2024: bool,
    #[serde(rename = "DetectedAirports")]
    pub detected_airports: std::collections::BTreeMap<String, DetectedAirportInfo>,
}

/// The information of a simulator that the original keeps.
#[derive(Debug, Clone, Serialize, Default)]
pub struct MsfsLaunchInfo {
    #[serde(rename = "Detected")]
    pub detected: bool,
    #[serde(rename = "Sim")]
    pub sim: String,
    #[serde(rename = "ExeName")]
    pub exe_name: String,
    #[serde(rename = "ExePath")]
    pub exe_path: Option<String>,
    #[serde(rename = "WorkingDirectory")]
    pub working_directory: Option<String>,
}

/// The directories of a simulator.
#[derive(Debug, Clone, Serialize, Default)]
pub struct MsfsSimDirectories {
    #[serde(rename = "UserCfgPaths")]
    pub user_cfg_paths: Vec<String>,
    #[serde(rename = "InstalledPackagesPaths")]
    pub installed_packages_paths: Vec<String>,
    #[serde(rename = "CommunityPaths")]
    pub community_paths: Vec<String>,
    #[serde(rename = "OfficialPaths")]
    pub official_paths: Vec<String>,
    #[serde(rename = "Launch")]
    pub launch: MsfsLaunchInfo,
}

/// The snapshot of the scenery that is installed.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledScenerySnapshot {
    #[serde(rename = "Success")]
    pub success: bool,
    #[serde(rename = "ScanSkipped")]
    pub scan_skipped: bool,
    #[serde(rename = "Reason")]
    pub reason: String,
    #[serde(rename = "UserCfgPath")]
    pub user_cfg_path: String,
    #[serde(rename = "InstalledPackagesPath")]
    pub installed_packages_path: String,
    #[serde(rename = "CommunityPath")]
    pub community_path: String,
    #[serde(rename = "ScannedAtUtc")]
    pub scanned_at_utc: Option<String>,
    #[serde(rename = "Count")]
    pub count: i64,
    #[serde(rename = "CommunityPaths")]
    pub community_paths: Vec<String>,
    #[serde(rename = "SimDirectories")]
    pub sim_directories: std::collections::BTreeMap<String, MsfsSimDirectories>,
    #[serde(rename = "Items")]
    pub items: Vec<InstalledSceneryInfo>,
}

impl Default for InstalledScenerySnapshot {
    fn default() -> Self {
        Self {
            success: false,
            scan_skipped: true,
            reason: "unknown".to_owned(),
            user_cfg_path: String::new(),
            installed_packages_path: String::new(),
            community_path: String::new(),
            scanned_at_utc: None,
            count: 0,
            community_paths: Vec::new(),
            sim_directories: std::collections::BTreeMap::new(),
            items: Vec::new(),
        }
    }
}

/// The cache of the scenery that is installed.
///
/// The original keeps the snapshot in a static field and refreshes it when
/// the pilot asks for it.
pub(crate) struct InstalledSceneryStore {
    snapshot: RwLock<InstalledScenerySnapshot>,
    scan_lock: Mutex<()>,
    settings_path: RwLock<PathBuf>,
}

impl InstalledSceneryStore {
    /// Builds a store that reads the simulator directories from the settings
    /// of the connector.
    pub(crate) fn new(settings_path: PathBuf) -> Self {
        Self {
            snapshot: RwLock::new(InstalledScenerySnapshot::default()),
            scan_lock: Mutex::new(()),
            settings_path: RwLock::new(settings_path),
        }
    }

    /// Selects the settings file that holds the simulator directories.
    pub(crate) fn set_settings_path(&self, settings_path: PathBuf) {
        if let Ok(mut current) = self.settings_path.write() {
            *current = settings_path;
        }
    }

    /// The current snapshot.
    pub(crate) fn snapshot(&self) -> InstalledScenerySnapshot {
        self.snapshot
            .read()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default()
    }

    /// Scans the package folders again and returns the new snapshot.
    pub(crate) fn rescan(&self) -> InstalledScenerySnapshot {
        let _guard = self.scan_lock.lock();
        let snapshot = self.scan();
        if let Ok(mut current) = self.snapshot.write() {
            *current = snapshot.clone();
        }
        snapshot
    }

    /// Runs the scan without publishing it.
    fn scan(&self) -> InstalledScenerySnapshot {
        let mut snapshot = InstalledScenerySnapshot::default();
        let settings_path = self
            .settings_path
            .read()
            .map(|path| path.clone())
            .unwrap_or_default();

        let directories = load_msfs_directories_from_settings(&settings_path)
            .unwrap_or_else(|| build_sim_directories_from_installs(&settings_path));
        snapshot.sim_directories = sim_directories_of(&directories);
        let roots = package_roots_from_sim_directories(&directories);
        apply_path_summary(&mut snapshot, &directories, &roots);

        if roots.is_empty() {
            snapshot.reason = "usercfg_not_found".to_owned();
            snapshot.scanned_at_utc = format_utc(Some(std::time::SystemTime::now()));
            return snapshot;
        }
        if !roots.iter().any(|root| Path::new(&root.full_path).is_dir()) {
            snapshot.reason = "package_folders_not_found".to_owned();
            snapshot.scanned_at_utc = format_utc(Some(std::time::SystemTime::now()));
            return snapshot;
        }

        let mut packages: Vec<(String, InstalledSceneryInfo)> = Vec::new();
        for root in &roots {
            if !Path::new(&root.full_path).is_dir() {
                continue;
            }
            let entries = match std::fs::read_dir(&root.full_path) {
                Ok(entries) => entries,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        path = %root.full_path,
                        "the root of the scenery could not be read"
                    );
                    continue;
                }
            };
            let mut directories: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.path())
                .collect();
            directories.sort_by(|left, right| {
                ordinal_ignore_case_cmp(&file_name(left), &file_name(right))
            });

            for directory in directories {
                let Some(package) = scan_package(&directory, root) else {
                    continue;
                };
                merge_package(&mut packages, package);
            }
        }

        snapshot.items = packages.into_iter().map(|(_, item)| item).collect();
        snapshot.items.sort_by(|left, right| {
            let left_both = left.found_in_msfs2020 && left.found_in_msfs2024;
            let right_both = right.found_in_msfs2020 && right.found_in_msfs2024;
            right_both
                .cmp(&left_both)
                .then_with(|| ordinal_ignore_case_cmp(&left.creator, &right.creator))
                .then_with(|| ordinal_ignore_case_cmp(&left.title, &right.title))
                .then_with(|| ordinal_ignore_case_cmp(&left.folder_name, &right.folder_name))
        });
        snapshot.count = snapshot.items.len() as i64;
        snapshot.scanned_at_utc = format_utc(Some(std::time::SystemTime::now()));
        snapshot.success = true;
        snapshot.scan_skipped = false;
        snapshot.reason = "ok".to_owned();
        snapshot
    }
}

/// The directories of the simulators, as the original publishes them.
fn sim_directories_of(
    directories: &[(String, String, SimDirectories)],
) -> std::collections::BTreeMap<String, MsfsSimDirectories> {
    let mut result = std::collections::BTreeMap::new();
    for (key, sim, directories) in directories {
        result.insert(
            key.clone(),
            MsfsSimDirectories {
                user_cfg_paths: directories.user_cfg_paths.clone(),
                installed_packages_paths: directories.installed_packages_paths.clone(),
                community_paths: directories.community_paths.clone(),
                official_paths: directories.official_paths.clone(),
                launch: MsfsLaunchInfo {
                    detected: false,
                    sim: sim.clone(),
                    exe_name: String::new(),
                    exe_path: None,
                    working_directory: None,
                },
            },
        );
    }
    result
}

/// Writes the paths of the snapshot, like the original does.
fn apply_path_summary(
    snapshot: &mut InstalledScenerySnapshot,
    directories: &[(String, String, SimDirectories)],
    roots: &[PackageRoot],
) {
    snapshot.user_cfg_path = directories
        .iter()
        .flat_map(|(_, _, directories)| directories.user_cfg_paths.clone())
        .filter(|path| !path.trim().is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .fold(Vec::new(), |mut paths, path| {
            if !paths
                .iter()
                .any(|entry: &String| entry.eq_ignore_ascii_case(&path))
            {
                paths.push(path);
            }
            paths
        })
        .join(" | ");
    snapshot.installed_packages_path = directories
        .iter()
        .flat_map(|(_, _, directories)| directories.installed_packages_paths.clone())
        .filter(|path| !path.trim().is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .fold(Vec::new(), |mut paths, path| {
            if !paths
                .iter()
                .any(|entry: &String| entry.eq_ignore_ascii_case(&path))
            {
                paths.push(path);
            }
            paths
        })
        .join(" | ");
    snapshot.community_paths = distinct_ignore_case(
        roots
            .iter()
            .filter(|root| root.source_bucket.eq_ignore_ascii_case("Community"))
            .map(|root| root.full_path.clone()),
    );
    snapshot.community_path = snapshot
        .community_paths
        .first()
        .cloned()
        .unwrap_or_default();
}

/// Reads a package of scenery.
fn scan_package(directory: &Path, root: &PackageRoot) -> Option<InstalledSceneryInfo> {
    let folder_name = file_name(directory);
    if is_skipped_folder(&folder_name) {
        return None;
    }
    let manifest_path = directory.join("manifest.json");
    if !manifest_path.is_file() {
        return None;
    }
    let layout_path = directory.join("layout.json");
    let bytes = std::fs::read(&manifest_path).ok()?;
    let manifest: Value = serde_json::from_slice(&bytes).ok()?;

    let package_name = crate::installed_aircraft::json_string(&manifest, "package_name")
        .unwrap_or_else(|| folder_name.clone());
    if is_skipped_folder(&package_name) {
        return None;
    }
    let content_type =
        crate::installed_aircraft::json_string(&manifest, "content_type").unwrap_or_default();
    // The original only reports the packages that hold scenery.
    if !content_type.eq_ignore_ascii_case("SCENERY") {
        return None;
    }

    let mut info = InstalledSceneryInfo {
        folder_name: folder_name.clone(),
        package_name: package_name.clone(),
        title: crate::installed_aircraft::json_string(&manifest, "title")
            .unwrap_or_else(|| folder_name.clone()),
        creator: crate::installed_aircraft::json_string(&manifest, "creator").unwrap_or_default(),
        version: crate::installed_aircraft::json_string(&manifest, "package_version")
            .unwrap_or_default(),
        content_type,
        package_path: full_path(directory),
        has_manifest_json: true,
        has_layout_json: layout_path.is_file(),
        source_folder_name: root.source_type.clone(),
        source_community_path: root.full_path.clone(),
        source_type: root.source_type.clone(),
        source_sim: vec![root.sim.clone()],
        ..InstalledSceneryInfo::default()
    };
    if root.sim.eq_ignore_ascii_case("MSFS2020") {
        info.found_in_msfs2020 = true;
    }
    if root.sim.eq_ignore_ascii_case("MSFS2024") {
        info.found_in_msfs2024 = true;
    }

    let mut airports = detect_airports_from_content_history(directory, &package_name);
    if airports.is_empty() && info.has_layout_json {
        for icao in detect_icaos_from_layout(&layout_path) {
            airports
                .entry(icao.clone())
                .or_insert_with(|| DetectedAirportInfo {
                    icao,
                    ..DetectedAirportInfo::default()
                });
        }
    }
    info.detected_airports = airports;
    Some(info)
}

/// Adds a package of scenery to the collected packages.
///
/// The original keeps one entry for every name of a package, and it joins the
/// simulators in which the package was found.
fn merge_package(packages: &mut Vec<(String, InstalledSceneryInfo)>, info: InstalledSceneryInfo) {
    if let Some((_, existing)) = packages
        .iter_mut()
        .find(|(key, _)| key.eq_ignore_ascii_case(&info.package_name))
    {
        for sim in &info.source_sim {
            if !existing
                .source_sim
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(sim))
            {
                existing.source_sim.push(sim.clone());
            }
        }
        if !existing.source_type.eq_ignore_ascii_case(&info.source_type) {
            let mut types = split_types(&existing.source_type);
            for entry in split_types(&info.source_type) {
                if !types.iter().any(|known| known.eq_ignore_ascii_case(&entry)) {
                    types.push(entry);
                }
            }
            existing.source_type = types.join("/");
        }
        for (icao, airport) in info.detected_airports {
            existing.detected_airports.entry(icao).or_insert(airport);
        }
        if existing.found_in_msfs2020 || info.found_in_msfs2020 {
            existing.found_in_msfs2020 = true;
        }
        if existing.found_in_msfs2024 || info.found_in_msfs2024 {
            existing.found_in_msfs2024 = true;
        }
        return;
    }
    packages.push((info.package_name.clone(), info));
}

/// The kinds of the sources of a package, without the empty ones.
fn split_types(value: &str) -> Vec<String> {
    value
        .split('/')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The airports that the history of the content of a package names.
fn detect_airports_from_content_history(
    directory: &Path,
    package_name: &str,
) -> std::collections::BTreeMap<String, DetectedAirportInfo> {
    let mut result = std::collections::BTreeMap::new();
    let path = directory
        .join("ContentInfo")
        .join(package_name)
        .join("ContentHistory.json");
    let Ok(bytes) = std::fs::read(&path) else {
        return result;
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return result;
    };
    let Some(items) = document.get("items").and_then(Value::as_array) else {
        return result;
    };
    for item in items {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if !kind.eq_ignore_ascii_case("Airport") {
            continue;
        }
        let Some(icao) = item.get("content").and_then(Value::as_str) else {
            continue;
        };
        let icao = icao.trim().to_ascii_uppercase();
        if !looks_like_icao(&icao) || result.contains_key(&icao) {
            continue;
        }
        result.insert(
            icao.clone(),
            DetectedAirportInfo {
                icao,
                ..DetectedAirportInfo::default()
            },
        );
    }
    result
}

/// The airports that the layout of a package names.
fn detect_icaos_from_layout(layout_path: &Path) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let Ok(bytes) = std::fs::read(layout_path) else {
        return found;
    };
    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return found;
    };
    let Some(content) = document.get("content").and_then(Value::as_array) else {
        return found;
    };
    for item in content {
        let Some(path) = item.get("path").and_then(Value::as_str) else {
            continue;
        };
        let path = path.to_ascii_uppercase();
        if !path.contains("AIRPORT")
            && !path.contains("APX")
            && !path.contains("ICAO")
            && !path.contains("FACILITY")
            && !path.ends_with(".XML")
        {
            continue;
        }
        for code in words_of_four_letters(&path) {
            if !looks_like_icao(&code) {
                continue;
            }
            if INVALID_LAYOUT_ICAOS
                .iter()
                .any(|invalid| invalid.eq_ignore_ascii_case(&code))
            {
                continue;
            }
            if !found.iter().any(|entry| entry.eq_ignore_ascii_case(&code)) {
                found.push(code);
            }
        }
    }
    found.sort();
    found
}

/// The words of four letters of a text, like the original finds them.
fn words_of_four_letters(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = String::new();
    for character in text.chars() {
        if character.is_ascii_alphabetic() {
            current.push(character);
            continue;
        }
        if current.len() == 4 {
            result.push(std::mem::take(&mut current));
        } else {
            current.clear();
        }
    }
    if current.len() == 4 {
        result.push(current);
    }
    result
}

/// Whether a code is the code of an airport, like the original decides.
fn looks_like_icao(ident: &str) -> bool {
    if ident.len() != 4
        || !ident
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return false;
    }
    !INVALID_ICAOS
        .iter()
        .any(|invalid| invalid.eq_ignore_ascii_case(ident))
}

/// Answers `GET /scenery/installed` and `GET /scenery/installed/rescan`.
///
/// The rescan refreshes the cache of the scenery before it answers.
pub(crate) async fn installed(
    State(state): State<AppState>,
    method: Method,
    rescan: bool,
) -> Response {
    if method == Method::POST {
        return crate::frontend_api::not_implemented_post_endpoint(if rescan {
            "/scenery/installed/rescan"
        } else {
            "/scenery/installed"
        });
    }

    let snapshot = if rescan {
        state.installed_scenery.rescan()
    } else {
        state.installed_scenery.snapshot()
    };
    let body = serde_json::to_vec(&snapshot).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(axum::body::Body::from(body));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    );
    response
}
