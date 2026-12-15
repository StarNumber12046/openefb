//! The SimConnect adapter of the efbX connector.
//!
//! The original connector talks to Microsoft Flight Simulator through
//! SimConnect. This crate ports that part of the connector:
//!
//! - [`definition`] holds the data definitions in the order of the original.
//! - [`telemetry`] decodes a sample and maps it onto the published
//!   telemetry, including the .NET rounding rules.
//! - [`jetway`] decodes the facilities and the jetways of the simulator.
//! - [`lifecycle`] holds the connection and the recovery rules.
//! - [`transport`] is the seam between the connector and the native
//!   library.
//! - [`native`] is the Windows implementation of that seam.
//! - [`adapter`] connects the transport with the lifecycle.
//!
//! See `docs/reverse-engineering/simconnect.md` for the recovered contract.

#![warn(missing_docs)]

pub mod adapter;
pub mod definition;
pub mod jetway;
pub mod lifecycle;
pub mod telemetry;
pub mod transport;

#[cfg(windows)]
pub mod native;

pub use adapter::{Adapter, AdapterState};
pub use definition::{
    fuel_tank_sim_var, DataType, DefinitionSet, Field, FUEL_TANK_SAMPLE_ORDER, FUEL_TANK_SIM_VARS,
};
pub use jetway::{AirportFacility, JetwayData, TaxiParkingFacility};
pub use lifecycle::{HealthSnapshot, Lifecycle, ManualReconnect, RecoveryReason, RecoveryStatus};
pub use telemetry::{
    calculate_prevailing_visibility_metres, decode_aircraft_status, decode_fuel_tanks,
    decode_sample, is_engine_running, map_sample, radians_to_degrees_if_valid,
    round_away_from_zero, round_to_even, AircraftStatusSample, PayloadStation, SampleValue,
    Telemetry,
};
pub use transport::{
    CommBusBroadcast, FacilityDataType, ObjectType, Period, SimConnectTransport, SimEvent,
    TransportError, CONNECTOR_NAME,
};
