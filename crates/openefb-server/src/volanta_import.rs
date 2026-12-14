//! The import of the logbook of another application.
//!
//! The original connector imports the logbook of Volanta. It analyses the
//! archive of the export first and offers the fields of the flights to the
//! pilot, who then confirms the mapping of the fields. The port offers the
//! same two routes:
//!
//! * `POST /efbx/flights/logbook/import/volanta/analyze` analyses the
//!   archive and suggests the mapping of the fields.
//! * `POST /efbx/flights/logbook/import/volanta` imports the flights of the
//!   archive into the logbook of the account.
//!
//! The progress of the import is reported by
//! `GET /efbx/flights/logbook/import/status`.
//!
//! The source is the decompiled `WebServer.cs` and `FlightTracker.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::Mutex;
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{json, Map, Value};
use zip::ZipArchive;

use super::logbook::{LandingEvent, LogbookEntry};
use super::AppState;

/// The largest body the routes accept.
///
/// The original accepts an archive of 250 mebibytes.
const MAX_BODY_BYTES: usize = 262_144_000;

/// The largest flight of the archive that the original reads.
const MAX_FLIGHT_BYTES: u64 = 67_108_864;

/// The number of flights that the analysis samples.
const ANALYSIS_SAMPLE_LIMIT: usize = 120;

/// The number of flights that the analysis searches an example for.
const EXAMPLE_SAMPLE_LIMIT: usize = 300;

/// The number of points of the route that the example keeps.
const EXAMPLE_ROUTE_LIMIT: usize = 600;

/// The number of points of the route that the import keeps.
const IMPORT_ROUTE_LIMIT: usize = 800;

/// The number of errors of the import that the original reports.
const MAX_REPORTED_ERRORS: usize = 10;

/// The header that carries the identifier of the job of the import.
const JOB_ID_HEADER: &str = "x-import-job-id";

/// The header that carries the mapping of the fields of the import.
const MAPPING_HEADER: &str = "x-volanta-mapping";

/// The failures of the import of the logbook.
#[derive(Debug)]
enum VolantaError {
    /// The failure that the original reports as an `InvalidOperationException`.
    ///
    /// The original answers these failures with `400` and the message of the
    /// exception.
    Invalid(String),
    /// The failure that the original reports as an unexpected error.
    ///
    /// The original answers these failures with `500` and the message of the
    /// exception in the field `detail`.
    Failed(String),
}

impl From<std::io::Error> for VolantaError {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// The progress of the import of the logbook of another application.
///
/// The original keeps the progress of the import in a single field that every
/// route of the connector reads.
#[derive(Clone, Debug)]
pub(crate) struct ImportProgress {
    /// The identifier of the job of the import.
    job_id: String,
    /// The application that the logbook comes from.
    source: String,
    /// Whether the import runs at the moment.
    active: bool,
    /// Whether the import ended.
    completed: bool,
    /// The step of the import.
    stage: String,
    /// The progress of the import in percent.
    percent: i64,
    /// The number of flights that the import processed.
    processed: i64,
    /// The number of flights of the archive.
    total_flights: i64,
    /// The number of flights that the import added.
    imported: i64,
    /// The number of flights that the import skipped.
    skipped: i64,
    /// The number of flights that the import found twice.
    duplicates: i64,
    /// The failure of the import.
    error: String,
    /// The moment of the start of the import.
    started_utc: String,
    /// The moment of the last change of the import.
    updated_utc: String,
}

impl Default for ImportProgress {
    fn default() -> Self {
        Self {
            job_id: String::new(),
            source: "Volanta".to_owned(),
            active: false,
            completed: false,
            stage: "Idle".to_owned(),
            percent: 0,
            processed: 0,
            total_flights: 0,
            imported: 0,
            skipped: 0,
            duplicates: 0,
            error: String::new(),
            started_utc: String::new(),
            updated_utc: now_utc(),
        }
    }
}

impl ImportProgress {
    /// The document of the progress.
    fn to_value(&self) -> Value {
        json!({
            "jobId": self.job_id,
            "source": self.source,
            "active": self.active,
            "completed": self.completed,
            "stage": self.stage,
            "percent": self.percent,
            "processed": self.processed,
            "totalFlights": self.total_flights,
            "imported": self.imported,
            "skipped": self.skipped,
            "duplicates": self.duplicates,
            "error": self.error,
            "startedUtc": self.started_utc,
            "updatedUtc": self.updated_utc,
        })
    }
}

/// The progress of the import of the logbook.
#[derive(Debug, Default)]
pub(crate) struct ImportProgressStore {
    progress: Mutex<ImportProgress>,
}

impl ImportProgressStore {
    /// The document of the progress.
    pub(crate) fn snapshot(&self) -> Value {
        match self.progress.lock() {
            Ok(progress) => progress.to_value(),
            Err(_) => ImportProgress::default().to_value(),
        }
    }

    /// Starts a job of the import.
    ///
    /// The original refuses a second import while the first one runs.
    fn begin(&self, source: &str, requested_job_id: &str) -> Result<String, VolantaError> {
        let mut progress = self
            .progress
            .lock()
            .map_err(|_| VolantaError::Failed("the progress of the import is locked".to_owned()))?;
        if progress.active {
            return Err(VolantaError::Invalid(
                "logbook_import_already_running".to_owned(),
            ));
        }
        let job_id = clean_job_id(requested_job_id);
        let now = now_utc();
        *progress = ImportProgress {
            job_id: job_id.clone(),
            source: source.to_owned(),
            active: true,
            completed: false,
            stage: "Opening export".to_owned(),
            percent: 1,
            processed: 0,
            total_flights: 0,
            imported: 0,
            skipped: 0,
            duplicates: 0,
            error: String::new(),
            started_utc: now.clone(),
            updated_utc: now,
        };
        Ok(job_id)
    }

    /// Reports a step of the import.
    #[allow(clippy::too_many_arguments)]
    fn update(
        &self,
        job_id: &str,
        stage: &str,
        percent: i64,
        processed: i64,
        total_flights: i64,
        imported: i64,
        skipped: i64,
        duplicates: i64,
    ) {
        let Ok(mut progress) = self.progress.lock() else {
            return;
        };
        if progress.job_id != job_id {
            return;
        }
        progress.stage = stage.to_owned();
        progress.percent = percent.clamp(0, 100);
        progress.processed = processed.max(0);
        progress.total_flights = total_flights.max(0);
        progress.imported = imported.max(0);
        progress.skipped = skipped.max(0);
        progress.duplicates = duplicates.max(0);
        progress.updated_utc = now_utc();
    }

    /// Reports the end of the import.
    fn complete(
        &self,
        job_id: &str,
        total_flights: i64,
        imported: i64,
        skipped: i64,
        duplicates: i64,
    ) {
        let Ok(mut progress) = self.progress.lock() else {
            return;
        };
        if progress.job_id != job_id {
            return;
        }
        progress.active = false;
        progress.completed = true;
        progress.stage = "Import complete".to_owned();
        progress.percent = 100;
        progress.processed = total_flights;
        progress.total_flights = total_flights;
        progress.imported = imported;
        progress.skipped = skipped;
        progress.duplicates = duplicates;
        progress.error = String::new();
        progress.updated_utc = now_utc();
    }

    /// Reports the failure of the import.
    fn fail(&self, job_id: &str, error: &str) {
        let Ok(mut progress) = self.progress.lock() else {
            return;
        };
        if progress.job_id != job_id {
            return;
        }
        progress.active = false;
        progress.completed = true;
        progress.stage = "Import failed".to_owned();
        progress.error = error.to_owned();
        progress.updated_utc = now_utc();
    }
}

/// The result of the import of the logbook.
#[derive(Clone, Debug, Default)]
struct ImportResult {
    success: bool,
    source: String,
    total_flights: i64,
    imported: i64,
    skipped: i64,
    duplicates: i64,
    removed_existing_volanta: i64,
    errors: Vec<String>,
}

impl ImportResult {
    /// The document of the result.
    fn to_value(&self) -> Value {
        json!({
            "success": self.success,
            "source": self.source,
            "totalFlights": self.total_flights,
            "imported": self.imported,
            "skipped": self.skipped,
            "duplicates": self.duplicates,
            "removedExistingVolanta": self.removed_existing_volanta,
            "errors": self.errors,
        })
    }
}

/// The response of `POST /efbx/flights/logbook/import/volanta/analyze`.
pub(crate) async fn analyze(
    State(_state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint(
            "/efbx/flights/logbook/import/volanta/analyze",
        );
    }

    let bytes = match read_upload(request).await {
        Ok(bytes) => bytes,
        Err(error) => return error_response(&error, "volanta_analysis_failed"),
    };
    if !looks_like_zip(&bytes) {
        return invalid_response("volanta_upload_must_be_zip");
    }

    match analyze_zip(&bytes) {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => error_response(&error, "volanta_analysis_failed"),
    }
}

/// The response of `POST /efbx/flights/logbook/import/volanta`.
pub(crate) async fn import(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/logbook/import/volanta");
    }

    let bytes = match read_upload(request).await {
        Ok(bytes) => bytes,
        Err(error) => return error_response(&error, "volanta_import_failed"),
    };
    if bytes.len() < 4 {
        return invalid_response("empty_upload");
    }
    if !looks_like_zip(&bytes) {
        return invalid_response("volanta_upload_must_be_zip");
    }

    let job_id = headers
        .get(JOB_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mapping = match read_mapping(&headers) {
        Ok(mapping) => mapping,
        Err(error) => return error_response(&error, "volanta_import_failed"),
    };

    let Some(path) = state.logbook_path() else {
        return error_response(
            &VolantaError::Failed("the logbook of the account is not available".to_owned()),
            "volanta_import_failed",
        );
    };
    match import_zip(&state, &path, &bytes, &job_id, mapping.as_ref()) {
        Ok(result) => json_response(StatusCode::OK, result.to_value()),
        Err(error) => error_response(&error, "volanta_import_failed"),
    }
}

/// Reads the body of the request as the archive of the export.
///
/// The original accepts the archive as the whole body or as the first file of
/// a multipart form.
async fn read_upload(request: Request) -> Result<Vec<u8>, VolantaError> {
    let (parts, body) = request.into_parts();
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let bytes = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_| VolantaError::Invalid("upload_too_large".to_owned()))?;
    if content_type
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        return extract_multipart_file(&bytes, &content_type);
    }
    Ok(bytes.to_vec())
}

/// Reads the first file of a multipart form.
///
/// The original reads the first part of the form that carries a file name.
fn extract_multipart_file(bytes: &[u8], content_type: &str) -> Result<Vec<u8>, VolantaError> {
    let boundary = multipart_boundary(content_type)
        .ok_or_else(|| VolantaError::Invalid("missing_multipart_boundary".to_owned()))?;
    let marker = format!("--{boundary}");
    let marker = marker.as_bytes();
    let separator = b"\r\n\r\n";
    let next_marker = format!("\r\n--{boundary}");
    let next_marker = next_marker.as_bytes();

    let mut position = 0_usize;
    while let Some(start) = find_bytes(bytes, marker, position) {
        let mut part_start = start + marker.len();
        if bytes.get(part_start) == Some(&b'-') && bytes.get(part_start + 1) == Some(&b'-') {
            break;
        }
        if bytes.get(part_start) == Some(&b'\r') && bytes.get(part_start + 1) == Some(&b'\n') {
            part_start += 2;
        }
        let Some(header_end) = find_bytes(bytes, separator, part_start) else {
            break;
        };
        let headers = String::from_utf8_lossy(&bytes[part_start..header_end]).into_owned();
        let content_start = header_end + separator.len();
        let content_end = find_bytes(bytes, next_marker, content_start).unwrap_or(bytes.len());
        if content_end > content_start && is_multipart_file_part(&headers) {
            return Ok(bytes[content_start..content_end].to_vec());
        }
        position = content_end + next_marker.len();
    }
    Err(VolantaError::Invalid("missing_image_file".to_owned()))
}

/// The boundary of a multipart form.
fn multipart_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let part = part.trim();
        if part.len() < "boundary=".len() {
            continue;
        }
        if !part[.."boundary=".len()].eq_ignore_ascii_case("boundary=") {
            continue;
        }
        let value = part["boundary=".len()..].trim().trim_matches('"');
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

/// Whether the headers of a part of a multipart form describe a file.
fn is_multipart_file_part(headers: &str) -> bool {
    headers
        .lines()
        .any(|line| line.to_ascii_lowercase().contains("filename="))
}

/// Finds a sequence of bytes in a buffer.
fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|position| position + from)
}

/// Whether the bytes begin like the archive of a zip file.
///
/// The original accepts the signature of a normal, an empty and a spanned
/// archive.
fn looks_like_zip(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || bytes[0] != 80 || bytes[1] != 75 {
        return false;
    }
    if bytes[2] != 3 && bytes[2] != 5 && bytes[2] != 7 {
        return false;
    }
    matches!(bytes[3], 4 | 6 | 8)
}

/// Reads the mapping of the fields of the import.
///
/// The original reads the mapping from a header that carries the JSON of the
/// mapping in base64.
fn read_mapping(headers: &HeaderMap) -> Result<Option<ImportMapping>, VolantaError> {
    let Some(header) = headers.get(MAPPING_HEADER) else {
        return Ok(None);
    };
    let header = header
        .to_str()
        .map_err(|_| VolantaError::Invalid("invalid_volanta_mapping".to_owned()))?;
    if header.trim().is_empty() {
        return Ok(None);
    }
    let encoded: String = header
        .chars()
        .filter(|value| !value.is_whitespace())
        .collect();
    let decoded = BASE64
        .decode(encoded.as_bytes())
        .map_err(|_| VolantaError::Invalid("invalid_volanta_mapping".to_owned()))?;
    let Ok(document) = serde_json::from_slice::<Value>(&decoded) else {
        return Err(VolantaError::Invalid("invalid_volanta_mapping".to_owned()));
    };
    let Some(document) = document.as_object() else {
        return Err(VolantaError::Invalid("invalid_volanta_mapping".to_owned()));
    };
    ImportMapping::from_document(document)
        .map(Some)
        .ok_or_else(|| VolantaError::Invalid("invalid_volanta_mapping".to_owned()))
}

