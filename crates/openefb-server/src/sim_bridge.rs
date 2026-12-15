//! The bridge between the SimConnect adapter and the server.
//!
//! The original connector drives the SimConnect session from two loops: the
//! connection loop waits for the simulator and opens the session, the poll
//! loop receives the messages and asks for the data. This module runs the
//! same loop in a background thread and publishes the telemetry into the
//! store that the server serves.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use openefb_simconnect::jetway::{
    decode_airport_facility, decode_taxi_parking_facility, AirportFacility,
};
use openefb_simconnect::lifecycle::{Lifecycle, RecoveryReason};
use openefb_simconnect::transport::{
    ClientDataPeriod, ClientDataRequest, ClientDataRequestFlag, FacilityDataType,
    SimConnectTransport, TransportError,
};
use openefb_simconnect::{Adapter, Telemetry};

use crate::aircraft_ops::{AircraftCommand, AircraftCommandSender};
use crate::pmdg_cdu::{
    decode_ng3_weight_unit, decode_screen, decode_x777_weight_unit, CDU_KEY_PRESS, CDU_KEY_RELEASE,
    CDU_SCREEN_SIZE, KEY_RELEASE_DELAY_MS, NG3_DATA_ID, NG3_DATA_NAME, NG3_WEIGHT_DEFINITION,
    NG3_WEIGHT_UNIT_OFFSET, NG3_WEIGHT_UNIT_REQUEST, NG3_WEIGHT_UNIT_SIZE, PMDG_777_EVENT_GROUP,
    PMDG_777_ROUTE, SCREEN_AREA_ID, SCREEN_AREA_NAME, SCREEN_DEFINITION_ID, SCREEN_READ_TIMEOUT,
    WEIGHT_UNIT_TIMEOUT_MS, X777_DATA_ID, X777_DATA_NAME, X777_WEIGHT_DEFINITION,
    X777_WEIGHT_UNIT_OFFSET, X777_WEIGHT_UNIT_REQUEST, X777_WEIGHT_UNIT_SIZE,
};
use crate::sim_state::{Location, PayloadStation, SimState};

/// The delay of the connection loop while no simulator is running.
const NO_SIMULATOR_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// The interval of the poll loop.
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Whether a simulator process is running.
///
/// The original accepts `FlightSimulator` and `FlightSimulator2024`.
pub(crate) fn is_simulator_process_running() -> bool {
    crate::sim_probe::is_process_running("FlightSimulator")
        || crate::sim_probe::is_process_running("FlightSimulator2024")
}

/// The shared control of the background connector.
///
/// The diagnostics routes of the original connector report the health of the
/// session and can ask for a reconnect. Both act on the lifecycle of the
/// connector, so the control holds a reference to it.
#[derive(Clone)]
pub struct SimulatorControl {
    lifecycle: Arc<Lifecycle>,
    commands: crate::aircraft_ops::AircraftCommandSlot,
}

impl SimulatorControl {
    /// Builds a control around a lifecycle.
    ///
    /// The original keeps the lifecycle of the connector in the process, so
    /// it exists even before the native session was opened.
    pub fn new(lifecycle: Arc<Lifecycle>) -> Self {
        Self {
            lifecycle,
            commands: crate::aircraft_ops::command_slot(),
        }
    }

    /// The health of the session, as the original reports it.
    pub fn health(&self) -> openefb_simconnect::HealthSnapshot {
        self.lifecycle
            .health_snapshot(is_simulator_process_running(), SystemTime::now())
    }

    /// The channel that reaches the thread of the simulator.
    ///
    /// The original writes to the simulator from the thread that owns the
    /// SimConnect session, so the port hands the commands over to that
    /// thread.
    pub fn set_commands(&self, commands: AircraftCommandSender) {
        if let Ok(mut configured) = self.commands.write() {
            *configured = Some(commands);
        }
    }

    /// The slot that holds the channel of the simulator.
    pub fn command_slot(&self) -> crate::aircraft_ops::AircraftCommandSlot {
        Arc::clone(&self.commands)
    }

