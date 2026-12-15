//! The fuel job of GSX.
//!
//! The original connector owns the refuelling of GSX while eBrief drives it.
//! It creates a job, asks GSX to refuel the aircraft, follows the state of
//! the service of GSX and reports the state of the job to the frontend.
//!
//! The port keeps the same contract of the routes: the same answers, the
//! same codes of failure and the same state of the job.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde_json::{json, Value};

/// The phases in which the job may still be aborted.
///
/// The original refuses the abort when the job moved to another stage.
const ABORTABLE_PHASES: &[&str] = &[
    "preparing_gsx",
    "requesting_gsx",
    "requesting_gsx_websocket_recovery",
    "truck_enroute",
    "abort_failed",
];

/// The order of the refuelling that the frontend asks for.
#[derive(Debug, Clone)]
pub struct FuelOrder {
    /// The amount of fuel that the aircraft shall have.
    pub target_fuel_kg: f64,
    /// The amount that the operator ordered.
    pub ordered_fuel_value: f64,
    /// The unit of the ordered amount.
    pub ordered_fuel_units: String,
    /// Whether GSX fills the tanks with its own fuel system.
    pub gsx_controls_fuel_to_full: bool,
    /// The route of the fuel adapter of the aircraft.
    pub gsx_final_fuel_route: String,
    /// The rate at which GSX refuels the aircraft.
    pub gsx_refuel_rate_kg_per_minute: f64,
    /// The amount of fuel that the aircraft had when the order started.
    pub start_fuel_kg: f64,
    /// The identifier of the request of the frontend.
    pub request_id: String,
    /// The unit that the manual refuelling of PMDG uses.
    pub pmdg_manual_fuel_units: String,
    /// Whether the passengers and the cargo load with the fuel.
    pub load_passengers_cargo: bool,
    /// The number of the passengers.
    pub passenger_count: i64,
    /// The weight of one passenger.
    pub passenger_weight_kg: f64,
    /// The weight of the cargo.
    pub cargo_kg: f64,
    /// The weight of the payload that the operator wants.
    pub target_payload_kg: f64,
    /// The weight of the zero fuel weight that the operator wants.
    pub planned_zfw_kg: f64,
    /// The airport of the departure.
    pub origin_icao: String,
    /// The airport of the arrival.
    pub destination_icao: String,
    /// The number of the flight.
    pub flight_number: String,
}

/// The failure of an order of the refuelling.
#[derive(Debug, Clone)]
pub struct OrderError {
    /// The status of the answer.
    pub status: u16,
    /// The code of the failure.
    pub error: String,
    /// The message of the failure.
    pub detail: String,
}

impl OrderError {
    /// The failure of an order without a source of eBrief.
    pub fn ebrief_source_required() -> Self {
        Self {
            status: 403,
            error: "ebrief_source_required".to_owned(),
            detail: "Only eBrief can create an eBrief-owned GSX order.".to_owned(),
        }
    }

    /// The failure of an order without an amount of fuel.
    pub fn missing_or_invalid_fuel() -> Self {
        Self {
            status: 400,
            error: "missing_or_invalid_fuel".to_owned(),
            detail: "Send targetFuelKg or totalKg with a value of 0 or greater.".to_owned(),
        }
    }

    /// The failure of an order with an ordered amount that GSX cannot use.
    pub fn invalid_ordered_fuel() -> Self {
        Self {
            status: 400,
            error: "invalid_ordered_fuel".to_owned(),
            detail: "Send orderedFuelValue with orderedFuelUnits set to KG or LBS.".to_owned(),
        }
    }

    /// The failure of an order while another order runs.
    pub fn job_active() -> Self {
        Self {
            status: 200,
            error: "efbx_job_active".to_owned(),
            detail: "An eBrief GSX order is already active.".to_owned(),
        }
    }
}