/// The mapping of the fields of the flights of Volanta.
#[derive(Clone, Debug)]
struct ImportMapping {
    overwrite_existing: bool,
    source_id: String,
    status: String,
    departure: String,
    arrival: String,
    out_time: String,
    in_time: String,
    block_duration: String,
    block_duration_unit: String,
    flight_no: String,
    aircraft_type: String,
    registration: String,
    remarks: String,
    diverted: String,
    alternate: String,
    route_array: String,
    latitude: String,
    longitude: String,
    sample_time: String,
    altitude: String,
    altitude_unit: String,
    /// The field that holds the speed of the aircraft.
    ///
    /// The original reads the field and stores the speed of the aircraft in
    /// the samples of the route, but the logbook keeps only the position and
    /// the altitude of the route.
    #[allow(dead_code)]
    ground_speed: String,
    /// The field that tells whether the aircraft stands on the ground.
    #[allow(dead_code)]
    on_ground: String,
    /// The field that holds the rate of climb of the aircraft.
    #[allow(dead_code)]
    vertical_speed: String,
    landing_array: String,
    landing_rate: String,
    landing_rate_unit: String,
    landing_rate_multiplier: f64,
    landing_time: String,
    landing_latitude: String,
    landing_longitude: String,
}

impl ImportMapping {
    /// Reads the mapping from the document of the frontend.
    ///
    /// The original reads the names of the fields without regard to case.
    fn from_document(document: &Map<String, Value>) -> Option<Self> {
        Some(Self {
            overwrite_existing: mapping_bool(document, "overwriteExistingVolantaImports"),
            source_id: mapping_string(document, "sourceId"),
            status: mapping_string(document, "status"),
            departure: mapping_string(document, "departure"),
            arrival: mapping_string(document, "arrival"),
            out_time: mapping_string(document, "outTime"),
            in_time: mapping_string(document, "inTime"),
            block_duration: mapping_string(document, "blockDuration"),
            block_duration_unit: mapping_unit(document, "blockDurationUnit", "seconds"),
            flight_no: mapping_string(document, "flightNo"),
            aircraft_type: mapping_string(document, "aircraftType"),
            registration: mapping_string(document, "registration"),
            remarks: mapping_string(document, "remarks"),
            diverted: mapping_string(document, "diverted"),
            alternate: mapping_string(document, "alternate"),
            route_array: mapping_string(document, "routeArray"),
            latitude: mapping_string(document, "latitude"),
            longitude: mapping_string(document, "longitude"),
            sample_time: mapping_string(document, "sampleTime"),
            altitude: mapping_string(document, "altitude"),
            altitude_unit: mapping_unit(document, "altitudeUnit", "feet"),
            ground_speed: mapping_string(document, "groundSpeed"),
            on_ground: mapping_string(document, "onGround"),
            vertical_speed: mapping_string(document, "verticalSpeed"),
            landing_array: mapping_string(document, "landingArray"),
            landing_rate: mapping_string(document, "landingRate"),
            landing_rate_unit: mapping_unit(document, "landingRateUnit", "feet_per_minute"),
            landing_rate_multiplier: mapping_double(document, "landingRateMultiplier")
                .unwrap_or(1.0),
            landing_time: mapping_string(document, "landingTime"),
            landing_latitude: mapping_string(document, "landingLatitude"),
            landing_longitude: mapping_string(document, "landingLongitude"),
        })
    }
}

/// Reads a field of the mapping.
fn mapping_value<'a>(document: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    document
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Reads a text of the mapping.
fn mapping_string(document: &Map<String, Value>, name: &str) -> String {
    mapping_value(document, name)
        .map(token_text)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Reads a unit of the mapping.
fn mapping_unit(document: &Map<String, Value>, name: &str, fallback: &str) -> String {
    let value = mapping_string(document, name);
    if value.is_empty() {
        fallback.to_owned()
    } else {
        value
    }
}

/// Reads a flag of the mapping.
fn mapping_bool(document: &Map<String, Value>, name: &str) -> bool {
    match mapping_value(document, name) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => value.trim().eq_ignore_ascii_case("true"),
        Some(Value::Number(value)) => value.as_f64().is_some_and(|value| value != 0.0),
        _ => false,
    }
}

/// Reads a number of the mapping.
fn mapping_double(document: &Map<String, Value>, name: &str) -> Option<f64> {
    match mapping_value(document, name) {
        Some(Value::Number(value)) => value.as_f64(),
        Some(Value::String(value)) => value.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// The flights of the archive that the original reads.
///
/// The original keeps every file of the archive that lives in a folder of
/// flights and that is not larger than 64 mebibytes.
fn flight_entries(archive: &mut ZipArchive<std::io::Cursor<Vec<u8>>>) -> Vec<usize> {
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        if entry.name().trim().is_empty() || entry.size() == 0 {
            continue;
        }
        if entry.size() > MAX_FLIGHT_BYTES {
            continue;
        }
        let full_name = entry.name().replace('\\', "/");
        let parts: Vec<&str> = full_name
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 2 {
            continue;
        }
        let parents = &parts[..parts.len() - 1];
        if parents
            .iter()
            .any(|part| part.eq_ignore_ascii_case("flights"))
        {
            entries.push(index);
        }
    }
    entries
}

/// Reads the flight of the archive with the given index.
fn read_flight(
    archive: &mut ZipArchive<std::io::Cursor<Vec<u8>>>,
    index: usize,
) -> Result<(String, Value), VolantaError> {
    let mut entry = archive
        .by_index(index)
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    let name = entry.name().to_owned();
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    let document = serde_json::from_str::<Value>(&text)
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    Ok((name, document))
}

/// Analyses the archive of the export.
fn analyze_zip(bytes: &[u8]) -> Result<Value, VolantaError> {
    if bytes.is_empty() {
        return Err(VolantaError::Invalid("empty_zip".to_owned()));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes.to_vec()))
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    let entries = flight_entries(&mut archive);
    if entries.is_empty() {
        return Err(VolantaError::Invalid("no_volanta_flights_found".to_owned()));
    }

    let mut scalars: Vec<CandidateAccumulator> = Vec::new();
    let mut arrays: Vec<ArrayAccumulator> = Vec::new();
    let mut sampled = 0_i64;
    for index in sample_indexes(entries.len(), ANALYSIS_SAMPLE_LIMIT) {
        let Ok((_, flight)) = read_flight(&mut archive, entries[index]) else {
            continue;
        };
        sampled += 1;
        collect_analysis_fields(&flight, "", 0, &mut scalars, &mut arrays);
    }
    if sampled == 0 {
        return Err(VolantaError::Invalid(
            "no_readable_volanta_flights_found".to_owned(),
        ));
    }

    let mut fields: Vec<FieldCandidate> = scalars
        .iter()
        .map(|accumulator| accumulator.to_candidate(sampled))
        .collect();
    fields.sort_by(|left, right| {
        right
            .present
            .cmp(&left.present)
            .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
    });
    let mut array_candidates: Vec<ArrayCandidate> = arrays
        .iter()
        .map(|accumulator| accumulator.to_candidate(sampled))
        .collect();
    array_candidates.sort_by(|left, right| {
        right
            .present
            .cmp(&left.present)
            .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
    });

    let mut suggested: Vec<(String, String)> = Vec::new();
    suggested.push((
        "sourceId".to_owned(),
        suggest_field(
            &fields,
            &[
                "id",
                "identifier",
                "reference",
                "index",
                "flightid",
                "sourceflightid",
                "importreference",
            ],
            &|value| value.len() >= 8,
        ),
    ));
    suggested.push((
        "status".to_owned(),
        suggest_field(
            &fields,
            &["status", "state", "flightstatus", "flightstate"],
            &|value| {
                value.eq_ignore_ascii_case("completed") || value.eq_ignore_ascii_case("complete")
            },
        ),
    ));
    suggested.push((
        "departure".to_owned(),
        suggest_field(
            &fields,
            &[
                "departureicao",
                "sourceicao",
                "originicao",
                "fromicao",
                "originicaocode",
                "sourceicaocode",
                "fromicaocode",
            ],
            &is_likely_icao,
        ),
    ));
    suggested.push((
        "arrival".to_owned(),
        suggest_field(
            &fields,
            &[
                "arrivalicao",
                "destinationicao",
                "targeticao",
                "toicao",
                "destinationicaocode",
                "targeticaocode",
                "toicaocode",
            ],
            &is_likely_icao,
        ),
    ));
    suggested.push((
        "outTime".to_owned(),
        suggest_field(
            &fields,
            &[
                "pushbacktime",
                "offblockstime",
                "blockofftime",
                "departuretime",
                "outtime",
                "creationtime",
                "creationdate",
            ],
            &|value| parse_mapped_date(value).is_some(),
        ),
    ));
    suggested.push((
        "inTime".to_owned(),
        suggest_field(
            &fields,
            &[
                "gatearrivaltime",
                "onblockstime",
                "arrivaltime",
                "intime",
                "completedtime",
                "endtime",
            ],
            &|value| parse_mapped_date(value).is_some(),
        ),
    ));
    suggested.push((
        "blockDuration".to_owned(),
        suggest_field(
            &fields,
            &[
                "effectiveblocktime",
                "actualblocktime",
                "adjustedblocktime",
                "correctedblocktime",
                "realblocktime",
                "totalblocktime",
                "blockduration",
            ],
            &is_numeric_text,
        ),
    ));
    suggested.push((
        "flightNo".to_owned(),
        suggest_field(
            &fields,
            &[
                "flightcode",
                "servicenumber",
                "flightnumber",
                "aircraftcall",
                "flightcall",
                "callsign",
                "radiocall",
                "callsign",
            ],
            &|value| !value.trim().is_empty() && value.chars().count() <= 16,
        ),
    ));
    suggested.push((
        "aircraftType".to_owned(),
        suggest_field(
            &fields,
            &[
                "aircrafticao",
                "aircrafttype",
                "aircraftcode",
                "planetype",
                "planename",
                "planetitle",
                "aircraftname",
            ],
            &|value| !value.trim().is_empty() && value.chars().count() <= 100,
        ),
    ));
    suggested.push((
        "registration".to_owned(),
        suggest_field(
            &fields,
            &[
                "registration",
                "aircraftregistration",
                "planereg",
                "tailnumber",
            ],
            &|value| !value.trim().is_empty() && value.chars().count() <= 20,
        ),
    ));
    suggested.push((
        "remarks".to_owned(),
        suggest_field(
            &fields,
            &["remarks", "note", "comment", "comments", "description"],
            &|_value| true,
        ),
    ));
    suggested.push((
        "diverted".to_owned(),
        suggest_field(
            &fields,
            &["isdiverted", "hasdiverted", "divertstatus", "diverted"],
            &is_boolean_text,
        ),
    ));
    suggested.push((
        "alternate".to_owned(),
        suggest_field(
            &fields,
            &[
                "diverticao",
                "alternateicao",
                "secondaryicao",
                "backupicao",
                "alternateicaocode",
                "diverticaocode",
            ],
            &is_likely_icao,
        ),
    ));

    // The route of the flight is the array that carries a latitude, a
    // longitude and a moment in most of the flights.
    let mut route_array: Option<&ArrayCandidate> = None;
    let mut route_score = i64::MIN;
    for candidate in &array_candidates {
        let latitude = suggest_field(
            &candidate.fields,
            &["latitude", "lat", "northsouth", "ycoordinate"],
            &is_latitude_text,
        );
        let longitude = suggest_field(
            &candidate.fields,
            &["longitude", "lon", "lng", "eastwest", "xcoordinate"],
            &is_longitude_text,
        );
        let time = suggest_field(
            &candidate.fields,
            &["time", "timestamp", "utc", "recordedat"],
            &|value| parse_mapped_date(value).is_some(),
        );
        if latitude.is_empty() || longitude.is_empty() || time.is_empty() {
            continue;
        }
        let score = score_name(
            &candidate.path,
            &[
                "trackpoints",
                "positions",
                "flightpath",
                "coordinates",
                "routepoints",
                "samples",
                "points",
            ],
        ) + candidate.present;
        if route_array.is_none() || score > route_score {
            route_array = Some(candidate);
            route_score = score;
        }
    }
    if let Some(candidate) = route_array {
        suggested.push(("routeArray".to_owned(), candidate.path.clone()));
        suggested.push((
            "latitude".to_owned(),
            suggest_field(
                &candidate.fields,
                &["latitude", "lat", "northsouth", "ycoordinate"],
                &is_latitude_text,
            ),
        ));
        suggested.push((
            "longitude".to_owned(),
            suggest_field(
                &candidate.fields,
                &["longitude", "lon", "lng", "eastwest", "xcoordinate"],
                &is_longitude_text,
            ),
        ));
        suggested.push((
            "sampleTime".to_owned(),
            suggest_field(
                &candidate.fields,
                &["time", "timestamp", "utc", "recordedat"],
                &|value| parse_mapped_date(value).is_some(),
            ),
        ));
        suggested.push((
            "altitude".to_owned(),
            suggest_field(
                &candidate.fields,
                &["altitude", "altitudeft", "height", "elevation"],
                &is_numeric_text,
            ),
        ));
        suggested.push((
            "groundSpeed".to_owned(),
            suggest_field(
                &candidate.fields,
                &["groundspeed", "groundspeedkt", "speed", "velocity"],
                &is_numeric_text,
            ),
        ));
        suggested.push((
            "onGround".to_owned(),
            suggest_field(
                &candidate.fields,
                &["onground", "isOnGround", "groundstatus", "surfacecontact"],
                &is_boolean_text,
            ),
        ));
    }

    // The landings of the flight live in another array that carries a rate.
    let mut landing_array: Option<&ArrayCandidate> = None;
    let mut landing_score = i64::MIN;
    for candidate in &array_candidates {
        let rate = suggest_field(
            &candidate.fields,
            &["landingrate", "ratefpm", "rate"],
            &is_numeric_text,
        );
        if rate.is_empty() {
            continue;
        }
        let score = score_name(
            &candidate.path,
            &[
                "flightevents",
                "eventlist",
                "events",
                "activitylog",
                "markers",
            ],
        ) + candidate.present;
        if landing_array.is_none() || score > landing_score {
            landing_array = Some(candidate);
            landing_score = score;
        }
    }
    let route_path = route_array
        .map(|candidate| candidate.path.clone())
        .unwrap_or_default();
    if let Some(candidate) = landing_array {
        if !candidate.path.eq_ignore_ascii_case(&route_path) {
            suggested.push(("landingArray".to_owned(), candidate.path.clone()));
            suggested.push((
                "landingRate".to_owned(),
                suggest_field(
                    &candidate.fields,
                    &["landingrate", "ratefpm", "rate"],
                    &is_numeric_text,
                ),
            ));
            suggested.push((
                "landingTime".to_owned(),
                suggest_field(&candidate.fields, &["time", "timestamp", "utc"], &|value| {
                    parse_mapped_date(value).is_some()
                }),
            ));
            suggested.push((
                "landingLatitude".to_owned(),
                suggest_field(
                    &candidate.fields,
                    &["latitude", "lat", "northsouth", "ycoordinate"],
                    &is_latitude_text,
                ),
            ));
            suggested.push((
                "landingLongitude".to_owned(),
                suggest_field(
                    &candidate.fields,
                    &["longitude", "lon", "lng", "eastwest", "xcoordinate"],
                    &is_longitude_text,
                ),
            ));
        }
    }

    let landing_path = landing_array
        .map(|candidate| candidate.path.clone())
        .unwrap_or_default();
    let rate_path = suggested_value(&suggested, "landingRate").unwrap_or_default();
    let example = find_example_flight(
        &mut archive,
        &entries,
        &sample_indexes(entries.len(), EXAMPLE_SAMPLE_LIMIT),
        &landing_path,
        &rate_path,
        &route_path,
        &suggested,
    );

    let mut suggested_map = Map::new();
    for (key, value) in &suggested {
        suggested_map.insert(key.clone(), Value::String(value.clone()));
    }
    let mut units = Map::new();
    units.insert("blockDurationUnit".to_owned(), json!("seconds"));
    units.insert("altitudeUnit".to_owned(), json!("feet"));
    units.insert("groundSpeedUnit".to_owned(), json!("knots"));

    Ok(json!({
        "success": true,
        "totalFlights": entries.len(),
        "sampledFlights": sampled,
        "fields": fields.iter().map(FieldCandidate::to_value).collect::<Vec<_>>(),
        "arrays": array_candidates.iter().map(ArrayCandidate::to_value).collect::<Vec<_>>(),
        "suggested": Value::Object(suggested_map),
        "suggestedUnits": Value::Object(units),
        "exampleFlight": example,
    }))
}

