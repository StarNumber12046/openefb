//! The connections of the flights of efbX.
//!
//! Replicates the service that holds the flights that connect with the flight
//! of the pilot:
//!
//! - `GET /flight/connections.php?airport=<airport>&arrivalUtc=<time>&minimumMinutes=<minutes>&windowMinutes=<minutes>`
//!
//! The backend replaces the service of efbX, so it answers the connections
//! that it knows. A backend without connections answers an empty list, and
//! the client shows no other flight.

use axum::{
    extract::{RawQuery, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// Handles `GET /flight/connections.php`.
pub(crate) async fn connections(
    State(_state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let airport = query_value(query.as_deref(), "airport")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if airport.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_airport" }),
        );
    }

    let arrival = query_value(query.as_deref(), "arrivalUtc").unwrap_or_default();
    let minimum = query_value(query.as_deref(), "minimumMinutes").unwrap_or_default();
    let window = query_value(query.as_deref(), "windowMinutes").unwrap_or_default();

    json_response(
        StatusCode::OK,
        json!({
            "success": true,
            "airport": airport,
            "arrivalUtc": arrival,
            "minimumMinutes": minimum,
            "windowMinutes": window,
            "connections": [],
        }),
    )
}
