//! The magnetic track of the legs of a flight.
//!
//! The original connector answers the magnetic track of the legs of a flight
//! with the model of the magnetic field of the world of 2025, the `WMM2025`.
//! The port carries the same coefficients and the same sum, so that the
//! magnetic track of the pilot is the same as the magnetic track of the
//! original.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the model at the line 2153
//! and the route at the line 45914. The decompiled source misrenders the
//! recurrence of the derivative of the functions of Legendre in three
//! places, so the port follows the instructions of the assembly of the
//! original, which the port checked against the answers of the original.

use std::sync::OnceLock;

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

/// The coefficients of the model of the magnetic field of the world of 2025.
///
/// Every line holds the degree, the order, the two coefficients of the field
/// of 2025 and the two rates of the change of the field, like the table of the
/// model of the original.
const COEFFICIENTS: &str = "\
1 0 -29351.8 0.0 12.0 0.0
1 1 -1410.8 4545.4 9.7 -21.5
2 0 -2556.6 0.0 -11.6 0.0
2 1 2951.1 -3133.6 -5.2 -27.7
2 2 1649.3 -815.1 -8.0 -12.1
3 0 1361.0 0.0 -1.3 0.0
3 1 -2404.1 -56.6 -4.2 4.0
3 2 1243.8 237.5 0.4 -0.3
3 3 453.6 -549.5 -15.6 -4.1
4 0 895.0 0.0 -1.6 0.0
4 1 799.5 278.6 -2.4 -1.1
4 2 55.7 -133.9 -6.0 4.1
4 3 -281.1 212.0 5.6 1.6
4 4 12.1 -375.6 -7.0 -4.4
5 0 -233.2 0.0 0.6 0.0
5 1 368.9 45.4 1.4 -0.5
5 2 187.2 220.2 0.0 2.2
5 3 -138.7 -122.9 0.6 0.4
5 4 -142.0 43.0 2.2 1.7
5 5 20.9 106.1 0.9 1.9
6 0 64.4 0.0 -0.2 0.0
6 1 63.8 -18.4 -0.4 0.3
6 2 76.9 16.8 0.9 -1.6
6 3 -115.7 48.8 1.2 -0.4
6 4 -40.9 -59.8 -0.9 0.9
6 5 14.9 10.9 0.3 0.7
6 6 -60.7 72.7 0.9 0.9
7 0 79.5 0.0 0.0 0.0
7 1 -77.0 -48.9 -0.1 0.6
7 2 -8.8 -14.4 -0.1 0.5
7 3 59.3 -1.0 0.5 -0.8
7 4 15.8 23.4 -0.1 0.0
7 5 2.5 -7.4 -0.8 -1.0
7 6 -11.1 -25.1 -0.8 0.6
7 7 14.2 -2.3 0.8 -0.2
8 0 23.2 0.0 -0.1 0.0
8 1 10.8 7.1 0.2 -0.2
8 2 -17.5 -12.6 0.0 0.5
8 3 2.0 11.4 0.5 -0.4
8 4 -21.7 -9.7 -0.1 0.4
8 5 16.9 12.7 0.3 -0.5
8 6 15.0 0.7 0.2 -0.6
8 7 -16.8 -5.2 0.0 0.3
8 8 0.9 3.9 0.2 0.2
9 0 4.6 0.0 0.0 0.0
9 1 7.8 -24.8 -0.1 -0.3
9 2 3.0 12.2 0.1 0.3
9 3 -0.2 8.3 0.3 -0.3
9 4 -2.5 -3.3 -0.3 0.3
9 5 -13.1 -5.2 0.0 0.2
9 6 2.4 7.2 0.3 -0.1
9 7 8.6 -0.6 -0.1 -0.2
9 8 -8.7 0.8 0.1 0.4
9 9 -12.9 10.0 -0.1 0.1
10 0 -1.3 0.0 0.1 0.0
10 1 -6.4 3.3 0.0 0.0
10 2 0.2 0.0 0.1 0.0
10 3 2.0 2.4 0.1 -0.2
10 4 -1.0 5.3 0.0 0.1
10 5 -0.6 -9.1 -0.3 -0.1
10 6 -0.9 0.4 0.0 0.1
10 7 1.5 -4.2 -0.1 0.0
10 8 0.9 -3.8 -0.1 -0.1
10 9 -2.7 0.9 0.0 0.2
10 10 -3.9 -9.1 0.0 0.0
11 0 2.9 0.0 0.0 0.0
11 1 -1.5 0.0 0.0 0.0
11 2 -2.5 2.9 0.0 0.1
11 3 2.4 -0.6 0.0 0.0
11 4 -0.6 0.2 0.0 0.1
11 5 -0.1 0.5 -0.1 0.0
11 6 -0.6 -0.3 0.0 0.0
11 7 -0.1 -1.2 0.0 0.1
11 8 1.1 -1.7 -0.1 0.0
11 9 -1.0 -2.9 -0.1 0.0
11 10 -0.2 -1.8 -0.1 0.0
11 11 2.6 -2.3 -0.1 0.0
12 0 -2.0 0.0 0.0 0.0
12 1 -0.2 -1.3 0.0 0.0
12 2 0.3 0.7 0.0 0.0
12 3 1.2 1.0 0.0 -0.1
12 4 -1.3 -1.4 0.0 0.1
12 5 0.6 0.0 0.0 0.0
12 6 0.6 0.6 0.1 0.0
12 7 0.5 -0.1 0.0 0.0
12 8 -0.1 0.8 0.0 0.0
12 9 -0.4 0.1 0.0 0.0
12 10 -0.2 -1.0 -0.1 0.0
12 11 -1.3 0.1 0.0 0.0
12 12 -0.7 0.2 -0.1 -0.1";

