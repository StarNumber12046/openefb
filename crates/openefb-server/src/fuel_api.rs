//! The fuel routes of the connector.
//!
//! The original connector answers three fuel routes: the order that fills
//! the tanks, the check that tells the frontend whether an order would
//! overload the aircraft and the reset that clears the fuel and the
//! payload of the aircraft.
//!
//! The routes work on the generic tanks of Microsoft Flight Simulator. The
//! adapters of the other aircraft are part of the aircraft integration
//! milestone, so the port reports them as unavailable for now.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::aircraft_context::{
    aircraft_reset_block_reason, resolve_identity, resolve_routes, AircraftRoutes,
};
use crate::aircraft_ops::{AircraftOps, FuelTankStatus};
use crate::fuel_core::{
    build_distributed_tanks_data, fuel_already_at_target, read_payload_number, read_request_id,
    resolve_fuel_delivery_selection, round_away_from_zero, TanksData, FUELING_PRIORITY,
};
use crate::sim_state::round_to_even;

use super::frontend_api::read_body;
use super::AppState;

/// The largest body that the fuel routes accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The detail of an aircraft that eBrief does not support.
pub(crate) const UNSUPPORTED_AIRCRAFT: &str =
    "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet.";

/// The response of `POST /efbx/fuel/set`.
///
/// The original connector refuses an order for an aircraft that it does
/// not support, refuses a body that it cannot read and refuses an amount
/// that is not a number. It then fills the tanks of the aircraft and
/// reports what it did.
pub(crate) async fn fuel_set(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    // The original requires a supported aircraft before it reads the body.
    let routes = aircraft_routes(&state);
    if !routes.supported {
        return fuel_failure(UNSUPPORTED_AIRCRAFT).into_response();
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let text = String::from_utf8_lossy(&body);
    if text.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "missing_body",
                "detail": "Send a JSON payload containing totalKg and method.",
            }),
        );
    }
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

    if payload.get("safeAircraftReset").and_then(Value::as_bool) == Some(true) {
        if let Some(reason) = aircraft_reset_block_reason(&state.sim_state.snapshot()) {
            return error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "aircraft_reset_not_safe",
                    "detail": reason,
                }),
            );
        }
    }

    match apply_fuel_order(&state, &payload).await {
        Ok(document) => json_response(document),
        Err(failure) => error_response(failure.status, failure.body),
    }
}

/// The failure of an order of the fuel.
pub(crate) struct FuelFailure {
    /// The status of the answer.
    pub status: StatusCode,
    /// The body of the answer.
    pub body: Value,
}

impl FuelFailure {
    /// Turns the failure into the answer of the connector.
    pub(crate) fn into_response(self) -> Response {
        error_response(self.status, self.body)
    }
}

