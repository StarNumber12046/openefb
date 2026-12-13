//! The airport routes of the connector.
//!
//! `GET /efbx/airports` publishes the airport lookup table and
//! `GET /efbx/airports/nearest` names the airport that is closest to a
//! position. The original connector answers `503` until the lookup table is
//! built from the cached airport dataset.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::json;

use super::airports::AirportLookupItem;
use super::frontend_api::unknown_post_endpoint;
use super::AppState;

/// The response of `GET /efbx/airports`.
pub(crate) async fn airport_list(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/airports");
    }

    match state.airports.snapshot() {
        Some(items) => {
            let mut response = json_response(json!(items));
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            response
        }
        None => {
            let mut response =
                json_response(json!({ "success": false, "error": "airport_data_not_ready" }));
            *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            response
        }
    }
}

/// The response of `GET /efbx/airports/nearest`.
pub(crate) async fn nearest_airport(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method == Method::POST {
        return unknown_post_endpoint("/efbx/airports/nearest");
    }

    let parameters = parse_query(query.unwrap_or_default());
    let (Some(latitude), Some(longitude)) = (
        parameters
            .iter()
            .find(|(name, _)| name == "lat")
            .and_then(|(_, value)| parse_double(value)),
        parameters
            .iter()
            .find(|(name, _)| name == "lon")
            .and_then(|(_, value)| parse_double(value)),
    ) else {
        let mut response =
            json_response(json!({ "success": false, "error": "invalid_coordinates" }));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return response;
    };

    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        let mut response =
            json_response(json!({ "success": false, "error": "invalid_coordinates" }));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return response;
    }

    let mut max_distance_nm = 5.0;
    if let Some(requested) = parameters
        .iter()
        .find(|(name, _)| name == "maxDistanceNm")
        .and_then(|(_, value)| parse_double(value))
    {
        max_distance_nm = requested.clamp(0.1, 50.0);
    }

    let Some(items) = state.airports.snapshot() else {
        let mut response =
            json_response(json!({ "success": false, "error": "airport_data_not_ready" }));
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        return response;
    };

    let ident = find_nearest_airport_ident(&items, latitude, longitude, max_distance_nm);
    let mut response = json_response(json!({
        "success": true,
        "found": !ident.is_empty(),
        "ident": ident,
        "maxDistanceNm": max_distance_nm,
    }));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
}

/// Names the airport that is closest to a position.
///
/// The original walks the whole lookup table and keeps the closest airport
/// that is within the requested distance.
fn find_nearest_airport_ident(
    items: &[AirportLookupItem],
    latitude: f64,
    longitude: f64,
    max_distance_nm: f64,
) -> String {
    let mut best: Option<&AirportLookupItem> = None;
    let mut best_distance = f64::MAX;
    for airport in items {
        let distance = great_circle_distance_nm(
            latitude,
            longitude,
            airport.latitude_deg,
            airport.longitude_deg,
        );
        if distance < best_distance {
            best_distance = distance;
            best = Some(airport);
        }
    }

    match best {
        Some(airport) if best_distance <= max_distance_nm => airport.ident.clone(),
        _ => String::new(),
    }
}

/// The distance between two positions in nautical miles.
fn great_circle_distance_nm(
    latitude_one: f64,
    longitude_one: f64,
    latitude_two: f64,
    longitude_two: f64,
) -> f64 {
    let to_radians = |degrees: f64| degrees * std::f64::consts::PI / 180.0;
    let delta_latitude = to_radians(latitude_two - latitude_one);
    let delta_longitude = to_radians(longitude_two - longitude_one);
    let a = (delta_latitude / 2.0).sin().powi(2)
        + to_radians(latitude_one).cos()
            * to_radians(latitude_two).cos()
            * (delta_longitude / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    3440.065 * c
}

/// Reads the parameters of a query string.
fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((name, value)) => (decode(name), decode(value)),
            None => (decode(pair), String::new()),
        })
        .collect()
}

/// Decodes the percent escapes of a query parameter.
fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        decoded.push(byte);
                        index += 3;
                    }
                    Err(_) => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Parses a number the way the original parses it.
fn parse_double(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// A JSON response with the content type of the original connector.
fn json_response(value: serde_json::Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}
