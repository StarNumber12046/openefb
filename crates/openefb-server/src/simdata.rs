//! The routes of the data of the simulator.
//!
//! The original connector answers seven routes under `/efbx/simdata` that
//! the electronic briefing uses: the state of the tanks of the aircraft, the
//! order of the fuel, the state of the order, the plan of SimBrief that the
//! order belongs to, the cancel of the order, the reset of the uplift and
//! the final loadsheet of the flight.
//!
//! The port keeps the same contracts. The routes reuse the unified fuel
//! orchestrator of `fuel_api` and the job of the refuelling of GSX, so that
//! the legacy API and the modern API report the same state.

use std::sync::{Arc, RwLock};

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};

use crate::fuel_core::{normalise_request_id, read_integer, read_request_id, FUEL_TANKS};
use crate::sim_state::round_to_even;

use super::frontend_api::{read_body, unknown_post_endpoint};
use super::fuel_api::{error_response, json_response};
use super::AppState;

/// The largest body that the routes of the data of the simulator accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The detail of an aircraft that eBrief does not support.
const UNSUPPORTED_AIRCRAFT: &str =
    "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet.";

/// The progress of the loading of the payload.
///
/// The original keeps the progress of the passengers and of the cargo in
/// static fields that the payload route writes.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PayloadProgress {
    /// Whether the connector may report a progress.
    pub(crate) available: bool,
    /// Whether the loading runs.
    pub(crate) active: bool,
    /// The number of the passengers that are loaded.
    pub(crate) passengers_loaded: i64,
    /// The number of the passengers that the flight carries.
    pub(crate) passengers_target: i64,
    /// The weight of the cargo that is loaded.
    pub(crate) cargo_loaded_kg: f64,
    /// The weight of the cargo that the flight carries.
    pub(crate) cargo_target_kg: f64,
    /// The way that the payload reaches the aircraft.
    pub(crate) delivery_method: String,
    /// The route of the payload of the aircraft.
    pub(crate) route: String,
    /// The state of the zero fuel weight.
    pub(crate) zfw: Value,
}

/// The state of the refuelling and of the final loadsheet.
///
/// The original keeps the meter of the fuel, the identifier of the plan of
/// SimBrief and the state of the final loadsheet in static fields.
#[derive(Debug, Clone, Default)]
struct Status {
    /// The identifier of the plan of SimBrief that the order belongs to.
    request_id: String,
    /// The identifier of the plan of SimBrief that the loadsheet belongs to.
    ///
    /// The original keeps the plan of the loadsheet in another field than the
    /// plan of the order, because it forgets the order of the fuel when the
    /// plan of SimBrief changed.
    plan_id: String,
    /// The fuel that the aircraft had when the order began.
    meter_start_kg: f64,
    /// The fuel that the operator ordered.
    meter_ordered_kg: f64,
    /// The fuel that the aircraft received.
    uplifted_kg: f64,
    /// Whether an order of the fuel runs.
    active: bool,
    /// Whether the task of the order runs.
    task_running: bool,
    /// Whether the aircraft already had the fuel that was ordered.
    fuel_already_at_target: bool,
    /// Whether the readback of the fuel was accepted.
    fuel_readback_accepted: bool,
    /// Whether the operator ordered the fuel.
    fuel_ordered: bool,
    /// Whether the fuel of the order is complete.
    fuel_complete: bool,
    /// Whether the order did not uplift any fuel.
    fuel_no_uplift: bool,
    /// The warning of the order of the fuel.
    fuel_warning: Option<Value>,
    /// Whether GSX owns the order of the fuel.
    gsx_managed: bool,
    /// Whether GSX was asked to board the passengers.
    gsx_boarding_requested: bool,
    /// Whether the passengers of the flight are complete.
    passengers_complete: bool,
    /// Whether the cargo of the flight is complete.
    cargo_complete: bool,
    /// The loadsheet that the connector issued.
    snapshot: Option<Value>,
    /// The time at which the connector issued the loadsheet.
    issued_at_utc: Option<String>,
    /// The progress of the loading of the payload.
    payload: PayloadProgress,
}

