//! The logbook of the account.
//!
//! The original connector keeps the logbook in `Flights/logbook.json` next to
//! the rolling backup `Flights/Backups/logbook_last_good.json`. It repairs an
//! unreadable file from that backup, serialises the entries without
//! whitespace for the frontend and replaces the file atomically.
//!
//! The revision of the logbook changes whenever the file changes. The
//! original derives it from the stamp of the file and answers it with the
//! header `X-EfbX-Logbook-Revision`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::AppState;

/// The name of the logbook file.
const LOGBOOK_FILE_NAME: &str = "logbook.json";

/// The name of the rolling backup of the logbook.
const ROLLING_BACKUP_FILE_NAME: &str = "logbook_last_good.json";

/// The directory that holds the rolling backup.
const BACKUPS_DIRECTORY_NAME: &str = "Backups";

/// The header that carries the revision of the logbook.
const REVISION_HEADER: &str = "x-efbx-logbook-revision";

/// The largest request body the logbook routes accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The fields of a logbook entry that the frontend may change.
///
/// The original compares the names of the fields without regard to case.
const UPDATABLE_FIELDS: &[&str] = &[
    "flightno",
    "aircrafttype",
    "registration",
    "departure",
    "arrival",
    "role",
    "engine",
    "captain",
    "othercrew",
    "remarks",
];

/// The path of the logbook file in a folder.
pub(crate) fn path_in(folder: &Path) -> PathBuf {
    folder.join(LOGBOOK_FILE_NAME)
}

/// The failures of the logbook.
#[derive(Debug)]
pub(crate) enum LogbookError {
    /// The logbook file cannot be read or written.
    Io(std::io::Error),
    /// The logbook file cannot be parsed and could not be recovered.
    Unreadable,
}

impl From<std::io::Error> for LogbookError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for LogbookError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "{error}"),
            Self::Unreadable => formatter.write_str("the logbook is unreadable"),
        }
    }
}

/// A landing of a logbook entry.
///
/// The original keeps the properties of the landing in `LandingEvent.cs` with
/// their PascalCase names, and it omits only the two methods that carry no
/// value. The port writes the same names and accepts the camelCase names of
/// an earlier version of the port when it reads a logbook.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct LandingEvent {
    /// The moment of the landing.
    #[serde(rename = "Utc", alias = "utc", default)]
    pub utc: String,
    /// The rate of the descent in feet per minute.
    #[serde(rename = "RateFpm", alias = "rateFpm", default)]
    pub rate_fpm: f64,
    /// The way the connector detected the landing.
    #[serde(
        rename = "DetectionMethod",
        alias = "detectionMethod",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub detection_method: Option<String>,
    /// The way the connector measured the rate.
    #[serde(
        rename = "RateMethod",
        alias = "rateMethod",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub rate_method: Option<String>,
    /// The position of the aircraft.
    #[serde(rename = "LatLon", alias = "latLon", default)]
    pub lat_lon: Vec<f64>,
    /// The track of the aircraft.
    #[serde(rename = "TrackTrueDeg", alias = "trackTrueDeg", default)]
    pub track_true_deg: Option<f64>,
    /// The direction of the wind.
    #[serde(
        rename = "WindDirectionDegTrue",
        alias = "windDirectionDegTrue",
        default
    )]
    pub wind_direction_deg_true: Option<f64>,
    /// The speed of the wind.
    #[serde(rename = "WindSpeedKt", alias = "windSpeedKt", default)]
    pub wind_speed_kt: Option<f64>,
    /// The visibility.
    #[serde(rename = "VisibilityM", alias = "visibilityM", default)]
    pub visibility_m: Option<f64>,
    /// The airport of the landing.
    #[serde(rename = "AirportIdent", alias = "airportIdent", default)]
    pub airport_ident: String,
    /// The runway of the landing.
    #[serde(rename = "RunwayIdent", alias = "runwayIdent", default)]
    pub runway_ident: String,
    /// The heading of the runway.
    #[serde(
        rename = "RunwayHeadingDegTrue",
        alias = "runwayHeadingDegTrue",
        default
    )]
    pub runway_heading_deg_true: Option<f64>,
    /// The crosswind of the landing.
    #[serde(rename = "CrosswindKt", alias = "crosswindKt", default)]
    pub crosswind_kt: Option<f64>,
    /// The headwind of the landing.
    #[serde(rename = "HeadwindKt", alias = "headwindKt", default)]
    pub headwind_kt: Option<f64>,
    /// The distance of the touchdown from the threshold.
    #[serde(
        rename = "TouchdownDistanceFromThresholdM",
        alias = "touchdownDistanceFromThresholdM",
        default
    )]
    pub touchdown_distance_from_threshold_m: Option<f64>,
    /// The lateral offset of the touchdown.
    #[serde(
        rename = "TouchdownLateralOffsetM",
        alias = "touchdownLateralOffsetM",
        default
    )]
    pub touchdown_lateral_offset_m: Option<f64>,
    /// The length of the touchdown zone.
    #[serde(
        rename = "TouchdownZoneLengthM",
        alias = "touchdownZoneLengthM",
        default
    )]
    pub touchdown_zone_length_m: Option<f64>,
    /// Whether the aircraft touched down in the zone.
    #[serde(rename = "InTouchdownZone", alias = "inTouchdownZone", default)]
    pub in_touchdown_zone: Option<bool>,
}

