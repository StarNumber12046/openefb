//! The forecast of the wind of the legs of a flight.
//!
//! The original connector asks the service of Open-Meteo for the wind of the
//! legs of the flight, and it interpolates the wind between the two levels of
//! pressure that surround the altitude of the leg. The port asks the same
//! service and interpolates in the same way, so that the forecast of the
//! pilot is the forecast of the original.
//!
//! The sources are the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line 45764,
//! the interpolation at the line 45678 and the levels of pressure at the line
//! 3398.

use std::sync::RwLock;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value;

use super::AppState;

/// The most bytes that the body of the request may hold.
const MAXIMUM_BODY_BYTES: usize = 262_144;

/// The most legs that the request may hold.
const MAXIMUM_LEGS: usize = 500;

/// The most points that one request to Open-Meteo may hold.
const MAXIMUM_BATCH: usize = 50;

/// The timeout of one request to Open-Meteo.
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The levels of pressure of Open-Meteo and the altitude that they hold.
///
/// The original asks Open-Meteo for the two levels of pressure that surround
/// the altitude of the leg.
const PRESSURE_LEVELS: &[(i32, f64)] = &[
    (1000, 110.0),
    (975, 320.0),
    (950, 500.0),
    (925, 800.0),
    (900, 1000.0),
    (850, 1500.0),
    (800, 1900.0),
    (700, 3000.0),
    (600, 4200.0),
    (500, 5600.0),
    (400, 7200.0),
    (300, 9200.0),
    (250, 10400.0),
    (200, 11800.0),
    (150, 13500.0),
    (100, 15800.0),
    (70, 17700.0),
    (50, 19300.0),
    (30, 22000.0),
];

/// The service of the forecast of the wind.
///
/// The address of Open-Meteo is configurable, because the services of efbX
/// are to be replaced.
pub(crate) struct WindForecastService {
    origin: RwLock<Option<String>>,
}

impl WindForecastService {
    /// Builds the service of the forecast of the wind.
    pub(crate) fn new() -> Self {
        Self {
            origin: RwLock::new(super::vendor::service_address(
                super::vendor::OPEN_METEO_VARIABLE,
                super::vendor::OPEN_METEO,
            )),
        }
    }

    /// Selects the address of the service of the forecast of the wind.
    pub(crate) fn set_origin(&self, origin: Option<String>) {
        if let Ok(mut configured) = self.origin.write() {
            *configured = origin;
        }
    }

    /// The address of the service of the forecast of the wind.
    fn origin(&self) -> Option<String> {
        self.origin.read().ok().and_then(|origin| origin.clone())
    }
}

/// A leg of the flight that the pilot asks for.
#[derive(Debug, Clone, Copy)]
struct WorkItem {
    index: usize,
    latitude: f64,
    longitude: f64,
    altitude_feet: f64,
    lower_pressure_hpa: i32,
    upper_pressure_hpa: i32,
}