/// Fills the tanks of the aircraft.
///
/// The original answers the route of the fuel with the work that it does, and
/// the worker of the order of GSX asks the same route for the fuel of the
/// aircraft. The port keeps the work in one place, so that both use it.
pub(crate) async fn apply_fuel_order(
    state: &AppState,
    payload: &Value,
) -> Result<Value, FuelFailure> {
    let routes = aircraft_routes(state);
    if !routes.supported {
        return Err(fuel_failure(UNSUPPORTED_AIRCRAFT));
    }

    let requested_total_kg = read_fuel_amount(payload);
    if !requested_total_kg.is_finite() || requested_total_kg < 0.0 {
        return Err(failure_value(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "missing_or_invalid_fuel",
                "detail": "Send totalKg with a value of 0 or greater.",
            }),
        ));
    }
    let requested_total_kg = round_to_even(requested_total_kg, 1);

    // The original forgets the plan of SimBrief and the meter of the fuel
    // before it starts another order, and it associates the order with the
    // plan that the operator selected.
    let request_id = read_request_id(payload);
    state.fueling_status.reset_for_new_order();
    if !request_id.is_empty() {
        state.fueling_status.set_request_id(&request_id);
        state.fueling_status.ensure_plan(&request_id, false);
    }

    // The original refuses a direct order that is not the order of the
    // running GSX job.
    let gsx_managed = payload
        .get("gsxManaged")
        .and_then(Value::as_bool)
        .or_else(|| payload.get("GsxManaged").and_then(Value::as_bool))
        .unwrap_or(false);
    if gsx_managed {
        let job_id = payload
            .get("gsxJobId")
            .or_else(|| payload.get("GsxJobId"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        let current = state
            .gsx_fuel_job()
            .job()
            .map(|job| job.job_id)
            .unwrap_or_default();
        if job_id.is_empty() || job_id != current {
            return Err(fuel_failure(
                "The GSX fuel order was cancelled or replaced.",
            ));
        }
    }

    let Some(ops) = state.aircraft_ops() else {
        return Err(fuel_failure("SimConnect is not connected."));
    };

    let delivery = resolve_fuel_delivery_selection(payload);
    let current_fuel_kg = current_total_fuel_kg(&*ops);
    let aircraft_title = ops.aircraft_title();

    // The original remembers the fuel that the aircraft had and the fuel
    // that the operator ordered, so that the route of the state of the fuel
    // may report the uplift while the order runs.
    state
        .fueling_status()
        .begin_order(current_fuel_kg, requested_total_kg);

    if fuel_already_at_target(current_fuel_kg, requested_total_kg) {
        state.fueling_status().set_fuel_already_at_target(true);
        state.fueling_status().complete_order(0.0);
        return Ok(json!({
            "success": true,
            "aircraftTitle": aircraft_title,
            "strategy": "already_at_target",
            "totalKg": requested_total_kg,
            "upliftedKg": 0,
            "completed": true,
        }));
    }

    match routes.fuel_route {
        "generic_msfs_tanks" | "ifly_737max" => {}
        other => {
            // The original chooses the adapter of the fuel with the route of
            // the fuel of the loaded aircraft.
            let result = super::aircraft_fuel::apply_fuel_adapter(
                state,
                &ops,
                other,
                requested_total_kg,
                current_fuel_kg,
                &delivery,
                super::aircraft_fuel::manual_pmdg_cdu_fuel_unit_is_kg(payload),
            )
            .await;
            if result.is_ok() {
                spawn_fueling_watcher(state.clone(), requested_total_kg, delivery.duration_seconds);
            }
            return result;
        }
    }

    let (applied_total_kg, correction_name) =
        apply_aircraft_fuel_correction(routes.fuel_route, requested_total_kg);
    let tanks = ops.fuel_tanks();
    let tanks_data =
        build_distributed_tanks_data(applied_total_kg, delivery.duration_seconds, &tanks);
    let target_fuel_kg = capacity_clamped_total_kg(&tanks_data, &tanks);

    if let Err(detail) = apply_fuel(&ops, &tanks_data, &tanks, state.fueling_active()).await {
        return Err(fuel_failure(&detail));
    }

    spawn_fueling_watcher(state.clone(), target_fuel_kg, delivery.duration_seconds);

    Ok(json!({
        "success": true,
        "aircraftTitle": aircraft_title,
        "strategy": if routes.fuel_route == "ifly_737max" {
            "ifly737MaxSimConnectTanks"
        } else {
            "genericMsfsTanks"
        },
        "iniBuildsFuelEventSent": false,
        "correctionApplied": correction_name.is_some(),
        "correctionName": correction_name,
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if delivery.duration_seconds <= 0 { "instant" } else { "progressive" },
        "durationSeconds": delivery.duration_seconds,
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(applied_total_kg, 1),
        "targetFuelKg": round_to_even(target_fuel_kg, 1),
    }))
}

/// Follows the uplift of the fuel while the order runs.
///
/// The original follows the fuel of the aircraft in the background and
/// publishes the uplift in the route of the state of the fuel. The port
/// samples the tanks of the simulator until the aircraft carries the fuel
/// that the operator ordered.
fn spawn_fueling_watcher(state: AppState, target_fuel_kg: f64, duration_seconds: i32) {
    let grace = duration_seconds.max(0) as u64 + 120;
    tokio::spawn(async move {
        let deadline = std::time::Instant::now() + Duration::from_secs(grace);
        loop {
            let Some(ops) = state.aircraft_ops() else {
                break;
            };
            let current_fuel_kg = current_total_fuel_kg(&*ops);
            let start_fuel_kg = state.fueling_status().meter_start_kg();
            let uplifted_kg = (current_fuel_kg - start_fuel_kg).max(0.0);
            state.fueling_status().set_uplifted(uplifted_kg);
            if fuel_already_at_target(current_fuel_kg, target_fuel_kg) {
                state.fueling_status().set_fuel_readback_accepted(true);
                state.fueling_status().complete_order(uplifted_kg);
                break;
            }
            if std::time::Instant::now() >= deadline {
                state.fueling_status().complete_order(uplifted_kg);
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}

/// The response of `POST /efbx/fuel/check-order`.
///
/// The original connector compares the order with the weights that the
/// simulator reported and names the items that the order would overload.
pub(crate) async fn fuel_check_order(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let text = String::from_utf8_lossy(&body);
    let payload = if text.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => value,
            _ => {
                return loading_check_failure(
                    "The request body of the loading check could not be read.",
                );
            }
        }
    };

    let target_fuel_kg =
        read_payload_number(&payload, &["totalKg", "targetFuelKg"]).unwrap_or(-1.0);
    if !target_fuel_kg.is_finite() || target_fuel_kg < 0.0 {
        return loading_check_failure("The requested fuel amount is invalid.");
    }

    let Some(ops) = state.aircraft_ops() else {
        return loading_check_failure(
            "Current aircraft loading data is unavailable. Wait for the simulator to update and try again.",
        );
    };

    // The original requires a snapshot that is at most ten seconds old and
    // that belongs to the aircraft that is loaded now.
    let snapshot = state.sim_state.snapshot();
    let age = snapshot
        .updated_at
        .map(|updated| {
            std::time::SystemTime::now()
                .duration_since(updated)
                .map(|age| age.as_secs_f64())
                .unwrap_or(f64::INFINITY)
        })
        .unwrap_or(f64::INFINITY);
    if age > 10.0 || snapshot.title.clone().unwrap_or_default() != ops.aircraft_title() {
        return loading_check_failure(
            "Current aircraft loading data is unavailable. Wait for the simulator to update and try again.",
        );
    }

    let mut over_items: Vec<&str> = Vec::new();
    let current_fuel_kg = current_total_fuel_kg(&*ops);
    if current_fuel_kg > target_fuel_kg + 1.0 {
        over_items.push("Fuel");
    }

    json_response(json!({
        "success": true,
        "overItems": over_items,
        "requiresInstant": !over_items.is_empty(),
    }))
}

/// The response of `POST /efbx/fuel/reset-aircraft`.
///
/// The original connector clears the fuel and the payload of the aircraft
/// after it checked that the aircraft stands still with its engines off.
pub(crate) async fn reset_aircraft(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let routes = aircraft_routes(&state);
    if !routes.supported {
        return reset_failure(UNSUPPORTED_AIRCRAFT);
    }

    let body = match read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let text = String::from_utf8_lossy(&body);
    let options = if text.trim().is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        match serde_json::from_str::<Value>(&text) {
            Ok(value) if value.is_object() => value,
            _ => {
                return reset_failure("The request body of the aircraft reset could not be read.");
            }
        }
    };

    let preserve_fuel_levels =
        options.get("preserveFuelLevels").and_then(Value::as_bool) == Some(true);

    let (status, payload) = reset_aircraft_state(&state, preserve_fuel_levels).await;
    let mut response = json_response(payload);
    *response.status_mut() = status;
    response
}

/// Resets the fuel and the payload of the aircraft.
///
/// The original answers the route of the reset with the state of the fuel and
/// the state of the payload. The disembarkation of an arrival calls the same
/// route of the original, so the port shares the same work with it.
pub(crate) async fn reset_aircraft_state(
    state: &AppState,
    preserve_fuel_levels: bool,
) -> (StatusCode, Value) {
    let routes = aircraft_routes(state);
    if !routes.supported {
        return reset_failure_value(UNSUPPORTED_AIRCRAFT);
    }

    if let Some(reason) = aircraft_reset_block_reason(&state.sim_state.snapshot()) {
        return (
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "aircraft_reset_not_safe",
                "detail": reason,
                "formResetAllowed": true,
                "aircraftReset": false,
            }),
        );
    }

    let Some(ops) = state.aircraft_ops() else {
        return reset_failure_value("SimConnect is not connected.");
    };

    let tanks = ops.fuel_tanks();
    let total_fuel_capacity_kg = if preserve_fuel_levels {
        0.0
    } else {
        known_total_fuel_capacity_kg(&tanks)
    };
    if !preserve_fuel_levels
        && (!total_fuel_capacity_kg.is_finite() || total_fuel_capacity_kg <= 0.0)
    {
        return (
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "fuel_capacity_unavailable",
                "detail": "The aircraft's full fuel capacity is not available yet.",
                "formResetAllowed": true,
                "aircraftReset": false,
            }),
        );
    }

    let target_fuel_kg = if preserve_fuel_levels {
        None
    } else {
        Some(round_away_from_zero(total_fuel_capacity_kg * 0.05))
    };

    // The original clears the fuel and the payload and reports the answer
    // of both routes.
    let fuel_result = if preserve_fuel_levels {
        Ok(json!({
            "success": true,
            "levelsPreserved": true,
            "detail": "Fuel progress/status reset; tank levels preserved.",
        }))
    } else {
        reset_fuel(&ops, target_fuel_kg.unwrap_or_default()).await
    };
    let payload_result = reset_payload(&ops).await;

    let fuel_succeeded = succeeded(&fuel_result);
    let payload_succeeded = succeeded(&payload_result);
    let success = fuel_succeeded && payload_succeeded;

    let detail = if success {
        if preserve_fuel_levels {
            "Passenger/cargo payload and service status were reset; fuel tank levels were preserved."
        } else {
            "Fuel was set to 5% and passenger/cargo payload was cleared."
        }
    } else {
        "One or more aircraft reset routes failed."
    };

    let status = if success {
        StatusCode::OK
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    (
        status,
        json!({
            "success": success,
            "error": if success { Value::Null } else { Value::String("aircraft_reset_partially_failed".to_owned()) },
            "detail": detail,
            "aircraftReset": success,
            "totalFuelCapacityKg": if preserve_fuel_levels {
                Value::Null
            } else {
                Value::from(round_to_even(total_fuel_capacity_kg, 1))
            },
            "targetFuelKg": match target_fuel_kg {
                Some(value) => Value::from(value),
                None => Value::Null,
            },
            "fuelLevelsPreserved": preserve_fuel_levels,
            "passengerCount": 0,
            "cargoWeightKg": 0,
            "fuel": fuel_result.clone().unwrap_or(Value::Null),
            "payload": payload_result.clone().unwrap_or(Value::Null),
        }),
    )
}