/// The store of the state of the refuelling.
///
/// The original keeps the state in static fields of the connector. The port
/// keeps it in a store that every task of the connector shares.
#[derive(Clone, Default)]
pub(crate) struct FuelingStatusStore {
    inner: Arc<RwLock<Status>>,
}

impl FuelingStatusStore {
    /// The state of the refuelling.
    fn snapshot(&self) -> Status {
        self.inner
            .read()
            .ok()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// Starts an order of the fuel.
    ///
    /// The original remembers the fuel that the aircraft had and the fuel
    /// that the operator ordered, so that the frontend may show the uplift.
    pub(crate) fn begin_order(&self, start_kg: f64, ordered_kg: f64) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.meter_start_kg = normalise_kg(start_kg);
        status.meter_ordered_kg = normalise_kg(ordered_kg);
        status.uplifted_kg = 0.0;
        status.active = true;
        status.task_running = true;
        status.fuel_already_at_target = false;
        status.fuel_readback_accepted = false;
        status.fuel_ordered = true;
        status.fuel_complete = false;
        status.fuel_no_uplift = false;
    }

    /// Reports that the order of the fuel reached its end.
    pub(crate) fn complete_order(&self, uplifted_kg: f64) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.active = false;
        status.task_running = false;
        status.uplifted_kg = normalise_kg(uplifted_kg);
        status.fuel_complete = true;
    }

    /// Reports the fuel that the aircraft received.
    pub(crate) fn set_uplifted(&self, uplifted_kg: f64) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.uplifted_kg = normalise_kg(uplifted_kg);
    }

    /// Reports that the aircraft already had the fuel that was ordered.
    pub(crate) fn set_fuel_already_at_target(&self, already_at_target: bool) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.fuel_already_at_target = already_at_target;
    }

    /// Accepts the readback of the fuel.
    pub(crate) fn set_fuel_readback_accepted(&self, accepted: bool) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.fuel_readback_accepted = accepted;
    }

    /// The identifier of the plan of SimBrief that the order belongs to.
    pub(crate) fn request_id(&self) -> String {
        self.snapshot().request_id
    }

    /// The fuel that the aircraft had when the order began.
    pub(crate) fn meter_start_kg(&self) -> f64 {
        self.snapshot().meter_start_kg
    }

    /// Associates the order of the fuel with a plan of SimBrief.
    pub(crate) fn set_request_id(&self, request_id: &str) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.request_id = normalise_request_id(request_id);
    }

    /// Prepares the state of the loadsheet for a plan of SimBrief.
    ///
    /// The original resets the loadsheet when the plan of SimBrief changed.
    pub(crate) fn ensure_plan(&self, request_id: &str, force_reset: bool) {
        let request_id = normalise_request_id(request_id);
        if request_id.is_empty() {
            return;
        }
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        let changed = status.plan_id != request_id;
        status.plan_id = request_id;
        if !force_reset && !changed {
            return;
        }
        status.passengers_complete = false;
        status.cargo_complete = false;
        status.snapshot = None;
        status.issued_at_utc = None;
    }

    /// Resets the state of the refuelling for a new order.
    ///
    /// The original clears the meter of the fuel and the identifier of the
    /// plan of SimBrief before it starts another order, but it keeps the plan
    /// of the loadsheet.
    pub(crate) fn reset_for_new_order(&self) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.request_id.clear();
        status.meter_start_kg = 0.0;
        status.meter_ordered_kg = 0.0;
        status.uplifted_kg = 0.0;
        status.active = false;
        status.task_running = false;
        status.fuel_already_at_target = false;
        status.fuel_readback_accepted = false;
        status.fuel_ordered = false;
        status.fuel_complete = false;
        status.fuel_no_uplift = false;
        status.fuel_warning = None;
        status.gsx_managed = false;
        status.gsx_boarding_requested = false;
        status.snapshot = None;
        status.issued_at_utc = None;
        status.payload = PayloadProgress::default();
    }

    /// Stops the order of the fuel.
    ///
    /// The original stops the task of the order and forgets the fuel that it
    /// uplifted, but it keeps the plan of SimBrief.
    pub(crate) fn cancel(&self) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.active = false;
        status.task_running = false;
        status.uplifted_kg = 0.0;
        status.payload = PayloadProgress::default();
        status.snapshot = None;
        status.issued_at_utc = None;
        status.fuel_ordered = false;
        status.fuel_complete = false;
    }

    /// Publishes the progress of the loading of the payload.
    pub(crate) fn set_payload_progress(&self, progress: &PayloadProgress) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.payload.available = true;
        status.payload.active = progress.active;
        status.payload.passengers_target = progress.passengers_target.max(0);
        status.payload.passengers_loaded = progress
            .passengers_loaded
            .clamp(0, status.payload.passengers_target);
        status.payload.cargo_target_kg = progress.cargo_target_kg.max(0.0);
        status.payload.cargo_loaded_kg = progress
            .cargo_loaded_kg
            .clamp(0.0, status.payload.cargo_target_kg);
        status.payload.delivery_method = progress.delivery_method.clone();
        status.payload.route = progress.route.clone();
    }

    /// Publishes the state of the zero fuel weight.
    pub(crate) fn set_payload_zfw(&self, zfw: Value) {
        let Ok(mut status) = self.inner.write() else {
            return;
        };
        status.payload.zfw = zfw;
    }
}