    /// Asks the connector to reconnect.
    ///
    /// The original refuses the request when the simulator is not running,
    /// when the lifecycle lock is busy or when there is no native session.
    pub fn request_manual_reconnect(&self) -> openefb_simconnect::ManualReconnect {
        self.lifecycle
            .request_manual_reconnect(is_simulator_process_running(), SystemTime::now())
    }
}

/// The handle of the background connector.
pub struct SimulatorHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl SimulatorHandle {
    /// Stops the background connector.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SimulatorHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the connector in the background.
///
/// The thread owns the native session, so it is the only thread that talks
/// to the simulator. The published telemetry is copied into the store after
/// every sample.
pub fn start<T: SimConnectTransport + 'static>(
    transport: T,
    store: Arc<crate::sim_state::SimStateStore>,
    lifecycle: Arc<Lifecycle>,
    launchpad: Option<Arc<crate::launcher::Launchpad>>,
    tracker: Arc<crate::flight_tracker::FlightTracker>,
) -> (SimulatorHandle, AircraftCommandSender) {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let adapter = Adapter::with_lifecycle(transport, Arc::clone(&lifecycle));
    let (command_sender, command_receiver) = std::sync::mpsc::channel();

    let thread = std::thread::Builder::new()
        .name("openefb-simconnect".to_owned())
        .spawn(move || {
            run(
                adapter,
                store,
                thread_stop,
                command_receiver,
                launchpad,
                tracker,
            );
        })
        .ok();

    (
        SimulatorHandle { stop, thread },
        AircraftCommandSender::new(command_sender),
    )
}