/// The coefficients of the model of the magnetic field of the world of 2025.
struct Coefficients {
    main_g: Vec<f64>,
    main_h: Vec<f64>,
    rate_g: Vec<f64>,
    rate_h: Vec<f64>,
}

impl Coefficients {
    /// Reads the table of the coefficients.
    fn read() -> Self {
        let mut main_g = vec![0.0; 91];
        let mut main_h = vec![0.0; 91];
        let mut rate_g = vec![0.0; 91];
        let mut rate_h = vec![0.0; 91];
        for line in COEFFICIENTS.lines() {
            let values: Vec<&str> = line.split_whitespace().collect();
            if values.len() < 6 {
                continue;
            }
            let degree: usize = values[0].parse().unwrap_or_default();
            let order: usize = values[1].parse().unwrap_or_default();
            let index = degree * (degree + 1) / 2 + order;
            main_g[index] = values[2].parse().unwrap_or_default();
            main_h[index] = values[3].parse().unwrap_or_default();
            rate_g[index] = values[4].parse().unwrap_or_default();
            rate_h[index] = values[5].parse().unwrap_or_default();
        }
        Self {
            main_g,
            main_h,
            rate_g,
            rate_h,
        }
    }
}

/// The coefficients of the model, read once.
fn coefficients() -> &'static Coefficients {
    static COEFFICIENTS: OnceLock<Coefficients> = OnceLock::new();
    COEFFICIENTS.get_or_init(Coefficients::read)
}

/// A moment of the calendar, in the time of UTC.
#[derive(Debug, Clone, Copy)]
struct Moment {
    year: i64,
    /// The seconds between the first of January of the year and the moment.
    seconds_into_year: f64,
    /// The seconds of a year, which is 365 or 366 days.
    length_of_year: f64,
}

impl Moment {
    /// The years that pass between the epoch of the model and the moment.
    fn years_from_epoch(&self) -> f64 {
        self.year as f64 + self.seconds_into_year / self.length_of_year - 2025.0
    }
}

/// A moment of the calendar, with its seconds since the epoch.
#[derive(Debug, Clone, Copy)]
struct ParsedMoment {
    year: i64,
    epoch_seconds: i64,
}

impl ParsedMoment {
    /// The moment of the model.
    fn moment(&self) -> Moment {
        let year_start = crate::utc::days_from_civil(self.year, 1, 1) * 86_400;
        let next_year = crate::utc::days_from_civil(self.year + 1, 1, 1) * 86_400;
        Moment {
            year: self.year,
            seconds_into_year: (self.epoch_seconds - year_start) as f64,
            length_of_year: (next_year - year_start) as f64,
        }
    }

    /// The date of the moment, like the original writes it.
    fn date_text(&self) -> String {
        let (year, month, day, _, _, _) = crate::utc::civil_from_seconds(self.epoch_seconds);
        format!("{year:04}-{month:02}-{day:02}")
    }
}

