//! The adapters of the fuel of the aircraft.
//!
//! The original connector answers the order of the fuel with the adapter
//! that belongs to the route of the fuel of the loaded aircraft. The port
//! keeps the same dispatch:
//!
//! - the BlueBird 757 writes the total fuel into a local variable,
//! - the iniBuilds aircraft send an event of the simulator,
//! - the iniBuilds A380 and the iniBuilds A220 write a message into the
//!   CommBus of the simulator,
//! - the FlyByWire aircraft write the local variables of their electronic
//!   flight bag,
//! - the FS Labs aircraft write their fuel through the service that runs on
//!   the loopback interface,
//! - the Fenix aircraft write their fuel through the GraphQL service of the
//!   simulator of the aircraft,
//! - the PMDG aircraft drive the CDU of the aircraft itself.
//!
//! The TFDi MD-11 writes its fuel through the electronic flight bag of the
//! aircraft. The port speaks the protocol of the MD-11, because it only needs
//! the local variables of the aircraft and the readback of the register of
//! the fuel. The port drives the CDU of the PMDG aircraft the same way the
//! original does: it reads the screen of the CDU over the client data of the
//! simulator and it presses the keys of the CDU with the events of the
//! connector.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;

use openefb_simconnect::transport::CommBusBroadcast;
use serde_json::{json, Value};

use crate::aircraft_ops::{AircraftOps, FuelTankStatus};
use crate::fuel_core::FuelDeliverySelection;
use crate::pmdg_cdu::{
    self, PMDG_737_DISPLAY_NAME, PMDG_737_OPTIONS_FILE, PMDG_737_ROUTE, PMDG_777_DISPLAY_NAME,
    PMDG_777_OPTIONS_FILE, PMDG_777_ROUTE,
};
use crate::sim_state::round_to_even;

use super::fuel_api::{failure_value, FuelFailure};
use super::AppState;

/// The route of the fuel of the BlueBird 757.
pub(crate) const BBS_757_FUEL_ROUTE: &str = "bbs_757_setfuel";

/// The route of the fuel of the iniBuilds aircraft.
pub(crate) const INIBUILDS_FUEL_ROUTE: &str = "inibuilds_setfuel";

/// The route of the fuel of the iniBuilds A380.
pub(crate) const INIBUILDS_A380_FUEL_ROUTE: &str = "inibuilds_a380_commbus";

/// The route of the fuel of the iniBuilds A220.
pub(crate) const INIBUILDS_A220_FUEL_ROUTE: &str = "inibuilds_a220_commbus";

/// The route of the fuel of the FlyByWire A32NX.
pub(crate) const FBW_A32NX_FUEL_ROUTE: &str = "flybywire_a32nx";

/// The route of the fuel of the FlyByWire A380X.
pub(crate) const FBW_A380X_FUEL_ROUTE: &str = "flybywire_a380x";

/// The route of the fuel of the FS Labs aircraft.
pub(crate) const FSLABS_FUEL_ROUTE: &str = "fslabs_setfuel";

/// The route of the fuel of the Fenix aircraft.
pub(crate) const FENIX_FUEL_ROUTE: &str = "fenix_graphql";

/// The route of the fuel of the PMDG 737.
pub(crate) const PMDG_737_FUEL_ROUTE: &str = "pmdg_737";

/// The route of the fuel of the PMDG 777.
pub(crate) const PMDG_777_FUEL_ROUTE: &str = "pmdg_777";

/// The route of the fuel of the TFDi MD-11.
pub(crate) const TFDI_MD11_FUEL_ROUTE: &str = "tfdi_md11";

/// The variable that holds the total fuel of the BlueBird 757.
const BBS_757_TOTAL_FUEL_VARIABLE: &str = "L:BBS_EFBX_SET_TOTAL_FUEL_LBS";

/// The event of the connector that the iniBuilds aircraft listens to.
///
/// The original keeps the events of the connector in an enumeration and the
/// event of the fuel of the iniBuilds aircraft is the second one.
const INIB_SET_FUEL_EVENT: u32 = 1;

/// The name of the event of the iniBuilds aircraft.
const INIB_SET_FUEL_NAME: &str = "INIB.SET_FUEL";

/// The group of the events of the iniBuilds aircraft.
const INI_EVENTS_GROUP: u32 = 0;

/// The event of the CommBus that the iniBuilds A380 listens to.
///
/// The original sends the fuel of the iniBuilds A380 into the CommBus of the
/// simulator with this name.
const INIB_A380_REFUEL_EVENT: &str = "RefuelEvent";

/// The event of the CommBus that the iniBuilds A220 listens to.
///
/// The original sends the fuel of the iniBuilds A220 into the CommBus of the
/// simulator with this name.
const INIB_A220_FUEL_EVENT: &str = "FuelEvent";

/// The size of the payload of the fuel of the iniBuilds A220.
///
/// The original marshals the payload into a structure of thirty-two bytes,
/// because the gauge of the aircraft expects a fixed size.
const INIB_A220_PAYLOAD_SIZE: usize = 32;

/// The number of pounds in one kilogram.
pub(crate) const POUNDS_PER_KILOGRAM: f64 = 2.204_622_621_85;

/// The register of the fuel of the electronic flight bag of the TFDi MD-11.
///
/// The original writes the amount of the fuel of the aircraft into this
/// register and reads it back, before it writes the tanks of the aircraft.
const TFDI_MD11_FUEL_REGISTER: &str = "L:MD11_EFB_PAYLOAD_FUEL";

/// The option of the extended range of the TFDi MD-11.
///
/// The original reads this option, before it spreads the fuel of the
/// aircraft over its tanks.
const TFDI_MD11_ER_OPTION: &str = "L:MD11_OPT_ER";

/// The local variables of the tanks of the TFDi MD-11.
///
/// The original writes the tanks of the aircraft in this order.
const TFDI_MD11_TANK_VARIABLES: [&str; 8] = [
    "L:MD11_EXTCTL_FUEL_TANK1",
    "L:MD11_EXTCTL_FUEL_TANK3",
    "L:MD11_EXTCTL_FUEL_TANK2",
    "L:MD11_EXTCTL_FUEL_AUXUPR",
    "L:MD11_EXTCTL_FUEL_AUXLWR",
    "L:MD11_EXTCTL_FUEL_TAIL",
    "L:MD11_EXTCTL_FUEL_FWDAUXL",
    "L:MD11_EXTCTL_FUEL_FWDAUXR",
];

/// The kilograms of the fuel in one US gallon.
///
/// The original converts the amount of the fuel with this number.
const KILOGRAMS_PER_US_GALLON: f64 = 3.028_328;

/// The tolerance of the readback of the register of the fuel, in pounds.
const TFDI_MD11_READBACK_TOLERANCE_LB: f64 = 50.0;

/// The number of attempts to write the register of the fuel.
const TFDI_MD11_READBACK_ATTEMPTS: usize = 3;

/// The number of litres in one US gallon.
const LITRES_PER_US_GALLON: f64 = 3.785_41;

/// The density of the fuel of the aircraft in kilograms per litre.
const KILOGRAMS_PER_LITRE: f64 = 0.8;

/// The capacity of the outer tanks of the FlyByWire A32NX in US gallons.
///
/// The original falls back to these amounts when the simulator does not
/// report the capacity of the tanks.
const FBW_OUTER_TANK_FALLBACK_GALLONS: f64 = 228.0;

/// The capacity of the main tanks of the FlyByWire A32NX in US gallons.
const FBW_INNER_TANK_FALLBACK_GALLONS: f64 = 1816.0;

/// The capacity of the centre tank of the FlyByWire A32NX in US gallons.
const FBW_CENTER_TANK_FALLBACK_GALLONS: f64 = 2179.0;

/// The largest amount of fuel of the FlyByWire A380X in kilograms.
const FBW_A380X_MAX_FUEL_KG: f64 = 259_471.0;

/// The largest amount of fuel that the slider of the electronic flight bag of
/// the FlyByWire A380X accepts in kilograms.
const FBW_A380X_SLIDER_LIMIT_KG: f64 = 220_000.0;

/// The local variables of the fuel of the FlyByWire A32NX.
const FBW_A32NX_FUEL_VARIABLES: [&str; 10] = [
    "L:A32NX_FUEL_DESIRED",
    "L:A32NX_FUEL_TOTAL_DESIRED",
    "L:A32NX_FUEL_DESIRED_PERCENT",
    "L:A32NX_FUEL_LEFT_AUX_DESIRED",
    "L:A32NX_FUEL_RIGHT_AUX_DESIRED",
    "L:A32NX_FUEL_LEFT_MAIN_DESIRED",
    "L:A32NX_FUEL_RIGHT_MAIN_DESIRED",
    "L:A32NX_FUEL_CENTER_DESIRED",
    "L:A32NX_EFB_REFUEL_RATE_SETTING",
    "L:A32NX_REFUEL_STARTED_BY_USR",
];

/// The local variables of the fuel of the FlyByWire A380X.
const FBW_A380X_FUEL_VARIABLES: [&str; 5] = [
    "L:A32NX_FUEL_DESIRED",
    "L:A32NX_FUEL_TOTAL_DESIRED",
    "L:A32NX_FUEL_DESIRED_PERCENT",
    "L:A32NX_EFB_REFUEL_RATE_SETTING",
    "L:A32NX_REFUEL_STARTED_BY_USR",
];

