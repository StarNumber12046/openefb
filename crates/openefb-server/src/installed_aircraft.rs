//! The discovery of the installed aircraft of Microsoft Flight Simulator.
//!
//! The original connector scans the package folders of every simulator it
//! finds and reports the aircraft that the user can select. The scan reads
//! the `manifest.json` of every package, the `layout.json` of the package
//! and the `aircraft.cfg` of every aircraft folder.
//!
//! The scan is cached, and `/aircraft/installed/rescan` refreshes the cache.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;

use crate::utc::format_utc;
use crate::AppState;

/// A variant of an installed aircraft.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct InstalledAircraftVariant {
    /// The title of the variant.
    #[serde(rename = "Title")]
    pub title: String,
    /// The type of the user interface of the variant.
    #[serde(rename = "UiType")]
    pub ui_type: String,
    /// The variation of the user interface of the variant.
    #[serde(rename = "UiVariation")]
    pub ui_variation: String,
}

/// An installed aircraft.
#[derive(Debug, Clone, Serialize, Default)]
pub struct InstalledAircraftInfo {
    /// The name of the package folder.
    #[serde(rename = "FolderName")]
    pub folder_name: String,
    /// The name of the aircraft folder, in lower case.
    #[serde(rename = "AircraftFolder")]
    pub aircraft_folder: String,
    /// The titles of the variants of the aircraft.
    #[serde(rename = "AircraftTitles")]
    pub aircraft_titles: Vec<String>,
    /// The title of the aircraft.
    #[serde(rename = "Title")]
    pub title: String,
    /// The creator of the package.
    #[serde(rename = "Creator")]
    pub creator: String,
    /// The path of the package.
    #[serde(rename = "PackagePath")]
    pub package_path: String,
    /// Either `Community` or `Official`.
    #[serde(rename = "SourceType")]
    pub source_type: String,
    /// The simulators that hold the package.
    #[serde(rename = "SourceSim")]
    pub source_sim: Vec<String>,
    /// The variants of the aircraft.
    #[serde(rename = "Variants")]
    pub variants: Vec<InstalledAircraftVariant>,
}

/// The result of a scan of the installed aircraft.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledAircraftSnapshot {
    /// Whether the scan ran without an error.
    #[serde(rename = "Success")]
    pub success: bool,
    /// Whether no package folder was found at all.
    #[serde(rename = "ScanSkipped")]
    pub scan_skipped: bool,
    /// The reason of the result.
    #[serde(rename = "Reason")]
    pub reason: String,
    /// The moment of the scan.
    #[serde(rename = "ScannedAtUtc")]
    pub scanned_at_utc: Option<String>,
    /// The number of the aircraft.
    #[serde(rename = "Count")]
    pub count: i64,
    /// The community package folders.
    #[serde(rename = "CommunityPaths")]
    pub community_paths: Vec<String>,
    /// The official package folders.
    #[serde(rename = "OfficialPaths")]
    pub official_paths: Vec<String>,
    /// The aircraft that were found.
    #[serde(rename = "Items")]
    pub items: Vec<InstalledAircraftInfo>,
}

impl Default for InstalledAircraftSnapshot {
    fn default() -> Self {
        Self {
            success: false,
            scan_skipped: true,
            reason: "not_scanned_yet".to_owned(),
            scanned_at_utc: None,
            count: 0,
            community_paths: Vec::new(),
            official_paths: Vec::new(),
            items: Vec::new(),
        }
    }
}

/// The cache of the installed aircraft.
pub struct InstalledAircraftStore {
    snapshot: RwLock<InstalledAircraftSnapshot>,
    scan_lock: Mutex<()>,
    settings_path: RwLock<PathBuf>,
}

impl InstalledAircraftStore {
    /// Builds a store that reads the simulator directories from the settings
    /// of the connector.
    pub fn new(settings_path: PathBuf) -> Self {
        Self {
            snapshot: RwLock::new(InstalledAircraftSnapshot::default()),
            scan_lock: Mutex::new(()),
            settings_path: RwLock::new(settings_path),
        }
    }

    /// Selects the settings file that holds the simulator directories.
    pub fn set_settings_path(&self, settings_path: PathBuf) {
        if let Ok(mut current) = self.settings_path.write() {
            *current = settings_path;
        }
    }

    /// The current snapshot.
    pub fn snapshot(&self) -> InstalledAircraftSnapshot {
        self.snapshot
            .read()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_default()
    }

    /// Scans the package folders again and returns the new snapshot.
    pub fn rescan(&self) -> InstalledAircraftSnapshot {
        let _guard = self.scan_lock.lock();
        let snapshot = self.scan();
        if let Ok(mut current) = self.snapshot.write() {
            *current = snapshot.clone();
        }
        snapshot
    }