/// The response of `GET /efbx/simdata/getfuel`.
///
/// The original answers with the dictionary of the tanks of the aircraft.
/// Every tank carries its capacity and its level in kilograms, because the
/// original converts the gallons of the simulator into kilograms.
pub(crate) async fn get_fuel(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/simdata/getfuel");
    }

    let tanks = state
        .aircraft_ops()
        .map(|ops| ops.fuel_tanks())
        .unwrap_or_else(|| {
            state
                .sim_state
                .snapshot()
                .location
                .fuel_tanks
                .iter()
                .map(|tank| crate::aircraft_ops::FuelTankStatus {
                    name: FUEL_TANKS
                        .iter()
                        .find(|name| name.eq_ignore_ascii_case(&tank.name))
                        .copied()
                        .unwrap_or("LEFT"),
                    capacity_kg: tank.capacity_kg,
                    level_kg: tank.level_kg,
                })
                .collect()
        });
    let mut document = Map::new();
    for name in FUEL_TANKS {
        let tank = tanks
            .iter()
            .find(|tank| tank.name.eq_ignore_ascii_case(name));
        let capacity = tank.map(|tank| tank.capacity_kg).unwrap_or(0.0);
        let level = tank.map(|tank| tank.level_kg).unwrap_or(0.0);
        document.insert(
            (*name).to_owned(),
            json!({
                "Capacity": capacity,
                "Level": level,
            }),
        );
    }

    json_response(Value::Object(document))
}

/// The response of `POST /efbx/simdata/setfuel`.
///
/// The original reads the levels of the eleven tanks of the aircraft and
/// fills them. The port reuses the unified fuel orchestrator, so the order
/// of the legacy API reaches the same adapters as the modern API.
pub(crate) async fn set_fuel(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return unknown_post_endpoint("/efbx/simdata/setfuel");
    }

    // The original requires a supported aircraft before it reads the body.
    let routes = super::fuel_api::aircraft_routes(&state);
    if !routes.supported {
        return error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "unsupported_aircraft",
                "detail": UNSUPPORTED_AIRCRAFT,
            }),
        );
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let text = String::from_utf8_lossy(&body);
    let Ok(payload) = serde_json::from_str::<Value>(&text) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
                "detail": "Fuel set request body must be valid JSON.",
            }),
        );
    };
    if !payload.is_object() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
                "detail": "Fuel set request body must be valid JSON.",
            }),
        );
    }

    let duration_seconds = payload
        .get("duration")
        .and_then(read_integer)
        .unwrap_or(0)
        .clamp(0, i32::MAX as i64) as i32;
    let requested_total_kg = requested_final_fuel_kg(&payload, &state);

    // The original resets the status of the fuel before it starts a new
    // order, so the meter and the plan of SimBrief start empty.
    state.fueling_status.reset_for_new_order();

    let order = json!({
        "totalKg": requested_total_kg,
        "method": if duration_seconds <= 0 { "instant" } else { "progressive" },
        "duration": duration_seconds,
    });

    match super::fuel_api::apply_fuel_order(&state, &order).await {
        Ok(document) => json_response(document),
        Err(failure) => error_response(failure.status, failure.body),
    }
}

