//! The registration of the live activity of the flight.
//!
//! The original connector answers `POST /efbx/liveactivity/register` with the
//! registration of the live activity that the phone of the pilot shows. The
//! request carries the name of the activity, the identifier of the flight, the
//! token of the push service and the paths of the logo of the airline and of
//! the icon of the aircraft.
//!
//! The port keeps the same checks and keeps the registration in memory, so
//! that the shell may show the live activity of the flight.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line
//! 31617 and the registration in `Program.cs` at the line 9665.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The most bytes that the body of the request may hold.
const MAXIMUM_BODY_BYTES: usize = 4_096;

/// The name of the activity of efbX.
const ACTIVITY_NAME: &str = "EfbxFlightActivity";

/// The registration of the live activity of the flight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveActivityRegistration {
    /// The name of the activity.
    pub activity_name: String,
    /// The identifier of the flight.
    pub flight_id: String,
    /// The token of the push service.
    pub push_token: String,
    /// The environment of the push service.
    pub environment: String,
    /// The path of the logo of the airline.
    pub airline_logo_path: String,
    /// The path of the icon of the aircraft.
    pub aircraft_icon_path: String,
}

/// The service of the live activity of the flight.
pub(crate) struct LiveActivityService {
    registration: RwLock<Option<LiveActivityRegistration>>,
}

impl LiveActivityService {
    /// Builds the service of the live activity.
    pub(crate) fn new() -> Self {
        Self {
            registration: RwLock::new(None),
        }
    }

    /// Keeps the registration of the live activity.
    ///
    /// The original keeps the registration in the program and marks the live
    /// activity of the flight as active.
    pub(crate) fn register(&self, registration: LiveActivityRegistration) {
        if let Ok(mut stored) = self.registration.write() {
            *stored = Some(registration);
        }
    }

    /// The registration of the live activity.
    pub(crate) fn registration(&self) -> Option<LiveActivityRegistration> {
        self.registration
            .read()
            .ok()
            .and_then(|stored| stored.clone())
    }
}

/// Answers `POST /efbx/liveactivity/register`.
///
/// The original only accepts the registration of the activity of efbX for the
/// flight that the connector follows.
pub(crate) async fn register(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/liveactivity/register");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAXIMUM_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return failure(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
        }
    };
    if bytes.len() > MAXIMUM_BODY_BYTES {
        return failure(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
    }

    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return failure(StatusCode::BAD_REQUEST, "invalid_json");
    };

    let activity_name = text_of(&document, "activityName");
    let flight_id = text_of(&document, "flightId");
    let push_token = text_of(&document, "pushToken");
    let environment = text_of(&document, "environment").to_ascii_lowercase();
    let airline_logo_path = text_of(&document, "airlineLogoPath");
    let aircraft_icon_path = text_of(&document, "aircraftIconPath");

    let valid = activity_name == ACTIVITY_NAME
        && is_valid_flight_id(&flight_id)
        && is_valid_push_token(&push_token)
        && (environment == "development" || environment == "production")
        && airline_logo_path.chars().count() <= 1024
        && aircraft_icon_path.chars().count() <= 1024
        && is_local_path(&airline_logo_path)
        && is_local_path(&aircraft_icon_path);
    if !valid {
        return failure(
            StatusCode::BAD_REQUEST,
            "invalid_live_activity_registration",
        );
    }

    // The original only accepts the registration of the flight that the
    // connector follows now.
    let current = state.flight_tracker.current_flight(false);
    let current_flight_id = current
        .get("Id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if flight_id != current_flight_id {
        return failure(StatusCode::CONFLICT, "flight_mismatch");
    }

    state.live_activity.register(LiveActivityRegistration {
        activity_name,
        flight_id,
        push_token,
        environment,
        airline_logo_path,
        aircraft_icon_path,
    });

    let mut response = json_response(StatusCode::ACCEPTED, json!({ "success": true }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The identifier of a flight, like the original accepts it.
///
/// The original accepts the letters, the numbers, the points, the dashes and
/// the underlines of the identifier of the flight.
fn is_valid_flight_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
}

/// The token of the push service, like the original accepts it.
///
/// The original accepts the hexadecimal text of the token of the push service.
fn is_valid_push_token(value: &str) -> bool {
    (64..=512).contains(&value.len())
        && value.chars().all(|character| character.is_ascii_hexdigit())
}

/// The path of a picture of the flight, like the original accepts it.
///
/// The original only accepts the paths of the pictures of the computer of the
/// pilot.
fn is_local_path(value: &str) -> bool {
    value.trim().is_empty() || value.to_ascii_lowercase().starts_with("file://")
}

/// The text of a property of a document of JSON.
fn text_of(document: &Value, name: &str) -> String {
    match document.get(name) {
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string().trim().to_owned(),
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

#[cfg(test)]
mod tests {
    use super::{is_local_path, is_valid_flight_id, is_valid_push_token};

    #[test]
    fn accepts_the_identifier_of_a_flight() {
        assert!(is_valid_flight_id("2026-01-01_flight.id"));
        assert!(!is_valid_flight_id(""));
        assert!(!is_valid_flight_id("flight id"));
    }

    #[test]
    fn accepts_the_token_of_the_push_service() {
        assert!(is_valid_push_token(&"a".repeat(64)));
        assert!(!is_valid_push_token(&"a".repeat(63)));
        assert!(!is_valid_push_token(&"z".repeat(64)));
    }

    #[test]
    fn accepts_the_paths_of_the_pictures_of_the_flight() {
        assert!(is_local_path("file:///C:/pictures/logo.png"));
        assert!(is_local_path(""));
        assert!(!is_local_path("https://example.com/logo.png"));
    }
}
