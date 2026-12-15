//! The shared rules of the fuel and payload routes.
//!
//! The original connector answers the fuel and payload routes with a
//! document that describes what it did. The rules that build that document
//! are independent of the aircraft, so the port keeps them in one module:
//! the delivery selection, the distribution of the fuel over the tanks and
//! the resolution of the payload modes.

use serde_json::Value;

use crate::sim_state::round_to_even;

/// The eleven fuel tanks of the original, in the order of the enumeration
/// `Data.FuelTank`.
pub const FUEL_TANKS: [&str; 11] = [
    "LEFT",
    "RIGHT",
    "LEFTAUX",
    "RIGHTAUX",
    "CENTER",
    "CENTER2",
    "CENTER3",
    "EXTERNAL1",
    "EXTERNAL2",
    "RIGHTTIP",
    "LEFTTIP",
];

/// The order in which the original fills the tanks.
pub const FUELING_PRIORITY: [&[&str]; 8] = [
    &["LEFT", "RIGHT"],
    &["LEFTTIP", "RIGHTTIP"],
    &["CENTER"],
    &["CENTER2"],
    &["CENTER3"],
    &["EXTERNAL1"],
    &["EXTERNAL2"],
    &["LEFTAUX", "RIGHTAUX"],
];

/// The way the fuel reaches the aircraft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuelDeliverySelection {
    /// The name of the method.
    pub method: String,
    /// The number of the method.
    pub method_number: i32,
    /// The number of seconds that the delivery takes.
    pub duration_seconds: i32,
}

/// Reads the delivery selection of a fuel order.
///
/// The original accepts the name and the number of the method and resolves
/// them into one another. An unknown name without a number falls back to
/// the instant method.
pub fn resolve_fuel_delivery_selection(payload: &Value) -> FuelDeliverySelection {
    let raw_method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let method_number = payload
        .get("methodNumber")
        .and_then(read_integer)
        .or_else(|| payload.get("methodNum").and_then(read_integer))
        .or_else(|| payload.get("currentFuelMethod").and_then(read_integer));

    let is_gsx = matches!(
        raw_method.as_str(),
        "gsx" | "gsx_triggered" | "gsx-triggered"
    );
    if is_gsx || method_number == Some(0) {
        return FuelDeliverySelection {
            method: "gsx".to_owned(),
            method_number: 0,
            duration_seconds: duration(payload, 60),
        };
    }

    if raw_method == "instant" || raw_method == "now" || method_number == Some(1) {
        return FuelDeliverySelection {
            method: "instant".to_owned(),
            method_number: 1,
            duration_seconds: duration(payload, 0),
        };
    }

    if matches!(
        raw_method.as_str(),
        "progressive" | "progressive60" | "progressive_60" | "fast"
    ) || method_number == Some(2)
    {
        return FuelDeliverySelection {
            method: if raw_method == "fast" {
                "fast"
            } else {
                "progressive"
            }
            .to_owned(),
            method_number: 2,
            duration_seconds: duration(payload, 60),
        };
    }

    if matches!(
        raw_method.as_str(),
        "progressive120" | "progressive_120" | "realistic" | "real" | "realtime" | "slow"
    ) || method_number == Some(3)
    {
        return FuelDeliverySelection {
            method: if matches!(
                raw_method.as_str(),
                "realistic" | "real" | "realtime" | "slow"
            ) {
                "realistic".to_owned()
            } else {
                "progressive".to_owned()
            },
            method_number: 3,
            duration_seconds: duration(payload, 120),
        };
    }

    FuelDeliverySelection {
        method: "instant".to_owned(),
        method_number: 1,
        duration_seconds: duration(payload, 0),
    }
}

/// Reads the duration of a fuel order.
///
/// The original reads `durationSeconds` and then `duration` and falls back
/// to the default of the method. A negative duration becomes zero.
fn duration(payload: &Value, default: i32) -> i32 {
    let seconds = payload
        .get("durationSeconds")
        .and_then(read_integer)
        .or_else(|| payload.get("duration").and_then(read_integer))
        .unwrap_or(default as i64);
    seconds.clamp(0, i32::MAX as i64) as i32
}

