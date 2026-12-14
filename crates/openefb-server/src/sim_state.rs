//! The live simulator snapshot that the connector publishes.
//!
//! The original connector keeps the simulator state in the static `Location`
//! and `Data` classes. The SimConnect adapter fills them and the frontend
//! reads them through `GET /efbx/simdata` and `GET /simdata/status`.
//!
//! This module owns the same state in one place. The simulator adapter
//! publishes a snapshot, the server serves it. The aircraft-profile and GSX
//! adapters fill the opaque sections of the payload when they are ported.

use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};

/// The window in which a snapshot is still considered fresh.
///
/// The original refuses a snapshot that is older than two seconds.
pub const FRESHNESS_WINDOW: Duration = Duration::from_secs(2);

/// The number of pounds in one kilogram.
const POUNDS_PER_KILOGRAM: f64 = 0.453_592_37;

/// The position, attitude and weight of the simulated aircraft.
///
/// The fields mirror the static `Location` class of the original connector.
#[derive(Debug, Clone)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    pub pressure: f64,
    pub visibility_m: Option<f64>,
    pub heading: f64,
    pub track: f64,
    pub speed: f64,
    pub ground_speed: f64,
    pub magnetic_variation: f64,
    pub pitch: f64,
    pub roll: f64,
    pub gross_weight: f64,
    pub fuel_on_board: f64,
    pub fuel_total_capacity_gallons: Option<f64>,
    pub empty_weight: f64,
    pub max_gross_weight: f64,
    pub centre_of_gravity_percent: f64,
    pub centre_of_gravity_lateral: f64,
    pub centre_of_gravity_forward_limit: f64,
    pub centre_of_gravity_aft_limit: f64,
    pub payload_station_count: f64,
    pub payload_stations: Vec<PayloadStation>,
    pub day: f64,
    pub time: f64,
    pub year: f64,
    pub above_ground_level: f64,
    pub vertical_speed: f64,
    pub heading_true: f64,
    pub track_true: f64,
    pub gear: f64,
    pub altitude_amsl: f64,
    pub on_ground: bool,
    pub parking_brake_set: bool,
    pub simulation_rate: f64,
    pub landing_rate: f64,
    pub engines_running: Vec<bool>,
    /// The fuel tanks of the aircraft.
    ///
    /// The original keeps the capacity and the level of every tank in the
    /// static `Data.FuelTanksStatus` dictionary. The connector reads them
    /// when it fills the tanks and when it reports the fuel order.
    pub fuel_tanks: Vec<FuelTank>,
}

impl Default for Location {
    /// The defaults of the static `Location` class of the original.
    fn default() -> Self {
        Self {
            latitude: 0.0,
            longitude: 0.0,
            pressure: 0.0,
            visibility_m: None,
            heading: 0.0,
            track: 0.0,
            speed: 0.0,
            ground_speed: 0.0,
            magnetic_variation: 0.0,
            pitch: 0.0,
            roll: 0.0,
            gross_weight: 0.0,
            fuel_on_board: 0.0,
            fuel_total_capacity_gallons: None,
            empty_weight: 0.0,
            max_gross_weight: 0.0,
            centre_of_gravity_percent: 0.0,
            centre_of_gravity_lateral: 0.0,
            centre_of_gravity_forward_limit: 0.0,
            centre_of_gravity_aft_limit: 0.0,
            payload_station_count: 0.0,
            payload_stations: Vec::new(),
            day: 0.0,
            time: 0.0,
            year: 0.0,
            above_ground_level: 0.0,
            vertical_speed: 0.0,
            heading_true: 0.0,
            track_true: 0.0,
            gear: 0.0,
            altitude_amsl: 0.0,
            on_ground: false,
            parking_brake_set: false,
            simulation_rate: 1.0,
            landing_rate: 0.0,
            engines_running: Vec::new(),
            fuel_tanks: Vec::new(),
        }
    }
}

/// One fuel tank of the simulated aircraft.
///
/// The fields mirror the `FuelStatus` class of the original connector. The
/// capacity and the level are in kilograms, because the original converts
/// the gallons of the simulator into kilograms.
#[derive(Debug, Clone, Default)]
pub struct FuelTank {
    /// The name of the tank, as the enumeration `Data.FuelTank` names it.
    pub name: String,
    /// The capacity of the tank in kilograms.
    pub capacity_kg: f64,
    /// The level of the tank in kilograms.
    pub level_kg: f64,
}

