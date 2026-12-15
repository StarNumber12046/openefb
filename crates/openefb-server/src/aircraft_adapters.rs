//! The adapters of the aircraft that eBrief supports.
//!
//! The original connector answers the routes of the adapters of the aircraft
//! here:
//!
//! - `POST /ini/setfuel` writes the total fuel of the aircraft.
//! - `POST /tfdi/md11/setfuel` writes the fuel of the TFDi MD-11.
//! - `GET /efbx/fenix/fuel/capacity` reads the capacity of the fuel of the
//!   Fenix aircraft.
//! - `POST /efbx/fenix/fuel/planned` writes the planned fuel of the Fenix
//!   aircraft.
//!
//! The adapters that write the fuel of their aircraft use the SimConnect
//! session of the connector. The routes only need to read the route of the
//! aircraft and to ask for a write, so the port puts that behind the seam of
//! the operations on the aircraft.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::aircraft_ops::AircraftOps;
use crate::sim_state::round_to_even;

use super::frontend_api::read_body;
use super::fuel_api::json_response;
use super::AppState;

/// The largest body that the fuel routes of the aircraft accept.
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The largest body that the route of the planned fuel accepts.
///
/// The original refuses a body that is larger than eight kilobytes.
const MAX_PLANNED_FUEL_BODY_BYTES: usize = 8 * 1024;

/// The route of the payload of the Fenix aircraft.
const FENIX_PAYLOAD_ROUTE: &str = "fenix_graphql";

/// The response of `POST /ini/setfuel`.
///
/// The original connector parses the body as a dictionary of numbers, writes
/// the total fuel of the aircraft with the adapter of the route of the
/// aircraft and names the route that it used.
pub(crate) async fn ini_set_fuel(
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

    // The original parses the whole body as a dictionary of numbers, so a
    // value that is not a number makes the whole document fail.
    let values = match parse_number_dictionary(&body) {
        Ok(values) => values,
        Err(message) => {
            return text_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Error: {message}"),
            )
        }
    };

    // The original refuses a body that does not name the amount of the fuel.
    let Some(total_kg) = values.get("totalKg").copied() else {
        return text_response(StatusCode::BAD_REQUEST, "Missing or invalid 'totalKg'.");
    };

    let route = super::fuel_api::aircraft_routes(&state).fuel_route;
    let ops = match aircraft_ops(&state) {
        Ok(ops) => ops,
        Err(detail) => {
            return text_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Error: {detail}"),
            );
        }
    };
    if let Err(detail) = super::aircraft_fuel::write_total_fuel_target(&ops, route, total_kg).await
    {
        return text_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Error: {detail}"),
        );
    }

    text_response(
        StatusCode::OK,
        &format!("INI fuel target set to {total_kg} kg using route {route}."),
    )
}