/// The description of the adapter of the total fuel target.
///
/// The original names the adapter, the transport that it uses and the event
/// of the aircraft in the answer of the order of the fuel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TotalTargetAdapter {
    /// The name of the adapter.
    pub strategy: &'static str,
    /// The transport that the adapter uses.
    pub transport: &'static str,
    /// The event or the variable of the aircraft.
    pub event_name: &'static str,
}

/// The adapter of the total fuel target of a route.
pub(crate) fn total_target_adapter(route: &str) -> Option<TotalTargetAdapter> {
    match route {
        BBS_757_FUEL_ROUTE => Some(TotalTargetAdapter {
            strategy: "bbs757TotalFuelLvar",
            transport: "SimConnect LVAR",
            event_name: "BBS_EFBX_SET_TOTAL_FUEL_LBS",
        }),
        INIBUILDS_FUEL_ROUTE => Some(TotalTargetAdapter {
            strategy: "iniBuildsSetFuelEvent",
            transport: "SimConnect client event",
            event_name: "INIB.SET_FUEL",
        }),
        INIBUILDS_A380_FUEL_ROUTE => Some(TotalTargetAdapter {
            strategy: "iniBuildsA380CommBusRefuelEvent",
            transport: "CommBus",
            event_name: "RefuelEvent",
        }),
        INIBUILDS_A220_FUEL_ROUTE => Some(TotalTargetAdapter {
            strategy: "iniBuildsA220CommBusFuelEvent",
            transport: "CommBus",
            event_name: "FuelEvent",
        }),
        _ => None,
    }
}

/// Writes the fuel of the TFDi MD-11.
///
/// The original writes the register of the fuel of the electronic flight bag
/// of the aircraft, reads it back and writes the tanks of the aircraft only
/// when the register holds the amount that it asked for. It writes the fuel
/// of the aircraft in pounds into the register and the tanks of the aircraft
/// in US gallons.
pub(crate) async fn write_tfdi_md11_fuel(
    ops: &Arc<dyn AircraftOps>,
    requested_kg: f64,
) -> Result<TfdiMd11FuelPlan, String> {
    if !requested_kg.is_finite() || requested_kg < 0.0 {
        return Err(
            "The amount of the fuel of the TFDi MD-11 must be a number of zero or more.".to_owned(),
        );
    }

    let extended_range = tfdi_md11_extended_range(ops).await?;
    let tanks = ops.fuel_tanks();
    let plan = build_tfdi_md11_fuel_plan(&tanks, requested_kg, extended_range)?;

    // The original writes the register of the fuel of the electronic flight
    // bag of the aircraft and reads it back, before it writes the tanks. It
    // tries three times, before it gives up.
    let requested_lb = requested_kg * POUNDS_PER_KILOGRAM;
    let mut verified = false;
    for attempt in 1..=TFDI_MD11_READBACK_ATTEMPTS {
        ops.set_local_variable(TFDI_MD11_FUEL_REGISTER, requested_lb)
            .await?;
        match ops.read_local_variable(TFDI_MD11_FUEL_REGISTER).await {
            Ok(readback) => {
                if readback.is_finite()
                    && (readback - requested_lb).abs() <= TFDI_MD11_READBACK_TOLERANCE_LB
                {
                    verified = true;
                    break;
                }
                tracing::warn!(
                    attempt,
                    readback,
                    requested_lb,
                    "the register of the fuel of the TFDi MD-11 did not hold the amount that it asked for"
                );
            }
            Err(error) => {
                tracing::warn!(
                    attempt,
                    %error,
                    "the register of the fuel of the TFDi MD-11 did not answer"
                );
            }
        }
    }
    if !verified {
        return Err("TFDi MD-11 EFB fuel register did not verify within 50lb. Direct tank writes cancelled to avoid READY subsequently clearing fuel.".to_owned());
    }

    for (variable, gallons) in &plan.fills {
        ops.set_local_variable(variable, *gallons).await?;
    }
    Ok(plan)
}

/// The plan of the fuel of the TFDi MD-11.
///
/// The original spreads the amount of the fuel of the aircraft over its
/// tanks: the two main tanks first, then the centre tanks and the tail tank,
/// and at last the tanks of the extended range.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TfdiMd11FuelPlan {
    /// The amount of the fuel of every tank of the aircraft in US gallons.
    pub fills: Vec<(String, f64)>,
    /// Whether the extended range of the aircraft is on.
    pub extended_range: bool,
}

/// The amount of the fuel of the TFDi MD-11 in US gallons.
fn tfdi_md11_gallons(kilograms: f64) -> f64 {
    kilograms / KILOGRAMS_PER_US_GALLON
}

/// Reads the option of the extended range of the TFDi MD-11.
///
/// The original keeps the answer of the option for ten seconds, because the
/// option of the aircraft does not change while the flight lasts.
async fn tfdi_md11_extended_range(ops: &Arc<dyn AircraftOps>) -> Result<bool, String> {
    let value = ops.read_local_variable(TFDI_MD11_ER_OPTION).await?;
    if !value.is_finite() {
        return Err("TFDi MD-11 did not return a valid MD11_OPT_ER option.".to_owned());
    }
    Ok(value > 0.0)
}

/// Spreads the amount of the fuel over the tanks of the TFDi MD-11.
///
/// The original reads the capacity of the tanks of the aircraft from the
/// simulator and refuses an amount of the fuel that does not fit into them.
fn build_tfdi_md11_fuel_plan(
    tanks: &[FuelTankStatus],
    requested_kg: f64,
    extended_range: bool,
) -> Result<TfdiMd11FuelPlan, String> {
    let capacity_gallons = |tank: &str| -> Result<f64, String> {
        let capacity_kg = tanks
            .iter()
            .find(|status| status.name.eq_ignore_ascii_case(tank))
            .map(|status| status.capacity_kg)
            .unwrap_or(0.0);
        if !capacity_kg.is_finite() || capacity_kg <= 0.0 {
            return Err(format!(
                "TFDi MD-11 fuel tank {tank} capacity unavailable from SimConnect."
            ));
        }
        Ok(tfdi_md11_gallons(capacity_kg))
    };

    let mut left = tfdi_md11_gallons(requested_kg);
    let mut fills: Vec<(String, f64)> = Vec::with_capacity(TFDI_MD11_TANK_VARIABLES.len());

    // The original fills the two main tanks with the same amount and keeps
    // the third of the capacity of the left tank for the aircraft itself.
    let mut main = (left.min(capacity_gallons("LEFT")? * 3.0)) / 3.0;
    main = main.min(capacity_gallons("RIGHT")?);
    fills.push((TFDI_MD11_TANK_VARIABLES[0].to_owned(), main));
    left -= main;
    fills.push((TFDI_MD11_TANK_VARIABLES[1].to_owned(), main));
    left -= main;

    for (variable, tank) in [
        (TFDI_MD11_TANK_VARIABLES[2], "CENTER"),
        (TFDI_MD11_TANK_VARIABLES[3], "CENTER2"),
        (TFDI_MD11_TANK_VARIABLES[4], "CENTER3"),
        (TFDI_MD11_TANK_VARIABLES[5], "EXTERNAL1"),
    ] {
        let amount = left.max(0.0).min(capacity_gallons(tank)?);
        fills.push((variable.to_owned(), amount));
        left -= amount;
    }

    if extended_range {
        let total = left
            .max(0.0)
            .min(capacity_gallons("LEFTAUX")? + capacity_gallons("RIGHTAUX")?);
        let each = total / 2.0;
        fills.push((TFDI_MD11_TANK_VARIABLES[6].to_owned(), each));
        fills.push((TFDI_MD11_TANK_VARIABLES[7].to_owned(), each));
        left -= total;
    }

    if left > 0.5 {
        return Err(format!(
            "Requested MD-11 fuel exceeds {} tank capacity by {left:.1} US gal.",
            if extended_range { "ER" } else { "standard" }
        ));
    }

    Ok(TfdiMd11FuelPlan {
        fills,
        extended_range,
    })
}

/// Writes the fuel of the TFDi MD-11.
///
/// The original writes the fuel of the aircraft at once for an order without
/// a duration and ramps it up in the background for an order with a
/// duration.
async fn apply_tfdi_md11_fuel(
    ops: &Arc<dyn AircraftOps>,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    let progressive = delivery.duration_seconds > 0;
    if progressive {
        spawn_tfdi_md11_progressive_fuel(
            Arc::clone(ops),
            current_fuel_kg,
            requested_total_kg,
            delivery.duration_seconds,
        );
    } else if let Err(detail) = write_tfdi_md11_fuel(ops, requested_total_kg).await {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "fuel_orchestrator_failed",
                "detail": detail,
            }),
        ));
    }

    Ok(json!({
        "success": true,
        "aircraftTitle": ops.aircraft_title(),
        "strategy": "tfdiMd11DirectTanks",
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if progressive { "progressive" } else { "instant" },
        "durationSeconds": if progressive { delivery.duration_seconds } else { 0 },
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(requested_total_kg, 1),
        "targetFuelKg": round_to_even(requested_total_kg, 1),
        "targetFuelLb": round_to_even(requested_total_kg * POUNDS_PER_KILOGRAM, 1),
    }))
}