/// The title that the original reports before the simulator has sent one.
pub const UNKNOWN_TITLE: &str = "None";

impl Location {
    /// The simulation rate, with the fallback of the original.
    ///
    /// The original replaces a rate of zero or less with one.
    fn effective_sim_rate(&self) -> f64 {
        if self.simulation_rate > 0.0 {
            self.simulation_rate
        } else {
            1.0
        }
    }
}

/// One payload station of the simulated aircraft.
#[derive(Debug, Clone, Default)]
pub struct PayloadStation {
    pub index: i64,
    pub name: String,
    pub weight_pounds: f64,
}

impl PayloadStation {
    /// The weight of the station in kilograms.
    fn weight_kilograms(&self) -> f64 {
        round_to_even(self.weight_pounds * POUNDS_PER_KILOGRAM, 1)
    }
}

/// The live state of the simulator.
///
/// The opaque sections are filled by the aircraft-profile and GSX adapters.
/// They are `null` until an adapter publishes them.
#[derive(Debug, Clone)]
pub struct SimState {
    /// Whether the SimConnect session is established.
    pub connected: bool,
    /// Whether the simulator is running.
    pub running: bool,
    /// When the snapshot was taken.
    pub updated_at: Option<SystemTime>,
    /// The title of the loaded aircraft. It is `None` until the simulator
    /// reports one.
    pub title: Option<String>,
    /// The position, attitude and weight of the aircraft.
    pub location: Location,
    /// The indicated altitude in feet.
    pub indicated_altitude_feet: f64,
    /// The identity of the running simulator.
    pub simulator: Value,
    /// The identity of the loaded aircraft.
    pub aircraft_identity: Value,
    /// The folder of the loaded aircraft.
    pub aircraft_folder: Option<String>,
    /// The status of the matched aircraft profile.
    pub aircraft_profile: Value,
    /// The general section of the aircraft configuration file.
    pub aircraft_cfg_general: Value,
    /// The active GSX aircraft configuration.
    pub gsx_aircraft_config: Value,
    /// The GSX version snapshot.
    pub gsx_version: Value,
    /// The pending notifications.
    pub notifications: Value,
    /// The PMDG 737 cargo-hydraulic wait direction.
    pub pmdg737_main_cargo_hydraulic_wait_direction: Value,
    /// The unified door snapshot.
    pub doors: Value,
    /// The fueling status.
    pub fueling_status: Value,
    /// The final loadsheet.
    pub final_loadsheet: Value,
    /// The PMDG electrical power snapshot.
    pub pmdg_electrical_power: Value,
    /// The PMDG CDU connection snapshot.
    pub pmdg_cdu_connection: Value,
    /// The PMDG 737 aircraft variant snapshot.
    pub pmdg737: Value,
    /// The PMDG 737 connection snapshot.
    pub pmdg_connections: Value,
    /// The ground equipment connection snapshot.
    pub ground_equipment_connections: Value,
    /// The GSX local-variable snapshot.
    pub gsx_lvars: Value,
    /// The direction of the ambient wind in degrees.
    ///
    /// The original keeps the wind out of the payload of the simulator and
    /// reads it only for the landing events of the flight.
    pub ambient_wind_direction_deg_true: Option<f64>,
    /// The speed of the ambient wind in knots.
    pub ambient_wind_speed_kt: Option<f64>,
    /// The latitude of the last touchdown in degrees.
    pub touchdown_latitude_deg: Option<f64>,
    /// The longitude of the last touchdown in degrees.
    pub touchdown_longitude_deg: Option<f64>,
    /// The normal speed of the last touchdown in feet per second.
    pub touchdown_normal_velocity_fps: Option<f64>,
}