/// Reads the identifier of the plan of SimBrief that a document names.
///
/// The original reads `request_id`, `requestId`, `RequestId`,
/// `simbriefRequestId` and `SimBriefRequestId`.
pub fn read_request_id(payload: &Value) -> String {
    for name in [
        "request_id",
        "requestId",
        "RequestId",
        "simbriefRequestId",
        "SimBriefRequestId",
    ] {
        if let Some(value) = payload.get(name).and_then(Value::as_str) {
            let value = normalise_request_id(value);
            if !value.is_empty() {
                return value;
            }
        }
    }
    String::new()
}

/// Trims the identifier of the plan of SimBrief.
///
/// The original keeps at most 256 characters of the identifier.
pub fn normalise_request_id(request_id: &str) -> String {
    let value = request_id.trim();
    if value.chars().count() > 256 {
        return value.chars().take(256).collect();
    }
    value.to_owned()
}

/// Reads an integer of a document.
///
/// The original reads the numbers with the invariant culture.
pub fn read_integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Reads a number of a document.
///
/// The original reads the numbers with the invariant culture and refuses a
/// value that is not a number.
pub fn read_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Reads the first number of the document that is a finite, positive number.
///
/// The original refuses a value that is not a number, that is not finite or
/// that is negative.
pub fn read_payload_number(payload: &Value, names: &[&str]) -> Option<f64> {
    for name in names {
        let Some(value) = payload.get(*name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        if let Some(number) = read_number(value) {
            if number.is_finite() && number >= 0.0 {
                return Some(number);
            }
        }
    }
    None
}

/// The state of one fuel tank.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FuelTankStatus {
    /// The name of the tank.
    pub name: &'static str,
    /// The capacity of the tank in kilograms.
    pub capacity_kg: f64,
    /// The level of the tank in kilograms.
    pub level_kg: f64,
}

/// The levels that a fuel order writes into the tanks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TanksData {
    /// The level of every tank in kilograms.
    pub levels: Vec<(&'static str, f64)>,
    /// The number of seconds that the delivery takes.
    pub duration_seconds: i32,
}

impl TanksData {
    /// The sum of the levels of the tanks.
    pub fn total_kg(&self) -> f64 {
        self.levels
            .iter()
            .map(|(_, level)| level.max(0.0))
            .sum::<f64>()
    }

    /// The level of one tank.
    ///
    /// The original names the tanks with the enumeration `Data.FuelTank`,
    /// so the lookup ignores the case of the name.
    pub fn level(&self, name: &str) -> f64 {
        self.levels
            .iter()
            .find(|(tank, _)| tank.eq_ignore_ascii_case(name))
            .map(|(_, level)| *level)
            .unwrap_or(0.0)
    }
}

