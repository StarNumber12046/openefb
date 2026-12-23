//! The presence of the pilot in the social network of efbX.
//!
//! The original connector keeps the flight that ended in
//! `Flights/last_presence_flight_state.json`, so that the presence of the
//! pilot still names the flight that ended while the pilot does not fly. It
//! builds the snapshot of the presence from the flight, from the state of the
//! simulator and from the plan of SimBrief.
//!
//! The sources are the decompiled `FlightTracker.cs` and `Program.cs` of the
//! connector under `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `FlightTracker.cs:277` — the path of the file and of its backup.
//! - `FlightTracker.cs:347` — `GetFlightStateForPresence`, the flight that
//!   the presence publishes.
//! - `FlightTracker.cs:4620` — `RetainCompletedFlightForPresence`, the write
//!   of the file.
//! - `FlightTracker.cs:4635` — `TryRestoreRetainedPresenceFlight`, the read of
//!   the file.
//! - `FlightTracker.cs:4654` — `ClearRetainedPresenceFlightCore`, the removal
//!   of the file.
//! - `Program.cs:9988` — `BuildSocialPresenceSnapshotJson`, the snapshot of
//!   the presence.
//! - `Program.cs:9526` — `StartSocialPresenceClient`, the client of the
//!   service of the presence.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::flight_tracker::TrackedFlight;
use crate::sim_state::{round_to_even, SimState};

/// The name of the file that holds the flight that the presence keeps.
const PRESENCE_STATE_FILE_NAME: &str = "last_presence_flight_state.json";

/// The name of the rolling backup of the file that holds the flight.
///
/// The original replaces the file with `File.Replace`, which keeps the
/// previous content of the file in this file.
const PRESENCE_STATE_BACKUP_FILE_NAME: &str = "last_presence_flight_state.json.bak";

/// The window in which the state of the simulator is fresh for the presence.
///
/// The original refuses a snapshot of the simulator that is older than ten
/// seconds.
const FRESH_WINDOW: Duration = Duration::from_secs(10);

/// The time between two updates of the presence.
///
/// The original publishes the presence of the pilot every minute.
const UPDATE_INTERVAL: Duration = Duration::from_secs(60);

/// The time between two pings of the service of the presence.
///
/// The original keeps the connection of the WebSocket alive with a ping
/// every thirty seconds.
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// The delay between two attempts to reach the service of the presence.
///
/// The original waits a minute and adds a random number of seconds, so that
/// many connectors do not connect at the same moment.
const RECONNECT_DELAY: Duration = Duration::from_secs(60);

/// The largest number of seconds that the original adds to the delay.
const RECONNECT_JITTER_SECONDS: u64 = 16;

/// The time that the client waits for the access code of the account.
///
/// The original waits five seconds when the pilot is not signed in.
const MISSING_TOKEN_DELAY: Duration = Duration::from_secs(5);

/// The builder of the snapshot of the presence.
type SnapshotProvider = Arc<dyn Fn() -> Value + Send + Sync>;

/// The signal that asks the client of the presence to publish the state now.
///
/// The original releases a semaphore when the flight starts, when the plan
/// changes and when the identity of the pilot changes, so that the service of
/// the presence learns the change without waiting for the next minute.
#[derive(Clone, Default)]
pub(crate) struct PresenceSignal {
    notify: Arc<tokio::sync::Notify>,
}

impl PresenceSignal {
    /// Asks for an immediate update.
    ///
    /// The original keeps one pending request, so that many changes in a row
    /// do not queue many updates.
    pub(crate) fn request(&self) {
        self.notify.notify_one();
    }

    /// Waits for the next request.
    async fn wait(&self) {
        self.notify.notified().await;
    }
}

/// The client that publishes the presence of the pilot.
///
/// The original opens a WebSocket to the service of the presence when the
/// connector starts, it publishes the state of the pilot every minute and it
/// reconnects when the connection breaks.
pub(crate) struct PresenceService {
    inner: Arc<PresenceInner>,
}

/// The state of the client of the presence.
struct PresenceInner {
    /// The address of the service of the presence.
    url: RwLock<Option<String>>,
    /// The access code of the account.
    token: RwLock<Option<String>>,
    /// The signal of the immediate update.
    signal: PresenceSignal,
    /// The builder of the snapshot.
    provider: RwLock<Option<SnapshotProvider>>,
    /// The task of the client.
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Whether the client runs.
    running: AtomicBool,
}

impl Default for PresenceService {
    fn default() -> Self {
        Self::new()
    }
}