/// The response of `GET /efbx/simdata/fuelingstatus`.
///
/// The original answers with the meter of the fuel, the plan of SimBrief and
/// the progress of the loading of the payload.
pub(crate) async fn fueling_status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/simdata/fuelingstatus");
    }

    let status = state.fueling_status.snapshot();
    let (active, task_running, meter_start_kg, meter_ordered_kg, uplifted_kg, request_id) =
        fuel_meter(&state, &status);

    let fuel_verification_complete =
        !status.plan_id.is_empty() && status.plan_id == request_id && status.fuel_readback_accepted;

    let payload = &status.payload;
    let passenger_percent = if payload.passengers_target <= 0 {
        100.0
    } else {
        (payload.passengers_loaded as f64 * 100.0 / payload.passengers_target as f64)
            .clamp(0.0, 100.0)
    };
    let cargo_percent = if payload.cargo_target_kg <= 0.0 {
        0.0
    } else {
        (payload.cargo_loaded_kg * 100.0 / payload.cargo_target_kg).clamp(0.0, 100.0)
    };

    // The original publishes the state of the broadcast of the two PMDG
    // aircraft, and it takes the warning of the state of the fuel from the
    // first aircraft that it checked and whose broadcast is missing.
    let pmdg_sdk_data = state.pmdg_broadcast().statuses();
    let (warning_code, warning) = state.pmdg_broadcast().warning();

    json_response(json!({
        "FuelVerificationComplete": fuel_verification_complete,
        "Active": active,
        "TaskRunning": task_running,
        "UpliftedKg": round_to_even(uplifted_kg, 1),
        "TfdiMd11EfbReadback": Value::Null,
        "MeasuredGsxFuel": measured_gsx_fuel(&state),
        "MeasuredGsxFuelFinished": measured_gsx_fuel_finished(&state),
        "FuelAlreadyAtTarget": status.fuel_already_at_target,
        "meterStart": round_to_even(meter_start_kg, 1),
        "meterOrdered": round_to_even(meter_ordered_kg, 1),
        "totalOrderedKG": round_to_even(meter_ordered_kg, 1),
        "request_id": request_id,
        "RequestId": request_id,
        "PmdgSdkData": pmdg_sdk_data,
        "WarningCode": warning_code,
        "Warning": warning,
        "PayloadProgressAvailable": payload.available,
        "PayloadProgressActive": payload.active,
        "PayloadPassengersLoaded": payload.passengers_loaded,
        "PayloadPassengersTarget": payload.passengers_target,
        "PayloadPassengerPercent": round_to_even(passenger_percent, 1),
        "PayloadCargoLoadedKg": round_to_even(payload.cargo_loaded_kg, 1),
        "PayloadCargoTargetKg": round_to_even(payload.cargo_target_kg, 1),
        "PayloadCargoPercent": round_to_even(cargo_percent, 1),
        "PayloadDeliveryMethod": payload.delivery_method,
        "PayloadRoute": payload.route,
        "PayloadZfw": payload.zfw,
    }))
}

