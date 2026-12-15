//! The native jetway of the simulator.
//!
//! The original connector reads the stand of the aircraft out of the
//! facilities of the simulator, reads the state of the native jetway out of
//! the jetway data of the simulator and moves the jetway with the event
//! `TOGGLE_JETWAY` of the simulator.
//!
//! This module holds the parts of that protocol that do not talk to the
//! simulator: the names of the states of the jetway, the distance between
//! the aircraft and the stand, the name of the stand and the payload of the
//! two routes of the original.
//!
//! The source is the decompiled `Program.cs` and `WebServer.cs` of the
//! connector under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::OnceLock;

use openefb_simconnect::jetway::{AirportFacility, TaxiParkingFacility};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::sim_state::round_to_even;

/// The gate that owns the command of the jetway.
///
/// The original keeps one command of the jetway at a time, so that two
/// requests of the frontend cannot move the jetway twice.
static OPERATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// The gate that owns the command of the jetway.
pub fn operation_lock() -> &'static Mutex<()> {
    OPERATION_LOCK.get_or_init(|| Mutex::new(()))
}

/// The largest distance between the aircraft and the stand of the jetway.
///
/// The original refuses a stand that lies further away than this distance.
pub const MAXIMUM_PARKING_DISTANCE_METERS: f64 = 35.0;

/// The largest distance between the aircraft and the airport of the stand.
///
/// The original asks for the airport that is closest to the aircraft and
/// refuses the jetway when the airport lies further away than this distance.
pub const MAXIMUM_AIRPORT_DISTANCE_NM: f64 = 5.0;

/// The largest speed of the aircraft that still allows the jetway to move.
///
/// The original keeps the jetway of an aircraft that moves.
pub const MAXIMUM_GROUND_SPEED: f64 = 0.5;

/// One parking of an airport.
///
/// The original names this structure `NativeAirportParkingInfo` and keeps it
/// in the cache of the parkings of the airport.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeParking {
    /// The index of the parking in the list of the simulator.
    pub facility_index: i32,
    /// The kind of the parking.
    pub parking_type: i32,
    /// The name of the parking.
    pub name: i32,
    /// The suffix of the parking.
    pub suffix: i32,
    /// The number of the parking.
    pub number: u32,
    /// The heading of the parking in degrees.
    pub heading: f64,
    /// The radius of the parking in meters.
    pub radius_meters: f64,
    /// The latitude of the parking in degrees.
    pub latitude: f64,
    /// The longitude of the parking in degrees.
    pub longitude: f64,
    /// The name of the stand as the stand selector of GSX knows it.
    pub gsx_name: String,
}

/// One jetway of the simulator.
///
/// The original names this structure `NativeJetwayInfo`.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeJetway {
    /// The identifier of the airport of the jetway.
    pub airport_icao: String,
    /// The index of the parking of the jetway.
    pub parking_index: i32,
    /// The latitude of the jetway in degrees.
    pub latitude: f64,
    /// The longitude of the jetway in degrees.
    pub longitude: f64,
    /// The altitude of the jetway in feet.
    pub altitude: f64,
    /// The pitch of the jetway in degrees.
    pub pitch: f64,
    /// The bank of the jetway in degrees.
    pub bank: f64,
    /// The heading of the jetway in degrees.
    pub heading: f64,
    /// The state of the jetway.
    pub status: i32,
    /// The door of the aircraft that the jetway serves.
    pub door: i32,
    /// The position of the door of the aircraft relative to the jetway.
    pub exit_door_relative_x: f64,
    /// The position of the door of the aircraft relative to the jetway.
    pub exit_door_relative_y: f64,
    /// The position of the door of the aircraft relative to the jetway.
    pub exit_door_relative_z: f64,
    /// The object of the simulator that holds the jetway.
    pub jetway_object_id: u32,
    /// The object of the simulator that the jetway serves.
    pub attached_object_id: u32,
}