/// Answers `POST /efbx/navigation/winds`.
///
/// The original asks the service of Open-Meteo for the wind of every leg of
/// the flight, and it publishes the wind of every leg in the answer.
pub(crate) async fn forecast(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigation/winds");
    }

    let bytes = match axum::body::to_bytes(request.into_body(), MAXIMUM_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return failure(StatusCode::PAYLOAD_TOO_LARGE, "Request body is too large."),
    };

    let Ok(document) = serde_json::from_slice::<Value>(&bytes) else {
        return failure(
            StatusCode::BAD_REQUEST,
            "The request body is not valid JSON.",
        );
    };

    let legs = match document.get("legs") {
        Some(Value::Array(legs)) => legs.clone(),
        _ => Vec::new(),
    };
    if legs.is_empty() || legs.len() > MAXIMUM_LEGS {
        return failure(
            StatusCode::BAD_REQUEST,
            &format!("Supply between 1 and {MAXIMUM_LEGS} legs."),
        );
    }

    let mut items: Vec<WorkItem> = Vec::with_capacity(legs.len());
    for (index, leg) in legs.iter().enumerate() {
        let latitude = number_of(leg, "latitude");
        let longitude = number_of(leg, "longitude");
        let altitude_feet = number_of(leg, "altitudeFeet");
        let valid = matches!(latitude, Some(value) if value.is_finite())
            && matches!(longitude, Some(value) if value.is_finite())
            && matches!(altitude_feet, Some(value) if value.is_finite())
            && latitude.unwrap_or_default() >= -90.0
            && latitude.unwrap_or_default() <= 90.0
            && longitude.unwrap_or_default() >= -180.0
            && longitude.unwrap_or_default() <= 180.0
            && altitude_feet.unwrap_or_default() >= -2000.0
            && altitude_feet.unwrap_or_default() <= 100_000.0;
        if !valid {
            return failure(
                StatusCode::BAD_REQUEST,
                &format!(
                    "Invalid values for leg {}. Latitude must be -90..90, longitude -180..180, and altitude -2,000..100,000 ft.",
                    index + 1
                ),
            );
        }
        let altitude_feet = altitude_feet.unwrap_or_default();
        let (lower, upper) = pressure_bracket(altitude_feet);
        items.push(WorkItem {
            index,
            latitude: latitude.unwrap_or_default(),
            longitude: longitude.unwrap_or_default(),
            altitude_feet,
            lower_pressure_hpa: lower,
            upper_pressure_hpa: upper,
        });
    }

    let Some(origin) = state.winds.origin() else {
        return failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Wind forecast calculation failed.",
        );
    };

    let mut results: Vec<Value> = vec![Value::Null; items.len()];
    for group in groups_of_pressures(&items) {
        for batch in group.chunks(MAXIMUM_BATCH) {
            let variables = variables_of(&group);
            let latitudes = batch
                .iter()
                .map(|item| format!("{:.6}", item.latitude))
                .collect::<Vec<_>>()
                .join(",");
            let longitudes = batch
                .iter()
                .map(|item| format!("{:.6}", item.longitude))
                .collect::<Vec<_>>()
                .join(",");
            let url = format!(
                "{origin}?latitude={latitudes}&longitude={longitudes}&current={}&wind_speed_unit=kn&timezone=UTC&forecast_days=1",
                super::escape_data_string(&variables)
            );

            let answer = request_wind(&url).await;
            match answer {
                Ok(locations) if locations.len() == batch.len() => {
                    for (position, item) in batch.iter().enumerate() {
                        let current = locations[position].get("current");
                        let Some(current) = current.and_then(Value::as_object) else {
                            results[item.index] = serde_json::json!({
                                "ok": false,
                                "index": item.index,
                                "error": "The forecast response did not contain current wind data.",
                            });
                            continue;
                        };
                        let forecast_time = current
                            .get("time")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        results[item.index] = interpolated_wind(item, current, &forecast_time);
                    }
                }
                Ok(_) => {
                    for item in batch {
                        results[item.index] = unavailable(item.index);
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "the request of the forecast of the wind failed");
                    for item in batch {
                        results[item.index] = unavailable(item.index);
                    }
                }
            }
        }
    }

    json_response(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "source": "Open-Meteo",
            "windDirectionReference": "true",
            "units": "knots",
            "results": results,
        }),
    )
}

/// The groups of the legs that share the same levels of pressure.
fn groups_of_pressures(items: &[WorkItem]) -> Vec<Vec<WorkItem>> {
    let mut groups: Vec<Vec<WorkItem>> = Vec::new();
    for item in items {
        let existing = groups.iter_mut().find(|group| {
            group
                .first()
                .is_some_and(|first| first.lower_pressure_hpa == item.lower_pressure_hpa)
                && group
                    .first()
                    .is_some_and(|first| first.upper_pressure_hpa == item.upper_pressure_hpa)
        });
        match existing {
            Some(group) => group.push(*item),
            None => groups.push(vec![*item]),
        }
    }
    groups
}

/// The variables that the request of a group of legs asks for.
fn variables_of(group: &[WorkItem]) -> String {
    let Some(first) = group.first() else {
        return String::new();
    };
    let mut pressures = vec![first.lower_pressure_hpa];
    if first.upper_pressure_hpa != first.lower_pressure_hpa {
        pressures.push(first.upper_pressure_hpa);
    }
    let mut variables = Vec::new();
    for pressure in pressures {
        variables.push(format!("wind_speed_{pressure}hPa"));
        variables.push(format!("wind_direction_{pressure}hPa"));
        variables.push(format!("geopotential_height_{pressure}hPa"));
        variables.push(format!("temperature_{pressure}hPa"));
    }
    variables.join(",")
}