/// A flight of the logbook.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LogbookEntry {
    /// The identifier of the flight.
    #[serde(default)]
    pub id: String,
    /// The date of the flight.
    #[serde(default)]
    pub date: String,
    /// The flight number of the pilot.
    #[serde(default)]
    pub flight_no: String,
    /// The type of the aircraft.
    #[serde(default)]
    pub aircraft_type: String,
    /// The registration of the aircraft.
    #[serde(default)]
    pub registration: String,
    /// The airport of the departure.
    #[serde(default)]
    pub departure: String,
    /// The airport of the arrival.
    #[serde(default)]
    pub arrival: String,
    /// The position of the departure.
    #[serde(default)]
    pub out_lat_lon: Option<Vec<f64>>,
    /// The position of the arrival.
    #[serde(default)]
    pub in_lat_lon: Option<Vec<f64>>,
    /// The flight level of the departure.
    #[serde(default)]
    pub out_z: String,
    /// The flight level of the arrival.
    #[serde(default)]
    pub in_z: String,
    /// The duration of the flight.
    #[serde(default)]
    pub total_time: f64,
    /// The night time of the flight.
    #[serde(default)]
    pub night: f64,
    /// The number of the landings of the flight.
    ///
    /// The original computes the value from the landing events.
    #[serde(skip_deserializing)]
    pub landings: usize,
    /// The role of the pilot.
    #[serde(default)]
    pub role: String,
    /// The engines of the aircraft.
    #[serde(default)]
    pub engine: String,
    /// The captain of the flight.
    #[serde(default)]
    pub captain: String,
    /// The other crew of the flight.
    #[serde(default)]
    pub other_crew: String,
    /// The remarks of the pilot.
    #[serde(default)]
    pub remarks: String,
    /// The notes of the connector.
    #[serde(default)]
    pub notes: String,
    /// The landings of the flight.
    #[serde(default)]
    pub landing_events: Vec<LandingEvent>,
    /// The route of the flight.
    #[serde(default)]
    pub route_polyline: String,
    /// The altitudes of the route of the flight.
    #[serde(default)]
    pub route_alt_ft: Vec<i64>,
    /// The places where the route of the flight has gaps.
    #[serde(default)]
    pub repair_gap_indices: Vec<i64>,
}

impl LogbookEntry {
    /// Recomputes the values that the original derives from the other ones.
    fn normalise(&mut self) {
        self.landings = self.landing_events.len();
    }
}