    /// Runs the scan without publishing it.
    fn scan(&self) -> InstalledAircraftSnapshot {
        let mut snapshot = InstalledAircraftSnapshot {
            scanned_at_utc: format_utc(Some(std::time::SystemTime::now())),
            ..InstalledAircraftSnapshot::default()
        };

        let settings_path = self
            .settings_path
            .read()
            .map(|path| path.clone())
            .unwrap_or_default();
        let directories = load_msfs_directories_from_settings(&settings_path)
            .unwrap_or_else(|| build_sim_directories_from_installs(&settings_path));
        let roots = package_roots_from_sim_directories(&directories);

        snapshot.community_paths = distinct_ignore_case(
            roots
                .iter()
                .filter(|root| root.source_bucket.eq_ignore_ascii_case("Community"))
                .map(|root| root.full_path.clone()),
        );
        snapshot.official_paths = distinct_ignore_case(
            roots
                .iter()
                .filter(|root| root.source_bucket.eq_ignore_ascii_case("Official"))
                .map(|root| root.full_path.clone()),
        );

        let mut packages: Vec<(String, InstalledAircraftInfo)> = Vec::new();
        let mut scanned_root = false;
        let mut had_errors = false;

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
                        "the installed aircraft root could not be read"
                    );
                    had_errors = true;
                    continue;
                }
            };
            scanned_root = true;

            let mut directories: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.path())
                .collect();
            directories.sort_by(|left, right| {
                ordinal_ignore_case_cmp(&file_name(left), &file_name(right))
            });

            for directory in directories {
                match scan_package(&directory) {
                    Ok(package) => {
                        merge_package(
                            &mut packages,
                            &root.sim,
                            &root.source_type,
                            &directory,
                            package,
                        );
                    }
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            path = %directory.display(),
                            "the manifest of the package could not be read"
                        );
                        had_errors = true;
                    }
                }
            }
        }

        snapshot.items = packages.into_iter().map(|(_, item)| item).collect();
        snapshot.items.sort_by(|left, right| {
            ordinal_ignore_case_cmp(&left.title, &right.title)
                .then_with(|| ordinal_ignore_case_cmp(&left.package_path, &right.package_path))
        });
        snapshot.count = snapshot.items.len() as i64;
        snapshot.scan_skipped = !scanned_root;
        snapshot.success = scanned_root && !had_errors;
        snapshot.reason = if had_errors {
            "scan_partial_failure".to_owned()
        } else if scanned_root {
            "ok".to_owned()
        } else {
            "package_folders_not_found".to_owned()
        };
        snapshot.scanned_at_utc = format_utc(Some(std::time::SystemTime::now()));
        snapshot
    }
}

/// A package that was read from a package folder.
struct ScannedPackage {
    creator: String,
    package_path: String,
    folder_name: String,
    aircraft: Vec<DiscoveredAircraft>,
}

impl ScannedPackage {
    /// A package that holds no aircraft.
    fn empty() -> Self {
        Self {
            creator: String::new(),
            package_path: String::new(),
            folder_name: String::new(),
            aircraft: Vec::new(),
        }
    }
}

/// An aircraft folder of a package.
struct DiscoveredAircraft {
    aircraft_folder: String,
    display_title: String,
    variants: Vec<InstalledAircraftVariant>,
}

/// Reads the manifest and the aircraft folders of a package.
fn scan_package(directory: &Path) -> std::io::Result<ScannedPackage> {
    let manifest_path = directory.join("manifest.json");
    if !manifest_path.is_file() {
        // The original skips a package without a manifest without reporting
        // an error.
        return Ok(ScannedPackage::empty());
    }

    let bytes = std::fs::read(&manifest_path)?;
    let manifest: Value = serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()))?;

    let content_type = json_string(&manifest, "content_type")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if !content_type.eq_ignore_ascii_case("AIRCRAFT") {
        return Ok(ScannedPackage::empty());
    }

    let package_title = json_string(&manifest, "title").unwrap_or_default();
    let creator = json_string(&manifest, "creator")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let package_path = full_path(directory);
    let folder_name = file_name(directory);
    let aircraft = discover_installed_aircraft_folders(directory, &package_title);

    Ok(ScannedPackage {
        creator,
        package_path,
        folder_name,
        aircraft,
    })
}

/// Adds the aircraft of a package to the collected packages.
fn merge_package(
    packages: &mut Vec<(String, InstalledAircraftInfo)>,
    sim: &str,
    source_type: &str,
    directory: &Path,
    package: ScannedPackage,
) {
    for aircraft in package.aircraft {
        let key = format!("{sim}|{}", aircraft.aircraft_folder);
        if let Some((_, existing)) = packages
            .iter_mut()
            .find(|(existing_key, _)| existing_key.eq_ignore_ascii_case(&key))
        {
            if !existing
                .source_sim
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(sim))
            {
                existing.source_sim.push(sim.to_owned());
            }
            for variant in aircraft.variants {
                let known = existing.variants.iter().any(|current| {
                    current.title.eq_ignore_ascii_case(&variant.title)
                        && current.ui_type.eq_ignore_ascii_case(&variant.ui_type)
                        && current
                            .ui_variation
                            .eq_ignore_ascii_case(&variant.ui_variation)
                });
                if !known {
                    existing.variants.push(variant);
                }
            }
            existing.aircraft_titles = variant_titles(&existing.variants);
            existing.title = group_title(&existing.variants, &existing.title);
            if source_type.eq_ignore_ascii_case("Community")
                && !existing.source_type.eq_ignore_ascii_case("Community")
            {
                existing.folder_name = package.folder_name.clone();
                existing.creator = package.creator.clone();
                existing.package_path = package.package_path.clone();
                existing.source_type = source_type.to_owned();
            }
            continue;
        }

        packages.push((
            key,
            InstalledAircraftInfo {
                folder_name: package.folder_name.clone(),
                aircraft_folder: aircraft.aircraft_folder.clone(),
                aircraft_titles: variant_titles(&aircraft.variants),
                title: aircraft.display_title.clone(),
                creator: package.creator.clone(),
                package_path: package.package_path.clone(),
                source_type: source_type.to_owned(),
                source_sim: vec![sim.to_owned()],
                variants: aircraft.variants.clone(),
            },
        ));
    }

    // The folder name of the package is only used when the package holds an
    // aircraft, so the directory is only read for the log.
    let _ = directory;
}

