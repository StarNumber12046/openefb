//! The tracker of the flight of the pilot.
//!
//! The original connector follows the flight in the static `FlightTracker`.
//! It watches the snapshots that the SimConnect session delivers, keeps the
//! lifecycle of the flight, the samples of the route and the landings, and it
//! answers the routes `/efbx/flights/current` and
//! `/efbx/flights/current/track` from that state.
//!
//! The sources are the decompiled `FlightTracker.cs`, `TrackedFlight.cs`,
//! `FlightSample.cs`, `FlightSnapshot.cs` and `CurrentFlightTrackResponse.cs`
//! of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::AppState;
use crate::airports::{self, AirportLookupItem};
use crate::logbook::{LandingEvent, LogbookEntry};
use crate::presence::PresenceSignal;
use crate::sim_state::SimState;

/// The largest number of points that the live track answers.
const MAX_TRACK_POINTS: usize = 1200;

/// The number of revisions of the live track that the tracker remembers.
const TRACK_REVISION_HISTORY: usize = 8;

/// The window in which the track of the flight stays the same.
///
/// The original keeps the answer of the track for three seconds when the
/// flight did not change.
const TRACK_CACHE_WINDOW: Duration = Duration::from_secs(3);

/// The window in which the connector regards the flight as actively tracked.
const ACTIVE_TRACKING_WINDOW: Duration = Duration::from_secs(15);

/// The distance in nautical miles that the aircraft may cover on the ground
/// before the original treats the jump as a teleport.
const GROUND_TELEPORT_DISTANCE_NM: f64 = 3.0;

/// The speed in knots above which a jump is impossible.
const IMPOSSIBLE_SPEED_KT: f64 = 2000.0;

/// The number of metres that the aircraft may move on the ground before the
/// original rebases the position of the flight.
const PREFLIGHT_REBASE_DISTANCE_M: f64 = 10.0;

/// The number of seconds between two writes of the recovery file.
///
/// The original writes the flight of the pilot every five seconds.
const PERSIST_INTERVAL_SECONDS: f64 = 5.0;

/// A sample of the route of the flight.
///
/// The original keeps the properties of the sample in `FlightSample.cs` with
/// their PascalCase names.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct FlightSample {
    /// The moment of the sample.
    #[serde(rename = "Utc", default)]
    pub utc: String,
    /// The latitude in degrees.
    #[serde(rename = "Lat", default)]
    pub lat: f64,
    /// The longitude in degrees.
    #[serde(rename = "Lon", default)]
    pub lon: f64,
    /// The altitude in feet.
    #[serde(rename = "AltFt", default)]
    pub alt_ft: f64,
    /// The ground speed in knots.
    #[serde(rename = "GroundSpeedKt", default)]
    pub ground_speed_kt: f64,
    /// Whether the aircraft was on the ground.
    #[serde(rename = "OnGround", default)]
    pub on_ground: bool,
    /// The vertical speed in feet per minute.
    #[serde(rename = "VSFPM", default)]
    pub vs_fpm: f64,
}

/// The flight that the connector follows.
///
/// The original keeps the properties of the flight in `TrackedFlight.cs`. The
/// properties that carry another name in the JSON of the original keep that
/// name here.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TrackedFlight {
    /// The identifier of the flight.
    #[serde(rename = "Id", default)]
    pub id: String,
    /// The title of the aircraft.
    #[serde(rename = "AircraftTitle", default)]
    pub aircraft_title: Option<String>,
    /// Whether the flight is a development taxi-in.
    #[serde(rename = "DevelopmentTaxiIn", default)]
    pub development_taxi_in: bool,
    /// The moment of the start of the flight.
    #[serde(rename = "StartedUtc", default)]
    pub started_utc: String,
    /// The moment of the end of the flight.
    #[serde(rename = "CompletedUtc", default)]
    pub completed_utc: Option<String>,
    /// The moment of the push-back.
    #[serde(rename = "OutUtc", default)]
    pub out_utc: Option<String>,
    /// The moment of the take-off.
    #[serde(rename = "OffUtc", default)]
    pub off_utc: Option<String>,
    /// The moment of the landing.
    #[serde(rename = "OnUtc", default)]
    pub on_utc: Option<String>,
    /// The moment of the arrival.
    #[serde(rename = "InUtc", default)]
    pub in_utc: Option<String>,
    /// The position of the push-back.
    #[serde(rename = "OutLatLon", default)]
    pub out_lat_lon: Option<Vec<f64>>,
    /// The position of the arrival.
    #[serde(rename = "InLatLon", default)]
    pub in_lat_lon: Option<Vec<f64>>,
    /// The airport of the push-back.
    #[serde(rename = "OutIcao", default)]
    pub out_icao: Option<String>,
    /// The airport of the arrival.
    #[serde(rename = "InIcao", default)]
    pub in_icao: Option<String>,
    /// The expected departure.
    #[serde(rename = "ExpectedDep", default)]
    pub expected_dep: Option<String>,
    /// The expected arrival.
    #[serde(rename = "ExpectedArr", default)]
    pub expected_arr: Option<String>,
    /// The expected cost index.
    #[serde(rename = "ExpectedCS", default)]
    pub expected_cs: Option<String>,
    /// The expected fuel on board.
    #[serde(rename = "ExpectedFO", default)]
    pub expected_fo: Option<String>,
    /// The expected tail number.
    #[serde(rename = "ExpectedTailNumber", default)]
    pub expected_tail_number: Option<String>,
    /// The flight number of the pilot.
    #[serde(rename = "UserFlightNo", default)]
    pub user_flight_no: Option<String>,
    /// The tail number of the pilot.
    #[serde(rename = "UserTailNumber", default)]
    pub user_tail_number: Option<String>,
    /// Whether the plan of the flight came from SimBrief.
    #[serde(rename = "SimBriefFetched", default)]
    pub sim_brief_fetched: bool,
    /// Whether the connector found the aircraft in the air.
    #[serde(rename = "StartedAirborne", default)]
    pub started_airborne: bool,
    /// The plan of the flight.
    #[serde(rename = "navlog", default)]
    pub navlog: Option<Value>,
    /// The position of the origin of the plan.
    #[serde(rename = "originLatLong", default)]
    pub origin_lat_long: Option<Vec<f64>>,
    /// The position of the destination of the plan.
    #[serde(rename = "destinationLatLong", default)]
    pub destination_lat_long: Option<Vec<f64>>,
    /// The largest number of engines that ran at the same time.
    #[serde(rename = "MaxEnginesRun", default)]
    pub max_engines_run: i64,
    /// The landings of the flight.
    #[serde(rename = "landingEvents", default)]
    pub landing_events: Vec<LandingEvent>,
    /// The number of the landings of the flight.
    ///
    /// The original computes the value from the list of the landings.
    #[serde(rename = "landings", default)]
    pub landings: usize,
    /// The status of the flight.
    #[serde(rename = "Status", default = "default_status")]
    pub status: String,
    /// The phase of the flight.
    #[serde(rename = "flightPhase", default = "default_flight_phase")]
    pub flight_phase: String,
    /// Whether the connector saw the aircraft jump.
    #[serde(rename = "TeleportDetected", default)]
    pub teleport_detected: bool,
    /// The reason why the connector broke the flight.
    #[serde(rename = "BreakReason", default)]
    pub break_reason: Option<String>,
    /// The samples of the route of the flight.
    #[serde(rename = "Samples", default)]
    pub samples: Vec<FlightSample>,
    /// Whether the session of the simulator was lost.
    #[serde(rename = "ConnectionDropped", default)]
    pub connection_dropped: bool,
    /// The moment of the loss of the session.
    #[serde(rename = "ConnectionDroppedUtc", default)]
    pub connection_dropped_utc: Option<String>,
    /// Whether the offer of the route manual of the stand was claimed.
    #[serde(rename = "GsxStandRouteManualOfferClaimed", default)]
    pub gsx_stand_route_manual_offer_claimed: bool,
}

impl TrackedFlight {
    /// Records a landing of the flight.
    fn add_landing(&mut self, landing: LandingEvent) {
        self.landing_events.push(landing);
        self.landings = self.landing_events.len();
    }
}

/// The status of a flight that carries no status.
///
/// The original initializes the status of a flight with `tracking`.
fn default_status() -> String {
    "tracking".to_owned()
}

/// The phase of a flight that carries no phase.
///
/// The original initializes the phase of a flight with `parked`.
fn default_flight_phase() -> String {
    "parked".to_owned()
}

/// The live track of the flight.
///
/// The original keeps the properties of the track in
/// `CurrentFlightTrackResponse.cs`.
#[derive(Clone, Debug, Serialize)]
struct TrackResponse {
    /// Whether a flight is being followed.
    active: bool,
    /// The identifier of the flight.
    #[serde(rename = "flightId")]
    flight_id: String,
    /// The revision of the track.
    revision: String,
    /// The status of the flight.
    status: String,
    /// The phase of the flight.
    #[serde(rename = "flightPhase")]
    flight_phase: String,
    /// The points of the route.
    points: Vec<Value>,
}

impl Default for TrackResponse {
    fn default() -> Self {
        Self {
            active: false,
            flight_id: String::new(),
            revision: "none".to_owned(),
            status: String::new(),
            flight_phase: String::new(),
            points: Vec::new(),
        }
    }
}

/// A snapshot of the simulator that the tracker observes.
///
/// The original builds the snapshot in the handler of the data of the
/// SimConnect session and hands it to `FlightTracker.ProcessSnapshot`.
#[derive(Clone, Debug)]
struct Snapshot {
    utc: SystemTime,
    title: String,
    latitude: f64,
    longitude: f64,
    altitude_ft: f64,
    ground_speed_kt: f64,
    on_ground: bool,
    landing_rate_fpm: f64,
    vs_fpm: f64,
    engines_running: Vec<bool>,
    track_true_deg: Option<f64>,
    wind_direction_deg_true: Option<f64>,
    wind_speed_kt: Option<f64>,
    visibility_m: Option<f64>,
    touchdown_latitude: Option<f64>,
    touchdown_longitude: Option<f64>,
    touchdown_normal_velocity_fps: Option<f64>,
    simulation_rate: f64,
}