impl Default for SimState {
    /// The defaults of the static `Location` and `Data` classes.
    ///
    /// The original starts with the title `None`, no connection and a
    /// simulation time that was never taken.
    fn default() -> Self {
        Self {
            connected: false,
            running: false,
            updated_at: None,
            title: Some(UNKNOWN_TITLE.to_owned()),
            location: Location::default(),
            indicated_altitude_feet: 0.0,
            simulator: Value::Null,
            aircraft_identity: Value::Null,
            aircraft_folder: None,
            aircraft_profile: Value::Null,
            aircraft_cfg_general: Value::Null,
            gsx_aircraft_config: Value::Null,
            gsx_version: Value::Null,
            notifications: Value::Null,
            pmdg737_main_cargo_hydraulic_wait_direction: Value::Null,
            doors: Value::Null,
            fueling_status: Value::Null,
            final_loadsheet: Value::Null,
            pmdg_electrical_power: Value::Null,
            pmdg_cdu_connection: Value::Null,
            pmdg737: Value::Null,
            pmdg_connections: Value::Null,
            ground_equipment_connections: Value::Null,
            gsx_lvars: Value::Null,
            ambient_wind_direction_deg_true: None,
            ambient_wind_speed_kt: None,
            touchdown_latitude_deg: None,
            touchdown_longitude_deg: None,
            touchdown_normal_velocity_fps: None,
        }
    }
}

impl SimState {
    /// Whether the snapshot is still fresh.
    pub fn is_fresh(&self, now: SystemTime) -> bool {
        self.updated_at.is_some_and(|updated| {
            now.duration_since(updated)
                .map(|age| age <= FRESHNESS_WINDOW)
                .unwrap_or(false)
        })
    }
}

/// The simulator state that the server publishes.
///
/// The original keeps the simulator state in static fields, so the store
/// always holds a state. It starts with the defaults of the original and is
/// replaced whenever the simulator adapter publishes new telemetry.
#[derive(Clone)]
pub struct SimStateStore {
    state: Arc<RwLock<SimState>>,
}

impl Default for SimStateStore {
    fn default() -> Self {
        Self {
            state: Arc::new(RwLock::new(SimState::default())),
        }
    }
}

impl SimStateStore {
    /// Publishes a new snapshot.
    pub fn publish(&self, state: SimState) {
        if let Ok(mut published) = self.state.write() {
            *published = state;
        }
    }

    /// Removes the published snapshot.
    ///
    /// The original keeps the last aircraft title when the simulator
    /// disconnects. An adapter that models a disconnect should therefore
    /// publish a state without the running flag instead of clearing the
    /// store.
    pub fn clear(&self) {
        if let Ok(mut published) = self.state.write() {
            *published = SimState::default();
        }
    }

    /// The published snapshot.
    pub fn snapshot(&self) -> SimState {
        self.state
            .read()
            .map(|state| state.clone())
            .unwrap_or_default()
    }
}