/// Distributes the requested fuel over the tanks of the aircraft.
///
/// The original fills the tanks in the order of its priority list. When the
/// order only adds fuel, the tanks keep their level and share the rest of
/// the request in the ratio of their headroom. When the order removes fuel,
/// the first group of tanks that can hold the request takes it.
pub fn build_distributed_tanks_data(
    total_fuel_kg: f64,
    duration_seconds: i32,
    tanks: &[FuelTankStatus],
) -> TanksData {
    let mut data = TanksData::default();
    // The original walks the enumeration `Data.FuelTank`, so the order of
    // the tanks follows that enumeration and not the order in which the
    // simulator reported them.
    let ordered = FUEL_TANKS
        .iter()
        .filter_map(|name| {
            tanks
                .iter()
                .find(|tank| tank.name.eq_ignore_ascii_case(name))
                .copied()
        })
        .collect::<Vec<_>>();
    let capacities = ordered
        .iter()
        .filter(|tank| tank.capacity_kg > 0.0)
        .map(|tank| (tank.name, tank.capacity_kg.max(0.0)))
        .collect::<Vec<_>>();

    let current_known_fuel_kg = ordered
        .iter()
        .filter(|tank| tank.capacity_kg > 0.0)
        .map(|tank| tank.level_kg.clamp(0.0, tank.capacity_kg.max(0.0)))
        .sum::<f64>();

    let is_uplift_only = total_fuel_kg >= current_known_fuel_kg;
    let mut raw = capacities
        .iter()
        .map(|(name, capacity)| {
            let level = if is_uplift_only {
                ordered
                    .iter()
                    .find(|tank| tank.name == *name)
                    .map(|tank| tank.level_kg.clamp(0.0, *capacity))
                    .unwrap_or(0.0)
            } else {
                0.0
            };
            (*name, level)
        })
        .collect::<Vec<_>>();

    let mut remaining_fuel = if is_uplift_only {
        (total_fuel_kg - current_known_fuel_kg).max(0.0)
    } else {
        total_fuel_kg.max(0.0)
    };

    for group in FUELING_PRIORITY {
        let active = group
            .iter()
            .filter_map(|name| {
                capacities
                    .iter()
                    .find(|(tank, _)| tank.eq_ignore_ascii_case(name))
                    .map(|(tank, capacity)| (*tank, *capacity))
            })
            .filter(|(_, capacity)| *capacity > 0.0)
            .collect::<Vec<_>>();
        if active.is_empty() {
            continue;
        }

        let total_group_capacity = active
            .iter()
            .map(|(name, capacity)| {
                let level = raw
                    .iter()
                    .find(|(tank, _)| tank == name)
                    .map(|(_, level)| *level)
                    .unwrap_or(0.0);
                (capacity - level).max(0.0)
            })
            .sum::<f64>();

        if remaining_fuel >= total_group_capacity {
            for (name, capacity) in &active {
                set_level(&mut raw, name, *capacity);
            }
            remaining_fuel -= total_group_capacity;
            continue;
        }

        if is_uplift_only {
            for (name, capacity) in &active {
                let level = raw
                    .iter()
                    .find(|(tank, _)| tank == name)
                    .map(|(_, level)| *level)
                    .unwrap_or(0.0);
                let headroom = (capacity - level).max(0.0);
                let share = if total_group_capacity > 0.0 {
                    remaining_fuel * (headroom / total_group_capacity)
                } else {
                    0.0
                };
                set_level(&mut raw, name, (level + share).min(*capacity));
            }
        } else if active.len() == 2 {
            let half = remaining_fuel / 2.0;
            set_level(&mut raw, active[0].0, half.min(active[0].1));
            set_level(&mut raw, active[1].0, half.min(active[1].1));
        } else {
            set_level(&mut raw, active[0].0, remaining_fuel.min(active[0].1));
        }
        // The original ends the order with the rest of the request, so the
        // loop stops after the group that took it.
        break;
    }

    for (name, level) in raw {
        data.levels.push((name, level.max(0.0)));
    }
    data.duration_seconds = duration_seconds.max(0);
    data
}

/// Writes a level into the list of the levels.
fn set_level(levels: &mut [(&'static str, f64)], name: &'static str, level: f64) {
    for entry in levels.iter_mut() {
        if entry.0 == name {
            entry.1 = level;
            return;
        }
    }
}

/// Whether the fuel of the aircraft already is at the target.
///
/// The original accepts a difference of one percent of the target.
pub fn fuel_already_at_target(current_kg: f64, target_kg: f64) -> bool {
    if current_kg.is_finite() && current_kg >= 0.0 && target_kg.is_finite() && target_kg >= 0.0 {
        return (current_kg - target_kg).abs() <= target_kg.abs() * 0.01;
    }
    false
}

/// The mode of a payload order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadInputMode {
    /// The order names the weight of the payload.
    TotalPayload,
    /// The order names the zero fuel weight.
    Zfw,
    /// The order names the passengers and the cargo.
    PassengerCargoSplit,
    /// The order names the zero fuel weight and the passengers and the
    /// cargo.
    PayloadPlan,
}

impl PayloadInputMode {
    /// The name that the original publishes.
    pub fn name(self) -> &'static str {
        match self {
            Self::TotalPayload => "totalPayload",
            Self::Zfw => "zfw",
            Self::PassengerCargoSplit => "passengerCargoSplit",
            Self::PayloadPlan => "payloadPlan",
        }
    }
}

/// The values of a payload order.
#[derive(Debug, Clone, Copy, Default)]
pub struct PayloadOrder {
    /// The weight of the payload in kilograms.
    pub payload_weight_kg: Option<f64>,
    /// The zero fuel weight in kilograms.
    pub zfw_kg: Option<f64>,
    /// The weight of the passengers in kilograms.
    pub passenger_weight_kg: Option<f64>,
    /// The weight of the cargo in kilograms.
    pub cargo_weight_kg: Option<f64>,
    /// The number of passengers.
    pub passenger_count: Option<f64>,
    /// The weight of one passenger in kilograms.
    pub passenger_weight_per_person_kg: f64,
}