/// Runs the connection and the poll loop.
fn run<T: SimConnectTransport>(
    mut adapter: Adapter<T>,
    store: Arc<crate::sim_state::SimStateStore>,
    stop: Arc<AtomicBool>,
    commands: std::sync::mpsc::Receiver<AircraftCommand>,
    launchpad: Option<Arc<crate::launcher::Launchpad>>,
    tracker: Arc<crate::flight_tracker::FlightTracker>,
) {
    let mut consecutive_failures: u32 = 0;
    let mut loaded_aircraft = String::new();

    while !stop.load(Ordering::Acquire) {
        let now = SystemTime::now();
        let simulator_running = is_simulator_process_running();

        if adapter
            .lifecycle()
            .check_telemetry_watchdog(simulator_running, now)
        {
            tracing::warn!("the SimConnect telemetry went stale, the session is recovered");
        }

        if !adapter.lifecycle().is_connected() {
            // The original breaks the flight of the pilot when the session of
            // the simulator ends.
            tracker.connection_dropped(now);
            adapter.disconnect();
            loaded_aircraft.clear();
            if !simulator_running {
                consecutive_failures = 0;
                sleep(NO_SIMULATOR_POLL_INTERVAL, &stop);
                continue;
            }

            match adapter.connect() {
                Ok(()) => {
                    consecutive_failures = 0;
                    tracing::info!("the SimConnect session was established");
                    // The original starts the companion applications of the
                    // Launchpad when the session of the simulator opens.
                    if let Some(launchpad) = launchpad.as_ref() {
                        launchpad.simulator_started();
                    }
                }
                Err(error) => {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    tracing::warn!(
                        %error,
                        consecutive_failures,
                        "the SimConnect session could not be opened"
                    );
                    let delay = Lifecycle::retry_delay(consecutive_failures);
                    sleep(delay, &stop);
                    continue;
                }
            }
        }

        if let Err(error) = poll_once(&mut adapter, &store, &tracker) {
            tracing::warn!(%error, "the SimConnect poll failed");
            tracker.connection_dropped(SystemTime::now());
            adapter.lifecycle().request_reconnect(
                adapter.lifecycle().session_number(),
                RecoveryReason::OperationTransportFailure,
            );
        }

        // The original starts the companion applications of the Launchpad
        // when an aircraft loads.
        if let Some(launchpad) = launchpad.as_ref() {
            let title = store.snapshot().title.unwrap_or_default();
            if !title.trim().is_empty() && title != loaded_aircraft {
                loaded_aircraft = title.clone();
                launchpad.aircraft_loaded(&title);
            }
        }

        // The original writes to the simulator from the thread that owns
        // the session, so the commands of the routes are applied here.
        match commands.recv_timeout(POLL_INTERVAL) {
            Ok(command) => apply_command(&mut adapter, command),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    adapter.disconnect();
}

/// Applies one command of the routes.
fn apply_command<T: SimConnectTransport>(adapter: &mut Adapter<T>, command: AircraftCommand) {
    match command {
        AircraftCommand::SetFuelTank {
            tank,
            level_kg,
            reply,
        } => {
            let result = match openefb_simconnect::definition::fuel_tank_sim_var(&tank) {
                Some(variable) => adapter
                    .set_fuel_tank_quantity(variable, level_kg)
                    .map_err(|error| error.to_string()),
                None => Err(format!("Unknown fuel tank: {tank}")),
            };
            let _ = reply.send(result);
        }
        AircraftCommand::SetPayloadStation {
            index,
            weight_kg,
            reply,
        } => {
            let result = adapter
                .set_payload_station_weight(
                    &openefb_simconnect::adapter::payload_station_weight_sim_var(index),
                    weight_kg,
                )
                .map_err(|error| error.to_string());
            let _ = reply.send(result);
        }
        AircraftCommand::SetLocalVariable { name, value, reply } => {
            let result = adapter
                .set_local_variable(&name, value)
                .map_err(|error| error.to_string());
            let _ = reply.send(result);
        }
        AircraftCommand::ReadLocalVariable { name, reply } => {
            // The original asks the simulator for the value of a variable and
            // waits two seconds for the answer.
            let result = adapter
                .read_local_variable(&name)
                .map_err(|error| error.to_string());
            let _ = reply.send(result);
        }
        AircraftCommand::SendSimEvent {
            event_id,
            name,
            data,
            group_id,
            reply,
        } => {
            // The original maps the event of the connector to the name of
            // the event of the simulator before it sends it.
            let result = match adapter.map_client_event_to_sim_event(event_id, &name) {
                Ok(()) => adapter
                    .transmit_client_event(
                        openefb_simconnect::adapter::OBJECT_ID_USER,
                        event_id,
                        data,
                        group_id,
                        EVENT_FLAG_GROUPID_IS_PRIORITY,
                    )
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            let _ = reply.send(result);
        }
        AircraftCommand::CallCommBusEvent {
            event_name,
            broadcast,
            data,
            reply,
        } => {
            // The original writes the fuel of the iniBuilds A380 and the fuel
            // of the iniBuilds A220 into the CommBus of the simulator.
            let result = adapter
                .call_comm_bus_event(&event_name, broadcast, &data)
                .map_err(|error| error.to_string());
            let _ = reply.send(result);
        }
        AircraftCommand::SetDoor {
            route,
            control,
            open,
            reply,
        } => {
            let result = apply_door_command(adapter, &route, &control, open);
            let _ = reply.send(result);
        }
        AircraftCommand::ReleaseExternalEquipment { equipment, reply } => {
            let _ = reply.send(Err(pmdg_cdu_unavailable(&equipment)));
        }
        AircraftCommand::SetPmdgGpu { connected, reply } => {
            let _ = reply.send(Err(pmdg_cdu_unavailable(requested_state(connected))));
        }
        AircraftCommand::SetIflyGpu { connected, reply } => {
            let _ = reply.send(Err(format!(
                "The electronic flight bag of the iFly 737 MAX is not available to {} the ground power unit.",
                requested_state(connected)
            )));
        }
        AircraftCommand::ReadPmdgCduScreen { reply } => {
            // The original reads the screen of the CDU of the PMDG 737 over
            // the client data of the simulator and waits two seconds for it.
            let result = read_pmdg_cdu_screen(adapter);
            let _ = reply.send(result);
        }
        AircraftCommand::PressPmdgCduKey {
            route,
            event_number,
            delay_ms,
            reply,
        } => {
            let result = press_pmdg_cdu_key(adapter, &route, event_number, delay_ms);
            let _ = reply.send(result);
        }
        AircraftCommand::ReadPmdgWeightUnit { route, reply } => {
            let result = read_pmdg_weight_unit(adapter, &route);
            let _ = reply.send(result);
        }
        AircraftCommand::ReadNativeAirportParkings { icao, reply } => {
            // The original asks the simulator for the airport and for the
            // taxi parkings of that airport.
            let result = read_native_airport_parkings(adapter, &icao);
            let _ = reply.send(result);
        }
        AircraftCommand::ReadNativeJetways {
            airport_icao,
            parking_indices,
            reply,
        } => {
            // The original asks the simulator for the jetways of the stand of
            // the aircraft.
            let result = read_native_jetways(adapter, &airport_icao, &parking_indices);
            let _ = reply.send(result);
        }
        AircraftCommand::ToggleNativeJetway { reply } => {
            // The original maps the event of the jetway once and sends it
            // with the group of the PMDG events.
            let result = toggle_native_jetway(adapter);
            let _ = reply.send(result);
        }
    }
}

/// The counter of the requests of the screen of the CDU.
///
/// The original asks the simulator for the screen with a running number, so
/// that every answer belongs to one request.
static PMDG_CDU_REQUEST_ID: AtomicU32 = AtomicU32::new(1);

/// Reads the screen of the CDU of the PMDG aircraft.
///
/// The original maps the area of client data of the screen, installs the
/// definition of the screen and asks the simulator for it.
fn read_pmdg_cdu_screen<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
) -> Result<crate::pmdg_cdu::PmdgCduScreen, String> {
    adapter
        .map_client_data_name_to_id(SCREEN_AREA_NAME, SCREEN_AREA_ID)
        .map_err(|error| error.to_string())?;
    adapter
        .add_to_client_data_definition(SCREEN_DEFINITION_ID, 0, CDU_SCREEN_SIZE)
        .map_err(|error| error.to_string())?;
    let request = ClientDataRequest {
        request_id: PMDG_CDU_REQUEST_ID.fetch_add(1, Ordering::Relaxed),
        client_data_id: SCREEN_AREA_ID,
        definition_id: SCREEN_DEFINITION_ID,
        period: ClientDataPeriod::Once,
        flags: ClientDataRequestFlag::Default,
        origin: 0,
        interval: 0,
        limit: 0,
    };
    let data = adapter
        .read_client_data(request, SCREEN_DEFINITION_ID, SCREEN_READ_TIMEOUT)
        .map_err(|error| match error {
            TransportError::Timeout { .. } => "PMDG FO CDU screen readback timed out.".to_owned(),
            other => other.to_string(),
        })?;
    decode_screen(&data)
}

/// Presses a key of the CDU of the PMDG aircraft.
///
/// The original maps the key of the CDU to the event of the simulator, adds
/// it to the group of the events of the aircraft and sends it twice: once to
/// press it and once to release it.
fn press_pmdg_cdu_key<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    route: &str,
    event_number: u32,
    delay_ms: u64,
) -> Result<(), String> {
    let client_event = adapter
        .map_profile_event(event_number)
        .map_err(|error| error.to_string())?;
    let notification_group = if route == PMDG_777_ROUTE {
        PMDG_777_EVENT_GROUP
    } else {
        PMDG_NG3_EVENT_GROUP
    };
    adapter
        .add_client_event_to_notification_group(notification_group, client_event, false)
        .map_err(|error| error.to_string())?;
    adapter
        .transmit_client_event(
            openefb_simconnect::adapter::OBJECT_ID_USER,
            client_event,
            CDU_KEY_PRESS,
            PMDG_NG3_EVENT_GROUP,
            EVENT_FLAG_GROUPID_IS_PRIORITY,
        )
        .map_err(|error| error.to_string())?;
    std::thread::sleep(Duration::from_millis(KEY_RELEASE_DELAY_MS));
    adapter
        .transmit_client_event(
            openefb_simconnect::adapter::OBJECT_ID_USER,
            client_event,
            CDU_KEY_RELEASE,
            PMDG_NG3_EVENT_GROUP,
            EVENT_FLAG_GROUPID_IS_PRIORITY,
        )
        .map_err(|error| error.to_string())?;
    std::thread::sleep(Duration::from_millis(delay_ms));
    Ok(())
}

/// Reads the unit of the weight of the PMDG aircraft.
///
/// The original asks the simulator for the data of the electronic flight bag
/// of the aircraft and waits a second and a half for the answer. It answers
/// nothing when the aircraft does not report the unit.
fn read_pmdg_weight_unit<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    route: &str,
) -> Result<Option<bool>, String> {
    let is_777 = route == PMDG_777_ROUTE;
    let (area_name, area_id, definition_id, offset, size, request_id) = if is_777 {
        (
            X777_DATA_NAME,
            X777_DATA_ID,
            X777_WEIGHT_DEFINITION,
            X777_WEIGHT_UNIT_OFFSET,
            X777_WEIGHT_UNIT_SIZE,
            X777_WEIGHT_UNIT_REQUEST,
        )
    } else {
        (
            NG3_DATA_NAME,
            NG3_DATA_ID,
            NG3_WEIGHT_DEFINITION,
            NG3_WEIGHT_UNIT_OFFSET,
            NG3_WEIGHT_UNIT_SIZE,
            NG3_WEIGHT_UNIT_REQUEST,
        )
    };
    adapter
        .map_client_data_name_to_id(area_name, area_id)
        .map_err(|error| error.to_string())?;
    adapter
        .add_to_client_data_definition(definition_id, offset, size)
        .map_err(|error| error.to_string())?;
    let request = ClientDataRequest {
        request_id,
        client_data_id: area_id,
        definition_id,
        period: ClientDataPeriod::Once,
        flags: ClientDataRequestFlag::Default,
        origin: 0,
        interval: 0,
        limit: 0,
    };
    match adapter.read_client_data(
        request,
        definition_id,
        Duration::from_millis(WEIGHT_UNIT_TIMEOUT_MS),
    ) {
        Ok(data) => Ok(if is_777 {
            decode_x777_weight_unit(&data)
        } else {
            decode_ng3_weight_unit(&data)
        }),
        Err(TransportError::Timeout { .. }) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Reads the parkings of an airport.
///
/// The original installs the definition of the airport and of its taxi
/// parkings once, asks the simulator for the airport and waits three
/// seconds for the answer.
fn read_native_airport_parkings<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    icao: &str,
) -> Result<Vec<crate::jetway::NativeParking>, String> {
    let definition_id = AIRPORT_PARKING_DEFINITION;
    for field in AIRPORT_PARKING_FIELDS {
        adapter
            .add_to_facility_definition(definition_id, field)
            .map_err(|error| error.to_string())?;
    }

    let items = adapter
        .read_airport_facility(
            definition_id,
            icao,
            "",
            openefb_simconnect::adapter::FACILITY_READ_TIMEOUT,
        )
        .map_err(|error| error.to_string())?;

    // The original reads the position of the airport out of the first item
    // and the parkings out of the items that follow it.
    let mut airport: Option<AirportFacility> = None;
    let mut parkings = Vec::new();
    for item in items {
        match FacilityDataType::from_native_value(item.facility_type) {
            FacilityDataType::Airport => {
                if airport.is_none() {
                    airport = Some(decode_airport_facility(&item.data));
                }
            }
            FacilityDataType::TaxiParking => {
                parkings.push((item.item_index, decode_taxi_parking_facility(&item.data)));
            }
            FacilityDataType::Other(_) => {}
        }
    }

    let Some(airport) = airport else {
        // The original answers with no parking when the simulator does not
        // report the airport.
        return Ok(Vec::new());
    };

    Ok(parkings
        .into_iter()
        .map(|(index, parking)| {
            crate::jetway::parking_from_facility(index as i32, &airport, &parking)
        })
        .collect())
}

/// Reads the jetways of an airport.
///
/// The original asks the simulator for the jetways of the stand of the
/// aircraft and waits three seconds for the answer.
fn read_native_jetways<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    airport_icao: &str,
    parking_indices: &[i32],
) -> Result<Vec<crate::jetway::NativeJetway>, String> {
    let jetways = adapter
        .read_jetway_data(
            airport_icao,
            parking_indices,
            openefb_simconnect::adapter::FACILITY_READ_TIMEOUT,
        )
        .map_err(|error| error.to_string())?;

    Ok(jetways
        .into_iter()
        .map(|jetway| crate::jetway::NativeJetway {
            airport_icao: jetway.airport_icao,
            parking_index: jetway.parking_index,
            latitude: jetway.position.latitude,
            longitude: jetway.position.longitude,
            altitude: jetway.position.altitude,
            pitch: f64::from(jetway.orientation.pitch),
            bank: f64::from(jetway.orientation.bank),
            heading: f64::from(jetway.orientation.heading),
            status: jetway.status,
            door: jetway.door,
            exit_door_relative_x: jetway.exit_door_relative_position.x,
            exit_door_relative_y: jetway.exit_door_relative_position.y,
            exit_door_relative_z: jetway.exit_door_relative_position.z,
            jetway_object_id: jetway.jetway_object_id,
            attached_object_id: jetway.attached_object_id,
        })
        .collect())
}

