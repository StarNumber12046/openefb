//! The seam between the fuel and payload routes and the simulator.
//!
//! The original connector writes the fuel and the payload through the
//! SimConnect session that its connection loop owns. The routes themselves
//! only need to read the state of the aircraft and to ask for a write, so
//! the port puts that behind this seam.
//!
//! The seam keeps the routes testable: a test can answer with a fake
//! aircraft instead of a running simulator.

use std::future::Future;
use std::sync::Arc;

use tokio::sync::oneshot;

use openefb_simconnect::transport::CommBusBroadcast;

use crate::jetway::{NativeJetway, NativeParking};
use crate::pmdg_cdu::PmdgCduScreen;
use crate::sim_state::SimStateStore;

pub use crate::aircraft_profiles::DoorControl;
pub use crate::fuel_core::FuelTankStatus;

/// The number of pounds in one kilogram.
pub const POUNDS_PER_KILOGRAM: f64 = 0.453_592_37;

/// The future of an operation on the aircraft.
pub type AircraftFuture<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One payload station of the aircraft.
///
/// The original keeps the stations in the static `Location.PayloadStations`
/// list. The weight is in kilograms, because the routes work in kilograms.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadStationInfo {
    /// The index of the station.
    pub index: i64,
    /// The name of the station.
    pub name: String,
    /// The weight of the station in kilograms.
    pub weight_kg: f64,
}

