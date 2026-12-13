//! The context of the aircraft that the fuel and payload routes work on.
//!
//! The original connector resolves the profile of the loaded aircraft from
//! the folder of its SimObjects and then reads the route of the fuel and
//! the payload adapters from that profile. The port resolves the folder
//! from the cache of the installed aircraft, because the connector of the
//! port does not read the manifest of the loaded aircraft yet.

use serde_json::Value;

use crate::aircraft_profiles::{
    normalise_fuel_route, normalise_payload_route, AircraftProfile, AircraftProfileCatalogue,
    GENERIC_FUEL_ROUTE, GENERIC_PAYLOAD_ROUTE,
};
use crate::installed_aircraft::InstalledAircraftSnapshot;

/// The label of the generic fuel adapter of the original.
pub const GENERIC_FUEL_LABEL: &str = "Generic MSFS Tanks";

/// The label of the generic payload adapter of the original.
pub const GENERIC_PAYLOAD_LABEL: &str = "Generic MSFS Payload Stations";

/// The way the original reports that no profile matched the aircraft.
pub const NO_MATCHING_PROFILE: &str = "no matching aircraft folder profile";

/// The identity of the loaded aircraft.
#[derive(Debug, Clone, Default)]
pub struct AircraftIdentity {
    /// The folder of the aircraft, as the SimObjects folder names it.
    pub folder: Option<String>,
}

/// The reason why the aircraft may not be reset.
///
/// The original refuses the reset when the simulator is not connected,
/// when the aircraft is not on the ground, when it moves or when one of
/// its engines runs.
pub fn aircraft_reset_block_reason(state: &crate::sim_state::SimState) -> Option<String> {
    if !state.connected {
        return Some("The simulator is not connected.".to_owned());
    }
    if !state.location.on_ground {
        return Some("The aircraft is not on the ground.".to_owned());
    }
    let ground_speed = state.location.ground_speed.abs();
    if !ground_speed.is_finite() || ground_speed > 0.5 {
        return Some(format!("The aircraft is moving ({ground_speed:.1} kt)."));
    }
    let engines = &state.location.engines_running;
    if engines.is_empty() {
        return Some("Engine state is not available yet.".to_owned());
    }
    if engines.iter().any(|running| *running) {
        return Some("One or more engines are running.".to_owned());
    }
    None
}

/// The routes of the loaded aircraft.
///
/// The original answers the fuel and the payload routes with the route
/// that it used, its label and the way it matched the profile.
#[derive(Debug, Clone)]
pub struct AircraftRoutes {
    /// The route of the fuel adapter.
    pub fuel_route: &'static str,
    /// The label of the fuel adapter.
    pub fuel_label: String,
    /// The way the profile was matched.
    pub fuel_matched_by: String,
    /// The rate at which GSX refuels the aircraft in kilograms per minute.
    pub gsx_refuel_rate_kg_per_minute: f64,
    /// The route of the payload adapter.
    pub payload_route: &'static str,
    /// The label of the payload adapter.
    pub payload_label: String,
    /// The way the profile was matched.
    pub payload_matched_by: String,
    /// The stations that hold the passengers.
    pub passenger_station_indices: Vec<i64>,
    /// The stations that hold the cargo.
    pub cargo_station_indices: Vec<i64>,
    /// Whether the profile of the aircraft was found.
    pub supported: bool,
}

impl Default for AircraftRoutes {
    fn default() -> Self {
        Self {
            fuel_route: GENERIC_FUEL_ROUTE,
            fuel_label: GENERIC_FUEL_LABEL.to_owned(),
            fuel_matched_by: "default".to_owned(),
            gsx_refuel_rate_kg_per_minute: 0.0,
            payload_route: GENERIC_PAYLOAD_ROUTE,
            payload_label: GENERIC_PAYLOAD_LABEL.to_owned(),
            payload_matched_by: "default".to_owned(),
            passenger_station_indices: Vec::new(),
            cargo_station_indices: Vec::new(),
            supported: false,
        }
    }
}

