//! The repair of the logbook of the account.
//!
//! The original connector merges two to twelve flights of the logbook into
//! one flight. The route answers a preview of the merge first and writes the
//! merged flight when the frontend confirms that preview.
//!
//! The source is the decompiled `WebServer.cs` and `FlightTracker.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::path::Path;
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::logbook::{LandingEvent, LogbookEntry};
use super::AppState;

/// The largest body the route accepts.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The header that marks the request as a request of the frontend.
const REPAIR_HEADER: &str = "x-efbx-logbook-repair";

/// The smallest number of flights that the route merges.
const MIN_FLIGHTS: usize = 2;

/// The largest number of flights that the route merges.
const MAX_FLIGHTS: usize = 12;

/// The distance of a nautical mile in metres.
const METRES_PER_NM: f64 = 3440.065;

/// A point of the route of a flight.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RoutePoint {
    /// The latitude of the point.
    lat: f64,
    /// The longitude of the point.
    lon: f64,
    /// The altitude of the point in feet.
    alt_ft: f64,
}

/// The failures of the repair.
#[derive(Debug)]
enum RepairError {
    /// The request names flights that the route cannot merge.
    ///
    /// The original answers these failures with `400`.
    Argument(String),
    /// The preview of the repair does not match the request.
    ///
    /// The original answers these failures with `409`.
    Conflict(String),
    /// The repair failed without changing the logbook.
    ///
    /// The original answers these failures with `500`.
    Failed,
}

/// The response of `POST /efbx/flights/logbook/repair`.
pub(crate) async fn repair(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    request: Request,
) -> Response {
    if method != Method::POST {
        return json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "POST required" }),
        );
    }
    if !state.account_status().is_premium {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "success": false, "error": "premium_apps_required" }),
        );
    }
    // The original only accepts the request of the frontend, which marks it
    // with this header.
    if headers
        .get(REPAIR_HEADER)
        .and_then(|value| value.to_str().ok())
        != Some("1")
    {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "error": "Invalid repair request" }),
        );
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return failed(),
    };
    // The original reads the body as a JSON object and answers every other
    // body with the failure of the repair.
    let Ok(document) = serde_json::from_slice::<Value>(&body) else {
        return failed();
    };
    let Some(document) = document.as_object() else {
        return failed();
    };

    let ids = document
        .get("ids")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().map(text_of).collect::<Vec<_>>())
        .unwrap_or_default();
    let Some(commit) = bool_of(document.get("commit")) else {
        return failed();
    };
    let Some(repair_anyway) = bool_of(document.get("repairAnyway")) else {
        return failed();
    };
    let expected_revision = document.get("revision").map(text_of).unwrap_or_default();

    let Some(path) = state.logbook_path() else {
        return failed();
    };
    match repair_flights(
        &state,
        &path,
        &ids,
        commit,
        &expected_revision,
        repair_anyway,
    ) {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(RepairError::Argument(message)) => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": message }),
        ),
        Err(RepairError::Conflict(message)) => json_response(
            StatusCode::CONFLICT,
            json!({ "success": false, "error": message }),
        ),
        Err(RepairError::Failed) => failed(),
    }
}