/// The jetway of the stand of the aircraft.
///
/// The original names this structure `NativeJetwayContext`.
#[derive(Debug, Clone, PartialEq)]
pub struct JetwayContext {
    /// The identifier of the airport of the stand.
    pub airport_icao: String,
    /// The stand of the aircraft.
    pub parking: NativeParking,
    /// The distance between the aircraft and the stand in meters.
    pub parking_distance_meters: f64,
    /// The jetway of the stand.
    pub jetway: NativeJetway,
}

/// Builds the parking of an airport.
///
/// The original places the parking with the offset of the parking relative
/// to the position of the airport.
pub fn parking_from_facility(
    facility_index: i32,
    airport: &AirportFacility,
    parking: &TaxiParkingFacility,
) -> NativeParking {
    let latitude =
        airport.latitude + f64::from(parking.bias_z) / 6_378_137.0 * 180.0 / std::f64::consts::PI;
    let longitude_scale = (airport.latitude * std::f64::consts::PI / 180.0).cos();
    let mut longitude = airport.longitude;
    if longitude_scale.abs() > 1e-06 {
        longitude += f64::from(parking.bias_x) / (6_378_137.0 * longitude_scale) * 180.0
            / std::f64::consts::PI;
    }

    NativeParking {
        facility_index,
        parking_type: parking.parking_type,
        name: parking.name,
        suffix: parking.suffix,
        number: parking.number,
        heading: f64::from(parking.heading),
        radius_meters: f64::from(parking.radius),
        latitude,
        longitude,
        gsx_name: format_gsx_parking_name(parking.name, parking.number, parking.suffix),
    }
}

/// Names the stand of a parking as the stand selector of GSX knows it.
///
/// The original names this method `FormatNativeGsxParkingName`.
pub fn format_gsx_parking_name(name: i32, number: u32, suffix: i32) -> String {
    let prefix = match name {
        0 => "None".to_owned(),
        1 => "Parking".to_owned(),
        2 => "N Parking".to_owned(),
        3 => "NE Parking".to_owned(),
        4 => "E Parking".to_owned(),
        5 => "SE Parking".to_owned(),
        6 => "S Parking".to_owned(),
        7 => "SW Parking".to_owned(),
        8 => "W Parking".to_owned(),
        9 => "NW Parking".to_owned(),
        10 => "Gate".to_owned(),
        11 => "Dock".to_owned(),
        12..=37 => {
            let letter = char::from_u32((65 + name - 12) as u32).unwrap_or('?');
            format!("Gate {letter}")
        }
        _ => "None".to_owned(),
    };

    let suffix_text = match suffix {
        0 => String::new(),
        2 => "N".to_owned(),
        3 => "NE".to_owned(),
        4 => "E".to_owned(),
        5 => "SE".to_owned(),
        6 => "S".to_owned(),
        7 => "SW".to_owned(),
        8 => "W".to_owned(),
        9 => "NW".to_owned(),
        10 => "G".to_owned(),
        11 => "D".to_owned(),
        12..=37 => char::from_u32((65 + suffix - 12) as u32)
            .map(|letter| letter.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };

    format!("{prefix} {number}{suffix_text}").trim().to_owned()
}

/// The distance between two positions in meters.
///
/// The original names this method `NativeJetwayDistanceMeters`.
pub fn distance_meters(
    latitude_one: f64,
    longitude_one: f64,
    latitude_two: f64,
    longitude_two: f64,
) -> f64 {
    let latitude_radians_one = latitude_one * std::f64::consts::PI / 180.0;
    let latitude_radians_two = latitude_two * std::f64::consts::PI / 180.0;
    let delta_latitude = (latitude_two - latitude_one) * std::f64::consts::PI / 180.0;
    let delta_longitude = (longitude_two - longitude_one) * std::f64::consts::PI / 180.0;
    let haversine = (delta_latitude / 2.0).sin().powi(2)
        + latitude_radians_one.cos()
            * latitude_radians_two.cos()
            * (delta_longitude / 2.0).sin().powi(2);
    12_742_000.0
        * haversine
            .sqrt()
            .atan2((1.0_f64 - haversine).max(0.0).sqrt())
}

/// Names the state of a jetway.
///
/// The original names this method `NativeJetwayStatusName`.
pub fn status_name(status: i32) -> &'static str {
    match status {
        0 => "rest",
        1 => "approach_outside",
        2 => "approach_door",
        3 => "hood_connect",
        4 => "hood_disconnect",
        5 => "retract_outside",
        6 => "retract_home",
        7 => "fully_attached",
        _ => "unknown",
    }
}

