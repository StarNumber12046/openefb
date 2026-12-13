//! The doors and the ground equipment of the loaded aircraft.
//!
//! The original connector reads the door page of the frontend from the
//! aircraft profile of the loaded aircraft. It then filters the controls of
//! the profile, because not every control of the profile can be operated
//! with the adapter of the aircraft.
//!
//! The port keeps the same filtering rules, so that the door page of the
//! frontend offers exactly the doors that the original offers.

use crate::aircraft_profiles::{AircraftProfile, DoorControl};

/// The local variables of the doors of the PMDG 737.
///
/// The original compares the variable of the control with this list without
/// regard to nothing at all: the comparison is case sensitive.
pub const PMDG_737_DOOR_LVARS: [&str; 8] = [
    "L:FwdLeftCabinDoor",
    "L:AftLeftCabinDoor",
    "L:FwdLwrCargoDoor",
    "L:AftLwrCargoDoor",
    "L:MainCargoDoor",
    "L:FwdRightCabinDoor",
    "L:AftRightCabinDoor",
    "L:AirStairs",
];

/// The names of the doors of the TFDi MD-11.
///
/// The original compares the variable of the control with the prefix
/// `L:MD11_EXT_DOOR_` and one of these names, without regard to the case.
pub const TFDI_DOOR_NAMES: [&str; 12] = [
    "PAX_1L",
    "PAX_2L",
    "PAX_3L",
    "PAX_4L",
    "PAX_1R",
    "PAX_2R",
    "PAX_3R",
    "PAX_4R",
    "CARGO_1R",
    "CARGO_2R",
    "CARGO_BULK",
    "CARGO_MAIN",
];

/// Whether the variable is one of the doors of the PMDG 737.
///
/// The original compares the names with `StringComparison.Ordinal`.
pub fn is_supported_pmdg_737_door_lvar(name: &str) -> bool {
    PMDG_737_DOOR_LVARS.contains(&name)
}

/// Whether the variable is one of the doors of the TFDi MD-11.
///
/// The original compares the names with `StringComparison.OrdinalIgnoreCase`.
pub fn is_supported_tfdi_md11_door_lvar(name: &str) -> bool {
    TFDI_DOOR_NAMES
        .iter()
        .any(|known| name.eq_ignore_ascii_case(&format!("L:MD11_EXT_DOOR_{known}")))
}

/// Whether the control can be operated with the route of the aircraft.
///
/// The original checks one rule for every route. A control that fails its
/// rule never reaches the door page of the frontend.
pub fn control_is_operable(route: &str, control: &DoorControl) -> bool {
    match route {
        "pmdg_737_lvar" => {
            control.event.is_some() && is_supported_pmdg_737_door_lvar(&control.lvar)
        }
        "msfs2024_native" => match control.point_index {
            Some(point) => (0..20).contains(&point),
            None => false,
        },
        "fenix_graphql" => !control.data_ref.trim().is_empty(),
        "bbs_757_toggle" => (1..=8).contains(&control.door_id),
        "tfdi_md11_lvars" => is_supported_tfdi_md11_door_lvar(&control.lvar),
        _ => false,
    }
}

/// One door of the door page of the frontend.
///
/// The original keeps the route of the adapter, the section of GSX and the
/// control of the profile in one structure.
#[derive(Debug, Clone, PartialEq)]
pub struct ManualDoor {
    /// The route of the adapter that operates the door.
    pub route: String,
    /// The index of the section of GSX that the door belongs to.
    pub section_index: i64,
    /// The control of the profile of the aircraft.
    pub control: DoorControl,
}

impl ManualDoor {
    /// The identifier of the door on the door page of the frontend.
    ///
    /// The original names the door with the identifier of its control.
    pub fn id(&self) -> &str {
        &self.control.id
    }
}

/// The doors that the door page of the frontend offers.
///
/// The original reads the controls of the profile and keeps the ones that
/// the frontend shows and that the route of the aircraft can operate. The
/// first control of an identifier wins, because the page uses the
/// identifier as its key.
pub fn resolve_manual_page_doors(profile: &AircraftProfile) -> Vec<ManualDoor> {
    let route = profile.door_route();
    let mut doors: Vec<ManualDoor> = Vec::new();

    for (index, control) in profile.door_controls().into_iter().enumerate() {
        if !control.show_on_doors_page || control.id.trim().is_empty() {
            continue;
        }
        if doors.iter().any(|known| known.control.id == control.id) {
            continue;
        }
        if !control_is_operable(route, &control) {
            continue;
        }
        doors.push(ManualDoor {
            route: route.to_owned(),
            section_index: 100 + index as i64,
            control,
        });
    }

    // The original adds the stairway of the iFly 737 MAX to the door page
    // of the native doors, because the aircraft has no interactive point
    // for it.
    if route == "msfs2024_native" && profile.payload_route() == "ifly_737max_zfw" {
        doors.push(ManualDoor {
            route: "ifly_737max_airstair".to_owned(),
            section_index: 1000,
            control: DoorControl {
                id: "airstairs".to_owned(),
                show_on_doors_page: true,
                gsx_by_point: false,
                gsx_section: None,
                point_index: None,
                event: None,
                data_ref: String::new(),
                lvar: "L:VC_Airstair_Display_VAL".to_owned(),
                door_id: 0,
                door_names: vec!["AIRSTAIRS".to_owned()],
            },
        });
    }

    doors
}