/// Answers `POST /efbx/navigation/magnetictrack`.
///
/// The original answers the magnetic track of every leg of the flight with
/// the model of the magnetic field of the world of 2025.
pub(crate) async fn magnetic_track(
    State(_state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigation/magnetictrack");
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
    if !document.is_object() {
        return failure(StatusCode::BAD_REQUEST, "A JSON request body is required.");
    }

    let request_latitude = number_of(&document, "latitude");
    let request_longitude = number_of(&document, "longitude");
    let request_altitude = number_of(&document, "altitudeFeet");
    let request_track = number_of(&document, "trueTrack");
    let request_date = text_of(&document, "date");

    let legs = match document.get("legs") {
        Some(Value::Array(legs)) => legs.clone(),
        Some(Value::Null) | None => vec![document.clone()],
        Some(_) => {
            return failure(
                StatusCode::BAD_REQUEST,
                "The request body is not valid JSON.",
            );
        }
    };
    if legs.is_empty() || legs.len() > MAXIMUM_LEGS {
        return failure(
            StatusCode::BAD_REQUEST,
            &format!("Supply between 1 and {MAXIMUM_LEGS} legs."),
        );
    }

    let mut results: Vec<Value> = Vec::with_capacity(legs.len());
    for (index, leg) in legs.iter().enumerate() {
        let latitude = number_of(leg, "latitude").or(request_latitude);
        let longitude = number_of(leg, "longitude").or(request_longitude);
        let true_track = number_of(leg, "trueTrack").or(request_track);
        let altitude_feet = number_of(leg, "altitudeFeet")
            .or(request_altitude)
            .unwrap_or(0.0);
        let date = text_of(leg, "date").or(request_date.clone());

        let valid = matches!(latitude, Some(value) if value.is_finite())
            && matches!(longitude, Some(value) if value.is_finite())
            && matches!(true_track, Some(value) if value.is_finite())
            && altitude_feet.is_finite()
            && latitude.unwrap_or_default() >= -90.0
            && latitude.unwrap_or_default() <= 90.0
            && longitude.unwrap_or_default() >= -180.0
            && longitude.unwrap_or_default() <= 180.0
            && (-2000.0..=100_000.0).contains(&altitude_feet);
        if !valid {
            return failure(
                StatusCode::BAD_REQUEST,
                &format!(
                    "Invalid values for leg {}. Latitude must be -90..90, longitude -180..180, and altitude -2,000..100,000 ft.",
                    index + 1
                ),
            );
        }

        let Some(moment) = date.and_then(|date| parse_moment(&date)) else {
            return failure(
                StatusCode::BAD_REQUEST,
                &format!(
                    "Invalid date for leg {}. WMM2025 accepts ISO dates from 2025-01-01 through 2029-12-31.",
                    index + 1
                ),
            );
        };

        let latitude = latitude.unwrap_or_default();
        let longitude = longitude.unwrap_or_default();
        let true_track = true_track.unwrap_or_default();
        let declination = declination(
            latitude,
            longitude,
            altitude_feet * 0.000_304_8,
            &moment.moment(),
        );
        let normalized_true_track = normalize_heading(true_track);
        let magnetic_track = normalize_heading(normalized_true_track - declination);
        let mut rounded_magnetic_track = round_away_from_zero(magnetic_track) as i64;
        if rounded_magnetic_track <= 0 || rounded_magnetic_track >= 360 {
            rounded_magnetic_track = 360;
        }

        results.push(serde_json::json!({
            "index": index,
            "latitude": latitude,
            "longitude": longitude,
            "altitudeFeet": altitude_feet,
            "date": moment.date_text(),
            "trueTrack": super::sim_state::round_to_even(normalized_true_track, 4),
            "declination": super::sim_state::round_to_even(declination, 4),
            "variation": variation_text(declination),
            "magneticTrack": super::sim_state::round_to_even(magnetic_track, 4),
            "magneticTrackRounded": rounded_magnetic_track,
        }));
    }

    json_response(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "model": "WMM2025",
            "convention": "East declination is positive; magneticTrack = trueTrack - declination.",
            "results": results,
        }),
    )
}