/// The titles of the variants, without the empty ones.
fn variant_titles(variants: &[InstalledAircraftVariant]) -> Vec<String> {
    distinct_ignore_case(
        variants
            .iter()
            .map(|variant| variant.title.clone())
            .filter(|title| !title.trim().is_empty()),
    )
}

/// The files of an aircraft folder that the scan found.
#[derive(Default)]
struct AircraftFolderFiles {
    folder: String,
    has_aircraft_cfg: bool,
    has_panel_cfg: bool,
}

/// Finds the aircraft folders of a package.
///
/// The original reads the `layout.json` of the package and the
/// `SimObjects/Airplanes` folder of the package.
fn discover_installed_aircraft_folders(
    package_path: &Path,
    package_title: &str,
) -> Vec<DiscoveredAircraft> {
    let mut folders: Vec<AircraftFolderFiles> = Vec::new();

    let layout_path = package_path.join("layout.json");
    if layout_path.is_file() {
        match std::fs::read(&layout_path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())
            }) {
            Ok(layout) => {
                if let Some(Value::Array(content)) = layout.get("content") {
                    for item in content {
                        if let Some(path) = json_string(item, "path") {
                            record_aircraft_path(&mut folders, &path);
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %layout_path.display(),
                    "the layout of the package could not be read"
                );
            }
        }
    }

    let airplanes_path = package_path.join("SimObjects").join("Airplanes");
    if airplanes_path.is_dir() {
        let mut entries: Vec<PathBuf> = match std::fs::read_dir(&airplanes_path) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.path())
                .collect(),
            Err(_) => Vec::new(),
        };
        entries.sort_by(|left, right| ordinal_ignore_case_cmp(&file_name(left), &file_name(right)));
        for entry in entries {
            let folder = file_name(&entry);
            if entry.join("aircraft.cfg").is_file() {
                record_aircraft_path(
                    &mut folders,
                    &format!("SimObjects/Airplanes/{folder}/aircraft.cfg"),
                );
            }
            if has_panel_cfg(&entry) {
                record_aircraft_path(
                    &mut folders,
                    &format!("SimObjects/Airplanes/{folder}/panel.cfg"),
                );
            }
        }
    }

    folders.sort_by(|left, right| ordinal_ignore_case_cmp(&left.folder, &right.folder));

    let mut result = Vec::new();
    for files in &folders {
        if !files.has_aircraft_cfg {
            continue;
        }
        let cfg_path = airplanes_path.join(&files.folder).join("aircraft.cfg");
        let mut user_selectable = None;
        let mut variants = Vec::new();
        if cfg_path.is_file() {
            read_installed_aircraft_cfg(&cfg_path, &mut user_selectable, &mut variants);
        }
        let selectable =
            user_selectable != Some(false) && (user_selectable.is_some() || files.has_panel_cfg);
        if !selectable {
            continue;
        }
        result.push(DiscoveredAircraft {
            aircraft_folder: files.folder.to_lowercase(),
            display_title: group_title(&variants, package_title),
            variants,
        });
    }

    result
}

/// Whether an aircraft folder holds a panel configuration.
fn has_panel_cfg(folder: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.to_ascii_lowercase().starts_with("panel") {
            return false;
        }
        if !name.to_ascii_lowercase().ends_with(".cfg") {
            return false;
        }
        entry.path().is_file()
    })
}

/// Records a path of the layout of a package.
///
/// The original only accepts a path that points at an `aircraft.cfg` or at a
/// `panel.cfg` of an aircraft folder.
fn record_aircraft_path(folders: &mut Vec<AircraftFolderFiles>, raw_path: &str) {
    if raw_path.trim().is_empty() {
        return;
    }

    let normalized = raw_path.replace('\\', "/");
    let normalized = normalized.trim_start_matches('/');
    const MARKER: &str = "simobjects/airplanes/";

    // The original matches the marker without regard to case, but it keeps
    // the case of the name of the folder. The search also accepts a later
    // marker when the first one does not point at a configuration file.
    let mut search_from = 0usize;
    while let Some(offset) = find_marker(normalized, MARKER, search_from) {
        let start = search_from + offset;
        search_from = start + MARKER.len();
        // The marker has to start a path segment.
        if start > 0 && normalized.as_bytes()[start - 1] != b'/' {
            continue;
        }
        let rest = &normalized[start + MARKER.len()..];
        let Some(separator) = rest.find('/') else {
            continue;
        };
        let file = &rest[separator + 1..];
        let lower_file = file.to_ascii_lowercase();
        let is_aircraft = lower_file == "aircraft.cfg";
        let is_panel = lower_file == "panel.cfg"
            || (lower_file.starts_with("panel.") && lower_file.ends_with(".cfg"));
        if !is_aircraft && !is_panel {
            continue;
        }

        // The original only accepts the first match of the pattern, so a
        // folder that is `.` or `..` rejects the whole path.
        let folder = rest[..separator].trim();
        if folder.is_empty() || folder == "." || folder == ".." {
            return;
        }

        let existing = folders
            .iter_mut()
            .find(|entry| entry.folder.eq_ignore_ascii_case(folder));
        match existing {
            Some(entry) => {
                if is_aircraft {
                    entry.has_aircraft_cfg = true;
                } else {
                    entry.has_panel_cfg = true;
                }
            }
            None => folders.push(AircraftFolderFiles {
                folder: folder.to_owned(),
                has_aircraft_cfg: is_aircraft,
                has_panel_cfg: is_panel,
            }),
        }
        return;
    }
}

/// Finds a marker in a path, without regard to case.
fn find_marker(text: &str, marker: &str, from: usize) -> Option<usize> {
    let lower_text = text.to_ascii_lowercase();
    let lower_marker = marker.to_ascii_lowercase();
    if from >= lower_text.len() {
        return None;
    }
    lower_text[from..]
        .find(&lower_marker)
        .map(|offset| offset + from)
}