/// The cached logbook of the connector.
struct Cache {
    /// The file that the cache belongs to.
    path: Option<PathBuf>,
    /// The stamp of the file when the cache was built.
    stamp: Option<String>,
    /// The serialised entries of the logbook.
    json: Option<String>,
    /// The revision of the logbook.
    revision: String,
}

/// The logbook of the connector.
pub(crate) struct LogbookStore {
    cache: Mutex<Cache>,
}

impl Default for LogbookStore {
    fn default() -> Self {
        Self {
            cache: Mutex::new(Cache {
                path: None,
                stamp: None,
                json: None,
                revision: new_revision(),
            }),
        }
    }
}

impl LogbookStore {
    /// The serialised entries of the logbook and its revision.
    ///
    /// The original caches the answer and rebuilds it when the stamp of the
    /// file changes.
    pub(crate) fn snapshot(&self, path: &Path) -> Result<(String, String), LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        let json = match cache.json.clone() {
            Some(json) => json,
            None => return Err(LogbookError::Unreadable),
        };
        Ok((json, cache.revision.clone()))
    }

    /// The revision of the logbook.
    pub(crate) fn revision(&self, path: &Path) -> Result<String, LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        Ok(cache.revision.clone())
    }

    /// The entries of the logbook.
    ///
    /// The original reads the file of the account and recovers an unreadable
    /// file from the rolling backup.
    pub(crate) fn entries(&self, path: &Path) -> Result<Vec<LogbookEntry>, LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        read_entries(path)
    }

    /// Replaces the entries of the logbook.
    ///
    /// The original keeps the previous content of the file in the rolling
    /// backup and replaces the file atomically.
    pub(crate) fn replace(
        &self,
        path: &Path,
        entries: &[LogbookEntry],
    ) -> Result<(), LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        write_entries(path, entries)?;
        invalidate(&mut cache, path);
        Ok(())
    }

    /// Removes a flight from the logbook.
    ///
    /// The original compares the identifiers without regard to case and
    /// answers `false` when no flight carries the identifier.
    pub(crate) fn delete(&self, path: &Path, id: &str) -> Result<bool, LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        let mut entries = read_entries(path)?;
        let before = entries.len();
        entries.retain(|entry| !entry.id.eq_ignore_ascii_case(id));
        if entries.len() == before {
            return Ok(false);
        }
        write_entries(path, &entries)?;
        invalidate(&mut cache, path);
        Ok(true)
    }

    /// Changes the fields of a flight of the logbook.
    ///
    /// The original only changes the fields that the pilot may correct and
    /// answers `false` when no flight carries the identifier.
    pub(crate) fn update(
        &self,
        path: &Path,
        id: &str,
        updates: &Map<String, Value>,
    ) -> Result<bool, LogbookError> {
        let mut cache = self.cache.lock().map_err(|_| LogbookError::Unreadable)?;
        refresh_cache(&mut cache, path)?;
        let mut entries = read_entries(path)?;
        let Some(entry) = entries
            .iter_mut()
            .find(|entry| entry.id.eq_ignore_ascii_case(id))
        else {
            return Ok(false);
        };
        for (key, value) in updates {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let key = key.to_ascii_lowercase();
            if !UPDATABLE_FIELDS.contains(&key.as_str()) {
                continue;
            }
            let text = text_of(value).trim().to_owned();
            match key.as_str() {
                "flightno" => entry.flight_no = text,
                "aircrafttype" => entry.aircraft_type = text,
                "registration" => entry.registration = text,
                "departure" => entry.departure = text,
                "arrival" => entry.arrival = text,
                "role" => entry.role = text,
                "engine" => entry.engine = text,
                "captain" => entry.captain = text,
                "othercrew" => entry.other_crew = text,
                "remarks" => entry.remarks = text,
                _ => {}
            }
        }
        write_entries(path, &entries)?;
        invalidate(&mut cache, path);
        Ok(true)
    }
}