/// The routes of the loaded aircraft.
///
/// The original resolves the profile of the aircraft from the folder of
/// its SimObjects.
pub(crate) fn aircraft_routes(state: &AppState) -> AircraftRoutes {
    let snapshot = state.sim_state.snapshot();
    let title = snapshot.title.clone().unwrap_or_default();
    let installed = state.installed_aircraft.snapshot();
    let identity = resolve_identity(&title, snapshot.aircraft_folder.as_deref(), &installed);
    let catalogue = state.aircraft_profiles();
    resolve_routes(catalogue.as_deref(), &identity)
}

/// Reads the amount of fuel that the order names.
///
/// The original reads `totalKg`, then `totalFuelKg`, then `finalFuelKg`
/// and finally `fuelKg`. A missing amount means `-1`, which the original
/// refuses.
fn read_fuel_amount(payload: &Value) -> f64 {
    for name in ["totalKg", "totalFuelKg", "finalFuelKg", "fuelKg"] {
        let Some(value) = payload.get(name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        return match value {
            Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
            Value::String(text) => text.trim().parse::<f64>().unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
    }
    -1.0
}

/// The correction that the aircraft needs on the requested amount.
///
/// The original corrects the amount of the iFly 737 MAX, because its
/// electronic flight bag uses another density.
fn apply_aircraft_fuel_correction(
    route: &str,
    requested_total_kg: f64,
) -> (f64, Option<&'static str>) {
    if route == "ifly_737max" {
        return (
            requested_total_kg * 0.996_465_8,
            Some("ifly_737max_efb_density"),
        );
    }
    (requested_total_kg, None)
}

/// The total amount of fuel that the aircraft carries.
pub(crate) fn current_total_fuel_kg(ops: &dyn AircraftOps) -> f64 {
    ops.fuel_tanks()
        .iter()
        .map(|tank| tank.level_kg.max(0.0))
        .sum::<f64>()
}

/// The total capacity of the tanks of the aircraft.
fn known_total_fuel_capacity_kg(tanks: &[FuelTankStatus]) -> f64 {
    tanks
        .iter()
        .map(|tank| tank.capacity_kg.max(0.0))
        .sum::<f64>()
}

/// The total amount of fuel that the distribution asks for.
///
/// The original sums the levels of the tanks after it clamped them to the
/// capacity of every tank.
fn capacity_clamped_total_kg(tanks_data: &TanksData, tanks: &[FuelTankStatus]) -> f64 {
    tanks_data
        .levels
        .iter()
        .map(|(name, _)| {
            let capacity = tanks
                .iter()
                .find(|tank| tank.name.eq_ignore_ascii_case(name))
                .map(|tank| tank.capacity_kg)
                .unwrap_or(0.0);
            let level = tanks_data.level(name);
            if capacity > 0.0 {
                level.max(0.0).min(capacity)
            } else {
                level.max(0.0)
            }
        })
        .sum()
}

/// Writes the levels of the tanks into the simulator.
///
/// The original fills the tanks at once for an instant order and ramps
/// them up in the background for an order with a duration.
async fn apply_fuel(
    ops: &Arc<dyn AircraftOps>,
    tanks_data: &TanksData,
    tanks: &[FuelTankStatus],
    fueling_active: Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    let target = tanks_data
        .levels
        .iter()
        .map(|(name, level)| {
            let capacity = tanks
                .iter()
                .find(|tank| tank.name.eq_ignore_ascii_case(name))
                .map(|tank| tank.capacity_kg)
                .unwrap_or(0.0);
            let clamped = if capacity > 0.0 {
                level.max(0.0).min(capacity)
            } else {
                level.max(0.0)
            };
            ((*name).to_owned(), clamped)
        })
        .collect::<Vec<_>>();

    if tanks_data.duration_seconds <= 0 {
        for (tank, level) in &target {
            ops.set_fuel_tank_level_kg(tank, *level).await?;
        }
        return Ok(());
    }

    // The original starts a background task that fills the groups of the
    // priority list one after the other and answers the request at once.
    let start = tanks
        .iter()
        .map(|tank| (tank.name, tank.level_kg.max(0.0)))
        .collect::<Vec<_>>();
    let duration = tanks_data.duration_seconds;
    let ops = Arc::clone(ops);
    // The original remembers that the fuel of the aircraft runs, so that the
    // route of GSX refuses an order that would fight with it.
    fueling_active.store(true, std::sync::atomic::Ordering::Release);
    tokio::spawn(async move {
        let mut current = start
            .iter()
            .map(|(name, level)| ((*name).to_owned(), *level))
            .collect::<std::collections::BTreeMap<String, f64>>();

        let level_of = |current: &std::collections::BTreeMap<String, f64>, name: &str| {
            current
                .iter()
                .find(|(tank, _)| tank.eq_ignore_ascii_case(name))
                .map(|(_, level)| *level)
                .unwrap_or(0.0)
        };

        let total_to_add = FUELING_PRIORITY
            .iter()
            .copied()
            .flatten()
            .filter_map(|name| {
                target
                    .iter()
                    .find(|(tank, _)| tank.eq_ignore_ascii_case(name))
                    .map(|(_, level)| level - level_of(&current, name))
            })
            .map(|uplift| uplift.max(0.0))
            .sum::<f64>();
        if total_to_add <= 0.0 {
            fueling_active.store(false, std::sync::atomic::Ordering::Release);
            return;
        }

        for group in FUELING_PRIORITY {
            let active = group
                .iter()
                .filter_map(|name| {
                    target
                        .iter()
                        .find(|(tank, _)| tank.eq_ignore_ascii_case(name))
                        .map(|(tank, level)| (tank.clone(), *level))
                })
                .collect::<Vec<_>>();
            if active.is_empty() {
                continue;
            }
            let group_total = active
                .iter()
                .map(|(tank, level)| (level - level_of(&current, tank)).max(0.0))
                .sum::<f64>();
            if group_total <= 0.0 {
                continue;
            }
            let group_duration = duration as f64 * (group_total / total_to_add);
            let seconds = round_to_even(group_duration, 0).max(1.0);
            let per_tank_per_second = (group_total / seconds) / active.len() as f64;

            for _ in 0..seconds as u32 {
                for (tank, _) in &active {
                    let level = level_of(&current, tank) + per_tank_per_second;
                    if ops.set_fuel_tank_level_kg(tank, level).await.is_err() {
                        fueling_active.store(false, std::sync::atomic::Ordering::Release);
                        return;
                    }
                    current.insert(tank.clone(), level);
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }

        fueling_active.store(false, std::sync::atomic::Ordering::Release);
    });
    Ok(())
}

/// Sets the fuel of the aircraft to the target of the reset.
async fn reset_fuel(ops: &Arc<dyn AircraftOps>, target_fuel_kg: f64) -> Result<Value, String> {
    let tanks = ops.fuel_tanks();
    let tanks_data = build_distributed_tanks_data(target_fuel_kg, 0, &tanks);
    for (tank, level) in &tanks_data.levels {
        ops.set_fuel_tank_level_kg(tank, *level).await?;
    }
    Ok(json!({
        "success": true,
        "fuelPercent": 5,
        "fuelKg": round_to_even(tanks_data.total_kg(), 1),
        "detail": "The fuel of the aircraft was set to 5%.",
    }))
}

/// Clears the payload of the aircraft.
async fn reset_payload(ops: &Arc<dyn AircraftOps>) -> Result<Value, String> {
    let stations = ops.payload_stations();
    if stations.is_empty() {
        return Err("The aircraft did not report any writable payload stations.".to_owned());
    }
    for station in &stations {
        ops.set_payload_station_weight_kg(station.index, 0.0)
            .await?;
    }
    Ok(json!({
        "success": true,
        "detail": "The passenger and cargo payload of the aircraft was cleared.",
    }))
}

/// Whether one of the routes of the reset succeeded.
fn succeeded(result: &Result<Value, String>) -> bool {
    result
        .as_ref()
        .ok()
        .and_then(|value| value.get("success"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// The answer of the connector when the fuel order failed.
fn fuel_failure(detail: &str) -> FuelFailure {
    failure_value(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "success": false,
            "error": "fuel_orchestrator_failed",
            "detail": detail,
        }),
    )
}

/// The failure of an order with another answer of the connector.
pub(crate) fn failure_value(status: StatusCode, body: Value) -> FuelFailure {
    FuelFailure { status, body }
}

/// The answer of the connector when the loading check failed.
fn loading_check_failure(detail: &str) -> Response {
    let mut response = json_response(json!({
        "success": false,
        "error": "loading_check_unavailable",
        "detail": detail,
    }));
    *response.status_mut() = StatusCode::CONFLICT;
    response
}

/// The answer of the connector when the aircraft reset failed.
fn reset_failure(detail: &str) -> Response {
    let (status, payload) = reset_failure_value(detail);
    let mut response = json_response(payload);
    *response.status_mut() = status;
    response
}

/// The answer of the connector when the aircraft reset failed.
fn reset_failure_value(detail: &str) -> (StatusCode, Value) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({
            "success": false,
            "error": "aircraft_reset_failed",
            "detail": detail,
            "formResetAllowed": true,
            "aircraftReset": false,
        }),
    )
}

/// A JSON response with the content type of the original connector.
pub(crate) fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A JSON response with a status code.
pub(crate) fn error_response(status: StatusCode, value: Value) -> Response {
    let mut response = json_response(value);
    *response.status_mut() = status;
    response
}