impl PresenceService {
    /// Builds the client of the presence.
    ///
    /// The original names the address of the service of the presence in its
    /// own code. The port keeps the same address, so that the port publishes
    /// the presence against the service of efbX, and the environment may
    /// replace it, so that the port may work against another service later.
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(PresenceInner {
                url: RwLock::new(crate::vendor::service_address(
                    crate::vendor::PRESENCE_VARIABLE,
                    crate::vendor::PRESENCE,
                )),
                token: RwLock::new(None),
                signal: PresenceSignal::default(),
                provider: RwLock::new(None),
                task: Mutex::new(None),
                running: AtomicBool::new(false),
            }),
        }
    }

    /// Selects the address of the service of the presence.
    pub(crate) fn set_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.inner.url.write() {
            *configured = url;
        }
    }

    /// Publishes the access code of the account.
    ///
    /// The original reads the access code of the running session every time
    /// that it opens the connection.
    pub(crate) fn set_token(&self, token: Option<String>) {
        if let Ok(mut configured) = self.inner.token.write() {
            *configured = token
                .map(|token| token.trim().to_owned())
                .filter(|token| !token.is_empty());
        }
    }

    /// Selects the builder of the snapshot of the presence.
    pub(crate) fn set_provider(&self, provider: SnapshotProvider) {
        if let Ok(mut configured) = self.inner.provider.write() {
            *configured = Some(provider);
        }
    }

    /// The signal that asks for an immediate update.
    pub(crate) fn signal(&self) -> PresenceSignal {
        self.inner.signal.clone()
    }

    /// Starts the client of the presence.
    ///
    /// The original starts the client when the server of the connector starts.
    pub(crate) fn start(&self, runtime: &tokio::runtime::Runtime) {
        if self.inner.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let inner = Arc::clone(&self.inner);
        let task = runtime.spawn(async move { run(inner).await });
        if let Ok(mut slot) = self.inner.task.try_lock() {
            *slot = Some(task);
        } else {
            task.abort();
        }
    }

    /// Stops the client of the presence.
    ///
    /// The original stops the client when the connector shuts down.
    pub(crate) fn stop(&self) {
        self.inner.running.store(false, Ordering::Release);
        let task = self
            .inner
            .task
            .try_lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(task) = task {
            task.abort();
        }
    }
}

/// Runs the client of the presence.
///
/// The original connects to the service of the presence, publishes the state
/// of the pilot, waits for the next minute or for the next request of an
/// immediate update and reconnects when the connection breaks.
async fn run(inner: Arc<PresenceInner>) {
    loop {
        let Some(token) = read_token(&inner) else {
            tokio::time::sleep(MISSING_TOKEN_DELAY).await;
            continue;
        };
        let Some(url) = read_url(&inner) else {
            tokio::time::sleep(MISSING_TOKEN_DELAY).await;
            continue;
        };
        if let Err(error) = publish(&inner, &url, &token).await {
            tracing::warn!(%error, "the presence of the pilot could not be published");
        }
        let jitter = rand_jitter_seconds();
        tokio::time::sleep(RECONNECT_DELAY + Duration::from_secs(jitter)).await;
    }
}

/// Reads the access code of the account.
fn read_token(inner: &PresenceInner) -> Option<String> {
    inner
        .token
        .read()
        .ok()
        .and_then(|token| token.clone())
        .filter(|token| !token.trim().is_empty())
}

/// Reads the address of the service of the presence.
fn read_url(inner: &PresenceInner) -> Option<String> {
    inner
        .url
        .read()
        .ok()
        .and_then(|url| url.clone())
        .filter(|url| !url.trim().is_empty())
}

/// The number of seconds that the original adds to the delay.
///
/// The original draws the number from the generator of the process.
fn rand_jitter_seconds() -> u64 {
    let mut bytes = [0_u8; 1];
    if getrandom::fill(&mut bytes).is_err() {
        return 0;
    }
    u64::from(bytes[0]) % RECONNECT_JITTER_SECONDS
}