/// The magnetic declination of a place, in degrees.
///
/// The port carries the sum of the model of the original, so that the answer
/// of the port is the answer of the original.
fn declination(latitude: f64, longitude: f64, altitude_km: f64, moment: &Moment) -> f64 {
    let coefficients = coefficients();
    let years_from_epoch = moment.years_from_epoch();

    let latitude_radians = latitude * std::f64::consts::PI / 180.0;
    let longitude_radians = longitude * std::f64::consts::PI / 180.0;
    let cos_latitude = latitude_radians.cos();
    let sin_latitude = latitude_radians.sin();

    let eccentricity_squared = 0.006_694_380_004_260_592;
    let radius_of_curvature =
        6378.137 / (1.0 - eccentricity_squared * sin_latitude * sin_latitude).sqrt();
    let x_prime = (radius_of_curvature + altitude_km) * cos_latitude;
    let z_prime = (radius_of_curvature * (1.0 - eccentricity_squared) + altitude_km) * sin_latitude;
    let radius = (x_prime * x_prime + z_prime * z_prime).sqrt();
    let geocentric_latitude = (z_prime / radius).asin();
    let sin_phi = geocentric_latitude.sin();
    let cos_phi = geocentric_latitude.cos();

    let (p, dp) = legendre_functions(sin_phi);

    let cos_longitude = longitude_radians.cos();
    let sin_longitude = longitude_radians.sin();
    let mut cos_m_longitude = [0.0_f64; 13];
    let mut sin_m_longitude = [0.0_f64; 13];
    cos_m_longitude[0] = 1.0;
    cos_m_longitude[1] = cos_longitude;
    sin_m_longitude[1] = sin_longitude;
    for m in 2..=12 {
        cos_m_longitude[m] =
            cos_m_longitude[m - 1] * cos_longitude - sin_m_longitude[m - 1] * sin_longitude;
        sin_m_longitude[m] =
            cos_m_longitude[m - 1] * sin_longitude + sin_m_longitude[m - 1] * cos_longitude;
    }

    let radius_ratio = 6371.2 / radius;
    let mut relative_radius_power = [0.0_f64; 13];
    relative_radius_power[0] = radius_ratio * radius_ratio;
    for n in 1..=12 {
        relative_radius_power[n] = relative_radius_power[n - 1] * radius_ratio;
    }

    let mut north = 0.0;
    let mut east = 0.0;
    let mut down = 0.0;
    for (n, radius_power) in relative_radius_power.iter().enumerate().skip(1) {
        for m in 0..=n {
            let index = n * (n + 1) / 2 + m;
            let g = coefficients.main_g[index] + years_from_epoch * coefficients.rate_g[index];
            let h = coefficients.main_h[index] + years_from_epoch * coefficients.rate_h[index];
            let common = g * cos_m_longitude[m] + h * sin_m_longitude[m];
            down -= radius_power * common * (n + 1) as f64 * p[index];
            east += radius_power
                * (g * sin_m_longitude[m] - h * cos_m_longitude[m])
                * m as f64
                * p[index];
            north -= radius_power * common * dp[index];
        }
    }

    if cos_phi.abs() > 1e-10 {
        east /= cos_phi;
    } else {
        east = polar_east_field(
            sin_phi,
            &relative_radius_power,
            sin_m_longitude[1],
            cos_m_longitude[1],
            years_from_epoch,
            coefficients,
        );
    }

    let rotation = geocentric_latitude - latitude_radians;
    let geodetic_north = north * rotation.cos() - down * rotation.sin();
    east.atan2(geodetic_north) * 180.0 / std::f64::consts::PI
}

/// The functions of Legendre and their derivatives.
fn legendre_functions(x: f64) -> (Vec<f64>, Vec<f64>) {
    let z = ((1.0 - x) * (1.0 + x)).sqrt();
    let mut p = vec![0.0_f64; 91];
    let mut dp = vec![0.0_f64; 91];
    let mut schmidt = vec![0.0_f64; 91];
    p[0] = 1.0;
    schmidt[0] = 1.0;

    for n in 1..=12 {
        for m in 0..=n {
            let index = n * (n + 1) / 2 + m;
            if n == m {
                let previous = (n - 1) * n / 2 + m - 1;
                p[index] = z * p[previous];
                dp[index] = z * dp[previous] + x * p[previous];
                continue;
            }
            if n == 1 && m == 0 {
                p[index] = x * p[0];
                dp[index] = x * dp[0] - z * p[0];
                continue;
            }
            let previous_degree = (n - 1) * n / 2 + m;
            if n >= 2 && m > n - 2 {
                p[index] = x * p[previous_degree];
                dp[index] = x * dp[previous_degree] - z * p[previous_degree];
                continue;
            }
            let two_degrees_back = (n - 2) * (n - 1) / 2 + m;
            let k = ((n as f64 - 1.0) * (n as f64 - 1.0) - (m * m) as f64)
                / ((2.0 * n as f64 - 1.0) * (2.0 * n as f64 - 3.0));
            p[index] = x * p[previous_degree] - k * p[two_degrees_back];
            dp[index] = x * dp[previous_degree] - z * p[previous_degree] - k * dp[two_degrees_back];
        }
    }

    for degree in 1..=12 {
        let mut index = degree * (degree + 1) / 2;
        let previous = (degree - 1) * degree / 2;
        schmidt[index] = schmidt[previous] * (2.0 * degree as f64 - 1.0) / degree as f64;
        for order in 1..=degree {
            index = degree * (degree + 1) / 2 + order;
            let previous = index - 1;
            schmidt[index] = schmidt[previous]
                * (((degree - order) as f64 + 1.0) * if order == 1 { 2.0 } else { 1.0 }
                    / (degree + order) as f64)
                    .sqrt();
        }
    }

    for degree in 1..=12 {
        for order in 0..=degree {
            let index = degree * (degree + 1) / 2 + order;
            p[index] *= schmidt[index];
            dp[index] *= -schmidt[index];
        }
    }

    (p, dp)
}

