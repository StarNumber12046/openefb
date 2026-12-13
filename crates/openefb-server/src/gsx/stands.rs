//! The stands of the airport of GSX.
//!
//! The original connector answers the route of the stands with the parking
//! places that GSX publishes in the state of the airport.

use serde_json::{json, Value};

/// The airport of the state of GSX.
///
/// The original reads the airport of the handler of GSX and its parking
/// places.
pub fn airport_of(snapshot: Option<&Value>) -> Option<&Value> {
    snapshot?
        .get("handlerData")
        .and_then(|handler| handler.get("airport"))
        .filter(|airport| airport.is_object())
}

/// The parking places of the airport.
///
/// The original refuses a parking place that names itself as not a parking
/// place.
pub fn parkings_of(airport: Option<&Value>) -> Vec<Value> {
    let Some(parkings) = airport.and_then(|airport| airport.get("parkings")) else {
        return Vec::new();
    };
    let Some(parkings) = parkings.as_array() else {
        return Vec::new();
    };
    parkings
        .iter()
        .filter(|parking| {
            parking
                .get("isParking")
                .and_then(Value::as_bool)
                .unwrap_or(true)
        })
        .cloned()
        .collect()
}

/// The answer of the route of the stands.
///
/// The original names the fields of the answer after the fields of its
/// structure.
pub fn payload(
    connected: bool,
    gsx_running: bool,
    last_error: &str,
    hello: Option<&Value>,
    snapshot: Option<&Value>,
) -> (u16, Value) {
    let airport = airport_of(snapshot);
    let parkings = parkings_of(airport);

    if !connected || !gsx_running {
        let message = if last_error.is_empty() {
            "GSX Remote API v2 is not connected and running.".to_owned()
        } else {
            last_error.to_owned()
        };
        return (
            503,
            json!({
                "available": false,
                "connected": connected,
                "gsxRunning": gsx_running,
                "error": "gsx_remote_api_unavailable",
                "message": message,
                "stands": []
            }),
        );
    }

    let has_parkings = airport
        .and_then(|airport| airport.get("parkings"))
        .and_then(Value::as_array)
        .is_some();
    if airport.is_none() || !has_parkings {
        return (
            409,
            json!({
                "available": false,
                "connected": connected,
                "gsxRunning": gsx_running,
                "error": "no_airport_context",
                "message": "GSX has not published handlerData.airport.parkings for an airport yet.",
                "stands": []
            }),
        );
    }

    let gate_selection_supported = hello
        .and_then(|hello| hello.get("capabilities"))
        .and_then(Value::as_array)
        .map(|capabilities| {
            capabilities.iter().any(|value| {
                value
                    .as_str()
                    .is_some_and(|value| value.eq_ignore_ascii_case("gate"))
            })
        })
        .unwrap_or(false);

    let mut stands: Vec<Value> = parkings.iter().map(stand_payload).collect();
    stands.sort_by(|left, right| {
        let left_index = left
            .get("index")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        let right_index = right
            .get("index")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX);
        left_index.cmp(&right_index).then_with(|| {
            let left_name = left
                .get("uiName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let right_name = right
                .get("uiName")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            left_name.cmp(&right_name)
        })
    });

    let count = stands.len();
    let icao = airport
        .and_then(|airport| airport.get("icao"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let name = airport
        .and_then(|airport| airport.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();

    (
        200,
        json!({
            "available": true,
            "connected": connected,
            "gsxRunning": gsx_running,
            "gateSelectionSupported": gate_selection_supported,
            "source": "gsx_remote_api_v2",
            "availabilityScope": "known_stands_not_live_occupancy",
            "airport": {
                "icao": icao,
                "name": name,
            },
            "count": count,
            "stands": stands,
        }),
    )
}

/// The answer of a parking place of GSX.
///
/// The original names the fields of the answer after the fields of its
/// structure.
fn stand_payload(parking: &Value) -> Value {
    let ui_name = parking
        .get("uiName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let ui_gate_name = parking
        .get("uiGateName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let bgl_name = parking
        .get("bglName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let raw_type = parking
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| match parking.get("type") {
            Some(Value::Null) | None => String::new(),
            Some(value) => value.to_string(),
        });
    let ui_type = parking
        .get("uiType")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| match parking.get("uiType") {
            Some(Value::Null) | None => String::new(),
            Some(value) => value.to_string(),
        });
    let number = parking.get("number").and_then(Value::as_i64);
    let latitude = finite_number(parking, "lat");
    let longitude = finite_number(parking, "lon");
    let size_class = size_class(&ui_type, &raw_type);
    let jetway_count = jetway_count(parking);
    let mut has_jetway = parking.get("hasJetway").and_then(Value::as_bool);
    if has_jetway.is_none() {
        has_jetway = jetway_count.map(|count| count > 0);
    }
    let mut max_wingspan = finite_number(parking, "maxWingspan");
    if max_wingspan.is_some_and(|value| (value - 999.0).abs() < 0.001) {
        max_wingspan = None;
    }
    let identifier = first_non_empty(&[
        &bgl_name,
        &ui_gate_name,
        &ui_name,
        &number.map(|number| number.to_string()).unwrap_or_default(),
    ]);

    json!({
        "identifier": identifier,
        "uiName": ui_name,
        "uiGateName": ui_gate_name,
        "bglName": bgl_name,
        "profileKey": "",
        "number": number,
        "index": parking.get("index").and_then(Value::as_i64),
        "type": first_non_empty(&[&raw_type, &ui_type]),
        "uiType": ui_type,
        "sizeClass": size_class,
        "icaoClass": icao_class(&size_class),
        "hasJetway": has_jetway,
        "jetwayCount": jetway_count,
        "terminal": parking.get("uiTerminalName").and_then(Value::as_str).unwrap_or_default(),
        "group": match parking.get("uiGroup") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(value) => value.to_string(),
        },
        "latitude": latitude,
        "longitude": longitude,
        "heading": finite_number(parking, "heading"),
        "maxWingspanMeters": max_wingspan,
        "radiusLeftMeters": finite_number(parking, "radiusLeft"),
        "radiusRightMeters": finite_number(parking, "radiusRight"),
        "hasCoordinates": latitude.is_some() && longitude.is_some(),
        "occupancy": "unknown",
    })
}

/// The number of a parking place that GSX publishes.
fn finite_number(parking: &Value, name: &str) -> Option<f64> {
    let value = parking.get(name).and_then(Value::as_f64)?;
    if value.is_finite() {
        Some(value)
    } else {
        None
    }
}

/// The number of the jetways of a parking place.
fn jetway_count(parking: &Value) -> Option<i64> {
    for name in ["jetwayCount", "jetwaysCount", "numJetways"] {
        if let Some(count) = parking.get(name).and_then(Value::as_i64) {
            if count >= 0 {
                return Some(count);
            }
        }
    }
    parking
        .get("jetways")
        .and_then(Value::as_array)
        .map(|jetways| jetways.len() as i64)
}

/// The size of a parking place.
///
/// The original reads the names of the sizes in the order of the type of the
/// parking place.
fn size_class(ui_type: &str, raw_type: &str) -> String {
    for candidate in [ui_type, raw_type] {
        if candidate.trim().is_empty() {
            continue;
        }
        let normalized = candidate.replace(['_', '-'], " ").to_uppercase();
        if normalized.contains("EXTRA") {
            return "extra".to_owned();
        }
        if normalized.contains("HEAVY") {
            return "heavy".to_owned();
        }
        if normalized.contains("MEDIUM") {
            return "medium".to_owned();
        }
        if normalized.contains("SMALL") {
            return "small".to_owned();
        }
        if normalized.contains("LARGE") {
            return "large".to_owned();
        }
    }
    String::new()
}

/// The class of the size of a parking place.
fn icao_class(size_class: &str) -> String {
    match size_class {
        "small" => "A/B".to_owned(),
        "medium" => "C/D".to_owned(),
        "heavy" => "D/E".to_owned(),
        "extra" => "F".to_owned(),
        _ => String::new(),
    }
}

/// The first text of the list that is not empty.
fn first_non_empty(values: &[&str]) -> String {
    values
        .iter()
        .find(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{icao_class, payload, size_class};
    use serde_json::json;

    #[test]
    fn answers_that_gsx_is_not_available() {
        let (status, document) = payload(false, false, "", None, None);
        assert_eq!(status, 503);
        assert_eq!(document["available"], json!(false));
        assert_eq!(document["error"], json!("gsx_remote_api_unavailable"));
        assert_eq!(
            document["message"],
            json!("GSX Remote API v2 is not connected and running.")
        );
    }

    #[test]
    fn answers_that_gsx_has_no_airport() {
        let (status, document) = payload(true, true, "", None, None);
        assert_eq!(status, 409);
        assert_eq!(document["error"], json!("no_airport_context"));
    }

    #[test]
    fn answers_with_the_stands_of_the_airport() {
        let snapshot = json!({
            "handlerData": {
                "airport": {
                    "icao": "EGLL",
                    "name": "London Heathrow",
                    "parkings": [
                        { "uiName": "A1", "index": 1, "type": "medium" },
                        { "uiName": "B2", "index": 2, "type": "medium" }
                    ]
                }
            }
        });
        let hello = json!({ "capabilities": [ "gate" ] });
        let (status, document) = payload(true, true, "", Some(&hello), Some(&snapshot));
        assert_eq!(status, 200);
        assert_eq!(document["count"], json!(2));
        assert_eq!(document["gateSelectionSupported"], json!(true));
        assert_eq!(document["airport"]["icao"], json!("EGLL"));
        assert_eq!(document["stands"][0]["uiName"], json!("A1"));
        assert_eq!(document["stands"][0]["icaoClass"], json!("C/D"));
    }

    #[test]
    fn reads_the_size_of_a_parking_place() {
        assert_eq!(size_class("Medium", ""), "medium");
        assert_eq!(size_class("", "HEAVY_1"), "heavy");
        assert_eq!(size_class("", ""), "");
        assert_eq!(icao_class("small"), "A/B");
        assert_eq!(icao_class(""), "");
    }
}