/// Moves the native jetway of the simulator.
///
/// The original maps the event of the jetway to the name `TOGGLE_JETWAY` and
/// sends it with the group of the PMDG events and the flag that makes the
/// group a priority.
fn toggle_native_jetway<T: SimConnectTransport>(adapter: &mut Adapter<T>) -> Result<(), String> {
    adapter
        .map_client_event_to_sim_event(TOGGLE_JETWAY_EVENT, TOGGLE_JETWAY_NAME)
        .map_err(|error| error.to_string())?;
    adapter
        .transmit_client_event(
            openefb_simconnect::adapter::OBJECT_ID_USER,
            TOGGLE_JETWAY_EVENT,
            0,
            PMDG_NG3_EVENT_GROUP,
            EVENT_FLAG_GROUPID_IS_PRIORITY,
        )
        .map_err(|error| error.to_string())
}

/// The definition of the airport and of its taxi parkings.
///
/// The original installs this definition once per session of the simulator.
const AIRPORT_PARKING_DEFINITION: u32 = 1_162_887_681;

/// The fields of the definition of the airport and of its taxi parkings.
///
/// The original opens the airport, names its position, opens the parkings
/// of the airport and names their fields.
const AIRPORT_PARKING_FIELDS: [&str; 15] = [
    "OPEN AIRPORT",
    "LATITUDE",
    "LONGITUDE",
    "ICAO",
    "OPEN TAXI_PARKING",
    "TYPE",
    "NAME",
    "SUFFIX",
    "NUMBER",
    "HEADING",
    "RADIUS",
    "BIAS_X",
    "BIAS_Z",
    "CLOSE TAXI_PARKING",
    "CLOSE AIRPORT",
];