/// Resolves the identity of the loaded aircraft.
///
/// The original resolves the folder of the SimObjects from the manifest of
/// the loaded aircraft. The port uses the cache of the installed aircraft
/// and matches the title of the loaded aircraft against it.
pub fn resolve_identity(
    title: &str,
    published_folder: Option<&str>,
    installed: &InstalledAircraftSnapshot,
) -> AircraftIdentity {
    let folder = published_folder
        .map(str::to_owned)
        .or_else(|| match_installed_folder(title, installed));
    AircraftIdentity { folder }
}

/// Finds the folder of the installed aircraft that carries the title.
fn match_installed_folder(title: &str, installed: &InstalledAircraftSnapshot) -> Option<String> {
    if title.trim().is_empty() {
        return None;
    }
    for item in &installed.items {
        let carries_the_title = item
            .aircraft_titles
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(title.trim()))
            || item.title.eq_ignore_ascii_case(title.trim());
        if carries_the_title && !item.aircraft_folder.trim().is_empty() {
            return Some(item.aircraft_folder.clone());
        }
    }
    None
}

/// Resolves the routes of the loaded aircraft.
///
/// The original falls back to the generic adapters when the profile of the
/// aircraft does not name a route.
pub fn resolve_routes(
    catalogue: Option<&AircraftProfileCatalogue>,
    identity: &AircraftIdentity,
) -> AircraftRoutes {
    let profile = catalogue.and_then(|catalogue| catalogue.resolve(identity.folder.as_deref()));

    let mut routes = AircraftRoutes {
        supported: profile.is_some(),
        ..AircraftRoutes::default()
    };

    if let Some(profile) = profile {
        // The original names the profile of the aircraft as the label of
        // the fuel adapter and reports that it matched the folder.
        routes.fuel_route = fuel_route_of(profile);
        routes.fuel_label = profile.name.clone();
        routes.fuel_matched_by = "AircraftFolder".to_owned();
        routes.gsx_refuel_rate_kg_per_minute = profile.gsx_refuel_rate_kg_per_minute();

        // The payload adapter keeps the generic label and the default
        // matching when the profile has no payload settings.
        if profile.payload.is_some() {
            routes.payload_route = payload_route_of(profile);
            routes.payload_label = profile.name.clone();
            routes.payload_matched_by = "AircraftFolder".to_owned();
            routes.passenger_station_indices = profile.passenger_station_indices();
            routes.cargo_station_indices = profile.cargo_station_indices();
        }
    } else {
        routes.fuel_matched_by = NO_MATCHING_PROFILE.to_owned();
    }

    routes
}

/// The fuel route of a profile.
///
/// The original falls back to the generic tanks when the profile has no
/// fuel settings.
fn fuel_route_of(profile: &AircraftProfile) -> &'static str {
    profile
        .fuel
        .as_ref()
        .and_then(|fuel| fuel.get("route"))
        .and_then(Value::as_str)
        .and_then(|route| normalise_fuel_route(Some(route)))
        .unwrap_or(GENERIC_FUEL_ROUTE)
}

/// The payload route of a profile.
///
/// The original falls back to the generic stations when the profile has no
/// payload settings.
fn payload_route_of(profile: &AircraftProfile) -> &'static str {
    profile
        .payload
        .as_ref()
        .and_then(|payload| payload.get("route"))
        .and_then(Value::as_str)
        .and_then(|route| normalise_payload_route(Some(route)))
        .unwrap_or(GENERIC_PAYLOAD_ROUTE)
}

#[cfg(test)]
mod tests {
    use super::{
        resolve_identity, resolve_routes, AircraftIdentity, GENERIC_FUEL_LABEL,
        GENERIC_PAYLOAD_LABEL, NO_MATCHING_PROFILE,
    };
    use crate::aircraft_profiles::AircraftProfileCatalogue;
    use crate::installed_aircraft::{InstalledAircraftInfo, InstalledAircraftSnapshot};