/// Reads the variants of an aircraft configuration.
///
/// The original reads every `[fltsim.*]` section of the file and keeps the
/// sections that the user can select.
fn read_installed_aircraft_cfg(
    cfg_path: &Path,
    user_selectable: &mut Option<bool>,
    variants: &mut Vec<InstalledAircraftVariant>,
) {
    *user_selectable = None;
    variants.clear();

    let Ok(text) = std::fs::read_to_string(cfg_path) else {
        return;
    };

    let mut in_variation = false;
    let mut saw_variation = false;
    let mut variation_selectable = true;
    let mut variation_title = String::new();
    let mut variation_ui_type = String::new();
    let mut variation_ui_variation = String::new();
    let mut any_selectable = false;

    for raw_line in text.lines() {
        let line = strip_cfg_comment(raw_line).trim().to_owned();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
            complete_variation(
                in_variation,
                &mut saw_variation,
                &mut any_selectable,
                variation_selectable,
                &variation_title,
                &variation_ui_type,
                &variation_ui_variation,
                variants,
            );
            let section = line[1..line.len() - 1].trim();
            in_variation = section.to_ascii_lowercase().starts_with("fltsim.");
            variation_selectable = true;
            variation_title = String::new();
            variation_ui_type = String::new();
            variation_ui_variation = String::new();
            continue;
        }

        if !in_variation {
            continue;
        }
        let Some(separator) = line.find('=') else {
            continue;
        };
        if separator == 0 {
            continue;
        }
        let key = line[..separator].trim();
        let value = line[separator + 1..].trim().trim_matches('"');
        if key.eq_ignore_ascii_case("isUserSelectable") {
            variation_selectable = !(value.eq_ignore_ascii_case("0")
                || value.eq_ignore_ascii_case("false")
                || value.eq_ignore_ascii_case("no"));
        } else if key.eq_ignore_ascii_case("title") {
            variation_title = value.to_owned();
        } else if key.eq_ignore_ascii_case("ui_type") {
            variation_ui_type = value.to_owned();
        } else if key.eq_ignore_ascii_case("ui_variation") {
            variation_ui_variation = value.to_owned();
        }
    }

    complete_variation(
        in_variation,
        &mut saw_variation,
        &mut any_selectable,
        variation_selectable,
        &variation_title,
        &variation_ui_type,
        &variation_ui_variation,
        variants,
    );

    *user_selectable = if saw_variation {
        Some(any_selectable)
    } else {
        None
    };
}

/// Adds a finished variation to the collected variants.
#[allow(clippy::too_many_arguments)]
fn complete_variation(
    in_variation: bool,
    saw_variation: &mut bool,
    any_selectable: &mut bool,
    variation_selectable: bool,
    title: &str,
    ui_type: &str,
    ui_variation: &str,
    variants: &mut Vec<InstalledAircraftVariant>,
) {
    if !in_variation {
        return;
    }
    *saw_variation = true;
    if !variation_selectable {
        return;
    }
    *any_selectable = true;
    variants.push(InstalledAircraftVariant {
        title: title.to_owned(),
        ui_type: ui_type.to_owned(),
        ui_variation: ui_variation.to_owned(),
    });
}

/// Removes the comment of a line of an aircraft configuration.
///
/// A semicolon or a hash starts a comment, unless it is inside a quoted
/// string.
fn strip_cfg_comment(line: &str) -> &str {
    let mut quoted = false;
    for (index, character) in line.char_indices() {
        if character == '"' {
            quoted = !quoted;
        }
        if !quoted && (character == ';' || character == '#') {
            return &line[..index];
        }
    }
    line
}

/// The title of a group of variants.
///
/// The original prefers the type of the user interface over the title of the
/// variant and falls back to the title of the package when the variants do
/// not share a common prefix.
fn group_title(variants: &[InstalledAircraftVariant], package_title: &str) -> String {
    let names = distinct_ignore_case(
        variants
            .iter()
            .map(|variant| {
                let ui_type = variant.ui_type.trim();
                let candidate =
                    if !ui_type.is_empty() && !ui_type.to_ascii_lowercase().starts_with("tt:") {
                        variant.ui_type.as_str()
                    } else {
                        variant.title.as_str()
                    };
                candidate.trim().to_owned()
            })
            .filter(|name| !name.is_empty()),
    );

    if names.is_empty() {
        return package_title.to_owned();
    }
    if names.len() == 1 {
        return names[0].clone();
    }

    let grouped = distinct_ignore_case(
        names
            .iter()
            .map(|name| strip_trailing_parenthetical(name))
            .collect::<Vec<_>>()
            .into_iter(),
    );
    if grouped.len() == 1 {
        return grouped[0].clone();
    }

    let mut prefix = grouped[0].clone();
    for name in grouped.iter().skip(1) {
        let left: Vec<char> = prefix.chars().collect();
        let right: Vec<char> = name.chars().collect();
        let length = left.len().min(right.len());
        let mut index = 0;
        while index < length && upper_char(left[index]) == upper_char(right[index]) {
            index += 1;
        }
        prefix = left[..index].iter().collect();
        if prefix.is_empty() {
            break;
        }
    }
    let prefix = prefix.trim_end_matches([' ', '-', '/', '(', '[', '{']);
    if prefix.chars().count() < 3 {
        return package_title.to_owned();
    }
    prefix.to_owned()
}