/// Asks Open-Meteo for the wind of a batch of legs.
async fn request_wind(url: &str) -> Result<Vec<Value>, String> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = response.text().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        return Err(format!("Open-Meteo returned HTTP {}.", status.as_u16()));
    }
    let document: Value = serde_json::from_str(&body).map_err(|error| error.to_string())?;
    Ok(match document {
        Value::Array(locations) => locations,
        other => vec![other],
    })
}

/// The answer of a leg whose forecast is not available.
fn unavailable(index: usize) -> Value {
    serde_json::json!({
        "ok": false,
        "index": index,
        "error": "Forecast wind is temporarily unavailable.",
    })
}

/// The wind of a leg, between the two levels of pressure.
fn interpolated_wind(
    item: &WorkItem,
    current: &serde_json::Map<String, Value>,
    forecast_time: &str,
) -> Value {
    let lower_read = read_wind(current, item.lower_pressure_hpa);
    let upper_read = if item.upper_pressure_hpa == item.lower_pressure_hpa {
        lower_read
    } else {
        read_wind(current, item.upper_pressure_hpa)
    };

    // The original uses the level that it has for the level that it lacks.
    let (lower, upper) = match (lower_read, upper_read) {
        (Some(lower), Some(upper)) => (lower, upper),
        (Some(lower), None) => (lower, lower),
        (None, Some(upper)) => (upper, upper),
        (None, None) => {
            return serde_json::json!({
                "ok": false,
                "index": item.index,
                "error": "No forecast wind was available at the requested altitude.",
            });
        }
    };

    let requested_height = item.altitude_feet * 0.3048;
    let height_difference = upper.height - lower.height;
    let interpolation = if height_difference.abs() < 1.0 {
        0.0
    } else {
        ((requested_height - lower.height) / height_difference).clamp(0.0, 1.0)
    };

    let lower_vector = wind_vector(lower.speed, lower.direction);
    let upper_vector = wind_vector(upper.speed, upper.direction);
    let east = lower_vector.0 + (upper_vector.0 - lower_vector.0) * interpolation;
    let north = lower_vector.1 + (upper_vector.1 - lower_vector.1) * interpolation;
    let speed_knots = (east * east + north * north).sqrt();
    let direction_degrees = normalize_heading((-east).atan2(-north) * 180.0 / std::f64::consts::PI);
    let oat_celsius = lower.temperature + (upper.temperature - lower.temperature) * interpolation;
    let static_pressure_hpa = if lower.pressure == upper.pressure {
        lower.pressure as f64
    } else {
        (lower.pressure as f64).ln()
            + ((upper.pressure as f64).ln() - (lower.pressure as f64).ln()) * interpolation
    }
    .exp();
    let temperature_kelvin = oat_celsius + 273.15;
    let air_density = static_pressure_hpa * 100.0 / (287.05 * temperature_kelvin);
    let approximate_tas_factor = (1.225 / air_density).sqrt();
    let speed_of_sound_knots = (401.87 * temperature_kelvin).sqrt() * 1.943_844_492;

    let mut rounded_direction = round_away_from_zero(direction_degrees) as i64;
    if rounded_direction <= 0 || rounded_direction >= 360 {
        rounded_direction = 360;
    }

    serde_json::json!({
        "ok": true,
        "index": item.index,
        "latitude": item.latitude,
        "longitude": item.longitude,
        "altitudeFeet": item.altitude_feet,
        "forecastTime": forecast_time,
        "lowerPressureHpa": lower.pressure,
        "upperPressureHpa": upper.pressure,
        "windDirectionDegreesTrue": super::sim_state::round_to_even(direction_degrees, 2),
        "windDirectionRounded": rounded_direction,
        "windSpeedKnots": super::sim_state::round_to_even(speed_knots, 2),
        "windSpeedRounded": round_away_from_zero(speed_knots) as i64,
        "oatCelsius": super::sim_state::round_to_even(oat_celsius, 2),
        "staticPressureHpa": super::sim_state::round_to_even(static_pressure_hpa, 3),
        "airDensityKgM3": super::sim_state::round_to_even(air_density, 5),
        "approximateTasFactor": super::sim_state::round_to_even(approximate_tas_factor, 6),
        "speedOfSoundKnots": super::sim_state::round_to_even(speed_of_sound_knots, 2),
    })
}