/// The response of `POST /tfdi/md11/setfuel`.
///
/// The original connector refuses an empty body, a body that is not a
/// document and an amount of fuel that is negative. It then writes the fuel
/// of the TFDi MD-11, at once or in the background.
pub(crate) async fn tfdi_md11_set_fuel(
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
    if text.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "empty_body",
            }),
        );
    }
    let Ok(payload) = serde_json::from_str::<Value>(&text) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "invalid_json",
            }),
        );
    };

    // The original reads the amount of the fuel from the first of the three
    // fields that holds one and falls back to zero when none of them holds
    // a number.
    let final_fuel_kg =
        read_optional_number(&payload, &["totalKg", "finalFuelKg", "fuelKg"]).unwrap_or(0.0);
    let duration = read_optional_integer(&payload, &["duration", "durationSeconds"]).unwrap_or(0);

    if final_fuel_kg < 0.0 {
        return error_response(
            StatusCode::BAD_REQUEST,
            json!({
                "success": false,
                "error": "missing_or_invalid_fuel",
                "detail": "Send totalKg, finalFuelKg, or fuelKg with a value of 0 or greater.",
            }),
        );
    }

    let current_fuel_kg = current_total_fuel_kg(&state);

    // The original writes the fuel of the MD-11 through the electronic flight
    // bag of the aircraft: it writes the register of the fuel, reads it back
    // and writes the tanks of the aircraft only when the register holds the
    // amount that it asked for.
    let ops = match aircraft_ops(&state) {
        Ok(ops) => ops,
        Err(detail) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "success": false,
                    "error": detail,
                }),
            );
        }
    };

    if duration > 0 {
        // The original ramps the fuel of the aircraft up in the background
        // and answers the request at once.
        super::aircraft_fuel::spawn_tfdi_md11_progressive_fuel(
            std::sync::Arc::clone(&ops),
            current_fuel_kg,
            final_fuel_kg,
            duration,
        );
        return json_response(json!({
            "success": true,
            "aircraft": "TFDi MD-11",
            "mode": "progressive",
            "currentFuelKg": round_to_even(current_fuel_kg, 1),
            "finalFuelKg": round_to_even(final_fuel_kg, 1),
            "finalFuelLb": round_to_even(
                final_fuel_kg * super::aircraft_fuel::POUNDS_PER_KILOGRAM,
                1,
            ),
            "duration": duration,
        }));
    }

    match super::aircraft_fuel::write_tfdi_md11_fuel(&ops, final_fuel_kg).await {
        Ok(_) => json_response(json!({
            "success": true,
            "aircraft": "TFDi MD-11",
            "mode": "instant",
            "currentFuelKg": round_to_even(current_fuel_kg, 1),
            "finalFuelKg": round_to_even(final_fuel_kg, 1),
            "finalFuelLb": round_to_even(
                final_fuel_kg * super::aircraft_fuel::POUNDS_PER_KILOGRAM,
                1,
            ),
        })),
        Err(detail) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": detail,
            }),
        ),
    }
}