/// Removes a trailing parenthetical of a name.
///
/// The original removes a bracketed suffix that follows the name, so that
/// `PMDG 737 (winglets)` becomes `PMDG 737`.
fn strip_trailing_parenthetical(name: &str) -> String {
    // The original removes the suffix `\s+\([^()]*\)\s*$` of the name and
    // trims the result.
    let trimmed = name.trim();
    let Some(close) = trimmed.rfind(')') else {
        return trimmed.to_owned();
    };
    // The parenthetical has to end the name.
    if close + 1 != trimmed.len() {
        return trimmed.to_owned();
    }
    let head = &trimmed[..close];
    let Some(open) = head.rfind('(') else {
        return trimmed.to_owned();
    };
    let inner = &head[open + 1..];
    if inner.contains('(') || inner.contains(')') {
        return trimmed.to_owned();
    }
    // The opening parenthesis has to follow whitespace.
    let before = &head[..open];
    if before.is_empty() || !before.ends_with(char::is_whitespace) {
        return trimmed.to_owned();
    }
    before.trim().to_owned()
}

/// The simulator directories of the connector.
#[derive(Debug, Clone, Default)]
pub(crate) struct SimDirectories {
    pub(crate) user_cfg_paths: Vec<String>,
    pub(crate) installed_packages_paths: Vec<String>,
    pub(crate) community_paths: Vec<String>,
    pub(crate) official_paths: Vec<String>,
}

/// A package folder of a simulator.
#[derive(Debug, Clone)]
pub(crate) struct PackageRoot {
    pub(crate) sim: String,
    pub(crate) full_path: String,
    pub(crate) source_type: String,
    pub(crate) source_bucket: String,
}

/// Reads the simulator directories of the settings of the connector.
pub(crate) fn load_msfs_directories_from_settings(
    settings_path: &Path,
) -> Option<Vec<(String, String, SimDirectories)>> {
    let bytes = std::fs::read(settings_path).ok()?;
    let settings: Value = serde_json::from_slice(&bytes).ok()?;

    let root = settings.get("root")?;
    if !root.is_object() {
        return None;
    }
    let user_id = root.get("loggedInUserID")?.as_str()?;
    if user_id.trim().is_empty() {
        return None;
    }
    let user = settings.get(user_id)?;
    if !user.is_object() {
        return None;
    }
    let index = user.get("index")?;
    if !index.is_object() {
        return None;
    }
    let directories = index.get("msfsDirectories")?;
    if !directories.is_object() {
        return None;
    }
    let sims = match directories.get("sims") {
        Some(sims) if sims.is_object() => sims,
        _ => directories,
    };

    let mut result = Vec::new();
    for (key, sim) in [("MSFS", "MSFS2020"), ("MSFS2024", "MSFS2024")] {
        // The original seeds both simulators with empty directories, so a
        // simulator that the settings do not mention is still part of the
        // result.
        let mut directories = SimDirectories::default();
        let Some(sim_object) = sims.get(key) else {
            result.push((key.to_owned(), sim.to_owned(), directories));
            continue;
        };
        if !sim_object.is_object() {
            result.push((key.to_owned(), sim.to_owned(), directories));
            continue;
        }
        directories.user_cfg_paths = settings_path_list(sim_object, "userCfgPaths");
        directories.installed_packages_paths =
            settings_path_list(sim_object, "installedPackagesPaths");
        directories.community_paths = settings_path_list(sim_object, "communityPaths");
        directories.official_paths = settings_path_list(sim_object, "officialPaths");

        let mut valid_roots = Vec::new();
        for saved_path in directories.installed_packages_paths.clone() {
            if file_name(Path::new(saved_path.trim_end_matches(['\\', '/'])))
                .eq_ignore_ascii_case("UserCfg.opt")
            {
                add_distinct_path(&mut directories.user_cfg_paths, &saved_path);
                if let Some(resolved) =
                    installed_packages_path_from_user_cfg(Path::new(&saved_path))
                {
                    add_distinct_path(&mut valid_roots, &resolved);
                }
            } else if is_fully_qualified(Path::new(&saved_path)) {
                add_distinct_path(&mut valid_roots, &saved_path);
            }
        }
        directories.installed_packages_paths = valid_roots;
        result.push((key.to_owned(), sim.to_owned(), directories));
    }

    Some(result)
}

/// The directories of the simulators that were found on the machine.
pub(crate) fn build_sim_directories_from_installs(
    settings_path: &Path,
) -> Vec<(String, String, SimDirectories)> {
    let installs = find_msfs_installs(settings_path);
    let package_roots = package_roots_from_installs(&installs);

    let mut result: Vec<(String, String, SimDirectories)> = vec![
        (
            "MSFS".to_owned(),
            "MSFS2020".to_owned(),
            SimDirectories::default(),
        ),
        (
            "MSFS2024".to_owned(),
            "MSFS2024".to_owned(),
            SimDirectories::default(),
        ),
    ];

    for install in &installs {
        let key = if install.sim.eq_ignore_ascii_case("MSFS2024") {
            "MSFS2024"
        } else {
            "MSFS"
        };
        let Some(entry) = result.iter_mut().find(|(name, _, _)| name == key) else {
            continue;
        };
        add_distinct_path(&mut entry.2.user_cfg_paths, &install.user_cfg_path);
        add_distinct_path(
            &mut entry.2.installed_packages_paths,
            &install.installed_packages_path,
        );
        for root in &package_roots {
            if !root.sim.eq_ignore_ascii_case(&install.sim) {
                continue;
            }
            if !Path::new(&root.full_path).is_dir() {
                continue;
            }
            if root.source_bucket.eq_ignore_ascii_case("Community") {
                add_distinct_path(&mut entry.2.community_paths, &root.full_path);
            }
            if root.source_bucket.eq_ignore_ascii_case("Official") {
                add_distinct_path(&mut entry.2.official_paths, &root.full_path);
            }
        }
    }

    result
}