/// Opens the connection and publishes the state of the pilot.
///
/// The original sends the access code of the account in the header of the
/// request and the version of the presence in another header.
async fn publish(inner: &Arc<PresenceInner>, url: &str, token: &str) -> Result<(), String> {
    let mut request = url
        .into_client_request()
        .map_err(|error| error.to_string())?;
    {
        let headers = request.headers_mut();
        headers.insert(
            "Authorization",
            format!("Bearer {token}")
                .parse()
                .map_err(|_| "the access code of the account is not a header".to_owned())?,
        );
        headers.insert(
            "X-efbX-Presence-Version",
            "1".parse()
                .map_err(|_| "the version of the presence is not a header".to_owned())?,
        );
    }

    let (socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(|error| error.to_string())?;
    let (mut sink, mut stream) = socket.split();

    send_snapshot(inner, &mut sink).await?;

    // The original keeps the connection alive with a ping every thirty
    // seconds and publishes the state of the pilot every minute.
    let mut update = tokio::time::interval(UPDATE_INTERVAL);
    let mut keepalive = tokio::time::interval(KEEPALIVE_INTERVAL);
    update.tick().await;
    keepalive.tick().await;

    loop {
        let wake = tokio::select! {
            _ = update.tick() => Wake::Timer,
            _ = keepalive.tick() => Wake::Keepalive,
            _ = inner.signal.wait() => Wake::Signal,
            message = stream.next() => {
                match message {
                    Some(Ok(message)) if message.is_close() => break,
                    Some(Err(_)) | None => break,
                    Some(Ok(_)) => Wake::Message,
                }
            }
        };
        // The original only publishes the state when the minute passed or
        // when something asked for an immediate update. A message of the
        // service does not ask for a new snapshot.
        match wake {
            Wake::Timer | Wake::Signal => send_snapshot(inner, &mut sink).await?,
            Wake::Keepalive => {
                sink.send(Message::Ping(Vec::new().into()))
                    .await
                    .map_err(|error| error.to_string())?;
            }
            Wake::Message => {}
        }
        // The original drops the connection when the access code of the
        // account changed, so that the service of the presence knows the new
        // account.
        if read_token(inner).as_deref() != Some(token) {
            break;
        }
    }

    Ok(())
}

/// The reason why the client of the presence woke up.
enum Wake {
    /// The minute passed.
    Timer,
    /// The service of the presence has to be kept alive.
    Keepalive,
    /// Something asked for an immediate update.
    Signal,
    /// The service of the presence sent a message.
    Message,
}

/// Publishes the state of the pilot.
///
/// The original sends the snapshot of the presence as a text frame.
async fn send_snapshot<S>(inner: &Arc<PresenceInner>, sink: &mut S) -> Result<(), String>
where
    S: futures_util::Sink<Message> + Unpin,
    S::Error: std::fmt::Display,
{
    let Some(snapshot) = read_snapshot(inner) else {
        return Ok(());
    };
    let payload = serde_json::to_string(&snapshot).map_err(|error| error.to_string())?;
    sink.send(Message::Text(payload.into()))
        .await
        .map_err(|error| error.to_string())
}

/// Reads the snapshot of the presence.
fn read_snapshot(inner: &Arc<PresenceInner>) -> Option<Value> {
    let provider = inner
        .provider
        .read()
        .ok()
        .and_then(|provider| provider.clone())?;
    Some(provider())
}

/// The path of the file that holds the flight that the presence keeps.
pub(crate) fn state_path(folder: &Path) -> PathBuf {
    folder.join(PRESENCE_STATE_FILE_NAME)
}

/// The path of the rolling backup of the file that holds the flight.
pub(crate) fn backup_path(folder: &Path) -> PathBuf {
    folder.join(PRESENCE_STATE_BACKUP_FILE_NAME)
}

/// Writes the flight that the presence keeps into its file.
///
/// The original writes the file through a temporary file that replaces the
/// destination, and it keeps the previous content of the file in the rolling
/// backup.
pub(crate) fn write_state(folder: &Path, flight: &TrackedFlight) -> Result<(), String> {
    let json = serde_json::to_string_pretty(flight).map_err(|error| error.to_string())?;
    let destination = state_path(folder);
    let backup = backup_path(folder);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if destination.is_file() {
        let _ = std::fs::copy(&destination, &backup);
    }
    crate::settings_file::write_document_atomically(&destination, json.as_bytes())
        .map_err(|error| error.to_string())
}

/// Reads the flight that the presence keeps from its file.
///
/// The original reads the file and falls back to the rolling backup when the
/// file is unreadable.
pub(crate) fn read_state(folder: &Path) -> Option<TrackedFlight> {
    read_flight(&state_path(folder)).or_else(|| read_flight(&backup_path(folder)))
}

/// Reads the flight that the presence keeps from one file.
///
/// The original refuses a file that carries no identifier or no moment of the
/// start of the flight.
fn read_flight(path: &Path) -> Option<TrackedFlight> {
    let bytes = std::fs::read(path).ok()?;
    let mut flight: TrackedFlight = serde_json::from_slice(&bytes).ok()?;
    if flight.id.trim().is_empty() || flight.started_utc.trim().is_empty() {
        return None;
    }
    // The original computes the number of the landings from the list of the
    // landings, so that the file of an older version of the connector does
    // not carry a number that no longer matches.
    flight.landings = flight.landing_events.len();
    Some(flight)
}

/// Removes the file of the presence and its backup.
///
/// The original removes both files when a new flight starts and when the
/// pilot restarts the flight from a plan of SimBrief.
pub(crate) fn delete_state(folder: &Path) {
    let _ = std::fs::remove_file(state_path(folder));
    let _ = std::fs::remove_file(backup_path(folder));
}

/// The facts of the plan of SimBrief that the presence publishes.
///
/// The original reads them in `WebServer.GetSimBriefFlightForPresence`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SimBriefPresence {
    /// The call sign of the flight.
    pub callsign: String,
    /// The airport of the departure.
    pub departure_icao: String,
    /// The airport of the arrival.
    pub arrival_icao: String,
    /// The type of the aircraft.
    pub aircraft_type: String,
    /// The registration of the aircraft.
    pub registration: String,
    /// The moment of the departure, as the hours and the minutes of the day.
    pub scheduled_out: String,
    /// The time of the flight, as the hours and the minutes.
    pub enroute_time: String,
    /// The moment of the departure, as the seconds since the epoch.
    pub scheduled_out_epoch: i64,
    /// The moment of the arrival, as the seconds since the epoch.
    pub scheduled_in_epoch: i64,
    /// The estimated moment of the arrival, as the seconds since the epoch.
    pub estimated_in_epoch: i64,
    /// The time of the flight, as the seconds.
    pub enroute_seconds: i64,
    /// The latitude of the airport of the departure.
    pub departure_latitude: Option<f64>,
    /// The longitude of the airport of the departure.
    pub departure_longitude: Option<f64>,
    /// The latitude of the airport of the arrival.
    pub arrival_latitude: Option<f64>,
    /// The longitude of the airport of the arrival.
    pub arrival_longitude: Option<f64>,
}