/// The values of the suggested mapping.
fn suggested_value(suggested: &[(String, String)], key: &str) -> Option<String> {
    suggested
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.clone())
}

/// The statistics of a field of the flights.
struct CandidateAccumulator {
    path: String,
    present: i64,
    examples: Vec<String>,
    types: Vec<String>,
    min_value: Option<f64>,
    max_value: Option<f64>,
}

impl CandidateAccumulator {
    /// The candidate of the field.
    fn to_candidate(&self, sampled: i64) -> FieldCandidate {
        FieldCandidate {
            path: self.path.clone(),
            kind: if self.types.len() == 1 {
                self.types[0].clone()
            } else {
                "mixed".to_owned()
            },
            present: self.present,
            sampled,
            confidence: round_half_even(self.present as f64 * 100.0 / sampled.max(1) as f64) as i64,
            examples: self.examples.clone(),
            min_value: self.min_value,
            max_value: self.max_value,
        }
    }

    /// Records a value of the field.
    fn observe(&mut self, value: &Value) {
        let kind = token_kind(value);
        if !self.types.contains(&kind) {
            self.types.push(kind);
        }
        if let Some(number) = value.as_f64() {
            if number.is_finite() {
                self.min_value = Some(self.min_value.map_or(number, |current| current.min(number)));
                self.max_value = Some(self.max_value.map_or(number, |current| current.max(number)));
            }
        }
        add_example(&mut self.examples, value);
    }
}

/// The statistics of an array of the flights.
struct ArrayAccumulator {
    path: String,
    present: i64,
    fields: HashMap<String, CandidateAccumulator>,
}

impl ArrayAccumulator {
    /// The candidate of the array.
    fn to_candidate(&self, sampled: i64) -> ArrayCandidate {
        let mut fields: Vec<FieldCandidate> = self
            .fields
            .values()
            .map(|accumulator| accumulator.to_candidate(self.present))
            .collect();
        fields.sort_by(|left, right| {
            right
                .present
                .cmp(&left.present)
                .then_with(|| left.path.to_lowercase().cmp(&right.path.to_lowercase()))
        });
        ArrayCandidate {
            path: self.path.clone(),
            present: self.present,
            sampled,
            confidence: round_half_even(self.present as f64 * 100.0 / sampled.max(1) as f64) as i64,
            fields,
        }
    }
}

/// The candidate of a field of the flights.
struct FieldCandidate {
    path: String,
    kind: String,
    present: i64,
    sampled: i64,
    confidence: i64,
    examples: Vec<String>,
    min_value: Option<f64>,
    max_value: Option<f64>,
}

impl FieldCandidate {
    /// The document of the candidate.
    fn to_value(&self) -> Value {
        json!({
            "path": self.path,
            "type": self.kind,
            "present": self.present,
            "sampled": self.sampled,
            "confidence": self.confidence,
            "examples": self.examples,
            "minValue": self.min_value,
            "maxValue": self.max_value,
        })
    }
}

/// The candidate of an array of the flights.
struct ArrayCandidate {
    path: String,
    present: i64,
    sampled: i64,
    confidence: i64,
    fields: Vec<FieldCandidate>,
}

impl ArrayCandidate {
    /// The document of the candidate.
    fn to_value(&self) -> Value {
        json!({
            "path": self.path,
            "present": self.present,
            "sampled": self.sampled,
            "confidence": self.confidence,
            "fields": self.fields.iter().map(FieldCandidate::to_value).collect::<Vec<_>>(),
        })
    }
}

/// Collects the fields and the arrays of a flight of the archive.
///
/// The original walks the document two levels deep.
fn collect_analysis_fields(
    value: &Value,
    parent_path: &str,
    depth: usize,
    scalars: &mut Vec<CandidateAccumulator>,
    arrays: &mut Vec<ArrayAccumulator>,
) {
    if depth > 2 {
        return;
    }
    let Some(object) = value.as_object() else {
        return;
    };
    for (name, child) in object {
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        match child {
            Value::Object(_) => {
                collect_analysis_fields(child, &path, depth + 1, scalars, arrays);
            }
            Value::Array(items) => {
                let object_items: Vec<&Value> = items
                    .iter()
                    .filter(|item| item.is_object())
                    .take(40)
                    .collect();
                if object_items.is_empty() {
                    continue;
                }
                let index = match arrays
                    .iter()
                    .position(|array| array.path.eq_ignore_ascii_case(&path))
                {
                    Some(index) => index,
                    None => {
                        arrays.push(ArrayAccumulator {
                            path: path.clone(),
                            present: 0,
                            fields: HashMap::new(),
                        });
                        arrays.len() - 1
                    }
                };
                arrays[index].present += 1;
                let mut seen: Vec<String> = Vec::new();
                for item in &object_items {
                    let Some(item) = item.as_object() else {
                        continue;
                    };
                    for (field, field_value) in item {
                        if field_value.is_array() || field_value.is_object() {
                            continue;
                        }
                        let key = field.to_lowercase();
                        let accumulator = arrays[index].fields.entry(key).or_insert_with(|| {
                            CandidateAccumulator {
                                path: field.clone(),
                                present: 0,
                                examples: Vec::new(),
                                types: Vec::new(),
                                min_value: None,
                                max_value: None,
                            }
                        });
                        accumulator.observe(field_value);
                        if !seen.iter().any(|name| name.eq_ignore_ascii_case(field)) {
                            seen.push(field.clone());
                        }
                    }
                }
                for field in &seen {
                    let key = field.to_lowercase();
                    if let Some(accumulator) = arrays[index].fields.get_mut(&key) {
                        accumulator.present += 1;
                    }
                }
            }
            Value::Null => {}
            _ => {
                let index = match scalars
                    .iter()
                    .position(|scalar| scalar.path.eq_ignore_ascii_case(&path))
                {
                    Some(index) => index,
                    None => {
                        scalars.push(CandidateAccumulator {
                            path: path.clone(),
                            present: 0,
                            examples: Vec::new(),
                            types: Vec::new(),
                            min_value: None,
                            max_value: None,
                        });
                        scalars.len() - 1
                    }
                };
                scalars[index].present += 1;
                scalars[index].observe(child);
            }
        }
    }
}

/// Records an example of a value.
///
/// The original keeps three examples of at most eighty characters.
fn add_example(examples: &mut Vec<String>, value: &Value) {
    if examples.len() >= 3 || value.is_null() {
        return;
    }
    let mut text = token_text(value).trim().to_owned();
    if text.chars().count() > 80 {
        text = format!("{}...", text.chars().take(77).collect::<String>());
    }
    if text.trim().is_empty() || examples.contains(&text) {
        return;
    }
    examples.push(text);
}

/// The kind of a value the way Newtonsoft names it.
fn token_kind(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(_) => "boolean".to_owned(),
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "integer".to_owned()
            } else {
                "float".to_owned()
            }
        }
        Value::String(_) => "string".to_owned(),
        Value::Array(_) => "array".to_owned(),
        Value::Object(_) => "object".to_owned(),
    }
}

/// Suggests the field of the flights that holds a value.
///
/// The original scores the names of the fields and the confidence of the
/// candidate and keeps the field with the highest score.
fn suggest_field(
    fields: &[FieldCandidate],
    aliases: &[&str],
    validator: &dyn Fn(&str) -> bool,
) -> String {
    let aliases: Vec<String> = aliases
        .iter()
        .map(|alias| normalize_name(alias))
        .filter(|alias| !alias.is_empty())
        .collect();
    let mut best_path = String::new();
    let mut best_score = i64::MIN;
    for field in fields {
        if !field.examples.is_empty()
            && !field
                .examples
                .iter()
                .any(|example| validator(example.as_str()))
        {
            continue;
        }
        let mut score = 0_i64;
        for (index, alias) in aliases.iter().enumerate() {
            let mut alias_score = score_name(&field.path, &[alias.as_str()]);
            if alias_score > 0 {
                alias_score += (aliases.len() as i64 - index as i64) * 3;
            }
            score = score.max(alias_score);
        }
        score += field.confidence / 5;
        if !field.examples.is_empty()
            && field
                .examples
                .iter()
                .all(|example| validator(example.as_str()))
        {
            score += 10;
        }
        if score > best_score {
            best_score = score;
            best_path = field.path.clone();
        }
    }
    if best_score < 45 {
        return String::new();
    }
    best_path
}

/// Scores the name of a field against the names that the original expects.
fn score_name(path: &str, aliases: &[&str]) -> i64 {
    let normalized = normalize_name(path);
    let leaf = normalize_name(path.rsplit('/').next().unwrap_or(path));
    let mut best = 0_i64;
    for alias in aliases {
        let alias = normalize_name(alias);
        if leaf == alias {
            best = best.max(100);
        } else if normalized.ends_with(&alias) {
            best = best.max(85);
        } else if normalized.contains(&alias) || alias.contains(&leaf) {
            best = best.max(55);
        }
    }
    let depth = path.chars().filter(|character| *character == '/').count() as i64;
    (best - depth * 12).max(0)
}

/// Removes every character that is not a letter or a digit.
///
/// The original compares the names of the fields without the punctuation and
/// without regard to case.
fn normalize_name(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(|character| character.to_lowercase())
        .collect()
}

/// The indexes of the flights that the analysis samples.
///
/// The original spreads the samples over the whole archive.
fn sample_indexes(count: usize, limit: usize) -> Vec<usize> {
    let samples = limit.min(count);
    if samples == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![0];
    }
    let denominator = samples.saturating_sub(1).max(1) as f64;
    let mut indexes = Vec::new();
    for index in 0..samples {
        let position = round_half_even(index as f64 * (count - 1) as f64 / denominator) as usize;
        let position = position.min(count - 1);
        if !indexes.contains(&position) {
            indexes.push(position);
        }
    }
    indexes
}