/// The simulators that were found on the machine.
struct MsfsInstall {
    sim: String,
    user_cfg_path: String,
    installed_packages_path: String,
}

/// Finds the simulators of the machine.
fn find_msfs_installs(settings_path: &Path) -> Vec<MsfsInstall> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();
    let roaming_app_data = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_default();

    let mut candidates: Vec<(String, String)> = vec![
        (
            "MSFS2024".to_owned(),
            local_app_data
                .join("Packages")
                .join("Microsoft.Limitless_8wekyb3d8bbwe")
                .join("LocalCache")
                .join("UserCfg.opt")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "MSFS2024".to_owned(),
            roaming_app_data
                .join("Microsoft Flight Simulator 2024")
                .join("UserCfg.opt")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "MSFS2020".to_owned(),
            local_app_data
                .join("Packages")
                .join("Microsoft.FlightSimulator_8wekyb3d8bbwe")
                .join("LocalCache")
                .join("UserCfg.opt")
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "MSFS2020".to_owned(),
            roaming_app_data
                .join("Microsoft Flight Simulator")
                .join("UserCfg.opt")
                .to_string_lossy()
                .into_owned(),
        ),
    ];

    if let Some(directories) = load_msfs_directories_from_settings(settings_path) {
        for (key, _, directories) in directories {
            let sim = if key.eq_ignore_ascii_case("MSFS2024") {
                "MSFS2024"
            } else {
                "MSFS2020"
            };
            for path in directories.user_cfg_paths {
                if !path.trim().is_empty() {
                    candidates.push((sim.to_owned(), path.trim().to_owned()));
                }
            }
        }
    }

    let mut results: Vec<MsfsInstall> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (sim, path) in candidates {
        let key = format!("{sim}\u{0}{path}");
        if seen.iter().any(|entry| entry.eq_ignore_ascii_case(&key)) {
            continue;
        }
        seen.push(key);

        let Some(installed_packages_path) = installed_packages_path_from_user_cfg(Path::new(&path))
        else {
            continue;
        };
        let known = results.iter().any(|install| {
            install.sim.eq_ignore_ascii_case(&sim)
                && install.user_cfg_path.eq_ignore_ascii_case(&path)
        });
        if known {
            continue;
        }
        results.push(MsfsInstall {
            sim,
            user_cfg_path: path,
            installed_packages_path,
        });
    }

    results
}

/// The package folders of the simulators that were found.
fn package_roots_from_installs(installs: &[MsfsInstall]) -> Vec<PackageRoot> {
    let mut roots = Vec::new();
    for install in installs {
        let packages = Path::new(&install.installed_packages_path);
        let mut push = |folder: &str, source: &str, bucket: &str| {
            roots.push(PackageRoot {
                sim: install.sim.clone(),
                full_path: packages.join(folder).to_string_lossy().into_owned(),
                source_type: source.to_owned(),
                source_bucket: bucket.to_owned(),
            });
        };
        if install.sim == "MSFS2024" {
            push("Community", "Community", "Community");
            push("Community2024", "Community", "Community");
            push("Official", "Official", "Official");
            push("Official2024", "Official", "Official");
            push("Official/OneStore", "Official", "Official");
            push("Official/Steam", "Official", "Official");
        } else if install.sim == "MSFS2020" {
            push("Community", "Community", "Community");
            push("Official", "Official", "Official");
            push("Official/OneStore", "Official", "Official");
            push("Official/Steam", "Official", "Official");
        }
    }
    roots
}

/// The package folders of the configured simulator directories.
pub(crate) fn package_roots_from_sim_directories(
    directories: &[(String, String, SimDirectories)],
) -> Vec<PackageRoot> {
    let mut roots = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    for (key, sim, directories) in directories {
        for path in &directories.community_paths {
            add_root(
                &mut roots,
                &mut seen,
                sim,
                "Community",
                path,
                "Community",
                "Community",
            );
        }
        for path in &directories.official_paths {
            add_root(
                &mut roots, &mut seen, sim, "Official", path, "Official", "Official",
            );
        }

        let has_community = directories
            .community_paths
            .iter()
            .any(|path| !path.trim().is_empty());
        let has_official = directories
            .official_paths
            .iter()
            .any(|path| !path.trim().is_empty());

        for installed in &directories.installed_packages_paths {
            if installed.trim().is_empty() {
                continue;
            }
            let base = Path::new(installed);
            if key.eq_ignore_ascii_case("MSFS2024") {
                if !has_community {
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Community",
                        &base.join("Community").to_string_lossy(),
                        "Community",
                        "Community",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Community2024",
                        &base.join("Community2024").to_string_lossy(),
                        "Community",
                        "Community",
                    );
                }
                if !has_official {
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Official",
                        &base.join("Official").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Official2024",
                        &base.join("Official2024").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "OneStore",
                        &base.join("Official").join("OneStore").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Steam",
                        &base.join("Official").join("Steam").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                }
            } else {
                if !has_community {
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Community",
                        &base.join("Community").to_string_lossy(),
                        "Community",
                        "Community",
                    );
                }
                if !has_official {
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Official",
                        &base.join("Official").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "OneStore",
                        &base.join("Official").join("OneStore").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                    add_root(
                        &mut roots,
                        &mut seen,
                        sim,
                        "Steam",
                        &base.join("Official").join("Steam").to_string_lossy(),
                        "Official",
                        "Official",
                    );
                }
            }
        }
    }

    roots
}