/// The failure of a payload order.
#[derive(Debug, Clone, PartialEq)]
pub enum PayloadOrderError {
    /// The order names the number of the passengers and their weight.
    AmbiguousPassengerValue,
    /// The number of passengers is too large.
    InvalidPassengerCount,
    /// The weight of one passenger is not positive.
    InvalidPassengerWeight,
    /// The order does not name a mode that the connector understands.
    InvalidPayloadMode,
}

/// Reads the values of a payload order.
///
/// The original refuses an order that names the number of the passengers
/// and their weight, a number of passengers that does not fit into an
/// integer, a weight of one passenger that is not positive and an order
/// that names no mode or more than one mode.
pub fn read_payload_order(payload: &Value) -> Result<PayloadOrder, PayloadOrderError> {
    let payload_weight_kg =
        read_payload_number(payload, &["payloadWeightKg", "totalPayloadKg", "payloadKg"]);
    let zfw_kg = read_payload_number(payload, &["zfwKg", "zeroFuelWeightKg", "plannedZfwKg"]);
    let passenger_weight_kg = read_payload_number(payload, &["passengerWeightKg", "paxWeightKg"]);
    let cargo_weight_kg = read_payload_number(payload, &["cargoWeightKg", "freightWeightKg"]);
    let passenger_count_value = read_payload_number(payload, &["passengerCount", "paxCount"]);
    let passenger_weight_per_person_kg = read_payload_number(
        payload,
        &["passengerWeightPerPersonKg", "paxWeightPerPersonKg"],
    )
    .unwrap_or(80.0);

    if passenger_count_value.is_some() && passenger_weight_kg.is_some() {
        return Err(PayloadOrderError::AmbiguousPassengerValue);
    }
    if passenger_count_value.is_some_and(|count| count > 2_147_483_647.0) {
        return Err(PayloadOrderError::InvalidPassengerCount);
    }
    if !passenger_weight_per_person_kg.is_finite() || passenger_weight_per_person_kg <= 0.0 {
        return Err(PayloadOrderError::InvalidPassengerWeight);
    }

    let has_payload_weight_mode = payload_weight_kg.is_some();
    let has_zfw_mode = zfw_kg.is_some();
    let has_split_mode = passenger_weight_kg.is_some()
        || passenger_count_value.is_some()
        || cargo_weight_kg.is_some();

    if (!has_payload_weight_mode && !has_zfw_mode && !has_split_mode)
        || (has_payload_weight_mode && (has_zfw_mode || has_split_mode))
    {
        return Err(PayloadOrderError::InvalidPayloadMode);
    }

    Ok(PayloadOrder {
        payload_weight_kg,
        zfw_kg,
        passenger_weight_kg,
        cargo_weight_kg,
        passenger_count: passenger_count_value,
        passenger_weight_per_person_kg,
    })
}

/// The mode of a payload order.
pub fn payload_input_mode(order: &PayloadOrder) -> PayloadInputMode {
    let has_zfw_mode = order.zfw_kg.is_some();
    let has_split_mode = order.passenger_weight_kg.is_some()
        || order.passenger_count.is_some()
        || order.cargo_weight_kg.is_some();
    if has_zfw_mode {
        if has_split_mode {
            PayloadInputMode::PayloadPlan
        } else {
            PayloadInputMode::Zfw
        }
    } else if order.payload_weight_kg.is_some() {
        PayloadInputMode::TotalPayload
    } else {
        PayloadInputMode::PassengerCargoSplit
    }
}

/// The weight of the payload of an order.
///
/// The original names the weight of the payload in kilograms.
pub fn requested_payload_kg(order: &PayloadOrder, empty_weight_kg: f64) -> f64 {
    if let Some(zfw_kg) = order.zfw_kg {
        return zfw_kg - empty_weight_kg;
    }
    if let Some(payload_weight_kg) = order.payload_weight_kg {
        return payload_weight_kg;
    }
    let passengers = order.passenger_weight_kg.unwrap_or_else(|| {
        order.passenger_count.unwrap_or(0.0) * order.passenger_weight_per_person_kg
    });
    passengers + order.cargo_weight_kg.unwrap_or(0.0)
}