/// Rebuilds the cache when the stamp of the file changed.
fn refresh_cache(cache: &mut Cache, path: &Path) -> Result<(), LogbookError> {
    ensure_logbook_exists(path)?;
    let stamp = file_stamp(path);
    if cache.path.as_deref() != Some(path) || cache.stamp != stamp {
        invalidate(cache, path);
        cache.stamp = stamp;
    }
    if cache.json.is_none() {
        let entries = read_entries(path)?;
        let json = serde_json::to_string(&entries).map_err(|_| LogbookError::Unreadable)?;
        cache.json = Some(json);
    }
    Ok(())
}

/// Forgets the cached answer of the logbook.
fn invalidate(cache: &mut Cache, path: &Path) {
    cache.path = Some(path.to_path_buf());
    cache.stamp = None;
    cache.json = None;
    cache.revision = new_revision();
}

/// Creates the logbook file when it does not exist.
///
/// The original recovers the file from the rolling backup and writes an empty
/// logbook when no backup is available.
pub(crate) fn ensure_logbook_exists(path: &Path) -> Result<(), LogbookError> {
    if path.is_file() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let backup = rolling_backup_path(path);
    if let Some(entries) = read_entries_from(&backup) {
        let json = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_owned());
        write_atomically(path, json.as_bytes())?;
        return Ok(());
    }
    write_atomically(path, b"[]")?;
    Ok(())
}

/// Writes the route of a flight as a polyline.
///
/// The original writes the polyline of the route with the precision of a
/// hundredth of a degree and rounds a value in the middle away from zero.
/// It uses the same encoding for the flights that the pilot tracked and for
/// the flights that the repair of the logbook merges.
pub(crate) fn encode_polyline(points: &[(f64, f64)]) -> String {
    let mut encoded = String::new();
    let mut previous_latitude = 0_i64;
    let mut previous_longitude = 0_i64;
    for (latitude, longitude) in points {
        let latitude = (latitude * 100_000.0).round() as i64;
        let longitude = (longitude * 100_000.0).round() as i64;
        encode_signed_number(latitude - previous_latitude, &mut encoded);
        encode_signed_number(longitude - previous_longitude, &mut encoded);
        previous_latitude = latitude;
        previous_longitude = longitude;
    }
    encoded
}

/// Writes one value of the polyline of a flight.
fn encode_signed_number(value: i64, encoded: &mut String) {
    let mut number = value << 1;
    if value < 0 {
        number = !number;
    }
    while number >= 32 {
        encoded.push((((0x20 | (number & 0x1f)) + 63) as u8) as char);
        number >>= 5;
    }
    encoded.push(((number + 63) as u8) as char);
}

/// Reads the entries of the logbook.
///
/// The original recovers an unreadable file from the rolling backup and
/// fails when the file cannot be recovered.
fn read_entries(path: &Path) -> Result<Vec<LogbookEntry>, LogbookError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    match read_entries_from(path) {
        Some(entries) => Ok(entries),
        None => {
            preserve_corrupt_file(path);
            let backup = rolling_backup_path(path);
            match read_entries_from(&backup) {
                Some(entries) => {
                    let json =
                        serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_owned());
                    write_atomically(path, json.as_bytes())?;
                    Ok(entries)
                }
                None => {
                    preserve_corrupt_file(&backup);
                    write_atomically(path, b"[]")?;
                    Ok(Vec::new())
                }
            }
        }
    }
}

/// Reads the entries of a logbook file.
fn read_entries_from(path: &Path) -> Option<Vec<LogbookEntry>> {
    let bytes = std::fs::read(path).ok()?;
    let mut entries: Vec<LogbookEntry> = serde_json::from_slice(&bytes).ok()?;
    for entry in &mut entries {
        entry.normalise();
    }
    Some(entries)
}

