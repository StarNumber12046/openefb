//! The SimConnect diagnostic routes of the original connector.
//!
//! The original connector answers two routes about its SimConnect session:
//!
//! - `GET /efbx/simconnect/health` reports the health snapshot;
//! - `POST /efbx/simconnect/reconnect` asks for a reconnect.
//!
//! The reconnect is a diagnostic action, so the original only accepts it from
//! a loopback request with an allowed origin and with the
//! `X-EFBX-Diagnostic-Reconnect: 1` header.

use axum::extract::{ConnectInfo, Extension, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::AppState;

/// The header that marks a request as a diagnostic request.
pub const DIAGNOSTIC_RECONNECT_HEADER: &str = "x-efbx-diagnostic-reconnect";

/// The origin that the connector uses for its own requests.
pub const CONNECTOR_LOCAL_ORIGIN: &str = "http://localhost:35810";

/// The loopback origin of the connector.
pub const CONNECTOR_LOOPBACK_ORIGIN: &str = "http://127.0.0.1:35810";

/// Answers `GET /efbx/simconnect/health`.
///
/// The route lives in the shared switch of the original, so every method
/// except `POST` reaches it.
pub async fn health(State(state): State<AppState>, method: Method) -> Response {
    if method == Method::POST {
        return crate::frontend_api::not_implemented_post_endpoint("/efbx/simconnect/health");
    }

    let health = state
        .simulator_control()
        .map(|control| control.health())
        .unwrap_or_default();

    (
        StatusCode::OK,
        [("cache-control", "no-store")],
        serde_json::to_string(&health_payload(&health)).unwrap_or_default(),
    )
        .into_response()
}

/// Answers `POST /efbx/simconnect/reconnect`.
///
/// The route only accepts a diagnostic request from the loopback interface.
pub async fn reconnect(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
) -> Response {
    if method != Method::POST {
        return crate::frontend_api::not_implemented_post_endpoint("/efbx/simconnect/reconnect");
    }

    let remote = connect_info.map(|Extension(ConnectInfo(address))| address.ip());
    let loopback = remote.is_some_and(|address| address.is_loopback());
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let allowed_origin = origin.is_empty()
        || origin.eq_ignore_ascii_case(CONNECTOR_LOCAL_ORIGIN)
        || origin.eq_ignore_ascii_case(CONNECTOR_LOOPBACK_ORIGIN);
    let diagnostic = headers
        .get(DIAGNOSTIC_RECONNECT_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == "1");

    if !(loopback && allowed_origin) || !diagnostic {
        return (
            StatusCode::FORBIDDEN,
            [("content-type", "application/json")],
            r#"{"error":"local_diagnostic_request_required"}"#,
        )
            .into_response();
    }

    let control = state.simulator_control();
    let (accepted, reason, health) = match control {
        Some(control) => {
            let result = control.request_manual_reconnect();
            (
                matches!(result, openefb_simconnect::ManualReconnect::Queued),
                result.as_str().to_owned(),
                control.health(),
            )
        }
        // The lifecycle of the original always exists, so this only happens
        // when the connector was torn down. The order of the reasons of the
        // original is kept.
        None => {
            let result = if crate::sim_bridge::is_simulator_process_running() {
                openefb_simconnect::ManualReconnect::NoNativeSession
            } else {
                openefb_simconnect::ManualReconnect::SimulatorProcessNotRunning
            };
            (
                false,
                result.as_str().to_owned(),
                openefb_simconnect::HealthSnapshot::default(),
            )
        }
    };

    let status = if accepted {
        StatusCode::ACCEPTED
    } else {
        StatusCode::CONFLICT
    };

    (
        status,
        [("content-type", "application/json")],
        serde_json::to_string(&json!({
            "accepted": accepted,
            "reason": reason,
            "health": health_payload(&health),
        }))
        .unwrap_or_default(),
    )
        .into_response()
}

/// Builds the JSON body of the health snapshot.
///
/// The original serialises an anonymous object, so the names of the fields
/// are the names of that object.
pub fn health_payload(health: &openefb_simconnect::HealthSnapshot) -> serde_json::Value {
    json!({
        "session": health.session,
        "connected": health.connected,
        "running": health.running,
        "locationConnected": health.location_connected,
        "simulatorProcessRunning": health.simulator_process_running,
        "aircraftTitle": health.aircraft_title,
        "lastAircraftCallbackUtc": format_utc(health.last_aircraft_callback_at),
        "aircraftCallbackAgeSeconds": health.aircraft_callback_age_seconds,
        "lastLocationUpdateUtc": format_utc(health.last_location_update_at),
        "pollCount": health.poll_count,
        "lastPollStartUtc": format_utc(health.last_poll_start_at),
        "pollAgeSeconds": health.poll_age_seconds,
        "lastRecoveryAttemptUtc": format_utc(health.last_recovery_attempt_at),
        "recoveryRequestedCount": health.recovery_requested_count,
        "recoverySucceededCount": health.recovery_succeeded_count,
        "recoveryFailedConnectionAttempts": health.recovery_failed_connection_attempts,
        "recovery": {
            "pending": health.recovery.pending,
            "reason": health.recovery.reason,
            "fromSession": health.recovery.from_session,
            "requestedUtc": format_utc(health.recovery.requested_at),
        }
    })
}

/// Formats a moment the way Newtonsoft formats a UTC `DateTime`.
fn format_utc(value: Option<std::time::SystemTime>) -> Option<String> {
    value.map(|time| {
        let duration = time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let seconds = duration.as_secs();
        let ticks = duration.subsec_nanos() / 100;
        let (year, month, day, hour, minute, second) = civil_from_seconds(seconds as i64);
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ticks:07}Z")
    })
}

