//! The development taxi-in of the flight of the pilot.
//!
//! The original connector answers `POST /efbx/dev/flights/taxi-in` so that
//! the developers of efbX may exercise the arrival and the disembarkation of
//! the flight without flying it. The route only accepts the requests of the
//! computer of the pilot.
//!
//! The port keeps the same guard, the same refusals and the same answer.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line
//! 42672, and the method of the tracker of the flight in `FlightTracker.cs`
//! at the line 379.

use std::net::IpAddr;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The message that the original publishes when the development taxi-in
/// worked.
const MESSAGE: &str = "Stop and shut down all engines to exercise normal arrival and \
disembarkation. This test will be recorded in the logbook.";

/// Answers `POST /efbx/dev/flights/taxi-in`.
///
/// The original only accepts the request of the computer of the pilot, and it
/// answers the refusal of the tracker of the flight with the number 409.
pub(crate) async fn taxi_in(
    State(state): State<AppState>,
    method: Method,
    remote: Option<IpAddr>,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/dev/flights/taxi-in");
    }

    // The original only lets the computer of the pilot exercise the arrival.
    if !remote.is_some_and(|address| address.is_loopback()) {
        return failure(StatusCode::FORBIDDEN, "development_endpoint_local_only");
    }

    match state.flight_tracker.enter_development_taxi_in() {
        Ok(result) => json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "flightId": result.flight_id,
                "flightPhase": result.flight_phase,
                "development": true,
                "message": MESSAGE,
            }),
        ),
        // The original refuses the development taxi-in with the number 409
        // and with the message of the exception.
        Err(message) => failure(StatusCode::CONFLICT, &message),
    }
}

/// A JSON response of the route.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The failure of the route.
fn failure(status: StatusCode, error: &str) -> Response {
    json_response(
        status,
        json!({
            "success": false,
            "error": error,
        }),
    )
}
