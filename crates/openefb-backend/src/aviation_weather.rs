//! Aviation weather lookup for the local backend.
//!
//! The connector expects `/v1/aviation?ids=...` to return the latest METAR
//! and TAF for each requested station. This module reads those products from
//! the worldwide Aviation Weather Center Data API and maps them to the
//! response shape used by AvWx.

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const AWC_API: &str = "https://aviationweather.gov/api/site";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CACHE_LIFETIME: Duration = Duration::from_secs(60);
const MAX_STATIONS: usize = 100;

struct CacheEntry {
    response: String,
    expires: Instant,
}

static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();

/// Answers `GET /v1/aviation?ids=<comma-separated ICAO stations>`.
pub(crate) async fn aviation(Query(query): Query<HashMap<String, String>>) -> Response {
    let stations = query
        .get("ids")
        .map(|ids| {
            ids.split(',')
                .map(str::trim)
                .filter(|station| !station.is_empty())
                .map(str::to_ascii_uppercase)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut unique = Vec::new();
    for station in stations {
        if !unique.contains(&station) {
            unique.push(station);
        }
    }
    if unique.is_empty()
        || unique.len() > MAX_STATIONS
        || unique.iter().any(|station| {
            station.len() != 4
                || !station
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
    {
        return (StatusCode::BAD_REQUEST, "invalid aviation weather stations").into_response();
    }

    let cache_key = unique.join(",");
    if let Some(response) = cached(&cache_key) {
        return json_response(response);
    }

    let client = match reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .user_agent(concat!("OpenEFB/", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            tracing::error!(%error, "could not build Aviation Weather Center client");
            return weather_unavailable();
        }
    };
    let station_ids = unique.join(",");
    let (metars, tafs) = tokio::join!(
        fetch_product(&client, "metar", &station_ids),
        fetch_product(&client, "taf", &station_ids),
    );
    let (metars, tafs) = match (metars, tafs) {
        (Ok(metars), Ok(tafs)) => (metars, tafs),
        (Err(error), _) | (_, Err(error)) => {
            tracing::warn!(%error, "Aviation Weather Center request failed");
            return weather_unavailable();
        }
    };

    let mut answer = Map::new();
    for station in unique {
        let metar = metars
            .iter()
            .find(|item| item.get("icaoId").and_then(Value::as_str) == Some(&station));
        let taf = tafs
            .iter()
            .find(|item| item.get("icaoId").and_then(Value::as_str) == Some(&station));
        if metar.is_none() && taf.is_none() {
            continue;
        }

        let metar = metar.unwrap_or(&Value::Null);
        let taf = taf.unwrap_or(&Value::Null);
        let cloud_base = metar
            .get("clouds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|cloud| cloud.get("base").and_then(number_or_null))
            .filter_map(|base| base.as_f64())
            .min_by(f64::total_cmp);

        answer.insert(
            station,
            json!({
                "metar": metar.get("rawOb").and_then(Value::as_str).unwrap_or(""),
                "windDir": metar.get("wdir").and_then(number_or_null),
                "windStren": metar.get("wspd").and_then(number_or_null),
                "windGust": metar.get("wgst").and_then(number_or_null),
                "oat": metar.get("temp").and_then(number_or_null),
                "altim": metar.get("altim").and_then(number_or_null),
                "altiminhg": metar.get("altim").and_then(number_or_null),
                "flight_cat": metar.get("fltCat").and_then(Value::as_str),
                "obsTime": metar.get("reportTime").and_then(Value::as_str),
                "vis": metar.get("visib"),
                "cloud_base": cloud_base,
                "taf": taf.get("rawTAF").and_then(Value::as_str).unwrap_or(""),
                "tafTime": taf.get("issueTime").and_then(Value::as_str),
                "tafFrom": taf.get("validTimeFrom").and_then(epoch_time),
                "tafTo": taf.get("validTimeTo").and_then(epoch_time),
            }),
        );
    }

    let response = Value::Object(answer).to_string();
    remember(cache_key, response.clone());
    json_response(response)
}

async fn fetch_product(
    client: &reqwest::Client,
    product: &str,
    stations: &str,
) -> Result<Vec<Value>, String> {
    let response = client
        .get(format!("{AWC_API}/{product}"))
        .query(&[("ids", stations), ("format", "json")])
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if response.status() == StatusCode::NO_CONTENT {
        return Ok(Vec::new());
    }
    let response = response
        .error_for_status()
        .map_err(|error| error.to_string())?;
    response
        .json::<Vec<Value>>()
        .await
        .map_err(|error| error.to_string())
}

fn number_or_null(value: &Value) -> Option<Value> {
    match value {
        Value::Number(_) => Some(value.clone()),
        Value::String(text) => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number),
        _ => None,
    }
}

fn epoch_time(value: &Value) -> Option<String> {
    let seconds = value.as_i64()?;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let shifted_days = days.checked_add(719_468)?;
    let era = shifted_days.div_euclid(146_097);
    let day_of_era = shifted_days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        day_seconds / 3_600,
        day_seconds % 3_600 / 60,
        day_seconds % 60
    ))
}

fn cached(key: &str) -> Option<String> {
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache.lock().ok()?;
    let entry = cache.get(key)?;
    if entry.expires <= Instant::now() {
        cache.remove(key);
        return None;
    }
    Some(entry.response.clone())
}

fn remember(key: String, response: String) {
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut cache) = cache.lock() {
        cache.insert(
            key,
            CacheEntry {
                response,
                expires: Instant::now() + CACHE_LIFETIME,
            },
        );
    }
}

fn json_response(body: String) -> Response {
    (
        StatusCode::OK,
        [(
            axum::http::header::CONTENT_TYPE,
            "application/json; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

fn weather_unavailable() -> Response {
    (
        StatusCode::BAD_GATEWAY,
        axum::Json(json!({ "error": "weather_upstream_error" })),
    )
        .into_response()
}