/// A command that the routes send to the thread of the simulator.
///
/// The thread that owns the SimConnect session is the only thread that may
/// write to it, so the routes hand their commands over to it.
#[derive(Debug)]
pub enum AircraftCommand {
    /// Writes the level of a fuel tank.
    SetFuelTank {
        /// The name of the tank.
        tank: String,
        /// The level of the tank in kilograms.
        level_kg: f64,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Writes the weight of a payload station.
    SetPayloadStation {
        /// The index of the station.
        index: i64,
        /// The weight of the station in kilograms.
        weight_kg: f64,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Writes a local variable of the simulator.
    SetLocalVariable {
        /// The name of the variable.
        name: String,
        /// The value of the variable.
        value: f64,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Reads a local variable of the simulator.
    ///
    /// The original reads the register of the fuel of the electronic flight
    /// bag of the TFDi MD-11, before it writes the fuel into the tanks of
    /// the aircraft.
    ReadLocalVariable {
        /// The name of the variable.
        name: String,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<f64, String>>,
    },
    /// Sends an event of the simulator.
    ///
    /// The original maps an event of the connector to the name of an event
    /// of the simulator and sends it with the data of the event and the
    /// group of the aircraft.
    SendSimEvent {
        /// The identifier of the event of the connector.
        event_id: u32,
        /// The name of the event of the simulator.
        name: String,
        /// The data of the event.
        data: u32,
        /// The group of the event.
        group_id: u32,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Sends an event into the CommBus of the simulator.
    ///
    /// The original writes the fuel of the iniBuilds A380 and the fuel of the
    /// iniBuilds A220 into the CommBus of the simulator.
    CallCommBusEvent {
        /// The name of the event.
        event_name: String,
        /// The place where the simulator broadcasts the event.
        broadcast: CommBusBroadcast,
        /// The payload of the event.
        data: Vec<u8>,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Operates a door of the aircraft.
    SetDoor {
        /// The route of the door adapter of the aircraft.
        route: String,
        /// The door to operate.
        control: DoorControl,
        /// Whether the door should be open.
        open: bool,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Releases the stairs or the loader of the PMDG 737.
    ReleaseExternalEquipment {
        /// The item that the request names.
        equipment: String,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Switches the ground power unit through the CDU of the PMDG 737.
    SetPmdgGpu {
        /// Whether the unit should be connected.
        connected: bool,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Switches the ground power unit through the flight bag of the iFly.
    SetIflyGpu {
        /// Whether the unit should be connected.
        connected: bool,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Reads the screen of the CDU of the PMDG aircraft.
    ///
    /// The original reads the screen of the CDU of the PMDG 737 over the
    /// client data of the simulator.
    ReadPmdgCduScreen {
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<PmdgCduScreen, String>>,
    },
    /// Presses a key of the CDU of the PMDG aircraft.
    ///
    /// The original sends the key twice, once to press it and once to release
    /// it, and it adds the key to the group of the events of the aircraft.
    PressPmdgCduKey {
        /// The route of the aircraft.
        route: String,
        /// The number of the event of the simulator.
        event_number: u32,
        /// The delay after the release of the key.
        delay_ms: u64,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// Reads the unit of the weight of the PMDG aircraft.
    ///
    /// The original reads the unit of the weight of the aircraft out of the
    /// data of its electronic flight bag.
    ReadPmdgWeightUnit {
        /// The route of the aircraft.
        route: String,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<Option<bool>, String>>,
    },
    /// Reads the parkings of an airport.
    ///
    /// The original reads the facilities of the simulator, so that it can
    /// find the stand of the aircraft.
    ReadNativeAirportParkings {
        /// The identifier of the airport.
        icao: String,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<Vec<NativeParking>, String>>,
    },
    /// Reads the jetways of an airport.
    ///
    /// The original reads the jetway data of the simulator for the stand of
    /// the aircraft.
    ReadNativeJetways {
        /// The identifier of the airport.
        airport_icao: String,
        /// The indexes of the parkings of the jetways.
        parking_indices: Vec<i32>,
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<Vec<NativeJetway>, String>>,
    },
    /// Moves the native jetway of the simulator.
    ///
    /// The original sends the event `TOGGLE_JETWAY` to the simulator.
    ToggleNativeJetway {
        /// The answer of the simulator thread.
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/// The sender of the commands of the aircraft.
#[derive(Clone)]
pub struct AircraftCommandSender {
    inner: std::sync::mpsc::Sender<AircraftCommand>,
}

impl AircraftCommandSender {
    /// Builds a sender over a channel.
    pub fn new(inner: std::sync::mpsc::Sender<AircraftCommand>) -> Self {
        Self { inner }
    }

    /// Sends one command to the simulator thread.
    pub fn send(&self, command: AircraftCommand) -> Result<(), String> {
        self.inner
            .send(command)
            .map_err(|_| "The simulator connection is closed.".to_owned())
    }
}

/// The slot that holds the channel of the simulator.
///
/// The original opens the SimConnect session after it starts, so the
/// channel only exists once the simulator thread was started.
pub type AircraftCommandSlot = Arc<std::sync::RwLock<Option<AircraftCommandSender>>>;

/// Builds the slot of the channel of the simulator.
pub fn command_slot() -> AircraftCommandSlot {
    Arc::new(std::sync::RwLock::new(None))
}

/// The slot that holds the operations on the aircraft.
///
/// The original starts the simulator after it opens its server, so the
/// routes find their operations in this slot.
#[derive(Clone, Default)]
pub struct AircraftOpsSlot {
    inner: Arc<std::sync::RwLock<Option<Arc<dyn AircraftOps>>>>,
}

impl AircraftOpsSlot {
    /// Builds an empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts the operations into the slot.
    pub fn set(&self, ops: Arc<dyn AircraftOps>) {
        if let Ok(mut configured) = self.inner.write() {
            *configured = Some(ops);
        }
    }

    /// The operations of the slot.
    pub fn get(&self) -> Option<Arc<dyn AircraftOps>> {
        self.inner.read().ok().and_then(|ops| ops.clone())
    }
}

/// The operations that the fuel and payload routes need.
pub trait AircraftOps: Send + Sync {
    /// The title of the loaded aircraft.
    fn aircraft_title(&self) -> String;

    /// Whether the simulator is connected.
    fn connected(&self) -> bool;

    /// Whether the aircraft stands still.
    ///
    /// The original only drives the CDU of the PMDG aircraft while the
    /// aircraft stands on the ground and moves slower than two knots.
    fn stationary(&self) -> bool;

    /// The fuel tanks of the aircraft.
    fn fuel_tanks(&self) -> Vec<FuelTankStatus>;

    /// The payload stations of the aircraft.
    fn payload_stations(&self) -> Vec<PayloadStationInfo>;

    /// The empty weight of the aircraft in kilograms.
    fn empty_weight_kg(&self) -> f64;

    /// The weight of the passengers and the cargo on board in kilograms.
    fn payload_kg(&self) -> f64;

    /// Writes the level of a fuel tank.
    fn set_fuel_tank_level_kg<'a>(
        &'a self,
        tank: &'a str,
        level_kg: f64,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Writes the weight of a payload station.
    fn set_payload_station_weight_kg<'a>(
        &'a self,
        index: i64,
        weight_kg: f64,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Writes a local variable of the simulator.
    ///
    /// The original writes the variables of the ground equipment with the
    /// name of the variable itself.
    fn set_local_variable<'a>(
        &'a self,
        name: &'a str,
        value: f64,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Reads a local variable of the simulator.
    ///
    /// The original reads the register of the fuel of the electronic flight
    /// bag of the TFDi MD-11 this way, before it writes the fuel into the
    /// tanks of the aircraft.
    fn read_local_variable<'a>(&'a self, name: &'a str) -> AircraftFuture<'a, Result<f64, String>>;

    /// Sends an event of the simulator.
    ///
    /// The original sends the events of the aircraft with the identifier of
    /// the event of the connector, the name of the event of the simulator,
    /// the data of the event and the group of the aircraft.
    fn send_sim_event<'a>(
        &'a self,
        event_id: u32,
        name: &'a str,
        data: u32,
        group_id: u32,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Sends an event into the CommBus of the simulator.
    ///
    /// The original writes the fuel of the iniBuilds A380 and the fuel of the
    /// iniBuilds A220 into the CommBus of the simulator.
    fn call_comm_bus_event<'a>(
        &'a self,
        event_name: &'a str,
        broadcast: CommBusBroadcast,
        data: &'a [u8],
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Operates a door of the aircraft.
    ///
    /// The original sends the door command to the thread that owns the
    /// SimConnect session, because the adapter of the aircraft needs the
    /// session to write the door.
    fn set_door_state<'a>(
        &'a self,
        route: &'a str,
        control: &'a DoorControl,
        open: bool,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Releases the stairs or the loader of the PMDG 737.
    ///
    /// The original drives the CDU of the aircraft to release the item and
    /// waits for the confirmation of the simulator.
    fn release_external_equipment<'a>(
        &'a self,
        equipment: &'a str,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Switches the ground power unit through the CDU of the PMDG 737.
    fn set_pmdg_gpu<'a>(&'a self, connected: bool) -> AircraftFuture<'a, Result<(), String>>;

    /// Switches the ground power unit through the flight bag of the iFly.
    fn set_ifly_gpu<'a>(&'a self, connected: bool) -> AircraftFuture<'a, Result<(), String>>;

    /// Reads the screen of the CDU of the PMDG aircraft.
    ///
    /// The original reads the screen of the CDU of the PMDG 737 over the
    /// client data of the simulator and refuses to send a key to an aircraft
    /// that does not report its screen.
    fn read_pmdg_cdu_screen<'a>(&'a self) -> AircraftFuture<'a, Result<PmdgCduScreen, String>>;

    /// Presses a key of the CDU of the PMDG aircraft.
    ///
    /// The original sends the key twice, once to press it and once to release
    /// it, and it adds the key to the group of the events of the aircraft.
    fn press_pmdg_cdu_key<'a>(
        &'a self,
        route: &'a str,
        event_number: u32,
        delay_ms: u64,
    ) -> AircraftFuture<'a, Result<(), String>>;

    /// Reads the unit of the weight of the PMDG aircraft.
    ///
    /// The original reads the unit of the weight of the aircraft out of the
    /// data of its electronic flight bag. It answers `None` when the
    /// aircraft does not report the unit.
    fn read_pmdg_weight_unit<'a>(
        &'a self,
        route: &'a str,
    ) -> AircraftFuture<'a, Result<Option<bool>, String>>;

    /// Reads the parkings of an airport.
    ///
    /// The original reads the facilities of the simulator, so that it can
    /// find the stand of the aircraft.
    fn native_airport_parkings<'a>(
        &'a self,
        icao: &'a str,
    ) -> AircraftFuture<'a, Result<Vec<NativeParking>, String>>;

    /// Reads the jetways of an airport.
    ///
    /// The original asks the simulator for the jetways of the stand of the
    /// aircraft. An empty list of indexes asks for every jetway of the
    /// airport.
    fn native_jetways<'a>(
        &'a self,
        airport_icao: &'a str,
        parking_indices: &'a [i32],
    ) -> AircraftFuture<'a, Result<Vec<NativeJetway>, String>>;

    /// Moves the native jetway of the simulator.
    ///
    /// The original sends the event `TOGGLE_JETWAY` to the simulator.
    fn toggle_native_jetway<'a>(&'a self) -> AircraftFuture<'a, Result<(), String>>;
}

/// The operations that read the state of the simulator and write to it.
///
/// The state is published by the simulator thread into the store, and the
/// writes travel back to that thread through the command channel.
pub struct SimulatorAircraftOps {
    state: Arc<SimStateStore>,
    commands: AircraftCommandSlot,
}

impl SimulatorAircraftOps {
    /// Builds the operations around a store and the channel of the
    /// simulator.
    pub fn new(state: Arc<SimStateStore>, commands: AircraftCommandSlot) -> Self {
        Self { state, commands }
    }

    /// The channel of the simulator.
    fn commands(&self) -> Option<AircraftCommandSender> {
        self.commands
            .read()
            .ok()
            .and_then(|commands| commands.clone())
    }
}

impl AircraftOps for SimulatorAircraftOps {
    fn aircraft_title(&self) -> String {
        self.state
            .snapshot()
            .title
            .unwrap_or_else(|| crate::sim_state::UNKNOWN_TITLE.to_owned())
    }

    fn connected(&self) -> bool {
        self.state.snapshot().connected
    }

    fn stationary(&self) -> bool {
        // The original only drives the CDU of the PMDG aircraft while the
        // simulator runs, the aircraft stands on the ground and it moves
        // slower than two knots.
        let snapshot = self.state.snapshot();
        snapshot.connected
            && snapshot.running
            && snapshot.location.on_ground
            && snapshot.location.ground_speed.is_finite()
            && snapshot.location.ground_speed.abs() < 2.0
    }

    fn fuel_tanks(&self) -> Vec<FuelTankStatus> {
        let snapshot = self.state.snapshot();
        let tanks = &snapshot.location.fuel_tanks;
        if !tanks.is_empty() {
            return tanks
                .iter()
                .map(|tank| FuelTankStatus {
                    name: openefb_simconnect::definition::FUEL_TANKS
                        .iter()
                        .find(|name| name.eq_ignore_ascii_case(&tank.name))
                        .copied()
                        .unwrap_or("LEFT"),
                    capacity_kg: tank.capacity_kg,
                    level_kg: tank.level_kg,
                })
                .collect();
        }
        // The original keeps the eleven tanks of the enumeration, even
        // before the simulator reported their capacities.
        openefb_simconnect::definition::FUEL_TANKS
            .iter()
            .map(|name| FuelTankStatus {
                name,
                capacity_kg: 0.0,
                level_kg: 0.0,
            })
            .collect()
    }

    fn payload_stations(&self) -> Vec<PayloadStationInfo> {
        self.state
            .snapshot()
            .location
            .payload_stations
            .iter()
            .map(|station| PayloadStationInfo {
                index: station.index,
                name: station.name.clone(),
                weight_kg: station.weight_pounds * POUNDS_PER_KILOGRAM,
            })
            .collect()
    }

    fn empty_weight_kg(&self) -> f64 {
        self.state.snapshot().location.empty_weight * POUNDS_PER_KILOGRAM
    }

    fn payload_kg(&self) -> f64 {
        self.payload_stations()
            .iter()
            .map(|station| station.weight_kg.max(0.0))
            .sum()
    }

    fn set_fuel_tank_level_kg<'a>(
        &'a self,
        tank: &'a str,
        level_kg: f64,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetFuelTank {
                tank: tank.to_owned(),
                level_kg,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn set_payload_station_weight_kg<'a>(
        &'a self,
        index: i64,
        weight_kg: f64,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetPayloadStation {
                index,
                weight_kg,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn set_local_variable<'a>(
        &'a self,
        name: &'a str,
        value: f64,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetLocalVariable {
                name: name.to_owned(),
                value,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn read_local_variable<'a>(&'a self, name: &'a str) -> AircraftFuture<'a, Result<f64, String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReadLocalVariable {
                name: name.to_owned(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn send_sim_event<'a>(
        &'a self,
        event_id: u32,
        name: &'a str,
        data: u32,
        group_id: u32,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SendSimEvent {
                event_id,
                name: name.to_owned(),
                data,
                group_id,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn call_comm_bus_event<'a>(
        &'a self,
        event_name: &'a str,
        broadcast: CommBusBroadcast,
        data: &'a [u8],
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::CallCommBusEvent {
                event_name: event_name.to_owned(),
                broadcast,
                data: data.to_vec(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn set_door_state<'a>(
        &'a self,
        route: &'a str,
        control: &'a DoorControl,
        open: bool,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetDoor {
                route: route.to_owned(),
                control: control.clone(),
                open,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn release_external_equipment<'a>(
        &'a self,
        equipment: &'a str,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReleaseExternalEquipment {
                equipment: equipment.to_owned(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn set_pmdg_gpu<'a>(&'a self, connected: bool) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetPmdgGpu { connected, reply })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn set_ifly_gpu<'a>(&'a self, connected: bool) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::SetIflyGpu { connected, reply })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn read_pmdg_cdu_screen<'a>(&'a self) -> AircraftFuture<'a, Result<PmdgCduScreen, String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReadPmdgCduScreen { reply })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn press_pmdg_cdu_key<'a>(
        &'a self,
        route: &'a str,
        event_number: u32,
        delay_ms: u64,
    ) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::PressPmdgCduKey {
                route: route.to_owned(),
                event_number,
                delay_ms,
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn read_pmdg_weight_unit<'a>(
        &'a self,
        route: &'a str,
    ) -> AircraftFuture<'a, Result<Option<bool>, String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReadPmdgWeightUnit {
                route: route.to_owned(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn native_airport_parkings<'a>(
        &'a self,
        icao: &'a str,
    ) -> AircraftFuture<'a, Result<Vec<NativeParking>, String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReadNativeAirportParkings {
                icao: icao.to_owned(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn native_jetways<'a>(
        &'a self,
        airport_icao: &'a str,
        parking_indices: &'a [i32],
    ) -> AircraftFuture<'a, Result<Vec<NativeJetway>, String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ReadNativeJetways {
                airport_icao: airport_icao.to_owned(),
                parking_indices: parking_indices.to_vec(),
                reply,
            })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }

    fn toggle_native_jetway<'a>(&'a self) -> AircraftFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let commands = self
                .commands()
                .ok_or_else(|| "SimConnect is not connected.".to_owned())?;
            let (reply, wait) = oneshot::channel();
            commands.send(AircraftCommand::ToggleNativeJetway { reply })?;
            wait.await
                .map_err(|_| "The simulator connection is closed.".to_owned())?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AircraftOps, SimulatorAircraftOps};
    use crate::sim_state::SimStateStore;

    #[test]
    fn reads_the_state_of_the_aircraft() {
        let store = SimStateStore::default();
        let ops = SimulatorAircraftOps::new(std::sync::Arc::new(store), super::command_slot());

        // The original keeps the eleven tanks of the enumeration, even
        // before the simulator reported them.
        assert_eq!(ops.fuel_tanks().len(), 11);
        assert_eq!(ops.fuel_tanks()[0].name, "LEFT");
        assert!(!ops.connected());
        assert_eq!(ops.empty_weight_kg(), 0.0);
    }
}