/// The response of `GET /efbx/fenix/fuel/capacity`.
///
/// The original connector reads the capacity of the fuel of the Fenix
/// aircraft through its GraphQL service. It refuses an aircraft that is not
/// a Fenix aircraft.
pub(crate) async fn fenix_fuel_capacity(State(state): State<AppState>, method: Method) -> Response {
    let mut response = if method != Method::GET {
        error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({
                "success": false,
                "error": "get_required",
            }),
        )
    } else if super::fuel_api::aircraft_routes(&state).payload_route != FENIX_PAYLOAD_ROUTE {
        error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "fenix_not_detected",
            }),
        )
    } else {
        match state.fenix.as_ref() {
            Some(client) => {
                match client.fuel_capacity().await {
                    Ok(capacity) => json_response(json!({
                        "success": true,
                        "typeCode": capacity.type_code,
                        "actCount": capacity.act_count,
                        "maxFuelCapacityKg": capacity.capacity_kg,
                        "capacitySource": "fenix_graphql_settings",
                    })),
                    Err(error) => {
                        tracing::warn!("the capacity of the fuel of the Fenix aircraft is unavailable: {error}");
                        error_response(
                            StatusCode::SERVICE_UNAVAILABLE,
                            json!({
                                "success": false,
                                "error": "fenix_fuel_capacity_unavailable",
                            }),
                        )
                    }
                }
            }
            None => error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "success": false,
                    "error": "fenix_fuel_capacity_unavailable",
                }),
            ),
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// The response of `POST /efbx/fenix/fuel/planned`.
///
/// The original connector writes the planned fuel of the electronic flight
/// bag of the Fenix aircraft and the fuel target of the aircraft. It refuses
/// a plan of SimBrief that changed and an amount that does not fit in the
/// tanks of the aircraft.
pub(crate) async fn fenix_planned_fuel(
    State(state): State<AppState>,
    method: Method,
    headers: axum::http::HeaderMap,
    request: Request,
) -> Response {
    let response = if method != Method::POST {
        error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({
                "success": false,
                "error": "post_required",
            }),
        )
    } else if !same_origin_request(&headers) {
        error_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "cross_origin_denied",
            }),
        )
    } else if request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .is_some_and(|length| length > MAX_PLANNED_FUEL_BODY_BYTES)
    {
        error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({
                "success": false,
                "error": "request_too_large",
            }),
        )
    } else if super::fuel_api::aircraft_routes(&state).payload_route != FENIX_PAYLOAD_ROUTE {
        error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "fenix_not_detected",
            }),
        )
    } else {
        let body = match read_body(request, MAX_PLANNED_FUEL_BODY_BYTES).await {
            Ok(body) => body,
            Err(_) => {
                return planned_fuel_response(error_response(
                    StatusCode::BAD_REQUEST,
                    json!({
                        "success": false,
                        "error": "invalid_json",
                    }),
                ))
            }
        };
        let text = String::from_utf8_lossy(&body);
        let Ok(payload) = serde_json::from_str::<Value>(&text) else {
            return planned_fuel_response(error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            ));
        };

        // The original refuses a plan of SimBrief that is not the plan that
        // it holds. The port does not hold a plan of SimBrief yet, because
        // the import of the plan of the Fenix aircraft needs the hidden
        // window that drives the electronic flight bag of the aircraft.
        let request_id = payload
            .get("requestId")
            .map(super::door_api::json_text)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let cached_request_id = state
            .simbrief_request_id
            .read()
            .ok()
            .map(|cached| cached.trim().to_owned())
            .unwrap_or_default();
        if request_id.is_empty() || request_id != cached_request_id {
            return planned_fuel_response(error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "simbrief_plan_changed",
                }),
            ));
        }

        // The original accepts an amount of fuel that is a whole number of
        // kilograms between zero and a hundred thousand.
        let Some(requested_kg) = read_optional_number(&payload, &["fuelKg"]) else {
            return planned_fuel_response(error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_planned_fuel",
                }),
            ));
        };
        if !requested_kg.is_finite()
            || requested_kg < 0.0
            || requested_kg > 100_000.0
            || (requested_kg - requested_kg.round()).abs() > 0.0001
        {
            return planned_fuel_response(error_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_planned_fuel",
                }),
            ));
        }
        let fuel_kg = requested_kg.round() as i32;

        let Some(client) = state.fenix.as_ref() else {
            return planned_fuel_response(error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({
                    "success": false,
                    "error": "fenix_fuel_capacity_unavailable",
                }),
            ));
        };
        let capacity = match client.fuel_capacity().await {
            Ok(capacity) => capacity,
            Err(error) => {
                tracing::warn!(
                    "the capacity of the fuel of the Fenix aircraft is unavailable: {error}"
                );
                return planned_fuel_response(error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({
                        "success": false,
                        "error": "fenix_fuel_capacity_unavailable",
                    }),
                ));
            }
        };
        if fuel_kg > capacity.capacity_kg {
            return planned_fuel_response(error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "fenix_fuel_over_capacity",
                    "maxFuelCapacityKg": capacity.capacity_kg,
                }),
            ));
        }

        match client.write_planned_fuel(fuel_kg).await {
            Ok(()) => json_response(json!({
                "success": true,
                "requestId": request_id,
                "fuelKg": fuel_kg,
                "verified": true,
            })),
            Err(error) => error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "error": "fenix_planned_fuel_failed",
                    "detail": error,
                }),
            ),
        }
    };
    planned_fuel_response(response)
}