impl SimBriefPresence {
    /// Reads the facts of the plan of SimBrief.
    ///
    /// The original reads the document of the plan that it cached and keeps
    /// only the letters and the numbers of its codes.
    pub(crate) fn from_plan(plan: &Value) -> Self {
        let atc = &plan["atc"];
        let origin = &plan["origin"];
        let destination = &plan["destination"];
        let aircraft = &plan["aircraft"];
        let times = &plan["times"];
        Self {
            callsign: clean_code(&text(atc, "callsign"), 16),
            departure_icao: clean_code(&text(origin, "icao_code"), 4),
            arrival_icao: clean_code(&text(destination, "icao_code"), 4),
            aircraft_type: clean_code(&text(aircraft, "icao_code"), 12),
            registration: clean_code(&first_text(aircraft, &["reg", "registration"]), 16),
            scheduled_out: format_utc_time(number(times, "sched_out")),
            enroute_time: format_duration(number(times, "est_time_enroute")),
            scheduled_out_epoch: unix_seconds(number(times, "sched_out")),
            scheduled_in_epoch: unix_seconds(number(times, "sched_in")),
            estimated_in_epoch: unix_seconds(number(times, "est_in")),
            enroute_seconds: unix_seconds(number(times, "est_time_enroute")),
            departure_latitude: coordinate(origin, "pos_lat", -90.0, 90.0),
            departure_longitude: coordinate(origin, "pos_long", -180.0, 180.0),
            arrival_latitude: coordinate(destination, "pos_lat", -90.0, 90.0),
            arrival_longitude: coordinate(destination, "pos_long", -180.0, 180.0),
        }
    }
}

/// The inputs of the snapshot of the presence.
///
/// The original reads them from the static classes of the connector.
pub(crate) struct PresenceInputs<'a> {
    /// The flight that the presence publishes.
    pub flight: Value,
    /// The state of the simulator.
    pub simulator: &'a SimState,
    /// Whether the account of the pilot is a premium account.
    pub is_premium: bool,
    /// Whether the account of the pilot is a founder account.
    pub is_founder: bool,
    /// The number of days of the streak of the logbook.
    pub streak_days: i64,
    /// The plan of SimBrief.
    pub simbrief: Option<SimBriefPresence>,
    /// The identifier of the pilot in VATSIM.
    pub vatsim_cid: Option<String>,
    /// The moment of the snapshot.
    pub sent_at: String,
}