/// Builds the body of `GET /efbx/simdata`.
///
/// The key names and their order match the payload of the original
/// connector.
pub fn sim_data_payload(state: &SimState) -> Value {
    let location = &state.location;
    let mut payload = Map::new();

    payload.insert(
        "Title".to_owned(),
        state
            .title
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    payload.insert("Simulator".to_owned(), state.simulator.clone());
    payload.insert(
        "AircraftFolder".to_owned(),
        state
            .aircraft_folder
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null),
    );
    payload.insert("AircraftProfile".to_owned(), state.aircraft_profile.clone());
    payload.insert(
        "AircraftIdentity".to_owned(),
        state.aircraft_identity.clone(),
    );
    payload.insert(
        "AircraftCfgGeneral".to_owned(),
        state.aircraft_cfg_general.clone(),
    );
    payload.insert(
        "GsxAircraftConfig".to_owned(),
        state.gsx_aircraft_config.clone(),
    );
    payload.insert("GsxVersion".to_owned(), state.gsx_version.clone());
    payload.insert("Notifications".to_owned(), state.notifications.clone());
    payload.insert(
        "Pmdg737MainCargoHydraulicWaitDirection".to_owned(),
        state.pmdg737_main_cargo_hydraulic_wait_direction.clone(),
    );
    payload.insert("Doors".to_owned(), state.doors.clone());
    payload.insert("DoorDiagnostics".to_owned(), state.doors.clone());
    payload.insert("Latitude".to_owned(), json!(location.latitude));
    payload.insert("Longitude".to_owned(), json!(location.longitude));
    payload.insert("VertSpeed".to_owned(), json!(location.vertical_speed));
    payload.insert("Heading".to_owned(), json!(location.heading));
    payload.insert("HeadingTrue".to_owned(), json!(location.heading_true));
    payload.insert("Track".to_owned(), json!(location.track));
    payload.insert("TrackTrue".to_owned(), json!(location.track_true));
    payload.insert("Pressure".to_owned(), json!(location.pressure));
    payload.insert(
        "VisibilityM".to_owned(),
        location
            .visibility_m
            .map(|value| json!(value))
            .unwrap_or(Value::Null),
    );
    payload.insert("Speed".to_owned(), json!(location.speed));
    payload.insert("GroundSpeed".to_owned(), json!(location.ground_speed));
    payload.insert("MagVar".to_owned(), json!(location.magnetic_variation));
    payload.insert("Pitch".to_owned(), json!(location.pitch));
    payload.insert("Roll".to_owned(), json!(location.roll));
    payload.insert("FOB".to_owned(), json!(location.fuel_on_board));
    payload.insert("GW".to_owned(), json!(location.gross_weight));
    payload.insert("WeightBalance".to_owned(), weight_balance_payload(location));
    payload.insert("AGL".to_owned(), json!(location.above_ground_level));
    payload.insert("Day".to_owned(), json!(location.day));
    payload.insert("Year".to_owned(), json!(location.year));
    payload.insert("ZuluTime".to_owned(), json!(location.time));
    payload.insert("GearPCT".to_owned(), json!(location.gear));
    payload.insert("AltitudeAMSL".to_owned(), json!(location.altitude_amsl));
    payload.insert(
        "IndicatedAltitude".to_owned(),
        json!(state.indicated_altitude_feet),
    );
    payload.insert("OnGround".to_owned(), json!(location.on_ground));
    payload.insert(
        "ParkingBrakeSet".to_owned(),
        json!(location.parking_brake_set),
    );

    let sim_rate = location.effective_sim_rate();
    payload.insert("SimRate".to_owned(), json!(round_to_even(sim_rate, 3)));
    payload.insert(
        "SimRateActive".to_owned(),
        json!((sim_rate - 1.0).abs() > 0.01),
    );
    payload.insert("EnginesRunning".to_owned(), json!(location.engines_running));
    payload.insert("FuelingStatus".to_owned(), state.fueling_status.clone());
    payload.insert("FinalLoadsheet".to_owned(), state.final_loadsheet.clone());
    payload.insert(
        "PmdgElectricalPower".to_owned(),
        state.pmdg_electrical_power.clone(),
    );
    payload.insert(
        "PmdgCduConnection".to_owned(),
        state.pmdg_cdu_connection.clone(),
    );
    payload.insert("Pmdg737".to_owned(), state.pmdg737.clone());
    payload.insert("PmdgConnections".to_owned(), state.pmdg_connections.clone());
    payload.insert(
        "GroundEquipmentConnections".to_owned(),
        state.ground_equipment_connections.clone(),
    );
    payload.insert("GsxLVars".to_owned(), state.gsx_lvars.clone());

    Value::Object(payload)
}

/// Builds the weight balance section of the simulator payload.
fn weight_balance_payload(location: &Location) -> Value {
    let stations: Vec<Value> = location
        .payload_stations
        .iter()
        .map(|station| {
            json!({
                "Index": station.index,
                "Name": station.name,
                "WeightLb": station.weight_pounds,
                "WeightKg": station.weight_kilograms(),
            })
        })
        .collect();

    json!({
        "GrossWeightLb": round_to_even(location.gross_weight, 1),
        "GrossWeightKg": round_to_even(location.gross_weight * POUNDS_PER_KILOGRAM, 1),
        "FuelOnBoardLb": round_to_even(location.fuel_on_board, 1),
        "FuelOnBoardKg": round_to_even(location.fuel_on_board * POUNDS_PER_KILOGRAM, 1),
        "FuelTotalCapacityGal": location.fuel_total_capacity_gallons,
        "ZeroFuelWeightLb": round_to_even(location.gross_weight - location.fuel_on_board, 1),
        "ZeroFuelWeightKg": round_to_even((location.gross_weight - location.fuel_on_board) * POUNDS_PER_KILOGRAM, 1),
        "EmptyWeightLb": round_to_even(location.empty_weight, 1),
        "EmptyWeightKg": round_to_even(location.empty_weight * POUNDS_PER_KILOGRAM, 1),
        "MaxGrossWeightLb": round_to_even(location.max_gross_weight, 1),
        "MaxGrossWeightKg": round_to_even(location.max_gross_weight * POUNDS_PER_KILOGRAM, 1),
        "CgPercent": round_to_even(location.centre_of_gravity_percent * 100.0, 2),
        "CgPercentRaw": location.centre_of_gravity_percent,
        "CgPercentLateral": round_to_even(location.centre_of_gravity_lateral * 100.0, 2),
        "CgPercentLateralRaw": location.centre_of_gravity_lateral,
        "CgFwdLimit": round_to_even(location.centre_of_gravity_forward_limit * 100.0, 2),
        "CgFwdLimitRaw": location.centre_of_gravity_forward_limit,
        "CgAftLimit": round_to_even(location.centre_of_gravity_aft_limit * 100.0, 2),
        "CgAftLimitRaw": location.centre_of_gravity_aft_limit,
        "PayloadStationCount": location.payload_station_count,
        "PayloadStations": stations,
    })
}