/// The state of the job of the refuelling.
///
/// The original keeps the state of the job in a static field and copies it
/// into the answer of the route of the state.
#[derive(Debug, Clone)]
pub struct FuelJob {
    /// The identifier of the job.
    pub job_id: String,
    /// Whether the job runs.
    pub active: bool,
    /// The amount of fuel that the aircraft shall have.
    pub target_fuel_kg: f64,
    /// The amount that the operator ordered.
    ///
    /// The original keeps the amount that the operator ordered in the state
    /// of the job, because the loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub ordered_fuel_value: f64,
    /// The unit of the ordered amount.
    ///
    /// The original keeps the unit in the state of the job, because the
    /// loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub ordered_fuel_units: String,
    /// The unit that the manual refuelling of PMDG uses.
    ///
    /// The original keeps the unit in the state of the job, because the
    /// adapter of the PMDG 737 reads it.
    #[allow(dead_code)]
    pub pmdg_manual_fuel_units: String,
    /// The weight of one passenger.
    ///
    /// The original keeps the weight in the state of the job, because the
    /// loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub passenger_weight_kg: f64,
    /// The airport of the departure.
    ///
    /// The original keeps the airport in the state of the job, because the
    /// loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub origin_icao: String,
    /// The airport of the arrival.
    ///
    /// The original keeps the airport in the state of the job, because the
    /// loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub destination_icao: String,
    /// The number of the flight.
    ///
    /// The original keeps the number in the state of the job, because the
    /// loadsheet machinery of the boarding reads it.
    #[allow(dead_code)]
    pub flight_number: String,
    /// Whether GSX fills the tanks with its own fuel system.
    pub gsx_controls_fuel_to_full: bool,
    /// Whether the operator asked for the full tanks.
    pub gsx_full_fuel_selected: bool,
    /// The route of the fuel adapter of the aircraft.
    ///
    /// The original keeps the route in the state of the job, because the
    /// adapter of the PMDG 737 reads it.
    pub gsx_final_fuel_route: String,
    /// The rate at which GSX refuels the aircraft.
    ///
    /// The original keeps the rate in the state of the job, because it
    /// computes the time of the refuelling from it.
    pub gsx_refuel_rate_kg_per_minute: f64,
    /// The amount of fuel that the aircraft had when the order started.
    pub start_fuel_kg: f64,
    /// The identifier of the request of the frontend.
    pub request_id: String,
    /// The phase of the job.
    pub phase: String,
    /// The message of the phase.
    pub status_text: String,
    /// The message of the failure.
    pub error: String,
    /// Whether the passengers and the cargo load with the fuel.
    pub load_passengers_cargo: bool,
    /// The number of the passengers.
    pub passenger_count: i64,
    /// The weight of the cargo.
    pub cargo_kg: f64,
    /// The weight of the payload that the operator wants.
    pub target_payload_kg: f64,
    /// The weight of the zero fuel weight that the operator wants.
    pub planned_zfw_kg: f64,
    /// The phase of the boarding.
    pub boarding_phase: String,
    /// The message of the phase of the boarding.
    pub boarding_status_text: String,
    /// The failure of the boarding.
    pub boarding_error: String,
    /// Whether the operator asked for the boarding.
    pub boarding_requested: bool,
    /// Whether eBrief owns the refuelling of GSX.
    pub ebrief_refueling_owned: bool,
    /// Whether eBrief owns the boarding of GSX.
    pub ebrief_boarding_owned: bool,
    /// Whether eBrief cannot tell whether it owns the refuelling.
    pub ebrief_fuel_request_uncertain: bool,
    /// The phase of the payload.
    pub payload_phase: String,
    /// The message of the phase of the payload.
    pub payload_status_text: String,
    /// The failure of the payload.
    pub payload_error: String,
    /// The weight of the payload that the aircraft carries.
    pub payload_loaded_kg: f64,
    /// The number of the passengers that the aircraft carries.
    pub payload_passengers_loaded: i64,
    /// Whether the refuelling of GSX was started.
    pub fuel_set_triggered: bool,
    /// Whether the operator chose the custom refuelling of the menu of GSX.
    pub custom_fuel_menu_selected: bool,
    /// Whether the operator asked to end the refuelling at once.
    pub user_fuel_complete_now: bool,
    /// Whether the fuel of the aircraft was filled at once.
    pub instant_fuel_completed: bool,
    /// Whether the completion of GSX was started.
    pub completion_triggered: bool,
    /// Whether the operator asked for the completion at once.
    pub complete_now_pressed: bool,
    /// Whether the frontend shows the order screen again.
    pub reset_to_order_screen: bool,
    /// The title of the menu of GSX.
    pub menu_title: String,
    /// The entries of the menu of GSX.
    pub menu_entries: Vec<String>,
    /// The time of the creation of the job.
    pub created_utc: String,
    /// The time of the last change of the job.
    pub updated_utc: String,
}

