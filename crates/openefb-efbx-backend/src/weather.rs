//! The weather of the airports.
//!
//! Replicates the service of the weather of efbX:
//!
//! - `GET /v1/aviation?ids=<airport>,<airport>`
//!
//! The backend replaces the service, so it answers the weather that it holds
//! below its own data root. A station that the backend does not know is
//! absent from the answer.

use axum::{
    body::Body,
    extract::{RawQuery, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::{json, Map, Value};
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// The largest number of the stations of a request.
const MAXIMUM_STATIONS: usize = 100;

/// Handles `GET /v1/aviation`.
///
/// The request names the stations of the weather in the field `ids`.
pub(crate) async fn aviation(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let requested = query_value(query.as_deref(), "ids").unwrap_or_default();
    let stations: Vec<String> = requested
        .split(',')
        .map(str::trim)
        .filter(|station| !station.is_empty())
        .map(|station| station.to_uppercase())
        .collect();

    if stations.is_empty() || stations.len() > MAXIMUM_STATIONS {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_weather_stations" }),
        );
    }
    if stations.iter().any(|station| !is_weather_station(station)) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid_weather_stations" }),
        );
    }

    let mut answer = Map::new();
    for station in &stations {
        let Some(metar) = state
            .store()
            .read_asset(&format!("weather/{station}.json"))
        else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&metar) else {
            continue;
        };
        answer.insert(station.clone(), value);
    }

    let mut response = Response::new(Body::from(
        serde_json::to_vec(&Value::Object(answer)).unwrap_or_else(|_| b"{}".to_vec()),
    ));
    *response.status_mut() = StatusCode::OK;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Whether the name of a station is a name that the original accepts.
fn is_weather_station(station: &str) -> bool {
    station.len() == 4
        && station
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::is_weather_station;

    #[test]
    fn accepts_only_the_names_of_the_stations() {
        assert!(is_weather_station("EGLL"));
        assert!(is_weather_station("KBOS"));
        assert!(!is_weather_station("EGL"));
        assert!(!is_weather_station("egll"));
        assert!(!is_weather_station("EGL!"));
    }
}