/// Ramps the fuel of the TFDi MD-11 up in the background.
///
/// The original writes the fuel of the aircraft once per second, while the
/// amount of the fuel rises from the amount that the aircraft carries to the
/// amount that the request asks for.
pub(crate) fn spawn_tfdi_md11_progressive_fuel(
    ops: Arc<dyn AircraftOps>,
    start_fuel_kg: f64,
    final_fuel_kg: f64,
    duration_seconds: i32,
) {
    tokio::spawn(async move {
        let started = std::time::Instant::now();
        let duration = duration_seconds.max(1) as f64;
        let delta = final_fuel_kg - start_fuel_kg;
        loop {
            let elapsed = started.elapsed().as_secs_f64();
            let final_step = elapsed >= duration;
            let ratio = (elapsed / duration).clamp(0.0, 1.0);
            let step = if final_step {
                final_fuel_kg
            } else {
                start_fuel_kg + delta * ratio
            };
            if write_tfdi_md11_fuel(&ops, step).await.is_err() {
                return;
            }
            if final_step {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    });
}

/// Writes the total fuel target of the aircraft.
///
/// The original writes the total fuel of the BlueBird 757 into a local
/// variable, sends an event of the simulator to the iniBuilds aircraft and
/// writes a message into the CommBus of the simulator for the iniBuilds A380
/// and the iniBuilds A220.
pub(crate) async fn write_total_fuel_target(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    total_kg: f64,
) -> Result<(), String> {
    match route {
        BBS_757_FUEL_ROUTE => {
            let pounds = total_kg * POUNDS_PER_KILOGRAM;
            if !pounds.is_finite() {
                return Err("The fuel target of the BlueBird 757 is too large.".to_owned());
            }
            ops.set_local_variable(BBS_757_TOTAL_FUEL_VARIABLE, pounds)
                .await
        }
        INIBUILDS_FUEL_ROUTE => {
            ops.send_sim_event(
                INIB_SET_FUEL_EVENT,
                INIB_SET_FUEL_NAME,
                csharp_double_to_u32(round_to_even(total_kg, 0)),
                INI_EVENTS_GROUP,
            )
            .await
        }
        INIBUILDS_A380_FUEL_ROUTE => {
            // The original sends the amount of the fuel as a message of the
            // CommBus, rounded away from zero, and lets the simulator
            // broadcast it to every gauge.
            let payload = format!(
                "{{\"EventName\":0,\"FuelAmount\":{}}}",
                rounded_fuel_kg(total_kg)?
            );
            ops.call_comm_bus_event(
                INIB_A380_REFUEL_EVENT,
                CommBusBroadcast::Default,
                payload.as_bytes(),
            )
            .await
        }
        INIBUILDS_A220_FUEL_ROUTE => {
            // The original marshals the message of the fuel into a structure
            // of thirty-two bytes, because the gauge of the aircraft expects
            // a fixed size. The rest of the structure holds spaces.
            let payload = format!("{{\"fuelAmountInKg\":{}}}", rounded_fuel_kg(total_kg)?);
            let mut buffer = [b' '; INIB_A220_PAYLOAD_SIZE];
            let bytes = payload.as_bytes();
            if bytes.len() > buffer.len() {
                return Err(format!(
                    "iniBuilds A220 FuelEvent payload is {} bytes; the fixed CommBus payload can hold at most {} bytes.",
                    bytes.len(),
                    buffer.len()
                ));
            }
            buffer[..bytes.len()].copy_from_slice(bytes);
            ops.call_comm_bus_event(INIB_A220_FUEL_EVENT, CommBusBroadcast::Wasm, &buffer)
                .await
        }
        other => Err(format!(
            "The fuel adapter of the route '{other}' is not available yet."
        )),
    }
}

/// Rounds the amount of the fuel the way the original sends it.
///
/// The original rounds the amount of the fuel away from zero and casts the
/// result into a whole number of kilograms.
fn rounded_fuel_kg(total_kg: f64) -> Result<i64, String> {
    if !total_kg.is_finite() || total_kg < 0.0 {
        return Err("The amount of the fuel must be a number of zero or more.".to_owned());
    }
    let rounded = crate::fuel_core::round_away_from_zero(total_kg);
    if rounded > i32::MAX as f64 {
        return Err("The amount of the fuel is too large.".to_owned());
    }
    Ok(rounded as i64)
}

/// Writes the fuel of the aircraft with the adapter of its route.
///
/// The original chooses the adapter with the route of the fuel of the
/// aircraft. The port keeps the same dispatch.
pub(crate) async fn apply_fuel_adapter(
    state: &AppState,
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
    manual_pmdg_unit_is_kg: Option<bool>,
) -> Result<Value, FuelFailure> {
    match route {
        BBS_757_FUEL_ROUTE
        | INIBUILDS_FUEL_ROUTE
        | INIBUILDS_A380_FUEL_ROUTE
        | INIBUILDS_A220_FUEL_ROUTE => {
            apply_total_target_fuel(ops, route, requested_total_kg, current_fuel_kg, delivery).await
        }
        FBW_A32NX_FUEL_ROUTE | FBW_A380X_FUEL_ROUTE => {
            apply_fbw_fuel(ops, route, requested_total_kg, current_fuel_kg, delivery).await
        }
        FSLABS_FUEL_ROUTE => {
            apply_fslabs_fuel(state, requested_total_kg, current_fuel_kg, delivery).await
        }
        FENIX_FUEL_ROUTE => {
            apply_fenix_fuel(state, requested_total_kg, current_fuel_kg, delivery).await
        }
        PMDG_737_FUEL_ROUTE | PMDG_777_FUEL_ROUTE => {
            apply_pmdg_fuel(
                ops,
                route,
                requested_total_kg,
                current_fuel_kg,
                delivery,
                manual_pmdg_unit_is_kg,
            )
            .await
        }
        TFDI_MD11_FUEL_ROUTE => {
            apply_tfdi_md11_fuel(ops, requested_total_kg, current_fuel_kg, delivery).await
        }
        other => Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "fuel_orchestrator_failed",
                "detail": format!("The fuel adapter of the route '{other}' is not available yet."),
            }),
        )),
    }
}

/// The manual unit of the fuel of the PMDG aircraft.
///
/// The original accepts seven names for the unit. A boolean asks for the
/// kilograms when it is true and for the pounds when it is false, and a text
/// is only understood when it names the kilograms or the pounds.
pub(crate) fn manual_pmdg_cdu_fuel_unit_is_kg(payload: &Value) -> Option<bool> {
    const NAMES: [&str; 7] = [
        "PmdgManualFuelUnits",
        "pmdgManualFuelUnits",
        "PmdgFuelUnitsOverride",
        "pmdgFuelUnitsOverride",
        "PmdgFuelUnitOverride",
        "ManualFuelUnits",
        "manualFuelUnits",
    ];
    let mut raw: Option<String> = None;
    for name in NAMES {
        let Some(token) = payload.get(name) else {
            continue;
        };
        if token.is_null() {
            continue;
        }
        match token {
            Value::Bool(flag) => {
                raw = Some(if *flag {
                    "KG".to_owned()
                } else {
                    "LBS".to_owned()
                });
                break;
            }
            Value::String(text) => {
                if !text.trim().is_empty() {
                    raw = Some(text.clone());
                    break;
                }
            }
            Value::Number(number) => {
                raw = Some(number.to_string());
                break;
            }
            _ => {}
        }
    }
    match raw.map(|text| text.trim().to_uppercase()) {
        Some(unit) => match unit.as_str() {
            "KG" | "KGS" | "KILOGRAM" | "KILOGRAMS" => Some(true),
            "LB" | "LBS" | "POUND" | "POUNDS" => Some(false),
            _ => None,
        },
        None => None,
    }
}