/// The weight of the passengers of an order.
pub fn requested_passenger_kg(order: &PayloadOrder) -> f64 {
    order.passenger_weight_kg.unwrap_or_else(|| {
        order.passenger_count.unwrap_or(0.0) * order.passenger_weight_per_person_kg
    })
}

/// Rounds a weight the way the original publishes it.
///
/// The original rounds the weights of the documents with `Math.Round`, which
/// uses the midpoint-to-even rule.
pub fn round_weight(value: f64) -> f64 {
    round_to_even(value, 1)
}

/// Rounds a weight away from zero, the way the original counts passengers.
pub fn round_away_from_zero(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    if value >= 0.0 {
        (value + 0.5).floor()
    } else {
        (value - 0.5).ceil()
    }
}

/// Distributes a weight over the payload stations.
///
/// The original gives every station the same share and gives the remainder
/// to the last station, so that the sum is the requested weight.
pub fn distribute_payload_evenly(
    stations: &[i64],
    total_kg: f64,
) -> Result<Vec<(i64, f64)>, String> {
    if stations.is_empty() {
        if total_kg == 0.0 {
            return Ok(Vec::new());
        }
        return Err(
            "The aircraft did not report any matching writable payload stations.".to_owned(),
        );
    }

    let each_kg = total_kg / stations.len() as f64;
    let mut assigned_kg = 0.0;
    let mut assignments = Vec::with_capacity(stations.len());
    for (index, station) in stations.iter().enumerate() {
        let station_kg = if index == stations.len() - 1 {
            (total_kg - assigned_kg).max(0.0)
        } else {
            each_kg
        };
        assignments.push((*station, station_kg));
        assigned_kg += station_kg;
    }
    Ok(assignments)
}

/// The tokens that name a passenger station.
///
/// The original matches the terms against the words of the name of the
/// station, so a term only matches a whole word or a word that starts with
/// the term and continues with digits.
const PASSENGER_STATION_TOKENS: [&str; 10] = [
    "pax",
    "passenger",
    "passengers",
    "cabin",
    "seat",
    "seats",
    "row",
    "first class",
    "business class",
    "economy class",
];

/// The tokens that name a cargo station.
const CARGO_STATION_TOKENS: [&str; 7] = [
    "cargo", "baggage", "bag", "bags", "freight", "hold", "luggage",
];

/// The tokens that name a crew station.
const CREW_STATION_TOKENS: [&str; 6] = [
    "pilot",
    "copilot",
    "co pilot",
    "crew",
    "flightdeck",
    "flight deck",
];

/// Whether the name of a station holds one of the terms.
///
/// The original lowercases the name, replaces every run of characters that
/// is not a letter or a digit with one space and then matches the term at
/// the start of a word. The word may continue with digits, so `Seat 12`
/// holds the term `seat`.
pub fn station_name_contains_any(name: &str, terms: &[&str]) -> bool {
    let normalised = normalise_station_name(name);
    let words = normalised.split_whitespace().collect::<Vec<_>>();
    terms.iter().any(|term| {
        words.iter().any(|word| {
            word.strip_prefix(term)
                .is_some_and(|rest| rest.chars().all(|character| character.is_ascii_digit()))
        })
    })
}

/// Normalises the name of a station.
///
/// The original lowercases the name and replaces every run of characters
/// that is not a letter or a digit with one space.
fn normalise_station_name(name: &str) -> String {
    let mut normalised = String::with_capacity(name.len());
    let mut pending_space = false;
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            if pending_space && !normalised.is_empty() {
                normalised.push(' ');
            }
            pending_space = false;
            normalised.push(character);
        } else {
            pending_space = true;
        }
    }
    normalised
}

/// A payload station with its index and its name.
///
/// The original keeps the stations in the static `Location.PayloadStations`
/// list. The routes of the payload work with the index and the name of a
/// station.
pub type NamedStation = (i64, String);