impl FuelJob {
    /// The answer of the route of the state.
    ///
    /// The original names the fields of the answer after the fields of its
    /// structure.
    pub fn status_payload(&self) -> Value {
        json!({
            "success": self.error.trim().is_empty(),
            "active": self.active,
            "jobId": self.job_id,
            "targetFuelKg": self.target_fuel_kg,
            "gsxControlsFuel": self.gsx_controls_fuel_to_full,
            "targetFuelPercent": if self.gsx_controls_fuel_to_full { json!(100) } else { Value::Null },
            "gsxFullFuelSelected": self.gsx_full_fuel_selected,
            "startFuelKg": self.start_fuel_kg,
            "request_id": self.request_id,
            "phase": self.phase,
            "statusText": self.status_text,
            "error": self.error,
            "loadPassengersCargo": self.load_passengers_cargo,
            "passengerCount": if self.passenger_count >= 0 { json!(self.passenger_count) } else { Value::Null },
            "cargoKg": if self.cargo_kg >= 0.0 { json!(self.cargo_kg) } else { Value::Null },
            "targetPayloadKg": if self.target_payload_kg >= 0.0 { json!(self.target_payload_kg) } else { Value::Null },
            "plannedZfwKg": if self.planned_zfw_kg >= 0.0 { json!(self.planned_zfw_kg) } else { Value::Null },
            "boardingPhase": self.boarding_phase,
            "boardingStatusText": self.boarding_status_text,
            "boardingError": self.boarding_error,
            "boardingRequested": self.boarding_requested,
            "owner": "eBrief",
            "ownedServices": {
                "refueling": self.ebrief_refueling_owned,
                "boarding": self.ebrief_boarding_owned,
            },
            "ownershipUncertain": self.ebrief_fuel_request_uncertain,
            "payloadPhase": self.payload_phase,
            "payloadStatusText": self.payload_status_text,
            "payloadError": self.payload_error,
            "payloadLoadedKg": self.payload_loaded_kg,
            "passengersLoaded": self.payload_passengers_loaded,
            "fuelSetTriggered": self.fuel_set_triggered,
            "completionTriggered": self.completion_triggered,
            "completeNowPressed": self.complete_now_pressed,
            "resetToOrderScreen": self.reset_to_order_screen || self.phase == "connection_lost",
            "menuTitle": self.menu_title,
            "menuEntries": self.menu_entries,
            "createdUtc": self.created_utc,
            "updatedUtc": self.updated_utc,
        })
    }
}

/// The store of the job of the refuelling.
///
/// The original keeps the job in a static field and guards it with a lock.
#[derive(Clone, Default)]
pub struct FuelJobStore {
    inner: Arc<Inner>,
}

/// The state that the store shares between its tasks.
#[derive(Default)]
struct Inner {
    /// The job that runs.
    job: RwLock<Option<FuelJob>>,
    /// Whether the worker of the job shall stop.
    cancel: AtomicBool,
}

impl FuelJobStore {
    /// Builds a store without a job.
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer of the route of the state.
    ///
    /// The original answers with an idle state when no job runs.
    pub fn status_payload(&self) -> Value {
        match self.job() {
            Some(job) => job.status_payload(),
            None => json!({
                "success": true,
                "active": false,
                "phase": "idle",
                "statusText": "",
                "menuEntries": []
            }),
        }
    }

    /// The job that runs.
    pub fn job(&self) -> Option<FuelJob> {
        self.inner.job.read().ok().and_then(|job| job.clone())
    }

    /// Whether a job runs.
    pub fn has_active_job(&self) -> bool {
        self.job().map(|job| job.active).unwrap_or(false)
    }

    /// Stores a job.
    pub fn store(&self, job: FuelJob) {
        if let Ok(mut slot) = self.inner.job.write() {
            *slot = Some(job);
        }
    }

    /// Changes the job that runs.
    pub fn update(&self, change: impl FnOnce(&mut FuelJob)) {
        if let Ok(mut slot) = self.inner.job.write() {
            if let Some(job) = slot.as_mut() {
                change(job);
                job.updated_utc = now_utc();
            }
        }
    }

    /// Asks the worker of the job to stop.
    pub fn request_cancel(&self) {
        self.inner.cancel.store(true, Ordering::Relaxed);
    }