impl Snapshot {
    /// Builds the snapshot of the state that the simulator published.
    fn from_state(state: &SimState) -> Self {
        let location = &state.location;
        Self {
            utc: state.updated_at.unwrap_or_else(SystemTime::now),
            title: state.title.clone().unwrap_or_default(),
            latitude: location.latitude,
            longitude: location.longitude,
            altitude_ft: location.altitude_amsl,
            ground_speed_kt: location.ground_speed,
            on_ground: location.on_ground,
            // The original reads the vertical speed in feet per second and
            // writes it in feet per minute.
            landing_rate_fpm: location.landing_rate * 60.0,
            vs_fpm: location.vertical_speed * 60.0,
            engines_running: location.engines_running.clone(),
            track_true_deg: Some(location.track_true),
            wind_direction_deg_true: state.ambient_wind_direction_deg_true,
            wind_speed_kt: state.ambient_wind_speed_kt,
            visibility_m: location.visibility_m,
            touchdown_latitude: state.touchdown_latitude_deg,
            touchdown_longitude: state.touchdown_longitude_deg,
            touchdown_normal_velocity_fps: state.touchdown_normal_velocity_fps,
            simulation_rate: location.simulation_rate,
        }
    }

    /// Whether the aircraft may be in the air.
    fn is_plausible_airborne(&self) -> bool {
        !self.on_ground
            && (-1000.0..=60000.0).contains(&self.altitude_ft)
            && self.ground_speed_kt >= 30.0
    }
}

/// A landing that the connector still corrects.
#[derive(Clone, Debug)]
struct PendingTouchdown {
    /// The index of the landing in the list of the landings.
    landing: usize,
    /// The snapshot before the contact.
    before_contact: Snapshot,
    /// The snapshot of the contact.
    contact: Snapshot,
    /// The snapshot that carried the position of the touchdown.
    position_sample: Option<Snapshot>,
}

/// The state of the tracker.
#[derive(Default)]
struct TrackerState {
    /// The flight that the connector follows.
    current: Option<TrackedFlight>,
    /// The snapshot before the one that the tracker observes.
    previous: Option<Snapshot>,
    /// The landing that the connector still corrects.
    pending_touchdown: Option<PendingTouchdown>,
    /// The moment since which the aircraft was slower than two knots.
    below_out_speed_since: Option<SystemTime>,
    /// The moment since which the aircraft was slower than one knot.
    below_in_speed_since: Option<SystemTime>,
    /// The moment since which the aircraft may be in the air.
    off_candidate_since: Option<SystemTime>,
    /// The moment since which the aircraft is on the ground after the flight.
    on_candidate_since: Option<SystemTime>,
    /// The moment since which the aircraft stands still with the engines off.
    stationary_since: Option<SystemTime>,
    /// The moment of the last sample of the route.
    last_sample_written: Option<SystemTime>,
    /// Whether the session of the simulator is established.
    connected: bool,
    /// The moment of the start of the tracker.
    initialized_at: Option<SystemTime>,
    /// The moment of the loss of the session of the simulator.
    connection_dropped_at: Option<SystemTime>,
    /// The answer of the live track that the tracker keeps.
    live_track_cache: Option<TrackResponse>,
    /// The revision of the answer of the live track.
    live_track_revision: String,
    /// The revisions of the live track that the tracker remembers.
    live_track_revisions: Vec<TrackResponse>,
    /// The moment when the answer of the live track was built.
    live_track_built_at: Option<Instant>,
    /// Whether the flight of the pilot was written into the logbook of the
    /// account.
    ///
    /// The original writes the flight of the pilot into the logbook when the
    /// flight ends and it never writes the same flight twice.
    flight_written: bool,
    /// The moment of the last write of the recovery file.
    last_persist: Option<SystemTime>,
    /// The flight that the presence of the pilot keeps.
    ///
    /// The original keeps the flight that ended, so that the presence of the
    /// pilot still names it while the pilot does not fly.
    retained_presence: Option<TrackedFlight>,
    /// The change of the flight that the presence keeps.
    ///
    /// The server writes the change into the file of the presence.
    presence_change: Option<PresenceChange>,
    /// The signal that asks the client of the presence to publish the state.
    ///
    /// The original releases a semaphore of the presence when the flight
    /// starts, when the plan changes and when the identity of the pilot
    /// changes.
    presence_signal: Option<PresenceSignal>,
    /// Whether the tracker still needs to name the airports of the flight.
    ///
    /// The original names the airports of the flight when the push-back or
    /// the arrival was recorded.
    icaos_pending: bool,
}

/// The change of the flight that the presence of the pilot keeps.
///
/// The original writes the file of the presence when the flight ends and it
/// removes the file when a new flight starts.
#[derive(Clone, Debug)]
pub(crate) enum PresenceChange {
    /// The presence keeps this flight.
    Retained(Box<TrackedFlight>),
    /// The presence keeps no flight.
    Cleared,
}

/// The plan of SimBrief that starts a new tracked flight.
///
/// The original hands the fields of the plan to
/// `FlightTracker.RestartCurrentFlightFromSimBrief`.
#[derive(Clone, Debug, Default)]
pub(crate) struct SimBriefRestartPlan {
    /// The airport of the departure.
    pub departure: String,
    /// The airport of the arrival.
    pub arrival: String,
    /// The call sign of the flight.
    pub callsign: String,
    /// The registration of the aircraft.
    pub registration: String,
    /// The first officer of the flight.
    pub first_officer: String,
    /// The route of the plan.
    pub navlog: Option<Value>,
    /// The position of the airport of the departure.
    pub origin_lat_long: Option<[f64; 2]>,
    /// The position of the airport of the arrival.
    pub destination_lat_long: Option<[f64; 2]>,
}

/// The result of the development taxi-in of the flight of the pilot.
///
/// The original answers the development taxi-in with the identifier of the
/// flight and with the phase of the flight.
#[derive(Clone, Debug, Default)]
pub(crate) struct DevelopmentTaxiIn {
    /// The identifier of the flight that the connector follows.
    pub flight_id: String,
    /// The phase of the flight.
    pub flight_phase: String,
}

/// The memory that the tracker of the flight uses.
///
/// The original publishes the same numbers in the section of the tracker of
/// the flight of its diagnostics of the memory.
#[derive(Clone, Debug, Default)]
pub(crate) struct FlightTrackerMemorySnapshot {
    /// Whether the logbook of the account is held in memory.
    pub logbook_cache_loaded: bool,
    /// The number of the bytes of the logbook in memory.
    pub logbook_cached_json_bytes: u64,
    /// The number of the bytes of the file of the logbook.
    pub logbook_file_bytes: u64,
    /// The number of the airports of the logbook in memory.
    pub logbook_airport_code_count: usize,
    /// The number of the places of the logbook in memory.
    pub logbook_location_count: usize,
    /// The number of the dates of the logbook in memory.
    pub logbook_date_count: usize,
    /// The number of the samples of the flight that the connector follows.
    pub current_flight_sample_count: usize,
    /// The number of the samples of the flight that the presence keeps.
    pub retained_presence_sample_count: usize,
    /// The number of the revisions of the live track.
    pub live_track_revision_count: usize,
    /// The number of the points of the live track.
    pub live_track_point_count: usize,
}

/// The result of the restart of the tracked flight.
///
/// The original keeps the result in `SimBriefFlightRestartResult`.
#[derive(Clone, Debug, Default)]
pub(crate) struct SimBriefRestartResult {
    /// The reason why the flight could not be restarted.
    pub error: Option<&'static str>,
    /// The identifier of the flight that the connector followed.
    pub previous_flight_id: String,
    /// The identifier of the flight that the connector follows now.
    pub new_flight_id: String,
    /// Whether the flight that ended was written into the logbook.
    pub previous_flight_logged: bool,
}

/// The tracker of the flight of the pilot.
///
/// The original keeps the tracker in a static class, so the port keeps it in
/// the state of the server and shares it with the thread of the simulator.
pub(crate) struct FlightTracker {
    state: Mutex<TrackerState>,
    /// The airports of the account.
    ///
    /// The original looks for the airport that is closest to the position of
    /// the push-back and of the arrival, so the port needs the same lookup
    /// table.
    airports: Arc<airports::AirportStore>,
}

impl FlightTracker {
    /// Builds the tracker of the flight of the pilot.
    pub(crate) fn new(airports: Arc<airports::AirportStore>) -> Self {
        Self {
            state: Mutex::new(TrackerState {
                initialized_at: Some(SystemTime::now()),
                ..TrackerState::default()
            }),
            airports,
        }
    }

    /// Observes a snapshot of the simulator.
    ///
    /// The original hands every snapshot of the SimConnect session to
    /// `FlightTracker.ProcessSnapshot`.
    pub(crate) fn observe(&self, state: &SimState) {
        let snapshot = Snapshot::from_state(state);
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.process(&snapshot);
        let pending = guard.icaos_pending;
        drop(guard);
        if pending {
            // The original looks for the airports of the flight when the
            // push-back or the arrival was recorded.
            self.update_cached_icaos();
        }
    }

    /// Names the airports of the flight of the pilot.
    ///
    /// The original looks for the airport that is closest to the position of
    /// the push-back and of the arrival, so that the flight names its
    /// airports even when the pilot did not fetch a plan of SimBrief.
    fn update_cached_icaos(&self) {
        let Some(airports) = self.airports.snapshot() else {
            return;
        };
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.update_cached_icaos(&airports);
    }