/// Adds the header that keeps the answer of the planned fuel out of the
/// caches of the browser.
fn planned_fuel_response(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Whether the request comes from the connector itself.
///
/// The original refuses a request whose origin does not name the authority
/// of the request. The connector only serves the loopback interface over
/// plain HTTP, so the origin has to name the same host as the request.
pub(crate) fn same_origin_request(headers: &axum::http::HeaderMap) -> bool {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim();
    if origin.is_empty() {
        return true;
    }
    let Ok(uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    if uri.scheme_str() != Some("http") {
        return false;
    }
    let Some(authority) = uri.authority().map(|authority| authority.as_str()) else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim();
    host.eq_ignore_ascii_case(authority)
}

/// The operations on the aircraft that the adapters use.
fn aircraft_ops(state: &AppState) -> Result<std::sync::Arc<dyn AircraftOps>, String> {
    state
        .aircraft_ops()
        .ok_or_else(|| "SimConnect is not connected.".to_owned())
}

/// The total amount of fuel that the aircraft carries.
fn current_total_fuel_kg(state: &AppState) -> f64 {
    let Some(ops) = state.aircraft_ops() else {
        return 0.0;
    };
    ops.fuel_tanks()
        .iter()
        .map(|tank| tank.level_kg.max(0.0))
        .sum::<f64>()
}

/// Parses the body of a request as a dictionary of numbers.
///
/// The original parses the body with `DeserializeObject<Dictionary<string,
/// double>>`, so a value that is not a number makes the whole document fail.
fn parse_number_dictionary(body: &[u8]) -> Result<std::collections::BTreeMap<String, f64>, String> {
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let document: Value = serde_json::from_str(text)
        .map_err(|_| "The request body could not be read as a document of numbers.".to_owned())?;
    let Value::Object(object) = document else {
        return Err("The request body could not be read as a document of numbers.".to_owned());
    };
    let mut values = std::collections::BTreeMap::new();
    for (name, value) in object {
        let number = match value {
            Value::Number(number) => number.as_f64(),
            Value::Null => Some(0.0),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        };
        let Some(number) = number else {
            return Err("The request body could not be read as a document of numbers.".to_owned());
        };
        values.insert(name, number);
    }
    Ok(values)
}

/// Reads the first of the named fields that holds a number.
///
/// The original reads the fields of the body with `Value<double?>()`, so a
/// text that holds a number is read as one.
fn read_optional_number(payload: &Value, names: &[&str]) -> Option<f64> {
    for name in names {
        let Some(value) = payload.get(*name) else {
            continue;
        };
        match value {
            Value::Number(number) => return number.as_f64(),
            Value::String(text) => return text.trim().parse::<f64>().ok(),
            _ => continue,
        }
    }
    None
}

/// Reads the first of the named fields that holds a whole number.
fn read_optional_integer(payload: &Value, names: &[&str]) -> Option<i32> {
    read_optional_number(payload, names).map(|value| value as i32)
}

/// A JSON response with a status code.
fn error_response(status: StatusCode, value: Value) -> Response {
    let mut response = json_response(value);
    *response.status_mut() = status;
    response
}

/// The text answer of the original connector.
fn text_response(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

#[cfg(test)]
mod tests {
    use super::{parse_number_dictionary, read_optional_integer, read_optional_number};
    use serde_json::json;

    #[test]
    fn reads_a_dictionary_of_numbers() {
        let values = parse_number_dictionary(br#"{"totalKg": 1200, "other": "5"}"#)
            .expect("the document of the request");
        assert_eq!(values.get("totalKg"), Some(&1200.0));
        assert_eq!(values.get("other"), Some(&5.0));
    }

    #[test]
    fn refuses_a_value_that_is_not_a_number() {
        assert!(parse_number_dictionary(br#"{"totalKg": "heavy"}"#).is_err());
        assert!(parse_number_dictionary(br#"{"totalKg": true}"#).is_err());
        assert!(parse_number_dictionary(b"not json").is_err());
        assert!(parse_number_dictionary(b"[]").is_err());
    }

    #[test]
    fn reads_the_first_field_that_holds_a_number() {
        let payload = json!({ "finalFuelKg": 42.0, "fuelKg": 7.0 });
        assert_eq!(
            read_optional_number(&payload, &["totalKg", "finalFuelKg"]),
            Some(42.0)
        );
        assert_eq!(read_optional_integer(&payload, &["duration"]), None);
        let payload = json!({ "durationSeconds": 30 });
        assert_eq!(
            read_optional_integer(&payload, &["duration", "durationSeconds"]),
            Some(30)
        );
    }
}
