//! The flight of the pilot in the logbook of the account.
//!
//! The original connector writes the flight of the pilot into the logbook of
//! the account when the flight ends. It builds the entry out of the tracked
//! flight and it marks the entry with the identifier of the flight, so that it
//! never writes the same flight twice.
//!
//! The source is the decompiled `FlightTracker.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::path::Path;
use std::time::SystemTime;

use crate::airports::AirportLookupItem;
use crate::flight_tracker::{FlightSample, TrackedFlight};
use crate::logbook::{LandingEvent, LogbookEntry, LogbookError, LogbookStore};

/// The distance in nautical miles that the airport of a position may lie away.
///
/// The original names this distance `maxDistanceNm` and gives it the value of
/// twenty nautical miles.
const AIRPORT_DISTANCE_NM: f64 = 20.0;

/// The distance in nautical miles that the airport of a landing may lie away.
const LANDING_AIRPORT_DISTANCE_NM: f64 = 3.0;

/// The outcome of the writing of a flight into the logbook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppendOutcome {
    /// The flight was written into the logbook.
    Appended,
    /// The flight was already in the logbook.
    Present,
    /// The logbook of the account does not accept the flight.
    ///
    /// The original keeps the flight of the pilot when the logbook does not
    /// accept it and it writes it again later.
    Failed,
}

/// Writes the flight of the pilot into the logbook of the account.
///
/// The original reads the entries of the logbook and it writes the flight
/// only when no entry carries the identifier of the flight in its notes.
pub(crate) fn append_flight(
    store: &LogbookStore,
    path: &Path,
    flight: &TrackedFlight,
    airports: &[AirportLookupItem],
) -> Result<AppendOutcome, LogbookError> {
    // The original creates the logbook of the account before it reads it, so
    // that a missing file recovers from the rolling backup.
    crate::logbook::ensure_logbook_exists(path)?;
    let mut entries = store.entries(path)?;
    let notes = notes_of(flight);
    if entries
        .iter()
        .any(|entry| entry.notes.trim().eq_ignore_ascii_case(&notes))
    {
        return Ok(AppendOutcome::Present);
    }
    let id = next_logbook_id(&entries);
    let entry = build_entry(flight, airports, &id);
    entries.push(entry);
    store.replace(path, &entries)?;
    Ok(AppendOutcome::Appended)
}

/// Writes the flight of the pilot into the logbook of the account.
///
/// The connector and the window of efbX live in different threads, so the
/// port hands the pieces of the logbook of the account to this function.
pub(crate) fn append_flight_of_the_account(
    store: &LogbookStore,
    app_data: &crate::frontend_api::AppDataPaths,
    airports: &crate::airports::AirportStore,
    flight: &TrackedFlight,
) -> AppendOutcome {
    let Some(folder) = app_data.flights_folder() else {
        return AppendOutcome::Failed;
    };
    let path = crate::logbook::path_in(&folder);
    let airports = airports.snapshot().unwrap_or_default();
    match append_flight(store, &path, flight, &airports) {
        Ok(outcome) => outcome,
        // The original keeps the flight of the pilot when the logbook does
        // not accept it and it writes it again later.
        Err(_) => AppendOutcome::Failed,
    }
}

