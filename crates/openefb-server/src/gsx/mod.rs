//! The orchestration of GSX.
//!
//! The original connector drives GSX through the Remote API v2 of Couatl,
//! which is a WebSocket server that runs with the simulator. This module
//! owns the session with GSX and the routes that use it.

pub(crate) mod addons;
pub(crate) mod api;
pub(crate) mod client;
pub(crate) mod departure;
pub(crate) mod fuel_job;
pub(crate) mod operator_logo;
pub(crate) mod protocol;
pub(crate) mod restart;
pub(crate) mod stands;
pub(crate) mod timeout_health;
pub(crate) mod turnaround;
pub(crate) mod worker;

pub use client::GsxService;
pub use fuel_job::FuelJobStore;
pub use timeout_health::TimeoutHealth;
pub use turnaround::Turnaround;
