//! The bridge between the SimConnect adapter and the server.
//!
//! The original connector drives the SimConnect session from two loops: the
//! connection loop waits for the simulator and opens the session, the poll
//! loop receives the messages and asks for the data. This module runs the
//! same loop in a background thread and publishes the telemetry into the
//! store that the server serves.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use openefb_simconnect::lifecycle::{Lifecycle, RecoveryReason};
use openefb_simconnect::transport::{SimConnectTransport, TransportError};
use openefb_simconnect::{Adapter, Telemetry};

use crate::aircraft_ops::{AircraftCommand, AircraftCommandSender};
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
) -> (SimulatorHandle, AircraftCommandSender) {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let adapter = Adapter::with_lifecycle(transport, Arc::clone(&lifecycle));
    let (command_sender, command_receiver) = std::sync::mpsc::channel();

    let thread = std::thread::Builder::new()
        .name("openefb-simconnect".to_owned())
        .spawn(move || {
            run(adapter, store, thread_stop, command_receiver);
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
) {
    let mut consecutive_failures: u32 = 0;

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
            adapter.disconnect();
            if !simulator_running {
                consecutive_failures = 0;
                sleep(NO_SIMULATOR_POLL_INTERVAL, &stop);
                continue;
            }

            match adapter.connect() {
                Ok(()) => {
                    consecutive_failures = 0;
                    tracing::info!("the SimConnect session was established");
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

        if let Err(error) = poll_once(&mut adapter, &store) {
            tracing::warn!(%error, "the SimConnect poll failed");
            adapter.lifecycle().request_reconnect(
                adapter.lifecycle().session_number(),
                RecoveryReason::OperationTransportFailure,
            );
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
    }
}

/// Receives the messages of the simulator and publishes the telemetry.
fn poll_once<T: SimConnectTransport>(
    adapter: &mut Adapter<T>,
    store: &Arc<crate::sim_state::SimStateStore>,
) -> Result<(), TransportError> {
    adapter.poll()?;

    // The original asks for the status and the fuel data on every poll.
    let _ = adapter.request_aircraft_status_once();
    let _ = adapter.request_fuel_capacity();
    let _ = adapter.request_fuel_level();

    let telemetry = adapter.telemetry();
    if telemetry.title != "None" {
        store.publish(state_from_telemetry(&telemetry));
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