/// Builds the entry of the logbook out of the flight of the pilot.
///
/// The original builds the entry in `FlightTracker.BuildLogbookEntry`.
pub(crate) fn build_entry(
    flight: &TrackedFlight,
    airports: &[AirportLookupItem],
    id: &str,
) -> LogbookEntry {
    let out_utc = parse_moment(flight.out_utc.as_deref());
    let in_utc = parse_moment(flight.in_utc.as_deref());
    let started_utc = parse_moment(Some(flight.started_utc.as_str()));
    let completed_utc = parse_moment(flight.completed_utc.as_deref());
    let off_utc = parse_moment(flight.off_utc.as_deref());
    let on_utc = parse_moment(flight.on_utc.as_deref());

    let date_source = out_utc.or(started_utc).or(completed_utc);
    let time_start = out_utc.or(off_utc).or(started_utc);
    let last_movement = last_movement_utc(flight, time_start, completed_utc);
    let time_end = in_utc.or(last_movement).or(on_utc).or(completed_utc);
    let total_time = match (time_start, time_end) {
        (Some(start), Some(end)) if end >= start => {
            crate::flight_tracker::round_away(hours_between(start, end), 2)
        }
        _ => 0.0,
    };

    let route = crate::flight_tracker::prepare_route_for_output(&flight.samples, None, false);
    let actual_departure = nearest_airport(airports, flight.out_lat_lon.as_deref());
    let mut actual_arrival = nearest_airport(airports, flight.in_lat_lon.as_deref());
    if actual_arrival.is_empty() {
        actual_arrival = infer_grounded_arrival(flight, airports);
    }
    let inferred_in_utc = if in_utc.is_none() {
        infer_interrupted_in_utc(flight, &actual_arrival, airports)
    } else {
        None
    };

    let matches_departure = icao_matches(&actual_departure, flight.expected_dep.as_deref());
    let matches_arrival = icao_matches(&actual_arrival, flight.expected_arr.as_deref());
    let both_match = matches_departure && matches_arrival;
    let is_diversion = flight.in_lat_lon.is_some()
        && !actual_arrival.trim().is_empty()
        && matches_departure
        && !matches_arrival
        && flight
            .expected_arr
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty());
    let use_expected = both_match || is_diversion;

    let mut remarks = match flight.break_reason.as_deref() {
        Some("SIM_CONNECTION_LOST") => "Sim connection lost".to_owned(),
        Some("AIRCRAFT_CHANGE") => "Aircraft changed".to_owned(),
        Some("TELEPORT") => "Teleport detected".to_owned(),
        Some("SIMBRIEF_REIMPORT") => "Flight break - new SimBrief plan".to_owned(),
        _ => {
            if flight.teleport_detected {
                "Teleport detected".to_owned()
            } else {
                String::new()
            }
        }
    };
    if flight.development_taxi_in {
        remarks = prepend_remark("Development taxi-in test", &remarks);
    }
    if is_diversion {
        remarks = prepend_remark("Diversion", &remarks);
    }
    let touchdown = build_touchdown_remarks(&flight.landing_events);
    if !touchdown.trim().is_empty() {
        remarks = if remarks.trim().is_empty() {
            touchdown
        } else {
            format!("{remarks}; {touchdown}")
        };
    }

    LogbookEntry {
        id: id.to_owned(),
        date: date_source.map(format_date).unwrap_or_default(),
        flight_no: final_value(
            flight.user_flight_no.as_deref(),
            flight.expected_cs.as_deref(),
            use_expected,
        ),
        aircraft_type: flight.aircraft_title.clone().unwrap_or_default(),
        registration: final_value(
            flight.user_tail_number.as_deref(),
            flight.expected_tail_number.as_deref(),
            use_expected,
        ),
        departure: actual_departure,
        arrival: actual_arrival,
        out_lat_lon: flight.out_lat_lon.clone(),
        in_lat_lon: flight.in_lat_lon.clone(),
        out_z: out_utc.map(format_clock).unwrap_or_default(),
        in_z: in_utc
            .or(inferred_in_utc)
            .map(format_clock)
            .unwrap_or_default(),
        total_time,
        night: 0.0,
        role: "PIC".to_owned(),
        engine: engine_class(flight.max_engines_run),
        captain: "Self".to_owned(),
        other_crew: if use_expected {
            flight.expected_fo.clone().unwrap_or_default()
        } else {
            String::new()
        },
        remarks,
        notes: notes_of(flight),
        landings: flight.landing_events.len(),
        landing_events: flight.landing_events.clone(),
        route_polyline: encode_polyline(&route),
        route_alt_ft: route
            .iter()
            .map(|sample| crate::flight_tracker::round_away(sample.alt_ft, 0) as i64)
            .collect(),
        repair_gap_indices: Vec::new(),
    }
}

