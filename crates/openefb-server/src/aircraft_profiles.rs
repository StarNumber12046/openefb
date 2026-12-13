//! The aircraft profiles of the connector.
//!
//! The original connector reads `AircraftProfiles.json` from the directory of
//! its assembly. The document describes the aircraft that eBrief supports and
//! the route that the fuel, payload, door and ground equipment adapters use
//! for them.
//!
//! The port keeps the same document, the same validation and the same
//! matching rules, so that the same aircraft resolves to the same route.

use std::path::Path;

use serde_json::Value;

/// The route of the generic Microsoft Flight Simulator fuel tanks.
pub const GENERIC_FUEL_ROUTE: &str = "generic_msfs_tanks";

/// The route of the generic Microsoft Flight Simulator payload stations.
pub const GENERIC_PAYLOAD_ROUTE: &str = "generic_msfs_stations";

/// The name of the file that holds the profiles.
pub const PROFILES_FILE_NAME: &str = "AircraftProfiles.json";

/// One door of the door page of the frontend.
///
/// The original reads the doors of a profile into a `GsxDoorControl` and
/// uses the fields of that structure to operate the door.
#[derive(Debug, Clone, PartialEq)]
pub struct DoorControl {
    /// The identifier of the door on the door page.
    pub id: String,
    /// Whether the frontend shows the door on its door page.
    pub show_on_doors_page: bool,
    /// Whether GSX addresses the door by its interactive point.
    pub gsx_by_point: bool,
    /// The section of GSX that the door belongs to.
    pub gsx_section: Option<String>,
    /// The interactive point of the door.
    pub point_index: Option<i64>,
    /// The event that the PMDG aircraft uses for the door.
    pub event: Option<u32>,
    /// The data reference of the Fenix aircraft.
    pub data_ref: String,
    /// The local variable of the door.
    pub lvar: String,
    /// The number of the door of the BlueBird 757.
    pub door_id: i64,
    /// The names of the door.
    pub door_names: Vec<String>,
}

impl DoorControl {
    /// The name that the frontend shows for the door.
    ///
    /// The original uses the first name of the control and falls back to an
    /// empty string.
    pub fn name(&self) -> &str {
        self.door_names
            .first()
            .map(String::as_str)
            .unwrap_or_default()
    }
}

/// The monitor of the ground power unit of an aircraft.
///
/// The original reads the monitor from the `stateMonitors.gpu` object of the
/// ground equipment settings of the profile.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundEquipmentMonitor {
    /// The local variable that holds the state of the unit.
    pub lvar: String,
    /// The second local variable that holds the state of the unit.
    pub second_lvar: Option<String>,
    /// The value that means that the unit is connected.
    pub connected_value: f64,
    /// The value that means that the unit is disconnected.
    pub disconnected_value: f64,
}

impl GroundEquipmentMonitor {
    /// The value that the monitor uses for the requested state.
    pub fn value_for(&self, connected: bool) -> f64 {
        if connected {
            self.connected_value
        } else {
            self.disconnected_value
        }
    }
}

/// One profile of the document.
#[derive(Debug, Clone)]
pub struct AircraftProfile {
    /// The name of the aircraft.
    pub name: String,
    /// The layout that the frontend uses for the aircraft.
    pub ui_layout: String,
    /// The fuel settings of the aircraft.
    pub fuel: Option<Value>,
    /// The payload settings of the aircraft.
    pub payload: Option<Value>,
    /// The door settings of the aircraft.
    pub doors: Option<Value>,
    /// The ground equipment settings of the aircraft.
    pub ground_equipment: Option<Value>,
    /// The tokens that the folder of the aircraft must contain.
    pub aircraft_folder_contains: Vec<String>,
    /// The tokens of which one must be in the folder of the aircraft.
    pub aircraft_folder_contains_any: Vec<String>,
    /// The exact folder of the aircraft.
    pub aircraft_folder_equals: Option<String>,
    /// Whether the frontend shows the door page for the aircraft.
    pub show_doors_tab: bool,
}

