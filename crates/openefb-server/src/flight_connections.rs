//! The connections of the flights of efbX.
//!
//! The original connector asks the backend of efbX for the flights that
//! connect with the flight of the pilot, and it publishes the answer of the
//! backend unchanged.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`, at the line 16469.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;

use super::AppState;

/// The timeout of one request to the backend of efbX.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The service that holds the connections of the flights of efbX.
///
/// The original asks the backend of efbX for the flights that connect with
/// the flight of the pilot. The address of the backend is configurable,
/// because the services of efbX are to be replaced.
pub(crate) struct FlightConnectionsService {
    origin: RwLock<Option<String>>,
}

impl FlightConnectionsService {
    /// Builds the service of the connections of the flights.
    pub(crate) fn new() -> Self {
        Self {
            origin: RwLock::new(super::vendor::service_address(
                super::vendor::FLIGHT_CONNECTIONS_VARIABLE,
                super::vendor::FLIGHT_CONNECTIONS,
            )),
        }
    }

    /// Selects the address of the service of the connections of the flights.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin;
        }
    }

    /// The address of the service of the connections of the flights.
    fn origin(&self) -> Option<String> {
        self.origin.read().ok().and_then(|origin| origin.clone())
    }
}

/// The fewest minutes of the connection that the original asks for.
const MINIMUM_MINUTES: i64 = 30;

/// The most minutes of the connection that the original asks for.
const MAXIMUM_MINUTES: i64 = 180;

/// The fewest minutes of the window that the original asks for.
const MINIMUM_WINDOW_MINUTES: i64 = 120;

/// The most minutes of the window that the original asks for.
const MAXIMUM_WINDOW_MINUTES: i64 = 480;

/// Answers `GET /efbx/flight/connections`.
///
/// The original relays the answer of the backend of efbX, so that the
/// frontend sees the same connections as the frontend of the original.
pub(crate) async fn connections(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::GET {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET"));
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }

    let query = request.uri().query().unwrap_or_default();
    let airport = query_parameter(query, "airport")
        .map(|value| value.trim().to_ascii_uppercase())
        .unwrap_or_default();
    let arrival = query_parameter(query, "arrivalUtc")
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();
    let Some(arrival) = parse_moment(&arrival) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    if airport.len() != 4
        || !airport
            .chars()
            .all(|character| character.is_ascii_uppercase())
    {
        return empty(StatusCode::BAD_REQUEST);
    }

    let minimum_minutes = query_parameter(query, "minimumMinutes")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(MINIMUM_MINUTES, MAXIMUM_MINUTES))
        .unwrap_or(60);
    let window_minutes = query_parameter(query, "windowMinutes")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map(|value| value.clamp(MINIMUM_WINDOW_MINUTES, MAXIMUM_WINDOW_MINUTES))
        .unwrap_or(300);

    let Some(access_code) = state.social_access_token() else {
        return empty(StatusCode::UNAUTHORIZED);
    };
    let Some(origin) = state.flight_connections.origin() else {
        return empty(StatusCode::BAD_GATEWAY);
    };

    let url = format!(
        "{origin}?airport={}&arrivalUtc={}&minimumMinutes={minimum_minutes}&windowMinutes={window_minutes}",
        super::escape_data_string(&airport),
        super::escape_data_string(&arrival)
    );

    let client = match reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build() {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, "the client of the connections could not be built");
            return empty(StatusCode::BAD_GATEWAY);
        }
    };
    let response = client
        .get(&url)
        .bearer_auth(access_code)
        .header(header::ACCEPT, "application/json")
        .header(header::USER_AGENT, "efbX inferred connections relay/1.0")
        .send()
        .await;
    let Ok(response) = response else {
        return empty(StatusCode::BAD_GATEWAY);
    };

    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .unwrap_or_else(|| "application/json; charset=utf-8".to_owned());
    let body = response.bytes().await.unwrap_or_default();
    let mut answer = Response::new(Body::from(body));
    *answer.status_mut() = status;
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        answer.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    answer.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if status.is_success() {
            "private, max-age=300"
        } else {
            "no-store"
        }),
    );
    answer.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    answer
}

/// An answer without a body, like the original answers the refusals.
fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Reads a moment of the query of the request.
///
/// The original reads the moment of the arrival with the parser of .NET, and
/// it writes it again in the round-trip format of .NET, so that the backend
/// of efbX reads the same moment.
fn parse_moment(value: &str) -> Option<String> {
    let value = value.trim();
    let (date, rest) = value.split_once('T').or_else(|| value.split_once(' '))?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    // The zone of the moment is the end of the text when it is a `Z` or a
    // difference of the time.
    let (clock, zone) = split_zone(rest);
    let mut clock_parts = clock.split(':');
    let hour: u64 = clock_parts.next()?.parse().ok()?;
    let minute: u64 = clock_parts.next().unwrap_or("0").parse().ok()?;
    let second_text = clock_parts.next().unwrap_or("0");
    if clock_parts.next().is_some() || hour > 23 || minute > 59 {
        return None;
    }
    let (second, fraction) = match second_text.split_once('.') {
        Some((second, fraction)) => {
            if !fraction.chars().all(|character| character.is_ascii_digit()) {
                return None;
            }
            (second.parse::<u64>().ok()?, fraction)
        }
        None => (second_text.parse::<u64>().ok()?, ""),
    };
    if second > 59 {
        return None;
    }

    let offset_minutes = zone_offset_minutes(zone)?;
    let seconds = crate::utc::days_from_civil(year, month, day) * 86_400
        + hour as i64 * 3_600
        + minute as i64 * 60
        + second as i64
        - offset_minutes as i64 * 60;
    let (year, month, day, hour, minute, second) = crate::utc::civil_from_seconds(seconds);
    let fraction = if fraction.is_empty() {
        "0000000".to_owned()
    } else {
        let mut fraction = fraction.to_owned();
        fraction.truncate(7);
        while fraction.len() < 7 {
            fraction.push('0');
        }
        fraction
    };
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{fraction}+00:00"
    ))
}

/// Splits the clock of a moment from its zone.
fn split_zone(rest: &str) -> (&str, &str) {
    if let Some(clock) = rest.strip_suffix('Z') {
        return (clock, "Z");
    }
    if let Some(clock) = rest.strip_suffix('z') {
        return (clock, "Z");
    }
    // The difference of the time is at the end of the text, after the clock.
    let bytes = rest.as_bytes();
    for index in (1..bytes.len()).rev() {
        if bytes[index] == b'+' || bytes[index] == b'-' {
            return (&rest[..index], &rest[index..]);
        }
    }
    (rest, "")
}

/// The difference of the time of a moment, in minutes.
fn zone_offset_minutes(zone: &str) -> Option<i32> {
    if zone.is_empty() {
        // The original reads a moment without a zone as a moment of UTC.
        return Some(0);
    }
    if zone.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let (sign, rest) = zone.split_at(1);
    let negative = match sign {
        "+" => false,
        "-" => true,
        _ => return None,
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((hours, minutes)) => (hours, minutes),
        None => {
            if rest.len() == 4 {
                (&rest[..2], &rest[2..])
            } else {
                return None;
            }
        }
    };
    let hours: i32 = hours.parse().ok()?;
    let minutes: i32 = minutes.parse().ok()?;
    if !(0..=14).contains(&hours) || !(0..=59).contains(&minutes) {
        return None;
    }
    let offset = hours * 60 + minutes;
    Some(if negative { -offset } else { offset })
}

/// Reads the value of a parameter of a query.
fn query_parameter(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return Some(super::percent_decode(value));
        }
    }
    None
}