    /// Records that the session of the simulator was lost.
    ///
    /// The original breaks the flight when the SimConnect session ends.
    pub(crate) fn connection_dropped(&self, utc: SystemTime) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.connected = false;
        guard.break_because_disconnected(utc);
    }

    /// Turns the flight of the pilot into a development taxi-in.
    ///
    /// The original marks the flight of the pilot as a development taxi-in, so
    /// that the pilot may exercise the arrival and the disembarkation without
    /// flying. The flight needs fresh telemetry of the simulator, the aircraft
    /// needs to be on the ground and at least one engine needs to run.
    pub(crate) fn enter_development_taxi_in(&self) -> Result<DevelopmentTaxiIn, String> {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let snapshot = guard.previous.clone();
        let connected = guard.connected;
        let Some(mut current) = guard.current.take() else {
            return Err("No active flight is being tracked.".to_owned());
        };

        let mut failure: Option<&'static str> = None;
        if current.completed_utc.is_some()
            || current
                .break_reason
                .as_deref()
                .is_some_and(|reason| !reason.trim().is_empty())
        {
            failure = Some("The active flight has already ended or been interrupted.");
        } else if !connected || current.connection_dropped {
            failure = Some("Fresh connected simulator telemetry is required.");
        } else if let Some(snapshot) = snapshot.as_ref() {
            let age = SystemTime::now()
                .duration_since(snapshot.utc)
                .map(|duration| duration.as_secs_f64())
                .unwrap_or(f64::MAX);
            if age > 15.0 {
                failure = Some("Fresh connected simulator telemetry is required.");
            } else if !snapshot.on_ground {
                failure = Some("The aircraft must be on the ground.");
            } else if !snapshot.engines_running.iter().any(|running| *running) {
                failure = Some("Start at least one engine before entering development taxi-in.");
            }
        } else {
            failure = Some("Fresh connected simulator telemetry is required.");
        }

        if let Some(message) = failure {
            guard.current = Some(current);
            return Err(message.to_owned());
        }

        let snapshot = snapshot.expect("the snapshot of the simulator");
        if !current.development_taxi_in {
            let now = format_utc(snapshot.utc);
            if current.out_utc.is_none() {
                current.out_utc = Some(now.clone());
                current.out_lat_lon = Some(vec![snapshot.latitude, snapshot.longitude]);
            }
            if current.off_utc.is_none() {
                current.off_utc = Some(now.clone());
            }
            if current.on_utc.is_none() {
                current.on_utc = Some(now);
            }
            current.development_taxi_in = true;
            guard.below_out_speed_since = None;
            guard.below_in_speed_since = None;
            guard.off_candidate_since = None;
            guard.on_candidate_since = None;
            guard.stationary_since = None;
        }
        current.status = if current.in_utc.is_none() {
            "landed".to_owned()
        } else {
            "parked".to_owned()
        };

        guard.current = Some(current);
        guard.update_flight_phase(&snapshot);
        let current = guard.current.as_ref().expect("the flight of the pilot");
        Ok(DevelopmentTaxiIn {
            flight_id: current.id.clone(),
            flight_phase: current.flight_phase.clone(),
        })
    }

    /// The flight that ended and that nobody wrote into the logbook yet.
    ///
    /// The original writes the flight of the pilot into the logbook of the
    /// account when the flight ends. It offers the disembarkation of the
    /// arrival when it wrote the flight.
    pub(crate) fn take_finished_flight(&self) -> Option<TrackedFlight> {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let current = guard.current.as_ref()?;
        if current.completed_utc.is_none() || guard.flight_written {
            return None;
        }
        Some(current.clone())
    }

    /// Records that the flight of the pilot is in the logbook of the account.
    ///
    /// The original never writes the same flight of the pilot twice.
    pub(crate) fn mark_flight_written(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.flight_written = true;
    }

    /// Whether the flight of the pilot is in the logbook of the account.
    pub(crate) fn flight_is_written(&self) -> bool {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.flight_written
    }

    /// The flight of the pilot that the connector writes into its recovery
    /// file.
    ///
    /// The original writes the flight of the pilot every five seconds, so that
    /// the flight survives a crash of the connector.
    pub(crate) fn flight_to_persist(&self, utc: SystemTime) -> Option<TrackedFlight> {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if guard
            .last_persist
            .is_some_and(|last| seconds_between(last, utc) < PERSIST_INTERVAL_SECONDS)
        {
            return None;
        }
        // The original names the airports of the flight every time that it
        // writes the recovery file.
        if let Some(airports) = self.airports.snapshot() {
            guard.update_cached_icaos(&airports);
        }
        let current = guard.current.clone()?;
        guard.last_persist = Some(utc);
        Some(current)
    }

    /// The flight of the pilot that the connector writes into its recovery
    /// file when it stops.
    ///
    /// The original writes the flight of the pilot when the connector stops,
    /// so that the flight does not lose the samples of its route.
    pub(crate) fn flight_to_flush(&self) -> Option<TrackedFlight> {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.current.clone()
    }

    /// Follows the flight that the connector recovered from its recovery file.
    ///
    /// The original reads the flight of the pilot when it starts and it keeps
    /// the last sample of the route as the snapshot before the one that the
    /// simulator sends.
    pub(crate) fn restore(&self, flight: TrackedFlight) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.previous = flight.samples.last().map(|sample| Snapshot {
            utc: crate::utc::parse_utc(&sample.utc).unwrap_or_else(SystemTime::now),
            title: flight.aircraft_title.clone().unwrap_or_default(),
            latitude: sample.lat,
            longitude: sample.lon,
            altitude_ft: sample.alt_ft,
            ground_speed_kt: sample.ground_speed_kt,
            on_ground: sample.on_ground,
            landing_rate_fpm: 0.0,
            vs_fpm: sample.vs_fpm,
            engines_running: Vec::new(),
            track_true_deg: None,
            wind_direction_deg_true: None,
            wind_speed_kt: None,
            visibility_m: None,
            simulation_rate: 1.0,
            touchdown_latitude: None,
            touchdown_longitude: None,
            touchdown_normal_velocity_fps: None,
        });
        guard.current = Some(flight);
        guard.flight_written = false;
    }

    /// Keeps the flight that ended for the presence of the pilot.
    ///
    /// The original keeps the flight that ended in
    /// `Flights/last_presence_flight_state.json`, so that the presence of the
    /// pilot still names the flight while the pilot does not fly.
    pub(crate) fn retain_for_presence(&self, flight: &TrackedFlight) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.retain_for_presence(flight);
    }

    /// Forgets the flight that the presence of the pilot kept.
    ///
    /// The original removes the file of the presence when the plan of
    /// SimBrief changes, when a new flight starts and when the pilot
    /// restarts the flight from a plan.
    pub(crate) fn clear_retained_presence(&self) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.clear_retained_presence();
    }

    /// Selects the signal that asks the client of the presence to publish the
    /// state of the pilot.
    ///
    /// The original asks for an immediate update when the flight starts, when
    /// the plan changes and when the identity of the pilot changes.
    pub(crate) fn set_presence_signal(&self, signal: PresenceSignal) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.presence_signal = Some(signal);
    }

    /// The change of the flight that the presence of the pilot keeps.
    ///
    /// The server writes the change into the file of the presence.
    pub(crate) fn take_presence_change(&self) -> Option<PresenceChange> {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.presence_change.take()
    }

    /// Reads the flight that the presence of the pilot kept.
    ///
    /// The original reads the file of the presence when it starts.
    pub(crate) fn restore_retained_presence(&self, flight: TrackedFlight) {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.retained_presence = Some(flight);
    }

    /// Refreshes the flight that the presence of the pilot keeps from the
    /// entry of the logbook that the pilot corrected.
    ///
    /// The original refreshes the flight that the presence keeps when the
    /// notes of the entry name the flight of the tracker, so that the
    /// presence of the pilot carries the corrections of the pilot.
    pub(crate) fn refresh_retained_presence(&self, entry: &LogbookEntry) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.refresh_retained_presence(entry)
    }

    /// The flight that the presence of the pilot publishes.
    ///
    /// The original publishes the flight that it follows when the flight has
    /// really started and the flight that it kept when the pilot does not fly.
    pub(crate) fn flight_state_for_presence(&self) -> Value {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(current) = guard.current.as_ref() {
            if guard.has_real_flight_started() {
                return serde_json::to_value(current).unwrap_or_else(|_| json!({}));
            }
        }
        if let Some(retained) = guard.retained_presence.as_ref() {
            return serde_json::to_value(retained).unwrap_or_else(|_| json!({}));
        }
        match guard.current.as_ref() {
            Some(current) => serde_json::to_value(current).unwrap_or_else(|_| json!({})),
            None => json!({}),
        }
    }

    /// The flight that the connector follows.
    ///
    /// The answer carries the state of the tracker in the field
    /// `activelyTracking`, like the original does.
    pub(crate) fn current_flight(&self, include_samples: bool) -> Value {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let Some(current) = guard.current.as_ref() else {
            // The original answers an empty object when it follows no
            // flight. The state of the tracker is not part of it.
            return json!({});
        };
        let mut value = serde_json::to_value(current).unwrap_or_else(|_| json!({}));
        if !include_samples {
            if let Some(map) = value.as_object_mut() {
                map.remove("Samples");
            }
        }
        if let Some(map) = value.as_object_mut() {
            map.insert(
                "activelyTracking".to_owned(),
                json!(guard.is_actively_tracking()),
            );
        }
        value
    }

    /// The live track of the flight.
    fn track(&self) -> TrackResponse {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.track()
    }

    /// The memory that the tracker of the flight uses.
    ///
    /// The original names this method `GetMemoryDiagnosticsSnapshot` and
    /// publishes the same numbers in the section of the tracker of the flight
    /// of its diagnostics of the memory.
    pub(crate) fn memory_diagnostics(&self) -> FlightTrackerMemorySnapshot {
        let guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        FlightTrackerMemorySnapshot {
            logbook_cache_loaded: false,
            logbook_cached_json_bytes: 0,
            logbook_file_bytes: 0,
            logbook_airport_code_count: 0,
            logbook_location_count: 0,
            logbook_date_count: 0,
            current_flight_sample_count: guard
                .current
                .as_ref()
                .map(|flight| flight.samples.len())
                .unwrap_or_default(),
            retained_presence_sample_count: guard
                .retained_presence
                .as_ref()
                .map(|flight| flight.samples.len())
                .unwrap_or_default(),
            live_track_revision_count: guard.live_track_revisions.len(),
            live_track_point_count: guard
                .live_track_revisions
                .iter()
                .map(|revision| revision.points.len())
                .sum(),
        }
    }

    /// Restarts the tracked flight from a plan of SimBrief.
    ///
    /// The original ends the flight of the pilot, writes it into the logbook
    /// of the account and starts a new flight from the last snapshot of the
    /// simulator, so that the new flight carries the plan of SimBrief. The
    /// closure writes the flight that ended into the logbook and it answers
    /// whether the flight is in the logbook.
    pub(crate) fn restart_from_simbrief<F>(
        &self,
        plan: &SimBriefRestartPlan,
        write_previous_flight: F,
    ) -> SimBriefRestartResult
    where
        F: FnOnce(&TrackedFlight) -> bool,
    {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        guard.restart_from_simbrief(plan, write_previous_flight)
    }

    /// The update of the live track of the flight.
    ///
    /// The original answers the whole track when it does not know the
    /// revision that the frontend holds, and the difference of the points
    /// otherwise.
    pub(crate) fn track_update(
        &self,
        flight_id: Option<&str>,
        base_revision: Option<&str>,
    ) -> Value {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let current = guard.track();
        let previous = match (current.active, flight_id, base_revision) {
            (true, Some(flight_id), Some(base_revision)) if !base_revision.is_empty() => guard
                .live_track_revisions
                .iter()
                .find(|response| {
                    response.flight_id == flight_id && response.revision == base_revision
                })
                .cloned(),
            _ => None,
        };

        let Some(previous) = previous else {
            return json!({
                "mode": "snapshot",
                "active": current.active,
                "flightId": current.flight_id,
                "revision": current.revision,
                "status": current.status,
                "flightPhase": current.flight_phase,
                "totalPoints": current.points.len(),
                "points": current.points,
            });
        };

        if previous.revision == current.revision {
            return json!({
                "mode": "delta",
                "active": current.active,
                "flightId": current.flight_id,
                "revision": current.revision,
                "status": current.status,
                "flightPhase": current.flight_phase,
                "baseRevision": previous.revision,
                "start": current.points.len(),
                "deleteCount": 0,
                "totalPoints": current.points.len(),
                "points": [],
            });
        }

        // The original keeps the points that both tracks share at the front
        // and at the back and sends the points in between.
        let mut prefix = 0;
        while prefix < previous.points.len()
            && prefix < current.points.len()
            && previous.points[prefix] == current.points[prefix]
        {
            prefix += 1;
        }
        let mut suffix = 0;
        while suffix < previous.points.len() - prefix
            && suffix < current.points.len() - prefix
            && previous.points[previous.points.len() - 1 - suffix]
                == current.points[current.points.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let insert_count = current.points.len() - prefix - suffix;
        let points = current.points[prefix..prefix + insert_count].to_vec();
        json!({
            "mode": "delta",
            "active": current.active,
            "flightId": current.flight_id,
            "revision": current.revision,
            "status": current.status,
            "flightPhase": current.flight_phase,
            "baseRevision": previous.revision,
            "start": prefix,
            "deleteCount": previous.points.len() - prefix - suffix,
            "totalPoints": current.points.len(),
            "points": points,
        })
    }
}

