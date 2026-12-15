//! The payload route of the connector.
//!
//! The original connector answers `POST /efbx/setpayload` with the plan
//! that it wrote into the payload stations of the aircraft. The route
//! supports the generic stations of Microsoft Flight Simulator. The
//! adapters of the other aircraft are part of the aircraft integration
//! milestone, so the port reports them as unavailable for now.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::aircraft_context::aircraft_reset_block_reason;
use crate::aircraft_ops::{AircraftOps, PayloadStationInfo};
use crate::fuel_core::{
    apply_load_plan, capture_payload_load_plan, distribute_payload_evenly, payload_input_mode,
    read_payload_order, requested_passenger_kg, requested_payload_kg, round_weight,
    PayloadOrderError,
};
use crate::sim_state::round_to_even;

use super::frontend_api::read_body;
use super::fuel_api::{error_response, json_response};
use super::AppState;

/// The largest body that the payload route accepts.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The detail of an aircraft that eBrief does not support.
const UNSUPPORTED_AIRCRAFT: &str =
    "This aircraft is not supported by eBrief, or its aircraft folder has not been identified yet.";

/// The response of `POST /efbx/setpayload`.
///
/// The original connector refuses a body that it cannot read, refuses an
/// order that names the passengers twice, refuses a weight of one passenger
/// that is not positive and refuses an order that names no mode or more
/// than one mode. It then writes the weights into the payload stations of
/// the aircraft.
pub(crate) async fn payload_set(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    // The original requires a supported aircraft before it reads the body.
    let routes = super::fuel_api::aircraft_routes(&state);
    if !routes.supported {
        return payload_failure(StatusCode::CONFLICT, UNSUPPORTED_AIRCRAFT);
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
                "detail": "Payload request body must be valid JSON.",
            }),
        );
    };
    if !payload.is_object() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
                "detail": "Payload request body must be valid JSON.",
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

    let order = match read_payload_order(&payload) {
        Ok(order) => order,
        Err(error) => return payload_order_error(error),
    };

    let Some(ops) = state.aircraft_ops() else {
        return payload_failure(StatusCode::CONFLICT, "SimConnect is not connected.");
    };

    let empty_weight_kg = ops.empty_weight_kg();
    let input_mode = payload_input_mode(&order);

    if order.zfw_kg.is_some() && routes.payload_route != "fenix_graphql" {
        let zfw_kg = order.zfw_kg.unwrap_or_default();
        if zfw_kg < empty_weight_kg {
            return error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "zfw_below_empty_weight",
                    "detail": format!(
                        "zfwKg must be at least the aircraft empty weight of {empty_weight_kg:.1} kg."
                    ),
                }),
            );
        }
    }

    let requested_payload_kg = requested_payload_kg(&order, empty_weight_kg);

    // The adapters of the other aircraft are not ported yet.
    if routes.payload_route != "generic_msfs_stations" {
        return payload_failure(
            StatusCode::CONFLICT,
            &format!(
                "The payload adapter of the route '{}' is not available yet.",
                routes.payload_route
            ),
        );
    }

    let stations = writable_stations(&ops);
    if stations.is_empty() {
        return payload_failure(
            StatusCode::CONFLICT,
            "The aircraft did not report any writable payload stations.",
        );
    }

    let has_split_mode = order.passenger_weight_kg.is_some()
        || order.passenger_count.is_some()
        || order.cargo_weight_kg.is_some();

    let mut assignments: Vec<(i64, f64)> = Vec::new();
    if has_split_mode {
        let requested_passenger_kg = requested_passenger_kg(&order);
        let requested_cargo_kg = order.cargo_weight_kg.unwrap_or_default();
        let named = stations
            .iter()
            .map(|station| (station.index, station.name.clone()))
            .collect::<Vec<_>>();
        let plan = match capture_payload_load_plan(
            &named,
            requested_passenger_kg,
            requested_cargo_kg,
            &routes.passenger_station_indices,
            &routes.cargo_station_indices,
        ) {
            Ok(plan) => plan,
            Err(detail) => return payload_failure(StatusCode::CONFLICT, &detail),
        };
        let (passengers, cargo) = apply_load_plan(&plan);
        assignments.extend(passengers);
        assignments.extend(cargo);
    } else {
        let indices = stations
            .iter()
            .map(|station| station.index)
            .collect::<Vec<_>>();
        match distribute_payload_evenly(&indices, requested_payload_kg) {
            Ok(values) => assignments.extend(values),
            Err(detail) => return payload_failure(StatusCode::CONFLICT, &detail),
        }
    }

    // The original refuses a station outside the range of one to twenty
    // four and a weight that is not a positive number.
    for (index, weight) in &assignments {
        if *index < 1 || *index > 24 {
            return payload_failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Payload station {index} is outside the supported range 1-24."),
            );
        }
        if !weight.is_finite() || *weight < 0.0 {
            return payload_failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Payload station {index} has an invalid weight."),
            );
        }
    }

    for (index, weight) in &assignments {
        if let Err(detail) = ops.set_payload_station_weight_kg(*index, *weight).await {
            return payload_failure(StatusCode::INTERNAL_SERVER_ERROR, &detail);
        }
    }

    let applied_payload_kg = assignments.iter().map(|(_, weight)| *weight).sum::<f64>();
    // The original publishes the progress of the loading of the payload and
    // the state of the zero fuel weight, so that the route of the state of
    // the fuel may show them.
    let passengers = order.passenger_count.unwrap_or_default().max(0.0) as i64;
    state
        .fueling_status()
        .set_payload_progress(&crate::simdata::PayloadProgress {
            available: true,
            active: false,
            passengers_loaded: passengers,
            passengers_target: passengers,
            cargo_loaded_kg: applied_payload_kg,
            cargo_target_kg: requested_payload_kg,
            delivery_method: input_mode.name().to_owned(),
            route: routes.payload_route.to_owned(),
            zfw: Value::Null,
        });
    let zfw_kg = round_to_even(empty_weight_kg + applied_payload_kg, 1);
    state.fueling_status().set_payload_zfw(json!({
        "State": "matched",
        "Matched": true,
        "CapacityLimited": false,
        "MinimumLimited": false,
        "Completed": true,
        "TargetKg": zfw_kg,
        "ActualKg": zfw_kg,
        "DifferenceKg": 0,
        "ToleranceKg": 0,
        "CommandedKg": zfw_kg,
        "Detail": "",
    }));
    let station_response = stations
        .iter()
        .filter_map(|station| {
            assignments
                .iter()
                .find(|(index, _)| *index == station.index)
                .map(|(_, weight)| {
                    json!({
                        "index": station.index,
                        "name": if station.name.trim().is_empty() {
                            format!("Station {}", station.index)
                        } else {
                            station.name.clone()
                        },
                        "weightKg": round_weight(*weight),
                    })
                })
        })
        .collect::<Vec<_>>();

    json_response(json!({
        "success": true,
        "aircraftTitle": ops.aircraft_title(),
        "route": routes.payload_route,
        "routeLabel": routes.payload_label,
        "matchedBy": routes.payload_matched_by,
        "inputMode": input_mode.name(),
        "emptyWeightKg": round_to_even(empty_weight_kg, 1),
        "requestedPayloadKg": round_to_even(requested_payload_kg, 1),
        "appliedPayloadKg": round_to_even(applied_payload_kg, 1),
        "appliedZfwKg": round_to_even(empty_weight_kg + applied_payload_kg, 1),
        "passengerWeightKg": match order.passenger_weight_kg {
            Some(value) => Value::from(round_to_even(value, 1)),
            None => Value::Null,
        },
        "passengerCount": match order.passenger_count {
            Some(value) => Value::from(round_to_even(value, 0) as i64),
            None => Value::Null,
        },
        "cargoWeightKg": match order.cargo_weight_kg {
            Some(value) => Value::from(round_to_even(value, 1)),
            None => Value::Null,
        },
        "stations": station_response,
    }))
}