/// Finds the flight of the archive that shows the fields best.
fn find_example_flight(
    archive: &mut ZipArchive<std::io::Cursor<Vec<u8>>>,
    entries: &[usize],
    sample_indexes: &[usize],
    landing_array_path: &str,
    rate_path: &str,
    route_array_path: &str,
    suggested: &[(String, String)],
) -> Value {
    let latitude_path = suggested_value(suggested, "latitude").unwrap_or_default();
    let longitude_path = suggested_value(suggested, "longitude").unwrap_or_default();

    let mut best_flight: Option<Value> = None;
    let mut best_landing: Option<Value> = None;
    let mut best_flight_id = String::new();
    let mut best_date = i64::MIN;
    let mut best_score = i64::MIN;

    for index in sample_indexes {
        let Some(entry_index) = entries.get(*index) else {
            continue;
        };
        let Ok((name, flight)) = read_flight(archive, *entry_index) else {
            continue;
        };
        let state = suggested_string(&flight, suggested, "status");
        if !state.trim().is_empty()
            && !state.eq_ignore_ascii_case("completed")
            && !state.eq_ignore_ascii_case("complete")
        {
            continue;
        }

        let mut landing_events: Vec<(Value, f64)> = Vec::new();
        if !landing_array_path.trim().is_empty() && !rate_path.trim().is_empty() {
            if let Some(Value::Array(items)) = mapped_value(&flight, landing_array_path) {
                for item in items {
                    let Some(item) = item.as_object() else {
                        continue;
                    };
                    if volanta_bool(item, &["isHidden", "hidden"]) {
                        continue;
                    }
                    let Some(rate) = mapped_double(item, rate_path) else {
                        continue;
                    };
                    if !rate.is_finite() || rate.abs() <= f64::EPSILON {
                        continue;
                    }
                    landing_events.push((Value::Object(item.clone()), rate));
                }
            }
        }
        let plausible = landing_events
            .iter()
            .filter(|(_, rate)| rate.abs() >= 20.0 && rate.abs() <= 2000.0)
            .min_by(|left, right| {
                (left.1.abs() - 250.0)
                    .abs()
                    .total_cmp(&(right.1.abs() - 250.0).abs())
            })
            .map(|(item, _)| item.clone());

        let out_time = suggested_date(&flight, suggested, "outTime");
        let in_time = suggested_date(&flight, suggested, "inTime");
        let sortable_date = out_time.or(in_time).unwrap_or(i64::MIN);
        let departure = suggested_string(&flight, suggested, "departure");
        let arrival = suggested_string(&flight, suggested, "arrival");
        let duration_seconds = match (out_time, in_time) {
            (Some(out_time), Some(in_time)) => Some((in_time - out_time) as f64 / 1_000_000.0),
            _ => None,
        };
        let route_points =
            example_route_points(&flight, route_array_path, &latitude_path, &longitude_path);
        let route_extent = route_extent_nm(&route_points);
        let mut completeness = [
            "status",
            "departure",
            "arrival",
            "outTime",
            "inTime",
            "blockDuration",
            "flightNo",
            "aircraftType",
            "registration",
        ]
        .iter()
        .filter(|key| !suggested_string(&flight, suggested, key).trim().is_empty())
        .count() as i64;
        if route_points.len() >= 2 {
            completeness += 1;
        }
        if let Some(Value::Array(items)) = mapped_value(&flight, route_array_path) {
            for key in ["altitude", "groundSpeed"] {
                let path = suggested_value(suggested, key).unwrap_or_default();
                if !path.trim().is_empty()
                    && items.iter().filter(|item| item.is_object()).any(|item| {
                        !mapped_string(item.as_object().unwrap_or(&Map::new()), &path)
                            .trim()
                            .is_empty()
                    })
                {
                    completeness += 1;
                }
            }
        }
        if plausible.is_some() {
            completeness += 1;
        }

        let is_completed =
            state.eq_ignore_ascii_case("completed") || state.eq_ignore_ascii_case("complete");
        let has_complete_times = duration_seconds.is_some_and(|duration| duration > 0.0);
        let useful_duration =
            duration_seconds.is_some_and(|duration| (900.0..=86_400.0).contains(&duration));
        let useful_route = route_points.len() >= 12 && route_extent >= 8.0;
        let has_core_data = !departure.trim().is_empty()
            && !arrival.trim().is_empty()
            && has_complete_times
            && !suggested_string(&flight, suggested, "aircraftType")
                .trim()
                .is_empty()
            && !suggested_string(&flight, suggested, "registration")
                .trim()
                .is_empty();

        let mut score = completeness * 20_000;
        if is_completed && has_core_data && useful_duration && useful_route && plausible.is_some() {
            score += 1_000_000;
        }
        if is_completed {
            score += 150_000;
        }
        if has_core_data {
            score += 100_000;
        }
        if useful_duration {
            score += 80_000;
        }
        if useful_route {
            score += 80_000;
        }
        if plausible.is_some() {
            score += 60_000;
        }
        if !departure.eq_ignore_ascii_case(&arrival) {
            score += 30_000;
        }
        if route_points.len() >= 50 {
            score += 10_000;
        }
        if route_extent >= 50.0 {
            score += 10_000;
        }

        if best_flight.is_none()
            || (score >= best_score && (score != best_score || sortable_date > best_date))
        {
            let mut source_id = suggested_string(&flight, suggested, "sourceId");
            if source_id.trim().is_empty() {
                source_id = file_name_without_extension(&name);
            }
            best_flight = Some(flight);
            best_landing = plausible;
            best_flight_id = source_id;
            best_date = sortable_date;
            best_score = score;
        }
    }

    let Some(best_flight) = best_flight else {
        return Value::Null;
    };
    let mut fields = Map::new();
    let mut arrays = Map::new();
    let mut array_items = Map::new();
    collect_example_values(
        &best_flight,
        "",
        0,
        &mut fields,
        &mut arrays,
        &mut array_items,
        landing_array_path,
        best_landing.as_ref(),
        route_array_path,
    );
    json!({
        "flightId": best_flight_id,
        "fields": Value::Object(fields),
        "arrays": Value::Object(arrays),
        "arrayItems": Value::Object(array_items),
        "routeArrayPath": route_array_path,
        "latitudePath": latitude_path,
        "longitudePath": longitude_path,
        "routePoints": example_route_points(&best_flight, route_array_path, &latitude_path, &longitude_path)
            .iter()
            .map(|point| json!([point[0], point[1]]))
            .collect::<Vec<_>>(),
    })
}

/// Collects the values of the example flight.
#[allow(clippy::too_many_arguments)]
fn collect_example_values(
    value: &Value,
    parent_path: &str,
    depth: usize,
    fields: &mut Map<String, Value>,
    arrays: &mut Map<String, Value>,
    array_items: &mut Map<String, Value>,
    landing_array_path: &str,
    landing_event: Option<&Value>,
    route_array_path: &str,
) {
    if depth > 2 {
        return;
    }
    let Some(object) = value.as_object() else {
        return;
    };
    for (name, child) in object {
        let path = if parent_path.is_empty() {
            name.clone()
        } else {
            format!("{parent_path}/{name}")
        };
        match child {
            Value::Object(_) => collect_example_values(
                child,
                &path,
                depth + 1,
                fields,
                arrays,
                array_items,
                landing_array_path,
                landing_event,
                route_array_path,
            ),
            Value::Array(items) => {
                let object_items: Vec<&Value> =
                    items.iter().filter(|item| item.is_object()).collect();
                if object_items.is_empty() {
                    continue;
                }
                let representative = if path.eq_ignore_ascii_case(landing_array_path) {
                    landing_event
                        .cloned()
                        .unwrap_or_else(|| object_items[0].clone())
                } else if path.eq_ignore_ascii_case(route_array_path) {
                    object_items[object_items.len() / 2].clone()
                } else {
                    object_items[0].clone()
                };
                arrays.insert(path.clone(), example_item(&representative));
                let preview = EXAMPLE_ROUTE_LIMIT.min(object_items.len());
                let mut indexes = Vec::new();
                for index in 0..preview {
                    let position = if object_items.len() == 1 {
                        0
                    } else {
                        round_half_even(
                            index as f64 * (object_items.len() - 1) as f64
                                / (preview.saturating_sub(1).max(1) as f64),
                        ) as usize
                    };
                    let position = position.min(object_items.len() - 1);
                    if !indexes.contains(&position) {
                        indexes.push(position);
                    }
                }
                let items: Vec<Value> = indexes
                    .into_iter()
                    .map(|index| example_item(object_items[index]))
                    .collect();
                array_items.insert(path.clone(), Value::Array(items));
            }
            _ => {
                fields.insert(path.clone(), Value::String(example_value(child)));
            }
        }
    }
}

/// The values of one item of an array.
fn example_item(value: &Value) -> Value {
    let mut item = Map::new();
    if let Some(object) = value.as_object() {
        for (name, child) in object {
            if child.is_array() || child.is_object() {
                continue;
            }
            item.insert(name.clone(), Value::String(example_value(child)));
        }
    }
    Value::Object(item)
}

/// The text of a value of the example flight.
fn example_value(value: &Value) -> String {
    if value.is_null() {
        return String::new();
    }
    token_text(value).trim().to_owned()
}

/// The points of the route of the example flight.
fn example_route_points(
    flight: &Value,
    route_array_path: &str,
    latitude_path: &str,
    longitude_path: &str,
) -> Vec<[f64; 2]> {
    if route_array_path.trim().is_empty()
        || latitude_path.trim().is_empty()
        || longitude_path.trim().is_empty()
    {
        return Vec::new();
    }
    let Some(Value::Array(items)) = mapped_value(flight, route_array_path) else {
        return Vec::new();
    };
    let mut points = Vec::new();
    for item in items {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(latitude) = parse_coordinate(&mapped_string(item, latitude_path)) else {
            continue;
        };
        let Some(longitude) = parse_coordinate(&mapped_string(item, longitude_path)) else {
            continue;
        };
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            continue;
        }
        points.push([latitude, longitude]);
    }
    if points.len() <= EXAMPLE_ROUTE_LIMIT {
        return points;
    }
    sample_indexes(points.len(), EXAMPLE_ROUTE_LIMIT)
        .into_iter()
        .map(|index| points[index])
        .collect()
}

/// The largest distance of the route of the example flight.
fn route_extent_nm(points: &[[f64; 2]]) -> f64 {
    if points.len() < 2 {
        return 0.0;
    }
    let first = points[0];
    points[1..]
        .iter()
        .map(|point| great_circle_distance_nm(first[0], first[1], point[0], point[1]))
        .fold(0.0_f64, f64::max)
}

/// The distance of two places in nautical miles.
fn great_circle_distance_nm(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let delta_lat = to_radians(lat2 - lat1);
    let delta_lon = to_radians(lon2 - lon1);
    let a = (delta_lat / 2.0).sin().powi(2)
        + to_radians(lat1).cos() * to_radians(lat2).cos() * (delta_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    3440.065 * c
}

/// Turns degrees into radians.
fn to_radians(degrees: f64) -> f64 {
    degrees * std::f64::consts::PI / 180.0
}

/// The value of a suggested field of a flight.
fn suggested_string(flight: &Value, suggested: &[(String, String)], key: &str) -> String {
    let path = suggested_value(suggested, key).unwrap_or_default();
    if path.trim().is_empty() {
        return String::new();
    }
    match mapped_value(flight, &path) {
        Some(token) if !token.is_null() && !token.is_object() && !token.is_array() => {
            token_text(token).trim().to_owned()
        }
        _ => String::new(),
    }
}

/// The moment of a suggested field of a flight.
fn suggested_date(flight: &Value, suggested: &[(String, String)], key: &str) -> Option<i64> {
    let value = suggested_string(flight, suggested, key);
    parse_mapped_date(&value)
}

/// Imports the flights of the archive into the logbook of the account.
fn import_zip(
    state: &AppState,
    path: &Path,
    bytes: &[u8],
    requested_job_id: &str,
    mapping: Option<&ImportMapping>,
) -> Result<ImportResult, VolantaError> {
    if bytes.is_empty() {
        return Err(VolantaError::Invalid("empty_zip".to_owned()));
    }
    let job_id = state.import_progress.begin("Volanta", requested_job_id)?;
    let mut result = ImportResult {
        success: false,
        source: "Volanta".to_owned(),
        ..ImportResult::default()
    };

    let outcome = import_entries(state, path, bytes, mapping, &job_id, &mut result);
    match outcome {
        Ok(()) => {
            state.import_progress.complete(
                &job_id,
                result.total_flights,
                result.imported,
                result.skipped,
                result.duplicates,
            );
            result.success = true;
            Ok(result)
        }
        Err(error) => {
            let message = match &error {
                VolantaError::Invalid(message) | VolantaError::Failed(message) => message.clone(),
            };
            state.import_progress.fail(&job_id, &message);
            Err(error)
        }
    }
}

/// Imports the flights of the archive into the logbook of the account.
fn import_entries(
    state: &AppState,
    path: &Path,
    bytes: &[u8],
    mapping: Option<&ImportMapping>,
    job_id: &str,
    result: &mut ImportResult,
) -> Result<(), VolantaError> {
    super::logbook::ensure_logbook_exists(path)
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    state.import_progress.update(
        job_id,
        "Backing up existing logbook",
        2,
        0,
        0,
        result.imported,
        result.skipped,
        result.duplicates,
    );
    write_backup(path)?;
    state.import_progress.update(
        job_id,
        "Reading existing logbook",
        3,
        0,
        0,
        result.imported,
        result.skipped,
        result.duplicates,
    );

    let mut entries = state
        .logbook
        .entries(path)
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    if mapping.is_some_and(|mapping| mapping.overwrite_existing) {
        let before = entries.len();
        entries.retain(|entry| extract_note_value(&entry.notes, "volantaFlightId:").is_empty());
        result.removed_existing_volanta = (before - entries.len()) as i64;
    }

    let mut imported_ids: Vec<String> = Vec::new();
    let mut signatures: Vec<String> = Vec::new();
    for entry in &entries {
        let existing = extract_note_value(&entry.notes, "volantaFlightId:");
        if !existing.is_empty() {
            imported_ids.push(existing.to_lowercase());
        }
        let signature = import_signature(entry);
        if !signature.is_empty() {
            signatures.push(signature.to_lowercase());
        }
    }

    let mut next_id = entries
        .iter()
        .filter_map(|entry| entry.id.trim().parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        + 1;

    let mut archive = ZipArchive::new(Cursor::new(bytes.to_vec()))
        .map_err(|error| VolantaError::Failed(error.to_string()))?;
    let flight_entries = flight_entries(&mut archive);
    result.total_flights = flight_entries.len() as i64;
    if result.total_flights == 0 {
        return Err(VolantaError::Invalid("no_volanta_flights_found".to_owned()));
    }
    state.import_progress.update(
        job_id,
        &format!("Preparing {} flights", result.total_flights),
        4,
        0,
        result.total_flights,
        result.imported,
        result.skipped,
        result.duplicates,
    );

    let mut processed = 0_i64;
    for index in flight_entries {
        let outcome = convert_flight(&mut archive, index, mapping);
        match outcome {
            Ok(Some(converted)) => {
                let volanta_id = extract_note_value(&converted.notes, "volantaFlightId:");
                let signature = import_signature(&converted);
                let duplicate = (!volanta_id.is_empty()
                    && imported_ids
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&volanta_id)))
                    || (!signature.is_empty()
                        && signatures
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&signature)));
                if duplicate {
                    result.duplicates += 1;
                } else {
                    let mut converted = converted;
                    converted.id = format!("{next_id:011}");
                    next_id += 1;
                    entries.push(converted);
                    if !volanta_id.is_empty() {
                        imported_ids.push(volanta_id.to_lowercase());
                    }
                    if !signature.is_empty() {
                        signatures.push(signature.to_lowercase());
                    }
                    result.imported += 1;
                }
            }
            Ok(None) => {
                result.skipped += 1;
            }
            Err(message) => {
                result.skipped += 1;
                if result.errors.len() < MAX_REPORTED_ERRORS {
                    let name = archive
                        .by_index(index)
                        .map(|entry| file_name(entry.name()))
                        .unwrap_or_default();
                    result.errors.push(format!("{name}: {message}"));
                }
            }
        }
        processed += 1;
        let percent =
            5 + ((processed as f64 / result.total_flights.max(1) as f64) * 90.0).floor() as i64;
        state.import_progress.update(
            job_id,
            &format!("Processing flight {processed} of {}", result.total_flights),
            percent.min(95),
            processed,
            result.total_flights,
            result.imported,
            result.skipped,
            result.duplicates,
        );
    }

    if result.imported > 0 || result.removed_existing_volanta > 0 {
        state.import_progress.update(
            job_id,
            "Saving logbook",
            97,
            processed,
            result.total_flights,
            result.imported,
            result.skipped,
            result.duplicates,
        );
        state
            .logbook
            .replace(path, &entries)
            .map_err(|error| VolantaError::Failed(error.to_string()))?;
    }
    Ok(())
}