    /// Whether the worker of the job shall stop.
    pub fn cancel_requested(&self) -> bool {
        self.inner.cancel.load(Ordering::Relaxed)
    }

    /// Starts a job.
    ///
    /// The original refuses a second job while the first one runs.
    pub fn start(&self, order: FuelOrder) -> Result<FuelJob, OrderError> {
        if self.has_active_job() {
            return Err(OrderError::job_active());
        }
        self.inner.cancel.store(false, Ordering::Relaxed);
        let now = now_utc();
        let job = FuelJob {
            job_id: new_job_id(),
            active: true,
            target_fuel_kg: round_one(order.target_fuel_kg),
            ordered_fuel_value: order.ordered_fuel_value,
            ordered_fuel_units: order.ordered_fuel_units.clone(),
            pmdg_manual_fuel_units: order.pmdg_manual_fuel_units.clone(),
            passenger_weight_kg: order.passenger_weight_kg,
            origin_icao: order.origin_icao.clone(),
            destination_icao: order.destination_icao.clone(),
            flight_number: order.flight_number.clone(),
            gsx_controls_fuel_to_full: order.gsx_controls_fuel_to_full,
            gsx_full_fuel_selected: false,
            gsx_final_fuel_route: order.gsx_final_fuel_route.clone(),
            gsx_refuel_rate_kg_per_minute: order.gsx_refuel_rate_kg_per_minute,
            start_fuel_kg: round_one(order.start_fuel_kg),
            request_id: order.request_id,
            phase: "preparing_gsx".to_owned(),
            status_text: if order.gsx_controls_fuel_to_full {
                "Preparing GSX-controlled A350 refuelling to 100%".to_owned()
            } else {
                "Preparing GSX custom refuelling".to_owned()
            },
            error: String::new(),
            load_passengers_cargo: order.load_passengers_cargo,
            passenger_count: order.passenger_count,
            cargo_kg: round_one(order.cargo_kg),
            target_payload_kg: round_one(order.target_payload_kg),
            planned_zfw_kg: round_one(order.planned_zfw_kg),
            boarding_phase: if order.load_passengers_cargo {
                "preparing".to_owned()
            } else {
                "skipped".to_owned()
            },
            boarding_status_text: if order.load_passengers_cargo {
                "Preparing GSX boarding".to_owned()
            } else {
                String::new()
            },
            boarding_error: String::new(),
            boarding_requested: false,
            ebrief_refueling_owned: false,
            ebrief_boarding_owned: false,
            ebrief_fuel_request_uncertain: false,
            payload_phase: if order.load_passengers_cargo {
                "preparing".to_owned()
            } else {
                "skipped".to_owned()
            },
            payload_status_text: if order.load_passengers_cargo {
                "Preparing aircraft payload loading".to_owned()
            } else {
                String::new()
            },
            payload_error: String::new(),
            payload_loaded_kg: 0.0,
            payload_passengers_loaded: 0,
            fuel_set_triggered: false,
            custom_fuel_menu_selected: false,
            user_fuel_complete_now: false,
            instant_fuel_completed: false,
            completion_triggered: false,
            complete_now_pressed: false,
            reset_to_order_screen: false,
            menu_title: String::new(),
            menu_entries: Vec::new(),
            created_utc: now.clone(),
            updated_utc: now,
        };
        self.store(job.clone());
        Ok(job)
    }
}