/// Writes the fuel of a PMDG aircraft through the CDU of the aircraft.
///
/// The original drives the right CDU of the PMDG 737 and the centre CDU of
/// the PMDG 777. It writes the amount at once for an order without a
/// duration and ramps it up in the background for an order with a duration.
async fn apply_pmdg_fuel(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
    manual_unit_is_kg: Option<bool>,
) -> Result<Value, FuelFailure> {
    let is_777 = route == PMDG_777_ROUTE;
    let display_name = if is_777 {
        PMDG_777_DISPLAY_NAME
    } else {
        PMDG_737_DISPLAY_NAME
    };
    let cdu_display_name = if is_777 { "centre CDU" } else { "right CDU" };
    let strategy_base = if is_777 {
        "pmdg777CduFsActionsFuel"
    } else {
        "pmdg737CduFsActionsFuel"
    };
    let manual_unit_label = match manual_unit_is_kg {
        Some(true) => "KG",
        Some(false) => "LBS",
        None => "auto",
    };

    // The original refreshes the state of the broadcast of the data of the
    // aircraft before it writes the fuel.
    let detected_unit = ops.read_pmdg_weight_unit(route).await.ok().flatten();
    let unit = manual_unit_is_kg.or(detected_unit);
    let sdk_data = pmdg_sdk_data(route, unit);

    let progressive = delivery.duration_seconds > 0;
    if progressive {
        let start = current_fuel_kg.max(0.0);
        let target = requested_total_kg.max(0.0);
        let duration = delivery.duration_seconds;
        // The original splits the order into six steps and ramps the fuel up
        // over the duration of the order.
        let steps = ((duration as f64 / 6.0).round() as i32).max(1);
        let interval = std::time::Duration::from_secs_f64(duration as f64 / steps as f64);
        let background_ops = Arc::clone(ops);
        let route = route.to_owned();
        tokio::spawn(async move {
            let delta = target - start;
            for step in 1..=steps {
                let ratio = step as f64 / steps as f64;
                let step_target = crate::fuel_core::round_away_from_zero(start + delta * ratio);
                if pmdg_cdu::set_fuel_via_cdu(
                    &background_ops,
                    &route,
                    step_target,
                    manual_unit_is_kg,
                )
                .await
                .is_err()
                {
                    return;
                }
                tokio::time::sleep(interval).await;
            }
            // The original writes the target of the order once more, after it
            // waited for the last step.
            let _ = pmdg_cdu::set_fuel_via_cdu(&background_ops, &route, target, manual_unit_is_kg)
                .await;
        });

        return Ok(json!({
            "success": true,
            "aircraftTitle": ops.aircraft_title(),
            "strategy": format!("{strategy_base}Progressive"),
            "method": delivery.method,
            "methodNumber": delivery.method_number,
            "mode": "progressive",
            "durationSeconds": delivery.duration_seconds,
            "currentFuelKg": round_to_even(current_fuel_kg, 1),
            "requestedTotalKg": round_to_even(requested_total_kg, 1),
            "appliedTotalKg": round_to_even(requested_total_kg, 1),
            "targetFuelKg": round_to_even(requested_total_kg, 1),
            "estimatedUpliftKg": round_to_even((requested_total_kg - current_fuel_kg).max(0.0), 1),
            "pmdgManualCduFuelUnit": manual_unit_label,
            "pmdgSdkData": sdk_data,
            "note": format!(
                "Progressive {display_name} fuelling started. The first tick of every new setfuel request uses MENU > FS ACTIONS > FUEL; later ticks assume the {cdu_display_name} remains on the FUEL page unless a user mouse interaction is detected; the scratchpad is cleared before every command."
            ),
        }));
    }

    if let Err(detail) =
        pmdg_cdu::set_fuel_via_cdu(ops, route, requested_total_kg, manual_unit_is_kg).await
    {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "aircraftTitle": ops.aircraft_title(),
                "strategy": strategy_base,
                "error": "pmdg_cdu_fuel_failed",
                "detail": detail,
                "pmdgSdkData": sdk_data,
            }),
        ));
    }

    Ok(json!({
        "success": true,
        "aircraftTitle": ops.aircraft_title(),
        "strategy": strategy_base,
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": "instant",
        "durationSeconds": 0,
        "requestedDurationSeconds": delivery.duration_seconds,
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(requested_total_kg, 1),
        "targetFuelKg": round_to_even(requested_total_kg, 1),
        "estimatedUpliftKg": round_to_even((requested_total_kg - current_fuel_kg).max(0.0), 1),
        "pmdgManualCduFuelUnit": manual_unit_label,
        "pmdgSdkData": sdk_data,
        "note": format!(
            "Fuel command sent through the {display_name} {cdu_display_name} FUEL page. Instant PMDG mode now uses the same command-only confirmation style as progressive fueling, so it does not wait for the slower generic MSFS tank readback before returning."
        ),
    }))
}

/// The state of the broadcast of the data of the PMDG aircraft.
///
/// The original publishes the state of the broadcast of both aircraft in the
/// answer of the order of the fuel. The port reports the unit that it read
/// and leaves the rest of the diagnosis empty, because it does not read the
/// file of the options of the aircraft.
fn pmdg_sdk_data(route: &str, unit: Option<bool>) -> Value {
    let detected = unit.is_some();
    json!([
        pmdg_sdk_status(
            PMDG_737_ROUTE,
            PMDG_737_DISPLAY_NAME,
            PMDG_737_OPTIONS_FILE,
            if route == PMDG_737_ROUTE { unit } else { None },
            detected && route == PMDG_737_ROUTE,
        ),
        pmdg_sdk_status(
            PMDG_777_ROUTE,
            PMDG_777_DISPLAY_NAME,
            PMDG_777_OPTIONS_FILE,
            if route == PMDG_777_ROUTE { unit } else { None },
            detected && route == PMDG_777_ROUTE,
        ),
    ])
}

/// The state of the broadcast of the data of one PMDG aircraft.
fn pmdg_sdk_status(
    route: &str,
    display_name: &str,
    options_file: &str,
    unit: Option<bool>,
    checked: bool,
) -> Value {
    let unit_label = match unit {
        Some(true) => "KG",
        Some(false) => "LBS",
        None => "unknown",
    };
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
        "Checked": checked,
        "SubscriptionAttempted": checked,
        "Subscribed": checked,
        "BroadcastAvailable": unit.is_some(),
        "BroadcastMissing": checked && unit.is_none(),
        "WeightInKg": unit,
        "AircraftModel": Value::Null,
        "AircraftVariant": "",
        "Unit": unit_label,
        "WarningCode": "",
        "Warning": if checked && unit.is_none() {
            format!(
                "The SDK data broadcast of the {display_name} did not report the unit of its weight. Check that [SDK] EnableDataBroadcast=1 is set in {options_file}."
            )
        } else {
            String::new()
        },
        "LastCheckedUtc": "",
        "LastUpdatedUtc": "",
    })
}

/// The title of the loaded aircraft.
///
/// The original names the aircraft that it fuels in the answer of the order.
fn aircraft_title(state: &AppState) -> String {
    state
        .aircraft_ops()
        .map(|ops| ops.aircraft_title())
        .unwrap_or_default()
}

/// Writes the total fuel target of the aircraft.
///
/// The original writes the target of the aircraft at once for an order
/// without a duration and ramps it up in the background for an order with a
/// duration.
async fn apply_total_target_fuel(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    let Some(adapter) = total_target_adapter(route) else {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "fuel_orchestrator_failed",
                "detail": format!("The fuel adapter of the route '{route}' is not available yet."),
            }),
        ));
    };

    let progressive = delivery.duration_seconds > 0;
    if progressive {
        // The original starts a background task that ramps the target of the
        // aircraft up and answers the request at once.
        let start = current_fuel_kg;
        let target = requested_total_kg;
        let duration = delivery.duration_seconds;
        let route = route.to_owned();
        let ops = Arc::clone(ops);
        tokio::spawn(async move {
            let ticks = duration.max(1);
            let delta = target - start;
            for tick in 1..=ticks {
                let ratio = tick as f64 / ticks as f64;
                let step = crate::fuel_core::round_away_from_zero(start + delta * ratio);
                if write_total_fuel_target(&ops, &route, step).await.is_err() {
                    return;
                }
                if comm_bus_aircraft_name(&route).is_some() {
                    // The original reads the fuel of the aircraft a quarter
                    // of a second after the write, writes the values into
                    // its log and waits the rest of the second before the
                    // next step.
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    log_comm_bus_tick_readback(&ops, &route, tick, ticks, start, step);
                    tokio::time::sleep(std::time::Duration::from_millis(750)).await;
                } else {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
            let _ = write_total_fuel_target(&ops, &route, target).await;
            log_comm_bus_fuel_readback(&ops, &route, start, target);
        });
    } else if let Err(detail) = write_total_fuel_target(ops, route, requested_total_kg).await {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "fuel_orchestrator_failed",
                "detail": detail,
            }),
        ));
    } else {
        log_comm_bus_fuel_readback(ops, route, current_fuel_kg, requested_total_kg);
    }

    let mut document = json!({
        "success": true,
        "aircraftTitle": ops.aircraft_title(),
        "strategy": adapter.strategy,
        "transport": adapter.transport,
        "eventName": adapter.event_name,
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if progressive { "progressive" } else { "instant" },
        "durationSeconds": if progressive { delivery.duration_seconds } else { 0 },
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(requested_total_kg, 1),
        "targetFuelKg": round_to_even(requested_total_kg, 1),
        "estimatedUpliftKg": round_to_even((requested_total_kg - current_fuel_kg).max(0.0), 1),
    });
    let object = document.as_object_mut().expect("the document of the fuel");
    if progressive {
        object.insert(
            "commBusPayloadShape".to_owned(),
            comm_bus_payload_shape(route),
        );
    } else {
        object.insert(
            "commBusPayload".to_owned(),
            comm_bus_payload(route, requested_total_kg),
        );
    }
    Ok(document)
}

/// The message that the original sends into the CommBus of the simulator.
///
/// The original names the amount of the fuel of the iniBuilds A380 with the
/// field `FuelAmount` and the amount of the fuel of the iniBuilds A220 with
/// the field `fuelAmountInKg`. It rounds the amount away from zero.
fn comm_bus_payload(route: &str, total_kg: f64) -> Value {
    match route {
        INIBUILDS_A380_FUEL_ROUTE => json!({
            "EventName": 0,
            "FuelAmount": rounded_fuel_kg(total_kg).unwrap_or_default(),
        }),
        INIBUILDS_A220_FUEL_ROUTE => json!({
            "fuelAmountInKg": rounded_fuel_kg(total_kg).unwrap_or_default(),
        }),
        _ => Value::Null,
    }
}