/// Writes the entries of the logbook.
///
/// The original keeps the previous content of the file in the rolling backup
/// and replaces the file atomically.
fn write_entries(path: &Path, entries: &[LogbookEntry]) -> Result<(), LogbookError> {
    let mut normalised = entries.to_vec();
    for entry in &mut normalised {
        entry.normalise();
    }
    let json = serde_json::to_string_pretty(&normalised).map_err(|_| LogbookError::Unreadable)?;
    if path.is_file() {
        if let Ok(bytes) = std::fs::read(path) {
            let backup = rolling_backup_path(path);
            let _ = write_atomically(&backup, &bytes);
        }
    }
    write_atomically(path, json.as_bytes())?;
    Ok(())
}

/// The path of the rolling backup of the logbook.
fn rolling_backup_path(path: &Path) -> PathBuf {
    path.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(BACKUPS_DIRECTORY_NAME)
        .join(ROLLING_BACKUP_FILE_NAME)
}

/// The stamp of the logbook file.
///
/// The original derives the revision of the logbook from the moment of the
/// last write, the length of the file and the moment of its creation.
fn file_stamp(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(system_time_ticks)
        .unwrap_or_default();
    let created = metadata
        .created()
        .ok()
        .and_then(system_time_ticks)
        .unwrap_or_default();
    Some(format!("{modified}:{}:{created}", metadata.len()))
}

/// The ticks of a moment since the Unix epoch.
fn system_time_ticks(time: SystemTime) -> Option<u128> {
    time.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_nanos())
}

/// Preserves a file that cannot be parsed.
///
/// The original keeps the unreadable file next to the original with a
/// timestamp and a random suffix.
fn preserve_corrupt_file(path: &Path) {
    if !path.exists() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let suffix = &new_revision()[..6];
    let name = format!(
        "{}.corrupt-{stamp}-{suffix}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    let preserved = path.with_file_name(name);
    let _ = std::fs::rename(path, preserved);
}

/// Writes a document through a temporary file that replaces the destination.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the destination path has no parent directory",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    let temporary = super::settings_file::temporary_path(path);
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

/// A new revision of the logbook.
///
/// The original generates a GUID for every change of the file.
fn new_revision() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return "00000000000000000000000000000000".to_owned();
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The text of a JSON value.
///
/// The original converts the value with `Convert.ToString`, so a string is
/// used as it is, a missing value is empty and every other value is the text
/// of the value.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        other => other.to_string(),
    }
}

/// The response of `GET /efbx/flights/logbook`.
///
/// The original answers the entries of the logbook without whitespace and
/// carries the revision of the logbook in a header.
pub(crate) async fn logbook(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook");
    }

    let Some(path) = state.logbook_path() else {
        return unavailable();
    };
    match state.logbook.snapshot(&path) {
        Ok((json, revision)) => {
            let mut response = Response::new(Body::from(json));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            if let Ok(value) = HeaderValue::from_str(&revision) {
                response.headers_mut().insert(REVISION_HEADER, value);
            }
            response
        }
        Err(error) => {
            tracing::warn!(%error, "the logbook could not be read");
            unavailable()
        }
    }
}

/// The response of `GET /efbx/flights/logbook/revision`.
pub(crate) async fn revision(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/revision");
    }

    let Some(path) = state.logbook_path() else {
        return unavailable();
    };
    match state.logbook.revision(&path) {
        Ok(revision) => {
            let mut response = json_response(json!({ "revision": revision }));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            );
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => {
            tracing::warn!(%error, "the revision of the logbook could not be read");
            unavailable()
        }
    }
}

/// The response of `GET /efbx/flights/logbook/import/status`.
///
/// The original keeps the progress of the import of the logbook of another
/// application in a single field that every route of the connector reads.
pub(crate) async fn import_status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/import/status");
    }
    json_response(state.import_progress.snapshot())
}