impl AircraftProfile {
    /// The fuel route of the profile.
    ///
    /// The original normalises the name of the route and falls back to the
    /// generic tanks when the profile has no fuel settings.
    pub fn fuel_route(&self) -> &'static str {
        let route = self
            .fuel
            .as_ref()
            .and_then(|fuel| fuel.get("route"))
            .and_then(Value::as_str);
        normalise_fuel_route(route).unwrap_or(GENERIC_FUEL_ROUTE)
    }

    /// The payload route of the profile.
    ///
    /// The original falls back to the generic stations when the profile has
    /// no payload settings.
    pub fn payload_route(&self) -> &'static str {
        let route = self
            .payload
            .as_ref()
            .and_then(|payload| payload.get("route"))
            .and_then(Value::as_str);
        normalise_payload_route(route).unwrap_or(GENERIC_PAYLOAD_ROUTE)
    }

    /// The rate at which GSX refuels the aircraft in kilograms per minute.
    pub fn gsx_refuel_rate_kg_per_minute(&self) -> f64 {
        self.fuel
            .as_ref()
            .and_then(|fuel| fuel.get("gsxRefuelRateKgPerMinute"))
            .and_then(read_number)
            .unwrap_or(0.0)
    }

    /// The indices of the passenger stations of the aircraft.
    pub fn passenger_station_indices(&self) -> Vec<i64> {
        self.station_indices("passengerStationIndices")
    }

    /// The indices of the cargo stations of the aircraft.
    pub fn cargo_station_indices(&self) -> Vec<i64> {
        self.station_indices("cargoStationIndices")
    }

    /// Reads the list of station indices of the payload settings.
    fn station_indices(&self, name: &str) -> Vec<i64> {
        self.payload
            .as_ref()
            .and_then(|payload| payload.get(name))
            .and_then(Value::as_array)
            .map(|indices| {
                indices
                    .iter()
                    .filter_map(|index| index.as_i64())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    }

    /// The route of the door adapter of the profile.
    ///
    /// The original returns the route of the door settings without
    /// normalising it and reports an empty string when the profile has no
    /// door settings.
    pub fn door_route(&self) -> &str {
        self.doors
            .as_ref()
            .and_then(|doors| doors.get("route"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The doors of the profile.
    ///
    /// The original reads the `doorControls` array of the door settings.
    /// Every control keeps the fields that the route of the aircraft uses.
    pub fn door_controls(&self) -> Vec<DoorControl> {
        let Some(doors) = self.doors.as_ref() else {
            return Vec::new();
        };
        let Some(controls) = doors.get("doorControls").and_then(Value::as_array) else {
            return Vec::new();
        };
        controls.iter().map(parse_door_control).collect()
    }

    /// The route of the ground equipment adapter of the profile.
    ///
    /// The original trims the route and writes it in lower case.
    pub fn ground_equipment_route(&self) -> String {
        self.ground_equipment
            .as_ref()
            .and_then(|equipment| equipment.get("route"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_lowercase()
    }

    /// The monitor of the ground power unit of the profile.
    ///
    /// The original refuses a monitor whose variable is not a local
    /// variable, whose values are not finite or whose connected and
    /// disconnected values are the same.
    pub fn ground_equipment_gpu_monitor(&self) -> Option<GroundEquipmentMonitor> {
        let gpu = self
            .ground_equipment
            .as_ref()?
            .get("stateMonitors")?
            .get("gpu")?
            .as_object()?;
        let connected_value = read_number(gpu.get("connectedValue")?)?;
        let disconnected_value = read_number(gpu.get("disconnectedValue")?)?;
        let lvar = gpu
            .get("lvar")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if !is_local_variable(&lvar)
            || !connected_value.is_finite()
            || !disconnected_value.is_finite()
            || connected_value == disconnected_value
        {
            return None;
        }
        Some(GroundEquipmentMonitor {
            lvar,
            second_lvar: gpu
                .get("secondLvar")
                .and_then(Value::as_str)
                .map(str::to_owned),
            connected_value,
            disconnected_value,
        })
    }
}

/// Reads one door control of the document.
///
/// The original deserializes the control into a `GsxDoorControl`, so a
/// value that is not an object is refused and the fields that are missing
/// keep their default.
fn parse_door_control(entry: &Value) -> DoorControl {
    DoorControl {
        id: entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        show_on_doors_page: entry
            .get("showOnDoorsPage")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        gsx_by_point: entry
            .get("gsxByPoint")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        gsx_section: entry
            .get("gsxSection")
            .and_then(Value::as_str)
            .map(str::to_owned),
        point_index: entry.get("pointIndex").and_then(Value::as_i64),
        event: entry
            .get("event")
            .and_then(Value::as_u64)
            .map(|event| event as u32),
        data_ref: entry
            .get("dataRef")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        lvar: entry
            .get("lvar")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        door_id: entry.get("doorId").and_then(Value::as_i64).unwrap_or(0),
        door_names: entry
            .get("doorNames")
            .and_then(Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .map(|name| match name {
                        Value::String(text) => text.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// The catalogue of the aircraft profiles.
#[derive(Debug, Clone, Default)]
pub struct AircraftProfileCatalogue {
    profiles: Vec<AircraftProfile>,
}

impl AircraftProfileCatalogue {
    /// Builds an empty catalogue.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Builds a catalogue of the given profiles.
    pub fn new(profiles: Vec<AircraftProfile>) -> Self {
        Self { profiles }
    }

    /// Reads and validates the document of the profiles.
    ///
    /// The original refuses a document that is empty, that does not use the
    /// schema version two or that holds a profile without a name and
    /// without a folder matcher.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("the aircraft profiles could not be read: {error}"))?;
        Self::parse(&text)
    }

    /// Reads and validates a document of the profiles.
    pub fn parse(text: &str) -> Result<Self, String> {
        let document: Value = serde_json::from_str(text)
            .map_err(|error| format!("the aircraft profiles are not valid JSON: {error}"))?;

        let schema_version = document.get("schemaVersion").and_then(Value::as_i64);
        if schema_version != Some(2) {
            return Err(
                "AircraftProfiles.json requires schemaVersion 2 and an aircraft array.".to_owned(),
            );
        }
        let entries = document
            .get("aircraft")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                "AircraftProfiles.json requires schemaVersion 2 and an aircraft array.".to_owned()
            })?;
        if entries.is_empty() {
            return Err(
                "AircraftProfiles.json requires schemaVersion 2 and an aircraft array.".to_owned(),
            );
        }

        let mut profiles = Vec::with_capacity(entries.len());
        for entry in entries {
            profiles.push(parse_profile(entry)?);
        }
        Ok(Self { profiles })
    }

    /// The profiles of the catalogue.
    pub fn profiles(&self) -> &[AircraftProfile] {
        &self.profiles
    }

    /// The number of profiles of the catalogue.
    pub fn len(&self) -> usize {
        self.profiles.len()
    }

    /// Whether the catalogue holds no profile.
    pub fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    /// Finds the profile of an aircraft folder.
    ///
    /// The original matches the folder of the aircraft against every
    /// profile and takes the first one that matches. A profile matches when
    /// the folder contains all of its tokens, when the folder contains one
    /// of its alternatives or when the folder is the exact folder of the
    /// profile. Every comparison ignores the case.
    pub fn resolve(&self, aircraft_folder: Option<&str>) -> Option<&AircraftProfile> {
        let folder = aircraft_folder?.trim();
        if folder.is_empty() {
            return None;
        }
        self.profiles.iter().find(|profile| {
            let contains = !profile.aircraft_folder_contains.is_empty()
                && profile
                    .aircraft_folder_contains
                    .iter()
                    .all(|token| contains_ignore_case(folder, token.trim()));
            let contains_any = profile
                .aircraft_folder_contains_any
                .iter()
                .any(|token| contains_ignore_case(folder, token.trim()));
            let equals = profile
                .aircraft_folder_equals
                .as_deref()
                .is_some_and(|value| folder.eq_ignore_ascii_case(value.trim()));
            contains || contains_any || equals
        })
    }
}

/// Whether the folder contains the token, without regard to the case.
///
/// The original compares with `StringComparison.OrdinalIgnoreCase`.
fn contains_ignore_case(folder: &str, token: &str) -> bool {
    if token.is_empty() {
        return true;
    }
    folder.to_lowercase().contains(&token.to_lowercase())
}

/// Reads and validates one profile of the document.
fn parse_profile(entry: &Value) -> Result<AircraftProfile, String> {
    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if name.trim().is_empty() {
        return Err(
            "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                .to_owned(),
        );
    }

    let aircraft_folder_contains =
        string_list(entry, "aircraftFolderContains").ok_or_else(|| {
            "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                .to_owned()
        })?;
    let aircraft_folder_contains_any =
        string_list(entry, "aircraftFolderContainsAny").ok_or_else(|| {
            "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                .to_owned()
        })?;
    if aircraft_folder_contains
        .iter()
        .any(|token| token.trim().is_empty())
        || aircraft_folder_contains_any
            .iter()
            .any(|token| token.trim().is_empty())
    {
        return Err(
            "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                .to_owned(),
        );
    }

    let aircraft_folder_equals = match entry.get("aircraftFolderEquals") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(value)) => {
            if value.trim().is_empty() {
                return Err("Every aircraft profile requires a name and a non-empty aircraft folder matcher.".to_owned());
            }
            Some(value.clone())
        }
        Some(_) => {
            return Err(
                "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                    .to_owned(),
            )
        }
    };

    if aircraft_folder_contains.is_empty()
        && aircraft_folder_contains_any.is_empty()
        && aircraft_folder_equals.is_none()
    {
        return Err(
            "Every aircraft profile requires a name and a non-empty aircraft folder matcher."
                .to_owned(),
        );
    }

    let fuel = object(entry, "fuel");
    let payload = object(entry, "payload");
    let doors = object(entry, "doors");
    let ground_equipment = object(entry, "groundEquipment");

    if let Some(fuel) = fuel.as_ref() {
        let route = fuel.get("route").and_then(Value::as_str);
        if normalise_fuel_route(route).is_none() {
            return Err(format!("Unknown fuel route in aircraft profile '{name}'."));
        }
        if normalise_fuel_route(route) != Some("inibuilds_setfuel") {
            let rate = fuel
                .get("gsxRefuelRateKgPerMinute")
                .and_then(read_number)
                .unwrap_or(f64::NAN);
            if !rate.is_finite() || rate <= 0.0 {
                return Err(format!(
                    "Aircraft profile '{name}' requires a positive fuel.gsxRefuelRateKgPerMinute."
                ));
            }
        }
    }

    if let Some(payload) = payload.as_ref() {
        let route = payload.get("route").and_then(Value::as_str);
        if normalise_payload_route(route).is_none() {
            return Err(format!(
                "Unknown payload route in aircraft profile '{name}'."
            ));
        }
    }

    if let Some(doors) = doors.as_ref() {
        let route = doors
            .get("route")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(
            route,
            "bbs_757_toggle"
                | "tfdi_md11_lvars"
                | "fenix_graphql"
                | "msfs2024_native"
                | "pmdg_737_lvar"
        ) {
            return Err(format!("Unknown door route in aircraft profile '{name}'."));
        }
    }

    if let Some(ground_equipment) = ground_equipment.as_ref() {
        let route = ground_equipment
            .get("route")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(
            route,
            "fenix_graphql" | "lvars" | "pmdg_737_cdu" | "ifly_737max_efb"
        ) {
            return Err(format!(
                "Unknown ground equipment route in aircraft profile '{name}'."
            ));
        }
        validate_gpu_monitor(ground_equipment, &name)?;
    }

    Ok(AircraftProfile {
        name,
        ui_layout: entry
            .get("uiLayout")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        fuel,
        payload,
        doors,
        ground_equipment,
        aircraft_folder_contains,
        aircraft_folder_contains_any,
        aircraft_folder_equals,
        show_doors_tab: entry
            .get("showDoorsTab")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Validates the monitor of the ground power unit.
///
/// The original accepts a monitor whose variable matches the shape of a
/// local variable, whose second variable differs from the first one and
/// whose connected and disconnected values differ.
fn validate_gpu_monitor(ground_equipment: &Value, name: &str) -> Result<(), String> {
    let Some(monitors) = ground_equipment.get("stateMonitors") else {
        return Ok(());
    };
    let Some(monitors) = monitors.as_object() else {
        return Err(format!(
            "groundEquipment.stateMonitors must be an object in aircraft profile '{name}'."
        ));
    };
    let Some(gpu) = monitors.get("gpu") else {
        return Ok(());
    };
    let Some(gpu) = gpu.as_object() else {
        return Err(format!(
            "Invalid GPU state monitor in aircraft profile '{name}'."
        ));
    };

    let variable = gpu.get("lvar").and_then(Value::as_str).unwrap_or_default();
    let mut valid = is_local_variable(variable);
    if valid {
        if let Some(second) = gpu.get("secondLvar") {
            let second_text = second.as_str().unwrap_or_default();
            valid = is_local_variable(second_text) && !second_text.eq_ignore_ascii_case(variable);
        }
    }
    if !valid {
        return Err(format!(
            "Invalid GPU state monitor in aircraft profile '{name}'."
        ));
    }

    let connected = gpu.get("connectedValue").and_then(read_number);
    let disconnected = gpu.get("disconnectedValue").and_then(read_number);
    match (connected, disconnected) {
        (Some(connected), Some(disconnected))
            if connected.is_finite() && disconnected.is_finite() && connected != disconnected => {}
        _ => {
            return Err(format!(
                "Invalid GPU state monitor in aircraft profile '{name}'."
            ));
        }
    }

    Ok(())
}

/// Whether the text is the name of a local variable.
///
/// The original accepts `L:` followed by letters, digits and a few
/// separators.
fn is_local_variable(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("L:") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_:.\\-".contains(character))
}

/// Reads a list of strings of the document.
///
/// The original refuses a profile whose list is `null` or that holds a
/// blank entry.
fn string_list(entry: &Value, name: &str) -> Option<Vec<String>> {
    match entry.get(name) {
        None => Some(Vec::new()),
        Some(Value::Array(values)) => Some(
            values
                .iter()
                .map(|value| match value {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                })
                .collect(),
        ),
        Some(_) => None,
    }
}

/// Reads an object of the document.
///
/// The original deserializes the settings into a `JObject`, so a value that
/// is not an object is refused.
fn object(entry: &Value, name: &str) -> Option<Value> {
    match entry.get(name) {
        None | Some(Value::Null) => None,
        Some(value @ Value::Object(_)) => Some(value.clone()),
        Some(_) => None,
    }
}

/// Reads a number of the document.
///
/// The original reads the numbers with the invariant culture and refuses a
/// value that is not a number.
fn read_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Normalises the name of a fuel route.
///
/// The original accepts several spellings of every route and returns an
/// empty string for an unknown one.
pub fn normalise_fuel_route(route: Option<&str>) -> Option<&'static str> {
    let route = route
        .unwrap_or_default()
        .trim()
        .to_lowercase()
        .replace('-', "_");
    Some(match route.as_str() {
        "bbs_757_setfuel" => "bbs_757_setfuel",
        "ifly_set_fuel" | "ifly_737_max" | "ifly_737max" => "ifly_737max",
        "fenix_graphql" | "fenix" | "fnx" => "fenix_graphql",
        "ini" | "inibuilds" | "inibuilds_set_fuel" | "inibuilds_setfuel" => "inibuilds_setfuel",
        "a380_commbus" | "inibuilds_a380_commbus" | "inibuilds_a380" | "ini_a380" => {
            "inibuilds_a380_commbus"
        }
        "a220_commbus" | "inibuilds_a220_commbus" | "inibuilds_a220" | "ini_a220" => {
            "inibuilds_a220_commbus"
        }
        "fslabs_set_fuel" | "fsl" | "fslabs_setfuel" | "fsl_a3" | "fslabs" => "fslabs_setfuel",
        "pmdg_777" | "pmdg777" | "pmdg_aircraft_77" => "pmdg_777",
        "pmdg_737" | "pmdg737" | "pmdg_aircraft_73" | "pmdg" => "pmdg_737",
        "md_11" | "tfdi_md11" | "md11" | "tfdi" | "tfdi_md_11" => "tfdi_md11",
        "flybywire_a32nx" | "fbw" | "flybywire" | "fbw_a32nx" => "flybywire_a32nx",
        "flybywire_a380x" | "fbw_a380x" | "flybywire_a380" | "fbw_a380" => "flybywire_a380x",
        "generic_msfs" | "generic_msfs_tanks" | "generic" | "simconnect" => GENERIC_FUEL_ROUTE,
        _ => return None,
    })
}

/// Normalises the name of a payload route.
///
/// The original accepts several spellings of every route and returns an
/// empty string for an unknown one.
pub fn normalise_payload_route(route: Option<&str>) -> Option<&'static str> {
    let route = route
        .unwrap_or_default()
        .trim()
        .to_lowercase()
        .replace('-', "_");
    Some(match route.as_str() {
        "pmdg_737_cdu_zfw" => "pmdg_737_cdu_zfw",
        "inibuilds_a350_setzfw" => "inibuilds_a350_setzfw",
        "inibuilds_a380_setzfw" | "inibuilds_a380_stations" => "inibuilds_a380_stations",
        "ifly_737_max_zfw" | "ifly_set_zfw" | "ifly_737max_zfw" => "ifly_737max_zfw",
        "bbs_757_lvars" => "bbs_757_lvars",
        "tfdi_md11_zfw" => "tfdi_md11_zfw",
        "fenix_graphql" | "fenix" | "fnx" => "fenix_graphql",
        "generic_msfs_stations" | "generic_msfs" | "generic" | "simconnect" => {
            GENERIC_PAYLOAD_ROUTE
        }
        _ => return None,
    })
}

/// Finds the document of the profiles.
///
/// The original reads the document from the directory of its assembly. The
/// port looks at the directory of the frontend first, because that is the
/// directory of the installed application.
pub fn profiles_path(frontend_root: Option<&Path>) -> Option<std::path::PathBuf> {
    if let Some(root) = frontend_root {
        let candidate = root.parent().map(|parent| parent.join(PROFILES_FILE_NAME));
        if let Some(candidate) = candidate {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let candidate = root.join(PROFILES_FILE_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    if let Ok(executable) = std::env::current_exe() {
        if let Some(directory) = executable.parent() {
            let candidate = directory.join(PROFILES_FILE_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        let candidate = std::path::PathBuf::from(program_files)
            .join("efbX")
            .join(PROFILES_FILE_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{
        normalise_fuel_route, normalise_payload_route, AircraftProfileCatalogue,
        GENERIC_FUEL_ROUTE, GENERIC_PAYLOAD_ROUTE,
    };

    const DOCUMENT: &str = r#"{
      "schemaVersion": 2,
      "aircraft": [
        {
          "name": "PMDG 737",
          "uiLayout": "pmdg737",
          "fuel": { "route": "pmdg_737", "gsxRefuelRateKgPerMinute": 1200 },
          "payload": { "route": "pmdg_737_cdu_zfw" },
          "doors": { "route": "pmdg_737_lvar" },
          "groundEquipment": { "route": "pmdg_737_cdu" },
          "aircraftFolderContains": [ "pmdg", "737" ],
          "showDoorsTab": true
        },
        {
          "name": "TFDi MD-11",
          "uiLayout": "tfdiMd11",
          "fuel": { "route": "tfdi_md11", "gsxRefuelRateKgPerMinute": 2500 },
          "payload": { "route": "tfdi_md11_zfw" },
          "doors": { "route": "tfdi_md11_lvars" },
          "groundEquipment": { "route": "lvars" },
          "aircraftFolderContains": [],
          "aircraftFolderEquals": "tfdi_design_md-11"
        }
      ]
    }"#;

    #[test]
    fn reads_the_profiles_of_the_document() {
        let catalogue = AircraftProfileCatalogue::parse(DOCUMENT).expect("the profiles");
        assert_eq!(catalogue.len(), 2);
        assert_eq!(catalogue.profiles()[0].name, "PMDG 737");
        assert_eq!(catalogue.profiles()[0].fuel_route(), "pmdg_737");
        assert_eq!(catalogue.profiles()[0].payload_route(), "pmdg_737_cdu_zfw");
        assert_eq!(
            catalogue.profiles()[0].gsx_refuel_rate_kg_per_minute(),
            1200.0
        );
        assert!(catalogue.profiles()[0].show_doors_tab);
        assert!(!catalogue.profiles()[1].show_doors_tab);
    }

    #[test]
    fn matches_the_folder_of_the_aircraft() {
        let catalogue = AircraftProfileCatalogue::parse(DOCUMENT).expect("the profiles");
        let profile = catalogue
            .resolve(Some("pmdg 737-800"))
            .expect("the profile of the folder");
        assert_eq!(profile.name, "PMDG 737");

        let profile = catalogue
            .resolve(Some("TFDI_DESIGN_MD-11"))
            .expect("the profile of the folder");
        assert_eq!(profile.name, "TFDi MD-11");

        assert!(catalogue.resolve(Some("")).is_none());
        assert!(catalogue.resolve(None).is_none());
        assert!(catalogue.resolve(Some("unknown aircraft")).is_none());
    }

    #[test]
    fn refuses_a_document_without_the_schema_version() {
        let error = AircraftProfileCatalogue::parse(r#"{ "schemaVersion": 1, "aircraft": [] }"#)
            .expect_err("the error of the document");
        assert!(error.contains("schemaVersion 2"));
    }

    #[test]
    fn refuses_a_profile_without_a_folder_matcher() {
        let document = r#"{
          "schemaVersion": 2,
          "aircraft": [ { "name": "Nothing" } ]
        }"#;
        let error =
            AircraftProfileCatalogue::parse(document).expect_err("the error of the profile");
        assert!(error.contains("non-empty aircraft folder matcher"));
    }

    #[test]
    fn refuses_a_profile_with_an_unknown_fuel_route() {
        let document = r#"{
          "schemaVersion": 2,
          "aircraft": [ {
            "name": "Nothing",
            "aircraftFolderContains": [ "nothing" ],
            "fuel": { "route": "nowhere", "gsxRefuelRateKgPerMinute": 1 }
          } ]
        }"#;
        let error =
            AircraftProfileCatalogue::parse(document).expect_err("the error of the profile");
        assert!(error.contains("Unknown fuel route"));
    }

    #[test]
    fn refuses_a_profile_without_a_refuel_rate() {
        let document = r#"{
          "schemaVersion": 2,
          "aircraft": [ {
            "name": "Nothing",
            "aircraftFolderContains": [ "nothing" ],
            "fuel": { "route": "pmdg_737" }
          } ]
        }"#;
        let error =
            AircraftProfileCatalogue::parse(document).expect_err("the error of the profile");
        assert!(error.contains("gsxRefuelRateKgPerMinute"));
    }

    #[test]
    fn accepts_the_inibuilds_route_without_a_refuel_rate() {
        let document = r#"{
          "schemaVersion": 2,
          "aircraft": [ {
            "name": "Nothing",
            "aircraftFolderContains": [ "nothing" ],
            "fuel": { "route": "inibuilds_setfuel" }
          } ]
        }"#;
        let catalogue = AircraftProfileCatalogue::parse(document).expect("the profiles");
        assert_eq!(catalogue.profiles()[0].fuel_route(), "inibuilds_setfuel");
    }

    #[test]
    fn normalises_the_names_of_the_routes() {
        assert_eq!(normalise_fuel_route(Some("FBW")), Some("flybywire_a32nx"));
        assert_eq!(
            normalise_fuel_route(Some("flybywire")),
            Some("flybywire_a32nx")
        );
        assert_eq!(normalise_fuel_route(Some("ini")), Some("inibuilds_setfuel"));
        assert_eq!(
            normalise_fuel_route(Some("generic")),
            Some(GENERIC_FUEL_ROUTE)
        );
        assert_eq!(normalise_fuel_route(Some("nowhere")), None);
        assert_eq!(normalise_fuel_route(None), None);

        assert_eq!(
            normalise_payload_route(Some("generic")),
            Some(GENERIC_PAYLOAD_ROUTE)
        );
        assert_eq!(
            normalise_payload_route(Some("inibuilds_a380_setzfw")),
            Some("inibuilds_a380_stations")
        );
        assert_eq!(normalise_payload_route(Some("nowhere")), None);
    }
}