/// Converts a flight of the archive into a flight of the logbook.
///
/// The original answers `None` when the flight of the archive did not run.
fn convert_flight(
    archive: &mut ZipArchive<std::io::Cursor<Vec<u8>>>,
    index: usize,
    mapping: Option<&ImportMapping>,
) -> Result<Option<LogbookEntry>, String> {
    let (name, flight) = read_flight(archive, index).map_err(|error| match error {
        VolantaError::Invalid(message) | VolantaError::Failed(message) => message,
    })?;
    let object = flight
        .as_object()
        .ok_or_else(|| "the flight of the archive is not a document".to_owned())?;

    let schema = match mapping {
        Some(mapping) => build_mapped_route_schema(object, mapping),
        None => find_route_schema(object),
    };
    if mapping.is_none() && !looks_like_volanta_flight(object, schema.as_ref()) {
        return Err("invalid_volanta_flight_record".to_owned());
    }

    let state = match mapping {
        Some(mapping) => mapped_string(object, &mapping.status),
        None => volanta_string(object, &["state", "status", "flight.state"]),
    };
    if !state.trim().is_empty()
        && !state.eq_ignore_ascii_case("completed")
        && !state.eq_ignore_ascii_case("complete")
    {
        return Ok(None);
    }
    if mapping.is_some()
        && schema.is_none()
        && mapped_string(object, &mapping.unwrap().out_time)
            .trim()
            .is_empty()
        && mapped_string(object, &mapping.unwrap().in_time)
            .trim()
            .is_empty()
    {
        return Err("mapped_fields_not_present_in_record".to_owned());
    }

    let mut source_id = match mapping {
        Some(mapping) => mapped_string(object, &mapping.source_id),
        None => volanta_string(
            object,
            &[
                "id",
                "key",
                "index",
                "flight.id",
                "imported.flight.id",
                "reference",
                "session.guid",
                "session.key",
            ],
        ),
    };
    if source_id.trim().is_empty() {
        source_id = file_name_without_extension(&name);
    }

    let mut departure = match mapping {
        Some(mapping) => mapped_string(object, &mapping.departure),
        None => volanta_string(
            object,
            &[
                "from.icao",
                "from.icaoCode",
                "source.icao",
                "source.icaoCode",
                "origin.icao",
                "origin.icaoCode",
                "departure.icao",
                "departure.icaoCode",
            ],
        ),
    }
    .to_uppercase();
    let mut arrival = match mapping {
        Some(mapping) => mapped_string(object, &mapping.arrival),
        None => volanta_string(
            object,
            &[
                "arrival.icao",
                "arrival.icaoCode",
                "target.icao",
                "target.icaoCode",
                "destination.icao",
                "destination.icaoCode",
            ],
        ),
    }
    .to_uppercase();
    let diverted = match mapping {
        Some(mapping) => mapped_bool(object, &mapping.diverted),
        None => volanta_bool(object, &["is.diverted", "divert.status", "diverted"]),
    };
    let mut alternate = match mapping {
        Some(mapping) => mapped_string(object, &mapping.alternate),
        None => volanta_string(
            object,
            &[
                "secondary.icao",
                "secondary.icaoCode",
                "alternate.icao",
                "alternate.icaoCode",
            ],
        ),
    }
    .to_uppercase();
    if diverted {
        let divert = match mapping {
            Some(_) => alternate.clone(),
            None => volanta_string(object, &["divert.icao", "divert.icaoCode"]).to_uppercase(),
        };
        if !divert.trim().is_empty() {
            alternate = divert;
        }
    }
    if diverted && !alternate.trim().is_empty() {
        arrival = alternate.clone();
    }
    departure = departure.trim().to_owned();
    arrival = arrival.trim().to_owned();

    let block_seconds = match mapping {
        Some(mapping) => convert_duration_to_seconds(
            mapped_double(object, &mapping.block_duration).unwrap_or(0.0),
            &mapping.block_duration_unit,
        ),
        None => [
            "effective.block.time",
            "actual.block.time",
            "block.duration",
            "adjusted.block.time",
            "total.block.time",
            "actual.flight.time",
            "adjusted.flight.time",
        ]
        .iter()
        .find_map(|key| volanta_double(object, &[key]))
        .unwrap_or(0.0),
    };

    let samples = route_samples(schema.as_ref(), mapping).unwrap_or_default();
    let first_sample = samples.iter().filter_map(|sample| sample.utc).min();
    let last_sample = samples.iter().filter_map(|sample| sample.utc).max();

    let pushback = match mapping {
        Some(mapping) => parse_mapped_date(&mapped_string(object, &mapping.out_time)),
        None => volanta_date(
            object,
            &[
                "pushback.time",
                "departure.time",
                "out.time",
                "block.off.time",
            ],
        ),
    };
    let created = match mapping {
        Some(_) => None,
        None => volanta_date(
            object,
            &[
                "creation.time",
                "creation.date",
                "created.time",
                "createdAt",
                "created.at",
                "date.created",
            ],
        ),
    };
    let arrival_time = match mapping {
        Some(mapping) => parse_mapped_date(&mapped_string(object, &mapping.in_time)),
        None => volanta_date(
            object,
            &[
                "arrival.time",
                "gate.arrival.time",
                "in.time",
                "completed.time",
                "completion.time",
                "ended.time",
                "end.time",
                "on.blocks.time",
            ],
        ),
    };
    let mut out_utc = pushback.or(created).or(first_sample);
    let mut in_utc = arrival_time.or(last_sample);
    if in_utc.is_none() {
        if let (Some(out), true) = (out_utc, block_seconds > 0.0) {
            in_utc = Some(out + (block_seconds * 1_000_000.0).round() as i64);
        }
    }
    if out_utc.is_none() {
        if let (Some(in_utc), true) = (in_utc, block_seconds > 0.0) {
            out_utc = Some(in_utc - (block_seconds * 1_000_000.0).round() as i64);
        }
    }
    if mapping.is_none() && (out_utc.is_none() || in_utc.is_none()) {
        if let Some(any) = find_any_top_level_date(object) {
            if out_utc.is_none() {
                out_utc = Some(any);
            }
            if in_utc.is_none() && block_seconds > 0.0 {
                in_utc = Some(any + (block_seconds * 1_000_000.0).round() as i64);
            }
            if out_utc.is_none() && block_seconds > 0.0 {
                if let Some(in_utc) = in_utc {
                    out_utc = Some(in_utc - (block_seconds * 1_000_000.0).round() as i64);
                }
            }
        }
    }
    if out_utc.is_none() && in_utc.is_none() {
        return Err("missing_volanta_times".to_owned());
    }
    let out_utc = out_utc.or(in_utc);
    let in_utc = in_utc.or(out_utc);

    let route = prepare_imported_route(&samples);

    let out_lat_lon = match mapping {
        Some(_) => route
            .first()
            .map(|sample| vec![sample.latitude, sample.longitude]),
        None => airport_lat_lon(object, "from")
            .or_else(|| airport_lat_lon(object, "source"))
            .or_else(|| airport_lat_lon(object, "origin"))
            .or_else(|| {
                route
                    .first()
                    .map(|sample| vec![sample.latitude, sample.longitude])
            }),
    };
    let in_lat_lon = match mapping {
        Some(_) => route
            .last()
            .map(|sample| vec![sample.latitude, sample.longitude]),
        None => airport_lat_lon(object, "target")
            .or_else(|| airport_lat_lon(object, "arrival"))
            .or_else(|| airport_lat_lon(object, "destination"))
            .or_else(|| {
                route
                    .last()
                    .map(|sample| vec![sample.latitude, sample.longitude])
            }),
    };

    let total_hours = if block_seconds > 0.0 {
        block_seconds / 3600.0
    } else {
        match (out_utc, in_utc) {
            (Some(out_utc), Some(in_utc)) if in_utc >= out_utc => {
                (in_utc - out_utc) as f64 / 3_600_000_000.0
            }
            _ => 0.0,
        }
    };

    let volanta_remarks = match mapping {
        Some(mapping) => mapped_string(object, &mapping.remarks),
        None => volanta_string(object, &["note", "remarks", "comment", "comments"]),
    };
    let mut remarks = if volanta_remarks.trim().is_empty() {
        "Volanta Import".to_owned()
    } else {
        format!("Volanta Import; {volanta_remarks}")
    };
    if diverted && !remarks.to_lowercase().contains("diversion") {
        remarks.push_str("; Diversion");
    }

    let landing_events = landing_events(object, mapping).unwrap_or_default();

    let flight_no = match mapping {
        Some(mapping) => mapped_string(object, &mapping.flight_no),
        None => volanta_string(object, &["flight.code", "aircraft.call", "callsign"]),
    };
    let aircraft_type = match mapping {
        Some(mapping) => mapped_string(object, &mapping.aircraft_type),
        None => volanta_string(
            object,
            &[
                "aircraft.icao",
                "aircraft.type",
                "aircraft.title",
                "plane.title",
                "plane.name",
                "aircraft.name",
            ],
        ),
    };
    let registration = match mapping {
        Some(mapping) => mapped_string(object, &mapping.registration),
        None => volanta_string(object, &["registration", "aircraft.registration"]),
    };

    let date = out_utc.or(in_utc).map(format_date).unwrap_or_default();

    Ok(Some(LogbookEntry {
        id: String::new(),
        date,
        flight_no,
        aircraft_type,
        registration,
        departure,
        arrival,
        out_lat_lon,
        in_lat_lon,
        out_z: out_utc.map(format_clock).unwrap_or_default(),
        in_z: in_utc.map(format_clock).unwrap_or_default(),
        total_time: round_away(total_hours, 2.0),
        night: 0.0,
        landings: 0,
        role: "PIC".to_owned(),
        engine: "ME".to_owned(),
        captain: "Self".to_owned(),
        other_crew: String::new(),
        remarks,
        notes: format!("volantaFlightId:{source_id}"),
        landing_events,
        route_polyline: encode_polyline(&route),
        route_alt_ft: route
            .iter()
            .map(|sample| round_away(sample.altitude, 0.0) as i64)
            .collect(),
        repair_gap_indices: Vec::new(),
    }))
}

/// The schema of the route of a flight.
struct RouteSchema {
    points: Vec<Value>,
    latitude_key: String,
    longitude_key: String,
    time_key: String,
    altitude_key: Option<String>,
    confidence: i64,
}

/// A point of the route of a flight.
#[derive(Clone, Copy, Debug)]
struct FlightSample {
    utc: Option<i64>,
    latitude: f64,
    longitude: f64,
    altitude: f64,
}

/// Builds the schema of the route of a flight from the mapping of the import.
fn build_mapped_route_schema(
    flight: &Map<String, Value>,
    mapping: &ImportMapping,
) -> Option<RouteSchema> {
    if mapping.route_array.trim().is_empty()
        || mapping.latitude.trim().is_empty()
        || mapping.longitude.trim().is_empty()
        || mapping.sample_time.trim().is_empty()
    {
        return None;
    }
    let Some(Value::Array(points)) = mapped_token(flight, &mapping.route_array) else {
        return None;
    };
    Some(RouteSchema {
        points: points.clone(),
        latitude_key: mapping.latitude.clone(),
        longitude_key: mapping.longitude.clone(),
        time_key: mapping.sample_time.clone(),
        altitude_key: Some(mapping.altitude.clone()),
        confidence: 100,
    })
}

