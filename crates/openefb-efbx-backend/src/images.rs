//! The pictures of the pilot, of the aircraft and of the background.
//!
//! Replicates the services that hold the logos of the airlines, the
//! pictures of the aircraft and the pictures of the background:
//!
//! - `GET /get/airlineLogo.php`
//! - `GET /get/planespottersImage.php`
//! - `GET /bgs/<file>`
//!
//! The backend replaces the services of efbX, so it answers the pictures that
//! it holds below its own data root and reports that a picture that it does
//! not know is not available.

use axum::{
    body::Body,
    extract::{Path, RawQuery, State},
    http::{header, HeaderValue, StatusCode},
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// Handles `GET /get/airlineLogo.php`.
///
/// The request names the airline and asks for the picture in silver.
pub(crate) async fn airline_logo(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let airline = query_value(query.as_deref(), "airline")
        .or_else(|| query_value(query.as_deref(), "code"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if airline.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_airline" }),
        );
    }

    match state.store().read_asset(&format!("airlines/{airline}.png")) {
        Some(bytes) => png_response(bytes, false),
        None => {
            // The original answers the picture in silver when the airline has
            // no picture of its own.
            match state.store().read_asset("airlines/silver.png") {
                Some(bytes) => png_response(bytes, true),
                None => json_response(
                    StatusCode::NOT_FOUND,
                    json!({ "success": false, "error": "logo_not_found" }),
                ),
            }
        }
    }
}

/// Handles `GET /get/planespottersImage.php`.
///
/// The request names the registration of the aircraft.
pub(crate) async fn aircraft_image(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let registration = query_value(query.as_deref(), "registration")
        .or_else(|| query_value(query.as_deref(), "reg"))
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    if registration.is_empty() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_registration" }),
        );
    }

    match state
        .store()
        .read_asset(&format!("aircraft/{registration}.jpg"))
    {
        Some(bytes) => jpeg_response(bytes),
        None => json_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "image_not_found" }),
        ),
    }
}

/// Handles `GET /bgs/<file>`.
///
/// The original keeps the pictures of the background of the home screen in
/// the folders `bgs` of the repository and of the tiles. The backend keeps
/// them in the folder `bgs` of its assets.
pub(crate) async fn background(
    State(state): State<Arc<AppState>>,
    Path(file): Path<String>,
) -> Response {
    if !is_asset_name(&file) {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "success": false, "error": "invalid_background" }),
        );
    }

    match state.store().read_asset(&format!("bgs/{file}")) {
        Some(bytes) => jpeg_response(bytes),
        None => json_response(
            StatusCode::NOT_FOUND,
            json!({ "success": false, "error": "background_not_found" }),
        ),
    }
}

/// Whether the name of a picture is a name that the original accepts.
fn is_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.'
        })
        && !name.contains("..")
}

/// A picture of PNG.
fn png_response(bytes: Vec<u8>, silver: bool) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    if silver {
        response
            .headers_mut()
            .insert("x-efbx-silver", HeaderValue::from_static("1"));
    }
    response
}

/// A picture of JPEG.
fn jpeg_response(bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    response
}