/// Builds the body of `GET /simdata/status`.
///
/// The key names and their order match the payload of the original
/// connector.
pub fn sim_status_payload(inputs: &SimStatusInputs) -> Value {
    let latitude = round_to_even(inputs.latitude, 2);
    let longitude = round_to_even(inputs.longitude, 3);
    let zero_origin = latitude == 0.0 && (longitude == 0.0 || longitude == 90.0);
    let low_altitude = inputs.altitude_amsl < -1000.0;
    let loaded_in = inputs.sim_connected && !zero_origin && !low_altitude;

    json!({
        "userGroup": inputs.user_group,
        "isPremium": inputs.is_premium,
        "isFounder": inputs.is_founder,
        "gsxRemoteRunning": inputs.gsx_remote_running,
        "gsxRemoteAvailable": inputs.gsx_remote_available,
        "gsxRemoteV2Connected": inputs.gsx_remote_v2_connected,
        "gsxRemoteV2Running": inputs.gsx_remote_v2_running,
        "gsxRemoteV2Available": inputs.gsx_remote_v2_available,
        "gsxRemoteV2Port": inputs.gsx_remote_v2_port,
        "couatlRunning": inputs.couatl_running,
        "couatlAddonsiniExists": inputs.couatl_addons_ini_exists,
        "UiVerbosityIs2": inputs.couatl_ui_verbosity_is_2,
        "couatlRemoteServerPort": inputs.couatl_remote_server_port,
        "couatlRemoteServerPortFound": inputs.couatl_remote_server_port_found,
        "flightSimulator2024Running": inputs.flight_simulator_2024_running,
        "flightSimulator2020Running": inputs.flight_simulator_2020_running,
        "anyFlightSimulatorRunning": inputs.any_flight_simulator_running,
        "flightSimulatorWindow": inputs.flight_simulator_window.clone(),
        "flightSimulatorWindowMinimized": inputs.flight_simulator_window_minimized,
        "simConnected": inputs.sim_connected,
        "loadedIn": loaded_in,
        "couatlStarted": inputs.couatl_started,
        "menuOpen": inputs.menu_open,
    })
}

/// The account facts that the simulator status reports.
///
/// The original keeps the user group, the premium flag and the founder flag
/// in static fields of the connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountStatus {
    /// The user group of the account: `0`, `1`, `2` or `3`.
    pub user_group: i64,
    /// Whether the account has a premium subscription.
    pub is_premium: bool,
    /// Whether the account is a founder account.
    pub is_founder: bool,
}

impl Default for AccountStatus {
    /// The defaults of the original connector.
    fn default() -> Self {
        Self {
            user_group: -1,
            is_premium: false,
            is_founder: false,
        }
    }
}

