//! The restart of the tracked flight from a plan of SimBrief.
//!
//! `POST /efbx/flights/current/restart-from-simbrief` ends the flight that
//! the connector follows and starts a new one that carries the plan of
//! SimBrief that the connector holds. The original compares the identifier of
//! the plan that the request names with the identifier of the plan that it
//! holds, so that the pilot does not restart the flight with another plan.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::flight_tracker::SimBriefRestartPlan;
use super::AppState;

/// The largest body that the route accepts.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Answers `POST /efbx/flights/current/restart-from-simbrief`.
///
/// The original restarts the tracked flight from the plan of SimBrief that
/// the connector holds.
pub(crate) async fn restart_from_simbrief(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint(
            "/efbx/flights/current/restart-from-simbrief",
        );
    }

    // The original refuses the import of a plan while the disembarkation of
    // an arrival runs.
    if state.disembarkation.blocks_the_import_of_a_plan() {
        return no_store(json_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "disembarkation_in_progress",
                "detail": "disembarkation in progress, complete disembarkation via eBrief before importing next flight",
            }),
        ));
    }

    let body = match super::frontend_api::read_body(request, MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(status) => return no_store(status.into_response()),
    };
    let text = String::from_utf8_lossy(&body);
    let mut requested_request_id = String::new();
    if !text.trim().is_empty() {
        let Ok(input) = serde_json::from_str::<Value>(&text) else {
            return no_store(json_response(
                StatusCode::BAD_REQUEST,
                json!({
                    "success": false,
                    "error": "invalid_json",
                }),
            ));
        };
        requested_request_id = input
            .get("requestId")
            .map(scalar_text)
            .unwrap_or_default()
            .trim()
            .to_owned();
    }

    let Some(plan) = state.simbrief_cache.get() else {
        return no_store(json_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "simbrief_plan_not_cached",
            }),
        ));
    };

    let cached_request_id = plan
        .plan
        .get("params")
        .and_then(|params| params.get("request_id"))
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !requested_request_id.is_empty() && requested_request_id != cached_request_id {
        return no_store(json_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "simbrief_plan_changed",
                "detail": "The cached SimBrief plan changed before the new tracked flight could be started.",
            }),
        ));
    }

    let document = &plan.plan;
    let departure = clean_code(
        document
            .get("origin")
            .and_then(|origin| first_value(origin, &["icao_code", "icao"])),
        4,
    );
    let arrival = clean_code(
        document
            .get("destination")
            .and_then(|destination| first_value(destination, &["icao_code", "icao"])),
        4,
    );
    let callsign = clean_code(
        first_value(document.get("atc").unwrap_or(&Value::Null), &["callsign"]).or_else(|| {
            first_value(
                document.get("general").unwrap_or(&Value::Null),
                &["flight_number"],
            )
        }),
        16,
    );
    let registration = clean_code(
        first_value(
            document.get("aircraft").unwrap_or(&Value::Null),
            &["reg", "registration"],
        )
        .or_else(|| first_value(document.get("api_params").unwrap_or(&Value::Null), &["reg"])),
        16,
    );
    let first_officer = clean_text(
        first_value(document.get("crew").unwrap_or(&Value::Null), &["fo"]),
        64,
    );
    let origin_lat_long = read_position(document.get("origin"));
    let destination_lat_long = read_position(document.get("destination"));

    if !is_route_code(&departure) || !is_route_code(&arrival) {
        return no_store(json_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({
                "success": false,
                "error": "simbrief_route_invalid",
                "detail": "The imported SimBrief plan does not contain valid departure and arrival ICAOs.",
            }),
        ));
    }

    let restart = state.flight_tracker.restart_from_simbrief(
        &SimBriefRestartPlan {
            departure: departure.clone(),
            arrival: arrival.clone(),
            callsign: callsign.clone(),
            registration: registration.clone(),
            first_officer: first_officer.clone(),
            navlog: document.get("navlog").cloned(),
            origin_lat_long,
            destination_lat_long,
        },
        |flight| {
            // The original writes the flight that ended into the logbook of
            // the account before it starts the new flight.
            !matches!(
                state.append_tracked_flight(flight),
                super::tracked_logbook::AppendOutcome::Failed
            )
        },
    );

    if let Some(error) = restart.error {
        let (status, detail) = describe_failure(error);
        return no_store(json_response(
            status,
            json!({
                "success": false,
                "error": error,
                "detail": detail,
                "previousFlightId": restart.previous_flight_id,
            }),
        ));
    }

    no_store(json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "requestId": cached_request_id,
            "previousFlightId": restart.previous_flight_id,
            "newFlightId": restart.new_flight_id,
            "previousFlightLogged": restart.previous_flight_logged,
            "departure": departure,
            "arrival": arrival,
            "callsign": callsign,
        }),
    ))
}