/// The payload stations that the connector may write.
///
/// The original keeps the stations whose index lies between one and
/// twenty four and orders them by their index.
fn writable_stations(ops: &Arc<dyn AircraftOps>) -> Vec<PayloadStationInfo> {
    let mut stations = ops
        .payload_stations()
        .into_iter()
        .filter(|station| station.index >= 1 && station.index <= 24)
        .collect::<Vec<_>>();
    stations.sort_by_key(|station| station.index);
    stations
}

/// The answer of the connector when the order of the payload is invalid.
fn payload_order_error(error: PayloadOrderError) -> Response {
    let (error, detail) = match error {
        PayloadOrderError::AmbiguousPassengerValue => (
            "ambiguous_passenger_value",
            "Send passengerCount or passengerWeightKg, not both.",
        ),
        PayloadOrderError::InvalidPassengerCount => {
            ("invalid_passenger_count", "passengerCount is too large.")
        }
        PayloadOrderError::InvalidPassengerWeight => (
            "invalid_passenger_weight",
            "passengerWeightPerPersonKg must be greater than zero.",
        ),
        PayloadOrderError::InvalidPayloadMode => (
            "invalid_payload_mode",
            "Send payloadWeightKg by itself, zfwKg by itself, passenger/cargo values by themselves, or a complete plan containing zfwKg plus passenger/cargo values.",
        ),
    };
    error_response(
        StatusCode::BAD_REQUEST,
        json!({
            "success": false,
            "error": error,
            "detail": detail,
        }),
    )
}

/// The answer of the connector when the payload order failed.
fn payload_failure(status: StatusCode, detail: &str) -> Response {
    let mut response = json_response(json!({
        "success": false,
        "error": "payload_set_failed",
        "detail": detail,
    }));
    *response.status_mut() = status;
    response
}
