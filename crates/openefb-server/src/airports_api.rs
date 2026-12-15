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

    let ident =
        super::airports::find_nearest_airport_ident(&items, latitude, longitude, max_distance_nm);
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