/// Reads the order of the refuelling from the body of the request.
///
/// The original reads the fields of the body in the same order and falls
/// back to the next name when a field is missing.
pub fn read_order(body: &Value) -> Result<FuelOrder, OrderError> {
    let source = body
        .get("requestSource")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if source != "eBrief" {
        return Err(OrderError::ebrief_source_required());
    }

    let target_fuel_kg = first_number(
        body,
        &["targetFuelKg", "totalKg", "totalFuelKg", "finalFuelKg"],
    )
    .unwrap_or(-1.0);
    if !target_fuel_kg.is_finite() || target_fuel_kg < 0.0 {
        return Err(OrderError::missing_or_invalid_fuel());
    }

    let ordered_fuel_value = body
        .get("orderedFuelValue")
        .and_then(Value::as_f64)
        .unwrap_or(target_fuel_kg);
    let mut ordered_fuel_units = body
        .get("orderedFuelUnits")
        .and_then(Value::as_str)
        .unwrap_or("KG")
        .trim()
        .to_ascii_uppercase();
    if ordered_fuel_units == "KGS" {
        ordered_fuel_units = "KG".to_owned();
    }
    if ordered_fuel_units == "LB" {
        ordered_fuel_units = "LBS".to_owned();
    }
    let invalid_ordered = !ordered_fuel_value.is_finite()
        || ordered_fuel_value < 0.0
        || !matches!(ordered_fuel_units.as_str(), "KG" | "LBS");
    if invalid_ordered {
        return Err(OrderError::invalid_ordered_fuel());
    }

    let manual_units = body
        .get("pmdgManualFuelUnits")
        .or_else(|| body.get("PmdgManualFuelUnits"))
        .or_else(|| body.get("manualFuelUnits"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let pmdg_manual_fuel_units = match manual_units.as_str() {
        "KG" | "KGS" => "KG",
        "LB" | "LBS" => "LBS",
        _ => "",
    }
    .to_owned();

    let load_passengers_cargo = body
        .get("loadPassengersCargo")
        .or_else(|| body.get("load_passengers_cargo"))
        .or_else(|| body.get("loadPax"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(FuelOrder {
        target_fuel_kg,
        ordered_fuel_value,
        ordered_fuel_units,
        gsx_controls_fuel_to_full: false,
        gsx_final_fuel_route: String::new(),
        gsx_refuel_rate_kg_per_minute: 0.0,
        start_fuel_kg: 0.0,
        request_id: read_request_id(body),
        pmdg_manual_fuel_units,
        load_passengers_cargo,
        passenger_count: body
            .get("passengerCount")
            .and_then(Value::as_i64)
            .unwrap_or(-1),
        passenger_weight_kg: first_number(
            body,
            &[
                "passengerWeightPerPersonKg",
                "paxWeightPerPersonKg",
                "passengerWeightKg",
            ],
        )
        .unwrap_or(-1.0),
        cargo_kg: body.get("cargoKg").and_then(Value::as_f64).unwrap_or(-1.0),
        target_payload_kg: body
            .get("targetPayloadKg")
            .and_then(Value::as_f64)
            .unwrap_or(-1.0),
        planned_zfw_kg: first_number(body, &["plannedZfwKg", "zfwKg"]).unwrap_or(-1.0),
        origin_icao: body
            .get("originIcao")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase(),
        destination_icao: body
            .get("destinationIcao")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase(),
        flight_number: body
            .get("flightNumber")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned(),
    })
}

/// The identifier of the request of the refuelling.
///
/// The original reads the identifier of the request from the body and falls
/// back to the identifier of the SimBrief request. It keeps at most 256
/// characters.
fn read_request_id(body: &Value) -> String {
    for key in [
        "request_id",
        "requestId",
        "RequestId",
        "simbriefRequestId",
        "SimBriefRequestId",
    ] {
        if let Some(value) = body.get(key).and_then(Value::as_str) {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            return value.chars().take(256).collect();
        }
    }
    String::new()
}

/// The first number of the body that names it.
///
/// The original reads the names of the fields in the order of the fallback.
fn first_number(body: &Value, names: &[&str]) -> Option<f64> {
    names
        .iter()
        .find_map(|name| body.get(*name).and_then(Value::as_f64))
}

/// Rounds a weight to one decimal, like the original.
fn round_one(value: f64) -> f64 {
    if !value.is_finite() {
        return -1.0;
    }
    (value * 10.0).round() / 10.0
}

/// The identifier of a job.
///
/// The original uses a GUID without dashes.
fn new_job_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return format!("{:016x}", std::process::id());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    hex
}

/// The current time in the round-trip format of the original.
fn now_utc() -> String {
    crate::utc::format_utc(Some(std::time::SystemTime::now())).unwrap_or_default()
}

/// The phase of the job that the worker of the refuelling writes.
pub fn update_phase(store: &FuelJobStore, phase: &str, status: &str) {
    store.update(|job| {
        job.phase = phase.to_owned();
        job.status_text = status.to_owned();
    });
}

/// Whether the job may still be aborted.
pub fn abort_available(job: &FuelJob) -> bool {
    job.active && ABORTABLE_PHASES.contains(&job.phase.as_str())
}

/// Normalises a text of GSX.
///
/// The original replaces every run of whitespace with one space, trims the
/// text and writes it in lower case before it compares it.
pub fn normalise_fuel_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The service of the refuelling in the state of GSX.
///
/// The original reads the service from the state of the session, from the
/// state of the snapshot and from the list of the services.
pub fn refueling_service(state: &Value) -> Option<Value> {
    if let Some(direct) = state
        .get("Refueling")
        .or_else(|| state.get("refueling"))
        .filter(|value| value.is_object())
    {
        return Some(direct.clone());
    }
    let snapshot = state
        .get("Snapshot")
        .or_else(|| state.get("snapshot"))
        .unwrap_or(state);
    if let Some(direct) = snapshot
        .get("Refueling")
        .or_else(|| snapshot.get("refueling"))
        .filter(|value| value.is_object())
    {
        return Some(direct.clone());
    }
    let services = snapshot
        .get("services")
        .or_else(|| snapshot.get("Services"))
        .and_then(Value::as_array)?;
    services
        .iter()
        .find(|service| {
            service
                .get("id")
                .or_else(|| service.get("Id"))
                .and_then(Value::as_str)
                .is_some_and(|id| id.eq_ignore_ascii_case("Refueling"))
        })
        .cloned()
}

/// The entries of the menu of GSX.
///
/// The original reads the entries only when the menu of GSX is shown.
pub fn menu_entries(state: &Value) -> Vec<String> {
    if !menu_shown(state) {
        return Vec::new();
    }
    let menu = state.get("Menu").or_else(|| state.get("menu")).or_else(|| {
        state
            .get("Snapshot")
            .or_else(|| state.get("snapshot"))
            .and_then(|snapshot| snapshot.get("Menu").or_else(|| snapshot.get("menu")))
    });
    let Some(menu) = menu else {
        return Vec::new();
    };
    let entries = menu
        .get("entries")
        .or_else(|| menu.get("Entries"))
        .and_then(Value::as_array);
    match entries {
        Some(entries) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
            .collect(),
        None => Vec::new(),
    }
}

/// Whether the menu of GSX is shown.
pub fn menu_shown(state: &Value) -> bool {
    let snapshot = state.get("Snapshot").or_else(|| state.get("snapshot"));
    state
        .get("MenuShown")
        .or_else(|| state.get("menuShown"))
        .or_else(|| {
            snapshot.and_then(|snapshot| {
                snapshot
                    .get("MenuShown")
                    .or_else(|| snapshot.get("menuShown"))
            })
        })
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The title of the menu of GSX.
///
/// The original reads the title only when the menu of GSX is shown.
pub fn menu_title(state: &Value) -> String {
    if !menu_shown(state) {
        return String::new();
    }
    let menu = state.get("Menu").or_else(|| state.get("menu")).or_else(|| {
        state
            .get("Snapshot")
            .or_else(|| state.get("snapshot"))
            .and_then(|snapshot| snapshot.get("Menu").or_else(|| snapshot.get("menu")))
    });
    let Some(menu) = menu else {
        return String::new();
    };
    match menu.get("title").or_else(|| menu.get("Title")) {
        Some(Value::String(title)) => title.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Whether GSX asks eBrief to fill the tanks of the aircraft.
///
/// The original looks for the text that tells GSX that it waits for the
/// amount of fuel to change. The text of GSX knows two spellings of it, so
/// the port knows them too.
pub fn wants_aircraft_fuel(detail_phase: &str, status_text: &str) -> bool {
    let quantity = "waiting for fuel quantity to change";
    let quanity = "waiting for fuel quanity to change";
    detail_phase.contains(quantity)
        || detail_phase.contains(quanity)
        || status_text.contains(quantity)
        || status_text.contains(quanity)
}

/// The first line of a text of GSX.
///
/// The original shows only the first line of the message of GSX.
pub fn first_status_line(text: &str) -> String {
    text.split('\n')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Reads a value of a path of the state of GSX.
///
/// The original reads the values of the state of GSX with a path of the
/// names of its fields.
pub fn read_path<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut current = root;
    for key in keys {
        let object = current.as_object()?;
        current = object.get(*key)?;
    }
    if current.is_null() {
        None
    } else {
        Some(current)
    }
}

/// The place of an entry of the menu of GSX.
///
/// The original looks for the first entry whose text contains the text that
/// it searches for.
pub fn find_menu_entry_index(entries: &[String], search_text: &str) -> Option<usize> {
    let needle = normalise_fuel_text(search_text);
    if needle.trim().is_empty() {
        return None;
    }
    entries
        .iter()
        .position(|entry| normalise_fuel_text(entry).contains(&needle))
}

/// The place of the service of the refuelling in the menu of GSX.
///
/// The original looks for the entry that names the refuelling and that does
/// not ask for the refuelling and does not offer to end it.
#[cfg(test)]
fn find_active_refueling_entry(entries: &[String]) -> Option<usize> {
    entries.iter().position(|entry| {
        let label = normalise_fuel_text(entry);
        let names_the_service = label.contains("refuel") || label.contains("fuel truck");
        let starts_the_service = label.contains("request") || label.contains("start refuel");
        let ends_the_service = label.contains("abort") || label.contains("complete");
        names_the_service && !starts_the_service && !ends_the_service
    })
}

#[cfg(test)]
mod tests {
    use super::{find_active_refueling_entry, read_order, FuelJobStore};
    use serde_json::json;

    #[test]
    fn finds_the_service_of_the_refuelling_in_the_menu() {
        let entries = vec![
            "Deboarding".to_owned(),
            "Refueling".to_owned(),
            "Abort".to_owned(),
        ];
        assert_eq!(find_active_refueling_entry(&entries), Some(1));
    }

    #[test]
    fn refuses_an_order_of_another_source() {
        let error = read_order(&json!({ "requestSource": "other" })).unwrap_err();
        assert_eq!(error.status, 403);
        assert_eq!(error.error, "ebrief_source_required");
    }

    #[test]
    fn refuses_an_order_without_an_amount_of_fuel() {
        let error = read_order(&json!({ "requestSource": "eBrief" })).unwrap_err();
        assert_eq!(error.status, 400);
        assert_eq!(error.error, "missing_or_invalid_fuel");
    }

    #[test]
    fn refuses_an_order_with_an_unknown_unit() {
        let error = read_order(&json!({
            "requestSource": "eBrief",
            "targetFuelKg": 1000.0,
            "orderedFuelValue": 1000.0,
            "orderedFuelUnits": "gal"
        }))
        .unwrap_err();
        assert_eq!(error.error, "invalid_ordered_fuel");
    }

    #[test]
    fn reads_the_amount_of_fuel_of_every_name() {
        let order = read_order(&json!({
            "requestSource": "eBrief",
            "totalKg": 1200.0
        }))
        .expect("the order");
        assert_eq!(order.target_fuel_kg, 1200.0);
        assert_eq!(order.ordered_fuel_units, "KG");
        assert_eq!(order.ordered_fuel_value, 1200.0);
    }

    #[test]
    fn refuses_a_second_job() {
        let store = FuelJobStore::new();
        let order = read_order(&json!({
            "requestSource": "eBrief",
            "targetFuelKg": 1200.0
        }))
        .expect("the order");
        store.start(order.clone()).expect("the first job");
        let error = store.start(order).unwrap_err();
        assert_eq!(error.error, "efbx_job_active");
    }

    #[test]
    fn answers_with_an_idle_state_when_no_job_runs() {
        let store = FuelJobStore::new();
        let payload = store.status_payload();
        assert_eq!(payload["success"], json!(true));
        assert_eq!(payload["active"], json!(false));
        assert_eq!(payload["phase"], json!("idle"));
        assert_eq!(payload["menuEntries"], json!([]));
    }

    #[test]
    fn names_the_fields_of_the_state_after_the_original() {
        let store = FuelJobStore::new();
        let order = read_order(&json!({
            "requestSource": "eBrief",
            "targetFuelKg": 1200.0,
            "loadPassengersCargo": true,
            "passengerCount": 4
        }))
        .expect("the order");
        store.start(order).expect("the job");
        let payload = store.status_payload();
        assert_eq!(payload["owner"], json!("eBrief"));
        assert_eq!(payload["targetFuelKg"], json!(1200.0));
        assert_eq!(payload["passengerCount"], json!(4));
        assert_eq!(payload["ownedServices"]["refueling"], json!(false));
        assert_eq!(payload["phase"], json!("preparing_gsx"));
    }
}