/// The notes that mark the flight of the pilot in the logbook.
fn notes_of(flight: &TrackedFlight) -> String {
    format!("trackedFlightId:{}", flight.id)
}

/// The identifier that the next flight of the logbook carries.
///
/// The original reads every identifier of the logbook and takes the largest
/// number that it finds.
fn next_logbook_id(entries: &[LogbookEntry]) -> String {
    let largest = entries
        .iter()
        .filter_map(|entry| entry.id.trim().parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    format!("{:011}", largest + 1)
}

/// The moment of the last movement of the flight.
///
/// The original takes the last sample that lies between the start of the
/// flight and its end and that carries a movement of the aircraft.
fn last_movement_utc(
    flight: &TrackedFlight,
    minimum: Option<SystemTime>,
    maximum: Option<SystemTime>,
) -> Option<SystemTime> {
    let mut last = None;
    for sample in &flight.samples {
        let Some(moment) = parse_moment(Some(sample.utc.as_str())) else {
            continue;
        };
        if minimum.is_some_and(|minimum| moment < minimum) {
            continue;
        }
        if maximum.is_some_and(|maximum| moment > maximum) {
            continue;
        }
        if !sample.on_ground || sample.ground_speed_kt >= 1.0 {
            last = Some(moment);
        }
    }
    last
}

/// The airport of the arrival of a flight that never arrived.
///
/// The original names the airport only when the aircraft stands still after
/// the landing and when the position of the aircraft and the position of the
/// landing name the same airport.
fn infer_grounded_arrival(flight: &TrackedFlight, airports: &[AirportLookupItem]) -> String {
    if flight.landing_events.is_empty() || flight.samples.is_empty() {
        return String::new();
    }
    let Some(terminal) = flight.samples.last() else {
        return String::new();
    };
    if !terminal.on_ground
        || terminal.ground_speed_kt > 35.0
        || !is_valid_lat_lon(terminal.lat, terminal.lon)
    {
        return String::new();
    }
    let Some(last_landing) = flight.landing_events.last() else {
        return String::new();
    };
    let (Some(last_landing_utc), Some(terminal_utc)) = (
        parse_moment(Some(last_landing.utc.as_str())),
        parse_moment(Some(terminal.utc.as_str())),
    ) else {
        return String::new();
    };
    let minutes = match terminal_utc.duration_since(last_landing_utc) {
        Ok(duration) => duration.as_secs_f64() / 60.0,
        Err(_) => return String::new(),
    };
    if !(0.0..=45.0).contains(&minutes) {
        return String::new();
    }
    infer_arrival_from_landing(
        &[terminal.lat, terminal.lon],
        &flight.landing_events,
        airports,
    )
}

/// The airport of the arrival of a flight that never arrived.
///
/// The original names the airport only when the position of the aircraft and
/// the position of the landing lie close to each other and when they name the
/// same airport.
fn infer_arrival_from_landing(
    terminal_position: &[f64],
    landing_events: &[LandingEvent],
    airports: &[AirportLookupItem],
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
        || crate::airports::great_circle_distance_nm(
            terminal_position[0],
            terminal_position[1],
            landing.lat_lon[0],
            landing.lat_lon[1],
        ) > LANDING_AIRPORT_DISTANCE_NM
    {
        return String::new();
    }
    let airport = nearest_airport(airports, Some(terminal_position));
    if airport.trim().is_empty() {
        return String::new();
    }
    let landing_airport = nearest_airport(airports, Some(&landing.lat_lon));
    if !airport.eq_ignore_ascii_case(&landing_airport) {
        return String::new();
    }
    airport
}

/// The moment of the arrival of a flight that was interrupted.
///
/// The original takes the last sample of the aircraft on the ground after the
/// landing and before the end of the flight.
fn infer_interrupted_in_utc(
    flight: &TrackedFlight,
    arrival: &str,
    airports: &[AirportLookupItem],
) -> Option<SystemTime> {
    if flight.in_utc.is_some()
        || arrival.trim().is_empty()
        || infer_grounded_arrival(flight, airports).is_empty()
    {
        return None;
    }
    let terminal = flight.samples.last()?;
    let terminal_utc = parse_moment(Some(terminal.utc.as_str()))?;
    let landing_utc = parse_moment(Some(flight.landing_events.last()?.utc.as_str()))?;
    let inferred = flight
        .samples
        .iter()
        .rev()
        .filter(|sample| sample.on_ground && sample.ground_speed_kt >= 1.0)
        .filter_map(|sample| parse_moment(Some(sample.utc.as_str())))
        .find(|moment| *moment >= landing_utc && *moment <= terminal_utc)
        .unwrap_or(terminal_utc);
    if inferred < landing_utc {
        return None;
    }
    Some(inferred)
}

/// The remarks of the landing of a flight.
///
/// The original names the wind, the visibility and the compliance of the
/// landing with the zone of the touchdown.
fn build_touchdown_remarks(landing_events: &[LandingEvent]) -> String {
    let Some(landing) = landing_events.last() else {
        return String::new();
    };
    let mut parts: Vec<String> = Vec::new();
    if let (Some(direction), Some(speed)) = (landing.wind_direction_deg_true, landing.wind_speed_kt)
    {
        if direction.is_finite() && speed.is_finite() {
            let mut direction = direction.round() as i64 % 360;
            if direction < 0 {
                direction += 360;
            }
            let mut wind = format!("Wind {direction:03}°T/{} kt", decimal(speed));
            if let Some(crosswind) = landing.crosswind_kt {
                if crosswind.is_finite() {
                    wind.push_str(&format!(" (XW {} kt)", decimal(crosswind)));
                }
            }
            parts.push(wind);
        }
    }
    if let Some(visibility) = landing.visibility_m {
        if visibility.is_finite() {
            parts.push(format!("VIS {} m", visibility.round().max(0.0) as i64));
        }
    }
    match touchdown_zone_compliance(landing_events) {
        Some(true) => parts.push("TDZ compliant".to_owned()),
        Some(false) => parts.push("Not TDZ compliant".to_owned()),
        None => {}
    }
    parts.join("; ")
}

/// Whether the landing of a flight complied with the zone of the touchdown.
///
/// The original ignores a landing that followed another landing outside of the
/// zone within twenty seconds.
fn touchdown_zone_compliance(landing_events: &[LandingEvent]) -> Option<bool> {
    let landing = landing_events.last()?;
    let compliant = landing.in_touchdown_zone?;
    if !compliant {
        return Some(compliant);
    }
    let Some(landing_utc) = parse_moment(Some(landing.utc.as_str())) else {
        return Some(true);
    };
    let interfered = landing_events[..landing_events.len() - 1]
        .iter()
        .any(|other| {
            other.in_touchdown_zone == Some(false)
                && parse_moment(Some(other.utc.as_str())).is_some_and(|other_utc| {
                    (landing_utc
                        .duration_since(other_utc)
                        .map(|duration| duration.as_secs_f64())
                        .unwrap_or_else(|error| error.duration().as_secs_f64()))
                    .abs()
                        <= 20.0
                })
        });
    Some(!interfered)
}

/// The class of the engines of the aircraft.
///
/// The original names the class `SE` for one engine and `ME` for more.
fn engine_class(max_engines_run: i64) -> String {
    match max_engines_run {
        count if count <= 0 => String::new(),
        1 => "SE".to_owned(),
        _ => "ME".to_owned(),
    }
}

/// The value that the pilot gave or the value that the plan of SimBrief names.
fn final_value(user: Option<&str>, expected: Option<&str>, use_expected: bool) -> String {
    if let Some(user) = user {
        if !user.trim().is_empty() {
            return user.to_owned();
        }
    }
    if use_expected {
        if let Some(expected) = expected {
            if !expected.trim().is_empty() {
                return expected.to_owned();
            }
        }
    }
    String::new()
}

/// Whether the airport of the flight and the airport of the plan are the same.
fn icao_matches(actual: &str, expected: Option<&str>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    if actual.trim().is_empty() || expected.trim().is_empty() {
        return false;
    }
    actual.trim().eq_ignore_ascii_case(expected.trim())
}

/// The airport that lies closest to a position.
fn nearest_airport(airports: &[AirportLookupItem], position: Option<&[f64]>) -> String {
    let Some(position) = position else {
        return String::new();
    };
    if position.len() < 2 {
        return String::new();
    }
    crate::airports::find_nearest_airport_ident(
        airports,
        position[0],
        position[1],
        AIRPORT_DISTANCE_NM,
    )
}

/// Puts a remark in front of the remarks of the flight.
fn prepend_remark(remark: &str, remarks: &str) -> String {
    if remarks.trim().is_empty() {
        remark.to_owned()
    } else {
        format!("{remark}; {remarks}")
    }
}

/// Whether a position lies on the earth.
fn is_valid_lat_lon(latitude: f64, longitude: f64) -> bool {
    latitude.is_finite()
        && longitude.is_finite()
        && (-90.0..=90.0).contains(&latitude)
        && (-180.0..=180.0).contains(&longitude)
}

/// The number of hours between two moments.
fn hours_between(from: SystemTime, to: SystemTime) -> f64 {
    match to.duration_since(from) {
        Ok(duration) => duration.as_secs_f64() / 3600.0,
        Err(_) => 0.0,
    }
}

/// Reads a moment of the flight.
fn parse_moment(value: Option<&str>) -> Option<SystemTime> {
    crate::utc::parse_utc(value?.trim())
}

/// The date of a moment in the notation of the original.
fn format_date(moment: SystemTime) -> String {
    let (year, month, day, ..) = civil(moment);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The clock of a moment in the notation of the original.
fn format_clock(moment: SystemTime) -> String {
    let (_, _, _, hour, minute, _) = civil(moment);
    format!("{hour:02}:{minute:02}")
}

/// The calendar parts of a moment.
fn civil(moment: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    crate::utc::civil_from_seconds(
        moment
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
    )
}

/// Writes a number with one decimal and without the zero behind the point.
///
/// The original writes the numbers of the remarks with the format `0.#`.
fn decimal(value: f64) -> String {
    let rounded = crate::flight_tracker::round_away(value, 1);
    let text = format!("{rounded:.1}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Writes the route of the flight.
///
/// The original writes the polyline of the route with the precision of a
/// hundredth of a degree and rounds a value in the middle away from zero.
fn encode_polyline(points: &[FlightSample]) -> String {
    let points: Vec<(f64, f64)> = points.iter().map(|point| (point.lat, point.lon)).collect();
    crate::logbook::encode_polyline(&points)
}

#[cfg(test)]
mod tests {
    use super::{
        append_flight, build_entry, engine_class, final_value, icao_matches, next_logbook_id,
        touchdown_zone_compliance,
    };
    use crate::airports::AirportLookupItem;
    use crate::flight_tracker::{FlightSample, TrackedFlight};
    use crate::logbook::{LandingEvent, LogbookEntry, LogbookStore};

    /// A flight of the pilot between Munich and Frankfurt.
    fn flight() -> TrackedFlight {
        TrackedFlight {
            id: "20240504_120000_a320".to_owned(),
            aircraft_title: Some("A320".to_owned()),
            development_taxi_in: false,
            started_utc: "2024-05-04T12:00:00.0000000Z".to_owned(),
            completed_utc: Some("2024-05-04T13:20:00.0000000Z".to_owned()),
            out_utc: Some("2024-05-04T12:05:00.0000000Z".to_owned()),
            off_utc: Some("2024-05-04T12:15:00.0000000Z".to_owned()),
            on_utc: Some("2024-05-04T13:10:00.0000000Z".to_owned()),
            in_utc: Some("2024-05-04T13:15:00.0000000Z".to_owned()),
            out_lat_lon: Some(vec![48.3538, 11.7861]),
            in_lat_lon: Some(vec![50.0379, 8.5622]),
            out_icao: Some("EDMM".to_owned()),
            in_icao: Some("EDDF".to_owned()),
            expected_dep: Some("EDMM".to_owned()),
            expected_arr: Some("EDDF".to_owned()),
            expected_cs: Some("DLH400".to_owned()),
            expected_fo: Some("Jane Doe".to_owned()),
            expected_tail_number: Some("D-AIZA".to_owned()),
            user_flight_no: Some("DLH400".to_owned()),
            user_tail_number: Some("D-AIZA".to_owned()),
            sim_brief_fetched: true,
            started_airborne: false,
            navlog: None,
            origin_lat_long: None,
            destination_lat_long: None,
            max_engines_run: 2,
            landing_events: vec![LandingEvent {
                utc: "2024-05-04T13:10:00.0000000Z".to_owned(),
                lat_lon: vec![50.0379, 8.5622],
                wind_direction_deg_true: Some(250.0),
                wind_speed_kt: Some(12.0),
                crosswind_kt: Some(5.0),
                visibility_m: Some(9_999.0),
                in_touchdown_zone: Some(true),
                ..LandingEvent::default()
            }],
            landings: 1,
            status: "completed".to_owned(),
            flight_phase: "parked".to_owned(),
            teleport_detected: false,
            break_reason: None,
            samples: vec![
                FlightSample {
                    utc: "2024-05-04T12:05:00.0000000Z".to_owned(),
                    lat: 48.3538,
                    lon: 11.7861,
                    alt_ft: 0.0,
                    ground_speed_kt: 10.0,
                    on_ground: true,
                    vs_fpm: 0.0,
                },
                FlightSample {
                    utc: "2024-05-04T13:15:00.0000000Z".to_owned(),
                    lat: 50.0379,
                    lon: 8.5622,
                    alt_ft: 0.0,
                    ground_speed_kt: 0.0,
                    on_ground: true,
                    vs_fpm: 0.0,
                },
            ],
            connection_dropped: false,
            connection_dropped_utc: None,
            gsx_stand_route_manual_offer_claimed: false,
        }
    }

    /// The airports of the flight of the pilot.
    fn airports() -> Vec<AirportLookupItem> {
        vec![
            AirportLookupItem {
                ident: "EDMM".to_owned(),
                iata_code: Some("MUC".to_owned()),
                name: Some("Munich Airport".to_owned()),
                municipality: Some("Munich".to_owned()),
                iso_country: Some("DE".to_owned()),
                iso_region: Some("BY".to_owned()),
                airport_type: Some("large_airport".to_owned()),
                latitude_deg: 48.3538,
                longitude_deg: 11.7861,
            },
            AirportLookupItem {
                ident: "EDDF".to_owned(),
                iata_code: Some("FRA".to_owned()),
                name: Some("Frankfurt Airport".to_owned()),
                municipality: Some("Frankfurt".to_owned()),
                iso_country: Some("DE".to_owned()),
                iso_region: Some("HE".to_owned()),
                airport_type: Some("large_airport".to_owned()),
                latitude_deg: 50.0379,
                longitude_deg: 8.5622,
            },
        ]
    }

    #[test]
    fn builds_the_entry_of_the_logbook_out_of_the_flight() {
        let entry = build_entry(&flight(), &airports(), "00000000001");
        assert_eq!(entry.id, "00000000001");
        assert_eq!(entry.date, "2024-05-04");
        assert_eq!(entry.flight_no, "DLH400");
        assert_eq!(entry.aircraft_type, "A320");
        assert_eq!(entry.registration, "D-AIZA");
        assert_eq!(entry.departure, "EDMM");
        assert_eq!(entry.arrival, "EDDF");
        assert_eq!(entry.out_z, "12:05");
        assert_eq!(entry.in_z, "13:15");
        assert_eq!(entry.total_time, 1.17);
        assert_eq!(entry.role, "PIC");
        assert_eq!(entry.engine, "ME");
        assert_eq!(entry.captain, "Self");
        assert_eq!(entry.other_crew, "Jane Doe");
        assert_eq!(entry.notes, "trackedFlightId:20240504_120000_a320");
        assert!(
            entry.remarks.contains("Wind 250°T/12 kt"),
            "{}",
            entry.remarks
        );
        assert!(entry.remarks.contains("TDZ compliant"), "{}", entry.remarks);
        assert!(!entry.route_polyline.is_empty());
        assert_eq!(entry.route_alt_ft.len(), 2);
    }

    #[test]
    fn writes_the_flight_of_the_pilot_only_once() {
        let folder =
            std::env::temp_dir().join(format!("openefb-tracked-logbook-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("create the folder of the logbook");
        let path = folder.join("logbook.json");
        let store = LogbookStore::default();

        let outcome = append_flight(&store, &path, &flight(), &airports())
            .expect("write the flight into the logbook");
        assert_eq!(outcome, super::AppendOutcome::Appended);

        let outcome = append_flight(&store, &path, &flight(), &airports())
            .expect("write the flight into the logbook");
        assert_eq!(outcome, super::AppendOutcome::Present);

        let entries = store.entries(&path).expect("read the logbook");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].notes, "trackedFlightId:20240504_120000_a320");

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn numbers_the_flights_of_the_logbook() {
        let entries = vec![
            LogbookEntry {
                id: "00000000007".to_owned(),
                ..LogbookEntry::default()
            },
            LogbookEntry {
                id: "00000000002".to_owned(),
                ..LogbookEntry::default()
            },
            LogbookEntry {
                id: "not a number".to_owned(),
                ..LogbookEntry::default()
            },
        ];
        assert_eq!(next_logbook_id(&entries), "00000000008");
        assert_eq!(next_logbook_id(&[]), "00000000001");
    }

    #[test]
    fn names_the_class_of_the_engines() {
        assert_eq!(engine_class(0), "");
        assert_eq!(engine_class(1), "SE");
        assert_eq!(engine_class(2), "ME");
    }

    #[test]
    fn prefers_the_value_of_the_pilot() {
        assert_eq!(final_value(Some("DLH400"), Some("LH100"), true), "DLH400");
        assert_eq!(final_value(None, Some("LH100"), true), "LH100");
        assert_eq!(final_value(None, Some("LH100"), false), "");
    }

    #[test]
    fn compares_the_airports_of_the_flight_and_of_the_plan() {
        assert!(icao_matches("EDMM", Some("edmm")));
        assert!(!icao_matches("EDMM", Some("EDDF")));
        assert!(!icao_matches("", Some("EDMM")));
        assert!(!icao_matches("EDMM", None));
    }

    #[test]
    fn ignores_a_landing_outside_of_the_zone() {
        let landings = vec![
            LandingEvent {
                utc: "2024-05-04T13:09:50.0000000Z".to_owned(),
                in_touchdown_zone: Some(false),
                ..LandingEvent::default()
            },
            LandingEvent {
                utc: "2024-05-04T13:10:00.0000000Z".to_owned(),
                in_touchdown_zone: Some(true),
                ..LandingEvent::default()
            },
        ];
        assert_eq!(touchdown_zone_compliance(&landings), Some(false));
    }

    #[test]
    fn accepts_a_landing_that_follows_a_landing_outside_of_the_zone() {
        let landings = vec![
            LandingEvent {
                utc: "2024-05-04T13:09:00.0000000Z".to_owned(),
                in_touchdown_zone: Some(false),
                ..LandingEvent::default()
            },
            LandingEvent {
                utc: "2024-05-04T13:10:00.0000000Z".to_owned(),
                in_touchdown_zone: Some(true),
                ..LandingEvent::default()
            },
        ];
        assert_eq!(touchdown_zone_compliance(&landings), Some(true));
    }
}