/// Turns a number of seconds since the Unix epoch into its calendar parts.
///
/// The connector only needs the UTC calendar, so the port uses the civil
/// calendar algorithm of Howard Hinnant instead of a time zone database.
fn civil_from_seconds(seconds: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    let hour = (remainder / 3_600) as u32;
    let minute = ((remainder % 3_600) / 60) as u32;
    let second = (remainder % 60) as u32;

    // The civil calendar of Howard Hinnant, shifted to the year zero.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };

    (year, month, day, hour, minute, second)
}

#[cfg(test)]
mod tests {
    use super::{civil_from_seconds, format_utc, health_payload};
    use openefb_simconnect::HealthSnapshot;

    #[test]
    fn formats_a_moment_like_newtonsoft() {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        assert_eq!(
            format_utc(Some(time)).as_deref(),
            Some("2023-11-14T22:13:20.0000000Z")
        );
    }

    #[test]
    fn formats_the_epoch() {
        assert_eq!(
            format_utc(Some(std::time::UNIX_EPOCH)).as_deref(),
            Some("1970-01-01T00:00:00.0000000Z")
        );
    }

    #[test]
    fn omits_a_missing_moment() {
        assert_eq!(format_utc(None), None);
    }

    #[test]
    fn splits_the_epoch_into_calendar_parts() {
        assert_eq!(civil_from_seconds(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(
            civil_from_seconds(1_700_000_000),
            (2023, 11, 14, 22, 13, 20)
        );
    }

    #[test]
    fn builds_the_health_payload() {
        let health = HealthSnapshot {
            session: 3,
            connected: true,
            running: true,
            location_connected: true,
            simulator_process_running: true,
            aircraft_title: "PMDG 737".to_owned(),
            poll_count: 42,
            ..HealthSnapshot::default()
        };

        let payload = health_payload(&health);
        assert_eq!(payload["session"], 3);
        assert_eq!(payload["connected"], true);
        assert_eq!(payload["locationConnected"], true);
        assert_eq!(payload["simulatorProcessRunning"], true);
        assert_eq!(payload["aircraftTitle"], "PMDG 737");
        assert_eq!(payload["pollCount"], 42);
        assert_eq!(payload["recovery"]["pending"], false);
        assert_eq!(payload["recovery"]["reason"], "");
        assert!(payload["lastAircraftCallbackUtc"].is_null());
    }
}