impl TrackerState {
    /// Keeps the flight that ended for the presence of the pilot.
    ///
    /// The original keeps the flight that ended, so that the presence of the
    /// pilot still names it while the pilot does not fly.
    fn retain_for_presence(&mut self, flight: &TrackedFlight) {
        self.retained_presence = Some(flight.clone());
        self.presence_change = Some(PresenceChange::Retained(Box::new(flight.clone())));
    }

    /// Forgets the flight that the presence of the pilot kept.
    ///
    /// The original removes the file of the presence when a new flight starts
    /// and when the pilot restarts the flight from a plan of SimBrief.
    fn clear_retained_presence(&mut self) {
        if self.retained_presence.is_none() && self.presence_change.is_none() {
            return;
        }
        self.retained_presence = None;
        self.presence_change = Some(PresenceChange::Cleared);
    }

    /// Asks the client of the presence to publish the state of the pilot.
    ///
    /// The original releases the semaphore of the presence, so that the
    /// service of the presence learns the change without waiting for the next
    /// minute.
    fn notify_presence(&self) {
        if let Some(signal) = self.presence_signal.as_ref() {
            signal.request();
        }
    }

    /// Refreshes the flight that the presence keeps from the entry of the
    /// logbook that the pilot corrected.
    ///
    /// The original compares the notes of the entry with the identifier of
    /// the flight that the presence keeps and it copies the corrections of
    /// the pilot into that flight.
    fn refresh_retained_presence(&mut self, entry: &LogbookEntry) -> bool {
        let Some(retained) = self.retained_presence.clone() else {
            return false;
        };
        let notes = entry.notes.trim();
        if !notes.eq_ignore_ascii_case(&format!("trackedFlightId:{}", retained.id)) {
            return false;
        }
        let mut updated = retained.clone();
        updated.user_flight_no = non_empty(&entry.flight_no);
        updated.user_tail_number = non_empty(&entry.registration);
        updated.out_icao = Some(entry.departure.trim().to_owned());
        updated.in_icao = Some(entry.arrival.trim().to_owned());
        self.retain_for_presence(&updated);
        self.notify_presence();
        true
    }

    /// Follows the snapshot of the simulator.
    fn process(&mut self, snapshot: &Snapshot) {
        self.connected = true;

        // The original keeps the flight when the session of the simulator
        // comes back.
        if let Some(current) = self.current.as_mut() {
            if current.connection_dropped {
                self.previous = None;
                self.pending_touchdown = None;
                self.connection_dropped_at = None;
                current.connection_dropped = false;
                current.connection_dropped_utc = None;
                if current.status.eq_ignore_ascii_case("connection_lost") {
                    current.status = if current.off_utc.is_some() && current.on_utc.is_none() {
                        "airborne".to_owned()
                    } else if current.on_utc.is_some() && current.in_utc.is_none() {
                        "landed".to_owned()
                    } else if current.in_utc.is_some() {
                        "parked".to_owned()
                    } else {
                        "tracking".to_owned()
                    };
                }
            }
        }

        if self.current.is_none() {
            self.start_new_flight(snapshot);
        } else if self.has_aircraft_changed(snapshot) {
            self.break_current_flight(snapshot, "AIRCRAFT_CHANGE");
            self.start_new_flight(snapshot);
        } else {
            if self.should_rebase_preflight_position(snapshot) {
                self.rebase_preflight_position(snapshot);
                self.previous = Some(snapshot.clone());
                return;
            }
            if self.should_start_new_flight_because_teleport(snapshot) {
                self.break_current_flight(snapshot, "TELEPORT");
                self.start_new_flight(snapshot);
            }
        }

        if let Some(current) = self.current.as_mut() {
            let running = snapshot
                .engines_running
                .iter()
                .filter(|running| **running)
                .count() as i64;
            if running > current.max_engines_run {
                current.max_engines_run = running;
            }
        }

        self.update_flight_lifecycle(snapshot);
        self.update_flight_phase(snapshot);
        self.maybe_add_sample(snapshot);
        self.previous = Some(snapshot.clone());
    }

    /// Starts the flight of the snapshot.
    fn start_new_flight(&mut self, snapshot: &Snapshot) {
        self.pending_touchdown = None;
        self.previous = Some(snapshot.clone());
        self.below_out_speed_since = None;
        self.below_in_speed_since = None;
        self.off_candidate_since = None;
        self.on_candidate_since = None;
        self.stationary_since = None;
        let started_airborne = snapshot.is_plausible_airborne();
        let title = if snapshot.title.trim().is_empty() {
            "unknown-aircraft".to_owned()
        } else {
            snapshot.title.clone()
        };
        let id = format!("{}_{}", compact_utc(snapshot.utc), sanitize_id_part(&title));
        let mut flight = TrackedFlight {
            id,
            aircraft_title: Some(snapshot.title.clone()),
            development_taxi_in: false,
            started_utc: format_utc(snapshot.utc),
            completed_utc: None,
            out_utc: None,
            off_utc: None,
            on_utc: None,
            in_utc: None,
            out_lat_lon: None,
            in_lat_lon: None,
            out_icao: None,
            in_icao: None,
            expected_dep: None,
            expected_arr: None,
            expected_cs: None,
            expected_fo: None,
            expected_tail_number: None,
            user_flight_no: None,
            user_tail_number: None,
            sim_brief_fetched: false,
            started_airborne,
            navlog: None,
            origin_lat_long: None,
            destination_lat_long: None,
            max_engines_run: 0,
            landing_events: Vec::new(),
            landings: 0,
            status: if started_airborne {
                "airborne".to_owned()
            } else {
                "tracking".to_owned()
            },
            flight_phase: if started_airborne {
                airborne_phase(snapshot.vs_fpm).to_owned()
            } else {
                "parked".to_owned()
            },
            teleport_detected: false,
            break_reason: None,
            samples: Vec::new(),
            connection_dropped: false,
            connection_dropped_utc: None,
            gsx_stand_route_manual_offer_claimed: false,
        };
        if started_airborne {
            let airborne_start = format_utc(snapshot.utc);
            flight.out_utc = Some(airborne_start.clone());
            flight.off_utc = Some(airborne_start);
            flight.out_lat_lon = None;
            flight.out_icao = None;
            flight.status = "airborne".to_owned();
            self.off_candidate_since = None;
            // The original forgets the flight that the presence kept when the
            // pilot starts a flight that is already in the air.
            self.clear_retained_presence();
            self.notify_presence();
        }
        self.last_sample_written = None;
        // The original writes every flight of the pilot into the logbook of
        // the account, so the new flight waits for its own entry.
        self.flight_written = false;
        self.current = Some(flight);
        self.add_sample(snapshot);
    }

