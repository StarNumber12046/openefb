//! The weather routes of the connector.
//!
//! The original connector relays three public weather services to the
//! frontend:
//!
//! - `GET /efbx/weather/vatsim-atis` reads the ATIS of every airport of
//!   VATSIM,
//! - `GET /efbx/weather/daylight` reads the sunrise and the sunset of a
//!   place,
//! - `GET /efbx/weather/faa-atis` reads the ATIS of an airport of the FAA.
//!
//! Every answer of the original is kept for a short time, so that the
//! frontend does not ask the services again for the same answer. The two
//! other weather routes of the original, `POST /efbx/weather/metar` and
//! `GET /efbx/weather/precipitation/*`, relay the services of efbX itself
//! and wait for the replacement of the origin.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use reqwest::Client;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use super::AppState;

/// The service that holds the ATIS of every airport of VATSIM.
const VATSIM_ATIS_URL: &str = "https://data.vatsim.net/v3/afv-atis-data.json";

/// The service that holds the sunrise and the sunset of a place.
const DAYLIGHT_URL: &str = "https://api.sunrisesunset.io/json";

/// The service that holds the ATIS of an airport of the FAA.
const FAA_ATIS_URL: &str = "https://atis.info/api";

/// The time that the ATIS of VATSIM and of the FAA stay in the cache.
const ATIS_LIFETIME: Duration = Duration::from_secs(30);

/// The time that the daylight of a place stays in the cache.
const DAYLIGHT_LIFETIME: Duration = Duration::from_secs(6 * 60 * 60);

/// The time that the client waits for a service of the weather.
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(15);

/// The largest answer of a service of the weather.
const MAX_UPSTREAM_BYTES: usize = 8_388_608;

/// The kind of the JSON that a service of the weather answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonKind {
    /// The service answers an array.
    Array,
    /// The service answers an object.
    Object,
}

impl JsonKind {
    /// Whether the value is the kind that the service answers.
    fn matches(self, value: &Value) -> bool {
        match self {
            JsonKind::Array => value.is_array(),
            JsonKind::Object => value.is_object(),
        }
    }
}

/// The failure of a relay of the weather.
enum RelayError {
    /// The service did not answer in time.
    Timeout,
    /// The service answered with a failure, with a body that is not JSON, or
    /// with a JSON of another kind.
    Unavailable,
}

/// An answer of a service of the weather.
struct CacheEntry {
    /// The body of the answer.
    content: String,
    /// The moment that the answer expires.
    expires: Instant,
}

/// The answers of the services of the weather.
#[derive(Default)]
struct WeatherCache {
    /// The answers, by their key.
    entries: HashMap<String, CacheEntry>,
}

/// The client and the endpoints of the services of the weather.
///
/// The endpoints are configurable so that the tests can point the routes at
/// a mock service.
pub(crate) struct WeatherService {
    client: Client,
    cache: Mutex<WeatherCache>,
    gates: Mutex<HashMap<String, Arc<Semaphore>>>,
    vatsim_atis_url: RwLock<String>,
    daylight_url: RwLock<String>,
    faa_atis_url: RwLock<String>,
}