/// The event of the simulator that moves the native jetway.
const TOGGLE_JETWAY_EVENT: u32 = 52;

/// The name of the event of the simulator that moves the native jetway.
const TOGGLE_JETWAY_NAME: &str = "TOGGLE_JETWAY";

/// The state that a request asks for.
///
/// The original names the state of the ground power unit in the message of
/// its errors.
fn requested_state(connected: bool) -> &'static str {
    if connected {
        "connect"
    } else {
        "disconnect"
    }
}

/// The answer of the connector when the CDU of the PMDG 737 cannot be read.
///
/// The original refuses every command of the CDU when the screen of the
/// aircraft does not broadcast its state.
fn pmdg_cdu_unavailable(item: &str) -> String {
    format!(
        "PMDG 737 FO CDU readback is required to {item}. Enable EnableCDUBroadcast.1=1 under [SDK] in the active PMDG options INI file, then reload/restart the aircraft."
    )
}

/// Operates a door of the aircraft.
///
/// The original sends the door command to the adapter of the route of the
/// aircraft. The port writes the doors that the simulator accepts as a
/// local variable or as an interactive point.
fn apply_door_command<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    route: &str,
    control: &crate::aircraft_ops::DoorControl,
    open: bool,
) -> Result<(), String> {
    match route {
        "msfs2024_native" => {
            let Some(point) = control.point_index else {
                return Err("The door has no interactive point.".to_owned());
            };
            adapter
                .set_interactive_point_goal(point, open)
                .map_err(|error| error.to_string())
        }
        "pmdg_737_lvar" => {
            let Some(event) = control.event else {
                return Err("The door has no event.".to_owned());
            };
            // The original maps the event of the profile to the name
            // `#<number>` and sends it with the group of the PMDG events.
            let client_event = adapter
                .map_profile_event(event)
                .map_err(|error| error.to_string())?;
            adapter
                .transmit_client_event(
                    openefb_simconnect::adapter::OBJECT_ID_USER,
                    client_event,
                    0,
                    PMDG_NG3_EVENT_GROUP,
                    EVENT_FLAG_GROUPID_IS_PRIORITY,
                )
                .map_err(|error| error.to_string())
        }
        "bbs_757_toggle" => adapter
            .set_local_variable(BBS_757_DOOR_VARIABLE, control.door_id as f64)
            .map_err(|error| error.to_string()),
        "tfdi_md11_lvars" => {
            let Some(name) = control.lvar.strip_prefix("L:MD11_EXT_DOOR_") else {
                return Err("Unrecognised TFDi MD-11 door LVAR.".to_owned());
            };
            let variable = format!("L:MD11_EXT_DOOR_CMD_{name}");
            adapter
                .set_local_variable(&variable, if open { 100.0 } else { 0.0 })
                .map_err(|error| error.to_string())
        }
        other => Err(format!(
            "Manual control is unavailable for this door route: {other}."
        )),
    }
}