    /// Restarts the tracked flight from a plan of SimBrief.
    ///
    /// The original ends the flight of the pilot, writes it into the logbook
    /// of the account and starts a new flight from the last snapshot of the
    /// simulator, so that the new flight carries the plan of SimBrief. The
    /// closure writes the flight that ended into the logbook and it answers
    /// whether the flight is in the logbook.
    fn restart_from_simbrief<F>(
        &mut self,
        plan: &SimBriefRestartPlan,
        write_previous_flight: F,
    ) -> SimBriefRestartResult
    where
        F: FnOnce(&TrackedFlight) -> bool,
    {
        let mut result = SimBriefRestartResult::default();
        let Some(current) = self.current.as_ref() else {
            result.error = Some("no_current_flight");
            return result;
        };
        result.previous_flight_id = current.id.clone();

        let Some(previous) = self.previous.clone() else {
            result.error = Some("sim_snapshot_unavailable");
            return result;
        };
        let now = SystemTime::now();
        if seconds_between(previous.utc, now).abs() > 15.0 {
            result.error = Some("sim_snapshot_stale");
            return result;
        }
        if !is_route_code(&plan.departure) || !is_route_code(&plan.arrival) {
            result.error = Some("simbrief_route_invalid");
            return result;
        }

        // The original ends the flight of the pilot and writes it into the
        // logbook of the account. It keeps the flight when the logbook does
        // not accept it.
        if self.has_real_flight_started() {
            if let Some(current) = self.current.as_mut() {
                current.teleport_detected = false;
                current.break_reason = Some("SIMBRIEF_REIMPORT".to_owned());
                current.status = "completed".to_owned();
                current.completed_utc = Some(format_utc(now));
            }
            let Some(ended) = self.current.clone() else {
                result.error = Some("previous_flight_finalisation_failed");
                return result;
            };
            if !write_previous_flight(&ended) {
                result.error = Some("previous_flight_finalisation_failed");
                return result;
            }
            result.previous_flight_logged = true;
            self.flight_written = true;
        } else {
            // The original drops the flight of the preflight.
            self.current = None;
        }

        // The original forgets the flight that the presence kept when the
        // pilot restarts the flight from a plan of SimBrief.
        self.clear_retained_presence();
        self.notify_presence();

        // The original starts the new flight from the last snapshot of the
        // simulator and moves the moment of the snapshot to the moment of the
        // restart.
        let mut snapshot = previous.clone();
        snapshot.utc = now;
        self.start_new_flight(&snapshot);

        let Some(current) = self.current.as_mut() else {
            result.error = Some("new_flight_start_failed");
            return result;
        };
        current.expected_dep = Some(plan.departure.clone());
        current.expected_arr = Some(plan.arrival.clone());
        current.expected_cs = Some(plan.callsign.clone()).filter(|value| !value.is_empty());
        current.expected_fo = Some(plan.first_officer.clone()).filter(|value| !value.is_empty());
        current.expected_tail_number =
            Some(plan.registration.clone()).filter(|value| !value.is_empty());
        current.user_flight_no = Some(plan.callsign.clone()).filter(|value| !value.is_empty());
        current.user_tail_number =
            Some(plan.registration.clone()).filter(|value| !value.is_empty());
        current.out_icao = Some(plan.departure.clone());
        current.in_icao = Some(plan.arrival.clone());
        current.navlog = plan.navlog.clone();
        current.origin_lat_long = plan
            .origin_lat_long
            .map(|position| vec![position[0], position[1]]);
        current.destination_lat_long = plan
            .destination_lat_long
            .map(|position| vec![position[0], position[1]]);
        current.sim_brief_fetched = true;
        result.new_flight_id = current.id.clone();
        result
    }

    /// Ends the flight of the pilot.
    ///
    /// The original keeps the flight when it did not really start and breaks
    /// it otherwise.
    fn break_current_flight(&mut self, snapshot: &Snapshot, reason: &str) {
        if !self.has_real_flight_started() {
            // The original drops the flight of the preflight.
            self.current = None;
            return;
        }
        if let Some(current) = self.current.as_mut() {
            current.teleport_detected = true;
            current.break_reason = Some(reason.to_owned());
            current.status = "completed".to_owned();
            current.completed_utc = Some(format_utc(snapshot.utc));
        }
    }

    /// Updates the lifecycle of the flight.
    fn update_flight_lifecycle(&mut self, snapshot: &Snapshot) {
        self.update_out_time(snapshot);
        self.update_off_time(snapshot);
        self.observe_touchdown(snapshot);
        self.update_on_time(snapshot);
        self.update_in_time(snapshot);
        self.update_completion(snapshot);
    }