/// The response of `POST /efbx/flights/logbook/delete`.
pub(crate) async fn delete(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/delete");
    }

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "Invalid or empty payload."),
    };
    let Some(id) = body.get("id").map(text_of) else {
        return error_response(StatusCode::BAD_REQUEST, "Missing id.");
    };
    let id = id.trim();
    if id.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "Missing id.");
    }

    let Some(path) = state.logbook_path() else {
        return unavailable();
    };
    match state.logbook.delete(&path, id) {
        Ok(true) => json_response(json!({ "success": true, "deleted": true })),
        Ok(false) => error_response(StatusCode::NOT_FOUND, "Logbook entry not found."),
        Err(error) => {
            tracing::warn!(%error, "the logbook entry could not be deleted");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The logbook entry could not be deleted.",
            )
        }
    }
}

/// The response of `POST /efbx/flights/updatelogbook`.
pub(crate) async fn update(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/updatelogbook");
    }

    let body = match read_body(request).await {
        Ok(body) => body,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "Invalid or empty payload."),
    };
    if body.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "Invalid or empty payload.");
    }
    if !body.keys().any(|key| {
        let key = key.trim().to_ascii_lowercase();
        key != "id" && key != "location"
    }) {
        return error_response(StatusCode::BAD_REQUEST, "No update fields supplied.");
    }

    let location = body
        .get("location")
        .map(text_of)
        .unwrap_or_else(|| "logbook".to_owned())
        .trim()
        .to_ascii_lowercase();
    if location != "current" && location != "logbook" {
        return error_response(
            StatusCode::BAD_REQUEST,
            "location must be 'current' or 'logbook'.",
        );
    }
    if location == "current" {
        // The original changes the flight that the connector is tracking. The
        // port does not track flights yet.
        return error_response(StatusCode::NOT_FOUND, "Current flight not found.");
    }

    let id = body.get("id").map(text_of).unwrap_or_default();
    let id = id.trim();
    if id.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "Missing id.");
    }

    let Some(path) = state.logbook_path() else {
        return unavailable();
    };
    match state.logbook.update(&path, id, &body) {
        Ok(true) => {
            // The original refreshes the flight that the presence of the
            // pilot keeps, when the pilot corrects the entry of the flight.
            if let Ok(entries) = state.logbook.entries(&path) {
                if let Some(entry) = entries
                    .iter()
                    .find(|entry| entry.id.eq_ignore_ascii_case(id))
                {
                    state.flight_tracker.refresh_retained_presence(entry);
                }
            }
            // The original writes the file of the presence when the pilot
            // corrects the entry of the flight.
            state.apply_presence_change();
            json_response(json!({ "success": true }))
        }
        Ok(false) => error_response(StatusCode::NOT_FOUND, "Logbook entry not found."),
        Err(error) => {
            tracing::warn!(%error, "the logbook entry could not be changed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The logbook entry could not be changed.",
            )
        }
    }
}

/// Reads the body of a request as a JSON object.
async fn read_body(request: Request) -> Result<Map<String, Value>, ()> {
    let bytes = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| ())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(()),
    }
}

