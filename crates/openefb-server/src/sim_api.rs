//! The simulator routes of the connector.
//!
//! `GET /efbx/simdata` serves the live telemetry of the simulated aircraft
//! and `GET /simdata/status` reports whether a simulator is running. The
//! original connector answers both routes from its static `Location` and
//! `Data` fields, so the Rust connector serves the snapshot that the
//! simulator adapter publishes.

use std::time::SystemTime;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::frontend_api::unknown_post_endpoint;
use super::sim_probe;
use super::sim_state::{self, SimStatusInputs};
use super::AppState;

/// The cache policy of the simulator telemetry.
const CACHE_CONTROL: &str = "no-store, no-cache, must-revalidate, max-age=0";

/// The response of `GET /efbx/simdata`.
///
/// The original refuses a snapshot that is older than two seconds. It
/// answers `404` while the simulator has not reported an aircraft at all
/// and `503` when the snapshot is stale or the simulator stopped.
pub(crate) async fn sim_data(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/simdata");
    }

    let snapshot = state.sim_state.snapshot();
    let fresh = snapshot.is_fresh(SystemTime::now());

    let mut response = if snapshot.running && snapshot.title.is_some() && fresh {
        json_response(sim_state::sim_data_payload(&snapshot))
    } else if snapshot.title.is_none() {
        let mut response = json_response(json!({ "error": "no data yet" }));
        *response.status_mut() = StatusCode::NOT_FOUND;
        response
    } else {
        let mut response = json_response(json!({ "error": "simulator not running or data stale" }));
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        response
    };

    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// The response of `GET /simdata/status`.
///
/// The original always answers with a status document. It never refuses the
/// request, because the frontend uses the document to decide whether a
/// simulator is running.
pub(crate) async fn sim_status(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/simdata/status");
    }

    json_response(sim_state::sim_status_payload(&status_inputs(&state)))
}

/// Collects the inputs of the simulator status.
///
/// The original reads them from the SimConnect session, the GSX remote API,
/// the Couatl addons file and the running processes.
fn status_inputs(state: &AppState) -> SimStatusInputs {
    let snapshot = state.sim_state.snapshot();
    let fresh = snapshot.is_fresh(SystemTime::now());

    let window = sim_probe::msfs_window_snapshot();
    let window_minimized =
        window["Found"].as_bool() == Some(true) && window["IsMinimized"].as_bool() == Some(true);

    let couatl = sim_probe::couatl_addons_snapshot();
    let simulator_2024 = sim_probe::is_process_running("FlightSimulator2024");
    let simulator_2020 = sim_probe::is_process_running("FlightSimulator");

    let account = state.account_status();

    SimStatusInputs {
        user_group: account.user_group,
        is_premium: account.is_premium,
        is_founder: account.is_founder,
        couatl_running: sim_probe::is_process_running_with_prefix("couatl64_MSFS"),
        couatl_addons_ini_exists: couatl.exists,
        couatl_ui_verbosity_is_2: couatl.ui_verbosity_is_2,
        couatl_remote_server_port: couatl.remote_server_port,
        couatl_remote_server_port_found: couatl.remote_server_port_found,
        flight_simulator_2024_running: simulator_2024,
        flight_simulator_2020_running: simulator_2020,
        any_flight_simulator_running: simulator_2024 || simulator_2020,
        flight_simulator_window: window,
        flight_simulator_window_minimized: window_minimized,
        sim_connected: snapshot.connected && fresh,
        latitude: snapshot.location.latitude,
        longitude: snapshot.location.longitude,
        altitude_amsl: snapshot.location.altitude_amsl,
        ..SimStatusInputs::default()
    }
}

/// A JSON response with the content type of the original connector.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}