    /// Records the push-back of the flight.
    ///
    /// The original records the push-back when the aircraft drives on the
    /// ground for five seconds.
    fn update_out_time(&mut self, snapshot: &Snapshot) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.out_utc.is_none() && snapshot.on_ground {
            if snapshot.ground_speed_kt > 2.0 {
                let since = *self.below_out_speed_since.get_or_insert(snapshot.utc);
                if seconds_between(since, snapshot.utc) >= 5.0 {
                    current.out_utc = Some(format_utc(snapshot.utc));
                    current.out_lat_lon = Some(vec![snapshot.latitude, snapshot.longitude]);
                    current.out_icao = None;
                    // The original names the airport of the push-back again.
                    self.icaos_pending = true;
                    // The original forgets the flight that the presence kept
                    // when the pilot starts the push-back of a flight.
                    self.clear_retained_presence();
                    self.notify_presence();
                }
            } else {
                self.below_out_speed_since = None;
            }
        }
        self.current = Some(current);
    }

    /// Records the take-off of the flight.
    ///
    /// The original records the take-off when the aircraft flies for two
    /// seconds.
    fn update_off_time(&mut self, snapshot: &Snapshot) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.off_utc.is_none() {
            if snapshot.is_plausible_airborne() {
                let since = *self.off_candidate_since.get_or_insert(snapshot.utc);
                if seconds_between(since, snapshot.utc) >= 2.0 {
                    if current.out_utc.is_none() {
                        current.started_airborne = true;
                        let airborne_start = format_utc(since);
                        current.out_utc = Some(airborne_start.clone());
                        current.off_utc = Some(airborne_start);
                        current.out_lat_lon = None;
                        current.out_icao = None;
                    } else {
                        current.off_utc = Some(format_utc(since));
                    }
                    current.status = "airborne".to_owned();
                    self.off_candidate_since = None;
                }
            } else {
                self.off_candidate_since = None;
            }
        }
        self.current = Some(current);
    }

    /// Records the landing of the flight.
    ///
    /// The original records the landing when the aircraft stays on the
    /// ground for three seconds.
    fn update_on_time(&mut self, snapshot: &Snapshot) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.off_utc.is_some() && current.on_utc.is_none() {
            if snapshot.on_ground {
                let since = *self.on_candidate_since.get_or_insert(snapshot.utc);
                if seconds_between(since, snapshot.utc) >= 3.0 {
                    current.on_utc = Some(format_utc(since));
                    current.status = "landed".to_owned();
                    self.on_candidate_since = None;
                }
            } else {
                self.on_candidate_since = None;
            }
        }
        self.current = Some(current);
    }

    /// Records the arrival of the flight.
    ///
    /// The original records the arrival when the aircraft stands still for
    /// twenty seconds and forgets it when the aircraft moves again.
    fn update_in_time(&mut self, snapshot: &Snapshot) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.on_utc.is_some() && current.in_utc.is_none() && snapshot.on_ground {
            if snapshot.ground_speed_kt < 1.0 {
                let since = *self.below_in_speed_since.get_or_insert(snapshot.utc);
                if seconds_between(since, snapshot.utc) >= 20.0 {
                    current.in_utc = Some(format_utc(snapshot.utc));
                    current.in_lat_lon = Some(vec![snapshot.latitude, snapshot.longitude]);
                    current.in_icao = None;
                    // The original names the airport of the arrival again.
                    self.icaos_pending = true;
                    current.status = "parked".to_owned();
                }
            } else {
                self.below_in_speed_since = None;
            }
        }

        if current.in_utc.is_some()
            && current.completed_utc.is_none()
            && (!snapshot.on_ground || snapshot.ground_speed_kt >= 1.0)
        {
            current.in_utc = None;
            current.in_lat_lon = None;
            current.in_icao = None;
            // The original names the airport of the arrival again.
            self.icaos_pending = true;
            current.status = "landed".to_owned();
            self.below_in_speed_since = None;
            self.stationary_since = None;
        }
        self.current = Some(current);
    }

    /// Names the airports of the flight of the pilot.
    ///
    /// The original looks for the airport that is closest to the position of
    /// the push-back and of the arrival, so that the flight names its
    /// airports even when the pilot did not fetch a plan of SimBrief.
    fn update_cached_icaos(&mut self, airports: &[AirportLookupItem]) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.out_icao = resolve_icao(
            airports,
            current.out_lat_lon.as_deref(),
            current.out_icao.as_deref(),
        );
        current.in_icao = resolve_icao(
            airports,
            current.in_lat_lon.as_deref(),
            current.in_icao.as_deref(),
        );
        self.icaos_pending = false;
    }

    /// Ends the flight of the pilot.
    ///
    /// The original ends the flight when the aircraft stands still with the
    /// engines off.
    fn update_completion(&mut self, snapshot: &Snapshot) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.in_utc.is_some() && current.completed_utc.is_none() {
            let all_engines_off = !snapshot.engines_running.iter().any(|running| *running);
            if snapshot.ground_speed_kt < 1.0 && snapshot.on_ground && all_engines_off {
                let since = *self.stationary_since.get_or_insert(snapshot.utc);
                if seconds_between(since, snapshot.utc) >= 1.0 {
                    current.completed_utc = Some(format_utc(snapshot.utc));
                    current.status = "completed".to_owned();
                }
            } else {
                self.stationary_since = None;
            }
        }
        self.current = Some(current);
    }

    /// Updates the phase of the flight.
    fn update_flight_phase(&mut self, snapshot: &Snapshot) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        if current.out_utc.is_none() {
            current.flight_phase = "parked".to_owned();
            return;
        }
        if !snapshot.on_ground {
            current.flight_phase = airborne_phase(snapshot.vs_fpm).to_owned();
            return;
        }
        if current.off_utc.is_none() {
            current.flight_phase = "taxiing_out".to_owned();
            return;
        }
        let any_engine_running = snapshot.engines_running.iter().any(|running| *running);
        let stopped = snapshot.ground_speed_kt < 1.0;
        current.flight_phase = if stopped && !any_engine_running {
            "parked".to_owned()
        } else {
            "taxiing_in".to_owned()
        };
    }

    /// Records the landing of the aircraft.
    fn observe_touchdown(&mut self, snapshot: &Snapshot) {
        let Some(previous) = self.previous.clone() else {
            return;
        };

        if let Some(pending) = self.pending_touchdown.clone() {
            let within = snapshot.utc <= pending.contact.utc + Duration::from_secs(3);
            if within && (snapshot.on_ground || !pending.contact.on_ground) {
                self.apply_touchdown_telemetry(&pending, snapshot);
                return;
            }
            self.pending_touchdown = None;
        }

        if !previous.on_ground && previous.ground_speed_kt > 30.0 {
            let sim_touchdown = has_new_touchdown_position(snapshot, &previous, snapshot);
            if sim_touchdown || snapshot.on_ground {
                let landing = LandingEvent {
                    utc: format_utc(previous.utc),
                    rate_fpm: round_away(previous.landing_rate_fpm, 0),
                    detection_method: Some(if sim_touchdown {
                        "sim_touchdown_position".to_owned()
                    } else {
                        "air_to_ground".to_owned()
                    }),
                    rate_method: Some("last_airborne_vertical_speed".to_owned()),
                    track_true_deg: snapshot.track_true_deg.or(previous.track_true_deg),
                    wind_direction_deg_true: snapshot
                        .wind_direction_deg_true
                        .or(previous.wind_direction_deg_true),
                    wind_speed_kt: snapshot.wind_speed_kt.or(previous.wind_speed_kt),
                    visibility_m: previous.visibility_m,
                    lat_lon: vec![previous.latitude, previous.longitude],
                    ..LandingEvent::default()
                };
                let index = match self.current.as_mut() {
                    Some(current) => {
                        current.add_landing(landing);
                        current.landing_events.len() - 1
                    }
                    None => return,
                };
                let pending = PendingTouchdown {
                    landing: index,
                    before_contact: previous,
                    contact: snapshot.clone(),
                    position_sample: None,
                };
                self.pending_touchdown = Some(pending.clone());
                self.apply_touchdown_telemetry(&pending, snapshot);
            }
        }
    }

    /// Corrects the landing of the aircraft with the data of the simulator.
    fn apply_touchdown_telemetry(&mut self, pending: &PendingTouchdown, snapshot: &Snapshot) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        let Some(landing) = current.landing_events.get_mut(pending.landing) else {
            return;
        };

        if pending.position_sample.is_none()
            && has_new_touchdown_position(snapshot, &pending.before_contact, &pending.contact)
        {
            let position = Snapshot {
                touchdown_latitude: snapshot.touchdown_latitude,
                touchdown_longitude: snapshot.touchdown_longitude,
                ..snapshot.clone()
            };
            landing.lat_lon = vec![
                position.touchdown_latitude.unwrap_or_default(),
                position.touchdown_longitude.unwrap_or_default(),
            ];
            if let Some(pending) = self.pending_touchdown.as_mut() {
                pending.position_sample = Some(position);
            }
        }

        let Some(position) = self
            .pending_touchdown
            .as_ref()
            .and_then(|pending| pending.position_sample.clone())
        else {
            return;
        };

        if !same_touchdown_position(snapshot, &position) {
            self.pending_touchdown = None;
            return;
        }

        let Some(landing) = self
            .current
            .as_mut()
            .and_then(|current| current.landing_events.get_mut(pending.landing))
        else {
            return;
        };
        if landing.rate_method.as_deref() != Some("last_airborne_vertical_speed") {
            return;
        }
        let Some(baseline) = pending.before_contact.touchdown_normal_velocity_fps else {
            return;
        };
        let Some(velocity) = snapshot.touchdown_normal_velocity_fps else {
            return;
        };
        if velocity.abs() > 0.0 && (velocity - baseline).abs() > 1e-6 {
            landing.rate_fpm = round_away((0.0 - velocity.abs()) * 60.0, 0);
            landing.rate_method = Some("sim_touchdown_normal_velocity".to_owned());
        }
    }

    /// Records the landing of the aircraft when the session was lost.
    fn break_because_disconnected(&mut self, utc: SystemTime) {
        // The original ignores the loss of the session in the first ten
        // seconds of the connector.
        if self
            .initialized_at
            .is_some_and(|initialized| seconds_between(initialized, utc) < 10.0)
        {
            return;
        }
        let started = self.has_real_flight_started();
        let Some(mut current) = self.current.take() else {
            return;
        };
        if current.connection_dropped {
            // The original ends the flight when the session of the simulator
            // stays lost for a minute.
            if self
                .connection_dropped_at
                .is_some_and(|dropped| seconds_between(dropped, utc) >= 60.0)
            {
                current.teleport_detected = true;
                current.break_reason = Some("SIM_CONNECTION_LOST".to_owned());
                current.status = "completed".to_owned();
                current.completed_utc = Some(format_utc(utc));
            }
            self.current = Some(current);
            return;
        }
        current.connection_dropped = true;
        current.connection_dropped_utc = Some(format_utc(utc));
        self.connection_dropped_at = Some(utc);
        if started {
            current.status = "connection_lost".to_owned();
        }
        self.current = Some(current);
    }

    /// Whether the connector regards the flight as actively tracked.
    fn is_actively_tracking(&self) -> bool {
        let (Some(current), Some(previous)) = (self.current.as_ref(), self.previous.as_ref())
        else {
            return false;
        };
        self.connected
            && !current.connection_dropped
            && seconds_between(previous.utc, SystemTime::now()).abs()
                <= ACTIVE_TRACKING_WINDOW.as_secs_f64()
    }

    /// Whether the flight of the pilot really started.
    fn has_real_flight_started(&self) -> bool {
        let Some(current) = self.current.as_ref() else {
            return false;
        };
        if current.out_utc.is_some() && current.off_utc.is_some() {
            return true;
        }
        if current.off_utc.is_some() && current.started_airborne {
            return true;
        }
        current.off_utc.is_some()
            && current.out_utc.is_none()
            && current
                .samples
                .first()
                .is_some_and(|sample| !sample.on_ground)
    }

    /// Whether the simulator loaded another aircraft.
    fn has_aircraft_changed(&self, snapshot: &Snapshot) -> bool {
        let Some(current) = self.current.as_ref() else {
            return false;
        };
        let current_title = current.aircraft_title.as_deref().unwrap_or("").trim();
        let new_title = snapshot.title.trim();
        if current_title.is_empty() || new_title.is_empty() {
            return false;
        }
        !current_title.eq_ignore_ascii_case(new_title)
    }

    /// Whether the aircraft jumped.
    fn should_start_new_flight_because_teleport(&self, snapshot: &Snapshot) -> bool {
        let (Some(current), Some(previous)) = (self.current.as_ref(), self.previous.as_ref())
        else {
            return false;
        };
        let distance_nm = great_circle_distance_nm(
            previous.latitude,
            previous.longitude,
            snapshot.latitude,
            snapshot.longitude,
        );
        let seconds = seconds_between(previous.utc, snapshot.utc).max(1.0);
        let implied_speed_kt = distance_nm / (seconds / 3600.0);
        let multiplier = if snapshot.simulation_rate.is_finite() && snapshot.simulation_rate > 0.0 {
            snapshot.simulation_rate.max(1.0)
        } else {
            1.0
        };
        let on_ground_jump =
            previous.on_ground && snapshot.on_ground && distance_nm >= GROUND_TELEPORT_DISTANCE_NM;
        let impossible_jump = implied_speed_kt >= IMPOSSIBLE_SPEED_KT * multiplier;
        let _ = current;
        on_ground_jump || impossible_jump
    }

    /// Whether the original rebases the position of the flight.
    fn should_rebase_preflight_position(&self, snapshot: &Snapshot) -> bool {
        let (Some(current), Some(previous)) = (self.current.as_ref(), self.previous.as_ref())
        else {
            return false;
        };
        if current.off_utc.is_some() {
            return false;
        }
        if !previous.on_ground || !snapshot.on_ground {
            return false;
        }
        if snapshot.engines_running.is_empty() || previous.engines_running.is_empty() {
            return false;
        }
        if snapshot.engines_running.iter().any(|running| *running)
            || previous.engines_running.iter().any(|running| *running)
        {
            return false;
        }
        great_circle_distance_metres(
            previous.latitude,
            previous.longitude,
            snapshot.latitude,
            snapshot.longitude,
        ) > PREFLIGHT_REBASE_DISTANCE_M
    }

    /// Rebases the position of the flight.
    ///
    /// The original forgets the push-back and the samples of the flight when
    /// the aircraft was towed before the take-off.
    fn rebase_preflight_position(&mut self, snapshot: &Snapshot) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.out_utc = None;
        current.out_lat_lon = None;
        current.out_icao = None;
        current.status = "tracking".to_owned();
        current.flight_phase = "parked".to_owned();
        current.started_airborne = false;
        current.samples.clear();
        self.below_out_speed_since = None;
        self.below_in_speed_since = None;
        self.off_candidate_since = None;
        self.on_candidate_since = None;
        self.stationary_since = None;
        self.add_sample(snapshot);
    }

    /// Records a sample of the route of the flight.
    fn maybe_add_sample(&mut self, snapshot: &Snapshot) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        if let Some(last) = self.last_sample_written {
            if seconds_between(last, snapshot.utc) < 1.0 {
                return;
            }
        }
        let Some(last_sample) = current.samples.last() else {
            self.add_sample(snapshot);
            return;
        };
        let altitude = if snapshot.on_ground {
            0.0
        } else {
            snapshot.altitude_ft
        };
        let horizontal_distance = great_circle_distance_metres(
            last_sample.lat,
            last_sample.lon,
            snapshot.latitude,
            snapshot.longitude,
        );
        let altitude_delta = (altitude - last_sample.alt_ft).abs();
        if last_sample.on_ground != snapshot.on_ground
            || horizontal_distance >= 2.0
            || altitude_delta >= 10.0
        {
            self.add_sample(snapshot);
        }
    }

    /// Adds a sample of the route of the flight.
    fn add_sample(&mut self, snapshot: &Snapshot) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        current.samples.push(FlightSample {
            utc: format_utc(snapshot.utc),
            lat: snapshot.latitude,
            lon: snapshot.longitude,
            alt_ft: if snapshot.on_ground {
                0.0
            } else {
                snapshot.altitude_ft
            },
            ground_speed_kt: snapshot.ground_speed_kt,
            on_ground: snapshot.on_ground,
            vs_fpm: snapshot.vs_fpm,
        });
        self.last_sample_written = Some(snapshot.utc);
    }

    /// The live track of the flight.
    fn track(&mut self) -> TrackResponse {
        let Some(current) = self.current.as_ref() else {
            self.live_track_revisions.clear();
            self.live_track_cache = None;
            self.live_track_revision = String::new();
            return TrackResponse::default();
        };

        let flight_id = current.id.clone();
        let status = current.status.clone();
        let flight_phase = current.flight_phase.clone();
        let samples = current.samples.clone();
        let revision = track_revision(&flight_id, &samples, &flight_phase, &status);

        // The original keeps the answer of the track while the revision does
        // not change and for three seconds after the flight changed.
        if let Some(cached) = self.live_track_cache.as_ref() {
            let unchanged = self.live_track_revision == revision;
            let recent = cached.flight_id == flight_id
                && cached.status == status
                && cached.flight_phase == flight_phase
                && self
                    .live_track_built_at
                    .is_some_and(|built| built.elapsed() < TRACK_CACHE_WINDOW);
            if unchanged || recent {
                return cached.clone();
            }
        }

        let points = prepare_route_for_output(&samples, Some(MAX_TRACK_POINTS), true)
            .into_iter()
            .map(|sample| {
                json!([
                    sample.lat,
                    sample.lon,
                    sample.alt_ft,
                    sample.on_ground,
                    sample.utc
                ])
            })
            .collect::<Vec<_>>();

        let response = TrackResponse {
            active: true,
            flight_id,
            revision,
            status,
            flight_phase,
            points,
        };
        self.live_track_cache = Some(response.clone());
        self.live_track_revision = response.revision.clone();
        if let Some(last) = self.live_track_revisions.last() {
            if last.flight_id != response.flight_id {
                self.live_track_revisions.clear();
            }
        }
        self.live_track_revisions.push(response.clone());
        if self.live_track_revisions.len() > TRACK_REVISION_HISTORY {
            self.live_track_revisions.remove(0);
        }
        self.live_track_built_at = Some(Instant::now());
        response
    }
}