/// The east field of the model at the poles, where the cosine vanishes.
fn polar_east_field(
    sin_phi: f64,
    relative_radius_power: &[f64; 13],
    sin_longitude: f64,
    cos_longitude: f64,
    years_from_epoch: f64,
    coefficients: &Coefficients,
) -> f64 {
    let mut result = 0.0;
    let mut schmidt_1 = 1.0;
    let mut polar_p = [0.0_f64; 13];
    polar_p[0] = 1.0;
    for n in 1..=12 {
        let index = n * (n + 1) / 2 + 1;
        let number = schmidt_1 * (2.0 * n as f64 - 1.0) / n as f64;
        let schmidt_3 = number * (2.0 * n as f64 / (n as f64 + 1.0)).sqrt();
        schmidt_1 = number;
        if n == 1 {
            polar_p[n] = polar_p[n - 1];
        } else {
            let k = ((n as f64 - 1.0) * (n as f64 - 1.0) - 1.0)
                / ((2.0 * n as f64 - 1.0) * (2.0 * n as f64 - 3.0));
            polar_p[n] = sin_phi * polar_p[n - 1] - k * polar_p[n - 2];
        }
        let g = coefficients.main_g[index] + years_from_epoch * coefficients.rate_g[index];
        let h = coefficients.main_h[index] + years_from_epoch * coefficients.rate_h[index];
        result += relative_radius_power[n]
            * (g * sin_longitude - h * cos_longitude)
            * polar_p[n]
            * schmidt_3;
    }
    result
}

/// Reads a moment of the request of the model.
///
/// The original reads the date with the parser of .NET and only accepts the
/// years from 2025 through 2029, because the table of the model holds those
/// years.
fn parse_moment(value: &str) -> Option<ParsedMoment> {
    let value = value.trim();
    if value.is_empty() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let (year, _, _, _, _, _) = crate::utc::civil_from_seconds(now);
        return Some(ParsedMoment {
            year,
            epoch_seconds: now - now.rem_euclid(86_400),
        });
    }

    let (date, rest) = match value.split_once(['T', 't', ' ']) {
        Some((date, rest)) => (date, Some(rest)),
        None => (value, None),
    };
    let mut date_parts = date.split(['-', '/']);
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let mut hours = 0_i64;
    let mut minutes = 0_i64;
    let mut seconds = 0_i64;
    let mut offset_minutes = 0_i64;
    if let Some(rest) = rest {
        let rest = rest.trim();
        let (clock, zone) = split_zone(rest);
        let mut clock_parts = clock.split(':');
        hours = clock_parts.next()?.parse().ok()?;
        minutes = clock_parts.next().unwrap_or("0").parse().ok()?;
        let second_text = clock_parts.next().unwrap_or("0");
        if clock_parts.next().is_some() {
            return None;
        }
        seconds = second_text
            .split_once('.')
            .map(|(seconds, _)| seconds)
            .unwrap_or(second_text)
            .parse()
            .ok()?;
        offset_minutes = zone_offset_minutes(zone)?;
        if !(0..=23).contains(&hours)
            || !(0..=59).contains(&minutes)
            || !(0..=59).contains(&seconds)
        {
            return None;
        }
    }

    let days = crate::utc::days_from_civil(year, month, day);
    let epoch_seconds =
        days * 86_400 + hours * 3_600 + minutes * 60 + seconds - offset_minutes * 60;
    let (utc_year, _, _, _, _, _) = crate::utc::civil_from_seconds(epoch_seconds);
    if !(2025..=2029).contains(&utc_year) {
        return None;
    }
    Some(ParsedMoment {
        year: utc_year,
        epoch_seconds,
    })
}