impl WeatherService {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        let client = Client::builder().timeout(UPSTREAM_TIMEOUT).build()?;
        Ok(Self {
            client,
            cache: Mutex::new(WeatherCache::default()),
            gates: Mutex::new(HashMap::new()),
            vatsim_atis_url: RwLock::new(VATSIM_ATIS_URL.to_owned()),
            daylight_url: RwLock::new(DAYLIGHT_URL.to_owned()),
            faa_atis_url: RwLock::new(FAA_ATIS_URL.to_owned()),
        })
    }

    fn vatsim_atis_url(&self) -> String {
        self.vatsim_atis_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| VATSIM_ATIS_URL.to_owned())
    }

    fn daylight_url(&self) -> String {
        self.daylight_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| DAYLIGHT_URL.to_owned())
    }

    fn faa_atis_url(&self) -> String {
        self.faa_atis_url
            .read()
            .map(|url| url.clone())
            .unwrap_or_else(|_| FAA_ATIS_URL.to_owned())
    }

    pub(crate) fn set_vatsim_atis_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.vatsim_atis_url.write() {
            *configured = url.unwrap_or_else(|| VATSIM_ATIS_URL.to_owned());
        }
    }

    pub(crate) fn set_daylight_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.daylight_url.write() {
            *configured = url.unwrap_or_else(|| DAYLIGHT_URL.to_owned());
        }
    }

    pub(crate) fn set_faa_atis_url(&self, url: Option<String>) {
        if let Ok(mut configured) = self.faa_atis_url.write() {
            *configured = url.unwrap_or_else(|| FAA_ATIS_URL.to_owned());
        }
    }

    /// The answer of the service, when the cache still holds it.
    fn cached(&self, key: &str) -> Option<String> {
        let mut cache = self.cache.lock().ok()?;
        let entry = cache.entries.get(key)?;
        if entry.expires <= Instant::now() {
            cache.entries.remove(key);
            return None;
        }
        Some(entry.content.clone())
    }

    /// Keeps the answer of the service.
    fn remember(&self, key: &str, content: &str, lifetime: Duration) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.entries.insert(
                key.to_owned(),
                CacheEntry {
                    content: content.to_owned(),
                    expires: Instant::now() + lifetime,
                },
            );
        }
    }

    /// The gate that lets one request of a key reach a service at a time.
    fn gate(&self, key: &str) -> Arc<Semaphore> {
        if let Ok(mut gates) = self.gates.lock() {
            if let Some(gate) = gates.get(key) {
                return Arc::clone(gate);
            }
            let gate = Arc::new(Semaphore::new(1));
            gates.insert(key.to_owned(), Arc::clone(&gate));
            return gate;
        }
        Arc::new(Semaphore::new(1))
    }

    /// Reads a service of the weather and keeps its answer.
    ///
    /// The original waits for the gate of the key, reads the answer of the
    /// service when the cache does not hold it and keeps it for the life of
    /// the cache.
    async fn relay(
        &self,
        key: &str,
        url: &str,
        lifetime: Duration,
        expected: JsonKind,
    ) -> Result<String, RelayError> {
        if let Some(content) = self.cached(key) {
            return Ok(content);
        }

        let gate = self.gate(key);
        let _permit = gate.acquire().await;
        if let Some(content) = self.cached(key) {
            return Ok(content);
        }

        let response = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, "efbX connector AvWx relay")
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    RelayError::Timeout
                } else {
                    RelayError::Unavailable
                }
            })?;
        if !response.status().is_success() {
            return Err(RelayError::Unavailable);
        }
        let content = response
            .bytes()
            .await
            .map_err(|_| RelayError::Unavailable)?;
        if content.len() > MAX_UPSTREAM_BYTES {
            return Err(RelayError::Unavailable);
        }
        let content = String::from_utf8(content.to_vec()).map_err(|_| RelayError::Unavailable)?;
        let parsed: Value = serde_json::from_str(&content).map_err(|_| RelayError::Unavailable)?;
        if !expected.matches(&parsed) {
            return Err(RelayError::Unavailable);
        }

        self.remember(key, &content, lifetime);
        Ok(content)
    }
}

/// The response of `GET /efbx/weather/vatsim-atis`.
pub(crate) async fn vatsim_atis(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/weather/vatsim-atis");
    }

    let service = &state.weather;
    match service
        .relay(
            "vatsim-atis",
            &service.vatsim_atis_url(),
            ATIS_LIFETIME,
            JsonKind::Array,
        )
        .await
    {
        Ok(content) => relay_content(&content),
        Err(error) => relay_failure(error),
    }
}