/// The inputs of the simulator status payload.
///
/// The original reads them from the SimConnect session, the GSX remote API,
/// the Couatl addons file and the running processes.
#[derive(Debug, Clone)]
pub struct SimStatusInputs {
    pub user_group: i64,
    pub is_premium: bool,
    pub is_founder: bool,
    pub gsx_remote_running: bool,
    pub gsx_remote_available: bool,
    pub gsx_remote_v2_connected: bool,
    pub gsx_remote_v2_running: bool,
    pub gsx_remote_v2_available: bool,
    pub gsx_remote_v2_port: i64,
    pub couatl_running: bool,
    pub couatl_addons_ini_exists: bool,
    pub couatl_ui_verbosity_is_2: bool,
    pub couatl_remote_server_port: i64,
    pub couatl_remote_server_port_found: bool,
    pub flight_simulator_2024_running: bool,
    pub flight_simulator_2020_running: bool,
    pub any_flight_simulator_running: bool,
    pub flight_simulator_window: Value,
    pub flight_simulator_window_minimized: bool,
    pub sim_connected: bool,
    pub couatl_started: bool,
    pub menu_open: bool,
    pub latitude: f64,
    pub longitude: f64,
    pub altitude_amsl: f64,
}

impl Default for SimStatusInputs {
    /// The defaults of the original connector.
    ///
    /// The original keeps the user group in a static field that starts at
    /// `-1` and only changes when the version check reports one.
    fn default() -> Self {
        Self {
            user_group: -1,
            is_premium: false,
            is_founder: false,
            gsx_remote_running: false,
            gsx_remote_available: false,
            gsx_remote_v2_connected: false,
            gsx_remote_v2_running: false,
            gsx_remote_v2_available: false,
            gsx_remote_v2_port: 0,
            couatl_running: false,
            couatl_addons_ini_exists: false,
            couatl_ui_verbosity_is_2: false,
            couatl_remote_server_port: 8744,
            couatl_remote_server_port_found: false,
            flight_simulator_2024_running: false,
            flight_simulator_2020_running: false,
            any_flight_simulator_running: false,
            flight_simulator_window: Value::Null,
            flight_simulator_window_minimized: false,
            sim_connected: false,
            couatl_started: false,
            menu_open: false,
            latitude: 0.0,
            longitude: 0.0,
            altitude_amsl: 0.0,
        }
    }
}

/// Rounds a value the way .NET's `Math.Round` does.
///
/// The original rounds the weight balance with `Math.Round`, which uses the
/// midpoint-to-even rule. Rust's `round` rounds halfway cases away from
/// zero, so the midpoint is resolved here explicitly.
pub fn round_to_even(value: f64, digits: u32) -> f64 {
    if !value.is_finite() {
        return value;
    }

    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    if !scaled.is_finite() {
        return value;
    }

    let floor = scaled.floor();
    let fraction = scaled - floor;
    let midpoint = (fraction - 0.5).abs() <= f64::EPSILON * scaled.abs().max(1.0);
    let rounded = if midpoint {
        // An exact midpoint is resolved towards the even neighbour.
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        scaled.round()
    };

    rounded / factor
}

#[cfg(test)]
mod tests {
    use super::{
        round_to_even, sim_data_payload, sim_status_payload, Location, PayloadStation, SimState,
        SimStateStore,
    };
    use serde_json::json;
    use std::time::{Duration, SystemTime};

    #[test]
    fn rounds_midpoints_towards_the_even_neighbour() {
        assert_eq!(round_to_even(2.5, 0), 2.0);
        assert_eq!(round_to_even(3.5, 0), 4.0);
        assert_eq!(round_to_even(-2.5, 0), -2.0);
        assert_eq!(round_to_even(-3.5, 0), -4.0);
        assert_eq!(round_to_even(1.25, 1), 1.2);
        assert_eq!(round_to_even(1.35, 1), 1.4);
        assert_eq!(round_to_even(1.005, 2), 1.0);
        assert_eq!(round_to_even(1.015, 2), 1.02);
        assert_eq!(round_to_even(123.456, 1), 123.5);
    }

    #[test]
    fn reports_a_fresh_snapshot_only_within_the_window() {
        let now = SystemTime::now();
        let mut state = SimState::default();
        assert!(!state.is_fresh(now));
        state.updated_at = Some(now - Duration::from_secs(1));
        assert!(state.is_fresh(now));
        state.updated_at = Some(now - Duration::from_secs(3));
        assert!(!state.is_fresh(now));
    }