/// The shape of the message of the CommBus for an order with a duration.
///
/// The original names the place of the amount of the fuel in the message of
/// the CommBus, because the amount changes with every step of the order.
fn comm_bus_payload_shape(route: &str) -> Value {
    match route {
        INIBUILDS_A380_FUEL_ROUTE => json!({
            "EventName": 0,
            "FuelAmount": "<total kg at this step>",
        }),
        INIBUILDS_A220_FUEL_ROUTE => json!({
            "fuelAmountInKg": "<total kg at this step>",
        }),
        _ => Value::Null,
    }
}

/// Logs the fuel that the aircraft reports after a write into the CommBus.
///
/// The original reads the fuel of the aircraft a quarter of a second, three
/// quarters of a second and two seconds after the write and writes the
/// values into its log. Only the iniBuilds aircraft that listen to the
/// CommBus get this diagnostic.
fn log_comm_bus_fuel_readback(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    before_fuel_kg: f64,
    target_fuel_kg: f64,
) {
    let Some(aircraft) = comm_bus_aircraft_name(route) else {
        return;
    };
    let ops = Arc::clone(ops);
    tokio::spawn(async move {
        let mut elapsed_ms = 0;
        for delay_ms in [250_u64, 750, 2000] {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            elapsed_ms += delay_ms;
            let observed_fuel_kg = current_fuel_kg(&ops);
            tracing::info!(
                aircraft,
                elapsed_ms,
                before_kg = before_fuel_kg,
                target_kg = target_fuel_kg,
                observed_kg = observed_fuel_kg,
                "the fuel of the aircraft after the write into the CommBus"
            );
        }
    });
}

/// Logs the fuel that the aircraft reports after one step of an order that
/// carries a duration.
///
/// The original reads the fuel of the aircraft a quarter of a second after
/// the write of the step and writes the values into its log.
fn log_comm_bus_tick_readback(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    tick: i32,
    ticks: i32,
    start_fuel_kg: f64,
    target_fuel_kg: f64,
) {
    let Some(aircraft) = comm_bus_aircraft_name(route) else {
        return;
    };
    let observed_fuel_kg = current_fuel_kg(ops);
    tracing::info!(
        aircraft,
        tick,
        ticks,
        start_kg = start_fuel_kg,
        target_kg = target_fuel_kg,
        observed_kg = observed_fuel_kg,
        "the fuel of the aircraft after a step of the write into the CommBus"
    );
}

/// The amount of the fuel that the aircraft carries.
fn current_fuel_kg(ops: &Arc<dyn AircraftOps>) -> f64 {
    ops.fuel_tanks()
        .iter()
        .map(|tank| tank.level_kg.max(0.0))
        .sum::<f64>()
}

/// The name that the original gives the aircraft in its log.
fn comm_bus_aircraft_name(route: &str) -> Option<&'static str> {
    match route {
        INIBUILDS_A380_FUEL_ROUTE => Some("iniBuilds A380"),
        INIBUILDS_A220_FUEL_ROUTE => Some("iniBuilds/Synaptic A220"),
        _ => None,
    }
}

/// Writes the fuel of a FlyByWire aircraft.
///
/// The original writes the amount of the fuel into the local variables of
/// the electronic flight bag of the aircraft. The A32NX knows the tanks of
/// the aircraft and spreads the amount over them, while the A380X leaves the
/// distribution to the aircraft itself.
async fn apply_fbw_fuel(
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    let a380x = route == FBW_A380X_FUEL_ROUTE;
    let aircraft_name = if a380x {
        "FlyByWire A380X"
    } else {
        "FlyByWire A32NX"
    };
    let tanks = ops.fuel_tanks();
    let max_fuel_kg = if a380x {
        FBW_A380X_MAX_FUEL_KG
    } else {
        us_gallons_to_kg(fbw_capacity_gallons(&tanks, a380x).total())
    };
    let applied_fuel_kg = clamp_fbw_fuel_kg(requested_total_kg, max_fuel_kg);
    let clamped = (applied_fuel_kg - requested_total_kg).abs() > 0.05;
    let plan = build_fbw_fuel_plan(&tanks, a380x, applied_fuel_kg);

    let progressive = delivery.duration_seconds > 0;
    if progressive {
        let start = current_fuel_kg;
        let target = applied_fuel_kg;
        let duration = delivery.duration_seconds;
        let ops = Arc::clone(ops);
        let tanks = Arc::new(tanks.clone());
        tokio::spawn(async move {
            let ticks = duration.max(1);
            let delta = target - start;
            for tick in 1..=ticks {
                let ratio = tick as f64 / ticks as f64;
                let step = crate::fuel_core::round_away_from_zero(start + delta * ratio);
                if write_fbw_fuel(&ops, &tanks, a380x, step).await.is_err() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let _ = write_fbw_fuel(&ops, &tanks, a380x, target).await;
        });
    } else if let Err(detail) = write_fbw_fuel(ops, &tanks, a380x, applied_fuel_kg).await {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "fuel_orchestrator_failed",
                "detail": detail,
            }),
        ));
    }

    let variables: Vec<&str> = if a380x {
        FBW_A380X_FUEL_VARIABLES.to_vec()
    } else {
        FBW_A32NX_FUEL_VARIABLES.to_vec()
    };
    Ok(json!({
        "success": true,
        "aircraft": aircraft_name,
        "aircraftTitle": ops.aircraft_title(),
        "strategy": match (a380x, progressive) {
            (true, true) => "fbwA380xTotalFuelTargetLvarsProgressive",
            (true, false) => "fbwA380xTotalFuelTargetLvars",
            (false, true) => "fbwA32nxDistributedFuelTargetLvarsProgressive",
            (false, false) => "fbwA32nxDistributedFuelTargetLvars",
        },
        "lvars": variables,
        "tankPriority": if a380x {
            "total A380X fuel target; FlyByWire handles the real A380 tank distribution internally"
        } else {
            "left/right aux outer cells evenly, then left/right main wing tanks evenly, then centre tank"
        },
        "tankMap": if a380x {
            "A380X: total target only; FBW internal allocator handles actual tank distribution"
        } else {
            "A32NX: LEFTAUX/RIGHTAUX as outer tanks"
        },
        "fbwRefuelRateSetting": 2,
        "fbwRefuelRateMode": if progressive { "instant-per-progressive-step" } else { "instant" },
        "fbwStartTrigger": if progressive { "set-to-1-each-step" } else { "set-to-1" },
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if progressive { "progressive" } else { "instant" },
        "durationSeconds": if progressive { delivery.duration_seconds } else { 0 },
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(applied_fuel_kg, 1),
        "targetFuelKg": round_to_even(applied_fuel_kg, 1),
        "maxFuelKg": round_to_even(max_fuel_kg, 1),
        "a380xEfbSliderLimitKg": if a380x { json!(FBW_A380X_SLIDER_LIMIT_KG) } else { Value::Null },
        "a380xMappedSimDataCapacityKg": if a380x {
            json!(round_to_even(fbw_mapped_capacity_kg(&tanks), 1))
        } else {
            Value::Null
        },
        "clamped": clamped,
        "estimatedUpliftKg": round_to_even((applied_fuel_kg - current_fuel_kg).max(0.0), 1),
        "fuelPlanGallons": {
            "total": round_to_even(plan.total_gallons, 1),
            "desiredPercent": round_to_even(plan.desired_percent, 1),
        },
    }))
}

/// The plan of the fuel of a FlyByWire aircraft in US gallons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FbwFuelPlan {
    /// The total amount of the fuel in US gallons.
    pub total_gallons: f64,
    /// The share of the fuel of the aircraft in percent.
    pub desired_percent: f64,
    /// The amount of the left outer tank in US gallons.
    pub left_outer: f64,
    /// The amount of the right outer tank in US gallons.
    pub right_outer: f64,
    /// The amount of the left main tank in US gallons.
    pub left_inner: f64,
    /// The amount of the right main tank in US gallons.
    pub right_inner: f64,
    /// The amount of the centre tank in US gallons.
    pub center: f64,
    /// The capacity of the tanks of the aircraft in US gallons.
    pub total_capacity_gallons: f64,
    /// Whether the simulator reported the capacity of the tanks.
    pub using_live_capacities: bool,
}

/// The capacity of the tanks of a FlyByWire aircraft in US gallons.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FbwCapacities {
    left_outer: f64,
    right_outer: f64,
    left_inner: f64,
    right_inner: f64,
    center: f64,
    using_live_capacities: bool,
}

impl FbwCapacities {
    /// The total capacity of the tanks in US gallons.
    fn total(&self) -> f64 {
        self.left_outer + self.right_outer + self.left_inner + self.right_inner + self.center
    }
}