/// The variable that toggles a door of the BlueBird 757.
const BBS_757_DOOR_VARIABLE: &str = "L:BBS_EFBX_SET_DOOR";

/// The group of the events of the PMDG aircraft.
const PMDG_NG3_EVENT_GROUP: u32 = 1;

/// The flag that makes the group of an event a priority.
const EVENT_FLAG_GROUPID_IS_PRIORITY: u32 = 1;

/// Receives the messages of the simulator and publishes the telemetry.
fn poll_once<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    store: &Arc<crate::sim_state::SimStateStore>,
    tracker: &Arc<crate::flight_tracker::FlightTracker>,
) -> Result<(), TransportError> {
    adapter.poll()?;

    // The original asks for the status and the fuel data on every poll.
    let _ = adapter.request_aircraft_status_once();
    let _ = adapter.request_fuel_capacity();
    let _ = adapter.request_fuel_level();

    let telemetry = adapter.telemetry();
    if telemetry.title != "None" {
        let state = state_from_telemetry(&telemetry);
        // The original hands every snapshot of the simulator to the tracker
        // of the flight of the pilot.
        tracker.observe(&state);
        store.publish(state);
    }
    Ok(())
}

/// Builds the server state from the telemetry of the adapter.
pub fn state_from_telemetry(telemetry: &Telemetry) -> SimState {
    let mut state = SimState {
        connected: telemetry.connected,
        running: telemetry.connected,
        updated_at: Some(SystemTime::now()),
        title: Some(telemetry.title.clone()),
        indicated_altitude_feet: telemetry.indicated_altitude,
        ..SimState::default()
    };

    state.location = Location {
        latitude: telemetry.latitude,
        longitude: telemetry.longitude,
        pressure: telemetry.pressure,
        visibility_m: telemetry.visibility_metres,
        heading: telemetry.heading,
        track: telemetry.track,
        speed: telemetry.speed,
        ground_speed: telemetry.ground_speed,
        magnetic_variation: telemetry.magnetic_variation,
        pitch: telemetry.pitch,
        roll: telemetry.roll,
        gross_weight: telemetry.gross_weight,
        fuel_on_board: telemetry.fuel_on_board,
        fuel_total_capacity_gallons: telemetry.fuel_total_capacity_gallons,
        empty_weight: telemetry.empty_weight,
        max_gross_weight: telemetry.max_gross_weight,
        centre_of_gravity_percent: telemetry.centre_of_gravity,
        centre_of_gravity_lateral: telemetry.centre_of_gravity_lateral,
        centre_of_gravity_forward_limit: telemetry.centre_of_gravity_forward_limit,
        centre_of_gravity_aft_limit: telemetry.centre_of_gravity_aft_limit,
        payload_station_count: telemetry.payload_station_count,
        payload_stations: telemetry
            .payload_stations
            .iter()
            .map(|station| PayloadStation {
                index: station.index,
                name: station.name.clone(),
                weight_pounds: station.weight_pounds,
            })
            .collect(),
        day: telemetry.day,
        time: telemetry.time,
        year: telemetry.year,
        above_ground_level: telemetry.above_ground_level,
        vertical_speed: telemetry.vertical_speed,
        heading_true: telemetry.heading_true,
        track_true: telemetry.track_true,
        gear: telemetry.gear,
        altitude_amsl: telemetry.altitude_amsl,
        on_ground: telemetry.on_ground,
        parking_brake_set: telemetry.parking_brake_set,
        simulation_rate: telemetry.simulation_rate,
        landing_rate: telemetry.landing_rate,
        engines_running: telemetry.engines_running.to_vec(),
        fuel_tanks: fuel_tanks(telemetry),
    };

    // The original keeps the wind and the position of the last touchdown out
    // of the payload of the simulator and reads them only for the landing
    // events of the flight.
    state.ambient_wind_direction_deg_true = telemetry.ambient_wind_direction_deg_true;
    state.ambient_wind_speed_kt = telemetry.ambient_wind_speed_kt;
    state.touchdown_latitude_deg = telemetry.touchdown_latitude_deg;
    state.touchdown_longitude_deg = telemetry.touchdown_longitude_deg;
    state.touchdown_normal_velocity_fps = telemetry.touchdown_normal_velocity_fps;

    state
}