    #[test]
    fn publishes_and_clears_the_snapshot() {
        let store = SimStateStore::default();
        assert_eq!(store.snapshot().title, Some("None".to_owned()));
        store.publish(SimState {
            title: Some("A320".to_owned()),
            ..SimState::default()
        });
        assert_eq!(store.snapshot().title, Some("A320".to_owned()));
        store.clear();
        assert_eq!(store.snapshot().title, Some("None".to_owned()));
    }

    #[test]
    fn builds_the_simulator_payload_with_the_original_keys() {
        let state = SimState {
            connected: true,
            running: true,
            updated_at: Some(SystemTime::now()),
            title: Some("A320".to_owned()),
            aircraft_folder: Some("Airbus A320".to_owned()),
            indicated_altitude_feet: 12_345.0,
            location: Location {
                latitude: 51.4,
                longitude: -0.19,
                gross_weight: 120_000.0,
                fuel_on_board: 20_000.0,
                empty_weight: 90_000.0,
                max_gross_weight: 150_000.0,
                centre_of_gravity_percent: 0.25,
                centre_of_gravity_lateral: 0.01,
                centre_of_gravity_forward_limit: 0.15,
                centre_of_gravity_aft_limit: 0.35,
                payload_station_count: 2.0,
                payload_stations: vec![PayloadStation {
                    index: 1,
                    name: "FWD HOLD".to_owned(),
                    weight_pounds: 1_000.0,
                }],
                engines_running: vec![true, false],
                simulation_rate: 1.0,
                ..Location::default()
            },
            ..SimState::default()
        };

        let payload = sim_data_payload(&state);

        assert_eq!(payload["Title"], json!("A320"));
        assert_eq!(payload["AircraftFolder"], json!("Airbus A320"));
        assert_eq!(payload["Latitude"], json!(51.4));
        assert_eq!(payload["EnginesRunning"], json!([true, false]));
        assert_eq!(payload["SimRate"], json!(1.0));
        assert_eq!(payload["SimRateActive"], json!(false));
        assert_eq!(payload["WeightBalance"]["GrossWeightLb"], json!(120000.0));
        assert_eq!(payload["WeightBalance"]["GrossWeightKg"], json!(54431.1));
        assert_eq!(
            payload["WeightBalance"]["ZeroFuelWeightLb"],
            json!(100000.0)
        );
        assert_eq!(payload["WeightBalance"]["CgPercent"], json!(25.0));
        assert_eq!(payload["WeightBalance"]["CgPercentRaw"], json!(0.25));
        assert_eq!(payload["WeightBalance"]["PayloadStationCount"], json!(2.0));
        assert_eq!(
            payload["WeightBalance"]["PayloadStations"][0]["Name"],
            json!("FWD HOLD")
        );
        assert_eq!(
            payload["WeightBalance"]["PayloadStations"][0]["WeightKg"],
            json!(453.6)
        );
        assert_eq!(payload["IndicatedAltitude"], json!(12345.0));
        assert_eq!(payload["Doors"], json!(null));
    }

    #[test]
    fn reports_a_missing_title_as_null() {
        let payload = sim_data_payload(&SimState {
            title: None,
            ..SimState::default()
        });
        assert_eq!(payload["Title"], json!(null));
        assert_eq!(payload["AircraftFolder"], json!(null));
        assert_eq!(payload["VisibilityM"], json!(null));
        assert_eq!(payload["FuelTotalCapacityGal"], json!(null));
    }

    #[test]
    fn reports_the_loaded_in_state_of_the_simulator() {
        let mut inputs = super::SimStatusInputs {
            sim_connected: true,
            latitude: 51.4,
            longitude: -0.19,
            altitude_amsl: 10_000.0,
            ..super::SimStatusInputs::default()
        };
        let payload = sim_status_payload(&inputs);
        assert_eq!(payload["loadedIn"], json!(true));
        assert_eq!(payload["simConnected"], json!(true));

        // The origin of the world is not a loaded-in position.
        inputs.latitude = 0.0;
        inputs.longitude = 0.0;
        assert_eq!(sim_status_payload(&inputs)["loadedIn"], json!(false));

        // A negative altitude below a thousand feet is not a loaded-in
        // position either.
        inputs.latitude = 51.4;
        inputs.longitude = -0.19;
        inputs.altitude_amsl = -2000.0;
        assert_eq!(sim_status_payload(&inputs)["loadedIn"], json!(false));
    }
}