/// The answer of the original connector when the logbook cannot be read.
fn unavailable() -> Response {
    let mut response = json_response(json!({ "error": "Logbook temporarily unavailable" }));
    *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// An answer with an error message.
fn error_response(status: StatusCode, error: &str) -> Response {
    let mut response = json_response(json!({ "error": error }));
    *response.status_mut() = status;
    response
}

/// A JSON response of the logbook.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{
        new_revision, read_entries, text_of, LandingEvent, LogbookEntry, LogbookStore,
        UPDATABLE_FIELDS,
    };
    use serde_json::json;

    fn entry(id: &str) -> LogbookEntry {
        LogbookEntry {
            id: id.to_owned(),
            date: "2024-05-04".to_owned(),
            flight_no: "DLH400".to_owned(),
            ..LogbookEntry::default()
        }
    }

    #[test]
    fn writes_the_entries_of_the_logbook() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-logbook-write-{}-{}",
            std::process::id(),
            new_revision()
        ));
        std::fs::create_dir_all(&directory).expect("create the test directory");
        let path = directory.join("logbook.json");

        let store = LogbookStore::default();
        assert!(!store
            .delete(&path, "1")
            .expect("delete from an empty logbook"));

        let entries = vec![entry("1")];
        super::write_entries(&path, &entries).expect("write the logbook");
        let read = read_entries(&path).expect("read the logbook");
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].flight_no, "DLH400");

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn changes_the_fields_of_a_flight() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-logbook-update-{}-{}",
            std::process::id(),
            new_revision()
        ));
        std::fs::create_dir_all(&directory).expect("create the test directory");
        let path = directory.join("logbook.json");

        let store = LogbookStore::default();
        super::write_entries(&path, &[entry("1")]).expect("write the logbook");

        let mut updates = serde_json::Map::new();
        updates.insert("flightNo".to_owned(), json!("  DLH401  "));
        updates.insert("remarks".to_owned(), json!("smooth"));
        updates.insert("unknown".to_owned(), json!("ignored"));
        assert!(store
            .update(&path, "1", &updates)
            .expect("update the logbook"));

        let read = read_entries(&path).expect("read the logbook");
        assert_eq!(read[0].flight_no, "DLH401");
        assert_eq!(read[0].remarks, "smooth");
        assert!(!store
            .update(&path, "2", &updates)
            .expect("update the logbook"));

        assert!(store.delete(&path, "1").expect("delete the flight"));
        assert!(read_entries(&path).expect("read the logbook").is_empty());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn names_the_fields_that_the_pilot_may_change() {
        assert!(UPDATABLE_FIELDS.contains(&"flightno"));
        assert!(UPDATABLE_FIELDS.contains(&"othercrew"));
        assert!(!UPDATABLE_FIELDS.contains(&"notes"));
    }

    #[test]
    fn converts_the_values_the_way_the_original_does() {
        assert_eq!(text_of(&json!(" text ")), " text ");
        assert_eq!(text_of(&json!(null)), "");
        assert_eq!(text_of(&json!(true)), "True");
        assert_eq!(text_of(&json!(7)), "7");
    }

    #[test]
    fn counts_the_landings_of_a_flight() {
        let mut entry = entry("1");
        entry.landing_events = vec![Default::default(), Default::default()];
        entry.normalise();
        assert_eq!(entry.landings, 2);
    }

    #[test]
    fn writes_the_landings_with_the_names_of_the_original() {
        let landing = LandingEvent {
            utc: "2024-05-04T12:00:00.0000000Z".to_owned(),
            rate_fpm: 512.5,
            detection_method: Some("vertical_speed".to_owned()),
            lat_lon: vec![51.47, -0.4543],
            airport_ident: "EGLL".to_owned(),
            ..LandingEvent::default()
        };
        let json = serde_json::to_string(&landing).expect("the landing JSON");
        assert!(json.contains(r#""Utc":"2024-05-04T12:00:00.0000000Z""#));
        assert!(json.contains(r#""RateFpm":512.5"#));
        assert!(json.contains(r#""DetectionMethod":"vertical_speed""#));
        assert!(json.contains(r#""LatLon":[51.47,-0.4543]"#));
        assert!(json.contains(r#""AirportIdent":"EGLL""#));
        // The original only omits the two methods that carry no value.
        assert!(!json.contains("RateMethod"));
        assert!(json.contains(r#""TrackTrueDeg":null"#));
        assert!(!json.contains("trackTrueDeg"));
    }

    #[test]
    fn reads_the_landings_of_an_earlier_version_of_the_port() {
        let landing: LandingEvent = serde_json::from_str(
            r#"{"utc":"2024-05-04T12:00:00.0000000Z","rateFpm":512.5,"latLon":[51.47,-0.4543]}"#,
        )
        .expect("the landing of the logbook");
        assert_eq!(landing.utc, "2024-05-04T12:00:00.0000000Z");
        assert_eq!(landing.rate_fpm, 512.5);
        assert_eq!(landing.lat_lon, vec![51.47, -0.4543]);
    }
}