/// Builds the plan that loads the passengers and the cargo.
///
/// The original uses the stations that the profile names. Without such a
/// mapping it reads the name of every station and separates the passengers
/// from the cargo. A station that names the crew is never loaded.
pub fn capture_payload_load_plan(
    stations: &[NamedStation],
    target_passenger_kg: f64,
    target_cargo_kg: f64,
    explicit_passenger: &[i64],
    explicit_cargo: &[i64],
) -> Result<PayloadLoadPlan, String> {
    if !target_passenger_kg.is_finite() || target_passenger_kg < 0.0 {
        return Err("The weight of the passengers is not valid.".to_owned());
    }
    if !target_cargo_kg.is_finite() || target_cargo_kg < 0.0 {
        return Err("The weight of the cargo is not valid.".to_owned());
    }
    if stations.is_empty() {
        return Err("The aircraft did not report any writable payload stations.".to_owned());
    }
    if explicit_passenger
        .iter()
        .any(|index| explicit_cargo.contains(index))
    {
        return Err(
            "The explicit payload mapping assigns the same station to both passengers and cargo."
                .to_owned(),
        );
    }

    let has_explicit_mapping = !explicit_passenger.is_empty() || !explicit_cargo.is_empty();
    let (passenger_stations, cargo_stations): (Vec<&NamedStation>, Vec<&NamedStation>) =
        if has_explicit_mapping {
            (
                stations
                    .iter()
                    .filter(|station| explicit_passenger.contains(&station.0))
                    .collect(),
                stations
                    .iter()
                    .filter(|station| explicit_cargo.contains(&station.0))
                    .collect(),
            )
        } else {
            let mut passengers = Vec::new();
            let mut cargo = Vec::new();
            for station in stations {
                if station_name_contains_any(&station.1, &CREW_STATION_TOKENS) {
                    continue;
                }
                let is_passenger = station_name_contains_any(&station.1, &PASSENGER_STATION_TOKENS);
                let is_cargo = station_name_contains_any(&station.1, &CARGO_STATION_TOKENS);
                if is_passenger != is_cargo {
                    if is_passenger {
                        passengers.push(station);
                    } else {
                        cargo.push(station);
                    }
                }
            }
            (passengers, cargo)
        };

    if passenger_stations.is_empty() && target_passenger_kg > 0.0 {
        return Err(
            "No unambiguous passenger payload stations were found; passenger weights were left unchanged."
                .to_owned(),
        );
    }
    if cargo_stations.is_empty() && target_cargo_kg > 0.0 {
        return Err(
            "No unambiguous cargo payload stations were found; cargo weights were left unchanged."
                .to_owned(),
        );
    }
    if passenger_stations.is_empty() && cargo_stations.is_empty() {
        return Err(
            "No unambiguous passenger or cargo payload stations were found; payload weights were left unchanged."
                .to_owned(),
        );
    }

    Ok(PayloadLoadPlan {
        target_payload_kg: target_passenger_kg + target_cargo_kg,
        target_passenger_kg,
        target_cargo_kg,
        passenger_stations: build_load_stations(&passenger_stations),
        cargo_stations: build_load_stations(&cargo_stations),
    })
}

/// The plan that loads the passengers and the cargo.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadLoadPlan {
    /// The weight of the whole payload.
    pub target_payload_kg: f64,
    /// The weight of the passengers.
    pub target_passenger_kg: f64,
    /// The weight of the cargo.
    pub target_cargo_kg: f64,
    /// The stations that hold the passengers.
    pub passenger_stations: Vec<PayloadLoadStation>,
    /// The stations that hold the cargo.
    pub cargo_stations: Vec<PayloadLoadStation>,
}

/// One station of the plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadLoadStation {
    /// The index of the station.
    pub index: i64,
    /// The name of the station.
    pub name: String,
    /// The share of the weight that the station holds.
    pub ratio: f64,
}

/// Builds the stations of the plan.
///
/// The original names a station without a name `Station <index>`.
fn build_load_stations(stations: &[&NamedStation]) -> Vec<PayloadLoadStation> {
    let count = stations.len();
    stations
        .iter()
        .map(|station| PayloadLoadStation {
            index: station.0,
            name: if station.1.trim().is_empty() {
                format!("Station {}", station.0)
            } else {
                station.1.clone()
            },
            ratio: 1.0 / count as f64,
        })
        .collect()
}

/// The weight that a station of the aircraft holds.
pub type StationWeight = (i64, f64);

/// The weights that the plan writes into the stations.
pub fn apply_load_plan(plan: &PayloadLoadPlan) -> (Vec<StationWeight>, Vec<StationWeight>) {
    (
        assign_stations(&plan.passenger_stations, plan.target_passenger_kg),
        assign_stations(&plan.cargo_stations, plan.target_cargo_kg),
    )
}

