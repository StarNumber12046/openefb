//! The state of the broadcast of the data of the PMDG aircraft.
//!
//! The original keeps the state of the broadcast of the two aircraft in
//! static fields of the program, and it publishes the state in the answer of
//! the order of the fuel and in the answer of the state of the fuel. The port
//! keeps the state in a store of its own, because the routes of the
//! connector run in the same process.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::SystemTime;

use serde_json::{json, Value};

use crate::pmdg_cdu::{
    PMDG_737_DISPLAY_NAME, PMDG_737_OPTIONS_FILE, PMDG_737_ROUTE, PMDG_777_DISPLAY_NAME,
    PMDG_777_OPTIONS_FILE, PMDG_777_ROUTE,
};

/// The state of the broadcast of the data of one PMDG aircraft.
///
/// The original keeps the state in the fields of a class of its own, and it
/// publishes every field of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PmdgBroadcastEntry {
    /// Whether the connector read the unit of the weight of the aircraft.
    pub(crate) checked: bool,
    /// Whether the connector asked the simulator for the data.
    pub(crate) subscription_attempted: bool,
    /// Whether the simulator answers the data.
    pub(crate) subscribed: bool,
    /// Whether the broadcast carries the unit of the weight.
    pub(crate) broadcast_available: bool,
    /// Whether the broadcast of the aircraft is missing.
    pub(crate) broadcast_missing: bool,
    /// Whether the weight of the aircraft is in kilograms.
    ///
    /// The original keeps the last value that it read, even when a later
    /// check fails.
    pub(crate) weight_in_kg: Option<bool>,
    /// The unit of the weight of the aircraft.
    pub(crate) unit: String,
    /// The code of the warning of the broadcast.
    pub(crate) warning_code: String,
    /// The warning of the broadcast.
    pub(crate) warning: String,
    /// The moment of the last reading of the unit.
    pub(crate) last_checked_utc: String,
    /// The moment of the last value of the unit.
    pub(crate) last_updated_utc: String,
}

impl Default for PmdgBroadcastEntry {
    fn default() -> Self {
        Self {
            checked: false,
            subscription_attempted: false,
            subscribed: false,
            broadcast_available: false,
            broadcast_missing: false,
            weight_in_kg: None,
            unit: "unknown".to_owned(),
            warning_code: String::new(),
            warning: String::new(),
            last_checked_utc: String::new(),
            last_updated_utc: String::new(),
        }
    }
}

/// The store of the state of the broadcast of the two PMDG aircraft.
#[derive(Debug, Default)]
pub(crate) struct PmdgBroadcastStore {
    entries: RwLock<HashMap<&'static str, PmdgBroadcastEntry>>,
}

impl PmdgBroadcastStore {
    /// Records the reading of the unit of the weight of an aircraft.
    ///
    /// The original asks the simulator for the data of the aircraft before it
    /// writes the fuel, and it remembers the answer for the routes that
    /// follow. A check that fails marks the broadcast as missing and keeps
    /// the last value that the connector read.
    pub(crate) fn record_check(&self, route: &str, unit: Option<bool>) {
        let Some(key) = aircraft_key(route) else {
            return;
        };
        let now = crate::utc::format_utc(Some(SystemTime::now())).unwrap_or_default();
        let mut entry = self.entry(key);
        entry.checked = true;
        entry.subscription_attempted = true;
        entry.subscribed = true;
        entry.broadcast_missing = unit.is_none();
        entry.broadcast_available = unit.is_some() && !entry.broadcast_missing;
        if unit.is_some() {
            entry.weight_in_kg = unit;
            entry.last_updated_utc = now.clone();
        }
        entry.unit = if entry.broadcast_missing {
            "unknown".to_owned()
        } else {
            match entry.weight_in_kg {
                Some(true) => "KG".to_owned(),
                Some(false) => "LBS".to_owned(),
                None => "unknown".to_owned(),
            }
        };
        entry.warning_code = if entry.broadcast_missing {
            warning_code(key).to_owned()
        } else {
            String::new()
        };
        entry.warning = if entry.broadcast_missing {
            missing_warning(key)
        } else {
            String::new()
        };
        entry.last_checked_utc = now;
        if let Ok(mut entries) = self.entries.write() {
            entries.insert(key, entry);
        }
    }