/// The response of `GET /efbx/weather/daylight`.
pub(crate) async fn daylight(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/weather/daylight");
    }

    let query = query.unwrap_or("");
    let Some(latitude) = query_value(query, "lat") else {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_daylight_coordinates");
    };
    let Some(longitude) = query_value(query, "lng") else {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_daylight_coordinates");
    };
    let (Ok(latitude), Ok(longitude)) = (parse_coordinate(&latitude), parse_coordinate(&longitude))
    else {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_daylight_coordinates");
    };
    if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_daylight_coordinates");
    }

    // The original keeps the answer of a place for a day and keys it with
    // the date of the day and with the rounded place.
    let key = format!(
        "daylight:{}:{},{}",
        utc_date(),
        format_fixed(round_to_even(latitude, 4), 4),
        format_fixed(round_to_even(longitude, 4), 4)
    );
    let url = format!(
        "{}?lat={}&lng={}",
        state.weather.daylight_url(),
        escape_data_string(&format_coordinate(latitude)),
        escape_data_string(&format_coordinate(longitude))
    );

    match state
        .weather
        .relay(&key, &url, DAYLIGHT_LIFETIME, JsonKind::Object)
        .await
    {
        Ok(content) => relay_content(&content),
        Err(error) => relay_failure(error),
    }
}

/// The response of `GET /efbx/weather/faa-atis`.
pub(crate) async fn faa_atis(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/weather/faa-atis");
    }

    let query = query.unwrap_or("");
    let station = query_value(query, "icao")
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if !is_atis_station(&station) {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_atis_station");
    }

    let url = format!(
        "{}/{}",
        state.weather.faa_atis_url(),
        escape_data_string(&station)
    );
    match state
        .weather
        .relay(
            &format!("faa-atis:{station}"),
            &url,
            ATIS_LIFETIME,
            JsonKind::Array,
        )
        .await
    {
        Ok(content) => relay_content(&content),
        Err(error) => relay_failure(error),
    }
}