/// Reads the capacity of the tanks of a FlyByWire aircraft.
///
/// The original reads the capacity of the tanks from the simulator and falls
/// back to the amounts of the aircraft when the simulator does not report
/// them.
fn fbw_capacity_gallons(tanks: &[FuelTankStatus], a380x: bool) -> FbwCapacities {
    let (left_outer_tank, right_outer_tank) = if a380x {
        ("LEFTTIP", "RIGHTTIP")
    } else {
        ("LEFTAUX", "RIGHTAUX")
    };
    let (left_outer, left_outer_live) =
        fbw_tank_capacity_gallons(tanks, left_outer_tank, FBW_OUTER_TANK_FALLBACK_GALLONS);
    let (right_outer, right_outer_live) =
        fbw_tank_capacity_gallons(tanks, right_outer_tank, FBW_OUTER_TANK_FALLBACK_GALLONS);
    let (left_inner, left_inner_live) =
        fbw_tank_capacity_gallons(tanks, "LEFT", FBW_INNER_TANK_FALLBACK_GALLONS);
    let (right_inner, right_inner_live) =
        fbw_tank_capacity_gallons(tanks, "RIGHT", FBW_INNER_TANK_FALLBACK_GALLONS);
    let (center, center_live) =
        fbw_tank_capacity_gallons(tanks, "CENTER", FBW_CENTER_TANK_FALLBACK_GALLONS);
    FbwCapacities {
        left_outer,
        right_outer,
        left_inner,
        right_inner,
        center,
        using_live_capacities: left_outer_live
            && right_outer_live
            && left_inner_live
            && right_inner_live
            && center_live,
    }
}

/// The capacity of one tank of a FlyByWire aircraft in US gallons.
fn fbw_tank_capacity_gallons(
    tanks: &[FuelTankStatus],
    tank: &str,
    fallback_gallons: f64,
) -> (f64, bool) {
    let capacity_kg = tanks
        .iter()
        .find(|status| status.name.eq_ignore_ascii_case(tank))
        .map(|status| status.capacity_kg)
        .unwrap_or(0.0);
    if capacity_kg.is_finite() && capacity_kg > 0.0 {
        return (kg_to_us_gallons(capacity_kg), true);
    }
    (fallback_gallons.max(0.0), false)
}

/// The capacity of the tanks that the A380X uses, in kilograms.
fn fbw_mapped_capacity_kg(tanks: &[FuelTankStatus]) -> f64 {
    ["LEFTTIP", "RIGHTTIP", "LEFT", "RIGHT", "CENTER"]
        .iter()
        .map(|tank| {
            tanks
                .iter()
                .find(|status| status.name.eq_ignore_ascii_case(tank))
                .map(|status| status.capacity_kg)
                .unwrap_or(0.0)
        })
        .sum()
}

/// Builds the plan of the fuel of a FlyByWire aircraft.
///
/// The original spreads the amount of the fuel over the tanks of the
/// aircraft: the outer tanks first, then the main tanks and at last the
/// centre tank.
fn build_fbw_fuel_plan(tanks: &[FuelTankStatus], a380x: bool, desired_fuel_kg: f64) -> FbwFuelPlan {
    let capacities = fbw_capacity_gallons(tanks, a380x);
    let max_total_gallons = capacities.total().max(0.0);
    let total_gallons = kg_to_us_gallons(desired_fuel_kg).clamp(0.0, max_total_gallons);
    let mut fuel_left = total_gallons;
    let (left_outer, right_outer) = fill_fbw_pair_gallons(
        &mut fuel_left,
        capacities.left_outer,
        capacities.right_outer,
    );
    let (left_inner, right_inner) = fill_fbw_pair_gallons(
        &mut fuel_left,
        capacities.left_inner,
        capacities.right_inner,
    );
    let center = fuel_left.min(capacities.center);
    FbwFuelPlan {
        total_gallons,
        desired_percent: if max_total_gallons > 0.0 {
            total_gallons / max_total_gallons * 100.0
        } else {
            0.0
        },
        left_outer,
        right_outer,
        left_inner,
        right_inner,
        center,
        total_capacity_gallons: max_total_gallons,
        using_live_capacities: capacities.using_live_capacities,
    }
}

/// Spreads the amount of the fuel over the two tanks of a pair.
///
/// The original fills both tanks of the pair evenly and gives the rest to
/// the tank that has room for it.
fn fill_fbw_pair_gallons(
    fuel_left: &mut f64,
    left_capacity: f64,
    right_capacity: f64,
) -> (f64, f64) {
    let left_capacity = left_capacity.max(0.0);
    let right_capacity = right_capacity.max(0.0);
    let mut left_level = 0.0;
    let mut right_level = 0.0;
    let target_for_pair = fuel_left.max(0.0).min(left_capacity + right_capacity);
    if target_for_pair <= 0.0 {
        return (left_level, right_level);
    }
    if left_capacity <= 0.0 {
        right_level = target_for_pair.min(right_capacity);
    } else if right_capacity <= 0.0 {
        left_level = target_for_pair.min(left_capacity);
    } else {
        let half = target_for_pair / 2.0;
        left_level = half.min(left_capacity);
        right_level = half.min(right_capacity);
        let mut remainder = target_for_pair - left_level - right_level;
        if remainder > 0.0001 && left_level < left_capacity {
            let add = remainder.min(left_capacity - left_level);
            left_level += add;
            remainder -= add;
        }
        if remainder > 0.0001 && right_level < right_capacity {
            let add = remainder.min(right_capacity - right_level);
            right_level += add;
        }
    }
    *fuel_left -= left_level + right_level;
    if *fuel_left < 0.0001 {
        *fuel_left = 0.0;
    }
    (left_level, right_level)
}

/// Writes the local variables of the fuel of a FlyByWire aircraft.
async fn write_fbw_fuel(
    ops: &Arc<dyn AircraftOps>,
    tanks: &[FuelTankStatus],
    a380x: bool,
    fuel_kg: f64,
) -> Result<(), String> {
    if fuel_kg < 0.0 {
        // The original ignores an amount of the fuel that is negative.
        return Ok(());
    }
    let desired_fuel_kg = round_away_from_zero_to(fuel_kg, 1);
    if a380x {
        let applied_fuel_kg = desired_fuel_kg.clamp(0.0, FBW_A380X_MAX_FUEL_KG);
        let total_gallons = kg_to_us_gallons(applied_fuel_kg);
        let desired_percent = applied_fuel_kg / FBW_A380X_MAX_FUEL_KG * 100.0;
        ops.set_local_variable("L:A32NX_FUEL_DESIRED", applied_fuel_kg)
            .await?;
        ops.set_local_variable("L:A32NX_FUEL_TOTAL_DESIRED", total_gallons)
            .await?;
        ops.set_local_variable("L:A32NX_FUEL_DESIRED_PERCENT", desired_percent)
            .await?;
        ops.set_local_variable("L:A32NX_EFB_REFUEL_RATE_SETTING", 2.0)
            .await?;
        ops.set_local_variable("L:A32NX_REFUEL_STARTED_BY_USR", 1.0)
            .await?;
        return Ok(());
    }

    let plan = build_fbw_fuel_plan(tanks, false, desired_fuel_kg);
    ops.set_local_variable("L:A32NX_FUEL_DESIRED", desired_fuel_kg)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_TOTAL_DESIRED", plan.total_gallons)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_DESIRED_PERCENT", plan.desired_percent)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_LEFT_AUX_DESIRED", plan.left_outer)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_RIGHT_AUX_DESIRED", plan.right_outer)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_LEFT_MAIN_DESIRED", plan.left_inner)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_RIGHT_MAIN_DESIRED", plan.right_inner)
        .await?;
    ops.set_local_variable("L:A32NX_FUEL_CENTER_DESIRED", plan.center)
        .await?;
    ops.set_local_variable("L:A32NX_EFB_REFUEL_RATE_SETTING", 2.0)
        .await?;
    ops.set_local_variable("L:A32NX_REFUEL_STARTED_BY_USR", 1.0)
        .await?;
    Ok(())
}

/// Keeps the amount of the fuel of a FlyByWire aircraft inside its tanks.
fn clamp_fbw_fuel_kg(fuel_kg: f64, max_fuel_kg: f64) -> f64 {
    if !fuel_kg.is_finite() {
        return 0.0;
    }
    if !max_fuel_kg.is_finite() || max_fuel_kg <= 0.0 {
        return 0.0;
    }
    fuel_kg.clamp(0.0, max_fuel_kg)
}