#[cfg(test)]
mod tests {
    use super::{
        control_is_operable, is_supported_pmdg_737_door_lvar, is_supported_tfdi_md11_door_lvar,
        resolve_manual_page_doors,
    };
    use crate::aircraft_profiles::AircraftProfileCatalogue;

    const DOCUMENT: &str = r#"{
      "schemaVersion": 2,
      "aircraft": [
        {
          "name": "PMDG 737",
          "fuel": { "route": "pmdg_737", "gsxRefuelRateKgPerMinute": 1200 },
          "doors": {
            "route": "pmdg_737_lvar",
            "doorControls": [
              {
                "gsxSection": "exit1",
                "lvar": "L:FwdLeftCabinDoor",
                "event": 83637,
                "id": "exit1",
                "showOnDoorsPage": true,
                "gsxByPoint": false,
                "doorNames": [ "FWD LEFT" ]
              },
              {
                "gsxSection": null,
                "lvar": "L:UnknownDoor",
                "event": 1,
                "id": "unknown",
                "showOnDoorsPage": true,
                "gsxByPoint": false
              },
              {
                "lvar": "L:AftLeftCabinDoor",
                "event": 83639,
                "id": "hidden",
                "showOnDoorsPage": false
              }
            ]
          },
          "aircraftFolderContains": [ "pmdg" ]
        },
        {
          "name": "TFDi MD-11",
          "fuel": { "route": "tfdi_md11", "gsxRefuelRateKgPerMinute": 2500 },
          "doors": {
            "route": "tfdi_md11_lvars",
            "doorControls": [
              {
                "lvar": "L:MD11_EXT_DOOR_PAX_1L",
                "id": "tfdi_pax_1l",
                "showOnDoorsPage": true,
                "doorNames": [ "1L" ]
              },
              {
                "lvar": "L:MD11_EXT_DOOR_NOPE",
                "id": "tfdi_nope",
                "showOnDoorsPage": true
              }
            ]
          },
          "aircraftFolderContains": [ "md11" ]
        },
        {
          "name": "iFly 737 MAX 8",
          "fuel": { "route": "ifly_737max", "gsxRefuelRateKgPerMinute": 1200 },
          "payload": { "route": "ifly_737max_zfw" },
          "doors": {
            "route": "msfs2024_native",
            "doorControls": [
              {
                "pointIndex": 0,
                "id": "point_0",
                "showOnDoorsPage": true,
                "doorNames": [ "LEFT FWD ENTRY" ]
              }
            ]
          },
          "aircraftFolderContains": [ "ifly" ]
        }
      ]
    }"#;

    fn profile(folder: &str) -> crate::aircraft_profiles::AircraftProfile {
        let catalogue = AircraftProfileCatalogue::parse(DOCUMENT).expect("the profiles");
        catalogue
            .resolve(Some(folder))
            .expect("the profile of the folder")
            .clone()
    }

    #[test]
    fn keeps_the_doors_that_the_route_can_operate() {
        let doors = resolve_manual_page_doors(&profile("pmdg-737"));
        assert_eq!(doors.len(), 1);
        assert_eq!(doors[0].id(), "exit1");
        assert_eq!(doors[0].route, "pmdg_737_lvar");
        assert_eq!(doors[0].control.name(), "FWD LEFT");
        assert_eq!(doors[0].control.event, Some(83637));
    }

    #[test]
    fn keeps_the_tfdi_doors_with_a_known_variable() {
        let doors = resolve_manual_page_doors(&profile("md11"));
        assert_eq!(doors.len(), 1);
        assert_eq!(doors[0].id(), "tfdi_pax_1l");
    }

    #[test]
    fn adds_the_stairway_of_the_ifly_aircraft() {
        let doors = resolve_manual_page_doors(&profile("ifly"));
        assert_eq!(doors.len(), 2);
        assert_eq!(doors[0].id(), "point_0");
        assert_eq!(doors[1].id(), "airstairs");
        assert_eq!(doors[1].route, "ifly_737max_airstair");
        assert_eq!(doors[1].control.lvar, "L:VC_Airstair_Display_VAL");
    }

    #[test]
    fn checks_the_variables_of_the_door_routes() {
        assert!(is_supported_pmdg_737_door_lvar("L:AirStairs"));
        assert!(!is_supported_pmdg_737_door_lvar("l:airstairs"));
        assert!(is_supported_tfdi_md11_door_lvar(
            "L:MD11_EXT_DOOR_CARGO_MAIN"
        ));
        assert!(!is_supported_tfdi_md11_door_lvar("L:MD11_EXT_DOOR_CARGO"));
    }

    #[test]
    fn refuses_a_control_that_the_route_cannot_operate() {
        let profile = profile("pmdg-737");
        let control = &profile.door_controls()[0];
        assert!(control_is_operable("pmdg_737_lvar", control));
        assert!(!control_is_operable("fenix_graphql", control));
    }
}