/// The response of `POST /efbx/simdata/fuelingplan`.
///
/// The original associates the order of the fuel with the plan of SimBrief
/// of the operator and forgets the order when the plan changed.
pub(crate) async fn fueling_plan(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return unknown_post_endpoint("/efbx/simdata/fuelingplan");
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let text = String::from_utf8_lossy(&body);
    let Ok(payload) = serde_json::from_str::<Value>(&text) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
                "detail": "The fueling plan request body must be valid JSON.",
            }),
        );
    };
    if !payload.is_object() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
                "detail": "The fueling plan request body must be valid JSON.",
            }),
        );
    }

    let request_id = read_request_id(&payload);
    if request_id.is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "missing_request_id",
                "detail": "Send the SimBrief request_id.",
            }),
        );
    }

    let action = payload
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("associate")
        .trim()
        .to_lowercase();

    match action.as_str() {
        "associate" => {
            state.fueling_status.set_request_id(&request_id);
            state.fueling_status.ensure_plan(&request_id, false);
            json_response(json!({
                "success": true,
                "reset": false,
                "request_id": request_id,
            }))
        }
        "reset_if_different" => {
            let stored_request_id = state.fueling_status.request_id();
            let plan_changed = stored_request_id != request_id;
            state.fueling_status.ensure_plan(&request_id, plan_changed);
            let reset = !stored_request_id.is_empty() && stored_request_id != request_id;
            if reset {
                // The original forgets the order of the fuel and the job of
                // GSX when the plan of SimBrief changed.
                state.fueling_status.reset_for_new_order();
                state.gsx_fuel_job().request_cancel();
            }
            json_response(json!({
                "success": true,
                "reset": reset,
                "previous_request_id": stored_request_id,
                "request_id": state.fueling_status.request_id(),
            }))
        }
        _ => error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_action",
                "detail": "Use associate or reset_if_different.",
            }),
        ),
    }
}

/// The response of `GET /efbx/simdata/cancelfueling`.
///
/// The original stops the order of the fuel and the loading of the payload.
pub(crate) async fn cancel_fueling(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/simdata/cancelfueling");
    }

    state.fueling_status.cancel();
    state.gsx_fuel_job().request_cancel();

    json_response(json!({
        "cancelled": true,
    }))
}

/// The response of `GET /efbx/simdata/resetuplift`.
///
/// The original forgets the uplift of the last order of the fuel.
pub(crate) async fn reset_uplift(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/simdata/resetuplift");
    }

    state.fueling_status.reset_for_new_order();
    state.gsx_fuel_job().request_cancel();

    json_response(json!({
        "reset": true,
        "Active": false,
        "TaskRunning": false,
        "UpliftedKg": 0,
        "meterStart": 0,
        "meterOrdered": 0,
        "totalOrderedKG": 0,
        "request_id": "",
        "RequestId": "",
    }))
}

/// The response of `GET /efbx/simdata/finalloadsheet`.
///
/// The original answers with the state of the final loadsheet of the flight.
pub(crate) async fn final_loadsheet(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/simdata/finalloadsheet");
    }

    let status = state.fueling_status.snapshot();
    let ready = status.snapshot.is_some();
    let operation_phase = if ready {
        "completed"
    } else if status.fuel_ordered {
        "active"
    } else {
        "idle"
    };

    let mut document = json!({
        "success": true,
        "request_id": status.plan_id,
        "FuelOrdered": status.fuel_ordered,
        "FuelComplete": status.fuel_complete,
        "FuelNoUplift": status.fuel_no_uplift,
        "FuelWarning": status.fuel_warning,
        "GsxManaged": status.gsx_managed,
        "GsxBoardingRequested": status.gsx_boarding_requested,
        "PassengersComplete": status.passengers_complete,
        "CargoComplete": status.cargo_complete,
        "Ready": ready,
        "Issued": ready,
        "IssuedAtUtc": status.issued_at_utc,
        "OperationPhase": operation_phase,
        "CanCancel": status.fuel_ordered && !ready,
        "CanOrder": !status.fuel_ordered || ready,
        "Snapshot": status.snapshot,
    });

    // The original asks the electronic flight bag of the Fenix aircraft for
    // the loadsheet when the aircraft owns the payload.
    let routes = super::fuel_api::aircraft_routes(&state);
    if routes.payload_route == "fenix_graphql" {
        document["LoadsheetSource"] = Value::String("fenix".to_owned());
        document["FenixPreliminary"] = Value::Null;
        document["FenixFinal"] = Value::Null;
        document["FenixFinalGenerationSuppressed"] = Value::Bool(false);
        document["FenixLoadsheetStatus"] =
            Value::String("Waiting for an efbX SimBrief flight".to_owned());
    }

    json_response(document)
}