/// Builds the snapshot of the presence of the pilot.
///
/// The original builds the snapshot in `BuildSocialPresenceSnapshotJson` and
/// sends it to the service of the presence every minute.
pub(crate) fn build_snapshot(inputs: &PresenceInputs<'_>) -> Value {
    let simulator = inputs.simulator;
    let sim_fresh = simulator.running
        && simulator.updated_at.is_some_and(|updated| {
            SystemTime::now()
                .duration_since(updated)
                .map(|age| age <= FRESH_WINDOW)
                .unwrap_or(false)
        });
    let plan = inputs.simbrief.clone().unwrap_or_default();

    let mut flight_state = Map::new();
    let mut position = Map::new();
    if sim_fresh {
        flight_state.insert("onGround".to_owned(), json!(simulator.location.on_ground));
        flight_state.insert(
            "verticalSpeedFpm".to_owned(),
            json!(round_to_even(simulator.location.vertical_speed * 60.0, 0)),
        );
        position.insert(
            "latitude".to_owned(),
            json!(round_to_even(simulator.location.latitude, 5)),
        );
        position.insert(
            "longitude".to_owned(),
            json!(round_to_even(simulator.location.longitude, 5)),
        );
        position.insert(
            "altitudeFt".to_owned(),
            json!(round_to_even(simulator.indicated_altitude_feet, 0)),
        );
        position.insert(
            "headingDeg".to_owned(),
            json!(round_to_even(
                normalise_heading(simulator.location.heading_true),
                1
            )),
        );
        position.insert(
            "trackDeg".to_owned(),
            json!(round_to_even(
                normalise_heading(simulator.location.track_true),
                1
            )),
        );
        position.insert(
            "groundSpeedKt".to_owned(),
            json!(round_to_even(simulator.location.ground_speed, 0)),
        );
    }

    let flight = &inputs.flight;
    let flight_id = first_presence_string(flight, &["Id", "id"]);
    let departure = first_non_empty([
        first_presence_string(
            flight,
            &["OutIcao", "outIcao", "ExpectedDep", "expectedDep"],
        )
        .as_str(),
        plan.departure_icao.as_str(),
    ]);
    let arrival = first_non_empty([
        first_presence_string(flight, &["InIcao", "inIcao", "ExpectedArr", "expectedArr"]).as_str(),
        plan.arrival_icao.as_str(),
    ]);
    let aircraft_type = first_non_empty([
        plan.aircraft_type.as_str(),
        first_presence_string(flight, &["AircraftType", "aircraftType"]).as_str(),
    ]);
    let callsign = first_non_empty([
        first_presence_string(flight, &["Callsign", "callsign"]).as_str(),
        first_presence_string(flight, &["ExpectedCS", "expectedCS"]).as_str(),
        plan.callsign.as_str(),
        first_presence_string(
            flight,
            &["UserFlightNo", "userFlightNo", "FlightNo", "flightNo"],
        )
        .as_str(),
    ]);
    let registration = first_non_empty([
        first_presence_string(
            flight,
            &[
                "UserTailNumber",
                "userTailNumber",
                "TailNumber",
                "tailNumber",
                "Registration",
                "registration",
            ],
        )
        .as_str(),
        first_presence_string(flight, &["ExpectedTailNumber", "expectedTailNumber"]).as_str(),
        plan.registration.as_str(),
    ]);
    let flight_status = first_presence_string(flight, &["Status", "status"]);
    let flight_phase = first_presence_string(flight, &["FlightPhase", "flightPhase"]);
    let phase_is_on_ground = ["parked", "taxiing_out", "taxiing_in"]
        .iter()
        .any(|phase| flight_phase.eq_ignore_ascii_case(phase));
    if sim_fresh && phase_is_on_ground {
        flight_state.insert("onGround".to_owned(), json!(true));
    }

    let departure_latitude =
        read_presence_lat_long(flight, "originLatLong", 0).or(plan.departure_latitude);
    let departure_longitude =
        read_presence_lat_long(flight, "originLatLong", 1).or(plan.departure_longitude);
    let arrival_latitude =
        read_presence_lat_long(flight, "destinationLatLong", 0).or(plan.arrival_latitude);
    let arrival_longitude =
        read_presence_lat_long(flight, "destinationLatLong", 1).or(plan.arrival_longitude);

    let mut payload = Map::new();
    payload.insert("type".to_owned(), json!("presence_update"));
    payload.insert("sentAtUtc".to_owned(), json!(inputs.sent_at));
    payload.insert("simRunning".to_owned(), json!(simulator.running));
    payload.insert(
        "profile".to_owned(),
        json!({
            "currentStreak": inputs.streak_days,
            "isPremium": inputs.is_premium,
            "isFounder": inputs.is_founder,
        }),
    );
    payload.insert("flightState".to_owned(), Value::Object(flight_state));
    payload.insert("position".to_owned(), Value::Object(position));
    payload.insert(
        "flight".to_owned(),
        json!({
            "id": clean_presence_code(&flight_id, 96),
            "departure": clean_presence_code(&departure, 4),
            "arrival": clean_presence_code(&arrival, 4),
            "aircraftType": clean_presence_code(&aircraft_type, 12),
            "registration": clean_presence_code(&registration, 16),
            "scheduledOut": clean_presence_code(&plan.scheduled_out, 4),
            "enrouteTime": clean_presence_code(&plan.enroute_time, 4),
            "scheduledOutEpoch": plan.scheduled_out_epoch,
            "scheduledInEpoch": plan.scheduled_in_epoch,
            "estimatedInEpoch": plan.estimated_in_epoch,
            "enrouteSeconds": plan.enroute_seconds,
            "departureLatitude": departure_latitude
                .map(|value| round_to_even(value, 5)),
            "departureLongitude": departure_longitude
                .map(|value| round_to_even(value, 5)),
            "arrivalLatitude": arrival_latitude.map(|value| round_to_even(value, 5)),
            "arrivalLongitude": arrival_longitude.map(|value| round_to_even(value, 5)),
            "actualOutUtc": first_presence_string(
                flight,
                &["OutUtc", "outUtc", "OffUtc", "offUtc"],
            ),
            "completedUtc": first_presence_string(flight, &["CompletedUtc", "completedUtc"]),
            "status": clean_presence_code(&flight_status, 32),
            "phase": clean_presence_code(&flight_phase, 32),
        }),
    );
    let callsign = clean_presence_code(&callsign, 16);
    if !callsign.is_empty() {
        payload.insert("callsign".to_owned(), json!(callsign));
    }
    if let Some(cid) = inputs
        .vatsim_cid
        .as_deref()
        .map(str::trim)
        .filter(|cid| !cid.is_empty())
    {
        payload.insert("vatsimCid".to_owned(), json!(cid));
    }
    Value::Object(payload)
}