/// Finds the schema of the route of a flight.
///
/// The original looks for the known names of the route first and searches the
/// other arrays of the flight afterwards.
fn find_route_schema(flight: &Map<String, Value>) -> Option<RouteSchema> {
    for route_key in [
        "track.points",
        "positions",
        "flight.path",
        "route.points",
        "route.path",
        "samples",
        "points",
    ] {
        if let Some(Value::Array(points)) = volanta_token(flight, route_key) {
            if let Some(schema) = try_build_route_schema(points, true) {
                return Some(schema);
            }
        }
    }
    let mut best: Option<RouteSchema> = None;
    for array in enumerate_arrays(flight, 0) {
        if let Some(schema) = try_build_route_schema(&array, false) {
            if best
                .as_ref()
                .is_none_or(|current| schema.confidence > current.confidence)
            {
                best = Some(schema);
            }
        }
    }
    best
}

/// The arrays of a flight.
fn enumerate_arrays(value: &Map<String, Value>, depth: usize) -> Vec<Vec<Value>> {
    if depth > 4 {
        return Vec::new();
    }
    let mut arrays = Vec::new();
    for child in value.values() {
        match child {
            Value::Array(items) => arrays.push(items.clone()),
            Value::Object(child) => arrays.extend(enumerate_arrays(child, depth + 1)),
            _ => {}
        }
    }
    arrays
}

/// Builds the schema of an array of points.
fn try_build_route_schema(points: &[Value], known_route: bool) -> Option<RouteSchema> {
    let object_points: Vec<&Map<String, Value>> = points
        .iter()
        .filter_map(|point| point.as_object())
        .take(40)
        .collect();
    let minimum = if known_route { 1 } else { 3 };
    if object_points.len() < minimum {
        return None;
    }

    let latitude_key = find_alias_key(
        &object_points,
        &[
            "north.south",
            "latitude",
            "lat",
            "position.latitude",
            "position.lat",
        ],
        &|value| parse_coordinate(value).is_some_and(|degrees| (-90.0..=90.0).contains(&degrees)),
        None,
    )
    .or_else(|| find_coordinate_key(&object_points, true, None));
    let longitude_key = find_alias_key(
        &object_points,
        &[
            "longitude",
            "lon",
            "lng",
            "position.longitude",
            "position.lon",
            "east.west",
        ],
        &|value| parse_coordinate(value).is_some_and(|degrees| (-180.0..=180.0).contains(&degrees)),
        latitude_key.as_deref(),
    )
    .or_else(|| find_coordinate_key(&object_points, false, latitude_key.as_deref()));
    let time_key = find_alias_key(
        &object_points,
        &[
            "time",
            "timestamp",
            "utc",
            "sim.zulu.time",
            "date.time",
            "recorded.at",
        ],
        &|value| parse_volanta_date(value).is_some(),
        None,
    )
    .or_else(|| find_time_key(&object_points));

    let (Some(latitude_key), Some(longitude_key), Some(time_key)) =
        (latitude_key, longitude_key, time_key)
    else {
        return None;
    };

    let valid_points = object_points
        .iter()
        .filter(|point| {
            parse_coordinate(&volanta_string(point, &[&latitude_key]))
                .is_some_and(|degrees| (-90.0..=90.0).contains(&degrees))
                && parse_coordinate(&volanta_string(point, &[&longitude_key]))
                    .is_some_and(|degrees| (-180.0..=180.0).contains(&degrees))
                && parse_volanta_date(&volanta_string(point, &[&time_key])).is_some()
        })
        .count();
    let required = if known_route {
        1
    } else {
        (object_points.len() as f64 * 0.7).ceil().max(3.0) as usize
    };
    if valid_points < required {
        return None;
    }

    let altitude_key = find_numeric_key(
        &object_points,
        &[
            "altitude",
            "altitude.ft",
            "altitudeFeet",
            "agl.altitude",
            "height",
            "elevation",
        ],
        &["alt", "height", "elevation"],
        &|value| plausible_altitude(value),
    );
    let speed_key = find_numeric_key(
        &object_points,
        &["speed", "groundSpeed", "ground.speed", "groundSpeedKt"],
        &["speed", "velocity"],
        &|value| (0.0..=2000.0).contains(&value),
    );

    let mut confidence =
        round_half_even(valid_points as f64 * 100.0 / object_points.len() as f64) as i64;
    if known_route {
        confidence += 20;
    }
    if altitude_key.is_some() {
        confidence += 5;
    }
    if speed_key.is_some() {
        confidence += 5;
    }
    Some(RouteSchema {
        points: points.to_vec(),
        latitude_key,
        longitude_key,
        time_key,
        altitude_key,
        confidence,
    })
}

/// Finds the name of a field that holds a value of a kind.
fn find_alias_key(
    samples: &[&Map<String, Value>],
    aliases: &[&str],
    validator: &dyn Fn(&str) -> bool,
    excluded_key: Option<&str>,
) -> Option<String> {
    let required = ((samples.len() as f64) * 0.7).ceil().max(1.0) as usize;
    for alias in aliases {
        if let Some(excluded) = excluded_key {
            if alias.eq_ignore_ascii_case(excluded) {
                continue;
            }
        }
        let valid = samples
            .iter()
            .filter(|sample| validator(&volanta_string(sample, &[alias])))
            .count();
        if valid >= required {
            return Some((*alias).to_owned());
        }
    }
    None
}

/// Finds the name of the field that holds a coordinate.
fn find_coordinate_key(
    samples: &[&Map<String, Value>],
    latitude: bool,
    excluded_key: Option<&str>,
) -> Option<String> {
    let required = ((samples.len() as f64) * 0.7).ceil().max(2.0) as usize;
    let mut best_key: Option<String> = None;
    let mut best_score = i64::MIN;
    for key in scalar_property_names(samples) {
        if let Some(excluded) = excluded_key {
            if key.eq_ignore_ascii_case(excluded) {
                continue;
            }
        }
        let mut valid = 0_i64;
        let mut matching = 0_i64;
        let mut opposing = 0_i64;
        for sample in samples {
            let value = volanta_string(sample, &[&key]);
            if let Some(coordinate) = parse_coordinate(&value) {
                if (latitude && (-90.0..=90.0).contains(&coordinate))
                    || (!latitude && (-180.0..=180.0).contains(&coordinate))
                {
                    valid += 1;
                }
                let direction = coordinate_direction(&value);
                if (latitude && (direction == 'N' || direction == 'S'))
                    || (!latitude && (direction == 'E' || direction == 'W'))
                {
                    matching += 1;
                } else if direction != '\0' {
                    opposing += 1;
                }
            }
        }
        if valid < required as i64 || opposing > 0 {
            continue;
        }
        let normalized = normalize_name(&key);
        let hint = if latitude {
            normalized.contains("lat")
                || normalized.contains("north")
                || normalized.contains("south")
        } else {
            normalized.contains("lon")
                || normalized.contains("lng")
                || normalized.contains("east")
                || normalized.contains("west")
        };
        if matching != 0 || hint {
            let score = valid + matching * 4 + if hint { samples.len() as i64 } else { 0 };
            if score > best_score {
                best_score = score;
                best_key = Some(key);
            }
        }
    }
    best_key
}
/// Finds the name of the field that holds a moment.
fn find_time_key(samples: &[&Map<String, Value>]) -> Option<String> {
    let required = ((samples.len() as f64) * 0.7).ceil().max(2.0) as usize;
    let mut best_key: Option<String> = None;
    let mut best_score = i64::MIN;
    for key in scalar_property_names(samples) {
        let valid = samples
            .iter()
            .filter(|sample| parse_volanta_date(&volanta_string(sample, &[&key])).is_some())
            .count() as i64;
        if valid < required as i64 {
            continue;
        }
        let normalized = normalize_name(&key);
        let hint = normalized.contains("time")
            || normalized.contains("date")
            || normalized.contains("utc")
            || normalized.contains("zulu");
        let score = valid + if hint { samples.len() as i64 } else { 0 };
        if score > best_score {
            best_score = score;
            best_key = Some(key);
        }
    }
    best_key
}

/// Finds the name of the field that holds a number.
fn find_numeric_key(
    samples: &[&Map<String, Value>],
    aliases: &[&str],
    name_hints: &[&str],
    validator: &dyn Fn(f64) -> bool,
) -> Option<String> {
    let required = ((samples.len() as f64) * 0.6).ceil().max(1.0) as usize;
    for alias in aliases {
        let valid = samples
            .iter()
            .filter(|sample| volanta_double(sample, &[alias]).is_some_and(validator))
            .count();
        if valid >= required {
            return Some((*alias).to_owned());
        }
    }
    for key in scalar_property_names(samples) {
        let normalized = normalize_name(&key);
        if !name_hints.iter().any(|hint| normalized.contains(hint)) {
            continue;
        }
        let valid = samples
            .iter()
            .filter(|sample| volanta_double(sample, &[&key]).is_some_and(validator))
            .count();
        if valid >= required {
            return Some(key);
        }
    }
    None
}

/// Finds the name of the field that holds a flag.
#[allow(dead_code)]
fn find_boolean_key(
    samples: &[&Map<String, Value>],
    aliases: &[&str],
    name_hints: &[&str],
) -> Option<String> {
    for alias in aliases {
        if samples
            .iter()
            .any(|sample| is_boolean_token(volanta_token(sample, alias)))
        {
            return Some((*alias).to_owned());
        }
    }
    for key in scalar_property_names(samples) {
        let normalized = normalize_name(&key);
        if !name_hints.iter().any(|hint| normalized.contains(hint)) {
            continue;
        }
        if samples
            .iter()
            .any(|sample| is_boolean_token(volanta_token(sample, &key)))
        {
            return Some(key);
        }
    }
    None
}

/// Whether a value is a flag.
#[allow(dead_code)]
fn is_boolean_token(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(_)) | Some(Value::Number(_)) => true,
        Some(Value::String(text)) => {
            text.trim().eq_ignore_ascii_case("true") || text.trim().eq_ignore_ascii_case("false")
        }
        _ => false,
    }
}

/// The names of the fields of the points of a route.
fn scalar_property_names(samples: &[&Map<String, Value>]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for sample in samples {
        for (name, value) in *sample {
            if value.is_null() || value.is_object() || value.is_array() {
                continue;
            }
            if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                names.push(name.clone());
            }
        }
    }
    names
}

/// Reads the points of the route of a flight.
fn route_samples(
    schema: Option<&RouteSchema>,
    mapping: Option<&ImportMapping>,
) -> Result<Vec<FlightSample>, String> {
    let Some(schema) = schema else {
        return Ok(Vec::new());
    };
    let mut samples = Vec::new();
    for point in &schema.points {
        let Some(point) = point.as_object() else {
            continue;
        };
        let Some(latitude) = parse_coordinate(&volanta_string(point, &[&schema.latitude_key]))
        else {
            continue;
        };
        let Some(longitude) = parse_coordinate(&volanta_string(point, &[&schema.longitude_key]))
        else {
            continue;
        };
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            continue;
        }
        let time = volanta_string(point, &[&schema.time_key]);
        let utc = match mapping {
            Some(_) => parse_mapped_date(&mapped_string(point, &schema.time_key)),
            None => parse_volanta_date(&time),
        };
        let Some(utc) = utc else {
            continue;
        };
        let altitude = match mapping {
            Some(mapping) => {
                let value = mapped_double(point, &schema.altitude_key.clone().unwrap_or_default())
                    .unwrap_or(0.0);
                convert_altitude_to_feet(value, &mapping.altitude_unit)
            }
            None => volanta_double(
                point,
                &[
                    &schema.altitude_key.clone().unwrap_or_default(),
                    "altitude",
                    "altitude.ft",
                    "altitudeFeet",
                    "agl.altitude",
                ],
            )
            .unwrap_or(0.0),
        };
        if !plausible_altitude(altitude) {
            continue;
        }
        samples.push(FlightSample {
            utc: Some(utc),
            latitude,
            longitude,
            altitude,
        });
    }
    samples.sort_by_key(|sample| sample.utc.unwrap_or(i64::MIN));
    Ok(samples)
}

/// Whether the altitude of a point of the route is plausible.
fn plausible_altitude(value: f64) -> bool {
    (-1000.0..=60_000.0).contains(&value)
}

/// Thins the route of an imported flight.
///
/// The original keeps at most eight hundred points of the route.
fn prepare_imported_route(samples: &[FlightSample]) -> Vec<FlightSample> {
    if samples.is_empty() {
        return Vec::new();
    }
    let stride = ((samples.len() as f64 / IMPORT_ROUTE_LIMIT as f64).ceil() as usize).max(1);
    let mut route: Vec<FlightSample> = Vec::new();
    let mut previous: Option<FlightSample> = None;
    let mut index = 0;
    while index < samples.len() {
        add_imported_route_sample(&samples[index], &mut route, &mut previous);
        index += stride;
    }
    add_imported_route_sample(&samples[samples.len() - 1], &mut route, &mut previous);
    route
}

/// Adds a point of the route when it differs from the previous one.
fn add_imported_route_sample(
    sample: &FlightSample,
    route: &mut Vec<FlightSample>,
    previous: &mut Option<FlightSample>,
) {
    let latitude = round_away(sample.latitude, 5.0);
    let longitude = round_away(sample.longitude, 5.0);
    let altitude = round_away(sample.altitude, 0.0);
    let changed = match previous {
        Some(previous) => {
            round_away(previous.latitude, 5.0) != latitude
                || round_away(previous.longitude, 5.0) != longitude
                || round_away(previous.altitude, 0.0) != altitude
        }
        None => true,
    };
    if changed {
        let clone = FlightSample {
            utc: sample.utc,
            latitude,
            longitude,
            altitude,
        };
        route.push(clone);
        *previous = Some(clone);
    }
}

/// Writes the route of an imported flight.
fn encode_polyline(points: &[FlightSample]) -> String {
    if points.is_empty() {
        return String::new();
    }
    let mut encoded = String::new();
    let mut previous_latitude = 0_i64;
    let mut previous_longitude = 0_i64;
    for point in points {
        let latitude = round_away(point.latitude * 100_000.0, 0.0) as i64;
        let longitude = round_away(point.longitude * 100_000.0, 0.0) as i64;
        encode_signed_number(latitude - previous_latitude, &mut encoded);
        encode_signed_number(longitude - previous_longitude, &mut encoded);
        previous_latitude = latitude;
        previous_longitude = longitude;
    }
    encoded
}

