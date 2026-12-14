//! The adapters of the fuel of the aircraft.
//!
//! The original connector answers the order of the fuel with the adapter
//! that belongs to the route of the fuel of the loaded aircraft. The port
//! keeps the same dispatch:
//!
//! - the BlueBird 757 writes the total fuel into a local variable,
//! - the iniBuilds aircraft send an event of the simulator,
//! - the FlyByWire aircraft write the local variables of their electronic
//!   flight bag,
//! - the FS Labs aircraft write their fuel through the service that runs on
//!   the loopback interface,
//! - the Fenix aircraft write their fuel through the GraphQL service of the
//!   simulator of the aircraft.
//!
//! The PMDG aircraft write their fuel through the FS Actions tool and the
//! TFDi MD-11 writes its fuel through the electronic flight bag of the
//! aircraft. The port does not speak either of those protocols yet, so it
//! reports them honestly.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::aircraft_ops::{AircraftOps, FuelTankStatus};
use crate::fuel_core::FuelDeliverySelection;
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

/// The number of pounds in one kilogram.
pub(crate) const POUNDS_PER_KILOGRAM: f64 = 2.204_622_621_85;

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

/// Writes the total fuel target of the aircraft.
///
/// The original writes the total fuel of the BlueBird 757 into a local
/// variable, sends an event of the simulator to the iniBuilds aircraft and
/// writes a message into the CommBus of the simulator for the iniBuilds A380
/// and the iniBuilds A220. The transport of the port does not carry the
/// CommBus of the simulator, so the port reports that honestly.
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
            Err("The CommBus of the iniBuilds A380 is not available to the port yet.".to_owned())
        }
        INIBUILDS_A220_FUEL_ROUTE => {
            Err("The CommBus of the iniBuilds A220 is not available to the port yet.".to_owned())
        }
        other => Err(format!(
            "The fuel adapter of the route '{other}' is not available yet."
        )),
    }
}

/// Writes the fuel of the aircraft with the adapter of its route.
///
/// The original chooses the adapter with the route of the fuel of the
/// aircraft. The port keeps the same dispatch and reports the adapters that
/// it does not have yet.
pub(crate) async fn apply_fuel_adapter(
    state: &AppState,
    ops: &Arc<dyn AircraftOps>,
    route: &str,
    requested_total_kg: f64,
    current_fuel_kg: f64,
    delivery: &FuelDeliverySelection,
) -> Result<Value, FuelFailure> {
    match route {
        BBS_757_FUEL_ROUTE | INIBUILDS_FUEL_ROUTE => {
            apply_total_target_fuel(
                ops,
                route,
                requested_total_kg,
                current_fuel_kg,
                delivery,
            )
            .await
        }
        INIBUILDS_A380_FUEL_ROUTE => Err(unavailable_adapter(
            route,
            "The CommBus of the iniBuilds A380 is not available to the port yet.",
        )),
        INIBUILDS_A220_FUEL_ROUTE => Err(unavailable_adapter(
            route,
            "The CommBus of the iniBuilds A220 is not available to the port yet.",
        )),
        FBW_A32NX_FUEL_ROUTE | FBW_A380X_FUEL_ROUTE => {
            apply_fbw_fuel(ops, route, requested_total_kg, current_fuel_kg, delivery).await
        }
        FSLABS_FUEL_ROUTE => {
            apply_fslabs_fuel(state, requested_total_kg, current_fuel_kg, delivery).await
        }
        FENIX_FUEL_ROUTE => {
            apply_fenix_fuel(state, requested_total_kg, current_fuel_kg, delivery).await
        }
        PMDG_737_FUEL_ROUTE | PMDG_777_FUEL_ROUTE => Err(unavailable_adapter(
            route,
            "The PMDG aircraft write their fuel through the FS Actions tool, which the port does not speak yet.",
        )),
        TFDI_MD11_FUEL_ROUTE => Err(unavailable_adapter(
            route,
            "The electronic flight bag of the TFDi MD-11 is not available to the port yet.",
        )),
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

/// The title of the loaded aircraft.
///
/// The original names the aircraft that it fuels in the answer of the order.
fn aircraft_title(state: &AppState) -> String {
    state
        .aircraft_ops()
        .map(|ops| ops.aircraft_title())
        .unwrap_or_default()
}

/// The answer of the connector when the adapter of the fuel is not there.
fn unavailable_adapter(route: &str, detail: &str) -> FuelFailure {
    failure_value(
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "success": false,
            "error": "fuel_adapter_unavailable",
            "route": route,
            "detail": detail,
        }),
    )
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
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let _ = write_total_fuel_target(&ops, &route, target).await;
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
        object.insert("commBusPayload".to_owned(), comm_bus_payload(route));
    }
    Ok(document)
}

/// The message that the original sends into the CommBus of the simulator.
fn comm_bus_payload(route: &str) -> Value {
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

/// The shape of the message of the CommBus for an order with a duration.
fn comm_bus_payload_shape(route: &str) -> Value {
    comm_bus_payload(route)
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
        build_fbw_fuel_plan, clamp_fbw_fuel_kg, csharp_double_to_u32, fill_fbw_pair_gallons,
        kg_to_us_gallons, total_target_adapter, us_gallons_to_kg, BBS_757_FUEL_ROUTE,
        INIBUILDS_A220_FUEL_ROUTE, INIBUILDS_A380_FUEL_ROUTE, INIBUILDS_FUEL_ROUTE,
    };
    use crate::aircraft_ops::FuelTankStatus;
    use crate::sim_state::round_to_even;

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
}