/// Writes the fuel of a FS Labs aircraft.
///
/// The original writes the total fuel of the aircraft through the service
/// that the aircraft runs on the loopback interface.
async fn apply_fslabs_fuel(
    state: &AppState,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    let Some(client) = state.fslabs.as_ref() else {
        return Err(failure_value(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "strategy": "fslabsSetFuelEndpoint",
                "error": "fslabs_fuel_endpoint_failed",
                "detail": "The service of the FS Labs aircraft is not available.",
            }),
        ));
    };

    let progressive = delivery.duration_seconds > 0;
    if progressive {
        let start = current_fuel_kg;
        let target = requested_total_kg;
        let duration = delivery.duration_seconds;
        let client = Arc::clone(client);
        tokio::spawn(async move {
            let ticks = duration.max(1);
            let delta = target - start;
            for tick in 1..=ticks {
                let ratio = tick as f64 / ticks as f64;
                let step = crate::fuel_core::round_away_from_zero(start + delta * ratio);
                if client.set_fuel(step).await.is_err() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let _ = client.set_fuel(target).await;
        });
    } else if let Err(detail) = client.set_fuel(requested_total_kg).await {
        return Err(failure_value(
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "strategy": "fslabsSetFuelEndpoint",
                "error": "fslabs_fuel_endpoint_failed",
                "detail": detail,
            }),
        ));
    }

    Ok(json!({
        "success": true,
        "aircraftTitle": aircraft_title(state),
        "strategy": "fslabsSetFuelEndpoint",
        "endpoint": crate::fslabs::FSLABS_SET_FUEL_URL,
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if progressive { "progressive" } else { "instant" },
        "durationSeconds": if progressive { delivery.duration_seconds } else { 0 },
        "currentFuelKg": round_to_even(current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": round_to_even(requested_total_kg, 1),
        "targetFuelKg": round_to_even(requested_total_kg, 1),
        "estimatedUpliftKg": round_to_even((requested_total_kg - current_fuel_kg).max(0.0), 1),
    }))
}

/// Writes the fuel of a Fenix aircraft.
///
/// The original writes the target of the fuel of the aircraft through the
/// GraphQL service of the simulator and waits until the aircraft reports the
/// amount of the fuel.
async fn apply_fenix_fuel(
    state: &AppState,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    let Some(client) = state.fenix.as_ref() else {
        return Err(fenix_failure(
            "The service of the Fenix aircraft is not available.",
        ));
    };

    let target_fuel_kg = crate::fuel_core::round_away_from_zero(requested_total_kg.max(0.0));
    let graph_current_fuel_kg = match client.total_fuel_kg().await {
        Ok(value) => value,
        Err(error) => return Err(fenix_failure(&error)),
    };

    let progressive = delivery.duration_seconds > 0;
    if let Err(error) = client.set_refueling_power(true).await {
        return Err(fenix_failure(&error));
    }
    if let Err(error) = client.set_fuel_target(target_fuel_kg).await {
        let _ = client.set_refueling_power(false).await;
        return Err(fenix_failure(&error));
    }

    if progressive {
        let start = graph_current_fuel_kg;
        let target = target_fuel_kg;
        let duration = delivery.duration_seconds;
        let client = Arc::clone(client);
        tokio::spawn(async move {
            let ticks = duration.max(1);
            let delta = target - start;
            for tick in 1..=ticks {
                let ratio = tick as f64 / ticks as f64;
                let step = crate::fuel_core::round_away_from_zero(start + delta * ratio);
                if client.set_total_fuel(step).await.is_err() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let _ = client.set_total_fuel(target).await;
            let _ = client.set_refueling_power(false).await;
        });
    } else {
        if let Err(error) = client.set_total_fuel(target_fuel_kg).await {
            let _ = client.set_refueling_power(false).await;
            return Err(fenix_failure(&error));
        }
        let _ = wait_for_fenix_fuel_to_settle(client.as_ref(), target_fuel_kg).await;
        // The original waits a second before it switches the refuelling power
        // of the aircraft off.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let _ = client.set_refueling_power(false).await;
    }

    let routes = super::fuel_api::aircraft_routes(state);
    Ok(json!({
        "success": true,
        "aircraftTitle": aircraft_title(state),
        "route": FENIX_FUEL_ROUTE,
        "routeLabel": routes.fuel_label,
        "matchedBy": routes.fuel_matched_by,
        "strategy": "fenixGraphQlFuel",
        "method": delivery.method,
        "methodNumber": delivery.method_number,
        "mode": if progressive { "progressive" } else { "instant" },
        "durationSeconds": if progressive { delivery.duration_seconds } else { 0 },
        "refuelingMemoDriven": true,
        "refuelingPowerDataRef": "aircraft.refuel.refuelingPower",
        "currentFuelSource": "fenixGraphQl",
        "simConnectCurrentFuelKg": round_to_even(current_fuel_kg, 1),
        "currentFuelKg": round_to_even(graph_current_fuel_kg, 1),
        "requestedTotalKg": round_to_even(requested_total_kg, 1),
        "appliedTotalKg": target_fuel_kg,
        "targetFuelKg": target_fuel_kg,
        "estimatedUpliftKg": round_to_even((target_fuel_kg - graph_current_fuel_kg).max(0.0), 1),
    }))
}

/// Waits until the Fenix aircraft reports the amount of the fuel.
///
/// The original waits five seconds for the aircraft and reads the amount of
/// the fuel every quarter of a second.
async fn wait_for_fenix_fuel_to_settle(
    client: &crate::fenix::FenixClient,
    target_fuel_kg: f64,
) -> Option<f64> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut last = None;
    while std::time::Instant::now() < deadline {
        if let Ok(value) = client.total_fuel_kg().await {
            last = Some(value);
            if (value - target_fuel_kg).abs() <= 1.0 {
                return Some(value);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    last
}

/// The failure of the fuel of the Fenix aircraft.
fn fenix_failure(detail: &str) -> FuelFailure {
    failure_value(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "success": false,
            "strategy": "fenixGraphQlFuel",
            "error": "fenix_graphql_fuel_failed",
            "detail": detail,
        }),
    )
}

/// Converts an amount of the fuel from kilograms into US gallons.
///
/// The original converts the amount with the density of the fuel of the
/// aircraft.
pub(crate) fn kg_to_us_gallons(kg: f64) -> f64 {
    if kg <= 0.0 {
        return 0.0;
    }
    kg / KILOGRAMS_PER_LITRE / LITRES_PER_US_GALLON
}

/// Rounds a value away from zero, the way the original rounds the amounts of
/// the fuel of the FlyByWire aircraft.
///
/// The original rounds the amount of the fuel of the aircraft with
/// `Math.Round(value, digits, MidpointRounding.AwayFromZero)`.
fn round_away_from_zero_to(value: f64, digits: u32) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let factor = 10f64.powi(digits as i32);
    let scaled = value * factor;
    if !scaled.is_finite() {
        return value;
    }
    let rounded = if scaled >= 0.0 {
        (scaled + 0.5).floor()
    } else {
        (scaled - 0.5).ceil()
    };
    rounded / factor
}

/// Converts an amount of the fuel from US gallons into kilograms.
pub(crate) fn us_gallons_to_kg(gallons: f64) -> f64 {
    if gallons <= 0.0 {
        return 0.0;
    }
    gallons * LITRES_PER_US_GALLON * KILOGRAMS_PER_LITRE
}

/// The value of a number of the original connector.
///
/// The original converts the amount of the fuel to an unsigned number of the
/// simulator. A negative amount wraps around, like the conversion of the
/// original does.
pub(crate) fn csharp_double_to_u32(value: f64) -> u32 {
    value as i64 as u32
}

#[cfg(test)]
mod tests {
    use super::{
        build_fbw_fuel_plan, build_tfdi_md11_fuel_plan, clamp_fbw_fuel_kg, comm_bus_payload,
        comm_bus_payload_shape, csharp_double_to_u32, fill_fbw_pair_gallons, kg_to_us_gallons,
        manual_pmdg_cdu_fuel_unit_is_kg, rounded_fuel_kg, total_target_adapter, us_gallons_to_kg,
        BBS_757_FUEL_ROUTE, INIBUILDS_A220_FUEL_ROUTE, INIBUILDS_A380_FUEL_ROUTE,
        INIBUILDS_FUEL_ROUTE,
    };
    use crate::aircraft_ops::FuelTankStatus;
    use crate::sim_state::round_to_even;
    use serde_json::{json, Value};

    fn tank(name: &'static str, capacity_kg: f64) -> FuelTankStatus {
        FuelTankStatus {
            name,
            capacity_kg,
            level_kg: 0.0,
        }
    }

    #[test]
    fn names_the_adapter_of_the_total_fuel_target() {
        let adapter = total_target_adapter(BBS_757_FUEL_ROUTE).expect("the BlueBird adapter");
        assert_eq!(adapter.strategy, "bbs757TotalFuelLvar");
        assert_eq!(adapter.transport, "SimConnect LVAR");
        assert_eq!(adapter.event_name, "BBS_EFBX_SET_TOTAL_FUEL_LBS");

        let adapter = total_target_adapter(INIBUILDS_FUEL_ROUTE).expect("the iniBuilds adapter");
        assert_eq!(adapter.strategy, "iniBuildsSetFuelEvent");
        assert_eq!(adapter.transport, "SimConnect client event");
        assert_eq!(adapter.event_name, "INIB.SET_FUEL");

        let adapter = total_target_adapter(INIBUILDS_A380_FUEL_ROUTE).expect("the A380 adapter");
        assert_eq!(adapter.transport, "CommBus");
        assert_eq!(adapter.event_name, "RefuelEvent");

        let adapter = total_target_adapter(INIBUILDS_A220_FUEL_ROUTE).expect("the A220 adapter");
        assert_eq!(adapter.event_name, "FuelEvent");

        assert!(total_target_adapter("generic_msfs_tanks").is_none());
    }