/// Merges the flights of the logbook into one flight.
fn repair_flights(
    state: &AppState,
    path: &Path,
    ids: &[String],
    commit: bool,
    expected_revision: &str,
    repair_anyway: bool,
) -> Result<Value, RepairError> {
    if ids.len() < MIN_FLIGHTS
        || ids.len() > MAX_FLIGHTS
        || ids.iter().any(|id| id.trim().is_empty())
        || distinct_count(ids) != ids.len()
    {
        return Err(RepairError::Argument(
            "Choose between 2 and 12 distinct flights.".to_owned(),
        ));
    }

    super::logbook::ensure_logbook_exists(path).map_err(|_| RepairError::Failed)?;
    let entries = state
        .logbook
        .entries(path)
        .map_err(|_| RepairError::Failed)?;
    let mut selected = Vec::with_capacity(ids.len());
    for id in ids {
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.id.eq_ignore_ascii_case(id))
        else {
            return Err(RepairError::Argument(format!("Flight not found: {id}")));
        };
        selected.push(entry.clone());
    }

    let identity_conflict = selected.iter().any(|entry| {
        entry.flight_no.trim().is_empty()
            || entry.aircraft_type.trim().is_empty()
            || (!selected[0].flight_no.trim().is_empty()
                && clean(&entry.flight_no) != clean(&selected[0].flight_no))
            || (!selected[0].aircraft_type.trim().is_empty()
                && clean(&entry.aircraft_type) != clean(&selected[0].aircraft_type))
    });

    // The original sorts the flights by their date, their departure time and
    // their identifier.
    let mut sorted = selected;
    sorted.sort_by(|left, right| {
        left.date
            .cmp(&right.date)
            .then_with(|| left.out_z.cmp(&right.out_z))
            .then_with(|| left.id.cmp(&right.id))
    });

    let mut source_routes = Vec::with_capacity(sorted.len());
    for entry in &sorted {
        let route = decode_repair_route(entry).map_err(RepairError::Argument)?;
        if route.len() < 2 {
            return Err(RepairError::Argument(
                "Each flight needs at least two recorded route points.".to_owned(),
            ));
        }
        source_routes.push(route);
    }

    let revision_data = sorted
        .iter()
        .map(|entry| {
            let altitudes = entry
                .route_alt_ft
                .iter()
                .map(|altitude| altitude.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let landings = serde_json::to_string(&entry.landing_events).unwrap_or_default();
            format!(
                "{}:{}:{}:{}:{}:{}:{}",
                entry.id,
                entry.route_polyline,
                altitudes,
                entry.out_z,
                entry.in_z,
                entry.arrival,
                landings
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    let fingerprint = fingerprint(&revision_data);

    let mut merged = source_routes[0].clone();
    let mut joins: Vec<Value> = Vec::new();
    let mut excluded_points = 0_i64;
    let mut gap_indices: Vec<i64> = Vec::new();
    let mut registrations: Vec<String> = Vec::new();
    for entry in &sorted {
        let registration = clean(&entry.registration);
        if registration.is_empty() {
            continue;
        }
        if !registrations
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&registration))
        {
            registrations.push(registration);
        }
    }
    let mut uncertain = registrations.len() > 1 || identity_conflict;

    for route in source_routes.iter().skip(1) {
        let end = *merged
            .last()
            .expect("the merged route keeps its first point");
        let mut best_index: usize = 0;
        let mut best_score = f64::INFINITY;
        let mut best_distance = f64::INFINITY;
        let limit = route.len().saturating_sub(2).max(1);
        for index in 0..=limit {
            let candidate = route[index];
            let distance = great_circle_distance_nm(end.lat, end.lon, candidate.lat, candidate.lon);
            let altitude_penalty = ((end.alt_ft - candidate.alt_ft).abs() / 1000.0 * 2.0).min(35.0);
            let mut heading_penalty = 0.0;
            if merged.len() >= 2 && index + 1 < route.len() {
                let previous = merged[merged.len() - 2];
                let first = repair_bearing(previous, end);
                let ahead = (route.len() - 1).min(index + 3);
                let second = repair_bearing(candidate, route[ahead]);
                heading_penalty = (((first - second + 540.0) % 360.0) - 180.0).abs() / 180.0 * 12.0;
            }
            let ground_penalty = if candidate.alt_ft < 2000.0 && end.alt_ft > 5000.0 {
                28.0
            } else {
                0.0
            };
            let forward_penalty = index as f64 / route.len() as f64 * 4.0;
            let score =
                distance + altitude_penalty + heading_penalty + ground_penalty + forward_penalty;
            if score < best_score {
                best_score = score;
                best_index = index;
                best_distance = distance;
            }
        }

        excluded_points += best_index as i64;
        let join_at_index = merged.len() as i64;
        if best_distance > 35.0 {
            gap_indices.push(join_at_index);
        }
        let candidate = route[best_index];
        let warning = best_distance > 35.0 || (end.alt_ft - candidate.alt_ft).abs() > 12_000.0;
        uncertain |= warning;
        let confidence = if warning {
            "review"
        } else if best_distance < 5.0 {
            "high"
        } else {
            "moderate"
        };
        joins.push(json!({
            "from": [end.lat, end.lon],
            "to": [candidate.lat, candidate.lon],
            "distanceNm": round_to_even(best_distance, 1),
            "joinAtIndex": join_at_index,
            "droppedRecoveryPoints": best_index,
            "confidence": confidence
        }));
        merged.extend_from_slice(&route[best_index..]);
    }

    let route = merged
        .iter()
        .map(|point| json!([point.lat, point.lon, point.alt_ft]))
        .collect::<Vec<_>>();
    let original = source_routes
        .iter()
        .map(|points| {
            points
                .iter()
                .map(|point| json!([point.lat, point.lon, point.alt_ft]))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    let first = &sorted[0];
    let last = &sorted[sorted.len() - 1];
    let mut repaired_arrival = last.arrival.clone();
    let mut repaired_in_position = last.in_lat_lon.clone();
    if repaired_arrival.trim().is_empty() && !last.landing_events.is_empty() {
        let terminal = *source_routes[source_routes.len() - 1]
            .last()
            .expect("the route of a flight keeps its points");
        let touchdown = last
            .landing_events
            .last()
            .map(|landing| landing.lat_lon.clone())
            .unwrap_or_default();
        if touchdown.len() >= 2
            && is_valid_lat_lon(touchdown[0], touchdown[1])
            && great_circle_distance_nm(terminal.lat, terminal.lon, touchdown[0], touchdown[1])
                <= 2.0
            && source_routes[source_routes.len() - 1].len() >= 2
        {
            let previous = source_routes[source_routes.len() - 1]
                [source_routes[source_routes.len() - 1].len() - 2];
            if (terminal.alt_ft - previous.alt_ft).abs() <= 300.0 {
                let position = vec![terminal.lat, terminal.lon];
                let arrival =
                    infer_arrival_from_landing(state, &position, &last.landing_events, 2.0);
                if !arrival.trim().is_empty() {
                    repaired_arrival = arrival;
                    repaired_in_position = Some(position);
                }
            }
        }
    }
    let mut repaired_in_z = last.in_z.clone();
    if repaired_in_z.trim().is_empty()
        && !repaired_arrival.trim().is_empty()
        && !repaired_in_position
            .as_deref()
            .map(|position| infer_arrival_from_landing(state, position, &last.landing_events, 2.0))
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        if let Some(moment) = last
            .landing_events
            .last()
            .and_then(|landing| landing_hour_minute(&landing.utc))
        {
            repaired_in_z = moment;
        }
    }

    if !commit {
        return Ok(json!({
            "success": true,
            "revision": fingerprint,
            "flightIds": sorted.iter().map(|entry| entry.id.clone()).collect::<Vec<_>>(),
            "route": route,
            "original": original,
            "joins": joins,
            "gapIndices": gap_indices,
            "excludedPoints": excluded_points,
            "uncertain": uncertain,
            "flightNo": first.flight_no,
            "registration": registrations.first().cloned().unwrap_or_default(),
            "aircraftType": first.aircraft_type,
            "inferredArrival": if last.arrival.trim().is_empty() { repaired_arrival } else { String::new() },
            "inferredArrivalTime": if last.in_z.trim().is_empty() { repaired_in_z } else { String::new() }
        }));
    }

    if fingerprint != expected_revision {
        return Err(RepairError::Conflict(
            "The flights changed since preview. Analyse again.".to_owned(),
        ));
    }
    if uncertain && !repair_anyway {
        return Err(RepairError::Conflict(
            "Large or ambiguous gaps require explicit Repair Anyway confirmation.".to_owned(),
        ));
    }

    let backup = write_backup(path).map_err(|_| RepairError::Failed)?;
    let next_id = entries
        .iter()
        .map(|entry| entry.id.parse::<i64>().unwrap_or(0))
        .max()
        .unwrap_or(0)
        + 1;
    let created = LogbookEntry {
        id: format!("{next_id:011}"),
        date: first.date.clone(),
        flight_no: first.flight_no.clone(),
        aircraft_type: first.aircraft_type.clone(),
        registration: registrations.first().cloned().unwrap_or_default(),
        departure: first.departure.clone(),
        arrival: repaired_arrival,
        out_lat_lon: first.out_lat_lon.clone(),
        in_lat_lon: repaired_in_position,
        out_z: first.out_z.clone(),
        in_z: repaired_in_z,
        total_time: round_to_even(
            sorted
                .iter()
                .map(|entry| entry.total_time.max(0.0))
                .sum::<f64>(),
            2,
        ),
        night: round_to_even(
            sorted.iter().map(|entry| entry.night.max(0.0)).sum::<f64>(),
            2,
        ),
        role: first.role.clone(),
        engine: first.engine.clone(),
        captain: first.captain.clone(),
        other_crew: first.other_crew.clone(),
        remarks: "Repair<sup>X</sup>".to_owned(),
        notes: format!(
            "repairSourceIds:{}",
            sorted
                .iter()
                .map(|entry| entry.id.clone())
                .collect::<Vec<_>>()
                .join(",")
        ),
        landing_events: merge_landing_events(&sorted),
        route_polyline: encode_polyline(&merged),
        route_alt_ft: merged
            .iter()
            .map(|point| round_to_even(point.alt_ft, 0) as i64)
            .collect(),
        repair_gap_indices: gap_indices.clone(),
        ..LogbookEntry::default()
    };

    let mut updated = entries;
    updated.retain(|entry| !ids.iter().any(|id| entry.id.eq_ignore_ascii_case(id)));
    updated.push(created.clone());
    state
        .logbook
        .replace(path, &updated)
        .map_err(|_| RepairError::Failed)?;

    Ok(json!({
        "success": true,
        "repairedId": created.id,
        "backup": backup
    }))
}

/// The landings of the merged flight.
///
/// The original keeps the first landing of every group of landings that
/// share their moment and their position.
fn merge_landing_events(entries: &[LogbookEntry]) -> Vec<LandingEvent> {
    let mut merged: Vec<LandingEvent> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for entry in entries {
        for landing in &entry.landing_events {
            let key = format!(
                "{}:{}",
                landing.utc,
                landing
                    .lat_lon
                    .iter()
                    .map(|value| value.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            );
            if keys.iter().any(|existing| existing == &key) {
                continue;
            }
            keys.push(key);
            merged.push(landing.clone());
        }
    }
    merged
}

/// Writes the backup of the logbook before the repair.
///
/// The original keeps the backup in the folder `Backups` of the flights.
fn write_backup(path: &Path) -> Result<String, std::io::Error> {
    let folder = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("Backups");
    std::fs::create_dir_all(&folder)?;
    let name = format!(
        "logbook-before-repair-{}-{}.json",
        backup_timestamp(),
        random_suffix()
    );
    std::fs::copy(path, folder.join(&name))?;
    Ok(name)
}

/// The moment of the backup of the logbook.
///
/// The original names the backup with the moment of the change in the UTC
/// calendar.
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
///
/// The original takes the first six characters of a GUID without dashes.
fn random_suffix() -> String {
    let mut bytes = [0_u8; 3];
    if getrandom::fill(&mut bytes).is_err() {
        return "000000".to_owned();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads the route of a flight.
///
/// The original decodes the polyline of the flight and takes the altitude of
/// every point from the altitudes of the route.
fn decode_repair_route(entry: &LogbookEntry) -> Result<Vec<RoutePoint>, String> {
    let encoded = entry.route_polyline.as_str();
    let bytes = encoded.as_bytes();
    let mut offset = 0_usize;
    let mut latitude = 0_i64;
    let mut longitude = 0_i64;
    let mut route: Vec<RoutePoint> = Vec::new();
    while offset < bytes.len() {
        let Some(delta_latitude) = read_value(bytes, &mut offset) else {
            return Err("Invalid route polyline.".to_owned());
        };
        let Some(delta_longitude) = read_value(bytes, &mut offset) else {
            return Err("Invalid route polyline.".to_owned());
        };
        latitude += delta_latitude;
        longitude += delta_longitude;
        let lat = latitude as f64 / 100_000.0;
        let lon = longitude as f64 / 100_000.0;
        if !lat.is_finite()
            || !lon.is_finite()
            || !(-90.0..=90.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
        {
            return Err("Invalid route coordinate.".to_owned());
        }
        let altitude = if route.len() < entry.route_alt_ft.len() {
            entry.route_alt_ft[route.len()] as f64
        } else {
            0.0
        };
        route.push(RoutePoint {
            lat,
            lon,
            alt_ft: altitude,
        });
    }
    Ok(route)
}

/// Reads one value of the polyline of a flight.
fn read_value(bytes: &[u8], offset: &mut usize) -> Option<i64> {
    let mut shift = 0_u32;
    let mut value: i64 = 0;
    while *offset < bytes.len() && shift <= 30 {
        let byte = bytes[*offset] as i64 - 63;
        *offset += 1;
        if !(0..=63).contains(&byte) {
            return None;
        }
        value |= (byte & 0x1f) << shift;
        if (byte & 0x20) == 0 {
            return Some(if (value & 1) != 0 {
                !(value >> 1)
            } else {
                value >> 1
            });
        }
        shift += 5;
    }
    None
}

/// Writes the route of a flight.
///
/// The original writes the polyline of the route with the precision of a
/// hundredth of a degree and rounds a value in the middle away from zero.
fn encode_polyline(points: &[RoutePoint]) -> String {
    let mut encoded = String::new();
    let mut previous_latitude = 0_i64;
    let mut previous_longitude = 0_i64;
    for point in points {
        let latitude = (point.lat * 100_000.0).round() as i64;
        let longitude = (point.lon * 100_000.0).round() as i64;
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

/// The airport of the landing of a flight.
///
/// The original names the airport only when the position of the landing and
/// the position of the route point name the same airport.
fn infer_arrival_from_landing(
    state: &AppState,
    terminal_position: &[f64],
    landing_events: &[LandingEvent],
    max_distance_nm: f64,
) -> String {
    if terminal_position.len() < 2 || !is_valid_lat_lon(terminal_position[0], terminal_position[1])
    {
        return String::new();
    }
    let Some(landing) = landing_events
        .iter()
        .rev()
        .find(|landing| landing.lat_lon.len() >= 2)
    else {
        return String::new();
    };
    if !is_valid_lat_lon(landing.lat_lon[0], landing.lat_lon[1])
        || great_circle_distance_nm(
            terminal_position[0],
            terminal_position[1],
            landing.lat_lon[0],
            landing.lat_lon[1],
        ) > max_distance_nm
    {
        return String::new();
    }
    let airport = nearest_airport_ident(state, terminal_position, max_distance_nm);
    if airport.trim().is_empty() {
        return String::new();
    }
    let landing_airport = nearest_airport_ident(state, &landing.lat_lon, max_distance_nm);
    if !airport.eq_ignore_ascii_case(&landing_airport) {
        return String::new();
    }
    airport
}

/// The airport that lies nearest to a position.
///
/// The original searches the table of the airports and answers the airport
/// that lies nearest when it lies within the distance.
fn nearest_airport_ident(state: &AppState, position: &[f64], max_distance_nm: f64) -> String {
    let Some(lookup) = state.airports.snapshot() else {
        return String::new();
    };
    let mut best: Option<&super::airports::AirportLookupItem> = None;
    let mut best_distance = f64::MAX;
    for airport in &lookup {
        let distance = great_circle_distance_nm(
            position[0],
            position[1],
            airport.latitude_deg,
            airport.longitude_deg,
        );
        if distance < best_distance {
            best_distance = distance;
            best = Some(airport);
        }
    }
    match best {
        Some(airport) if best_distance <= max_distance_nm => airport.ident.clone(),
        _ => String::new(),
    }
}

/// The distance of two positions in nautical miles.
fn great_circle_distance_nm(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let delta_latitude = to_radians(lat2 - lat1);
    let delta_longitude = to_radians(lon2 - lon1);
    let a = (delta_latitude / 2.0).sin().powi(2)
        + to_radians(lat1).cos() * to_radians(lat2).cos() * (delta_longitude / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    METRES_PER_NM * c
}

/// The direction of the course between two points of a route.
fn repair_bearing(first: RoutePoint, second: RoutePoint) -> f64 {
    let lat1 = to_radians(first.lat);
    let lat2 = to_radians(second.lat);
    let delta_longitude = to_radians(second.lon - first.lon);
    let y = delta_longitude.sin() * lat2.cos();
    let x = lat1.cos() * lat2.sin() - lat1.sin() * lat2.cos() * delta_longitude.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// The angle of a difference in degrees.
fn to_radians(degrees: f64) -> f64 {
    degrees * std::f64::consts::PI / 180.0
}

/// Whether a position lies on the globe.
fn is_valid_lat_lon(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

/// The text of a value of the request.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        other => other.to_string(),
    }
}

/// The truth of a value of the request.
///
/// The original reads the value with the conversion of Newtonsoft, which
/// accepts a boolean, the text of a boolean and a number.
fn bool_of(value: Option<&Value>) -> Option<bool> {
    match value {
        None | Some(Value::Null) => Some(false),
        Some(Value::Bool(value)) => Some(*value),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        Some(Value::Number(number)) => {
            Some(number.as_f64().map(|value| value != 0.0).unwrap_or(false))
        }
        Some(_) => None,
    }
}

/// The number of the different identifiers without regard to case.
fn distinct_count(ids: &[String]) -> usize {
    let mut unique: Vec<&str> = Vec::new();
    for id in ids {
        if !unique
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(id.as_str()))
        {
            unique.push(id.as_str());
        }
    }
    unique.len()
}

/// The text of an identifier of a flight.
fn clean(value: &str) -> String {
    value.trim().to_uppercase()
}

/// The fingerprint of the flights of the repair.
///
/// The original hashes the routes and the times of the flights and answers
/// the hash in the preview of the repair.
fn fingerprint(data: &str) -> String {
    let digest = Sha256::digest(data.as_bytes());
    digest
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<String>()
}

/// Rounds a number the way .NET rounds it.
///
/// The original rounds to the nearest even number when the value lies in the
/// middle between two numbers.
fn round_to_even(value: f64, digits: u32) -> f64 {
    let factor = 10_f64.powi(digits as i32);
    let scaled = value * factor;
    let rounded = scaled.round();
    let result = if (scaled - scaled.trunc()).abs() == 0.5 {
        if (rounded as i64) % 2 == 0 {
            rounded
        } else {
            rounded - scaled.signum()
        }
    } else {
        rounded
    };
    result / factor
}

/// The hour and the minute of the moment of a landing.
///
/// The original reads the moment of the landing and writes its hour and its
/// minute in the UTC calendar.
fn landing_hour_minute(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() < 16 {
        return None;
    }
    let hour = value.get(11..13)?;
    let minute = value.get(14..16)?;
    if !hour.bytes().all(|byte| byte.is_ascii_digit())
        || !minute.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let hour: u32 = hour.parse().ok()?;
    let minute: u32 = minute.parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(format!("{hour:02}:{minute:02}"))
}

/// The answer of the original connector when the repair failed.
fn failed() -> Response {
    json_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "success": false,
            "error": "Repair failed without modifying the logbook."
        }),
    )
}

/// The answer of the connector.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::{
        bool_of, decode_repair_route, encode_polyline, great_circle_distance_nm,
        landing_hour_minute, read_value, repair_bearing, round_to_even, text_of, RoutePoint,
    };
    use crate::logbook::LogbookEntry;
    use serde_json::json;

    #[test]
    fn reads_and_writes_the_polyline_of_a_route() {
        let points = [
            RoutePoint {
                lat: 51.470_000,
                lon: -0.454_300,
                alt_ft: 0.0,
            },
            RoutePoint {
                lat: 51.471_000,
                lon: -0.455_300,
                alt_ft: 1000.0,
            },
        ];
        let encoded = encode_polyline(&points);
        let entry = LogbookEntry {
            route_polyline: encoded,
            route_alt_ft: vec![0, 1000],
            ..LogbookEntry::default()
        };
        let decoded = decode_repair_route(&entry).expect("the polyline of the route");
        assert_eq!(decoded.len(), 2);
        assert!((decoded[0].lat - 51.47).abs() < 0.000_01);
        assert!((decoded[0].lon + 0.454_3).abs() < 0.000_01);
        assert_eq!(decoded[1].alt_ft, 1000.0);
    }

    #[test]
    fn refuses_a_malformed_polyline() {
        let entry = LogbookEntry {
            route_polyline: "\u{1}".to_owned(),
            ..LogbookEntry::default()
        };
        assert!(decode_repair_route(&entry).is_err());
    }

    #[test]
    fn reads_the_values_of_the_polyline() {
        // The canonical example of the polyline format of the original.
        let bytes = b"_p~iF~ps|U";
        let mut offset = 0;
        let first = read_value(bytes, &mut offset).expect("the first value");
        let second = read_value(bytes, &mut offset).expect("the second value");
        assert_eq!(first, 3850000);
        assert_eq!(second, -12020000);
    }

    #[test]
    fn measures_the_distance_between_two_positions() {
        let distance = great_circle_distance_nm(51.47, -0.4543, 51.5, -0.4543);
        assert!((distance - 1.8).abs() < 0.05);
        assert_eq!(
            great_circle_distance_nm(51.47, -0.4543, 51.47, -0.4543),
            0.0
        );
    }

    #[test]
    fn measures_the_course_between_two_points() {
        let first = RoutePoint {
            lat: 51.0,
            lon: 0.0,
            alt_ft: 0.0,
        };
        let second = RoutePoint {
            lat: 52.0,
            lon: 0.0,
            alt_ft: 0.0,
        };
        assert!(repair_bearing(first, second).abs() < 0.5);
    }

    #[test]
    fn rounds_the_way_dotnet_rounds() {
        assert_eq!(round_to_even(1.25, 1), 1.2);
        assert_eq!(round_to_even(1.35, 1), 1.4);
        assert_eq!(round_to_even(2.5, 0), 2.0);
        assert_eq!(round_to_even(3.5, 0), 4.0);
    }

    #[test]
    fn reads_the_hour_of_a_landing() {
        assert_eq!(
            landing_hour_minute("2026-12-13T10:11:12.1314156Z").as_deref(),
            Some("10:11")
        );
        assert_eq!(landing_hour_minute("  "), None);
        assert_eq!(landing_hour_minute("not a moment"), None);
    }

    #[test]
    fn reads_the_truth_of_a_value() {
        assert_eq!(bool_of(Some(&json!(true))), Some(true));
        assert_eq!(bool_of(Some(&json!("true"))), Some(true));
        assert_eq!(bool_of(Some(&json!(0))), Some(false));
        assert_eq!(bool_of(None), Some(false));
        assert_eq!(bool_of(Some(&json!("maybe"))), None);
    }

    #[test]
    fn reads_the_text_of_a_value() {
        assert_eq!(text_of(&json!("1")), "1");
        assert_eq!(text_of(&json!(1)), "1");
        assert_eq!(text_of(&json!(true)), "True");
        assert_eq!(text_of(&json!(null)), "");
    }
}