/// Adds a package folder to the roots.
#[allow(clippy::too_many_arguments)]
fn add_root(
    roots: &mut Vec<PackageRoot>,
    seen: &mut Vec<String>,
    sim: &str,
    _fallback_folder_name: &str,
    full_path: &str,
    source_type: &str,
    source_bucket: &str,
) {
    if full_path.trim().is_empty() {
        return;
    }
    let clean_path = full_path.trim().to_owned();
    let key = format!("{sim}\u{0}{}", clean_path.trim_end_matches(['\\', '/']));
    if seen.iter().any(|entry| entry.eq_ignore_ascii_case(&key)) {
        return;
    }
    seen.push(key);
    roots.push(PackageRoot {
        sim: sim.to_owned(),
        full_path: clean_path,
        source_type: source_type.to_owned(),
        source_bucket: source_bucket.to_owned(),
    });
}

/// The package folder of a user configuration file.
fn installed_packages_path_from_user_cfg(user_cfg_path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(user_cfg_path).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed
            .to_ascii_lowercase()
            .starts_with("installedpackagespath")
        {
            continue;
        }
        let first = trimmed.find('"')?;
        let last = trimmed.rfind('"')?;
        if last <= first {
            continue;
        }
        let value = trimmed[first + 1..last].trim().to_owned();
        if value.is_empty() {
            continue;
        }
        let path = Path::new(&value);
        if !is_fully_qualified(path)
            || file_name(Path::new(value.trim_end_matches(['\\', '/'])))
                .eq_ignore_ascii_case("UserCfg.opt")
            || !path.is_dir()
        {
            return None;
        }
        return Some(value);
    }
    None
}

/// Whether a path is absolute.
fn is_fully_qualified(path: &Path) -> bool {
    if path.is_absolute() {
        return true;
    }
    // A Windows path with a drive letter is absolute as well.
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// The last component of a path.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The full path of a directory, without a trailing separator.
///
/// The original uses `Path.GetFullPath`, which resolves the path against the
/// current directory and removes the relative parts of it.
pub(crate) fn full_path(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().into_owned();
    text.trim_end_matches(['\\', '/']).to_owned()
}

/// Adds a path to a list, unless the list already holds it.
fn add_distinct_path(list: &mut Vec<String>, path: &str) {
    if path.trim().is_empty() {
        return;
    }
    if list.iter().any(|entry| entry.eq_ignore_ascii_case(path)) {
        return;
    }
    list.push(path.to_owned());
}

/// Removes the duplicates of a list, ignoring the case.
pub(crate) fn distinct_ignore_case(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for value in values {
        if result
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(&value))
        {
            continue;
        }
        result.push(value);
    }
    result
}

/// Compares two strings like `StringComparer.OrdinalIgnoreCase`.
pub(crate) fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    let mut left_chars = left.chars().flat_map(char::to_uppercase);
    let mut right_chars = right.chars().flat_map(char::to_uppercase);
    loop {
        match (left_chars.next(), right_chars.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(left), Some(right)) if left == right => continue,
            (Some(left), Some(right)) => return left.cmp(&right),
        }
    }
}

/// The upper case of a character, like `char.ToUpperInvariant`.
fn upper_char(character: char) -> char {
    let mut upper = character.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(first), None) => first,
        _ => character,
    }
}

/// The paths of a property of the settings of the connector.
fn settings_path_list(sim_object: &Value, property_name: &str) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(token) = sim_object.get(property_name) {
        add_settings_paths_from_token(&mut paths, token);
    }
    paths
}

/// Adds the paths of a token of the settings of the connector.
fn add_settings_paths_from_token(output: &mut Vec<String>, token: &Value) {
    match token {
        Value::Array(items) => {
            for item in items {
                add_settings_paths_from_token(output, item);
            }
        }
        Value::Object(map) => {
            let direct = extract_settings_path(token);
            match direct {
                Some(path) => add_distinct_path(output, &path),
                None => {
                    for value in map.values() {
                        add_settings_paths_from_token(output, value);
                    }
                }
            }
        }
        _ => {
            if let Some(path) = extract_settings_path(token) {
                add_distinct_path(output, &path);
            }
        }
    }
}