/// Writes one value of the route of an imported flight.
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

/// The landings of an imported flight.
fn landing_events(
    flight: &Map<String, Value>,
    mapping: Option<&ImportMapping>,
) -> Result<Vec<LandingEvent>, String> {
    let source = match mapping {
        Some(mapping) => match mapped_token(flight, &mapping.landing_array) {
            Some(Value::Array(items)) => Some(items),
            _ => None,
        },
        None => {
            let mut found = None;
            for key in ["activity.log", "event.list", "events"] {
                if let Some(Value::Array(items)) = volanta_token(flight, key) {
                    found = Some(items);
                    break;
                }
            }
            found
        }
    };
    let Some(source) = source else {
        return Ok(Vec::new());
    };
    let multiplier = mapping.map_or(1.0, safe_landing_rate_multiplier);
    let mut events = Vec::new();
    for item in source {
        let Some(item) = item.as_object() else {
            continue;
        };
        let rate = match mapping {
            Some(mapping) => mapped_double(item, &mapping.landing_rate),
            None => volanta_double(item, &["landingRate", "landing.rate", "rateFpm", "rate"]),
        };
        let Some(rate) = rate else {
            continue;
        };
        if mapping.is_none() && volanta_bool(item, &["isHidden", "hidden"]) {
            continue;
        }
        let utc = match mapping {
            Some(mapping) => parse_mapped_date(&mapped_string(item, &mapping.landing_time)),
            None => parse_volanta_date(&volanta_string(item, &["time", "timestamp", "utc"])),
        };
        let latitude = match mapping {
            Some(mapping) => mapped_double(item, &mapping.landing_latitude),
            None => volanta_double(item, &["latitude", "lat"]),
        };
        let longitude = match mapping {
            Some(mapping) => mapped_double(item, &mapping.landing_longitude),
            None => volanta_double(item, &["longitude", "lon", "lng"]),
        };
        let unit = mapping.map_or("feet_per_minute", |mapping| {
            mapping.landing_rate_unit.as_str()
        });
        events.push(LandingEvent {
            utc: utc.map(format_moment).unwrap_or_default(),
            rate_fpm: convert_vertical_speed_to_fpm(rate, unit) * multiplier,
            lat_lon: match (latitude, longitude) {
                (Some(latitude), Some(longitude)) => vec![latitude, longitude],
                _ => Vec::new(),
            },
            ..LandingEvent::default()
        });
    }
    Ok(events)
}

/// The multiplier of the rate of the landings of an imported flight.
fn safe_landing_rate_multiplier(mapping: &ImportMapping) -> f64 {
    let multiplier = mapping.landing_rate_multiplier;
    if !multiplier.is_finite() || multiplier.abs() < 1e-6 || multiplier.abs() > 1_000_000.0 {
        return 1.0;
    }
    multiplier
}

/// Whether a flight of the archive is a flight of Volanta.
fn looks_like_volanta_flight(flight: &Map<String, Value>, schema: Option<&RouteSchema>) -> bool {
    let has_identity = !volanta_string(
        flight,
        &[
            "id",
            "key",
            "index",
            "flight.id",
            "imported.flight.id",
            "reference",
            "session.key",
            "session.guid",
        ],
    )
    .trim()
    .is_empty();
    let has_date = volanta_date(
        flight,
        &[
            "pushback.time",
            "creation.date",
            "creation.time",
            "gate.arrival.time",
            "departure.time",
            "date.created",
            "on.blocks.time",
        ],
    )
    .is_some();
    if schema.is_some() || has_date {
        if has_identity {
            return true;
        }
        return schema.is_some_and(|schema| schema.confidence >= 85);
    }
    false
}

/// The position of the airport of a flight.
fn airport_lat_lon(flight: &Map<String, Value>, object_key: &str) -> Option<Vec<f64>> {
    let airport = volanta_token(flight, object_key).and_then(Value::as_object);
    let mut latitude = airport.and_then(|airport| volanta_double(airport, &["latitude", "lat"]));
    let mut longitude =
        airport.and_then(|airport| volanta_double(airport, &["longitude", "lon", "lng"]));
    if latitude.is_none() {
        latitude = volanta_double(
            flight,
            &[
                &format!("{object_key}.latitude"),
                &format!("{object_key}.lat"),
            ],
        );
    }
    if longitude.is_none() {
        longitude = volanta_double(
            flight,
            &[
                &format!("{object_key}.longitude"),
                &format!("{object_key}.lon"),
                &format!("{object_key}.lng"),
            ],
        );
    }
    match (latitude, longitude) {
        (Some(latitude), Some(longitude)) => Some(vec![latitude, longitude]),
        _ => None,
    }
}

/// The first moment of a flight of the archive.
fn find_any_top_level_date(flight: &Map<String, Value>) -> Option<i64> {
    let preferred = volanta_date(
        flight,
        &[
            "pushback.time",
            "arrival.time",
            "creation.time",
            "created.time",
            "completed.time",
            "departure.time",
            "date.created",
            "on.blocks.time",
            "out.time",
            "in.time",
        ],
    );
    if preferred.is_some() {
        return preferred;
    }
    for (name, value) in flight {
        if !name.to_lowercase().contains("time") && !name.to_lowercase().contains("date") {
            continue;
        }
        if value.is_null() || value.is_array() || value.is_object() {
            continue;
        }
        if let Some(moment) = parse_volanta_date(&token_text(value)) {
            return Some(moment);
        }
    }
    None
}

/// The signature of a flight of the logbook.
///
/// The original compares the flights of the archive with the flights of the
/// logbook through their date, their airports, their times and their
/// registration.
fn import_signature(entry: &LogbookEntry) -> String {
    if entry.date.trim().is_empty()
        || entry.departure.trim().is_empty()
        || entry.arrival.trim().is_empty()
        || entry.out_z.trim().is_empty()
        || entry.in_z.trim().is_empty()
    {
        return String::new();
    }
    [
        entry.date.trim().to_owned(),
        entry.departure.trim().to_uppercase(),
        entry.arrival.trim().to_uppercase(),
        entry.out_z.trim().to_owned(),
        entry.in_z.trim().to_owned(),
        entry.registration.trim().to_uppercase(),
    ]
    .join("|")
}

/// The value of the note of a flight of the logbook.
fn extract_note_value(notes: &str, prefix: &str) -> String {
    if notes.trim().is_empty() {
        return String::new();
    }
    for part in notes.split(';') {
        let part = part.trim();
        if part.len() >= prefix.len() && part[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return part[prefix.len()..].trim().to_owned();
        }
    }
    if notes.len() >= prefix.len() && notes[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return notes[prefix.len()..].trim().to_owned();
    }
    String::new()
}

/// Writes the backup of the logbook before the import.
///
/// The original keeps the backup in the folder `Backups` of the flights.
fn write_backup(path: &Path) -> Result<(), std::io::Error> {
    let folder = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("Backups");
    std::fs::create_dir_all(&folder)?;
    let name = format!("logbook-before-volanta-import-{}.json", backup_timestamp());
    let mut backup = folder.join(name);
    if backup.exists() {
        backup = folder.join(format!(
            "logbook-before-volanta-import-{}-{}.json",
            backup_timestamp(),
            random_suffix()
        ));
    }
    std::fs::copy(path, backup)?;
    Ok(())
}

/// The moment of the backup of the logbook.
fn backup_timestamp() -> String {
    let duration = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let (year, month, day, hour, minute, second) =
        super::utc::civil_from_seconds(duration.as_secs() as i64);
    let millis = duration.subsec_millis();
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}_{millis:03}")
}

/// The random suffix of the name of the backup.
fn random_suffix() -> String {
    let mut bytes = [0_u8; 3];
    if getrandom::fill(&mut bytes).is_err() {
        return "000000".to_owned();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The identifier of a job of the import.
fn clean_job_id(requested: &str) -> String {
    let cleaned: String = requested
        .trim()
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
        })
        .collect();
    if cleaned.is_empty() {
        random_job_id()
    } else {
        cleaned
    }
}

/// A new identifier of a job of the import.
fn random_job_id() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return "00000000000000000000000000000000".to_owned();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The name of a file of the archive.
fn file_name(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).to_owned()
}

/// The name of a file of the archive without its extension.
fn file_name_without_extension(name: &str) -> String {
    let name = file_name(name);
    match name.rfind('.') {
        Some(index) if index > 0 => name[..index].to_owned(),
        _ => name,
    }
}

/// The text of a value the way Newtonsoft writes it.
fn token_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Reads a value of a flight of the archive.
///
/// The original reads the names of the fields without regard to case and
/// without regard to the punctuation.
fn volanta_token<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    if key.trim().is_empty() {
        return None;
    }
    if let Some(value) = object.get(key) {
        return Some(value);
    }
    if let Some((_, value)) = object
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
    {
        return Some(value);
    }
    let normalized = normalize_name(key);
    if let Some((_, value)) = object
        .iter()
        .find(|(name, _)| normalize_name(name) == normalized)
    {
        return Some(value);
    }
    if !key.contains('.') {
        return None;
    }
    let mut current = object;
    for part in key.split('.').filter(|part| !part.is_empty()) {
        let value = current.get(part).or_else(|| {
            current
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(part))
                .map(|(_, value)| value)
        })?;
        current = value.as_object()?;
    }
    None
}

/// Reads a text of a flight of the archive.
fn volanta_string(object: &Map<String, Value>, keys: &[&str]) -> String {
    for key in keys {
        let Some(token) = volanta_token(object, key) else {
            continue;
        };
        if token.is_null() {
            continue;
        }
        let value = token_text(token);
        if !value.trim().is_empty() {
            return value.trim().to_owned();
        }
    }
    String::new()
}

/// Reads a number of a flight of the archive.
fn volanta_double(object: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    for key in keys {
        let Some(token) = volanta_token(object, key) else {
            continue;
        };
        if token.is_null() {
            continue;
        }
        if let Some(number) = token.as_f64() {
            return Some(number);
        }
        if let Ok(number) = token_text(token).trim().parse::<f64>() {
            return Some(number);
        }
    }
    None
}

/// Reads a flag of a flight of the archive.
fn volanta_bool(object: &Map<String, Value>, keys: &[&str]) -> bool {
    for key in keys {
        let Some(token) = volanta_token(object, key) else {
            continue;
        };
        if token.is_null() {
            continue;
        }
        if let Some(flag) = token.as_bool() {
            return flag;
        }
        let text = token_text(token).trim().to_owned();
        if let Ok(flag) = text.parse::<bool>() {
            return flag;
        }
        if let Ok(number) = text.parse::<i64>() {
            return number != 0;
        }
    }
    false
}

/// Reads a moment of a flight of the archive.
fn volanta_date(object: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for key in keys {
        if let Some(moment) = parse_volanta_date(&volanta_string(object, &[key])) {
            return Some(moment);
        }
    }
    None
}

/// Reads a value of a flight of the archive through the path of the mapping.
fn mapped_token<'a>(object: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    if path.trim().is_empty() {
        return None;
    }
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let mut current = object;
    for (index, segment) in segments.iter().enumerate() {
        let value = current.get(*segment).or_else(|| {
            current
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(segment))
                .map(|(_, value)| value)
        })?;
        if index + 1 == segments.len() {
            return Some(value);
        }
        current = value.as_object()?;
    }
    None
}

/// Reads a value of a document through the path of the mapping.
fn mapped_value<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let object = value.as_object()?;
    mapped_token(object, path)
}

/// Reads a text of a flight of the archive through the path of the mapping.
fn mapped_string(object: &Map<String, Value>, path: &str) -> String {
    match mapped_token(object, path) {
        Some(token) if !token.is_null() && !token.is_object() && !token.is_array() => {
            token_text(token).trim().to_owned()
        }
        _ => String::new(),
    }
}

/// Reads a number of a flight of the archive through the path of the mapping.
fn mapped_double(object: &Map<String, Value>, path: &str) -> Option<f64> {
    let token = mapped_token(object, path)?;
    if token.is_null() {
        return None;
    }
    if let Some(number) = token.as_f64() {
        return Some(number);
    }
    token_text(token).trim().parse::<f64>().ok()
}

/// Reads a flag of a flight of the archive through the path of the mapping.
fn mapped_bool(object: &Map<String, Value>, path: &str) -> bool {
    let Some(token) = mapped_token(object, path) else {
        return false;
    };
    if token.is_null() {
        return false;
    }
    if let Some(flag) = token.as_bool() {
        return flag;
    }
    let text = token_text(token).trim().to_owned();
    if let Ok(flag) = text.parse::<bool>() {
        return flag;
    }
    if let Ok(number) = text.parse::<f64>() {
        return number.abs() > f64::EPSILON;
    }
    false
}

/// Parses a moment of the format of the original.
///
/// The original reads the moments of the flights of Volanta in the format of
/// ISO 8601 and in the format of .NET.
fn parse_volanta_date(value: &str) -> Option<i64> {
    let text = value.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    parse_iso_date(text)
}

/// Parses a moment through the mapping of the import.
///
/// The original reads a number of seconds or of milliseconds since the Unix
/// epoch when the text of the moment is not a date.
fn parse_mapped_date(value: &str) -> Option<i64> {
    if let Some(moment) = parse_volanta_date(value) {
        return Some(moment);
    }
    if value.trim().is_empty() {
        return None;
    }
    let numeric = value.trim().parse::<f64>().ok()?;
    if !numeric.is_finite() {
        return None;
    }
    let seconds = if numeric.abs() >= 100_000_000_000.0 {
        numeric / 1000.0
    } else {
        numeric
    };
    if !seconds.is_finite() || seconds.abs() > 253_402_300_799.0 {
        return None;
    }
    Some((seconds * 1_000_000.0).round() as i64)
}