/// Whether a value is the identifier of an airport.
///
/// The original accepts four characters of the letters and the digits.
fn is_route_code(value: &str) -> bool {
    value.len() == 4
        && value
            .chars()
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
}

/// The phase of a flight that is in the air.
///
/// The original names the phase after the vertical speed of the aircraft.
fn airborne_phase(vs_fpm: f64) -> &'static str {
    if vs_fpm > 500.0 {
        "climbing"
    } else if vs_fpm < -500.0 {
        "descending"
    } else {
        "cruising"
    }
}

/// The revision of the live track of the flight.
///
/// The original joins the identifier of the flight, the number of the
/// samples, the first and the last moment, the position of the last sample
/// and the phase and the status of the flight with a vertical bar.
fn track_revision(
    flight_id: &str,
    samples: &[FlightSample],
    flight_phase: &str,
    status: &str,
) -> String {
    let first = samples
        .first()
        .map(|sample| sample.utc.as_str())
        .unwrap_or("");
    let last = samples.last();
    [
        flight_id.to_owned(),
        samples.len().to_string(),
        first.to_owned(),
        last.map(|sample| sample.utc.clone()).unwrap_or_default(),
        last.map(|sample| sample.lat.to_string())
            .unwrap_or_default(),
        last.map(|sample| sample.lon.to_string())
            .unwrap_or_default(),
        last.map(|sample| sample.alt_ft.to_string())
            .unwrap_or_default(),
        last.map(|sample| if sample.on_ground { "1" } else { "0" })
            .unwrap_or("")
            .to_owned(),
        flight_phase.to_owned(),
        status.to_owned(),
    ]
    .join("|")
}

/// The value of a text of the logbook, when it carries one.
fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

/// Names the airport that is closest to a position.
///
/// The original looks for the airport that is closest to the position of the
/// push-back and of the arrival, within five nautical miles, and it keeps the
/// airport that it knows when the lookup finds none.
fn resolve_icao(
    airports: &[AirportLookupItem],
    lat_lon: Option<&[f64]>,
    current: Option<&str>,
) -> Option<String> {
    let Some(position) = lat_lon else {
        return current.map(str::to_owned);
    };
    if position.len() < 2 {
        return current.map(str::to_owned);
    }
    let ident =
        crate::airports::find_nearest_airport_ident(airports, position[0], position[1], 5.0);
    if ident.is_empty() {
        current.map(str::to_owned)
    } else {
        Some(ident)
    }
}

/// The name of a part of the identifier of a flight.
///
/// The original keeps the letters and the digits of the title of the
/// aircraft and replaces every other character with a hyphen.
fn sanitize_id_part(value: &str) -> String {
    if value.trim().is_empty() {
        return "item".to_owned();
    }
    let mut result = String::new();
    for character in value.to_lowercase().chars() {
        if character.is_alphanumeric() {
            result.push(character);
        } else if matches!(character, ' ' | '-' | '_' | '.') {
            result.push('-');
        }
    }
    let result = result.trim_matches('-').to_owned();
    if result.trim().is_empty() {
        "item".to_owned()
    } else {
        result
    }
}

/// The moment of the flight in the notation of the identifier.
fn compact_utc(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = crate::utc::civil_from_seconds(
        time.duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64,
    );
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
}

/// The moment of the flight in the notation of the original.
fn format_utc(time: SystemTime) -> String {
    crate::utc::format_utc(Some(time)).unwrap_or_default()
}

/// The number of seconds between two moments.
fn seconds_between(from: SystemTime, to: SystemTime) -> f64 {
    match to.duration_since(from) {
        Ok(duration) => duration.as_secs_f64(),
        Err(error) => -error.duration().as_secs_f64(),
    }
}

/// Rounds a value the way .NET rounds with `MidpointRounding.AwayFromZero`.
pub(crate) fn round_away(value: f64, digits: u32) -> f64 {
    let factor = 10_f64.powi(digits as i32);
    (value * factor).round() / factor
}