    #[test]
    fn converts_the_amount_of_the_fuel_like_the_original() {
        assert_eq!(kg_to_us_gallons(3.028_328), 1.0);
        assert_eq!(us_gallons_to_kg(1.0), 3.028_328);
        assert_eq!(kg_to_us_gallons(0.0), 0.0);
        assert_eq!(kg_to_us_gallons(-5.0), 0.0);
    }

    #[test]
    fn reads_the_manual_unit_of_the_fuel_of_the_pmdg_aircraft() {
        // The original accepts seven names for the unit.
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "PmdgManualFuelUnits": "KG" })),
            Some(true)
        );
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "pmdgManualFuelUnits": "pounds" })),
            Some(false)
        );
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "ManualFuelUnits": true })),
            Some(true)
        );
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "manualFuelUnits": false })),
            Some(false)
        );
        // The original ignores a unit that it does not know.
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "PmdgFuelUnitOverride": "stone" })),
            None
        );
        assert_eq!(
            manual_pmdg_cdu_fuel_unit_is_kg(&json!({ "PmdgManualFuelUnits": "  " })),
            None
        );
        assert_eq!(manual_pmdg_cdu_fuel_unit_is_kg(&json!({})), None);
    }

    #[test]
    fn rounds_the_amount_of_the_fuel_of_the_comm_bus_away_from_zero() {
        // The original rounds the amount of the fuel of the iniBuilds
        // aircraft away from zero, while the rest of the connector rounds to
        // the nearest even number.
        assert_eq!(rounded_fuel_kg(1000.4).expect("the amount"), 1000);
        assert_eq!(rounded_fuel_kg(1000.5).expect("the amount"), 1001);
        assert_eq!(rounded_fuel_kg(1001.5).expect("the amount"), 1002);
        assert_eq!(rounded_fuel_kg(0.0).expect("the amount"), 0);
        assert!(rounded_fuel_kg(-1.0).is_err());
        assert!(rounded_fuel_kg(f64::NAN).is_err());
    }

    #[test]
    fn names_the_message_of_the_comm_bus_of_the_inibuilds_aircraft() {
        assert_eq!(
            comm_bus_payload(INIBUILDS_A380_FUEL_ROUTE, 1000.5),
            json!({ "EventName": 0, "FuelAmount": 1001 })
        );
        assert_eq!(
            comm_bus_payload(INIBUILDS_A220_FUEL_ROUTE, 1000.5),
            json!({ "fuelAmountInKg": 1001 })
        );
        assert_eq!(comm_bus_payload(BBS_757_FUEL_ROUTE, 1000.5), Value::Null);

        // The original names the place of the amount of the fuel in the
        // message of an order with a duration.
        assert_eq!(
            comm_bus_payload_shape(INIBUILDS_A380_FUEL_ROUTE),
            json!({ "EventName": 0, "FuelAmount": "<total kg at this step>" })
        );
        assert_eq!(
            comm_bus_payload_shape(INIBUILDS_A220_FUEL_ROUTE),
            json!({ "fuelAmountInKg": "<total kg at this step>" })
        );
    }

    #[test]
    fn spreads_the_fuel_over_the_tanks_of_the_aircraft() {
        let mut fuel_left = 1000.0;
        let (left, right) = fill_fbw_pair_gallons(&mut fuel_left, 100.0, 100.0);
        assert_eq!(left, 100.0);
        assert_eq!(right, 100.0);
        assert_eq!(fuel_left, 800.0);

        let mut fuel_left = 1000.0;
        let (left, right) = fill_fbw_pair_gallons(&mut fuel_left, 100.0, 400.0);
        assert_eq!(left, 100.0);
        assert_eq!(right, 400.0);
        assert_eq!(fuel_left, 500.0);
    }

    #[test]
    fn builds_the_plan_of_the_fuel_of_the_a32nx() {
        let tanks = vec![
            tank("LEFT", 5_500.0),
            tank("RIGHT", 5_500.0),
            tank("LEFTAUX", 690.0),
            tank("RIGHTAUX", 690.0),
            tank("CENTER", 6_600.0),
        ];
        let plan = build_fbw_fuel_plan(&tanks, false, 3_000.0);
        assert!(plan.using_live_capacities);
        assert_eq!(plan.total_gallons, 3_000.0 / 0.8 / 3.785_41);
        assert!(plan.left_outer > 0.0);
        assert!(plan.right_outer > 0.0);
        assert_eq!(plan.left_outer, plan.right_outer);
        assert!(plan.desired_percent > 0.0 && plan.desired_percent <= 100.0);
    }

    #[test]
    fn falls_back_to_the_capacities_of_the_aircraft() {
        let plan = build_fbw_fuel_plan(&[], false, 3_000.0);
        assert!(!plan.using_live_capacities);
        assert_eq!(plan.total_capacity_gallons, 6_267.0);
    }

    #[test]
    fn keeps_the_amount_of_the_fuel_inside_the_tanks() {
        assert_eq!(clamp_fbw_fuel_kg(100.0, 50.0), 50.0);
        assert_eq!(clamp_fbw_fuel_kg(-5.0, 50.0), 0.0);
        assert_eq!(clamp_fbw_fuel_kg(20.0, 50.0), 20.0);
        assert_eq!(clamp_fbw_fuel_kg(20.0, 0.0), 0.0);
    }

    #[test]
    fn converts_the_amount_of_the_fuel_to_a_number_of_the_simulator() {
        assert_eq!(csharp_double_to_u32(round_to_even(1200.0, 0)), 1200);
        assert_eq!(csharp_double_to_u32(round_to_even(1200.6, 0)), 1201);
        assert_eq!(csharp_double_to_u32(round_to_even(1200.5, 0)), 1200);
        assert_eq!(csharp_double_to_u32(round_to_even(1201.5, 0)), 1202);
        assert_eq!(csharp_double_to_u32(round_to_even(-5.0, 0)), 4_294_967_291);
    }

    /// The tanks of the TFDi MD-11.
    fn md11_tanks() -> Vec<FuelTankStatus> {
        [
            ("LEFT", 25_000.0),
            ("RIGHT", 25_000.0),
            ("CENTER", 10_000.0),
            ("CENTER2", 5_000.0),
            ("CENTER3", 5_000.0),
            ("EXTERNAL1", 3_000.0),
            ("LEFTAUX", 2_000.0),
            ("RIGHTAUX", 2_000.0),
        ]
        .into_iter()
        .map(|(name, capacity_kg)| tank(name, capacity_kg))
        .collect()
    }

    #[test]
    fn spreads_the_fuel_of_the_md11_over_its_tanks() {
        let plan = build_tfdi_md11_fuel_plan(&md11_tanks(), 10_000.0, false)
            .expect("the plan of the fuel of the MD-11");
        assert!(!plan.extended_range);
        assert_eq!(plan.fills.len(), 6);

        // The original fills the two main tanks with a third of the amount of
        // the fuel and puts the rest into the centre tank.
        let main = 10_000.0 / 3.028_328 / 3.0;
        assert_eq!(plan.fills[0].0, "L:MD11_EXTCTL_FUEL_TANK1");
        assert!((plan.fills[0].1 - main).abs() < 0.000_001);
        assert_eq!(plan.fills[1].0, "L:MD11_EXTCTL_FUEL_TANK3");
        assert!((plan.fills[1].1 - main).abs() < 0.000_001);
        assert_eq!(plan.fills[2].0, "L:MD11_EXTCTL_FUEL_TANK2");
        assert!((plan.fills[2].1 - main).abs() < 0.000_001);
        assert_eq!(plan.fills[3].1, 0.0);
        assert_eq!(plan.fills[4].1, 0.0);
        assert_eq!(plan.fills[5].1, 0.0);
    }

    #[test]
    fn fills_the_tanks_of_the_extended_range_of_the_md11() {
        // The standard tanks of the aircraft hold seventy-three tonnes, so
        // the amount of the fuel has to be larger, before the tanks of the
        // extended range hold anything.
        let plan = build_tfdi_md11_fuel_plan(&md11_tanks(), 76_000.0, true)
            .expect("the plan of the fuel of the MD-11");
        assert!(plan.extended_range);
        assert_eq!(plan.fills.len(), 8);
        assert_eq!(plan.fills[6].0, "L:MD11_EXTCTL_FUEL_FWDAUXL");
        assert_eq!(plan.fills[7].0, "L:MD11_EXTCTL_FUEL_FWDAUXR");
        assert!(plan.fills[6].1 > 0.0);
        assert_eq!(plan.fills[6].1, plan.fills[7].1);
    }

    #[test]
    fn refuses_the_fuel_of_the_md11_that_does_not_fit_into_its_tanks() {
        let error = build_tfdi_md11_fuel_plan(&md11_tanks(), 500_000.0, true)
            .expect_err("the fuel does not fit into the tanks");
        assert!(error.contains("exceeds ER tank capacity"));
    }

    #[test]
    fn refuses_the_fuel_of_the_md11_without_the_capacity_of_its_tanks() {
        let error = build_tfdi_md11_fuel_plan(&[], 1_000.0, false)
            .expect_err("the simulator did not report the tanks");
        assert!(error.contains("capacity unavailable from SimConnect"));
    }
}