/// The answer of a service of the weather.
///
/// The original writes the body of the service unchanged.
fn relay_content(content: &str) -> Response {
    let mut response = Response::new(Body::from(content.to_owned()));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// The failure of a relay of the weather.
fn relay_failure(error: RelayError) -> Response {
    match error {
        RelayError::Timeout => relay_error(StatusCode::GATEWAY_TIMEOUT, "avwx_upstream_timeout"),
        RelayError::Unavailable => {
            relay_error(StatusCode::BAD_GATEWAY, "avwx_upstream_unavailable")
        }
    }
}

/// The failure of a route of the weather.
fn relay_error(status: StatusCode, error: &str) -> Response {
    let body = serde_json::to_vec(&json!({ "error": error })).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The value of a parameter of the query.
///
/// The original reads the query with the collection of the name of the
/// parameter, so a name that appears more than once holds every value,
/// separated by commas.
fn query_value(query: &str, name: &str) -> Option<String> {
    let mut values = Vec::new();
    for entry in query.split('&') {
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        if key.eq_ignore_ascii_case(name) {
            values.push(super::percent_decode(value));
        }
    }
    if values.is_empty() {
        None
    } else {
        Some(values.join(","))
    }
}

/// Reads a coordinate of the query.
///
/// The original reads the coordinate as a number of the invariant culture
/// and refuses a number that is not finite.
fn parse_coordinate(value: &str) -> Result<f64, ()> {
    let value = value.trim();
    if value.is_empty() {
        return Err(());
    }
    let number = value.parse::<f64>().map_err(|_| ())?;
    if !number.is_finite() {
        return Err(());
    }
    Ok(number)
}

/// Tells whether the name is the name of an airport of the ATIS.
fn is_atis_station(station: &str) -> bool {
    station.len() == 4 && station.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Rounds a number the way .NET rounds it to a number of decimals.
///
/// The original rounds the middle of a number to the even neighbour, so the
/// key of the cache of the daylight stays the same for every request of a
/// place.
fn round_to_even(value: f64, digits: u32) -> f64 {
    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    if !scaled.is_finite() {
        return value;
    }
    let floor = scaled.floor();
    let fraction = scaled - floor;
    let rounded = if fraction > 0.5 {
        floor + 1.0
    } else if fraction < 0.5 || (floor as i64) % 2 == 0 {
        floor
    } else {
        floor + 1.0
    };
    rounded / factor
}

/// Formats a number the way .NET formats it with `0.######`.
///
/// The format keeps at most six decimals and drops the zeros at their end.
fn format_coordinate(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0');
    let text = text.trim_end_matches('.');
    if text.is_empty() || text == "-" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// Formats a number the way .NET formats it with a fixed number of decimals.
///
/// The format of the original keeps every decimal, so the key of the cache
/// of the daylight names the place the same way for every request of it.
fn format_fixed(value: f64, digits: usize) -> String {
    format!("{value:.digits$}")
}

/// The date of the day in the UTC, as the original writes it.
fn utc_date() -> String {
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default();
    let (year, month, day, _, _, _) = super::utc::civil_from_seconds(seconds);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Escapes a value of a query the way the original escapes it.
fn escape_data_string(value: &str) -> String {
    super::escape_data_string(value)
}

#[cfg(test)]
mod tests {
    use super::{
        format_coordinate, format_fixed, is_atis_station, parse_coordinate, query_value,
        round_to_even, utc_date,
    };

    #[test]
    fn reads_the_values_of_the_query() {
        assert_eq!(
            query_value("lat=51.5&lng=-0.1", "lat").as_deref(),
            Some("51.5")
        );
        assert_eq!(
            query_value("lat=51.5&lng=-0.1", "lng").as_deref(),
            Some("-0.1")
        );
        assert_eq!(query_value("lat=51.5", "lng"), None);
    }

    #[test]
    fn joins_the_values_of_a_name_that_appears_twice() {
        assert_eq!(query_value("lat=1&lat=2", "lat").as_deref(), Some("1,2"));
    }

    #[test]
    fn reads_the_coordinates_of_the_query() {
        assert_eq!(parse_coordinate("51.5"), Ok(51.5));
        assert_eq!(parse_coordinate("-0.1"), Ok(-0.1));
        assert_eq!(parse_coordinate("1e2"), Ok(100.0));
        assert_eq!(parse_coordinate(""), Err(()));
        assert_eq!(parse_coordinate("north"), Err(()));
        assert_eq!(parse_coordinate("NaN"), Err(()));
        assert_eq!(parse_coordinate("inf"), Err(()));
    }

    #[test]
    fn names_the_airports_of_the_atis() {
        assert!(is_atis_station("KJFK"));
        assert!(is_atis_station("EGLL"));
        assert!(!is_atis_station("KJF"));
        assert!(!is_atis_station("KJFKK"));
        assert!(!is_atis_station("KJ-K"));
        assert!(!is_atis_station(""));
    }

    #[test]
    fn rounds_the_middle_of_a_number_to_the_even_neighbour() {
        assert_eq!(round_to_even(12.34505, 4), 12.345);
        assert_eq!(round_to_even(12.34515, 4), 12.3452);
        assert_eq!(round_to_even(-12.34505, 4), -12.345);
        assert_eq!(round_to_even(51.5, 4), 51.5);
    }

    #[test]
    fn writes_the_numbers_the_way_the_original_writes_them() {
        assert_eq!(format_coordinate(51.5), "51.5");
        assert_eq!(format_coordinate(-0.1), "-0.1");
        assert_eq!(format_coordinate(51.1234567), "51.123457");
        assert_eq!(format_coordinate(0.0), "0");
        assert_eq!(format_fixed(51.5, 4), "51.5000");
        assert_eq!(format_fixed(-0.1, 4), "-0.1000");
    }

    #[test]
    fn writes_the_date_of_the_day() {
        assert_eq!(utc_date().len(), 10);
    }
}