    /// The state of the broadcast of the two aircraft.
    ///
    /// The original always publishes the state of the two aircraft, even
    /// before it reads the unit of the weight of either of them.
    pub(crate) fn statuses(&self) -> Value {
        json!([
            status_of(
                PMDG_737_ROUTE,
                PMDG_737_DISPLAY_NAME,
                PMDG_737_OPTIONS_FILE,
                self.entry(PMDG_737_ROUTE),
            ),
            status_of(
                PMDG_777_ROUTE,
                PMDG_777_DISPLAY_NAME,
                PMDG_777_OPTIONS_FILE,
                self.entry(PMDG_777_ROUTE),
            ),
        ])
    }

    /// The warning of the first aircraft whose broadcast is missing.
    ///
    /// The original reads the warning of the state of the fuel from the first
    /// aircraft that it checked and whose broadcast is missing.
    pub(crate) fn warning(&self) -> (String, String) {
        for route in [PMDG_737_ROUTE, PMDG_777_ROUTE] {
            let entry = self.entry(route);
            if entry.checked && entry.broadcast_missing {
                return (entry.warning_code, entry.warning);
            }
        }
        (String::new(), String::new())
    }

    /// The state of one aircraft.
    fn entry(&self, route: &'static str) -> PmdgBroadcastEntry {
        self.entries
            .read()
            .ok()
            .and_then(|entries| entries.get(route).cloned())
            .unwrap_or_default()
    }
}

/// The key of an aircraft in the store.
fn aircraft_key(route: &str) -> Option<&'static str> {
    match route {
        PMDG_737_ROUTE => Some(PMDG_737_ROUTE),
        PMDG_777_ROUTE => Some(PMDG_777_ROUTE),
        _ => None,
    }
}

/// The code of the warning of the broadcast of an aircraft.
fn warning_code(route: &str) -> &'static str {
    match route {
        PMDG_737_ROUTE => "pmdg_737_sdk_data_broadcast_missing",
        PMDG_777_ROUTE => "pmdg_777_sdk_data_broadcast_missing",
        _ => "",
    }
}

/// The warning of the broadcast of an aircraft.
///
/// The original reads the file of the options of the aircraft to write the
/// warning, and it names the file of the options when it does not find it.
/// The port does not read the file of the options, so it writes the warning
/// of the original for the aircraft whose file is missing.
fn missing_warning(route: &str) -> String {
    let (display_name, options_file) = match route {
        PMDG_737_ROUTE => (PMDG_737_DISPLAY_NAME, PMDG_737_OPTIONS_FILE),
        PMDG_777_ROUTE => (PMDG_777_DISPLAY_NAME, PMDG_777_OPTIONS_FILE),
        _ => return String::new(),
    };
    format!(
        "{display_name} SDK data broadcast was not detected and efbX could not find {options_file} for the active package. Add [SDK] EnableDataBroadcast=1 to {options_file}, then reload/restart the aircraft or simulator. efbX will continue fuelling using KG as a fallback, but LBS/KG auto-detection is unavailable."
    )
}

/// The state of the broadcast of one aircraft, as the original publishes it.
fn status_of(
    route: &str,
    display_name: &str,
    options_file: &str,
    entry: PmdgBroadcastEntry,
) -> Value {
    json!({
        "Aircraft": route,
        "DisplayName": display_name,
        "PackageName": "",
        "OptionsFile": options_file,
        "OptionsPath": "",
        "OptionsPathFound": false,
        "OptionsPathSource": "",
        "OptionsFolder": "",
        "OptionsFileRead": false,
        "EnableDataBroadcastFound": false,
        "EnableDataBroadcastEnabled": false,
        "EnableDataBroadcastValue": "",
        "EnableCduBroadcast0Enabled": false,
        "EnableCduBroadcast1Enabled": false,
        "OptionsDiagnostics": "",
        "CandidateOptionsPaths": Vec::<String>::new(),
        "Checked": entry.checked,
        "SubscriptionAttempted": entry.subscription_attempted,
        "Subscribed": entry.subscribed,
        "BroadcastAvailable": entry.broadcast_available,
        "BroadcastMissing": entry.broadcast_missing,
        "WeightInKg": entry.weight_in_kg,
        "AircraftModel": Value::Null,
        "AircraftVariant": "",
        "Unit": entry.unit,
        "WarningCode": entry.warning_code,
        "Warning": entry.warning,
        "LastCheckedUtc": entry.last_checked_utc,
        "LastUpdatedUtc": entry.last_updated_utc,
    })
}

#[cfg(test)]
mod tests {
    use super::{PmdgBroadcastStore, PMDG_737_ROUTE, PMDG_777_ROUTE};