/// Distributes a weight over the stations of the plan.
fn assign_stations(stations: &[PayloadLoadStation], total_kg: f64) -> Vec<(i64, f64)> {
    let mut assigned_kg = 0.0;
    let mut assignments = Vec::with_capacity(stations.len());
    for (index, station) in stations.iter().enumerate() {
        let station_kg = if index == stations.len() - 1 {
            (total_kg - assigned_kg).max(0.0)
        } else {
            (total_kg * station.ratio).max(0.0)
        };
        assignments.push((station.index, station_kg));
        assigned_kg += station_kg;
    }
    assignments
}

#[cfg(test)]
mod tests {
    use super::{
        build_distributed_tanks_data, capture_payload_load_plan, distribute_payload_evenly,
        fuel_already_at_target, read_payload_number, read_payload_order, requested_payload_kg,
        resolve_fuel_delivery_selection, FuelTankStatus, PayloadOrderError,
    };
    use serde_json::json;

    #[test]
    fn resolves_the_method_of_a_fuel_order() {
        let selection = resolve_fuel_delivery_selection(&json!({ "method": "instant" }));
        assert_eq!(selection.method, "instant");
        assert_eq!(selection.method_number, 1);
        assert_eq!(selection.duration_seconds, 0);

        let selection = resolve_fuel_delivery_selection(&json!({ "method": "fast" }));
        assert_eq!(selection.method, "fast");
        assert_eq!(selection.method_number, 2);
        assert_eq!(selection.duration_seconds, 60);

        let selection = resolve_fuel_delivery_selection(&json!({ "method": "realistic" }));
        assert_eq!(selection.method, "realistic");
        assert_eq!(selection.method_number, 3);
        assert_eq!(selection.duration_seconds, 120);

        let selection = resolve_fuel_delivery_selection(&json!({ "method": "gsx" }));
        assert_eq!(selection.method, "gsx");
        assert_eq!(selection.method_number, 0);

        // An unknown method without a number falls back to the instant
        // method.
        let selection = resolve_fuel_delivery_selection(&json!({ "method": "unknown" }));
        assert_eq!(selection.method, "instant");
        assert_eq!(selection.method_number, 1);

        // The name of the method wins over its number.
        let selection =
            resolve_fuel_delivery_selection(&json!({ "method": "instant", "methodNumber": 2 }));
        assert_eq!(selection.method, "instant");
        assert_eq!(selection.method_number, 1);
    }

    #[test]
    fn reads_the_duration_of_a_fuel_order() {
        let selection =
            resolve_fuel_delivery_selection(&json!({ "method": "instant", "durationSeconds": 30 }));
        assert_eq!(selection.duration_seconds, 30);
        let selection =
            resolve_fuel_delivery_selection(&json!({ "method": "instant", "duration": -5 }));
        assert_eq!(selection.duration_seconds, 0);
    }

    #[test]
    fn distributes_the_fuel_over_the_tanks() {
        let tanks = [
            FuelTankStatus {
                name: "LEFT",
                capacity_kg: 1000.0,
                level_kg: 0.0,
            },
            FuelTankStatus {
                name: "RIGHT",
                capacity_kg: 1000.0,
                level_kg: 0.0,
            },
        ];
        // The original shares the rest of the order in the ratio of the
        // headroom of the tanks when the order only adds fuel.
        let data = build_distributed_tanks_data(1500.0, 0, &tanks);
        assert_eq!(data.level("LEFT"), 750.0);
        assert_eq!(data.level("RIGHT"), 750.0);
        assert_eq!(data.total_kg(), 1500.0);
    }

    #[test]
    fn keeps_the_level_of_the_tanks_when_the_order_only_adds_fuel() {
        let tanks = [
            FuelTankStatus {
                name: "LEFT",
                capacity_kg: 1000.0,
                level_kg: 400.0,
            },
            FuelTankStatus {
                name: "RIGHT",
                capacity_kg: 1000.0,
                level_kg: 100.0,
            },
        ];
        let data = build_distributed_tanks_data(700.0, 0, &tanks);
        assert_eq!(data.level("LEFT"), 480.0);
        assert_eq!(data.level("RIGHT"), 220.0);
    }