/// Parses a moment of the format of ISO 8601.
fn parse_iso_date(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    if bytes[4] != b'-' {
        return None;
    }
    let month: u32 = text.get(5..7)?.parse().ok()?;
    if bytes[7] != b'-' {
        return None;
    }
    let day: u32 = text.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = super::utc::days_from_civil(year, month, day);
    let mut seconds = days * 86_400;
    let mut micros = 0_i64;

    if bytes.len() == 10 {
        return Some(seconds * 1_000_000);
    }
    let separator = bytes[10];
    if separator != b'T' && separator != b't' && separator != b' ' {
        return None;
    }
    let rest = &text[11..];
    let rest = rest.trim();
    let (clock, offset) = split_offset(rest)?;
    let mut parts = clock.split(':');
    let hour: i64 = parts.next()?.parse().ok()?;
    let minute: i64 = parts.next().unwrap_or("0").parse().ok()?;
    let second_text = parts.next().unwrap_or("0");
    let (second, _fraction) = match second_text.split_once('.') {
        Some((second, fraction)) => {
            let digits: String = fraction.chars().filter(char::is_ascii_digit).collect();
            let mut micros = 0_i64;
            for index in 0..6 {
                let digit = digits
                    .as_bytes()
                    .get(index)
                    .map(|byte| (byte - b'0') as i64)
                    .unwrap_or(0);
                micros = micros * 10 + digit;
            }
            (second.parse::<i64>().ok()?, micros)
        }
        None => (second_text.parse::<i64>().ok()?, 0),
    };
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    seconds += hour * 3_600 + minute * 60 + second;
    micros += seconds * 1_000_000;
    micros -= offset;
    Some(micros)
}

/// Splits the time of a moment from its offset.
fn split_offset(text: &str) -> Option<(&str, i64)> {
    let text = text.trim();
    if let Some(stripped) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return Some((stripped, 0));
    }
    if let Some(position) = text.rfind(['+', '-']) {
        if position > 0 {
            let (clock, offset) = text.split_at(position);
            let sign = if offset.starts_with('-') { -1 } else { 1 };
            let offset = &offset[1..];
            let (hours, minutes) = match offset.split_once(':') {
                Some((hours, minutes)) => (hours, minutes),
                None if offset.len() == 4 => (&offset[0..2], &offset[2..4]),
                None => (offset, "0"),
            };
            let hours: i64 = hours.parse().ok()?;
            let minutes: i64 = minutes.parse().ok()?;
            return Some((clock, sign * (hours * 3_600 + minutes * 60) * 1_000_000));
        }
    }
    Some((text, 0))
}

/// Parses a coordinate of a flight of the archive.
///
/// The original reads the coordinates in degrees and in degrees, minutes and
/// seconds.
fn parse_coordinate(value: &str) -> Option<f64> {
    let mut normalized = value.trim().to_owned();
    if normalized.is_empty() {
        return None;
    }
    normalized = normalized
        .replace(['\u{2212}', '\u{2013}', '\u{2014}'], "-")
        .replace(['\u{00ba}', '\u{02da}'], "\u{00b0}");
    normalized = replace_decimal_comma(&normalized);
    let normalized = normalized.trim().to_owned();
    if normalized.is_empty() {
        return None;
    }

    let first = normalized.chars().next()?.to_ascii_uppercase();
    let last = normalized.chars().last()?.to_ascii_uppercase();
    let has_prefix = matches!(first, 'N' | 'S' | 'E' | 'W');
    let has_suffix = matches!(last, 'N' | 'S' | 'E' | 'W');
    if has_prefix && has_suffix && normalized.chars().count() > 1 {
        return None;
    }
    let direction = if has_prefix {
        first
    } else if has_suffix {
        last
    } else {
        '\0'
    };

    if let Some(degrees) = parse_decimal_coordinate(&normalized, direction) {
        return Some(degrees);
    }

    if direction != '\0' {
        let compact: String = normalized
            .chars()
            .filter(|character| !matches!(character, 'N' | 'S' | 'E' | 'W'))
            .filter(|character| !character.is_whitespace())
            .collect();
        if let Some((whole, fraction)) = compact.split_once('.') {
            if whole.chars().all(|character| character.is_ascii_digit())
                && fraction.chars().all(|character| character.is_ascii_digit())
                && !whole.is_empty()
            {
                let degree_digits = if direction == 'N' || direction == 'S' {
                    2_usize
                } else {
                    3
                };
                let remainder = whole.len() as i64 - degree_digits as i64;
                if remainder == 2 || remainder == 4 {
                    let degrees: f64 = whole[0..degree_digits].parse().ok()?;
                    let minutes_text = if remainder == 2 {
                        format!("{}{}", &whole[degree_digits..degree_digits + 2], fraction)
                    } else {
                        whole[degree_digits..degree_digits + 2].to_owned()
                    };
                    let minutes: f64 = minutes_text.parse().ok()?;
                    let seconds: f64 = if remainder == 4 {
                        let text = format!("{}{}", &whole[degree_digits + 2..], fraction);
                        text.parse().ok()?
                    } else {
                        0.0
                    };
                    if minutes < 60.0 && seconds < 60.0 {
                        let degrees = degrees + minutes / 60.0 + seconds / 3600.0;
                        return Some(apply_direction(degrees, direction));
                    }
                }
            }
        }
    }

    let components_text: String = normalized
        .chars()
        .map(|character| {
            if matches!(
                character,
                'N' | 'S'
                    | 'E'
                    | 'W'
                    | ','
                    | '\u{00b0}'
                    | ':'
                    | '\''
                    | '\u{2032}'
                    | '\u{2019}'
                    | '"'
                    | '\u{2033}'
                    | '\u{201d}'
            ) {
                ' '
            } else {
                character
            }
        })
        .collect();
    if components_text
        .chars()
        .any(|character| character.is_ascii_alphabetic())
    {
        return None;
    }
    let mut components = Vec::new();
    let mut current = String::new();
    for character in components_text.chars() {
        if character.is_ascii_digit() || character == '.' || character == '-' || character == '+' {
            current.push(character);
        } else if !current.is_empty() {
            if let Ok(value) = current.parse::<f64>() {
                components.push(value);
            }
            current.clear();
        }
    }
    if !current.is_empty() {
        if let Ok(value) = current.parse::<f64>() {
            components.push(value);
        }
    }
    if components.len() < 2 || components.len() > 3 {
        return None;
    }
    let degrees = components[0];
    let minutes = components[1];
    let seconds = components.get(2).copied().unwrap_or(0.0);
    if minutes < 0.0 || minutes >= 60.0 || seconds < 0.0 || seconds >= 60.0 {
        return None;
    }
    let unsigned = degrees.abs() + minutes / 60.0 + seconds / 3600.0;
    Some(apply_direction(
        if degrees < 0.0 { -unsigned } else { unsigned },
        direction,
    ))
}

/// Replaces the comma of the decimals of a coordinate.
fn replace_decimal_comma(value: &str) -> String {
    let characters: Vec<char> = value.chars().collect();
    let mut result = String::with_capacity(value.len());
    for (index, character) in characters.iter().enumerate() {
        if *character == ','
            && index > 0
            && index + 1 < characters.len()
            && characters[index - 1].is_ascii_digit()
            && characters[index + 1].is_ascii_digit()
        {
            result.push('.');
        } else {
            result.push(*character);
        }
    }
    result
}

/// Parses a coordinate in degrees.
fn parse_decimal_coordinate(normalized: &str, direction: char) -> Option<f64> {
    let trimmed = normalized.trim();
    let mut rest = trimmed;
    let mut direction = direction;
    if let Some(first) = rest.chars().next() {
        if matches!(first.to_ascii_uppercase(), 'N' | 'S' | 'E' | 'W') {
            direction = first.to_ascii_uppercase();
            rest = rest[1..].trim_start();
        }
    }
    let mut number = String::new();
    let mut seen_digit = false;
    let mut seen_dot = false;
    let mut seen_exponent = false;
    for character in rest.chars() {
        if character.is_ascii_digit() {
            number.push(character);
            seen_digit = true;
        } else if character == '.' && !seen_dot && !seen_exponent {
            number.push(character);
            seen_dot = true;
        } else if (character == '-' || character == '+')
            && !seen_digit
            && !seen_exponent
            && !number.is_empty()
        {
            number.push(character);
        } else if (character == 'e' || character == 'E') && seen_digit && !seen_exponent {
            number.push(character);
            seen_exponent = true;
        } else if matches!(character, '-' | '+') && seen_exponent {
            number.push(character);
        } else if character.is_whitespace() || character == '\u{00b0}' {
            continue;
        } else if matches!(character.to_ascii_uppercase(), 'N' | 'S' | 'E' | 'W') {
            break;
        } else {
            return None;
        }
    }
    if !seen_digit {
        return None;
    }
    let degrees: f64 = number.parse().ok()?;
    let maximum = match direction {
        'E' | 'W' => 180.0,
        'N' | 'S' => 90.0,
        _ => f64::INFINITY,
    };
    if degrees.abs() > maximum {
        return None;
    }
    Some(apply_direction(degrees, direction))
}

/// The direction of a coordinate.
fn coordinate_direction(value: &str) -> char {
    let text = value.trim();
    if text.is_empty() {
        return '\0';
    }
    let Some(first) = text.chars().next() else {
        return '\0';
    };
    let first = first.to_ascii_uppercase();
    if matches!(first, 'N' | 'S' | 'E' | 'W') {
        return first;
    }
    let Some(last) = text.chars().last() else {
        return '\0';
    };
    let last = last.to_ascii_uppercase();
    if !matches!(last, 'N' | 'S' | 'E' | 'W') {
        return '\0';
    }
    last
}

/// Applies the direction of a coordinate to its value.
fn apply_direction(value: f64, direction: char) -> f64 {
    let magnitude = value.abs();
    if value >= 0.0 && direction != 'S' && direction != 'W' {
        return magnitude;
    }
    -magnitude
}

/// Converts a duration to seconds.
fn convert_duration_to_seconds(value: f64, unit: &str) -> f64 {
    match unit.trim().to_lowercase().as_str() {
        "milliseconds" => value / 1000.0,
        "minutes" => value * 60.0,
        "hours" => value * 3600.0,
        _ => value,
    }
}

/// Converts an altitude to feet.
fn convert_altitude_to_feet(value: f64, unit: &str) -> f64 {
    match unit.trim().to_lowercase().as_str() {
        "metres" | "meters" => value * 3.280_839_895,
        _ => value,
    }
}

/// Converts a rate of descent to feet per minute.
fn convert_vertical_speed_to_fpm(value: f64, unit: &str) -> f64 {
    match unit.trim().to_lowercase().as_str() {
        "metres_per_second" | "meters_per_second" => value * 196.850_393_7,
        "metres_per_minute" | "meters_per_minute" => value * 3.280_839_895,
        _ => value,
    }
}

/// Rounds a number the way .NET rounds it by default.
fn round_half_even(value: f64) -> f64 {
    let floor = value.floor();
    let difference = value - floor;
    match difference {
        difference if difference > 0.5 => floor + 1.0,
        difference if difference < 0.5 => floor,
        _ if (floor as i64) % 2 == 0 => floor,
        _ => floor + 1.0,
    }
}

/// Rounds a number away from zero.
fn round_away(value: f64, digits: f64) -> f64 {
    let factor = 10_f64.powi(digits as i32);
    let scaled = value * factor;
    let rounded = if scaled < 0.0 {
        -(-scaled + 0.5).floor()
    } else {
        (scaled + 0.5).floor()
    };
    rounded / factor
}

/// The date of a moment in the format of the original.
fn format_date(moment: i64) -> String {
    let (year, month, day, _, _, _) = super::utc::civil_from_seconds(moment.div_euclid(1_000_000));
    format!("{year:04}-{month:02}-{day:02}")
}

/// The time of a moment in the format of the original.
fn format_clock(moment: i64) -> String {
    let (_, _, _, hour, minute, _) = super::utc::civil_from_seconds(moment.div_euclid(1_000_000));
    format!("{hour:02}:{minute:02}")
}

/// The moment of the original in the format of Newtonsoft.
fn format_moment(moment: i64) -> String {
    let seconds = moment.div_euclid(1_000_000);
    let micros = moment.rem_euclid(1_000_000);
    let (year, month, day, hour, minute, second) = super::utc::civil_from_seconds(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}0Z")
}

/// The current moment in the format of the original.
fn now_utc() -> String {
    let duration = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let moment = duration.as_micros() as i64;
    format_moment(moment)
}

/// Whether a text holds a number.
fn is_numeric_text(value: &str) -> bool {
    value.trim().parse::<f64>().is_ok()
}

/// Whether a text holds a flag.
fn is_boolean_text(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("true")
        || value.eq_ignore_ascii_case("false")
        || value == "0"
        || value == "1"
}

/// Whether a text holds the code of an airport.
fn is_likely_icao(value: &str) -> bool {
    let value = value.trim();
    let length = value.chars().count();
    (3..=4).contains(&length)
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
}

/// Whether a text holds a latitude.
fn is_latitude_text(value: &str) -> bool {
    parse_coordinate(value).is_some_and(|degrees| (-90.0..=90.0).contains(&degrees))
}

/// Whether a text holds a longitude.
fn is_longitude_text(value: &str) -> bool {
    parse_coordinate(value).is_some_and(|degrees| (-180.0..=180.0).contains(&degrees))
}

/// The answer of the failure of the import.
fn error_response(error: &VolantaError, failure: &str) -> Response {
    match error {
        VolantaError::Invalid(message) => invalid_response(message),
        VolantaError::Failed(message) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": failure,
                "detail": message,
            }),
        ),
    }
}

/// The answer of a failure of the original.
fn invalid_response(message: &str) -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({
            "success": false,
            "error": message,
        }),
    )
}

/// A JSON response with the content type of the original connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