/// Reads the amount of the fuel that the body of the legacy API names.
///
/// The original sums the levels of the tanks of the aircraft and clamps every
/// level to the capacity that the simulator reported.
fn requested_final_fuel_kg(payload: &Value, state: &AppState) -> f64 {
    let tanks = state
        .aircraft_ops()
        .map(|ops| ops.fuel_tanks())
        .unwrap_or_default();
    let mut total = 0.0;
    for name in FUEL_TANKS {
        let Some(tank) = payload.get(name) else {
            continue;
        };
        let Some(tank) = tank.as_object() else {
            continue;
        };
        let level = tank
            .get("Level")
            .or_else(|| tank.get("level"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            .max(0.0);
        let capacity = tanks
            .iter()
            .find(|tank| tank.name.eq_ignore_ascii_case(name))
            .map(|tank| tank.capacity_kg)
            .unwrap_or(0.0);
        let clamped = if capacity > 0.0 {
            level.min(capacity)
        } else {
            level
        };
        total += clamped;
    }
    round_to_even(total, 1)
}

/// Normalises an amount of the fuel.
///
/// The original forgets an amount that is not a number and never reports a
/// negative amount.
fn normalise_kg(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// Whether GSX measures the fuel of the order.
///
/// The original reports the meter of GSX when the job of GSX fills the tanks
/// of the aircraft and belongs to the aircraft that is loaded now.
fn measured_gsx_fuel(state: &AppState) -> bool {
    let Some(job) = state.gsx_fuel_job().job() else {
        return false;
    };
    if !job.gsx_controls_fuel_to_full {
        return false;
    }
    state.sim_state.snapshot().connected
}

/// Whether the measurement of GSX reached its end.
fn measured_gsx_fuel_finished(state: &AppState) -> bool {
    let Some(job) = state.gsx_fuel_job().job() else {
        return false;
    };
    job.gsx_controls_fuel_to_full && !job.active
}

/// The meter of the fuel that GSX measures.
///
/// The original prefers the meter of GSX over the meter of the connector
/// when the job of GSX fills the tanks of the aircraft.
fn fuel_meter(state: &AppState, status: &Status) -> (bool, bool, f64, f64, f64, String) {
    let Some(job) = state.gsx_fuel_job().job() else {
        return (
            status.active,
            status.task_running,
            status.meter_start_kg,
            status.meter_ordered_kg,
            status.uplifted_kg,
            status.request_id.clone(),
        );
    };
    if !measured_gsx_fuel(state) {
        return (
            status.active,
            status.task_running,
            status.meter_start_kg,
            status.meter_ordered_kg,
            status.uplifted_kg,
            status.request_id.clone(),
        );
    }

    let current_fuel_kg = state
        .aircraft_ops()
        .map(|ops| super::fuel_api::current_total_fuel_kg(&*ops))
        .unwrap_or(0.0);
    let uplifted_kg = (current_fuel_kg - job.start_fuel_kg).max(0.0);
    (
        job.active && job.gsx_full_fuel_selected,
        false,
        job.start_fuel_kg,
        job.target_fuel_kg,
        uplifted_kg,
        job.request_id.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::{read_request_id, FuelingStatusStore, PayloadProgress, Status};
    use serde_json::{json, Value};

    #[test]
    fn reads_the_identifier_of_the_plan_of_simbrief() {
        assert_eq!(read_request_id(&json!({ "request_id": "abc" })), "abc");
        assert_eq!(read_request_id(&json!({ "requestId": "abc" })), "abc");
        assert_eq!(read_request_id(&json!({ "RequestId": "abc" })), "abc");
        assert_eq!(
            read_request_id(&json!({ "simbriefRequestId": "abc" })),
            "abc"
        );
        assert_eq!(
            read_request_id(&json!({ "SimBriefRequestId": "abc" })),
            "abc"
        );
        assert_eq!(read_request_id(&json!({ "request_id": "  " })), "");
        assert_eq!(read_request_id(&json!({})), "");
    }

    #[test]
    fn trims_the_identifier_of_the_plan_of_simbrief() {
        assert_eq!(crate::fuel_core::normalise_request_id("  abc  "), "abc");
        assert_eq!(
            crate::fuel_core::normalise_request_id(&"x".repeat(300)).len(),
            256
        );
    }

    #[test]
    fn starts_and_finishes_an_order_of_the_fuel() {
        let store = FuelingStatusStore::default();
        store.begin_order(1000.0, 5000.0);
        let status = store.snapshot();
        assert!(status.active);
        assert!(status.task_running);
        assert_eq!(status.meter_start_kg, 1000.0);
        assert_eq!(status.meter_ordered_kg, 5000.0);
        assert_eq!(status.uplifted_kg, 0.0);

        store.complete_order(4000.0);
        let status = store.snapshot();
        assert!(!status.active);
        assert!(!status.task_running);
        assert!(status.fuel_complete);
        assert_eq!(status.uplifted_kg, 4000.0);
    }

    #[test]
    fn resets_the_state_of_the_refuelling() {
        let store = FuelingStatusStore::default();
        store.begin_order(1000.0, 5000.0);
        store.set_request_id("plan-1");
        store.reset_for_new_order();
        let status = store.snapshot();
        assert!(!status.active);
        assert!(!status.fuel_ordered);
        assert_eq!(status.request_id, "");
        assert_eq!(status.meter_start_kg, 0.0);
        assert_eq!(status.meter_ordered_kg, 0.0);
    }

    #[test]
    fn keeps_the_plan_of_simbrief_when_the_order_is_cancelled() {
        let store = FuelingStatusStore::default();
        store.set_request_id("plan-1");
        store.begin_order(1000.0, 5000.0);
        store.cancel();
        let status = store.snapshot();
        assert_eq!(status.request_id, "plan-1");
        assert!(!status.active);
        assert_eq!(status.uplifted_kg, 0.0);
    }

    #[test]
    fn clamps_the_progress_of_the_payload() {
        let store = FuelingStatusStore::default();
        store.set_payload_progress(&PayloadProgress {
            available: true,
            active: true,
            passengers_loaded: 500,
            passengers_target: 100,
            cargo_loaded_kg: 9000.0,
            cargo_target_kg: 4000.0,
            delivery_method: "instant".to_owned(),
            route: "generic".to_owned(),
            zfw: Value::Null,
        });
        let status = store.snapshot();
        assert!(status.payload.available);
        assert!(status.payload.active);
        assert_eq!(status.payload.passengers_loaded, 100);
        assert_eq!(status.payload.cargo_loaded_kg, 4000.0);
        assert_eq!(status.payload.delivery_method, "instant");
        assert_eq!(status.payload.route, "generic");
    }

    #[test]
    fn forgets_the_plan_of_simbrief_of_a_new_order() {
        let store = FuelingStatusStore::default();
        store.set_request_id("plan-1");
        store.ensure_plan("plan-2", true);
        let status = store.snapshot();
        assert!(!status.snapshot.is_some());
        assert!(!status.passengers_complete);
    }

    #[test]
    fn builds_an_empty_state() {
        let status = Status::default();
        assert_eq!(status.request_id, "");
        assert_eq!(status.payload, PayloadProgress::default());
    }
}