/// The number of days of the streak of the logbook.
///
/// The original counts the days of the logbook that follow each other and
/// that end today or yesterday.
pub(crate) fn streak_days(dates: &[String], today: chrono_stub::Date) -> i64 {
    let mut days: Vec<chrono_stub::Date> = dates
        .iter()
        .filter_map(|date| chrono_stub::Date::parse(date.trim()))
        .collect();
    days.sort_unstable();
    days.dedup();
    let Some(last) = days.last().copied() else {
        return 0;
    };
    if today.days_since(last) > 1 {
        return 0;
    }
    let mut streak = 1;
    let mut index = days.len();
    while index > 1 {
        let current = days[index - 1];
        let previous = days[index - 2];
        if current.days_since(previous) != 1 {
            break;
        }
        streak += 1;
        index -= 1;
    }
    streak
}

/// The dates of the logbook, without their time.
pub(crate) fn logbook_dates(entries: &[crate::logbook::LogbookEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| entry.date.trim().to_owned())
        .filter(|date| !date.is_empty())
        .collect()
}

/// The text of a property of a document of JSON.
fn text(document: &Value, name: &str) -> String {
    document
        .get(name)
        .and_then(|value| match value {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The text of the first property of a document of JSON that carries it.
fn first_text(document: &Value, names: &[&str]) -> String {
    for name in names {
        let value = text(document, name);
        if !value.trim().is_empty() {
            return value;
        }
    }
    String::new()
}

/// The number of a property of a document of JSON.
fn number(document: &Value, name: &str) -> Option<i64> {
    match document.get(name) {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// The coordinate of a property of a document of JSON.
fn coordinate(document: &Value, name: &str, minimum: f64, maximum: f64) -> Option<f64> {
    let value = match document.get(name) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    if !value.is_finite() || value < minimum || value > maximum {
        return None;
    }
    Some(value)
}

/// The moment of the day, as the hours and the minutes.
fn format_utc_time(unix: Option<i64>) -> String {
    let Some(unix) = unix.filter(|value| *value > 0) else {
        return String::new();
    };
    let seconds = unix;
    let rest = seconds.rem_euclid(86_400);
    let hours = rest / 3_600;
    let minutes = (rest % 3_600) / 60;
    // The original prints the hours and the minutes of the day in UTC.
    format!("{hours:02}{minutes:02}")
}

/// The duration, as the hours and the minutes.
fn format_duration(seconds: Option<i64>) -> String {
    let Some(seconds) = seconds.filter(|value| *value >= 0) else {
        return String::new();
    };
    let minutes = seconds / 60;
    format!("{:02}{:02}", minutes / 60, minutes % 60)
}

/// The moment, as the seconds since the epoch.
fn unix_seconds(value: Option<i64>) -> i64 {
    value.filter(|value| *value > 0).unwrap_or_default()
}

/// Keeps only the letters and the numbers of a code.
fn clean_code(value: &str, maximum_length: usize) -> String {
    let cleaned: String = value
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect();
    if cleaned.chars().count() <= maximum_length {
        cleaned
    } else {
        cleaned.chars().take(maximum_length).collect()
    }
}

/// Keeps only the letters, the numbers, the dashes and the underscores of a
/// code.
fn clean_presence_code(value: &str, maximum_length: usize) -> String {
    let cleaned: String = value
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
        })
        .collect();
    if cleaned.chars().count() <= maximum_length {
        cleaned
    } else {
        cleaned.chars().take(maximum_length).collect()
    }
}

/// The first property of a document of JSON that carries one of the names.
///
/// The original walks the document and its children, so that the names of the
/// properties of the flight are found in the objects that the flight carries.
fn first_presence_string(document: &Value, names: &[&str]) -> String {
    fn walk(document: &Value, names: &[&str], found: &mut Option<String>) {
        if found.is_some() {
            return;
        }
        match document {
            Value::Object(map) => {
                for (name, value) in map {
                    if names.iter().any(|wanted| wanted.eq_ignore_ascii_case(name)) {
                        let text = match value {
                            Value::String(text) => Some(text.clone()),
                            Value::Number(number) => Some(number.to_string()),
                            _ => None,
                        };
                        if let Some(text) = text {
                            let text = text.trim();
                            if !text.is_empty() && !text.eq_ignore_ascii_case("null") {
                                *found = Some(text.to_owned());
                                return;
                            }
                        }
                    }
                    walk(value, names, found);
                    if found.is_some() {
                        return;
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, names, found);
                    if found.is_some() {
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    let mut found = None;
    walk(document, names, &mut found);
    found.unwrap_or_default()
}

/// The first value that is not empty.
fn first_non_empty<'a>(values: impl IntoIterator<Item = &'a str>) -> String {
    for value in values {
        if !value.trim().is_empty() {
            return value.trim().to_owned();
        }
    }
    String::new()
}

/// The latitude or the longitude of the flight.
fn read_presence_lat_long(document: &Value, name: &str, index: usize) -> Option<f64> {
    let values = document.get(name)?.as_array()?;
    let value = values.get(index)?.as_f64()?;
    if !value.is_finite() {
        return None;
    }
    if index == 0 && !(-90.0..=90.0).contains(&value) {
        return None;
    }
    if index == 1 && !(-180.0..=180.0).contains(&value) {
        return None;
    }
    Some(value)
}

/// The heading of the aircraft, between the degrees zero and 360.
fn normalise_heading(heading: f64) -> f64 {
    if !heading.is_finite() {
        return 0.0;
    }
    let mut heading = heading % 360.0;
    if heading < 0.0 {
        heading += 360.0;
    }
    heading
}

/// The dates of the logbook, without the calendar of the original.
pub(crate) mod chrono_stub {
    /// A day of the calendar.
    ///
    /// The original reads the dates of the logbook in the format
    /// `yyyy-MM-dd` and counts the days that follow each other.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub(crate) struct Date {
        /// The year of the day.
        pub year: i32,
        /// The month of the day.
        pub month: u32,
        /// The day of the month.
        pub day: u32,
    }

    impl Date {
        /// Reads a day of the calendar.
        pub(crate) fn parse(value: &str) -> Option<Self> {
            let mut parts = value.split('-');
            let year = parts.next()?.parse::<i32>().ok()?;
            let month = parts.next()?.parse::<u32>().ok()?;
            let day = parts.next()?.parse::<u32>().ok()?;
            if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
                return None;
            }
            Some(Self { year, month, day })
        }

        /// The day of the calendar of the machine.
        pub(crate) fn today() -> Self {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or_default();
            let days = (now / 86_400) as i64;
            let (year, month, day) = civil_from_days(days);
            Self { year, month, day }
        }

        /// The number of days between this day and another one.
        pub(crate) fn days_since(&self, other: Self) -> i64 {
            days_from_civil(self.year, self.month, self.day)
                - days_from_civil(other.year, other.month, other.day)
        }
    }

    /// The number of days since the first of January of 1970.
    fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
        let year = year as i64 - if month <= 2 { 1 } else { 0 };
        let era = if year >= 0 { year } else { year - 399 } / 400;
        let year_of_era = year - era * 400;
        let month = month as i64;
        let day = day as i64;
        let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The day of the calendar of a number of days since 1970.
    fn civil_from_days(days: i64) -> (i32, u32, u32) {
        let days = days + 719_468;
        let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
        let day_of_era = days - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let year = year_of_era + era * 400;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_part = (5 * day_of_year + 2) / 153;
        let day = (day_of_year - (153 * month_part + 2) / 5 + 1) as u32;
        let month = (month_part + if month_part < 10 { 3 } else { -9 }) as u32;
        let year = year + if month <= 2 { 1 } else { 0 };
        (year as i32, month, day)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        backup_path, build_snapshot, clean_presence_code, delete_state, format_duration,
        format_utc_time, read_state, state_path, streak_days, write_state, PresenceInputs,
        SimBriefPresence,
    };
    use crate::flight_tracker::TrackedFlight;
    use crate::sim_state::{Location, SimState};
    use serde_json::json;
    use std::time::SystemTime;

    /// A flight of the pilot that ended.
    fn flight() -> TrackedFlight {
        TrackedFlight {
            id: "20240504_120000_a320".to_owned(),
            aircraft_title: Some("A320".to_owned()),
            started_utc: "2024-05-04T12:00:00.0000000Z".to_owned(),
            completed_utc: Some("2024-05-04T14:00:00.0000000Z".to_owned()),
            out_icao: Some("EDDM".to_owned()),
            in_icao: Some("EDDF".to_owned()),
            status: "completed".to_owned(),
            ..TrackedFlight::default()
        }
    }

    /// A temporary folder for the file of the presence.
    fn folder(name: &str) -> std::path::PathBuf {
        let folder =
            std::env::temp_dir().join(format!("openefb-presence-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("create the folder of the presence");
        folder
    }

    #[test]
    fn writes_the_flight_of_the_presence_and_reads_it_again() {
        let folder = folder("round-trip");
        write_state(&folder, &flight()).expect("write the file of the presence");
        assert!(state_path(&folder).is_file());

        let restored = read_state(&folder).expect("read the file of the presence");
        assert_eq!(restored.id, "20240504_120000_a320");
        assert_eq!(restored.out_icao.as_deref(), Some("EDDM"));

        delete_state(&folder);
        assert!(!state_path(&folder).is_file());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn reads_the_backup_when_the_file_is_unreadable() {
        let folder = folder("backup");
        write_state(&folder, &flight()).expect("write the file of the presence");
        let mut second = flight();
        second.status = "completed".to_owned();
        write_state(&folder, &second).expect("write the file of the presence");
        assert!(backup_path(&folder).is_file());
        std::fs::write(state_path(&folder), b"not json").expect("break the file of the presence");

        let restored = read_state(&folder).expect("read the file of the presence");
        assert_eq!(restored.id, "20240504_120000_a320");

        delete_state(&folder);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn refuses_a_file_without_an_identifier() {
        let folder = folder("invalid");
        std::fs::write(
            state_path(&folder),
            br#"{"Id":"","StartedUtc":"2024-05-04T12:00:00.0000000Z"}"#,
        )
        .expect("write the file of the presence");
        assert!(read_state(&folder).is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn reads_the_facts_of_the_plan_of_simbrief() {
        let plan = json!({
            "atc": { "callsign": "DLH400" },
            "origin": { "icao_code": "EDDM", "pos_lat": 48.3538, "pos_long": 11.7861 },
            "destination": { "icao_code": "EDDF", "pos_lat": 50.0333, "pos_long": 8.5706 },
            "aircraft": { "icao_code": "A320", "reg": "D-AIZA" },
            "times": {
                "sched_out": 1_714_828_800_i64,
                "sched_in": 1_714_832_400_i64,
                "est_in": 1_714_832_100_i64,
                "est_time_enroute": 3_600
            }
        });

        let presence = SimBriefPresence::from_plan(&plan);

        assert_eq!(presence.callsign, "DLH400");
        assert_eq!(presence.departure_icao, "EDDM");
        assert_eq!(presence.arrival_icao, "EDDF");
        assert_eq!(presence.aircraft_type, "A320");
        assert_eq!(presence.registration, "DAIZA");
        assert_eq!(presence.scheduled_out_epoch, 1_714_828_800);
        assert_eq!(presence.enroute_seconds, 3_600);
        assert_eq!(presence.enroute_time, "0100");
        assert_eq!(presence.departure_latitude, Some(48.3538));
        assert_eq!(presence.arrival_longitude, Some(8.5706));
    }

    #[test]
    fn builds_the_snapshot_of_the_presence() {
        let simulator = SimState {
            connected: true,
            running: true,
            updated_at: Some(SystemTime::now()),
            indicated_altitude_feet: 35_000.0,
            location: Location {
                latitude: 51.4,
                longitude: -0.19,
                ground_speed: 450.0,
                vertical_speed: 0.0,
                heading_true: 359.5,
                track_true: -1.0,
                on_ground: false,
                ..Location::default()
            },
            ..SimState::default()
        };
        let flight = serde_json::to_value(flight()).expect("the flight of the pilot");

        let snapshot = build_snapshot(&PresenceInputs {
            flight,
            simulator: &simulator,
            is_premium: true,
            is_founder: false,
            streak_days: 3,
            simbrief: Some(SimBriefPresence {
                callsign: "DLH400".to_owned(),
                departure_icao: "EDDM".to_owned(),
                arrival_icao: "EDDF".to_owned(),
                aircraft_type: "A320".to_owned(),
                ..SimBriefPresence::default()
            }),
            vatsim_cid: Some("1234567".to_owned()),
            sent_at: "2024-05-04T14:00:00.0000000Z".to_owned(),
        });

        assert_eq!(snapshot["type"], json!("presence_update"));
        assert_eq!(snapshot["simRunning"], json!(true));
        assert_eq!(snapshot["profile"]["currentStreak"], json!(3));
        assert_eq!(snapshot["profile"]["isPremium"], json!(true));
        assert_eq!(snapshot["position"]["altitudeFt"], json!(35000.0));
        assert_eq!(snapshot["position"]["headingDeg"], json!(359.5));
        assert_eq!(snapshot["position"]["trackDeg"], json!(359.0));
        assert_eq!(snapshot["flight"]["departure"], json!("EDDM"));
        assert_eq!(snapshot["flight"]["arrival"], json!("EDDF"));
        assert_eq!(snapshot["flight"]["aircraftType"], json!("A320"));
        assert_eq!(snapshot["flight"]["status"], json!("COMPLETED"));
        assert_eq!(snapshot["callsign"], json!("DLH400"));
        assert_eq!(snapshot["vatsimCid"], json!("1234567"));
    }

    #[test]
    fn keeps_the_codes_of_the_presence() {
        assert_eq!(clean_presence_code("dlh-400_x", 16), "DLH-400_X");
        assert_eq!(clean_presence_code("dlh 400", 16), "DLH400");
        assert_eq!(clean_presence_code("abcdefghijklmnopqrstuvwxyz", 4), "ABCD");
    }

    #[test]
    fn formats_the_moments_and_the_durations() {
        // The original prints the hours and the minutes of the day in UTC.
        assert_eq!(format_utc_time(Some(1_714_795_200)), "0400");
        assert_eq!(format_utc_time(Some(1_714_828_800)), "1320");
        assert_eq!(format_utc_time(None), "");
        assert_eq!(format_duration(Some(3_600)), "0100");
        assert_eq!(format_duration(Some(-1)), "");
    }

    #[test]
    fn counts_the_days_of_the_streak_of_the_logbook() {
        let today = super::chrono_stub::Date::today();
        assert_eq!(streak_days(&[], today), 0);
        // A flight of another day does not make a streak.
        assert_eq!(streak_days(&["2024-05-04".to_owned()], today), 0);
        assert_eq!(
            streak_days(
                &[
                    "2024-05-04".to_owned(),
                    "2024-05-03".to_owned(),
                    "2024-05-02".to_owned(),
                ],
                super::chrono_stub::Date {
                    year: 2024,
                    month: 5,
                    day: 4
                }
            ),
            3
        );
    }
}
