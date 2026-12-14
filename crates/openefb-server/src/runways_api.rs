//! The runway routes of the connector.
//!
//! `GET /efbx/runways` publishes the runways of the dataset. The original
//! answers the runways of one airport when the query names it and answers
//! the whole dataset otherwise. `GET /efbx/runways/intersections` names the
//! taxiways that meet the runways of an airport.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;

use super::frontend_api::unknown_post_endpoint;
use super::runways::write_runway_json;
use super::AppState;

/// The response of `GET /efbx/runways`.
pub(crate) async fn runways(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/runways");
    }

    let Some(dataset) = state.runways.snapshot() else {
        return error_response(StatusCode::SERVICE_UNAVAILABLE, "runway data is not ready");
    };

    let query = query.unwrap_or_default();
    let Some(ident) = query_value(query, "icao") else {
        // The original answers the whole dataset when the query does not
        // name an airport.
        let mut response = Response::new(Body::from(dataset.json.clone()));
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        return response;
    };

    let ident = ident.trim().to_ascii_uppercase();
    if !is_airport_ident(&ident) {
        return error_response(StatusCode::BAD_REQUEST, "invalid airport identifier");
    }

    let rows: Vec<_> = dataset
        .rows
        .iter()
        .filter(|runway| runway.airport_ident.trim().eq_ignore_ascii_case(&ident))
        .cloned()
        .collect();
    let json = write_runway_json(&rows, false);

    let mut response = Response::new(Body::from(json));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The value of a parameter of the query.
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|entry| {
        let (key, value) = entry.split_once('=')?;
        if key.eq_ignore_ascii_case(name) {
            Some(super::percent_decode(value))
        } else {
            None
        }
    })
}

/// The response of `GET /efbx/runways/intersections`.
///
/// The original names the taxiways that meet the runways of an airport with
/// the geometry of the tiles of OpenFreeMap.
pub(crate) async fn intersections(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return unknown_post_endpoint("/efbx/runways/intersections");
    }

    let query = query.unwrap_or_default();
    let icao = query_value(query, "icao").unwrap_or_default();
    if icao.trim().is_empty() {
        // The original refuses the query without an airport.
        let body = serde_json::to_vec(&serde_json::json!({
            "success": false,
            "error": "missing_icao",
        }))
        .unwrap_or_else(|_| b"{}".to_vec());
        return json_response(StatusCode::BAD_REQUEST, body);
    }
    let runway = query_value(query, "runway").unwrap_or_default();

    let dataset = state.runways.snapshot();
    let runway_json = dataset.as_ref().map(|dataset| dataset.json.clone());
    let airport_name = state.airports.snapshot().and_then(|airports| {
        airports
            .into_iter()
            .find(|airport| airport.ident.trim().eq_ignore_ascii_case(icao.trim()))
            .and_then(|airport| airport.name)
    });

    let (status, payload) = state
        .intersections
        .lookup(
            &icao,
            &runway,
            runway_json.as_deref(),
            airport_name.as_deref(),
        )
        .await;
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    json_response(status, body)
}

/// The response of a route of the runways with a body of JSON.
fn json_response(status: StatusCode, body: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Whether the name is the name of an airport.
///
/// The original accepts one to sixteen letters, digits and dashes.
fn is_airport_ident(ident: &str) -> bool {
    !ident.is_empty()
        && ident.chars().count() <= 16
        && ident.chars().all(|character| {
            character.is_ascii_uppercase() || character.is_ascii_digit() || character == '-'
        })
}

/// The failure of a route of the runways.
fn error_response(status: StatusCode, error: &str) -> Response {
    let body = serde_json::to_vec(&serde_json::json!({ "error": error }))
        .unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::{is_airport_ident, query_value};

    #[test]
    fn reads_the_values_of_the_query() {
        assert_eq!(
            query_value("icao=KJFK&other=1", "icao").as_deref(),
            Some("KJFK")
        );
        assert_eq!(query_value("icao=KJFK", "ident"), None);
    }

    #[test]
    fn names_the_airports_the_way_the_original_names_them() {
        assert!(is_airport_ident("KJFK"));
        assert!(is_airport_ident("EGLL"));
        assert!(is_airport_ident("DA-AA"));
        assert!(is_airport_ident("KJFKX"));
        assert!(!is_airport_ident(""));
        assert!(!is_airport_ident("KJFKXKJFKXKJFKXKJ"));
        assert!(!is_airport_ident("KJ FK"));
    }
}