/// The path of a token of the settings of the connector.
fn extract_settings_path(token: &Value) -> Option<String> {
    match token {
        Value::String(value) => {
            let value = value.trim();
            if value.is_empty() {
                None
            } else {
                Some(value.to_owned())
            }
        }
        Value::Object(map) => {
            for name in ["path", "value", "fullPath"] {
                if let Some(Value::String(value)) = map.get(name) {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Some(value.to_owned());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// A string property of a JSON document.
pub(crate) fn json_string(root: &Value, property_name: &str) -> Option<String> {
    root.get(property_name)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Answers `GET /aircraft/installed` and `GET /aircraft/installed/rescan`.
///
/// The rescan refreshes the cache before it answers. Both routes accept the
/// `sim` query parameter, which selects the simulator of the aircraft.
pub(crate) async fn installed(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
    rescan: bool,
) -> Response {
    if method == Method::POST {
        return crate::frontend_api::not_implemented_post_endpoint(if rescan {
            "/aircraft/installed/rescan"
        } else {
            "/aircraft/installed"
        });
    }

    let sim = query_parameter(query, "sim")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();

    if !sim.is_empty() && sim != "2020" && sim != "2024" {
        return (
            StatusCode::BAD_REQUEST,
            [("content-type", "application/json")],
            serde_json::to_string(&serde_json::json!({
                "success": false,
                "error": "invalid_sim",
                "details": "Use sim=2020 or sim=2024, or omit sim to return all installed aircraft."
            }))
            .unwrap_or_default(),
        )
            .into_response();
    }

    let mut snapshot = if rescan {
        state.installed_aircraft().rescan()
    } else {
        state.installed_aircraft().snapshot()
    };

    if !sim.is_empty() {
        let source_sim = format!("MSFS{sim}");
        snapshot.items.retain(|item| {
            item.source_sim
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(&source_sim))
        });
        snapshot.count = snapshot.items.len() as i64;
    }

    (
        StatusCode::OK,
        [("content-type", "application/json")],
        serde_json::to_string(&snapshot).unwrap_or_default(),
    )
        .into_response()
}

/// The value of a parameter of the query string.
///
/// The original reads the query string of the request, so the parameter is
/// decoded before it is compared.
fn query_parameter(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.into_owned())
}

#[cfg(test)]
mod tests {
    use super::{
        group_title, read_installed_aircraft_cfg, record_aircraft_path, strip_cfg_comment,
        strip_trailing_parenthetical, AircraftFolderFiles, InstalledAircraftVariant,
    };
    use std::path::Path;

    fn variant(title: &str, ui_type: &str) -> InstalledAircraftVariant {
        InstalledAircraftVariant {
            title: title.to_owned(),
            ui_type: ui_type.to_owned(),
            ui_variation: String::new(),
        }
    }

    #[test]
    fn removes_the_comment_of_a_configuration_line() {
        assert_eq!(strip_cfg_comment("key = value ; comment"), "key = value ");
        assert_eq!(strip_cfg_comment("key = \"a ; b\""), "key = \"a ; b\"");
        assert_eq!(strip_cfg_comment("key = value # comment"), "key = value ");
    }

    #[test]
    fn records_the_aircraft_folders_of_a_layout() {
        let mut folders = Vec::new();
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/pmdg/aircraft.cfg");
        record_aircraft_path(&mut folders, "content/SimObjects/Airplanes/pmdg/panel.cfg");
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/other/aircraft.cfg");
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/other/readme.txt");

        assert_eq!(folders.len(), 2);
        let first = folders
            .iter()
            .find(|entry: &&AircraftFolderFiles| entry.folder == "pmdg")
            .expect("the pmdg folder");
        assert!(first.has_aircraft_cfg);
        assert!(first.has_panel_cfg);
    }

    #[test]
    fn keeps_the_case_of_the_name_of_an_aircraft_folder() {
        let mut folders = Vec::new();
        record_aircraft_path(&mut folders, "simobjects/airplanes/PMDG/aircraft.cfg");
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/pmdg/panel.cfg");

        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].folder, "PMDG");
        assert!(folders[0].has_aircraft_cfg);
        assert!(folders[0].has_panel_cfg);
    }

    #[test]
    fn rejects_the_relative_folders_of_a_layout() {
        let mut folders = Vec::new();
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/./aircraft.cfg");
        record_aircraft_path(&mut folders, "SimObjects/Airplanes/../aircraft.cfg");

        assert!(folders.is_empty());
    }

    #[test]
    fn reads_the_variants_of_a_configuration() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-aircraft-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&directory).expect("the directory");
        let path = directory.join("aircraft.cfg");
        std::fs::write(
            &path,
            "[VERSION]\n\
             major=1\n\
             [fltsim.0]\n\
             title = \"PMDG 737\"\n\
             ui_type = \"PMDG 737\"\n\
             [fltsim.1]\n\
             title = \"Hidden\"\n\
             isUserSelectable = 0\n",
        )
        .expect("the configuration");

        let mut user_selectable = None;
        let mut variants = Vec::new();
        read_installed_aircraft_cfg(&path, &mut user_selectable, &mut variants);

        assert_eq!(user_selectable, Some(true));
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].title, "PMDG 737");
        assert_eq!(variants[0].ui_type, "PMDG 737");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn builds_the_title_of_a_group_of_variants() {
        assert_eq!(group_title(&[], "Package"), "Package");
        // The original keeps the common prefix of the names, so the titles of
        // the two variants share "PMDG 7".
        assert_eq!(
            group_title(
                &[variant("PMDG 737", ""), variant("PMDG 747", "")],
                "Package"
            ),
            "PMDG 7"
        );
        assert_eq!(
            group_title(&[variant("PMDG 737", "TT: Airbus")], "Package"),
            "PMDG 737"
        );
        assert_eq!(
            group_title(&[variant("A320", ""), variant("B738", "")], "Package"),
            "Package"
        );
        // A shared parenthetical is removed before the prefix is computed.
        assert_eq!(
            group_title(
                &[
                    variant("PMDG 737 (winglets)", ""),
                    variant("PMDG 747 (winglets)", "")
                ],
                "Package"
            ),
            "PMDG 7"
        );
    }

    #[test]
    fn removes_a_trailing_parenthetical() {
        assert_eq!(
            strip_trailing_parenthetical("PMDG 737 (winglets)"),
            "PMDG 737"
        );
        assert_eq!(strip_trailing_parenthetical("PMDG 737"), "PMDG 737");
        assert_eq!(strip_trailing_parenthetical("(winglets)"), "(winglets)");
        assert_eq!(
            strip_trailing_parenthetical("PMDG737(winglets)"),
            "PMDG737(winglets)"
        );
        assert_eq!(
            strip_trailing_parenthetical("PMDG 737 (winglets) standard"),
            "PMDG 737 (winglets) standard"
        );
    }

    #[test]
    fn resolves_an_absolute_windows_path() {
        assert!(super::is_fully_qualified(Path::new(r"C:\Packages")));
        assert!(!super::is_fully_qualified(Path::new("Packages")));
    }
}