/// The distance between two positions in nautical miles.
fn great_circle_distance_nm(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let delta_lat = (lat2 - lat1).to_radians();
    let delta_lon = (lon2 - lon1).to_radians();
    let a = (delta_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (delta_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    3440.065 * c
}

/// The distance between two positions in metres.
fn great_circle_distance_metres(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let delta_lat = (lat2 - lat1).to_radians();
    let delta_lon = (lon2 - lon1).to_radians();
    let a = (delta_lat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (delta_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    6_371_000.0 * c
}

/// Whether the simulator reported a new position of the touchdown.
fn has_new_touchdown_position(sample: &Snapshot, before: &Snapshot, contact: &Snapshot) -> bool {
    let (Some(latitude), Some(longitude)) = (sample.touchdown_latitude, sample.touchdown_longitude)
    else {
        return false;
    };
    if !is_valid_touchdown_coord(latitude, longitude) {
        return false;
    }
    let (Some(_), Some(_)) = (before.touchdown_latitude, before.touchdown_longitude) else {
        return false;
    };
    if same_touchdown_position(sample, before) {
        return false;
    }
    if great_circle_distance_nm(latitude, longitude, contact.latitude, contact.longitude)
        <= 75.0 / 926.0
    {
        return true;
    }
    great_circle_distance_nm(latitude, longitude, before.latitude, before.longitude) <= 75.0 / 926.0
}

/// Whether a position of the touchdown lies in the world.
fn is_valid_touchdown_coord(latitude: f64, longitude: f64) -> bool {
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return false;
    }
    if latitude.abs() < 1e-6 {
        return longitude.abs() >= 1e-6;
    }
    true
}

/// Whether two snapshots carry the same position of the touchdown.
fn same_touchdown_position(first: &Snapshot, second: &Snapshot) -> bool {
    let (Some(first_latitude), Some(second_latitude)) =
        (first.touchdown_latitude, second.touchdown_latitude)
    else {
        return false;
    };
    if (first_latitude - second_latitude).abs() >= 1e-6 {
        return false;
    }
    match (first.touchdown_longitude, second.touchdown_longitude) {
        (Some(first), Some(second)) => (first - second).abs() < 1e-6,
        _ => false,
    }
}

/// The route of the flight in the points that the live track answers.
///
/// The original simplifies the route of the flight, keeps the ground
/// transitions and rounds the positions to five decimals.
pub(crate) fn prepare_route_for_output(
    samples: &[FlightSample],
    maximum_points: Option<usize>,
    preserve_ground_transitions: bool,
) -> Vec<FlightSample> {
    let mut tolerance_multiplier = 1.0;
    let mut simplified =
        simplify_flight_samples(samples, tolerance_multiplier, preserve_ground_transitions);
    while let Some(maximum) = maximum_points {
        if simplified.len() <= maximum || tolerance_multiplier >= 1024.0 {
            break;
        }
        tolerance_multiplier *= 1.6;
        simplified =
            simplify_flight_samples(samples, tolerance_multiplier, preserve_ground_transitions);
    }

    let mut route: Vec<FlightSample> = Vec::new();
    let mut previous: Option<FlightSample> = None;
    for sample in simplified {
        let rounded_lat = round_away(sample.lat, 5);
        let rounded_lon = round_away(sample.lon, 5);
        let keep = match previous.as_ref() {
            None => true,
            Some(previous) => {
                round_away(previous.lat, 5) != rounded_lat
                    || round_away(previous.lon, 5) != rounded_lon
                    || (preserve_ground_transitions && previous.on_ground != sample.on_ground)
            }
        };
        if keep {
            let rounded = FlightSample {
                utc: sample.utc,
                lat: rounded_lat,
                lon: rounded_lon,
                alt_ft: round_away(sample.alt_ft, 0),
                ground_speed_kt: sample.ground_speed_kt,
                on_ground: sample.on_ground,
                vs_fpm: sample.vs_fpm,
            };
            previous = Some(rounded.clone());
            route.push(rounded);
        }
    }
    route
}

/// Simplifies the route of the flight.
///
/// The original removes the points that repeat and simplifies every part of
/// the route that the aircraft flew on the ground or in the air.
fn simplify_flight_samples(
    samples: &[FlightSample],
    tolerance_multiplier: f64,
    preserve_ground_transitions: bool,
) -> Vec<FlightSample> {
    let cleaned = remove_consecutive_duplicate_route_points(samples, preserve_ground_transitions);
    if cleaned.len() <= 2 {
        return cleaned;
    }

    let mut result: Vec<FlightSample> = Vec::new();
    let mut segment_start = 0;
    for index in 1..=cleaned.len() {
        if index != cleaned.len() && cleaned[index].on_ground == cleaned[segment_start].on_ground {
            continue;
        }
        let range = &cleaned[segment_start..index];
        let tolerance_nm = if range[0].on_ground {
            0.0025 * tolerance_multiplier
        } else {
            0.005 * tolerance_multiplier
        };
        let mut simplified =
            simplify_single_segment(range, tolerance_nm, 25.0 * tolerance_multiplier);
        if let (Some(last), Some(first)) = (result.last(), simplified.first()) {
            if round_away(last.lat, 5) == round_away(first.lat, 5)
                && round_away(last.lon, 5) == round_away(first.lon, 5)
                && round_away(last.alt_ft, 0) == round_away(first.alt_ft, 0)
                && (!preserve_ground_transitions || last.on_ground == first.on_ground)
            {
                simplified.remove(0);
            }
        }
        result.extend(simplified);
        segment_start = index;
    }
    result
}

/// Removes the points of the route that repeat.
fn remove_consecutive_duplicate_route_points(
    samples: &[FlightSample],
    preserve_ground_transitions: bool,
) -> Vec<FlightSample> {
    let mut result: Vec<FlightSample> = Vec::new();
    for sample in samples {
        let rounded_lat = round_away(sample.lat, 5);
        let rounded_lon = round_away(sample.lon, 5);
        let rounded_alt = round_away(sample.alt_ft, 0);
        match result.last() {
            None => result.push(FlightSample {
                utc: sample.utc.clone(),
                lat: rounded_lat,
                lon: rounded_lon,
                alt_ft: rounded_alt,
                ground_speed_kt: sample.ground_speed_kt,
                on_ground: sample.on_ground,
                vs_fpm: sample.vs_fpm,
            }),
            Some(previous) => {
                let same_position = round_away(previous.lat, 5) == rounded_lat
                    && round_away(previous.lon, 5) == rounded_lon;
                let same_altitude = round_away(previous.alt_ft, 0) == rounded_alt;
                let same_ground_state = previous.on_ground == sample.on_ground;
                if !same_position
                    || !same_altitude
                    || (preserve_ground_transitions && !same_ground_state)
                {
                    result.push(FlightSample {
                        utc: sample.utc.clone(),
                        lat: rounded_lat,
                        lon: rounded_lon,
                        alt_ft: rounded_alt,
                        ground_speed_kt: sample.ground_speed_kt,
                        on_ground: sample.on_ground,
                        vs_fpm: sample.vs_fpm,
                    });
                }
            }
        }
    }
    result
}

/// Simplifies one part of the route of the flight.
fn simplify_single_segment(
    points: &[FlightSample],
    horizontal_tolerance_nm: f64,
    vertical_tolerance_ft: f64,
) -> Vec<FlightSample> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    douglas_peucker_3d(
        points,
        0,
        points.len() - 1,
        &mut keep,
        horizontal_tolerance_nm,
        vertical_tolerance_ft,
    );
    points
        .iter()
        .zip(keep.iter())
        .filter_map(|(point, keep)| if *keep { Some(point.clone()) } else { None })
        .collect()
}

/// Keeps the points of the route that lie away from the line of the route.
fn douglas_peucker_3d(
    points: &[FlightSample],
    start_index: usize,
    end_index: usize,
    keep: &mut [bool],
    horizontal_tolerance_nm: f64,
    vertical_tolerance_ft: f64,
) {
    if end_index <= start_index + 1 {
        return;
    }
    let mut max_distance = -1.0;
    let mut max_index = None;
    for index in (start_index + 1)..end_index {
        let distance = perpendicular_distance_3d_normalized(
            &points[index],
            &points[start_index],
            &points[end_index],
            horizontal_tolerance_nm,
            vertical_tolerance_ft,
        );
        if distance > max_distance {
            max_distance = distance;
            max_index = Some(index);
        }
    }
    if let Some(max_index) = max_index {
        if max_distance > 1.0 {
            keep[max_index] = true;
            douglas_peucker_3d(
                points,
                start_index,
                max_index,
                keep,
                horizontal_tolerance_nm,
                vertical_tolerance_ft,
            );
            douglas_peucker_3d(
                points,
                max_index,
                end_index,
                keep,
                horizontal_tolerance_nm,
                vertical_tolerance_ft,
            );
        }
    }
}

/// The distance of a point of the route from the line of the route.
fn perpendicular_distance_3d_normalized(
    point: &FlightSample,
    start: &FlightSample,
    end: &FlightSample,
    horizontal_tolerance_nm: f64,
    vertical_tolerance_ft: f64,
) -> f64 {
    let a = to_normalized_local_3d(start, start, horizontal_tolerance_nm, vertical_tolerance_ft);
    let b = to_normalized_local_3d(end, start, horizontal_tolerance_nm, vertical_tolerance_ft);
    let p = to_normalized_local_3d(point, start, horizontal_tolerance_nm, vertical_tolerance_ft);
    let vx = b.0 - a.0;
    let vy = b.1 - a.1;
    let vz = b.2 - a.2;
    let wx = p.0 - a.0;
    let wy = p.1 - a.1;
    let wz = p.2 - a.2;
    let vv = vx * vx + vy * vy + vz * vz;
    if vv <= 1e-12 {
        let dx = p.0 - a.0;
        let dy = p.1 - a.1;
        let dz = p.2 - a.2;
        return (dx * dx + dy * dy + dz * dz).sqrt();
    }
    let t = ((wx * vx + wy * vy + wz * vz) / vv).clamp(0.0, 1.0);
    let projection_x = a.0 + t * vx;
    let projection_y = a.1 + t * vy;
    let projection_z = a.2 + t * vz;
    let dx = p.0 - projection_x;
    let dy = p.1 - projection_y;
    let dz = p.2 - projection_z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// The position of a point of the route in the local space of the route.
fn to_normalized_local_3d(
    sample: &FlightSample,
    origin: &FlightSample,
    horizontal_tolerance_nm: f64,
    vertical_tolerance_ft: f64,
) -> (f64, f64, f64) {
    let mean_lat = ((sample.lat + origin.lat) * 0.5).to_radians();
    let x = (sample.lon - origin.lon) * 60.0 * mean_lat.cos() / horizontal_tolerance_nm;
    let y = (sample.lat - origin.lat) * 60.0 / horizontal_tolerance_nm;
    let z = (sample.alt_ft - origin.alt_ft) / vertical_tolerance_ft;
    (x, y, z)
}

/// The response of `GET /efbx/flights/current`.
///
/// The original answers the flight that it follows and the state of the
/// tracker in the field `activelyTracking`. The query `includeSamples=false`
/// leaves the samples of the route out.
pub(crate) async fn current_flight(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/current");
    }

    let include_samples = !query_is_false(request.uri().query().unwrap_or(""), "includeSamples");
    let value = state.flight_tracker.current_flight(include_samples);
    json_response(value, "application/json; charset=utf-8", "no-store")
}

/// The response of `GET /efbx/flights/current/track`.
///
/// The original answers the track of the flight with the tag of the revision
/// and the difference of the points when the frontend asks for it.
pub(crate) async fn current_flight_track(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/flights/current/track");
    }

    let query = request.uri().query().unwrap_or("");
    if query_is_one(query, "delta") {
        let flight_id = query_value(query, "flightId");
        let base_revision = query_value(query, "baseRevision");
        let value = state
            .flight_tracker
            .track_update(flight_id.as_deref(), base_revision.as_deref());
        return json_response(value, "application/json", "no-store");
    }

    let track = state.flight_tracker.track();
    let etag = format!("\"{}\"", sha256_hex_uppercase(track.revision.as_bytes()));
    let mut response = json_response(
        serde_json::to_value(&track).unwrap_or_else(|_| json!({})),
        "application/json",
        "no-cache, must-revalidate",
    );
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    let if_none_match = request
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok());
    if if_none_match == Some(etag.as_str()) {
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        let body = std::mem::replace(response.body_mut(), Body::empty());
        drop(body);
    }
    response
}

/// Whether a query of the request holds a value that the original reads.
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key.eq_ignore_ascii_case(name) {
            Some(crate::percent_decode(value))
        } else {
            None
        }
    })
}

/// Whether the query of the request holds the value `1` for a name.
fn query_is_one(query: &str, name: &str) -> bool {
    query_value(query, name).is_some_and(|value| value == "1")
}

/// Whether the query of the request holds the value `false` for a name.
fn query_is_false(query: &str, name: &str) -> bool {
    query_value(query, name).is_some_and(|value| value.eq_ignore_ascii_case("false"))
}

/// A JSON response of the original connector.
fn json_response(
    value: Value,
    content_type: &'static str,
    cache_control: &'static str,
) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    response
}

/// The digest of a value in the uppercase hexadecimal notation.
fn sha256_hex_uppercase(value: &[u8]) -> String {
    let digest = Sha256::digest(value);
    digest.iter().map(|byte| format!("{byte:02X}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        airborne_phase, compact_utc, great_circle_distance_nm, prepare_route_for_output,
        sanitize_id_part, FlightSample,
    };
    use std::time::{Duration, UNIX_EPOCH};

    fn sample(lat: f64, lon: f64, alt_ft: f64, on_ground: bool) -> FlightSample {
        FlightSample {
            utc: "2024-05-04T12:00:00.0000000Z".to_owned(),
            lat,
            lon,
            alt_ft,
            ground_speed_kt: 250.0,
            on_ground,
            vs_fpm: 0.0,
        }
    }

    #[test]
    fn names_the_phase_of_the_flight_after_the_vertical_speed() {
        assert_eq!(airborne_phase(600.0), "climbing");
        assert_eq!(airborne_phase(-600.0), "descending");
        assert_eq!(airborne_phase(0.0), "cruising");
    }

    #[test]
    fn cleans_the_title_of_the_aircraft_for_the_identifier() {
        assert_eq!(sanitize_id_part("PMDG 737-800"), "pmdg-737-800");
        assert_eq!(sanitize_id_part("   "), "item");
        assert_eq!(sanitize_id_part("A320 (test)"), "a320-test");
    }

    #[test]
    fn writes_the_moment_of_the_identifier() {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(compact_utc(time), "20231114_221320");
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
    fn removes_the_points_of_the_route_that_repeat() {
        let samples = vec![
            sample(51.47, -0.4543, 0.0, true),
            sample(51.47, -0.4543, 0.0, true),
            sample(51.48, -0.4553, 1000.0, false),
            sample(51.48, -0.4553, 1000.0, false),
        ];
        let route = prepare_route_for_output(&samples, None, true);
        assert_eq!(route.len(), 2);
    }

    #[test]
    fn keeps_the_transitions_of_the_ground_in_the_route() {
        let samples = vec![
            sample(51.47, -0.4543, 0.0, true),
            sample(51.47, -0.4543, 0.0, false),
            sample(51.48, -0.4553, 1000.0, false),
        ];
        let route = prepare_route_for_output(&samples, None, true);
        assert_eq!(route.len(), 3);
    }
}