/// Builds the fuel tanks of the aircraft from the telemetry.
///
/// The original reads the capacities and the levels of the eleven tanks in
/// two samples and keeps them in the static `Data.FuelTanksStatus`
/// dictionary. The port keeps the same order as the enumeration
/// `Data.FuelTank`.
fn fuel_tanks(telemetry: &Telemetry) -> Vec<crate::sim_state::FuelTank> {
    openefb_simconnect::definition::FUEL_TANKS
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let sample_index = openefb_simconnect::definition::FUEL_TANK_SAMPLE_ORDER
                .iter()
                .position(|tank| tank.eq_ignore_ascii_case(name))
                .unwrap_or(index);
            crate::sim_state::FuelTank {
                name: (*name).to_owned(),
                capacity_kg: telemetry.fuel_tank_capacities_kg[sample_index],
                level_kg: telemetry.fuel_tank_levels_kg[sample_index],
            }
        })
        .collect()
}

/// Sleeps, but stops early when the connector is asked to stop.
fn sleep(duration: Duration, stop: &AtomicBool) {
    let step = Duration::from_millis(100);
    let mut remaining = duration;
    while remaining > Duration::ZERO && !stop.load(Ordering::Acquire) {
        let wait = remaining.min(step);
        std::thread::sleep(wait);
        remaining -= wait;
    }
}

#[cfg(test)]
mod tests {
    use super::{is_simulator_process_running, state_from_telemetry};
    use openefb_simconnect::Telemetry;

    #[test]
    fn builds_the_server_state_from_the_telemetry() {
        let telemetry = Telemetry {
            connected: true,
            title: "PMDG 737".to_owned(),
            latitude: 51.5,
            longitude: -0.2,
            speed: 250.0,
            indicated_altitude: 10_000.0,
            engines_running: [true, true, false, false],
            ..Telemetry::default()
        };

        let state = state_from_telemetry(&telemetry);
        assert!(state.connected);
        assert!(state.running);
        assert_eq!(state.title.as_deref(), Some("PMDG 737"));
        assert_eq!(state.location.latitude, 51.5);
        assert_eq!(state.location.speed, 250.0);
        assert_eq!(state.indicated_altitude_feet, 10_000.0);
        assert_eq!(
            state.location.engines_running,
            vec![true, true, false, false]
        );
        assert!(state.updated_at.is_some());
    }

    #[test]
    fn reports_that_no_simulator_is_running() {
        // The test machine has no simulator, but the probe must not panic.
        let _ = is_simulator_process_running();
    }
}