/// Whether the jetway moves towards the aircraft.
pub fn is_attaching(status: i32) -> bool {
    (1..=3).contains(&status)
}

/// Whether the jetway moves away from the aircraft.
pub fn is_detaching(status: i32) -> bool {
    (4..=6).contains(&status)
}

/// Whether the jetway moves.
pub fn is_moving(status: i32) -> bool {
    is_attaching(status) || is_detaching(status)
}

/// Picks the jetway of a stand out of the jetways of the airport.
///
/// The original prefers the jetway that is attached and then the jetway that
/// moves. The sort of the original is stable, so the first jetway of the
/// answer wins when two jetways hold the same state.
pub fn pick_jetway(jetways: &[NativeJetway]) -> Option<&NativeJetway> {
    let mut best: Option<&NativeJetway> = None;
    for jetway in jetways {
        let better = match best {
            None => true,
            Some(current) => {
                let current_key = (current.status == 7, is_moving(current.status));
                let jetway_key = (jetway.status == 7, is_moving(jetway.status));
                jetway_key > current_key
            }
        };
        if better {
            best = Some(jetway);
        }
    }
    best
}

/// Builds the answer of the routes of the jetway.
///
/// The original names this method `BuildNativeJetwayPayload`. The answer
/// carries the state of the jetway of the stand of the aircraft, or the
/// reason why the connector has no jetway for it.
pub fn build_payload(
    current: Option<&JetwayContext>,
    toggled: Option<bool>,
    requested_direction: Option<&str>,
    reason: Option<&str>,
    connected: bool,
    on_ground: bool,
    ground_speed: f64,
) -> Value {
    let Some(current) = current else {
        let reason = reason.map(str::to_owned).unwrap_or_else(|| {
            if !connected {
                "simulator_not_connected".to_owned()
            } else if !on_ground {
                "aircraft_not_on_ground".to_owned()
            } else {
                "no_jetway_at_current_parking".to_owned()
            }
        });
        return json!({
            "success": true,
            "available": false,
            "canToggle": false,
            "inMotion": false,
            "state": "unavailable",
            "requestedDirection": requested_direction,
            "toggled": toggled,
            "reason": reason,
        });
    };

    let status = current.jetway.status;
    let in_motion = is_moving(status);
    let settled = !in_motion && (status == 0 || status == 7);
    json!({
        "success": true,
        "available": true,
        "canToggle": settled && ground_speed.abs() <= MAXIMUM_GROUND_SPEED,
        "inMotion": in_motion,
        "state": match status {
            0 => "detached",
            7 => "attached",
            _ => {
                if is_attaching(status) {
                    "attaching"
                } else if is_detaching(status) {
                    "detaching"
                } else {
                    "unknown"
                }
            }
        },
        "phase": status_name(status),
        "statusCode": status,
        "requestedDirection": requested_direction,
        "toggled": toggled,
        "reason": reason,
        "airportIcao": current.airport_icao,
        "parking": {
            "index": current.parking.facility_index,
            "name": current.parking.gsx_name,
            "distanceMeters": round_to_even(current.parking_distance_meters, 1),
        },
        "jetway": {
            "door": current.jetway.door,
            "exitDoorRelativePosition": {
                "x": current.jetway.exit_door_relative_x,
                "y": current.jetway.exit_door_relative_y,
                "z": current.jetway.exit_door_relative_z,
            },
            "objectId": current.jetway.jetway_object_id,
            "attachedObjectId": current.jetway.attached_object_id,
            "position": {
                "latitude": current.jetway.latitude,
                "longitude": current.jetway.longitude,
                "altitude": current.jetway.altitude,
            },
            "orientation": {
                "pitch": current.jetway.pitch,
                "bank": current.jetway.bank,
                "heading": current.jetway.heading,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{
        build_payload, distance_meters, format_gsx_parking_name, is_attaching, is_detaching,
        is_moving, parking_from_facility, pick_jetway, status_name, JetwayContext, NativeJetway,
        NativeParking,
    };
    use openefb_simconnect::jetway::{AirportFacility, TaxiParkingFacility};
    use serde_json::json;

    /// Builds a parking for the tests.
    fn parking() -> NativeParking {
        NativeParking {
            facility_index: 7,
            parking_type: 10,
            name: 12,
            suffix: 0,
            number: 42,
            heading: 90.0,
            radius_meters: 15.5,
            latitude: 51.5,
            longitude: -0.2,
            gsx_name: "Gate A 42".to_owned(),
        }
    }

    /// Builds a jetway for the tests.
    fn jetway(status: i32) -> NativeJetway {
        NativeJetway {
            airport_icao: "EGLL".to_owned(),
            parking_index: 7,
            latitude: 51.5,
            longitude: -0.2,
            altitude: 120.0,
            pitch: 0.0,
            bank: 0.0,
            heading: 270.0,
            status,
            door: 2,
            exit_door_relative_x: 0.5,
            exit_door_relative_y: 1.5,
            exit_door_relative_z: 2.5,
            jetway_object_id: 99,
            attached_object_id: 100,
        }
    }

    /// Builds the context of the jetway for the tests.
    fn context(status: i32) -> JetwayContext {
        JetwayContext {
            airport_icao: "EGLL".to_owned(),
            parking: parking(),
            parking_distance_meters: 12.34,
            jetway: jetway(status),
        }
    }

    #[test]
    fn names_the_stand_of_a_parking() {
        assert_eq!(format_gsx_parking_name(0, 0, 0), "None 0");
        assert_eq!(format_gsx_parking_name(1, 3, 0), "Parking 3");
        assert_eq!(format_gsx_parking_name(10, 12, 0), "Gate 12");
        assert_eq!(format_gsx_parking_name(12, 42, 0), "Gate A 42");
        assert_eq!(format_gsx_parking_name(37, 1, 0), "Gate Z 1");
        assert_eq!(format_gsx_parking_name(12, 42, 2), "Gate A 42N");
        assert_eq!(format_gsx_parking_name(12, 42, 12), "Gate A 42A");
        assert_eq!(format_gsx_parking_name(11, 7, 11), "Dock 7D");
    }

    #[test]
    fn places_a_parking_relative_to_its_airport() {
        let airport = AirportFacility {
            latitude: 51.5,
            longitude: -0.2,
            icao: "EGLL".to_owned(),
        };
        let facility = TaxiParkingFacility {
            parking_type: 10,
            name: 12,
            suffix: 0,
            number: 42,
            heading: 90.0,
            radius: 15.5,
            bias_x: 0.0,
            bias_z: 18.0,
        };

        let parking = parking_from_facility(7, &airport, &facility);
        assert_eq!(parking.facility_index, 7);
        assert_eq!(parking.gsx_name, "Gate A 42");
        // The offset of the parking lies north of the airport.
        assert!(parking.latitude > 51.5);
        assert!((parking.longitude - (-0.2)).abs() < 1e-9);
    }

    #[test]
    fn names_the_states_of_the_jetway() {
        assert_eq!(status_name(0), "rest");
        assert_eq!(status_name(7), "fully_attached");
        assert_eq!(status_name(9), "unknown");
        assert!(is_attaching(1));
        assert!(is_attaching(3));
        assert!(!is_attaching(4));
        assert!(is_detaching(4));
        assert!(is_detaching(6));
        assert!(!is_detaching(7));
        assert!(is_moving(2));
        assert!(!is_moving(0));
        assert!(!is_moving(7));
    }

    #[test]
    fn measures_the_distance_between_two_positions() {
        assert!(distance_meters(51.5, -0.2, 51.5, -0.2).abs() < 1e-6);
        // One degree of latitude is about one hundred and eleven kilometers.
        let distance = distance_meters(51.5, -0.2, 52.5, -0.2);
        assert!((distance - 111_195.0).abs() < 100.0);
    }

    #[test]
    fn prefers_the_attached_jetway_of_a_stand() {
        let jetways = vec![jetway(0), jetway(7), jetway(2)];
        let picked = pick_jetway(&jetways).expect("a jetway");
        assert_eq!(picked.status, 7);
    }

    #[test]
    fn keeps_the_first_jetway_of_two_equal_states() {
        let mut first = jetway(2);
        first.door = 1;
        let mut second = jetway(2);
        second.door = 2;
        let jetways = vec![first, second];
        let picked = pick_jetway(&jetways).expect("a jetway");
        assert_eq!(picked.door, 1);
    }

    #[test]
    fn answers_that_no_jetway_is_available() {
        let payload = build_payload(None, None, None, None, true, true, 0.0);
        assert_eq!(payload["success"], json!(true));
        assert_eq!(payload["available"], json!(false));
        assert_eq!(payload["canToggle"], json!(false));
        assert_eq!(payload["state"], json!("unavailable"));
        assert_eq!(payload["reason"], json!("no_jetway_at_current_parking"));
    }

    #[test]
    fn answers_that_the_simulator_is_not_connected() {
        let payload = build_payload(None, Some(false), Some("attach"), None, false, false, 0.0);
        assert_eq!(payload["reason"], json!("simulator_not_connected"));
        assert_eq!(payload["requestedDirection"], json!("attach"));
        assert_eq!(payload["toggled"], json!(false));
    }

    #[test]
    fn answers_that_the_aircraft_is_not_on_the_ground() {
        let payload = build_payload(None, None, None, None, true, false, 0.0);
        assert_eq!(payload["reason"], json!("aircraft_not_on_ground"));
    }

    #[test]
    fn answers_the_state_of_the_jetway_of_the_stand() {
        let payload = build_payload(Some(&context(7)), None, None, None, true, true, 0.0);
        assert_eq!(payload["available"], json!(true));
        assert_eq!(payload["canToggle"], json!(true));
        assert_eq!(payload["inMotion"], json!(false));
        assert_eq!(payload["state"], json!("attached"));
        assert_eq!(payload["phase"], json!("fully_attached"));
        assert_eq!(payload["statusCode"], json!(7));
        assert_eq!(payload["airportIcao"], json!("EGLL"));
        assert_eq!(payload["parking"]["index"], json!(7));
        assert_eq!(payload["parking"]["name"], json!("Gate A 42"));
        assert_eq!(payload["parking"]["distanceMeters"], json!(12.3));
        assert_eq!(payload["jetway"]["door"], json!(2));
        assert_eq!(payload["jetway"]["objectId"], json!(99));
        assert_eq!(payload["jetway"]["attachedObjectId"], json!(100));
        assert_eq!(payload["jetway"]["position"]["altitude"], json!(120.0));
        assert_eq!(payload["jetway"]["orientation"]["heading"], json!(270.0));
    }

    #[test]
    fn keeps_the_jetway_of_an_aircraft_that_moves() {
        let payload = build_payload(Some(&context(7)), None, None, None, true, true, 2.0);
        assert_eq!(payload["canToggle"], json!(false));
    }

    #[test]
    fn answers_that_the_jetway_moves() {
        let payload = build_payload(Some(&context(2)), None, None, None, true, true, 0.0);
        assert_eq!(payload["inMotion"], json!(true));
        assert_eq!(payload["canToggle"], json!(false));
        assert_eq!(payload["state"], json!("attaching"));
        assert_eq!(payload["phase"], json!("approach_door"));
    }
}