/// The wind of one level of pressure.
#[derive(Debug, Clone, Copy)]
struct Wind {
    pressure: i32,
    speed: f64,
    direction: f64,
    height: f64,
    temperature: f64,
}

/// Reads the wind of one level of pressure of the answer of Open-Meteo.
fn read_wind(current: &serde_json::Map<String, Value>, pressure: i32) -> Option<Wind> {
    let speed = number_in(current, &format!("wind_speed_{pressure}hPa"))?;
    let direction = number_in(current, &format!("wind_direction_{pressure}hPa"))?;
    let height = number_in(current, &format!("geopotential_height_{pressure}hPa"))?;
    let temperature = number_in(current, &format!("temperature_{pressure}hPa"))?;
    if !speed.is_finite()
        || speed < 0.0
        || !direction.is_finite()
        || !height.is_finite()
        || !temperature.is_finite()
    {
        return None;
    }
    Some(Wind {
        pressure,
        speed,
        direction,
        height,
        temperature,
    })
}

/// The two levels of pressure that surround an altitude.
fn pressure_bracket(altitude_feet: f64) -> (i32, i32) {
    let altitude_meters = altitude_feet * 0.3048;
    let Some(first) = PRESSURE_LEVELS.first() else {
        return (1013, 1013);
    };
    if altitude_meters <= first.1 {
        return (first.0, first.0);
    }
    for index in 1..PRESSURE_LEVELS.len() {
        let level = PRESSURE_LEVELS[index];
        if altitude_meters <= level.1 {
            let previous = PRESSURE_LEVELS[index - 1];
            return (previous.0, level.0);
        }
    }
    let last = PRESSURE_LEVELS[PRESSURE_LEVELS.len() - 1];
    (last.0, last.0)
}

/// The vector of the wind, in the east and in the north.
fn wind_vector(speed: f64, direction_from_degrees: f64) -> (f64, f64) {
    let radians = direction_from_degrees * std::f64::consts::PI / 180.0;
    ((-speed) * radians.sin(), (-speed) * radians.cos())
}

/// Turns a heading into the range from 0 to 360 degrees.
fn normalize_heading(heading: f64) -> f64 {
    let normalized = heading % 360.0;
    if normalized < 0.0 {
        normalized + 360.0
    } else {
        normalized
    }
}

/// Rounds a value away from zero, like `MidpointRounding.AwayFromZero` does.
fn round_away_from_zero(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    value.round()
}

/// The number of a property of a document of JSON.
fn number_of(document: &Value, name: &str) -> Option<f64> {
    match document.get(name) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// The number of a property of an object of JSON.
fn number_in(document: &serde_json::Map<String, Value>, name: &str) -> Option<f64> {
    match document.get(name) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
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
fn failure(status: StatusCode, message: &str) -> Response {
    json_response(
        status,
        serde_json::json!({
            "ok": false,
            "error": message,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{pressure_bracket, wind_vector};

    #[test]
    fn finds_the_levels_of_pressure_of_an_altitude() {
        assert_eq!(pressure_bracket(0.0), (1000, 1000));
        assert_eq!(pressure_bracket(1000.0), (1000, 975));
        // The levels of pressure of the original surround the altitude of the
        // leg, and the level of 30 000 feet lies between 400 and 300 hectopascals.
        assert_eq!(pressure_bracket(30_000.0), (400, 300));
    }

    #[test]
    fn turns_the_wind_into_a_vector() {
        let (east, north) = wind_vector(10.0, 0.0);
        assert!(east.abs() < 1e-9);
        assert!((north + 10.0).abs() < 1e-9);
    }
}