    #[test]
    fn empties_the_tanks_when_the_order_removes_fuel() {
        let tanks = [
            FuelTankStatus {
                name: "LEFT",
                capacity_kg: 1000.0,
                level_kg: 800.0,
            },
            FuelTankStatus {
                name: "RIGHT",
                capacity_kg: 1000.0,
                level_kg: 800.0,
            },
        ];
        // The original empties the tanks and gives the order to the first
        // group of its priority list.
        let data = build_distributed_tanks_data(500.0, 0, &tanks);
        assert_eq!(data.level("LEFT"), 250.0);
        assert_eq!(data.level("RIGHT"), 250.0);
    }

    #[test]
    fn accepts_a_fuel_order_that_is_at_the_target() {
        assert!(fuel_already_at_target(1000.0, 1000.0));
        assert!(fuel_already_at_target(1005.0, 1000.0));
        assert!(!fuel_already_at_target(1100.0, 1000.0));
    }

    #[test]
    fn reads_the_numbers_of_an_order() {
        let payload = json!({ "totalKg": 1200, "other": -1 });
        assert_eq!(
            read_payload_number(&payload, &["totalKg", "targetFuelKg"]),
            Some(1200.0)
        );
        // A negative number is refused.
        assert_eq!(read_payload_number(&payload, &["other"]), None);
    }

    #[test]
    fn refuses_a_payload_order_that_names_two_modes() {
        let error = read_payload_order(&json!({ "payloadWeightKg": 100, "zfwKg": 500 }))
            .expect_err("the error of the order");
        assert_eq!(error, PayloadOrderError::InvalidPayloadMode);
    }

    #[test]
    fn refuses_a_payload_order_without_a_mode() {
        let error = read_payload_order(&json!({})).expect_err("the error of the order");
        assert_eq!(error, PayloadOrderError::InvalidPayloadMode);
    }

    #[test]
    fn refuses_a_payload_order_with_the_passengers_twice() {
        let error = read_payload_order(&json!({ "passengerCount": 10, "passengerWeightKg": 800 }))
            .expect_err("the error of the order");
        assert_eq!(error, PayloadOrderError::AmbiguousPassengerValue);
    }

    #[test]
    fn computes_the_weight_of_the_payload() {
        let order = read_payload_order(&json!({ "payloadWeightKg": 900 })).expect("the order");
        assert_eq!(requested_payload_kg(&order, 40_000.0), 900.0);

        let order = read_payload_order(&json!({ "zfwKg": 41_000 })).expect("the order");
        assert_eq!(requested_payload_kg(&order, 40_000.0), 1000.0);

        let order = read_payload_order(&json!({ "passengerCount": 100, "cargoWeightKg": 500 }))
            .expect("the order");
        assert_eq!(requested_payload_kg(&order, 40_000.0), 8_500.0);
    }

    #[test]
    fn distributes_a_payload_over_the_stations() {
        let assignments = distribute_payload_evenly(&[1, 2, 3], 900.0).expect("the assignments");
        assert_eq!(assignments[0], (1, 300.0));
        assert_eq!(assignments[1], (2, 300.0));
        assert_eq!(assignments[2], (3, 300.0));
    }

    #[test]
    fn separates_the_passengers_from_the_cargo() {
        let stations = vec![
            (1, "Pilot".to_owned()),
            (2, "Cabin passengers".to_owned()),
            (3, "Cargo hold".to_owned()),
        ];
        let plan = capture_payload_load_plan(&stations, 800.0, 200.0, &[], &[])
            .expect("the plan of the payload");
        assert_eq!(plan.passenger_stations.len(), 1);
        assert_eq!(plan.passenger_stations[0].index, 2);
        assert_eq!(plan.cargo_stations.len(), 1);
        assert_eq!(plan.cargo_stations[0].index, 3);
    }

    #[test]
    fn uses_the_stations_that_the_profile_names() {
        let stations = vec![
            (1, "Cabin".to_owned()),
            (2, "Hold".to_owned()),
            (3, "Hold".to_owned()),
        ];
        let plan = capture_payload_load_plan(&stations, 800.0, 200.0, &[1], &[2, 3])
            .expect("the plan of the payload");
        assert_eq!(plan.passenger_stations.len(), 1);
        assert_eq!(plan.cargo_stations.len(), 2);
    }
}