    #[test]
    fn publishes_the_state_of_the_two_aircraft() {
        let store = PmdgBroadcastStore::default();
        let statuses = store.statuses();
        let statuses = statuses.as_array().expect("the state of the two aircraft");
        assert_eq!(statuses.len(), 2);
        assert_eq!(statuses[0]["Aircraft"], serde_json::json!(PMDG_737_ROUTE));
        assert_eq!(statuses[0]["DisplayName"], serde_json::json!("PMDG 737"));
        assert_eq!(
            statuses[0]["OptionsFile"],
            serde_json::json!("737_Options.ini")
        );
        assert_eq!(statuses[0]["Checked"], serde_json::json!(false));
        assert_eq!(statuses[0]["BroadcastAvailable"], serde_json::json!(false));
        assert_eq!(statuses[0]["BroadcastMissing"], serde_json::json!(false));
        assert_eq!(statuses[0]["Unit"], serde_json::json!("unknown"));
        assert_eq!(statuses[1]["Aircraft"], serde_json::json!(PMDG_777_ROUTE));
        assert_eq!(
            statuses[1]["OptionsFile"],
            serde_json::json!("777_Options.ini")
        );
        assert_eq!(store.warning(), (String::new(), String::new()));
    }

    #[test]
    fn remembers_the_unit_of_the_weight() {
        let store = PmdgBroadcastStore::default();
        store.record_check(PMDG_737_ROUTE, Some(true));
        let statuses = store.statuses();
        let statuses = statuses.as_array().expect("the state of the two aircraft");
        assert_eq!(statuses[0]["Checked"], serde_json::json!(true));
        assert_eq!(
            statuses[0]["SubscriptionAttempted"],
            serde_json::json!(true)
        );
        assert_eq!(statuses[0]["Subscribed"], serde_json::json!(true));
        assert_eq!(statuses[0]["BroadcastAvailable"], serde_json::json!(true));
        assert_eq!(statuses[0]["BroadcastMissing"], serde_json::json!(false));
        assert_eq!(statuses[0]["WeightInKg"], serde_json::json!(true));
        assert_eq!(statuses[0]["Unit"], serde_json::json!("KG"));
        assert!(!statuses[0]["LastCheckedUtc"]
            .as_str()
            .unwrap_or_default()
            .is_empty());
        assert!(!statuses[0]["LastUpdatedUtc"]
            .as_str()
            .unwrap_or_default()
            .is_empty());
        // The other aircraft was never read.
        assert_eq!(statuses[1]["Checked"], serde_json::json!(false));
        assert_eq!(statuses[1]["Unit"], serde_json::json!("unknown"));
    }

    #[test]
    fn warns_when_the_broadcast_is_missing() {
        let store = PmdgBroadcastStore::default();
        store.record_check(PMDG_777_ROUTE, None);
        let statuses = store.statuses();
        let statuses = statuses.as_array().expect("the state of the two aircraft");
        assert_eq!(statuses[1]["Checked"], serde_json::json!(true));
        assert_eq!(statuses[1]["BroadcastAvailable"], serde_json::json!(false));
        assert_eq!(statuses[1]["BroadcastMissing"], serde_json::json!(true));
        assert_eq!(statuses[1]["Unit"], serde_json::json!("unknown"));
        assert_eq!(statuses[1]["WeightInKg"], serde_json::Value::Null);
        let (code, warning) = store.warning();
        assert_eq!(code, "pmdg_777_sdk_data_broadcast_missing");
        assert!(warning.contains("777_Options.ini"));
        assert!(warning.contains("EnableDataBroadcast=1"));
    }

    #[test]
    fn keeps_the_last_unit_when_a_later_check_fails() {
        let store = PmdgBroadcastStore::default();
        store.record_check(PMDG_737_ROUTE, Some(false));
        store.record_check(PMDG_737_ROUTE, None);
        let statuses = store.statuses();
        let statuses = statuses.as_array().expect("the state of the two aircraft");
        assert_eq!(statuses[0]["BroadcastMissing"], serde_json::json!(true));
        assert_eq!(statuses[0]["BroadcastAvailable"], serde_json::json!(false));
        // The original keeps the last value that it read.
        assert_eq!(statuses[0]["WeightInKg"], serde_json::json!(false));
        assert_eq!(statuses[0]["Unit"], serde_json::json!("unknown"));
        let (code, _) = store.warning();
        assert_eq!(code, "pmdg_737_sdk_data_broadcast_missing");
    }
}