/// The status and the detail of a failure of the restart.
fn describe_failure(error: &str) -> (StatusCode, &'static str) {
    match error {
        "no_current_flight" => (
            StatusCode::CONFLICT,
            "There is no current tracked flight to break.",
        ),
        "sim_snapshot_unavailable" => (
            StatusCode::CONFLICT,
            "No live simulator snapshot is available yet.",
        ),
        "sim_snapshot_stale" => (
            StatusCode::CONFLICT,
            "The simulator data is stale, so efbX will not create a new tracked flight from it.",
        ),
        "simbrief_route_invalid" => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "The imported SimBrief plan does not contain valid departure and arrival ICAOs.",
        ),
        "previous_flight_finalisation_failed" => (
            StatusCode::SERVICE_UNAVAILABLE,
            "The existing flight could not yet be safely written to the logbook, so it has been retained.",
        ),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The current flight could not be restarted from SimBrief.",
        ),
    }
}

/// The first value of the fields of an object.
///
/// The original reads the first field that the object carries.
fn first_value(object: &Value, fields: &[&str]) -> Option<Value> {
    if !object.is_object() {
        return None;
    }
    for field in fields {
        if let Some(value) = object.get(*field) {
            if !value.is_null() {
                return Some(value.clone());
            }
        }
    }
    None
}

/// The position of the airport of the plan.
///
/// The original reads the latitude and the longitude of the airport and
/// refuses the values that lie outside of the earth.
fn read_position(airport: Option<&Value>) -> Option<[f64; 2]> {
    let airport = airport?;
    let latitude = airport.get("pos_lat").and_then(Value::as_f64)?;
    let longitude = airport.get("pos_long").and_then(Value::as_f64)?;
    if !latitude.is_finite() || !longitude.is_finite() {
        return None;
    }
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return None;
    }
    Some([latitude, longitude])
}

/// The code of an airport of the plan.
///
/// The original keeps the letters and the digits of the value, writes them in
/// upper case and cuts them at the given length.
fn clean_code(value: Option<Value>, maximum_length: usize) -> String {
    let text = value.as_ref().map(scalar_text).unwrap_or_default();
    let cleaned: String = text
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
        .collect();
    cleaned.chars().take(maximum_length).collect()
}

/// The text of a value of the plan.
///
/// The original keeps the text of the value and cuts it at the given length.
fn clean_text(value: Option<Value>, maximum_length: usize) -> String {
    let text = value.as_ref().map(scalar_text).unwrap_or_default();
    text.trim().chars().take(maximum_length).collect()
}

/// Whether a value is the identifier of an airport.
fn is_route_code(value: &str) -> bool {
    value.len() == 4
        && value
            .chars()
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit())
}

/// The text of a value of the plan.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// A JSON response of the route.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Keeps the answer of the route out of the caches.
fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{clean_code, clean_text, first_value, is_route_code, read_position};
    use serde_json::json;

    #[test]
    fn reads_the_first_field_of_an_object() {
        let object = json!({ "icao": "EDMM", "icao_code": "EDMM" });
        assert_eq!(
            first_value(&object, &["icao_code", "icao"]),
            Some(json!("EDMM"))
        );
        assert_eq!(first_value(&json!({}), &["icao"]), None);
    }

    #[test]
    fn cleans_the_codes_of_the_plan() {
        assert_eq!(clean_code(Some(json!(" edmm ")), 4), "EDMM");
        assert_eq!(clean_code(Some(json!("EDMM-E")), 4), "EDMM");
        assert_eq!(clean_code(None, 4), "");
        assert_eq!(clean_text(Some(json!("  Jane Doe ")), 64), "Jane Doe");
    }

    #[test]
    fn knows_the_identifier_of_an_airport() {
        assert!(is_route_code("EDMM"));
        assert!(is_route_code("K1A0"));
        assert!(!is_route_code("EDM"));
        assert!(!is_route_code("edmm"));
    }

    #[test]
    fn reads_the_position_of_an_airport() {
        let airport = json!({ "pos_lat": 48.3538, "pos_long": 11.7861 });
        assert_eq!(read_position(Some(&airport)), Some([48.3538, 11.7861]));
        let broken = json!({ "pos_lat": 200.0, "pos_long": 11.0 });
        assert_eq!(read_position(Some(&broken)), None);
    }
}