    const DOCUMENT: &str = r#"{
      "schemaVersion": 2,
      "aircraft": [
        {
          "name": "PMDG 737",
          "fuel": { "route": "pmdg_737", "gsxRefuelRateKgPerMinute": 1200 },
          "payload": { "route": "pmdg_737_cdu_zfw", "passengerStationIndices": [ 1, 2 ] },
          "aircraftFolderContains": [ "pmdg", "737" ]
        }
      ]
    }"#;

    fn installed() -> InstalledAircraftSnapshot {
        let mut snapshot = InstalledAircraftSnapshot::default();
        snapshot.items.push(InstalledAircraftInfo {
            folder_name: "pmdg-737".to_owned(),
            aircraft_folder: "pmdg-737".to_owned(),
            aircraft_titles: vec!["PMDG 737-800".to_owned()],
            title: "PMDG 737".to_owned(),
            ..InstalledAircraftInfo::default()
        });
        snapshot
    }

    #[test]
    fn finds_the_folder_of_the_loaded_aircraft() {
        let identity = resolve_identity("PMDG 737-800", None, &installed());
        assert_eq!(identity.folder.as_deref(), Some("pmdg-737"));
    }

    #[test]
    fn resolves_the_routes_of_the_profile() {
        let catalogue = AircraftProfileCatalogue::parse(DOCUMENT).expect("the profiles");
        let identity = AircraftIdentity {
            folder: Some("pmdg-737".to_owned()),
        };
        let routes = resolve_routes(Some(&catalogue), &identity);
        assert!(routes.supported);
        assert_eq!(routes.fuel_route, "pmdg_737");
        assert_eq!(routes.fuel_label, "PMDG 737");
        assert_eq!(routes.fuel_matched_by, "AircraftFolder");
        assert_eq!(routes.gsx_refuel_rate_kg_per_minute, 1200.0);
        assert_eq!(routes.payload_route, "pmdg_737_cdu_zfw");
        assert_eq!(routes.payload_label, "PMDG 737");
        assert_eq!(routes.payload_matched_by, "AircraftFolder");
        assert_eq!(routes.passenger_station_indices, vec![1, 2]);
    }

    #[test]
    fn falls_back_to_the_generic_routes() {
        let catalogue = AircraftProfileCatalogue::parse(DOCUMENT).expect("the profiles");
        let identity = AircraftIdentity { folder: None };
        let routes = resolve_routes(Some(&catalogue), &identity);
        assert!(!routes.supported);
        assert_eq!(routes.fuel_route, "generic_msfs_tanks");
        assert_eq!(routes.fuel_label, GENERIC_FUEL_LABEL);
        assert_eq!(routes.fuel_matched_by, NO_MATCHING_PROFILE);
        assert_eq!(routes.payload_route, "generic_msfs_stations");
        assert_eq!(routes.payload_label, GENERIC_PAYLOAD_LABEL);
        assert_eq!(routes.payload_matched_by, "default");
    }

    #[test]
    fn keeps_the_generic_payload_route_when_the_profile_has_no_payload() {
        let document = r#"{
          "schemaVersion": 2,
          "aircraft": [
            {
              "name": "iniBuilds A220",
              "fuel": { "route": "inibuilds_a220_commbus", "gsxRefuelRateKgPerMinute": 1200 },
              "aircraftFolderContains": [ "a220" ]
            }
          ]
        }"#;
        let catalogue = AircraftProfileCatalogue::parse(document).expect("the profiles");
        let identity = AircraftIdentity {
            folder: Some("a220".to_owned()),
        };
        let routes = resolve_routes(Some(&catalogue), &identity);
        assert!(routes.supported);
        assert_eq!(routes.payload_route, "generic_msfs_stations");
        assert_eq!(routes.payload_label, GENERIC_PAYLOAD_LABEL);
        assert_eq!(routes.payload_matched_by, "default");
    }
}