/// Splits the clock of a moment from its zone.
fn split_zone(rest: &str) -> (&str, &str) {
    if let Some(clock) = rest.strip_suffix('Z') {
        return (clock, "Z");
    }
    if let Some(clock) = rest.strip_suffix('z') {
        return (clock, "Z");
    }
    let bytes = rest.as_bytes();
    for index in (1..bytes.len()).rev() {
        if bytes[index] == b'+' || bytes[index] == b'-' {
            return (&rest[..index], &rest[index..]);
        }
    }
    (rest, "")
}

/// The difference of the time of a moment, in minutes.
fn zone_offset_minutes(zone: &str) -> Option<i64> {
    if zone.is_empty() || zone.eq_ignore_ascii_case("Z") {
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
    let hours: i64 = hours.parse().ok()?;
    let minutes: i64 = minutes.parse().ok()?;
    if !(0..=14).contains(&hours) || !(0..=59).contains(&minutes) {
        return None;
    }
    let offset = hours * 60 + minutes;
    Some(if negative { -offset } else { offset })
}

/// The variation of the magnetic field, like the original writes it.
fn variation_text(declination: f64) -> String {
    let magnitude = super::sim_state::round_to_even(declination.abs(), 1);
    let hemisphere = if declination >= 0.0 { "E" } else { "W" };
    format!("{magnitude:.1}°{hemisphere}")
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
    // The rounding of Rust already sends the halfway cases away from zero.
    value.round()
}

/// The number of a property of a document of JSON.
///
/// The original reads the numbers of the request as numbers, but the parser
/// of .NET also reads a text as a number, so the port reads both.
fn number_of(document: &Value, name: &str) -> Option<f64> {
    match document.get(name) {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// The text of a property of a document of JSON.
fn text_of(document: &Value, name: &str) -> Option<String> {
    match document.get(name) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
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
    use super::{declination, parse_moment, round_away_from_zero, variation_text, Moment};

    /// A moment of the model, for the tests.
    fn moment(year: i64, epoch_seconds: i64) -> Moment {
        let parsed = super::ParsedMoment {
            year,
            epoch_seconds,
        };
        parsed.moment()
    }

    #[test]
    fn reads_a_date_of_the_model() {
        let parsed = parse_moment("2026-06-15").expect("the date");
        assert_eq!(parsed.year, 2026);
        assert!(parse_moment("2024-12-31").is_none());
        assert!(parse_moment("2030-01-01").is_none());
        assert!(parse_moment("not a date").is_none());
    }

    #[test]
    fn reads_a_date_with_a_zone() {
        // The original reads the date with `DateTimeStyles.AdjustToUniversal`,
        // so the hour of the zone of the date becomes the hour of the universal
        // time.
        let parsed = parse_moment("2026-06-15T12:00:00+02:00").expect("the date");
        assert_eq!(parsed.epoch_seconds, 1_781_517_600);
    }

    #[test]
    fn rounds_away_from_zero() {
        assert_eq!(round_away_from_zero(0.5), 1.0);
        assert_eq!(round_away_from_zero(-0.5), -1.0);
        assert_eq!(round_away_from_zero(2.4), 2.0);
        assert_eq!(round_away_from_zero(2.5), 3.0);
    }

    #[test]
    fn writes_the_variation_of_the_field() {
        assert_eq!(variation_text(3.25), "3.2°E");
        assert_eq!(variation_text(-3.25), "3.2°W");
    }

    #[test]
    fn computes_the_declination_of_a_place() {
        // The original answers 0.9157868693108995 degrees to the east for
        // London on the first of January of 2025, which the port reproduces.
        let declination = declination(51.5, -0.1, 0.0, &moment(2025, 1_735_689_600));
        assert!(
            (declination - 0.915_786_869_310_899_5).abs() < 1e-9,
            "{declination}"
        );
    }

    #[test]
    fn computes_the_declination_of_a_place_in_the_tropics() {
        // The original answers -4.016243861527628 degrees for the point of
        // the origin of the map.
        let declination = declination(0.0, 0.0, 0.0, &moment(2025, 1_735_689_600));
        assert!(
            (declination + 4.016_243_861_527_628).abs() < 1e-9,
            "{declination}"
        );
    }
}
